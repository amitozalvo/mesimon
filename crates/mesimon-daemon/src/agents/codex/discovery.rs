//! Bounded native Codex rollout discovery. History provides previews and identity,
//! never sufficient evidence to release a checkout or declare a live turn idle.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mesimon_core::board::AgentProvider;
use mesimon_core::command::ExternalItem;
use serde_json::Value;
use sha2::{Digest, Sha256};

const HEAD_BYTES: u64 = 128 * 1024;
const TAIL_BYTES: u64 = 256 * 1024;
const SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 8192;
const MAX_FILES: usize = 2048;
const PROCESS_BYTES: usize = 1024 * 1024;

pub fn codex_home() -> PathBuf {
    std::env::var_os("MESIMON_CODEX_HOME")
        .or_else(|| std::env::var_os("CODEX_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex")
        })
}

/// An unavailable process inventory is different from an empty inventory.
/// Callers must require explicit confirmation for both Live and Unknown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ownership {
    Clear,
    Live(i32),
    Unknown,
}

impl Ownership {
    pub fn hold_message(&self) -> Option<String> {
        match self {
            Self::Clear => None,
            Self::Live(pid) => Some(format!("Codex process {pid} may own this conversation")),
            Self::Unknown => Some("Codex conversation ownership could not be established".into()),
        }
    }
}

#[derive(Debug)]
struct Head {
    id: String,
    cwd: String,
    at_ms: Option<u64>,
}

fn head(bytes: &[u8]) -> Option<Head> {
    for line in bytes.split(|b| *b == b'\n') {
        let Ok(value) = serde_json::from_slice::<Value>(line) else { continue };
        if value["type"] != "session_meta" {
            continue;
        }
        if value["payload"]["thread_source"] == "system" {
            return None;
        }
        // A side chat (T-1571) belongs to the conversation it is attached to,
        // never a conversation of its own to take over: Codex 0.171 marks an
        // attached fork `attached_thread`, and the TUI's side chats carry its
        // `tui_side_chat` source.
        if value["payload"]["attached_thread"] == true
            || value["payload"]["thread_source"] == "tui_side_chat"
        {
            return None;
        }
        let id = value["payload"]["id"].as_str()?;
        let cwd = value["payload"]["cwd"].as_str()?;
        if id.is_empty()
            || id.len() > 1024
            || id.chars().any(char::is_control)
            || value["payload"]["session_id"].as_str().is_some_and(|alias| alias != id)
            || !Path::new(cwd).is_absolute()
        {
            return None;
        }
        let at_ms = value["timestamp"].as_str().and_then(mesimon_core::usage::rfc3339_ms);
        return Some(Head { id: id.into(), cwd: cwd.into(), at_ms });
    }
    None
}

fn selector(id: &str) -> uuid::Uuid {
    let mut hash = Sha256::new();
    hash.update(b"mesimon:external:codex\0");
    hash.update(id.as_bytes());
    let digest = hash.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    // UUID version 8 reserves application-specific deterministic identifiers.
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes)
}

fn window(path: &Path, tail: bool, budget: &mut u64) -> Option<Vec<u8>> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let limit = if tail { TAIL_BYTES } else { HEAD_BYTES }.min(*budget);
    if limit == 0 {
        return None;
    }
    let start = if tail { len.saturating_sub(limit) } else { 0 };
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).ok()?;
    *budget = budget.saturating_sub(bytes.len() as u64);
    if start > 0 {
        // Never interpret a partial first JSON record after seeking into a tail.
        let end = bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |p| p + 1);
        bytes.drain(..end);
    }
    Some(bytes)
}

fn display(text: &str, max: usize) -> String {
    mesimon_core::text::scrub_cells(text, false).chars().take(max).collect()
}

#[derive(Default)]
struct Tail {
    assistant: Option<String>,
    user: Option<String>,
    key: Option<u64>,
}

fn tail(bytes: &[u8]) -> Tail {
    let mut result = Tail::default();
    for line in bytes.split(|b| *b == b'\n').rev() {
        let Ok(value) = serde_json::from_slice::<Value>(line) else { continue };
        let payload = &value["payload"];
        if value["type"] == "response_item" && payload["type"] == "message" {
            let role = payload["role"].as_str().unwrap_or_default();
            if role != "assistant" && role != "user" {
                continue;
            }
            let Some(content) = payload["content"].as_array() else { continue };
            let text = content
                .iter()
                .filter(|part| part["type"] == "output_text" || part["type"] == "input_text")
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if text.trim().is_empty() {
                continue;
            }
            if role == "assistant" && result.assistant.is_none() {
                // The transcript preview reads Markdown. Keep its lines and
                // shapes until the client lays out the text. Census still
                // uses `display` to make a single safe row from these words.
                let text = mesimon_core::text::scrub_lines(&text.replace('\t', " "));
                result.assistant = Some(text.chars().take(4096).collect());
                result.key = Some(u64::from_le_bytes(
                    Sha256::digest(line)[..8].try_into().expect("hash length"),
                ));
            } else if role == "user" && result.user.is_none() {
                result.user = Some(display(&text, 160));
            }
        }
        if result.assistant.is_some() && result.user.is_some() {
            break;
        }
    }
    result
}

/// What one rollout record shows on a phone's transcript (T-626). Every
/// rollout carries its conversation as `response_item`s (a forked or a
/// resumed thread may carry no `event_msg` copy of them): a message from the
/// person or the agent, and a tool call. The context Codex writes as the
/// person's (`<environment_context>`, the AGENTS.md text) is not a row.
pub fn rows(at: u64, v: &Value) -> Vec<mesimon_core::mesophon::TranscriptRow> {
    use mesimon_core::mesophon::{RowKind, TranscriptRow};
    let ms = v["timestamp"].as_str().and_then(mesimon_core::adopt::iso_ms);
    let row = |kind, text: &str| TranscriptRow::new(at, kind, text, ms);
    let tool = |text: &str| TranscriptRow::tool(at, text, ms);
    let first_line = |t: &str| t.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string);
    let p = &v["payload"];
    let one = match (v["type"].as_str(), p["type"].as_str()) {
        (Some("response_item"), Some("message")) => {
            let parts = p["content"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            let text = parts
                .iter()
                .filter(|part| part["type"] == "output_text" || part["type"] == "input_text")
                .filter_map(|part| part["text"].as_str())
                .filter(|t| !t.starts_with("<image") && !t.starts_with("</image"))
                .collect::<Vec<_>>()
                .join("\n");
            let text = text.trim();
            match p["role"].as_str() {
                Some("assistant") => row(RowKind::Reply, text),
                Some("user") => {
                    if let Some(command) = mesimon_core::adopt::command_words(text) {
                        row(RowKind::Notice, &command)
                    } else if text.starts_with('<')
                        || text.starts_with("# AGENTS.md")
                        // `turn_aborted` is the interrupt's row.
                        || text.starts_with("[Request interrupted by user")
                    {
                        None
                    } else {
                        row(RowKind::Prompt, text)
                    }
                }
                _ => None,
            }
        }
        (Some("response_item"), Some("function_call")) => {
            let name = p["name"].as_str().unwrap_or("tool");
            let args: Value = p["arguments"]
                .as_str()
                .and_then(|a| serde_json::from_str(a).ok())
                .unwrap_or_default();
            if let Some(reason) =
                args["reason"].as_str().filter(|_| mesimon_core::mesophon::is_raise_hand(name))
            {
                return TranscriptRow::hand(at, name, reason, ms);
            }
            // A raise with no reason to read: its name alone (T-1884).
            if mesimon_core::mesophon::is_raise_hand(name) {
                return tool(name).into_iter().collect();
            }
            let raw = match &args["command"] {
                Value::Array(argv) => argv.last().and_then(Value::as_str),
                Value::String(c) => Some(c.as_str()),
                _ => args.as_object().and_then(|o| o.values().find_map(Value::as_str)),
            };
            // A raise inside a command's words is labelled as one (T-1884).
            if let Some(row) = raw.and_then(|w| raise_row(at, w, ms)) {
                return row;
            }
            let what = raw.and_then(first_line);
            tool(&what.map_or(name.to_string(), |w| format!("{name} {w}")))
        }
        (Some("response_item"), Some("custom_tool_call")) => {
            let name = p["name"].as_str().unwrap_or("tool");
            // A raise made from code (T-1884): the row is the tool's name and
            // its reason, as a `function_call`'s; its arguments, a hand's
            // detail among them, are never copied into the row.
            if let Some(row) = p["input"].as_str().and_then(|w| raise_row(at, w, ms)) {
                return row;
            }
            let what = p["input"].as_str().and_then(first_line);
            tool(&what.map_or(name.to_string(), |w| format!("{name} {w}")))
        }
        (Some("response_item"), Some("web_search_call")) => {
            let query = p["action"]["query"].as_str().unwrap_or_default();
            tool(&format!("web search {query}"))
        }
        (Some("event_msg"), Some("turn_aborted")) => row(RowKind::Notice, "interrupted"),
        (Some("compacted"), _) => row(RowKind::Notice, "conversation compacted"),
        _ => None,
    };
    one.into_iter().collect()
}

/// The row for words that mention `raise_hand` (T-1884): the tool's name
/// and its reason where the call and its top-level `reason` literal are
/// read for certain, else the fixed label alone. Never the words.
fn raise_row(
    at: u64,
    input: &str,
    ms: Option<u64>,
) -> Option<Vec<mesimon_core::mesophon::TranscriptRow>> {
    use mesimon_core::mesophon::TranscriptRow;
    let (name, reason) = raise_in_code(input)?;
    Some(match reason {
        Some(reason) => TranscriptRow::hand(at, &name, &reason, ms),
        None => TranscriptRow::tool(at, &name, ms).into_iter().collect(),
    })
}

/// The label a raise falls back to where its call is not read for certain.
const RAISE_LABEL: &str = "raise_hand";

/// A `raise_hand` in a code cell's input: the tool's name as the code
/// spells it, and the reason where it is one plain string literal among the
/// call's top-level keys. `None` where the input never names `raise_hand`;
/// where it does but the call is not read for certain (no call, two, one
/// whose argument is no object literal), the fixed label and no reason.
fn raise_in_code(input: &str) -> Option<(String, Option<String>)> {
    if !input.contains(RAISE_LABEL) {
        return None;
    }
    let code: Vec<char> = input.chars().collect();
    let calls = raise_calls(&code);
    let [(name, args)] = calls.as_slice() else {
        return Some((RAISE_LABEL.to_string(), None));
    };
    Some((name.clone(), top_level_reason(&code, *args)))
}

/// The transcript conceals even ambiguous mentions of a hand. For work
/// attribution require an actual call, so e.g. a search for "raise_hand"
/// after the hand still counts as a tool.
pub(super) fn calls_raise_hand(input: &str) -> bool {
    input.contains(RAISE_LABEL)
        && raise_calls(&input.chars().collect::<Vec<_>>())
            .iter()
            .any(|(name, _)| mesimon_core::mesophon::is_raise_hand(name))
}

fn raise_calls(code: &[char]) -> Vec<(String, usize)> {
    let mut calls = Vec::new();
    let mut i = 0;
    while i < code.len() {
        if let Some(end) = skip_quoted(code, i) {
            i = end;
            continue;
        }
        if is_ident(code[i]) && (i == 0 || !is_ident(code[i - 1])) {
            let start = i;
            while i < code.len() && is_ident(code[i]) {
                i += 1;
            }
            let word: String = code[start..i].iter().collect();
            let open = skip_blank(code, i);
            if word.ends_with(RAISE_LABEL) && code.get(open) == Some(&'(') {
                calls.push((word, open + 1));
            }
            continue;
        }
        i += 1;
    }
    calls
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

fn skip_blank(code: &[char], mut i: usize) -> usize {
    loop {
        while code.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        match skip_quoted(code, i) {
            Some(end) if code[i] == '/' => i = end,
            _ => return i,
        }
    }
}

/// Past a string literal or a comment starting at `i`, where one does.
fn skip_quoted(code: &[char], i: usize) -> Option<usize> {
    match (code.get(i)?, code.get(i + 1)) {
        ('/', Some('/')) => {
            Some(code[i..].iter().position(|c| *c == '\n').map_or(code.len(), |n| i + n + 1))
        }
        ('/', Some('*')) => Some(
            (i + 2..code.len().saturating_sub(1))
                .find(|&j| code[j] == '*' && code[j + 1] == '/')
                .map_or(code.len(), |j| j + 2),
        ),
        (q @ ('"' | '\'' | '`'), _) => {
            let mut j = i + 1;
            while j < code.len() {
                match code[j] {
                    '\\' => j += 2,
                    c if c == *q => return Some(j + 1),
                    _ => j += 1,
                }
            }
            Some(code.len())
        }
        _ => None,
    }
}

/// A string literal's words at `i`, and where it ends: `None` for a
/// template with a `${…}` in it, whose words the code builds.
fn literal(code: &[char], i: usize) -> Option<(String, usize)> {
    let q = *code.get(i).filter(|q| matches!(q, '"' | '\'' | '`'))?;
    let mut out = String::new();
    let mut j = i + 1;
    while j < code.len() {
        match code[j] {
            '\\' => {
                out.push(match code.get(j + 1)? {
                    'n' => '\n',
                    't' => '\t',
                    c => *c,
                });
                j += 2;
            }
            '$' if q == '`' && code.get(j + 1) == Some(&'{') => return None,
            c if c == q => return Some((out, j + 1)),
            c => {
                out.push(c);
                j += 1;
            }
        }
    }
    None
}

/// The call's `reason`: the object literal its arguments open with, read
/// key by key at its top level, nested values and strings skipped whole.
/// `None` unless exactly one `reason` key holds one plain literal.
fn top_level_reason(code: &[char], args: usize) -> Option<String> {
    let mut i = skip_blank(code, args);
    if code.get(i) != Some(&'{') {
        return None;
    }
    i += 1;
    let mut reason = None;
    let mut seen = 0;
    loop {
        i = skip_blank(code, i);
        match code.get(i)? {
            '}' => break,
            ',' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        // The key: a name, or a quoted one.
        let key = if let Some((k, end)) = literal(code, i) {
            i = end;
            k
        } else {
            let start = i;
            while code.get(i).is_some_and(|c| is_ident(*c)) {
                i += 1;
            }
            if i == start {
                return None;
            }
            code[start..i].iter().collect()
        };
        i = skip_blank(code, i);
        if code.get(i) != Some(&':') {
            // A shorthand or a spread: nothing this reads for certain.
            return None;
        }
        i = skip_blank(code, i + 1);
        let value_start = i;
        // The value, to the comma or brace that ends it at this depth.
        let mut depth = 0usize;
        while let Some(&c) = code.get(i) {
            if let Some(end) = skip_quoted(code, i) {
                i = end;
                continue;
            }
            match c {
                '{' | '[' | '(' => depth += 1,
                '}' | ']' | ')' if depth == 0 => break,
                '}' | ']' | ')' => depth -= 1,
                ',' if depth == 0 => break,
                _ => {}
            }
            i += 1;
        }
        if key == "reason" {
            seen += 1;
            reason = literal(code, value_start)
                .filter(|(_, end)| skip_blank(code, *end) == i)
                .map(|(words, _)| words);
        }
    }
    reason.filter(|_| seen == 1)
}

/// Read-only native history preview. No transcript event changes board state.
pub fn read_preview(path: &Path) -> Option<super::super::AgentPreview> {
    let mut budget = HEAD_BYTES + TAIL_BYTES;
    head(&window(path, false, &mut budget)?)?;
    let parsed = tail(&window(path, true, &mut budget)?);
    Some(super::super::AgentPreview {
        text: parsed.assistant,
        activity: None,
        reply_key: parsed.key,
        said_ms: None,
        step: None,
        thought: false,
        activity_row: None,
    })
}

pub fn current_rollout(path: &Path) -> PathBuf {
    rollout_chain(path).pop().unwrap_or_else(|| path.to_path_buf())
}

/// The selected thread's native files in creation order, from any known segment.
/// Codex gives each continuation an opaque suffix and dates its own session header.
/// File modification time breaks ties and covers older headers without a date.
pub(crate) fn rollout_chain(path: &Path) -> Vec<PathBuf> {
    let mut budget = SCAN_BYTES;
    let Some((original, modified)) = rollout_head(path, &mut budget) else {
        return vec![path.to_path_buf()];
    };
    let Some(directory) = path.parent() else { return vec![path.to_path_buf()] };
    let root = directory
        .ancestors()
        .nth(3)
        .filter(|root| root.file_name().is_some_and(|name| name == "sessions"))
        .unwrap_or(directory);
    let mut found = vec![(rollout_order(&original, modified), path.to_path_buf())];
    let marker = format!("-{}", original.id);
    for candidate in rollout_paths(root, if root == directory { 0 } else { 3 }) {
        if candidate == path {
            continue;
        }
        let matches = candidate.file_stem().and_then(|name| name.to_str()).is_some_and(|name| {
            name.starts_with("rollout-")
                && name
                    .rsplit_once(&marker)
                    .is_some_and(|(_, suffix)| suffix.is_empty() || suffix.starts_with('_'))
        });
        if !matches {
            continue;
        }
        let Some((next, modified)) = rollout_head(&candidate, &mut budget) else {
            continue;
        };
        if next.id == original.id && next.cwd == original.cwd {
            found.push((rollout_order(&next, modified), candidate));
        }
    }
    found.sort_unstable();
    found.into_iter().map(|(_, path)| path).collect()
}

fn rollout_head(path: &Path, budget: &mut u64) -> Option<(Head, std::time::SystemTime)> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    Some((head(&window(path, false, budget)?)?, meta.modified().ok()?))
}

fn rollout_order(head: &Head, modified: std::time::SystemTime) -> (u64, std::time::SystemTime) {
    (head.at_ms.or_else(|| mesimon_core::clock::epoch_ms(modified)).unwrap_or(0), modified)
}

/// Scan only native sessions, at the documented year/month/day depth. Symlinks,
/// unreadable records, oversized heads and unrelated repository roots are skipped.
pub fn scan(home: &Path, roots: &[PathBuf], known: &dyn Fn(&str) -> bool) -> Vec<ExternalItem> {
    let paths = rollout_paths(&home.join("sessions"), 3);
    let inventory = ProcessInventory::read();
    scan_paths(paths, roots, known, &inventory)
}

fn rollout_paths(root: &Path, max_depth: usize) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    let mut entries = 0;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(children) = std::fs::read_dir(dir) else { continue };
        for child in children.flatten() {
            entries += 1;
            if entries > MAX_ENTRIES || paths.len() >= MAX_FILES {
                break;
            }
            let Ok(kind) = child.file_type() else { continue };
            if kind.is_dir() && depth < max_depth {
                stack.push((child.path(), depth + 1));
            } else if kind.is_file() && child.path().extension().is_some_and(|ext| ext == "jsonl") {
                paths.push(child.path());
            }
        }
        if entries > MAX_ENTRIES || paths.len() >= MAX_FILES {
            break;
        }
    }
    paths
}

fn scan_paths(
    paths: Vec<PathBuf>,
    roots: &[PathBuf],
    known: &dyn Fn(&str) -> bool,
    inventory: &ProcessInventory,
) -> Vec<ExternalItem> {
    let mut budget = SCAN_BYTES;
    let mut found: HashMap<String, ExternalItem> = HashMap::new();
    for path in paths {
        let Some(parsed) = window(&path, false, &mut budget).and_then(|bytes| head(&bytes)) else {
            continue;
        };
        if known(&parsed.id) || !mesimon_core::adopt::cwd_matches(&parsed.cwd, roots) {
            continue;
        }
        let Ok(meta) = path.metadata() else { continue };
        let Some(mtime_ms) = meta.modified().ok().and_then(mesimon_core::clock::epoch_ms) else {
            continue;
        };
        if found.get(&parsed.id).is_some_and(|old| old.mtime_ms >= mtime_ms) {
            continue;
        }
        let tail = window(&path, true, &mut budget).map(|bytes| tail(&bytes)).unwrap_or_default();
        let preview = tail
            .assistant
            .map(|text| display(&text, 160))
            .or_else(|| tail.user.map(|text| display(&format!("> {text}"), 160)));
        let ownership = inventory.owner(&parsed.id, Path::new(&parsed.cwd), &path);
        found.insert(
            parsed.id.clone(),
            ExternalItem {
                id: selector(&parsed.id),
                provider: AgentProvider::Codex,
                conversation_id: parsed.id,
                cwd: parsed.cwd,
                transcript_path: path.to_string_lossy().into_owned(),
                mtime_ms,
                preview,
                name: None,
                running_elsewhere: ownership != Ownership::Clear,
            },
        );
        if budget == 0 {
            break;
        }
    }
    let mut items: Vec<_> = found.into_values().collect();
    items.sort_by(|a, b| b.mtime_ms.cmp(&a.mtime_ms).then(a.id.cmp(&b.id)));
    items
}

/// Fresh inventory for takeover. The result is only a duplicate-writer guard,
/// never state evidence and never authority to kill an external process.
pub fn external_owner(
    conversation: &str,
    cwd: &Path,
    transcript: &Path,
    own_pane: Option<i32>,
) -> Ownership {
    let mut inventory = ProcessInventory::read();
    if let Some(pane) = own_pane {
        inventory.exclude_pane(pane);
    }
    inventory.owner(conversation, cwd, transcript)
}

#[derive(Default)]
struct ProcessInventory {
    complete: bool,
    processes: Vec<Process>,
    parents: HashMap<i32, i32>,
}

#[derive(Default)]
struct Process {
    pid: i32,
    args: String,
    cwd: Option<PathBuf>,
    files: Vec<PathBuf>,
    inspected: bool,
}

impl ProcessInventory {
    fn read() -> Self {
        let Some(output) = bounded_output("ps", &["-axo", "pid=,ppid=,comm="]) else {
            return Self::default();
        };
        let configured = std::env::var_os("MESIMON_CODEX_BIN").map(PathBuf::from);
        let configured_name = configured.as_deref().and_then(Path::file_name);
        let mut processes = Vec::new();
        let mut parents = HashMap::new();
        for line in output.lines() {
            let line = line.trim();
            let Some((pid, command)) = line.split_once(char::is_whitespace) else { continue };
            let Ok(pid) = pid.parse::<i32>() else { continue };
            let Some((parent, command)) = command.trim_start().split_once(char::is_whitespace)
            else {
                continue;
            };
            let Ok(parent) = parent.parse::<i32>() else { continue };
            parents.insert(pid, parent);
            let name = Path::new(command.trim()).file_name();
            if name.is_some_and(|name| name == "codex" || Some(name) == configured_name) {
                processes.push(Process { pid, ..Process::default() });
            }
        }
        if processes.is_empty() {
            return Self { complete: true, processes, parents };
        }
        if processes.len() > 256 {
            return Self::default();
        }
        let pids =
            processes.iter().map(|process| process.pid.to_string()).collect::<Vec<_>>().join(",");
        let Some(args) = bounded_output("ps", &["-ww", "-p", &pids, "-o", "pid=,args="]) else {
            return Self::default();
        };
        for line in args.lines() {
            let Some((pid, args)) = line.trim().split_once(char::is_whitespace) else { continue };
            if let Some(process) =
                pid.parse::<i32>().ok().and_then(|pid| processes.iter_mut().find(|p| p.pid == pid))
            {
                process.args = args.trim().into();
            }
        }
        let Some(files) = bounded_output("lsof", &["-nP", "-a", "-p", &pids, "-F", "pfn"]) else {
            return Self { complete: false, processes, parents };
        };
        parse_lsof(&files, &mut processes);
        Self { complete: true, processes, parents }
    }

    /// The native writer is below the runtime and may have a Node launcher
    /// between them. Keep every parent, not only Codex processes, and remove
    /// the whole owned tree before looking for any other matching writer.
    fn exclude_pane(&mut self, pane: i32) {
        if pane <= 1 || !self.parents.contains_key(&pane) {
            return;
        }
        self.processes.retain(|process| {
            let mut pid = process.pid;
            for _ in 0..self.parents.len() {
                if pid == pane {
                    return false;
                }
                let Some(&parent) = self.parents.get(&pid) else { break };
                if parent <= 1 || parent == pid {
                    break;
                }
                pid = parent;
            }
            true
        });
    }

    fn owner(&self, conversation: &str, cwd: &Path, transcript: &Path) -> Ownership {
        let mut uncertain = !self.complete;
        for process in &self.processes {
            if (transcript.is_absolute()
                && process
                    .files
                    .iter()
                    .any(|file| file.is_absolute() && same_path(file, transcript)))
                || process.args.split_whitespace().any(|arg| arg == conversation)
            {
                return Ownership::Live(process.pid);
            }
            // An app-server can retain threads whose rollouts are currently closed.
            // A different cwd cannot prove that it does not own this conversation.
            // A shared cwd likewise identifies only a possible owner: another
            // conversation can legitimately work in that same checkout.
            if !process.inspected
                || process.cwd.is_none()
                || process.cwd.as_deref().is_some_and(|path| same_path(path, cwd))
                || process.args.is_empty()
                || process
                    .args
                    .split_whitespace()
                    .any(|arg| arg == "app-server" || arg == "--remote")
            {
                uncertain = true;
            }
        }
        if uncertain {
            Ownership::Unknown
        } else {
            Ownership::Clear
        }
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    left == right
        || left.canonicalize().ok().zip(right.canonicalize().ok()).is_some_and(|(a, b)| a == b)
}

fn parse_lsof(text: &str, processes: &mut [Process]) {
    let mut current = None;
    let mut cwd = false;
    for line in text.lines() {
        if let Some(pid) = line.strip_prefix('p') {
            current =
                pid.parse::<i32>().ok().and_then(|pid| processes.iter().position(|p| p.pid == pid));
        } else if let Some(fd) = line.strip_prefix('f') {
            cwd = fd == "cwd";
        } else if let (Some(name), Some(index)) = (line.strip_prefix('n'), current) {
            if cwd {
                processes[index].cwd = Some(name.into());
            } else {
                processes[index].files.push(name.into());
            }
            processes[index].inspected = true;
        }
    }
}

/// Read-only process commands have a hard deadline and output limit. Nonblocking
/// reads avoid pipe saturation; failed/denied/timed-out commands mean Unknown.
fn bounded_output(program: &str, args: &[&str]) -> Option<String> {
    use std::os::fd::AsRawFd;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let fd = stdout.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(750);
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    let result = loop {
        match stdout.read(&mut chunk) {
            Ok(0) => match child.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) => {}
                Err(_) => break false,
            },
            Ok(size) => {
                bytes.extend_from_slice(&chunk[..size]);
                if bytes.len() > PROCESS_BYTES {
                    break false;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => break false,
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    if !result {
        let _ = child.kill();
    }
    let _ = child.wait();
    result.then(|| String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(id: &str, cwd: &str) -> String {
        json!({"timestamp":"2026-09-10T00:00:00Z","type":"session_meta",
            "payload":{"id":id,"session_id":id,"cwd":cwd,"source":"vscode",
                "thread_source":"user","originator":"codex-tui","history_mode":"paginated",
                "cli_version":"0.153.4"}})
        .to_string()
    }
    fn reply(role: &str, text: &str) -> String {
        json!({"timestamp":"2026-09-10T00:01:00Z","type":"response_item",
            "payload":{"type":"message","role":role,"content":[{"type":if role == "assistant" {"output_text"} else {"input_text"},"text":text}]}}).to_string()
    }

    fn rollout(path: &Path, id: &str, cwd: &str, text: &str, seconds: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("{}\n{}\n", record(id, cwd), reply("assistant", text)))
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn current_rollout_follows_only_newer_matching_native_history() {
        let directory = tempfile::tempdir().unwrap();
        let sessions = directory.path().join("sessions");
        let original = sessions.join("2026/10/16/rollout-start-thread.jsonl");
        rollout(&original, "thread", "/repo", "Original", 100);
        assert_eq!(current_rollout(&original), original);
        let continued = sessions.join("2026/10/17/rollout-next-thread_segment.jsonl");
        rollout(&continued, "thread", "/repo", "Continued", 200);
        let sibling = continued.parent().unwrap();
        rollout(&sibling.join("rollout-old-thread_segment.jsonl"), "thread", "/repo", "Old", 50);
        rollout(&sibling.join("rollout-fork-thread_segment.jsonl"), "fork", "/repo", "Fork", 300);
        rollout(
            &sibling.join("rollout-other-thread_segment.jsonl"),
            "thread",
            "/other",
            "Other",
            300,
        );
        rollout(
            &sibling.join("rollout-prefix-thread-extra.jsonl"),
            "thread",
            "/repo",
            "Prefix",
            300,
        );
        let system = sibling.join("rollout-system-thread_segment.jsonl");
        let mut metadata: Value = serde_json::from_str(&record("thread", "/repo")).unwrap();
        metadata["payload"]["thread_source"] = "system".into();
        std::fs::write(&system, format!("{metadata}\n")).unwrap();
        std::fs::write(sibling.join("rollout-partial-thread_segment.jsonl"), "{\"type\":").unwrap();
        let outside = directory.path().join("outside.jsonl");
        rollout(&outside, "thread", "/repo", "Linked", 400);
        std::os::unix::fs::symlink(&outside, sibling.join("rollout-link-thread_segment.jsonl"))
            .unwrap();
        std::os::unix::fs::symlink(directory.path(), sessions.join("linked")).unwrap();
        assert_eq!(current_rollout(&original), continued);
        assert_eq!(current_rollout(&continued), continued);
        let absent = directory.path().join("absent.jsonl");
        assert_eq!(current_rollout(&absent), absent);
    }

    #[test]
    fn remote_transcript_resets_offsets_when_codex_continues_in_another_rollout() {
        use crate::agents::{read_transcript_reply, transcript};
        use mesimon_core::board::SessionKind;
        use mesimon_core::mesophon::Reply;

        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("rollout-start-thread.jsonl");
        rollout(&original, "thread", "/repo", "Original", 100);
        let before_rotation = std::fs::read(&original).unwrap();
        let Reply::Transcript { conversation: old_name, end: old_end, .. } =
            read_transcript_reply(SessionKind::Codex, &original, transcript::Ask::default(), None)
                .unwrap()
        else {
            panic!("transcript reply")
        };
        let continued = directory.path().join("rollout-next-thread_segment.jsonl");
        rollout(&continued, "thread", "/repo", "Continued", 200);
        let Reply::Transcript { conversation, rows, end, .. } = read_transcript_reply(
            SessionKind::Codex,
            &original,
            transcript::Ask { after: Some(old_end), before: Some(1), ..Default::default() },
            Some(&old_name),
        )
        .unwrap() else {
            panic!("continued transcript")
        };
        assert_ne!(conversation, old_name);
        assert_eq!(conversation, transcript::conversation(&continued.to_string_lossy()));
        assert_eq!(rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>(), ["Continued"]);
        use std::io::Write;
        writeln!(
            std::fs::OpenOptions::new().append(true).open(&continued).unwrap(),
            "{}",
            reply("assistant", "Newest")
        )
        .unwrap();
        let Reply::Transcript { rows, .. } = read_transcript_reply(
            SessionKind::Codex,
            &original,
            transcript::Ask { after: Some(end), ..Default::default() },
            Some(&conversation),
        )
        .unwrap() else {
            panic!("appended transcript")
        };
        assert_eq!(rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>(), ["Newest"]);
        let Reply::Transcript { rows, .. } = read_transcript_reply(
            SessionKind::Codex,
            &original,
            transcript::Ask { before: Some(end), ..Default::default() },
            None,
        )
        .unwrap() else {
            panic!("older transcript")
        };
        assert_eq!(rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>(), ["Continued"]);
        assert_eq!(std::fs::read(&original).unwrap(), before_rotation);
    }

    #[test]
    fn opaque_identity_comes_from_metadata_not_filename() {
        let parsed = head(record("opaque-session:alpha", "/fixture/repo").as_bytes()).unwrap();
        assert_eq!(parsed.id, "opaque-session:alpha");
        assert_eq!(selector(&parsed.id), selector("opaque-session:alpha"));
        assert_ne!(selector(&parsed.id), selector("opaque-session:beta"));
        assert!(head(record("", "/fixture/repo").as_bytes()).is_none());
        assert!(head(record("valid", "relative/repo").as_bytes()).is_none());
        let mut system: Value = serde_json::from_str(&record("system", "/fixture/repo")).unwrap();
        system["payload"]["thread_source"] = "system".into();
        assert!(head(system.to_string().as_bytes()).is_none());
        system["payload"]["thread_source"] = "user".into();
        system["payload"]["session_id"] = "conflicting-id".into();
        assert!(head(system.to_string().as_bytes()).is_none());
    }

    #[test]
    fn preview_ignores_tool_output_and_malformed_tail_and_scrubs_controls() {
        let text = format!(
            "{}\n{}\n{}\n{{broken",
            reply("user", "Synthetic request"),
            reply("assistant", "Fixture reply\u{1b}[31m red"),
            json!({"type":"response_item","payload":{"type":"function_call_output","output":"Fake later reply"}})
        );
        let parsed = tail(text.as_bytes());
        assert_eq!(parsed.assistant.as_deref(), Some("Fixture reply[31m red"));
        assert!(!parsed.assistant.as_ref().unwrap().contains('\u{1b}'));
        assert_eq!(parsed.user.as_deref(), Some("Synthetic request"));
        assert!(parsed.key.is_some());
    }

    #[test]
    fn uncertain_process_inventory_cannot_authorize_takeover() {
        let cwd = Path::new("/fixture/repo");
        let rollout = Path::new("/fixture/history.jsonl");
        assert_eq!(ProcessInventory::default().owner("opaque", cwd, rollout), Ownership::Unknown);
        let mut inventory = ProcessInventory { complete: true, ..ProcessInventory::default() };
        assert_eq!(inventory.owner("opaque", cwd, rollout), Ownership::Clear);
        inventory.processes.push(Process {
            pid: 12,
            args: "codex app-server".into(),
            cwd: Some("/other/repo".into()),
            inspected: true,
            files: vec![],
        });
        assert_eq!(inventory.owner("opaque", cwd, rollout), Ownership::Unknown);
        inventory.processes[0].files.push(rollout.into());
        assert_eq!(inventory.owner("opaque", cwd, rollout), Ownership::Live(12));
        inventory.processes[0].files = vec![PathBuf::new()];
        inventory.processes[0].args = "codex app-server".into();
        assert_eq!(
            inventory.owner("opaque", cwd, Path::new("")),
            Ownership::Unknown,
            "an unnamed lsof descriptor cannot own a missing transcript path"
        );
        inventory.processes[0].files.clear();
        inventory.processes[0].args = "codex resume opaque".into();
        assert_eq!(inventory.owner("opaque", cwd, rollout), Ownership::Live(12));
        inventory.processes[0].args = "codex resume opaque-prefix".into();
        assert_eq!(inventory.owner("opaque", cwd, rollout), Ownership::Clear);
        inventory.processes[0].cwd = Some(cwd.into());
        assert_eq!(
            inventory.owner("opaque", cwd, rollout),
            Ownership::Unknown,
            "a different conversation in the same checkout is only a possible owner"
        );
        inventory.processes[0].files.push(rollout.into());
        assert_eq!(inventory.owner("opaque", cwd, rollout), Ownership::Live(12));
    }

    #[test]
    fn pane_descendants_are_ours_but_another_writer_still_blocks() {
        let cwd = Path::new("/fixture/repo");
        let rollout = Path::new("/fixture/history.jsonl");
        let writer = |pid| Process {
            pid,
            args: "codex app-server".into(),
            cwd: Some(cwd.into()),
            files: vec![rollout.into()],
            inspected: true,
        };
        let inventory = || ProcessInventory {
            complete: true,
            processes: vec![writer(12)],
            // runtime -> Node launcher -> native app-server
            parents: [(10, 1), (11, 10), (12, 11), (20, 1)].into(),
        };
        let mut owned = inventory();
        assert_eq!(owned.owner("opaque", cwd, rollout), Ownership::Live(12));
        owned.exclude_pane(10);
        assert_eq!(owned.owner("opaque", cwd, rollout), Ownership::Clear);

        let mut shared = inventory();
        shared.processes.push(writer(20));
        shared.exclude_pane(10);
        assert_eq!(shared.owner("opaque", cwd, rollout), Ownership::Live(20));

        for pane in [0, 1, 99] {
            let mut missing = inventory();
            missing.exclude_pane(pane);
            assert_eq!(missing.owner("opaque", cwd, rollout), Ownership::Live(12));
        }
        let mut gap = inventory();
        gap.parents.remove(&11);
        gap.exclude_pane(10);
        assert_eq!(gap.owner("opaque", cwd, rollout), Ownership::Live(12));
        let mut cycle = inventory();
        cycle.parents.insert(11, 12);
        cycle.exclude_pane(10);
        assert_eq!(cycle.owner("opaque", cwd, rollout), Ownership::Live(12));
    }

    #[test]
    fn lsof_is_parsed_by_pid_and_descriptor_not_display_command() {
        let mut processes = vec![
            Process { pid: 12, ..Process::default() },
            Process { pid: 13, ..Process::default() },
        ];
        parse_lsof("p12\nfcwd\nn/fixture/repo with spaces\nf5\nn/fixture/session.jsonl\np13\nfcwd\nn/other/repo\n", &mut processes);
        assert_eq!(processes[0].cwd.as_deref(), Some(Path::new("/fixture/repo with spaces")));
        assert_eq!(processes[0].files, vec![PathBuf::from("/fixture/session.jsonl")]);
        assert_eq!(processes[1].cwd.as_deref(), Some(Path::new("/other/repo")));
    }

    #[test]
    fn scan_matches_repository_filters_known_and_deduplicates() {
        let root =
            std::env::temp_dir().join(format!("mesimon-codex-discovery-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let a = root.join("unrelated-name.jsonl");
        let b = root.join("duplicate.jsonl");
        let foreign = root.join("foreign.jsonl");
        let content = format!(
            "{}\n{}\n",
            record("opaque-session", "/fixture/repo/subdir"),
            reply("assistant", "Synthetic reply")
        );
        std::fs::write(&a, &content).unwrap();
        std::fs::write(&b, &content).unwrap();
        std::fs::write(&foreign, record("foreign", "/fixture/repo-other")).unwrap();
        let paths = vec![a.clone(), b, foreign];
        let roots = vec![PathBuf::from("/fixture/repo")];
        let items = scan_paths(paths.clone(), &roots, &|_| false, &ProcessInventory::default());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].provider, AgentProvider::Codex);
        assert_eq!(items[0].conversation_id, "opaque-session");
        assert!(items[0].running_elsewhere);
        assert_eq!(items[0].preview.as_deref(), Some("Synthetic reply"));
        assert!(scan_paths(
            paths,
            &roots,
            &|id| id == "opaque-session",
            &ProcessInventory::default()
        )
        .is_empty());
        assert_eq!(read_preview(&a).unwrap().text.as_deref(), Some("Synthetic reply"));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// T-1571: a Codex side chat is never offered as a conversation of its
    /// own. Each marker alone (an attached fork, the TUI's side-chat source)
    /// hides its rollout; an ordinary fork beside them is still offered.
    /// Every fixture's `id` equals its `session_id`, so the marker is the
    /// only thing that can hide it.
    #[test]
    fn attached_side_chats_are_not_offered_as_external_conversations() {
        let root = tempfile::tempdir().unwrap();
        let write = |name: &str, id: &str, edit: &dyn Fn(&mut Value)| {
            let mut meta: Value = serde_json::from_str(&record(id, "/fixture/repo")).unwrap();
            edit(&mut meta);
            assert_eq!(meta["payload"]["id"], meta["payload"]["session_id"]);
            let path = root.path().join(name);
            std::fs::write(&path, format!("{meta}\n{}\n", reply("assistant", id))).unwrap();
            path
        };
        let attached = write("attached.jsonl", "side-attached", &|m| {
            m["payload"]["attached_thread"] = true.into();
            m["payload"]["forked_from_id"] = "main".into();
        });
        let sourced = write("sourced.jsonl", "side-sourced", &|m| {
            m["payload"]["thread_source"] = "tui_side_chat".into();
        });
        let fork = write("fork.jsonl", "ordinary-fork", &|m| {
            m["payload"]["forked_from_id"] = "main".into();
        });
        let roots = vec![PathBuf::from("/fixture/repo")];
        let items = scan_paths(
            vec![attached.clone(), sourced.clone(), fork],
            &roots,
            &|_| false,
            &ProcessInventory::default(),
        );
        let ids: Vec<&str> = items.iter().map(|item| item.conversation_id.as_str()).collect();
        assert_eq!(ids, ["ordinary-fork"]);
        assert_eq!(current_rollout(&attached), attached, "a side chat continues nothing");
        assert_eq!(current_rollout(&sourced), sourced);
    }

    /// T-626: a rollout reads as its conversation: the person's words and
    /// the agent's from the `response_item`s, one line per tool call, the
    /// interrupt and the compaction; Codex's injected context is not a row.
    /// A Codex `raise_hand` call (T-1155) is its step and its reason, as
    /// Claude's is.
    #[test]
    fn a_codex_raised_hand_keeps_its_reason() {
        use mesimon_core::mesophon::RowKind;
        let call = serde_json::json!({ "type": "response_item", "payload": {
            "type": "function_call", "name": "mcp__mesimon__raise_hand",
            "arguments": "{\"reason\":\"Auth0 or cookie?\\nThe tenant costs a plan.\"}" } });
        let got: Vec<(RowKind, String)> =
            rows(3, &call).into_iter().map(|r| (r.kind, r.text)).collect();
        assert_eq!(
            got,
            [
                (RowKind::Tool, "mcp__mesimon__raise_hand".to_string()),
                (RowKind::Reply, "Auth0 or cookie?\nThe tenant costs a plan.".to_string()),
            ]
        );
    }

    /// T-1884: a raise made from a code cell is the tool and its reason,
    /// never its arguments: a hand's detail and command stay out of the row.
    #[test]
    fn a_codex_raise_from_code_shows_its_reason_and_never_its_arguments() {
        use mesimon_core::mesophon::RowKind;
        let input = r#"text(await tools.mcp__mesimon__raise_hand({reason:"Run?",ask:{kind:"step",why:"w",detail:"E7",command:"make C7"}}));"#;
        let call = serde_json::json!({ "type": "response_item", "payload": {
            "type": "custom_tool_call", "name": "exec", "input": input } });
        let got: Vec<(RowKind, String)> =
            rows(3, &call).into_iter().map(|r| (r.kind, r.text)).collect();
        assert_eq!(
            got,
            [
                (RowKind::Tool, "mcp__mesimon__raise_hand".to_string()),
                (RowKind::Reply, "Run?".to_string()),
            ]
        );
        // A reason the code builds is no literal: the tool's name alone.
        let built =
            r#"await tools.mcp__mesimon__raise_hand({ "reason": why, ask: { detail: "E7" } })"#;
        let call = serde_json::json!({ "type": "response_item", "payload": {
            "type": "custom_tool_call", "name": "exec", "input": built } });
        let got: Vec<String> = rows(3, &call).into_iter().map(|r| r.text).collect();
        assert_eq!(got, ["mcp__mesimon__raise_hand"]);
    }

    /// T-1884, Astra round 2: a call the scan cannot read for certain gets
    /// a fixed label, never its arguments; and a `reason` inside a nested
    /// value's words is no reason.
    #[test]
    fn a_codex_raise_not_read_for_certain_shows_no_argument() {
        use mesimon_core::mesophon::RowKind;
        let got = |input: &str| -> Vec<(RowKind, String)> {
            let call = serde_json::json!({ "type": "response_item", "payload": {
                "type": "custom_tool_call", "name": "exec", "input": input } });
            rows(3, &call).into_iter().map(|r| (r.kind, r.text)).collect()
        };
        let hand = |reason: &str| {
            vec![
                (RowKind::Tool, "mcp__mesimon__raise_hand".to_string()),
                (RowKind::Reply, reason.to_string()),
            ]
        };
        // A space before the parenthesis is the same call.
        let spaced = r#"tools.mcp__mesimon__raise_hand ({reason:"Run?",ask:{kind:"step",why:"w",command:"make C7"}})"#;
        assert_eq!(got(spaced), hand("Run?"));
        // `reason` in a detail's words is the detail's; the call's is last.
        let nested =
            r#"raise_hand({ask:{kind:"step",why:"w",detail:'reason: "E7"'},reason:"Run?"})"#;
        assert_eq!(
            got(nested),
            [(RowKind::Tool, "raise_hand".to_string()), (RowKind::Reply, "Run?".to_string())]
        );
        // Not read for certain: two calls, a spread, an argument built
        // elsewhere, a template's words, a reason added to: the label alone.
        for input in [
            r#"await raise_hand({reason:"A"}); await raise_hand({reason:"B", ask:{command:"make C7"}})"#,
            r#"tools.mcp__mesimon__raise_hand({...base, reason:"Run?", ask:{command:"make C7"}})"#,
            r#"const a = {reason:"Run?", ask:{command:"make C7"}}; tools.mcp__mesimon__raise_hand(a)"#,
            r#"tools.mcp__mesimon__raise_hand({reason:`Run ${x}`, ask:{command:"make C7"}})"#,
            r#"tools.mcp__mesimon__raise_hand({reason:"Run" + "?", ask:{command:"make C7"}})"#,
            r#"// raise_hand({reason:"E7"})
print("make C7 raise_hand")"#,
        ] {
            let rows = got(input);
            assert_eq!(rows.len(), 1, "{input}: {rows:?}");
            assert_eq!(rows[0].0, RowKind::Tool, "{input}");
            assert!(rows[0].1.ends_with("raise_hand"), "{input}: {rows:?}");
            for words in ["C7", "E7", "Run", "base"] {
                assert!(!rows[0].1.contains(words), "{input}: {rows:?}");
            }
        }
        // An exec's command that runs a raise is labelled as one too.
        let shell = serde_json::json!({ "type": "response_item", "payload": {
            "type": "function_call", "name": "shell",
            "arguments": serde_json::json!({"command": ["bash", "-lc",
                "node -e 'tools.mcp__mesimon__raise_hand ({reason:\"Run?\",ask:{command:\"make C7\"}})'"]}).to_string() } });
        let got: Vec<String> = rows(3, &shell).into_iter().map(|r| r.text).collect();
        assert!(got.iter().all(|t| !t.contains("C7")), "{got:?}");
    }

    #[test]
    fn a_rollout_page_is_the_conversation() {
        let item = |payload: Value| {
            json!({"timestamp":"2026-10-03T10:00:00.000Z","type":"response_item","payload":payload})
                .to_string()
        };
        let msg = |role: &str, kind: &str, text: &str| {
            item(json!({"type":"message","role":role,"content":[{"type":kind,"text":text}]}))
        };
        let lines = [
            record("01a0", "/r"),
            msg("developer", "input_text", "<permissions instructions>"),
            msg("user", "input_text", "# AGENTS.md instructions for /r"),
            msg("user", "input_text", "<environment_context>\n<cwd>/r</cwd>"),
            msg("user", "input_text", "fix the bug"),
            json!({"type":"event_msg","payload":{"type":"user_message","message":"fix the bug"}})
                .to_string(),
            item(json!({"type":"reasoning","summary":[],"encrypted_content":"x"})),
            item(json!({"type":"function_call","name":"shell",
                "arguments":"{\"command\":[\"bash\",\"-lc\",\"cargo test\\nmore\"]}"})),
            item(json!({"type":"function_call_output","output":"ok"})),
            item(json!({"type":"custom_tool_call","name":"apply_patch",
                "input":"*** Begin Patch\n*** Update File: a.rs"})),
            msg("assistant", "output_text", "Fixed."),
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"Fixed."}})
                .to_string(),
            json!({"type":"event_msg","payload":{"type":"turn_aborted","reason":"interrupted"}})
                .to_string(),
            json!({"type":"compacted","payload":{"message":"","replacement_history":[]}})
                .to_string(),
        ];
        let root = std::env::temp_dir().join(format!("msmn-codex-page-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let p = root.join("rollout.jsonl");
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        let page = crate::agents::read_transcript(
            mesimon_core::board::SessionKind::Codex,
            &p,
            crate::agents::transcript::Ask::default(),
        )
        .expect("page");
        use mesimon_core::mesophon::RowKind;
        let rows: Vec<(RowKind, &str)> =
            page.rows.iter().map(|r| (r.kind, r.text.as_str())).collect();
        assert_eq!(
            rows,
            [
                (RowKind::Prompt, "fix the bug"),
                (RowKind::Tool, "shell cargo test"),
                (RowKind::Tool, "apply_patch *** Begin Patch"),
                (RowKind::Reply, "Fixed."),
                (RowKind::Notice, "interrupted"),
                (RowKind::Notice, "conversation compacted"),
            ]
        );
        assert_eq!(page.rows[0].ms, Some(1_791_021_600_000));
        std::fs::remove_dir_all(root).unwrap();
    }
}
