//! The starter `CROWN.md` offer and playbook preview dialog (T-1554).
//!
//! Modeled on [`super::brief`]: shows the exact `CROWN.md` text on screen
//! before `Enter` writes it to `~/.local/state/mesimon/CROWN.md` (or
//! `.mesimon/CROWN.md` with `b`), states the plain-English trade-off of
//! declining (`no CROWN.md = vanilla crown with less coordination`), and
//! stays inside the frame and colour laws (`theme.rest` border, `crown_text`
//! tint on `♛` alone, never `theme.attn`).

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use mesimon_core::command::CrownScope;
use mesimon_core::keymap::Scope;

use crate::app::{App, Mode};
use crate::glyphs::Tier;
use crate::text::truncate;

use super::dialog::{self, Edges};

pub(super) fn draw(f: &mut Frame, app: &App) {
    let Mode::CrownOffer { scope, scroll, .. } = app.mode else {
        return;
    };
    let theme = &app.theme;
    let exists = app.crown_doc_exists(scope);
    let body = app.crown_offer_text(scope);
    let doc_lines: Vec<&str> = body.lines().collect();
    let total = doc_lines.len().max(1);

    // Reserve header/breathing rows above and advisory/footer rows below,
    // matching `dialog::list`'s `whole_y` floor.
    let screen = f.area();
    let max_outer_h = screen.height.saturating_sub(4).max(3);
    let max_inner_h = usize::from(max_outer_h.saturating_sub(2));
    let header_rows = 3usize;
    let code_room = max_inner_h.saturating_sub(header_rows).max(1);
    let take = total.min(code_room);
    let inner_rows = (header_rows + take) as u16;

    // Publish scrollability before building `dialog::keys` so even the first
    // rendered frame offers `jk scroll` iff the template overflows.
    app.crown_offer_room.set(code_room);
    app.ctx_dirty();

    let mut area = dialog::centred(screen, inner_rows, dialog::MAX_W);
    let whole_y = screen.bottom().saturating_sub(2);
    area.height = area.height.min(whole_y.saturating_sub(area.y)).max(3);
    let inner_w = usize::from(area.width.saturating_sub(2));

    let max_scroll = total.saturating_sub(take);
    let offset = scroll.min(max_scroll);
    let label = if total > take {
        format!("CROWN.MD ∙ {}-{}/{total}", offset + 1, offset + take)
    } else {
        "CROWN.MD".to_string()
    };
    let mut title_spans = Vec::new();
    if theme.glyph_tier() != Tier::Ascii {
        title_spans.push(Span::styled("♛ ".to_string(), theme.crown_text()));
    }
    title_spans.extend(dialog::title(&theme.rest, label));

    let inner = dialog::frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        Edges {
            title: title_spans,
            tail: dialog::keys(app, Scope::CrownOffer, &theme.rest, inner_w.saturating_sub(4)),
        },
    );

    let text_budget = inner_w.saturating_sub(1);
    let line1 = if exists {
        Line::from(Span::styled(
            format!(" {}", truncate("active crown instructions ∙ enter opens editor", text_budget)),
            theme.dim2(),
        ))
    } else if app.crown_docs.is_empty() {
        let lead = " no CROWN.md = ";
        let rest = truncate(
            "vanilla crown with less coordination",
            inner_w.saturating_sub(lead.width()),
        );
        Line::from(vec![Span::styled(lead, theme.dim2()), Span::styled(rest, theme.dim1())])
    } else {
        let other = match scope {
            CrownScope::Global => "board CROWN.md is active ∙ optional global layer",
            CrownScope::Board => "global CROWN.md is active ∙ optional board layer",
        };
        Line::from(Span::styled(format!(" {}", truncate(other, text_budget)), theme.dim2()))
    };

    let (verb_lead, path_word, scope_word) = match (exists, scope) {
        (false, CrownScope::Global) => (" writes ", "~/.local/state/mesimon/CROWN.md", " ∙ every board"),
        (false, CrownScope::Board) => (" writes ", ".mesimon/CROWN.md", " ∙ this board only"),
        (true, CrownScope::Global) => (" ", "~/.local/state/mesimon/CROWN.md", " ∙ every board"),
        (true, CrownScope::Board) => (" ", ".mesimon/CROWN.md", " ∙ this board only"),
    };
    let line2_full = format!("{verb_lead}{path_word}{scope_word}");
    let line2 = if line2_full.width() <= inner_w {
        Line::from(vec![
            Span::styled(verb_lead, theme.dim2()),
            Span::styled(path_word, theme.dim1()),
            Span::styled(scope_word, theme.dim2()),
        ])
    } else {
        Line::from(Span::styled(truncate(&line2_full, inner_w), theme.dim2()))
    };

    let mut lines: Vec<Line<'static>> = vec![line1, line2, Line::raw("")];

    let widest = doc_lines.iter().map(|l| l.width()).max().unwrap_or(0);
    let max_block = inner_w.saturating_sub(2);
    let block = (widest + 2).min(max_block);
    let code = match theme.code_bg() {
        Some(bg) => theme.dim1().bg(bg),
        None => theme.dim1(),
    };
    for raw in doc_lines.into_iter().skip(offset).take(take) {
        let clipped = truncate(raw, block.saturating_sub(1));
        let body_line = format!(" {clipped}");
        let pad = block.saturating_sub(body_line.width());
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(format!("{body_line}{}", " ".repeat(pad)), code),
        ]));
    }
    if lines.len() < usize::from(inner.height) {
        lines.push(Line::from(Span::styled(String::new(), Style::default())));
    }

    f.render_widget(Paragraph::new(lines), inner);
}
