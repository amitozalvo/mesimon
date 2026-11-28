//! agy's artifact panel identifies entries by filename. A decision also binds
//! the inode revision read for the card and a fresh projection nonce.
use super::*;
use rustix::fs::{open, openat, Mode, OFlags};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;

const FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);

const SIDECAR_MAX_BYTES: u64 = 64 * 1024;
const ARTIFACT_MAX_BYTES: u64 = crate::ingest::HOOK_FRAME_MAX_BYTES;

fn metadata_user_facing(meta: &Value) -> bool {
    meta["userFacing"] == true || meta["UserFacing"] == true
}

fn metadata_requests_feedback(meta: &Value) -> bool {
    let feedback = meta["requestFeedback"] == true || meta["RequestFeedback"] == true;
    metadata_user_facing(meta) && feedback
}

/// The artifact's `<name>.metadata.json` beside it, read within
/// [`SIDECAR_MAX_BYTES`]; `None` when absent, oversized or not JSON.
fn sidecar(brain: &Path, lead: &str, name: &str) -> Option<Value> {
    let sidecar_name = format!("{name}.metadata.json");
    let dir = conversation(brain, lead)?;
    let file = regular(&dir, &sidecar_name)?;
    if file.metadata().ok().is_none_or(|m| m.len() > SIDECAR_MAX_BYTES) {
        return None;
    }
    let mut bytes = Vec::new();
    if file.take(SIDECAR_MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > SIDECAR_MAX_BYTES
    {
        return None;
    }
    serde_json::from_slice::<Value>(&bytes).ok()
}

fn sidecar_requests_feedback(brain: &Path, lead: &str, name: &str) -> bool {
    sidecar(brain, lead, name).is_some_and(|meta| metadata_requests_feedback(&meta))
}

/// A Markdown artifact a hook saw written, one agy marks as meant for the
/// person (T-1410), and whether it also asks for feedback, which makes it
/// the plan the board reviews.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Witness {
    pub name: String,
    pub feedback: bool,
}

/// A user-facing Markdown file written directly in the lead's artifact
/// directory, with whether it asks for feedback: one asking for feedback is
/// the plan the board reviews, and the tool's inline content is never the
/// plan note. Nothing else is witnessed:
/// another conversation's folder, a subfolder, a name that is not one path
/// component, a failed write, a file with no metadata saying it is meant
/// for the person.
pub(super) fn witnessed(frame: &HookFrame, record: &SessionRecord) -> Option<Witness> {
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
        || !name.ends_with(".md")
        || !super::same_folder(parent, dir)
        || !super::same_folder(dir, &expected)
    {
        return None;
    }
    let metadata = &args["ArtifactMetadata"];
    let meta =
        if metadata.is_object() { Some(metadata.clone()) } else { sidecar(&brain, lead, name) };
    let meta = meta.filter(metadata_user_facing)?;
    Some(Witness { name: name.into(), feedback: metadata_requests_feedback(&meta) })
}

/// An owed artifact note's body (T-1410), read by a worker off the writer:
/// the file, opened without following a link from the brain folder down,
/// still a regular file meant for the person (a sidecar that now says
/// otherwise withdraws it), its bounded preview and the basename footer,
/// within the note limit. `None` when anything fails or the file changed
/// while it was read; the next write of it owes the note again.
pub(crate) fn touched_note(brain: &Path, lead: &str, name: &str) -> Option<String> {
    use mesimon_core::{artifact, board::NOTE_MAX_BYTES};
    if !artifact::valid_lead(lead) || !artifact::valid_md_name(name) {
        return None;
    }
    let file = regular(&conversation(brain, lead)?, name)?;
    if sidecar(brain, lead, name).is_some_and(|meta| !metadata_user_facing(&meta)) {
        return None;
    }
    let stamp = revision(&file)?;
    let footer = artifact::agy_footer(name);
    let cap = NOTE_MAX_BYTES - footer.len();
    let size = file.metadata().ok()?.len();
    let mut head = Vec::new();
    (&file).take(cap as u64 + 4).read_to_end(&mut head).ok()?;
    if revision(&file)? != stamp {
        return None;
    }
    let preview = lossy_preview_within(&head, size, cap);
    if preview.trim().is_empty() {
        return None;
    }
    let mut body = preview.trim_end().to_owned();
    body.push_str(&footer);
    Some(body)
}

/// The most a private copy for the opener holds.
const COPY_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// A private, read-only copy of an agy artifact for the system's opener
/// (T-1410): read from the file this conversation's folder holds, opened
/// with no link followed from `brain` down, never by its path again, and
/// written under `dest` (the board's own state folder, `open/`) as
/// `<lead>/<name>`, mode 0400, replacing an older copy whole. The opener
/// gets the copy, so nothing swapped in after the check reaches it.
pub fn private_copy(brain: &Path, lead: &str, name: &str, dest: &Path) -> Result<PathBuf, String> {
    use mesimon_core::artifact;
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    if !artifact::valid_lead(lead) || !artifact::valid_md_name(name) {
        return Err("not an agy artifact".into());
    }
    let source = conversation(brain, lead)
        .and_then(|dir| regular(&dir, name))
        .ok_or_else(|| format!("{name} is gone"))?;
    if source.metadata().map_err(|e| e.to_string())?.len() > COPY_MAX_BYTES {
        return Err(format!("{name} is too large to open"));
    }
    let folder = dest.join(lead);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|e| format!("could not make a copy: {e}"))?;
    if !std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir()) {
        return Err("could not make a copy".into());
    }
    let tmp = folder.join(format!(".{}.{}.tmp", uuid::Uuid::new_v4().simple(), std::process::id()));
    let made = (|| -> std::io::Result<()> {
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc_nofollow())
            .open(&tmp)?;
        let copied = std::io::copy(&mut (&source).take(COPY_MAX_BYTES + 1), &mut out)?;
        if copied > COPY_MAX_BYTES {
            return Err(std::io::Error::other("too large"));
        }
        out.flush()?;
        out.set_permissions(std::fs::Permissions::from_mode(0o400))?;
        std::fs::rename(&tmp, folder.join(name))
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("could not make a copy: {e}"));
    }
    Ok(folder.join(name))
}

fn libc_nofollow() -> i32 {
    OFlags::NOFOLLOW.bits() as i32
}

fn conversation(brain: &Path, lead: &str) -> Option<File> {
    let brain = open(brain.canonicalize().ok()?, FLAGS | OFlags::DIRECTORY, Mode::empty()).ok()?;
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
    let changed = rec.agy_review_count != 0 || rec.agy_plan_request.is_some();
    rec.agy_review_count = 0;
    rec.agy_plan_request = None;
    rec.agy_artifact = AgyArtifact::Unseen;
    changed
}

pub(super) fn observe(
    rec: &mut SessionRecord,
    count: u64,
    brain: &Path,
    result: &mut HookObservation,
) {
    result.metadata_changed |= rec.agy_review_count != count;
    rec.agy_review_count = count;
    result.signal = Some(Signal::Attention { reason: Reason::Plan });
    if count != 1 {
        rec.agy_artifact = AgyArtifact::PaneOnly;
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
    let request = rec.agy_plan_request.as_deref()?;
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
