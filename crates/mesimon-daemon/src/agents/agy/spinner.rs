//! agy's live status immediately above its composer or attached checklist.

use std::ops::Range;

use unicode_width::UnicodeWidthStr;

use crate::agents::{claude::composer, detail_text};

/// agy's update_steps tray has up to twelve steps, plus wrapped titles.
const AGY_CHECKLIST_STEPS: usize = 12;
const AGY_CHECKLIST_ROWS: usize = 24;
/// agy 1.5.18 fits its pending label to the width. Allow a few rows in
/// case the terminal wraps it anyway, such as during a resize.
const AGY_SPINNER_ROWS: usize = 3;

/// Walk up from the composer through agy's step tray. Continuations
/// align with the title or follow a terminal-width row. The elbow with
/// a step status must root the whole block.
pub fn checklist_top(rows: &[impl AsRef<str>], cols: usize, top: usize) -> Option<usize> {
    let mut steps = 0;
    for i in (top.saturating_sub(AGY_CHECKLIST_ROWS)..top).rev() {
        let row = rows[i].as_ref();
        if row.strip_prefix("  ⎿  ").is_some_and(is_step) {
            return Some(i);
        }
        if row.strip_prefix("     ").is_some_and(is_step) {
            steps += 1;
            if steps == AGY_CHECKLIST_STEPS {
                return None;
            }
        } else if row.trim().is_empty()
            || !(row.starts_with("       ")
                || (i > 0 && cols > 0 && rows[i - 1].as_ref().trim_end().width() >= cols))
        {
            return None;
        }
    }
    None
}

/// The spinner and its wrapped rows above the composer or checklist. agy
/// can leave a blank under the tip. The page replaces the tip with a blank
/// to preserve capture indices, so accept up to two blank rows there.
pub fn above(rows: &[impl AsRef<str>], cols: usize, mut below: usize) -> Option<Range<usize>> {
    if below > 0 && rows[below - 1].as_ref().trim().is_empty() {
        below -= 1;
    }
    if below > 0 {
        let row = rows[below - 1].as_ref().trim_start();
        if row.is_empty() || is_tip(row) {
            below -= 1;
        }
    }
    let first = below.saturating_sub(AGY_SPINNER_ROWS);
    for i in (first..below).rev() {
        let row = rows[i].as_ref();
        if is_spinner(row) {
            return Some(i..below);
        }
        if i == first
            || row.trim().is_empty()
            || cols == 0
            || rows[i - 1].as_ref().trim_end().width() + 1 < cols
        {
            break;
        }
    }
    None
}

fn is_step(text: &str) -> bool {
    let mut chars = text.chars();
    matches!(chars.next(), Some('✓' | '●' | '○' | '✗' | '-'))
        && chars.as_str().strip_prefix(' ').is_some_and(|title| !title.trim().is_empty())
}

fn is_braille(c: char) -> bool {
    matches!(c, '\u{2800}'..='\u{28ff}')
}

pub fn is_spinner(text: &str) -> bool {
    text.trim_start().starts_with(is_braille)
}

pub fn is_tip(lead: &str) -> bool {
    lead.starts_with('└') && lead.trim_start_matches(['└', ' ', '\u{a0}']).starts_with("Tip:")
}

/// The progress prose the current pane shows while a turn is running.
pub(crate) fn thought(screen: &mesimon_backend_tmux::InputScreen) -> Option<String> {
    let rows = &screen.lines;
    let (top, bottom) = composer::agy_composer_bounds(screen)?;
    if composer::agy_panel_under(rows, bottom) {
        return None;
    }
    let cols = rows[top].width();
    let slot = checklist_top(rows, cols, top).unwrap_or(top);
    let spinner = above(rows, cols, slot)?;
    let text = rows[spinner].join(" ");
    let (text, _) = prose_and_clock(&text);
    if is_chrome(text) {
        return None;
    }
    detail_text(text)
}

/// Whether the spinner's words (`prose_and_clock`) are agy's own label, a
/// tool's or the step count's, not a thought.
pub fn is_chrome(words: &str) -> bool {
    let label = words.trim_end_matches(['.', '…']).trim_end();
    let generic = ["Running command", "Reading file", "Thinking", "Calling MCP tool"]
        .iter()
        .any(|chrome| label.eq_ignore_ascii_case(chrome));
    let step_count =
        label.strip_suffix(" steps").or_else(|| label.strip_suffix(" step")).is_some_and(|count| {
            count
                .split_once('/')
                .is_some_and(|(n, total)| n.parse::<u32>().is_ok() && total.parse::<u32>().is_ok())
        });
    label.is_empty() || generic || step_count
}

/// The spinner's words and its clock (`4s`, `1m 12s`, `>= 4s`), out of its
/// rows joined: the braille frame and the cancel hint gone.
pub fn prose_and_clock(text: &str) -> (&str, &str) {
    let text = text.trim_start().trim_start_matches(is_braille).trim();
    let text = text.strip_suffix("(esc to cancel)").unwrap_or(text).trim_end();
    let prose = without_elapsed(text);
    (prose, text[prose.len()..].trim())
}

fn without_elapsed(mut text: &str) -> &str {
    let mut stripped = false;
    // agy renders seconds, minutes and hours as separate numeric words.
    for unit in ['s', 'm', 'h'] {
        let (rest, word) = text.rsplit_once(char::is_whitespace).unwrap_or(("", text));
        let duration = word
            .strip_suffix(unit)
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
        if !duration {
            if stripped {
                break;
            }
            continue;
        }
        text = rest.trim_end();
        stripped = true;
    }
    if stripped {
        text.strip_suffix(">=").unwrap_or(text).trim_end()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_backend_tmux::InputScreen;

    fn screen(status: &[&str]) -> InputScreen {
        let rule = "─".repeat(80);
        let lines = ["Earlier output"]
            .into_iter()
            .chain(status.iter().copied())
            .chain([&rule, "> ", &rule, "esc to cancel"])
            .map(str::to_owned)
            .collect();
        InputScreen { lines, cursor: None }
    }

    #[test]
    fn reads_the_active_summary_without_the_spinner_or_elapsed_time() {
        let status = "⠋ Comparing the prior reply with the transcript… 1m 12s";
        let tip = "└ Tip: Press ctrl+r to view an artifact";
        for rows in [&[status][..], &[status, tip], &[status, tip, ""], &[status, ""]] {
            assert_eq!(
                thought(&screen(rows)).as_deref(),
                Some("Comparing the prior reply with the transcript…"),
                "{rows:?}"
            );
        }
        let first = format!("⣿ {}", "x".repeat(77));
        assert_eq!(
            thought(&screen(&[
                &first,
                "continues here... >= 4s",
                tip,
                "",
                "  ⎿  ● Check previews"
            ])),
            Some(format!("{} continues here...", "x".repeat(77)))
        );
        assert_eq!(thought(&screen(&[status, "An independent line", tip, ""])), None);
    }

    #[test]
    fn the_clock_is_parted_from_the_words() {
        assert_eq!(
            prose_and_clock("⠋ Comparing the reply… 1m 12s"),
            ("Comparing the reply…", "1m 12s")
        );
        assert_eq!(
            prose_and_clock("⣿ x continues here... >= 4s"),
            ("x continues here...", ">= 4s")
        );
        assert_eq!(prose_and_clock("⠙ Thinking... (esc to cancel)"), ("Thinking...", ""));
    }

    #[test]
    fn spinner_chrome_is_not_a_thought() {
        for chrome in [
            "Running command... 4s",
            "Reading file… 1m 12s",
            "Thinking... (esc to cancel)",
            "Calling MCP tool... 3s",
            "3/12 steps 50s",
            "1/1 step",
            "4s",
        ] {
            assert_eq!(thought(&screen(&[&format!("⠙ {chrome}")])), None, "{chrome}");
        }
        assert_eq!(
            thought(&screen(&["⠙ Thinking through the next test 6s"])).as_deref(),
            Some("Thinking through the next test")
        );
    }
}
