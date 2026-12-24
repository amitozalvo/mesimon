//! Remote Control's pages (T-2071): one frame, 76 cells by 22, at every
//! terminal size that holds it, so nothing exists only in a wide window. The
//! pages are `App::remote_view`'s lines; here they get their inks, the band
//! under the cursor's row, the field's cursor and the two pictures. The one
//! saturated colour is the `!` of an assistant that waits for the person.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use mesimon_core::assistant::WORD_LEN;

use crate::app::remote::{Body, Ink, Picture, RemoteLine, RemoteRow, PAGE_ROWS, PAGE_W};
use crate::app::App;
use crate::creature;
use crate::glyphs::Tier;
use crate::qr::Qr;
use crate::text::truncate;
use crate::theme::Theme;

use super::dialog;

/// The words beside the QR, and the cell between them.
const BESIDE_W: u16 = 35;

/// The three words' places: fifteen, a cell between two, a dash and its
/// blanks between words.
const PIN_W: usize = 15 + 12 + 2 * 5;

pub(super) fn draw(f: &mut Frame, app: &App) {
    let Some(r) = app.remote() else { return };
    let theme = &app.theme;
    let mut view = app.remote_view();
    let screen = f.area();
    let qr = match &view.picture {
        Some(Picture::Qr(link)) => Qr::encode(link).zip(theme.qr_inks()),
        _ => None,
    };
    // A relay with a longer address makes a larger code: the page grows to
    // it where the screen has the rows.
    let rows = qr.as_ref().map_or(PAGE_ROWS, |(qr, _)| PAGE_ROWS.max(qr.cells().1 + 1));
    let area = dialog::centred(screen, rows, PAGE_W);
    let budget = (area.width as usize).saturating_sub(6);
    let inner = dialog::frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        dialog::Edges {
            title: dialog::title(&theme.rest, view.title.clone()),
            tail: dialog::keys(app, app.scope(), &theme.rest, budget),
        },
    );
    let qr = qr.filter(|(qr, _)| {
        let (w, h) = qr.cells();
        inner.width >= BESIDE_W + 2 + w && inner.height >= h
    });
    let body_w = if qr.is_some() { BESIDE_W } else { inner.width };
    let lines = Rect { width: body_w, ..inner };

    // Narrower than its full width, a page's sentences take more lines.
    if inner.width < PAGE_W {
        view.lines = refit(view.lines, body_w as usize);
        view.foot = refit(view.foot, inner.width as usize);
    }

    // The page's first row is its margin. On a screen too short for it the
    // margin goes first, then the foot, and what is left scrolls to the
    // cursor's row.
    let height = inner.height as usize;
    let need = view.lines.len() + view.foot.len();
    let top = usize::from(height > need);
    let foot = if height >= need { view.foot.len() } else { 0 };
    let room = height.saturating_sub(top + foot).max(1);
    let last = view.lines.iter().rposition(|l| l.row.is_some() && l.row == r.cursor).unwrap_or(0);
    let first = (last + 1).saturating_sub(room);

    let order = view.rows();
    let mut painter = Painter { app, theme, cursor: None };
    for (i, line) in view.lines.iter().enumerate().skip(first).take(room) {
        let at = Rect { y: inner.y + (top + i - first) as u16, height: 1, ..lines };
        let selected = line.row.is_some() && line.row == r.cursor;
        painter.line(f, at, line, selected, &order);
    }
    for (i, line) in view.foot.iter().take(foot).enumerate() {
        let at = Rect { y: inner.bottom() - (foot - i) as u16, height: 1, ..inner };
        painter.line(f, at, line, false, &order);
    }
    if let Some((x, y)) = painter.cursor {
        f.set_cursor_position((x.min(inner.right().saturating_sub(1)), y));
    }

    if let Some((qr, (dark, light))) = &qr {
        let (w, h) = qr.cells();
        let at = Rect { x: inner.right() - w, y: inner.y, width: w, height: h };
        qr.paint(f.buffer_mut(), (at.x, at.y), *dark, *light);
        *app.qr.borrow_mut() = Some(at);
    }
    if view.picture == Some(Picture::Shin) && height > need {
        shin(f, app, inner);
    }
}

/// A page's sentences over as many lines as `width` asks for, a step's
/// under its number. A row with a value keeps its one line.
fn refit(lines: Vec<RemoteLine>, width: usize) -> Vec<RemoteLine> {
    let mut whole: Vec<RemoteLine> = Vec::new();
    for line in lines {
        match (whole.last_mut().map(|l| &mut l.body), &line.body) {
            (Some(Body::Words(above)), Body::Words(more)) if line.flows => {
                above[0].0 = format!("{} {}", above[0].0, more[0].0);
            }
            _ => whole.push(line),
        }
    }
    let mut fitted = Vec::new();
    for line in whole {
        let value = if line.value.is_empty() { 0 } else { line.value.width() + 4 };
        let room = width.saturating_sub(line.indent + 1 + value);
        let sentence = match &line.body {
            Body::Words(words) if words.len() == 1 && (line.row.is_none() || value == 0) => {
                Some(words[0].clone()).filter(|(text, _)| text.width() > room)
            }
            _ => None,
        };
        let Some((text, ink)) = sentence else {
            fitted.push(line);
            continue;
        };
        let (step, text) = match text.split_once("  ") {
            Some((n, rest)) if n.len() == 1 => (format!("{n}  "), rest.to_string()),
            _ => (String::new(), text),
        };
        let parts = crate::peek::wrap(&text, room.saturating_sub(step.len()), 6);
        let last = parts.len().saturating_sub(1);
        for (i, part) in parts.into_iter().enumerate() {
            let lead = if i == 0 { step.clone() } else { " ".repeat(step.len()) };
            fitted.push(RemoteLine {
                body: Body::Words(vec![(format!("{lead}{part}"), ink)]),
                value: if i == last { line.value.clone() } else { String::new() },
                ..line.clone()
            });
        }
    }
    fitted
}

/// A shin at rest beside the good news: one still frame of its idle pose.
fn shin(f: &mut Frame, app: &App, inner: Rect) {
    let stage = creature::stage_for(
        creature::Size::Medium,
        creature::Anim::Idle,
        0,
        false,
        creature::Crown::default(),
        &app.theme,
    );
    let Some(stage) = stage else { return };
    let (x, y) = (inner.x + 1, inner.y);
    if inner.width < stage.cols + 2 || inner.height < stage.rows {
        return;
    }
    stage.paint(f.buffer_mut(), x, y, inner);
    *app.mascot.borrow_mut() = Some(stage.drawn(x, y));
}

struct Painter<'a> {
    app: &'a App,
    theme: &'a Theme,
    cursor: Option<(u16, u16)>,
}

impl Painter<'_> {
    fn ink(&self, ink: Ink, selected: bool) -> Style {
        let ramp = if selected { &self.theme.sel } else { &self.theme.rest };
        match ink {
            Ink::Strong => Style::default().fg(ramp.base).add_modifier(Modifier::BOLD),
            Ink::Base => Style::default().fg(ramp.base),
            Ink::Dim1 => Style::default().fg(ramp.dim1),
            Ink::Dim2 => Style::default().fg(ramp.dim2),
            Ink::Attn => self.theme.attn_text(),
        }
    }

    fn line(
        &mut self,
        f: &mut Frame,
        at: Rect,
        line: &RemoteLine,
        selected: bool,
        order: &[RemoteRow],
    ) {
        let ascii = self.theme.glyph_tier() == Tier::Ascii;
        let plain = |s: &str| {
            if ascii {
                s.replace('●', "*").replace('○', "-").replace('›', ">").replace('…', "...")
            } else {
                s.to_string()
            }
        };
        let width = at.width as usize;
        let value = plain(&line.value);
        let value_w = if value.is_empty() { 0 } else { value.width() + 3 };
        let mut spans = vec![Span::raw(" ".repeat(line.indent))];
        // The first line of a row is its label; the one under it is quieter.
        let under = matches!(&line.body, Body::Words(w) if line.value.is_empty()
            && w.len() == 1 && w[0].1 == Ink::Dim2);
        match &line.body {
            Body::Words(words) => {
                let gap = if value_w == 0 { 1 } else { 2 };
                let mut room = width.saturating_sub(line.indent + value_w + gap);
                for (text, ink) in words {
                    let text = truncate(&plain(text), room);
                    room = room.saturating_sub(text.width());
                    let ink = match ink {
                        Ink::Attn => Ink::Attn,
                        Ink::Dim2 if selected && under => Ink::Dim1,
                        _ if selected => Ink::Strong,
                        ink => *ink,
                    };
                    spans.push(Span::styled(text, self.ink(ink, selected)));
                }
            }
            Body::Field(lead) => self.field(at, line.indent, lead, &mut spans),
            Body::Pin => {
                // In the middle at any width: every place is always there.
                let indent = width.saturating_sub(PIN_W) / 2;
                spans[0] = Span::raw(" ".repeat(indent));
                self.pin(at, indent, &mut spans);
            }
        }
        let used = super::spans_width(&spans);
        if !value.is_empty() {
            let pad = width.saturating_sub(used + value.width() + 3);
            spans.push(Span::raw(" ".repeat(pad)));
            let ink = if selected { Ink::Base } else { line.value_ink };
            spans.push(Span::styled(value, self.ink(ink, selected)));
        }
        let used = super::spans_width(&spans);
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used))));
        let style = if selected { self.theme.selected_row() } else { Style::default() };
        f.render_widget(Paragraph::new(Line::from(spans).style(style)), at);

        let mut hits = self.app.hits.borrow_mut();
        if let Some(i) = line.row.as_ref().and_then(|row| order.iter().position(|o| o == row)) {
            hits.record(at, crate::mouse::Target::Row(i));
        } else if let Some(key) = line.press {
            hits.record(at, crate::mouse::Target::Key(key));
        }
        drop(hits);
        if let (Body::Field(_), Some(cell)) = (&line.body, self.cursor) {
            super::field_spot(self.app, at, cell);
        }
    }

    /// The row's field after its lead: the text in a window that holds the
    /// cursor. A license key is never drawn: a screen may be recorded.
    fn field(&mut self, at: Rect, indent: usize, lead: &str, spans: &mut Vec<Span<'static>>) {
        let Some(r) = self.app.remote() else { return };
        let Some(buf) = r.field.as_ref() else { return };
        let strong = self.ink(Ink::Strong, r.cursor.is_some());
        spans.push(Span::styled(lead.to_string(), strong));
        let hidden = matches!(r.cursor, Some(RemoteRow::Key | RemoteRow::NewKey));
        let budget = (at.width as usize).saturating_sub(indent + lead.width() + 2);
        let (shown, cx) = if hidden {
            let stars = "*".repeat(buf.as_str().chars().count());
            let before = buf.as_str()[..buf.cursor()].chars().count();
            crate::text::edit_window(&stars, before, budget)
        } else {
            crate::text::edit_window(buf.as_str(), buf.width_before_cursor(), budget)
        };
        self.cursor = Some((at.x + (indent + lead.width()) as u16 + cx, at.y));
        if shown.is_empty() && hidden {
            let hint = truncate("paste the key from your purchase", budget);
            spans.push(Span::styled(hint, self.ink(Ink::Dim2, true)));
        } else {
            spans.push(Span::styled(shown, strong));
        }
    }

    /// Fifteen places in three words, a letter in each as it is typed.
    fn pin(&mut self, at: Rect, indent: usize, spans: &mut Vec<Span<'static>>) {
        let Some(pin) = self.app.remote().and_then(|r| r.pin.as_deref()) else { return };
        let typed: Vec<char> = pin.chars().collect();
        let mut x = at.x + indent as u16;
        for i in 0..3 * WORD_LEN {
            if i > 0 {
                let gap = if i % WORD_LEN == 0 { "  -  " } else { " " };
                spans.push(Span::styled(gap, self.ink(Ink::Dim2, false)));
                x += gap.len() as u16;
            }
            if i == typed.len() {
                self.cursor = Some((x, at.y));
            }
            spans.push(match typed.get(i) {
                Some(c) => Span::styled(c.to_string(), self.ink(Ink::Strong, false)),
                None => Span::styled("_", self.ink(Ink::Dim2, false)),
            });
            x += 1;
        }
        if typed.len() == 3 * WORD_LEN {
            self.cursor = Some((x, at.y));
        }
    }
}
