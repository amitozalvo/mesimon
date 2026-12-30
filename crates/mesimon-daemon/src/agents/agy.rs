//! agy, Google's Antigravity CLI (T-1225): its launch files, its command
//! line and what its hooks say. Measured on agy 1.5.8.
//!
//! agy reads lifecycle hooks from `.agents/hooks.json` in any workspace
//! folder, one added with `--add-dir` included, and session-only settings
//! from `--settings <file>`. So a launch writes one folder and one file under
//! mesimon's state dir and names both on argv: nothing is written into the
//! checkout or into `~/.gemini`, and a session mesimon did not start reports
//! nothing.
//!
//! Three lifecycle hooks (`SessionStart`, `PreInvocation`, `Stop`), the
//! tool observers and the title command run `mesimon hook`, which prints
//! nothing. That is the answer agy takes as "no opinion" on every event:
//! **a hook that prints `{}` or `{"decision":""}` on `PreToolUse` denies the
//! tool call**, so no hook of mesimon's ever prints an empty object, and
//! `mesimon hook` never answers `allow` for a person. `PreToolUse` also runs
//! `mesimon gate --provider agy` over agy's structured write tools (T-1238),
//! printing nothing on pass and `{"decision":"deny","reason":"…"}` on refusal;
//! the other hook that prints is the brief's, on `SessionStart` (T-1232).
//!
//! Approvals and questions (T-1235): `PreToolUse` (registered in agy's grouped
//! `{"matcher":"*","hooks":[…]}` form after the write gate) carries
//! `toolCall {id, name, args}` right before agy opens a confirmation or
//! `ask_question` dialog. The phone's permission card and the phone's and
//! crown's question cards bind to that call and walk agy's numbered dialog
//! (`> 1. …`) by keys, never selecting the option that persists to the
//! person's `settings.json`; the title feed's return to work is the edge that
//! confirms the dialog closed.
//!
//! The board's tools (T-1232) are `.agents/mcp_config.json` beside the hooks,
//! the shim [`hook_settings::mcp_config_json`] renders for Claude, and an
//! allow rule in the settings file, so a board tool does not ask the person
//! each time: the daemon's tier check is the gate, as on the mod road. agy
//! exposes the brief's `get_ticket` directly. Other tools use its lazy
//! `call_mcp_tool` after a schema read under its home.
//!
//! Words go into the pane by the paste road Claude's hook set takes
//! (T-1233): bracketed paste into agy's box (`claude::composer::AGY`), then
//! a separate Enter, acked by the first `PreInvocation`.
//!
//! The column's `agy mode` (T-1234) rides the launch: `--mode` for agy's
//! three words, and Default in the session's settings, which `--mode` has
//! no word for.
//!
//! The transcript (T-1237) is the hooks' `transcriptPath`, read by
//! [`history`]; the title feed's own `transcript_path` names a folder the
//! CLI never writes, so it is never kept. The title feed also carries the
//! context window ([`context_window`]) and the plan's quota
//! (`usage::parse_agy`), and its `email`, which nothing reads.

mod history;
pub mod spinner;
pub(crate) use history::{
    confirms_dispatch, locate_ask, recovery_turn, TranscriptStamp, TranscriptTurn,
};
pub use history::{hand_receipt, native_hand_record, NativeHandRecord};

use std::path::{Path, PathBuf};

use mesimon_core::attention::{Signal, TurnOutcome};
use mesimon_core::board::{
    AgentProvider, AgyArtifact, AgyStop, FailReason, Reason, SessionRecord, SessionState,
    UnknownReason,
};
use mesimon_core::mcp::ToolSet;
use serde_json::{json, Value};

use super::{
    AgentAdapter, AgentCapabilities, AgentPreview, ExternalOwner, HookObservation, LaunchContext,
    LaunchSpec, ObservationMode, ResumePolicy,
};
use crate::hook_settings::{self, mesimon_bin};
use crate::ingest::HookFrame;

pub struct Agy;

/// The frame names agy's reports travel under: its own, so nothing that
/// reads a Claude hook by name reads one of these.
pub const SESSION_START: &str = "AgySessionStart";
pub const PRE_INVOCATION: &str = "AgyPreInvocation";
pub const PRE_TOOL_USE: &str = "AgyPreToolUse";
pub const POST_TOOL_USE: &str = "AgyPostToolUse";
pub const STOP: &str = "AgyStop";
pub const TITLE: &str = "AgyTitle";

/// The flat lifecycle hooks registered, as `(agy's event, the frame's name)`;
/// `PreToolUse` is registered beside them in agy's grouped `matcher` form
/// ([`render_hooks`]: [`GATE_MATCHER`] for T-1238's write gate, and `"*"` for
/// T-1235's pending-call observer). The post-write hook names a review artifact.
const HOOKS: [(&str, &str); 3] =
    [("SessionStart", SESSION_START), ("PreInvocation", PRE_INVOCATION), ("Stop", STOP)];

/// agy's structured file-writing tools (T-1238), matched on `PreToolUse` for
/// `mesimon gate --provider agy`. Cascade models use `write_to_file`,
/// `replace_file_content` and `multi_replace_file_content`; direct-tool models
/// (such as Gemini 4 Carbon) use `write_file` and `edit_file` (`claude/tools.go`
/// in agy 1.5.13 maps Claude's `Write`/`Edit`/`NotebookEdit` to both sets).
pub const GATE_MATCHER: &str = "write_to_file|write_file|replace_file_content|\
multi_replace_file_content|edit_file|sed_file|notebook_edit|edit_notebook|delete_file";

/// agy's artifact-creating and artifact-editing tools witnessed on `PostToolUse`
/// so both fresh proposals and revisions (`edit_file`, `replace_file_content`,
/// `multi_replace_file_content`) stay bound to the single named artifact.
pub const ARTIFACT_POST_MATCHER: &str =
    "write_file|write_to_file|edit_file|replace_file_content|multi_replace_file_content";

/// `mesimon hook` aborts itself at 500 ms; agy's own bound is seconds.
const HOOK_TIMEOUT_SECS: u32 = 5;

#[cfg(test)]
std::thread_local! {
    static TEST_HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_test_home<T>(path: &Path, f: impl FnOnce() -> T) -> T {
    struct Guard(Option<PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let prev = self.0.take();
            TEST_HOME.with(|slot| *slot.borrow_mut() = prev);
        }
    }
    let prev = TEST_HOME.with(|slot| slot.borrow_mut().replace(path.to_path_buf()));
    let _guard = Guard(prev);
    f()
}

/// agy's own data folder, read and never written: `MESIMON_AGY_HOME` (the
/// test seam), else `~/.gemini/antigravity-cli`.
pub fn home() -> PathBuf {
    #[cfg(test)]
    if let Some(path) = TEST_HOME.with(|slot| slot.borrow().clone()) {
        return path;
    }
    std::env::var_os("MESIMON_AGY_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join(".gemini")
            .join("antigravity-cli")
    })
}

fn person_settings(home: &Path) -> Value {
    std::fs::read_to_string(home.join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// The folders the person told agy to trust in its own `settings.json`.
fn trusted_by_person(settings: &Value) -> Vec<String> {
    settings["trustedWorkspaces"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
}

fn trusts_checkout(trusted: &[String], checkout: &Path) -> bool {
    trusted.iter().any(|t| same_folder(Path::new(t), checkout))
}

/// The native file menu occupies the bottom of the live pane (agy 1.5.26).
/// Require the footer directly under it: a turn can quote the entire menu
/// above its composer. A path can span several physical terminal rows.
pub(crate) fn file_access(lines: &[String]) -> bool {
    let mut rows = lines.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).rev();
    let Some(status) = rows.next() else { return false };
    if !status.contains(" | ") || rows.next() != Some("↑/↓ Navigate") {
        return false;
    }
    if !matches!(
        (rows.next(), rows.next()),
        (Some("2. No, deny access"), Some("> 1. Yes, allow access"))
            | (Some("> 2. No, deny access"), Some("1. Yes, allow access"))
    ) || rows.next() != Some("Allow access to this file?")
    {
        return false;
    }
    let mut path = false;
    for row in rows.by_ref() {
        if let Some(first) = row.strip_prefix("Read:").or_else(|| row.strip_prefix("Write:")) {
            if !path && first.trim().is_empty() {
                return false;
            }
            return rows.next().is_some_and(|r| r.chars().all(|c| c == '─'))
                && rows.next() == Some("File access");
        }
        if row.chars().any(char::is_control) || row.chars().all(|c| c == '─') {
            return false;
        }
        path = true;
    }
    false
}

#[cfg(test)]
#[test]
fn observed_file_access_screen() {
    let fixture = include_str!("../../../mesimon/tests/common/agy-1.5.26-file-access.txt");
    let capture = std::env::var_os("MESIMON_AGY_FILE_CAPTURE")
        .map(|path| std::fs::read_to_string(path).unwrap());
    let rows = |s: &str| s.lines().map(str::to_owned).collect::<Vec<_>>();
    assert!(file_access(&rows(capture.as_deref().unwrap_or(fixture))));
    assert!(file_access(&rows(&fixture.replace("> 1.", "  1.").replace("  2.", "> 2."))));
    let quoted =
        format!("{fixture}─────────────────\n> Type a message\n─────────────────\nrepo | Gemini");
    assert!(!file_access(&rows(&quoted)));
}

/// The login-method chooser before agy's first prompt (1.5.14). The welcome
/// sentence can wrap, and either method can have the menu cursor.
pub(crate) fn sign_in_screen(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let text = screen.lines.iter().map(|s| s.trim()).collect::<Vec<_>>().join(" ");
    text.contains("You are currently not signed in.")
        && text.contains("Select login method:")
        && text.contains("1. Google OAuth")
        && text.contains("2. Use a Google Cloud project")
        && text.trim_end().ends_with("↑/↓ Navigate · enter Select")
}

fn trim_modal_border(line: &str) -> &str {
    let trimmed = line.trim();
    trimmed.strip_prefix(['│', '┃']).map_or(trimmed, str::trim_start)
}

fn is_quota_heading(line: &str) -> bool {
    let text = trim_modal_border(line);
    ["Quota limit reached", "Out of AI credits", "Upgrade to keep going"].iter().any(|heading| {
        text.strip_prefix(heading).is_some_and(|rest| {
            rest.is_empty() || rest.starts_with([' ', '·', ':', '(', '—', '-'])
        })
    })
}

fn is_quota_option(line: &str) -> bool {
    let mut text = trim_modal_border(line);
    if let Some(rest) = text.strip_prefix(['>', '›', '▸']) {
        text = rest.trim_start();
    }
    if let Some((num, rest)) = text.split_once(". ") {
        if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
            text = rest.trim_start();
        }
    }
    [
        "Add AI credits",
        "Use AI credits",
        "Upgrade your plan",
        "Switch model",
        "Not now",
        "Use banked reset & retry",
    ]
    .iter()
    .any(|option| {
        text.strip_prefix(option)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '(', '·']))
    })
}

fn banked_quota_reset_card<S: AsRef<str>>(lines: &[S]) -> bool {
    let rows: Vec<&str> =
        lines.iter().map(|l| trim_modal_border(l.as_ref())).filter(|l| !l.is_empty()).collect();
    let confirm = rows.contains(&"Confirm banked quota reset?")
        && rows.iter().any(|r| r.contains("[y] Yes, reset & retry"))
        && rows.iter().any(|r| r.contains("[n] Cancel"));
    let menu = rows.iter().any(|r| r.contains("reached · ") && r.contains("banked"))
        && rows.iter().any(|r| is_quota_option(r))
        && rows.iter().any(|r| r.ends_with("3. Dismiss") || *r == "Dismiss");
    confirm || menu
}

/// agy's interactive quota / credit limit recovery modal (`LimitOptionsModel`
/// — `"Quota limit reached"`, `"Out of AI credits"`, `"Upgrade to keep going"` —
/// or its banked-reset card). Checked only in the active panel below the
/// composer (or at the live screen tail when no composer is visible), so
/// conversation scrollback quoting the menu above an idle composer never matches.
pub(crate) fn quota_modal(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    use crate::agents::claude::composer;
    if file_access(&screen.lines) || sign_in_screen(screen) {
        return false;
    }
    if let Some((top, bottom)) = composer::agy_composer_bounds(screen) {
        let after = composer::agy_active_items_end(&screen.lines, bottom).unwrap_or(bottom);
        let below = screen.lines.get(after + 1..).unwrap_or_default();
        let busy = below.iter().any(|l| l.trim().starts_with("esc to cancel"));
        if !busy {
            if let Some(h) = below.iter().rposition(|l| is_quota_heading(l)) {
                if below[h + 1..].iter().any(|l| is_quota_option(l)) {
                    return true;
                }
            }
            if banked_quota_reset_card(&screen.lines[top.saturating_sub(12)..top]) {
                return true;
            }
        }
        return false;
    }
    if crate::trust_dialog::read(screen).is_some() {
        return false;
    }
    let visible: Vec<&str> =
        screen.lines.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    let tail = &visible[visible.len().saturating_sub(24)..];
    if tail.iter().any(|l| l.starts_with("esc to cancel")) {
        return false;
    }
    if let Some(h) = tail.iter().rposition(|l| is_quota_heading(l)) {
        let under = &tail[h + 1..];
        let has_composer_after = under
            .windows(2)
            .any(|w| composer::is_rule(w[0]) && w[1].starts_with('>'));
        if !has_composer_after {
            let mut option_count = 0usize;
            let mut last_opt = None;
            for (idx, row) in under.iter().enumerate() {
                if is_quota_option(row) {
                    option_count += 1;
                    last_opt = Some(idx);
                }
            }
            let has_nav_hint = under.iter().any(|l| {
                l.starts_with("Keyboard:")
                    || l.contains("Navigate")
                    || l.contains("esc Exit")
                    || l.contains("esc Cancel")
                    || l.contains("esc to dismiss")
            });
            if let Some(last) = last_opt {
                if (option_count >= 2 || (option_count == 1 && has_nav_hint))
                    && under.len().saturating_sub(last + 1) <= 4
                {
                    return true;
                }
            }
        }
    }
    banked_quota_reset_card(tail)
}

/// Whether a live agy pane shows a focused, settled idle composer (empty or
/// holding a draft) with its idle footer and no active spinner, background
/// active-items tray, overlay panel, survey, trust/sign-in/file-access or
/// quota modal.
pub(crate) fn idle_composer_screen(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    use crate::agents::claude::composer::{self, Composer};
    use unicode_width::UnicodeWidthStr;

    let Some((top, bottom)) = composer::agy_composer_bounds(screen) else {
        return false;
    };
    if file_access(&screen.lines)
        || sign_in_screen(screen)
        || quota_modal(screen)
        || crate::trust_dialog::read(screen).is_some()
        || crate::plan_dialog::survey_on_screen(&screen.lines.join("\n"))
    {
        return false;
    }
    if composer::agy_panel_under(&screen.lines, bottom)
        || composer::agy_active_items_end(&screen.lines, bottom).is_some()
        || composer::agy_queued(screen)
        || !composer::agy_idle_footer(screen)
    {
        return false;
    }
    let box_focused = composer::empty_agy_input(screen)
        || (composer::read_as(composer::AGY, screen) == Composer::Holding
            && composer::agy_input_active(screen));
    if !box_focused {
        return false;
    }
    let cols = screen.lines[top].width();
    let slot = spinner::checklist_top(&screen.lines, cols, top).unwrap_or(top);
    spinner::above(&screen.lines, cols, slot).is_none()
}

/// Read personal trust only on entry to the worktree's own dialog.
pub(crate) fn trust_detail(
    checkout: &Path,
    worktree: Option<&Path>,
    folder: &Path,
    home: &Path,
) -> String {
    let question = mesimon_core::board::AGY_FOLDER_TRUST;
    if worktree.is_some_and(|tree| same_folder(tree, folder))
        && !trusts_checkout(&trusted_by_person(&person_settings(home)), checkout)
    {
        let path = mesimon_core::text::scrub_cells(&checkout.to_string_lossy(), false);
        return format!("{question} ∙ Trusting {path} once in agy covers this board's worktrees");
    }
    question.into()
}

/// `agy models`, as the daemon last read it (T-1234): one file beside
/// `tiers.toml` that every board's daemon writes and the tier page reads,
/// `<model>\t<label>` lines. A network call, so it is never run where a
/// page waits for it.
pub fn models_file() -> PathBuf {
    crate::paths::state_root().unwrap_or_else(|_| std::env::temp_dir()).join("agy-models.tsv")
}

/// How old the models file may be before a daemon reads `agy models` again.
pub const MODELS_TTL_MS: u64 = 6 * 60 * 60 * 1000;

/// `agy models` takes a second or two on this machine; past this it is not
/// answering.
pub const MODELS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Whether the models file is missing or older than [`MODELS_TTL_MS`].
pub fn models_due(file: &Path, now_ms: u64) -> bool {
    let modified = std::fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(mesimon_core::clock::epoch_ms);
    modified.is_none_or(|at| now_ms.saturating_sub(at) >= MODELS_TTL_MS)
}

/// The models file's text for what `agy models` printed: the lines
/// [`mesimon_core::tier::agy_variants`] reads, one per variant, written back
/// in its words, so the file holds nothing agy said beyond them; the page
/// groups them as it reads. `None` when it listed no model, which leaves
/// the last good file in place.
pub fn models_text(printed: &str) -> Option<String> {
    let list = mesimon_core::tier::agy_variants(printed)?;
    Some(list.iter().map(|m| format!("{}\t{}\n", m.model, m.name)).collect())
}

/// The session's folder, handed to agy with `--add-dir`: it holds
/// `.agents/hooks.json` and, where the column gives the board's tools,
/// `.agents/mcp_config.json`, and nothing else.
pub fn session_dir(paths: &crate::paths::Paths, session: uuid::Uuid) -> PathBuf {
    paths.state_dir.join("agy").join(session.to_string())
}

/// The session-only settings file, handed to agy with `--settings`.
pub fn settings_file(paths: &crate::paths::Paths, session: uuid::Uuid) -> PathBuf {
    paths.state_dir.join("agy").join(format!("{session}.json"))
}

/// One `mesimon hook` command line as agy runs it, through `sh -c`.
fn hook_command(bin: &Path, sock: &Path, session: uuid::Uuid, event: &str) -> String {
    use mesimon_core::text::sh_quote;
    format!(
        "{} hook --sock {} --session {session} --event {event}",
        sh_quote(&bin.display().to_string()),
        sh_quote(&sock.display().to_string()),
    )
}

/// One `mesimon gate --provider agy` command line as agy runs it, through `sh -c`.
fn gate_command(
    bin: &Path,
    sock: &Path,
    board_dir: &Path,
    state_dir: &Path,
    state_root: &Path,
    session: uuid::Uuid,
) -> String {
    use mesimon_core::text::sh_quote;
    let allow = state_dir.join(crate::paths::WORKTREES_DIR);
    format!(
        "{} gate --provider agy --session {session} --sock {} --deny-board {} --deny-state {} --deny-root {} --allow {}",
        sh_quote(&bin.display().to_string()),
        sh_quote(&sock.display().to_string()),
        sh_quote(&board_dir.display().to_string()),
        sh_quote(&state_dir.display().to_string()),
        sh_quote(&state_root.display().to_string()),
        sh_quote(&allow.display().to_string()),
    )
}

/// The brief's word to `mesimon agent-brief`: answer in agy's shape.
pub const BRIEF_PROVIDER: &str = "agy";

/// What the brief's `SessionStart` hook prints: the brief as one system
/// message, which agy keeps in the conversation, so a wake (no
/// `SessionStart`) still has it.
pub fn brief_answer(helper: bool) -> Value {
    json!({ "injectSteps": [{ "systemMessage": { "systemMessage": mesimon_core::brief::text(helper) } }] })
}

/// `hooks.json`: one named hook, `mesimon`, with a flat handler list per
/// lifecycle event and the grouped `matcher` form on `PreToolUse` (the write
/// gate first, T-1238, and the silent pending-call observer second, T-1235).
/// With the brief on (`Some`, true for a helper's), `SessionStart` runs a second handler after the observer,
/// the one that prints; `mesimon hook` prints nothing.
fn render_hooks(
    bin: &Path,
    sock: &Path,
    board_dir: &Path,
    state_dir: &Path,
    state_root: &Path,
    session: uuid::Uuid,
    brief: Option<bool>,
) -> Value {
    let mut events = serde_json::Map::new();
    for (event, name) in HOOKS {
        let mut handlers = vec![json!({
            "type": "command",
            "command": hook_command(bin, sock, session, name),
            "timeout": HOOK_TIMEOUT_SECS,
        })];
        if let Some(helper) = brief.filter(|_| event == "SessionStart") {
            handlers.push(json!({
                "type": "command",
                "command": format!(
                    "{} agent-brief --provider {BRIEF_PROVIDER}{}",
                    mesimon_core::text::sh_quote(&bin.display().to_string()),
                    if helper { " --helper" } else { "" },
                ),
                "timeout": HOOK_TIMEOUT_SECS,
            }));
        }
        events.insert(event.into(), Value::Array(handlers));
    }
    events.insert(
        "PreToolUse".into(),
        json!([
            {
                "matcher": GATE_MATCHER,
                "hooks": [{
                    "type": "command",
                    "command": gate_command(bin, sock, board_dir, state_dir, state_root, session),
                    "timeout": HOOK_TIMEOUT_SECS,
                }],
            },
            {
                "matcher": "*",
                "hooks": [{
                    "type": "command",
                    "command": hook_command(bin, sock, session, PRE_TOOL_USE),
                    "timeout": HOOK_TIMEOUT_SECS,
                }],
            },
        ]),
    );
    events.insert("PostToolUse".into(), json!([{
        "matcher": ARTIFACT_POST_MATCHER,
        "hooks": [{"type": "command", "command": hook_command(bin, sock, session, POST_TOOL_USE),
                   "timeout": HOOK_TIMEOUT_SECS}]
    }]));
    json!({ "mesimon": events })
}

/// The allow rule for every board tool the shim lists: agy asks before each
/// MCP call without one. Which tools a column admits is the shim's list
/// (`--tools`) and the daemon's check at every call.
fn allow_rule() -> String {
    format!("mcp({}/*)", mesimon_core::mcp::SERVER_NAME)
}

/// agy mounts a `read_file` allowance read-only in its terminal sandbox.
/// Git follows the worktree's gitfile to its index and the common object
/// store. Only grant the board checkout's own metadata directory. The
/// gitfile can be edited from the worktree, so it cannot choose the grant.
///
/// The gitfile itself, by its exact path, is the second rule (T-1842): agy
/// 1.5.27 in auto mode asked before its native `read_file` of a worktree's
/// own `.git` file, inside a trusted workspace. It is granted only once the
/// regular file is checked to point into this checkout, so a link in its
/// place gets neither rule, and agy matches a read through a link by the
/// path it names (T-1812).
fn worktree_git_read_rules(context: &LaunchContext<'_>) -> Option<[String; 2]> {
    if !context.managed_git_worktree {
        return None;
    }
    let common = context.paths.repo_root.join(".git");
    if common.canonicalize().ok()? != common || !common.is_dir() {
        return None;
    }
    let gitfile = crate::store::Bounded {
        max: 4096,
        not_regular: "gitfile is not a regular file",
        too_big: "gitfile is past its size limit",
    };
    let pointer = gitfile.read(context.cwd, &[], ".git").ok()?;
    let pointer = std::str::from_utf8(&pointer).ok()?;
    let target = pointer.strip_prefix("gitdir: ")?.trim_end_matches(['\r', '\n']);
    let admin = context.cwd.join(target).canonicalize().ok()?;
    if !admin.is_dir() || admin.parent()? != common.join(crate::paths::WORKTREES_DIR) {
        return None;
    }
    let own = context.cwd.join(".git");
    Some([format!("read_file({})", common.to_str()?), format!("read_file({})", own.to_str()?)])
}

/// The session folder's `.git`, by its exact path (T-1848). agy 1.5.27 gives
/// its shell the lexicographically first workspace path as its default
/// folder, and `<state>/agy/<session>` sorts before a ticket's worktree and
/// before a checkout whose path sorts after it, so a seat often takes the
/// session folder for its own and asks there before a native `read_file` of
/// `.git`, a path mesimon never makes. The folder is a writable workspace of
/// the seat, so the rule is granted, on every start and wake, only while
/// nothing at all is at that path, a link included (not followed); a link
/// the seat makes there later is read by the path it names (T-1812).
fn session_git_read_rule(dir: &Path) -> Option<String> {
    let git = dir.join(".git");
    match std::fs::symlink_metadata(&git) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Some(format!("read_file({})", git.to_str()?))
        }
        _ => None,
    }
}

/// The session's settings. `trustedWorkspaces` is the person's own list
/// with the session folder added, which mesimon wrote, and the ticket's
/// worktree **only where the person already trusts its main checkout**: agy
/// trusts a folder by its exact path, so a worktree cut from a trusted
/// checkout would otherwise ask again on every ticket, and a folder nobody
/// trusted still gets agy's own dialog. The title command is the state feed:
/// agy runs it on every state change with the session's state on stdin.
fn render_settings(context: &LaunchContext<'_>, dir: &Path, bin: &Path, person: &Value) -> Value {
    let mut list = trusted_by_person(person);
    let checkout = &context.paths.repo_root;
    let trust_worktree = context.managed_git_worktree && trusts_checkout(&list, checkout);
    let mut add = |path: &Path| {
        let word = path.display().to_string();
        if !list.contains(&word) {
            list.push(word);
        }
    };
    add(dir);
    if trust_worktree {
        add(context.cwd);
    }
    let mut settings = json!({
        "trustedWorkspaces": list,
        "title": {
            "type": "command",
            "command": hook_command(bin, &context.paths.hook_sock(), context.session, TITLE),
        },
    });
    let mut added = Vec::new();
    if !context.tools.is_off() {
        added.push(json!(allow_rule()));
    }
    added.extend(worktree_git_read_rules(context).into_iter().flatten().map(Value::String));
    added.extend(session_git_read_rule(dir).map(Value::String));
    if !added.is_empty() {
        // agy replaces the saved allow list when the session supplies one,
        // so every seat's list starts with the person's own (T-2081). Ask
        // and deny are left out: agy inherits them from its own settings.
        let mut allow = person["permissions"]["allow"].as_array().cloned().unwrap_or_default();
        for rule in added {
            if !allow.contains(&rule) {
                allow.push(rule);
            }
        }
        settings["permissions"] = json!({ "allow": allow });
    }
    // agy's Default mode (T-1234): `--mode` refuses the word, and the
    // settings' empty `agentMode` is how agy itself saves Default.
    if !context.plan && context.column.agy_mode == mesimon_core::board::AgyMode::Default {
        settings["agentMode"] = json!("");
    }
    settings
}

fn write_private(path: &Path, value: &Value) -> Result<(), String> {
    hook_settings::write_private(path, value).map_err(|e| format!("{}: {e}", path.display()))
}

/// Core MCP tools marked `eager: true` when an agy seat is crowned (T-1511),
/// narrowed to what the column's `AgentTools` tier admits. Situational tools
/// (`set_workspace`, `ask_board`, `answer_assistant`, `read_attachment`,
/// `propose_change`, `help`) stay lazy via `call_mcp_tool`.
///
/// Compaction limit (measured on agy 1.5.18): `hooks.json` exposes only
/// `SessionStart`, `PreToolUse`, `PostToolUse`, `PreInvocation`,
/// `PostInvocation` and `Stop` (`LIFECYCLE_HOOK_ON_COMPACTION` is internal to
/// `.genai` SDK hooks, not `hooks_go_proto.HookArgs`), and `TitleInput`
/// omits `CompactionInfo`. Manual `/compact` can produce a normal invocation
/// and stop plus a checkpoint in the transcript. The daemon resets
/// `crown_rules` on lead `AgySessionStart`s, `AgyTitle` conversation switches
/// (`/clear`, `/resume`), crownings and daemon restarts, while keeping these
/// core crown tools eager across in-conversation compactions.
pub const CROWN_EAGER_TOOLS: [&str; 22] = [
    "get_ticket",
    "list_board",
    "read_note",
    "write_note",
    "edit_note",
    "create_ticket",
    "move_ticket",
    "tag_ticket",
    "rename_ticket",
    "archive_ticket",
    "start_agent",
    "sleep_agent",
    "ask_agent",
    "answer_agent",
    "accept_plan",
    "deny_permission",
    "merge_ticket",
    "hold_ticket",
    "watch_ticket",
    "sample_agent",
    "raise_hand",
    "lower_hand",
];

fn eager_tools(tools: ToolSet, brief: bool, crowned: bool) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    if tools.is_off() {
        return map;
    }
    if crowned {
        for name in CROWN_EAGER_TOOLS {
            if tools.lists(name) {
                map.insert(name.into(), json!({"eager": true}));
            }
        }
    } else if brief {
        // An ordinary worker's first turn needs `get_ticket` before reading any schema.
        map.insert("get_ticket".into(), json!({"eager": true}));
    }
    map
}

/// Write the session's folder and settings file, rewritten on every launch
/// (a wake's binary or socket may have moved). Returns `(folder, settings)`.
fn prepare(context: &LaunchContext<'_>, person: &Value) -> Result<(PathBuf, PathBuf), String> {
    let (paths, session, bin) = (context.paths, context.session, mesimon_bin());
    let dir = session_dir(paths, session);
    let agents = dir.join(".agents");
    std::fs::create_dir_all(&agents).map_err(|e| format!("{}: {e}", agents.display()))?;
    if let Some(root) = dir.parent() {
        crate::paths::own_private_dir(root).map_err(|e| e.to_string())?;
    }
    // The brief rides with the board's tools, as Codex's does: it names
    // `get_ticket`, which an `Off` column has not got.
    let tools = !context.tools.is_off();
    let hooks = render_hooks(
        &bin,
        &paths.hook_sock(),
        &paths.board_dir,
        &paths.state_dir,
        &paths.gate_root(),
        session,
        (context.brief && tools).then_some(context.tools == ToolSet::Helper),
    );
    write_private(&agents.join("hooks.json"), &hooks)?;
    // Rewritten or removed on every launch: a wake follows the column's tier
    // and crown state as they stand then.
    let mcp = agents.join("mcp_config.json");
    if tools {
        let mut config = hook_settings::mcp_config(paths, &bin, session, context.tools);
        let eager = eager_tools(context.tools, context.brief, context.crowned);
        if !eager.is_empty() {
            config["mcpServers"][mesimon_core::mcp::SERVER_NAME]["tools"] = Value::Object(eager);
        }
        // agy's lazy schema files are shared across sessions and Mesimon
        // versions. Publish this seat's answerable-hand schema directly.
        if context.tools.lists("raise_hand") {
            config["mcpServers"][mesimon_core::mcp::SERVER_NAME]["tools"]["raise_hand"] =
                json!({"eager": true});
        }
        write_private(&mcp, &config)?;
    } else if let Err(e) = std::fs::remove_file(&mcp) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("{}: {e}", mcp.display()));
        }
    }
    let settings = settings_file(paths, session);
    write_private(&settings, &render_settings(context, &dir, &bin, person))?;
    Ok((dir, settings))
}

/// A conversation id as it may ride argv: agy's are uuids, and a frame is
/// any same-uid process's to send.
fn conversation_id(word: &str) -> Option<&str> {
    mesimon_core::artifact::valid_lead(word).then_some(word)
}

/// The conversation a hook or title frame names, if it names a valid one.
pub(crate) fn frame_conversation(frame: &HookFrame) -> Option<&str> {
    frame
        .payload
        .get("conversationId")
        .or_else(|| frame.payload.get("conversation_id"))
        .and_then(Value::as_str)
        .and_then(conversation_id)
}

/// The pending call an agy `PreToolUse` frame names (`toolCall {id, name,
/// args}`, T-1235), within the bounds Remote Control takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
}

pub(crate) fn parse_tool_call(payload: &Value) -> Option<ToolCall> {
    if serde_json::to_vec(payload).map_or(true, |b| b.len() > 16 * 1024) {
        return None;
    }
    let call = payload.get("toolCall")?;
    let id = call.get("id").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 256)?;
    let name =
        call.get("name").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 256)?;
    let args = call.get("args").filter(|a| a.is_object())?.clone();
    Some(ToolCall { id: id.into(), name: name.into(), args })
}

pub(crate) mod artifacts;
pub use artifacts::{private_copy, AgyRead};
#[cfg(test)]
mod touched_tests;

/// The context window a title report names for its model
/// (`context_window.context_window_size`): 0 until the model is known.
pub fn context_window(feed: &Value) -> Option<u64> {
    feed.get("context_window")?.get("context_window_size")?.as_u64().filter(|w| *w > 0)
}

/// A transcript path as a hook names it: absolute, a JSONL file, one line
/// of no control characters. A frame is any same-uid process's to send, and
/// the path is only ever read.
fn transcript_path(word: &str) -> bool {
    word.len() <= 4096
        && word.starts_with('/')
        && word.ends_with(".jsonl")
        && !word.chars().any(char::is_control)
}

/// agy 1.5.18 reuses `lastUserInput` when a completed background task
/// starts an invocation. A new prompt adds a USER_INPUT at initialNumSteps
/// minus one. The task notification is added after that boundary.
/// Read this on the hook reader so the writer only sees the classification.
pub(crate) fn automatic_invocation(frame: &HookFrame) -> bool {
    if frame.event != PRE_INVOCATION || frame.payload["invocationNum"].as_u64() != Some(0) {
        return false;
    }
    let Some(index) = frame.payload["initialNumSteps"].as_u64().and_then(|n| n.checked_sub(1))
    else {
        return false;
    };
    let Some(path) = frame.payload["transcriptPath"].as_str().filter(|p| transcript_path(p)) else {
        return false;
    };
    let Some(conversation) = frame_conversation(frame) else { return false };
    let path = Path::new(path);
    if !path.ends_with(Path::new(conversation).join(".system_generated/logs/transcript_full.jsonl"))
    {
        return false;
    }
    history::invocation_step_is_user_input(path, index) == Some(false)
}

/// Older boards saved the lead id beside whichever child last reported.
/// Correct that known CLI layout on load, even for a seat that stays asleep.
pub(crate) fn repair_saved_transcript(record: &mut SessionRecord) {
    let (Some(lead), Some(path)) = (&record.agy_conversation_id, &record.transcript_path) else {
        return;
    };
    let brain = home().join("brain");
    let Ok(relative) = Path::new(path).strip_prefix(&brain) else { return };
    let mut parts = relative.iter();
    let Some(owner) = parts.next().and_then(|name| name.to_str()) else { return };
    let log = Path::new(".system_generated/logs/transcript_full.jsonl");
    if owner != lead
        && parts.as_path() == log
        && uuid::Uuid::parse_str(owner).is_ok()
        && uuid::Uuid::parse_str(lead).is_ok()
    {
        record.transcript_path = Some(brain.join(lead).join(log).display().to_string());
    }
}

fn launch(context: &LaunchContext<'_>, conversation: Option<&str>) -> Result<Vec<String>, String> {
    launch_with(context, conversation, &person_settings(&home()))
}

/// [`launch`] against the person's settings as read.
fn launch_with(
    context: &LaunchContext<'_>,
    conversation: Option<&str>,
    person: &Value,
) -> Result<Vec<String>, String> {
    let (dir, settings) = prepare(context, person).map_err(|e| format!("agy launch files: {e}"))?;
    let mut argv = vec![
        super::cli_bin(AgentProvider::Agy),
        "--add-dir".into(),
        dir.display().to_string(),
        "--settings".into(),
        settings.display().to_string(),
    ];
    // Plan mode for this launch (T-434) outranks the column's word
    // (T-1234), which outranks the person's own default: no flag at all.
    // Default rides the settings file instead (`render_settings`).
    let mode = if context.plan { Some("plan") } else { context.column.agy_mode.flag_word() };
    if let Some(mode) = mode {
        argv.extend(["--mode".into(), mode.into()]);
    }
    // A model carries its level in agy's own variant id (T-1326); only a
    // tier with no model names a level alone, for agy's own model.
    if context.tier.provider == AgentProvider::Agy {
        match context.tier.agy_model_arg() {
            Some(model) => argv.extend(["--model".into(), model]),
            None => {
                if let Some(effort) = context.tier.effort_arg() {
                    argv.extend(["--effort".into(), effort.into()]);
                }
            }
        }
    }
    if let Some(id) = conversation.and_then(conversation_id) {
        argv.extend(["--conversation".into(), id.into()]);
    }
    Ok(argv)
}

const PARKED_STOP: Signal = Signal::Stop {
    stop_hook_active: false,
    has_agent_id: false,
    blocking_tasks: true,
    monitoring_tasks: true,
    teammates: 0,
};

/// What a `Stop`'s error ended the turn on, by the status agy names
/// (`transport error (NotFound, HTTP 404): …: NOT_FOUND (code 404)`, T-1961).
/// An error with no status, a sign-in or a permission one stays unknown: the
/// card's detail has its words.
fn fail_reason(error: &str) -> FailReason {
    let error = mesimon_core::text::scrub_cells(error, false).to_ascii_lowercase();
    let words: Vec<_> =
        error.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let status = words
        .windows(2)
        .find_map(|w| matches!(w[0], "http" | "code").then(|| w[1].parse::<u16>().ok())?);
    match status {
        Some(404) if words.contains(&"model") => FailReason::ModelNotFound,
        Some(400 | 404 | 413 | 422) => FailReason::InvalidRequest,
        Some(500..=599) => FailReason::Server,
        _ => FailReason::Unknown,
    }
}

fn quota_error(error: &str) -> bool {
    let error = mesimon_core::text::scrub_cells(error, false).to_ascii_lowercase();
    let words: Vec<_> =
        error.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words == ["429"]
        || words == ["rate", "limit"]
        || words.iter().enumerate().any(|(i, _)| match &words[i..] {
            ["resourceexhausted", ..]
            | ["resource", "exhausted", ..]
            | ["http" | "code" | "status", "429", ..]
            | ["too", "many", "requests", ..]
            | ["rate", "limited", ..]
            | ["rate" | "usage", "limit", "reached" | "exceeded" | "hit", ..] => true,
            ["quota", "reached" | "exhausted" | "exceeded", ..] => {
                !matches!(words[..i].last(), Some(&("disk" | "disc")))
            }
            _ => false,
        })
}

/// What a `Stop` says. A quota error stops the lead turn on its usage limit.
/// `fullyIdle: false` or live background work parks the completed lead turn
/// at `Idle{Background}`. The idle composer accepts words while the seat
/// holds its column and checkout until the final idle report or stop.
fn settings_agent_mode(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.get("agentMode").and_then(Value::as_str).map(str::to_string))
}

fn reviewable_mode(payload: &Value, record: &SessionRecord) -> bool {
    if let Some(mode) = payload.get("cycle_mode").and_then(Value::as_str) {
        return matches!(mode, "plan" | "auto");
    }
    if let Some(mode) =
        record.argv.windows(2).find_map(|w| (w[0] == "--mode").then_some(w[1].as_str()))
    {
        return matches!(mode, "plan" | "auto");
    }
    if let Some(settings) =
        record.argv.windows(2).find_map(|w| (w[0] == "--settings").then_some(w[1].as_str()))
    {
        if let Some(mode) = settings_agent_mode(Path::new(settings)) {
            return matches!(mode.as_str(), "plan" | "auto");
        }
    }
    // `AgyMode::Inherit` omits `--mode`; agy's own default when `agentMode` is
    // unset in `~/.gemini/antigravity-cli/settings.json` is `auto`.
    settings_agent_mode(&home().join("settings.json"))
        .is_none_or(|mode| matches!(mode.as_str(), "plan" | "auto"))
}

fn stop_signal(payload: &Value, record: &mut SessionRecord) -> Option<Signal> {
    record.agy_stop = AgyStop::Reported;
    let reason = payload.get("terminationReason").and_then(Value::as_str);
    if reason == Some("ERROR") && payload["error"].as_str().is_some_and(quota_error) {
        return Some(Signal::Attention { reason: Reason::QuotaResume });
    }
    if payload.get("fullyIdle").and_then(Value::as_bool) == Some(false) {
        return Some(PARKED_STOP);
    }
    match reason {
        Some("USER_CANCELED") => Some(Signal::TurnEnded { outcome: TurnOutcome::Interrupted }),
        Some(
            "ERROR" | "MAX_INVOCATIONS" | "MAX_FORCED_INVOCATIONS" | "MAX_TOKEN_BUDGET_EXCEEDED",
        ) => Some(Signal::TurnEnded {
            outcome: TurnOutcome::Failed(fail_reason(payload["error"].as_str().unwrap_or(""))),
        }),
        _ if record.agy_background_tasks > 0 => {
            record.agy_stop = AgyStop::WaitingForIdle;
            Some(PARKED_STOP)
        }
        _ => {
            record.agy_stop = AgyStop::Completed;
            Some(Signal::TurnEnded { outcome: TurnOutcome::Completed })
        }
    }
}

/// What a title report says, against the state the record holds. A pending
/// confirmation is agy asking the person; its answer shows as the agent at
/// work again. `idle` is the prompt box of a pane that just came up (agy's
/// `SessionStart` waits for the first prompt). A turn's end is `Stop`'s to
/// say, but for one: **an Esc fires no `Stop`** (1.5.9, T-1233: the turn
/// cut, "Interrupted" on screen, and the feed alone going `idle`), so an
/// `idle` on a running or asking turn with no background work or `Stop` is that
/// interrupt. A completed turn's `Stop` comes ~300 ms ahead of its `idle`
/// (measured), inside the leave's settle, so the record still reads the turn
/// running then: the flag, not the state, says the end was stated.
fn title_signal(
    payload: &Value,
    agent_state: Option<&str>,
    record: &mut SessionRecord,
    previous_background: usize,
    has_tasks: bool,
    switched: bool,
) -> Option<Signal> {
    let background_running = record.agy_background_tasks > 0;
    let completed_now_parked = background_running && record.agy_stop == AgyStop::Completed;
    if completed_now_parked {
        record.agy_stop = AgyStop::WaitingForIdle;
    }
    if payload.get("tool_confirmation_pending").and_then(Value::as_bool) == Some(true) {
        return Some(Signal::Attention { reason: Reason::Permission });
    }
    let state = &record.state;
    let coming_up = matches!(
        state,
        SessionState::Spawning
            | SessionState::Unknown {
                reason: UnknownReason::DaemonRestarted | UnknownReason::ObservationLost
            }
    );
    let asking_permission =
        matches!(state, SessionState::RequiresAction { reason: Reason::Permission });
    let asking_question =
        matches!(state, SessionState::RequiresAction { reason: Reason::Question });
    let asked = asking_permission || asking_question || record.on_plan_dialog();
    let turning = *state == SessionState::Running || asked;
    let parked = state.on_tasks();
    if background_running {
        // The park survives a daemon restart. The idle title restores how
        // it ends: tasks send a final Stop and a subagent roster can drain
        // on the title feed alone.
        if parked && agent_state == Some("idle") && record.agy_stop == AgyStop::None {
            record.agy_stop = if has_tasks { AgyStop::Reported } else { AgyStop::WaitingForIdle };
        }
        // Once the lead's turn has ended (`Reported` on `fullyIdle: false`, or
        // `WaitingForIdle` on `fullyIdle: true` with live children) and the
        // lead is idle, keep or enter `Idle{Background}` rather than `Running`.
        if matches!(record.agy_stop, AgyStop::Reported | AgyStop::WaitingForIdle)
            && agent_state == Some("idle")
        {
            if completed_now_parked || (matches!(state, SessionState::Idle { .. }) && !parked) {
                return Some(PARKED_STOP);
            }
            if parked {
                return Some(Signal::BackgroundChanged {
                    liveness: mesimon_core::background::Liveness::Working,
                });
            }
            return coming_up.then_some(PARKED_STOP);
        }
        // `ask_question` fires `agent_state: "tool_use"` ~280 ms after its
        // `PreToolUse` while the dialog stands (measured on 1.5.13, T-1235),
        // so only `"working" | "thinking"` resumes a question stop.
        if (matches!(agent_state, Some("working" | "thinking"))
            || (agent_state == Some("tool_use") && !asking_question))
            && matches!(record.agy_stop, AgyStop::Reported | AgyStop::WaitingForIdle)
        {
            record.agy_stop = AgyStop::None;
        }
        let resumed_question =
            asking_question && matches!(agent_state, Some("working" | "thinking"));
        return (coming_up
            || asking_permission
            || resumed_question
            || matches!(state, SessionState::Idle { .. })
            || (*state == SessionState::Running && previous_background == 0))
            .then_some(Signal::TurnStarted);
    }
    let defer_restart_idle = *state
        == (SessionState::Unknown { reason: UnknownReason::DaemonRestarted })
        && !switched
        && !record.observe_only()
        && !record.agy_starting();
    match agent_state? {
        // The old conversation's task park ends with the switch. A ready
        // composer reopens the seat without a completed-work transition.
        "idle" if parked && switched => Some(Signal::Ready),
        // On a paned post-restart seat, `AgyTitle("idle" | "reviewing")` can
        // arrive ~300 ms after an HTTP 429 `AgyStop` lost in the handover gap
        // while AGY's quota modal stands on screen. Defer committing `Idle`
        // until a pane sample verifies no quota modal or dialog stands.
        "idle" | "reviewing" if coming_up && !defer_restart_idle => {
            record.agy_stop = AgyStop::None;
            Some(Signal::Ready)
        }
        "idle" if (turning || parked) && record.agy_stop == AgyStop::WaitingForIdle => {
            record.agy_stop = AgyStop::Completed;
            Some(Signal::TurnEnded { outcome: TurnOutcome::Completed })
        }
        "idle"
            if turning && matches!(record.agy_stop, AgyStop::None | AgyStop::InferredInterrupt) =>
        {
            record.agy_stop = AgyStop::InferredInterrupt;
            Some(Signal::TurnEnded { outcome: TurnOutcome::Interrupted })
        }
        "working" | "thinking" | "tool_use"
            if record.agy_stop == AgyStop::InferredInterrupt
                && (turning || matches!(state, SessionState::Idle { .. })) =>
        {
            record.agy_stop = AgyStop::None;
            Some(Signal::TurnStarted)
        }
        "working" | "thinking"
            if coming_up
                || asked
                || (matches!(state, SessionState::Idle { .. })
                    && record.agy_stop == AgyStop::None) =>
        {
            Some(Signal::TurnStarted)
        }
        "tool_use"
            if coming_up
                || asking_permission
                || (matches!(state, SessionState::Idle { .. })
                    && record.agy_stop == AgyStop::None) =>
        {
            Some(Signal::TurnStarted)
        }
        _ => None,
    }
}

impl Agy {
    pub(crate) fn parse_observed_hook(
        &self,
        frame: &HookFrame,
        record: &mut SessionRecord,
        automatic: bool,
    ) -> HookObservation {
        let mut result = HookObservation::default();
        let payload = &frame.payload;
        // Every hook names the conversation (`conversationId`), and the
        // title feed does from the moment there is one (`conversation_id`,
        // empty before the first prompt): a wake learns it with no
        // `SessionStart`, and a `/clear` or an in-app `/resume` moves it.
        let named = frame_conversation(frame);
        let mut switched = false;
        if let Some(id) = named {
            if record.agy_conversation_id.as_deref() != Some(id) {
                // Children inherit the seat's hooks. Only the terminal's title
                // can switch an established lead conversation (/clear, /resume).
                if record.agy_conversation_id.is_some() {
                    if frame.event != TITLE {
                        return result;
                    }
                    switched = true;
                    // The old conversation's artifacts are owed as they
                    // stand: each names its own lead (T-1410).
                    result.agy_artifacts = artifacts::owe_touched(record);
                    artifacts::end_review(record);
                    // The new conversation's tray starts empty (T-1640).
                    artifacts::clear_tray(record);
                    record.agy_tray_since = 0;
                    record.agy_quota_modal_seen = false;
                    record.agy_hook_quota_hold = false;
                    record.transcript_path = None;
                    record.agy_stop = AgyStop::None;
                    record.agy_background_tasks = 0;
                }
                record.agy_conversation_id = Some(id.to_string());
                result.metadata_changed = true;
            }
        }
        // The transcript from a hook alone: the title feed's path is wrong.
        if frame.event != TITLE {
            if let Some(path) = payload.get("transcriptPath").and_then(Value::as_str) {
                if transcript_path(path) && record.transcript_path.as_deref() != Some(path) {
                    record.transcript_path = Some(path.to_string());
                    result.metadata_changed = true;
                }
            }
        }
        match frame.event.as_str() {
            // A later model call continues this turn. The hook reader
            // checks whether a first call actually took a new prompt.
            PRE_INVOCATION => {
                let first = !automatic
                    && payload.get("invocationNum").and_then(Value::as_u64).unwrap_or(0) == 0;
                // A wake that carried words (T-1593) ends the parked review
                // too: its turn answers it, whatever the report says next.
                if first || record.agy_review_count > 0 || record.agy_parked_review.is_some() {
                    result.metadata_changed |= artifacts::end_review(record);
                }
                // A prompt from a person empties agy's review tray (agy
                // 1.5.21: a timer's or a task's wake keeps it, T-1640).
                // The time is saved with the tray's next entry: an empty
                // tray reads no sidecar, so a prompt alone saves nothing.
                if first {
                    result.metadata_changed |= artifacts::clear_tray(record);
                    record.agy_tray_since = mesimon_core::clock::now_ms();
                }
                // A turn that ended with no `Stop` (an Esc, T-1233) still
                // owes its artifacts' notes: the next turn's first call
                // writes them (T-1410).
                if first && !record.agy_touched.is_empty() {
                    result.agy_artifacts = artifacts::owe_touched(record);
                    result.metadata_changed = true;
                }
                record.agy_stop = AgyStop::None;
                result.signal =
                    Some(if first { Signal::UserPromptSubmit } else { Signal::TurnStarted });
            }
            // `ask_question` sets no `tool_confirmation_pending` on the title
            // feed (measured on 1.5.13, T-1235): `PreToolUse` is its entry,
            // and the feed's return to `working` is its answer.
            PRE_TOOL_USE => {
                if parse_tool_call(payload).is_some_and(|c| c.name == "ask_question") {
                    result.signal = Some(Signal::Attention { reason: Reason::Question });
                }
            }
            POST_TOOL_USE => {
                // Any artifact write, whatever its name or metadata, is in
                // agy's review tray until the next prompt (T-1640).
                let written = artifacts::written(frame, record);
                let lead = written.as_ref().and_then(|_| record.agy_conversation_id.clone());
                if let (Some(w), Some(lead)) = (&written, lead.as_deref()) {
                    result.metadata_changed |= artifacts::tray_witness(record, lead, w);
                }
                let witness = written.filter(|w| w.name.ends_with(".md"));
                // An artifact meant for the person and asking nothing of
                // them is a note owed at the turn's end (T-1410); one
                // asking for feedback is the plan the board reviews, and a
                // later write's metadata can withdraw what an earlier owed.
                if let (Some(w), Some(lead)) = (&witness, lead.as_deref()) {
                    result.metadata_changed |= artifacts::note_witness(record, lead, w);
                }
                let plan = witness.filter(|w| w.class == artifacts::Class::Plan);
                if let Some(name) = plan.map(|w| w.name) {
                    record.agy_artifact = match &record.agy_artifact {
                        AgyArtifact::Unseen => AgyArtifact::Named(name),
                        AgyArtifact::Named(existing) if existing == &name => {
                            AgyArtifact::Named(name)
                        }
                        AgyArtifact::Named(_) | AgyArtifact::PaneOnly => AgyArtifact::PaneOnly,
                    };
                    record.agy_plan_request = None;
                    record.agy_parked_review = None;
                    result.metadata_changed = true;
                }
            }
            // A turn that also wrote a plan for review keeps that review
            // whole; its other artifacts are owed all the same (T-1410).
            STOP if record.agy_review_count > 0 => {
                result.agy_artifacts = artifacts::owe_touched(record);
                result.metadata_changed |= !result.agy_artifacts.is_empty();
            }
            STOP => {
                result.agy_artifacts = artifacts::owe_touched(record);
                result.metadata_changed |= !result.agy_artifacts.is_empty();
                result.metadata_changed |= record.agy_parked_review.take().is_some();
                record.agy_review_count = 0;
                result.signal = stop_signal(payload, record);
                if result.signal == Some(Signal::Attention { reason: Reason::QuotaResume })
                    && !record.agy_quota_modal_seen
                {
                    record.agy_hook_quota_hold = true;
                    result.metadata_changed = true;
                }
                if matches!(
                    result.signal,
                    Some(Signal::TurnEnded { outcome: TurnOutcome::Failed(_) })
                        | Some(Signal::Attention { reason: Reason::QuotaResume })
                ) {
                    result.detail = payload
                        .get("error")
                        .and_then(Value::as_str)
                        .and_then(super::detail_text)
                        .or_else(|| {
                            payload
                                .get("terminationReason")
                                .and_then(Value::as_str)
                                .and_then(super::detail_text)
                        });
                }
            }
            TITLE => {
                let previous_background = record.agy_background_tasks;
                // agy's task count excludes the separately reported subagents.
                let tasks = payload["task_count"].as_u64().unwrap_or(0);
                let subagents = payload["subagents"].as_array().map_or(0, |agents| {
                    agents.iter().filter(|agent| agent["status"] == "running").count()
                });
                record.agy_background_tasks =
                    usize::try_from(tasks).unwrap_or(usize::MAX).saturating_add(subagents);
                result.metadata_changed |= record.agy_background_tasks != previous_background;
                let reviewing = payload["agent_state"] == "reviewing"
                    && payload["artifact_count"].as_u64().is_some_and(|n| n > 0)
                    && named.is_some()
                    && payload["tool_confirmation_pending"] != true;
                // agy 1.5.21 reports `reviewing` after any artifact write
                // until the next prompt (T-1640). A tray that asks nothing
                // is an idle lead, its composer open: not a plan.
                let tray_only = reviewing && artifacts::tray_only(record, &home().join("brain"));
                let agent_state = if tray_only {
                    Some("idle")
                } else {
                    payload.get("agent_state").and_then(Value::as_str)
                };
                result.signal = title_signal(
                    payload,
                    agent_state,
                    record,
                    previous_background,
                    tasks > 0,
                    switched,
                );
                if reviewing && !tray_only {
                    if !reviewable_mode(payload, record) {
                        record.agy_artifact = AgyArtifact::PaneOnly;
                        record.agy_plan_request = None;
                    }
                    artifacts::observe(
                        record,
                        payload["artifact_count"].as_u64().unwrap_or(0),
                        &home().join("brain"),
                        &mut result,
                    );
                } else if record.agy_review_count > 0 {
                    if payload["agent_state"] == "idle"
                        && payload.get("artifact_count").is_none_or(|n| n.as_u64() == Some(0))
                    {
                        result.metadata_changed |= artifacts::end_review(record);
                        result.signal = Some(Signal::TurnEnded { outcome: TurnOutcome::Completed });
                    } else {
                        result.signal = Some(Signal::Attention { reason: Reason::Plan });
                    }
                }
                // `idle` is agy with nothing left to review: its tray is
                // empty, whatever `artifact_count` still says (T-1640).
                if payload["agent_state"] == "idle"
                    && named.is_some()
                    && record.agy_review_count == 0
                {
                    let background_stop = record.agy_background_tasks > 0
                        && matches!(record.agy_stop, AgyStop::Reported | AgyStop::WaitingForIdle);
                    if record.agy_artifact != AgyArtifact::Unseen
                        && (record.on_plan_dialog()
                            || record.agy_stop == AgyStop::Completed
                            || background_stop)
                    {
                        artifacts::end_review(record);
                        result.metadata_changed = true;
                        // Keep the title's normal task signal. If the missing-title timer
                        // already surfaced a Plan, return the lead to its background park.
                        if record.on_plan_dialog() && record.agy_background_tasks > 0 {
                            result.signal = Some(PARKED_STOP);
                        } else if !background_stop {
                            result.signal =
                                Some(Signal::TurnEnded { outcome: TurnOutcome::Completed });
                        }
                    }
                    result.metadata_changed |= artifacts::clear_tray(record);
                }
            }
            _ => {}
        }
        result
    }
}

impl AgentAdapter for Agy {
    fn capabilities(&self) -> AgentCapabilities {
        AgentCapabilities {
            observation: ObservationMode::Hooks,
            resume: ResumePolicy::FreshWhenHistoryMissing,
        }
    }

    fn parse_hook(&self, frame: &HookFrame, record: &mut SessionRecord) -> HookObservation {
        self.parse_observed_hook(frame, record, false)
    }

    fn preview(&self, path: &Path) -> Option<AgentPreview> {
        history::preview(path)
    }

    fn preview_after(
        &self,
        path: &Path,
        prior: Option<&super::PreviewRead>,
    ) -> Option<super::PreviewRead> {
        history::preview_after(path, prior)
    }

    fn rows(
        &self,
        path: &Path,
        at: u64,
        record: &Value,
    ) -> Vec<mesimon_core::mesophon::TranscriptRow> {
        history::rows(path, at, record)
    }

    fn conversation_key(&self, record: &SessionRecord) -> Option<String> {
        mesimon_core::board::SessionKind::Agy.conversation_key(record)
    }

    /// No id is no conversation: agy mints one at the first prompt. A known
    /// id is missing only where agy's own store is there to read and holds
    /// nothing under it.
    fn history_missing(&self, record: &SessionRecord) -> bool {
        let Some(id) = record.agy_conversation_id.as_deref() else { return true };
        let store = home().join("conversations");
        match std::fs::read_dir(&store) {
            Ok(entries) => !entries
                .flatten()
                .any(|e| e.file_name().to_str().is_some_and(|name| name.starts_with(id))),
            Err(_) => false,
        }
    }

    /// Measured on agy 1.5.13 (`presence/presence.go`, `presence/lock_unix.go`,
    /// T-1238): `presence/<conversation>.lock` under agy's home is an empty
    /// BSD `flock(LOCK_EX | LOCK_NB)` file with no PID written inside it.
    /// Probing it takes the exclusive lock (racing agy's own `presence.Acquire`
    /// and touching `~/.gemini`), cannot distinguish `own_pane` from another
    /// process without an owning PID, and agy itself refuses a second writer
    /// at `--conversation` startup (`presence: held by another process`).
    fn external_owner(
        &self,
        _record: &SessionRecord,
        _own_pane: Option<i32>,
    ) -> Option<ExternalOwner> {
        None
    }

    /// agy takes no id at launch, so `identity` names nothing here.
    fn start(&self, context: &LaunchContext<'_>, _identity: &str) -> Result<LaunchSpec, String> {
        launch(context, None).map(LaunchSpec::plain)
    }

    fn resume(
        &self,
        context: &LaunchContext<'_>,
        record: &SessionRecord,
    ) -> Result<LaunchSpec, String> {
        launch(context, record.agy_conversation_id.as_deref()).map(LaunchSpec::plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook_settings::HookSet;
    use mesimon_core::board::{AgentTools, ColumnSettings, SessionKind};
    use mesimon_core::tier::{Effort, Tier};

    fn frame(event: &str, payload: Value) -> HookFrame {
        let header = json!({"v": 1, "session": "s", "event": event});
        crate::ingest::parse_frame(format!("{header}\n{payload}").as_bytes()).unwrap()
    }

    fn record(state: SessionState) -> SessionRecord {
        SessionRecord::new(
            uuid::Uuid::from_u128(7),
            SessionKind::Agy,
            ulid::Ulid(1),
            vec!["agy".into()],
            "/repo".into(),
            state,
        )
    }

    #[test]
    fn plan_notes_read_only_regular_files_in_the_lead_conversation() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let brain = root.path().join("brain");
        let dir = brain.join(ID);
        std::fs::create_dir_all(&dir).unwrap();
        let mut rec = record(SessionState::Running);
        rec.agy_conversation_id = Some(ID.into());
        rec.agy_plan_request = Some(format!("agy-plan/{ID}/call/plan.md"));
        rec.agy_artifact = AgyArtifact::Named("proposal.md".into());
        let read = |rec: &mut SessionRecord| {
            let mut observation = HookObservation::default();
            artifacts::observe(rec, 1, &brain, &mut observation);
            observation.plan
        };
        let file = dir.join("proposal.md");
        let outside = root.path().join("outside.md");
        std::fs::write(&outside, "other conversation").unwrap();
        symlink(&outside, &file).unwrap();
        assert_eq!(read(&mut rec), None);
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, "# The new plan").unwrap();
        assert_eq!(read(&mut rec).as_deref(), Some("# The new plan"));
        std::fs::rename(&dir, root.path().join("moved")).unwrap();
        symlink(root.path().join("moved"), &dir).unwrap();
        assert_eq!(read(&mut rec), None);
    }

    #[test]
    fn single_witnessed_markdown_artifacts_bind_in_plan_and_auto_modes_only() {
        let root = tempfile::tempdir().unwrap();
        with_test_home(root.path(), || {
            let dir = root.path().join("brain").join(ID);
            std::fs::create_dir_all(&dir).unwrap();
            let dir = dir.canonicalize().unwrap();
            let mut rec = record(SessionState::Running);
            rec.agy_conversation_id = Some(ID.into());

            let post = |path: &Path, feedback: bool| {
                frame(
                    POST_TOOL_USE,
                    json!({
                        "conversationId": ID,
                        "artifactDirectoryPath": dir,
                        "toolCall": {
                            "id": "w1",
                            "name": "write_file",
                            "args": {
                                "Path": path,
                                "ArtifactMetadata": {
                                    "UserFacing": true,
                                    "RequestFeedback": feedback,
                                }
                            }
                        }
                    }),
                )
            };
            let review = |mode: &str, count: u64| {
                frame(
                    TITLE,
                    json!({
                        "conversation_id": ID,
                        "cycle_mode": mode,
                        "agent_state": "reviewing",
                        "artifact_count": count,
                    }),
                )
            };

            let proposal = dir.join("proposal.md");
            std::fs::write(&proposal, "# First proposal").unwrap();
            let _ = Agy.parse_hook(&post(&proposal, true), &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));

            let obs1 = Agy.parse_hook(&review("auto", 1), &mut rec);
            assert_eq!(obs1.plan.as_deref(), Some("# First proposal"));
            let (req1, md1) = obs1.agy_candidate.expect("auto mode proposal bound");
            assert_eq!(md1, "# First proposal");
            assert!(req1.ends_with("/proposal.md"), "{req1}");
            rec.agy_plan_request = Some(req1.clone());
            assert!(artifacts::current(&rec, &req1));

            // Rewriting the same file in the same turn keeps `Named("proposal.md")` and mints a new request.
            std::fs::write(&proposal, "# Revised proposal").unwrap();
            let _ = Agy.parse_hook(&post(&proposal, true), &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));
            let obs2 = Agy.parse_hook(&review("plan", 1), &mut rec);
            let (req2, md2) = obs2.agy_candidate.expect("plan mode proposal bound");
            assert_eq!(md2, "# Revised proposal");
            assert!(req2.ends_with("/proposal.md") && req2 != req1, "{req2}");

            // Non-feedback `.md` writes do not disturb the single witnessed feedback artifact.
            let notes = dir.join("notes.md");
            std::fs::write(&notes, "scratch").unwrap();
            let _ = Agy.parse_hook(&post(&notes, false), &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));

            // Writing a second feedback-requesting `.md` file in the same turn forces `PaneOnly`.
            let walkthrough = dir.join("walkthrough.md");
            std::fs::write(&walkthrough, "# Walkthrough").unwrap();
            let _ = Agy.parse_hook(&post(&walkthrough, true), &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::PaneOnly);
            let obs_pair = Agy.parse_hook(&review("auto", 1), &mut rec);
            assert!(obs_pair.agy_candidate.is_none());
            assert!(obs_pair.plan.is_none());
        });
    }

    /// What agy 1.5.21 sent (T-1640, measured): any artifact write puts the
    /// lead at `reviewing` after its `Stop`, whatever its metadata or name,
    /// `artifact_count` counts every artifact the conversation holds, a
    /// task's wake keeps the tray and a prompt from a person empties it.
    mod tray {
        use super::*;
        use mesimon_core::board::{AgyTray, ExitReason, StopReason};

        pub(super) struct Seat {
            pub dir: PathBuf,
            pub rec: SessionRecord,
        }

        impl Seat {
            pub fn new(root: &Path) -> Self {
                let dir = root.join("brain").join(ID);
                std::fs::create_dir_all(&dir).unwrap();
                let dir = dir.canonicalize().unwrap();
                let mut rec = record(SessionState::Idle { stop_reason: StopReason::EndTurn });
                rec.agy_conversation_id = Some(ID.into());
                Seat { dir, rec }
            }

            fn hook(&mut self, event: &str, extra: Value, automatic: bool) -> HookObservation {
                let mut p = json!({"conversationId": ID});
                p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
                Agy.parse_observed_hook(&frame(event, p), &mut self.rec, automatic)
            }

            /// A prompt from a person (`automatic: false`) or a task's wake.
            pub fn prompt(&mut self, automatic: bool) {
                let obs = self.hook(PRE_INVOCATION, json!({"invocationNum": 0}), automatic);
                assert_eq!(
                    obs.signal,
                    Some(if automatic { Signal::TurnStarted } else { Signal::UserPromptSubmit })
                );
                self.rec.state = SessionState::Running;
            }

            /// A write of `name` with `meta` inline (`None`: no metadata,
            /// so the sidecar, if any, says what it is).
            pub fn write(&mut self, name: &str, meta: Option<(bool, bool)>) {
                let path = self.dir.join(name);
                std::fs::write(&path, "# Text").unwrap();
                let mut args = json!({"Path": path});
                if let Some((user_facing, feedback)) = meta {
                    args["ArtifactMetadata"] =
                        json!({"UserFacing": user_facing, "RequestFeedback": feedback});
                }
                self.hook(
                    POST_TOOL_USE,
                    json!({
                        "artifactDirectoryPath": self.dir,
                        "toolCall": {"id": "w", "name": "write_file", "args": args},
                    }),
                    false,
                );
            }

            pub fn stop(&mut self) {
                let obs = self.hook(STOP, json!({"terminationReason": "NO_TOOL_CALL"}), false);
                assert_eq!(obs.signal, Some(Signal::TurnEnded { outcome: TurnOutcome::Completed }));
                self.rec.state = SessionState::Idle { stop_reason: StopReason::EndTurn };
            }

            pub fn title(&mut self, state: &str, count: u64) -> HookObservation {
                let p = json!({
                    "conversation_id": ID,
                    "agent_state": state,
                    "artifact_count": count,
                    "cycle_mode": "auto",
                });
                Agy.parse_hook(&frame(TITLE, p), &mut self.rec)
            }
        }

        fn plan(obs: &HookObservation) -> bool {
            obs.signal == Some(Signal::Attention { reason: Reason::Plan })
        }

        #[test]
        fn a_tray_that_asks_nothing_is_an_idle_lead_through_a_task_s_wake() {
            let root = tempfile::tempdir().unwrap();
            with_test_home(root.path(), || {
                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.write("summary.md", Some((true, false)));
                seat.stop();
                // Three: the conversation held two before this turn.
                let obs = seat.title("reviewing", 3);
                assert!(!plan(&obs), "{:?}", obs.signal);
                assert_eq!(obs.signal, None, "the turn's end is the Stop's");
                assert_eq!(seat.rec.agy_review_count, 0);
                assert!(obs.agy_candidate.is_none() && obs.plan.is_none());
                assert!(seat.rec.agy_touched.is_empty(), "the summary's note is owed");
                assert_eq!(seat.rec.agy_pending.len(), 1);

                // A task's wake keeps agy's tray: its end is `reviewing` again.
                seat.prompt(true);
                seat.stop();
                assert!(!plan(&seat.title("reviewing", 3)));
                assert_eq!(seat.rec.agy_review_count, 0);

                // Parked on a timer, the same report keeps the park.
                seat.rec.state = SessionState::Idle { stop_reason: StopReason::Background };
                let p = json!({
                    "conversation_id": ID, "agent_state": "reviewing",
                    "artifact_count": 3, "task_count": 1,
                });
                let obs = Agy.parse_hook(&frame(TITLE, p), &mut seat.rec);
                assert_ne!(obs.signal, Some(Signal::TurnStarted), "no turn is running");
                assert!(!plan(&obs));

                // A text file and a private one fill the tray too, owing no note.
                seat.rec.agy_background_tasks = 0;
                seat.prompt(false);
                assert!(seat.rec.agy_tray.is_empty(), "a prompt empties the tray");
                seat.write("probe.txt", Some((true, false)));
                seat.write("scratch.md", Some((false, false)));
                seat.stop();
                assert!(!plan(&seat.title("reviewing", 5)));
                assert_eq!(seat.rec.agy_tray.len(), 2);
                assert!(seat.rec.agy_touched.is_empty(), "neither is a note owed");
                assert_eq!(seat.rec.agy_pending.len(), 1, "only the summary's");
            });
        }

        #[test]
        fn a_feedback_request_in_the_tray_is_still_the_plan() {
            let root = tempfile::tempdir().unwrap();
            with_test_home(root.path(), || {
                // Nothing witnessed since the prompt: the review is agy's own.
                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.stop();
                assert!(plan(&seat.title("reviewing", 1)), "an unseen write stays in the pane");

                // A summary, then the same file rewritten asking for feedback.
                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.write("proposal.md", Some((true, false)));
                seat.write("proposal.md", Some((true, true)));
                seat.stop();
                let obs = seat.title("reviewing", 1);
                assert!(plan(&obs));
                assert!(obs.agy_candidate.is_some(), "the witnessed plan binds");

                // A feedback text file beside a summary.
                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.write("summary.md", Some((true, false)));
                seat.write("decide.txt", Some((true, true)));
                seat.stop();
                assert!(plan(&seat.title("reviewing", 2)));

                // A plan this daemon never saw written: its sidecar says so.
                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.write("notes.md", Some((true, false)));
                std::fs::write(seat.dir.join("unseen.md"), "# Plan").unwrap();
                std::fs::write(
                    seat.dir.join("unseen.md.metadata.json"),
                    r#"{"userFacing": true, "requestFeedback": true}"#,
                )
                .unwrap();
                seat.stop();
                assert!(plan(&seat.title("reviewing", 3)));

                // One approved before the last prompt asks nothing now.
                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.rec.agy_tray_since = mesimon_core::clock::now_ms() + 60_000;
                seat.write("later.md", Some((true, false)));
                seat.stop();
                assert!(!plan(&seat.title("reviewing", 4)), "an old sidecar is no plan");
            });
        }

        /// A seat woken with no witness of its review (T-2070): agy's own
        /// files bind it, or show it asks nothing, or leave it the pane's.
        #[test]
        fn a_review_nothing_witnessed_is_bound_or_let_go_only_on_proof() {
            let root = tempfile::tempdir().unwrap();
            with_test_home(root.path(), || {
                let mut seat = Seat::new(root.path());
                let dir = seat.dir.clone();
                let logs = dir.join(".system_generated/logs");
                std::fs::create_dir_all(&logs).unwrap();
                let transcript = logs.join("transcript_full.jsonl");
                let file = |name: &str, feedback: Option<bool>| {
                    std::fs::write(dir.join(name), "# The proposal\n").unwrap();
                    if let Some(ask) = feedback {
                        let meta = json!({"userFacing": true, "requestFeedback": ask});
                        std::fs::write(dir.join(format!("{name}.metadata.json")), meta.to_string())
                            .unwrap();
                    }
                };
                let said = |text: &str| {
                    json!({"source": "USER_EXPLICIT", "type": "USER_INPUT",
                        "content": format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>")})
                };
                let wrote = json!({"source": "MODEL", "type": "PLANNER_RESPONSE",
                    "tool_calls": [{"name": "write_file", "args": {
                        "Path": dir.join("proposal.md"),
                        "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}}}]});
                let log = |steps: &[&Value]| {
                    let lines: String = steps.iter().map(|s| format!("{s}\n")).collect();
                    std::fs::write(&transcript, lines).unwrap();
                };
                // The wake of a record that kept no request and no tray.
                let mut wake = |count: u64, note: Option<ulid::Ulid>| {
                    seat.rec.set_state(SessionState::Exited { reason: ExitReason::Killed });
                    seat.rec.set_state(SessionState::Spawning);
                    seat.rec.transcript_path = Some(transcript.to_string_lossy().into_owned());
                    seat.rec.plan_note = note;
                    seat.title("reviewing", count)
                };
                let pane_only = |obs: &HookObservation, why: &str| {
                    assert!(plan(obs) && obs.agy_candidate.is_none(), "{why}: {:?}", obs.signal);
                };

                file("proposal.md", Some(true));
                log(&[&said("Draft it"), &wrote]);
                let obs = wake(1, None);
                assert!(plan(&obs) && !obs.agy_candidate_recovered, "its note is owed");
                let (request, markdown) = obs.agy_candidate.expect("the open review is bound");
                assert!(request.ends_with("/proposal.md"), "{request}");
                assert_eq!(markdown, "# The proposal\n");
                let obs = wake(1, Some(ulid::Ulid::new()));
                assert!(obs.agy_candidate.is_some() && obs.agy_candidate_recovered, "a note kept");

                pane_only(&wake(2, None), "two in the tray");
                log(&[&said("Draft it"), &wrote, &said("[Approved] proposal.md")]);
                pane_only(&wake(1, None), "decided already");
                log(&[&said("Draft it"), &wrote]);
                file("other.md", Some(true));
                pane_only(&wake(1, None), "two ask");
                file("other.md", Some(false));
                assert!(wake(1, None).agy_candidate.is_some(), "one asks beside one that does not");
                file("bare.md", None);
                pane_only(&wake(1, None), "a file with no sidecar");

                // Every artifact asks nothing: no plan, whatever the count.
                file("proposal.md", Some(false));
                pane_only(&wake(2, None), "still a file with no sidecar");
                file("bare.md", Some(false));
                assert!(!plan(&wake(3, None)), "nothing asks");
                std::fs::write(dir.join("bare.md.metadata.json"), "{\"userFa").unwrap();
                pane_only(&wake(3, None), "a sidecar half written");
            });
        }

        #[test]
        fn the_tray_empties_on_a_prompt_an_idle_report_a_switch_and_an_exit() {
            let root = tempfile::tempdir().unwrap();
            with_test_home(root.path(), || {
                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.write("summary.md", Some((true, false)));
                assert_eq!(seat.rec.agy_tray.len(), 1);
                seat.prompt(false);
                assert!(seat.rec.agy_tray.is_empty(), "a prompt from a person");

                seat.write("summary.md", Some((true, false)));
                seat.stop();
                let obs = seat.title("idle", 3);
                assert!(seat.rec.agy_tray.is_empty(), "idle is nothing left to review");
                assert!(obs.metadata_changed);
                // Then a review no write explains is agy's own again.
                assert!(plan(&seat.title("reviewing", 3)));

                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.write("summary.md", Some((true, false)));
                let p = json!({"conversation_id": "fed456", "agent_state": "idle"});
                let _ = Agy.parse_hook(&frame(TITLE, p), &mut seat.rec);
                assert!(seat.rec.agy_tray.is_empty(), "a switch starts another tray");

                // Another conversation's entry explains nothing here.
                let mut seat = Seat::new(root.path());
                seat.rec.agy_tray = vec![AgyTray {
                    lead: "fed456".into(),
                    name: "summary.md".into(),
                    feedback: false,
                }];
                assert!(plan(&seat.title("reviewing", 1)));

                // A park keeps the tray for the wake; an exit lets it go.
                let mut seat = Seat::new(root.path());
                seat.prompt(false);
                seat.write("summary.md", Some((true, false)));
                seat.rec.set_state(SessionState::Sleeping);
                seat.rec.set_state(SessionState::Spawning);
                assert_eq!(seat.rec.agy_tray.len(), 1);
                seat.rec.set_state(SessionState::Exited { reason: ExitReason::Killed });
                assert!(seat.rec.agy_tray.is_empty());
            });
        }
    }

    #[test]
    fn edit_file_revisions_and_default_inherit_launches_stay_bound() {
        let root = tempfile::tempdir().unwrap();
        with_test_home(root.path(), || {
            let dir = root.path().join("brain").join(ID);
            std::fs::create_dir_all(&dir).unwrap();
            let dir = dir.canonicalize().unwrap();
            let proposal = dir.join("proposal.md");
            std::fs::write(&proposal, "# Revised proposal").unwrap();
            std::fs::write(
                dir.join("proposal.md.metadata.json"),
                r#"{"userFacing":true,"requestFeedback":true}"#,
            )
            .unwrap();

            // Default `AgyMode::Inherit` launch omits `--mode` from argv.
            let mut rec = record(SessionState::Running);
            rec.agy_conversation_id = Some(ID.into());
            let edit_no_meta = frame(
                POST_TOOL_USE,
                json!({
                    "conversationId": ID,
                    "artifactDirectoryPath": dir,
                    "toolCall": {
                        "id": "e1",
                        "name": "edit_file",
                        "args": { "Path": proposal }
                    }
                }),
            );
            let _ = Agy.parse_hook(&edit_no_meta, &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));

            // Title omitting `cycle_mode` on an Inherit launch defaults to reviewable (`auto`).
            let no_mode_title = frame(
                TITLE,
                json!({
                    "conversation_id": ID,
                    "agent_state": "reviewing",
                    "artifact_count": 1,
                }),
            );
            let obs = Agy.parse_hook(&no_mode_title, &mut rec);
            assert!(obs
                .agy_candidate
                .as_ref()
                .is_some_and(|(r, md)| r.ends_with("/proposal.md") && md == "# Revised proposal"));
            assert_eq!(obs.plan.as_deref(), Some("# Revised proposal"));

            // Explicit `AgyMode::Default` in session `--settings` still demotes to `PaneOnly`.
            let sess_settings = root.path().join("default-session.json");
            std::fs::write(&sess_settings, r#"{"agentMode":""}"#).unwrap();
            rec.argv = vec!["agy".into(), "--settings".into(), sess_settings.display().to_string()];
            rec.agy_artifact = AgyArtifact::Named("proposal.md".into());
            let obs_default = Agy.parse_hook(&no_mode_title, &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::PaneOnly);
            assert!(obs_default.agy_candidate.is_none());

            // Explicit empty `cycle_mode: ""` in AgyTitle stays non-reviewable
            // even when `--mode plan` is in argv (never falls back past an explicit string).
            rec.argv = vec!["agy".into(), "--mode".into(), "plan".into()];
            rec.agy_artifact = AgyArtifact::Named("proposal.md".into());
            let empty_mode_title = frame(
                TITLE,
                json!({
                    "conversation_id": ID,
                    "cycle_mode": "",
                    "agent_state": "reviewing",
                    "artifact_count": 1,
                }),
            );
            let obs_empty = Agy.parse_hook(&empty_mode_title, &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::PaneOnly);
            assert!(obs_empty.agy_candidate.is_none());

            // Non-reviewing titles never demote a witnessed artifact or read settings.
            rec.argv = vec!["agy".into(), "--settings".into(), sess_settings.display().to_string()];
            rec.agy_artifact = AgyArtifact::Named("proposal.md".into());
            let idle_title = frame(
                TITLE,
                json!({
                    "conversation_id": ID,
                    "agent_state": "working",
                }),
            );
            let _ = Agy.parse_hook(&idle_title, &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));

            // Oversized `.metadata.json` sidecar (> 64 KiB) is rejected even when
            // its first 64 KiB is a valid complete JSON object (guards against prefix truncation).
            rec.argv = vec!["agy".into()];
            rec.agy_artifact = AgyArtifact::Unseen;
            let prefix = r#"{"UserFacing":true,"RequestFeedback":true}"#;
            let mut oversized = String::with_capacity(64 * 1024 + 1);
            oversized.push_str(prefix);
            oversized.push_str(&" ".repeat(64 * 1024 - prefix.len()));
            oversized.push(' ');
            assert_eq!(oversized.len(), 64 * 1024 + 1);
            std::fs::write(dir.join("proposal.md.metadata.json"), oversized).unwrap();
            let _ = Agy.parse_hook(&edit_no_meta, &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Unseen);

            // Explicit `replace_file_content` with ArtifactMetadata also witnesses the file.
            rec.argv = vec!["agy".into()];
            rec.agy_artifact = AgyArtifact::Unseen;
            let replace_meta = frame(
                POST_TOOL_USE,
                json!({
                    "conversationId": ID,
                    "artifactDirectoryPath": dir,
                    "toolCall": {
                        "id": "e2",
                        "name": "replace_file_content",
                        "args": {
                            "TargetFile": proposal,
                            "ArtifactMetadata": {
                                "UserFacing": true,
                                "RequestFeedback": true,
                            }
                        }
                    }
                }),
            );
            let _ = Agy.parse_hook(&replace_meta, &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));
        });
    }

    #[test]
    fn box_drawing_tabs_emoji_and_large_artifacts_bind_and_survive_automatic_wakes() {
        let root = tempfile::tempdir().unwrap();
        with_test_home(root.path(), || {
            let dir = root.path().join("brain").join(ID);
            std::fs::create_dir_all(&dir).unwrap();
            let dir = dir.canonicalize().unwrap();
            let mut rec = record(SessionState::Running);
            rec.agy_conversation_id = Some(ID.into());

            let proposal = dir.join("proposal.md");
            let rich = "# Architecture\r\n\r\n┌── box ──┐\n│\tstep 1 ⚠️ │\n└── end ──┘\n";
            std::fs::write(&proposal, rich).unwrap();
            let post = frame(
                POST_TOOL_USE,
                json!({
                    "conversationId": ID,
                    "artifactDirectoryPath": dir,
                    "toolCall": {
                        "id": "w1",
                        "name": "write_file",
                        "args": {
                            "Path": proposal,
                            "ArtifactMetadata": {
                                "UserFacing": true,
                                "RequestFeedback": true,
                            }
                        }
                    }
                }),
            );
            let _ = Agy.parse_hook(&post, &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));

            // Failed PostToolUse on another `.md` file does not demote the witnessed artifact.
            let failed_other = frame(
                POST_TOOL_USE,
                json!({
                    "conversationId": ID,
                    "artifactDirectoryPath": dir,
                    "error": "file already exists",
                    "toolCall": {
                        "id": "w2",
                        "name": "write_file",
                        "args": {
                            "Path": dir.join("other.md"),
                            "ArtifactMetadata": {
                                "UserFacing": true,
                                "RequestFeedback": true,
                            }
                        }
                    }
                }),
            );
            let _ = Agy.parse_hook(&failed_other, &mut rec);
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));

            // An automatic subagent/background wake at `invocationNum: 0` keeps the witnessed artifact.
            let auto_wake = frame(
                PRE_INVOCATION,
                json!({
                    "conversationId": ID,
                    "invocationNum": 0,
                    "lastUserInput": "Initial prompt"
                }),
            );
            let wake_obs = Agy.parse_observed_hook(&auto_wake, &mut rec, true);
            assert_eq!(wake_obs.signal, Some(Signal::TurnStarted));
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));

            let review = frame(
                TITLE,
                json!({
                    "conversation_id": ID,
                    "cycle_mode": "auto",
                    "agent_state": "reviewing",
                    "artifact_count": 1,
                }),
            );
            let obs = Agy.parse_hook(&review, &mut rec);
            let (req, md) = obs.agy_candidate.expect("rich markdown artifact bound");
            assert!(req.ends_with("/proposal.md"), "{req}");
            assert_eq!(md, rich);
            assert_eq!(obs.plan.as_deref(), Some(artifacts::plan_note_body(rich).as_str()));

            // Artifacts exceeding `NOTE_MAX_BYTES` still bind for crown/phone review while saving a bounded note.
            let large = "x".repeat(40_000);
            std::fs::write(&proposal, &large).unwrap();
            let _ = Agy.parse_hook(&post, &mut rec);
            let obs_large = Agy.parse_hook(&review, &mut rec);
            let (req_large, md_large) = obs_large.agy_candidate.expect("large artifact bound");
            assert!(req_large.ends_with("/proposal.md") && req_large != req);
            assert_eq!(md_large.len(), 40_000);
            let saved = obs_large.plan.expect("bounded plan note");
            assert!(saved.len() <= mesimon_core::board::NOTE_MAX_BYTES);
            assert!(saved.contains("40000 bytes") && saved.contains("truncated"));
        });
    }

    fn context<'a>(paths: &'a crate::paths::Paths, cwd: &'a Path, tier: Tier) -> LaunchContext<'a> {
        LaunchContext {
            paths,
            cwd,
            managed_git_worktree: false,
            session: uuid::Uuid::from_u128(7),
            tools: AgentTools::Off.into(),
            brief: false,
            crowned: false,
            column: ColumnSettings::default(),
            plan: false,
            tier,
            mod_dir: None,
            road: mesimon_core::road::Road::Hooks,
            hook_set: HookSet::Full,
        }
    }

    fn pair<'a>(argv: &'a [String], flag: &str) -> Vec<&'a str> {
        argv.windows(2).filter(|w| w[0] == flag).map(|w| w[1].as_str()).collect()
    }

    /// A repository and a worktree folder beside it, with the board's state
    /// under the same temporary root: `(root, paths, tree)`.
    fn bed() -> (tempfile::TempDir, crate::paths::Paths, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let (repo, tree) = (root.path().join("repo"), root.path().join("tree"));
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        let mut paths = crate::paths::Paths::for_repo(&repo).unwrap();
        paths.state_dir = root.path().join("state");
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        (root, paths, tree)
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// T-1848: the session folder's own `.git`, which every seat may read.
    fn session_git(paths: &crate::paths::Paths, session: uuid::Uuid) -> String {
        format!("read_file({}/.git)", session_dir(paths, session).display())
    }

    const ID: &str = "e491708f-fd93-4aec-9a23-1ad87af7c910";

    #[test]
    fn agy_recovers_a_sleeping_leads_transcript_on_board_load() {
        let (_root, paths, _) = bed();
        std::fs::create_dir_all(paths.board_dir.join("board")).unwrap();
        let mut seat = record(SessionState::Sleeping);
        let brain = home().join("brain");
        let log = ".system_generated/logs/transcript_full.jsonl";
        seat.agy_conversation_id = Some(ID.into());
        seat.transcript_path =
            Some(brain.join(uuid::Uuid::nil().to_string()).join(log).display().to_string());
        let mut board = mesimon_core::board::Board::with_default_columns();
        board.sessions.push(seat);
        crate::store::save_sessions(&paths, &board).unwrap();
        let loaded = crate::store::load(&paths).unwrap();
        assert_eq!(
            loaded.board.sessions[0].transcript_path.as_deref(),
            brain.join(ID).join(log).to_str()
        );
    }

    #[test]
    fn agy_resuming_before_an_inferred_interrupt_settles_keeps_the_turn() {
        use mesimon_core::attention::{Machine, SETTLE_MS};
        let mut rec = record(SessionState::Running);
        let mut machine = Machine::new(SessionState::Running, 0);
        for (at, state) in [(1, "idle"), (301, "working")] {
            let title = frame(TITLE, json!({"conversation_id": ID, "agent_state": state}));
            if let Some(signal) = Agy.parse_hook(&title, &mut rec).signal {
                machine.apply(&signal, at);
            }
        }
        assert!(machine.tick(1 + SETTLE_MS).is_none());
        assert_eq!(machine.state(), &SessionState::Running);
    }

    /// What agy 1.5.8 sent through one turn with a confirmation in it, in
    /// order: the seat comes up idle, the prompt starts the turn, the dialog
    /// asks, its answer resumes, and `Stop` ends it.
    #[test]
    fn a_turn_reads_as_ready_prompt_ask_resume_and_end() {
        let mut rec = record(SessionState::Spawning);
        let title = |state: &str, pending: bool| {
            let mut p = json!({"agent_state": state, "conversation_id": ""});
            if pending {
                p["tool_confirmation_pending"] = true.into();
            }
            frame(TITLE, p)
        };
        // Signing in says nothing; the prompt box says the seat is up.
        assert_eq!(Agy.parse_hook(&title("authenticating", false), &mut rec).signal, None);
        assert_eq!(Agy.parse_hook(&title("idle", false), &mut rec).signal, Some(Signal::Ready));
        assert_eq!(rec.agy_conversation_id, None, "an empty id names no conversation");

        rec.state = SessionState::Idle { stop_reason: mesimon_core::board::StopReason::Unknown };
        let hook = |event: &str, extra: Value| {
            let mut p = json!({"conversationId": ID, "hookEventName": "x"});
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            frame(event, p)
        };
        let started = Agy.parse_hook(&hook(SESSION_START, json!({})), &mut rec);
        assert_eq!(started.signal, None);
        assert!(started.metadata_changed);
        assert_eq!(rec.agy_conversation_id.as_deref(), Some(ID));
        let first = Agy.parse_hook(&hook(PRE_INVOCATION, json!({"invocationNum": 0})), &mut rec);
        assert_eq!(first.signal, Some(Signal::UserPromptSubmit));
        assert!(!first.metadata_changed, "the same id again changes nothing");

        rec.state = SessionState::Running;
        // A working report mid-turn is no news; a pending confirmation is.
        assert_eq!(Agy.parse_hook(&title("working", false), &mut rec).signal, None);
        assert_eq!(
            Agy.parse_hook(&title("tool_use", true), &mut rec).signal,
            Some(Signal::Attention { reason: Reason::Permission })
        );
        rec.state = SessionState::RequiresAction { reason: Reason::Permission };
        assert_eq!(
            Agy.parse_hook(&title("working", false), &mut rec).signal,
            Some(Signal::TurnStarted)
        );
        rec.state = SessionState::Running;
        assert_eq!(
            Agy.parse_hook(&hook(PRE_INVOCATION, json!({"invocationNum": 2})), &mut rec).signal,
            Some(Signal::TurnStarted)
        );
        let stop = json!({"terminationReason": "NO_TOOL_CALL", "fullyIdle": true});
        assert_eq!(
            Agy.parse_hook(&hook(STOP, stop), &mut rec).signal,
            Some(Signal::TurnEnded { outcome: TurnOutcome::Completed })
        );
        // The idle report that follows a stop never restates the turn's end.
        rec.state = SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn };
        assert_eq!(Agy.parse_hook(&title("idle", false), &mut rec).signal, None);
    }

    #[test]
    fn invocation_step_distinguishes_a_task_wake_from_repeated_prompt_words() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(ID).join(".system_generated/logs/transcript_full.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT"}
{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE"}
{"step_index":2,"source":"SYSTEM","type":"SYSTEM_MESSAGE"}
{"step_index":3,"source":"USER_EXPLICIT","type":"USER_INPUT"}
"#,
        )
        .unwrap();
        let mut hook = frame(
            PRE_INVOCATION,
            json!({
                "conversationId": ID, "transcriptPath": path,
                "invocationNum": 0, "initialNumSteps": 2, "lastUserInput": "Continue",
            }),
        );
        assert!(automatic_invocation(&hook), "the wake reuses old prompt text");
        hook.payload["initialNumSteps"] = 4.into();
        assert!(!automatic_invocation(&hook), "an identical new prompt has its own step");
        hook.payload["initialNumSteps"] = 2.into();
        hook.payload["invocationNum"] = 1.into();
        assert!(!automatic_invocation(&hook), "a later invocation has no new prompt to check");
    }

    /// An Esc mid-turn (1.5.9, T-1233): no `Stop`, the feed goes `working`
    /// then `idle`. That idle, on a running or asking turn, is the
    /// interrupt; behind the turn's `Stop`, whose leave is still settling
    /// while the record reads `Running`, it says nothing.
    #[test]
    fn an_idle_report_with_no_stop_before_it_is_the_interrupt() {
        use mesimon_core::board::StopReason;
        let idle = frame(TITLE, json!({"agent_state": "idle", "conversation_id": ID}));
        let invoked = frame(PRE_INVOCATION, json!({"invocationNum": 0}));
        let interrupted = Some(Signal::TurnEnded { outcome: TurnOutcome::Interrupted });
        let mut rec = record(SessionState::Running);
        let _ = Agy.parse_hook(&invoked, &mut rec);
        assert_eq!(Agy.parse_hook(&idle, &mut rec).signal, interrupted);
        rec.state = SessionState::RequiresAction { reason: Reason::Permission };
        assert_eq!(Agy.parse_hook(&idle, &mut rec).signal, interrupted);
        // A completed turn: its `Stop`, then the idle, the record still
        // `Running` inside the settle.
        rec.state = SessionState::Running;
        let stop = frame(STOP, json!({"terminationReason": "NO_TOOL_CALL", "fullyIdle": true}));
        assert!(Agy.parse_hook(&stop, &mut rec).signal.is_some());
        assert_eq!(Agy.parse_hook(&idle, &mut rec).signal, None);
        // A partial stop parks at `Idle{Background}` (keeping the seat working)
        // and the lead's idle while background work runs neither finishes the
        // seat nor reports an Esc.
        let busy = frame(STOP, json!({"terminationReason": "NO_TOOL_CALL", "fullyIdle": false}));
        let _ = Agy.parse_hook(&invoked, &mut rec);
        assert_eq!(Agy.parse_hook(&busy, &mut rec).signal, Some(PARKED_STOP));
        assert_eq!(Agy.parse_hook(&idle, &mut rec).signal, None);
        rec.state = SessionState::Idle { stop_reason: StopReason::Background };
        assert_eq!(Agy.parse_hook(&idle, &mut rec).signal, None);
        rec.state = SessionState::Running;
        // The next turn's first call clears the stop: its Esc is read again.
        let _ = Agy.parse_hook(&stop, &mut rec);
        let _ = Agy.parse_hook(&invoked, &mut rec);
        assert_eq!(Agy.parse_hook(&idle, &mut rec).signal, interrupted);
        // Not on a seat at its trust dialog, nor one idle.
        for state in [
            SessionState::RequiresAction { reason: Reason::Trust },
            SessionState::Idle { stop_reason: StopReason::EndTurn },
        ] {
            rec.state = state;
            assert_eq!(Agy.parse_hook(&idle, &mut rec).signal, None);
        }
    }

    #[test]
    fn only_the_leads_stop_and_a_quiet_roster_finish_the_seat() {
        let parent = "/tmp/lead.jsonl";
        let mut rec = record(SessionState::Running);
        let main = frame(PRE_INVOCATION, json!({"conversationId": ID, "transcriptPath": parent}));
        let _ = Agy.parse_hook(&main, &mut rec);
        let title = |status| {
            frame(
                TITLE,
                json!({
                    "conversation_id": ID, "agent_state": "idle",
                    "subagents": [{"status": "completed"}, {"status": status}]
                }),
            )
        };
        let busy = title("running");
        assert_eq!(Agy.parse_hook(&busy, &mut rec).signal, Some(Signal::TurnStarted));
        let child = json!({"conversationId": "abc123", "transcriptPath": "/tmp/child.jsonl",
                           "fullyIdle": true, "terminationReason": "NO_TOOL_CALL"});
        for event in [SESSION_START, PRE_INVOCATION, STOP] {
            let child = Agy.parse_hook(&frame(event, child.clone()), &mut rec);
            assert_eq!(child.signal, None);
            assert!(!child.metadata_changed);
        }
        assert_eq!(rec.agy_conversation_id.as_deref(), Some(ID));
        assert_eq!(rec.transcript_path.as_deref(), Some(parent));
        assert_eq!(Agy.parse_hook(&busy, &mut rec).signal, None);
        let stop = frame(STOP, json!({"conversationId": ID, "fullyIdle": true}));
        assert_eq!(Agy.parse_hook(&stop, &mut rec).signal, Some(PARKED_STOP));
        rec.state = SessionState::Idle { stop_reason: mesimon_core::board::StopReason::Background };
        assert_eq!(
            Agy.parse_hook(&busy, &mut rec).signal,
            Some(Signal::BackgroundChanged {
                liveness: mesimon_core::background::Liveness::Working,
            })
        );
        let quiet = title("completed");
        assert_eq!(
            Agy.parse_hook(&quiet, &mut rec).signal,
            Some(Signal::TurnEnded { outcome: TurnOutcome::Completed })
        );
        assert_eq!(Agy.parse_hook(&quiet, &mut rec).signal, None);

        // The title can expose a background task just after a successful
        // stop. Its parked stop replaces the settling leave with `Idle{Background}`.
        // A new lead invocation then supersedes that stop before the task drains.
        rec.state = SessionState::Running;
        let task = frame(TITLE, json!({"agent_state": "idle", "task_count": 1}));
        assert_eq!(Agy.parse_hook(&task, &mut rec).signal, Some(PARKED_STOP));
        let _ = Agy.parse_hook(&main, &mut rec);
        let working = frame(TITLE, json!({"agent_state": "working"}));
        assert_eq!(Agy.parse_hook(&working, &mut rec).signal, None);
        assert_eq!(rec.agy_stop, AgyStop::None);

        // An unwitnessed artifact review in `auto` mode stays unidentifiable (`None` candidate),
        // while a witnessed single `.md` write in `plan` or `auto` mode binds its exact filename,
        // and non-plan/auto modes (`accept-edits`, `default`) or a second file force `PaneOnly`.
        let auto_review = frame(
            TITLE,
            json!({
                "conversation_id": ID,
                "cycle_mode": "auto",
                "agent_state": "reviewing",
                "artifact_count": 1
            }),
        );
        let unwitnessed = Agy.parse_hook(&auto_review, &mut rec);
        assert_eq!(unwitnessed.signal, Some(Signal::Attention { reason: Reason::Plan }));
        assert_eq!(rec.agy_review_count, 1);
        assert_eq!(rec.agy_artifact, AgyArtifact::Unseen);
        assert!(unwitnessed.agy_candidate.is_none());
        assert!(rec.agy_plan_request.is_none());
        let _ = Agy.parse_hook(
            &frame(
                TITLE,
                json!({"conversation_id": ID, "agent_state": "idle", "artifact_count": 0}),
            ),
            &mut rec,
        );
        assert_eq!(rec.agy_review_count, 0);

        rec.agy_artifact = AgyArtifact::Named("proposal.md".into());
        let accept_edits_review = frame(
            TITLE,
            json!({
                "conversation_id": ID,
                "cycle_mode": "accept-edits",
                "agent_state": "reviewing",
                "artifact_count": 1
            }),
        );
        let demoted = Agy.parse_hook(&accept_edits_review, &mut rec);
        assert_eq!(rec.agy_artifact, AgyArtifact::PaneOnly);
        assert!(demoted.agy_candidate.is_none());
        let _ = Agy.parse_hook(
            &frame(
                TITLE,
                json!({"conversation_id": ID, "agent_state": "idle", "artifact_count": 0}),
            ),
            &mut rec,
        );
        assert_eq!(rec.agy_review_count, 0);

        // An in-pane conversation switch is confirmed by the title even
        // when the new conversation's first invocation beat that report.
        rec.state = SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn };
        let switched = frame(TITLE, json!({"agent_state": "working", "conversation_id": "fed456"}));
        assert_eq!(Agy.parse_hook(&switched, &mut rec).signal, Some(Signal::TurnStarted));
        assert_eq!(rec.agy_conversation_id.as_deref(), Some("fed456"));
        assert_eq!(rec.transcript_path, None);
    }

    #[test]
    fn title_reports_replace_the_running_task_and_subagent_count() {
        use mesimon_core::board::StopReason;

        let mut rec = record(SessionState::Running);
        let title = frame(
            TITLE,
            json!({"conversation_id": ID, "agent_state": "idle", "task_count": 2,
                   "subagents": [{"status": "running"}, {"status": "completed"}]}),
        );
        assert!(Agy.parse_hook(&title, &mut rec).metadata_changed);
        assert_eq!(rec.background_task_count(), 3);
        let stop = frame(STOP, json!({"conversationId": ID, "fullyIdle": false}));
        assert_eq!(Agy.parse_hook(&stop, &mut rec).signal, Some(PARKED_STOP));
        rec.state = SessionState::Idle { stop_reason: StopReason::Background };
        assert!(!Agy.parse_hook(&title, &mut rec).metadata_changed);

        let child = frame(STOP, json!({"conversationId": "abc123", "fullyIdle": true}));
        assert_eq!(Agy.parse_hook(&child, &mut rec).signal, None);
        assert_eq!(rec.background_task_count(), 3);
        let one =
            frame(TITLE, json!({"conversation_id": ID, "agent_state": "idle", "task_count": 1}));
        assert!(Agy.parse_hook(&one, &mut rec).metadata_changed);
        assert_eq!(rec.background_task_count(), 1);

        let quiet = frame(TITLE, json!({"conversation_id": ID, "agent_state": "idle"}));
        let seen = Agy.parse_hook(&quiet, &mut rec);
        assert!(seen.metadata_changed);
        assert_eq!(rec.background_task_count(), 0);
        assert_eq!(seen.signal, None, "an early quiet title still waits for the final Stop");
        let stop = frame(STOP, json!({"conversationId": ID, "fullyIdle": true}));
        assert_eq!(
            Agy.parse_hook(&stop, &mut rec).signal,
            Some(Signal::TurnEnded { outcome: TurnOutcome::Completed })
        );
    }

    #[test]
    fn losing_or_replacing_the_pane_clears_the_old_tasks_before_a_new_stop() {
        use mesimon_core::attention::{Machine, SETTLE_MS};
        use mesimon_core::board::{ExitReason, StopReason};

        let parked = SessionState::Idle { stop_reason: StopReason::Background };
        let ended = SessionState::Idle { stop_reason: StopReason::EndTurn };
        for boundary in [
            SessionState::Sleeping,
            SessionState::Exited { reason: ExitReason::Crashed },
            SessionState::Spawning,
        ] {
            let mut rec = record(parked.clone());
            rec.agy_conversation_id = Some(ID.into());
            rec.agy_stop = AgyStop::Reported;
            rec.agy_background_tasks = 2;
            rec.set_state(boundary.clone());
            assert_eq!(rec.background_task_count(), 0, "{boundary:?}");
            assert_eq!(rec.agy_stop, AgyStop::None, "{boundary:?}");

            rec.set_state(SessionState::Spawning);
            let stop = frame(STOP, json!({"conversationId": ID, "fullyIdle": true}));
            let signal = Agy.parse_hook(&stop, &mut rec).signal.unwrap();
            assert_eq!(signal, Signal::TurnEnded { outcome: TurnOutcome::Completed });
            let mut machine = Machine::new(rec.state.clone(), 0);
            machine.apply(&signal, 1);
            machine.tick(1 + SETTLE_MS);
            assert_eq!(machine.state(), &ended, "{boundary:?}");
            assert_eq!(rec.background_task_count(), 0);
        }
    }

    #[test]
    fn a_stop_says_how_the_turn_ended_and_a_busy_one_parks_at_background() {
        let mut rec = record(SessionState::Running);
        let stop = |reason: &str, idle: bool, error: &str| {
            frame(STOP, json!({"terminationReason": reason, "fullyIdle": idle, "error": error}))
        };
        let seen = Agy.parse_hook(&stop("USER_CANCELED", true, ""), &mut rec);
        assert_eq!(seen.signal, Some(Signal::TurnEnded { outcome: TurnOutcome::Interrupted }));
        for (error, reason) in [
            // agy's own log line, 1.6.3, 2026-12-22.
            (
                "generating and executing: transport error (NotFound, HTTP 404): Requested entity was not found.: NOT_FOUND (code 404): Requested entity was not found.",
                FailReason::InvalidRequest,
            ),
            ("transport error (NotFound, HTTP 404): model not found", FailReason::ModelNotFound),
            ("INVALID_ARGUMENT (code 400): bad tool schema", FailReason::InvalidRequest),
            (
                "generating and executing: transport error (Internal, HTTP 500)",
                FailReason::Server,
            ),
            ("UNAVAILABLE (code 503): overloaded", FailReason::Server),
            ("PERMISSION_DENIED (code 403)", FailReason::Unknown),
            ("internal error in quota service", FailReason::Unknown),
            ("failed writing state: Disk quota exceeded", FailReason::Unknown),
            ("unexpected HTTP 4290", FailReason::Unknown),
            ("retry job 429", FailReason::Unknown),
        ] {
            let failed = Agy.parse_hook(&stop("ERROR", true, error), &mut rec);
            assert_eq!(
                failed.signal,
                Some(Signal::TurnEnded { outcome: TurnOutcome::Failed(reason) }),
                "{error}"
            );
            assert_eq!(failed.detail.as_deref(), Some(error));
        }
        let named = Agy.parse_hook(&stop("MAX_INVOCATIONS", true, ""), &mut rec);
        assert_eq!(named.detail.as_deref(), Some("MAX_INVOCATIONS"));
        // Background tasks still run: the seat parks at `Idle{Background}` until their stop.
        assert_eq!(
            Agy.parse_hook(&stop("NO_TOOL_CALL", false, ""), &mut rec).signal,
            Some(PARKED_STOP)
        );
    }

    #[test]
    fn an_error_stop_names_the_usage_limit_and_keeps_its_detail() {
        let mut rec = record(SessionState::Running);
        let error = "generating and executing: transport error (ResourceExhausted, HTTP 429): \
                     Individual quota reached. Please upgrade your subscription to increase your \
                     limits. Resets in \u{7}7m33s.: RESOURCE_EXHAUSTED (code 429)";
        let stop = frame(STOP, json!({"terminationReason": "ERROR", "error": error}));
        let seen = Agy.parse_hook(&stop, &mut rec);
        let quota = Some(Signal::Attention { reason: Reason::QuotaResume });
        assert_eq!(seen.signal, quota);
        let detail = seen.detail.unwrap();
        assert!(detail.contains("Resets in 7m33s."), "{detail}");
        assert!(!detail.contains('\u{7}'), "{detail}");

        for error in [
            "ResourceExhausted",
            "RESOURCE_EXHAUSTED",
            "transport error (HTTP 429)",
            "transport error (code 429)",
            "Individual quota reached",
            "quota exhausted",
            "QUOTA_EXCEEDED",
            "Too Many Requests",
            "rate_limit_exceeded",
            "usage limit reached",
        ] {
            let stop = frame(
                STOP,
                json!({"terminationReason": "ERROR", "fullyIdle": false, "error": error}),
            );
            assert_eq!(Agy.parse_hook(&stop, &mut rec).signal, quota, "{error}");
        }
    }

    /// T-1237: the transcript is the hooks' path, recorded on 1.5.9; the
    /// title feed's names a folder the CLI never writes and is never kept.
    #[test]
    fn the_transcript_is_the_hooks_path_and_never_the_title_feeds() {
        let start: Value =
            serde_json::from_str(include_str!("agy/fixtures/sessionstart.json")).unwrap();
        let title: Value = serde_json::from_str(include_str!("agy/fixtures/title.json")).unwrap();
        let mut rec = record(SessionState::Spawning);
        let seen = Agy.parse_hook(&frame(TITLE, title.clone()), &mut rec);
        assert_eq!(rec.transcript_path, None, "the feed's path is wrong for the CLI");
        assert!(seen.metadata_changed, "its conversation id is learned");
        let seen = Agy.parse_hook(&frame(SESSION_START, start.clone()), &mut rec);
        let want = start["transcriptPath"].as_str().unwrap().to_string();
        let want = want.as_str();
        assert!(want.ends_with("/.system_generated/logs/transcript_full.jsonl"));
        assert_eq!(rec.transcript_path.as_deref(), Some(want));
        assert!(seen.metadata_changed);
        // The same path again changes nothing; a later title report leaves it.
        let again = Agy.parse_hook(&frame(SESSION_START, start), &mut rec);
        assert!(!again.metadata_changed);
        let _ = Agy.parse_hook(&frame(TITLE, title), &mut rec);
        assert_eq!(rec.transcript_path.as_deref(), Some(want));
        // A path that is not an absolute JSONL file is never kept.
        for bad in ["relative/t.jsonl", "/tmp/t.json", "/tmp/a\nb.jsonl"] {
            let mut fresh = record(SessionState::Spawning);
            let _ = Agy.parse_hook(&frame(STOP, json!({"transcriptPath": bad})), &mut fresh);
            assert_eq!(fresh.transcript_path, None, "{bad}");
        }
    }

    /// T-1237: the title feed, recorded on 1.5.9 and scrubbed, names the
    /// window and carries the plan's quota as shares used; a report before
    /// the model is known names no window and no quota.
    #[test]
    fn the_title_feed_names_the_window_and_the_plans_quota() {
        use mesimon_core::usage::{parse_agy, Severity, WindowKind};
        let title: Value = serde_json::from_str(include_str!("agy/fixtures/title.json")).unwrap();
        assert!(title.get("email").is_none(), "the fixture holds no sign-in");
        assert_eq!(context_window(&title), Some(1_048_576));
        let now = mesimon_core::usage::rfc3339_ms("2026-11-14T14:33:42Z").unwrap();
        let r = parse_agy(&title, now).unwrap();
        assert_eq!(r.plan.as_deref(), Some("Google AI Pro"));
        let got: Vec<(WindowKind, &str, String)> =
            r.windows.iter().map(|w| (w.kind, w.label.as_str(), w.percent_word())).collect();
        assert_eq!(
            got,
            vec![
                (WindowKind::Session, "5h", "1%".to_string()),
                (WindowKind::Weekly, "week", "0%".to_string()),
                (WindowKind::Model, "3p 5h", "0%".to_string()),
                (WindowKind::Model, "3p", "0%".to_string()),
            ]
        );
        assert!(r.windows[0].headline, "the fullest is the headline");
        assert_eq!(
            r.windows[0].resets_at_ms,
            mesimon_core::usage::rfc3339_ms("2026-11-14T18:42:35Z")
        );
        assert!(r.windows.iter().all(|w| w.severity == Severity::Normal));
        let mut full = title.clone();
        full["quota"]["gemini-5h"]["remaining_fraction"] = json!(0.03);
        let hot = parse_agy(&full, now).unwrap();
        assert_eq!(hot.windows[0].severity, Severity::Critical);

        let early: Value =
            serde_json::from_str(include_str!("agy/fixtures/title-signing-in.json")).unwrap();
        assert_eq!(context_window(&early), None);
        assert_eq!(parse_agy(&early, now), None);
    }

    /// After a daemon restart the title feed re-derives the seat, and a
    /// wake learns the conversation it resumed from the feed alone.
    #[test]
    fn the_title_feed_re_derives_a_seat_and_names_a_resumed_conversation() {
        let mut rec = record(SessionState::Unknown { reason: UnknownReason::DaemonRestarted });
        let working = frame(TITLE, json!({"agent_state": "working", "conversation_id": ID}));
        let seen = Agy.parse_hook(&working, &mut rec);
        assert_eq!(seen.signal, Some(Signal::TurnStarted));
        assert!(seen.metadata_changed);
        assert_eq!(rec.agy_conversation_id.as_deref(), Some(ID));
        // An id that could not ride argv is never kept.
        for bad in ["--dangerously-skip-permissions", "a b", &"f".repeat(65), "x; rm"] {
            let mut fresh = record(SessionState::Spawning);
            let _ = Agy.parse_hook(
                &frame(TITLE, json!({"agent_state": "idle", "conversation_id": bad})),
                &mut fresh,
            );
            assert_eq!(fresh.agy_conversation_id, None, "{bad}");
        }
        let reviewing = frame(TITLE, json!({"agent_state": "reviewing", "conversation_id": ID}));
        let mut woke = record(SessionState::Spawning);
        assert_eq!(Agy.parse_hook(&reviewing, &mut woke).signal, Some(Signal::Ready));
    }

    /// The launch writes one folder and one file under the state dir, names
    /// both on argv, and resumes by the conversation the record learned.
    #[test]
    fn a_launch_writes_its_folder_and_settings_and_a_wake_names_the_conversation() {
        let (_root, mut paths, tree) = bed();
        // The real layout, `<root>/<proj16>`, so the gate's state root (T-1644)
        // is the state dir's parent and not the state dir.
        paths.state_dir = paths.state_dir.join(&paths.proj16);
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        assert_ne!(paths.gate_root(), paths.state_dir);
        let tier = Tier {
            id: "A".into(),
            name: "flash".into(),
            provider: AgentProvider::Agy,
            model: "gemini-3.8-flash".into(),
            effort: Effort::High,
            description: String::new(),
        };
        let ctx = LaunchContext { plan: true, ..context(&paths, &tree, tier) };
        let started = launch_with(&ctx, None, &Value::Null).unwrap();
        let dir = session_dir(&paths, ctx.session);
        let settings = settings_file(&paths, ctx.session);
        assert!(dir.starts_with(&paths.state_dir) && settings.starts_with(&paths.state_dir));
        assert_eq!(pair(&started, "--add-dir"), [dir.display().to_string()]);
        assert_eq!(pair(&started, "--settings"), [settings.display().to_string()]);
        assert_eq!(pair(&started, "--mode"), ["plan"]);
        // T-1326: the level rides agy's variant id, never `--effort` beside it.
        assert_eq!(pair(&started, "--model"), ["gemini-3.8-flash-high"]);
        assert!(pair(&started, "--effort").is_empty(), "{started:?}");
        assert!(pair(&started, "--conversation").is_empty(), "{started:?}");
        assert!(!started.iter().any(|a| a.contains("dangerously")), "{started:?}");

        let hooks = read_json(&dir.join(".agents/hooks.json"));
        let ours = hooks["mesimon"].as_object().unwrap();
        assert_eq!(ours.len(), 5, "{hooks}");
        for (event, name) in HOOKS {
            let command = ours[event][0]["command"].as_str().unwrap();
            assert!(command.ends_with(&format!("--session {} --event {name}", ctx.session)));
            assert!(command.contains(" hook --sock '"), "{command}");
        }
        // `PreToolUse` carries the write gate (T-1238) and the silent observer
        // (T-1235) in agy's grouped `matcher` form.
        assert_eq!(ours["PostToolUse"][0]["matcher"], ARTIFACT_POST_MATCHER);
        let pre = ours["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 2, "{hooks}");
        assert_eq!(pre[0]["matcher"], GATE_MATCHER);
        let gate_cmd = pre[0]["hooks"][0]["command"].as_str().unwrap();
        assert!(gate_cmd.contains(" gate --provider agy "), "{gate_cmd}");
        assert!(gate_cmd.contains(&format!("--session {}", ctx.session)), "{gate_cmd}");
        assert!(
            gate_cmd.contains(&format!("--deny-board '{}'", paths.board_dir.display())),
            "{gate_cmd}"
        );
        assert!(
            gate_cmd.contains(&format!("--deny-state '{}'", paths.state_dir.display())),
            "{gate_cmd}"
        );
        assert!(
            gate_cmd.contains(&format!(
                "--deny-root '{}'",
                paths.state_dir.parent().unwrap().display()
            )),
            "{gate_cmd}"
        );
        assert!(
            gate_cmd.contains(&format!(
                "--allow '{}'",
                paths.state_dir.join(crate::paths::WORKTREES_DIR).display()
            )),
            "{gate_cmd}"
        );
        assert_eq!(pre[1]["matcher"], "*");
        let pre_cmd = pre[1]["hooks"][0]["command"].as_str().unwrap();
        assert!(pre_cmd.ends_with(&format!("--session {} --event {PRE_TOOL_USE}", ctx.session)));
        assert!(pre_cmd.contains(" hook --sock '"), "{pre_cmd}");
        // A column without the board's tools: no server, no rule, no brief.
        assert_eq!(ours["SessionStart"].as_array().unwrap().len(), 1, "{hooks}");
        assert!(!dir.join(".agents/mcp_config.json").exists());
        let file = read_json(&settings);
        assert!(file["title"]["command"].as_str().unwrap().ends_with(TITLE));
        assert_eq!(file["permissions"], json!({"allow": [session_git(&paths, ctx.session)]}));
        // Nobody trusted the checkout: only mesimon's own folder is named.
        assert_eq!(file["trustedWorkspaces"], json!([dir.display().to_string()]));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&settings).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // No model: the level goes alone, for agy's own model.
        let own = Tier { effort: Effort::Low, ..Tier::builtin(AgentProvider::Agy) };
        let started = launch_with(&context(&paths, &tree, own), None, &Value::Null).unwrap();
        assert!(pair(&started, "--model").is_empty(), "{started:?}");
        assert_eq!(pair(&started, "--effort"), ["low"]);

        // Another provider's tier passes nothing, and a wake names the
        // conversation the record learned.
        let mut rec = record(SessionState::Sleeping);
        assert!(Agy.history_missing(&rec), "no id is no conversation");
        rec.agy_conversation_id = Some(ID.into());
        let plain = context(&paths, &tree, Tier::builtin(AgentProvider::ClaudeCode));
        let woke = launch_with(&plain, rec.agy_conversation_id.as_deref(), &Value::Null).unwrap();
        assert_eq!(pair(&woke, "--conversation"), [ID]);
        for flag in ["--model", "--effort", "--mode"] {
            assert!(pair(&woke, flag).is_empty(), "{flag}: {woke:?}");
        }
        assert_eq!(Agy.conversation_key(&rec).as_deref(), Some(ID));
    }

    /// The board's tools and the brief (T-1232): the shim's server beside
    /// the hooks, one allow rule for it, and the brief as a second
    /// `SessionStart` handler; a wake into a column without tools takes all
    /// three away again.
    #[test]
    fn a_launch_with_the_board_s_tools_writes_the_server_the_rule_and_the_brief() {
        let (_root, paths, _tree) = bed();
        let repo = paths.repo_root.clone();
        let tier = Tier::builtin(AgentProvider::Agy);
        let ctx = LaunchContext {
            tools: AgentTools::Full.into(),
            brief: true,
            ..context(&paths, &repo, tier.clone())
        };
        launch_with(&ctx, None, &Value::Null).unwrap();
        let dir = session_dir(&paths, ctx.session);
        let config = read_json(&dir.join(".agents/mcp_config.json"));
        let server = &config["mcpServers"][mesimon_core::mcp::SERVER_NAME];
        let args: Vec<String> = server["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        assert_eq!(args[0], "mcp");
        assert_eq!(pair(&args, "--sock"), [paths.orch_sock().display().to_string()]);
        assert_eq!(pair(&args, "--session"), [ctx.session.to_string()]);
        assert_eq!(pair(&args, "--tools"), [AgentTools::Full.word()]);
        assert_eq!(
            server["tools"],
            json!({"get_ticket": {"eager": true}, "raise_hand": {"eager": true}})
        );
        use std::os::unix::fs::PermissionsExt;
        let mode =
            std::fs::metadata(dir.join(".agents/mcp_config.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let settings = read_json(&settings_file(&paths, ctx.session));
        assert_eq!(
            settings["permissions"]["allow"],
            json!(["mcp(mesimon/*)", session_git(&paths, ctx.session)])
        );

        let hooks = read_json(&dir.join(".agents/hooks.json"));
        let start = hooks["mesimon"]["SessionStart"].as_array().unwrap();
        assert_eq!(start.len(), 2, "{hooks}");
        // The observer first, the brief second; nothing else gains a handler.
        assert!(start[0]["command"].as_str().unwrap().ends_with(SESSION_START));
        assert!(start[1]["command"].as_str().unwrap().ends_with(" agent-brief --provider agy"));
        for event in ["PreInvocation", "Stop"] {
            assert_eq!(hooks["mesimon"][event].as_array().unwrap().len(), 1, "{event}");
        }

        // A helper's server lists its own set, and its brief is its own.
        let helper = LaunchContext { tools: ToolSet::Helper, ..ctx };
        launch_with(&helper, None, &Value::Null).unwrap();
        let config = read_json(&dir.join(".agents/mcp_config.json"));
        let args = &config["mcpServers"][mesimon_core::mcp::SERVER_NAME]["args"];
        let args: Vec<String> = serde_json::from_value(args.clone()).unwrap();
        assert_eq!(pair(&args, "--tools"), ["helper"]);
        let hooks = read_json(&dir.join(".agents/hooks.json"));
        let brief = hooks["mesimon"]["SessionStart"][1]["command"].as_str().unwrap();
        assert!(brief.ends_with(" agent-brief --provider agy --helper"), "{brief}");
        let ctx = LaunchContext { tools: AgentTools::Full.into(), ..helper };

        // The brief switched off keeps the tools and drops the handler.
        let quiet = LaunchContext { brief: false, ..ctx };
        launch_with(&quiet, None, &Value::Null).unwrap();
        let hooks = read_json(&dir.join(".agents/hooks.json"));
        assert_eq!(hooks["mesimon"]["SessionStart"].as_array().unwrap().len(), 1);
        let config = read_json(&dir.join(".agents/mcp_config.json"));
        assert_eq!(
            config["mcpServers"][mesimon_core::mcp::SERVER_NAME]["tools"],
            json!({"raise_hand": {"eager": true}})
        );

        // T-1511: a crowned agy seat marks the core crown MCP tools eager even
        // when the worker brief is off, narrowed to what the column admits.
        let listed: std::collections::HashSet<String> = mesimon_core::mcp::tools()
            .into_iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for name in CROWN_EAGER_TOOLS {
            assert!(listed.contains(name), "{name} missing from mcp::tools()");
        }
        let crowned_full = LaunchContext {
            tools: AgentTools::Full.into(),
            crowned: true,
            brief: false,
            ..context(&paths, &repo, tier.clone())
        };
        launch_with(&crowned_full, Some(ID), &Value::Null).unwrap();
        let config = read_json(&dir.join(".agents/mcp_config.json"));
        let eager =
            config["mcpServers"][mesimon_core::mcp::SERVER_NAME]["tools"].as_object().unwrap();
        assert_eq!(eager.len(), CROWN_EAGER_TOOLS.len(), "{eager:?}");
        for name in CROWN_EAGER_TOOLS {
            assert_eq!(eager[name], json!({"eager": true}), "{name}");
        }
        let crowned_read = LaunchContext {
            tools: AgentTools::Read.into(),
            crowned: true,
            brief: true,
            ..context(&paths, &repo, tier.clone())
        };
        launch_with(&crowned_read, None, &Value::Null).unwrap();
        let config = read_json(&dir.join(".agents/mcp_config.json"));
        let read_eager =
            config["mcpServers"][mesimon_core::mcp::SERVER_NAME]["tools"].as_object().unwrap();
        assert_eq!(
            read_eager.keys().map(String::as_str).collect::<Vec<_>>(),
            ["get_ticket", "list_board", "read_note", "sample_agent"],
            "narrowed to Read rung: {read_eager:?}"
        );

        // A wake into a column without the tools: no server, no rule, no brief.
        let off = LaunchContext {
            tools: AgentTools::Off.into(),
            brief: true,
            ..context(&paths, &repo, tier)
        };
        launch_with(&off, Some(ID), &Value::Null).unwrap();
        assert!(!dir.join(".agents/mcp_config.json").exists());
        assert_eq!(
            read_json(&settings_file(&paths, ctx.session))["permissions"],
            json!({"allow": [session_git(&paths, ctx.session)]})
        );
        let hooks = read_json(&dir.join(".agents/hooks.json"));
        assert_eq!(hooks["mesimon"]["SessionStart"].as_array().unwrap().len(), 1);
    }

    /// T-1234: the column's agy mode rides `--mode` for agy's three words;
    /// Default, which `--mode` refuses, rides the session's settings as
    /// agy saves it; inherit passes nothing; a launch in plan mode outranks
    /// the column. Claude's mode is never read.
    #[test]
    fn the_columns_agy_mode_rides_the_flag_or_the_settings() {
        use mesimon_core::board::{AgyMode, ClaudeMode};
        let (_root, paths, tree) = bed();
        let launched = |agy_mode: AgyMode, plan: bool| {
            let column =
                ColumnSettings { agy_mode, claude_mode: ClaudeMode::Plan, ..Default::default() };
            let ctx = LaunchContext {
                column,
                plan,
                ..context(&paths, &tree, Tier::builtin(AgentProvider::Agy))
            };
            let argv = launch_with(&ctx, None, &Value::Null).unwrap();
            let file = read_json(&settings_file(&paths, ctx.session));
            let mode: Vec<String> = pair(&argv, "--mode").into_iter().map(str::to_string).collect();
            (mode, file.get("agentMode").cloned())
        };
        assert_eq!(launched(AgyMode::Inherit, false), (vec![], None), "Claude's plan is not agy's");
        assert_eq!(launched(AgyMode::Default, false), (vec![], Some(json!(""))));
        assert_eq!(launched(AgyMode::AcceptEdits, false), (vec!["accept-edits".into()], None));
        assert_eq!(launched(AgyMode::Auto, false), (vec!["auto".into()], None));
        assert_eq!(launched(AgyMode::Plan, false), (vec!["plan".into()], None));
        assert_eq!(launched(AgyMode::Default, true), (vec!["plan".into()], None));
        assert_eq!(launched(AgyMode::Auto, true), (vec!["plan".into()], None));
    }

    /// What the brief's hook prints is agy's `SessionStart` answer, the
    /// brief verbatim as one system message, and never an empty object.
    #[test]
    fn the_brief_answer_is_one_system_message_with_the_brief() {
        let answer = brief_answer(false);
        assert_eq!(answer["injectSteps"].as_array().unwrap().len(), 1);
        assert_eq!(
            answer["injectSteps"][0]["systemMessage"]["systemMessage"],
            mesimon_core::brief::TEXT
        );
        assert_eq!(answer.as_object().unwrap().len(), 1, "{answer}");
        assert_eq!(
            brief_answer(true)["injectSteps"][0]["systemMessage"]["systemMessage"],
            mesimon_core::brief::FOR_HELPER
        );
    }

    /// T-1234: the models file keeps the lines agy listed, in its words, and
    /// is due when missing or past its TTL.
    #[test]
    fn the_models_file_is_agys_list_and_comes_due() {
        let printed =
            "Fetching available models...\ngemini-3.8-flash-low\tGemini 3.8 Flash (Low)\n";
        assert_eq!(
            models_text(printed).as_deref(),
            Some("gemini-3.8-flash-low\tGemini 3.8 Flash (Low)\n")
        );
        assert_eq!(models_text("Fetching available models...\n"), None);
        let file = std::env::temp_dir().join(format!("msmn-agy-models-{}", uuid::Uuid::new_v4()));
        let now = mesimon_core::clock::epoch_ms(std::time::SystemTime::now()).unwrap();
        assert!(models_due(&file, now), "missing");
        std::fs::write(&file, "x\ty\n").unwrap();
        assert!(!models_due(&file, now));
        assert!(models_due(&file, now + MODELS_TTL_MS + 60_000), "the write is after `now`");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_worktree_trust_stop_names_only_the_missing_checkout_approval() {
        let home = tempfile::tempdir().unwrap();
        let checkout = Path::new("/project/main");
        let tree = Path::new("/state/worktrees/T-1");
        let stop = |folder| trust_detail(checkout, Some(tree), folder, home.path());
        let generic = "agy asks to trust this folder";
        let put_trust = |path: &Path| {
            std::fs::write(
                home.path().join("settings.json"),
                json!({"trustedWorkspaces": [path]}).to_string(),
            )
            .unwrap();
        };
        put_trust(checkout);
        assert_eq!(stop(tree), generic);
        put_trust(checkout.parent().unwrap());
        assert_eq!(stop(tree), "agy asks to trust this folder ∙ Trusting /project/main once in agy covers this board's worktrees");
        assert_eq!(stop(Path::new("/other")), generic);
        assert_eq!(trust_detail(checkout, None, tree, home.path()), generic);
    }

    /// Decision 3: a ticket's worktree is passed as trusted only where the
    /// person already trusts its main checkout, by exact path, and the
    /// person's own list is carried whole.
    #[test]
    fn a_worktree_is_trusted_only_where_the_person_trusts_its_checkout() {
        let (root, paths, tree) = bed();
        let builtin = || Tier::builtin(AgentProvider::Agy);
        let dir = PathBuf::from("/state/agy/s");
        let bin = Path::new("/bin/mesimon");
        let list = |ctx: &LaunchContext<'_>, trusted: &[String]| -> Vec<String> {
            render_settings(ctx, &dir, bin, &json!({"trustedWorkspaces": trusted}))
                ["trustedWorkspaces"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        };
        let checkout = paths.repo_root.display().to_string();
        let parent = root.path().display().to_string();
        let tree_word = tree.display().to_string();
        let managed =
            LaunchContext { managed_git_worktree: true, ..context(&paths, &tree, builtin()) };
        // The checkout is trusted: the worktree rides beside the person's list.
        let trusted = list(&managed, std::slice::from_ref(&checkout));
        assert_eq!(trusted, [checkout.clone(), "/state/agy/s".into(), tree_word.clone()]);
        // Only a parent is trusted: agy asks by exact path, and so does this.
        assert!(!list(&managed, std::slice::from_ref(&parent)).contains(&tree_word));
        assert!(!list(&managed, &[]).contains(&tree_word));
        // A folder that is no worktree of mesimon's is never added.
        let shared = context(&paths, &tree, builtin());
        assert!(!list(&shared, std::slice::from_ref(&checkout)).contains(&tree_word));
    }

    #[test]
    fn a_managed_worktree_gets_only_its_checkouts_git_metadata_on_start_and_wake() {
        use crate::testrepo::{init, run};

        let (root, paths, tree) = bed();
        init(&paths.repo_root, "file", "fixture\n");
        run(&paths.repo_root, &["worktree", "add", "-qb", "seat", tree.to_str().unwrap()]);
        let builtin = Tier::builtin(AgentProvider::Agy);
        let mut ctx = context(&paths, &tree, builtin);
        let rule = format!("read_file({}/.git)", paths.repo_root.display());
        // T-1842: the worktree's own gitfile, by its exact path.
        let own = format!("read_file({}/.git)", tree.display());
        let settings = settings_file(&paths, ctx.session);
        let session = session_git(&paths, ctx.session);

        launch_with(&ctx, None, &Value::Null).unwrap();
        assert_eq!(read_json(&settings)["permissions"], json!({"allow": [session]}));
        ctx.managed_git_worktree = true;
        let person = json!({"permissions": {
            "allow": ["mcp(other/*)"],
            "ask": ["write_file(/fixture)"],
            "deny": ["read_file(/protected)"],
        }});
        let argv = launch_with(&ctx, None, &person).unwrap();
        let dir = session_dir(&paths, ctx.session);
        assert_eq!(pair(&argv, "--add-dir"), [dir.to_str().unwrap()]);
        assert_eq!(
            read_json(&settings)["permissions"],
            json!({"allow": ["mcp(other/*)", rule, own, session]})
        );

        ctx.tools = AgentTools::Full.into();
        launch_with(&ctx, Some(ID), &person).unwrap();
        assert_eq!(
            read_json(&settings)["permissions"],
            json!({"allow": ["mcp(other/*)", allow_rule(), rule, own, session]})
        );

        let unrelated = root.path().join("unrelated");
        let elsewhere = root.path().join("elsewhere");
        init(&unrelated, "file", "unrelated\n");
        run(&unrelated, &["worktree", "add", "-qb", "elsewhere", elsewhere.to_str().unwrap()]);
        let gitfile = tree.join(".git");
        std::fs::remove_file(&gitfile).unwrap();
        std::os::unix::fs::symlink(elsewhere.join(".git"), &gitfile).unwrap();
        launch_with(&ctx, Some(ID), &Value::Null).unwrap();
        assert_eq!(read_json(&settings)["permissions"]["allow"], json!([allow_rule(), session]));

        std::fs::remove_file(&gitfile).unwrap();
        std::fs::copy(elsewhere.join(".git"), gitfile).unwrap();
        launch_with(&ctx, Some(ID), &Value::Null).unwrap();
        assert_eq!(read_json(&settings)["permissions"]["allow"], json!([allow_rule(), session]));
    }

    /// T-1848: every seat may read its session folder's `.git` by that exact
    /// path, the folder agy's shell starts in, while nothing is there. The
    /// person's saved allow list rides beside it, tools or none (T-2081).
    #[test]
    fn every_seat_may_read_only_its_session_folders_git_and_keeps_its_allow_list() {
        let (root, paths, tree) = bed();
        let builtin = Tier::builtin(AgentProvider::Agy);
        let ctx = context(&paths, &tree, builtin);
        let settings = settings_file(&paths, ctx.session);
        let dir = session_dir(&paths, ctx.session);
        let session = format!("read_file({})", dir.join(".git").display());
        assert_eq!(session, session_git(&paths, ctx.session));
        let person = json!({"permissions": {
            "allow": ["mcp(other/*)", "command(ls)"],
            "deny": ["read_file(/protected)"],
        }});

        launch_with(&ctx, None, &person).unwrap();
        assert_eq!(
            read_json(&settings)["permissions"],
            json!({"allow": ["mcp(other/*)", "command(ls)", session]})
        );
        // The person's own rule for the same path is not doubled.
        let theirs = json!({"permissions": {"allow": [session]}});
        launch_with(&ctx, None, &theirs).unwrap();
        assert_eq!(read_json(&settings)["permissions"], json!({"allow": [session]}));

        let tools = LaunchContext {
            tools: AgentTools::Full.into(),
            ..context(&paths, &tree, Tier::builtin(AgentProvider::Agy))
        };
        let with_tools = json!({"allow": ["mcp(other/*)", "command(ls)", allow_rule(), session]});
        launch_with(&tools, Some(ID), &person).unwrap();
        assert_eq!(read_json(&settings)["permissions"], with_tools);

        // Anything at that path, put there by the seat, gets no rule at
        // the next start or wake: a file, a folder, a link out, a dangling link.
        let git = dir.join(".git");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("marker.txt"), "outside\n").unwrap();
        type Put = fn(&Path, &Path);
        let shapes: [(&str, Put); 5] = [
            ("file", |git, _| std::fs::write(git, "gitdir: /elsewhere\n").unwrap()),
            ("folder", |git, _| std::fs::create_dir(git).unwrap()),
            ("link to a file", |git, out| {
                std::os::unix::fs::symlink(out.join("marker.txt"), git).unwrap()
            }),
            ("link to a folder", |git, out| std::os::unix::fs::symlink(out, git).unwrap()),
            ("dangling link", |git, out| {
                std::os::unix::fs::symlink(out.join("gone"), git).unwrap()
            }),
        ];
        for (shape, put) in shapes {
            put(&git, &outside);
            for (when, conversation) in [("start", None), ("wake", Some(ID))] {
                launch_with(&tools, conversation, &person).unwrap();
                assert_eq!(
                    read_json(&settings)["permissions"],
                    json!({"allow": ["mcp(other/*)", "command(ls)", allow_rule()]}),
                    "{shape} on {when}"
                );
                // No rule and no tools: no list, so the person's is inherited.
                launch_with(&ctx, conversation, &person).unwrap();
                let file = read_json(&settings);
                assert!(file.get("permissions").is_none(), "{shape} on {when}, no tools: {file}");
            }
            if git.is_dir() && !git.is_symlink() {
                std::fs::remove_dir(&git).unwrap();
            } else {
                std::fs::remove_file(&git).unwrap();
            }
        }
        // Once the path is empty again, the rule comes back.
        launch_with(&tools, Some(ID), &person).unwrap();
        assert_eq!(read_json(&settings)["permissions"], with_tools);

        // Nothing but the session folder's own `.git` is named: not the
        // folder, not the seat's folder.
        let file = std::fs::read_to_string(&settings).unwrap();
        assert!(!file.contains(&format!("read_file({})\"", dir.display())), "{file}");
        assert!(!file.contains(&format!("read_file({}", tree.display())), "{file}");
    }

    /// T-2081: a session's allow list replaces the saved one, so every seat
    /// carries the person's rules first and in order: a shared checkout or a
    /// worktree, the board's tools on or off, a start or a wake. A rule they
    /// already saved is not doubled, and `ask` and `deny` are never written,
    /// which leaves agy its own.
    #[test]
    fn every_seat_carries_the_persons_saved_allow_rules() {
        use crate::testrepo::{init, run};

        let (_root, paths, tree) = bed();
        init(&paths.repo_root, "file", "fixture\n");
        run(&paths.repo_root, &["worktree", "add", "-qb", "seat", tree.to_str().unwrap()]);
        let checkout = paths.repo_root.clone();
        let git = format!("read_file({}/.git)", checkout.display());
        let own = format!("read_file({}/.git)", tree.display());
        for (managed, cwd) in [(false, &checkout), (true, &tree)] {
            for tools in [AgentTools::Off, AgentTools::Full] {
                let ctx = LaunchContext {
                    managed_git_worktree: managed,
                    tools: tools.into(),
                    ..context(&paths, cwd, Tier::builtin(AgentProvider::Agy))
                };
                let mut added = Vec::new();
                if tools != AgentTools::Off {
                    added.push(allow_rule());
                }
                if managed {
                    added.extend([git.clone(), own.clone()]);
                }
                added.push(session_git(&paths, ctx.session));
                let saved = ["command(cargo test)", "mcp(other/*)", "read_file(/notes)"];
                let carried: Vec<String> =
                    saved.iter().map(|s| s.to_string()).chain(added.iter().cloned()).collect();
                // The last of ours, saved by the person already, keeps their place.
                let last = added.pop().unwrap();
                let held: Vec<String> =
                    [last.clone(), saved[0].into()].into_iter().chain(added).collect();
                for conversation in [None, Some(ID)] {
                    for (allow, want) in
                        [(json!(saved), &carried), (json!([last, saved[0]]), &held)]
                    {
                        let person = json!({"permissions": {
                            "allow": allow,
                            "ask": ["command(git push)"],
                            "deny": ["read_file(/protected)"],
                        }});
                        launch_with(&ctx, conversation, &person).unwrap();
                        assert_eq!(
                            read_json(&settings_file(&paths, ctx.session))["permissions"],
                            json!({"allow": want}),
                            "worktree {managed}, tools {tools:?}, wake {}",
                            conversation.is_some()
                        );
                    }
                }
            }
        }
    }

    /// T-1235: `ask_question` enters `Reason::Question` on `PreToolUse`, holds
    /// through the `tool_use` title report ~280 ms later (even with background
    /// tasks running), resumes on `working`, and interrupts on an `idle` with
    /// no `Stop`; a child subagent's `PreToolUse` is ignored.
    #[test]
    fn ask_question_holds_through_tool_use_and_resumes_on_working() {
        let mut rec = record(SessionState::Running);
        rec.agy_conversation_id = Some(ID.into());
        let ask = |conv: &str, name: &str| {
            frame(
                PRE_TOOL_USE,
                json!({
                    "conversationId": conv,
                    "hookEventName": "PreToolUse",
                    "toolCall": {
                        "id": "call_1",
                        "name": name,
                        "args": {"questions": [{"question": "Which?", "options": ["A", "B"]}]},
                    },
                }),
            )
        };
        assert_eq!(Agy.parse_hook(&ask("abc123", "ask_question"), &mut rec).signal, None);
        assert_eq!(Agy.parse_hook(&ask(ID, "run_command"), &mut rec).signal, None);
        assert_eq!(
            Agy.parse_hook(&ask(ID, "ask_question"), &mut rec).signal,
            Some(Signal::Attention { reason: Reason::Question })
        );
        rec.state = SessionState::RequiresAction { reason: Reason::Question };
        // `tool_use` arrives right after `PreToolUse` while the dialog stands.
        let tool_use = frame(TITLE, json!({"conversation_id": ID, "agent_state": "tool_use"}));
        assert_eq!(Agy.parse_hook(&tool_use, &mut rec).signal, None);
        let bg_tool_use = frame(
            TITLE,
            json!({"conversation_id": ID, "agent_state": "tool_use", "task_count": 1}),
        );
        assert_eq!(Agy.parse_hook(&bg_tool_use, &mut rec).signal, None);
        // Answering returns the feed to `working` (with or without tasks).
        let bg_working =
            frame(TITLE, json!({"conversation_id": ID, "agent_state": "working", "task_count": 1}));
        assert_eq!(Agy.parse_hook(&bg_working, &mut rec).signal, Some(Signal::TurnStarted));
        let working = frame(TITLE, json!({"conversation_id": ID, "agent_state": "working"}));
        assert_eq!(Agy.parse_hook(&working, &mut rec).signal, Some(Signal::TurnStarted));
        // An interrupt to `idle` with no `Stop` ends the turn as interrupted.
        let idle = frame(TITLE, json!({"conversation_id": ID, "agent_state": "idle"}));
        assert_eq!(
            Agy.parse_hook(&idle, &mut rec).signal,
            Some(Signal::TurnEnded { outcome: TurnOutcome::Interrupted })
        );
    }

    /// T-1593: a park keeps the seat's one witnessed review, and the wake's
    /// report of it binds it again, under a fresh request, only while the
    /// file, its sidecars and the transcript prove it the same open review.
    #[test]
    fn a_parked_review_is_bound_again_at_its_wake_only_while_it_stands() {
        let root = tempfile::tempdir().unwrap();
        with_test_home(root.path(), || {
            let brain = root.path().join("brain");
            let dir = brain.join(ID);
            let logs = dir.join(".system_generated/logs");
            std::fs::create_dir_all(&logs).unwrap();
            let dir = dir.canonicalize().unwrap();
            let transcript = logs.canonicalize().unwrap().join("transcript_full.jsonl");
            let proposal = dir.join("proposal.md");
            let write = json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "tool_calls": [{"name": "write_file", "args": {
                    "Path": proposal,
                    "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}
                }}]
            });
            let base = format!(
                "{}\n{write}\n",
                json!({
                    "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
                    "content": "<USER_REQUEST>\nDraft proposal\n</USER_REQUEST>"
                })
            );
            std::fs::write(
                dir.join("proposal.md.metadata.json"),
                r#"{"userFacing":true,"requestFeedback":true}"#,
            )
            .unwrap();
            let post = frame(
                POST_TOOL_USE,
                json!({
                    "conversationId": ID,
                    "artifactDirectoryPath": dir,
                    "toolCall": {"id": "w1", "name": "write_file", "args": {
                        "Path": proposal,
                        "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}
                    }}
                }),
            );
            let title = |state: &str, count: u64| {
                frame(
                    TITLE,
                    json!({
                        "conversation_id": ID, "cycle_mode": "auto",
                        "agent_state": state, "artifact_count": count,
                    }),
                )
            };
            let mut rec = record(SessionState::Running);
            rec.agy_conversation_id = Some(ID.into());
            rec.transcript_path = Some(transcript.to_string_lossy().into_owned());
            // A fresh witnessed stop on `proposal.md`, then the park and the
            // wake's spawn: the request is the park's to keep.
            let park = |rec: &mut SessionRecord| -> String {
                std::fs::write(&transcript, &base).unwrap();
                std::fs::write(&proposal, "# The proposal\n").unwrap();
                rec.set_state(SessionState::Running);
                let turn = json!({"conversationId": ID, "invocationNum": 0});
                let _ = Agy.parse_hook(&frame(PRE_INVOCATION, turn), rec);
                let _ = Agy.parse_hook(&post, rec);
                let (request, _) = Agy
                    .parse_hook(&title("reviewing", 1), rec)
                    .agy_candidate
                    .expect("a witnessed single review");
                rec.set_state(SessionState::RequiresAction { reason: Reason::Plan });
                rec.agy_plan_request = Some(request.clone());
                rec.set_state(SessionState::Sleeping);
                assert_eq!(rec.agy_parked_review.as_deref(), Some(request.as_str()));
                assert_eq!((rec.agy_plan_request.as_deref(), rec.agy_review_count), (None, 0));
                rec.set_state(SessionState::Spawning);
                assert_eq!(rec.agy_parked_review.as_deref(), Some(request.as_str()));
                request
            };

            // The wake: an `idle` report keeps the claim, `reviewing` binds it
            // under a fresh request for the same file.
            let parked = park(&mut rec);
            let idle = Agy.parse_hook(&title("idle", 1), &mut rec);
            assert!(idle.agy_candidate.is_none());
            assert_eq!(rec.agy_parked_review.as_deref(), Some(parked.as_str()));
            let woke = Agy.parse_hook(&title("reviewing", 1), &mut rec);
            assert!(woke.agy_candidate_recovered);
            assert_eq!(woke.plan.as_deref(), Some("# The proposal\n"));
            let (request, markdown) = woke.agy_candidate.expect("bound again");
            assert_ne!(request, parked, "a fresh nonce, never the closed dialog's request");
            assert_eq!(artifacts::parts(&request).map(|p| p.2), Some("proposal.md"));
            assert_eq!(markdown, "# The proposal\n");
            assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));
            assert!(rec.agy_parked_review.is_none());

            // Every other wake is the pane's, and the claim is let go.
            let refused = |rec: &mut SessionRecord, report: HookFrame, why: &str| {
                let obs = Agy.parse_hook(&report, rec);
                assert!(obs.agy_candidate.is_none() && !obs.agy_candidate_recovered, "{why}");
                assert!(rec.agy_parked_review.is_none(), "{why}");
            };
            park(&mut rec);
            std::fs::write(&proposal, "# Rewritten while it slept\n").unwrap();
            refused(&mut rec, title("reviewing", 1), "the file moved");
            park(&mut rec);
            let prompt = json!({
                "step_index": 2, "source": "USER_EXPLICIT", "type": "USER_INPUT",
                "content": "<USER_REQUEST>\nsomething else\n</USER_REQUEST>"
            });
            std::fs::write(&transcript, format!("{base}{prompt}\n")).unwrap();
            refused(&mut rec, title("reviewing", 1), "a prompt after the anchor");
            park(&mut rec);
            std::fs::write(
                dir.join("walkthrough.md.metadata.json"),
                r#"{"userFacing":true,"requestFeedback":true}"#,
            )
            .unwrap();
            refused(&mut rec, title("reviewing", 1), "another review beside it");
            std::fs::remove_file(dir.join("walkthrough.md.metadata.json")).unwrap();
            park(&mut rec);
            refused(&mut rec, title("reviewing", 2), "two reviews");
            assert_eq!(rec.agy_artifact, AgyArtifact::PaneOnly);
            park(&mut rec);
            rec.agy_parked_review =
                rec.agy_parked_review.as_ref().map(|r| r.replacen(ID, "other-conversation", 1));
            refused(&mut rec, title("reviewing", 1), "another conversation's request");
            // A fresh plan write after the wake is a review of its own.
            park(&mut rec);
            let _ = Agy.parse_hook(&post, &mut rec);
            assert!(rec.agy_parked_review.is_none(), "a fresh witness");
            // A wake whose words reach agy ends the review they answer.
            park(&mut rec);
            let words = frame(PRE_INVOCATION, json!({"conversationId": ID, "invocationNum": 2}));
            let _ = Agy.parse_observed_hook(&words, &mut rec, true);
            assert!(rec.agy_parked_review.is_none(), "an automatic invocation");
            // An exit is no park.
            park(&mut rec);
            rec.set_state(SessionState::Exited { reason: mesimon_core::board::ExitReason::Killed });
            assert!(rec.agy_parked_review.is_none(), "an exit");
            // A pane-only review parks nothing.
            park(&mut rec);
            rec.set_state(SessionState::RequiresAction { reason: Reason::Plan });
            rec.agy_review_count = 1;
            rec.agy_plan_request = None;
            rec.agy_parked_review = None;
            rec.set_state(SessionState::Sleeping);
            assert!(rec.agy_parked_review.is_none(), "an unbound review");
        });
    }

    #[test]
    fn oversized_and_invalid_utf8_revisions_update_preview_and_transcript_recovery_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        with_test_home(root.path(), || {
            let dir = root.path().join("brain").join(ID);
            let logs = dir.join(".system_generated/logs");
            std::fs::create_dir_all(&logs).unwrap();
            let dir = dir.canonicalize().unwrap();
            let transcript = logs.canonicalize().unwrap().join("transcript_full.jsonl");
            let step0 = json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "content": "<USER_REQUEST>\nDraft proposal\n</USER_REQUEST>"
            });
            let step1 = json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "tool_calls": [{
                    "name": "write_file",
                    "args": {
                        "Path": dir.join("proposal.md"),
                        "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}
                    }
                }]
            });
            std::fs::write(&transcript, format!("{step0}\n{step1}\n")).unwrap();

            let mut rec = record(SessionState::Running);
            rec.agy_conversation_id = Some(ID.into());
            rec.transcript_path = Some(transcript.to_string_lossy().into_owned());
            let proposal = dir.join("proposal.md");
            std::fs::write(
                dir.join("proposal.md.metadata.json"),
                r#"{"userFacing":true,"requestFeedback":true}"#,
            )
            .unwrap();
            let post = frame(
                POST_TOOL_USE,
                json!({
                    "conversationId": ID,
                    "artifactDirectoryPath": dir,
                    "toolCall": {
                        "id": "w1",
                        "name": "write_file",
                        "args": {
                            "Path": proposal,
                            "ArtifactMetadata": {"UserFacing": true, "RequestFeedback": true}
                        }
                    }
                }),
            );
            let review = frame(
                TITLE,
                json!({
                    "conversation_id": ID,
                    "cycle_mode": "auto",
                    "agent_state": "reviewing",
                    "artifact_count": 1,
                }),
            );

            // 1. Valid v1 binds and recovers cleanly when transcript seal matches.
            std::fs::write(&proposal, "# Small v1 proposal\n").unwrap();
            let _ = Agy.parse_hook(&post, &mut rec);
            let obs1 = Agy.parse_hook(&review, &mut rec);
            let (req1, _) = obs1.agy_candidate.expect("v1 eligible");
            assert_eq!(obs1.plan.as_deref(), Some("# Small v1 proposal\n"));
            rec.state = SessionState::RequiresAction { reason: Reason::Plan };
            rec.agy_plan_request = Some(req1.clone());
            assert!(artifacts::recover(&rec, &root.path().join("brain")).is_some());

            // Same-length in-place transcript rewrite fails closed by seal mismatch.
            let orig_transcript = std::fs::read_to_string(&transcript).unwrap();
            let mut same_len = orig_transcript.clone().into_bytes();
            let pos = same_len.windows(5).position(|w| w == b"Draft").unwrap();
            same_len[pos..pos + 5].copy_from_slice(b"Alter");
            assert_eq!(same_len.len(), orig_transcript.len());
            std::fs::write(&transcript, &same_len).unwrap();
            assert!(
                artifacts::recover(&rec, &root.path().join("brain")).is_none(),
                "same-length rewrite must fail closed"
            );

            // Restore transcript, then append `[Approved] proposal.md` followed by a plain user prompt:
            // both anchored (`req1`) and legacy unanchored requests must fail closed.
            std::fs::write(&transcript, &orig_transcript).unwrap();
            assert!(artifacts::recover(&rec, &root.path().join("brain")).is_some());
            let (_, stamp1, _) = artifacts::parts(&req1).unwrap();
            let legacy_req = format!("agy-plan/{ID}/legacy:{stamp1}/proposal.md");
            rec.agy_plan_request = Some(legacy_req.clone());
            assert!(
                artifacts::recover(&rec, &root.path().join("brain")).is_some(),
                "unanchored request recovers only while last step is the artifact write"
            );
            let approved_step = json!({
                "step_index": 2,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "content": "<USER_REQUEST>\n[Approved] proposal.md\n</USER_REQUEST>"
            });
            let followup_step = json!({
                "step_index": 3,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "content": "<USER_REQUEST>\nRun the test suite next\n</USER_REQUEST>"
            });
            std::fs::write(
                &transcript,
                format!("{orig_transcript}{approved_step}\n{followup_step}\n"),
            )
            .unwrap();
            rec.agy_plan_request = Some(req1.clone());
            assert!(
                artifacts::recover(&rec, &root.path().join("brain")).is_none(),
                "anchored request must fail closed after approval + user prompt"
            );
            rec.agy_plan_request = Some(legacy_req);
            assert!(
                artifacts::recover(&rec, &root.path().join("brain")).is_none(),
                "unanchored request must fail closed after approval + user prompt"
            );

            // Missing transcript fails closed.
            std::fs::remove_file(&transcript).unwrap();
            rec.agy_plan_request = Some(req1);
            assert!(artifacts::recover(&rec, &root.path().join("brain")).is_none());
            rec.transcript_path = None;
            assert!(artifacts::recover(&rec, &root.path().join("brain")).is_none());

            // 2. Revising v1 into a 1,048,577-byte (> 1 MiB) v2 updates `obs.plan` while withholding `agy_candidate`.
            let v2_prefix = "# Huge v2 proposal\n\n";
            let v2 = format!("{v2_prefix}{}", "x".repeat(1_048_577 - v2_prefix.len()));
            assert_eq!(v2.len(), 1_048_577);
            std::fs::write(&proposal, &v2).unwrap();
            let _ = Agy.parse_hook(&post, &mut rec);
            let obs2 = Agy.parse_hook(&review, &mut rec);
            assert!(obs2.agy_candidate.is_none(), ">1 MiB revision must withhold decision");
            let preview2 = obs2.plan.expect(">1 MiB revision must still update bounded preview");
            assert!(preview2.starts_with("# Huge v2 proposal"));
            assert!(preview2.contains("[Preview truncated · full artifact: 1048577 bytes]"));

            // 3. Partially invalid UTF-8 v3 updates `obs.plan` while withholding `agy_candidate`.
            let mut v3 = b"# Binary tail v3\n\n".to_vec();
            v3.extend_from_slice(&[0xff, 0xfe, 0xfd]);
            std::fs::write(&proposal, &v3).unwrap();
            let _ = Agy.parse_hook(&post, &mut rec);
            let obs3 = Agy.parse_hook(&review, &mut rec);
            assert!(obs3.agy_candidate.is_none(), "invalid UTF-8 must withhold decision");
            let preview3 = obs3.plan.expect("invalid UTF-8 after valid prefix updates preview");
            assert!(preview3.starts_with("# Binary tail v3"));
        });
    }

    #[test]
    fn quota_modal_and_idle_composer_screens_reject_active_turns_dialogs_and_quoted_menus() {
        use mesimon_backend_tmux::InputScreen;

        let rule = "─".repeat(80);
        let mk = |lines: Vec<String>, cursor: Option<(usize, usize)>| InputScreen { lines, cursor };

        // Settled empty composer and holding-draft composer are idle.
        let empty = mk(
            vec![
                "  done: task".into(),
                rule.clone(),
                "> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)".into(),
                rule.clone(),
                "~/repo | ⎇ main | Gemini Neon | 5h 100%".into(),
            ],
            Some((2, 2)),
        );
        assert!(idle_composer_screen(&empty));
        assert!(!quota_modal(&empty));

        let holding = mk(
            vec![
                "  done: task".into(),
                rule.clone(),
                "> follow-up draft".into(),
                rule.clone(),
                "? for shortcuts".into(),
            ],
            Some((17, 2)),
        );
        assert!(idle_composer_screen(&holding));

        // Inline LimitOptionsModel under the composer & standalone quota modal match quota_modal, never idle.
        let inline_quota = mk(
            vec![
                "  HTTP 429: Individual quota reached".into(),
                rule.clone(),
                "> ".into(),
                rule.clone(),
                "Quota limit reached · Google AI Pro subscriber".into(),
                "> 1. Add AI credits".into(),
                "  2. Switch model".into(),
                "  3. Not now".into(),
                "     Wait until quota resets".into(),
                "Keyboard: ↑/↓ Navigate  enter Select  esc Exit".into(),
                "~/repo | ⎇ main | Gemini Neon | 5h 100%".into(),
            ],
            Some((0, 5)),
        );
        assert!(quota_modal(&inline_quota));
        assert!(!idle_composer_screen(&inline_quota));

        let standalone_quota = mk(
            vec![
                "Quota limit reached".into(),
                "› Add AI credits".into(),
                "  Switch model".into(),
                "  Not now".into(),
                "~/repo | ⎇ main | Gemini Carbon | 5h 100%".into(),
            ],
            None,
        );
        assert!(quota_modal(&standalone_quota));
        assert!(!idle_composer_screen(&standalone_quota));

        // Quoted quota menu in conversation history above an idle composer is NOT a standing modal.
        let quoted_quota = mk(
            vec![
                "  The user saw:".into(),
                "  Quota limit reached".into(),
                "  1. Add AI credits".into(),
                "  2. Switch model".into(),
                "  3. Not now".into(),
                rule.clone(),
                "> ".into(),
                rule.clone(),
                "~/repo | ⎇ main | Gemini Neon | 5h 100%".into(),
            ],
            Some((2, 6)),
        );
        assert!(!quota_modal(&quoted_quota));
        assert!(idle_composer_screen(&quoted_quota));

        // Quoted `Keyboard: … esc Exit` / `esc Back` lines in scrollback above a focused composer
        // do NOT falsely trigger fullscreen/panel rejection or block idle recovery.
        let quoted_keyboard_exit = mk(
            vec![
                "  Quota limit reached".into(),
                "  > 1. Add AI credits".into(),
                "  Keyboard: ↑/↓ Navigate  enter Select  esc Exit".into(),
                "  ↑/↓ Scroll · esc Back".into(),
                rule.clone(),
                "> ".into(),
                rule.clone(),
                "~/repo | ⎇ main | Gemini Neon | 5h 100%".into(),
            ],
            Some((2, 5)),
        );
        assert!(!quota_modal(&quoted_keyboard_exit));
        assert!(!crate::agents::claude::composer::agy_fullscreen_view(&quoted_keyboard_exit.lines));
        assert!(idle_composer_screen(&quoted_keyboard_exit));

        // Active spinner, busy footer, background active-items row, inline /mcp panel,
        // confirmation dialog, trust dialog, sign-in screen, and survey all reject idle.
        let with_spinner = mk(
            vec![
                "⠋ Thinking through recovery… 4s".into(),
                rule.clone(),
                "> ".into(),
                rule.clone(),
                "? for shortcuts".into(),
            ],
            Some((2, 2)),
        );
        assert!(!idle_composer_screen(&with_spinner));

        let busy_footer = mk(
            vec![rule.clone(), "> ".into(), rule.clone(), "esc to cancel".into()],
            Some((2, 1)),
        );
        assert!(!idle_composer_screen(&busy_footer));

        let active_timer = mk(
            vec![
                rule.clone(),
                "> ".into(),
                rule.clone(),
                "  ● [15:22:54] 1h 37m timer running".into(),
                rule.clone(),
                "? for shortcuts".into(),
            ],
            Some((2, 1)),
        );
        assert!(!idle_composer_screen(&active_timer));

        let mcp_panel = mk(
            vec![
                rule.clone(),
                "> ".into(),
                rule.clone(),
                "MCP Servers".into(),
                ">  ✓ mesimon".into(),
                "Keyboard: ↑/↓ Navigate  enter Actions  esc Exit".into(),
            ],
            Some((2, 1)),
        );
        assert!(!idle_composer_screen(&mcp_panel));

        let confirmations: Vec<Value> =
            serde_json::from_str(include_str!("agy/fixtures/confirmations.json")).unwrap();
        let confirm_screen = confirmations[0]["screen"].as_str().unwrap();
        assert!(!idle_composer_screen(&mk(
            confirm_screen.lines().map(str::to_owned).collect(),
            None
        )));

        let trust = mk(
            vec![
                "Accessing workspace:".into(),
                "/repo".into(),
                "Do you trust the contents of this project?".into(),
                "> Yes, I trust this folder".into(),
                "  No, exit".into(),
            ],
            None,
        );
        assert!(!idle_composer_screen(&trust));

        let sign_in = mk(
            vec![
                "Welcome to the Antigravity CLI. You are currently not signed in.".into(),
                "Select login method:".into(),
                "> 1. Google OAuth".into(),
                "  2. Use a Google Cloud project".into(),
                "  ↑/↓ Navigate · enter Select".into(),
            ],
            None,
        );
        assert!(!idle_composer_screen(&sign_in));

        let survey = mk(
            vec![
                "How's the CLI experience so far? Help us improve:".into(),
                "[1] Good  [2] Fine  [3] Bad  [0] Skip".into(),
                "~/repo | ⎇ main | Gemini Neon".into(),
            ],
            Some((0, 1)),
        );
        assert!(!idle_composer_screen(&survey));
    }
}
