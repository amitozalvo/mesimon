//! Pure parsers for session adoption (19 §4) — no I/O; the daemon's census
//! reads files and feeds strings/values here.
//!
//! D24 rules encoded below: identity comes from the `sessionId` FIELD inside
//! transcript records (camelCase — `session_id` appears in only 82% of
//! corpora), and repo membership from the `cwd` field content. The projects/
//! directory slug is never derived or parsed — a hand-rolled slugifier is
//! right ~95% of the time, the worst possible hit rate (09 §4.1).

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

/// Identity read from a transcript's first records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptHead {
    pub session_id: uuid::Uuid,
    pub cwd: String,
    /// What launched the process (`cli`, `sdk-cli`, `sdk-py`, …), read off
    /// the record that carried `cwd`. Absent on older transcripts.
    pub entrypoint: Option<String>,
}

impl TranscriptHead {
    /// A conversation an Agent SDK program ran, not one a person started
    /// (T-441): the `security-guidance` plugin's review hook alone left 225
    /// `sdk-py` transcripts in one repo's worktrees, measured. `sdk-cli` is
    /// the CLI driven by an app, and measured with a person's prompts — it
    /// stays. `sdk-ts` is the TypeScript SDK's word, by symmetry.
    pub fn agent_sdk_run(&self) -> bool {
        matches!(self.entrypoint.as_deref(), Some("sdk-py" | "sdk-ts"))
    }
}

/// Scan the head of a transcript (a chunk of newline-delimited JSON) for the
/// first `sessionId` + `cwd` pair. Unparseable lines are skipped, never fatal
/// (09 §4.3: skip-and-continue). The last line may be truncated by the caller's
/// bounded read — a parse failure there is expected and harmless.
pub fn parse_transcript_head(head: &str) -> Option<TranscriptHead> {
    let mut scan = HeadScan::default();
    head.lines().find_map(|line| scan.feed(line))
}

/// The record-by-record form of [`parse_transcript_head`]: a caller that reads
/// a transcript line by line feeds each one and stops at the first `Some`.
/// The two keys need not share a record — current Claude Code transcripts open
/// with latch records (`last-prompt`, `mode`, `permission-mode`, `atis-latch`)
/// that carry `sessionId` and no `cwd`, and the first record that carries both
/// can be tens of KB (T-425: a 22 KB `attachment`, measured).
#[derive(Debug, Default)]
pub struct HeadScan {
    session_id: Option<uuid::Uuid>,
    cwd: Option<String>,
    entrypoint: Option<String>,
}

impl HeadScan {
    pub fn feed(&mut self, line: &str) -> Option<TranscriptHead> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return None };
        if self.session_id.is_none() {
            self.session_id =
                v.get("sessionId").and_then(Value::as_str).and_then(|s| s.parse().ok());
        }
        if self.cwd.is_none() {
            self.cwd = v.get("cwd").and_then(Value::as_str).map(str::to_string);
            self.entrypoint = v.get("entrypoint").and_then(Value::as_str).map(str::to_string);
        }
        match (self.session_id, self.cwd.as_ref()) {
            (Some(session_id), Some(cwd)) => Some(TranscriptHead {
                session_id,
                cwd: cwd.clone(),
                entrypoint: self.entrypoint.clone(),
            }),
            _ => None,
        }
    }
}

/// Does a session's `cwd` place it in this repo? `roots` = the main checkout
/// plus worktree roots, pre-canonicalized by the caller. Component-wise prefix
/// match: a session running in a subdirectory of the repo belongs to it;
/// `/repo-other` does not match `/repo`.
pub fn cwd_matches(cwd: &str, roots: &[PathBuf]) -> bool {
    let cwd = Path::new(cwd);
    roots.iter().any(|root| cwd.starts_with(root))
}

/// `~/.claude/sessions/<pid>.json` — best-effort enrichment only (11 §11.3).
/// MAY contribute a display name and a running-elsewhere hint; MUST NOT set
/// any §11.7 state, attention entry, or liveness verdict. Join key is
/// `session_id` (the file's `sessionId`), never the filename pid. Every key
/// is optional (measured presence varies file to file); unknown keys pass.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsPidFile {
    pub session_id: Option<uuid::Uuid>,
    pub cwd: Option<String>,
    /// `idle` | `busy` | `waiting` observed on 2.1.266; kept as raw text.
    /// `waiting` was captured at a visible permission dialog in the state lab.
    pub status: Option<String>,
    /// Epoch ms of the last `status` write (`statusUpdatedAt`). Present since
    /// at least Claude Code 2.1.25x; the interrupt probe needs it to know the
    /// `idle` is this turn's and not the last one's.
    pub status_updated_at: Option<u64>,
    pub pid: Option<i32>,
    pub name: Option<String>,
    pub tmux: Option<String>,
}

/// What one complete transcript record means for the observe tier (09 §4.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TailEvent {
    /// No `uuid` field: a last-write-wins state latch (25.4% of records).
    /// Emit nothing — surfacing these as activity is the classic tail bug.
    Latch,
    /// An assistant turn produced text; carries the last text block (preview).
    AssistantText { text: String },
    /// The assistant called a tool that needs a human.
    NeedsHuman { tool: TailTool },
    /// The assistant called a tool and said nothing else: the tool is IN
    /// FLIGHT until its `tool_result` lands, and the transcript writes nothing
    /// for as long as it runs — a build or a test suite keeps the file still
    /// for minutes while the pane is busy (T-265, 2026-09-06: a reload during
    /// a 3.5-minute `cargo` call read the session as idle until the tool came
    /// back). Distinct from `Other` precisely so a quiet-file rule cannot call
    /// it a dead turn.
    ToolInFlight,
    /// `system`/`turn_duration`: the turn finished.
    TurnComplete,
    /// The stream was cut mid-turn.
    Aborted,
    /// A record with identity but nothing the observe tier can use.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailTool {
    AskUserQuestion,
    ExitPlanMode,
}

impl TailTool {
    /// The tool's name as a transcript's `tool_use` block and a hook's
    /// `tool_name` spell it.
    pub fn name(self) -> &'static str {
        match self {
            TailTool::AskUserQuestion => "AskUserQuestion",
            TailTool::ExitPlanMode => "ExitPlanMode",
        }
    }

    /// The dialog the tool stops a seat on.
    pub fn reason(self) -> crate::board::Reason {
        match self {
            TailTool::AskUserQuestion => crate::board::Reason::Question,
            TailTool::ExitPlanMode => crate::board::Reason::Plan,
        }
    }
}

/// Display text is independent of lifecycle: final replies and tool calls can
/// both carry text. Callers must not use preview selection as a state detector.
///
/// The words are a `text` block's, or a progress update's (a `thinking` block
/// the server wrote for a person, [`narration`]): the pane prints both as
/// prose, so both are what the agent last said. The newest block wins.
pub fn assistant_text(v: &Value) -> Option<&str> {
    if v.get("type").and_then(Value::as_str) != Some("assistant") {
        return None;
    }
    v.get("message")?.get("content")?.as_array()?.iter().rev().find_map(|b| {
        match b.get("type").and_then(Value::as_str) {
            Some("text") => b.get("text").and_then(Value::as_str),
            Some("thinking") => narration(b),
            _ => None,
        }
    })
}

/// The words of a `thinking` block written for a person to read, or `None`
/// for the model's private reasoning. A Claude 5 model under
/// `thinking.display: "updates"` — what Claude Code 2.1.28x asks for — puts
/// its progress notes between tool calls ("the suite is green; now the
/// clippy pass") in `thinking` blocks of their own, one at most before each
/// tool call, and the pane prints them as ordinary prose where it folds
/// private thinking away (T-604: the card showed the reply before the one
/// on screen). The record carries nothing else that tells the two apart: the
/// block kind is in the signature, base64 of a protobuf whose header (field
/// 2 → field 1 → field 8) spells `thinking` or `narration`, which is also
/// how Claude Code's own stream-json schema says a renderer should tell
/// them apart (`narration_block_indexes`). Measured 2026-10-03 over 10,586
/// signed blocks in 762 local transcripts: every Claude 5 block carries the
/// header; Claude 4 blocks, Fable 5's older format and an interrupted block's
/// empty signature carry no kind and read as private, which is what they
/// were before — the walk never shows a thought by accident.
pub fn narration(block: &Value) -> Option<&str> {
    if block.get("type").and_then(Value::as_str) != Some("thinking") {
        return None;
    }
    let signature = block.get("signature").and_then(Value::as_str)?;
    if signature_block_kind(signature)? != b"narration" {
        return None;
    }
    // The server's notes end in two blanks; a card has no room for them.
    Some(block.get("thinking").and_then(Value::as_str)?.trim()).filter(|t| !t.is_empty())
}

/// The block kind a thinking block's signature carries (see [`narration`]),
/// read from its first 48 bytes: the header ends inside 32 on every measured
/// signature, and the rest is the ciphertext. `None` for any other shape.
fn signature_block_kind(signature: &str) -> Option<Vec<u8>> {
    let bytes = base64_prefix(signature, 64);
    let outer = proto_field(&bytes, 2)?;
    let header = proto_field(outer, 1)?;
    proto_field(header, 8).map(<[u8]>::to_vec)
}

/// Decode up to `chars` of standard (or URL-safe) base64, stopping at the
/// first character outside the alphabet. A short last group yields its whole
/// bytes; nothing here needs padding.
fn base64_prefix(text: &str, chars: usize) -> Vec<u8> {
    let sextet = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let digits: Vec<u8> = text.bytes().take(chars).map_while(sextet).collect();
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    for group in digits.chunks(4) {
        let mut acc: u32 = 0;
        for (i, d) in group.iter().enumerate() {
            acc |= u32::from(*d) << (18 - 6 * i);
        }
        let whole = [(acc >> 16) as u8, (acc >> 8) as u8, acc as u8];
        out.extend_from_slice(&whole[..group.len().saturating_sub(1)]);
    }
    out
}

/// The bytes of length-delimited protobuf field `want` at the top level of
/// `buf`, walking the fields before it; a wanted field cut off by the end of
/// the buffer is returned as far as it goes (the caller reads a prefix). Any
/// other field cut off, a wire type past the four, or a malformed varint is
/// `None`.
fn proto_field(buf: &[u8], want: u64) -> Option<&[u8]> {
    let varint = |i: &mut usize| -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *buf.get(*i)?;
            *i += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    };
    let mut i = 0;
    while i < buf.len() {
        let tag = varint(&mut i)?;
        let (field, wire) = (tag >> 3, tag & 7);
        match wire {
            0 => {
                varint(&mut i)?;
            }
            1 => i += 8,
            5 => i += 4,
            2 => {
                let len = usize::try_from(varint(&mut i)?).ok()?;
                let end = i.checked_add(len)?;
                if field == want {
                    return Some(&buf[i..end.min(buf.len())]);
                }
                i = end;
            }
            _ => return None,
        }
    }
    None
}

/// Outstanding tool identity survives quiet polls, including parallel calls.
#[derive(Debug, Default)]
pub struct ToolLedger(std::collections::BTreeSet<String>);

impl ToolLedger {
    pub fn is_busy(&self) -> bool {
        !self.0.is_empty()
    }
    pub fn observe(&mut self, v: &Value) {
        if matches!(classify_tail_record(v), TailEvent::Aborted | TailEvent::TurnComplete) {
            self.0.clear();
            return;
        }
        let Some(blocks) =
            v.get("message").and_then(|m| m.get("content")).and_then(Value::as_array)
        else {
            return;
        };
        for b in blocks {
            match b.get("type").and_then(Value::as_str) {
                Some("tool_use") if v.get("type").and_then(Value::as_str) == Some("assistant") => {
                    self.0.insert(
                        b.get("id").and_then(Value::as_str).unwrap_or("unidentified").to_string(),
                    );
                }
                Some("tool_result") if v.get("type").and_then(Value::as_str) == Some("user") => {
                    self.0.remove(
                        b.get("tool_use_id").and_then(Value::as_str).unwrap_or("unidentified"),
                    );
                }
                _ => {}
            }
        }
    }
}

pub fn classify_tail_record(v: &Value) -> TailEvent {
    // The latch rule is absence-of-uuid, never a type allowlist — that is
    // what survived `cost-state`/`pr-link` appearing mid-corpus (09 §4.2).
    if v.get("uuid").is_none() {
        return TailEvent::Latch;
    }
    // Three spellings of an interrupt: the two mid-stream flags, and the Esc
    // press itself, which current Claude Code records as a `user` record
    // (verified live 2026-08-30 — spike S-E's "the transcript may get no
    // record" does not hold on current builds; `is_interrupt` for its shape).
    if v.get("isAbortedMidStream").and_then(Value::as_bool) == Some(true)
        || v.get("interruptedByShutdown").and_then(Value::as_bool) == Some(true)
        || is_interrupt(v)
    {
        return TailEvent::Aborted;
    }
    // Completion is structural and shared with the status-file corroborator.
    // A final text block is not continuing activity. Capture: 2.1.266 / complete.
    if matches!(turn_edge(v), TurnEdge::Done(_)) {
        return TailEvent::TurnComplete;
    }
    match v.get("type").and_then(Value::as_str) {
        Some("assistant") => {
            let blocks = v
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            for b in blocks {
                if b.get("type").and_then(Value::as_str) == Some("tool_use") {
                    match b.get("name").and_then(Value::as_str) {
                        Some("AskUserQuestion") => {
                            return TailEvent::NeedsHuman { tool: TailTool::AskUserQuestion }
                        }
                        Some("ExitPlanMode") => {
                            return TailEvent::NeedsHuman { tool: TailTool::ExitPlanMode }
                        }
                        _ => {}
                    }
                }
            }
            let text = blocks
                .iter()
                .rev()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .find_map(|b| b.get("text").and_then(Value::as_str));
            let calls_a_tool =
                blocks.iter().any(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"));
            match text {
                _ if calls_a_tool => TailEvent::ToolInFlight,
                Some(t) => TailEvent::AssistantText { text: t.to_string() },
                None => TailEvent::Other,
            }
        }
        Some("system") if v.get("subtype").and_then(Value::as_str) == Some("turn_duration") => {
            TailEvent::TurnComplete
        }
        _ => TailEvent::Other,
    }
}

/// The label a peek row shows for a tool call: the caller's own title where
/// the tool carries one (`description` — Bash, Agent, Artifact), else the
/// tool's name plus its target (a path's last component, a pattern, a query,
/// a url, the command's first line). `None` for a record with no `tool_use`
/// block. Parallel calls in one record share one row — the first is as good
/// a summary as any, and the row is a hint, not a ledger.
pub fn tool_activity(v: &Value) -> Option<String> {
    let blocks = v.get("message").and_then(|m| m.get("content")).and_then(Value::as_array)?;
    let b = blocks.iter().find(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))?;
    Some(tool_label(b))
}

/// The kind of the call `tool_activity` names (T-1467): the same first
/// `tool_use` block, by its tool and, for `Bash`, its command.
pub fn tool_step(v: &Value) -> Option<crate::step::StepKind> {
    let blocks = v.get("message").and_then(|m| m.get("content")).and_then(Value::as_array)?;
    let b = blocks.iter().find(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))?;
    crate::step::of_claude_tool(b.get("name").and_then(Value::as_str)?, b.get("input"))
}

/// `tool_activity`'s label for one `tool_use` block (T-626: a transcript
/// row per call).
pub fn tool_label(b: &Value) -> String {
    let input = b.get("input");
    let name = b.get("name").and_then(Value::as_str).unwrap_or("tool");
    // A raise is its tool's name (T-1884): its reason is a row of its own,
    // and no argument of a hand, a misplaced detail or command included,
    // becomes a label a card, a phone or a crown's sample reads.
    if crate::mesophon::is_raise_hand(name) {
        return name.to_string();
    }
    let field = |key: &str| {
        input
            .and_then(|i| i.get(key))
            .and_then(Value::as_str)
            .and_then(|t| t.lines().find(|l| !l.trim().is_empty()))
            .map(str::trim)
            .filter(|t| !t.is_empty())
    };
    if let Some(d) = field("description") {
        return d.to_string();
    }
    // A path shows its last component only: the card has ~40 cells and the
    // directory is the least distinguishing part of a repo-relative path.
    if let Some(p) = field("file_path").or_else(|| field("notebook_path")) {
        return format!("{name} {}", p.rsplit('/').next().unwrap_or(p));
    }
    match ["pattern", "query", "url", "skill", "command"].iter().find_map(|k| field(k)) {
        Some(t) => format!("{name} {t}"),
        None => name.to_string(),
    }
}

/// The user's own words, when this record is one of THEIR messages. Measured
/// over 25 local corpora (2026-08-31): 862 of every 940 `user` records are
/// tool results, and the rest divide into plain-string prompts (the real
/// thing), `isMeta` injections (`<local-command-caveat>`, a skill's preamble)
/// and the Esc interrupt's `[Request interrupted by user]`. Only the first is
/// a prompt. The array form is accepted too — an attachment rides alongside
/// the text — as long as no `tool_result` block is in it.
///
/// Why the record and not the `last-prompt` latch: the latch is written a
/// turn late (verified in a live transcript — the latch for the message being
/// worked on lands mid-tool-run, after the agent has already answered), so
/// only the record's position says when the user actually spoke.
///
/// One plain-string record is the harness's, not the user's, and carries no
/// flag saying so: the `<task-notification>` that wakes a turn parked on a
/// background task (`isMeta` false; 22 of 22 in the local corpus). Reading it
/// as a prompt put `> <task-notification><task-id>…` on a card and called the
/// agent "thinking" under it (dogfood 2026-09-02). It is skipped by its tag,
/// so the walk continues to the agent's real last words. So is another
/// agent's message into the session (`Said::Peer`, T-1383).
pub fn user_prompt(v: &Value) -> Option<String> {
    match user_said(user_text(v)?)? {
        Said::Words(words) => Some(words),
        Said::Command(command) => Some(command),
        Said::Shell(shell) => Some(format!("! {shell}")),
        Said::Peer(_) => None,
    }
}

/// The text of one of the person's own records, before `user_said` reads
/// what it says: `user_prompt`'s first half, for a reader that needs the
/// kind of thing said and not only the words.
pub fn user_text(v: &Value) -> Option<&str> {
    if v.get("type").and_then(Value::as_str) != Some("user")
        || v.get("uuid").is_none()
        || v.get("toolUseResult").is_some()
        || v.get("isMeta").and_then(Value::as_bool) == Some(true)
        || v.get("isSidechain").and_then(Value::as_bool) == Some(true)
        || is_interrupt(v)
        || is_compact_summary(v)
    {
        return None;
    }
    let content = v.get("message")?.get("content")?;
    let text = match content.as_str() {
        Some(s) => s,
        None => {
            let blocks = content.as_array()?;
            if blocks.iter().any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result")) {
                return None;
            }
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .find_map(|b| b.get("text").and_then(Value::as_str))?
        }
    };
    let text = text.trim();
    (!text.is_empty()).then_some(text)
}

/// What the person typed, read off a prompt record's text. Claude Code writes
/// a slash command and a `!` command as the harness's tags, and their output
/// as records of their own; the `last-prompt` latch spells the same `!`
/// command `! ls`, which is what a card shows (T-1103: a `!` command's card
/// read `> <bash-input> sleep 30</bash-input>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// A prompt, with the pasted-block wrapper taken off (`unwrap_pasted`).
    Words(String),
    /// A slash command as typed: `/effort xhigh`.
    Command(String),
    /// A `!` command's shell words, without the `!`.
    Shell(String),
    /// Another agent's message into the session, which the person never
    /// wrote (T-1383): the sentence saying who sent it (`peer_said`).
    Peer(String),
}

/// `text` as the person typed it, or `None` when it is the terminal's: a
/// `!` command's `<bash-stdout>`/`<bash-stderr>` or a slash command's
/// `<local-command-stdout>`/`<local-command-stderr>`, which the harness
/// records as `user` and which the person never wrote. Nor is a background
/// task's `<task-notification>` wake, whether written as a `user` record or,
/// arriving mid-turn, as a queued command's prompt (T-1172: the ticket page
/// drew the queued one as the person's, tags and all).
pub fn user_said(text: &str) -> Option<Said> {
    if is_task_notification(text) {
        return None;
    }
    if let Some(said) = peer_said(text, None) {
        return Some(Said::Peer(said));
    }
    if let Some(command) = command_words(text) {
        return Some(Said::Command(command));
    }
    if let Some(shell) = tagged(text, "bash-input") {
        return Some(Said::Shell(shell.to_string()));
    }
    if OUTPUT_TAGS.iter().any(|t| text.starts_with(t)) {
        return None;
    }
    Some(Said::Words(unwrap_pasted(text)))
}

/// Who sent another agent's message into this session, as a quiet line
/// says it (T-1383), or `None` when `text` is not one. Claude Code writes
/// two kinds, neither flagged as the harness's:
///
/// - a teammate's, a plain `user` record: `Another Claude session sent a
///   message:` over one or more `<teammate-message teammate_id="…">`
///   blocks, each an `idle_notification` (the teammate finished, its
///   result inside) or words (120 of 120 records in the local corpus,
///   2.1.295–2.1.330, 1 to 10 blocks each);
/// - a subagent's hand-back or `SendMessage`, a queued command's prompt:
///   `<agent-message from="…">`, its `from` an id and its name only on the
///   queued command (`name`).
///
/// The words are the agent's to read, so the sentence leaves them out.
pub fn peer_said(text: &str, name: Option<&str>) -> Option<String> {
    let text = text.trim_start();
    let framed = text.strip_prefix(PEER_LEAD).map_or(text, str::trim_start);
    if framed.starts_with(TEAMMATE_TAG) {
        return Some(teammates_said(framed));
    }
    if !framed.starts_with(AGENT_MESSAGE_TAG) {
        return None;
    }
    let who = name
        .map(|n| n.trim().chars().take(PEER_NAME_CHARS).collect::<String>())
        .filter(|n| !n.is_empty())
        .map_or_else(|| "a subagent".to_string(), |n| format!("subagent {n}"));
    let body = framed.split_once('\n').map_or("", |(_, rest)| rest).trim_start();
    let did =
        if body.starts_with("[Subagent hand-back]") { "reported back" } else { "sent a message" };
    Some(format!("{who} {did}"))
}

/// The sentence for a record of `<teammate-message>` blocks: who, and
/// `finished` when every block is the teammate going idle.
fn teammates_said(text: &str) -> String {
    let mut names: Vec<String> = Vec::new();
    let (mut blocks, mut idle) = (0, 0);
    let mut rest = text;
    while let Some(at) = rest.find(TEAMMATE_TAG) {
        let open = &rest[at + TEAMMATE_TAG.len()..];
        let Some(head_end) = open.find('>') else { break };
        let head = &open[..head_end];
        let body = &open[head_end + 1..];
        let body = body.split("</teammate-message>").next().unwrap_or(body);
        blocks += 1;
        let is_idle = serde_json::from_str::<Value>(body.trim())
            .ok()
            .is_some_and(|v| v.get("type").and_then(Value::as_str) == Some("idle_notification"));
        idle += usize::from(is_idle);
        let id = head
            .split_once("teammate_id=\"")
            .and_then(|(_, v)| v.split_once('"'))
            .map(|(id, _)| id.trim().chars().take(PEER_NAME_CHARS).collect::<String>())
            .filter(|id| !id.is_empty());
        if let Some(id) = id.filter(|id| !names.contains(id)) {
            names.push(id);
        }
        rest = &open[head_end + 1..];
    }
    let who = match names.as_slice() {
        [] => "a teammate".to_string(),
        [one] => format!("teammate {one}"),
        [first @ .., last] if names.len() <= PEER_NAMES => {
            format!("teammates {} and {last}", first.join(", "))
        }
        _ => format!(
            "teammates {} and {} more",
            names[..PEER_NAMES].join(", "),
            names.len() - PEER_NAMES
        ),
    };
    let did = if blocks > 0 && idle == blocks {
        "finished"
    } else if blocks > 1 {
        "sent messages"
    } else {
        "sent a message"
    };
    format!("{who} {did}")
}

/// The line Claude Code opens a teammate's message with.
const PEER_LEAD: &str = "Another Claude session sent a message:";
/// The tag a teammate's message rides in, attributes after it.
const TEAMMATE_TAG: &str = "<teammate-message";
/// The tag a subagent's message rides in.
const AGENT_MESSAGE_TAG: &str = "<agent-message";
/// The most of one sender's name a line keeps.
const PEER_NAME_CHARS: usize = 40;
/// The most senders a line names.
const PEER_NAMES: usize = 3;

/// A background task's wake-up (`<task-notification>`), the harness's words
/// and never a person's: in a transcript record, a queued command's prompt,
/// or the `prompt` of the `UserPromptSubmit` Claude Code fires for it.
pub fn is_task_notification(text: &str) -> bool {
    text.trim_start().starts_with(TASK_NOTIFICATION_TAG)
}

/// The opening tags of the records that carry a command's output.
const OUTPUT_TAGS: [&str; 3] = ["<local-command-", "<bash-stdout>", "<bash-stderr>"];

/// Slash commands as Claude Code and Codex record them, `<command-name>/x
/// </command-name>…<command-args>y</command-args>`, as the person typed
/// them: `/x y`. `None` for words that are not one.
pub fn command_words(text: &str) -> Option<String> {
    let name = between(text, "command-name")?;
    let args = between(text, "command-args").unwrap_or("");
    Some(if args.is_empty() { name.to_string() } else { format!("{name} {args}") })
}

/// The words between `<tag>` and `</tag>` when `text` opens with the tag.
fn tagged<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    text.starts_with(&format!("<{tag}>")).then(|| between(text, tag)).flatten()
}

/// The words between the first `<tag>` in `text` and its `</tag>`, or the
/// rest of `text` when the record was cut before the close.
fn between<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let rest = &text[text.find(&open)? + open.len()..];
    Some(rest.split(&format!("</{tag}>")).next().unwrap_or(rest).trim())
}

const PASTED_TAG: &str = "<pasted_content";
const PASTED_END: &str = "</pasted_content";

/// Claude Code 2.1.346 puts the paste id on both tags. Older versions
/// leave the closing tag bare. Each tag occupies a whole line.
fn paste_tag(line: &str, prefix: &str) -> bool {
    let Some(attrs) = line.strip_prefix(prefix).and_then(|s| s.strip_suffix('>')) else {
        return false;
    };
    attrs.is_empty() || (attrs.starts_with(' ') && !attrs.contains(['<', '>']))
}

/// A receipt must cover the whole prompt. Skip only the blank lines before
/// the opening tag and one optional newline after the close, never body bytes.
pub fn pasted_content(mut text: &str) -> Option<&str> {
    loop {
        let (line, rest) = text.split_once('\n')?;
        if line.trim().is_empty() {
            text = rest;
            continue;
        }
        if !paste_tag(line, PASTED_TAG) {
            return None;
        }
        let (body, end) = rest.strip_suffix('\n').unwrap_or(rest).rsplit_once('\n')?;
        return paste_tag(end, PASTED_END).then_some(body);
    }
}

/// `text` without the opening and closing `pasted_content` lines
/// Claude Code wraps a pasted block in (2.1.287, T-588). A brief under a
/// title also loses its leading blank lines. The tags are the harness's,
/// not the person's: a launch's brief is a title over a paste, and on a card
/// the opening tag took a third of the two rows before a word of the brief
/// (T-893). Only a tag on a line of its own is the wrapper.
fn unwrap_pasted(text: &str) -> String {
    if !text.contains(PASTED_TAG) {
        return text.to_string();
    }
    if let Some(body) = pasted_content(text) {
        // Two separate pastes can also start and end with tags. Leave
        // those to the line reader so neither inner tag reaches the page.
        let mut lines = body.lines();
        if !lines.any(|l| paste_tag(l, PASTED_END)) || !lines.any(|l| paste_tag(l, PASTED_TAG)) {
            return body.to_string();
        }
    }
    // A typed title can also precede a pasted brief.
    let mut out: Vec<&str> = Vec::new();
    let mut after_open = false;
    for line in text.lines() {
        let t = line.trim();
        if paste_tag(t, PASTED_TAG) {
            after_open = true;
            continue;
        }
        if paste_tag(t, PASTED_END) || (after_open && t.is_empty()) {
            continue;
        }
        after_open = false;
        out.push(line);
    }
    out.join("\n").trim().to_string()
}

/// The summary a compaction opens the new context with: a plain `user`
/// record, `isMeta` false, flagged `isCompactSummary` — the harness's words,
/// written with no turn around them when Claude Code compacts an idle
/// session (T-728: the card read `> This session is being continued…` under
/// a spinner, and the tail read a turn opened).
pub fn is_compact_summary(v: &Value) -> bool {
    v.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
}

/// The opening tag of the harness's background-task wake-up, written as a
/// plain `user` record with no `isMeta`.
const TASK_NOTIFICATION_TAG: &str = "<task-notification>";

/// The Esc press's own sentence: `[Request interrupted by user]`, or `… for
/// tool use]` when the press landed on a running tool. The prefix covers both.
const INTERRUPT_TAG: &str = "[Request interrupted by user";

/// Is this `user` record the Esc press? Known by its WORDS, the way the
/// task-notification wake is known by its tag, and only secondarily by the
/// `interruptedMessageId` beside them: that flag is optional in practice.
/// Census of the local corpus 2026-09-04 (Claude Code 2.1.220–2.1.259): the
/// tool-use form carries it about half the time (9 of 22 records lacked it on
/// 2.1.251–2.1.258) and an SDK-driven interrupt never does — and a record
/// without it was classed `Other`, so the card read "working" until the next
/// prompt (dogfood 2026-09-04: "escape to interrupt claude causes ticket
/// status always running"; the pane-quiet fallback never fired because the
/// idle prompt keeps repainting). The sentence is the harness's, written as a
/// single text block; a person typing those exact words as a prompt would be
/// read the same way, and the cost is a cosmetic "interrupted" that the
/// turn's next hook corrects.
/// What one transcript record says about whether the turn it belongs to is
/// OVER — the daemon's status-file probe reads the tail through this before
/// calling a `status: idle` an interrupt. Current Claude Code (2.1.26x) writes
/// no `turn_duration` record at all; a finished turn ends in an `assistant`
/// record with `stop_reason: end_turn` and, once the Stop hooks ran, a
/// `system`/`stop_hook_summary` — both carry `uuid` and `timestamp`. A `user`
/// record (a tool result, or a prompt) or a mid-turn assistant record means
/// the turn is open; the uuid-less latches and the attachment records say
/// nothing either way (`Unsaid`), so a walk skips them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEdge {
    /// The turn finished, at this epoch ms (0 when the record has no
    /// timestamp — a caller comparing against a spell start will refuse it).
    Done(u64),
    /// The turn is in flight (or was cut mid-stream).
    Open,
    /// This record says nothing about the turn.
    Unsaid,
}

pub fn turn_edge(v: &Value) -> TurnEdge {
    if v.get("uuid").is_none() {
        return TurnEdge::Unsaid;
    }
    match v.get("type").and_then(Value::as_str) {
        Some("system") => match v.get("subtype").and_then(Value::as_str) {
            Some("stop_hook_summary" | "turn_duration") => {
                TurnEdge::Done(record_ms(v).unwrap_or(0))
            }
            _ => TurnEdge::Unsaid,
        },
        Some("assistant") => {
            let stop = v.get("message").and_then(|m| m.get("stop_reason")).and_then(Value::as_str);
            let cut = v.get("isAbortedMidStream").and_then(Value::as_bool) == Some(true)
                || v.get("interruptedByShutdown").and_then(Value::as_bool) == Some(true)
                || is_interrupt(v);
            if stop == Some("end_turn") && !cut {
                TurnEdge::Done(record_ms(v).unwrap_or(0))
            } else {
                TurnEdge::Open
            }
        }
        Some("user") if !is_compact_summary(v) => TurnEdge::Open,
        _ => TurnEdge::Unsaid,
    }
}

/// Epoch ms of a record's `timestamp` (`2026-09-05T16:56:32.998Z`).
pub fn record_ms(v: &Value) -> Option<u64> {
    v.get("timestamp").and_then(Value::as_str).and_then(iso_ms)
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` → epoch ms. UTC only, which is the only form
/// Claude Code writes; anything else is `None` rather than a guess.
pub fn iso_ms(s: &str) -> Option<u64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day): (i64, u32, u32) =
        (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    if d.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let (hms, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut t = hms.split(':');
    let (h, mi, sec): (u64, u64, u64) =
        (t.next()?.parse().ok()?, t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    if t.next().is_some() || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let millis: u64 = match frac.len() {
        0 => 0,
        _ => {
            let digits: String = frac.chars().take(3).collect();
            if !digits.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u64>().ok()? * 10u64.pow(3 - digits.len() as u32)
        }
    };
    // Howard Hinnant's days_from_civil, m as 1-12.
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = (m as u64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let secs = days.checked_mul(86_400)?.checked_add((h * 3600 + mi * 60 + sec) as i64)?;
    u64::try_from(secs).ok()?.checked_mul(1000)?.checked_add(millis)
}

pub fn is_interrupt(v: &Value) -> bool {
    if v.get("interruptedMessageId").is_some_and(|x| !x.is_null()) {
        return true;
    }
    if v.get("type").and_then(Value::as_str) != Some("user") {
        return false;
    }
    let Some(content) = v.get("message").and_then(|m| m.get("content")) else { return false };
    let text = match content.as_str() {
        Some(s) => Some(s),
        None => content.as_array().and_then(|blocks| {
            if blocks.iter().any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result")) {
                return None;
            }
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .find_map(|b| b.get("text").and_then(Value::as_str))
        }),
    };
    text.is_some_and(|t| t.trim_start().starts_with(INTERRUPT_TAG))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-1884: a raise's label is its tool, never an argument: a command or
    /// detail sent beside the ask (refused, but still in the transcript)
    /// reaches no card, phone or crown sample.
    #[test]
    fn a_raise_is_labelled_by_its_tool_alone() {
        let b = serde_json::json!({"type": "tool_use", "name": "mcp__mesimon__raise_hand",
            "input": {"reason": "Run?", "ask": {"kind": "step", "why": "w"},
                      "command": "make C7", "description": "E7"}});
        assert_eq!(tool_label(&b), "mcp__mesimon__raise_hand");
        let bash = serde_json::json!({"type": "tool_use", "name": "Bash",
            "input": {"command": "make C7"}});
        assert_eq!(tool_label(&bash), "Bash make C7", "every other tool as before");
    }

    const SID: &str = "3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b";

    #[test]
    fn head_parses_and_skips_garbage() {
        let head = format!(
            "not json at all\n{{\"cwd\":\"/repo\"}}\n{{\"sessionId\":\"{SID}\",\"type\":\"user\"}}\ntrunc"
        );
        let h = parse_transcript_head(&head).expect("head");
        assert_eq!(h.session_id.to_string(), SID);
        assert_eq!(h.cwd, "/repo");
        assert_eq!(h.entrypoint, None);
        assert!(!h.agent_sdk_run());
        assert!(parse_transcript_head("{}\n{\"foo\":1}").is_none());
    }

    /// The measured shape of an Agent SDK run (T-441): queue latches that
    /// carry `sessionId` and no `cwd`, then the prompt, which carries both
    /// and the entrypoint.
    #[test]
    fn head_reads_the_entrypoint_off_the_record_that_carries_cwd() {
        let head = |entrypoint: &str| {
            format!(
                "{{\"type\":\"queue-operation\",\"operation\":\"enqueue\",\"sessionId\":\"{SID}\"}}\n\
                 {{\"type\":\"queue-operation\",\"operation\":\"dequeue\",\"sessionId\":\"{SID}\"}}\n\
                 {{\"type\":\"user\",\"uuid\":\"u0\",\"promptSource\":\"sdk\",\"entrypoint\":\"{entrypoint}\",\
                 \"cwd\":\"/repo\",\"sessionId\":\"{SID}\"}}\n"
            )
        };
        for (word, program) in
            [("sdk-py", true), ("sdk-ts", true), ("sdk-cli", false), ("cli", false)]
        {
            let h = parse_transcript_head(&head(word)).expect("head");
            assert_eq!(h.entrypoint.as_deref(), Some(word));
            assert_eq!(h.agent_sdk_run(), program, "{word}");
        }
    }

    #[test]
    fn cwd_matches_is_component_wise() {
        let roots = vec![PathBuf::from("/Users/a/repo"), PathBuf::from("/tmp/wt1")];
        assert!(cwd_matches("/Users/a/repo", &roots));
        assert!(cwd_matches("/Users/a/repo/crates/x", &roots));
        assert!(cwd_matches("/tmp/wt1", &roots));
        assert!(!cwd_matches("/Users/a/repo-other", &roots));
        assert!(!cwd_matches("/Users/a", &roots));
    }

    #[test]
    fn pid_file_tolerates_partial_and_unknown_keys() {
        let f: SessionsPidFile = serde_json::from_str(&format!(
            "{{\"sessionId\":\"{SID}\",\"pid\":123,\"status\":\"busy\",\"pidDomain\":\"x\",\"weird\":[1]}}"
        ))
        .unwrap();
        assert_eq!(f.session_id.unwrap().to_string(), SID);
        assert_eq!(f.pid, Some(123));
        assert!(f.name.is_none());
        let empty: SessionsPidFile = serde_json::from_str("{}").unwrap();
        assert!(empty.session_id.is_none());
    }

    fn val(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn tool_activity_prefers_the_caller_title_then_the_target() {
        // The description IS the title the agent wrote for the step.
        let v = val(r#"{"uuid":"u1","type":"assistant","message":{"content":[
                {"type":"text","text":"now the counts"},
                {"type":"tool_use","name":"Bash","input":{"command":"wc -l x","description":"Count lines"}}]}}"#);
        assert_eq!(tool_activity(&v).as_deref(), Some("Count lines"));

        // No description: the tool and what it is pointed at, path by leaf.
        let v = val(r#"{"uuid":"u2","type":"assistant","message":{"content":[
                {"type":"tool_use","name":"Read","input":{"file_path":"/a/b/peek.rs","offset":9}}]}}"#);
        assert_eq!(tool_activity(&v).as_deref(), Some("Read peek.rs"));

        let v = val(r#"{"uuid":"u3","type":"assistant","message":{"content":[
                {"type":"tool_use","name":"Grep","input":{"pattern":"transcript","path":"crates"}}]}}"#);
        assert_eq!(tool_activity(&v).as_deref(), Some("Grep transcript"));

        // A heredoc command contributes its first line, never the body.
        let v = val(r#"{"uuid":"u4","type":"assistant","message":{"content":[
                {"type":"tool_use","name":"Bash","input":{"command":"python3 - <<PY\nimport os\nPY"}}]}}"#);
        assert_eq!(tool_activity(&v).as_deref(), Some("Bash python3 - <<PY"));

        // Nothing recognizable still names the tool; a textless turn is None.
        let v = val(r#"{"uuid":"u5","type":"assistant","message":{"content":[
                {"type":"tool_use","name":"StructuredOutput","input":{"findings":[]}}]}}"#);
        assert_eq!(tool_activity(&v).as_deref(), Some("StructuredOutput"));
        let v = val(r#"{"uuid":"u6","type":"assistant","message":{"content":[
                {"type":"text","text":"done"}]}}"#);
        assert_eq!(tool_activity(&v), None);
        assert_eq!(tool_activity(&val(r#"{"uuid":"u7","type":"user","message":{}}"#)), None);
    }

    #[test]
    fn a_textless_tool_call_is_a_tool_in_flight() {
        // Current Claude Code writes one record per content block, and stamps
        // the whole message's stop_reason on each — so the BLOCK is the
        // evidence, never `stop_reason: tool_use` (a mid-turn thinking record
        // carries it too).
        let v =
            val(r#"{"uuid":"u1","type":"assistant","message":{"stop_reason":"tool_use","content":[
                {"type":"tool_use","name":"Bash","input":{"command":"cargo test"}}]}}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::ToolInFlight);
        // Text beside the call still previews; the tool remains explicit state evidence.
        let v =
            val(r#"{"uuid":"u2","type":"assistant","message":{"stop_reason":"tool_use","content":[
                {"type":"text","text":"running the suite"},
                {"type":"tool_use","name":"Bash","input":{"command":"cargo test"}}]}}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::ToolInFlight);
        assert_eq!(assistant_text(&v), Some("running the suite"));
        // The two human-facing tools keep their own event.
        let v =
            val(r#"{"uuid":"u3","type":"assistant","message":{"stop_reason":"tool_use","content":[
                {"type":"tool_use","name":"AskUserQuestion","input":{}}]}}"#);
        assert_eq!(
            classify_tail_record(&v),
            TailEvent::NeedsHuman { tool: TailTool::AskUserQuestion }
        );
        // A thinking-only record is still nothing the observe tier can use.
        let v =
            val(r#"{"uuid":"u4","type":"assistant","message":{"stop_reason":"tool_use","content":[
                {"type":"thinking","thinking":"hm"}]}}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::Other);
    }

    #[test]
    fn user_prompt_is_only_the_users_own_message() {
        let v = val(
            r#"{"uuid":"u1","type":"user","message":{"role":"user","content":"enter didn't register"}}"#,
        );
        assert_eq!(user_prompt(&v).as_deref(), Some("enter didn't register"));

        // A prompt that carried an attachment keeps its text.
        let v = val(r#"{"uuid":"u2","type":"user","message":{"content":[
                {"type":"text","text":"look at this"},{"type":"image"}]}}"#);
        assert_eq!(user_prompt(&v).as_deref(), Some("look at this"));

        // The three impostors: a tool result, an injection, the Esc record.
        let v = val(r#"{"uuid":"u3","type":"user","toolUseResult":{"ok":1},"message":{"content":[
                {"type":"tool_result","content":"out"}]}}"#);
        assert_eq!(user_prompt(&v), None);
        let v = val(
            r#"{"uuid":"u4","type":"user","isMeta":true,"message":{"content":"<local-command-caveat>x"}}"#,
        );
        assert_eq!(user_prompt(&v), None);
        let v = val(
            r#"{"uuid":"u5","type":"user","interruptedMessageId":"msg_1","message":{"content":[
                {"type":"text","text":"[Request interrupted by user]"}]}}"#,
        );
        assert_eq!(user_prompt(&v), None);
        // …and the same press with no flag beside it, in the tool-use spelling
        // (the shape that reached a card as `> [Request interrupted by user for
        // tool use]`, 2026-09-04).
        let v = val(r#"{"uuid":"u5b","type":"user","message":{"content":[
                {"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#);
        assert_eq!(user_prompt(&v), None);

        // The background-task wake-up is the harness speaking, in a plain
        // string record with no flag — only its tag says so.
        let v = val(
            r#"{"uuid":"u8","type":"user","message":{"content":"<task-notification>\n<task-id>aac805ad</task-id>\n<status>completed</status>\n</task-notification>"}}"#,
        );
        assert_eq!(user_prompt(&v), None);
        let v = val(r#"{"uuid":"u9","type":"user","message":{"content":[
                {"type":"text","text":"  <task-notification><task-id>x</task-id></task-notification>"}]}}"#);
        assert_eq!(user_prompt(&v), None);

        // A compaction's summary is the harness's too (T-728, 2.1.296).
        let v = val(
            r#"{"uuid":"u10","type":"user","isCompactSummary":true,"message":{"role":"user","content":"This session is being continued from a previous conversation"}}"#,
        );
        assert_eq!(user_prompt(&v), None);

        // A subagent's prompt is not the user speaking, and neither is a
        // latch or an empty message.
        let v = val(
            r#"{"uuid":"u6","type":"user","isSidechain":true,"message":{"content":"do the thing"}}"#,
        );
        assert_eq!(user_prompt(&v), None);
        assert_eq!(user_prompt(&val(r#"{"type":"user","message":{"content":"x"}}"#)), None);
        assert_eq!(
            user_prompt(&val(r#"{"uuid":"u7","type":"user","message":{"content":"  "}}"#)),
            None
        );
    }

    #[test]
    fn pasted_content_keeps_the_exact_body_of_a_whole_paste() {
        let body = "\n  quoted é\n\n\tlast line  \n";
        let current =
            format!("\n\n<pasted_content id=\"19e3\">\n{body}\n</pasted_content id=\"19e3\">\n");
        let old = format!("<pasted_content id=x>\n{body}\n</pasted_content>");
        for prompt in [&current, &old] {
            assert_eq!(pasted_content(prompt), Some(body));
            assert_eq!(unwrap_pasted(prompt), body);
        }
        assert_eq!(pasted_content(&format!("title{current}")), None);
        assert_eq!(pasted_content(&format!("{current}\n")), None);
        assert_eq!(pasted_content(&format!("{old} and more")), None);
        assert_eq!(pasted_content("<pasted_content>\nx\n</pasted_content_extra>"), None);
    }

    #[test]
    fn user_prompt_drops_the_pasted_content_wrapper() {
        // A whole paste as Claude Code 2.1.346 records it.
        let v = val(
            r#"{"uuid":"u7","type":"user","message":{"content":"\n\n<pasted_content id=\"19e3\">\nThe question.\n\n  Indented quote.\n</pasted_content id=\"19e3\">\n"}}"#,
        );
        assert_eq!(user_prompt(&v).as_deref(), Some("The question.\n\n  Indented quote."));
        let block = "<pasted_content id=\"19e3\">\nfirst\n</pasted_content id=\"19e3\">";
        let second = "<pasted_content id=\"2\">\nsecond\n</pasted_content id=\"2\">";
        assert_eq!(unwrap_pasted(&format!("{block}\nand\n{second}")), "first\nand\nsecond");
        // A launch's brief as Claude Code 2.1.287 records it (T-893).
        let v = val(
            r#"{"uuid":"u8","type":"user","message":{"content":"Fix the card\n\n<pasted_content id=\"19e3\">\n\n\nThe brief.\n\nSecond paragraph.\n</pasted_content>"}}"#,
        );
        assert_eq!(
            user_prompt(&v).as_deref(),
            Some("Fix the card\n\nThe brief.\n\nSecond paragraph.")
        );
        // A tag inside a sentence is the person's own words, kept.
        let v = val(
            r#"{"uuid":"u9","type":"user","message":{"content":"why does <pasted_content id=x> show?"}}"#,
        );
        assert_eq!(user_prompt(&v).as_deref(), Some("why does <pasted_content id=x> show?"));
    }

    /// A `!` command and a slash command read as the person typed them, the
    /// way the `last-prompt` latch spells them; their output is nobody's
    /// words (T-1103).
    #[test]
    fn user_prompt_reads_a_command_as_typed_and_skips_its_output() {
        let v = val(
            r#"{"uuid":"b1","type":"user","message":{"content":"<bash-input>sleep 30</bash-input>"}}"#,
        );
        assert_eq!(user_prompt(&v).as_deref(), Some("! sleep 30"));
        let v = val(
            r#"{"uuid":"b2","type":"user","message":{"content":"<bash-stdout>done</bash-stdout><bash-stderr></bash-stderr>"}}"#,
        );
        assert_eq!(user_prompt(&v), None);
        let v = val(
            r#"{"uuid":"c1","type":"user","message":{"content":"<command-name>/effort</command-name>\n<command-message>effort</command-message>\n<command-args>xhigh</command-args>"}}"#,
        );
        assert_eq!(user_prompt(&v).as_deref(), Some("/effort xhigh"));
        let v = val(
            r#"{"uuid":"c2","type":"user","message":{"content":"<local-command-stdout>Set effort</local-command-stdout>"}}"#,
        );
        assert_eq!(user_prompt(&v), None);

        assert_eq!(
            user_said("<command-name>/clear</command-name><command-args></command-args>"),
            Some(Said::Command("/clear".into()))
        );
        assert_eq!(user_said("<bash-input>ls</bash-input>"), Some(Said::Shell("ls".into())));
        assert_eq!(user_said("plain words"), Some(Said::Words("plain words".into())));
        assert_eq!(user_said("<local-command-stderr>x</local-command-stderr>"), None);
        assert_eq!(user_said("\n<task-notification>\n<task-id>x</task-id>"), None);
        assert_eq!(command_words("plain words"), None);
    }

    /// T-1383: a teammate's message is a plain `user` record, no flag on it;
    /// the ticket page drew it as the person's, frame, JSON and all.
    #[test]
    fn a_teammates_message_is_never_the_persons() {
        let idle = |id: &str| {
            format!(
                "<teammate-message teammate_id=\"{id}\" color=\"cyan\">\n{{\"type\":\"idle_notification\",\"from\":\"{id}\",\"result\":\"TODO now matches <command-name>/x</command-name>\"}}\n</teammate-message>"
            )
        };
        let words = |id: &str| {
            format!("<teammate-message teammate_id=\"{id}\" color=\"purple\" summary=\"s\">\nTests slice: 10 findings\n</teammate-message>")
        };
        let lead = "Another Claude session sent a message:\n";
        let said = |body: String| match user_said(&format!("{lead}{body}")) {
            Some(Said::Peer(s)) => s,
            other => panic!("{other:?}"),
        };
        assert_eq!(said(idle("verify-ops")), "teammate verify-ops finished");
        assert_eq!(said(words("rev-tests")), "teammate rev-tests sent a message");
        assert_eq!(said(format!("{}\n{}", words("a"), idle("a"))), "teammate a sent messages");
        assert_eq!(said(format!("{}\n{}", idle("a"), idle("b"))), "teammates a and b finished");
        let many = ["a", "b", "c", "d", "e"].map(idle).join("\n");
        assert_eq!(said(many), "teammates a, b, c and 2 more finished");
        // Not the person's prompt, so a card's peek walks past it.
        let v = serde_json::json!({"uuid": "u1", "type": "user",
            "message": {"content": format!("{lead}{}", idle("verify-ops"))}});
        assert_eq!(user_prompt(&v), None);
        // A subagent's frame alone, with and without the queued command's name.
        let hand_back = "<agent-message from=\"aba04ec1a5572a690\">\n[Subagent hand-back] The report follows:\n  done\n</agent-message>";
        assert_eq!(
            peer_said(hand_back, Some("web-fetch")).as_deref(),
            Some("subagent web-fetch reported back")
        );
        assert_eq!(peer_said(hand_back, None).as_deref(), Some("a subagent reported back"));
        // The person quoting a tag mid-prompt is still the person.
        let quoted = "why does <teammate-message> show on the page?";
        assert_eq!(user_said(quoted), Some(Said::Words(quoted.into())));
    }

    #[test]
    fn uuidless_records_are_latches() {
        // A naive last-N-lines tail surfaces one of these 1 time in 4 (09 §4.2).
        let v = val(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]}}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::Latch);
        let v = val(r#"{"mode":"plan"}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::Latch);
    }

    #[test]
    fn classifier_maps_the_detection_table() {
        let v = val(r#"{"uuid":"u1","type":"assistant","message":{"content":[
                {"type":"text","text":"first"},{"type":"text","text":"last"}]}}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::AssistantText { text: "last".into() });

        let v = val(r#"{"uuid":"u2","type":"assistant","message":{"content":[
                {"type":"tool_use","name":"AskUserQuestion","input":{}}]}}"#);
        assert_eq!(
            classify_tail_record(&v),
            TailEvent::NeedsHuman { tool: TailTool::AskUserQuestion }
        );

        let v = val(r#"{"uuid":"u3","type":"assistant","message":{"content":[
                {"type":"tool_use","name":"ExitPlanMode","input":{"plan":"p"}},
                {"type":"text","text":"t"}]}}"#);
        assert_eq!(
            classify_tail_record(&v),
            TailEvent::NeedsHuman { tool: TailTool::ExitPlanMode }
        );

        let v = val(r#"{"uuid":"u4","type":"system","subtype":"turn_duration","durationMs":1}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::TurnComplete);

        let v = val(r#"{"uuid":"u5","type":"assistant","isAbortedMidStream":true,"message":{}}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::Aborted);

        // The Esc press itself (verified against a live transcript
        // 2026-08-30): a `user` record carrying `interruptedMessageId`.
        let v = val(
            r#"{"uuid":"u7","type":"user","interruptedMessageId":"msg_011","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        );
        assert_eq!(classify_tail_record(&v), TailEvent::Aborted);
        let v = val(r#"{"uuid":"u8","type":"user","interruptedMessageId":null,"message":{}}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::Other);

        // The flag is optional (census 2026-09-04): both spellings of the
        // sentence are the press on their own, with the flag null or absent.
        let v = val(
            r#"{"uuid":"u9","type":"user","interruptedMessageId":null,"message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}"#,
        );
        assert_eq!(classify_tail_record(&v), TailEvent::Aborted);
        let v = val(
            r#"{"uuid":"u10","type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        );
        assert_eq!(classify_tail_record(&v), TailEvent::Aborted);
        let v = val(
            r#"{"uuid":"u11","type":"user","message":{"content":"[Request interrupted by user]"}}"#,
        );
        assert_eq!(classify_tail_record(&v), TailEvent::Aborted);
        // A tool result that merely QUOTES the sentence is a tool result.
        let v = val(
            r#"{"uuid":"u12","type":"user","toolUseResult":{},"message":{"content":[{"type":"tool_result","content":"[Request interrupted by user]"}]}}"#,
        );
        assert_eq!(classify_tail_record(&v), TailEvent::Other);
        // And an assistant record saying the words is not an interrupt.
        let v = val(
            r#"{"uuid":"u13","type":"assistant","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}"#,
        );
        assert!(matches!(classify_tail_record(&v), TailEvent::AssistantText { .. }));

        let v = val(r#"{"uuid":"u6","type":"user","message":{}}"#);
        assert_eq!(classify_tail_record(&v), TailEvent::Other);
    }

    #[test]
    fn iso_ms_reads_claude_codes_timestamps() {
        assert_eq!(iso_ms("2026-09-05T16:56:32.998Z"), Some(1_788_627_392_998));
        assert_eq!(iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_ms("2000-03-01T00:00:00.5Z"), Some(951_868_800_500));
        assert_eq!(iso_ms("2026-09-05T16:56:32.998+03:00"), None, "only Z");
        assert_eq!(iso_ms("2026-13-05T16:56:32Z"), None);
        assert_eq!(iso_ms("not a time"), None);
    }

    #[test]
    fn turn_edge_reads_the_end_of_a_turn_and_nothing_else() {
        let j = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        // The two records a finished turn ends in on current Claude Code.
        assert_eq!(
            turn_edge(&j(
                r#"{"uuid":"u","type":"assistant","timestamp":"2026-09-05T16:56:32.998Z","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"done"}]}}"#
            )),
            TurnEdge::Done(1_788_627_392_998)
        );
        assert_eq!(
            turn_edge(&j(
                r#"{"uuid":"u","type":"system","subtype":"stop_hook_summary","timestamp":"2026-09-05T16:56:33.447Z"}"#
            )),
            TurnEdge::Done(1_788_627_393_447)
        );
        assert_eq!(
            turn_edge(&j(r#"{"uuid":"u","type":"system","subtype":"turn_duration"}"#)),
            TurnEdge::Done(0),
            "no timestamp is a zero, never a guess"
        );
        // Mid-turn: a tool call, a tool result, a prompt, an abort.
        assert_eq!(
            turn_edge(&j(
                r#"{"uuid":"u","type":"assistant","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"Bash"}]}}"#
            )),
            TurnEdge::Open
        );
        assert_eq!(
            turn_edge(&j(
                r#"{"uuid":"u","type":"assistant","message":{"stop_reason":null,"content":[]}}"#
            )),
            TurnEdge::Open
        );
        assert_eq!(
            turn_edge(&j(
                r#"{"uuid":"u","type":"user","message":{"content":[{"type":"tool_result"}]}}"#
            )),
            TurnEdge::Open
        );
        assert_eq!(
            turn_edge(&j(r#"{"uuid":"u","type":"user","message":{"content":"go"}}"#)),
            TurnEdge::Open
        );
        assert_eq!(
            turn_edge(&j(
                r#"{"uuid":"u","type":"assistant","isAbortedMidStream":true,"message":{"stop_reason":"end_turn","content":[]}}"#
            )),
            TurnEdge::Open
        );
        // Silent: latches, attachments, other system records.
        assert_eq!(turn_edge(&j(r#"{"type":"last-prompt"}"#)), TurnEdge::Unsaid);
        assert_eq!(turn_edge(&j(r#"{"uuid":"u","type":"attachment"}"#)), TurnEdge::Unsaid);
        assert_eq!(
            turn_edge(&j(r#"{"uuid":"u","type":"system","subtype":"compact_boundary"}"#)),
            TurnEdge::Unsaid
        );
        // T-728: the summary under the boundary opens no turn.
        assert_eq!(
            turn_edge(&j(
                r#"{"uuid":"u","type":"user","isCompactSummary":true,"message":{"content":"This session is being continued"}}"#
            )),
            TurnEdge::Unsaid
        );
    }

    /// T-604: a Claude 5 model's progress notes between tool calls are
    /// `thinking` blocks the server tagged `narration` in the signature, and
    /// the pane prints them as prose. Shapes from T-601's transcript (Claude
    /// Code 2.1.288, Opus 5.5): the words scrubbed, the signature prefixes
    /// real — the header is the first 32 bytes, the rest is ciphertext.
    #[test]
    fn a_progress_update_is_the_agents_words_and_private_thinking_is_not() {
        const NARRATION: &str = "CAQSqAYKEQgSGAI4AUIJbmFycmF0aW9uEgz6RfzbZ3WGlSWDhZgaDMPYsCHMosTFaCYSbyIw5iwbGg2IIGHyFn57q3rfGqRCddO0A0KzShOu2yD3Wgv4piiOp8iViofNNe3nQo3IKsQFZ5FDP5BFYQVq";
        const THINKING: &str = "CAQS3wcKEAgSGAI4AUIIdGhpbmtpbmcSDB8YT6rdRh3KJTjRCBoM8rfhnSQrS4xo2VnjIjBsRWkpUTlTCt34Y5LTY3S6oISt0dQYaNqT0JhKtJG1HNG+jGilr6Y19GRv6PC8VN4q/AZSXXadvsdJSprS54NXkquSYR2XI52WtTvAlJ1zRdHRspR2B4";
        let record = |sig: &str| {
            val(&format!(
                r#"{{"uuid":"u1","type":"assistant","message":{{"stop_reason":"tool_use","content":[
                {{"type":"thinking","thinking":"The suite is green; now the clippy pass.  ","signature":"{sig}"}}]}}}}"#
            ))
        };
        let v = record(NARRATION);
        assert_eq!(assistant_text(&v), Some("The suite is green; now the clippy pass."));
        // Words, not state: the note introduces the tool call that follows
        // it, so the observe tier still reads nothing from the record.
        assert_eq!(classify_tail_record(&v), TailEvent::Other);
        assert_eq!(assistant_text(&record(THINKING)), None, "private reasoning");
        // The shapes that carry no kind are all private: an interrupted
        // block's empty signature, Fable 5's and Opus 4.7's formats, and a
        // signature that is not base64.
        for sig in [
            "",
            "CAIS8xkKiAIIEhgCKkDvRYCjgsWA+Dm/TW5bKVqDsnRU10oXIvPpCBIUIDsvdBqR",
            "EukHCqgBCBIYAipA1D3r1rObW4SSPU+vNFd1/zldtT3WS/nuZ27bKEEgqQeuxLw6",
            "not a signature",
        ] {
            assert_eq!(assistant_text(&record(sig)), None, "{sig:?}");
        }
        let v = val(
            r#"{"uuid":"u2","type":"assistant","message":{"content":[{"type":"thinking","thinking":"hm"}]}}"#,
        );
        assert_eq!(assistant_text(&v), None, "no signature at all");
        // A 2.1.283 pair, its header one byte shorter: the same answer.
        assert_eq!(
            signature_block_kind(
                "CAQS8wYKEQgSGAI4AUIJbmFycmF0aW9uEgxt85/pr/BS8b1X7FcaDMcRkfB/WwnI"
            )
            .as_deref(),
            Some(&b"narration"[..])
        );
        assert_eq!(
            signature_block_kind(
                "CAQS+wQKEAgSGAI4AUIIdGhpbmtpbmcSDGSAfxQye8rOVXTKSRoMvkpU5WLq/C/Y"
            )
            .as_deref(),
            Some(&b"thinking"[..])
        );
        // A blank note is no words; a text block beside a note is the later
        // of the two, whichever order the blocks come in.
        let v = val(&format!(
            r#"{{"uuid":"u3","type":"assistant","message":{{"content":[
                {{"type":"thinking","thinking":"  ","signature":"{NARRATION}"}}]}}}}"#
        ));
        assert_eq!(assistant_text(&v), None);
        let v = val(&format!(
            r#"{{"uuid":"u4","type":"assistant","message":{{"content":[
                {{"type":"thinking","thinking":"first the note","signature":"{NARRATION}"}},
                {{"type":"text","text":"then the reply"}}]}}}}"#
        ));
        assert_eq!(assistant_text(&v), Some("then the reply"));
        let v = val(&format!(
            r#"{{"uuid":"u5","type":"assistant","message":{{"content":[
                {{"type":"text","text":"first the reply"}},
                {{"type":"thinking","thinking":"then the note","signature":"{NARRATION}"}}]}}}}"#
        ));
        assert_eq!(assistant_text(&v), Some("then the note"));
    }

    #[test]
    fn the_signature_readers_take_a_prefix_and_refuse_the_rest() {
        assert_eq!(base64_prefix("QUJDRA==", 64), b"ABCD");
        assert_eq!(base64_prefix("QUI", 64), b"AB", "a short last group yields its whole bytes");
        assert_eq!(base64_prefix("QUJD", 2), b"A", "the cap is in characters");
        assert_eq!(base64_prefix("QU/D-_", 64).len(), 4, "both alphabets");
        assert!(base64_prefix("", 64).is_empty());
        // Field 2 after a varint field; a wanted field cut off by the buffer
        // is a prefix, any other cut-off field ends the walk.
        assert_eq!(proto_field(&[0x08, 0x04, 0x12, 0x03, b'a', b'b', b'c'], 2), Some(&b"abc"[..]));
        assert_eq!(proto_field(&[0x12, 0x09, b'a', b'b'], 2), Some(&b"ab"[..]));
        assert_eq!(proto_field(&[0x0a, 0x09, b'a', b'b'], 2), None);
        assert_eq!(proto_field(&[0x3f, 0x01], 2), None, "wire type 7");
        assert_eq!(proto_field(&[0x08, 0x80], 2), None, "a varint cut off");
        assert_eq!(proto_field(&[], 2), None);
    }
}
