//! Is the pane showing its harness's plan dialog at the harness's default
//! row? (T-420.) The board's "accept plan" is one Enter into that dialog,
//! and this is the whole of what decides whether the Enter may go: never an
//! option label mesimon picked, never a press into a screen it did not
//! recognise. A refusal names its reason, and the dialog stays up for the
//! person to answer in the pane.
//!
//! The Claude shape is the one Mesophon's `dialog_step` measured (T-317):
//! the `Would you like to proceed?` heading, numbered rows, one `❯` on the
//! selected row, and the `Tell Claude what to change` row that closes the
//! list. Row 1 is whatever the harness puts first — `Yes, and use auto mode`
//! where auto is available, `Yes, auto-accept edits` otherwise, the bypass
//! variant where the session was launched with bypass — which is exactly
//! why the check is "row 1 is selected" and not a label: the harness's
//! default is the harness's to define. The Codex shape is `codex::plan_dialog`
//! (2026-09-10), its selection marker unmeasured, so a Codex dialog with no
//! marker anywhere is taken at its shape alone (the dialog opens on `Yes`)
//! and one with a marker off the `Yes` row is refused.

/// Why the Enter may not go: the words the status line shows.
pub const NOT_RECOGNISED: &str = "plan dialog not recognised ∙ enter to attach";
pub const NOT_AT_DEFAULT: &str = "plan dialog is not at its default ∙ enter to attach";

use mesimon_core::text::squeeze;

/// A row of a native menu, Claude Code's or Codex's: whether the cursor
/// marker (`❯`, Codex's `›`) is on it, its `N.` number if it carries one,
/// and its label with both stripped. The one parse of a menu row; the
/// trust, plan and question dialogs all read it.
pub(crate) fn menu_row(line: &str) -> (bool, Option<usize>, &str) {
    let line = line.trim();
    let (selected, rest) = match line.strip_prefix('❯').or_else(|| line.strip_prefix('›')) {
        Some(rest) => (true, rest.trim()),
        None => (false, line),
    };
    match rest.split_once(". ") {
        Some((n, label)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
            (selected, n.parse().ok(), label.trim())
        }
        _ => (selected, None, rest),
    }
}

/// The numbered rows of a native menu: `(number, label, selected)`, in
/// screen order. A row is `N. label`, selected when it opens with the marker.
fn numbered_rows(lines: &[String]) -> Vec<(usize, String, bool)> {
    lines
        .iter()
        .filter_map(|line| {
            let (selected, number, label) = menu_row(line);
            Some((number?, label.to_string(), selected))
        })
        .collect()
}

/// Claude Code's plan dialog, at its first row.
pub fn claude_at_default(lines: &[String]) -> Result<(), &'static str> {
    let text = lines
        .iter()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(" ");
    if !text.contains("Would you like to proceed?") || !text.contains("Tell Claude what to change")
    {
        return Err(NOT_RECOGNISED);
    }
    let rows = numbered_rows(lines);
    let selected: Vec<&(usize, String, bool)> = rows.iter().filter(|r| r.2).collect();
    let [one] = selected.as_slice() else {
        return Err(NOT_RECOGNISED);
    };
    let first = rows.iter().map(|r| r.0).min().unwrap_or(1);
    if one.0 != first {
        return Err(NOT_AT_DEFAULT);
    }
    // The default row is an acceptance by construction; a harness that
    // ever put "keep planning" first would not be accepted blind.
    if one.1.starts_with("No,") || one.1.starts_with("Tell ") {
        return Err(NOT_AT_DEFAULT);
    }
    Ok(())
}

/// Codex's native `Implement this plan?` dialog, at its `Yes` row.
pub fn codex_at_default(screen: &mesimon_backend_tmux::InputScreen) -> Result<(), &'static str> {
    // The heading and the selected row are both read on the seat's side of
    // a workspace split (T-1571): a sidebar's `Yes, implement this plan` on
    // the row the seat's cursor marks must never read as its selection.
    let Some(screen) = crate::agents::codex::main_view(screen) else {
        return Err(NOT_RECOGNISED);
    };
    let screen = &*screen;
    if !crate::agents::codex::plan_dialog(screen) {
        return Err(NOT_RECOGNISED);
    }
    let marked: Vec<&str> = screen
        .lines
        .iter()
        .map(|l| l.trim())
        .filter_map(|l| {
            l.strip_prefix('❯').or_else(|| l.strip_prefix('›')).or_else(|| l.strip_prefix('>'))
        })
        .map(str::trim)
        .filter(|rest| rest.contains("this plan") || rest.contains("Plan mode"))
        .collect();
    match marked.as_slice() {
        [] => Ok(()),
        [one] if one.contains("Yes, implement this plan") => Ok(()),
        _ => Err(NOT_AT_DEFAULT),
    }
}

/// The screens of agy's artifact review. Read only the live footer below
/// the empty composer. A prior panel in scrollback cannot authorize a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtifactView {
    Closed,
    Selected,
    /// agy's feedback survey drawn in the composer's place over the one
    /// pending review (T-1593), whose `0` skips it.
    Survey,
}

/// agy's feedback survey, as T-1586's pane drew it on 1.5.20 (T-1593): the
/// two rows that replace the whole composer box, under the review's count.
const SURVEY_ASK: &str = "How's the CLI experience so far? Help us improve:";
const SURVEY_CHOICES: &str = "[1] Good  [2] Fine  [3] Bad  [0] Skip";

fn is_agy_review_placeholder(text: &str) -> bool {
    const REVIEW_MODES: &[&str] = &[
        "Auto mode: edits & safe commands auto-approved (shift+tab to cycle)",
        "Plan mode: research & plan only (shift+tab to cycle)",
    ];
    let stem = text.trim().trim_end_matches(['…', '.']);
    stem.contains(" mode: ") && REVIEW_MODES.iter().any(|p| p.starts_with(stem))
}

fn has_non_review_mode_badge(status_lines: &[&str]) -> bool {
    const NON_REVIEW_BADGES: &[&str] = &["accept-edits · ", "best-of-n · ", "default · "];
    status_lines.iter().any(|line| NON_REVIEW_BADGES.iter().any(|b| line.contains(b)))
}

fn has_busy_agy_footer(status_lines: &[&str]) -> bool {
    status_lines.iter().any(|line| {
        line.starts_with("esc to cancel")
            || line.starts_with("Press up to edit queued messages")
            || line.contains("send immediately")
            || line.starts_with("Sending to agent")
            || line.starts_with("Sends once the cancel finishes")
    })
}

pub(crate) fn artifact_view(screen: &str, request: &str) -> Option<ArtifactView> {
    let name =
        request.strip_prefix(crate::agents::agy::artifacts::PLAN_PREFIX)?.rsplit_once('/')?.1;
    if !name.ends_with(".md") || !mesimon_core::attachment::valid_basename(name) {
        return None;
    }
    composer_view(screen, request).or_else(|| survey_view(screen))
}

/// The survey at the very end of the screen (T-1593): the review's count,
/// the survey's two rows, and at most three status lines under them, none a
/// rule, a panel, a busy footer or a mode that does not review. Read from
/// the tail, so an older composer box in scrollback cannot stand in for it.
pub(crate) fn survey_has_review(screen: &str) -> bool {
    let rows: Vec<_> = screen.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
    survey_at_tail(&rows)
        .is_some_and(|i| i > 0 && rows[i - 1] == "1 artifact · /artifact to review")
}

fn survey_view(screen: &str) -> Option<ArtifactView> {
    let rows: Vec<&str> = screen.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let at = survey_at_tail(&rows)?;
    (at > 0
        && rows[at - 1] == "1 artifact · /artifact to review"
        && !has_non_review_mode_badge(&rows[at + 2..]))
    .then_some(ArtifactView::Survey)
}

/// The survey's two rows at the very end of the screen with at most three
/// status lines under them, none a rule, a panel, a box or a busy footer:
/// the row its question is on.
fn survey_at_tail(rows: &[&str]) -> Option<usize> {
    use crate::agents::claude::composer::is_rule;
    let ask = squeeze(SURVEY_ASK);
    let at = (0..rows.len().saturating_sub(1)).rev().take(4).find(|&i| squeeze(rows[i]) == ask)?;
    let tail = &rows[at + 2..];
    let panel = |l: &&str| {
        l.starts_with("Action required")
            || l.starts_with("› ")
            || l.starts_with("□ ")
            || l.starts_with('>')
            || l.contains("esc Back")
            || l.contains("esc Close")
    };
    (squeeze(rows[at + 1]) == squeeze(SURVEY_CHOICES)
        && tail.len() <= 3
        && !tail.iter().any(|l| is_rule(l) || panel(l))
        && !has_busy_agy_footer(tail))
    .then_some(at)
}

/// agy's feedback survey in its box's place on an idle seat, with or
/// without a review's count above it (T-1609: words pasted into it are
/// eaten, and its `0` skips it). Any mode badge may stand under it: an
/// idle seat is in any mode.
pub(crate) fn survey_on_screen(screen: &str) -> bool {
    let rows: Vec<&str> = screen.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    survey_at_tail(&rows).is_some()
}

fn composer_view(screen: &str, request: &str) -> Option<ArtifactView> {
    use crate::agents::claude::composer::{
        agy_active_items_end, agy_panel_under, has_agy_composer_ending_at, is_agy_active_row,
        is_agy_placeholder, is_rule,
    };
    let name =
        request.strip_prefix(crate::agents::agy::artifacts::PLAN_PREFIX)?.rsplit_once('/')?.1;
    let raw: Vec<&str> = screen.lines().collect();
    let lines: Vec<_> = raw.iter().map(|s| s.trim()).collect();
    let prompt = (2..lines.len().saturating_sub(1)).rev().find(|&p| {
        lines[p].starts_with('>')
            && is_rule(lines[p - 1])
            && is_rule(lines[p + 1])
            && lines[p - 1].chars().count() == lines[p + 1].chars().count()
            && !(is_agy_active_row(raw[p]).0 && has_agy_composer_ending_at(&raw, p - 1))
    })?;
    if lines[prompt] != ">" {
        let rest = lines[prompt].strip_prefix("> ")?;
        if !is_agy_placeholder(rest) || !is_agy_review_placeholder(rest) {
            return None;
        }
    }
    if lines[prompt - 2] != "1 artifact · /artifact to review" {
        return None;
    }
    let after = agy_active_items_end(&raw, prompt + 1).unwrap_or(prompt + 1);
    let footer: Vec<_> = lines[after + 1..].iter().copied().filter(|s| !s.is_empty()).collect();
    if footer.iter().any(|l| is_rule(l)) || has_busy_agy_footer(&footer) {
        return None;
    }
    if !footer.first().is_some_and(|l| l.starts_with("Action required (")) {
        if agy_panel_under(&raw, prompt + 1)
            || !(1..=3).contains(&footer.len())
            || footer.iter().any(|l| {
                l.starts_with("Action required")
                    || l.starts_with("› ")
                    || l.starts_with("□ ")
                    || l.contains("esc Back")
                    || l.contains("esc Close")
            })
            || has_non_review_mode_badge(&footer)
        {
            return None;
        }
        return Some(ArtifactView::Closed);
    }
    let (heading, rows) = footer.split_first()?;
    let count =
        heading.strip_prefix("Action required (")?.strip_suffix(" left)")?.parse::<usize>().ok()?;
    let keys_at = rows.iter().position(|row| row.starts_with("Keyboard:"))?;
    let (keys_end, keys) = (keys_at..rows.len()).find_map(|end| {
        let joined = rows[keys_at..=end].join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        joined.ends_with(" esc Done").then_some((end, joined))
    })?;
    let status_tail = &rows[keys_end + 1..];
    if status_tail.len() > 3 || has_non_review_mode_badge(status_tail) {
        return None;
    }
    if !keys.starts_with("Keyboard: ↑/↓ Navigate y/n Approve/reject ") {
        return None;
    }
    let [row] = &rows[..keys_at] else { return None };
    let (status, rest) = row.strip_prefix("› □ ")?.split_once(' ')?;
    let actions = rest.strip_prefix(name)?;
    (count == 1
        && matches!(status, "new" | "modified" | "updated")
        && actions.starts_with(char::is_whitespace)
        && actions.split_whitespace().eq(["open", "approve", "reject"]))
    .then_some(ArtifactView::Selected)
}

/// The plan dialog's feedback row as Claude Code draws it (measured on
/// 2.1.310, T-943): `N. Tell Claude what to change` while its field is
/// empty, the field's words in that place once typed or pasted, and under it
/// the hint `shift+tab to approve with this feedback` and the `ctrl+g to
/// edit in <editor> · <plan file>` line, which `dialog_rows` joins onto it.
pub(crate) const FEEDBACK_ROW: &str = "Tell Claude what to change";
const APPROVE_HINT: &str = "shift+tab to approve with this feedback";
const EDITOR_LINE: &str = "ctrl+g to edit in ";

/// One row of the plan dialog's menu as the walk reads it (T-943): whether
/// the cursor is on it, and its field, squeezed.
pub(crate) struct MenuRow {
    pub(crate) selected: bool,
    pub(crate) field: String,
}

/// The plan dialog's menu, parsed for the walk alone (T-943), as one extent:
/// it begins after the line that completes the dialog's question (`Would you
/// like to proceed?`, wrapped or not), and its rows are the numbered lines
/// after it, numbered 1, 2, 3 … with no skip and no restart. A numbered line
/// out of that order (a later `1.` among them) and a second question after
/// the first are a person's draft the walk cannot tell from the menu: `None`,
/// and the walk stops. A row's field is its numbered line and every line
/// under it to the next row, and the last row's runs to the end of the
/// screen, through blank and box-drawing lines, since a person's draft in the
/// native field may hold any of them. No footer is cut: 2.1.310 draws none,
/// and a line that merely holds `Enter to select` is the field's. From the
/// end of the last row come off trailing blank lines, then the editor line
/// (`ctrl+g to edit in <editor> · <file>`) with the approve hint line
/// directly above it when it is there, never the row's own first line. The
/// approve hint without its editor line under it is the field's. Whatever
/// is left is the field, compared whole. The cursor is read from the same
/// rows.
pub(crate) fn plan_menu(screen: &str) -> Option<Vec<MenuRow>> {
    let lines: Vec<&str> = screen.lines().map(str::trim).collect();
    let question = squeeze("Would you like to proceed?");
    let mut said = String::new();
    let asked = lines.iter().position(|line| {
        said.push_str(&squeeze(line));
        said.contains(&question)
    })?;
    let after: String = lines[asked + 1..].iter().map(|line| squeeze(line)).collect();
    if after.contains(&question) {
        return None;
    }
    let mut rows: Vec<(bool, Vec<&str>)> = Vec::new();
    for line in &lines[asked + 1..] {
        match menu_row(line) {
            (selected, Some(number), label) if number == rows.len() + 1 => {
                rows.push((selected, vec![label]))
            }
            (_, Some(_), _) => return None,
            (_, None, _) => {
                if let Some((_, block)) = rows.last_mut() {
                    block.push(line);
                }
            }
        }
    }
    let last = rows.len().checked_sub(1)?;
    for (at, (_, block)) in rows.iter_mut().enumerate() {
        while block.len() > 1 && block.last().is_some_and(|l| l.is_empty()) {
            block.pop();
        }
        if at != last {
            continue;
        }
        // The pair, or nothing: the approve hint is the hint only directly
        // above the editor line it is drawn with; alone, it is the field's.
        let Some(editor) = editor_lines(block) else { continue };
        if editor > 1 && block[editor - 1] == APPROVE_HINT {
            block.truncate(editor - 1);
        } else {
            block.truncate(editor);
        }
    }
    Some(
        rows.into_iter()
            .map(|(selected, block)| MenuRow { selected, field: squeeze(&block.concat()) })
            .collect(),
    )
}

/// The one row the cursor is on, or `None`: none of the measured shape.
pub(crate) fn menu_cursor(rows: &[MenuRow]) -> Option<usize> {
    let mut selected = rows.iter().enumerate().filter(|(_, r)| r.selected);
    match (selected.next(), selected.next()) {
        (Some((at, _)), None) => Some(at),
        _ => None,
    }
}

/// The editor line under the plan dialog, as measured on 2.1.310:
/// `ctrl+g to edit in Nvim · ~/.claude/plans/<name>.md`.
fn editor_line(line: &str) -> bool {
    line.strip_prefix(EDITOR_LINE).is_some_and(|rest| rest.contains(" · "))
}

/// Where the editor line begins at the end of a row's `block`, its own
/// first line aside, or `None` when the block does not end in one (T-1432).
/// Claude Code wraps the line itself, so `-J` does not join it, and 2.1.330
/// names a plan file after its prompt and its session id, which wraps it in
/// an 80-column pane: `ctrl+g to edit in Nvim · ~/.claude/plans/brave-…-of-3f1`
/// then `c9a52-….md`. The line is the last one that opens `ctrl+g to edit
/// in `; every line under it is one more piece of the path, holding no
/// space; and the pieces, rejoined as the wrap cut them (inside the path, or
/// at the space after `·`), read as the one line `editor_line` takes. So
/// nothing comes off that the unwrapped line would not take off alone.
fn editor_lines(block: &[&str]) -> Option<usize> {
    let start = (1..block.len()).rev().find(|&at| block[at].starts_with(EDITOR_LINE))?;
    let pieces = &block[start + 1..];
    if pieces.iter().any(|piece| piece.is_empty() || piece.contains(char::is_whitespace)) {
        return None;
    }
    let whole = |sep: &str| editor_line(&block[start..].join(sep));
    (whole("") || whole(" ")).then_some(start)
}

/// Whether `screen` draws Claude Code's plan dialog, its feedback field
/// empty or not (T-943): the question and the manual accept row, which every
/// measured version shows.
pub(crate) fn drawn(screen: &str) -> bool {
    let screen = squeeze(screen);
    screen.contains("Wouldyouliketoproceed?") && screen.contains("Yes,manuallyapproveedits")
}

/// The plan dialog's cursor row on `screen`, if it shows exactly one.
pub(crate) fn plan_cursor(screen: &str) -> Option<usize> {
    plan_menu(screen).and_then(|rows| menu_cursor(&rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    const CLAUDE: &str = "\
 Would you like to proceed?

 ❯ 1. Yes, and use auto mode
   2. Yes, manually approve edits
   3. No, keep planning
   4. Tell Claude what to change
";

    #[test]
    fn claude_accepts_row_one_and_refuses_everything_else() {
        assert_eq!(claude_at_default(&lines(CLAUDE)), Ok(()));
        // The person attached and walked the cursor: not the default.
        let moved = CLAUDE.replace("❯ 1.", "  1.").replace("  2.", "❯ 2.");
        assert_eq!(claude_at_default(&lines(&moved)), Err(NOT_AT_DEFAULT));
        let no = CLAUDE.replace("❯ 1.", "  1.").replace("  3.", "❯ 3.");
        assert_eq!(claude_at_default(&lines(&no)), Err(NOT_AT_DEFAULT));
        // No dialog, two cursors, or a heading without the list: unknown.
        assert_eq!(claude_at_default(&lines("› ordinary composer")), Err(NOT_RECOGNISED));
        let two = CLAUDE.replace("  2.", "❯ 2.");
        assert_eq!(claude_at_default(&lines(&two)), Err(NOT_RECOGNISED));
        assert_eq!(
            claude_at_default(&lines("Would you like to proceed?\n❯ 1. Yes")),
            Err(NOT_RECOGNISED)
        );
        // The label of row 1 is the harness's: any acceptance wording goes,
        // with or without a separate manual-approval row, while `No,` or `Tell `
        // on row 1 is refused.
        let edits = CLAUDE.replace("Yes, and use auto mode", "Yes, auto-accept edits");
        assert_eq!(claude_at_default(&lines(&edits)), Ok(()));
        let two_rows =
            "Would you like to proceed?\n❯ 1. Yes, and use auto mode\n  2. Tell Claude what to change";
        assert_eq!(claude_at_default(&lines(two_rows)), Ok(()));
        let no_first = CLAUDE.replace("Yes, and use auto mode", "No, keep planning");
        assert_eq!(claude_at_default(&lines(&no_first)), Err(NOT_AT_DEFAULT));
        let tell_first = "Would you like to proceed?\n❯ 1. Tell Claude what to change";
        assert_eq!(claude_at_default(&lines(tell_first)), Err(NOT_AT_DEFAULT));
    }

    #[test]
    fn artifact_keys_require_the_live_empty_composer_and_the_named_pending_row() {
        let request = "agy-plan/conversation/call/design.md";
        let base = "1 artifact · /artifact to review\n──────────\n>\n──────────\n";
        let closed = format!("{base}? for shortcuts                     plan · Gemini · high");
        let panel = format!("{base}Action required (1 left)\n› □ new design.md   open  approve reject\n\nKeyboard: ↑/↓ Navigate  y/n Approve/reject  shift+a Approve all  p Preview  esc Done\nplan · Gemini · high");
        assert_eq!(artifact_view(&closed, request), Some(ArtifactView::Closed));
        assert_eq!(artifact_view(&panel, request), Some(ArtifactView::Selected));
        let with_timer = "1 artifact · /artifact to review\n──────────\n> Plan mode: research & plan only (shift+tab to cycle)\n──────────\n  ● [15:22:54] 1h 37m timer running\n──────────\n";
        assert_eq!(
            artifact_view(
                &format!(
                    "{with_timer}~/repo\n? for shortcuts                     plan · Gemini · high"
                ),
                request
            ),
            Some(ArtifactView::Closed)
        );
        assert_eq!(
            artifact_view(
                &format!("{with_timer}Action required (1 left)\n› □ new design.md   open  approve reject\n\nKeyboard: ↑/↓ Navigate  y/n Approve/reject  shift+a Approve all  p Preview  esc Done\nplan · Gemini · high"),
                request
            ),
            Some(ArtifactView::Selected)
        );
        let auto_box = "1 artifact · /artifact to review\n──────────\n> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)\n──────────\n";
        let proposal_req = "agy-plan/conversation/call/proposal.md";
        assert_eq!(
            artifact_view(
                &format!(
                    "{auto_box}? for shortcuts                     auto · Gemini 4 Carbon · high"
                ),
                proposal_req
            ),
            Some(ArtifactView::Closed)
        );
        assert_eq!(
            artifact_view(
                &format!("{auto_box}Action required (1 left)\n› □ modified proposal.md   open  approve reject\n\nKeyboard: ↑/↓ Navigate  y/n Approve/reject  shift+a Approve all  p Preview  esc Done\nauto · Gemini 4 Carbon · high"),
                proposal_req
            ),
            Some(ArtifactView::Selected)
        );
        // Measured on agy 1.5.18 with a custom statusLine replacing the built-in mode bar
        // (both turn 1 with mode placeholder and turn 2+ where PromptModel draws bare `>`).
        let custom_status =
            "/…/repo | ⎇ main | Gemini 4 Carbon (Hi… | ░░░░░░░░░░ 2% | 5h 8% · 7d 39%";
        let bare_box = "1 artifact · /artifact to review\n──────────\n>\n──────────\n";
        for box_head in [auto_box, bare_box] {
            assert_eq!(
                artifact_view(&format!("{box_head}{custom_status}"), proposal_req),
                Some(ArtifactView::Closed)
            );
            assert_eq!(
                artifact_view(
                    &format!("{box_head}Action required (1 left)\n› □ new proposal.md   open  approve reject\n\nKeyboard: ↑/↓ Navigate  y/n Approve/reject  shift+a Approve all  p Preview\n  ctrl+g open in editor  esc Done\n\n{custom_status}"),
                    proposal_req
                ),
                Some(ArtifactView::Selected)
            );
        }
        assert_eq!(artifact_view(&format!("{bare_box}esc to cancel"), proposal_req), None);
        // 80-column wrap splitting `esc` and `Done` across adjacent rows.
        assert_eq!(
            artifact_view(&panel.replace("esc Done", "esc\nDone"), request),
            Some(ArtifactView::Selected)
        );
        let accept_edits_box = "1 artifact · /artifact to review\n──────────\n> Accept-edits mode: file edits auto-approved (shift+tab to cycle)\n──────────\n";
        assert_eq!(
            artifact_view(&format!("{accept_edits_box}{custom_status}"), proposal_req),
            None
        );
        assert_eq!(
            artifact_view(
                &format!("{panel}\n──────────\n> my draft\n──────────\n{custom_status}"),
                request
            ),
            None
        );
        for non_review_mode in ["accept-edits · Gemini · high", "default · Gemini · high"] {
            assert_eq!(
                artifact_view(&panel.replace("plan · Gemini · high", non_review_mode), request),
                None
            );
        }
        assert_eq!(
            artifact_view(
                &panel.replace("design.md", "my  plan.md"),
                "agy-plan/conversation/call/my plan.md"
            ),
            None
        );
        let two =
            panel.replace("1 left", "2 left").replace("› □ new", "□ new walkthrough.md\n› □ new");
        assert_eq!(artifact_view(&two, request), None);
        for changed in [
            panel.replace("design.md", "other.md"),
            panel.replace("1 left", "2 left"),
            panel.replace("› □", "  □"),
            panel.replace(">\n", "> my draft\n"),
            panel.replace("esc Done", "esc Back"),
            format!("{panel}\n──────────\n>\n──────────\n? for shortcuts"),
        ] {
            assert_eq!(artifact_view(&changed, request), None);
        }
    }

    /// T-1593: T-1586's pane on agy 1.5.20, the survey in the composer's place.
    const SURVEY: &str =
        "  • Read-only status & open decisions: Worktree remains clean, RESEARCH tag
  is preserved, and there are no open owner decisions.
                                                1 artifact · /artifact to review
 How's the CLI experience so far? Help us improve:
 [1] Good  [2] Fine  [3] Bad  [0] Skip
…ss-verbose-transcript | ⎇ msmn/T-1586-clean… | Gemini 4 Carbon (Hi… | █████░░░░
";

    #[test]
    fn the_survey_reads_only_at_the_tail_over_one_review() {
        let request = "agy-plan/conversation/call/proposal.md";
        assert_eq!(artifact_view(SURVEY, request), Some(ArtifactView::Survey));
        let (head, status) = SURVEY.rsplit_once("…ss").unwrap();
        // Zero to three status lines under it.
        for tail in ["", "~/repo\n", "~/repo\n? for shortcuts\n", "a\nb\nauto · Gemini · high\n"]
        {
            assert_eq!(
                artifact_view(&format!("{head}{tail}"), request),
                Some(ArtifactView::Survey)
            );
        }
        let four = format!("{head}a\nb\nc\nd\n");
        assert_eq!(artifact_view(&four, request), None);
        // An older composer box in scrollback does not shadow it.
        let old_box =
            format!("1 artifact · /artifact to review\n──────────\n>\n──────────\nok\n{SURVEY}");
        assert_eq!(artifact_view(&old_box, request), Some(ArtifactView::Survey));
        // A live composer under a survey row left in scrollback is the box.
        let live = format!(
            "{head}1 artifact · /artifact to review\n──────────\n>\n──────────\n? for shortcuts\n"
        );
        assert_eq!(artifact_view(&live, request), Some(ArtifactView::Closed));
        let status = format!("…ss{status}");
        for changed in [
            SURVEY.replace(&status, "accept-edits · Gemini · high\n"),
            SURVEY.replace(&status, "default · Gemini · high\n"),
            SURVEY.replace(&status, "esc to cancel\n"),
            SURVEY.replace(&status, "──────────\n"),
            SURVEY.replace(&status, "Action required (1 left)\n"),
            SURVEY.replace("1 artifact", "2 artifacts"),
            SURVEY.replace("[0] Skip", "[0] Later"),
            SURVEY.replace("so far?", "today?"),
        ] {
            assert_eq!(artifact_view(&changed, request), None, "{changed}");
        }
        assert_eq!(artifact_view(SURVEY, "agy-plan/conversation/call"), None);
        assert_eq!(artifact_view(SURVEY, "plan/conversation/call/proposal.md"), None);
    }

    /// T-1609: on an idle seat the survey stands in the box's place with or
    /// without a review's count, under any mode badge, and from the top row
    /// of a short screen; a box, a panel or a busy footer under it is not it.
    #[test]
    fn the_survey_reads_on_an_idle_seat_without_a_review() {
        assert!(survey_on_screen(SURVEY));
        let bare = SURVEY.replace(
            "                                                1 artifact · /artifact to review\n",
            "",
        );
        assert!(survey_on_screen(&bare));
        let (head, status) = SURVEY.rsplit_once("…ss").unwrap();
        let status = format!("…ss{status}");
        for mode in ["default · Gemini · high\n", "accept-edits · Gemini · high\n", ""] {
            assert!(survey_on_screen(&bare.replace(&status, mode)), "{mode}");
        }
        let top = " How's the CLI experience so far? Help us improve:\n [1] Good  [2] Fine  [3] Bad  [0] Skip\n";
        assert!(survey_on_screen(top));
        for changed in [
            format!("{head}──────────\n>\n──────────\n? for shortcuts\n"),
            bare.replace(&status, "esc to cancel\n"),
            bare.replace(&status, "Action required (1 left)\n"),
            bare.replace("[0] Skip", "[0] Later"),
            "──────────\n>\n──────────\n? for shortcuts\n".to_string(),
        ] {
            assert!(!survey_on_screen(&changed), "{changed}");
        }
    }

    #[test]
    fn codex_accepts_its_dialog_on_the_yes_row() {
        let screen = |s: &str| mesimon_backend_tmux::InputScreen { lines: lines(s), cursor: None };
        let dialog = "Implement this plan?\n› Yes, implement this plan\n  No, stay in Plan mode\n";
        assert_eq!(codex_at_default(&screen(dialog)), Ok(()));
        let unmarked =
            "Implement this plan?\n  Yes, implement this plan\n  No, stay in Plan mode\n";
        assert_eq!(codex_at_default(&screen(unmarked)), Ok(()));
        let no = "Implement this plan?\n  Yes, implement this plan\n› No, stay in Plan mode\n";
        assert_eq!(codex_at_default(&screen(no)), Err(NOT_AT_DEFAULT));
        assert_eq!(codex_at_default(&screen("› ")), Err(NOT_RECOGNISED));
    }

    /// T-1571, T-1493's fixture: the seat's dialog on the left of a workspace
    /// split, its cursor on `No`, and the sidebar showing `Yes, implement
    /// this plan` on that same row. Only the seat's side is read.
    #[test]
    fn codex_reads_its_plan_selection_on_the_seats_side_of_a_split() {
        let row = |left: &str, right: &str| format!("{left:<60}\u{2502} {right}");
        let no = vec![
            row("Implement this plan?", "Side chat"),
            row("  1. Yes, implement this plan", "Notes"),
            row("› 2. No, stay in Plan mode", "Yes, implement this plan"),
        ];
        let screen = mesimon_backend_tmux::InputScreen { lines: no, cursor: None };
        assert_eq!(codex_at_default(&screen), Err(NOT_AT_DEFAULT));
        let yes = vec![
            row("Implement this plan?", "Side chat"),
            row("› 1. Yes, implement this plan", "No, stay in Plan mode"),
            row("  2. No, stay in Plan mode", ""),
        ];
        let screen = mesimon_backend_tmux::InputScreen { lines: yes, cursor: None };
        assert_eq!(codex_at_default(&screen), Ok(()));
        let side_only = vec![
            row("› ", "Implement this plan?"),
            row("", "› 1. Yes, implement this plan"),
            row("", "  2. No, stay in Plan mode"),
        ];
        let screen = mesimon_backend_tmux::InputScreen { lines: side_only, cursor: None };
        assert_eq!(codex_at_default(&screen), Err(NOT_RECOGNISED), "the sidebar's dialog");
    }
}
