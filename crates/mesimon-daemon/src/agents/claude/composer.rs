//! Is Claude Code's composer on screen, and is anything in it? (T-570.)
//!
//! A launch road's words go only into a composer that has painted.
//! `SessionStart` fires during startup, before Claude Code has put the tty in
//! raw mode or asked for bracketed paste, and tmux's `paste-buffer -p`
//! brackets only for an application that asked. A paste that beats that
//! moment goes in as plain bytes: the cooked tty echoes it above the banner,
//! its line discipline keeps 1 KiB of a line, and what survives reaches
//! Claude as keystrokes, where no Enter submits it (T-566, 2026-10-02).
//!
//! tmux has no format for the bracketed-paste mode (it has the cursor, keypad
//! and mouse modes, not that one), so the screen is the signal. The composer
//! measured on Claude Code 2.1 (2026-10-02) is a rule of `─` across the
//! pane, the `❯ ` row holding the input with the cursor after it, and a
//! second rule, with the footer rows under that. Wrapped input sits between
//! the `❯` row and the second rule. A trust or plan dialog's `❯ 1. Yes` row
//! has no rule directly above it, so a dialog never reads as a composer.
//!
//! The footer is not required. Its words change with the box's contents and
//! the person's settings, and the composed spawn's box always holds the
//! typed title, so requiring it would risk a brief that never goes, on a
//! screen whose input loop is already up.
//!
//! In bash mode (T-876) the row's glyph is `!` in place of `❯`: a `!` typed
//! or pasted into the empty box switches the mode, and the row reads
//! `! echo hi` with `! for shell mode` in the footer (measured, 2.1.306).
//! Enter runs the line, the box reads `❯ ` again and the line's echo and
//! output sit above it. That empty box is the only receipt a shell line
//! gets, since no hook fires for one (T-707).
//!
//! agy's box is the same shape (T-1233, measured on agy 1.5.9): a rule, the
//! `> ` row, the rows its input wraps onto (indented two), a rule, and the
//! footer. Its history echoes each prompt as a `> ` row under a shorter
//! rule, so an agy box is read exactly ([`AGY`]): its two rules the same
//! length and every row between them indented.

use mesimon_backend_tmux::InputScreen;
use mesimon_core::text::squeeze;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// What the screen shows of the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Composer {
    /// No composer: still starting, a dialog, or a screen this does not know.
    Absent,
    /// The composer, with nothing typed in it. A placeholder is nothing: it
    /// is drawn where the input starts, with the cursor parked before it.
    Empty,
    /// The composer, holding text.
    Holding,
}

const PROMPT: char = '❯';
/// The row's glyph in bash mode (T-876).
const SHELL: char = '!';

/// Whose box is read: the glyphs its input row opens with, and whether the
/// box must be exact (T-1233): its two rules the same length and every row
/// between the input row and the bottom rule indented two, as agy draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    prompts: &'static [char],
    exact: bool,
}

/// Claude Code's box: `❯`, or `!` in bash mode.
pub const CLAUDE: Shape = Shape { prompts: &[PROMPT, SHELL], exact: false };
/// agy's box (1.5.9+): `>`, read with matching full-width rules.
pub const AGY: Shape = Shape { prompts: &['>'], exact: true };
const RULE: char = '─';
/// The shortest run of `─` read as a rule. Claude draws it across the pane,
/// so anything this short is something else.
pub const RULE_MIN: usize = 8;
/// How far below a box's prompt row its bottom rule is looked for beside a
/// companion (T-1874): the typed words wrap inside the box.
const BOX_REACH: usize = 12;

/// agy 1.5.17's empty-composer mode placeholders (`PromptModel.View`),
/// which `truncateToWidth` clips on narrow panes.
const AGY_PLACEHOLDERS: &[&str] = &[
    "Auto mode: edits & safe commands auto-approved (shift+tab to cycle)",
    "Plan mode: research & plan only (shift+tab to cycle)",
    "Accept-edits mode: file edits auto-approved (shift+tab to cycle)",
    "Best-of-N mode: parallel arms, /model to pick models (shift+tab to cycle)",
];

/// Whether `text` is agy's mode placeholder (whole or width-truncated).
pub fn is_agy_placeholder(text: &str) -> bool {
    let stem = text.trim().trim_end_matches(['…', '.']);
    stem.contains(" mode: ") && AGY_PLACEHOLDERS.iter().any(|p| p.starts_with(stem))
}

/// Whether `line` belongs to agy's `ActiveItemsModel` block between the
/// composer's bottom rule and a third matching rule: `(valid_row, is_item)`.
/// Unfocused rows open `"  ● "`, a focused row opens with a cursor glyph and
/// `" ● "` (`"> ● "`, `"› ● "`, `"▸ ● "`), and >5 items add `"  ↑ N more"` /
/// `"  ↓ N more"`.
pub fn is_agy_active_row(line: &str) -> (bool, bool) {
    if line.starts_with("  ● ") {
        return (true, true);
    }
    let mut chars = line.chars();
    if chars.next().is_some_and(|c| !c.is_whitespace()) && chars.as_str().starts_with(" ● ") {
        return (true, true);
    }
    let overflow = line
        .strip_prefix("  ↑ ")
        .or_else(|| line.strip_prefix("  ↓ "))
        .and_then(|s| s.strip_suffix(" more"))
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    (overflow, false)
}

/// The trailing divider rule under agy's `ActiveItemsModel` rows (timers,
/// crons, background tasks, subagents), when `bottom` is the composer's
/// bottom rule.
pub fn agy_active_items_end<S: AsRef<str>>(lines: &[S], bottom: usize) -> Option<usize> {
    let base_w = lines.get(bottom)?.as_ref().trim().chars().count();
    let under = lines.get(bottom + 1..)?;
    let mut count = 0;
    let mut has_item = false;
    for row in under {
        let (valid, item) = is_agy_active_row(row.as_ref());
        if !valid {
            break;
        }
        count += 1;
        has_item |= item;
    }
    if !has_item {
        return None;
    }
    let end = under.get(count)?.as_ref();
    (is_rule(end) && end.trim().chars().count() == base_w).then_some(bottom + 1 + count)
}

/// Whether an inline agy overlay panel (`/artifact`, `/mcp`, `/tasks`,
/// `/agents`, `/skills`, `/hooks`, `/config`, `/model`, etc.) is open below
/// the composer's bottom rule `bottom`. While open, `ConversationModel`
/// routes keys and bracketed pastes to the panel, never to `PromptModel`.
pub fn agy_panel_under<S: AsRef<str>>(lines: &[S], bottom: usize) -> bool {
    let after = agy_active_items_end(lines, bottom).unwrap_or(bottom);
    lines.get(after + 1..).is_some_and(|footer| {
        footer.iter().any(|l| {
            let t = l.as_ref().trim();
            t.starts_with("Keyboard:")
                || t == "MCP Servers"
                || t.contains("esc Exit")
                || t.contains("esc Done")
                || t.contains("esc Cancel")
        })
    })
}

/// Whether a full-screen agy view (`ArtifactDetailModel`, `TaskDetailModel`,
/// `SubagentDetailModel`, `DiffModel`, `HelpModel`, `/resume`) has replaced
/// the conversation view. Distinct from resize frames and permission/question
/// dialogs, which carry `"esc to cancel"` or `"Do you trust"`.
pub fn agy_fullscreen_view<S: AsRef<str>>(lines: &[S]) -> bool {
    lines.iter().any(|l| {
        let t = l.as_ref().trim();
        t.starts_with("Keyboard:")
            || t.contains("esc Back")
            || t.contains("esc Close")
            || t.contains("esc Exit")
    })
}

/// Claude Code's spinner line while it compacts (2.1.308, T-894):
/// `✻ Compacting conversation… (3s · ↓ 77 tokens)`, drawn above the
/// composer for the whole of a compaction and gone the moment it ends or
/// is interrupted — and an Esc fires no hook and writes no transcript, so
/// this line's absence is the one close an interrupted compaction has.
/// Its words up to the timer's paren, which a quotation of them lacks.
pub const COMPACTING_LINE: &str = "Compacting conversation… (";

/// The spinner's glyphs as 2.1.308 cycles them (`·` `✢` `✳` `✶` `✻` `✽`),
/// and `*` where a terminal draws none of them.
const SPINNER: &[char] = &['·', '✢', '✳', '✶', '✻', '✽', '*'];

/// The most rows the spinner's block may span above the composer: the
/// line wrapped on a narrow pane, and the tip Claude Code hangs under it.
const SPINNER_BLOCK_MAX: usize = 16;

/// The effort indicator's glyphs (`◐ medium · /effort`), hung against the
/// composer's rule: chrome, never the spinner's block, at any width.
const EFFORT: &[char] = &['○', '◔', '◑', '◐', '◕', '●'];

/// Whether `screen` shows a compaction in flight (see `COMPACTING_LINE`),
/// read only where the spinner stands (T-894 review): the nearest block of
/// rows above the composer's top rule, past the blank and right-hung
/// status rows between, never the composer itself and never scrollback
/// above that block. The spinner row is the block's row that starts with
/// a spinner glyph, joined with the rows it wrapped onto (up to a `⎿` tip
/// or the block's end), so a narrow pane that wraps the line still reads
/// as compacting. No composer, no reading: `Absent` is no screen to judge.
pub fn compacting(screen: &InputScreen) -> bool {
    let lines = &screen.lines;
    let Some(top) = composer_top(lines) else { return false };
    let mut row = top;
    // Up past the blank rows and the right-hung status rows (`◐ medium ·
    // /effort` sits against the rule) to the nearest block's last row.
    let bottom = loop {
        if row == 0 {
            return false;
        }
        row -= 1;
        let line = &lines[row];
        let body = line.trim_start();
        let indent = line.len() - body.len();
        if body.is_empty() || indent >= 20 || body.starts_with(EFFORT) {
            continue;
        }
        break row;
    };
    let mut first = bottom;
    while first > 0 && bottom - first + 1 < SPINNER_BLOCK_MAX && !lines[first - 1].trim().is_empty()
    {
        first -= 1;
    }
    (first..=bottom).any(|r| {
        let body = lines[r].trim_start();
        let Some(rest) = body.strip_prefix(SPINNER) else { return false };
        if !rest.starts_with(' ') {
            return false;
        }
        // Whitespace is ignored on both sides (T-894 re-review): a pane
        // wraps at a word or mid-word, and a join cannot tell which.
        let mut joined = squeeze(rest);
        for next in &lines[r + 1..=bottom] {
            if next.trim().starts_with('⎿') {
                break;
            }
            joined.push_str(&squeeze(next));
        }
        joined.starts_with(&squeeze(COMPACTING_LINE))
    })
}

/// Footer hints can span physical rows, even inside a word. A middle dot
/// separates hints, and a new row may also begin a standalone hint.
fn has_interrupt_hint(footer: &[String]) -> bool {
    const HINT: &str = "esctointerrupt";
    footer.join("\n").split('·').any(|hint| {
        let mut remaining = HINT;
        hint.lines().any(|row| {
            let part = squeeze(row);
            remaining =
                remaining.strip_prefix(&part).or_else(|| HINT.strip_prefix(&part)).unwrap_or(HINT);
            remaining.is_empty()
        })
    })
}

/// The submitted bash block immediately above Claude's active composer.
/// The output row can already contain stdout on the very first sample.
pub(crate) fn live_bash_line(screen: &InputScreen) -> Option<String> {
    let lines = &screen.lines;
    const BACKGROUND: &str = "(ctrl+b twice to run in background)";
    let (block, interrupt) = if let Some(box_at) = locate(lines, CLAUDE) {
        let footer = &lines[box_at.row + box_at.wrapped.len() + 2..];
        (&lines[..box_at.row - 1], has_interrupt_hint(footer))
    } else {
        let end = lines.iter().rposition(|l| !l.trim().is_empty())?;
        if lines[end].trim() != BACKGROUND {
            return None;
        }
        (&lines[..=end], false)
    };
    let start = block.iter().rposition(|l| l.starts_with("! "))?;
    let tail = &block[start + 1..];
    let output = tail.iter().position(|l| l.trim_start().starts_with('⎿'))?;
    let stdout = tail[output].trim_start().strip_prefix('⎿')?.trim();
    if stdout.starts_with("(Bash completed")
        || stdout.starts_with("Bash completed")
        || tail[output + 1..].iter().any(|l| !l.trim().is_empty() && !l.starts_with("    "))
    {
        return None;
    }
    let active = interrupt || tail[output + 1..].iter().any(|l| l.trim() == BACKGROUND);
    if !active || tail[..output].iter().any(|row| !row.starts_with("  ")) {
        return None;
    }
    let mut words = block[start][2..].trim().to_string();
    for row in &tail[..output] {
        words.push(' ');
        words.push_str(row.trim());
    }
    Some(words)
}

/// The row of the composer's top rule: the same composer `read` finds.
fn composer_top(lines: &[String]) -> Option<usize> {
    locate(lines, CLAUDE).map(|b| b.row - 1)
}

/// The composer on a screen: its `❯` (or `!`) row, the input after the
/// glyph on it, the rows its input wrapped onto, and the column the glyph
/// is drawn at.
struct Located<'a> {
    row: usize,
    rest: &'a str,
    wrapped: Vec<&'a str>,
    indent: usize,
}

/// Whether `rule_row` closes an agy `>` composer directly above it, meaning a
/// `"> ● …"` row immediately under `rule_row` is a focused `ActiveItemsModel`
/// entry rather than the composer itself.
pub fn has_agy_composer_ending_at<S: AsRef<str>>(lines: &[S], rule_row: usize) -> bool {
    let Some(bottom_rule) = lines.get(rule_row).map(AsRef::as_ref) else { return false };
    if !is_rule(bottom_rule) || rule_row < 2 {
        return false;
    }
    let want_w = bottom_rule.trim().chars().count();
    let floor = rule_row.saturating_sub(12);
    (floor.max(1)..rule_row).rev().any(|p| {
        let prompt = lines[p].as_ref();
        let top = lines[p - 1].as_ref();
        prompt.trim_start().starts_with('>')
            && is_rule(top)
            && top.trim().chars().count() == want_w
            && !(p + 1..rule_row).any(|j| lines[j].as_ref().trim_start().starts_with(['▸', '●']))
    })
}

/// The bottom-most `❯` (or, in bash mode, `!`) row with a rule directly
/// above it and a rule somewhere below it; for an exact shape, a bottom rule
/// as long as the top one.
fn locate<'a>(lines: &'a [String], shape: Shape) -> Option<Located<'a>> {
    for (row, line) in lines.iter().enumerate().rev() {
        let body = line.trim_start();
        let Some(rest) = body.strip_prefix(shape.prompts) else {
            continue;
        };
        if row == 0 || !is_rule(&lines[row - 1]) {
            continue;
        }
        let Some(bottom) = lines[row + 1..].iter().position(|l| is_rule(l)) else { continue };
        let wrapped = &lines[row + 1..row + 1 + bottom];
        if shape.exact {
            let width = |l: &str| l.trim().chars().count();
            if wrapped.len() >= 12
                || width(&lines[row - 1]) != width(&lines[row + 1 + bottom])
                || wrapped.iter().any(|l| l.trim_start().starts_with(['▸', '●']))
                || (is_agy_active_row(line).0 && has_agy_composer_ending_at(lines, row - 1))
            {
                continue;
            }
        }
        let wrapped = wrapped.iter().map(String::as_str).collect();
        return Some(Located { row, rest, wrapped, indent: line.len() - body.len() });
    }
    // No box as above: Claude Code's beside its companion, the art no
    // input (T-1874).
    if shape.exact {
        return None;
    }
    let (_, row, bottom, cols) = companion_box(lines)?;
    let line = &lines[row];
    let body = line.trim_start();
    let indent = line.len() - body.len();
    let rest = body.strip_prefix(shape.prompts)?;
    let rest = within(rest, cols.saturating_sub(line[..indent].width() + 1));
    let wrapped = lines[row + 1..bottom].iter().map(|l| within(l, cols)).collect();
    Some(Located { row, rest, wrapped, indent })
}

/// A composer rule: a run of at least `RULE_MIN` `─`, spaces trimmed. The
/// TUI's live window finds the composer by the same rule.
///
/// A named session's top rule carries its name at the right (T-1187,
/// `claude -n 'hello world'` on 2.1.322): the run, a space, the name, a
/// space, and `─` to the edge.
pub fn is_rule(line: &str) -> bool {
    let line = line.trim();
    let run = line.chars().take_while(|&c| c == RULE).count();
    if run < RULE_MIN {
        return false;
    }
    let rest = &line[run * RULE.len_utf8()..];
    if rest.is_empty() {
        return true;
    }
    let name = rest.trim_end_matches(RULE);
    name.len() < rest.len()
        && name.starts_with(' ')
        && name.ends_with(' ')
        && !name.trim().is_empty()
}

/// A box rule with Claude Code's companion past it (`/buddy`, T-1874,
/// 2.1.347): from the row's first column a rule (`is_rule`, a name and
/// all), then two spaces or more, then art that neither starts nor ends
/// with `─`. The columns the rule spans; `None` for any other row,
/// a rule to the edge included.
pub fn companion_rule(line: &str) -> Option<usize> {
    let line = line.trim_end();
    if !line.starts_with(RULE) {
        return None;
    }
    // The art is what follows the row's last gap of two spaces or more.
    let gap = line.rfind("  ")?;
    let own = line[..gap].trim_end_matches(' ');
    let art = &line[gap + 2..];
    if art.is_empty() || art.starts_with([RULE, ' ']) || art.ends_with(RULE) || !is_rule(own) {
        return None;
    }
    // A name set off by one space, so a rule ending in `─` alone.
    own.ends_with(RULE).then(|| own.width())
}

/// Claude Code's box beside its companion (T-1874): a `❯` (or `!`) row
/// under a `companion_rule` and over another of the same width within
/// `BOX_REACH`, the art past both. Its top rule, prompt row, bottom rule
/// and the box's columns. Only both rules ending at one column with art
/// past them is read as a companion: a draft is never wider than the box
/// and a session's name ends in `─`.
pub fn companion_box<S: AsRef<str>>(lines: &[S]) -> Option<(usize, usize, usize, usize)> {
    (1..lines.len()).rev().find_map(|p| {
        let row = lines[p].as_ref().trim_start();
        if !row.starts_with([PROMPT, SHELL]) {
            return None;
        }
        let cols = companion_rule(lines[p - 1].as_ref())?;
        let bottom = (p + 1..(p + BOX_REACH).min(lines.len()))
            .find(|&j| companion_rule(lines[j].as_ref()) == Some(cols))?;
        Some((p - 1, p, bottom, cols))
    })
}

/// `line` cut to its first `cols` columns: a box row without the companion
/// beside the box (`companion_box`).
fn within(line: &str, cols: usize) -> &str {
    let mut used = 0;
    for (i, c) in line.char_indices() {
        used += c.width().unwrap_or(0);
        if used > cols {
            return &line[..i];
        }
    }
    line
}

/// Read the composer off a captured screen: the bottom-most `❯` (or, in
/// bash mode, `!`) row with a rule directly above it and a rule somewhere
/// below it.
pub fn read(screen: &InputScreen) -> Composer {
    read_as(CLAUDE, screen)
}

/// [`read`] for a harness's own box shape (T-1233).
pub fn read_as(shape: Shape, screen: &InputScreen) -> Composer {
    let Some(b) = locate(&screen.lines, shape) else { return Composer::Absent };
    if shape == AGY && agy_panel_under(&screen.lines, b.row + b.wrapped.len() + 1) {
        return Composer::Absent;
    }
    classify_as(shape, screen, &b)
}

/// The insertion point must also belong to the empty box. While a panel
/// repaints, the rules can remain visible with the cursor elsewhere.
pub fn agy_input_active(screen: &InputScreen) -> bool {
    // A long pasted line can soft-wrap at the terminal edge without the
    // provider's two-space indent. Its cursor must still be between the
    // original matching rules when Enter is admitted.
    let Some(b) = locate(&screen.lines, Shape { exact: false, ..AGY }) else { return false };
    let bottom = b.row + b.wrapped.len() + 1;
    !agy_panel_under(&screen.lines, bottom)
        && screen.lines[b.row - 1].trim() == screen.lines[bottom].trim()
        && screen.cursor.is_some_and(|(_, row)| (b.row..bottom).contains(&row))
}

pub fn empty_agy_input(screen: &InputScreen) -> bool {
    let Some(b) = locate(&screen.lines, AGY) else { return false };
    let bottom = b.row + b.wrapped.len() + 1;
    if agy_panel_under(&screen.lines, bottom)
        || screen.lines[b.row - 1].trim() != screen.lines[bottom].trim()
    {
        return false;
    }
    let cursor_ready = screen.cursor == Some((b.indent + 2, b.row))
        || (screen.cursor.is_none() && agy_active_items_end(&screen.lines, bottom).is_some());
    cursor_ready
        && classify_as(AGY, screen, &b) == Composer::Empty
        && (b.rest.trim().is_empty() || is_agy_placeholder(b.rest))
}

pub(crate) fn agy_composer_bounds(screen: &InputScreen) -> Option<(usize, usize)> {
    let b = locate(&screen.lines, AGY)?;
    Some((b.row - 1, b.row + b.wrapped.len() + 1))
}

/// A working agy accepts Enter into its own queue, even with an empty
/// composer. Read the idle footer past any `ActiveItemsModel` block.
pub fn agy_idle_footer(screen: &InputScreen) -> bool {
    let Some(b) = locate(&screen.lines, AGY) else { return false };
    let bottom = b.row + b.wrapped.len() + 1;
    if agy_panel_under(&screen.lines, bottom) {
        return false;
    }
    let after = agy_active_items_end(&screen.lines, bottom).unwrap_or(bottom);
    let Some(footer) = screen.lines.get(after + 1..) else { return false };
    if footer.iter().any(|line| {
        let t = line.trim();
        t.starts_with("esc to cancel")
            || t.starts_with("Press up to edit queued messages")
            || t.contains("send immediately")
            || t.starts_with("Sending to agent")
            || t.starts_with("Sends once the cancel finishes")
    }) {
        return false;
    }
    footer.iter().any(|line| {
        let line = line.trim();
        let mut words = line.split_whitespace();
        (words.next() == Some("?")
            && words.next() == Some("for")
            && words.next() == Some("shortcuts"))
            || ["auto · ", "plan · ", "agent · ", "accept-edits · ", "best-of-n · "]
                .iter()
                .any(|mode| line.contains(mode))
            // agy 1.5.18 can show only its compact path, branch and model
            // status after a menu closes. Busy indicators still veto it.
            // A narrow pane cuts that line from the left (`…ss-verbose |
            // ⎇ …`, T-1593's pane), which is the same status (T-1609).
            || ((line.starts_with('/') || line.starts_with("~/") || line.starts_with('…'))
                && line.split_once(" | ⎇ ").is_some_and(|(_, rest)| rest.contains(" | ")))
    })
}

/// What the located composer `b` holds.
fn classify_as(shape: Shape, screen: &InputScreen, b: &Located) -> Composer {
    let wrapped_text = b.wrapped.iter().any(|l| !l.trim().is_empty());
    if b.rest.trim().is_empty() && !wrapped_text {
        return Composer::Empty;
    }
    // The input starts after `❯ ` (both one cell). A cursor parked there
    // with nothing wrapped below is sitting in front of a placeholder.
    // On agy (`>`), only known mode placeholders qualify — a user who typed
    // a draft and pressed Home (`cursor == (indent + 2, row)`) is holding text.
    if !wrapped_text
        && screen.cursor == Some((b.indent + 2, b.row))
        && (shape != AGY || is_agy_placeholder(b.rest))
    {
        return Composer::Empty;
    }
    // Focusing `ActiveItemsModel` hides agy's cursor while leaving the mode
    // placeholder drawn on the empty prompt row.
    if shape == AGY && !wrapped_text && screen.cursor.is_none() && is_agy_placeholder(b.rest) {
        return Composer::Empty;
    }
    Composer::Holding
}

/// Whether the composer holds `words` and nothing else (T-987): the title
/// the composed spawn typed, which the box shows trimmed and may wrap.
/// Whitespace is ignored on both sides, as a wrap's join cannot say where
/// a space was.
pub fn holds_only(screen: &InputScreen, words: &str) -> bool {
    holds_only_as(CLAUDE, screen, words)
}

/// [`holds_only`] for a harness's own box shape (T-1233).
pub fn holds_only_as(shape: Shape, screen: &InputScreen, words: &str) -> bool {
    held_as(shape, screen).is_some_and(|held| {
        let want = squeeze(words);
        !want.is_empty() && held == want
    })
}

/// Whether the composer's text begins with `words` (T-1588): the board's
/// paste still in agy's box, alone or with a person's lines after it.
/// Whitespace is ignored as in [`holds_only_as`].
pub fn leads_with_as(shape: Shape, screen: &InputScreen, words: &str) -> bool {
    held_as(shape, screen).is_some_and(|held| {
        let want = squeeze(words);
        !want.is_empty() && held.starts_with(&want)
    })
}

/// agy's footer under a box whose Enter queued its words behind a running
/// turn: the box reads empty and the words are still to run.
pub fn agy_queued(screen: &InputScreen) -> bool {
    screen.lines.iter().any(|line| line.trim().starts_with("Press up to edit queued messages"))
}

/// What a holding composer holds, whitespace squeezed out.
fn held_as(shape: Shape, screen: &InputScreen) -> Option<String> {
    let b = locate(&screen.lines, shape)?;
    if shape == AGY && agy_panel_under(&screen.lines, b.row + b.wrapped.len() + 1) {
        return None;
    }
    if classify_as(shape, screen, &b) != Composer::Holding {
        return None;
    }
    Some(std::iter::once(b.rest).chain(b.wrapped.iter().copied()).map(squeeze).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(s: &str, cursor: Option<(usize, usize)>) -> InputScreen {
        InputScreen { lines: s.lines().map(str::to_string).collect(), cursor }
    }

    /// The pane as captured mid-`/compact` on 2.1.308 (T-894), 140 columns:
    /// the spinner, the tip under it, a blank, the effort row hung against
    /// the rule, then the composer.
    fn compacting_pane(spinner: &[&str], input: &str) -> InputScreen {
        let mut rows = vec![
            "❯ say the single word hello".to_string(),
            "⏺ hello".to_string(),
            String::new(),
            "❯ /compact".to_string(),
        ];
        rows.extend(spinner.iter().map(|s| s.to_string()));
        rows.push(
            "  ⎿  Tip: Use /permissions to pre-approve and pre-deny bash, edit, and MCP tools"
                .into(),
        );
        rows.push(String::new());
        rows.push(format!("{}◐ medium · /effort", " ".repeat(100)));
        rows.push(RULE_ROW.to_string());
        rows.push(format!("❯ {input}"));
        rows.push(RULE_ROW.to_string());
        rows.push("  ⏵⏵ auto mode on (shift+tab to cycle)".to_string());
        InputScreen { lines: rows, cursor: None }
    }

    /// Claude Code 2.1.308's line for the whole of a compaction (T-894),
    /// every glyph it cycles, and the pane after an Esc out of it: the line
    /// gone and `/compact` back in the box.
    #[test]
    fn a_compaction_reads_off_its_spinner_line() {
        for glyph in ["·", "✢", "✳", "✶", "✻", "✽"] {
            let line = format!("{glyph} Compacting conversation… (3s · ↓ 77 tokens)");
            let during = compacting_pane(&[&line], "");
            assert!(compacting(&during), "{glyph}");
            assert_eq!(read(&during), Composer::Empty);
        }
        let after_esc = screen(
            &format!(
                "✻ Cogitated for 1s\n{RULE_ROW}\n❯ /compact  <optional custom summarization instructions>\n{RULE_ROW}"
            ),
            None,
        );
        assert!(!compacting(&after_esc));
        assert_eq!(read(&after_esc), Composer::Holding, "an Esc puts `/compact` back");
    }

    /// A narrow pane wraps the spinner line across rows (T-894 review: at
    /// ~20 columns the phrase never stood on one row, and two samples later
    /// a running compaction read as over). The rows it wrapped onto are
    /// joined, the effort row is chrome at any width.
    #[test]
    fn a_wrapped_spinner_line_still_reads_as_compacting() {
        let rule = "────────────────────";
        let narrow = screen(
            &format!(
                "❯ /compact\n✻ Compacting\n  conversation… (3s\n  · ↓ 77 tokens)\n  ⎿  Tip: Use\n     /permissions to\n     pre-approve\n\n ◐ medium · /effort\n{rule}\n❯ \n{rule}"
            ),
            None,
        );
        assert!(compacting(&narrow));
        // A wrap mid-word reads as the phrase too (T-894 re-review: a join
        // with a space between read `conver sation`, and a running
        // compaction closed on a narrow pane).
        let mid_word =
            screen(&format!("✻ Compacting conver\n  sation… (0s)\n\n{rule}\n❯ \n{rule}"), None);
        assert!(compacting(&mid_word), "a word split mid-way is still the phrase");
        let mid_word_twice = screen(
            &format!("✶ Compac\nting conversa\ntion… (4s · ↓ 9\n tokens)\n{rule}\n❯ \n{rule}"),
            None,
        );
        assert!(compacting(&mid_word_twice));
        let at_words =
            screen(&format!("✽ Compacting\n  conversation…\n  (12s)\n{rule}\n❯ \n{rule}"), None);
        assert!(compacting(&at_words), "a wrap at a word boundary");
        let other =
            screen(&format!("✻ Compacting conver\n  ted files (0s)\n{rule}\n❯ \n{rule}"), None);
        assert!(!compacting(&other), "other words that wrap the same way are not it");
    }

    /// The phrase anywhere but the spinner's place is ordinary text (T-894
    /// review): `/compact` restored after an Esc with instructions that say
    /// it, a reply that quotes it, scrollback above the nearest block. Only
    /// the block nearest above the composer's rule, led by a spinner glyph,
    /// is read; with no composer, nothing is.
    #[test]
    fn the_phrase_in_ordinary_text_is_not_the_spinner() {
        let restored =
            compacting_pane(&[], "/compact keep the Compacting conversation… (3s) notes");
        assert!(!compacting(&restored), "the composer is never read");
        let quoted_reply = compacting_pane(
            &["⏺ Claude Code shows \"✻ Compacting conversation… (3s)\" while it works."],
            "",
        );
        assert!(!compacting(&quoted_reply), "a reply is not the spinner");
        let scrollback = screen(
            &format!(
                "✻ Compacting conversation… (3s · ↓ 77 tokens)\n\n⏺ done\n\n✻ Cogitated for 2s\n{RULE_ROW}\n❯ \n{RULE_ROW}"
            ),
            None,
        );
        assert!(!compacting(&scrollback), "scrollback above the nearest block");
        let no_composer =
            screen("✻ Compacting conversation… (3s)\n Do you trust this folder?", None);
        assert!(!compacting(&no_composer));
    }

    const RULE_ROW: &str =
        "────────────────────────────────────────────────────────────────────────────────";

    /// The composer as tmux captured a live Claude Code 2.1 pane, 80 columns.
    fn composer(input: &str, below: &[&str]) -> String {
        let mut rows = vec![
            "⏺ Capturing my own Claude pane's composer rows".to_string(),
            String::new(),
            "✻ Composing… (1m 5s · ↓ 4.6k tokens)".to_string(),
            String::new(),
            RULE_ROW.to_string(),
            format!("❯ {input}"),
        ];
        rows.extend(below.iter().map(|s| s.to_string()));
        rows.push(RULE_ROW.to_string());
        rows.push("  ~/.local/state/mesimon/c2c1bfcc36ead923/worktrees/T-570".to_string());
        rows.push("  ⏵⏵ auto mode on (shift+tab to cycle)".to_string());
        rows.join("\n")
    }

    #[test]
    fn an_empty_composer_is_ready() {
        assert_eq!(read(&screen(&composer("", &[]), Some((2, 5)))), Composer::Empty);
        // Hidden cursor, and a composer with no footer at all.
        let bare = format!("{RULE_ROW}\n❯ \n{RULE_ROW}");
        assert_eq!(read(&screen(&bare, None)), Composer::Empty);
    }

    /// T-987: the composed spawn's title is the board's own; the title with
    /// a person's draft after it, a draft alone, or no text is not. Measured
    /// on 2.1.310: the box shows the typed `held seat ` trimmed, cursor after.
    #[test]
    fn the_box_holds_only_the_typed_title() {
        let title = screen(&composer("held seat", &[]), Some((11, 5)));
        assert!(holds_only(&title, "held seat "));
        // A long title typed at spawn, wrapped by 2.1.310 on 60 columns.
        let long = "Measure: a launch's parked words are pasted into a composer that holds a \
                    person's typed draft, and one Enter sends both";
        let rule = "─".repeat(60);
        let wrapped = format!(
            "                                        ◐ medium · /effort\n{rule}\n\
             ❯ Measure: a launch's parked words are pasted into a\n\
             \x20 composer that holds a person's typed draft, and one\n\
             \x20 Enter sends both\n{rule}\n  ⏵⏵ auto mode on (shift+tab to cycle)"
        );
        assert!(holds_only(&screen(&wrapped, Some((18, 3))), long));
        assert!(!holds_only(&screen(&wrapped, Some((18, 3))), "Measure: a launch's"));
        let draft = screen(&composer("held seat and a person's words", &[]), Some((32, 5)));
        assert!(!holds_only(&draft, "held seat"));
        assert!(!holds_only(&screen(&composer("person", &[]), Some((8, 5))), "held seat"));
        assert!(!holds_only(&screen(&composer("", &[]), Some((2, 5))), "held seat"));
        assert!(!holds_only(&screen("no composer here", None), "no composer here"));
    }

    /// T-1187: a named session's top rule carries the name (2.1.322,
    /// `claude -n 'hello world'`, captured at 100 columns); its box is read
    /// as any other's. A rule with words that do not end in `─` is not one.
    #[test]
    fn a_named_sessions_box_is_read() {
        let named = format!("{} hello world ─", "─".repeat(85));
        assert!(is_rule(&named));
        let box_of = |top: &str, input: &str| format!("{top}\n❯ {input}\n{RULE_ROW}");
        assert_eq!(read(&screen(&box_of(&named, ""), None)), Composer::Empty);
        let typed = screen(&box_of(&named, "held seat"), Some((11, 1)));
        assert_eq!(read(&typed), Composer::Holding);
        assert!(holds_only(&typed, "held seat"));
        for not in [
            format!("{} hello world", "─".repeat(85)),
            format!("{}hello world ─", "─".repeat(85)),
            format!("{}  ─", "─".repeat(85)),
            "─── hello world ─".to_string(),
        ] {
            assert!(!is_rule(&not), "{not}");
        }
    }

    /// T-1874: Claude Code's companion (`/buddy`, 2.1.347, the crown's pane
    /// at 151 columns) stands at the box's right, the rules stopping short
    /// with its art past them, its inner spaces no-break ones. The box is
    /// read as any other's, the duck no words in it.
    fn buddy_pane(input: &str) -> String {
        let rule = "─".repeat(137);
        let prompt = format!("❯\u{a0}{input}");
        let pad = " ".repeat(140usize.saturating_sub(prompt.chars().count()));
        format!(
            "{}[___]\n{rule}     __\n{prompt}{pad}<(◉\u{a0})___\n{rule}    (\u{a0}\u{a0}._>\n  ⏵⏵ auto mode on{}\u{a0}duck\u{a0}",
            " ".repeat(145),
            " ".repeat(120),
        )
    }

    #[test]
    fn a_box_beside_the_companion_is_read_without_it() {
        let rule = "─".repeat(137);
        assert_eq!(companion_rule(&format!("{rule}     __")), Some(137));
        assert_eq!(companion_rule(&format!("{rule} foo  bar ──   __")), Some(149));
        assert_eq!(read(&screen(&buddy_pane(""), Some((2, 2)))), Composer::Empty);
        let placeholder = screen(&buddy_pane("Summarise what changed today"), Some((2, 2)));
        assert_eq!(read(&placeholder), Composer::Empty);
        let typed = screen(&buddy_pane("held seat"), Some((11, 2)));
        assert_eq!(read(&typed), Composer::Holding);
        assert!(holds_only(&typed, "held seat"));
        // No companion rule: a rule to the edge, art starting or ending in
        // `─`, a name that does not end in `─`, a row not at the edge.
        for not in [
            rule.clone(),
            format!("{rule}  ─"),
            format!("{rule}  ──── x"),
            format!("{rule}  x ─"),
            format!("{rule} x   __"),
            format!("  {rule}   __"),
        ] {
            assert_eq!(companion_rule(&not), None, "{not}");
        }
    }

    /// T-1874 round 1: a pane with no companion reads as before the
    /// companion read. A session named with two spaces is still a named
    /// session's box (`claude -n 'foo  bar'`), and a draft line of `─`, two
    /// spaces and words neither closes the box nor cuts the draft.
    #[test]
    fn a_pane_without_a_companion_reads_as_before() {
        let named = format!("{} foo  bar ─", "─".repeat(70));
        let box_of = |top: &str, input: &str| format!("{top}\n❯ {input}\n{RULE_ROW}");
        assert_eq!(read(&screen(&box_of(&named, ""), None)), Composer::Empty);
        let typed = screen(&box_of(&named, "held seat"), Some((11, 1)));
        assert!(holds_only(&typed, "held seat"));
        let rule = "─".repeat(80);
        let total = format!("{}  Total: 42", "─".repeat(10));
        let draft =
            screen(&format!("{rule}\n❯ Explain this header:\n{total}\n{rule}"), Some((22, 2)));
        assert_eq!(read(&draft), Composer::Holding);
        assert!(holds_only(&draft, &format!("Explain this header: {total}")));
        // Beside a companion, a draft line like it is no bottom rule either.
        let pane = buddy_pane("Explain this header:");
        let mut lines: Vec<String> = pane.lines().map(str::to_string).collect();
        lines.insert(3, total.clone());
        let held = InputScreen { lines, cursor: Some((5, 3)) };
        assert!(holds_only(&held, &format!("Explain this header: {total}")));
    }

    #[test]
    fn typed_or_wrapped_text_is_held() {
        let typed = composer("crown). The crown guessed", &[]);
        assert_eq!(read(&screen(&typed, Some((27, 5)))), Composer::Holding);
        let wrapped = composer("first line of a long paste that", &["  wrapped onto the next row"]);
        assert_eq!(read(&screen(&wrapped, Some((28, 6)))), Composer::Holding);
        // Cursor unknown: the text is all there is to go on.
        assert_eq!(read(&screen(&typed, None)), Composer::Holding);
    }

    #[test]
    fn a_placeholder_in_front_of_the_cursor_is_empty() {
        let hint = composer("Try \"write a test for <filepath>\"", &[]);
        assert_eq!(read(&screen(&hint, Some((2, 5)))), Composer::Empty);
        // The same words with the cursor after them were typed.
        assert_eq!(read(&screen(&hint, Some((36, 5)))), Composer::Holding);
    }

    #[test]
    fn startup_and_dialogs_are_not_a_composer() {
        // The brief echoed by a cooked tty above the banner, no composer yet.
        let echoed = "A spawn's brief can beat Claude Code's raw mode\n\nFound by the crown\n";
        assert_eq!(read(&screen(echoed, Some((0, 3)))), Composer::Absent);
        assert_eq!(read(&screen("", None)), Composer::Absent);
        let trust = format!(
            "{RULE_ROW}\n Do you trust the files in this folder?\n\n ❯ 1. Yes, I trust this folder\n   2. No, exit\n\n Enter to confirm · Esc to exit"
        );
        assert_eq!(read(&screen(&trust, None)), Composer::Absent);
        let plan = " Would you like to proceed?\n\n ❯ 1. Yes, and use auto mode\n   2. Yes, manually approve edits\n   3. No, keep planning\n   4. Tell Claude what to change";
        assert_eq!(read(&screen(plan, None)), Composer::Absent);
        // A question (2.1.287's capture), the cursor on each row: on `Chat
        // about this` its `❯` sits under a rule, with none below it (T-957).
        for at in ["  1. Okta", "  3. Type something.", "  4. Chat about this"] {
            let question = format!(
                " ☐ Auth\nWhich auth provider?\n  1. Okta\n  2. Auth0\n  3. Type something.\n\
                 {RULE_ROW}\n  4. Chat about this\nEnter to select · ↑/↓ to navigate · Esc to cancel"
            )
            .replacen(at, &at.replacen("  ", "❯ ", 1), 1);
            assert_eq!(read(&screen(&question, None)), Composer::Absent, "{question}");
        }
        // A permission dialog, from its rows as Claude Code draws them (not
        // a capture): its frame's rule, then text above the `❯` row.
        let permission = format!(
            "{RULE_ROW}\n Bash command\n\n   rm -rf build\n\n Do you want to proceed?\n ❯ 1. Yes\n   \
             2. Yes, and don't ask again for rm commands\n   3. No, and tell Claude what to do \
             differently (esc)"
        );
        assert_eq!(read(&screen(&permission, None)), Composer::Absent);
        // Half painted: the top rule and the prompt, no bottom rule yet.
        let half = format!("{RULE_ROW}\n❯ ");
        assert_eq!(read(&screen(&half, None)), Composer::Absent);
        // A short dash run is not the composer's rule.
        assert_eq!(read(&screen("───\n❯ \n───", None)), Composer::Absent);
    }

    /// T-876: the box in bash mode, as 2.1.306 draws it after a `!` paste.
    #[test]
    fn a_box_in_bash_mode_is_the_composer() {
        let shell = composer("", &[]).replace("❯ ", "! echo mesimon-876-a");
        assert_eq!(read(&screen(&shell, Some((20, 5)))), Composer::Holding);
        // A long line is a paste chip in the box, still held.
        let chip = composer("", &[]).replace("❯ ", "! [Pasted text #1]");
        assert_eq!(read(&screen(&chip, Some((18, 5)))), Composer::Holding);
        // The mode entered and nothing typed yet.
        let bare = composer("", &[]).replace("❯ ", "! ");
        assert_eq!(read(&screen(&bare, Some((2, 5)))), Composer::Empty);
        // Run: the box reads `❯ ` again, the line's echo above it is not a box.
        let ran =
            format!("! echo mesimon-876-a\n  ⎿  mesimon-876-a\n⏺ echo ran.\n{}", composer("", &[]));
        assert_eq!(read(&screen(&ran, Some((2, 8)))), Composer::Empty);
    }

    /// agy 1.5.9's screens as tmux captured them at 120 columns (T-1233):
    /// at rest under a startup notice, with the mode's placeholder and the
    /// cursor before it; holding a two-line paste; after a turn, its prompt
    /// echoed under a shorter rule; mid-turn, a queued message above.
    #[test]
    fn agy_s_box_is_read_exactly() {
        let rule = "─".repeat(120);
        let short = "─".repeat(60);
        let footer = format!("? for shortcuts{}auto · Gemini 3.8 Flash · high", " ".repeat(75));
        let rest = format!(
            " ┃ Changes to third-party model access\n ┃ esc to dismiss\n{rule}\n> Auto mode: edits & \
             safe commands auto-approved (shift+tab to cycle)\n{rule}\n{footer}"
        );
        assert_eq!(read_as(AGY, &screen(&rest, Some((2, 3)))), Composer::Empty);
        assert_eq!(read_as(AGY, &screen(&rest, Some((40, 3)))), Composer::Holding);
        // A user draft with cursor moved to column 0 (Home) must still read as Holding.
        let home_draft = format!("{rule}\n> private draft\n{rule}\n{footer}");
        assert_eq!(read_as(AGY, &screen(&home_draft, Some((2, 1)))), Composer::Holding);
        let bare = format!("{rule}\n>\n{rule}\n{footer}");
        assert_eq!(read_as(AGY, &screen(&bare, Some((2, 1)))), Composer::Empty);
        assert!(agy_idle_footer(&screen(&bare, Some((2, 1)))));
        let pasted = format!(
            "{rule}\n> Say only the word PONG.\n  Second line of the brief.\n{rule}\n{}",
            " ".repeat(90)
        );
        let held = screen(&pasted, Some((27, 2)));
        assert_eq!(read_as(AGY, &held), Composer::Holding);
        assert!(holds_only_as(AGY, &held, "Say only the word PONG.\nSecond line of the brief."));
        assert!(!holds_only_as(AGY, &held, "Say only the word PONG."));
        assert!(leads_with_as(AGY, &held, "Say only the word PONG."));
        assert!(leads_with_as(AGY, &held, "Say only the word PONG.\nSecond line of the brief."));
        assert!(!leads_with_as(AGY, &held, "Second line of the brief."));
        assert!(!leads_with_as(AGY, &screen(&bare, Some((2, 1))), "Say only"));
        // The prompt echoed in the history is no box, with the live one
        // gone (a dialog in its place) or under it.
        let echo = format!("{short}\n> Say only PONG.\n▸ Thought for 5s\n  PONG\n{rule}");
        assert_eq!(read_as(AGY, &screen(&echo, None)), Composer::Absent);
        let terse = format!("{short}\n> hi\n  PONG\n{rule}\n");
        assert_eq!(read_as(AGY, &screen(&terse, None)), Composer::Absent);
        let turn = format!(
            "{short}\n> Count.\n  1\n▸ Then say DONE. (alt+m to send immediately)\n{rule}\n>\n{rule}\n  \
             Press up to edit queued messages"
        );
        assert_eq!(read_as(AGY, &screen(&turn, Some((2, 5)))), Composer::Empty);
        assert!(!agy_idle_footer(&screen(&turn, Some((2, 5)))));
        let busy = format!("? for shortcuts\n{rule}\n>\n{rule}\nesc to cancel");
        assert!(!agy_idle_footer(&screen(&busy, Some((2, 2)))));
        // Neither harness reads the other's box.
        assert_eq!(read(&screen(&bare, None)), Composer::Absent);
        assert_eq!(
            read_as(AGY, &screen(&format!("{RULE_ROW}\n❯ \n{RULE_ROW}"), None)),
            Composer::Absent
        );
        // agy's trust dialog is no box.
        let trust = "Do you trust the contents of this project?\n\n> Yes, I trust this folder\n  No, exit\n\n  ↑/↓ Navigate · enter Confirm";
        assert_eq!(read_as(AGY, &screen(trust, None)), Composer::Absent);
    }

    #[test]
    fn the_bottom_most_composer_is_the_one() {
        // A `❯` row in the history above the live one is not read.
        let history = format!("{RULE_ROW}\n❯ an old prompt\n{RULE_ROW}\n\n{}", composer("", &[]));
        assert_eq!(read(&screen(&history, Some((2, 9)))), Composer::Empty);
    }

    #[test]
    fn agy_active_items_placeholders_and_menus_are_classified() {
        let rule = "─".repeat(120);
        let footer = "? for shortcuts                                 auto · Gemini 3.8 Pro · high · 1 task(s)";
        // Running timer under the empty composer, cursor in the box.
        let timer = format!(
            "{rule}\n> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)\n{rule}\n  \
             ● [15:22:54] 1h 37m timer running\n{rule}\n{footer}"
        );
        let s = screen(&timer, Some((2, 1)));
        assert_eq!(read_as(AGY, &s), Composer::Empty);
        assert!(empty_agy_input(&s));
        assert!(agy_idle_footer(&s));

        // Focused active item hides the terminal cursor while leaving the placeholder;
        // overflow counters and other mode placeholders (including width-truncated ones)
        // still read as an empty composer.
        let focused = format!(
            "{rule}\n> Plan mode: research & plan only (shift+tab…\n{rule}\n  ↑ 1 more\n> ● [15:22:54] \
             1h 37m timer running\n  ● Agent(research) · Reading file\n  ↓ 2 more\n{rule}\n\
             ~/worktree | main\nplan · Gemini 3.8 Pro · high · 1 task(s)"
        );
        let s_focused = screen(&focused, None);
        assert_eq!(read_as(AGY, &s_focused), Composer::Empty);
        assert!(empty_agy_input(&s_focused));
        assert!(agy_idle_footer(&s_focused));

        // Soft-wrapped single-line paste inside agy's composer.
        let wrapped = format!(
            "{rule}\n> A long single-line prompt that wraps at the edge\ncontinues at column zero\n{rule}\n{footer}"
        );
        let s_wrapped = screen(&wrapped, Some((24, 2)));
        assert_eq!(read_as(AGY, &s_wrapped), Composer::Holding);
        assert!(holds_only_as(
            AGY,
            &s_wrapped,
            "A long single-line prompt that wraps at the edge continues at column zero"
        ));

        // Inline `/artifact` menu below `─── > ───` covers input: `read_as` is `Absent`.
        let artifact_menu = format!(
            "{rule}\n> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)\n{rule}\n\
             Artifacts\n› proposal.md   open\nKeyboard: ↑/↓ Navigate  enter Open  esc Done\n\
             auto · Gemini 3.8 Pro · high"
        );
        let s_menu = screen(&artifact_menu, None);
        assert_eq!(read_as(AGY, &s_menu), Composer::Absent);
        assert!(!empty_agy_input(&s_menu));
        assert!(!agy_input_active(&s_menu));
        assert!(!agy_idle_footer(&s_menu));

        // Full-screen `ArtifactDetailModel` (`esc Back`) is recognized as a full-screen view,
        // while a resize status-only frame and permission/trust dialogs are not.
        let detail = screen("proposal.md\n\n# Proposal\n\n↑/↓ Scroll · esc Back", None);
        assert_eq!(read_as(AGY, &detail), Composer::Absent);
        assert!(agy_fullscreen_view(&detail.lines));
        assert!(!agy_fullscreen_view(&[footer]));
        assert!(!agy_fullscreen_view(&["Command", "Run this command?", "esc to cancel"]));
    }
}
