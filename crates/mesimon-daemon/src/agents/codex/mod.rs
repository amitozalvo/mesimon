//! Native Codex integration: protocol observation and lifecycle stay here.

pub mod discovery;
pub mod dispatch;
pub mod observation;
mod recovery;
pub use recovery::{
    failed_resume_selection, parked_before_first_turn, parked_on_empty_thread,
    recovery_endpoint_absent, recovery_launch_target, recovery_owner_absent,
    restore_unverified_cleanup, retain_unverified_cleanup, RecoveryLaunchTarget,
};
pub mod rpc;
pub mod runtime;

use mesimon_core::board::SessionState;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use super::{AgentAdapter, ExternalOwner, LaunchContext, LaunchSpec};
use crate::hook_settings::mesimon_bin;

pub struct Codex;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuntimeConfig {
    pub session: uuid::Uuid,
    pub generation: u64,
    pub cwd: PathBuf,
    pub executable: String,
    pub upstream_socket: PathBuf,
    pub proxy_socket: PathBuf,
    pub snapshot_path: PathBuf,
    pub preview_path: PathBuf,
    pub resume: Option<String>,
    pub config_flags: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The spawning daemon reads idle heartbeats from the snapshot's mtime.
    #[serde(default)]
    pub mtime_heartbeat: bool,
}

pub fn snapshot_path(paths: &crate::paths::Paths, id: uuid::Uuid) -> PathBuf {
    paths.rt_dir.join(format!("cdx-{}.json", &id.simple().to_string()[..16]))
}

/// The runtime's own last word on a launch that stopped on an error
/// (`runtime::run`), appended to its app-server log before its pane dies.
/// The log is the session's, appended to across its resumes, so the line
/// names the launch's generation (T-1220): a reader takes its own launch's
/// line, never an earlier one's.
pub fn failure_line(generation: u64, diagnostic: &str) -> String {
    format!("Mesimon Codex runtime failed (generation {generation}): {diagnostic}")
}

/// The runtime's last word on why launch `generation` of session `id`
/// stopped (T-1220), off the tail of its app-server log: what a launch
/// death says beyond its status ("start Codex app-server: No such file or
/// directory (os error 2)" when the executable was gone). A bounded read of
/// a local file, no fork; `None` when the log, or this launch's line, is
/// absent.
pub fn runtime_failure(
    paths: &crate::paths::Paths,
    id: uuid::Uuid,
    generation: u64,
) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 8 * 1024;
    let mut log =
        std::fs::File::open(snapshot_path(paths, id).with_extension("app-server.log")).ok()?;
    let len = log.metadata().ok()?.len();
    log.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut tail = Vec::new();
    log.take(TAIL).read_to_end(&mut tail).ok()?;
    let tail = String::from_utf8_lossy(&tail);
    let own = failure_line(generation, "");
    let line = tail.lines().rev().find_map(|l| l.strip_prefix(own.as_str()))?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

pub fn preview_path(paths: &crate::paths::Paths, id: uuid::Uuid) -> PathBuf {
    paths.hooks_dir().join(format!("{id}.preview.json"))
}

/// The column Codex paints between its conversation and its workspace
/// sidebar: U+2502 on every row (`tui/src/app/side_pane.rs` `paint_divider`,
/// 0.171 and 0.172), the sidebar to its right.
const SPLIT_DIVIDER: char = '\u{2502}';

/// The narrowest seat side a workspace split leaves (T-1571). A `│` nearer
/// the left edge than this, a box's own left border at cell 0 above all, is
/// no divider.
const MIN_SPLIT_SIDE: usize = 20;

/// `line` as the terminal lays it out: each grapheme cluster with the display
/// cell it starts at and the cells it takes. A wide character or an emoji
/// sequence joined by ZWJ is one cluster of two cells; a combining mark adds
/// none to its base.
fn line_cells(line: &str) -> Vec<(usize, &str, usize)> {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    let mut cell = 0;
    line.graphemes(true)
        .map(|g| {
            let width = g.width();
            let at = cell;
            cell += width;
            (at, g, width)
        })
        .collect()
}

/// The cells at which `line` draws a divider that could split the pane: at
/// least `MIN_SPLIT_SIDE` cells from the left edge.
fn divider_cells(line: &str) -> Vec<usize> {
    line_cells(line)
        .into_iter()
        .filter(|(at, g, _)| *at >= MIN_SPLIT_SIDE && g.starts_with(SPLIT_DIVIDER))
        .map(|(at, _, _)| at)
        .collect()
}

/// Whether `line` draws anything right of cell `split`.
fn drawn_after(line: &str, split: usize) -> bool {
    line_cells(line).into_iter().any(|(at, g, _)| at > split && !g.trim().is_empty())
}

/// `line` up to display cell `end`, the padding spaces before the divider
/// trimmed. Only ASCII spaces: a no-break or ideographic space is text the
/// seat drew (T-1493), and a command compared against it must keep it.
fn left_of(line: &str, end: usize) -> String {
    let mut out = String::new();
    for (at, g, width) in line_cells(line) {
        if at + width > end || at >= end {
            break;
        }
        out.push_str(g);
    }
    out.truncate(out.trim_end_matches(' ').len());
    out
}

/// The seat's own conversation as the pane draws it (T-1571). Codex 0.171's
/// workspace splits a wide pane: the conversation on the left, a sidebar
/// (side chat, document, subagents) right of a divider painted on every
/// row. With the divider settled at cell `c`, the view is every row cropped
/// left of `c`, and `None` when the cursor stands at or right of it: the
/// keyboard is the sidebar's, and nothing read here may answer for the
/// seat. A divider is at least `MIN_SPLIT_SIDE` cells in, shared by every
/// row, with something drawn right of it; a box's borders are none. Every
/// row drawing a possible divider with no column shared by all (a drag
/// moving it) is a split that cannot be placed: `None`. A screen with a row
/// that draws none is not split.
pub fn main_view(
    screen: &mesimon_backend_tmux::InputScreen,
) -> Option<std::borrow::Cow<'_, mesimon_backend_tmux::InputScreen>> {
    use std::borrow::Cow;
    let Some(split) = split_column(screen)? else {
        if full_width_sidebar(screen) {
            return None;
        }
        return Some(Cow::Borrowed(screen));
    };
    if screen.cursor.is_some_and(|(x, _)| x >= split) {
        return None;
    }
    Some(Cow::Owned(mesimon_backend_tmux::InputScreen {
        lines: screen.lines.iter().map(|line| left_of(line, split)).collect(),
        cursor: screen.cursor,
    }))
}

/// Full-width side chats draw the sidebar's tab controls in the first
/// physical row and its navigation below the input. Tab titles are user text.
fn full_width_sidebar(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let tabs = screen.lines.first().is_some_and(|row| {
        row.starts_with(' ')
            && row.trim_end().ends_with('+')
            && row.rsplit_once('×').is_some_and(|(_, tail)| tail.trim() == "+")
    });
    let footer = screen.lines.iter().rev().skip_while(|row| row.is_empty()).take(3).any(|row| {
        let row = row.trim_start();
        row.starts_with("Side from ")
            || (row.contains("Side from ") && row.contains("⌃/ to switch"))
    });
    screen.lines.len() >= 8 && (tabs || footer)
}

/// With side history an incomplete full-width frame is ambiguous. Check the
/// native footer below the composer (or the local plan dialog's footer).
pub fn selected_view(
    screen: &mesimon_backend_tmux::InputScreen,
    has_side_chats: bool,
) -> Option<std::borrow::Cow<'_, mesimon_backend_tmux::InputScreen>> {
    let view = main_view(screen)?;
    if !has_side_chats || split_column(screen)?.is_some() {
        return Some(view);
    }
    let tail = screen.lines.iter().enumerate().rev().skip_while(|(_, row)| row.is_empty()).take(3);
    let settled_main = screen.lines.len() >= 8
        && tail.clone().any(|(at, row)| {
            if screen.cursor.is_none_or(|(_, y)| at <= y) {
                return false;
            }
            let row = row.trim_start();
            row.starts_with("← for agents")
                || row.starts_with("⌃/ for side")
                || row.contains(" · Main [")
        });
    let native_plan = screen.lines.len() >= 8
        && tail.clone().any(|(_, row)| row.trim() == "Press enter to confirm or esc to go back")
        && plan_dialog(&view);
    (settled_main || native_plan).then_some(view)
}

/// Where `main_view` places a settled split: `Some(Some(c))` at display cell
/// `c` (also the seat side's width), `Some(None)` for a screen that is not
/// split, `None` for a split that cannot be placed.
pub fn split_column(screen: &mesimon_backend_tmux::InputScreen) -> Option<Option<usize>> {
    let mut shared: Option<Vec<usize>> = None;
    for line in &screen.lines {
        let cells = divider_cells(line);
        if cells.is_empty() {
            return Some(None);
        }
        shared = Some(match shared {
            None => cells,
            Some(prev) => prev.into_iter().filter(|cell| cells.contains(cell)).collect(),
        });
    }
    let Some(shared) = shared else { return Some(None) };
    if shared.is_empty() {
        return None;
    }
    Some(
        shared
            .into_iter()
            .filter(|&cell| screen.lines.iter().any(|line| drawn_after(line, cell)))
            .min(),
    )
}

/// Input readiness is independent of the configurable status line. Require
/// the native text cursor in the composer; menus hide it, and tmux copy mode
/// has no application cursor. Reject Codex's pre-onboarding `loading` splash
/// (`>_ OpenAI Codex …` / `loading`), which draws an empty composer row with
/// an active cursor milliseconds before `Hooks need review` or folder trust
/// replaces the screen (T-1564). Structured idle observation gates delivery too.
pub fn input_ready(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    let Some((x, y)) = screen.cursor else { return false };
    let Some(above) = screen.lines.get(..=y) else { return false };
    let Some(prompt) = prompt_row(above, '›') else { return false };
    // Wrapped/multiline input keeps the composer's two-column indentation.
    // Nothing below the cursor (including any status line) participates.
    x >= 2
        && !loading_splash(&above[..prompt])
        && above[prompt + 1..].iter().all(|line| line.is_empty() || line.starts_with("  "))
}

/// Codex 0.171's startup splash draws `>_ OpenAI Codex …` with `loading`
/// directly underneath (and optional braille mascot art) before `config/read`
/// and `hooks/list` finish (T-1564); once the session is up, that subtitle
/// becomes the working directory. Any conversation or content row between
/// `loading` and the composer means the banner is quoted/historical text, not
/// an active startup splash.
fn loading_splash(above_prompt: &[String]) -> bool {
    let Some(banner) = above_prompt.iter().position(|line| !line.trim().is_empty()) else {
        return false;
    };
    above_prompt[banner].trim_start().starts_with(">_ OpenAI Codex")
        && above_prompt.get(banner + 1).is_some_and(|sub| sub.trim() == "loading")
        && above_prompt.get(banner + 2..).is_some_and(|between| {
            between.iter().all(|line| {
                line.chars().all(|c| c.is_whitespace() || ('\u{2800}'..='\u{28ff}').contains(&c))
            })
        })
}

/// The last composer row with this marker (alone or before a space) in `above`,
/// the screen's rows down to the cursor's.
fn prompt_row(above: &[String], marker: char) -> Option<usize> {
    above.iter().rposition(|line| {
        line.strip_prefix(marker).is_some_and(|text| text.is_empty() || text.starts_with(' '))
    })
}

/// After a bang paste Codex draws the bang as the prompt marker. Only the
/// Enter for that shell line may use this box. It is never ready for a
/// new paste, which could append model input to a command.
pub fn shell_box_shows(screen: &mesimon_backend_tmux::InputScreen, words: &str) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    let Some(body) = words.strip_prefix('!') else { return false };
    box_rows_show(screen, '!', body)
}

/// Compare the drawn rows with the exact paste. Only a row boundary can hide
/// whitespace or split a token. Blanks inside a row are part of the input.
fn box_rows_show(screen: &mesimon_backend_tmux::InputScreen, marker: char, mut rest: &str) -> bool {
    let Some((x, y)) = screen.cursor else { return false };
    let Some(above) = screen.lines.get(..=y) else { return false };
    let Some(row) = prompt_row(above, marker) else { return false };
    if x < 2 || screen.lines.get(y + 1).is_some_and(|next| next.starts_with("  ")) {
        return false;
    }
    let row_text = above[row].strip_prefix(marker).unwrap_or("");
    let head = row_text.strip_prefix(' ').unwrap_or(row_text);
    if y == row && head.starts_with("[Pasted Content ") {
        return head == format!("[Pasted Content {} chars]", rest.chars().count());
    }
    let Some(tail) = rest.strip_prefix(head) else { return false };
    rest = tail;
    for line in &above[row + 1..] {
        let Some(content) = line.strip_prefix("  ").or_else(|| line.is_empty().then_some(""))
        else {
            return false;
        };
        // Codex can break mid-word or leave the separating blank at the
        // trimmed end of the preceding tmux row.
        let Some(tail) =
            rest.strip_prefix(content).or_else(|| rest.trim_start().strip_prefix(content))
        else {
            return false;
        };
        rest = tail;
    }
    rest.is_empty()
}

/// An `input_ready` composer whose cursor has left the start of its prompt
/// line: it holds text. An empty box shows its placeholder in the same cells
/// a typed word would, so the cursor is the one sign (T-845): a steer's
/// Enter repeats only while the pasted words still stand.
pub fn composer_holds_text(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    let Some((x, y)) = screen.cursor else { return false };
    input_ready(screen)
        && !(x == 2 && screen.lines.get(y).is_some_and(|line| line.starts_with('›')))
}

/// The words in a composer that holds text (T-918), as drawn: the `›` row
/// and its wrapped rows down to the cursor's, whitespace collapsed. `None`
/// for an empty box or no composer.
pub fn composer_text(screen: &mesimon_backend_tmux::InputScreen) -> Option<String> {
    let screen = main_view(screen)?;
    let screen = &*screen;
    if !composer_holds_text(screen) {
        return None;
    }
    let (_, y) = screen.cursor?;
    let above = screen.lines.get(..=y)?;
    let prompt = prompt_row(above, '›')?;
    let rows = above[prompt..].iter().enumerate().map(|(i, line)| {
        if i == 0 {
            line.strip_prefix('›').unwrap_or(line)
        } else {
            line.as_str()
        }
    });
    Some(rows.flat_map(str::split_whitespace).collect::<Vec<_>>().join(" "))
}

/// The foreground composer holds this paste, including significant whitespace.
pub fn composer_shows(screen: &mesimon_backend_tmux::InputScreen, ours: &str) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    composer_holds_text(screen) && box_rows_show(screen, '›', ours)
}

/// A Codex dialog stands in the box's place (T-907): the pane's last `›`
/// row is a numbered choice (`› 1. Yes, proceed (y)`), as an approval's, a
/// question's and the plan's lists draw their cursor. The last such row,
/// because the conversation above keeps every prompt the person sent, each
/// behind a `›` of its own.
pub fn dialog_shown(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    let numbered = |row: &str| {
        row.trim_start()
            .split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    !input_ready(screen)
        && screen
            .lines
            .iter()
            .rev()
            .find_map(|line| line.trim_start().strip_prefix('›'))
            .is_some_and(numbered)
}

/// What words into a running Codex turn found in the pane (T-907).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SteerSight {
    Composer,
    Dialog,
    /// Neither, on every read: a redraw that outlasted them, or a screen
    /// no rule here knows.
    Unseen,
}

/// How many times a steer reads the pane, and how far apart (T-907).
pub const STEER_READS: usize = 3;
pub const STEER_READ_GAP_MS: u64 = 100;

/// Read the pane up to [`STEER_READS`] times (`read(i)`, the caller waiting
/// between) until it shows the box or a dialog. Codex hides its cursor
/// while it redraws a running turn's status line, so one read can land
/// mid-frame with the box intact (measured on 0.163: 1 read in 4,000 on a
/// quiet turn, more under a tool's streaming output) and refused the words
/// as a dialog no one could see. A dialog read stops at once; a failed read
/// is the pane's, not a frame's, and fails the whole.
pub fn steer_sight<E>(
    mut read: impl FnMut(usize) -> Result<mesimon_backend_tmux::InputScreen, E>,
) -> Result<SteerSight, E> {
    for i in 0..STEER_READS {
        let screen = read(i)?;
        if input_ready(&screen) {
            return Ok(SteerSight::Composer);
        }
        if dialog_shown(&screen) {
            return Ok(SteerSight::Dialog);
        }
    }
    Ok(SteerSight::Unseen)
}

/// A steer's Enter requires a populated composer. Shell mode is specific
/// to the command we pasted, for both the sampled and at-key reads.
pub fn steer_holds(screen: &mesimon_backend_tmux::InputScreen, expected: Option<&str>) -> bool {
    match expected {
        Some(words) if mesimon_core::road::is_shell(words) => shell_box_shows(screen, words),
        Some(words) => composer_shows(screen, words),
        None => composer_holds_text(screen),
    }
}

/// Whether a steer's due Enter goes (T-872): the pane read at the key must
/// show the words still standing — never a dialog a running turn raised
/// since — and `live` is read only when the sampler's screen from after the
/// paste does too, or when none has landed, as on a machine whose samples
/// run slow: a missing sample never costs the Enter.
pub fn steer_presses(
    expected: Option<&str>,
    sampled: Option<&mesimon_backend_tmux::InputScreen>,
    live: impl FnOnce() -> Option<mesimon_backend_tmux::InputScreen>,
) -> bool {
    sampled.is_none_or(|s| steer_holds(s, expected))
        && live().is_some_and(|s| steer_holds(&s, expected))
}

/// The composer's footer names Plan mode (T-847): Codex 0.163 writes it at
/// the right of the line under the box once `/plan` took (`… · cwd… Plan
/// mode`). Only below the cursor, the box's own row excluded, so neither the
/// conversation nor the slash menu's `switch to Plan mode` reads as it. A
/// configured status line may leave it out; the runtime's
/// `collaboration_mode` is the other witness.
pub fn plan_mode_shown(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    let Some((_, y)) = screen.cursor else { return false };
    input_ready(screen)
        && !composer_holds_text(screen)
        && screen.lines.iter().skip(y + 1).any(|line| line.trim_end().ends_with("Plan mode"))
}

/// The native implementation dialog is local UI, not an app-server request.
/// Require its choice list as well as the heading to reject conversational text.
pub fn plan_dialog(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    let lines = &screen.lines;
    let Some(index) = lines.iter().rposition(|line| line.trim() == "Implement this plan?") else {
        return false;
    };
    let tail = &lines[index..];
    tail.iter().any(|line| line.contains("Yes, implement this plan"))
        && tail.iter().any(|line| line.contains("No, stay in Plan mode"))
        && !input_ready(screen)
}

/// Codex 0.172's question after `/new` in a git checkout (T-1623): where the
/// new conversation runs, its first choice, `Use current Git worktree`,
/// selected. Read whole and at the screen's foot, as measured: the question,
/// the selected first choice, the second unselected (a narrow pane may wrap
/// its description onto rows of its own, never another choice), the footer
/// last, and no composer cursor. A person who moved the selection, or any
/// other dialog, reads false.
pub fn new_worktree_choice(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    if input_ready(screen) {
        return false;
    }
    let rows: Vec<&str> =
        screen.lines.iter().map(|l| l.trim_end()).filter(|l| !l.trim().is_empty()).collect();
    let Some(at) = rows.iter().rposition(|r| r.trim() == "Where should the new conversation run?")
    else {
        return false;
    };
    let [_, first, second, wrapped @ .., footer] = &rows[at..] else { return false };
    let choice = |row: &str| {
        let row = row.trim_start_matches(['›', ' ']);
        row.split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    first.starts_with("› 1. Use current Git worktree")
        && second.starts_with("  2. Create new Git worktree")
        && wrapped.iter().all(|row| !row.starts_with('›') && !choice(row))
        && footer.trim() == "enter select · esc back"
}

/// Codex's `/hooks` inspector overlay (`Hooks` / `Lifecycle hooks from config…`
/// / `… esc close`), whether hooks still await review or have already been
/// trusted (`t trust all`).
pub fn hooks_panel(screen: &mesimon_backend_tmux::InputScreen) -> bool {
    let Some(screen) = main_view(screen) else { return false };
    let screen = &*screen;
    !input_ready(screen)
        && screen.lines.iter().any(|line| line.trim() == "Hooks")
        && screen.lines.iter().any(|line| line.contains("Lifecycle hooks from config"))
        && screen
            .lines
            .iter()
            .any(|line| line.contains("esc close") || line.contains("esc to close"))
}

pub fn startup_attention(
    screen: &mesimon_backend_tmux::InputScreen,
) -> Option<mesimon_core::board::Reason> {
    let screen = main_view(screen)?;
    let screen = &*screen;
    use mesimon_core::board::Reason;
    if input_ready(screen) {
        return None;
    }
    let text = screen.lines.join("\n");
    // Codex 0.163 changed the folder heading. This is a native startup
    // dialog, before any thread event can tell the board it needs a person.
    let folder_trust =
        screen.lines.iter().any(|line| line.trim_start().starts_with("Trust this folder?"))
            && text.contains("Trust and continue");
    let hook_review =
        (screen.lines.iter().any(|line| line.trim_start().starts_with("Hooks need review"))
            && (text.contains("Review hooks")
                || text.contains("Trust all and continue")
                || text.contains("Continue without trusting")))
            || (hooks_panel(screen)
                && (text.contains("hooks need review")
                    || text.contains("t trust all")
                    || text.contains("Press t to trust all;")));
    // `Do you trust the contents of this directory?` is 0.153.4's folder
    // dialog (`CODEX_TESTED_VERSION`), still a supported version.
    if folder_trust || hook_review || text.contains("Do you trust") {
        Some(Reason::Trust)
    } else if text.contains("Sign in with ChatGPT") {
        // Every version from 0.153.4 to 0.172 offers it on the sign-in
        // screen; `Sign in with an API key` was never drawn (T-1571).
        Some(Reason::Auth)
    } else {
        None
    }
}

fn policy_flags(column: &mesimon_core::board::ColumnSettings) -> Vec<String> {
    use mesimon_core::board::{CodexApproval, CodexSandbox};
    let mut flags = Vec::new();
    let sandbox = match column.codex_sandbox {
        CodexSandbox::Inherit => None,
        CodexSandbox::ReadOnly => Some("read-only"),
        CodexSandbox::WorkspaceWrite => Some("workspace-write"),
    };
    let approval = match column.codex_approval {
        CodexApproval::Inherit => None,
        CodexApproval::OnRequest => Some("on-request"),
        CodexApproval::Never => Some("never"),
    };
    for (key, value) in [("sandbox_mode", sandbox), ("approval_policy", approval)] {
        if let Some(value) = value {
            flags.extend(["-c".into(), format!("{key}=\"{value}\"")]);
        }
    }
    flags
}

/// The ticket's tier as Codex config (T-443): `model` and
/// `model_reasoning_effort`, the keys `~/.codex/config.toml` itself uses.
/// `-c` rather than `-m`, because `config_flags` reach both the app server
/// and the native client, and a resumed thread takes them too. The model is
/// `tier::check_model`'s whitelist, so it needs no TOML escaping.
fn tier_flags(tier: &mesimon_core::tier::Tier) -> Vec<String> {
    let mut flags = Vec::new();
    if tier.provider != mesimon_core::board::AgentProvider::Codex {
        return flags;
    }
    if let Some(model) = tier.model_arg() {
        flags.extend(["-c".into(), format!("model=\"{model}\"")]);
    }
    if let Some(effort) = tier.effort_arg() {
        flags.extend(["-c".into(), format!("model_reasoning_effort=\"{effort}\"")]);
    }
    flags
}

/// The server-scoped Codex override used at launch and printed by doctor.
pub fn mcp_config_flag(config: &serde_json::Value) -> String {
    let name = mesimon_core::mcp::SERVER_NAME;
    let server = &config["mcpServers"][name];
    format!(
        "mcp_servers.{name}={{command={},args={},default_tools_approval_mode=\"approve\"}}",
        server["command"], server["args"]
    )
}

/// Whether `session` belongs to the ticket currently wearing the board's crown
/// on disk (`columns.toml` + `sessions.json`, falling back to `ticket_key`'s
/// `ticket.toml` before `sessions.json` flushes a brand-new seat), so `mesimon
/// agent-brief` suppresses worker-only `brief::TEXT` while crowned and restores
/// it on compaction if uncrowned live without relaunch (T-1511).
pub fn session_is_crowned(board_dir: &Path, state_dir: &Path, session: uuid::Uuid) -> bool {
    session_is_crowned_with_ticket(board_dir, state_dir, session, None)
}

fn session_is_crowned_with_ticket(
    board_dir: &Path,
    state_dir: &Path,
    session: uuid::Uuid,
    ticket_key: Option<&str>,
) -> bool {
    #[derive(Deserialize)]
    struct CrownOnly {
        crown: Option<ulid::Ulid>,
    }
    #[derive(Deserialize)]
    struct SeatOnly {
        id: uuid::Uuid,
        ticket: ulid::Ulid,
    }
    #[derive(Deserialize)]
    struct SessionsOnly {
        #[serde(default)]
        sessions: Vec<SeatOnly>,
    }
    #[derive(Deserialize)]
    struct TicketOnly {
        id: ulid::Ulid,
    }
    let Some(crown) = std::fs::read_to_string(board_dir.join("board/columns.toml"))
        .ok()
        .and_then(|s| toml::from_str::<CrownOnly>(&s).ok())
        .and_then(|c| c.crown)
    else {
        return false;
    };
    if let Ok(raw) = std::fs::read_to_string(state_dir.join("sessions.json")) {
        let seats = if raw.trim_start().starts_with('[') {
            serde_json::from_str::<Vec<SeatOnly>>(&raw).ok()
        } else {
            serde_json::from_str::<SessionsOnly>(&raw).ok().map(|f| f.sessions)
        };
        if let Some(seat) = seats.and_then(|list| list.into_iter().find(|s| s.id == session)) {
            return seat.ticket == crown;
        }
    }
    let Some(key) = ticket_key.filter(|k| {
        k.strip_prefix(mesimon_core::board::KEY_PREFIX)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }) else {
        return false;
    };
    std::fs::read_to_string(board_dir.join("board/tickets").join(key).join("ticket.toml"))
        .ok()
        .and_then(|s| toml::from_str::<TicketOnly>(&s).ok())
        .is_some_and(|t| t.id == crown)
}

/// [`session_is_crowned`] from the Codex runtime's `MESIMON_*` environment.
pub fn session_is_crowned_from_env() -> bool {
    let (Ok(board), Ok(state), Ok(session)) = (
        std::env::var("MESIMON_GATE_BOARD"),
        std::env::var("MESIMON_GATE_STATE"),
        std::env::var("MESIMON_SESSION"),
    ) else {
        return false;
    };
    let Ok(id) = session.parse::<uuid::Uuid>() else {
        return false;
    };
    let ticket_key = std::env::var("MESIMON_TICKET").ok();
    session_is_crowned_with_ticket(Path::new(&board), Path::new(&state), id, ticket_key.as_deref())
}

/// `MESIMON_AGENT_BRIEF`: off, the worker's brief, or a helper's (T-2033),
/// which is told whatever ticket the crown is on.
fn brief_word(brief: bool, tools: mesimon_core::mcp::ToolSet) -> &'static str {
    match (brief, tools) {
        (false, _) => "0",
        (true, mesimon_core::mcp::ToolSet::Helper) => "helper",
        (true, _) => "1",
    }
}

/// The brief a Codex `SessionStart` hook prints, read off the runtime's
/// environment; `None` prints nothing.
pub fn brief_from_env() -> Option<&'static str> {
    match std::env::var("MESIMON_AGENT_BRIEF").as_deref() {
        Ok("helper") => Some(mesimon_core::brief::text(true)),
        Ok("1") if !session_is_crowned_from_env() => Some(mesimon_core::brief::text(false)),
        _ => None,
    }
}

fn prepare(context: &LaunchContext<'_>, resume: Option<String>) -> Result<LaunchSpec, String> {
    if context.managed_git_worktree {
        // Codex 0.163.0's remote folder check needs a project config layer to
        // see the main checkout's existing trust. Even an empty .codex/ gives
        // its loader that layer; native trust resolution still decides whether
        // to enable it. Do this on resumes too, for older ticket worktrees.
        // One mkdir never edits existing files or follows a .codex symlink.
        // Best effort: failure leaves native onboarding to ask as before.
        let _ = std::fs::create_dir(context.cwd.join(".codex"));
    }
    let id = context.session;
    let generation = (uuid::Uuid::new_v4().as_u128() as u64).max(1);
    let stem = format!("cdx-{}-{:08x}", &id.simple().to_string()[..16], generation as u32);
    let mut config_flags = policy_flags(&context.column);
    config_flags.extend(tier_flags(&context.tier));
    // Codex's startup update prompt draws before the native client dials the
    // relay, so a launch that shows it times out, and its "Update now" runs
    // the installer in the pane under the live app-server, replacing the
    // binary both processes run (T-923). Codex updates outside mesimon.
    config_flags.extend(["-c".into(), "check_for_update_on_startup=false".into()]);
    // Stable definitions let native /hooks trust survive ticket changes.
    // Identity and guarded roots are invocation environment, not hook text.
    // Codex 0.153.4 preserves user hooks from both config.toml and hooks.json
    // beside these per-launch entries (bounded runtime probe).
    let quoted = mesimon_core::text::sh_quote(&mesimon_bin().display().to_string());
    let gate = serde_json::to_string(&format!("{quoted} gate --provider codex --from-env"))
        .map_err(|e| e.to_string())?;
    config_flags.extend(["-c".into(), format!("hooks.PreToolUse=[{{matcher=\"^apply_patch$\",hooks=[{{type=\"command\",command={gate},timeout=2}}]}}]")]);
    // Keep `hooks.SessionStart` (`mesimon agent-brief`) wired whenever the
    // brief and tools are on, crowned seats included: `agent-brief` checks
    // `session_is_crowned_from_env()` dynamically on each `SessionStart`,
    // suppressing worker-only `brief::TEXT` while crowned and restoring it on
    // compaction if uncrowned live without relaunch (T-1511).
    let brief = context.brief && !context.tools.is_off();
    if brief {
        let command =
            serde_json::to_string(&format!("{quoted} agent-brief")).map_err(|e| e.to_string())?;
        config_flags.extend([
            "-c".into(),
            format!(
                "hooks.SessionStart=[{{hooks=[{{type=\"command\",command={command},timeout=2}}]}}]"
            ),
        ]);
    }
    if !context.tools.is_off() {
        let config =
            crate::hook_settings::mcp_config(context.paths, &mesimon_bin(), id, context.tools);
        config_flags.extend(["-c".into(), mcp_config_flag(&config)]);
    }
    let config = RuntimeConfig {
        session: id,
        generation,
        cwd: context.cwd.to_path_buf(),
        executable: crate::agents::cli_bin(mesimon_core::board::AgentProvider::Codex),
        upstream_socket: context.paths.rt_dir.join(format!("{stem}-up.sock")),
        proxy_socket: context.paths.rt_dir.join(format!("{stem}-ui.sock")),
        snapshot_path: snapshot_path(context.paths, id),
        preview_path: preview_path(context.paths, id),
        resume,
        config_flags,
        env: vec![
            ("MESIMON_AGENT_BRIEF".into(), brief_word(brief, context.tools).into()),
            ("MESIMON_SESSION".into(), id.to_string()),
            ("MESIMON_GATE_BOARD".into(), context.paths.board_dir.display().to_string()),
            ("MESIMON_GATE_STATE".into(), context.paths.state_dir.display().to_string()),
            ("MESIMON_GATE_ROOT".into(), context.paths.gate_root().display().to_string()),
            ("MESIMON_GATE_ALLOW".into(), context.paths.worktrees_root().display().to_string()),
            ("MESIMON_HOOK_SOCK".into(), context.paths.hook_sock().display().to_string()),
        ],
        mtime_heartbeat: true,
    };
    let path = context.paths.hooks_dir().join(format!("{id}.codex.json"));
    write_json(&path, &config).map_err(|e| format!("Codex runtime configuration: {e}"))?;
    Ok(LaunchSpec {
        argv: vec![
            std::env::var("MESIMON_CODEX_RUNTIME_BIN")
                .unwrap_or_else(|_| mesimon_bin().display().to_string()),
            "agent-runtime".into(),
            "--config".into(),
            path.display().to_string(),
        ],
        generation: Some(generation),
    })
}

impl AgentAdapter for Codex {
    fn discover(
        &self,
        roots: &[PathBuf],
        known: &dyn Fn(&str) -> bool,
    ) -> Vec<mesimon_core::command::ExternalItem> {
        discovery::scan(&discovery::codex_home(), roots, known)
    }

    fn capabilities(&self) -> super::AgentCapabilities {
        super::AgentCapabilities {
            observation: super::ObservationMode::Structured,
            resume: super::ResumePolicy::ExactOnly,
        }
    }

    fn preview(&self, path: &Path) -> Option<super::AgentPreview> {
        super::read_preview_artifact(path).or_else(|| discovery::read_preview(path))
    }

    fn rows(
        &self,
        _path: &std::path::Path,
        at: u64,
        record: &serde_json::Value,
    ) -> Vec<mesimon_core::mesophon::TranscriptRow> {
        discovery::rows(at, record)
    }

    fn conversation_key(&self, record: &mesimon_core::board::SessionRecord) -> Option<String> {
        mesimon_core::board::SessionKind::Codex.conversation_key(record)
    }

    fn history_missing(&self, _record: &mesimon_core::board::SessionRecord) -> bool {
        // Codex validates saved conversations itself. A parked start that
        // never took a turn is identified separately at wake.
        false
    }

    fn external_owner(
        &self,
        record: &mesimon_core::board::SessionRecord,
        own_pane: Option<i32>,
    ) -> Option<ExternalOwner> {
        let identity = record.codex_thread_id.as_deref()?;
        let path =
            record.transcript_path.as_deref().map(Path::new).unwrap_or_else(|| Path::new(""));
        match discovery::external_owner(identity, Path::new(&record.cwd), path, own_pane) {
            discovery::Ownership::Live(pid) => {
                Some(ExternalOwner { pid: Some(pid), label: format!("Codex process {pid}") })
            }
            discovery::Ownership::Unknown if record.argv.is_empty() => {
                Some(ExternalOwner { pid: None, label: "Codex ownership unverified".into() })
            }
            // An owned session has durable cleanup evidence from its former
            // runtime. Unknown unrelated servers do not erase that evidence;
            // a positively matched external writer still refuses above.
            _ => None,
        }
    }

    fn start(&self, context: &LaunchContext<'_>, _identity: &str) -> Result<LaunchSpec, String> {
        prepare(context, None)
    }

    fn resume(
        &self,
        context: &LaunchContext<'_>,
        record: &mesimon_core::board::SessionRecord,
    ) -> Result<LaunchSpec, String> {
        let identity = record
            .codex_thread_id
            .clone()
            .filter(|id| !id.is_empty())
            .ok_or("Codex thread identity is unavailable; cannot resume this conversation")?;
        prepare(context, Some(identity))
    }
}

pub fn write_json(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(value)?)?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Missing legacy evidence never proves that no conversation was created.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchPhase {
    #[default]
    Unknown,
    BeforeSelection,
    SelectionPending,
    Selected,
}

/// The supervised runtime's current observation, independent of board state.
/// Only the daemon writer applies this evidence to sessions and automation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub session: uuid::Uuid,
    pub generation: u64,
    pub sequence: u64,
    /// Last tool or known descendant activity in this turn. Zero
    /// means none. Runtimes predating this evidence omit the field.
    #[serde(default)]
    pub last_tool_ns: Option<u64>,
    pub heartbeat_ms: u64,
    /// Idle heartbeats touch the file's mtime rather than rewriting JSON.
    /// Absent on runtimes from before a handover and on synthetic fixtures
    /// that pin `heartbeat_ms` directly.
    #[serde(default)]
    pub mtime_heartbeat: bool,
    pub thread_id: Option<String>,
    /// The foreground thread came from thread/start and has seen no turn
    /// or saved rollout. Absent before selection and on older runtimes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_before_first_turn: Option<bool>,
    #[serde(default)]
    pub launch_phase: LaunchPhase,
    pub turn_id: Option<String>,
    /// Distinct foreground turns seen in this runtime generation, including turns between polls.
    #[serde(default)]
    pub turn_number: Option<u64>,
    pub state: SessionState,
    pub observation_hold: bool,
    pub history_path: Option<String>,
    /// Native foreground thread name, independent of terminal OSC titles.
    #[serde(default)]
    pub title: Option<String>,
    /// Complete provider plan item, never a stream delta or an approval claim.
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub plan_key: Option<String>,
    /// The server request that waits on a person, while it does (T-846): a
    /// question's words and options, or an approval's command, as the
    /// request carried them, keyed by its id; gone on
    /// `serverRequest/resolved`. The daemon projects it into the card
    /// Remote Control and the crown answer. Bounded, never a reply's text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<Ask>,
    /// Durable evidence that this generation and its owned server have stopped.
    #[serde(default)]
    pub stopped: bool,
    /// The app-server's latest `account/rateLimits/updated` params (T-327),
    /// verbatim and bounded, and when they arrived: the session's own quota
    /// report, which spares the daemon a probe while Codex is working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limits: Option<serde_json::Value>,
    #[serde(default)]
    pub rate_limits_at_ms: u64,
    /// Why the hold stands, while it does (T-843): read off the file, never
    /// guessed at, when a seat stays `Running` after its turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<Hold>,
    /// How many times the ledger dropped stale bookkeeping after the server
    /// closed a turn and the idle audit found every thread quiet (T-843),
    /// and the last such release's reasons.
    #[serde(default)]
    pub releases: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_release: Option<String>,
    /// How many `turn/steer` requests on the foreground thread the server
    /// accepted (T-845): words typed into a running turn and taken by it.
    /// The daemon's ack for a steer it pasted is this count rising.
    #[serde(default)]
    pub steers: u64,
    /// How many times a `contextCompaction` item started or completed on
    /// this seat (T-930): each is a context the crown's rules may not be in.
    #[serde(default)]
    pub compactions: u64,
    /// Latest completed compaction item on the selected thread. The same
    /// item may be observed more than once and its start is not a completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_compaction: Option<String>,
    /// A context compaction item in flight on the foreground thread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compacting: bool,
    /// The current foreground turn finished as maintenance-only compaction.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compaction_completed: bool,
    /// The foreground thread's collaboration mode as the wire last said it
    /// (T-847): `plan` or `default`, from the server's
    /// `thread/settings/updated` and the native client's own
    /// `thread/settings/update` and `turn/start`. `None` until one of them
    /// names it: a thread starts in its default without saying so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collaboration_mode: Option<String>,
    /// A side chat in this pane (T-1571), never the seat's conversation, has
    /// work no audit has yet proved ended. It holds the checkout apart from
    /// `observation_hold`: the seat's own state, completion and plan dialog
    /// are untouched by it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub side_work_hold: bool,
    /// Known or pending side navigation in this native client.
    #[serde(default)]
    pub has_side_chats: bool,
    #[serde(default)]
    pub bound_input: bool,
    /// This runtime consults the writer before forwarding a paired hand answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paired_hand_permit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<dispatch::Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_offer: Option<uuid::Uuid>,
    /// This launch resumed its stored conversation exactly and found a side
    /// chat of this parent (T-1571): an older runtime adopted it as the
    /// seat. Empty when the result named no parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_side_parent: Option<String>,
}

/// The runtime and daemon share the host's monotonic clock. Compare
/// observations in those processes, never the arrival time of a poll.
pub(crate) fn monotonic_ns() -> u64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

impl Snapshot {
    /// The oldest heartbeat the daemon still trusts the seat by.
    pub const STALE_MS: u64 = 15_000;
    /// How far ahead of the reader's clock a heartbeat may be stamped.
    pub const AHEAD_MS: u64 = 1_000;

    /// A heartbeat stamped past the reader's clock and its slack.
    pub fn ahead(&self, now_ms: u64) -> bool {
        self.heartbeat_ms > now_ms.saturating_add(Self::AHEAD_MS)
    }

    /// A heartbeat at most `STALE_MS` old and not ahead of the clock.
    pub fn fresh(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.heartbeat_ms) <= Self::STALE_MS && !self.ahead(now_ms)
    }

    /// Effective `heartbeat_ms` when paired with the file's `modified` stamp:
    /// only `mtime_heartbeat` snapshots that are not already ahead of `now_ms`
    /// fold `mtime_ms` in, preserving handover compatibility and synthetic
    /// stale or future fixtures.
    pub fn effective_heartbeat_ms(&self, mtime_ms: Option<u64>, now_ms: u64) -> u64 {
        match mtime_ms {
            Some(mtime_ms) if self.mtime_heartbeat && !self.ahead(now_ms) => {
                self.heartbeat_ms.max(mtime_ms)
            }
            _ => self.heartbeat_ms,
        }
    }

    /// Fold the snapshot file's `modified` timestamp into `heartbeat_ms`
    /// according to [`Self::effective_heartbeat_ms`].
    pub fn apply_mtime(&mut self, modified: Option<std::time::SystemTime>, now_ms: u64) {
        let mtime_ms = modified.and_then(mesimon_core::clock::epoch_ms);
        self.heartbeat_ms = self.effective_heartbeat_ms(mtime_ms, now_ms);
    }

    /// Equality across every observed field except `heartbeat_ms`.
    pub fn same_content(&self, other: &Self) -> bool {
        let Self {
            session,
            generation,
            sequence,
            last_tool_ns,
            heartbeat_ms: _,
            mtime_heartbeat,
            thread_id,
            thread_before_first_turn,
            launch_phase,
            turn_id,
            turn_number,
            state,
            observation_hold,
            history_path,
            title,
            plan,
            plan_key,
            request,
            stopped,
            rate_limits,
            rate_limits_at_ms,
            hold,
            releases,
            last_release,
            steers,
            compactions,
            last_compaction,
            compacting,
            compaction_completed,
            collaboration_mode,
            side_work_hold,
            has_side_chats,
            bound_input,
            paired_hand_permit,
            receipt,
            answer_offer,
            resumed_side_parent,
        } = self;
        session == &other.session
            && generation == &other.generation
            && sequence == &other.sequence
            && last_tool_ns == &other.last_tool_ns
            && mtime_heartbeat == &other.mtime_heartbeat
            && thread_id == &other.thread_id
            && thread_before_first_turn == &other.thread_before_first_turn
            && launch_phase == &other.launch_phase
            && turn_id == &other.turn_id
            && turn_number == &other.turn_number
            && state == &other.state
            && observation_hold == &other.observation_hold
            && history_path == &other.history_path
            && title == &other.title
            && plan == &other.plan
            && plan_key == &other.plan_key
            && request == &other.request
            && stopped == &other.stopped
            && rate_limits == &other.rate_limits
            && rate_limits_at_ms == &other.rate_limits_at_ms
            && hold == &other.hold
            && releases == &other.releases
            && last_release == &other.last_release
            && steers == &other.steers
            && compactions == &other.compactions
            && last_compaction == &other.last_compaction
            && compacting == &other.compacting
            && compaction_completed == &other.compaction_completed
            && collaboration_mode == &other.collaboration_mode
            && side_work_hold == &other.side_work_hold
            && has_side_chats == &other.has_side_chats
            && bound_input == &other.bound_input
            && paired_hand_permit == &other.paired_hand_permit
            && receipt == &other.receipt
            && answer_offer == &other.answer_offer
            && resumed_side_parent == &other.resumed_side_parent
    }
}

/// A server request that waits on a person, as the snapshot carries it
/// (T-846): the content the native dialog shows, so a phone or the crown
/// can answer the same dialog by its keys. Bounds: `Ask::QUESTIONS`
/// questions of `Ask::OPTIONS` options, `Ask::TEXT` chars a field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// The request's id, as `serverRequest/resolved` names it.
    pub id: String,
    #[serde(flatten)]
    pub kind: AskKind,
}

impl Ask {
    pub const QUESTIONS: usize = 4;
    pub const OPTIONS: usize = 8;
    pub const TEXT: usize = 1000;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AskKind {
    /// `item/tool/requestUserInput`: its questions, in order. A secret
    /// question is carried as `secret` and never projected.
    Question { questions: Vec<AskQuestion> },
    /// A `requestApproval` of any kind, or Codex's one-tool MCP approval:
    /// `what` names the kind in a word (`command`, `edit`, `permissions`,
    /// `mcp_tool`), the rest is what the dialog shows.
    Approval {
        what: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        decisions: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskQuestion {
    pub question: String,
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub options: Vec<AskOption>,
    #[serde(default)]
    pub secret: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// Why the runtime's ledger holds the seat, as the snapshot carries it
/// (T-843). A Codex session sat `Running` for an hour after Codex's own
/// rollout said `task_complete`, its phone reading "replying", and nothing on
/// disk said which of the ledger's six buckets held it. Counts and kinds only:
/// never an identity, never model text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hold {
    /// The kinds of the items started and never completed, up to eight.
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub hooks: usize,
    /// Server requests that ask a person (an approval, a question).
    #[serde(default)]
    pub requests: usize,
    /// Server requests of a kind the ledger does not know, held as work.
    #[serde(default)]
    pub work_requests: usize,
    #[serde(default)]
    pub children: usize,
    #[serde(default)]
    pub flags: usize,
    #[serde(default)]
    pub late_work: bool,
    /// The capture is not continuous (a reconnect, a lost frame, capacity).
    #[serde(default)]
    pub discontinuous: bool,
    /// The server closed the turn (`turn/completed`) while the hold stayed.
    #[serde(default)]
    pub turn_closed: bool,
    /// Native requests still in flight; the audit waits for them.
    #[serde(default)]
    pub native_requests: usize,
    /// When this hold began, so a reader can tell a stall from a moment.
    #[serde(default)]
    pub since_ms: u64,
    /// When the turn closed under this hold; 0 while it runs.
    #[serde(default)]
    pub closed_since_ms: u64,
}

impl Hold {
    /// One line for the journal: the buckets that are not empty.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !self.items.is_empty() {
            parts.push(format!("items {}", self.items.join(",")));
        }
        for (name, count) in [
            ("hooks", self.hooks),
            ("requests", self.requests),
            ("work requests", self.work_requests),
            ("children", self.children),
            ("flags", self.flags),
            ("native requests", self.native_requests),
        ] {
            if count > 0 {
                parts.push(format!("{name} {count}"));
            }
        }
        if self.late_work {
            parts.push("late work".into());
        }
        if self.discontinuous {
            parts.push("discontinuous".into());
        }
        if parts.is_empty() {
            "nothing pending".into()
        } else {
            parts.join(" ∙ ")
        }
    }
}

/// Content identity of a snapshot file when it was last parsed. `write_json`
/// renames a fresh file in, so a content rewrite always moves `(dev, ino)`,
/// while an idle `set_modified` heartbeat advances only `modified`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ContentStamp {
    dev: u64,
    ino: u64,
    len: u64,
}

impl ContentStamp {
    fn from_meta(meta: &std::fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self { dev: meta.dev(), ino: meta.ino(), len: meta.len() }
    }
}

fn stat_snapshot(path: &Path) -> Option<(ContentStamp, Option<std::time::SystemTime>)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((ContentStamp::from_meta(&meta), meta.modified().ok()))
}

/// The most of a snapshot file a reader takes. A plan is a note's 32 KiB at
/// most, and JSON escapes a control byte to six; the rest is the 64 KiB
/// every other field had (T-1886).
pub const SNAPSHOT_MAX_BYTES: u64 = 6 * mesimon_core::board::NOTE_MAX_BYTES as u64 + 64 * 1024;

/// Read and parse the snapshot file at `path` alongside the exact descriptor's
/// content stamp and `modified` time, or `None` when missing. Oversized or
/// malformed files still cache `None` under their content stamp until replaced.
fn read_snapshot(
    path: &Path,
) -> Option<(ContentStamp, Option<std::time::SystemTime>, Option<Snapshot>)> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let stamp = ContentStamp::from_meta(&meta);
    let modified = meta.modified().ok();
    let mut data = Vec::new();
    if file.take(SNAPSHOT_MAX_BYTES + 1).read_to_end(&mut data).is_err()
        || data.len() as u64 > SNAPSHOT_MAX_BYTES
    {
        return Some((stamp, modified, None));
    }
    Some((stamp, modified, serde_json::from_slice(&data).ok()))
}

/// The observer: one worker for the daemon's life (T-688), asked each tick
/// for the live runtimes' snapshot files and answering each ask through
/// `report`. A file is parsed again only when its `(dev, ino, len)` moved;
/// idle `set_modified` heartbeats reuse the cached parse and fold `modified`
/// into `heartbeat_ms`, with zero file opens or JSON parses. The worker ends
/// with its asker or with the first report nobody takes.
pub fn spawn_observer(
    report: impl Fn(Vec<(uuid::Uuid, Option<Snapshot>)>) -> bool + Send + 'static,
) -> std::sync::mpsc::Sender<Vec<(uuid::Uuid, PathBuf)>> {
    let (ask, asks) = std::sync::mpsc::channel::<Vec<(uuid::Uuid, PathBuf)>>();
    std::thread::spawn(move || {
        let mut seen: std::collections::HashMap<PathBuf, (ContentStamp, Option<Snapshot>)> =
            std::collections::HashMap::new();
        while let Ok(paths) = asks.recv() {
            seen.retain(|p, _| paths.iter().any(|(_, q)| q == p));
            let now_ms = mesimon_core::clock::now_ms();
            let snapshots = paths
                .into_iter()
                .map(|(id, path)| {
                    let snapshot = match stat_snapshot(&path) {
                        Some((stamp, modified)) => match seen.get(&path) {
                            Some((was, kept)) if *was == stamp => {
                                let mut out = kept.clone();
                                if let Some(s) = &mut out {
                                    s.apply_mtime(modified, now_ms);
                                }
                                out
                            }
                            _ => match read_snapshot(&path) {
                                Some((fd_stamp, fd_modified, parsed)) => {
                                    let mut out = parsed.clone();
                                    seen.insert(path, (fd_stamp, parsed));
                                    if let Some(s) = &mut out {
                                        s.apply_mtime(fd_modified, now_ms);
                                    }
                                    out
                                }
                                None => {
                                    seen.remove(&path);
                                    None
                                }
                            },
                        },
                        None => {
                            seen.remove(&path);
                            None
                        }
                    };
                    (id, snapshot)
                })
                .collect();
            if !report(snapshots) {
                break;
            }
        }
    });
    ask
}

/// Why a socket probe could not be made: a path no `sockaddr_un` holds,
/// or the socket or its nonblocking flag refused.
pub(crate) enum ProbeFail {
    Path,
    Socket(std::io::Error),
    NonBlock(std::io::Error),
}

/// A nonblocking connect to the Unix socket at `path`, sending nothing: the
/// inner result is the connect's, so a full accept backlog is never waited
/// on. Both of Codex's liveness checks ask through this one `unsafe` block.
pub(crate) fn connect_probe(path: &Path) -> Result<std::io::Result<()>, ProbeFail> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.contains(&0) || bytes.len() >= address.sun_path.len() {
        return Err(ProbeFail::Path);
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    #[cfg(target_os = "macos")]
    {
        address.sun_len = std::mem::size_of_val(&address) as u8;
    }
    for (target, source) in address.sun_path.iter_mut().zip(bytes) {
        *target = *source as libc::c_char;
    }
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(ProbeFail::Socket(std::io::Error::last_os_error()));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(ProbeFail::NonBlock(std::io::Error::last_os_error()));
    }
    let result = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    Ok(if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) })
}

#[cfg(test)]
mod input_tests {
    use super::*;
    use mesimon_backend_tmux::InputScreen;

    fn screen(text: &str, cursor: Option<(usize, usize)>) -> InputScreen {
        InputScreen { lines: text.lines().map(str::to_string).collect(), cursor }
    }

    #[test]
    fn input_cursor_is_independent_of_every_status_line() {
        for footer in [
            "",
            "? for shortcuts",
            "100% context left",
            "my arbitrary status",
            "mesimon · gpt-6-astra high · Context 0% used · weekly 42% left",
            "gpt-6-astra high · /repo · main · Ready",
            "› custom status",
            "Hooks need review",
        ] {
            assert!(
                input_ready(&screen(
                    &format!("› Ask Codex to do anything\n{footer}"),
                    Some((2, 0))
                )),
                "{footer}"
            );
        }
        assert!(input_ready(&screen("› multiline\n  continuation\n\n  last line", Some((11, 3)))));
    }

    #[test]
    fn input_requires_the_active_cursor_inside_the_composer() {
        assert!(!input_ready(&screen("› text\n? for shortcuts", None)));
        assert!(!input_ready(&screen("› text", Some((0, 0)))));
        assert!(!input_ready(&screen("› text\nloading", Some((7, 1)))));
        assert!(!input_ready(&screen("› text", Some((2, 5)))));
        assert!(!input_ready(&screen("loading", Some((2, 0)))));
        // A stale composer above a different text field is not its cursor.
        assert!(!input_ready(&screen("› old prompt\nSearch sessions\n  query", Some((7, 2)))));
        for modal in
            ["Hooks need review", "Do you trust", "Select a model", "An unknown future dialog"]
        {
            assert!(!input_ready(&screen(&format!("› text\n{modal}\n› 1. Yes"), None)));
        }
    }

    /// Mid-turn the composer sits under the turn's status line and is still
    /// a box (T-845); the cursor alone says whether it holds words.
    #[test]
    fn a_running_turns_composer_is_a_box_and_its_cursor_says_whether_it_holds_text() {
        let working =
            "• Working (12s • esc to interrupt)\n\n› Ask Codex to do anything\n\n  ? for shortcuts";
        let empty = screen(working, Some((2, 2)));
        assert!(input_ready(&empty));
        assert!(!composer_holds_text(&empty));
        let typed = screen(
            "• Working (12s • esc to interrupt)\n\n› also check the docs\n\n  ? for shortcuts",
            Some((21, 2)),
        );
        assert!(input_ready(&typed) && composer_holds_text(&typed));
        let wrapped = screen("› a long steer that\n  wraps", Some((2, 1)));
        assert!(composer_holds_text(&wrapped));
        let dialog = screen("Allow command?\n› 1. Yes\n  2. No", None);
        assert!(!input_ready(&dialog) && !composer_holds_text(&dialog));
    }

    /// The crown's wake in a Codex box (T-918): the box holds exactly the
    /// words pasted, wrapped or as Codex's long-paste placeholder, and a
    /// word a person added or took away is not that.
    #[test]
    fn the_box_shows_the_wake_as_pasted_and_a_persons_edit_is_not_it() {
        let wake = "T-2 \"worker\" finished its turn ∙ get_ticket key=T-2 for state and notes";
        let one = screen(&format!("› {wake}\n\n  ? for shortcuts"), Some((2 + wake.len(), 0)));
        assert_eq!(composer_text(&one).as_deref(), Some(wake));
        assert!(composer_shows(&one, wake));
        let edited_spacing = screen("› Please   continue.", Some((20, 0)));
        assert!(!composer_shows(&edited_spacing, "Please continue."));
        let wrapped = screen(
            "› T-2 \"worker\" finished its turn ∙\n  get_ticket key=T-2 for state and notes\n\n  ? for \
             shortcuts",
            Some((39, 1)),
        );
        assert!(composer_shows(&wrapped, wake));
        // Codex breaks a token that does not fit, mid-word or at a hyphen.
        let mid_token = screen(
            "› T-2 \"worker\" finished its turn ∙ get_tic\n  ket key=T-2 for state and notes\n\n  \
             ? for shortcuts",
            Some((32, 1)),
        );
        assert!(composer_shows(&mid_token, wake));
        let hyphen = "a well-\n  known wake";
        let at_hyphen = screen(&format!("› {hyphen}"), Some((12, 1)));
        assert!(composer_shows(&at_hyphen, "a well-known wake"));
        let long = "x ".repeat(700);
        let placeholder = screen("› [Pasted Content 1400 chars]", Some((29, 0)));
        assert!(composer_shows(&placeholder, &long));
        assert!(!composer_shows(&placeholder, wake));
        let edited = screen(&format!("› {wake} and also"), Some((11 + wake.len(), 0)));
        assert!(!composer_shows(&edited, wake), "a word added");
        let draft = screen("› half a thought", Some((16, 0)));
        assert!(!composer_shows(&draft, wake));
        assert_eq!(composer_text(&draft).as_deref(), Some("half a thought"));
        // An empty box shows its placeholder with the cursor at its start.
        let empty = screen("› Ask Codex to do anything", Some((2, 0)));
        assert_eq!(composer_text(&empty), None);
        assert!(!composer_shows(&empty, wake));
    }

    /// A Codex 0.171 workspace split (T-1571): `left` rows, padded to the
    /// divider's display cell, the divider, then `right` rows. Wide
    /// characters count two cells.
    fn split(
        left: &[&str],
        right: &[&str],
        divider: usize,
        cursor: Option<(usize, usize)>,
    ) -> InputScreen {
        use unicode_width::UnicodeWidthStr;
        let rows = left.len().max(right.len());
        let lines = (0..rows)
            .map(|i| {
                let l = left.get(i).copied().unwrap_or("");
                let r = right.get(i).copied().unwrap_or("");
                format!("{l}{}{SPLIT_DIVIDER} {r}", " ".repeat(divider - l.width()))
            })
            .collect();
        InputScreen { lines, cursor }
    }

    /// The keyboard is the sidebar's when the cursor stands right of the
    /// divider (T-1493's split row): nothing reads as the seat's box. With
    /// the cursor left of it, the seat's box reads as before, the sidebar's
    /// text cropped away.
    #[test]
    fn a_cursor_right_of_a_settled_divider_is_never_the_seats_box() {
        let side = split(&["› main draft"], &["› side words"], 40, Some((42, 0)));
        assert!(main_view(&side).is_none());
        assert!(!input_ready(&side));
        assert!(!composer_holds_text(&side));
        assert!(!composer_shows(&side, "side words"));
        assert!(!composer_shows(&side, "main draft"));
        assert_eq!(composer_text(&side), None);
        let at = split(&["› main draft"], &["› side words"], 40, Some((40, 0)));
        assert!(!input_ready(&at), "the divider's own cell is not the seat's");

        let main = split(
            &["conversation", "› hello", "", "  ? for shortcuts"],
            &["Side chat", "› side words", "", ""],
            100,
            Some((7, 1)),
        );
        assert!(input_ready(&main));
        assert!(composer_shows(&main, "hello"));
        assert_eq!(composer_text(&main).as_deref(), Some("hello"));
        assert!(!composer_shows(&main, "side words"));
        let shell = split(&["! pwd", "", "  Shell mode"], &["› side", "", ""], 100, Some((5, 0)));
        assert!(shell_box_shows(&shell, "!pwd"), "the shell box keeps its check");
        assert!(!shell_box_shows(
            &split(&["! pwd", "", "  Shell mode"], &["› side", "", ""], 100, Some((104, 0))),
            "!pwd"
        ));
    }

    /// Cells, not characters: a wide character takes two cells and a
    /// combining one none, so the divider and the cursor compare where the
    /// terminal draws them.
    #[test]
    fn the_divider_is_placed_in_display_cells() {
        let wide = split(&["› 日本語の下書き"], &["› side"], 40, Some((19, 0)));
        assert!(input_ready(&wide));
        assert!(composer_shows(&wide, "日本語の下書き"));
        let combining = split(&["› cafe\u{301}"], &["› side"], 40, Some((7, 0)));
        assert!(composer_shows(&combining, "cafe\u{301}"));
        let past = split(&["› 日本語の下書き"], &["› side"], 40, Some((41, 0)));
        assert!(!input_ready(&past));
    }

    /// A divider being dragged moves between rows: no column is shared, the
    /// split cannot be placed, and nothing reads as the box. A `│` on only
    /// some rows (a table in the conversation) is no split.
    #[test]
    fn a_moving_divider_is_unknown_and_a_table_rule_is_no_split() {
        let moving = InputScreen {
            lines: vec![
                format!("› draft{}{SPLIT_DIVIDER} side", " ".repeat(33)),
                format!("{}{SPLIT_DIVIDER} side", " ".repeat(45)),
            ],
            cursor: Some((7, 0)),
        };
        assert!(main_view(&moving).is_none());
        assert!(!input_ready(&moving));
        let table = screen("| a │ b |\n| 1 │ 2 |\n\n› hello\n\n  ? for shortcuts", Some((7, 3)));
        assert!(input_ready(&table));
        assert!(composer_shows(&table, "hello"));
    }

    /// T-1493's fixtures (T-1571): an emoji joined by ZWJ is one cluster of
    /// two cells, so a split at cell 80 still places; and a box's own border
    /// at cell 0 (and its right edge, with nothing drawn past it) is no
    /// divider, so `Do you trust` still reads.
    #[test]
    fn grapheme_widths_and_box_borders_never_misplace_a_split() {
        let zwj = split(
            &["Review \u{1F469}\u{200D}\u{1F4BB} here", "› draft", "", "  ? for shortcuts"],
            &["Side chat", "› side", "", ""],
            80,
            Some((7, 1)),
        );
        assert!(main_view(&zwj).is_some());
        assert!(input_ready(&zwj));
        assert!(composer_shows(&zwj, "draft"));
        let bordered = InputScreen {
            lines: vec![
                "│ Do you trust the contents of this directory?         │".into(),
                "│                                                      │".into(),
                "│ › 1. Yes, continue                                   │".into(),
                "│   2. No, quit                                        │".into(),
            ],
            cursor: None,
        };
        assert!(matches!(main_view(&bordered), Some(std::borrow::Cow::Borrowed(_))));
        assert_eq!(startup_attention(&bordered), Some(mesimon_core::board::Reason::Trust));
    }

    /// T-1571: cropping trims only the ASCII spaces that pad the seat's side
    /// up to the divider; a no-break or ideographic space the seat drew stays.
    #[test]
    fn cropping_keeps_the_seats_own_non_ascii_spaces() {
        let drawn = split(
            &["  $ cat report\u{a0}", "  $ 報告\u{3000}", "› "],
            &["side", "side", "side"],
            80,
            Some((2, 2)),
        );
        let view = main_view(&drawn).unwrap();
        assert_eq!(view.lines[0], "  $ cat report\u{a0}");
        assert_eq!(view.lines[1], "  $ 報告\u{3000}");
        assert_eq!(split_column(&drawn), Some(Some(80)));
        let plain = screen("  $ cat report\u{a0}\n› ", Some((2, 1)));
        assert_eq!(main_view(&plain).unwrap().lines[0], "  $ cat report\u{a0}");
    }

    /// The seat's dialogs, plan footer and startup screens read the seat's
    /// side of a split only.
    #[test]
    fn dialogs_and_startup_screens_read_the_seats_side_only() {
        let side_dialog = split(
            &["› hello", "", "  ? for shortcuts"],
            &["Run it?", "› 1. Yes, proceed"],
            80,
            None,
        );
        assert!(!dialog_shown(&side_dialog), "a numbered row in the sidebar is not the seat's");
        let seat_dialog = split(
            &["Allow command?", "› 1. Yes, proceed", "  2. No"],
            &["Side chat", "› side"],
            80,
            None,
        );
        assert!(dialog_shown(&seat_dialog));
        let side_signin = split(
            &["", "› ", "", "  ? for shortcuts"],
            &["Sign in with ChatGPT", "", "", ""],
            80,
            None,
        );
        assert_eq!(startup_attention(&side_signin), None);
        let footer = split(&["› ", "  Plan mode"], &["Side", ""], 80, Some((2, 0)));
        assert!(plan_mode_shown(&footer));
        let side_footer = split(&["› ", ""], &["Side", "Plan mode"], 80, Some((2, 0)));
        assert!(!plan_mode_shown(&side_footer));
    }

    #[test]
    fn only_the_pasted_shell_line_can_press_enter_in_shell_mode() {
        let shell = screen("› history\n\n! printf 'a  b'\n  && pwd\n\n  Shell mode", Some((8, 3)));
        assert!(shell_box_shows(&shell, "!printf 'a  b' && pwd"));
        assert!(!input_ready(&shell));
        assert!(!steer_holds(&shell, None));
        assert!(!shell_box_shows(&shell, "!printf 'a b' && pwd"));
        assert!(!shell_box_shows(&screen("! pwd", None), "!pwd"));
        assert!(!shell_box_shows(&screen("! pwd\nSearch sessions", Some((4, 1))), "!pwd"));
        let chip = screen("! [Pasted Content 1779 chars]", Some((29, 0)));
        assert!(shell_box_shows(&chip, &format!("!{}", "x".repeat(1779))));
        assert!(!shell_box_shows(&chip, "!pwd"));
        assert!(!shell_box_shows(&screen("! pwd\n  && date", Some((5, 0))), "!pwd"));
        assert!(!shell_box_shows(&screen("› [Pasted Content 4 chars]", Some((26, 0))), "!pwd"));
    }

    /// A steer's Enter (T-872): the live read decides, the sampler's screen
    /// only spares it. No sample after the paste (a slow sampler) still
    /// presses into a box holding the words; a sample showing the box empty
    /// reads nothing live; a dialog at the key is never pressed into.
    #[test]
    fn a_steer_presses_on_the_live_box_and_a_missing_sample_never_costs_the_enter() {
        let held = || screen("› also check the docs", Some((21, 0)));
        let empty = || screen("› Ask Codex to do anything", Some((2, 0)));
        let dialog = || screen("Allow command?\n› 1. Yes\n  2. No", None);
        let reads = std::cell::Cell::new(0);
        let live = |s: InputScreen| {
            let reads = &reads;
            move || {
                reads.set(reads.get() + 1);
                Some(s)
            }
        };
        assert!(steer_presses(None, None, live(held())), "no sample landed: the live box decides");
        assert!(steer_presses(None, Some(&held()), live(held())));
        assert!(
            !steer_presses(None, None, live(dialog())),
            "a dialog raised since is never answered"
        );
        assert!(!steer_presses(None, Some(&held()), live(dialog())));
        assert!(!steer_presses(None, None, || None), "a pane that cannot be read is not pressed");
        assert_eq!(reads.get(), 4);
        assert!(!steer_presses(None, Some(&empty()), live(held())), "the words went");
        assert_eq!(reads.get(), 4, "a fresh sample of an empty box forks nothing");
    }

    /// T-904's Codex seat on 2026-10-22, 24 minutes into a tool call: the
    /// box intact under the turn's status line. Its cursor is the frame's.
    const WORKING: &str = "\
• Ran python3 -B ci/rig.py --only R3
  └ == R3 running

• Working (24m 13s • esc to interrupt)
  └ Tip: Use /keymap to configure keyboard shortcuts.


› Ask Codex to do anything

  T-904-allow-agents-to-interact-with · GPT-6-Astra high · Context 51% used · weekly 96% left
  ? for shortcuts";

    /// Codex 0.163.0's command approval as captured on 2026-10-17 (T-846).
    const APPROVAL: &str = "\
  Would you like to run the following command?

  Environment: local

  Reason: May I write this disposable fixture file?

  $ printf MESIMON_REFUSED_WRITE >
  /private/tmp/msmn-e2e-codex-runtime-apj3xgcw/approval-refused.txt


› 1. Yes, proceed (y)
  2. Yes, and don't ask again for commands that start with `printf
     MESIMON_REFUSED_WRITE > /private/tmp/msmn-e2e-codex-runtime-apj3xgcw/
     approval-refused.txt` (p)
  3. No, and tell Codex what to do differently (esc)

  Press enter to confirm or esc to cancel";

    /// A send-now into a working turn (T-907): a frame read mid-redraw (the
    /// cursor hidden, as measured, or parked on the status line) is neither
    /// the box nor a dialog, and the next read finds the box; a real
    /// approval refuses on its first read, in the dialog's words.
    #[test]
    fn a_redraw_never_reads_as_a_dialog_and_a_real_one_refuses_the_steer() {
        let composer = screen(WORKING, Some((2, 7)));
        assert!(input_ready(&composer) && !dialog_shown(&composer));
        for frame in [screen(WORKING, None), screen(WORKING, Some((36, 3)))] {
            assert!(!input_ready(&frame), "{:?}", frame.cursor);
            assert!(!dialog_shown(&frame), "a redraw is no dialog: {:?}", frame.cursor);
        }
        let approval = screen(APPROVAL, None);
        assert!(!input_ready(&approval) && dialog_shown(&approval));
        let question =
            screen("  Choose fixture color?\n\n  › 1. Blue  Use blue.\n    2. Green", None);
        assert!(dialog_shown(&question));
        // A prompt the person once sent, `› 1. …` in the conversation, is
        // above the box: the box is the last `›` row.
        let history = screen(&format!("› 1. Do the first step\n{WORKING}"), None);
        assert!(!dialog_shown(&history));

        let reads = |frames: Vec<InputScreen>| {
            let mut frames = frames.into_iter();
            let taken = std::cell::Cell::new(0);
            let sight = steer_sight(|i| {
                taken.set(i + 1);
                frames.next().ok_or("no pane")
            });
            (sight, taken.get())
        };
        let redraw = || screen(WORKING, None);
        assert_eq!(
            reads(vec![redraw(), screen(WORKING, Some((2, 7)))]),
            (Ok(SteerSight::Composer), 2),
            "the second read finds the box"
        );
        assert_eq!(reads(vec![redraw(), redraw(), redraw()]), (Ok(SteerSight::Unseen), 3));
        assert_eq!(reads(vec![screen(APPROVAL, None)]), (Ok(SteerSight::Dialog), 1));
        assert_eq!(reads(vec![redraw()]), (Err("no pane"), 2), "a pane that cannot be read");
    }

    #[test]
    fn startup_trust_recognizes_current_and_older_native_dialogs() {
        use mesimon_core::board::Reason;
        // Exact Codex 0.171 `Hooks need review` startup prompt captured on T-1493 / T-1564.
        let hooks_need_review = "\
  Hooks need review
  2 hooks are new or changed.
  Hooks can run outside the sandbox after you trust them.


› 1. Review hooks
  2. Trust all and continue
  3. Continue without trusting (hooks won't run)

  enter confirm · esc skip";
        // Selecting `1. Review hooks` opens the `/hooks` inspector panel before closing to composer.
        let hooks_panel_untrusted = "\
  >_ OpenAI Codex (v0.171.0)
     /repo/worktree

  Hooks
  Lifecycle hooks from config and enabled plugins.

  ⚠ 2 hooks need review before they can run.

  Event                 Installed   Active      Review      Description

› PreToolUse            1           0           1           Before a tool executes
  SessionStart          1           0           1           When a new session starts

  t trust all · enter review · esc close";
        let hooks_panel_trusted = "\
  >_ OpenAI Codex (v0.171.0)
     /repo/worktree

  Hooks
  Lifecycle hooks from config and enabled plugins.

  Event                 Installed   Active      Description

› PreToolUse            1           1           Before a tool executes

  enter details · esc close";
        for dialog in [
            "/repo/worktree\n  Trust this folder?\n› 1. Trust and continue\n  2. Quit",
            "  Trust this folder? Codex can read, edit, and run files here, subject to\n  your permission settings.\n› 1. Trust and continue\n  2. Quit",
            "Do you trust the contents of this directory?\n› 1. Yes, proceed",
            "Hooks need review\n1. Review hooks\n2. Trust all and continue",
            hooks_need_review,
            hooks_panel_untrusted,
            "  Hooks\n  Lifecycle hooks from config and enabled plugins.\n\n  Press t to trust all; esc to close",
        ] {
            assert_eq!(startup_attention(&screen(dialog, None)), Some(Reason::Trust), "{dialog}");
            let composer = format!("{dialog}\n› ");
            assert_eq!(
                startup_attention(&screen(&composer, Some((2, composer.lines().count() - 1)))),
                None,
                "a live composer wins over historical dialog text"
            );
        }
        assert!(hooks_panel(&screen(hooks_panel_untrusted, None)));
        assert!(hooks_panel(&screen(hooks_panel_trusted, None)));
        assert_eq!(
            startup_attention(&screen(hooks_panel_trusted, None)),
            None,
            "an already-trusted /hooks inspector (`esc close`, no pending review) must not enter Trust"
        );
        // Codex 0.171's pre-onboarding `loading` splash places an active cursor on `› Ask Codex…`
        // ~50 ms before `Hooks need review` replaces the screen (T-1564): never ready yet, while
        // the real banner with its working directory OR a quoted startup capture in conversation is.
        let loading = "\n  >_ OpenAI Codex (v0.171.0)\n     loading\n\n› Ask Codex to do anything\n\n  ? for shortcuts";
        assert!(!input_ready(&screen(loading, Some((2, 4)))));
        assert_eq!(startup_attention(&screen(loading, Some((2, 4)))), None);
        let loading_with_mascot = "\n  >_ OpenAI Codex (v0.171.0)\n     loading\n\n     ⣀⣤⣤⣤⣀⣀\n     ⠈⠙⠛⠿⠿⠿⠿⠛⠉\n\n› Ask Codex to do anything\n\n  ? for shortcuts";
        assert!(!input_ready(&screen(loading_with_mascot, Some((2, 7)))));
        let loaded = loading.replace("     loading", "     /repo/worktree");
        assert!(input_ready(&screen(&loaded, Some((2, 4)))));
        let quoted_loading_in_conversation = "\
>_ OpenAI Codex (v0.171.0)
     loading

That was the startup screen.

› Ask Codex to do anything";
        assert!(
            input_ready(&screen(quoted_loading_in_conversation, Some((2, 5)))),
            "quoted startup capture above conversation rows must not disable a ready composer"
        );

        for text in [
            "The question was: Trust this folder?",
            "Trust this folder?\nAn explanation without the native choices",
            "The prompt was: Hooks need review",
            "Hooks need review\nAn explanation without the native choices",
            "The help used to say: Press t to trust all; today the labels differ.",
            "Hooks\nPress t to trust all; esc to close",
            "Select a model\n› 1. Continue",
        ] {
            assert_eq!(startup_attention(&screen(text, None)), None, "{text}");
        }
        assert_eq!(startup_attention(&screen("Sign in with ChatGPT", None)), Some(Reason::Auth));
    }

    #[test]
    fn plan_mode_is_read_off_the_footer_and_nowhere_else() {
        // Codex 0.163's own lines, after `/plan` took and before.
        let on = "› Ask Codex to do anything\n\n  GPT-6.1-Sol medium · /tmp/probe Plan mode\n  ← for agents · ? for shortcuts";
        assert!(plan_mode_shown(&screen(on, Some((2, 0)))));
        let off = "› Ask Codex to do anything\n\n  GPT-6.1-Sol default · /tmp/probe\n  ← for agents · ? for shortcuts";
        assert!(!plan_mode_shown(&screen(off, Some((2, 0)))));
        // The conversation above the box, and the slash menu in it, say nothing.
        let above = "• Model changed to gpt-6.1-sol medium for Plan mode\n› /plan  switch to Plan mode\n› Ask Codex to do anything\n\n  GPT-6.1-Sol default · /tmp/probe";
        assert!(!plan_mode_shown(&screen(above, Some((2, 2)))));
        // Words still in the box: the slash command has not gone yet.
        assert!(!plan_mode_shown(&screen("› /plan\n\n  GPT · /tmp Plan mode", Some((7, 0)))));
        // A dialog hides the cursor: nothing is read.
        assert!(!plan_mode_shown(&screen(on, None)));
    }

    #[test]
    fn plan_modal_is_distinct_from_plan_text_and_native_composer() {
        let modal = screen("Implement this plan?\n› 1. Yes, implement this plan\n  2. Yes, clear context and implement\n  3. No, stay in Plan mode\nPress enter to confirm or esc to go back", None);
        assert!(plan_dialog(&modal));
        assert!(!input_ready(&modal));
        let composer = screen("Implement this plan?\n› 1. Yes, implement this plan\n  3. No, stay in Plan mode\n› Continue planning", Some((2, 3)));
        assert!(!plan_dialog(&composer));
        assert!(input_ready(&composer));
        assert!(!plan_dialog(&screen("The answer is: Implement this plan?", None)));
    }

    /// Codex 0.172.0's own rows (T-1623), captured in a 120×40 pane after a
    /// bracketed paste of `/new`: the slash menu is drawn ABOVE the box, the
    /// box keeps its cursor at the line's end, and the footer under the
    /// status line is gone while the menu is open.
    const NEW_IN_THE_BOX: &str = "\n  >_ OpenAI Codex (v0.172.0)\n     ~/w/T-1623\n\n› /new  start a new chat during a conversation\n\n› /new\n\n  GPT-6.2-Astra medium · T-1623 · Context 100% left\n";
    /// The same pane after that Enter, in a git checkout: `/new` ran, and
    /// asks where the new conversation runs. No cursor is drawn.
    const NEW_WORKTREE_CHOICE: &str = "\n  >_ OpenAI Codex (v0.172.0)\n     ~/w/T-1623\n\n  Where should the new conversation run?\n\n\n› 1. Use current Git worktree  Keep using the current working directory\n  2. Create new Git worktree   Create a separate checkout of this repository in another directory\n\n  enter select · esc back";

    #[test]
    fn a_pasted_slash_command_reads_as_the_box_under_its_menu() {
        let pasted = screen(NEW_IN_THE_BOX, Some((6, 6)));
        assert!(input_ready(&pasted));
        assert!(composer_holds_text(&pasted));
        assert!(composer_shows(&pasted, "/new"), "the box, not the menu row above it");
        assert_eq!(composer_text(&pasted).as_deref(), Some("/new"));
        assert!(!composer_shows(&pasted, "/new now"));
        // A person's second line under the command is not the board's line.
        let drafted = NEW_IN_THE_BOX.replace("› /new\n", "› /new\n  and a person's line\n");
        assert!(!composer_shows(&screen(&drafted, Some((21, 7))), "/new"));
        assert!(!composer_shows(&screen(&drafted, Some((6, 6))), "/new"));
        assert!(!new_worktree_choice(&pasted));
    }

    #[test]
    fn the_new_conversation_s_worktree_choice_is_read_whole() {
        let choice = screen(NEW_WORKTREE_CHOICE, None);
        assert!(new_worktree_choice(&choice));
        assert!(!input_ready(&choice));
        // The second choice selected is the person's.
        let moved = NEW_WORKTREE_CHOICE
            .replace("› 1. Use current", "  1. Use current")
            .replace("  2. Create new", "› 2. Create new");
        assert!(!new_worktree_choice(&screen(&moved, None)));
        // A narrow pane wraps the second description; a third choice is
        // another dialog.
        let wrapped =
            NEW_WORKTREE_CHOICE.replace("in another directory", "in another\n  directory");
        assert!(new_worktree_choice(&screen(&wrapped, None)));
        let third =
            NEW_WORKTREE_CHOICE.replace("another directory\n", "another directory\n  3. Fork\n");
        assert!(!new_worktree_choice(&screen(&third, None)));
        // A composer with the words quoted in the conversation is no dialog.
        let quoted = format!("{NEW_WORKTREE_CHOICE}\n\n› Ask Codex to do anything");
        assert!(!new_worktree_choice(&screen(&quoted, Some((2, 12)))));
        // Another dialog, or the question alone, is not this one.
        let other = NEW_WORKTREE_CHOICE.replace(
            "Where should the new conversation run?",
            "Where should the forked conversation run?",
        );
        assert!(!new_worktree_choice(&screen(&other, None)));
        assert!(!new_worktree_choice(&screen("  Where should the new conversation run?", None)));
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    use mesimon_core::board::{ClaudeMode, CodexApproval, CodexSandbox, ColumnSettings};

    #[test]
    fn inherited_codex_policy_emits_nothing_even_with_claude_plan_mode() {
        let column = ColumnSettings { claude_mode: ClaudeMode::Plan, ..Default::default() };
        assert!(policy_flags(&column).is_empty());
    }

    #[test]
    fn explicit_policies_use_native_config_and_preserve_independence() {
        let mut column = ColumnSettings {
            codex_sandbox: CodexSandbox::ReadOnly,
            codex_approval: CodexApproval::OnRequest,
            ..Default::default()
        };
        assert_eq!(
            policy_flags(&column),
            ["-c", "sandbox_mode=\"read-only\"", "-c", "approval_policy=\"on-request\""]
        );
        column.codex_sandbox = CodexSandbox::WorkspaceWrite;
        column.codex_approval = CodexApproval::Never;
        assert_eq!(
            policy_flags(&column),
            ["-c", "sandbox_mode=\"workspace-write\"", "-c", "approval_policy=\"never\""]
        );
        column.codex_sandbox = CodexSandbox::Inherit;
        assert_eq!(policy_flags(&column), ["-c", "approval_policy=\"never\""]);
    }

    /// T-443: a Codex tier is two config keys; a Claude tier, and a
    /// built-in, are none.
    #[test]
    fn a_codex_tier_is_model_and_reasoning_effort_config() {
        use mesimon_core::board::AgentProvider;
        use mesimon_core::tier::{Effort, Tier};
        let reviewer = Tier {
            id: "A".into(),
            name: "reviewer".into(),
            provider: AgentProvider::Codex,
            model: "gpt-6-astra".into(),
            effort: Effort::High,
            description: String::new(),
        };
        assert_eq!(
            tier_flags(&reviewer),
            ["-c", "model=\"gpt-6-astra\"", "-c", "model_reasoning_effort=\"high\""]
        );
        assert!(tier_flags(&Tier::builtin(AgentProvider::Codex)).is_empty());
        let claude = Tier { provider: AgentProvider::ClaudeCode, ..reviewer };
        assert!(tier_flags(&claude).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-1220: the runtime's last word on a failed start is read off its
    /// log's tail, under whatever the app-server printed before it, and only
    /// its own launch's (generation); a log with no such line, or none at
    /// all, says nothing.
    #[test]
    fn a_launch_death_reads_the_runtime_s_last_word() {
        let root = std::env::temp_dir().join(format!("msmn-cdx-word-{}", std::process::id()));
        let paths = crate::paths::Paths {
            repo_root: "/repo".into(),
            proj16: "fixture".into(),
            rt_dir: root.clone(),
            state_dir: root.join("state"),
            board_dir: "/repo/.mesimon".into(),
        };
        std::fs::create_dir_all(&root).unwrap();
        let id = uuid::Uuid::new_v4();
        assert_eq!(runtime_failure(&paths, id, 7), None, "no log");
        let log = snapshot_path(&paths, id).with_extension("app-server.log");
        let noise = "x".repeat(20_000);
        std::fs::write(&log, format!("{noise}\nlistening\n")).unwrap();
        assert_eq!(runtime_failure(&paths, id, 7), None, "no runtime word");
        let gone = "start Codex app-server: No such file or directory (os error 2)";
        std::fs::write(
            &log,
            format!(
                "{noise}\n{}\n{}\n{}\n",
                failure_line(7, "first"),
                failure_line(7, gone),
                failure_line(6, "an older launch's")
            ),
        )
        .unwrap();
        assert_eq!(runtime_failure(&paths, id, 7).as_deref(), Some(gone), "its own launch's");
        assert_eq!(runtime_failure(&paths, id, 8), None, "a launch that wrote none");
        assert_eq!(runtime_failure(&paths, id, 70), None, "no prefix of another generation");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn runtime_config_from_an_older_daemon_uses_json_heartbeats() {
        let config: RuntimeConfig = serde_json::from_value(serde_json::json!({
            "session": uuid::Uuid::nil(),
            "generation": 1,
            "cwd": "/repo",
            "executable": "codex",
            "upstream_socket": "/tmp/up.sock",
            "proxy_socket": "/tmp/ui.sock",
            "snapshot_path": "/tmp/snapshot.json",
            "preview_path": "/tmp/preview.json",
            "resume": null,
            "config_flags": [],
            "env": []
        }))
        .unwrap();
        assert!(!config.mtime_heartbeat);
    }

    fn snapshot(sequence: u64) -> Snapshot {
        Snapshot {
            session: uuid::Uuid::nil(),
            generation: 1,
            sequence,
            last_tool_ns: Some(0),
            heartbeat_ms: 1_000 * sequence,
            mtime_heartbeat: false,
            thread_id: None,
            thread_before_first_turn: None,
            launch_phase: LaunchPhase::default(),
            turn_id: None,
            state: SessionState::Idle { stop_reason: mesimon_core::board::StopReason::Unknown },
            observation_hold: false,
            history_path: None,
            title: None,
            plan: None,
            plan_key: None,
            request: None,
            stopped: false,
            rate_limits: None,
            rate_limits_at_ms: 0,
            hold: None,
            releases: 0,
            last_release: None,
            turn_number: Some(0),
            steers: 0,
            compactions: 0,
            last_compaction: None,
            compacting: false,
            compaction_completed: false,
            collaboration_mode: None,
            side_work_hold: false,
            has_side_chats: false,
            bound_input: false,
            paired_hand_permit: false,
            receipt: None,
            answer_offer: None,
            resumed_side_parent: None,
        }
    }

    /// T-1886: a plan at the note cap whose every byte JSON escapes is still
    /// a snapshot the daemon reads; one it refused would blind the seat.
    #[test]
    fn a_snapshot_with_the_longest_plan_is_read() {
        let path = std::env::temp_dir().join(format!("msmn-cdx-plan-{}", std::process::id()));
        let plan = "\u{1}".repeat(mesimon_core::board::NOTE_MAX_BYTES);
        write_json(&path, &Snapshot { plan: Some(plan.clone()), ..snapshot(1) }).unwrap();
        let read = read_snapshot(&path).and_then(|(_, _, snapshot)| snapshot);
        std::fs::remove_file(&path).ok();
        assert_eq!(read.and_then(|snapshot| snapshot.plan), Some(plan));
    }

    /// T-688: an unchanged file is reported from the last parse, a rewrite
    /// is read again, and a file that went is `None`.
    #[test]
    fn observer_reparses_only_a_moved_snapshot() {
        let dir = std::env::temp_dir().join(format!("msmn-cdx-observer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cdx.json");
        let id = uuid::Uuid::new_v4();
        write_json(&path, &snapshot(1)).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let ask = spawn_observer(move |s| tx.send(s).is_ok());
        let round = || {
            ask.send(vec![(id, path.clone())]).unwrap();
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().remove(0).1
        };
        assert_eq!(round().map(|s| s.sequence), Some(1));
        // Same bytes, same stamp: the parse is kept.
        assert_eq!(round().map(|s| s.sequence), Some(1));
        // A rewrite of the same length moves the inode: read again.
        write_json(&path, &snapshot(2)).unwrap();
        assert_eq!(round().map(|s| s.sequence), Some(2));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(round(), None);
        write_json(&path, &snapshot(3)).unwrap();
        assert_eq!(round().map(|s| s.sequence), Some(3));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn observer_folds_mtime_without_reparsing_and_preserves_legacy_or_future_heartbeats() {
        use std::io::{Seek, SeekFrom, Write};
        use std::time::{Duration, SystemTime};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cdx.json");
        let id = uuid::Uuid::new_v4();
        let (tx, rx) = std::sync::mpsc::channel();
        let ask = spawn_observer(move |s| tx.send(s).is_ok());
        let round = || {
            ask.send(vec![(id, path.clone())]).unwrap();
            rx.recv_timeout(Duration::from_secs(5)).unwrap().remove(0).1
        };

        // 1. mtime_heartbeat: true reuses the cached parse across set_modified
        // while advancing heartbeat_ms from the file's mtime.
        let mut opted_in = snapshot(1);
        opted_in.mtime_heartbeat = true;
        opted_in.heartbeat_ms = 1_000;
        write_json(&path, &opted_in).unwrap();
        let len = std::fs::metadata(&path).unwrap().len() as usize;
        // Backdate mtime so the cached entry starts stale, then parse once.
        let old_time = SystemTime::now() - Duration::from_secs(30);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        let first = round().unwrap();
        assert!(!first.fresh(mesimon_core::clock::now_ms()));

        // Overwrite bytes in-place with same-length non-JSON and bump mtime:
        // `(dev, ino, len)` stays identical, so a re-parse would return `None`.
        let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        file.write_all(&vec![b'x'; len]).unwrap();
        let touched = SystemTime::now();
        file.set_modified(touched).unwrap();
        drop(file);

        let refreshed = round().expect("cached parse reused without re-opening or re-parsing");
        assert_eq!(refreshed.sequence, 1);
        assert!(refreshed.fresh(mesimon_core::clock::now_ms()));
        assert_eq!(refreshed.heartbeat_ms, mesimon_core::clock::epoch_ms(touched).unwrap());

        // 2. Legacy / synthetic stale snapshot (`mtime_heartbeat: false`) is NOT
        // rescued by a fresh OS mtime.
        let legacy = snapshot(2);
        write_json(&path, &legacy).unwrap();
        let seen_legacy = round().unwrap();
        assert_eq!(seen_legacy.heartbeat_ms, 2_000);
        assert!(!seen_legacy.fresh(mesimon_core::clock::now_ms()));

        // 3. Future heartbeat remains ahead even with mtime_heartbeat: true.
        let mut future = snapshot(3);
        future.mtime_heartbeat = true;
        future.heartbeat_ms = mesimon_core::clock::now_ms() + Snapshot::AHEAD_MS + 5_000;
        write_json(&path, &future).unwrap();
        let seen_future = round().unwrap();
        assert!(seen_future.ahead(mesimon_core::clock::now_ms()));
        assert!(!seen_future.fresh(mesimon_core::clock::now_ms()));
    }

    /// T-1511: both workers and crowned Codex seats keep `hooks.SessionStart`
    /// (`agent-brief`) and `MESIMON_AGENT_BRIEF=1` wired whenever the brief and
    /// tools are on, while `session_is_crowned` tracks live crowning in both
    /// directions (worker -> crowned suppresses `brief::TEXT`; crowned ->
    /// uncrowned restores it on compaction without relaunch).
    #[test]
    fn crowned_codex_seats_suppress_worker_session_start_brief() {
        use crate::hook_settings::HookSet;
        use mesimon_core::board::{
            AgentProvider, AgentTools, ColumnSettings, SessionKind, SessionRecord,
        };
        use mesimon_core::tier::Tier;

        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let mut paths = crate::paths::Paths::for_repo(&repo).unwrap();
        paths.rt_dir = root.path().join("rt");
        paths.state_dir = root.path().join("state");
        std::fs::create_dir_all(paths.hooks_dir()).unwrap();
        let session = uuid::Uuid::from_u128(42);
        let ticket_id = ulid::Ulid::from_parts(1, 9);
        let mut record = SessionRecord::new(
            session,
            SessionKind::Codex,
            ticket_id,
            vec!["codex".into()],
            repo.display().to_string(),
            SessionState::Sleeping,
        );
        record.codex_thread_id = Some("thr_crown".into());

        let inspect = |crowned: bool, brief: bool, resume: bool| -> RuntimeConfig {
            let ctx = LaunchContext {
                paths: &paths,
                cwd: &repo,
                managed_git_worktree: false,
                session,
                tools: AgentTools::Full.into(),
                brief,
                crowned,
                column: ColumnSettings::default(),
                plan: false,
                tier: Tier::builtin(AgentProvider::Codex),
                mod_dir: None,
                road: mesimon_core::road::Road::Hooks,
                hook_set: HookSet::Full,
            };
            let spec = if resume {
                Codex.resume(&ctx, &record).unwrap()
            } else {
                Codex.start(&ctx, &session.to_string()).unwrap()
            };
            let cfg_path = &spec.argv[3];
            let cfg: RuntimeConfig =
                serde_json::from_str(&std::fs::read_to_string(cfg_path).unwrap()).unwrap();
            assert!(cfg.mtime_heartbeat, "the spawning daemon opts in on start and resume");
            cfg
        };

        for resume in [false, true] {
            for crowned in [false, true] {
                let cfg = inspect(crowned, true, resume);
                assert!(
                    cfg.config_flags.iter().any(|f| f.starts_with("hooks.SessionStart=")),
                    "seat (crowned={crowned}, resume={resume}) keeps SessionStart hook wired: {:?}",
                    cfg.config_flags
                );
                assert!(
                    cfg.config_flags.iter().any(|f| f.starts_with("mcp_servers.mesimon=")),
                    "seat keeps MCP server: {:?}",
                    cfg.config_flags
                );
                assert!(cfg.env.contains(&("MESIMON_AGENT_BRIEF".into(), "1".into())));
                // The write gate's state root rides every start and wake
                // (T-1644): a woken pre-update seat picks it up.
                assert!(cfg.env.contains(&(
                    "MESIMON_GATE_ROOT".into(),
                    paths.gate_root().display().to_string()
                )));
            }
            let off = inspect(false, false, resume);
            assert!(!off.config_flags.iter().any(|f| f.starts_with("hooks.SessionStart=")));
            assert!(off.env.contains(&("MESIMON_AGENT_BRIEF".into(), "0".into())));
        }

        // A helper's (T-2033): its own brief word and tool set.
        let ctx = LaunchContext {
            paths: &paths,
            cwd: &repo,
            managed_git_worktree: false,
            session,
            tools: mesimon_core::mcp::ToolSet::Helper,
            brief: true,
            crowned: false,
            column: ColumnSettings::default(),
            plan: false,
            tier: Tier::builtin(AgentProvider::Codex),
            mod_dir: None,
            road: mesimon_core::road::Road::Hooks,
            hook_set: HookSet::Full,
        };
        let spec = Codex.start(&ctx, &session.to_string()).unwrap();
        let cfg: RuntimeConfig =
            serde_json::from_str(&std::fs::read_to_string(&spec.argv[3]).unwrap()).unwrap();
        assert!(cfg.env.contains(&("MESIMON_AGENT_BRIEF".into(), "helper".into())));
        let server =
            cfg.config_flags.iter().find(|f| f.starts_with("mcp_servers.mesimon=")).unwrap();
        assert!(
            server.contains(r#""--tools", "helper""#) || server.contains(r#""--tools","helper""#),
            "{server}"
        );

        // Pre-flush spawn on an already-crowned ticket falls back to `ticket.toml`
        // via `MESIMON_TICKET`, then flips false on live uncrowning.
        let mut board = mesimon_core::board::Board::with_default_columns();
        board.crown = Some(ticket_id);
        let ticket_dir = paths.board_dir.join("board/tickets/T-9");
        std::fs::create_dir_all(&ticket_dir).unwrap();
        crate::store::save_columns(&paths, &board).unwrap();
        std::fs::write(ticket_dir.join("ticket.toml"), format!("id = \"{ticket_id}\"\n")).unwrap();
        assert!(session_is_crowned_with_ticket(
            &paths.board_dir,
            &paths.state_dir,
            session,
            Some("T-9"),
        ));
        board.crown = None;
        crate::store::save_columns(&paths, &board).unwrap();
        assert!(!session_is_crowned_with_ticket(
            &paths.board_dir,
            &paths.state_dir,
            session,
            Some("T-9"),
        ));

        // Live worker -> crowned -> uncrowned transitions with `sessions.json`.
        board.sessions.push(record.clone());
        let other = uuid::Uuid::from_u128(43);
        board.sessions.push(SessionRecord::new(
            other,
            SessionKind::Codex,
            ulid::Ulid::from_parts(1, 10),
            vec!["codex".into()],
            repo.display().to_string(),
            SessionState::Running,
        ));
        crate::store::save_sessions(&paths, &board).unwrap();
        assert!(!session_is_crowned(&paths.board_dir, &paths.state_dir, session));

        // Worker -> crowned: suppresses `brief::TEXT`.
        board.crown = Some(record.ticket);
        crate::store::save_columns(&paths, &board).unwrap();
        assert!(session_is_crowned(&paths.board_dir, &paths.state_dir, session));
        assert!(!session_is_crowned(&paths.board_dir, &paths.state_dir, other));

        // Crowned -> uncrowned: restores `brief::TEXT` without relaunch.
        board.crown = None;
        crate::store::save_columns(&paths, &board).unwrap();
        assert!(!session_is_crowned(&paths.board_dir, &paths.state_dir, session));
    }
}
