//! agy's artifact panel identifies entries by filename. A decision also binds
//! the inode revision read for the card and a fresh projection nonce.
use super::*;
use mesimon_core::board::AgyTouched;
use rustix::fs::{open, openat, Mode, OFlags};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;

const FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);

const SIDECAR_MAX_BYTES: u64 = 64 * 1024;
const ARTIFACT_MAX_BYTES: u64 = crate::ingest::HOOK_FRAME_MAX_BYTES;
const DIR_ENTRY_CAP: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TrayHoldCache {
    lead: String,
    since_ms: u64,
    dir_dev: u64,
    dir_ino: u64,
    dir_mtime: i64,
    dir_mtime_nsec: i64,
    has_feedback: bool,
}

fn metadata_user_facing(meta: &Value) -> bool {
    meta["userFacing"] == true || meta["UserFacing"] == true
}

fn metadata_requests_feedback(meta: &Value) -> bool {
    let feedback = meta["requestFeedback"] == true || meta["RequestFeedback"] == true;
    metadata_user_facing(meta) && feedback
}

/// What an artifact's `<name>.metadata.json` beside it says (T-1410):
/// absent, present but not readable as metadata (not a regular file, larger
/// than [`SIDECAR_MAX_BYTES`], not JSON, a folder that cannot be opened),
/// or its metadata.
enum Sidecar {
    Missing,
    Unreadable,
    Meta(Value),
}

fn sidecar_read(brain: &Path, lead: &str, name: &str) -> Sidecar {
    let Some(dir) = conversation(brain, lead) else { return Sidecar::Unreadable };
    sidecar_at(&dir, name, 0)
}

/// [`sidecar_read`] in an opened conversation folder. A sidecar last
/// modified before `since_ms` (epoch ms) reads as missing.
fn sidecar_at(dir: &File, name: &str, since_ms: u64) -> Sidecar {
    let sidecar_name = format!("{name}.metadata.json");
    let fd = match openat(dir, sidecar_name.as_str(), FLAGS, Mode::empty()) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::NOENT) => return Sidecar::Missing,
        Err(_) => return Sidecar::Unreadable,
    };
    let file = File::from(fd);
    let Ok(meta) = file.metadata() else { return Sidecar::Unreadable };
    let modified_ms = u64::try_from(meta.mtime()).unwrap_or(0).saturating_mul(1000)
        + u64::try_from(meta.mtime_nsec()).unwrap_or(0) / 1_000_000;
    if modified_ms < since_ms {
        return Sidecar::Missing;
    }
    if !meta.is_file() || meta.len() > SIDECAR_MAX_BYTES {
        return Sidecar::Unreadable;
    }
    let mut bytes = Vec::new();
    if file.take(SIDECAR_MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > SIDECAR_MAX_BYTES
    {
        return Sidecar::Unreadable;
    }
    serde_json::from_slice::<Value>(&bytes).map_or(Sidecar::Unreadable, Sidecar::Meta)
}

/// The sidecar's metadata, when it has some to read.
fn sidecar(brain: &Path, lead: &str, name: &str) -> Option<Value> {
    match sidecar_read(brain, lead, name) {
        Sidecar::Meta(meta) => Some(meta),
        Sidecar::Missing | Sidecar::Unreadable => None,
    }
}

fn sidecar_requests_feedback(brain: &Path, lead: &str, name: &str) -> bool {
    sidecar(brain, lead, name).is_some_and(|meta| metadata_requests_feedback(&meta))
}

/// What one write's metadata says a Markdown artifact is (T-1410).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Class {
    /// Meant for the person, asking nothing: a note is owed.
    Public,
    /// Meant for the person and asking for feedback: the plan the board
    /// reviews, never an artifact note.
    Plan,
    /// Metadata says it is not meant for the person.
    Private,
    /// No metadata to read (none inline and no sidecar), or a sidecar that
    /// cannot be read: no classification, the file keeps its last one.
    Unknown,
}

fn classify(meta: &Value) -> Class {
    match (metadata_user_facing(meta), metadata_requests_feedback(meta)) {
        (true, true) => Class::Plan,
        (true, false) => Class::Public,
        (false, _) => Class::Private,
    }
}

/// A Markdown artifact a hook saw written in the lead's own folder, and what
/// that write's metadata says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Witness {
    pub name: String,
    pub class: Class,
}

/// A file written directly in the lead's artifact directory, any name but
/// a sidecar, with its write's classification: inline `ArtifactMetadata`
/// when the call carries it, else the sidecar. Nothing else is witnessed:
/// another conversation's folder, a subfolder, a name that is not one path
/// component, a failed write. Every one is in agy's review tray (1.5.21
/// counts a `.txt` artifact as it does a Markdown one, T-1640); only a
/// Markdown one is a note or a plan, and a plan's inline content is never
/// the plan note.
pub(super) fn written(frame: &HookFrame, record: &SessionRecord) -> Option<Witness> {
    if frame.payload.get("error").and_then(Value::as_str).is_some_and(|e| !e.is_empty()) {
        return None;
    }
    let lead = frame_conversation(frame)?;
    if record.agy_conversation_id.as_deref() != Some(lead) {
        return None;
    }
    let call = &frame.payload["toolCall"];
    let args = &call["args"];
    let file = match call["name"].as_str()? {
        "write_file" | "edit_file" => args["Path"].as_str()?,
        "write_to_file" | "replace_file_content" | "multi_replace_file_content" => {
            args["TargetFile"].as_str()?
        }
        _ => return None,
    };
    let dir = Path::new(frame.payload["artifactDirectoryPath"].as_str()?);
    let path = Path::new(file);
    let name = path.file_name()?.to_str()?;
    let parent = path.parent()?;
    let brain = home().join("brain");
    let expected = brain.join(lead);
    if !mesimon_core::attachment::valid_basename(name)
        || name.ends_with(".metadata.json")
        || !super::same_folder(parent, dir)
        || !super::same_folder(dir, &expected)
    {
        return None;
    }
    let metadata = &args["ArtifactMetadata"];
    let class = if metadata.is_object() {
        classify(metadata)
    } else {
        match sidecar_read(&brain, lead, name) {
            Sidecar::Meta(meta) => classify(&meta),
            Sidecar::Missing | Sidecar::Unreadable => Class::Unknown,
        }
    };
    Some(Witness { name: name.into(), class })
}

/// Apply one witnessed write of `w` in conversation `lead` to agy's review
/// tray (T-1640): any artifact write puts agy at `reviewing` until the next
/// prompt from a person, and the entry keeps whether this write asked for
/// feedback. A write with no metadata to read leaves the tray as it was.
/// True when the record changed.
pub(super) fn tray_witness(rec: &mut SessionRecord, lead: &str, w: &Witness) -> bool {
    use mesimon_core::board::{AgyTray, AGY_TRAY_MAX};
    let feedback = match w.class {
        Class::Plan => true,
        Class::Public | Class::Private => false,
        Class::Unknown => return false,
    };
    rec.agy_tray.retain(|t| !(t.lead == lead && t.name == w.name));
    rec.agy_tray.push(AgyTray { lead: lead.into(), name: w.name.clone(), feedback });
    while rec.agy_tray.len() > AGY_TRAY_MAX {
        // Room is made from what asks nothing: a feedback entry let go
        // would read a plan's report as an empty tray.
        let at = rec.agy_tray.iter().position(|t| !t.feedback).unwrap_or(0);
        rec.agy_tray.remove(at);
    }
    true
}

/// Empty the tray (T-1640): a prompt from a person, a report with nothing
/// to review, a new conversation. True when the record changed.
pub(super) fn clear_tray(rec: &mut SessionRecord) -> bool {
    let changed = !rec.agy_tray.is_empty();
    rec.agy_tray.clear();
    changed
}

/// Whether a `reviewing` report is the tray of artifacts that ask nothing
/// (T-1640), not a plan: no plan is witnessed or bound, every artifact this
/// seat saw written in the lead since its last prompt from a person asked
/// for no feedback, at least one did get written, and no sidecar in the
/// conversation's folder written since that prompt asks for feedback (a
/// write this daemon did not see). A seat that saw none written is judged by
/// the folder alone, which must prove it whole ([`unwitnessed`], T-2070). agy's `artifact_count` cannot say it: it
/// counts every artifact the conversation ever held (measured on 1.5.21).
pub(super) fn tray_only(rec: &SessionRecord, brain: &Path) -> bool {
    let Some(lead) = rec.agy_conversation_id.as_deref() else { return false };
    if rec.agy_artifact != AgyArtifact::Unseen
        || rec.agy_review_count != 0
        || rec.agy_plan_request.is_some()
        || rec.agy_parked_review.is_some()
    {
        return false;
    }
    let held: Vec<_> = rec.agy_tray.iter().filter(|t| t.lead == lead).collect();
    if held.is_empty() {
        return unwitnessed(rec, brain) == Unwitnessed::AsksNothing;
    }
    if held.iter().any(|t| t.feedback) {
        return false;
    }
    !feedback_since(brain, lead, rec.agy_tray_since)
}

/// What the lead's folder and transcript prove of a review this seat has no
/// witness of (T-2070): a seat parked before the board kept its tray or its
/// request, or whose write no hook reported.
#[derive(Debug, PartialEq, Eq)]
enum Unwitnessed {
    /// One Markdown artifact asks for feedback, and no prompt followed the
    /// write that asked.
    Open(String),
    /// Every artifact there says it asks for nothing.
    AsksNothing,
    /// Anything else: the review stays the pane's.
    Unproven,
}

/// Read [`Unwitnessed`] off agy's own files. Every sidecar must read whole
/// and every Markdown artifact must have one: a gap proves nothing.
fn unwitnessed(rec: &SessionRecord, brain: &Path) -> Unwitnessed {
    use Unwitnessed::{AsksNothing, Open, Unproven};
    let Some(lead) = rec.agy_conversation_id.as_deref() else { return Unproven };
    let Some(dir) = conversation(brain, lead) else { return Unproven };
    let Ok(entries) = rustix::fs::Dir::read_from(&dir) else { return Unproven };
    let (mut seen, mut described, mut asking) = (0usize, 0usize, Vec::new());
    for entry in entries {
        seen += 1;
        if seen > DIR_ENTRY_CAP {
            return Unproven;
        }
        let Ok(entry) = entry else { return Unproven };
        let Ok(file_name) = entry.file_name().to_str() else { return Unproven };
        let name = match file_name.strip_suffix(".metadata.json") {
            Some(name) => name,
            None if file_name.ends_with(".md") => file_name,
            None => continue,
        };
        let Sidecar::Meta(meta) = sidecar_at(&dir, name, 0) else { return Unproven };
        described += 1;
        if metadata_requests_feedback(&meta) && !asking.iter().any(|n| n == name) {
            asking.push(name.to_owned());
        }
    }
    match asking.as_slice() {
        [] if described > 0 => AsksNothing,
        [name] => {
            let Some(stamp) =
                regular(&dir, name).filter(|_| name.ends_with(".md")).and_then(|f| revision(&f))
            else {
                return Unproven;
            };
            // No anchor was kept: the transcript's own last prompt is it.
            let request = format!("{PLAN_PREFIX}{lead}/unwitnessed:{stamp}/{name}");
            match still_open(rec, &request, brain) {
                Some((name, ..)) => Open(name),
                None => Unproven,
            }
        }
        _ => Unproven,
    }
}

fn is_review_banner(line: &str) -> bool {
    let line = line.trim();
    line == "1 artifact · /artifact to review"
        || line
            .strip_suffix(" artifacts · /artifact to review")
            .and_then(|n| n.parse::<u64>().ok())
            .is_some_and(|n| n > 0)
}

/// The live tray line immediately above a survey or composer. A count
/// alone never authorizes delivery through the tray (T-1640).
pub(crate) fn holds_input(rec: &SessionRecord, screen: &mesimon_backend_tmux::InputScreen) -> bool {
    if rec.agy_artifact != AgyArtifact::Unseen
        || rec.agy_review_count > 0
        || rec.agy_parked_review.is_some()
    {
        return true;
    }
    let above_box = crate::agents::claude::composer::agy_composer_bounds(screen)
        .and_then(|(top, _)| top.checked_sub(1))
        .and_then(|i| screen.lines.get(i))
        .is_some_and(|s| is_review_banner(s));
    (above_box || crate::plan_dialog::survey_has_review(&screen.lines.join("\n")))
        && !tray_only(rec, &home().join("brain"))
}

/// Bounded writer-thread check for `absorb_agy_idle`: performs zero filesystem
/// reads when no review banner is on screen, when a review is already tracked,
/// or when `agy_tray` has no witnessed public entries (failing closed without
/// walking `unwitnessed`). When `agy_tray` holds witnessed non-feedback entries
/// (`T-1640`), caches the bounded `feedback_since` scan by conversation-folder
/// `(dev, ino, mtime, mtime_nsec)`.
pub(crate) fn recovery_holds_input(
    rec: &SessionRecord,
    screen: &mesimon_backend_tmux::InputScreen,
    cache: &mut Option<TrayHoldCache>,
) -> bool {
    if rec.agy_artifact != AgyArtifact::Unseen
        || rec.agy_review_count > 0
        || rec.agy_plan_request.is_some()
        || rec.agy_parked_review.is_some()
    {
        return true;
    }
    let above_box = crate::agents::claude::composer::agy_composer_bounds(screen)
        .and_then(|(top, _)| top.checked_sub(1))
        .and_then(|i| screen.lines.get(i))
        .is_some_and(|s| is_review_banner(s));
    if !above_box && !crate::plan_dialog::survey_has_review(&screen.lines.join("\n")) {
        return false;
    }
    let Some(lead) = rec.agy_conversation_id.as_deref() else { return true };
    let mut saw_public = false;
    for entry in rec.agy_tray.iter().filter(|t| t.lead == lead) {
        if entry.feedback {
            return true;
        }
        saw_public = true;
    }
    if !saw_public {
        return true;
    }
    let Some(dir) = conversation(&home().join("brain"), lead) else { return true };
    let Ok(meta) = dir.metadata() else { return true };
    if let Some(hit) = cache.as_ref().filter(|c| {
        c.lead == lead
            && c.since_ms == rec.agy_tray_since
            && c.dir_dev == meta.dev()
            && c.dir_ino == meta.ino()
            && c.dir_mtime == meta.mtime()
            && c.dir_mtime_nsec == meta.mtime_nsec()
    }) {
        return hit.has_feedback;
    }
    let has_feedback = feedback_since_in(&dir, rec.agy_tray_since);
    *cache = Some(TrayHoldCache {
        lead: lead.to_owned(),
        since_ms: rec.agy_tray_since,
        dir_dev: meta.dev(),
        dir_ino: meta.ino(),
        dir_mtime: meta.mtime(),
        dir_mtime_nsec: meta.mtime_nsec(),
        has_feedback,
    });
    has_feedback
}

fn feedback_since_in(dir: &File, since_ms: u64) -> bool {
    let since_ms = since_ms.saturating_sub(1_000);
    let Ok(entries) = rustix::fs::Dir::read_from(dir) else { return true };
    let mut seen = 0usize;
    for entry in entries {
        seen += 1;
        if seen > DIR_ENTRY_CAP {
            return true;
        }
        let Ok(entry) = entry else { return true };
        let Ok(file_name) = entry.file_name().to_str() else { continue };
        let Some(name) = file_name.strip_suffix(".metadata.json") else { continue };
        if matches!(sidecar_at(dir, name, since_ms), Sidecar::Meta(meta) if metadata_requests_feedback(&meta))
        {
            return true;
        }
    }
    false
}

/// Whether a sidecar in the lead's folder modified at or after `since_ms`
/// asks for feedback. Only one read whole says so: a sidecar caught half
/// written must not hold the seat on a plan until the next prompt, and the
/// tray already holds what this seat saw written. A second's slack covers
/// a filesystem clock that trails the daemon's: Linux stamps an mtime from
/// `CLOCK_REALTIME_COARSE`, up to a tick behind `now_ms`.
fn feedback_since(brain: &Path, lead: &str, since_ms: u64) -> bool {
    let Some(dir) = conversation(brain, lead) else { return false };
    feedback_since_in(&dir, since_ms)
}

/// An artifact file, walked from agy's home by descriptor with no link
/// followed (T-1410), or why not: `NOENT`, `LOOP`, `NOTDIR` and `INVAL` say
/// it is not there to read (gone, a link, not a file, not a safe name);
/// any other error is the filesystem's for now.
fn open_artifact(brain: &Path, lead: &str, name: &str) -> Result<File, rustix::io::Errno> {
    use rustix::io::Errno;
    let io = |e: std::io::Error| Errno::from_io_error(&e).unwrap_or(Errno::IO);
    let lead = conversation_id(lead).ok_or(Errno::INVAL)?;
    if !mesimon_core::artifact::valid_md_name(name) {
        return Err(Errno::INVAL);
    }
    let (Some(home), Some(leaf)) = (brain.parent(), brain.file_name()) else {
        return Err(Errno::INVAL);
    };
    let home = open(home.canonicalize().map_err(io)?, FLAGS | OFlags::DIRECTORY, Mode::empty())?;
    let brain = openat(&home, leaf, FLAGS | OFlags::DIRECTORY, Mode::empty())?;
    let dir = openat(&brain, lead, FLAGS | OFlags::DIRECTORY, Mode::empty())?;
    let file = File::from(openat(&dir, name, FLAGS, Mode::empty())?);
    match file.metadata() {
        Ok(m) if m.is_file() => Ok(file),
        Ok(_) => Err(Errno::NOENT),
        Err(e) => Err(io(e)),
    }
}

/// The file's revision as a witness binds it; empty when it cannot be read.
pub(crate) fn witnessed_revision(brain: &Path, lead: &str, name: &str) -> String {
    open_artifact(brain, lead, name).ok().and_then(|f| revision(&f)).unwrap_or_default()
}

/// Apply one witnessed write of `w` in conversation `lead` to the seat
/// (T-1410). Public: the file's classification is public and this write is
/// owed a note, under a fresh witness number and the file's revision now,
/// which supersede any earlier witness of it at once, an owed one included
/// (a read out for it comes back to nothing). Plan or private: the
/// classification says so, and every earlier witness of the file is
/// withdrawn the same way. Unknown: a file last classified public is owed
/// again for its new text; any other is left as it was. True when the
/// record changed.
pub(super) fn note_witness(rec: &mut SessionRecord, lead: &str, w: &Witness) -> bool {
    use mesimon_core::board::{AgyClassified, AGY_CLASSIFIED_MAX, AGY_TOUCHED_MAX};
    let entry = AgyTouched {
        lead: lead.into(),
        name: w.name.clone(),
        witness: 0,
        attempts: 0,
        rev: String::new(),
    };
    let was_public =
        rec.agy_classified.iter().find(|c| c.lead == lead && c.name == w.name).map(|c| c.public);
    let classify = |rec: &mut SessionRecord, public: bool| {
        rec.agy_classified.retain(|c| !(c.lead == lead && c.name == w.name));
        rec.agy_classified.push(AgyClassified { lead: lead.into(), name: w.name.clone(), public });
        while rec.agy_classified.len() > AGY_CLASSIFIED_MAX {
            rec.agy_classified.remove(0);
        }
    };
    let owe = match w.class {
        Class::Public => {
            classify(rec, true);
            true
        }
        Class::Plan | Class::Private => {
            classify(rec, false);
            false
        }
        Class::Unknown if was_public == Some(true) => true,
        Class::Unknown => return false,
    };
    rec.agy_touched.retain(|t| !t.same_file(&entry));
    rec.agy_pending.retain(|t| !t.same_file(&entry));
    if !owe {
        return true;
    }
    rec.agy_witness += 1;
    if rec.agy_touched.len() < AGY_TOUCHED_MAX {
        let rev = witnessed_revision(&home().join("brain"), lead, &w.name);
        rec.agy_touched.push(AgyTouched { witness: rec.agy_witness, rev, ..entry });
    }
    true
}

/// This turn's witnesses, now owed (T-1410): moved onto the seat's durable
/// pending list, each replacing an older witness of its file there. The
/// list holds [`mesimon_core::board::AGY_PENDING_MAX`]; an owed entry is
/// never let go to make room, so what does not fit stays on `agy_touched`
/// for a later edge. The moved entries are returned.
pub(crate) fn owe_touched(rec: &mut SessionRecord) -> Vec<AgyTouched> {
    let mut moved = Vec::new();
    let mut kept = Vec::new();
    for entry in std::mem::take(&mut rec.agy_touched) {
        if let Some(at) = rec.agy_pending.iter().position(|p| p.same_file(&entry)) {
            rec.agy_pending[at] = entry.clone();
            moved.push(entry);
        } else if rec.agy_pending.len() < mesimon_core::board::AGY_PENDING_MAX {
            rec.agy_pending.push(entry.clone());
            moved.push(entry);
        } else {
            kept.push(entry);
        }
    }
    rec.agy_touched = kept;
    moved
}

/// What a worker's read of an owed artifact found (T-1410).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgyRead {
    /// The note's body: the bounded preview with the host's paths out of it
    /// and the basename footer, within the note limit.
    Body(String),
    /// Nothing to write, now or later: the file is gone, a link, empty, or
    /// its sidecar now says it is not for the person or asks for feedback.
    Gone,
    /// Try again at the next edge: the file or its sidecar cannot be read
    /// for now (permissions, I/O), or the file holds other bytes than the
    /// write this read is for (its revision moved since the witness).
    Retry,
}

/// An owed artifact note's body (T-1410), read by a worker off the writer:
/// the file, opened from agy's home by descriptor with no link followed,
/// still a regular file meant for the person and asking nothing (a sidecar
/// is read again: missing is the witness's word, unreadable is a retry),
/// its bounded preview with every host path out of it (`roots` written
/// relative, any other as its last component) and the basename footer.
/// `witnessed` is the file's revision the witness bound (empty: none was
/// sampled); a file at another revision is not that write's bytes.
pub(crate) fn touched_note(
    brain: &Path,
    lead: &str,
    name: &str,
    witnessed: &str,
    roots: &[String],
) -> AgyRead {
    use mesimon_core::{artifact, board::NOTE_MAX_BYTES};
    use rustix::io::Errno;
    let file = match open_artifact(brain, lead, name) {
        Ok(file) => file,
        Err(Errno::NOENT | Errno::LOOP | Errno::NOTDIR | Errno::INVAL) => return AgyRead::Gone,
        Err(_) => return AgyRead::Retry,
    };
    // The bytes are the witness's only at the revision it bound, checked
    // before the read and again after it against that revision itself. A
    // witness with none (its sample failed, or an older build's entry) has
    // nothing to check against, and publishes only on fresh evidence: a
    // sidecar that says, now, that the file is meant for the person.
    let stamp = if witnessed.is_empty() {
        // Unbound: the revision the sidecar is about to vouch for, sampled
        // first, is the one the read is held to.
        match revision(&file) {
            Some(now) => now,
            None => return AgyRead::Retry,
        }
    } else if revision(&file).as_deref() == Some(witnessed) {
        witnessed.to_owned()
    } else {
        return AgyRead::Retry;
    };
    match sidecar_read(brain, lead, name) {
        Sidecar::Unreadable => return AgyRead::Retry,
        Sidecar::Meta(meta) if classify(&meta) != Class::Public => return AgyRead::Gone,
        Sidecar::Missing if witnessed.is_empty() => return AgyRead::Gone,
        Sidecar::Meta(_) | Sidecar::Missing => {}
    }
    #[cfg(test)]
    BEFORE_READ.with(|hook| {
        if let Some(hook) = hook.borrow_mut().as_mut() {
            hook();
        }
    });
    let read = (|| {
        if revision(&file)? != stamp {
            return None;
        }
        let size = file.metadata().ok()?.len();
        let mut head = Vec::new();
        let footer = artifact::agy_footer(name);
        let cap = NOTE_MAX_BYTES - footer.len();
        (&file).take(cap as u64 + 4).read_to_end(&mut head).ok()?;
        (revision(&file)? == stamp).then(|| (lossy_preview_within(&head, size, cap), footer))
    })();
    let Some((preview, footer)) = read else { return AgyRead::Retry };
    let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
    let preview = artifact::redact_host_paths(&preview, &roots);
    if preview.trim().is_empty() {
        return AgyRead::Gone;
    }
    let mut body = preview.trim_end().to_owned();
    body.push_str(&footer);
    AgyRead::Body(body)
}

#[cfg(test)]
std::thread_local! {
    /// A test's step between `touched_note`'s first revision check and its
    /// read (T-1410): an edit made there must not be read as the witness's.
    pub(super) static BEFORE_READ: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

/// The most a private copy for the opener holds.
const COPY_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// A trusted folder, opened by its canonical path: the one place a link is
/// followed, the folder's own location (agy's home, the board's state dir).
fn trusted(dir: &Path) -> Option<rustix::fd::OwnedFd> {
    open(dir.canonicalize().ok()?, FLAGS | OFlags::DIRECTORY, Mode::empty()).ok()
}

/// A child folder of `parent`, made 0700 when absent, opened with no link
/// followed: a link planted where it should be is refused, never followed.
fn private_dir(parent: &impl rustix::fd::AsFd, name: &str) -> std::io::Result<rustix::fd::OwnedFd> {
    match rustix::fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => {}
        Err(e) => return Err(e.into()),
    }
    Ok(openat(parent, name, FLAGS | OFlags::DIRECTORY, Mode::empty())?)
}

/// A private, read-only copy of an agy artifact for the system's opener
/// (T-1410). The source is the file this conversation's folder holds, walked
/// from agy's home by descriptor with no link followed (`brain`, the
/// conversation, the file), and read from that descriptor alone. The copy
/// is made the same way under `dest` (the board's state dir's `open/`):
/// `open/` and `open/<lead>/` are made or opened from the state dir's
/// descriptor with no link followed, and the copy is written there under a
/// fresh name, set 0400 and renamed over `<name>` in that folder. The
/// opener gets the copy, so nothing swapped in after the check reaches it.
pub fn private_copy(brain: &Path, lead: &str, name: &str, dest: &Path) -> Result<PathBuf, String> {
    use mesimon_core::artifact;
    use std::io::Write;
    if !artifact::valid_lead(lead) || !artifact::valid_md_name(name) {
        return Err("not an agy artifact".into());
    }
    let source = conversation(brain, lead)
        .and_then(|dir| regular(&dir, name))
        .ok_or_else(|| format!("{name} is gone"))?;
    if source.metadata().map_err(|e| e.to_string())?.len() > COPY_MAX_BYTES {
        return Err(format!("{name} is too large to open"));
    }
    let fail = |e: std::io::Error| format!("could not make a copy: {e}");
    let (Some(state), Some(open_name)) = (dest.parent(), dest.file_name().and_then(|n| n.to_str()))
    else {
        return Err("could not make a copy".into());
    };
    let state_path = state.canonicalize().map_err(fail)?;
    let state = trusted(&state_path).ok_or_else(|| "could not make a copy".to_string())?;
    let folder = private_dir(&private_dir(&state, open_name).map_err(fail)?, lead).map_err(fail)?;
    let tmp = format!(".{}.tmp", uuid::Uuid::new_v4().simple());
    let made = (|| -> std::io::Result<()> {
        let fd = openat(
            &folder,
            &tmp,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?;
        let mut out = File::from(fd);
        let copied = std::io::copy(&mut (&source).take(COPY_MAX_BYTES + 1), &mut out)?;
        if copied > COPY_MAX_BYTES {
            return Err(std::io::Error::other("too large"));
        }
        out.flush()?;
        rustix::fs::fchmod(&out, Mode::from_raw_mode(0o400))?;
        rustix::fs::renameat(&folder, tmp.as_str(), &folder, name)?;
        Ok(())
    })();
    if let Err(e) = made {
        let _ = rustix::fs::unlinkat(&folder, tmp.as_str(), rustix::fs::AtFlags::empty());
        return Err(fail(e));
    }
    Ok(state_path.join(open_name).join(lead).join(name))
}

/// A conversation's folder, walked from agy's home by descriptor: `brain`
/// and the conversation are each opened from their parent with no link
/// followed, so a linked `brain` or a linked conversation reads nothing.
fn conversation(brain: &Path, lead: &str) -> Option<File> {
    let home = trusted(brain.parent()?)?;
    let brain = openat(&home, brain.file_name()?, FLAGS | OFlags::DIRECTORY, Mode::empty()).ok()?;
    Some(File::from(
        openat(brain, conversation_id(lead)?, FLAGS | OFlags::DIRECTORY, Mode::empty()).ok()?,
    ))
}

fn regular(dir: &File, name: &str) -> Option<File> {
    if !mesimon_core::attachment::valid_basename(name) {
        return None;
    }
    let file = File::from(openat(dir, name, FLAGS, Mode::empty()).ok()?);
    file.metadata().ok()?.is_file().then_some(file)
}

fn revision(file: &File) -> Option<String> {
    let m = file.metadata().ok()?;
    Some(format!(
        "{}-{}-{}-{}-{}-{}-{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    ))
}

/// The ticket note text saved for an artifact's UTF-8 Markdown: cell-scrubbed
/// and bounded to [`mesimon_core::board::NOTE_MAX_BYTES`] with a truncation
/// footer when cut, while the dialog projection keeps the full Markdown for
/// `get_ticket` and `phone_dialog` just like Claude's `ExitPlanMode`.
pub(crate) fn plan_note_body(raw: &str) -> String {
    lossy_preview(raw.as_bytes(), raw.len() as u64)
}

/// The note preview of an artifact's first bytes: a character cut by the
/// cap is dropped whole, other invalid UTF-8 is replaced.
fn lossy_preview(bytes: &[u8], total_size: u64) -> String {
    lossy_preview_within(bytes, total_size, mesimon_core::board::NOTE_MAX_BYTES)
}

/// [`lossy_preview`] within `cap` bytes, the truncation footer included.
fn lossy_preview_within(bytes: &[u8], total_size: u64, cap: usize) -> String {
    use mesimon_core::{board::sanitize_note, text::cap_bytes};
    let mut slice = &bytes[..bytes.len().min(cap)];
    if total_size > slice.len() as u64 {
        if let Err(err) = std::str::from_utf8(slice) {
            if err.error_len().is_none() {
                slice = &slice[..err.valid_up_to()];
            }
        }
    }
    let mut text = sanitize_note(&String::from_utf8_lossy(slice));
    if total_size > cap as u64 {
        let marker = format!("\n\n[Preview truncated · full artifact: {total_size} bytes]");
        text.truncate(cap_bytes(&text, cap - marker.len()).len());
        text.push_str(&marker);
    }
    text.truncate(cap_bytes(&text, cap).len());
    text
}

/// Read the bounded ticket note preview (`Some(note)`) alongside full UTF-8
/// Markdown when eligible for board/crown decision (`Some(markdown)`). Oversized
/// (`> ARTIFACT_MAX_BYTES`) or invalid-UTF-8 revisions still update the bounded
/// preview so a stale v1 `plan_note` never remains on the ticket, while
/// withholding decision eligibility (`None` markdown).
fn read_artifact(file: &File) -> Option<(String, Option<String>)> {
    use mesimon_core::board::NOTE_MAX_BYTES;
    let size = file.metadata().ok()?.len();
    if size > ARTIFACT_MAX_BYTES {
        let mut head = Vec::new();
        file.take(NOTE_MAX_BYTES as u64 + 4).read_to_end(&mut head).ok()?;
        let note = lossy_preview(&head, size);
        return (!note.trim().is_empty()).then_some((note, None));
    }
    let mut bytes = Vec::new();
    file.take(ARTIFACT_MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != size {
        return None;
    }
    match std::str::from_utf8(&bytes) {
        Ok(markdown) => {
            let note = plan_note_body(markdown);
            (!note.trim().is_empty()).then(|| (note, Some(markdown.to_owned())))
        }
        Err(_) => {
            let note = lossy_preview(&bytes, size);
            (!note.trim().is_empty()).then_some((note, None))
        }
    }
}

/// The prefix of an agy plan review's request id:
/// `agy-plan/<lead>/<nonce>[@<anchor>]:<stamp>/<name>`.
pub(crate) const PLAN_PREFIX: &str = "agy-plan/";

/// Whether a dialog's request id names an agy plan review.
pub(crate) fn is_plan_request(request: &str) -> bool {
    request.starts_with(PLAN_PREFIX)
}

/// The lead conversation a plan review's request id names.
pub(crate) fn plan_lead(request: &str) -> Option<&str> {
    request.strip_prefix(PLAN_PREFIX)?.split_once('/').map(|(lead, _)| lead)
}

pub(crate) fn parts(request: &str) -> Option<(&str, &str, &str)> {
    let rest = request.strip_prefix(PLAN_PREFIX)?;
    let (lead, rest) = rest.split_once('/')?;
    let (version, name) = rest.split_once('/')?;
    let (_, stamp) = version.split_once(':')?;
    mesimon_core::attachment::valid_basename(name).then_some((lead, stamp, name))
}

fn transcript_anchor(request: &str) -> Option<super::history::TranscriptAnchor> {
    let rest = request.strip_prefix(PLAN_PREFIX)?;
    let (_, rest) = rest.split_once('/')?;
    let (version, _) = rest.split_once('/')?;
    let (head, _) = version.split_once(':')?;
    let (_, encoded) = head.split_once('@')?;
    super::history::TranscriptAnchor::parse(encoded)
}

/// Recheck the actual file even when its next hook or title has not arrived.
pub(crate) fn current(rec: &SessionRecord, request: &str) -> bool {
    let Some((lead, stamp, name)) = parts(request) else { return false };
    rec.agy_review_count > 0
        && rec.agy_plan_request.as_deref() == Some(request)
        && rec.agy_conversation_id.as_deref() == Some(lead)
        && conversation(&home().join("brain"), lead)
            .and_then(|dir| regular(&dir, name))
            .and_then(|file| revision(&file))
            .as_deref()
            == Some(stamp)
}

/// A new invocation or an empty idle title retires the whole previous review.
pub(super) fn end_review(rec: &mut SessionRecord) -> bool {
    let changed = rec.agy_review_count != 0
        || rec.agy_plan_request.is_some()
        || rec.agy_parked_review.is_some();
    rec.agy_review_count = 0;
    rec.agy_plan_request = None;
    rec.agy_parked_review = None;
    rec.agy_artifact = AgyArtifact::Unseen;
    changed
}

pub(super) fn observe(
    rec: &mut SessionRecord,
    count: u64,
    brain: &Path,
    result: &mut HookObservation,
) {
    // The first report of a review nothing witnessed (T-2070): agy's own
    // files may still name it. A plan note already kept is matched, never
    // written over, as at a parked review's wake.
    if count == 1
        && rec.agy_review_count == 0
        && rec.agy_artifact == AgyArtifact::Unseen
        && rec.agy_plan_request.is_none()
        && rec.agy_parked_review.is_none()
        && !rec.agy_tray.iter().any(|t| Some(&t.lead) == rec.agy_conversation_id.as_ref())
    {
        if let Unwitnessed::Open(name) = unwitnessed(rec, brain) {
            rec.agy_artifact = AgyArtifact::Named(name);
            result.agy_candidate_recovered = rec.plan_note.is_some();
            result.metadata_changed = true;
        }
    }
    result.metadata_changed |= rec.agy_review_count != count;
    rec.agy_review_count = count;
    result.signal = Some(Signal::Attention { reason: Reason::Plan });
    if count != 1 {
        rec.agy_artifact = AgyArtifact::PaneOnly;
    }
    // A wake's first report of the review it was parked on (T-1593): bound
    // again only where the parked request still proves the same open review.
    // Taken either way, so one report decides it.
    if let Some(parked) = rec.agy_parked_review.take() {
        result.metadata_changed = true;
        if count == 1 && rec.agy_artifact == AgyArtifact::Unseen {
            if let Some((name, _, _)) = still_open(rec, &parked, brain) {
                rec.agy_artifact = AgyArtifact::Named(name);
                result.agy_candidate_recovered = true;
            }
        }
    }
    let candidate = (|| {
        let lead = rec.agy_conversation_id.as_deref()?;
        let AgyArtifact::Named(name) = &rec.agy_artifact else { return None };
        let file = regular(&conversation(brain, lead)?, name)?;
        let stamp = revision(&file)?;
        let (note, markdown) = read_artifact(&file)?;
        if revision(&file)? != stamp {
            return None;
        }
        result.plan = Some(note);
        let markdown = markdown?;
        let old = rec
            .agy_plan_request
            .as_ref()
            .filter(|r| parts(r) == Some((lead, stamp.as_str(), name.as_str())));
        let request = old.cloned().unwrap_or_else(|| {
            let nonce = uuid::Uuid::new_v4();
            let anchor = rec
                .transcript_path
                .as_deref()
                .and_then(|p| super::history::TranscriptAnchor::capture(Path::new(p)));
            match anchor {
                Some(a) => format!("{PLAN_PREFIX}{lead}/{nonce}@{}:{stamp}/{name}", a.encode()),
                None => format!("{PLAN_PREFIX}{lead}/{nonce}:{stamp}/{name}"),
            }
        });
        Some((request, markdown))
    })();
    result.agy_candidate = candidate;
}

/// Rebuild a persisted single-artifact review across daemon restart when the
/// bound file's inode revision is unchanged, no sibling feedback sidecar
/// exists, and the conversation transcript proves no intervening decision.
pub(crate) fn recover(rec: &SessionRecord, brain: &Path) -> Option<(String, String, String)> {
    if !rec.on_plan_dialog() || rec.agy_review_count != 1 {
        return None;
    }
    still_open(rec, rec.agy_plan_request.as_deref()?, brain)
}

/// Whether `request` still names the seat's one open review (T-1593): the
/// conversation's own file at the request's inode revision, read whole as a
/// decision, no other feedback sidecar beside it and its own still asking,
/// and the transcript after the request's anchor holding no decision, no
/// prompt and no other plan. `(name, markdown, note)` when it does.
fn still_open(
    rec: &SessionRecord,
    request: &str,
    brain: &Path,
) -> Option<(String, String, String)> {
    let (lead, stamp, name) = parts(request)?;
    let tp = Path::new(rec.transcript_path.as_deref()?);
    if rec.agy_conversation_id.as_deref() != Some(lead) {
        return None;
    }
    let dir = conversation(brain, lead)?;
    let file = regular(&dir, name)?;
    if revision(&file).as_deref() != Some(stamp) {
        return None;
    }
    let (note, Some(markdown)) = read_artifact(&file)? else {
        return None;
    };
    if revision(&file).as_deref() != Some(stamp) {
        return None;
    }
    let entries_dir = conversation(brain, lead)?;
    let Ok(entries) = rustix::fs::Dir::read_from(&entries_dir) else { return None };
    let own_sidecar = format!("{name}.metadata.json");
    for entry in entries.flatten() {
        let Ok(file_name) = entry.file_name().to_str() else { continue };
        let Some(stem) = file_name.strip_suffix(".md.metadata.json") else { continue };
        let candidate = format!("{stem}.md");
        if file_name == own_sidecar {
            if !sidecar_requests_feedback(brain, lead, name) {
                return None;
            }
        } else if sidecar_requests_feedback(brain, lead, &candidate) {
            return None;
        }
    }
    if !super::history::review_still_open(tp, name, transcript_anchor(request)) {
        return None;
    }
    Some((name.into(), markdown, note))
}

pub(crate) const IN_PANE: &str = "review in agy's pane";

pub(crate) fn receipt(input: &str) -> Option<(bool, &str)> {
    let input = input.trim_end_matches(['\r', '\n']);
    input
        .strip_prefix("[Approved] ")
        .map(|name| (true, name))
        .or_else(|| input.strip_prefix("[Rejected] ").map(|name| (false, name)))
}
