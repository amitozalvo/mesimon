//! A typed ask's words on the ticket page (T-1786): its reason and its
//! link drawn by the page's own code, as for any hand, and its `why` as
//! Markdown in the body's ink, folded to the rows the room has. The whole of
//! it is the reader's (`Tab`). Where a link is, and whether it is drawn, is
//! the page's code, untouched: this module adds one rule, `LinkPlace::is_page_stop`.
use crate::rich::Newline;
use crate::transcript::AskParts;
use ratatui::text::{Line, Span};
use std::collections::HashSet;

/// The most `why` rows the selected hand shows before `tab more` (D1).
pub(crate) const WHY_ROWS: usize = 4;

/// How much of a hand's words the page lays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Fold {
    /// Its reason alone: a hand the person is not on (D3).
    Reason,
    /// Its reason, at most this many `why` rows, and its link: the hand the
    /// person is on. `Sheet` while its answer rows are open under it, where
    /// Enter is theirs and `tab` is what opens the rest.
    Open(usize),
    Sheet(usize),
    /// Its reason, its whole `why` and its link, no key named: a hand the
    /// person is not on, in the full-screen conversation (T-2029).
    Words,
    /// The hand open in place (T-1884): its reason, its whole `why` and its
    /// link. Its detail is the open hand's, under a rule (`answers::splice`).
    Whole,
}

/// A line of a hand (its reason, its link) drawn as the page draws it.
pub(crate) type Main<'a> = &'a dyn Fn(&str) -> Vec<Line<'static>>;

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

/// How many rows the open hand's reason and link take, as `main` draws
/// them, and its `+ detail` row (T-1884): the room left for its `why` is
/// measured against them.
pub(crate) fn fixed_rows(parts: &AskParts, main: Main) -> usize {
    main(&parts.reason).len()
        + parts.url.as_deref().map_or(0, |u| main(u).len())
        + usize::from(parts.detail > 0)
}

/// Which of a typed ask's texts have a link (T-2153): the fold alone then
/// says whether the page stops at it, and the texts are read once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LinkPlace {
    reason: bool,
    why: bool,
    url: bool,
}

/// Where `parts` has each of `links`. `norm` is the normalization the list
/// itself was extracted under, so a target compares as the list spells it.
pub(crate) fn link_places<'a>(
    parts: &AskParts,
    links: impl ExactSizeIterator<Item = &'a mesimon_core::links::Found>,
    norm: fn(&str) -> String,
) -> Vec<LinkPlace> {
    if links.len() == 0 {
        return Vec::new();
    }
    let targets = |s: &str| -> HashSet<mesimon_core::links::Found> {
        mesimon_core::links::extract(&norm(s)).into_iter().map(|l| l.target).collect()
    };
    let (reason, why) = (targets(&parts.reason), targets(&parts.why));
    let url = parts.url.as_deref().map(targets).unwrap_or_default();
    links
        .map(|l| LinkPlace {
            reason: reason.contains(l),
            why: why.contains(l),
            url: url.contains(l),
        })
        .collect()
}

impl LinkPlace {
    /// T-1786's one link rule, decided from the source text, never from the
    /// screen: a typed hand's link found only in what the fold leaves out
    /// (its `why`, shown or folded, and the link line of a hand folded to
    /// its reason) is no page stop, and is walked in the reader. Every other
    /// link of main's list is a stop as on main.
    pub(crate) fn is_page_stop(self, fold: Fold) -> bool {
        let open = fold != Fold::Reason;
        // Full screen the `why` is on the page whole (T-2029).
        let whole = matches!(fold, Fold::Words | Fold::Open(usize::MAX));
        let shown = self.reason || open && self.url || whole && self.why;
        let hidden = self.why || !open && self.url;
        shown || !hidden
    }
}

/// The `why` rows `room` leaves an open hand under its head, its reason, its
/// link, the hint row and `below` rows of its own (the open sheet): at
/// most `most`, none where the room holds only those, so the link row is
/// never cut off under the hint. A room not measured yet (0) gives the most.
pub(crate) fn fit(room: usize, fixed: usize, below: usize, most: usize) -> usize {
    if room == 0 {
        return most;
    }
    room.saturating_sub(1 + fixed + 1 + below).min(most)
}

/// `parts` laid at `width` for `fold`, unguttered: the reason and the link
/// line as `main` draws them, the `why` between them in the page's own ink
/// and its Markdown; a cut ends in `~` with a dim `+ N more rows ∙ tab
/// more` under it. `Open(n)` is `n` rows and the hint's: a `why` that fits
/// in both whole is drawn whole, no hint (up to `WHY_ROWS`), as the hint is
/// only ever there for rows it cut.
pub(crate) fn lay(
    parts: &AskParts,
    width: usize,
    theme: &crate::theme::Theme,
    fold: Fold,
    selected: Option<&mesimon_core::links::Found>,
    main: Main,
) -> Vec<Line<'static>> {
    let mut rows = main(&parts.reason);
    let most = match fold {
        Fold::Reason => return rows,
        Fold::Open(most) | Fold::Sheet(most) => most,
        Fold::Whole | Fold::Words => usize::MAX,
    };
    let mut why = render(&parts.why, width, theme, selected);
    let total = why.len();
    if total > most.saturating_add(1).min(WHY_ROWS.max(most)) {
        why.truncate(most);
        // The cut mark ends words, never a blank between paragraphs.
        while why.last().is_some_and(blank) {
            why.pop();
        }
        crate::rich::mark_cut(&mut why, width, theme);
    }
    let hidden = total - why.len();
    rows.extend(why);
    let named = !matches!(fold, Fold::Whole | Fold::Words);
    let detail = parts.detail > 0 && parts.gone.is_none() && named;
    // Enter opens a closed hand with its detail; `tab` shows the rest of a
    // `why`, and of a hand already open.
    let key = if detail && !matches!(fold, Fold::Sheet(_)) { "enter" } else { "tab" };
    if hidden > 0 {
        rows.push(chrome(Line::from(Span::styled(more_words(hidden, detail, key), theme.dim2()))));
    }
    if let Some(url) = parts.url.as_deref() {
        rows.extend(main(url));
    }
    // The hand has a detail (T-1884): the row that becomes its rule, its `+`
    // the first stroke of it.
    if detail && hidden == 0 {
        rows.push(chrome(hint_row(&format!("+ detail ∙ {key} more"), theme)));
    }
    if let Some(gone) = parts.gone.as_deref().filter(|_| named) {
        rows.push(chrome(Line::from(Span::styled(gone.to_string(), theme.dim2()))));
    }
    rows
}

/// `line` as the page's own words, which no drag copies (T-2029).
pub(super) fn chrome(mut line: Line<'static>) -> Line<'static> {
    crate::rich::RowMeets::Chrome.on(&mut line);
    line
}

/// A hint row: its words in `dim2`, the `∙` and `more` dimmer, as the
/// footer spells a key.
fn hint_row(words: &str, theme: &crate::theme::Theme) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, part) in words.split(" ∙ ").enumerate() {
        if i > 0 {
            spans.push(Span::styled(" ∙ ", theme.dim3()));
        }
        match part.strip_suffix(" more") {
            Some(key) if matches!(key, "tab" | "enter") => {
                spans.push(Span::styled(key.to_string(), theme.dim2()));
                spans.push(Span::styled(" more", theme.quiet_words()));
            }
            _ => spans.push(Span::styled(part.to_string(), theme.dim2())),
        }
    }
    Line::from(spans)
}

fn blank(line: &Line<'static>) -> bool {
    line.spans.iter().all(|s| s.content.trim().is_empty())
}

/// The hint under a folded `why`, naming the hand's detail where it has one
/// (T-1884).
pub(crate) fn more_words(hidden: usize, detail: bool, key: &str) -> String {
    let rows = if hidden == 1 { "row" } else { "rows" };
    let detail = if detail { " ∙ detail" } else { "" };
    format!("+ {hidden} more {rows}{detail} ∙ {key} more")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Flavor, Profile, Theme};
    use ratatui::style::Style;

    fn theme() -> Theme {
        Theme::new(Flavor::Graphite, Profile::TrueColor)
    }

    fn text(rows: &[Line<'static>]) -> Vec<String> {
        rows.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    fn parts(why: &str) -> AskParts {
        AskParts { reason: "Pick a lock mode".into(), why: why.into(), ..Default::default() }
    }

    /// The page's plain drawing of a line, inked.
    fn plain(ink: Style) -> impl Fn(&str) -> Vec<Line<'static>> {
        move |s: &str| vec![Line::from(Span::styled(s.to_string(), ink))]
    }

    #[test]
    fn a_folded_why_is_cut_by_rows_with_the_cut_mark_and_the_hint() {
        let why = "Choose lock mode:\n\n- strict: every write waits\n- loose: reads skip it\n- off\n- auto";
        let laid = lay(&parts(why), 40, &theme(), Fold::Open(3), None, &plain(Style::default()));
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
            Fold::Open(2),
            None,
            &plain(Style::default()),
        );
        assert_eq!(text(&laid), ["Pick a lock mode", "One.~", "+ 4 more rows ∙ tab more"]);
    }

    #[test]
    fn a_why_that_fits_has_no_cut_and_no_hint_and_an_unopened_hand_is_its_reason() {
        let laid =
            lay(&parts("Short."), 40, &theme(), Fold::Open(4), None, &plain(Style::default()));
        assert_eq!(text(&laid), ["Pick a lock mode", "Short."]);
        let folded =
            lay(&parts("Short."), 40, &theme(), Fold::Reason, None, &plain(Style::default()));
        assert_eq!(text(&folded), ["Pick a lock mode"]);
    }

    #[test]
    fn the_why_never_wears_the_reasons_ink() {
        let ink = Style::default().fg(ratatui::style::Color::Rgb(242, 165, 49));
        let laid = lay(&parts("Body **words**."), 40, &theme(), Fold::Open(4), None, &plain(ink));
        assert!(laid[0].spans.iter().all(|s| s.style.fg == ink.fg));
        assert!(laid[1].spans.iter().all(|s| s.style.fg != ink.fg), "{:?}", laid[1]);
    }

    #[test]
    fn the_room_fits_the_why_between_none_and_four_rows() {
        assert_eq!(fit(0, 2, 5, WHY_ROWS), WHY_ROWS, "unmeasured");
        assert_eq!(fit(30, 2, 5, WHY_ROWS), WHY_ROWS);
        // 80×24 with the sheet open: 12 rows, head 1, reason 2, hint 1, sheet 5.
        assert_eq!(fit(12, 2, 5, WHY_ROWS), 3);
        assert_eq!(fit(6, 2, 0, WHY_ROWS), 2);
        assert_eq!(fit(4, 2, 0, WHY_ROWS), 0, "the hint and the link row before any why row");
        assert_eq!(fit(3, 2, 5, WHY_ROWS), 0);
    }

    #[test]
    fn a_link_only_in_the_why_or_a_folded_link_line_is_no_page_stop() {
        use mesimon_core::links::Found;
        let p = AskParts {
            reason: "Read https://a.example/r and run `cargo check`".into(),
            why: "See https://b.example/w and https://a.example/r.".into(),
            url: Some("https://c.example/u".into()),
            ..Default::default()
        };
        let url = |u: &str| Found::Url(u.into());
        let open = Fold::Open(4);
        let stop = |fold, target: &Found| {
            link_places(&p, [target].into_iter(), crate::peek::sanitize)[0].is_page_stop(fold)
        };
        assert!(stop(open, &url("https://a.example/r")), "the reason's, also in the why");
        assert!(stop(open, &Found::Command("cargo check".into())));
        assert!(!stop(open, &url("https://b.example/w")), "the why's alone");
        assert!(stop(open, &url("https://c.example/u")), "the link line, open");
        assert!(!stop(Fold::Reason, &url("https://c.example/u")), "folded away");
        assert!(stop(open, &Found::Ticket("T-9".into())), "a link from elsewhere is main's");
    }
}
