//! A frozen reading above the ticket, with the same frame and keys as Usage.
use super::dialog;
use crate::{app::App, cost::Dialog, text::truncate};
use mesimon_core::{cost::tokens_word, keymap::Scope};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    Frame,
};
use unicode_width::UnicodeWidthStr;

fn bold(ink: Color) -> Style {
    Style::default().fg(ink).add_modifier(Modifier::BOLD)
}

fn area(screen: Rect, empty: bool) -> Rect {
    let max_h = if empty { 7 } else { 28 };
    dialog::centred(
        screen,
        screen.height.saturating_sub(8).min(max_h - 2),
        screen.width.saturating_sub(8).min(94),
    )
}

pub(super) fn draw(f: &mut Frame, app: &App, d: &Dialog) {
    let ink = &app.theme.rest;
    let area = area(f.area(), d.chart.is_none());
    let Some(ticket) = app.board.ticket(d.ticket) else { return };
    let mut title = format!("COST ∙ {}", ticket.short_key);
    if let Some(c) = &d.chart {
        if d.len() > 12 {
            title.push_str(&format!(" ∙ {}/{}", c.current().selected + 1, d.len()));
        }
    }
    let edges = dialog::Edges {
        title: dialog::title(ink, title),
        tail: dialog::keys(app, Scope::Cost, ink, area.width.saturating_sub(6) as usize),
    };
    let inner = dialog::frame(f, app, area, None, ink, edges);
    let buf = f.buffer_mut();
    if d.chart.is_none() || inner.width < 32 || inner.height < 4 {
        let msg = if d.chart.is_none() { d.message.as_str() } else { "resize to see cost" };
        let msg = truncate(msg, inner.width as usize);
        buf.set_string(
            inner.x + inner.width / 2 - msg.width() as u16 / 2,
            inner.y + inner.height / 2,
            msg,
            ink.dim1,
        );
        return;
    }
    let c = d.chart.as_ref().unwrap();
    let s = c.current();
    let picked = &s.rows[s.selected];
    let a = inner.x + 2;
    let end = inner.right() - 2;
    let width = (end - a) as usize;
    let summary = c.summary();
    let y = inner.y;
    buf.set_string(a, y, truncate(&summary, width), ink.dim1);
    buf.set_string(a, y, summary.split_whitespace().next().unwrap(), bold(ink.base));
    if c.total.unpriced < c.total.tokens {
        let estimate = "estimate ∙ at API prices";
        if summary.width() + estimate.width() < width {
            buf.set_string(end - estimate.width() as u16, y, estimate, ink.dim2);
        } else if summary.width() + 9 < width {
            buf.set_string(end - 8, y, "estimate", ink.dim2);
        }
    }
    let period = ["Hour", "Day", "Week"][c.period];
    let mixed = c.total.unpriced > 0 && c.total.unpriced < c.total.tokens;
    let extra = if mixed {
        format!("{} tokens", tokens_word(c.total.tokens))
    } else if s.span >= 10 && s.active < s.span as usize {
        format!("{} active {}s", s.active, period.to_lowercase())
    } else {
        String::new()
    };
    let mut words = period.to_owned();
    if c.total.unpriced > 0 {
        words.push_str(" ∙ tokens");
    }
    let running = if s.running { " ∙ * so far" } else { "" };
    if words.width() + s.subtitle.width() + 3 + running.width() <= width {
        words.push_str(" ∙ ");
        words.push_str(&s.subtitle);
    }
    words.push_str(running);
    buf.set_string(a, y + 1, &words, ink.dim2);
    buf.set_string(a, y + 1, period, bold(ink.base));
    if words.width() + extra.width() < width {
        buf.set_string(end - extra.width() as u16, y + 1, extra, ink.dim2);
    }
    let y = inner.bottom() - 1;
    let mut label = picked.label.clone();
    if s.running && s.selected + 1 == d.len() {
        label.push_str(" *");
    }
    let amt = c.amount(picked);
    let x = end - amt.width() as u16;
    buf.set_string(a, y, truncate(&label, width.saturating_sub(amt.width() + 1)), bold(ink.dim1));
    buf.set_string(
        x,
        y,
        &amt,
        if picked.gap > 1 { Style::default().fg(ink.dim1) } else { bold(ink.base) },
    );
    if mixed && picked.unpriced > 0 && label.width() + amt.width() + 12 < width {
        buf.set_string(x - 11, y, "unpriced", ink.dim2);
    }

    // The board itself has a 60×20 floor. Smaller embedded surfaces retain
    // the readout and navigation even when there is no room for bars.
    let plot = Rect::new(
        area.x + 9,
        area.y + 4,
        area.width.saturating_sub(13),
        area.height.saturating_sub(9),
    );
    if plot.width >= 32 && plot.height >= 4 {
        plot::draw(buf, app, c, plot);
    }
}

pub(crate) type Marks = std::collections::HashMap<(u16, u16), char>;
pub(crate) mod plot;
