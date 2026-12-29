//! The Warnings dialog (T-2177): every standing warning as a row with what
//! can be done about it, and under the list the selected one in plain
//! words: what stopped, how to fix it, and what the tool itself said.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use super::dialog;
use crate::app::warnings::{CheckWord, Checked};
use crate::app::App;
use crate::text::truncate;
use mesimon_core::keymap::Scope;
use mesimon_core::text::scrub_cells;
use mesimon_core::warning;

/// The list's window: past this many warnings it scrolls with the cursor,
/// so the selected one's words keep most of a short screen.
const LIST_ROWS: usize = 5;

pub(super) fn draw(f: &mut Frame, app: &App, idx: usize, scroll: u16) {
    let theme = &app.theme;
    let ctx = app.frame_ctx();
    let all = app.warnings_in(&ctx);
    let probe = dialog::centred(f.area(), 12, dialog::MAX_W);
    let w = probe.width.saturating_sub(2) as usize;
    let idx = idx.min(all.len().saturating_sub(1));
    let clean = |s: &str| scrub_cells(s, false);

    // ---- the list ------------------------------------------------------
    let mut list: Vec<Line<'static>> = Vec::new();
    let mut picks: Vec<(usize, usize)> = Vec::new();
    let first = idx.saturating_sub(LIST_ROWS - 1);
    for (i, n) in all.iter().enumerate().skip(first).take(LIST_ROWS) {
        let selected = i == idx;
        let right = warning::act_word(n, &ctx);
        let room = w.saturating_sub(right.width() + 7);
        let title = truncate(&clean(&(warning::row(n).title)(n)), room);
        let (lead, ink, quiet) = if selected {
            let sel = theme.selected_row().fg(theme.sel.base);
            (" ▸ ", sel, sel)
        } else {
            ("   ", theme.base(), theme.dim2())
        };
        let used = lead.width() + title.width();
        let pad = w.saturating_sub(used + right.width() + 2);
        let mut line = Line::from(vec![
            Span::styled(lead.to_string(), ink),
            Span::styled(title, ink),
            Span::styled(" ".repeat(pad), ink),
            Span::styled(right, quiet),
            Span::styled("  ".to_string(), ink),
        ]);
        if selected {
            line = line.style(theme.selected_row());
        }
        picks.push((1 + list.len(), i));
        list.push(line);
    }

    // ---- the selected one, in words --------------------------------------
    let text_w = w.saturating_sub(6).max(8);
    let mut detail: Vec<Line<'static>> = Vec::new();
    let para = |out: &mut Vec<Line<'static>>, lead: &str, text: &str, ink| {
        for (i, row) in crate::peek::wrap(&clean(text), text_w.saturating_sub(lead.width()), 12)
            .into_iter()
            .enumerate()
        {
            let lead = if i == 0 { lead.to_string() } else { " ".repeat(lead.width()) };
            out.push(Line::from(Span::styled(format!("   {lead}{row}"), ink)));
        }
    };
    if let Some(said) = &app.warnings.cleared {
        para(&mut detail, "", said, theme.base().add_modifier(Modifier::BOLD));
        detail.push(Line::default());
    }
    // A check whose warning an older read cleared while its own was out:
    // not yet "working again", which only its own answer says.
    for (name, late) in app.warning_checks_out() {
        let words = if late {
            format!("No answer yet about {name}. The check is still running.")
        } else {
            format!("Checking {name}…")
        };
        para(&mut detail, "", &words, theme.dim1());
        detail.push(Line::default());
    }
    if let Some(n) = all.get(idx) {
        let row = warning::row(n);
        let check = match app.warning_check(n) {
            Some(CheckWord::Checking) => Some(("Checking now…".to_string(), theme.dim1())),
            Some(CheckWord::Done(Checked::Failing)) => {
                Some(("Checked just now: it is still not working.".to_string(), theme.base()))
            }
            Some(CheckWord::Done(Checked::NoAnswer)) => Some((
                "No answer yet. The check is still running, and this line changes when it \
                 answers."
                    .to_string(),
                theme.base(),
            )),
            Some(CheckWord::Done(Checked::Unread(why))) => Some((
                match why.trim() {
                    "" => "Not checked: Mesimon could not read it this time.".to_string(),
                    why => format!("Not checked: {why}."),
                },
                theme.base(),
            )),
            Some(CheckWord::Done(Checked::Refused(why))) => Some((why, theme.base())),
            None => None,
        };
        if let Some((words, ink)) = check {
            para(&mut detail, "", &words, ink);
            detail.push(Line::default());
        }
        for text in (row.body)(n) {
            let waited = warning::waited(n, (app.now)());
            let text =
                if waited.is_empty() { text } else { format!("{text} It has waited{waited}.") };
            para(&mut detail, "", &text, theme.base());
        }
        let steps = (row.steps)(n);
        if !steps.is_empty() {
            detail.push(Line::default());
        }
        let numbered = steps.len() > 1;
        for (i, step) in steps.iter().enumerate() {
            let lead = if numbered { format!("{}. ", i + 1) } else { String::new() };
            para(&mut detail, &lead, step, theme.base());
        }
        if let Some(command) = &n.command {
            detail.push(Line::default());
            detail.push(Line::from(Span::styled(
                format!("     {}", truncate(&clean(command), text_w.saturating_sub(2))),
                theme.base().add_modifier(Modifier::BOLD),
            )));
        }
        let said = n.detail.as_deref().filter(|d| !d.trim().is_empty());
        if said.is_some() || n.path.is_some() {
            detail.push(Line::default());
        }
        if let Some(said) = said {
            para(&mut detail, "It said: ", said, theme.dim2());
        }
        if let Some(path) = &n.path {
            para(&mut detail, "File: ", path, theme.dim2());
        }
    } else if app.warnings.cleared.is_some() {
        para(&mut detail, "", "Nothing else needs you here.", theme.dim1());
    }

    // ---- fit: the list whole, the words scrolled inside what is left ------
    let rows_max = (f.area().height as usize).saturating_sub(4).max(4);
    let chrome = 2 + usize::from(!list.is_empty());
    let window = rows_max.saturating_sub(chrome + list.len()).max(1);
    let over = detail.len().saturating_sub(window);
    if app.warning_overflow.get() != over as u16 {
        app.warning_overflow.set(over as u16);
        app.ctx_dirty();
    }
    let top = (scroll as usize).min(over);
    let shown: Vec<Line<'static>> = detail.into_iter().skip(top).take(window).collect();
    let mut lines = vec![Line::default()];
    lines.extend(list);
    if lines.len() > 1 {
        lines.push(Line::default());
    }
    lines.extend(shown);
    lines.push(Line::default());

    let area = dialog::centred(f.area(), lines.len() as u16, dialog::MAX_W);
    let inner_w = area.width.saturating_sub(2) as usize;
    let mark = crate::glyphs::warn_mark(theme.glyph_tier());
    let mut title = vec![Span::styled(format!("{mark} "), theme.warn_text())];
    title.extend(dialog::title(
        &theme.rest,
        if all.len() > 1 { format!("WARNINGS ({})", all.len()) } else { "WARNINGS".to_string() },
    ));
    let inner = dialog::frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        dialog::Edges {
            title,
            tail: dialog::keys(app, Scope::Warnings, &theme.rest, inner_w.saturating_sub(4)),
        },
    );
    f.render_widget(Paragraph::new(lines), inner);
    let mut hits = app.hits.borrow_mut();
    for (line, i) in picks {
        if line < inner.height as usize {
            let y = inner.y + line as u16;
            hits.record(Rect { y, height: 1, ..inner }, crate::mouse::Target::Row(i));
        }
    }
}
