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

fn metadata_requests_feedback(meta: &Value) -> bool {
    let user_facing = meta["userFacing"] == true || meta["UserFacing"] == true;
    let feedback = meta["requestFeedback"] == true || meta["RequestFeedback"] == true;
    user_facing && feedback
}

fn sidecar_requests_feedback(brain: &Path, lead: &str, name: &str) -> bool {
    let sidecar_name = format!("{name}.metadata.json");
    let Some(dir) = conversation(brain, lead) else { return false };
    let Some(file) = regular(&dir, &sidecar_name) else { return false };
    if file.metadata().ok().is_none_or(|m| m.len() > SIDECAR_MAX_BYTES) {
        return false;
    }
    let mut bytes = Vec::new();
    if file.take(SIDECAR_MAX_BYTES + 1).read_to_end(&mut bytes).is_err()
        || bytes.len() as u64 > SIDECAR_MAX_BYTES
    {
        return false;
    }
    let Ok(meta) = serde_json::from_slice::<Value>(&bytes) else { return false };
    metadata_requests_feedback(&meta)
}

/// Bind a user-facing feedback request to a Markdown file directly in the lead's
/// artifact directory. The tool's inline content is never the plan note.
pub(super) fn written(frame: &HookFrame, record: &SessionRecord) -> Option<String> {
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
    let requests_feedback = if metadata.is_object() {
        metadata_requests_feedback(metadata)
    } else {
        sidecar_requests_feedback(&brain, lead, name)
    };
    requests_feedback.then(|| name.into())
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
    use mesimon_core::{
        board::{sanitize_note, NOTE_MAX_BYTES},
        text::cap_bytes,
    };
    let size = raw.len();
    let mut text = sanitize_note(cap_bytes(raw, NOTE_MAX_BYTES));
    if size > NOTE_MAX_BYTES {
        let marker = format!("\n\n[Preview truncated · full artifact: {size} bytes]");
        text.truncate(cap_bytes(&text, NOTE_MAX_BYTES - marker.len()).len());
        text.push_str(&marker);
    }
    text
}

fn read_markdown(file: &File) -> Option<(String, String)> {
    let size = file.metadata().ok()?.len();
    if size > ARTIFACT_MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(ARTIFACT_MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != size {
        return None;
    }
    let markdown = std::str::from_utf8(&bytes).ok()?.to_owned();
    let note = plan_note_body(&markdown);
    (!note.trim().is_empty()).then_some((markdown, note))
}

pub(crate) fn parts(request: &str) -> Option<(&str, &str, &str)> {
    let rest = request.strip_prefix("agy-plan/")?;
    let (lead, rest) = rest.split_once('/')?;
    let (version, name) = rest.split_once('/')?;
    let (_, stamp) = version.split_once(':')?;
    mesimon_core::attachment::valid_basename(name).then_some((lead, stamp, name))
}

fn transcript_offset(request: &str) -> Option<u64> {
    let rest = request.strip_prefix("agy-plan/")?;
    let (_, rest) = rest.split_once('/')?;
    let (version, _) = rest.split_once('/')?;
    let (head, _) = version.split_once(':')?;
    let (_, offset) = head.split_once('@')?;
    offset.parse().ok()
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
        let (markdown, note) = read_markdown(&file)?;
        if revision(&file)? != stamp {
            return None;
        }
        result.plan = Some(note);
        let old = rec
            .agy_plan_request
            .as_ref()
            .filter(|r| parts(r) == Some((lead, stamp.as_str(), name.as_str())));
        let request = old.cloned().unwrap_or_else(|| {
            let nonce = uuid::Uuid::new_v4();
            let transcript_at = rec
                .transcript_path
                .as_deref()
                .and_then(|p| std::fs::metadata(p).ok())
                .filter(|m| m.is_file())
                .map(|m| m.len());
            match transcript_at {
                Some(at) => format!("agy-plan/{lead}/{nonce}@{at}:{stamp}/{name}"),
                None => format!("agy-plan/{lead}/{nonce}:{stamp}/{name}"),
            }
        });
        Some((request, markdown))
    })();
    result.agy_candidate = candidate;
}

/// Rebuild a persisted single-artifact review across daemon restart when the
/// bound file's inode revision is unchanged, no sibling feedback sidecar
/// exists, and the conversation transcript shows no intervening decision.
pub(crate) fn recover(rec: &SessionRecord, brain: &Path) -> Option<(String, String, String)> {
    if !rec.on_plan_dialog() || rec.agy_review_count != 1 {
        return None;
    }
    let request = rec.agy_plan_request.as_deref()?;
    let (lead, stamp, name) = parts(request)?;
    let transcript_at = transcript_offset(request);
    if rec.agy_conversation_id.as_deref() != Some(lead) {
        return None;
    }
    let dir = conversation(brain, lead)?;
    let file = regular(&dir, name)?;
    if revision(&file).as_deref() != Some(stamp) {
        return None;
    }
    let (markdown, note) = read_markdown(&file)?;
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
    if let Some(tp) = rec.transcript_path.as_deref() {
        if !super::history::review_still_open(Path::new(tp), name, transcript_at) {
            return None;
        }
    } else if transcript_at.is_some() {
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
