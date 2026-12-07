//! A typed ask's words on the ticket page (T-1786): its reason in the
//! needs-you ink, its `why` as Markdown in the body's, folded to the rows
//! the room has, and its link. The whole of it is the reader's (`Tab`).
use crate::rich::Newline;
use crate::transcript::AskParts;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// The most `why` rows the selected hand shows before `tab more` (D1).
pub(crate) const WHY_ROWS: usize = 4;

/// How much of a hand's words the page lays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Fold {
    /// Its reason alone: a hand the person is not on (D3).
    Reason,
    /// Its reason, at most this many `why` rows, and its link.
    Open(usize),
}

fn render(
    src: &str,
    width: usize,
    theme: &crate::theme::Theme,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Line<'static>> {
    let clean = crate::peek::reply_source(src);
    if clean.trim().is_empty() {
        return Vec::new();
    }
    match selected {
        Some(sel) => crate::rich::render_all_with_link(&clean, width, theme, Newline::Space, sel),
        None => crate::rich::render_all(&clean, width, theme, Newline::Space),
    }
}

/// The reason's rows in `ink`, bold: the one line of the hand that is the
/// person's to act on (D2). Drawn as the `why` is, so its links and commands
/// are marked and its text crosses the cell scrub; a reason the renderer
/// leaves no words of (`---`, a thematic break) is drawn as its scrubbed
/// text instead (T-1786).
fn reason_rows(
    parts: &AskParts,
    width: usize,
    theme: &crate::theme::Theme,
    ink: Style,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Line<'static>> {
    let ink = ink.add_modifier(Modifier::BOLD);
    let mut rows = render(&parts.reason, width, theme, selected);
    if rows.iter().all(blank) {
        let plain = mesimon_core::text::scrub_cells(&parts.reason, true);
        rows = crate::peek::wrap(&plain, width, usize::MAX).into_iter().map(Line::from).collect();
    }
    for row in &mut rows {
        for s in &mut row.spans {
            s.style = s.style.patch(ink);
        }
    }
    rows
}

/// How many rows the open hand's reason and link take at `width`: the room
/// left for its `why` is measured against them.
pub(crate) fn fixed_rows(parts: &AskParts, width: usize, theme: &crate::theme::Theme) -> usize {
    reason_rows(parts, width, theme, Style::default(), None).len()
        + parts.url.as_deref().map_or(0, |u| render(u, width, theme, None).len())
}

/// A typed ask's page stops (`^n`), once each (T-1786): its reason's links
/// and its link where the fold draws it. A link inside the `why`, shown or
/// folded, is the reader's to walk, never the page's.
pub(crate) fn stops(parts: &AskParts, fold: Fold) -> Vec<mesimon_core::links::Link> {
    let mut text = crate::peek::reply_source(&parts.reason);
    if let (Fold::Open(_), Some(url)) = (fold, parts.url.as_deref()) {
        text.push('\n');
        text.push_str(url);
    }
    let mut seen = std::collections::HashSet::new();
    mesimon_core::links::extract(&text)
        .into_iter()
        .filter(|l| seen.insert(l.target.clone()))
        .collect()
}

/// The row of `rows` (as `lay` laid them, guttered or not) a stop of
/// `stops` is drawn on: the reason's row that holds its spelling (or its
/// first dozen characters, where the wrap split it), else the link row.
pub(crate) fn stop_row(
    rows: &[Line<'static>],
    parts: &AskParts,
    width: usize,
    theme: &crate::theme::Theme,
    fold: Fold,
    spelling: &str,
) -> usize {
    let reason = reason_rows(parts, width, theme, Style::default(), None).len().min(rows.len());
    let text = mesimon_core::text::scrub_cells(spelling, true);
    let head: String = text.chars().take(12).collect();
    let find = |needle: &str| {
        rows[..reason].iter().position(|line| {
            let row: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            row.contains(needle)
        })
    };
    let url = match (fold, parts.url.as_deref()) {
        (Fold::Open(_), Some(u)) => {
            let laid = lay(parts, width, theme, Style::default(), fold, None).len();
            Some(laid.saturating_sub(render(u, width, theme, None).len()))
        }
        _ => None,
    };
    find(&text).or_else(|| find(&head)).or(url).unwrap_or(0)
}

/// The `why` rows `room` leaves an open hand under its head, its reason, its
/// link, the hint row and `below` rows of its own (the open sheet): at
/// most `WHY_ROWS`, none where the room holds only those, so the link row is
/// never cut off under the hint. A room not measured yet (0) gives the most.
pub(crate) fn fit(room: usize, fixed: usize, below: usize) -> usize {
    if room == 0 {
        return WHY_ROWS;
    }
    room.saturating_sub(1 + fixed + 1 + below).min(WHY_ROWS)
}

/// `parts` laid at `width` for `fold`, unguttered. The `why` keeps the
/// page's own ink and its Markdown; a cut ends in `~` with a dim
/// `+ N more rows ∙ tab more` under it. `Open(n)` is `n` rows and the
/// hint's: a `why` that fits in both whole is drawn whole, no hint (up to
/// `WHY_ROWS`), as the hint is only ever there for rows it cut.
pub(crate) fn lay(
    parts: &AskParts,
    width: usize,
    theme: &crate::theme::Theme,
    ink: Style,
    fold: Fold,
    selected: Option<&mesimon_core::links::Found>,
) -> Vec<Line<'static>> {
    let mut rows = reason_rows(parts, width, theme, ink, selected);
    let Fold::Open(most) = fold else { return rows };
    let mut why = render(&parts.why, width, theme, selected);
    let total = why.len();
    if total > (most + 1).min(WHY_ROWS).max(1) {
        why.truncate(most);
        // The cut mark ends words, never a blank between paragraphs.
        while why.last().is_some_and(blank) {
            why.pop();
        }
        crate::rich::mark_cut(&mut why, width, theme);
    }
    let hidden = total - why.len();
    rows.extend(why);
    if hidden > 0 {
        rows.push(Line::from(Span::styled(more_words(hidden), theme.dim2())));
    }
    if let Some(url) = parts.url.as_deref() {
        rows.extend(render(url, width, theme, selected));
    }
    rows
}

fn blank(line: &Line<'static>) -> bool {
    line.spans.iter().all(|s| s.content.trim().is_empty())
}

/// The hint under a folded `why`.
pub(crate) fn more_words(hidden: usize) -> String {
    let rows = if hidden == 1 { "row" } else { "rows" };
    format!("+ {hidden} more {rows} ∙ tab more")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Flavor, Profile, Theme};

    fn theme() -> Theme {
        Theme::new(Flavor::Graphite, Profile::TrueColor)
    }

    fn text(rows: &[Line<'static>]) -> Vec<String> {
        rows.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    fn parts(why: &str) -> AskParts {
        AskParts { reason: "Pick a lock mode".into(), why: why.into(), url: None }
    }

    #[test]
    fn a_folded_why_is_cut_by_rows_with_the_cut_mark_and_the_hint() {
        let why = "Choose lock mode:\n\n- strict: every write waits\n- loose: reads skip it\n- off\n- auto";
        let laid = lay(&parts(why), 40, &theme(), Style::default(), Fold::Open(3), None);
        let rows = text(&laid);
        assert_eq!(rows[0], "Pick a lock mode");
        // Cut by rows, not by paragraph: the options under a one-line lead-in show.
        assert!(rows[1].starts_with("Choose lock mode:"), "{rows:?}");
        assert!(rows[3].contains("strict") && rows[3].ends_with('~'), "{rows:?}");
        assert_eq!(rows.last().unwrap(), "+ 3 more rows ∙ tab more", "{rows:?}");
    }

    #[test]
    fn a_cut_on_the_blank_between_paragraphs_marks_the_words_above_it() {
        let laid = lay(
            &parts("One.\n\nTwo.\n\nThree."),
            40,
            &theme(),
            Style::default(),
            Fold::Open(2),
            None,
        );
        assert_eq!(text(&laid), ["Pick a lock mode", "One.~", "+ 4 more rows ∙ tab more"]);
    }

    #[test]
    fn a_why_that_fits_has_no_cut_and_no_hint_and_an_unopened_hand_is_its_reason() {
        let laid = lay(&parts("Short."), 40, &theme(), Style::default(), Fold::Open(4), None);
        assert_eq!(text(&laid), ["Pick a lock mode", "Short."]);
        let folded = lay(&parts("Short."), 40, &theme(), Style::default(), Fold::Reason, None);
        assert_eq!(text(&folded), ["Pick a lock mode"]);
    }

    #[test]
    fn the_reason_alone_wears_the_ink_bold() {
        let ink = Style::default().fg(ratatui::style::Color::Rgb(242, 165, 49));
        let laid = lay(&parts("Body **words**."), 40, &theme(), ink, Fold::Open(4), None);
        assert!(laid[0]
            .spans
            .iter()
            .all(|s| s.style.fg == ink.fg && s.style.add_modifier.contains(Modifier::BOLD)));
        assert!(laid[1].spans.iter().all(|s| s.style.fg != ink.fg), "{:?}", laid[1]);
    }

    #[test]
    fn the_room_fits_the_why_between_none_and_four_rows() {
        assert_eq!(fit(0, 2, 5), WHY_ROWS, "unmeasured");
        assert_eq!(fit(30, 2, 5), WHY_ROWS);
        // 80×24 with the sheet open: 12 rows, head 1, reason 2, hint 1, sheet 5.
        assert_eq!(fit(12, 2, 5), 3);
        assert_eq!(fit(6, 2, 0), 2);
        assert_eq!(fit(4, 2, 0), 0, "the hint and the link row before any why row");
        assert_eq!(fit(3, 2, 5), 0);
    }
}
