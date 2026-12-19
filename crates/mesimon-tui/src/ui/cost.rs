//! A frozen reading above the ticket, with the same frame and keys as Usage.
use super::{chrome, dialog};
use crate::{
    app::App,
    cost::{Clock, Dialog},
    text::truncate,
};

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
    let title = format!("COST ∙ {}", ticket.short_key);
    let edges = dialog::Edges {
        title: dialog::title(ink, title),
        tail: chrome::cost_hints(&app.frame_ctx(), ink, area.width.saturating_sub(6) as usize),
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
    let c = d.chart.as_ref().expect("no chart drew the message above and returned");
    let s = &c.window;
    let picked = s.picked();
    let a = inner.x + 2;
    let end = inner.right() - 2;
    let width = (end - a) as usize;
    let summary = c.summary();
    let y = inner.y;
    // The ticket's whole account (T-1894): "all time", the words the page
    // and the cards use beside a chosen period.
    let prefix = "all time  ";
    let mut x = a;
    if summary.width() + prefix.len() <= width {
        buf.set_string(a, y, prefix, ink.dim2);
        x += prefix.len() as u16;
    }
    buf.set_string(x, y, truncate(&summary, (end - x) as usize), ink.dim1);
    buf.set_string(
        x,
        y,
        summary.split_whitespace().next().expect("a summary opens with its total"),
        bold(ink.base),
    );
    if c.total.unpriced < c.total.tokens {
        for estimate in ["estimate ∙ at API prices", "estimate"] {
            if summary.width() + estimate.width() < (end - x) as usize {
                buf.set_string(end - estimate.width() as u16, y, estimate, ink.dim2);
                break;
            }
        }
    }

    let (name, title) = s.title();
    let subtitle = format!("{name} ∙ {title}");
    let subtitle = if subtitle.width() <= width {
        subtitle
    } else if s.rows.iter().any(|b| b.current) {
        format!("{name} ∙ * so far")
    } else {
        name.into()
    };
    buf.set_string(a, y + 1, &subtitle, ink.dim2);
    buf.set_string(a, y + 1, name, bold(ink.base));
    let active = s.rows.iter().filter(|b| b.value > 0.).count();
    let total = s.rows.iter().map(|b| b.value).sum::<f64>();
    let (extra, color) = if c.total.unpriced == 0
        && active > 0
        && (active == 1 || (total - c.total.usd).abs() < 1e-6)
    {
        (
            format!("{active} active {}{}", s.view.bar(), if active == 1 { "" } else { "s" }),
            ink.dim2,
        )
    } else {
        (format!("{} {}", s.view.window(), c.amount(total)), ink.dim1)
    };
    if subtitle.width() + extra.width() < width {
        buf.set_string(end - extra.width() as u16, y + 1, extra, color);
    }
    let y = inner.bottom() - 1;
    let (amt, style) = if picked.value > 0. {
        (c.amount(picked.value), bold(ink.base))
    } else {
        let text = if picked.clock == Clock::Skipped {
            "skipped by clock"
        } else if picked.future {
            "not yet"
        } else {
            "no recorded usage"
        };
        (text.into(), Style::default().fg(ink.dim1))
    };
    buf.set_string(
        a,
        y,
        truncate(&s.label(), width.saturating_sub(amt.width() + 1)),
        bold(ink.dim1),
    );
    buf.set_string(end - amt.width() as u16, y, amt, style);

    // The board itself has a 60×20 floor. Smaller embedded surfaces retain
    // the readout and navigation even when there is no room for bars.
    let plot = Rect::new(
        area.x + 9,
        area.y + 3,
        area.width.saturating_sub(13),
        area.height.saturating_sub(6),
    );
    // Four bar rows plus the label above and two calendar label rows below.
    if plot.width >= 32 && plot.height >= 7 {
        plot::draw(buf, app, c, plot);
    }
}

pub(crate) type Marks = std::collections::HashMap<(u16, u16), char>;
pub(crate) mod plot;
