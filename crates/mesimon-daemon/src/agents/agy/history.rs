//! agy's transcript (T-1237): the card's words, the phone's rows. Measured
//! on agy 1.5.9.
//!
//! The file is the hooks' `transcriptPath`, `brain/<conversation>/
//! .system_generated/logs/transcript_full.jsonl` under agy's home, one line
//! per step: `step_index`, `source` (`USER_EXPLICIT`, `MODEL`, `SYSTEM`,
//! `SYSTEM_SDK`), `type` (`USER_INPUT`, `PLANNER_RESPONSE`, `GENERIC`,
//! `SYSTEM_MESSAGE`), `status`, `created_at`, `content`, and on a model's
//! reply `model`, `tool_calls [{name, args}]`, `thinking` and its tokens. A
//! person's step wraps their words in `<USER_REQUEST>`, with agy's own
//! metadata after them. `GENERIC` is a tool's output and is not shown;
//! `thinking` on a step with no `content` is agy's summarized progress note
//! (T-1536: its last `\n\n` paragraph, matching agy's live spinner).

use std::path::Path;

use mesimon_core::mesophon::{RowKind, TranscriptRow};
use serde_json::Value;

use crate::agents::transcript::{read_bytes, seal, settle, whole_lines, SEAL_BYTES};
use crate::agents::{AgentActivity, AgentPreview, PreviewRead};

/// Bounds on a cold read. Subsequent reads carry the last words forward.
const TAIL_BYTES: u64 = 64 * 1024;
const TAIL_BYTES_MAX: u64 = 1024 * 1024;

/// The person's own words in a `USER_INPUT` step: what the outer
/// `<USER_REQUEST>` envelope holds (preserving any literal `</USER_REQUEST>`
/// or `<USER_REQUEST>` mentions inside the prompt body, matching
/// `confirms_dispatch`), or the whole content where agy wrapped nothing.
pub(super) fn request(content: &str) -> Option<String> {
    let words = match content.split_once("<USER_REQUEST>") {
        Some((_, rest)) => rest.rsplit_once("</USER_REQUEST>").map_or(rest, |(inner, _)| inner),
        None if content.trim_start().starts_with('<') => return None,
        None => content,
    };
    let words = words.trim();
    (!words.is_empty()).then(|| words.to_string())
}

fn is_step(v: &Value, source: &str, kind: &str) -> bool {
    v["source"].as_str() == Some(source) && v["type"].as_str() == Some(kind)
}

fn prompt_of(v: &Value) -> Option<String> {
    is_step(v, "USER_EXPLICIT", "USER_INPUT").then(|| request(v["content"].as_str()?))?
}

/// Match the invocation's boundary even if newer rows have been appended
/// by the time the hook reader opens the file. Missing evidence leaves the
/// hook's ordinary prompt classification in place.
pub(super) fn invocation_step_is_user_input(path: &Path, index: u64) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let start = meta.len().saturating_sub(TAIL_BYTES_MAX);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(meta.len() - start).read_to_end(&mut bytes).ok()?;
    let mut lines = bytes.split(|&b| b == b'\n');
    if start > 0 {
        lines.next();
    }
    let step = lines
        .rev()
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .find(|step| step["step_index"].as_u64() == Some(index))?;
    step["source"].as_str()?;
    step["type"].as_str()?;
    Some(is_step(&step, "USER_EXPLICIT", "USER_INPUT"))
}

impl crate::askqueue::TranscriptBoundary {
    pub(crate) fn at_end(path: &Path) -> std::io::Result<Self> {
        use std::io::{Error, ErrorKind};
        use std::os::unix::fs::MetadataExt;
        let info = std::fs::metadata(path)?;
        let last_step = if info.len() == 0 {
            None
        } else {
            let tail = crate::agents::claude::tail::window_text(path, info.len(), TAIL_BYTES_MAX)
                .ok_or_else(|| Error::other("conversation history unavailable"))?;
            let last = tail
                .lines()
                .next_back()
                .and_then(|line| serde_json::from_str::<Value>(line).ok())
                .and_then(|step| step["step_index"].as_u64());
            Some(last.ok_or_else(|| {
                Error::new(ErrorKind::InvalidData, "waiting for the last native step")
            })?)
        };
        Ok(Self { device: info.dev(), inode: info.ino(), offset: info.len(), last_step })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TranscriptAnchor {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub seal: u64,
}

impl TranscriptAnchor {
    pub(crate) fn capture(path: &Path) -> Option<Self> {
        use rustix::fs::{open, Mode, OFlags};
        use std::os::unix::fs::MetadataExt;
        let flags =
            OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);
        let mut file = std::fs::File::from(open(path, flags, Mode::empty()).ok()?);
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() == 0 {
            return None;
        }
        let len = meta.len();
        let seal = prefix_seal(&mut file, len)?;
        Some(Self { dev: meta.dev(), ino: meta.ino(), len, seal })
    }

    pub(crate) fn encode(&self) -> String {
        format!("{}-{}-{}-{:016x}", self.dev, self.ino, self.len, self.seal)
    }

    pub(crate) fn parse(s: &str) -> Option<Self> {
        let mut parts = s.splitn(4, '-');
        let dev = parts.next()?.parse().ok()?;
        let ino = parts.next()?.parse().ok()?;
        let len = parts.next()?.parse().ok()?;
        let seal_hex = parts.next()?;
        if seal_hex.len() != 16 {
            return None;
        }
        let seal = u64::from_str_radix(seal_hex, 16).ok()?;
        Some(Self { dev, ino, len, seal })
    }
}

fn prefix_seal(file: &mut std::fs::File, len: u64) -> Option<u64> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Seek, SeekFrom};
    if len == 0 {
        return None;
    }
    let head_len = len.min(SEAL_BYTES) as usize;
    let mut head = vec![0u8; head_len];
    file.seek(SeekFrom::Start(0)).ok()?;
    file.read_exact(&mut head).ok()?;

    let tail_start = len.saturating_sub(SEAL_BYTES);
    let tail_len = (len - tail_start) as usize;
    let mut tail = vec![0u8; tail_len];
    file.seek(SeekFrom::Start(tail_start)).ok()?;
    file.read_exact(&mut tail).ok()?;

    let mut hash = Sha256::new();
    hash.update(len.to_le_bytes());
    hash.update(&head);
    hash.update(&tail);
    Some(u64::from_be_bytes(hash.finalize()[..8].try_into().expect("hash length")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TranscriptStamp {
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TranscriptTurn {
    /// Unreadable, half-written, malformed, a step still running, an
    /// unanswered tool call, or a prompt/tool-result written < 2 s ago.
    Open,
    /// The newest step is a completed tool-less `PLANNER_RESPONSE` dated
    /// at or after `since_ms` (floored to whole seconds, matching agy's
    /// whole-second RFC3339 `created_at` stamps).
    ClosedInGap(TranscriptStamp),
    /// Readable and well-formed, with no open tool call or fresh prompt/result.
    Settled(TranscriptStamp),
}

/// Inspect agy's transcript tail for post-restart / quota-modal state recovery.
/// Fails closed (`TranscriptTurn::Open`) whenever the file is missing,
/// non-regular, mid-write, malformed, has a non-terminal step status, or holds
/// a `PLANNER_RESPONSE` with tool calls that do not yet all have `GENERIC`
/// results after it.
pub(crate) fn recovery_turn(path: &Path, since_ms: Option<u64>, now_ms: u64) -> TranscriptTurn {
    use rustix::fs::{open, Mode, OFlags};
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::MetadataExt;

    let flags =
        OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);
    let Ok(fd) = open(path, flags, Mode::empty()) else { return TranscriptTurn::Open };
    let mut file = std::fs::File::from(fd);
    let Ok(info) = file.metadata() else { return TranscriptTurn::Open };
    if !info.is_file() {
        return TranscriptTurn::Open;
    }
    let stamp = TranscriptStamp { dev: info.dev(), ino: info.ino(), len: info.len() };
    if info.len() == 0 {
        return TranscriptTurn::Settled(stamp);
    }
    for window in [TAIL_BYTES, TAIL_BYTES_MAX] {
        let start = info.len().saturating_sub(window);
        if file.seek(SeekFrom::Start(start)).is_err() {
            return TranscriptTurn::Open;
        }
        let want = info.len() - start;
        let mut buf = Vec::new();
        if (&mut file).take(want + 1).read_to_end(&mut buf).is_err() || buf.len() as u64 != want {
            return TranscriptTurn::Open;
        }
        if !buf.ends_with(b"\n") {
            return TranscriptTurn::Open;
        }
        let (tail, _) = whole_lines(&buf, start > 0);
        let mut generic_results = 0usize;
        let mut saw_after_reply = false;
        let mut newest_wait_ms: Option<Option<u64>> = None;
        for line in tail.lines().rev().filter(|l| !l.trim().is_empty()) {
            let Ok(step) = serde_json::from_str::<Value>(line) else {
                return TranscriptTurn::Open;
            };
            let Some(status) = step["status"].as_str() else {
                return TranscriptTurn::Open;
            };
            if !matches!(status, "DONE" | "ERROR" | "CANCELED" | "CANCELLED" | "CLEARED") {
                return TranscriptTurn::Open;
            }
            if is_step(&step, "SYSTEM", "SYSTEM_MESSAGE")
                || is_step(&step, "SYSTEM_SDK", "SYSTEM_MESSAGE")
            {
                saw_after_reply = true;
                continue;
            }
            if is_step(&step, "MODEL", "GENERIC") {
                generic_results += 1;
                if newest_wait_ms.is_none() {
                    newest_wait_ms = Some(step_ms(&step));
                }
                continue;
            }
            if is_step(&step, "MODEL", "PLANNER_RESPONSE") {
                let calls = calls_of(&step).len();
                if calls > 0 {
                    if status == "DONE" && generic_results < calls {
                        return TranscriptTurn::Open;
                    }
                    if newest_wait_ms
                        .flatten()
                        .is_some_and(|at| now_ms < at.saturating_add(2_000))
                    {
                        return TranscriptTurn::Open;
                    }
                    return TranscriptTurn::Settled(stamp);
                }
                if !saw_after_reply && generic_results == 0 && status == "DONE" {
                    if let (Some(at), Some(since)) = (step_ms(&step), since_ms) {
                        if at >= (since / 1_000) * 1_000 {
                            return TranscriptTurn::ClosedInGap(stamp);
                        }
                    }
                    return TranscriptTurn::Settled(stamp);
                }
                if newest_wait_ms.flatten().is_some_and(|at| now_ms < at.saturating_add(2_000)) {
                    return TranscriptTurn::Open;
                }
                return TranscriptTurn::Settled(stamp);
            }
            if is_step(&step, "USER_EXPLICIT", "USER_INPUT") {
                if step_ms(&step).is_some_and(|at| now_ms < at.saturating_add(2_000)) {
                    return TranscriptTurn::Open;
                }
                return TranscriptTurn::Settled(stamp);
            }
            saw_after_reply = true;
        }
        if start == 0 || window == TAIL_BYTES_MAX {
            return if generic_results > 0 {
                TranscriptTurn::Open
            } else {
                TranscriptTurn::Settled(stamp)
            };
        }
    }
    TranscriptTurn::Open
}

/// Check that an offline conversation's transcript still proves the persisted
/// single-artifact review is undecided. Fails closed when the transcript is
/// missing, empty, non-regular, replaced or rewritten at the same length, or
/// followed by any user prompt (`[Approved]`, `[Rejected]`, or plain input) or
/// sibling feedback-requesting Markdown write.
pub(crate) fn review_still_open(path: &Path, name: &str, anchor: Option<TranscriptAnchor>) -> bool {
    use rustix::fs::{open, Mode, OFlags};
    use std::io::{Read, Seek, SeekFrom};
    use std::os::unix::fs::MetadataExt;
    let flags =
        OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);
    let Ok(fd) = open(path, flags, Mode::empty()) else { return false };
    let mut file = std::fs::File::from(fd);
    let Ok(info) = file.metadata() else { return false };
    if !info.is_file() || info.len() == 0 {
        return false;
    }
    let writes_feedback_md = |call: &Value| -> Option<String> {
        let args = &call["args"];
        let file = args["Path"].as_str().or_else(|| args["TargetFile"].as_str())?;
        let base = Path::new(file).file_name().and_then(|f| f.to_str())?;
        if !base.ends_with(".md") {
            return None;
        }
        let meta = &args["ArtifactMetadata"];
        let feedback = (meta["UserFacing"] == true || meta["userFacing"] == true)
            && (meta["RequestFeedback"] == true || meta["requestFeedback"] == true);
        feedback.then(|| base.to_owned())
    };
    if let Some(anchor) = anchor {
        if anchor.len == 0
            || info.dev() != anchor.dev
            || info.ino() != anchor.ino
            || info.len() < anchor.len
            || prefix_seal(&mut file, anchor.len) != Some(anchor.seal)
        {
            return false;
        }
        if info.len() == anchor.len {
            return true;
        }
        let added = info.len() - anchor.len;
        if added > TAIL_BYTES_MAX || file.seek(SeekFrom::Start(anchor.len)).is_err() {
            return false;
        }
        let mut buf = Vec::new();
        if (&mut file).take(added + 1).read_to_end(&mut buf).is_err() || buf.len() as u64 != added {
            return false;
        }
        let Ok(appended) = std::str::from_utf8(&buf) else { return false };
        if !appended.ends_with('\n') {
            return false;
        }
        for line in appended.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(step) = serde_json::from_str::<Value>(line) else { return false };
            if is_step(&step, "USER_EXPLICIT", "USER_INPUT") {
                return false;
            }
            for call in calls_of(&step) {
                if writes_feedback_md(call).is_some_and(|other| other != name) {
                    return false;
                }
            }
        }
        return true;
    }
    let start = info.len().saturating_sub(TAIL_BYTES_MAX);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let want = info.len() - start;
    let mut buf = Vec::new();
    if (&mut file).take(want + 1).read_to_end(&mut buf).is_err() || buf.len() as u64 != want {
        return false;
    }
    let (tail, _) = whole_lines(&buf, start > 0);
    for line in tail.lines().rev().filter(|l| !l.trim().is_empty()) {
        let Ok(step) = serde_json::from_str::<Value>(line) else { return false };
        if is_step(&step, "USER_EXPLICIT", "USER_INPUT") {
            return false;
        }
        for call in calls_of(&step).iter().rev() {
            if let Some(written) = writes_feedback_md(call) {
                return written == name;
            }
        }
    }
    false
}

/// An old or duplicated hook with identical text cannot move a different
/// dispatch: only the first native user occurrence after its own boundary
/// can confirm the words. A replaced file is not evidence.
pub(crate) fn confirms_dispatch(
    path: &Path,
    boundary: Option<&crate::askqueue::TranscriptBoundary>,
    words: &str,
) -> bool {
    use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
    use std::os::unix::fs::MetadataExt;
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let Ok(meta) = file.metadata() else { return false };
    if let Some(before) = boundary {
        if (meta.dev(), meta.ino()) != (before.device, before.inode)
            || meta.len() <= before.offset
            || file.seek(SeekFrom::Start(before.offset)).is_err()
        {
            return false;
        }
    }
    let end = meta.len().saturating_sub(boundary.map_or(0, |b| b.offset));
    let reader = BufReader::new(file.take(end));
    for line in reader.lines().map_while(Result::ok) {
        let Ok(step) = serde_json::from_str::<Value>(&line) else { continue };
        if is_step(&step, "USER_EXPLICIT", "USER_INPUT") {
            let Some(index) = step["step_index"].as_u64() else { return false };
            if boundary.and_then(|b| b.last_step).is_some_and(|last| index <= last) {
                continue;
            }
            let Some(content) = step["content"].as_str() else { return false };
            if content == words {
                return true;
            }
            // The closing delimiter belongs to the provider's envelope.
            // A literal delimiter in the person's prompt is part of it.
            let Some(body) = content.strip_prefix("<USER_REQUEST>\n") else { return false };
            let request = if body.trim_end().ends_with("</ADDITIONAL_METADATA>") {
                body.rsplit_once("\n</USER_REQUEST>\n<ADDITIONAL_METADATA>").map(|(body, _)| body)
            } else {
                body.strip_suffix("\n</USER_REQUEST>")
            };
            return request == Some(words);
        }
    }
    false
}

/// A model reply's words: none for a step that only calls tools.
fn reply_of(v: &Value) -> Option<&str> {
    if !is_step(v, "MODEL", "PLANNER_RESPONSE") {
        return None;
    }
    v["content"].as_str().map(str::trim).filter(|t| !t.is_empty())
}

/// An intermediate planner step's summarized thought when it carries no reply
/// of its own (T-1536): the last non-empty paragraph separated by blank lines
/// (`\n\n` or `\r\n\r\n`), matching agy's `thinkingLiveSnippet`.
fn thought_of(v: &Value) -> Option<String> {
    if !is_step(v, "MODEL", "PLANNER_RESPONSE") || reply_of(v).is_some() {
        return None;
    }
    let mut para: Vec<&str> = v["thinking"]
        .as_str()?
        .lines()
        .rev()
        .skip_while(|l| l.trim().is_empty())
        .take_while(|l| !l.trim().is_empty())
        .map(str::trim_end)
        .collect();
    if para.is_empty() {
        return None;
    }
    para.reverse();
    para[0] = para[0].trim_start();
    Some(para.join("\n"))
}

fn calls_of(v: &Value) -> &[Value] {
    if !is_step(v, "MODEL", "PLANNER_RESPONSE") {
        return &[];
    }
    v["tool_calls"].as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn first_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

/// A board tool reached through agy's `call_mcp_tool`: its own name and
/// arguments, so `raise_hand` reads as Claude's and Codex's do.
fn mcp_call(call: &Value) -> Option<(&str, &Value)> {
    (call["name"].as_str()? == "call_mcp_tool").then_some(())?;
    Some((call["args"]["ToolName"].as_str()?, &call["args"]["Arguments"]))
}

/// One tool call on one line: the summary agy's model wrote for it, else
/// the tool and what it is pointed at, a path by its leaf.
pub(super) fn tool_label(call: &Value) -> String {
    let args = &call["args"];
    let field = |k: &str| args[k].as_str().and_then(first_line);
    // A raise is its tool's name (T-1884), never a summary of its arguments.
    if let Some((tool, _)) =
        mcp_call(call).filter(|(t, _)| mesimon_core::mesophon::is_raise_hand(t))
    {
        return tool.to_string();
    }
    if let Some(summary) = field("toolSummary") {
        return summary.to_string();
    }
    if let Some((tool, _)) = mcp_call(call) {
        return tool.to_string();
    }
    let name = call["name"].as_str().unwrap_or("tool");
    for key in ["Path", "AbsolutePath", "TargetFile", "File"] {
        if let Some(p) = field(key) {
            return format!("{name} {}", p.rsplit('/').next().unwrap_or(p));
        }
    }
    let what = field("CommandLine")
        .or_else(|| field("Query"))
        .or_else(|| args.as_object().and_then(|o| o.values().find_map(Value::as_str)));
    what.and_then(first_line).map_or(name.to_string(), |w| format!("{name} {w}"))
}

fn step_ms(v: &Value) -> Option<u64> {
    v["created_at"].as_str().and_then(mesimon_core::adopt::iso_ms)
}

/// A step's key for the spoke mark: its place and its time, which a later
/// step never repeats in one conversation.
fn step_key(v: &Value) -> u64 {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(v["step_index"].as_u64().unwrap_or(0).to_le_bytes());
    hash.update(v["created_at"].as_str().unwrap_or_default().as_bytes());
    u64::from_le_bytes(hash.finalize()[..8].try_into().expect("hash length"))
}

/// Walk `text`'s steps from the newest: the newest tool call is what the
/// agent is doing, and the walk ends at its newest words, intermediate
/// thought summary, or the person's prompt, whichever is later.
fn walk(text: &str) -> AgentPreview {
    let mut out = AgentPreview::default();
    for line in text.lines().rev() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if out.activity.is_none() {
            if let Some(call) = calls_of(&v).last() {
                out.activity = Some(AgentActivity::Tool(tool_label(call)));
                out.step = mesimon_core::step::of_agy_call(call);
            }
        }
        if let Some(words) = reply_of(&v) {
            out.text = Some(words.to_string());
            out.reply_key = Some(step_key(&v));
            out.said_ms = step_ms(&v);
            return out;
        }
        if let Some(words) = thought_of(&v) {
            out.text = Some(words);
            out.said_ms = step_ms(&v);
            out.thought = true;
            return out;
        }
        if let Some(words) = prompt_of(&v) {
            out.text = Some(format!("> {words}"));
            out.said_ms = step_ms(&v);
            out.activity.get_or_insert(AgentActivity::Thinking);
            return out;
        }
    }
    out
}

/// The card's words: the newest reply, else an intermediate thought summary,
/// else the person's prompt marked as theirs. `None` when the file cannot be read.
pub(super) fn preview(path: &Path) -> Option<AgentPreview> {
    preview_after(path, None).map(|read| read.preview)
}

/// A warm read starts at the last whole step. A seal detects rewrites and
/// a partial appended step is picked up again once its newline arrives.
pub(super) fn preview_after(path: &Path, prior: Option<&PreviewRead>) -> Option<PreviewRead> {
    let len = std::fs::metadata(path).ok()?.len();
    if let Some((prior, mark)) =
        prior.and_then(|p| Some((p, p.settled?))).filter(|(_, mark)| mark.at <= len)
    {
        let from = mark.at.saturating_sub(SEAL_BYTES);
        let buf = read_bytes(path, from, len)?;
        let (sealed, appended) = buf.split_at_checked((mark.at - from) as usize)?;
        if seal(sealed) == mark.seal {
            let (text, whole) = whole_lines(appended, false);
            let mut preview = walk(&text);
            if preview.text.is_none() {
                preview = AgentPreview {
                    step: if preview.activity.is_some() {
                        preview.step
                    } else {
                        prior.preview.step
                    },
                    activity: preview.activity.or_else(|| prior.preview.activity.clone()),
                    ..prior.preview.clone()
                };
            }
            let at = mark.at + whole;
            return Some(PreviewRead { preview, settled: Some(settle(&buf, from, at)) });
        }
    }
    for window in [TAIL_BYTES, TAIL_BYTES_MAX] {
        let from = len.saturating_sub(window);
        let buf = read_bytes(path, from, len)?;
        let (text, whole) = whole_lines(&buf, from > 0);
        let preview = walk(&text);
        if preview.text.is_some() || from == 0 || window == TAIL_BYTES_MAX {
            let at = from + whole;
            return Some(PreviewRead { preview, settled: Some(settle(&buf, from, at)) });
        }
    }
    None
}

/// Local evidence for the page, including receipts with no visible row.
#[derive(Clone, Debug)]
pub enum NativeHandRecord {
    Call { step: usize },
    Receipt { step: usize, id: String, revision: u64 },
}

pub fn native_hand_record(value: &Value) -> Option<NativeHandRecord> {
    let step = usize::try_from(value["step_index"].as_u64()?).ok()?;
    if let Some((id, revision)) = hand_receipt(value) {
        return Some(NativeHandRecord::Receipt { step, id, revision });
    }
    // A saved step alone cannot distinguish several calls on that step.
    let [call] = calls_of(value) else { return None };
    hand_arguments(call)?;
    Some(NativeHandRecord::Call { step })
}

fn hand_arguments(call: &Value) -> Option<&Value> {
    let (tool, args) = mcp_call(call)?;
    (call["args"]["ServerName"] == "mesimon" && mesimon_core::mesophon::is_raise_hand(tool))
        .then_some(args)
}

/// The receipt that establishes an occurrence. Earlier logs omit status;
/// current receipts distinguish openings from edits and duplicate raises.
pub fn hand_receipt(step: &Value) -> Option<(String, u64)> {
    if !is_step(step, "MODEL", "GENERIC") || step["status"] != "DONE" {
        return None;
    }
    step["content"]
        .as_str()?
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .find_map(|r| {
            (r["route"] == "person"
                && (r.get("status").is_none()
                    || matches!(r["status"].as_str(), Some("opened" | "renewed"))))
            .then(|| Some((r["id"].as_str()?.to_owned(), r["revision"].as_u64()?)))?
        })
}

/// Identify this conversation's submitted call. Step indices are agy's own;
/// the board clock alone cannot distinguish two calls in the same second.
pub(crate) fn locate_ask(
    path: &Path,
    hand: &mesimon_core::person_hand::OpenHand,
) -> Option<mesimon_core::person_hand::Occurrence> {
    let len = path.metadata().ok()?.len();
    let text = crate::agents::claude::tail::window_text(path, len, TAIL_BYTES_MAX)?;
    let mut previous_reply = None;
    let mut pending = std::collections::HashMap::new();
    for step in text.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        let Some(index) = step["step_index"].as_u64() else { continue };
        if let Some(location) = pending.remove(&index) {
            if hand_receipt(&step).is_some_and(|(id, rev)| id == hand.id && rev == hand.revision) {
                return Some(location);
            }
        }
        if is_step(&step, "USER_EXPLICIT", "USER_INPUT") {
            previous_reply = None;
        }
        if !is_step(&step, "MODEL", "PLANNER_RESPONSE") {
            continue;
        }
        if step["content"].as_str().is_some_and(|words| !words.trim().is_empty()) {
            previous_reply = Some(index as usize);
        }
        for (n, call) in calls_of(&step).iter().enumerate() {
            let Some(args) = hand_arguments(call) else { continue };
            if args["reason"] == hand.reason
                && if hand.revision == 1 {
                    args["id"].is_null()
                        && step_ms(&step).is_some_and(|ms| ms.abs_diff(hand.at_ms) < 60_000)
                } else {
                    args["id"] == hand.id && args["revision"].as_u64() == Some(hand.revision - 1)
                }
            {
                pending.insert(
                    index + 1 + n as u64,
                    mesimon_core::person_hand::Occurrence {
                        conversation: hand.conversation.clone(),
                        step_index: index as usize,
                        reply_step_index: previous_reply,
                    },
                );
            }
        }
    }
    None
}

/// Chat folds a "Write <file>" label into its count of written files. A
/// model can give that summary to a command as well as a file tool.
fn write_label(call: &Value, label: &str) -> bool {
    let name =
        label.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))).next();
    matches!(call["name"].as_str(), Some("write_to_file" | "write_file")) || name == Some("Write")
}

/// agy gives each call in a planner step its own following GENERIC step.
/// Emit a write at its successful result's offset, so an incremental page
/// beginning after the call still adds it exactly once. Use step indices
/// because interrupted calls can leave holes in the transcript.
fn completed_write(path: &Path, at: u64, result: &Value) -> Option<TranscriptRow> {
    let result_index = result["step_index"].as_u64()?;
    for window in [4096, TAIL_BYTES, TAIL_BYTES_MAX] {
        let text = crate::agents::claude::tail::window_text(path, at, window)?;
        for line in text.lines().rev() {
            let step: Value = serde_json::from_str(line).ok()?;
            if is_step(&step, "MODEL", "GENERIC") {
                continue;
            }
            let index = result_index.checked_sub(step["step_index"].as_u64()?)?.checked_sub(1)?;
            let call = calls_of(&step).get(usize::try_from(index).ok()?)?;
            let label = tool_label(call);
            return if write_label(call, &label) {
                TranscriptRow::tool(at, &label, step_ms(result))
            } else {
                None
            };
        }
        if window >= at {
            break;
        }
    }
    None
}

/// What one step shows on a phone (T-626): the person's words, the
/// agent's (or its summarized thought on an intermediate tool-calling step,
/// T-1536), and a line per tool call. Tool output and injected system
/// messages are not rows.
pub(super) fn rows(path: &Path, at: u64, v: &Value) -> Vec<TranscriptRow> {
    if is_step(v, "MODEL", "GENERIC") && v["status"] == "DONE" {
        return completed_write(path, at, v).into_iter().collect();
    }
    let ms = step_ms(v);
    if let Some(words) = prompt_of(v) {
        return TranscriptRow::new(at, RowKind::Prompt, &words, ms).into_iter().collect();
    }
    let mut out: Vec<TranscriptRow> = Vec::new();
    if let Some(words) = reply_of(v) {
        out.extend(TranscriptRow::new(at, RowKind::Reply, words, ms));
    } else if let Some(words) = thought_of(v) {
        out.extend(TranscriptRow::new(at, RowKind::Thought, &words, ms));
    }
    for call in calls_of(v) {
        if let Some((tool, args)) = mcp_call(call) {
            if let Some(reason) =
                args["reason"].as_str().filter(|_| mesimon_core::mesophon::is_raise_hand(tool))
            {
                out.extend(TranscriptRow::hand(at, tool, reason, ms));
                continue;
            }
        }
        let label = tool_label(call);
        if !write_label(call, &label) {
            out.extend(TranscriptRow::tool(at, &label, ms));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded on agy 1.5.9, scrubbed: a ticket's brief arriving, a schema
    /// read and a board tool call, and the reply.
    const TOOLS: &str = include_str!("fixtures/transcript-tools.jsonl");
    /// A shell command and the reply after it.
    const SHELL: &str = include_str!("fixtures/transcript-shell.jsonl");
    /// Six prompts and their replies, an injected notice among them.
    const TURNS: &str = include_str!("fixtures/transcript-turns.jsonl");

    fn file(dir: &Path, body: &str) -> std::path::PathBuf {
        let p = dir.join("transcript_full.jsonl");
        std::fs::write(&p, body).unwrap();
        p
    }

    fn phone_rows(body: &str) -> Vec<TranscriptRow> {
        let dir = tempfile::tempdir().unwrap();
        crate::agents::read_transcript(
            mesimon_core::board::SessionKind::Agy,
            &file(dir.path(), body),
            Default::default(),
        )
        .unwrap()
        .rows
    }

    #[test]
    fn dispatch_boundary_separates_identical_native_turns_and_duplicate_steps() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        let words = "First line\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nSecond line";
        let step = |index| {
            serde_json::json!({"step_index": index, "source":"USER_EXPLICIT",
            "type":"USER_INPUT", "content":format!("<USER_REQUEST>\n{words}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nt\n</ADDITIONAL_METADATA>")})
        };
        writeln!(file, "{}", step(4)).unwrap();
        let boundary = crate::askqueue::TranscriptBoundary::at_end(&path).unwrap();
        assert!(!confirms_dispatch(&path, Some(&boundary), words));
        writeln!(file, "{}", step(4)).unwrap();
        assert!(!confirms_dispatch(&path, Some(&boundary), words));
        writeln!(file, "{}", step(5)).unwrap();
        assert!(!confirms_dispatch(&path, Some(&boundary), "First line"));
        assert!(confirms_dispatch(&path, Some(&boundary), words));
        let later = crate::askqueue::TranscriptBoundary::at_end(&path).unwrap();
        assert!(!confirms_dispatch(&path, Some(&later), words));
        std::fs::rename(&path, dir.path().join("old")).unwrap();
        std::fs::write(&path, format!("{}\n", step(6))).unwrap();
        assert!(!confirms_dispatch(&path, Some(&boundary), words));
    }

    #[test]
    fn the_card_reads_the_newest_reply_and_what_the_agent_does() {
        let dir = tempfile::tempdir().unwrap();
        let p = preview(&file(dir.path(), TOOLS)).unwrap();
        assert_eq!(p.text.as_deref(), Some("PERIWINKLE-98E18D1C"));
        assert_eq!(p.activity, None, "the reply is the newest step: nothing runs after it");
        assert_eq!(p.said_ms, mesimon_core::adopt::iso_ms("2026-11-14T13:56:21Z"));
        assert!(p.reply_key.is_some());
        assert!(!p.thought);

        // Cut after the board tool's call: step 2's intermediate thought
        // summary is the newest words, `reply_key` stays empty, and step 4's
        // call is what the agent is on.
        let cut: Vec<&str> = TOOLS.lines().take(5).collect();
        let p = preview(&file(dir.path(), &(cut.join("\n") + "\n"))).unwrap();
        assert_eq!(
            p.text.as_deref(),
            Some(
                "Initial assessment: need to retrieve the ticket details to understand the user's question fully. The system message indicates the ticket description and notes provide the essential context. First step: use the retrieval tool to access the ticket information."
            )
        );
        assert!(p.thought, "intermediate thinking is marked as a thought, not a reply");
        assert_eq!(p.activity, Some(AgentActivity::Tool("get_ticket".into())));
        assert_eq!(p.step, None, "a board tool is no kind of step the shin acts out");
        assert_eq!(p.reply_key, None);

        // A shell command reads by the summary agy's model gave it.
        let cut: Vec<&str> = SHELL.lines().take(2).collect();
        let p = preview(&file(dir.path(), &(cut.join("\n") + "\n"))).unwrap();
        assert_eq!(p.activity, Some(AgentActivity::Tool("Echo hi".into())));
        assert_eq!(p.step, Some(mesimon_core::step::StepKind::Run), "run_command, by its line");
        assert_eq!(preview(&file(dir.path(), SHELL)).unwrap().text.as_deref(), Some("DONE"));

        // The prompt alone: thinking.
        let first = TURNS.lines().next().unwrap();
        let p = preview(&file(dir.path(), &format!("{first}\n"))).unwrap();
        assert_eq!(p.text.as_deref(), Some("> Say only the word PONG."));
        assert_eq!(p.activity, Some(AgentActivity::Thinking));
    }

    #[test]
    fn a_newer_reply_moves_the_spoke_mark_and_an_injected_message_is_no_words() {
        let dir = tempfile::tempdir().unwrap();
        let all: Vec<&str> = TURNS.lines().collect();
        let at = |n: usize| preview(&file(dir.path(), &(all[..n].join("\n") + "\n"))).unwrap();
        let (one, two) = (at(2), at(4));
        assert_eq!((one.text.as_deref(), two.text.as_deref()), (Some("PONG"), Some("PING")));
        assert_ne!(one.reply_key, two.reply_key);
        // Step 11 is agy's own notice, after the last prompt: the prompt
        // still reads as the newest words.
        assert_eq!(
            at(12).text.as_deref(),
            Some("> What word did you say first? Answer with that word alone.")
        );
        assert_eq!(at(13).text.as_deref(), Some("PONG"));
    }

    #[test]
    fn the_phone_reads_prompts_replies_thoughts_and_one_line_per_tool_call() {
        let got: Vec<(RowKind, String)> =
            phone_rows(TOOLS).into_iter().map(|r| (r.kind, r.text)).collect();
        assert_eq!(
            got,
            vec![
                (RowKind::Prompt, "Answer the question on this ticket".into()),
                (
                    RowKind::Thought,
                    "Initial assessment: need to retrieve the ticket details to understand the user's question fully. The system message indicates the ticket description and notes provide the essential context. First step: use the retrieval tool to access the ticket information.".into(),
                ),
                (RowKind::Tool, "read_file get_ticket.json".into()),
                (RowKind::Tool, "get_ticket".into()),
                (RowKind::Reply, "PERIWINKLE-98E18D1C".into()),
            ],
            "intermediate thought before its tool; final step's thinking suppressed beside content"
        );
        let shell: Vec<RowKind> = phone_rows(SHELL).into_iter().map(|r| r.kind).collect();
        assert_eq!(shell, vec![RowKind::Prompt, RowKind::Tool, RowKind::Reply]);
        for r in phone_rows(TURNS) {
            assert!(!r.text.contains("ADDITIONAL_METADATA"), "{}", r.text);
            assert!(!r.text.contains("SYSTEM_MESSAGE"), "{}", r.text);
        }
    }

    #[test]
    fn chat_counts_a_write_only_on_its_successful_result_even_on_a_later_page() {
        use crate::agents::{read_transcript, transcript::Ask};
        use mesimon_core::board::SessionKind;
        let dir = tempfile::tempdir().unwrap();
        let calls = serde_json::json!({
            "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "tool_calls": [
                {"name": "run_command", "args": {"toolSummary": "Write approved.txt"}},
                {"name": "run_command", "args": {"toolSummary": "Write denied.txt"}}
            ]
        });
        let result = |index, status: &str| {
            serde_json::json!({
                "step_index": index, "source": "MODEL", "type": "GENERIC", "status": status
            })
        };
        let p = file(dir.path(), &format!("{calls}\n"));
        let page =
            |after| read_transcript(SessionKind::Agy, &p, Ask { after, ..Ask::default() }).unwrap();
        let pending = page(None);
        assert!(pending.rows.is_empty());
        file(dir.path(), &format!("{calls}\n{}\n{}\n", result(2, "DONE"), result(3, "ERROR")));
        for after in [None, Some(pending.end)] {
            let rows = page(after).rows;
            assert_eq!(rows.len(), 1);
            assert_eq!((rows[0].at, rows[0].text.as_str()), (pending.end, "Write approved.txt"));
        }
    }

    #[test]
    fn a_raised_hand_is_its_step_and_its_reason() {
        let v = serde_json::json!({
            "step_index": 4, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "created_at": "2026-11-14T13:56:18Z",
            "tool_calls": [{"name": "call_mcp_tool", "args": {
                "ServerName": "mesimon", "ToolName": "raise_hand",
                "Arguments": {"reason": "Which colour?"}}}],
        });
        let got: Vec<(RowKind, String)> =
            phone_rows(&format!("{v}\n")).into_iter().map(|r| (r.kind, r.text)).collect();
        assert_eq!(
            got,
            vec![(RowKind::Tool, "raise_hand".into()), (RowKind::Reply, "Which colour?".into())]
        );
    }

    #[test]
    fn the_request_is_the_persons_words_without_agys_metadata() {
        assert_eq!(
            request("<USER_REQUEST>\nfix it\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nt\n</ADDITIONAL_METADATA>")
                .as_deref(),
            Some("fix it")
        );
        assert_eq!(request("plain").as_deref(), Some("plain"));
        assert_eq!(request("<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"), None);
        assert_eq!(request("<USER_REQUEST>\n  \n</USER_REQUEST>"), None);

        // Grounded in measured step_index 5097 (coalesced wake + user message inside one outer envelope)
        // and step_index 114 (literal `<USER_REQUEST>` / `</USER_REQUEST>` prose inside the body).
        let coalesced = concat!(
            "<USER_REQUEST>\n",
            "T-1585 \"MR/PR link walk and hover tooltips\" ended its turn after your ask went in ",
            "(ask 01M8KADTMAPMHKGQCWF7PGY9H3: taken) ∙ get_ticket key=T-1585 for state and notes\n",
            "also walk and hover links should be working on crown wakes notices\n",
            "</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-11-29T11:40:17+02:00.\n</ADDITIONAL_METADATA>"
        );
        assert_eq!(
            request(coalesced).as_deref(),
            Some(
                "T-1585 \"MR/PR link walk and hover tooltips\" ended its turn after your ask went in \
                 (ask 01M8KADTMAPMHKGQCWF7PGY9H3: taken) ∙ get_ticket key=T-1585 for state and notes\n\
                 also walk and hover links should be working on crown wakes notices"
            )
        );
        let literal_inner = "<USER_REQUEST>\nFirst line\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nSecond `<USER_REQUEST>` line\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nt\n</ADDITIONAL_METADATA>";
        assert_eq!(
            request(literal_inner).as_deref(),
            Some(
                "First line\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nSecond `<USER_REQUEST>` line"
            )
        );
    }

    #[test]
    fn warm_preview_carries_thoughts_through_large_tool_output_and_yields_to_a_reply() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript_full.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        let thought = serde_json::json!({
            "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "thinking": "Checking the current turn.", "tool_calls": [{"name": "read_file"}]
        });
        writeln!(file, "{thought}").unwrap();
        let read = super::super::super::read_preview_after(
            mesimon_core::board::SessionKind::Agy,
            &path,
            None,
        )
        .unwrap();
        assert!(read.preview.thought && read.preview.reply_key.is_none());

        let output = serde_json::json!({
            "step_index": 2, "source": "MODEL", "type": "GENERIC", "content": "x".repeat(1_100_000)
        });
        writeln!(file, "{output}").unwrap();
        assert!(preview(&path).unwrap().text.is_none(), "the thought is past the cold window");
        let read = preview_after(&path, Some(&read)).unwrap();
        assert_eq!(read.preview.text.as_deref(), Some("Checking the current turn."));
        assert!(read.preview.thought && read.preview.reply_key.is_none());
        assert!(read.preview.activity.is_some());

        let reply = r#"{"step_index":3,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","content":"Finished."}"#;
        let (first, last) = reply.split_at(50);
        write!(file, "{first}").unwrap();
        let partial = preview_after(&path, Some(&read)).unwrap();
        assert_eq!(partial.preview, read.preview);
        writeln!(file, "{last}").unwrap();
        let read = preview_after(&path, Some(&partial)).unwrap();
        assert_eq!(read.preview.text.as_deref(), Some("Finished."));
        assert!(!read.preview.thought && read.preview.reply_key.is_some());

        std::fs::write(&path, format!("{thought}\n{output}\n")).unwrap();
        let rewritten = preview_after(&path, Some(&read)).unwrap();
        assert!(rewritten.preview.text.is_none(), "a replacement cannot inherit stale words");
    }

    #[test]
    fn intermediate_thoughts_take_the_last_paragraph_keep_reply_key_empty_and_yield_to_replies() {
        let dir = tempfile::tempdir().unwrap();
        let prompt = serde_json::json!({
            "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
            "created_at": "2026-11-27T11:05:00Z",
            "content": "<USER_REQUEST>\nFix the seam\n</USER_REQUEST>"
        });
        let mid = serde_json::json!({
            "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "created_at": "2026-11-27T11:05:10Z",
            "thinking": "First hypothesis about the rule.\n\nSecond paragraph narrows it to U+2514.\n\n   \n\n",
            "tool_calls": [{"name": "read_file", "args": {"Path": "/repo/src/live.rs"}}]
        });
        let p = preview(&file(dir.path(), &format!("{prompt}\n{mid}\n"))).unwrap();
        assert_eq!(p.text.as_deref(), Some("Second paragraph narrows it to U+2514."));
        assert!(p.thought);
        assert_eq!(p.reply_key, None, "thoughts never fire notifications or spoke marks");
        assert_eq!(p.activity, Some(AgentActivity::Tool("read_file live.rs".into())));

        // CRLF blank lines split paragraphs cleanly too.
        let crlf = serde_json::json!({
            "step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "created_at": "2026-11-27T11:05:15Z",
            "thinking": "First\r\n\r\nSecond\r\n",
            "tool_calls": [{"name": "call_mcp_tool", "args": {
                "ServerName": "mesimon", "ToolName": "raise_hand",
                "Arguments": {"reason": "Confirm?"}}}]
        });
        let crlf_preview = preview(&file(dir.path(), &format!("{prompt}\n{crlf}\n"))).unwrap();
        assert_eq!(crlf_preview.text.as_deref(), Some("Second"));
        assert!(crlf_preview.thought && crlf_preview.reply_key.is_none());

        let done = serde_json::json!({
            "step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "created_at": "2026-11-27T11:05:25Z",
            "content": "Fixed in `live.rs`.",
            "thinking": "Final internal check before replying.\n\n"
        });
        let full = format!("{prompt}\n{mid}\n{done}\n");
        let after = preview(&file(dir.path(), &full)).unwrap();
        assert_eq!(after.text.as_deref(), Some("Fixed in `live.rs`."));
        assert!(!after.thought);
        assert!(after.reply_key.is_some());

        let got: Vec<(RowKind, String)> =
            phone_rows(&full).into_iter().map(|r| (r.kind, r.text)).collect();
        assert_eq!(
            got,
            vec![
                (RowKind::Prompt, "Fix the seam".into()),
                (RowKind::Thought, "Second paragraph narrows it to U+2514.".into()),
                (RowKind::Tool, "read_file live.rs".into()),
                (RowKind::Reply, "Fixed in `live.rs`.".into()),
            ]
        );
    }

    #[test]
    fn recovery_turn_distinguishes_gap_closure_settled_idle_and_open_tool_calls() {
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let t0 = mesimon_core::adopt::iso_ms("2026-12-30T10:43:42Z").unwrap();
        let prompt = json!({
            "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
            "status": "DONE", "created_at": "2026-12-30T10:43:40Z",
            "content": "<USER_REQUEST>\nRaise step hand\n</USER_REQUEST>"
        });
        let two_calls = json!({
            "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "status": "DONE", "created_at": "2026-12-30T10:43:41Z",
            "tool_calls": [{"name": "read_file"}, {"name": "run_command"}]
        });
        let result_1 = json!({
            "step_index": 2, "source": "MODEL", "type": "GENERIC",
            "status": "DONE", "created_at": "2026-12-30T10:43:42Z", "content": "ok"
        });
        let result_2 = json!({
            "step_index": 3, "source": "MODEL", "type": "GENERIC",
            "status": "DONE", "created_at": "2026-12-30T10:43:42Z", "content": "ok"
        });
        let reply = json!({
            "step_index": 4, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "status": "DONE", "created_at": "2026-12-30T10:43:42Z",
            "content": "Step hand is up."
        });

        // Missing file fails closed.
        assert_eq!(recovery_turn(&dir.path().join("missing.jsonl"), Some(t0), t0 + 5_000), TranscriptTurn::Open);

        // Unanswered tool calls (0/2 and 1/2) stay Open regardless of how much time passes.
        let p = file(dir.path(), &format!("{prompt}\n{two_calls}\n"));
        assert_eq!(recovery_turn(&p, Some(t0), t0 + 60_000), TranscriptTurn::Open);
        let p = file(dir.path(), &format!("{prompt}\n{two_calls}\n{result_1}\n"));
        assert_eq!(recovery_turn(&p, Some(t0), t0 + 60_000), TranscriptTurn::Open);

        // All tool calls answered (2/2): Open inside the 2 s invocation start window, Settled past it.
        let p = file(dir.path(), &format!("{prompt}\n{two_calls}\n{result_1}\n{result_2}\n"));
        assert_eq!(recovery_turn(&p, Some(t0), t0 + 500), TranscriptTurn::Open);
        assert!(matches!(recovery_turn(&p, Some(t0), t0 + 3_000), TranscriptTurn::Settled(_)));

        // Prompt alone (e.g. first API call hit HTTP 429): Open when < 2 s old, Settled past 2 s.
        let p = file(dir.path(), &format!("{prompt}\n"));
        assert_eq!(recovery_turn(&p, Some(t0 - 2_000), t0 - 1_000), TranscriptTurn::Open);
        assert!(matches!(recovery_turn(&p, Some(t0), t0 + 3_000), TranscriptTurn::Settled(_)));

        // Final reply dated in the same whole second as millisecond `since_ms` proves ClosedInGap.
        let p = file(
            dir.path(),
            &format!("{prompt}\n{two_calls}\n{result_1}\n{result_2}\n{reply}\n"),
        );
        assert!(matches!(
            recovery_turn(&p, Some(t0 + 750), t0 + 3_000),
            TranscriptTurn::ClosedInGap(_)
        ));
        // Older reply from before the spell began is Settled, not ClosedInGap.
        assert!(matches!(
            recovery_turn(&p, Some(t0 + 5_000), t0 + 8_000),
            TranscriptTurn::Settled(_)
        ));

        // Partial line (no trailing newline) or RUNNING step fails closed.
        let partial = dir.path().join("partial.jsonl");
        std::fs::write(&partial, reply.to_string()).unwrap();
        assert_eq!(recovery_turn(&partial, Some(t0), t0 + 5_000), TranscriptTurn::Open);
        let running = json!({
            "step_index": 5, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "status": "RUNNING", "created_at": "2026-12-30T10:43:43Z", "content": "..."
        });
        let p = file(dir.path(), &format!("{prompt}\n{running}\n"));
        assert_eq!(recovery_turn(&p, Some(t0), t0 + 5_000), TranscriptTurn::Open);
    }
}

#[cfg(test)]
mod hand_identity {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_the_call_with_the_board_receipt_identifies_a_hand() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("conversation.jsonl");
        let time = "2024-11-07T10:00:00Z";
        let hand=serde_json::from_value(json!({"id":"paper","at_ms":1730973600000u64,"by":"agent:test","reason":"Which stock?","conversation":"print","revision":1})).unwrap();
        let call = |i| json!({"step_index":i,"created_at":time,"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"mesimon","ToolName":"raise_hand","Arguments":{"reason":"Which stock?"}}}]});
        let result = |i, content| json!({"step_index":i,"source":"MODEL","type":"GENERIC","status":"DONE","content":content});
        let yes = json!({"id":"paper","revision":1,"route":"person"}).to_string();
        let rows = [
            call(1),
            result(2, "bad options"),
            call(3),
            result(4, &yes),
            call(5),
            result(6, "already withdrawn"),
        ];
        std::fs::write(&path, rows.iter().map(Value::to_string).collect::<Vec<_>>().join("\n"))
            .unwrap();
        assert_eq!(locate_ask(&path, &hand).unwrap().step_index, 3);
    }
}
