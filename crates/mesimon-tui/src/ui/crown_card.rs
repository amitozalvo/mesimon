//! The *Add a crown* card as the board draws it (T-2079): a dashed edge for
//! what is not a ticket yet, in the crown's own quiet tint, and the needs-you
//! colour nowhere.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use mesimon_core::keymap::{self, Key};

use crate::app::{App, InputPurpose, Mode};

/// What the card says as it goes.
pub(crate) const BYE: &str = "You can crown any ticket later with ^o.";
const NAME: &str = "Add a crown";
const UNDER: &str = "one agent runs the rest";
/// The board's detail row under it, where a ticket's name stands.
pub(super) const DETAIL: &str =
    "a crown is one agent that starts the others and asks you to decide";

/// The card's own rows: its title and the row under it, kept whether or not
/// the cursor has opened it, so nothing around it moves.
const CARD_ROWS: u16 = 2;
/// The blank between it and what is over it, and its place's heading.
const GAP: u16 = 1;
const HEAD: u16 = 2;
/// What its column keeps over it, or all the column draws where that is less.
const MIN_HOST: u16 = 6;

/// The rows the card takes at the foot of its column.
pub(super) fn rows(own: bool) -> u16 {
    GAP + if own { HEAD } else { 0 } + CARD_ROWS
}

/// Whether the card is drawn: `room` is the rows its column has, a stacked
/// member's own share of its place, and `need` what the column would draw
/// over it. The cursor and the keys read the same answer, so nothing acts
/// on a card that is not on the screen.
pub(super) fn fits(app: &App, own: bool, room: u16, need: u16) -> bool {
    let fits = room >= rows(own) + need.min(MIN_HOST);
    if app.crown_card.cramped.replace(!fits) == fits {
        app.ctx_dirty();
    }
    fits
}

/// Draw it in `area`, the rows `rows` asked for.
pub(super) fn draw(f: &mut Frame, area: Rect, app: &App, own: bool) {
    let theme = &app.theme;
    let mut out = vec![Line::default()];
    let pad = " ".repeat(crate::tags::BAR + 1);
    let bye = app.crown_card_bye_ms();
    let gone = bye.map(|ms| ms.saturating_sub(crate::app::crown_card::BYE_MS));
    if own {
        out.push(Line::from(vec![
            Span::raw(pad.clone()),
            Span::styled(mesimon_core::board::CROWN_COLUMN, fading(app, theme.rest.dim3, gone)),
        ]));
        out.push(Line::default());
    }
    let top = out.len() as u16;
    let width = area.width as usize;
    let edge = if theme.glyph_tier() == crate::glyphs::Tier::Ascii { ":" } else { "┆" };
    let crown = crate::glyphs::crown(theme.glyph_tier());
    if let Some(ms) = bye {
        let edge = || Span::styled(edge, fading(app, theme.rest.dim3, gone));
        let room = width.saturating_sub(crate::tags::BAR + 1 + crown.width() + 1 + 1);
        for (i, words) in crate::peek::wrap(BYE, room, CARD_ROWS as usize).into_iter().enumerate() {
            let mark = if i == 0 { crown.to_string() } else { " ".repeat(crown.width()) };
            out.push(Line::from(vec![
                edge(),
                Span::raw(" "),
                Span::styled(mark, fading(app, theme.rest.dim3, gone)),
                Span::raw(" "),
                Span::styled(words, fading(app, theme.rest.dim1, gone)),
            ]));
        }
        crate::frame_clock::after_ms(match gone {
            Some(0) | None => crate::app::crown_card::BYE_MS.saturating_sub(ms).max(1),
            Some(_) => crate::glyphs::SPIN_STEP_MS,
        });
        f.render_widget(Paragraph::new(out), area);
        return;
    }
    let composing = matches!(app.mode, Mode::Input { purpose: InputPurpose::Create { .. }, .. });
    let on = app.on_crown_card() && !composing;
    let doomed = app.crown_card_doomed() && theme.delete_lit(app.spin_frame());
    let shimmer = app.crown_card_shimmers().then(|| (app.now)());
    let bold = if on { Modifier::BOLD } else { Modifier::empty() };
    let ramp = if on { &theme.sel } else { &theme.rest };
    let row_style = match (doomed, on) {
        (true, _) => theme.delete_row(),
        (_, true) => theme.selected_row(),
        _ => Style::default(),
    };
    // At rest the tint is quiet under a moving crest and whole where nothing
    // moves; once met it is quiet and still.
    let still = if app.motion() { theme.crown_quiet() } else { theme.pip(5) };
    let ink = |cell: usize| {
        let style = match shimmer {
            _ if doomed => return Style::default().fg(theme.err).add_modifier(Modifier::BOLD),
            Some(now) => theme.crown_shimmer(now, width, cell, on),
            None if on => Style::default().fg(theme.pip(5)),
            None => Style::default().fg(still),
        };
        style.add_modifier(bold)
    };
    let mut row = vec![Span::styled(edge, Style::default().fg(ramp.dim3))];
    let put = |row: &mut Vec<Span<'static>>, words: &str, inked: bool| {
        let mut at = super::spans_width(row);
        for g in words.graphemes(true) {
            let mut style = ink(at);
            if !inked {
                // The ground alone: the crest's wash crosses the whole card.
                style = style.bg.map_or(Style::default(), |bg| Style::default().bg(bg));
            }
            row.push(Span::styled(g.to_string(), style));
            at += g.width();
        }
    };
    put(&mut row, " ", false);
    put(&mut row, &format!("{crown} {NAME}"), true);
    let key = keymap::hint_for(keymap::Scope::Board, keymap::Verb::Crown, &app.frame_ctx())
        .map(|(show, _)| show)
        .filter(|_| on);
    let used = super::spans_width(&row);
    let key_w = key.map_or(0, UnicodeWidthStr::width);
    let fits = key.filter(|_| used + key_w + 2 <= width);
    let fill = width.saturating_sub(used + fits.map_or(0, |_| key_w + 1));
    put(&mut row, &" ".repeat(fill), false);
    if let Some(key) = fits {
        row.push(Span::styled(key, Style::default().fg(ramp.dim2)));
        row.push(Span::raw(" "));
    }
    out.push(Line::from(row).style(row_style));
    if on {
        let words = crate::text::truncate(UNDER, width.saturating_sub(5));
        out.push(
            Line::from(vec![
                Span::styled(edge, Style::default().fg(ramp.dim3)),
                Span::raw(" ".repeat(1 + crown.width() + 1)),
                Span::styled(words, Style::default().fg(ramp.dim2)),
            ])
            .style(row_style),
        );
    }
    let height = out.len() as u16 - top;
    f.render_widget(Paragraph::new(out), area);
    let card = Rect { y: area.y + top, height, ..area }.intersection(area);
    app.hits.borrow_mut().record(card, crate::mouse::Target::CrownCard);
    if on {
        app.cursor_card.set(None);
        if fits.is_some() {
            let x = card.right().saturating_sub(key_w as u16 + 1);
            app.hits.borrow_mut().record(
                Rect { x, y: card.y, width: key_w as u16, height: 1 },
                crate::mouse::Target::Key(Key::Ctrl('o')),
            );
        }
    }
    if shimmer.is_some() && theme.crown_shimmers() {
        crate::frame_clock::after_ms(app.tick_ms());
    }
}

/// An ink on its way to the ground through the goodbye's last moments.
fn fading(app: &App, ink: ratatui::style::Color, gone: Option<u64>) -> Style {
    let ms = gone.unwrap_or(0);
    let keep = 1.0 - ms as f32 / crate::app::crown_card::BYE_FADE_MS as f32;
    Style::default().fg(if ms == 0 { ink } else { app.theme.toward_ground(ink, keep) })
}
