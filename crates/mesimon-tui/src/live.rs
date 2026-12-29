//! The live window (T-1143): the selected agent session's pane, as tmux
//! holds it, at the foot of the ticket page's zone — the composer, a
//! question, a permission prompt, a plan, in the agent's own colours — with
//! the pane's rows above it fading into the page, and mesimon's own reading
//! of the conversation above that.
//!
//! The pane is read by the client itself, on a thread of its own, through
//! the private server's socket the attach already uses: `capture-pane -e`
//! gives the screen with its SGR attributes and `display-message` in the
//! same command queue gives the cursor and the pane's effective colours.
//! No daemon round-trip and no fork on its writer
//! (T-857); a capture that reads the same as the last sends nothing.
//!
//! While the window shows a pane, the pane is asked to be the zone's size
//! (`resize-window`, which marks the window `manual`), so the agent lays
//! its screen out for the room it has — a pane nobody is attached to is
//! 80 by 24 otherwise. Never while a client is attached to it, and undone
//! (`window-size` unset, back to the server's `latest`) when the window
//! leaves the pane, which the attach handover does before it execs.
//!
//! Measured 2026-11-06 on Claude Code 2.1.319 under tmux 3.6a: every agent
//! pane runs on the alternate screen, so the visible screen is the whole
//! interface, and its foot reads, bottom up, two footer rows, a rule of
//! `─`, the `❯` row, a rule, and a status or spinner row; a dialog replaces
//! the box and is taller.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use mesimon_daemon::agents::agy::spinner::{self, is_spinner as is_agy_spinner};
use mesimon_daemon::agents::claude::composer::{
    agy_active_items_end, agy_fullscreen_view, agy_panel_under, has_agy_composer_ending_at,
    is_agy_active_row, is_agy_placeholder, is_rule, RULE_MIN,
};
use ratatui::style::{Color, Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// How often the pane is captured while the window shows it.
pub(crate) const EVERY: Duration = Duration::from_millis(200);
/// After a fit the agent redraws for its new size; a capture inside this
/// is its old screen cut to the new one. Claude Code 2.1.319, idle, redrew
/// within 12–20 ms of a `resize-window` (measured 2026-11-06); a busy turn
/// gets the margin.
const SETTLE: Duration = Duration::from_millis(60);
/// How long a capture of another size than the zone's is held back before
/// it is sent all the same: a fit refused while a client is attached, an
/// agent that never redraws.
const SIZE_WAIT: Duration = Duration::from_millis(1000);
/// How long the page waits for a window's first capture before it draws
/// the conversation without the pane (T-1156, the author: the jump when the
/// pane lands under rows already drawn "is subtle but very annoying"): a
/// fit, its settle and a capture take ~100 ms; a fit held back takes
/// `SIZE_WAIT`.
pub(crate) const GRACE: Duration = Duration::from_millis(1500);
/// The most rows of the pane that fade above the live rows.
pub(crate) const FADE_ROWS: usize = 4;
/// Rows of the pane's own context above the composer's rule kept live: the
/// status or spinner row Claude Code hangs there.
const CONTEXT_ROWS: usize = 1;
/// The window when the screen shows neither a composer nor a dialog.
const FALLBACK_ROWS: usize = 8;
/// How far above a dialog's marker row its top is looked for: a plan
/// approval is the whole screen (Claude Code 2.1.319, measured 2026-11-06).
const DIALOG_REACH: usize = 40;
/// How far below a composer's prompt row its bottom rule is looked for:
/// the typed words wrap inside the box.
const BOX_REACH: usize = 12;

/// One row of the pane: its styled runs, and its words for the seam search.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Row {
    pub runs: Vec<(String, Style)>,
    pub text: String,
}

impl Row {
    pub(crate) fn blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub(crate) fn unpainted_blank(&self) -> bool {
        self.blank()
            && self
                .runs
                .iter()
                .all(|(_, s)| s.bg.is_none() && !s.add_modifier.contains(Modifier::REVERSED))
    }
}

impl AsRef<str> for Row {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

/// One capture of the pane's screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Shot {
    pub rows: Vec<Row>,
    pub cols: u16,
    pub cursor: Option<(u16, u16)>,
    pub fg: Color,
    pub bg: Color,
    /// On a capture, a Claude Code session. Derived screens keep this
    /// only for a companion already present before hints were removed.
    pub claude: bool,
}

/// A visible cell background, including the default foreground exposed by
/// reverse video.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Background {
    Colour(Color),
    TerminalForeground,
}

/// A capture as the ticket page draws it (`App::live_page`): the capture
/// it was made of, held so its address names it, which reading was asked
/// (the trust dialog's or the page's), the screen and the trust dialog's
/// key row.
pub(crate) struct Paged {
    pub of: Rc<Shot>,
    pub trust: bool,
    pub page: Rc<Shot>,
    pub keys: Option<usize>,
    pub edge: Background,
}

impl Paged {
    pub(crate) fn of(shot: &Rc<Shot>, trust: bool) -> Self {
        let edge = shot.input_background();
        let (page, keys) = if trust { shot.for_trust() } else { (shot.for_page(), None) };
        Paged { of: Rc::clone(shot), trust, page: Rc::new(page), keys, edge }
    }
}

impl Shot {
    /// The first row of the live window: the context above the composer's
    /// top rule or agy's attached checklist; a dialog from its top
    /// (`dialog_top`); or the screen's last `FALLBACK_ROWS` rows with words
    /// when neither shape is on it.
    pub(crate) fn anchor(&self) -> usize {
        if let Some(p) = self.boxed_prompt() {
            if self.rows[p].text.starts_with('>') {
                let slot = self.agy_checklist_top(p - 1).unwrap_or(p - 1);
                return self
                    .agy_spinner_above(slot)
                    .map_or_else(|| slot.saturating_sub(CONTEXT_ROWS), |rows| rows.start);
            }
            return (p - 1).saturating_sub(CONTEXT_ROWS);
        }
        // Codex's composer (measured 2026-11-06, 0.166.0): a `›` row with no
        // rule on either side, the cursor on it, a blank row over it.
        if let Some(p) = self.cursor_prompt() {
            return p.saturating_sub(CONTEXT_ROWS);
        }
        let n = self.rows.len();
        if let Some(m) = (0..n).rev().find(|&i| is_marker(&self.rows[i].text)) {
            return self.dialog_top(m);
        }
        let end = self.rows.iter().rposition(|r| !r.unpainted_blank()).map_or(n, |e| e + 1);
        end.saturating_sub(FALLBACK_ROWS)
    }

    fn agy_checklist_top(&self, top: usize) -> Option<usize> {
        spinner::checklist_top(&self.rows, usize::from(self.cols), top)
    }

    fn agy_spinner_above(&self, below: usize) -> Option<std::ops::Range<usize>> {
        spinner::above(&self.rows, usize::from(self.cols), below)
    }

    /// agy's spinner over its box, when its words are among `drawn`'s
    /// (T-1638), the thinking block's row as the page draws it: the rows the
    /// spinner takes, and the row the page draws in their place, its frame
    /// and its clock. agy's spinner shows the thought's last line, its
    /// asterisks out, clipped to fit with dots; the block flattens the whole
    /// thought and cuts it with `…`. Never agy's own label (`spinner::is_chrome`),
    /// which a thought may open with.
    pub(crate) fn agy_spinner_saying(&self, drawn: &str) -> Option<(std::ops::Range<usize>, Row)> {
        let p = self.boxed_prompt().filter(|&p| self.rows[p].text.starts_with('>'))?;
        let slot = self.agy_checklist_top(p - 1).unwrap_or(p - 1);
        let rows = self.agy_spinner_above(slot)?;
        let text: Vec<&str> = self.rows[rows.clone()].iter().map(|r| r.text.as_str()).collect();
        let text = text.join(" ");
        let (words, clock) = spinner::prose_and_clock(&text);
        if spinner::is_chrome(words) {
            return None;
        }
        let squash = |t: &str| -> String {
            let t: String = t.chars().filter(|c| !c.is_whitespace() && *c != '*').collect();
            t.trim_end_matches(['.', '…']).to_string()
        };
        let (live, shown) = (squash(words), squash(drawn));
        let within = live.chars().count() >= CLIP_MIN && shown.contains(&live);
        if live.is_empty() || (live != shown && !within) {
            return None;
        }
        let first = &self.rows[rows.start];
        let inked = |row: &Row| row.runs.iter().find(|(t, _)| !t.trim().is_empty()).map(|r| r.1);
        let mark_style = inked(first).unwrap_or_default();
        let lead = &first.text[..first.text.len() - first.text.trim_start().len()];
        let braille = |c: &char| ('\u{2800}'..='\u{28ff}').contains(c);
        let mark: String = first.text.trim_start().chars().take_while(braille).collect();
        let mut row =
            Row { runs: vec![(format!("{lead}{mark}"), mark_style)], text: String::new() };
        if !clock.is_empty() {
            let last = &self.rows[rows.end - 1];
            let clock_style = last
                .runs
                .iter()
                .rev()
                .find(|(t, _)| !t.trim().is_empty())
                .map_or(mark_style, |r| r.1);
            row.runs.push((format!(" {clock}"), clock_style));
        }
        row.text = row.runs.iter().map(|(t, _)| t.as_str()).collect();
        Some((rows, row))
    }

    /// The composer's own prompt row, where the words are typed: the row
    /// under its top rule, or the unframed prompt row the cursor is on.
    /// `None` while a dialog has the box's place.
    pub(crate) fn prompt_row(&self) -> Option<usize> {
        self.boxed_prompt().or_else(|| self.cursor_prompt())
    }

    fn input_background(&self) -> Background {
        let fallback = Background::Colour(self.bg);
        let Some(prompt) = self.prompt_row() else { return fallback };
        let width = usize::from(self.cols);
        let mut colours = HashMap::new();
        let mut offset = 0;
        let mut count = |colour, cells| {
            if cells > 0 {
                let tally = colours.entry(colour).or_insert((0, offset));
                tally.0 += cells;
                offset += cells;
            }
        };
        for row in &self.rows[prompt..] {
            let mut left = width;
            for (text, style) in &row.runs {
                let cells = text.width().min(left);
                let colour = if style.add_modifier.contains(Modifier::REVERSED) {
                    match style.fg.unwrap_or(self.fg) {
                        Color::Reset => Background::TerminalForeground,
                        fg => Background::Colour(fg),
                    }
                } else {
                    Background::Colour(style.bg.unwrap_or(self.bg))
                };
                count(colour, cells);
                left -= cells;
            }
            count(fallback, left);
        }
        // A tie goes to the first colour seen at or below the prompt.
        colours
            .into_iter()
            .max_by_key(|(_, (cells, first))| (*cells, Reverse(*first)))
            .map_or(fallback, |(colour, _)| colour)
    }

    /// The composer's box (T-1156): its top rule to its bottom rule
    /// (Claude Code), or Codex's lone prompt row. `None` while a dialog has
    /// the box's place.
    pub(crate) fn box_rows(&self) -> Option<(usize, usize)> {
        if let Some(p) = self.ruled_prompt() {
            return Some((p - 1, self.bottom_rule(p)?));
        }
        if let Some((top, _, bottom, _)) = self.companion() {
            return Some((top, bottom));
        }
        self.cursor_prompt().map(|p| (p, p))
    }

    /// The rule that closes a box whose prompt row is `p`, within reach.
    fn bottom_rule(&self, p: usize) -> Option<usize> {
        (p + 1..(p + BOX_REACH).min(self.rows.len())).find(|&j| is_rule(&self.rows[j].text))
    }

    /// Whether the box holds words (T-1156). A placeholder is none: the
    /// agent draws it where the input starts and parks the cursor before it
    /// (the daemon's `composer::read` reads the same). `None` with no box.
    #[cfg(test)]
    pub(crate) fn box_holds(&self) -> Option<bool> {
        self.box_words().map(|(.., held)| held)
    }

    /// Where the box's words are, and whether it holds any (`box_holds`):
    /// its prompt row, the row under its last words (the bottom rule), and
    /// the column the words start in. One look for the box.
    fn box_words(&self) -> Option<(usize, usize, usize, bool)> {
        let (top, bottom) = self.box_rows()?;
        // Claude Code's prompt row is under its top rule; Codex's is the box.
        let p = top + usize::from(top != bottom);
        let row = self.box_part(top, p);
        let col = words_col(row);
        let first = row.chars().skip(col).collect::<String>();
        let wrapped = (p + 1..bottom).any(|i| !self.box_part(top, i).trim().is_empty());
        if first.trim_matches([' ', '\u{a0}']).is_empty() && !wrapped {
            return Some((p, bottom, col, false));
        }
        // The cursor parked at the input's start, past the mark and its
        // space (a no-break space on Claude Code 2.1.3xx), with nothing
        // wrapped under it: the words are the agent's placeholder. Focusing
        // agy's active-items list hides the cursor over the same placeholder.
        let parked = !wrapped
            && (self.cursor.is_some_and(|(x, y)| y as usize == p && (x as usize) <= col + 1)
                || (self.cursor.is_none() && row.starts_with('>') && is_agy_placeholder(&first)));
        Some((p, bottom, col, !parked))
    }

    /// The columns of Claude Code's box when its companion (`/buddy`,
    /// T-1874) stands beside it. `None` with no companion.
    pub(crate) fn beside_box(&self) -> Option<usize> {
        self.companion().map(|(.., cols)| cols)
    }

    /// The layout captured on Claude Code 2.1.347: three box rows and
    /// two footer rows share a 14-cell slot. The last row names the pet
    /// between no-break spaces. Two labelled rules alone are no evidence
    /// of a companion (T-1879). Leave other layouts to the ordinary peek.
    fn companion(&self) -> Option<(usize, usize, usize, usize)> {
        if !self.claude || self.ruled_prompt().is_some() {
            return None;
        }
        let p = self.cursor_prompt()?;
        let cols = usize::from(self.cols).checked_sub(14)?;
        if cols < RULE_MIN || !self.rows[p].text.starts_with(['❯', '!']) {
            return None;
        }
        let top = p.checked_sub(1)?;
        let [above, prompt, below, feet, mode] = self.rows.get(top..=p + 3)? else {
            return None;
        };
        let rule = |row: &Row| {
            let tail = row.text.trim_start_matches('─');
            let art = tail.trim();
            row.text.len() - tail.len() == cols * '─'.len_utf8()
                && tail.starts_with("  ")
                && !art.is_empty()
                && !art.contains(mesimon_core::text::is_cell_hazard)
        };
        if !rule(above) || !rule(below) {
            return None;
        }
        fn suffix(row: &Row, cols: usize) -> &str {
            row.text[within(&row.text, cols).len()..].trim_matches(' ')
        }
        let label = suffix(mode, cols);
        let name = label.strip_prefix('\u{a0}')?.strip_suffix('\u{a0}')?;
        (!name.trim().is_empty()
            && !suffix(prompt, cols).is_empty()
            && !suffix(feet, cols).is_empty())
        .then_some((top, p, p + 1, cols))
    }

    /// The right edge of the captured figure, including its name.
    pub(crate) fn art_edge(&self) -> usize {
        let Some((top, _, bottom, _)) = self.companion() else { return 0 };
        self.rows[top..=bottom + 2].iter().map(|r| r.text.width()).max().unwrap_or(0)
    }

    /// The screen without the companion's art on the box's own rows, cut
    /// to its `cols` columns: its box is then read by its rules
    /// (`ruled_prompt`), as one with no companion.
    pub(crate) fn without_art(&self, cols: usize) -> Shot {
        let mut shot = self.clone();
        shot.claude = false;
        if let Some((top, _, bottom, _)) = self.companion() {
            for row in &mut shot.rows[top..=bottom] {
                *row = split_row(row, cols).0;
            }
        }
        shot
    }

    /// Row `i` of the box whose top rule is row `top`, without the
    /// companion Claude Code draws beside the box (`/buddy`, T-1874): the
    /// box's own columns (`beside_box`). With no companion, the row.
    fn box_part(&self, top: usize, i: usize) -> &str {
        let text = &self.rows[i].text;
        match self.beside_box() {
            Some(cols) if top != i => within(text, cols),
            _ => text,
        }
    }

    /// The agent's input box is on this screen, with words in it or none.
    pub(crate) fn has_box(&self) -> bool {
        self.box_words().is_some()
    }

    /// The words in the box (T-1156): the prompt row's past its mark, and
    /// the rows its words wrapped onto, joined by a space. `None` with no
    /// box, or with nothing typed (`box_holds`).
    pub(crate) fn box_text(&self) -> Option<String> {
        let (p, bottom, col, true) = self.box_words()? else { return None };
        let top = p.saturating_sub(1);
        let first: String = self.box_part(top, p).chars().skip(col).collect();
        let rest = (p + 1..bottom).map(|i| self.box_part(top, i));
        let words: Vec<&str> =
            std::iter::once(first.as_str()).chain(rest).flat_map(str::split_whitespace).collect();
        Some(words.join(" "))
    }

    /// The screen as the ticket page draws it (T-1156): nothing under the
    /// box — Claude Code's footer, the person's status line, Codex's hints
    /// row; the page draws its own facts row there — and the agent's key
    /// hints out of its status rows (`strip_hints`), whose keys the page
    /// answers differently. A dialog in the box's place (T-1198) loses its
    /// key row (`Enter to select · Tab/Arrow keys to navigate · Esc to
    /// cancel`): on the page Enter opens the pane, Tab walks the links,
    /// the arrows pick a session and Esc leaves. That row stands under
    /// the selected option past a blank row, which no option's description
    /// does; a row that says more keeps it (a plan's `ctrl+g to edit in
    /// Nvim · ~/.claude/plans/plan.md` keeps the file). The rows under a
    /// framed dialog are chrome by position, as the rows under the box are.
    /// Its pointer and its tab row's arrows and lit tab go too, so the
    /// seam of such a screen is read off the pane's own (`anchor`).
    pub(crate) fn for_page(&self) -> Shot {
        let mut rows = self.rows.clone();
        let Some((top, bottom)) = self.box_rows() else {
            let n = rows.len();
            if let Some(m) = (0..n).rev().find(|&i| is_marker(&rows[i].text)) {
                // The page cannot move a dialog's pointer or change its
                // tab (T-1198, the author: "still gives the impression
                // you can navigate"): the pointer goes from a numbered
                // option, its words in the plain ink, and the tab row over
                // it loses its arrows and its selected tab's ground.
                if is_option(&rows[m].text) {
                    rows[m] = unpointed(&rows[m]);
                    for row in &mut rows[self.dialog_top(m)..m] {
                        if is_tabs(&row.text) {
                            *row = plain_tabs(row);
                        }
                    }
                }
                let mut under_frame = false;
                for (i, row) in rows.iter_mut().enumerate().take(n).skip(m + 1) {
                    if under_frame || self.rows[i - 1].blank() {
                        *row = cut_hints(&self.rows[i], true);
                    }
                    under_frame |= self.rows[i].text.trim_start().starts_with('╰');
                }
            }
            return Shot { rows, claude: false, ..*self };
        };
        for row in rows.iter_mut().take(top) {
            *row = strip_hints(row);
        }
        // agy's `└ Tip: …` decoration sits directly under its live braille
        // spinner above the composer or attached checklist (T-1536): strip it
        // and any key hints on that spinner only on agy panes, so `└ Tip:`
        // prose on Claude or Codex (or in scrollback) stays untouched.
        if top != bottom && self.rows[top + 1].text.starts_with('>') {
            let slot = self.agy_checklist_top(top).unwrap_or(top);
            if let Some(spinner_rows) = self.agy_spinner_above(slot) {
                for row in &mut rows[spinner_rows.end..slot] {
                    if spinner::is_tip(row.text.trim_start()) {
                        *row = Row::default();
                    }
                }
                for row in &mut rows[spinner_rows] {
                    *row = cut_hints(row, false);
                }
            }
        }
        // A named session's top rule carries the name (T-1187); the page
        // draws the box without it, open or closed.
        let beside = self.beside_box();
        if top != bottom && beside.is_none() {
            rows[top] = nameless(&rows[top]);
        }
        // Claude Code's session survey (`How is Claude doing this session?
        // (optional)` over `1: Bad  2: Fine  3: Good  0: Dismiss`) asks
        // for keys the page answers differently, wherever it stands: its
        // options row goes, and the question over it.
        for i in 0..rows.len() {
            if (top..=bottom).contains(&i) || !is_survey_keys(&rows[i].text) {
                continue;
            }
            rows[i] = Row::default();
            if i > 0 && is_survey_question(&rows[i - 1].text) {
                rows[i - 1] = Row::default();
            }
        }
        // Under the box the rows are the agent's chrome by position: the
        // person's status line, which stays as they set it, and the mode
        // and hints row, whose key hints come out wherever they stand
        // (`⏵⏵ auto mode on (shift+tab to cycle)`, Codex's `← for agents
        // · ? for shortcuts`); a row of hints alone goes.
        // agy draws its active items (timers, tasks, subagents) between the
        // composer's bottom rule and another rule. On the page that would put
        // them between the closed "ask agent" rule and a second edge, as if
        // they were the input.
        let roster_end = self.agy_roster_end(top, bottom);
        let footer = |row: &Row| {
            if row.text.trim_start().starts_with("Keyboard:") {
                Row::default()
            } else {
                cut_hints(row, true)
            }
        };
        for (i, row) in rows.iter_mut().enumerate().skip(roster_end.unwrap_or(bottom) + 1) {
            // Only the feet and name stand beside the footer. Below
            // them, removing a hint moves the entire row's words left.
            *row = match beside.filter(|_| i <= bottom + 2) {
                Some(cols) => {
                    let (own, art) = split_row(row, cols);
                    beside_row(footer(&own), art, cols)
                }
                None => footer(row),
            };
        }
        // Codex's box is its prompt row alone: the page frames it with rules
        // of its own, the blank row over it and the one under it, so it
        // closes and opens as Claude Code's does and the field's delivery
        // row has the row it covers. A page rule has words and no runs,
        // which no parsed row has: an agent's own row of hyphens is never
        // taken for one.
        if top == bottom {
            let rule = page_rule(self.cols);
            if top > 0 && rows[top - 1].unpainted_blank() {
                rows[top - 1] = rule.clone();
            }
            match rows.get_mut(top + 1) {
                Some(under) if under.unpainted_blank() => *under = rule,
                _ => rows.insert(top + 1, rule),
            }
        }
        Shot { rows, claude: beside.is_some(), ..*self }
    }

    /// The rule directly under agy's `ActiveItemsModel` status rows (timers,
    /// tasks, subagents, and overflow counts).
    fn agy_roster_end(&self, top: usize, bottom: usize) -> Option<usize> {
        if top == bottom || !self.rows[top + 1].text.starts_with('>') {
            return None;
        }
        agy_active_items_end(&self.rows, bottom)
    }

    /// Whether an agy inline panel (`/artifact`, `/mcp`, `/tasks`, `/agents`,
    /// `/config`, `/model`) or full-screen view (`ArtifactDetailModel`,
    /// `TaskDetailModel`, `SubagentDetailModel`) owns the pane's keys.
    pub(crate) fn agy_menu_open(&self) -> bool {
        match self.box_rows() {
            Some((top, bottom)) => {
                top != bottom
                    && self.rows[top + 1].text.starts_with('>')
                    && agy_panel_under(&self.rows, bottom)
            }
            None => agy_fullscreen_view(&self.rows),
        }
    }

    /// During a repaint agy's pane can be blank or show only the footer
    /// from its last composer. Match those rows in order so a new dialog
    /// or conversation row takes effect immediately.
    fn agy_redraw_of(&self, previous: &Shot) -> bool {
        let Some((top, bottom)) = previous.box_rows() else { return false };
        if top == bottom
            || !previous.rows[top + 1].text.starts_with('>')
            || agy_panel_under(&previous.rows, bottom)
        {
            return false;
        }
        let footer = previous.agy_roster_end(top, bottom).unwrap_or(bottom) + 1;
        let mut old = previous.rows[footer..].iter();
        self.rows
            .iter()
            .filter(|row| !row.blank())
            .all(|row| old.any(|r| r.text.split_whitespace().eq(row.text.split_whitespace())))
    }

    /// Display order and the first live row in it. Move agy's active items
    /// above the ask field, drop their trailing divider, and omit any blank
    /// tip row `strip_hints` left between agy's live spinner and its box.
    /// The capture's row indices still identify the prompt, its cursor and
    /// both rules.
    pub(crate) fn page_view(
        &self,
        anchor: usize,
        boxed: Option<(usize, usize, usize)>,
    ) -> (Vec<usize>, usize) {
        let mut view = self.view();
        if let Some((top, p, bottom)) = boxed {
            if top != bottom
                && self.rows[p].text.starts_with('>')
                && self.rows.get(anchor).is_some_and(|r| is_agy_spinner(&r.text))
            {
                view.retain(|&row| {
                    !(anchor < row && row < top && self.rows[row].unpainted_blank())
                });
            }
        }
        let at = view.partition_point(|&row| row < anchor);
        let Some((top, _, bottom)) = boxed else { return (view, at) };
        let Some(end) = self.agy_roster_end(top, bottom) else { return (view, at) };
        let start = view.partition_point(|&row| row < top);
        let roster = view.partition_point(|&row| row <= bottom);
        let divider = view.partition_point(|&row| row < end);
        view[start..divider].rotate_left(roster - start);
        view.remove(divider);
        (view, at)
    }

    /// The folder trust dialog as the ticket page draws it (T-1167), with
    /// the row the page sets its own keys in. The page cannot move the
    /// dialog's pointer and its Enter opens the pane, where the next Enter
    /// answers the option the pointer is on (`No, exit` on Claude Code):
    /// so the pointer goes, the option keeping its words in the plain ink,
    /// and the dialog's key row (`Enter to confirm · Esc to cancel`,
    /// Codex's `enter continue · esc back`) becomes a page rule, its index
    /// returned. A dialog with no key row gets the rule under its last
    /// words, past a blank. Rows are only added at the end, so the seam is
    /// the pane's own screen's (`anchor` finds it by the pointer). No dialog on the screen: the screen as
    /// `for_page` has it, and no row.
    pub(crate) fn for_trust(&self) -> (Shot, Option<usize>) {
        let n = self.rows.len();
        let Some(m) = (0..n).rev().find(|&i| is_marker(&self.rows[i].text)) else {
            return (self.for_page(), None);
        };
        let mut rows = self.rows.clone();
        rows[m] = unpointed(&rows[m]);
        let rule = page_rule(self.cols);
        let last = rows.iter().rposition(|r| !r.blank()).unwrap_or(m);
        let keys = if last > m && is_dialog_keys(&rows[last].text) {
            rows[last] = rule;
            last
        } else {
            rows.truncate(last + 1);
            rows.push(Row::default());
            rows.push(rule);
            last + 2
        };
        (Shot { rows, claude: false, ..*self }, Some(keys))
    }

    /// The box on a screen `for_page` made (T-1156): its top rule, its
    /// prompt row and its bottom rule — Codex's the page's own, the top one
    /// only where a blank row stood over the prompt.
    pub(crate) fn page_box(&self) -> Option<(usize, usize, usize)> {
        let (top, bottom) = self.box_rows()?;
        if top != bottom {
            return Some((top, top + 1, bottom));
        }
        let page_rule = |i: usize| self.rows.get(i).is_some_and(is_page_rule);
        let p = top;
        let up = if p > 0 && page_rule(p - 1) { p - 1 } else { p };
        page_rule(p + 1).then_some((up, p, p + 1))
    }

    /// Claude Code's composer: a prompt row under a rule, with a rule
    /// below it (the box's bottom, under any wrapped words). A question's
    /// `❯ 4. Chat about this` sits under a rule with none below it, and
    /// is a numbered option besides. agy's (T-1250) is the same shape round
    /// a `>` row, read with two rules of the same length, since agy echoes
    /// each prompt in history as a `>` row under a shorter rule.
    fn boxed_prompt(&self) -> Option<usize> {
        self.ruled_prompt().or_else(|| self.companion().map(|(_, p, ..)| p))
    }

    /// `boxed_prompt` by the rules alone, a companion's box aside.
    fn ruled_prompt(&self) -> Option<usize> {
        let n = self.rows.len();
        (1..n).rev().find(|&i| {
            let t = &self.rows[i].text;
            if !is_rule(&self.rows[i - 1].text) {
                return false;
            }
            if is_prompt(t) && !is_option(t) {
                return self.bottom_rule(i).is_some();
            }
            if !t.starts_with('>') {
                return false;
            }
            let Some(bottom) = self.bottom_rule(i) else { return false };
            let width = |j: usize| self.rows[j].text.trim().chars().count();
            width(i - 1) == width(bottom)
                && !(i + 1..bottom).any(|j| self.rows[j].text.trim_start().starts_with(['▸', '●']))
                && !(is_agy_active_row(t).0 && has_agy_composer_ending_at(&self.rows, i - 1))
        })
    }

    /// The prompt row the pane's cursor sits on, at the screen's left edge
    /// — a composer, never a dialog's option: a question parks the cursor
    /// on its selected `❯ 1. Teal` (measured 2026-11-06).
    fn cursor_prompt(&self) -> Option<usize> {
        let (_, cy) = self.cursor?;
        let row = self.rows.get(cy as usize)?;
        let t = &row.text;
        (is_prompt(t) && !is_option(t) && !t.starts_with([' ', '│'])).then_some(cy as usize)
    }

    /// A dialog's first row, from its selected option `m` up: the topmost
    /// rule or frame corner before the transcript's last mark (`is_mark`)
    /// — a plan approval's top rule is twenty rows over its options, past
    /// the plan's box and a run of padding — else the first row with words
    /// after that mark, which is a Codex dialog's heading.
    fn dialog_top(&self, m: usize) -> usize {
        let floor = m.saturating_sub(DIALOG_REACH);
        let mut top = None;
        let mut from = floor;
        for i in (floor..m).rev() {
            let t = self.rows[i].text.trim_start();
            if is_mark(t) {
                from = i + 1;
                break;
            }
            if is_rule(t) || t.starts_with('╭') {
                top = Some(i);
            }
        }
        top.unwrap_or_else(|| (from..m).find(|&i| !self.rows[i].blank()).unwrap_or(m))
    }

    /// The rows the page draws, top to bottom, by their index on the
    /// screen: down to the last row with words or a painted background.
    /// A run of unpainted blank rows is drawn as one.
    pub(crate) fn view(&self) -> Vec<usize> {
        let Some(end) = self.rows.iter().rposition(|r| !r.unpainted_blank()) else {
            return Vec::new();
        };
        let mut out: Vec<usize> = Vec::with_capacity(end + 1);
        for i in 0..=end {
            if self.rows[i].unpainted_blank()
                && out.last().is_some_and(|&p| self.rows[p].unpainted_blank())
            {
                continue;
            }
            out.push(i);
        }
        out
    }
}

/// A dialog's selected option without its pointer: a space where the mark
/// stood, the words in the plain ink the other options have.
fn unpointed(row: &Row) -> Row {
    let lead = row.text.chars().take_while(|c| matches!(c, ' ' | '│')).count();
    let plain: String = row
        .text
        .chars()
        .enumerate()
        .map(|(i, c)| if i == lead { ' ' } else { c })
        .collect::<String>()
        .trim_end()
        .to_string();
    Row { runs: vec![(plain.clone(), Style::default())], text: plain }
}

/// A question's tab row: `☐ Accent` alone, or `←  ☐ Color  ☒ Toppings
/// ✔ Submit  →` (Claude Code 2.1.287).
fn is_tabs(t: &str) -> bool {
    let t = t.trim();
    let t = t.strip_prefix('←').unwrap_or(t).trim_start();
    t.starts_with(['☐', '☒']) || t.starts_with("✔ Submit")
}

/// A tab row as the page draws it (T-1198): the arrows at its ends are
/// spaces, and the selected tab's ground and reverse video are gone, its
/// name in the plain ink.
fn plain_tabs(row: &Row) -> Row {
    let mut out = Row::default();
    for (text, style) in &row.runs {
        let text = text.replace(['←', '→'], " ");
        let lit = style.bg.is_some() || style.add_modifier.contains(Modifier::REVERSED);
        let style = if lit { Style::default() } else { *style };
        out.text.push_str(&text);
        match out.runs.last_mut() {
            Some((t, s)) if *s == style => t.push_str(&text),
            _ => out.runs.push((text, style)),
        }
    }
    out
}

/// A pane ink's fixed colour, for the page to weigh against its ground:
/// an RGB ink, or one of xterm's 240 fixed indices. The first sixteen and
/// the named colours are the terminal's palette, which the page cannot
/// read.
pub(crate) fn fixed_rgb(c: Color) -> Option<(u8, u8, u8)> {
    match c {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Indexed(n) if n >= 16 => match indexed_rgb(n) {
            Color::Rgb(r, g, b) => Some((r, g, b)),
            _ => None,
        },
        _ => None,
    }
}

/// WCAG's contrast ratio of two colours, 1 (the same) to 21.
pub(crate) fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f32 {
    let lum = |(r, g, b): (u8, u8, u8)| {
        let lin = |v: u8| {
            let c = f32::from(v) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    };
    let (la, lb) = (lum(a), lum(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// A row's words past a dialog frame's left edge and the pad after it.
fn unframed(t: &str) -> &str {
    t.trim_start_matches([' ', '│'])
}

/// The column a prompt row's words start in: past its frame, its mark and
/// the one space after the mark — where the agent puts what is typed.
pub(crate) fn words_col(t: &str) -> usize {
    let lead = t.chars().take_while(|c| matches!(c, ' ' | '│')).count();
    let rest = unframed(t);
    let mark = rest.chars().next().map_or(0, |c| c.len_utf8());
    lead + usize::from(mark > 0) + usize::from(rest[mark..].starts_with(' '))
}

/// The marks Claude Code's status rows open with (T-1156): its spinner
/// frames and the tool result's elbow. Only these rows carry its key hints
/// on screen; prose and prompts never pass through `strip_hints`.
const CHROME: &[char] = &['✻', '✶', '✳', '✢', '✽', '·', '⎿'];

/// A status row with the agent's key hints taken out (T-1156): a
/// parenthesised group whose every `·` segment is a hint goes whole, with
/// the space before it (`(ctrl+o to expand)`); a group that also says
/// something keeps it (`(12s · esc to interrupt)` reads `(12s)`); a `⎿ Tip:`
/// row goes. Any other row is returned as it came.
pub(crate) fn strip_hints(row: &Row) -> Row {
    let lead = row.text.trim_start();
    // `·` is a spinner frame and a bullet both: only a spinner row's
    // `Verbing…` makes it chrome.
    if !lead.starts_with(CHROME) || (lead.starts_with('·') && !lead.contains('…')) {
        return row.clone();
    }
    if lead.trim_start_matches(['⎿', ' ', '\u{a0}']).starts_with("Tip:") {
        return Row::default();
    }
    cut_hints(row, false)
}

/// The key hints cut out of a row known to be chrome: every parenthesised
/// group's hint segments, and with `bare` the row's own `·` segments
/// outside any parentheses too (the rows under the box). A row left with
/// nothing is blank.
fn cut_hints(row: &Row, bare: bool) -> Row {
    if row.blank() {
        return row.clone();
    }
    let chars: Vec<char> = row.text.chars().collect();
    let mut cut: Vec<std::ops::Range<usize>> = Vec::new();
    let hint = |&(a, b): &(usize, usize)| is_hint(&chars[a..b].iter().collect::<String>());
    // The hint segments of `segs`, with their separators: the one before,
    // or after for the first.
    let cut_segments = |segs: &[(usize, usize)], cut: &mut Vec<std::ops::Range<usize>>| {
        for (k, seg) in segs.iter().enumerate() {
            if !hint(seg) {
                continue;
            }
            let (a, b) = *seg;
            if k > 0 {
                let sep = segs[k - 1].1;
                let from = if sep > 0 && chars[sep - 1] == ' ' { sep - 1 } else { sep };
                cut.push(from..b);
            } else if let Some(next) = segs.get(k + 1) {
                // The row's indent stays with the words left on it.
                let a = (a..b).find(|&j| chars[j] != ' ').unwrap_or(a);
                let to = if chars.get(next.0) == Some(&' ') { next.0 + 1 } else { next.0 };
                cut.push(a..to);
            } else {
                cut.push(a..b);
            }
        }
    };
    let mut i = 0;
    while let Some(open) = (i..chars.len()).find(|&j| chars[j] == '(') {
        let Some(close) = (open + 1..chars.len()).find(|&j| chars[j] == ')') else { break };
        // The group's segments, split at its `·` separators.
        let mut segs: Vec<(usize, usize)> = Vec::new();
        let mut from = open + 1;
        for (j, c) in chars.iter().enumerate().take(close + 1).skip(open + 1) {
            if j == close || *c == '·' || *c == '∙' {
                segs.push((from, j));
                from = j + 1;
            }
        }
        if segs.iter().all(hint) {
            let start = if open > 0 && chars[open - 1] == ' ' { open - 1 } else { open };
            cut.push(start..close + 1);
        } else {
            cut_segments(&segs, &mut cut);
        }
        i = close + 1;
    }
    if bare {
        // The row's own segments, outside any parentheses. A padded gap
        // also separates columns, e.g. Codex's shortcuts and warning count.
        let mut segs: Vec<(usize, usize)> = Vec::new();
        let (mut from, mut depth) = (0, 0u32);
        for (j, c) in chars.iter().enumerate() {
            let column_gap =
                *c == ' ' && j > from && chars[j - 1] != ' ' && chars.get(j + 1) == Some(&' ');
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ if depth == 0 && (matches!(c, '·' | '∙') || column_gap) => {
                    segs.push((from, j));
                    from = j + 1;
                }
                _ => {}
            }
        }
        segs.push((from, chars.len()));
        if segs.iter().all(|s| hint(s) || chars[s.0..s.1].iter().all(|c| c.is_whitespace())) {
            return Row::default();
        }
        cut_segments(&segs, &mut cut);
    }
    if cut.is_empty() {
        return row.clone();
    }
    let keep = |c: usize| !cut.iter().any(|r| r.contains(&c));
    let mut out = Row::default();
    let mut at = 0;
    for (text, style) in &row.runs {
        let kept: String =
            text.chars().enumerate().filter(|(k, _)| keep(at + k)).map(|(_, c)| c).collect();
        at += text.chars().count();
        if !kept.is_empty() {
            out.text.push_str(&kept);
            out.runs.push((kept, *style));
        }
    }
    out
}

/// A row of numbered keys and nothing else (T-1156): `1: Bad   2: Fine
/// 3: Good   0: Dismiss`, the session survey's. Two groups at least, each
/// a digit, a colon and a word.
fn is_survey_keys(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.len() >= 4
        && words.len().is_multiple_of(2)
        && words.chunks(2).all(|pair| {
            let key = pair[0].strip_suffix(':').unwrap_or_default();
            !key.is_empty()
                && key.chars().all(|c| c.is_ascii_digit())
                && pair[1].chars().all(char::is_alphabetic)
        })
}

/// The row a survey asks on: a question, or marked optional.
fn is_survey_question(text: &str) -> bool {
    let t = text.trim_end();
    !t.is_empty() && (t.ends_with('?') || t.to_lowercase().ends_with("(optional)"))
}

/// One `·` segment of a status row's parentheses that names a key and what
/// it does: `esc to interrupt`, `ctrl+o to expand`, `shift+tab to cycle`,
/// `? for shortcuts`, `Press Esc again to clear`; a dialog's `↑/↓ to
/// navigate` and `Tab/Arrow keys to navigate` name two.
fn is_hint(seg: &str) -> bool {
    let s = seg.trim().to_lowercase();
    let s = s.strip_prefix("press ").unwrap_or(&s);
    let Some((key, rest)) = s.split_once(' ') else { return false };
    let rest = rest.strip_prefix("again ").unwrap_or(rest);
    let rest = rest.strip_prefix("keys ").unwrap_or(rest);
    let Some(what) = rest.strip_prefix("to ").or_else(|| rest.strip_prefix("for ")) else {
        return false;
    };
    if what.trim().is_empty() {
        return false;
    }
    if key.chars().count() > 1 && key.contains('/') {
        return key.split('/').all(is_key);
    }
    is_key(key)
}

/// One key as an agent spells it: `esc`, `ctrl+o`, `shift+tab`, `↑`, `?`, `f2`.
fn is_key(key: &str) -> bool {
    let mut parts: Vec<&str> = key.split('+').collect();
    let last = parts.pop().unwrap_or_default();
    let mods = ["ctrl", "shift", "alt", "cmd", "opt", "option", "meta"];
    let named = [
        "esc",
        "tab",
        "enter",
        "return",
        "space",
        "backspace",
        "delete",
        "up",
        "down",
        "left",
        "right",
        "↑",
        "↓",
        "←",
        "→",
        "arrow",
        "?",
    ];
    let function_key = matches!(last.as_bytes(), [b'f', b'1'..=b'9'] | [b'f', b'1', b'0'..=b'2']);
    parts.iter().all(|m| mods.contains(m))
        && (named.contains(&last) || last.chars().count() == 1 || function_key)
}

/// A dialog's own key row (T-1167): Claude Code's `Enter to confirm · Esc
/// to cancel`, Codex's `enter continue · esc back` — Enter and Esc named
/// together, with nothing else on the row that is not a hint.
fn is_dialog_keys(t: &str) -> bool {
    let t = t.trim().to_lowercase();
    t.starts_with("enter") && t.contains("esc") && t.split_whitespace().count() <= 10
}

/// A composer rule without a session's name (T-1187): `─` across the
/// name's cells too, in the rule's own ink. A rule with no name is itself.
fn nameless(row: &Row) -> Row {
    let text = row.text.trim_end();
    let lead = text.len() - text.trim_start().len();
    if text[lead..].chars().all(|c| c == '─') {
        return row.clone();
    }
    let ink = row.runs.iter().find(|(s, _)| s.contains('─')).map_or_else(Style::default, |r| r.1);
    let rule = "─".repeat(unicode_width::UnicodeWidthStr::width(&text[lead..]));
    let text = format!("{}{rule}", &text[..lead]);
    let mut runs = Vec::new();
    if lead > 0 {
        runs.push((text[..lead].to_string(), Style::default()));
    }
    runs.push((rule, ink));
    Row { runs, text }
}

/// Measure whole prefixes at grapheme boundaries. Adjacent clusters
/// can share a cell, as Lam and Alef do.
fn within(text: &str, cols: usize) -> &str {
    for (i, glyph) in text.grapheme_indices(true) {
        if text[..i + glyph.len()].width() > cols {
            return &text[..i];
        }
    }
    text
}

/// Find the boundary once, then split the styled runs at that byte.
pub(crate) fn split_row(row: &Row, cols: usize) -> (Row, Row) {
    let (mut head, mut tail) = (Row::default(), Row::default());
    let mut left = within(&row.text, cols).len();
    for (text, style) in &row.runs {
        let cut = &text[..left.min(text.len())];
        left -= cut.len();
        for (part, out) in [(cut, &mut head), (&text[cut.len()..], &mut tail)] {
            if !part.is_empty() {
                out.text.push_str(part);
                out.runs.push((part.to_string(), *style));
            }
        }
    }
    (head, tail)
}

/// `own` padded with spaces in its last style to cell `at`, then `art`: a
/// row with a companion's cells set back at the cell they stood at
/// (T-1874), the width of the head `split_row` cut them from.
fn beside_row(own: Row, art: Row, at: usize) -> Row {
    if art.text.is_empty() {
        return own;
    }
    let mut out = own;
    let pad = at.saturating_sub(out.text.width());
    if pad > 0 {
        let style = out.runs.last().map_or_else(Style::default, |r| r.1);
        out.text.push_str(&" ".repeat(pad));
        out.runs.push((" ".repeat(pad), style));
    }
    out.text.push_str(&art.text);
    out.runs.extend(art.runs);
    out
}

/// The page's own rule across a screen `cols` wide: words and no runs,
/// which no parsed row has.
fn page_rule(cols: u16) -> Row {
    Row { runs: Vec::new(), text: "-".repeat(cols as usize) }
}

/// A rule the page drew into a screen (`Shot::for_page`): words, no runs.
pub(crate) fn is_page_rule(row: &Row) -> bool {
    row.runs.is_empty() && !row.text.is_empty() && row.text.chars().all(|c| c == '-')
}

/// The composer's row: Claude Code's `❯` (`!` in bash mode, T-876), Codex's `›`.
fn is_prompt(t: &str) -> bool {
    let t = unframed(t);
    t.starts_with('❯') || t.starts_with('›') || t.starts_with('!')
}

/// A dialog's selected option: the marker, a space, the option's words.
fn is_marker(t: &str) -> bool {
    let t = unframed(t);
    (t.starts_with("❯ ") || t.starts_with("› ")) && t.chars().count() > 2
}

/// A numbered option row: the marker, then `1.`, `12.` (a question's, an
/// approval's, a plan's).
fn is_option(t: &str) -> bool {
    let t = unframed(t);
    let Some(rest) = t.strip_prefix(['❯', '›']) else { return false };
    let rest = rest.trim_start();
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    digits > 0 && rest[digits..].starts_with('.')
}

/// A row the transcript part of the screen begins with: Claude Code's
/// message and tool marks, its spinners and a box's foot; Codex's bullet.
/// A dialog is never above one of these.
fn is_mark(t: &str) -> bool {
    t.starts_with(['⏺', '⎿', '•', '▔', '✻', '✶', '✳', '✢', '✽'])
}

/// The shortest spinner words read as a clip of a longer thought: agy's own
/// labels (`Thinking`, `Reading file`) open thoughts too.
const CLIP_MIN: usize = 12;

/// The shortest row the fade drops as already said: "ok" or "Done." is
/// in every conversation, and saying it twice costs less than dropping a
/// fresh one.
const REPEAT_MIN: usize = 8;

/// The marks a row opens with, on the pane (Claude Code's message, tool
/// and prompt marks, Codex's bullet and prompt, the spinners) and on the
/// page (a person's quote bar, its ASCII form, a list bullet).
const MARKS: &[char] =
    &['⏺', '⎿', '❯', '›', '•', '▎', '>', '!', '✻', '✶', '✳', '✢', '✽', '·', '*', '-'];

/// A row's words, for telling the pane's rows from the conversation's: its
/// leading marks gone and its spaces collapsed, so a sentence wrapped at
/// the pane's width and at the zone's reads the same.
pub(crate) fn words_of(t: &str) -> String {
    let t = t.trim_start().trim_start_matches(MARKS);
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What the conversation's newest rows say, as one run of words: a pane row
/// whose words are in it is a row the page already shows (T-1143, the
/// author: "last sentence is duplicated"). Asterisks out: the pane draws a
/// thought's bold, the transcript spells it.
pub(crate) struct Said(String);

impl Said {
    pub(crate) fn of<'a>(rows: impl Iterator<Item = &'a str>) -> Said {
        let words: Vec<String> =
            rows.map(|r| words_of(r).replace('*', "")).filter(|w| !w.is_empty()).collect();
        Said(words.join(" "))
    }

    /// Whether `row`'s words are already said. A short row never is. A row
    /// the pane clipped (agy's `...`) is said by its words before the cut
    /// (T-1651), wherever the page cut its own row of them.
    pub(crate) fn holds(&self, row: &str) -> bool {
        let w = words_of(row).replace('*', "");
        let w = w.trim_end_matches(['.', '…', '~']).trim_end();
        w.chars().count() >= REPEAT_MIN && self.0.contains(w)
    }
}

/// How much of a fade row's colour is kept: row `r` of `f`, top first.
pub(crate) fn fade_keep(r: usize, f: usize) -> f64 {
    (r as f64 + 1.0) / (f as f64 + 1.0)
}

// ---------------------------------------------------------------------------
// The escapes
// ---------------------------------------------------------------------------

/// tmux's capture, one row per line, its SGR sequences folded into runs.
/// Every other escape is dropped; the words cross `scrub_text`.
pub(crate) fn parse(raw: &str) -> Vec<Row> {
    // tmux emits a change of attributes only when the grid style changes,
    // even across a row boundary.
    let mut style = Style::default();
    raw.lines().map(|line| parse_styled_row(line, &mut style)).collect()
}

#[cfg(test)]
fn parse_row(line: &str) -> Row {
    parse_styled_row(line, &mut Style::default())
}

fn parse_styled_row(line: &str, style: &mut Style) -> Row {
    let mut row = Row::default();
    let mut run = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            run.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                let mut params = String::new();
                let mut fin = None;
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        fin = Some(c);
                        break;
                    }
                    params.push(c);
                }
                if fin == Some('m') {
                    flush(&mut row, &mut run, *style);
                    *style = sgr(*style, &params);
                }
            }
            Some(']') => {
                let mut prev = '\0';
                for c in chars.by_ref() {
                    if c == '\x07' || (prev == '\x1b' && c == '\\') {
                        break;
                    }
                    prev = c;
                }
            }
            _ => {}
        }
    }
    flush(&mut row, &mut run, *style);
    row
}

fn flush(row: &mut Row, run: &mut String, style: Style) {
    if run.is_empty() {
        return;
    }
    // `scrub_text`, not `scrub_cells`: the pane's rules and boxes are the
    // picture, and the window is a position-scoped exception to the L1 law
    // the way the shin is (`App::live_rect`). Controls and format hazards
    // still go.
    let clean = mesimon_core::text::scrub_text(run);
    run.clear();
    if clean.is_empty() {
        return;
    }
    row.text.push_str(&clean);
    match row.runs.last_mut() {
        Some((t, s)) if *s == style => t.push_str(&clean),
        _ => row.runs.push((clean, style)),
    }
}

/// One SGR sequence applied to `st`. tmux joins its codes with `;` and
/// spells an underline style `4:n`; the first number of each piece is read.
fn sgr(mut st: Style, params: &str) -> Style {
    let nums: Vec<u16> = params
        .split(';')
        .map(|p| p.split(':').next().unwrap_or("0").parse().unwrap_or(0))
        .collect();
    let mut i = 0;
    while i < nums.len() {
        match nums[i] {
            0 => st = Style::default(),
            1 => st = st.add_modifier(Modifier::BOLD),
            2 => st = st.add_modifier(Modifier::DIM),
            3 => st = st.add_modifier(Modifier::ITALIC),
            4 => st = st.add_modifier(Modifier::UNDERLINED),
            5 => st = st.add_modifier(Modifier::SLOW_BLINK),
            7 => st = st.add_modifier(Modifier::REVERSED),
            8 => st = st.add_modifier(Modifier::HIDDEN),
            9 => st = st.add_modifier(Modifier::CROSSED_OUT),
            22 => st = st.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => st = st.remove_modifier(Modifier::ITALIC),
            24 => st = st.remove_modifier(Modifier::UNDERLINED),
            25 => st = st.remove_modifier(Modifier::SLOW_BLINK),
            27 => st = st.remove_modifier(Modifier::REVERSED),
            28 => st = st.remove_modifier(Modifier::HIDDEN),
            29 => st = st.remove_modifier(Modifier::CROSSED_OUT),
            n @ 30..=37 => st = st.fg(ansi(n - 30, false)),
            39 => st.fg = None,
            n @ 40..=47 => st = st.bg(ansi(n - 40, false)),
            49 => st.bg = None,
            n @ 90..=97 => st = st.fg(ansi(n - 90, true)),
            n @ 100..=107 => st = st.bg(ansi(n - 100, true)),
            n @ (38 | 48 | 58) => {
                let (colour, used) = match nums.get(i + 1) {
                    Some(5) => (nums.get(i + 2).map(|&c| Color::Indexed(c as u8)), 2),
                    Some(2) => (
                        match (nums.get(i + 2), nums.get(i + 3), nums.get(i + 4)) {
                            (Some(&r), Some(&g), Some(&b)) => {
                                Some(Color::Rgb(r as u8, g as u8, b as u8))
                            }
                            _ => None,
                        },
                        4,
                    ),
                    _ => (None, 0),
                };
                match (n, colour) {
                    (38, Some(c)) => st = st.fg(c),
                    (48, Some(c)) => st = st.bg(c),
                    _ => {}
                }
                i += used;
            }
            _ => {}
        }
        i += 1;
    }
    st
}

fn ansi(n: u16, bright: bool) -> Color {
    match (n, bright) {
        (0, false) => Color::Black,
        (1, false) => Color::Red,
        (2, false) => Color::Green,
        (3, false) => Color::Yellow,
        (4, false) => Color::Blue,
        (5, false) => Color::Magenta,
        (6, false) => Color::Cyan,
        (7, false) => Color::Gray,
        (0, true) => Color::DarkGray,
        (1, true) => Color::LightRed,
        (2, true) => Color::LightGreen,
        (3, true) => Color::LightYellow,
        (4, true) => Color::LightBlue,
        (5, true) => Color::LightMagenta,
        (6, true) => Color::LightCyan,
        _ => Color::White,
    }
}

/// tmux's `colour_tostring` spelling. Default, terminal and a missing
/// format on older tmux all use the outer terminal's default.
fn pane_colour(value: &str) -> Color {
    if let Some(hex) = value.strip_prefix('#').filter(|h| h.len() == 6) {
        if let Ok(rgb) = u32::from_str_radix(hex, 16) {
            return Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
        }
    }
    if let Some(index) = value.strip_prefix("colour").and_then(|n| n.parse::<u8>().ok()) {
        return Color::Indexed(index);
    }
    let (name, bright) = value.strip_prefix("bright").map_or((value, false), |name| (name, true));
    ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"]
        .iter()
        .position(|&c| c == name)
        .map_or(Color::Reset, |i| ansi(i as u16, bright))
}

/// An xterm-256 index as the RGB xterm draws it, so a fade can mix it
/// toward the page ground.
pub(crate) fn indexed_rgb(n: u8) -> Color {
    const LOW: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    match n {
        0..=15 => {
            let (r, g, b) = LOW[n as usize];
            Color::Rgb(r, g, b)
        }
        16..=231 => {
            let i = n - 16;
            let v = |x: u8| if x == 0 { 0 } else { 55 + x * 40 };
            Color::Rgb(v(i / 36), v((i % 36) / 6), v(i % 6))
        }
        _ => {
            let v = 8 + (n - 232) * 10;
            Color::Rgb(v, v, v)
        }
    }
}

// ---------------------------------------------------------------------------
// The reader
// ---------------------------------------------------------------------------

enum Ask {
    Size(u16, u16),
    Stop,
}

/// The window on one session's pane: the newest capture, and the thread
/// that keeps it fresh for as long as this lives.
pub(crate) struct Live {
    pub session: uuid::Uuid,
    pub pane_key: Option<String>,
    pub shot: Option<Rc<Shot>>,
    /// The intact picture before an agy redraw, with the time it first
    /// went partial. Only the open ask field's renderer uses this picture.
    redrawing: Option<(Rc<Shot>, Instant)>,
    /// When the reader started: its first capture is on its way for `GRACE`.
    started: Instant,
    rx: Receiver<Shot>,
    ask: Option<Sender<Ask>>,
    wished: Cell<Option<(u16, u16)>>,
    reader: Option<std::thread::JoinHandle<()>>,
    cancelled: Arc<AtomicBool>,
    /// A Claude Code session's pane: each capture says so (`Shot::claude`).
    claude: bool,
}

impl Live {
    /// Start reading `sid16`'s pane through `sock`. `size` is the zone's,
    /// when the page knows it: the pane is fitted before the first capture,
    /// so the agent's screen at the attached terminal's size never shows.
    /// `seed` is this session's last picture, shown until a capture at the
    /// zone's size replaces it: back from the pane (`ctrl-]`), the page is
    /// the one that was left.
    pub(crate) fn start(
        sock: PathBuf,
        session: uuid::Uuid,
        pane_key: Option<String>,
        sid16: String,
        size: Option<(u16, u16)>,
        seed: Option<Rc<Shot>>,
        claude: bool,
    ) -> Self {
        let (tx, rx) = channel();
        let (ask_tx, ask_rx) = channel::<Ask>();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let key = pane_key.clone();
        let reader = std::thread::spawn(move || {
            read_loop(&sock, key.as_deref(), &sid16, &tx, &ask_rx, size, &stop)
        });
        Live {
            session,
            pane_key,
            shot: seed,
            redrawing: None,
            started: Instant::now(),
            rx,
            ask: Some(ask_tx),
            wished: Cell::new(size),
            reader: Some(reader),
            cancelled,
            claude,
        }
    }

    /// No picture yet, and the first capture still due: the page holds
    /// the zone rather than draw rows the pane will move.
    pub(crate) fn pending(&self) -> bool {
        self.shot.is_none() && self.started.elapsed() < GRACE
    }

    /// The size the reader was last asked for.
    pub(crate) fn wished(&self) -> Option<(u16, u16)> {
        self.wished.get()
    }

    /// A window over a capture already taken, for a test: no thread, no
    /// socket, nothing to undo.
    #[cfg(test)]
    pub(crate) fn fixed(session: uuid::Uuid, shot: Shot) -> Self {
        let mut live = Self::waiting(session, Instant::now());
        live.shot = Some(Rc::new(shot));
        live
    }

    /// A window started at `started` whose first capture has not landed,
    /// for a test.
    #[cfg(test)]
    pub(crate) fn waiting(session: uuid::Uuid, started: Instant) -> Self {
        let (_tx, rx) = channel();
        Live {
            session,
            pane_key: None,
            shot: None,
            redrawing: None,
            started,
            rx,
            ask: None,
            wished: Cell::new(None),
            reader: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            claude: false,
        }
    }

    /// A capture blocked outside the UI, released by the test. The deadline
    /// also lets a failing regression test unwind without leaving a thread.
    #[cfg(test)]
    pub(crate) fn held(session: uuid::Uuid) -> (Self, Sender<()>) {
        let (release, wait) = channel();
        let mut live = Self::waiting(session, Instant::now());
        live.reader = Some(std::thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }));
        (live, release)
    }

    /// Take what the reader sent since; whether the screen changed.
    pub(crate) fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(shot) = self.rx.try_recv() {
            self.update_shot(shot);
            changed = true;
        }
        changed
    }

    pub(crate) fn update_shot(&mut self, mut shot: Shot) {
        shot.claude |= self.claude;
        let previous =
            self.redrawing.take().or_else(|| self.shot.take().map(|s| (s, Instant::now())));
        self.redrawing = previous.filter(|(old, _)| shot.agy_redraw_of(old));
        self.shot = Some(Rc::new(shot));
    }

    pub(crate) fn redrawing_from(&self) -> Option<Rc<Shot>> {
        let (shot, since) = self.redrawing.as_ref()?;
        // Give the redraw two capture intervals. Repeated partial shots
        // keep the original deadline, even if the reader stops sending.
        crate::frame_clock::during(*since, EVERY + EVERY).then(|| Rc::clone(shot))
    }

    /// The size the zone has for the pane; the reader fits the pane to it
    /// when it can.
    pub(crate) fn wish(&self, cols: u16, rows: u16) {
        if self.wished.get() == Some((cols, rows)) {
            return;
        }
        self.wished.set(Some((cols, rows)));
        if let Some(ask) = &self.ask {
            let _ = ask.send(Ask::Size(cols, rows));
        }
    }

    /// Ask the reader to restore its fit. Navigation polls `stopped`;
    /// it must never join a reader waiting on a tmux subprocess.
    pub(crate) fn stop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(ask) = self.ask.take() {
            let _ = ask.send(Ask::Stop);
        }
    }

    pub(crate) fn stopped(&self) -> bool {
        self.reader.as_ref().is_none_or(|reader| reader.is_finished())
    }
}

impl Drop for Live {
    /// The reader stops and undoes its fit before this returns, so an
    /// attach that follows finds the pane sized by its own client again.
    fn drop(&mut self) {
        self.stop();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// The reader's fit: the size last asked, since when, whether the pane was
/// ever fitted (so the way out undoes it), and the settle a fit starts.
struct Fitting {
    want: Option<(u16, u16)>,
    since: Instant,
    settle: Option<Instant>,
    fitted: bool,
    /// The last time a fit was tried, so a pane that keeps another size is
    /// fitted again at most once a `SIZE_WAIT`.
    tried: Instant,
}

impl Fitting {
    fn fit_with(&mut self, cols: u16, rows: u16, fit: impl FnOnce(u16, u16) -> bool) {
        if self.want != Some((cols, rows)) {
            self.want = Some((cols, rows));
            self.since = Instant::now();
        }
        self.tried = Instant::now();
        if fit(cols, rows) {
            self.fitted = true;
            self.settle = Some(Instant::now() + SETTLE);
        }
    }

    /// One capture read: fit again if it says the fit was lost, then
    /// whether it goes. A refit that lands holds the capture back by its
    /// settle; one refused (a terminal attached) leaves the size wait
    /// running, so the capture goes once that wait is out.
    fn sends(
        &mut self,
        shot: &Shot,
        hash: u64,
        last: &mut u64,
        fit: impl FnOnce(u16, u16) -> bool,
    ) -> bool {
        if let Some((cols, rows)) = self.lost(shot) {
            self.fit_with(cols, rows, fit);
            *last = 0;
        }
        hash != *last && self.settle.is_none() && self.takes(shot)
    }

    /// The size to fit again to, when `shot` is not at the size asked and
    /// the last try is a `SIZE_WAIT` old. A wake (T-1143) replaces the pane
    /// under the same session name at tmux's default size, and the zone,
    /// whose size has not moved, asks for nothing new: the capture is what
    /// says the fit was lost. A fit refused (a terminal attached) is tried
    /// again on the same clock.
    fn lost(&self, shot: &Shot) -> Option<(u16, u16)> {
        let (c, r) = self.want?;
        let off = shot.cols != c || shot.rows.len() != r as usize;
        (off && self.tried.elapsed() >= SIZE_WAIT).then_some((c, r))
    }

    /// Whether a capture of `shot`'s size may go: the size asked, or the
    /// size wait run out.
    fn takes(&self, shot: &Shot) -> bool {
        let sized = self.want.is_none_or(|(c, r)| shot.cols == c && shot.rows.len() == r as usize);
        sized || self.since.elapsed() >= SIZE_WAIT
    }
}

/// The reader: fit to the newest size asked, capture every `EVERY`, send a
/// screen only when it changed and only at the size asked (`SIZE_WAIT`
/// at most), and never inside a fit's `SETTLE`; undo the fit on the way
/// out.
fn read_loop(
    board: &Path,
    key: Option<&str>,
    sid16: &str,
    tx: &Sender<Shot>,
    ask: &Receiver<Ask>,
    first: Option<(u16, u16)>,
    cancelled: &AtomicBool,
) {
    let mut last = 0u64;
    let mut f = Fitting {
        want: None,
        since: Instant::now(),
        settle: None,
        fitted: false,
        tried: Instant::now(),
    };
    let resolve = || key.and_then(|k| mesimon_backend_tmux::socket_for_pane(board, k));
    let mut route = None;
    let mut size = first;
    'reader: loop {
        loop {
            match ask.try_recv() {
                Ok(Ask::Size(c, r)) => size = Some((c, r)),
                Ok(Ask::Stop) | Err(TryRecvError::Disconnected) => break 'reader,
                Err(TryRecvError::Empty) => break,
            }
        }
        // A repair may move the same server to the alternate path. Keep
        // the size request while neither path can prove ownership.
        if route.is_none() {
            route = resolve();
            size = size.or(f.want);
        }
        if let Some(sock) = &route {
            let mut failed = false;
            let mut resize = |c, r| {
                let result = fit(sock, sid16, c, r);
                failed = result.is_none();
                result.unwrap_or(false)
            };
            if let Some((cols, rows)) = size.take() {
                f.fit_with(cols, rows, &mut resize);
            }
            if f.settle.is_none_or(|t| Instant::now() >= t) {
                f.settle = None;
                if let Some((hash, shot)) = capture(sock, sid16, cancelled) {
                    if f.sends(&shot, hash, &mut last, resize) {
                        last = hash;
                        if tx.send(shot).is_err() {
                            break;
                        }
                    }
                } else {
                    failed = true;
                }
            }
            if failed {
                route = None;
            }
        }
        let wait =
            f.settle.map_or(EVERY, |t| t.saturating_duration_since(Instant::now()).min(EVERY));
        match ask.recv_timeout(wait) {
            Ok(Ask::Size(c, r)) => size = Some((c, r)),
            Ok(Ask::Stop) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    if f.fitted {
        if let Some(sock) = resolve() {
            unfit(&sock, sid16);
        }
    }
}

fn tmux(sock: &Path, args: &[&str]) -> Option<String> {
    let out = mesimon_backend_tmux::client_at(sock).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A capture is read-only and becomes useless when its page is left.
/// Cancel just this client's process group, then let the reader restore its
/// fit before attachment. Never wait for an obsolete capture or its wrapper.
fn capture_output(sock: &Path, args: &[&str], cancelled: &AtomicBool) -> Option<String> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let mut child = mesimon_backend_tmux::client_at(sock)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take().expect("piped capture");
    let fd = stdout.as_raw_fd();
    // SAFETY: stdout owns this live descriptor; only O_NONBLOCK is added.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    let nonblocking =
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0;
    let mut bytes = Vec::new();
    let mut eof = false;
    while nonblocking && !cancelled.load(Ordering::Relaxed) {
        let mut buf = [0; 8192];
        match stdout.read(&mut buf) {
            Ok(0) => eof = true,
            Ok(n) => {
                bytes.extend_from_slice(&buf[..n]);
                continue;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        match child.try_wait() {
            Ok(Some(status)) if eof => {
                return status.success().then(|| String::from_utf8_lossy(&bytes).into_owned())
            }
            Err(_) => break,
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    // SAFETY: this child was spawned in its own process group. It contains
    // the capture client (and a test wrapper), never the private tmux server.
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.wait();
    None
}

/// One queue for the styled grid (including painted spaces), cursor and
/// default colours. Hash the whole response so a style-only change lands.
fn capture(sock: &Path, sid16: &str, cancelled: &AtomicBool) -> Option<(u64, Shot)> {
    let out = capture_output(
        sock,
        &[
            "capture-pane",
            "-e",
            "-N",
            "-p",
            "-t",
            sid16,
            ";",
            "display-message",
            "-p",
            "-t",
            sid16,
            "#{pane_width}|#{pane_height}|#{cursor_flag}|#{cursor_x}|#{cursor_y}|#{pane_fg}|#{pane_bg}",
        ],
        cancelled,
    )?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    out.hash(&mut hasher);
    Some((hasher.finish(), parse_capture(&out)?))
}

fn parse_capture(out: &str) -> Option<Shot> {
    let out = out.trim_end_matches('\n');
    let (body, meta) = out.rsplit_once('\n').unwrap_or(("", out));
    let parts: Vec<&str> = meta.split('|').collect();
    let [cols, lines, flag, x, y, fg, bg] = parts.as_slice() else {
        return None;
    };
    let cols = cols.parse().ok()?;
    let lines = lines.parse().ok()?;
    let cursor = (*flag == "1").then(|| Some((x.parse().ok()?, y.parse().ok()?))).flatten();
    let mut rows = parse(body);
    if rows.len() < lines {
        rows.resize(lines, Row::default());
    }
    Some(Shot { rows, cols, cursor, fg: pane_colour(fg), bg: pane_colour(bg), claude: false })
}

/// Size the pane's window to the zone — never while a client is attached
/// to the session, whose terminal is the size that counts.
fn fit(sock: &Path, sid16: &str, cols: u16, rows: u16) -> Option<bool> {
    let clients = tmux(sock, &["list-clients", "-t", sid16, "-F", "#{client_tty}"])?;
    if !clients.trim().is_empty() {
        return Some(false);
    }
    tmux(sock, &["resize-window", "-t", sid16, "-x", &cols.to_string(), "-y", &rows.to_string()])?;
    Some(true)
}

/// Back to the server's `window-size` (latest): `resize-window` had marked
/// the window `manual`.
fn unfit(sock: &Path, sid16: &str) {
    let _ = tmux(sock, &["set-option", "-w", "-t", sid16, "-u", "window-size"]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-1874 round 1: a pane with no companion keeps its footers as they
    /// were: a cut hint before a gap moves what follows to where the hint
    /// stood (Codex's warning count, agy's mode), as before the companion.
    #[test]
    fn hints_cut_from_a_footer_with_no_companion_move_what_follows() {
        let cut = |t: &str| cut_hints(&parse_row(t), true).text;
        assert_eq!(cut("  ? for shortcuts  ⚠ 2 warnings"), "  ⚠ 2 warnings");
        let agy = "? for shortcuts                                 auto · Gemini 3.8 Pro · high · 1 task(s)";
        assert_eq!(cut(agy), format!("{}auto · Gemini 3.8 Pro · high · 1 task(s)", " ".repeat(31)));
    }

    /// A two-cell glyph on the split column goes to the tail with the rest
    /// of its run, and the next run follows it there, in order.
    #[test]
    fn a_row_split_on_a_wide_glyph_keeps_its_order() {
        let row = parse_row("\x1b[31m─────────🐉\x1b[39m   art");
        let (head, tail) = split_row(&row, 10);
        assert_eq!(head.text, "─────────");
        assert_eq!(tail.text, "🐉   art");
        assert_eq!(format!("{}{}", head.text, tail.text), row.text);
        // Round 2, Astra's third input: glyphs whose cells their scalars
        // count differently from the string (`❤` and its presentation
        // selector; a joined emoji), on the split column, in a row built
        // as it stands. The real capture strips the selector and joiner.
        for glyph in ["❤\u{fe0f}", "\u{1F469}\u{200D}\u{1F4BB}"] {
            let first = format!("{}{glyph}", "a".repeat(40));
            let red = Style::default().fg(Color::Red);
            let row = Row {
                runs: vec![(first.clone(), red), ("   art".into(), Style::default())],
                text: format!("{first}   art"),
            };
            let (head, tail) = split_row(&row, 41);
            assert_eq!(format!("{}{}", head.text, tail.text), row.text, "{glyph:?}");
            assert!(tail.text.ends_with("   art"), "{glyph:?}: {head:?} {tail:?}");
            let at = head.text.width();
            assert_eq!(at, 40, "{glyph:?} must fit as a whole");
            assert_eq!(beside_row(head, tail, at).text, row.text, "{glyph:?}");
        }
    }

    #[test]
    fn capture_scrubs_the_selector_before_measuring_the_split() {
        let raw = format!("{}❤\u{fe0f}   art\n48|1|1|0|0||", "a".repeat(40));
        let shot = parse_capture(&raw).unwrap();
        let (head, tail) = split_row(&shot.rows[0], 41);
        assert_eq!(head.text, format!("{}❤", "a".repeat(40)));
        assert_eq!(head.text.width(), 41);
        assert_eq!(tail.text, "   art");
    }

    #[test]
    fn input_background_counts_raw_cells_below_the_prompt() {
        let colour = Color::Rgb(39, 56, 73);
        let raw = format!(
            "\x1b[41m{}\n{}\n\x1b[0m› ask\x1b[48;2;39;56;73m \n{}",
            " ".repeat(12),
            " ".repeat(12),
            " ".repeat(12),
        );
        let shot = Shot { rows: parse(&raw), cols: 12, cursor: Some((2, 2)), ..Default::default() };
        // The raw footer supplies most of the winning paint. The page inserts a
        // blank rule before it, and the raw transcript has twice as much red.
        assert_eq!(shot.input_background(), Background::Colour(colour));
        assert_eq!(shot.for_page().input_background(), Background::Colour(Color::Reset));
        assert_eq!(
            Shot { cursor: None, bg: Color::Blue, ..shot }.input_background(),
            Background::Colour(Color::Blue)
        );
    }

    #[test]
    fn input_background_counts_display_width_padding_and_reverse_video() {
        let input = |raw, cols| {
            Shot { rows: parse(raw), cols, cursor: Some((2, 0)), ..Default::default() }
                .input_background()
        };
        // Three wide characters occupy six terminal columns.
        assert_eq!(input("› a\x1b[44m界界界", 9), Background::Colour(Color::Blue));
        assert_eq!(input("› a\x1b[44m界界界", 12), Background::Colour(Color::Reset));
        assert_eq!(input("\x1b[7m› a         ", 12), Background::TerminalForeground);
        assert_eq!(input("\x1b[31;7m› a         ", 12), Background::Colour(Color::Red));
    }

    const RULE: &str = "────────────────────────────────────────";

    fn shot(lines: &[&str]) -> Shot {
        Shot { rows: parse(&lines.join("\n")), cols: 80, cursor: None, ..Default::default() }
    }

    /// Codex 0.166.0's screen as captured on 2026-11-06: no rule on either
    /// side of the `›` row, the cursor on it, a blank row over it, the
    /// status and the hints under it (truecolour inks). The seam is the
    /// blank row and the prompt row is the cursor's.
    #[test]
    fn codex_composer_is_found_by_the_cursor() {
        let mut lines: Vec<&str> = vec![
            "\x1b[1m•\x1b[0m Ran touch /tmp/mesimon-codex-probe-1143",
            "  └ (no output)",
            "\x1b[1m•\x1b[0m done",
            "\x1b[2m  Worked for 8s • 16:42\x1b[0m",
            "",
            "\x1b[1m›\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m",
            "",
            "  \x1b[38;2;72;154;54mT-1143-ticket-page-rehaul\x1b[39m · \x1b[38;2;213;144;48mGPT-6-Astra xhigh\x1b[39m · \x1b[38;2;236;105;30mContext 3% used\x1b[39m",
            "  \x1b[1m←\x1b[0m for agents · \x1b[1m?\x1b[0m for shortcuts                    ⚠ \x1b[38;2;196;167;103m2 warnings\x1b[39m · \x1b[1mf2\x1b[0m to view",
        ];
        while lines.len() < 30 {
            lines.insert(0, "");
        }
        let mut s = shot(&lines);
        assert_eq!(s.rows[26].text, "› Ask Codex to do anything");
        s.cursor = Some((2, 26));
        assert_eq!(s.anchor(), 25, "the blank row over the composer");
        assert_eq!(s.prompt_row(), Some(26));
        assert_eq!(s.for_page().rows[29].text.trim(), "⚠ 2 warnings");
        // Without the cursor (hidden mid-redraw) the `›` row is read as a
        // dialog's marker, and the window opens under the last bullet.
        s.cursor = None;
        assert_eq!(s.anchor(), 24);
        assert_eq!(s.prompt_row(), None, "no rule, no cursor: no row to type on");
    }

    /// A screen of `h` rows, `lines` from the top, the rest blank: the
    /// captures below, from the throwaway board of 2026-11-06 (Claude Code
    /// 2.1.319 and Codex 0.166.0 at 107×32).
    fn screen(lines: &[&str], h: usize) -> Shot {
        let mut lines = lines.to_vec();
        lines.resize(h, "");
        shot(&lines)
    }

    const CLAUDE_RULE: &str = "──────────────────────────────────────────────────────────────";

    /// Claude Code's folder trust, drawn at the screen's top over fourteen
    /// blank rows: the window is the dialog from its rule to its last
    /// words, and the blank rows under it are not drawn.
    #[test]
    fn a_dialog_at_the_screen_top_is_whole_and_ends_at_its_words() {
        let s = screen(
            &[
                "",
                CLAUDE_RULE,
                " Accessing workspace:",
                "",
                " /Users/x/.local/state/mesimon/ac41/worktrees/T-1-calm-say-hi",
                "",
                " Quick safety check: Is this a project you created or one you trust?",
                "",
                " Security guide",
                "",
                " ❯ No, exit",
                "   Yes, I trust this folder",
                "",
                " Enter to confirm · Esc to cancel",
            ],
            32,
        );
        assert_eq!(s.anchor(), 1, "the dialog's rule");
        assert_eq!(s.prompt_row(), None);
        let view = s.view();
        assert_eq!(view.last(), Some(&13), "the view ends at the dialog's last words");
    }

    /// The trust dialog as the page draws it (T-1167): the pointer gone
    /// from `No, exit`, its words kept, and the dialog's own key row the
    /// page's rule, its index the one the page sets its keys in.
    #[test]
    fn the_trust_dialog_loses_its_pointer_and_its_keys() {
        let s = screen(
            &[
                "",
                CLAUDE_RULE,
                " Accessing workspace:",
                "",
                " Claude Code'll be able to read, edit, and execute files here.",
                "",
                " \x1b[38;5;153m❯ No, exit\x1b[39m",
                "   Yes, I trust this folder",
                "",
                " Enter to confirm · Esc to cancel",
            ],
            32,
        );
        let (page, keys) = s.for_trust();
        assert_eq!(keys, Some(9));
        assert!(is_page_rule(&page.rows[9]), "the key row is the page's: {:?}", page.rows[9]);
        assert_eq!(page.rows[6].text, "   No, exit");
        assert_eq!(page.rows[6].runs, vec![("   No, exit".to_string(), Style::default())]);
        assert!(page.rows.iter().all(|r| !r.text.contains('❯')), "no pointer left");
        assert_eq!(
            s.anchor(),
            1,
            "the seam, read off the pane's screen (`for_trust` adds rows only at the end)"
        );
        assert_eq!(page.view().last(), Some(&9), "the page's row ends the view");
    }

    /// Codex's older trust dialog has no key row: the page's goes under
    /// its options, past a blank. A screen with no dialog is `for_page`'s.
    #[test]
    fn a_trust_dialog_without_keys_gets_the_page_row_under_it() {
        let s = screen(
            &[
                "  Trust this folder? Codex can read, edit, and run files here.",
                "› 1. Trust and continue",
                "  2. Quit",
            ],
            32,
        );
        let (page, keys) = s.for_trust();
        assert_eq!(keys, Some(4));
        assert!(page.rows[3].blank());
        assert!(is_page_rule(&page.rows[4]));
        assert_eq!(page.rows[1].text, "  1. Trust and continue");
        let calm = screen(&["⏺ Done.", CLAUDE_RULE, "❯ ", CLAUDE_RULE], 8);
        assert_eq!(calm.for_trust(), (calm.for_page(), None));
    }

    /// A question parks the cursor on its selected option: that row is not
    /// a composer, and the window is the question from its rule.
    #[test]
    fn a_question_is_whole_with_the_cursor_on_its_option() {
        let mut s = screen(
            &[
                "⏺ Ticket has no notes beyond the title. Asking now.",
                CLAUDE_RULE,
                " ☐ Accent",
                "",
                "Which colour do you prefer for the board accent?",
                "",
                "❯ 1. Teal",
                "     Teal accent",
                "  2. Amber",
                "  4. Type something.",
                CLAUDE_RULE,
                "  5. Chat about this",
                "",
                "Enter to select · ↑/↓ to navigate · Esc to cancel",
            ],
            24,
        );
        s.cursor = Some((0, 6));
        assert_eq!(s.prompt_row(), None, "a numbered option is never the composer");
        assert_eq!(s.anchor(), 1, "the question's rule, under the transcript's mark");
        // On `Chat about this` its `❯` is under a rule with none below.
        s.rows[6] = parse_row("  1. Teal");
        s.rows[11] = parse_row("❯ 5. Chat about this");
        s.cursor = Some((0, 11));
        assert_eq!(s.prompt_row(), None);
        assert_eq!(s.anchor(), 1);
    }

    /// A dialog's key row is not drawn on the page (T-1198), whose Enter,
    /// Tab, arrows and Esc are its own: the row under the options past a
    /// blank goes, the dialog ending at its last option. An option's
    /// description stays whatever it says, and a row that says more than
    /// keys keeps the rest. Nor is what the page cannot move: the pointer,
    /// the tab row's arrows and its lit tab.
    #[test]
    fn a_dialogs_key_row_is_not_drawn_on_the_page() {
        let question = |keys: &str| {
            screen(
                &[
                    "⏺ Asking now.",
                    CLAUDE_RULE,
                    "← ☐ Full suite  ☐ Clean rebase  ✔ Submit  →",
                    "",
                    "Where should that suite run instead?",
                    "",
                    "❯ 1. After the merge (Recommended)",
                    "     Tab to the next ticket once it merges.",
                    "  2. Release gate only",
                    "  3. Type something.",
                    CLAUDE_RULE,
                    "  4. Chat about this",
                    "",
                    keys,
                ],
                24,
            )
        };
        for keys in [
            "Enter to select · ↑/↓ to navigate · Esc to cancel",
            "Enter to select · Tab/Arrow keys to navigate · Esc to cancel",
            "Enter to select · Tab/Arrow keys to navigate · ctrl+g to edit in Vim · Esc to cancel",
            // Claude Code's permission prompt, Codex's approval and question.
            "Esc to cancel · Tab to amend · ctrl+e to explain",
            "  Press enter to confirm or esc to cancel",
            "  tab to add notes | enter to submit answer | esc to interrupt",
        ] {
            let s = question(keys);
            let page = s.for_page();
            assert!(page.rows[13].blank(), "{keys}: {:?}", page.rows[13].text);
            assert_eq!(page.view().last(), Some(&11), "{keys}: the dialog ends at its options");
            assert_eq!(page.rows[6].text, "  1. After the merge (Recommended)", "{keys}");
            assert_eq!(page.rows[2].text, "  ☐ Full suite  ☐ Clean rebase  ✔ Submit   ", "{keys}");
            for i in (0..13).filter(|i| ![2, 6].contains(i)) {
                assert_eq!(page.rows[i], s.rows[i], "{keys}: row {i} is the pane's");
            }
        }
        // The lit tab is one more tab: its ground and its ink go, the
        // answered tab's dim stays.
        let mut lit = question("Enter to select · Esc to cancel");
        lit.rows[2] = parse_row(
            "← \x1b[48;2;87;105;247m\x1b[38;2;255;255;255m ☐ Full suite \x1b[0m  \x1b[2m☒ Clean rebase\x1b[0m  ✔ Submit  →",
        );
        let tabs = &lit.for_page().rows[2];
        assert_eq!(tabs.text, "   ☐ Full suite   ☒ Clean rebase  ✔ Submit   ");
        assert!(tabs.runs.iter().all(|(_, s)| s.bg.is_none() && s.fg.is_none()), "{tabs:?}");
        assert!(tabs.runs.iter().any(|(_, s)| s.add_modifier.contains(Modifier::DIM)), "{tabs:?}");
        // A mark with no number is not a dialog's option the page knows:
        // Codex's composer read without its cursor keeps its `›`.
        let codex = shot(&["• done", "", "› Ask Codex to do anything", "", "  ? for shortcuts"]);
        assert_eq!(codex.for_page().rows[2], codex.rows[2]);
        // A plan's row names its file beside a key: the file stays, where
        // it stood.
        let plan = screen(
            &[
                CLAUDE_RULE,
                "   Would you like to proceed?",
                "",
                "   ❯ 1. Yes, and use auto mode",
                "     2. Tell Claude what to change",
                "",
                "   ctrl+g to edit in Nvim · ~/.claude/plans/plan.md",
            ],
            24,
        );
        assert_eq!(plan.for_page().rows[6].text, "   ~/.claude/plans/plan.md");
        // Under a framed dialog the rows are chrome, as under the box.
        let framed = shot(&[
            "╭──────────────╮",
            "│ Proceed?     │",
            "│ ❯ 1. Yes     │",
            "╰──────────────╯",
            "  ~/x | ⎇ main",
            "  ⏵⏵ auto mode on (shift+tab to cycle)",
        ]);
        let page = framed.for_page();
        assert_eq!(page.rows[2].text, "│   1. Yes     │");
        assert_eq!(page.rows[4], framed.rows[4], "the person's status line");
        assert_eq!(page.rows[5].text, "  ⏵⏵ auto mode on");
    }

    /// Black on a navy ground is under the floor the page keeps, white on
    /// paper too; an agent's faintest ink on its own ground is over it.
    #[test]
    fn contrast_is_wcags_ratio() {
        assert!(contrast((0, 0, 0), (0, 0, 139)) < 1.5);
        assert!(contrast((255, 255, 255), (245, 245, 240)) < 1.5);
        assert!(contrast((80, 80, 80), (0, 0, 0)) > 2.0);
        assert!((contrast((255, 255, 255), (0, 0, 0)) - 21.0).abs() < 0.01);
        assert_eq!(fixed_rgb(Color::Indexed(16)), Some((0, 0, 0)));
        assert_eq!(fixed_rgb(Color::Indexed(0)), None, "the terminal's own black");
        assert_eq!(fixed_rgb(Color::Black), None);
    }

    /// A plan approval is the whole screen: its top rule and the plan's box,
    /// ten padding rows, the question's rule and the options. The window
    /// is all of it, the padding drawn as one row.
    #[test]
    fn a_plan_approval_shows_its_plan() {
        let mut lines = vec![
            "",
            "  ⎿  /plan to preview",
            "▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔",
            "",
            CLAUDE_RULE,
            "   Ready to code?",
            "",
            "   Here is Claude's plan:",
            "  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
            "   1. Open README.md.",
            "   2. Append the line at the end of the file.",
            "  ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌",
        ];
        lines.extend([""; 10]);
        lines.extend([
            CLAUDE_RULE,
            "   Claude has written up a plan and is ready to execute. Would you like to proceed?",
            "",
            "   ❯ 1. Yes, and use auto mode",
            "     2. Yes, manually approve edits",
            "     3. Tell Claude what to change",
            "",
            "   ctrl+g to edit in Nvim · ~/.claude/plans/plan.md",
        ]);
        let mut s = screen(&lines, 32);
        s.cursor = Some((3, 25));
        assert_eq!(s.anchor(), 4, "the plan's rule, not the question's");
        let view = s.view();
        let from = view.iter().position(|&i| i == 4).expect("the rule is drawn");
        assert_eq!(view.len() - from, 17, "27 rows less the padding's nine");
    }

    /// agy's box (T-1250): the ask field types on its `>` row and the box
    /// closes and opens, as Claude Code's does.
    #[test]
    fn agy_s_box_is_found_and_its_echoes_are_not() {
        // agy 1.5.9 at 120 columns (T-1233's captures): a turn's prompt
        // echoed under a shorter rule, the reply, then the box at rest with
        // its mode's placeholder and the cursor parked before it.
        let rule = "─".repeat(120);
        let short = "─".repeat(60);
        let footer = format!("? for shortcuts{}auto · Gemini 3.8 Flash · high", " ".repeat(75));
        let rest = [
            short.as_str(),
            "> Say only PONG.",
            "▸ Thought for 5s",
            "  PONG",
            "",
            &rule,
            "> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)",
            &rule,
            &footer,
        ];
        let mut s = screen(&rest, 12);
        s.cols = 120;
        s.cursor = Some((2, 6));
        assert_eq!(s.prompt_row(), Some(6), "the box's row, not the echo's");
        assert_eq!(s.anchor(), 4, "the row over the box's top rule");
        assert_eq!(s.box_rows(), Some((5, 7)));
        assert_eq!(s.for_page().page_box(), Some((5, 6, 7)), "it closes and opens");
        assert_eq!(s.box_holds(), Some(false), "the placeholder is nothing typed");
        // Words wrapped inside the box, indented two, are the box's.
        let mut held = screen(
            &[&rule, "> Say only the word PONG.", "  Second line of the brief.", &rule, &footer],
            8,
        );
        held.cursor = Some((27, 2));
        assert_eq!(held.box_rows(), Some((0, 3)));
        assert_eq!(
            held.box_text().as_deref(),
            Some("Say only the word PONG. Second line of the brief.")
        );
        // With the box gone, an echo over the full rule is no box.
        let echo = screen(&[&short, "> hi", "  PONG", &rule], 8);
        assert_eq!(echo.prompt_row(), None);
        assert_eq!(echo.box_rows(), None);
        // Active timers, focused active items (cursor hidden) and menus are recognized.
        let mut timer = screen(
            &[
                &rule,
                "> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)",
                &rule,
                "  ↑ 1 more",
                "> ● [15:22:54] 1h 37m timer running",
                &rule,
                &footer,
            ],
            10,
        );
        timer.cols = 120;
        timer.cursor = None;
        assert_eq!(
            timer.box_holds(),
            Some(false),
            "focused active item hides cursor over placeholder"
        );
        assert!(!timer.agy_menu_open());
        let page = timer.for_page();
        let boxed = page.page_box().expect("timer box");
        let (view, _) = page.page_view(timer.anchor(), Some(boxed));
        let timer_pos =
            view.iter().position(|&r| page.rows[r].text.contains("timer running")).unwrap();
        let box_pos = view.iter().position(|&r| r == boxed.0).unwrap();
        assert!(timer_pos < box_pos, "timer hoisted above the ask control");

        let menu = screen(
            &[
                &rule,
                "> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)",
                &rule,
                "Artifacts",
                "› proposal.md   open",
                "Keyboard: ↑/↓ Navigate  enter Open  esc Done",
                &footer,
            ],
            10,
        );
        assert!(menu.agy_menu_open());
        let detail = screen(&["proposal.md", "", "# Proposal", "", "↑/↓ Scroll · esc Back"], 8);
        assert!(detail.agy_menu_open());
    }

    /// Codex's trust and hook prompts are no box: no rule, no mark over
    /// them. The window starts at the prompt's first words.
    #[test]
    fn a_codex_prompt_starts_at_its_first_words() {
        let mut s = screen(
            &[
                "",
                "  Folder access",
                "  /Users/x/.local/state/mesimon/ac41/worktrees/T-6-codex-say-hi",
                "",
                "  Trust this folder? Codex can read, edit, and run files here.",
                "",
                "› 1. Trust and continue",
                "  2. Back to Agent Command Center",
                "",
                "  enter continue · esc back",
            ],
            32,
        );
        s.cursor = Some((1, 31));
        assert_eq!(s.anchor(), 1);
        assert_eq!(s.prompt_row(), None);
        assert_eq!(s.view().last(), Some(&9));
        // The ticket page offers its own accept key, not the native Enter
        // hint or a pointer suggesting that the page can move the selection.
        let (page, keys) = s.for_trust();
        assert_eq!(keys, Some(9));
        assert!(is_page_rule(&page.rows[9]));
        assert_eq!(page.rows[6].text, "  1. Trust and continue");
        assert_eq!(page.rows[7].text, "  2. Back to Agent Command Center");
        assert!(page.rows.iter().all(|r| !r.text.contains('›')));
        assert_eq!(page.view().last(), Some(&9));
    }

    /// Codex's command approval (T-846's capture) under its transcript: from
    /// the bullet down is the transcript, the approval's heading is the
    /// window's first row.
    #[test]
    fn a_codex_approval_starts_under_the_transcript() {
        let s = screen(
            &[
                "• I'll request approval to run that exact command outside the sandbox.",
                "",
                "  Would you like to run the following command?",
                "",
                "  Reason: May I write this disposable fixture file?",
                "",
                "  $ printf MESIMON_REFUSED_WRITE > /tmp/approval-refused.txt",
                "",
                "",
                "› 1. Yes, proceed (y)",
                "  2. Yes, and don't ask again for commands that start with `printf` (p)",
                "  3. No, and tell Codex what to do differently (esc)",
                "",
                "  Press enter to confirm or esc to cancel",
            ],
            30,
        );
        assert_eq!(s.anchor(), 2);
    }

    /// The pane's rows of a reply are its words, wherever either side
    /// wrapped: the marks and the indents fall away, a short row is never
    /// counted, and a row the conversation does not hold is fresh.
    #[test]
    fn a_pane_row_the_conversation_holds_is_said() {
        let said = Said::of(
            [
                "claude  18:03",
                "The pane's marks stand out to the left, as they do in Claude",
                "Code itself. Moving the pane right instead would break that line.",
                "▎ press U on your board",
                "Done.",
            ]
            .into_iter(),
        );
        assert!(said
            .holds("⏺ The pane's marks stand out to the left, as they do in Claude Code itself."));
        assert!(said.holds("  itself. Moving the pane right instead would break   that line."));
        assert!(said.holds("❯ press U on your board"), "the person's words, echoed");
        assert!(!said.holds("⏺ Done."), "too short to count");
        assert!(!said.holds("✻ Churned for 28s · done 6:03 PM"), "the pane's own line");
        assert!(!said.holds("⏺ Bash(cargo test -p mesimon-tui)"), "newer than the transcript");
    }

    /// A row agy clipped is said by its words before the cut (T-1651), its
    /// dots or ellipsis and the page's own `~` cut in either place; bold
    /// spelled in the thought reads as the pane draws it.
    #[test]
    fn a_pane_row_clipped_is_said_by_its_words_before_the_cut() {
        let said = Said::of(
            [
                "agy · thinking",
                "User report contradicts this, indicating stale raised hands ~",
                "User report contradicts this, indicating stale raised **hands** remain on cards.",
            ]
            .into_iter(),
        );
        assert!(said.holds("User report contradicts this, indicating stale raised hand..."));
        assert!(said.holds("User report contradicts this, indicating stale raised hands rem…"));
        assert!(said.holds("User report contradicts this, indicating stale raised hands remain..."));
        assert!(!said.holds("User report contradicts this, indicating stale lowered..."));
        assert!(!said.holds("• Bash..."), "too short to count, cut or not");
    }

    /// A capture at another size than the zone's is held back (the agent
    /// has not redrawn for the fit yet), until the size wait runs out.
    #[test]
    fn a_capture_of_another_size_waits_for_the_fit() {
        let screen = |cols: u16, rows: usize| Shot {
            rows: vec![Row::default(); rows],
            cols,
            cursor: None,
            ..Default::default()
        };
        let mut f = Fitting {
            want: Some((107, 32)),
            since: Instant::now(),
            settle: None,
            fitted: true,
            tried: Instant::now(),
        };
        assert!(!f.takes(&screen(140, 41)), "the attached terminal's size, not yet refitted");
        assert!(f.takes(&screen(107, 32)));
        f.since = Instant::now() - SIZE_WAIT;
        assert!(f.takes(&screen(140, 41)), "a fit that never lands is not waited on for good");
        f.want = None;
        assert!(f.takes(&screen(80, 24)), "no size asked: any capture");
    }

    /// A capture at another size than the one asked says the fit was lost
    /// (a wake replaced the pane at tmux's default size): fit again, once a
    /// `SIZE_WAIT` at most, and never with no size asked.
    #[test]
    fn a_pane_that_lost_its_fit_is_fitted_again() {
        let screen = |cols: u16, rows: usize| Shot {
            rows: vec![Row::default(); rows],
            cols,
            cursor: None,
            ..Default::default()
        };
        let mut f = Fitting {
            want: Some((107, 32)),
            since: Instant::now() - SIZE_WAIT,
            settle: None,
            fitted: true,
            tried: Instant::now(),
        };
        assert_eq!(f.lost(&screen(80, 24)), None, "a try a moment ago is not repeated");
        f.tried = Instant::now() - SIZE_WAIT;
        assert_eq!(f.lost(&screen(80, 24)), Some((107, 32)), "the woken pane, fitted again");
        assert_eq!(f.lost(&screen(107, 32)), None, "a pane at its size is left alone");
        f.want = None;
        assert_eq!(f.lost(&screen(80, 24)), None, "no size asked: nothing to fit");
    }

    /// A fit refused while a terminal is attached does not hold the pane
    /// back for good: the refit is tried once a `SIZE_WAIT`, and the
    /// capture at the attached size goes once the size wait is out.
    #[test]
    fn a_refused_refit_still_sends_the_capture() {
        let screen = |cols: u16, rows: usize| Shot {
            rows: vec![Row::default(); rows],
            cols,
            cursor: None,
            ..Default::default()
        };
        let mut f = Fitting {
            want: Some((107, 32)),
            since: Instant::now() - SIZE_WAIT,
            settle: None,
            fitted: false,
            tried: Instant::now() - SIZE_WAIT,
        };
        let mut last = 0;
        let mut asked = false;
        let went = f.sends(&screen(140, 41), 7, &mut last, |_, _| {
            asked = true;
            false
        });
        assert!(asked, "the lost fit is tried again");
        assert!(went, "a refused refit still sends the attached size's capture");
        let mut f =
            Fitting { since: Instant::now() - SIZE_WAIT, tried: Instant::now() - SIZE_WAIT, ..f };
        assert!(
            !f.sends(&screen(80, 24), 8, &mut last, |_, _| true),
            "a refit that lands settles first"
        );
    }

    fn pane_key(sock: &Path, target: &str) -> Option<String> {
        tmux(sock, &["display-message", "-p", "-t", target, "#{pid}:#{pane_id}"])
            .map(|key| key.trim().to_string())
    }

    fn start_server(sock: &Path, name: &str, script: &str) {
        assert!(std::process::Command::new(mesimon_backend_tmux::tmux_bin())
            .arg("-S")
            .arg(sock)
            .args(["new-session", "-d", "-s", name, "-x", "140", "-y", "41", script])
            .status()
            .unwrap()
            .success());
    }

    #[test]
    #[ignore = "starts two tmux servers"]
    fn preview_waits_for_its_server_and_unfits_it_after_a_move() {
        let dir = PathBuf::from(format!("/tmp/msmn-route-{}", ulid::Ulid::new()));
        std::fs::create_dir(&dir).unwrap();
        let main = dir.join("tmux.sock");
        let alt = dir.join("tmux-alt.sock");
        let hidden = dir.join("hidden");
        start_server(&main, "same", "sleep 15");
        start_server(&hidden, "same", "echo RIGHT; sleep 15");
        let key = pane_key(&hidden, "same");
        let mut live = Live::start(
            main.clone(),
            uuid::Uuid::nil(),
            key,
            "same".into(),
            Some((60, 20)),
            None,
            false,
        );
        std::thread::sleep(EVERY * 2);
        live.poll();
        assert!(live.shot.is_none());
        std::fs::rename(&hidden, &alt).unwrap();
        let until = Instant::now() + Duration::from_secs(4);
        while live.shot.is_none() && Instant::now() < until {
            live.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
        let shot = live.shot.clone().expect("reader survived the missing route");
        assert!(shot.cols == 60 && shot.rows.iter().any(|r| r.text.contains("RIGHT")));
        std::fs::rename(&main, &hidden).unwrap();
        std::fs::rename(&alt, &main).unwrap();
        drop(live);
        let mode = tmux(&main, &["show-options", "-wv", "-t", "same", "window-size"]);
        for sock in [&main, &hidden] {
            let _ = tmux(sock, &["kill-server"]);
        }
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(mode.unwrap().trim(), "");
    }

    /// Against a real tmux (ignored in `cargo ut`; run with `--ignored`):
    /// the session killed and made again under its name, as a wake does,
    /// at tmux's default size: the running reader fits the new pane back
    /// to the zone's size without the zone asking again.
    #[test]
    #[ignore = "starts a tmux server"]
    fn a_woken_pane_is_fitted_again() {
        let sock = PathBuf::from(format!("/tmp/msmn-wake-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let script = "draw() { clear; printf '%s x %s\\n' $(tput cols) $(tput lines); }; \
                      trap draw WINCH; draw; while :; do sleep 0.02; done";
        let up = |s: &str| tmux(&sock, &["new-session", "-d", "-s", "wakeprobe", s]);
        // A second session keeps the server up across the kill.
        start_server(&sock, "keep", "sleep 30");
        assert!(up(script).is_some(), "tmux starts");
        std::thread::sleep(Duration::from_millis(300));
        let mut live = Live::start(
            sock.clone(),
            uuid::Uuid::nil(),
            pane_key(&sock, "wakeprobe"),
            "wakeprobe".into(),
            Some((60, 20)),
            None,
            false,
        );
        let at = |live: &mut Live, cols: u16, secs: u64| {
            let deadline = Instant::now() + Duration::from_secs(secs);
            while Instant::now() < deadline {
                live.poll();
                if live.shot.as_ref().is_some_and(|s| s.cols == cols) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        assert!(at(&mut live, 60, 3), "fitted at the start");
        let _ = tmux(&sock, &["kill-session", "-t", "wakeprobe"]);
        assert!(up(script).is_some(), "woken under its name");
        // The old pane's last picture is 60 wide too: only a capture of
        // the new pane counts.
        live.shot = None;
        let fitted = at(&mut live, 60, 4);
        let shot = live.shot.clone();
        drop(live);
        let _ = tmux(&sock, &["kill-server"]);
        let _ = std::fs::remove_file(&sock);
        let shot = shot.expect("a capture");
        assert!(fitted, "fitted again: {}x{}", shot.cols, shot.rows.len());
        assert!(shot.rows.iter().any(|r| r.text.contains("60 x 20")), "and drawn for it");
    }

    /// Against a real tmux (ignored in `cargo ut`; run with `--ignored`):
    /// a reader started with the zone's size fits the pane before its
    /// first capture, so the first screen the page gets is at that size
    /// and drawn for it — back from the pane (`ctrl-]`), never the
    /// attached terminal's layout first.
    #[test]
    #[ignore = "starts a tmux server"]
    fn the_first_capture_is_at_the_zone_size() {
        let sock = PathBuf::from(format!("/tmp/msmn-fit-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        // Redraws on a resize only, as an agent does.
        let script = "draw() { clear; printf '%s x %s\\n' $(tput cols) $(tput lines); }; \
                      trap draw WINCH; draw; while :; do sleep 0.02; done";
        start_server(&sock, "fitprobe", script);
        std::thread::sleep(Duration::from_millis(300));
        let mut live = Live::start(
            sock.clone(),
            uuid::Uuid::nil(),
            pane_key(&sock, "fitprobe"),
            "fitprobe".into(),
            Some((60, 20)),
            None,
            false,
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        while live.shot.is_none() && Instant::now() < deadline {
            live.poll();
            std::thread::sleep(Duration::from_millis(20));
        }
        let shot = live.shot.clone().expect("a capture");
        let _ = tmux(&sock, &["kill-server"]);
        let _ = std::fs::remove_file(&sock);
        assert_eq!((shot.cols, shot.rows.len()), (60, 20), "the first capture is fitted");
        assert!(
            shot.rows.iter().any(|r| r.text.contains("60 x 20")),
            "and drawn for the fit: {:?}",
            shot.rows.iter().map(|r| &r.text).collect::<Vec<_>>()
        );
    }

    /// A framed dialog option under the cursor is not a composer.
    #[test]
    fn a_framed_option_under_the_cursor_is_not_a_prompt_row() {
        let mut lines: Vec<&str> = vec![
            "╭──────────────────────────────╮",
            "│ Do you want to run this?     │",
            "│ › 1. Yes                     │",
            "│   2. No                      │",
            "╰──────────────────────────────╯",
        ];
        while lines.len() < 24 {
            lines.insert(0, "");
        }
        let mut s = shot(&lines);
        s.cursor = Some((2, 21));
        assert_eq!(s.prompt_row(), None);
        assert_eq!(s.anchor(), 19, "the box's top corner");
    }

    #[test]
    fn sgr_runs_fold_and_reset() {
        let row =
            parse_row("\x1b[38;5;246mThought for \x1b[1m54s\x1b[0m\x1b[38;5;246m, read\x1b[39m x");
        assert_eq!(row.text, "Thought for 54s, read x");
        let grey = Style::default().fg(Color::Indexed(246));
        assert_eq!(row.runs[0], ("Thought for ".into(), grey));
        assert_eq!(row.runs[1], ("54s".into(), grey.add_modifier(Modifier::BOLD)));
        assert_eq!(row.runs[2], (", read".into(), grey));
        assert_eq!(row.runs[3], (" x".into(), Style::default()));
    }

    #[test]
    fn rgb_named_and_dim_colours() {
        let row = parse_row("\x1b[2m\x1b[34m~/x\x1b[0m \x1b[38;2;10;20;30mrgb\x1b[m plain");
        assert_eq!(
            row.runs[0],
            ("~/x".into(), Style::default().fg(Color::Blue).add_modifier(Modifier::DIM))
        );
        assert_eq!(row.runs[1], (" ".into(), Style::default()));
        assert_eq!(row.runs[2], ("rgb".into(), Style::default().fg(Color::Rgb(10, 20, 30))));
        assert_eq!(row.runs[3], (" plain".into(), Style::default()));
    }

    #[test]
    fn capture_keeps_pane_defaults_and_background_runs_across_rows() {
        let body = "plain\n\x1b[41mselected  \n    \n\x1b[49mend\n";
        for (wire, bg) in [
            ("#273849", Color::Rgb(39, 56, 73)),
            ("colour31", Color::Indexed(31)),
            ("brightblue", Color::LightBlue),
            ("white", Color::Gray),
            ("default", Color::Reset),
            ("terminal", Color::Reset),
            ("", Color::Reset),
        ] {
            let shot = parse_capture(&format!("{body}12|5|1|3|2|brightwhite|{wire}\n")).unwrap();
            let page = shot.for_page();
            assert_eq!((page.fg, page.bg, page.cursor), (Color::White, bg, Some((3, 2))));
            assert_eq!(page.rows[0].runs[0].1.bg, None);
            assert_eq!(
                page.rows[1].runs,
                vec![("selected  ".into(), Style::default().bg(Color::Red))]
            );
            assert_eq!(page.rows[2].runs, vec![("    ".into(), Style::default().bg(Color::Red))]);
            assert_eq!(page.rows[3].runs[0].1.bg, None);
            assert_eq!(page.rows.len(), 5);
        }
    }

    #[test]
    fn other_escapes_and_controls_are_dropped() {
        let row = parse_row("a\x1b]8;;http://x\x07link\x1b]8;;\x1b\\b\x1b[2Kc\u{200b}d ─│");
        assert_eq!(row.text, "alinkbcd ─│");
    }

    #[test]
    fn anchor_finds_the_composer_and_keeps_its_status_row() {
        let s = shot(&[
            "⏺ Reading the ticket first.",
            "",
            "· Vibing… (5m 55s)",
            RULE,
            "❯ ",
            RULE,
            "  ~/x | ⎇ main | Fable 5.1",
            "  ⏵⏵ auto mode on",
        ]);
        assert_eq!(s.anchor(), 2);
    }

    #[test]
    fn anchor_keeps_the_agy_spinner_and_wrapped_checklist_live() {
        let mut s = shot(&[
            "Earlier output",
            "⠋ 1/6 steps · Checking the state machine",
            " in the transition suite",
            "  ⎿  ✓ Read the ticket",
            "     ● Running the state transition test",
            "s for disconnected sessions",
            "     ○ Review the patch",
            "       against the two prior fixes",
            "     - Skip the network test",
            "     ✗ Reproduce the failure",
            "     ○ Commit the fix",
            RULE,
            "> ",
            RULE,
        ]);
        s.cols = RULE.width() as u16;
        assert_eq!(s.anchor(), 1, "start at the braille spinner before either kind of wrap");
    }

    #[test]
    fn anchor_ignores_prose_and_unattached_checklist_rows() {
        for above in [
            ["Earlier output", "Some prose", "     a line of tool output"],
            ["Earlier output", "     ✓ Done", "     ○ Pending"],
            ["  ⎿  Tool result", "     ✓ Done", "     ○ Pending"],
            ["  ⎿  ✓ Done", "ordinary prose separates the list", "     ○ Pending"],
            ["  ⎿  ✓ Done", "     ○ Pending", ""],
        ] {
            let [a, b, c] = above;
            let s = shot(&[a, b, c, RULE, "> ", RULE]);
            assert_eq!(s.anchor(), 2, "{above:?}");
        }
        let claude = shot(&["Earlier output", "  ⎿  ✓ Done", "     ○ Pending", RULE, "❯ ", RULE]);
        assert_eq!(claude.anchor(), 2);
    }

    #[test]
    fn anchor_keeps_an_agy_checklist_without_a_spinner() {
        let checklist =
            ["  ⎿  ● Running", "       more checks", "     ○ Pending", RULE, "> ", RULE];
        assert_eq!(shot(&checklist).anchor(), 0, "the elbow is already at the top");

        let mut lines = vec!["Earlier output", "One row of context"];
        lines.extend(checklist);
        assert_eq!(shot(&lines).anchor(), 1);
    }

    #[test]
    fn anchor_bounds_the_agy_checklist_search() {
        let make = |steps: usize, wraps| {
            let mut lines = vec!["⠋ Checking", "  ⎿  ● Running"];
            lines.extend(std::iter::repeat_n("     ○ Pending", steps - 1));
            lines.extend(std::iter::repeat_n("       continued", wraps));
            lines.extend([RULE, "> ", RULE]);
            shot(&lines)
        };
        assert_eq!(make(12, 12).anchor(), 0, "all twelve steps and twelve wrapped rows");
        assert_eq!(make(13, 0).anchor(), 13, "too many steps");
        assert_eq!(make(12, 13).anchor(), 25, "the elbow is beyond the row limit");
    }

    #[test]
    fn agy_tip_with_a_blank_before_the_composer_leaves_the_spinner_live() {
        for (decoration, top) in [
            (&["└ Tip: Press ctrl+r to review artifacts.", ""][..], 4),
            (&[""][..], 3),
            (&[][..], 2),
        ] {
            let raw = shot(
                &["Earlier output", "⠋ Comparing the panes... 4s"]
                    .into_iter()
                    .chain(decoration.iter().copied())
                    .chain([RULE, "> ", RULE])
                    .collect::<Vec<_>>(),
            );
            assert_eq!(raw.anchor(), 1);
            let page = raw.for_page();
            assert!(page.rows[2..top].iter().all(Row::blank));
            let anchor = page.anchor();
            let (view, at) = page.page_view(anchor, page.page_box());
            assert_eq!(&view[at..at + 2], &[1, top], "spinner and rule are adjacent and live");
        }
    }

    #[test]
    fn anchor_and_page_view_keep_agy_spinner_live_and_strip_its_tip_without_a_checklist() {
        let lines = [
            "4. READY, drop requires attention",
            "⣿ Evaluating each numbered user response against the remaining open items... 4s",
            "└ Tip: Press ctrl+r to review pending artifacts.",
            RULE,
            "> ",
            RULE,
            "~ | Gemini 4 Carbon (Medium) | 48%",
        ];
        let raw = Shot {
            rows: parse(&lines.join("\n")),
            cols: 80,
            cursor: Some((2, 4)),
            ..Default::default()
        };
        assert_eq!(raw.anchor(), 1, "raw anchor skips agy's tip row to reach the braille spinner");

        let page = raw.for_page();
        assert!(page.rows[2].blank(), "agy's U+2514 tip row is stripped: {:?}", page.rows[2]);
        let anchor = page.anchor();
        assert_eq!(anchor, 1, "page anchor skips the stripped blank tip row");
        let (view, at) = page.page_view(anchor, page.page_box());
        assert_eq!(view[at], 1, "live window starts at the braille spinner");
        assert_eq!(view[at + 1], 3, "stripped tip row leaves no blank gap above the top rule");

        // Wrapped spinner without a checklist keeps all wrapped rows live,
        // including when the first row wrapped on a trailing space in cell 80
        // (79 visible columns after terminal/tmux trailing-space trim).
        let first_79_plus_space = format!(
            "⣿ {} ",
            "x".repeat(77) // 2 ("⣿ ") + 77 + 1 trailing space = 80 cells; trimmed width = 79
        );
        assert_eq!(first_79_plus_space.trim_end().width(), 79);
        let raw_space_wrap = Shot {
            rows: parse(
                &[
                    "Earlier output",
                    first_79_plus_space.as_str(),
                    "4s",
                    "└ Tip: Press ctrl+r to review pending artifacts.",
                    RULE,
                    "> ",
                    RULE,
                ]
                .join("\n"),
            ),
            cols: 80,
            cursor: Some((2, 5)),
            ..Default::default()
        };
        assert_eq!(raw_space_wrap.anchor(), 1);
        let page_space_wrap = raw_space_wrap.for_page();
        assert!(page_space_wrap.rows[3].blank(), "tip stripped under wrapped spinner");
        assert_eq!(
            page_space_wrap.anchor(),
            1,
            "wrapped spinner ending in space stays live instead of anchoring on stripped tip"
        );

        // An 80-col wrapped spinner whose continuation starts with `>= 4s` stays anchored on the spinner.
        let ge_wrap = Shot {
            rows: parse(
                &[
                    format!("⣿ {}", "x".repeat(78)),
                    ">= 4s".into(),
                    RULE.into(),
                    "> ".into(),
                    RULE.into(),
                ]
                .join("\n"),
            ),
            cols: 80,
            cursor: Some((2, 3)),
            ..Default::default()
        };
        assert_eq!(ge_wrap.anchor(), 0);
        assert_eq!(ge_wrap.for_page().anchor(), 0);

        // A short independent line between an earlier braille row and `└ Tip:` stops the walk
        // and leaves the literal `└ Tip:` row unblanked.
        let separated = Shot {
            rows: parse(
                &[
                    "⣿ Earlier braille line",
                    "All checks passed.",
                    "└ Tip: retain this receipt",
                    RULE,
                    "> ",
                    RULE,
                ]
                .join("\n"),
            ),
            cols: 80,
            cursor: Some((2, 4)),
            ..Default::default()
        };
        let separated_page = separated.for_page();
        assert_eq!(
            separated_page.rows[2].text, "└ Tip: retain this receipt",
            "short independent line stops spinner lookback from blanking literal Tip prose"
        );
        assert_eq!(separated_page.anchor(), 2);

        // Idle agy screen without a braille spinner keeps the single context row,
        // and literal `└ Tip:` prose on Claude, Codex, or idle agy stays untouched.
        let idle = shot(&["Done.", "", RULE, "> ", RULE]);
        assert_eq!(idle.anchor(), 1);
        let idle_agy_prose = Shot {
            rows: parse(&["└ Tip: retain this receipt", RULE, "> ", RULE].join("\n")),
            cols: 80,
            cursor: Some((2, 2)),
            ..Default::default()
        };
        assert_eq!(idle_agy_prose.for_page().rows[0].text, "└ Tip: retain this receipt");

        let claude_prose = Shot {
            rows: parse(&["└ Tip: retain this receipt", RULE, "❯ ", RULE].join("\n")),
            cols: 80,
            cursor: Some((2, 2)),
            ..Default::default()
        };
        assert_eq!(
            claude_prose.for_page().rows[0].text,
            "└ Tip: retain this receipt",
            "Claude prose starting with U+2514 Tip: is never blanked"
        );

        let codex_prose = Shot {
            rows: parse(&["└ Tip: retain this receipt", "", "› "].join("\n")),
            cols: 80,
            cursor: Some((2, 2)),
            ..Default::default()
        };
        assert_eq!(codex_prose.for_page().rows[0].text, "└ Tip: retain this receipt");

        // Tree prose with U+2514 stays untouched; agy live spinner hints come out on for_page.
        assert_eq!(strip_hints(&parse_row("  └ src/live.rs")).text, "  └ src/live.rs");
        let agy_hint = Shot {
            rows: parse(&["⠋ Thinking... (esc to cancel)", RULE, "> ", RULE].join("\n")),
            cols: 80,
            cursor: Some((2, 2)),
            ..Default::default()
        };
        assert_eq!(agy_hint.for_page().rows[0].text, "⠋ Thinking...");
    }

    /// A dialog's heading is live, never in the fade (T-1143, the author
    /// asked whether questions and prompts show whole): from the first
    /// words under the transcript's mark, or from its frame's corner.
    #[test]
    fn anchor_takes_a_dialog_from_its_heading() {
        let s = shot(&[
            "⏺ Bash(cargo test)",
            "",
            "Do you want to run this command?",
            "  Run the tests",
            "",
            "❯ 1. Yes",
            "  2. No, and tell Claude what to do differently (esc)",
            "",
            "  ~/x | ⎇ main",
        ]);
        assert_eq!(s.anchor(), 2);
        let boxed = shot(&[
            "words",
            "",
            "╭──────────────╮",
            "│ Proceed?     │",
            "│ ❯ 1. Yes     │",
            "╰──────────────╯",
        ]);
        assert_eq!(boxed.anchor(), 2);
    }

    #[test]
    fn anchor_falls_back_to_the_last_rows() {
        let s = shot(&["a", "b", "c"]);
        assert_eq!(s.anchor(), 0);
        let lines: Vec<String> = (0..20).map(|i| format!("row {i}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(shot(&refs).anchor(), 12);
    }

    #[test]
    fn fade_keeps_more_toward_the_seam() {
        assert_eq!(fade_keep(0, 4), 0.2);
        assert_eq!(fade_keep(3, 4), 0.8);
        assert_eq!(indexed_rgb(246), Color::Rgb(148, 148, 148));
        assert_eq!(indexed_rgb(196), Color::Rgb(255, 0, 0));
        assert_eq!(indexed_rgb(16), Color::Rgb(0, 0, 0));
    }

    /// The bottom of a Claude Code screen with the person's status line, as
    /// captured from a mesimon pane on 2026-11-07 (Claude Code 2.1.3xx, 152
    /// columns; the words shortened): the spinner and its tip, the box with
    /// the prompt mark and a no-break space, the status line, the mode row
    /// with its hint in the timer's grey.
    fn claude_working() -> Shot {
        let rule = format!("\x1b[38;5;244m{}", "─".repeat(60));
        let lines = [
            "\x1b[38;5;231m⏺\x1b[39m Measuring before answering.".to_string(),
            String::new(),
            "\x1b[38;5;174m✳\x1b[39m \x1b[38;5;216mPhilosophizing…\x1b[38;5;174m \x1b[38;5;246m(17s · ↓\x1b[39m \x1b[38;5;246m1.2k tokens · esc to interrupt)\x1b[39m".into(),
            "\x1b[38;5;246m  ⎿ \u{a0}Tip: Just want the answer? Run /focus now to hide the steps\x1b[39m".into(),
            String::new(),
            rule.clone(),
            "\x1b[38;5;246m❯\u{a0}\x1b[39m".into(),
            rule,
            "\x1b[39m  \x1b[2m\x1b[34m…/T-1-retry\x1b[38;5;246m |\x1b[0m \x1b[2m\x1b[32m⎇ msmn/T-1\x1b[38;5;246m |\x1b[0m \x1b[2m\x1b[36mOpus 5.5 (high)\x1b[0m".into(),
            "  \x1b[38;5;220m⏵⏵ auto mode on\x1b[38;5;246m (shift+tab to cycle) · \x1b[38;5;174m⧉\x1b[39m \x1b[38;5;246m2\x1b[39m".into(),
        ];
        let rows = parse(&lines.join("\n"));
        Shot { rows, cols: 60, cursor: Some((2, 6)), ..Default::default() }
    }

    /// The page cuts everything under the box and takes the agent's key
    /// hints out of its status rows, keeping what they said (T-1156).
    #[test]
    fn the_page_cuts_the_footer_and_the_hints() {
        let shot = claude_working();
        assert_eq!(shot.box_rows(), Some((5, 7)));
        let page = shot.for_page();
        assert_eq!(page.rows.len(), 10, "the rows under the box stay");
        assert!(page.rows[8].text.contains("Opus 5.5 (high)"), "the person's status line");
        assert_eq!(
            page.rows[9].text, "  ⏵⏵ auto mode on · ⧉ 2",
            "its hint out: {:?}",
            page.rows[9]
        );
        assert_eq!(page.rows[2].text, "✳ Philosophizing… (17s · ↓ 1.2k tokens)", "the timer stays");
        assert!(page.rows[3].blank(), "the tip goes");
        assert_eq!(page.rows[0], shot.rows[0], "prose is untouched");
        assert_eq!(page.page_box(), Some((5, 6, 7)));
        // The kept words keep their own inks.
        assert!(page.rows[2].runs.iter().any(|(t, _)| t.contains("Philosophizing")));
    }

    /// T-1187: a named session's top rule carries its name (Claude Code
    /// 2.1.322, `claude -n 'hello world'`, its inks as captured). The box is
    /// Claude's three rows, not Codex's lone prompt row the cursor found,
    /// and the page draws its top rule without the name, in the rule's ink.
    #[test]
    fn a_named_sessions_box_is_found_and_drawn_without_the_name() {
        let ink = "\x1b[38;5;244m";
        let lines = [
            "⏺ Done.".to_string(),
            String::new(),
            format!("{ink}{} hello world ─\x1b[39m", "─".repeat(46)),
            "❯\u{a0}\x1b[2mTry \"fix lint errors\"\x1b[0m".to_string(),
            format!("{ink}{}\x1b[39m", "─".repeat(60)),
            "  \x1b[38;5;220m⏵⏵ auto mode on\x1b[38;5;246m (shift+tab to cycle)\x1b[39m"
                .to_string(),
        ];
        let shot = Shot {
            rows: parse(&lines.join("\n")),
            cols: 60,
            cursor: Some((2, 3)),
            ..Default::default()
        };
        assert_eq!(shot.box_rows(), Some((2, 4)), "the box, from its named rule");
        assert_eq!(shot.box_holds(), Some(false), "the placeholder is no words");
        let page = shot.for_page();
        assert_eq!(page.page_box(), Some((2, 3, 4)));
        assert_eq!(page.rows[2].text, "─".repeat(60), "the name is not drawn");
        assert_eq!(page.rows[2].runs, page.rows[4].runs, "in the rule's own ink");
        // A rule with no name is left as the pane drew it.
        assert_eq!(nameless(&page.rows[4]), page.rows[4]);
    }

    #[test]
    fn the_session_survey_goes_wherever_it_stands() {
        let survey = [
            "● How is Claude doing this session? (optional)",
            "  1: Bad    2: Fine    3: Good   0: Dismiss",
        ];
        let rule = "─".repeat(60);
        let body = ["⏺ Done.", "", rule.as_str(), "❯ ", rule.as_str()];
        // Over the box, and under it.
        for (over, screen) in
            [(true, [&survey[..], &body[..]].concat()), (false, [&body[..], &survey[..]].concat())]
        {
            let shot = Shot {
                rows: screen.iter().map(|t| parse_row(t)).collect(),
                cols: 60,
                cursor: Some((2, if over { 5 } else { 3 })),
                ..Default::default()
            };
            let page = shot.for_page();
            let (q, k) = if over { (0, 1) } else { (5, 6) };
            assert!(page.rows[q].blank(), "the question goes ({over}): {:?}", page.rows[q]);
            assert!(page.rows[k].blank(), "its keys go ({over}): {:?}", page.rows[k]);
            assert_eq!(page.rows[if over { 2 } else { 0 }].text, "⏺ Done.", "prose stays");
            assert!(page.page_box().is_some());
        }
        assert!(is_survey_keys("1: Bad   2: Fine   3: Good   0: Dismiss"));
        assert!(is_survey_keys("  1: Yes  2: No"));
        assert!(!is_survey_keys("1: Bad"), "one key is a list item");
        assert!(!is_survey_keys("1: run it  2: skip"), "a sentence is not a key");
        assert!(!is_survey_keys("step 1: build  step 2: test"));
        assert!(is_survey_question("● How is Claude doing this session? (optional)"));
        assert!(is_survey_question("  Rate this session?"));
        assert!(!is_survey_question("⏺ Done."));
    }

    #[test]
    fn codex_warning_keeps_its_text_without_the_function_key_hint() {
        let mut s = shot(&[
            "› Ask Codex to do anything",
            "",
            "  GPT-6.2-Astra high · /workspace",
            "  available in /workspace…",
            "  · \x1b[1mf2\x1b[0m to view",
        ]);
        s.cursor = Some((2, 0));
        let page = s.for_page();
        assert_eq!(page.rows[2].text, s.rows[2].text);
        assert_eq!(page.rows[3].text, s.rows[3].text);
        assert!(page.rows[4].blank(), "{:?}", page.rows[4]);

        s.rows[3] = parse_row("  ⚠ 2 warnings · \x1b[1mf2\x1b[0m to view");
        s.rows.truncate(4);
        assert_eq!(s.for_page().rows[3].text, "  ⚠ 2 warnings");
    }

    #[test]
    fn a_hint_is_a_key_and_what_it_does() {
        let strip = |t: &str| strip_hints(&parse_row(t)).text;
        assert_eq!(strip("  ⎿  Read 212 lines (ctrl+o to expand)"), "  ⎿  Read 212 lines");
        assert_eq!(strip("✻ Thinking… (12s · esc to interrupt)"), "✻ Thinking… (12s)");
        assert_eq!(strip("· Vibing… (esc to interrupt · 4s)"), "· Vibing… (4s)");
        assert_eq!(strip("✢ Baking… (esc to interrupt · ctrl+t to show todos)"), "✢ Baking…");
        assert_eq!(strip("✻ Churned for 28s · done 6:03 PM"), "✻ Churned for 28s · done 6:03 PM");
        assert_eq!(strip("✶ Waiting (? for shortcuts)"), "✶ Waiting");
        assert_eq!(strip("✶ Waiting (Press Esc again to clear)"), "✶ Waiting");
        // Prose and prompts never pass through it, whatever they say.
        let prose = "⏺ Press ctrl+c to stop it (esc to interrupt).";
        assert_eq!(strip(prose), prose);
        assert_eq!(strip("❯ (tab to complete)"), "❯ (tab to complete)");
        // A bullet is not a spinner: only `Verbing…` makes a `·` row chrome,
        // and `*` is nobody's spinner.
        assert_eq!(strip("· run the suite (ctrl+c to stop)"), "· run the suite (ctrl+c to stop)");
        assert_eq!(strip("* see docs (? for shortcuts)"), "* see docs (? for shortcuts)");
        // Words that are not a key stay.
        assert_eq!(strip("  ⎿  (moved to trash)"), "  ⎿  (moved to trash)");
        assert_eq!(strip("  ⎿  (see docs for details)"), "  ⎿  (see docs for details)");
    }

    /// A placeholder is nothing typed: the cursor parked before it. Words
    /// with the cursor after them, or wrapped under the prompt, are held.
    #[test]
    fn the_box_holds_words_only_past_its_placeholder() {
        let boxed = |prompt: &str, wrapped: Option<&str>, cursor: (u16, u16)| {
            let mut lines = vec![RULE, prompt];
            lines.extend(wrapped);
            lines.push(RULE);
            Shot {
                rows: parse(&lines.join("\n")),
                cols: 80,
                cursor: Some(cursor),
                ..Default::default()
            }
        };
        assert_eq!(boxed("❯\u{a0}", None, (2, 1)).box_holds(), Some(false), "empty");
        assert_eq!(
            boxed("❯\u{a0}build it, use recommended", None, (2, 1)).box_holds(),
            Some(false),
            "the agent's suggestion"
        );
        assert_eq!(boxed("❯ half a thought", None, (16, 1)).box_holds(), Some(true), "a draft");
        assert_eq!(
            boxed("❯ retry with backoff", Some("  cap it at 30 s"), (2, 1)).box_holds(),
            Some(true),
            "wrapped words are words wherever the cursor is"
        );
        assert_eq!(shot(&["⏺ no box here"]).box_holds(), None);
        // What it holds, its wrapped rows joined; a placeholder holds none.
        assert_eq!(
            boxed("❯ retry with backoff", Some("  cap it at 30 s"), (16, 2)).box_text().as_deref(),
            Some("retry with backoff cap it at 30 s")
        );
        assert_eq!(boxed("❯\u{a0}build it", None, (2, 1)).box_text(), None);
    }

    /// Codex's lone prompt row gets the page's own rules, over and under,
    /// so it closes and opens as Claude Code's box does (T-1156).
    #[test]
    fn codex_is_framed_by_the_page() {
        let mut lines: Vec<&str> = vec!["\x1b[1m•\x1b[0m done"];
        lines.extend(["", "", "\x1b[1m›\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m"]);
        lines.extend(["", "  GPT high · Context 2% used", "  ? for shortcuts"]);
        let shot = Shot {
            rows: parse(&lines.join("\n")),
            cols: 40,
            cursor: Some((2, 3)),
            ..Default::default()
        };
        assert_eq!(shot.box_rows(), Some((3, 3)));
        assert_eq!(shot.box_holds(), Some(false), "its placeholder");
        let page = shot.for_page();
        assert_eq!(page.rows.len(), 7, "its status row stays, its hints row is blank");
        assert_eq!(page.page_box(), Some((2, 3, 4)));
        assert_eq!(page.rows[4].text, "-".repeat(40));
        assert!(page.rows[5].text.contains("Context 2% used"), "{:?}", page.rows[5]);
        assert!(page.rows[6].blank(), "a row of hints alone: {:?}", page.rows[6]);
        assert_eq!(page.prompt_row(), Some(3), "the field still finds its row");
        // An agent's own row of hyphens over the prompt is the agent's: the
        // page's rule is the one with no runs.
        let mut lines: Vec<&str> = vec!["\x1b[1m•\x1b[0m done", "----------"];
        lines.extend(["\x1b[1m›\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m", ""]);
        let shot = Shot {
            rows: parse(&lines.join("\n")),
            cols: 40,
            cursor: Some((2, 2)),
            ..Default::default()
        };
        let page = shot.for_page();
        assert_eq!(page.rows[1].text, "----------", "the agent's row stays");
        assert_eq!(page.page_box(), Some((2, 2, 3)), "no page rule over the prompt");
    }

    /// The installed agents' own screens (T-1156), captured by
    /// `ci/pane-capture.py` into `MESIMON_PANE_CAPTURES`: every box is found,
    /// nothing of the agent's is left under it, no key hint the page knows
    /// of survives in its status rows, an idle box holds nothing, and a
    /// dialog is never read as a box. Nothing to read without the variable:
    /// the captures stay on the machine that made them.
    #[test]
    fn every_capture_anchors_cuts_the_footer_and_strips_the_chrome() {
        let Some(dir) = std::env::var_os("MESIMON_PANE_CAPTURES") else { return };
        let dir = std::path::PathBuf::from(dir);
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).expect("the captures") {
            let path = entry.expect("an entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("txt") {
                continue;
            }
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
            let raw = std::fs::read_to_string(&path).expect("a capture");
            let at = std::fs::read_to_string(path.with_extension("cursor")).expect("its cursor");
            let n: Vec<u16> = at.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            let shot = Shot {
                rows: parse(&raw),
                cols: n[2],
                cursor: Some((n[0], n[1])),
                ..Default::default()
            };
            seen += 1;
            if name.starts_with("permission") {
                assert_eq!(shot.box_rows(), None, "{name}: a dialog is not a box");
                continue;
            }
            let (top, _) = shot.box_rows().unwrap_or_else(|| panic!("{name}: no box found"));
            let page = shot.for_page();
            assert!(page.page_box().is_some(), "{name}: the page's box");
            let (_, _, bottom) = page.page_box().expect("the box");
            for (i, row) in page.rows.iter().enumerate() {
                for hint in ["to interrupt", "to expand", "for shortcuts", "to cycle", "Tip:"] {
                    let lead = row.text.trim_start();
                    let agy_box = page.rows.get(top + 1).is_some_and(|r| r.text.starts_with('>'));
                    let chrome = i > bottom
                        || lead.starts_with(CHROME)
                        || (agy_box && i < top && is_agy_spinner(lead));
                    assert!(
                        !(chrome && row.text.contains(hint)),
                        "{name}: a hint survives: {:?}",
                        row.text
                    );
                }
            }
            let _ = top;
            if name.starts_with("idle") {
                assert_eq!(shot.box_holds(), Some(false), "{name}: an idle box holds nothing");
            }
        }
        assert!(seen > 0, "no captures in {}", dir.display());
    }
}
