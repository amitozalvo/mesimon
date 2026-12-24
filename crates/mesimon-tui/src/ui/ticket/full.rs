//! The page's preview full screen (T-2029): the rail sliding off and back,
//! the `raised hand` pills over and under the conversation's window, and
//! the rows a drag copies, words alone.
use super::*;
use crate::app::full_page::Shot;
use crate::app::hand_open::{CopyRow, ScreenRow};
use ratatui::buffer::Buffer;
use unicode_width::UnicodeWidthChar;

/// Text begins this far to its full ink on the slide's first frame.
const INK_FROM: f32 = 0.35;

/// The page, and while its rail slides (`App::full_slide`) the two layouts
/// as one: the words are laid once, at the width they are going to, and the
/// rail is drawn over them on its way off the page or back.
pub(super) fn draw(f: &mut Frame, app: &App, ticket: ulid::Ulid, rail_idx: usize) {
    let full = &app.full_page;
    full.pills.take();
    app.drop_stale_slide(ticket);
    let Some((off, leaving)) = app.full_slide() else {
        full.shot.take();
        draw_laid(f, app, ticket, rail_idx);
        return lay_ahead(app);
    };
    // The layout being left is drawn once, under the first frame, where the
    // conversation is still laid at its width. Nothing of it takes the
    // pointer, a drag or a tip. A wide page coming back has its own
    // conversation under the rail, and needs none.
    let area = f.area();
    let shot = full.shot.take().filter(|s| s.page.area == area && !app.slide_starts());
    let shot = shot.or_else(|| {
        (leaving || area.width < TWO_ZONE_MIN_W).then(|| {
            full.under.set(Some(!leaving));
            app.ctx_dirty();
            let mark = app.hits.borrow().mark();
            draw_laid(f, app, ticket, rail_idx);
            app.hits.borrow_mut().rewind(mark);
            full.under.set(None);
            app.ctx_dirty();
            app.answers.open.rows.borrow_mut().clear();
            app.tip_area.replace(None);
            let page = f.buffer_mut().clone();
            f.buffer_mut().reset();
            let mascot = app.mascot.borrow_mut().take();
            Shot { page, mascot, pane_key: app.pane_of(ticket) }
        })
    });
    draw_laid(f, app, ticket, rail_idx);
    let by = slide(f.buffer_mut(), app, shot.as_ref().map(|s| &s.page), off, leaving);
    // The shin goes with the rail it stands on.
    let shin = if leaving {
        shot.as_ref().and_then(|s| s.mascot.clone())
    } else {
        app.mascot.borrow_mut().take()
    };
    *app.mascot.borrow_mut() = shin.map(|s| s.moved(by));
    full.shot.replace(shot);
    app.slide_drawn();
}

/// `draw_page`, once more where its window came on messages still standing
/// in at another width (T-2073): each pass lays those out, so the page seen
/// has none. A window that moves on every pass is the next frame's.
fn draw_laid(f: &mut Frame, app: &App, ticket: ulid::Ulid, rail_idx: usize) {
    let mark = app.hits.borrow().mark();
    draw_page(f, app, ticket, rail_idx);
    for _ in 0..4 {
        if app.page_wants.borrow().is_empty() {
            return;
        }
        app.hits.borrow_mut().rewind(mark);
        app.full_page.pills.take();
        app.answers.open.rows.borrow_mut().clear();
        app.tip_area.replace(None);
        app.mascot.borrow_mut().take();
        f.buffer_mut().reset();
        draw_page(f, app, ticket, rail_idx);
    }
    // Asked again by the next frame, if it still shows them.
    app.page_wants.take();
}

/// One frame of the slide over the layout it is going to, in `buf`; how
/// many columns to its right the rail stands.
fn slide(buf: &mut Buffer, app: &App, shot: Option<&Buffer>, off: f32, leaving: bool) -> u16 {
    let theme = &app.theme;
    let (body, cut) = (app.full_page.body.get(), app.full_page.rail_x.get());
    let body = body.intersection(buf.area);
    if body.is_empty() || cut >= body.right() {
        return 0;
    }
    let ground = Style::default().bg(theme.bg.unwrap_or(Color::Reset));
    // The rail as the page has it, over the conversation: the frame's own
    // where it is leaving; coming back, the page's to its left, or the
    // full-screen one it is about to cover on a page with no room beside.
    let own = (!leaving).then(|| buf.clone());
    let Some(rail) = own.as_ref().or(shot).filter(|r| r.area == buf.area) else { return 0 };
    if !leaving {
        for y in body.y..body.bottom() {
            for x in cut..body.right() {
                match shot {
                    Some(under) => buf[(x, y)] = under[(x, y)].clone(),
                    None => {
                        buf[(x, y)].reset();
                        buf[(x, y)].set_style(ground);
                    }
                }
            }
        }
    }
    let k = INK_FROM + (1.0 - INK_FROM) * if leaving { off } else { 1.0 - off };
    for y in body.y..body.bottom() {
        for x in body.x..body.right() {
            let cell = &mut buf[(x, y)];
            cell.fg = match (cell.fg, cell.bg) {
                (fg @ Color::Rgb(..), bg @ Color::Rgb(..)) => crate::theme::mix(fg, bg, k),
                (fg, _) => theme.toward_ground(fg, k),
            };
        }
    }
    let by = (f32::from(body.right() - cut) * off).round() as u16;
    for y in body.y..body.bottom() {
        for x in cut..body.right().saturating_sub(by) {
            buf[(x + by, y)] = rail[(x, y)].clone();
        }
    }
    by
}

/// The zone's heading in place of `PREVIEW`: the session the rail no
/// longer names, its state's glyph and its agent's mark.
pub(super) fn heading(app: &App, rec: &mesimon_core::board::SessionRecord) -> Vec<Span<'static>> {
    let (theme, tier) = (&app.theme, app.theme.glyph_tier());
    let (g, reg) = glyphs::session_glyph(rec, tier, app.spin_frame());
    let mark = glyphs::kind_mark(rec.kind, tier);
    // A helper by its name and tier, as its rail row says them (T-2034).
    let name = match app.helper_name(rec) {
        Some(name) => format!("{name} ∙ {}", app.helper_tier(rec)),
        None => rec.kind.word().to_string(),
    };
    vec![
        Span::raw(" "),
        Span::styled(g.to_string(), crate::ui::card::register_style(theme, reg)),
        Span::styled(format!(" {mark} {name}"), theme.dim1().add_modifier(Modifier::BOLD)),
    ]
}

/// The pills over the conversation drawn in `area`: the hands above its
/// window on the blank row under the heading, those below on `foot`, the
/// row kept for it, beside `jump`. No pill covers a word.
pub(super) fn draw_pills(
    f: &mut Frame,
    app: &App,
    area: Rect,
    foot: u16,
    jump: Option<Line<'static>>,
) {
    let tier = app.theme.glyph_tier();
    // The arrows are the field's or the open hand's while one has the keys.
    let (above, below) = match app.scope() {
        keymap::Scope::Ticket => app.hidden_hands(),
        _ => Default::default(),
    };
    let words = |n: usize, arrow: char| {
        let what = if n == 1 { "raised hand".to_string() } else { format!("{n} raised hands") };
        Line::from(Span::styled(format!(" {what} {arrow} "), app.theme.attn_text()))
    };
    let above = (!above.is_empty()).then(|| words(above.len(), glyphs::ahead_mark(tier)));
    let below = (!below.is_empty()).then(|| words(below.len(), glyphs::behind_mark(tier)));
    let up = above.map(|p| (p, crate::mouse::Target::HandPill(true)));
    let down = below.map(|p| (p, crate::mouse::Target::HandPill(false)));
    let jump = jump.map(|p| (p, crate::mouse::Target::PreviewEnd));
    pill_row(f, app, area, area.y + 1, up.into_iter().collect());
    pill_row(f, app, area, foot, down.into_iter().chain(jump).collect());
}

/// `pills` side by side on row `y`, two cells apart, centred on `area`:
/// from the last, what does not fit is not drawn.
fn pill_row(
    f: &mut Frame,
    app: &App,
    area: Rect,
    y: u16,
    mut pills: Vec<(Line<'static>, crate::mouse::Target)>,
) {
    const GAP: u16 = 2;
    let total = |pills: &[(Line<'static>, crate::mouse::Target)]| -> u16 {
        let words: usize = pills.iter().map(|(p, _)| p.width()).sum();
        words as u16 + GAP * (pills.len() as u16).saturating_sub(1)
    };
    while pills.len() > 1 && total(&pills) > area.width {
        pills.pop();
    }
    let mut x = area.x + area.width.saturating_sub(total(&pills)) / 2;
    for (pill, target) in pills {
        let width = (pill.width() as u16).min(area.right().saturating_sub(x));
        let rect = Rect { x, y, width, height: 1 };
        if let crate::mouse::Target::HandPill(up) = target {
            let mut drawn = app.full_page.pills.get();
            drawn[usize::from(up)] = Some(rect);
            app.full_page.pills.set(drawn);
        }
        draw_pill(f, app, rect, pill, target);
        x += width + GAP;
    }
}

/// The zone's `lines`, and the blank rows on to its `end`th, as a drag
/// copies them: their words from past `gutter`, a wrapped row joined to the
/// one above, the page's own (`RowMeets::Chrome`) not there at all.
/// The heading's row, the pills' and the margins are blank to it, so a drag
/// may begin on any. Under an open hand its own rows are the drag's
/// (T-1884), and here none are.
pub(super) fn copy_rows(app: &App, area: Rect, lines: &[Line<'static>], end: usize, gutter: usize) {
    if !app.page_full() || app.sheet_hand().is_some() {
        return;
    }
    let mut rows = app.answers.open.rows.borrow_mut();
    for i in 0..end {
        let line = lines.get(i).filter(|_| i > 0);
        let meets = line.and_then(RowMeets::of);
        let chrome = meets == Some(RowMeets::Chrome);
        let mut words = String::new();
        for span in line.iter().filter(|_| !chrome).flat_map(|l| &l.spans) {
            // What a head says at its right is the page's, not the talk's:
            // it stands two cells off or more, words never do.
            let gap = span.content.trim().is_empty() && span.content.width() >= 2;
            if meets == Some(RowMeets::Head) && gap && !words.trim().is_empty() {
                break;
            }
            words.push_str(&span.content);
        }
        let mut x = 0;
        let mut words: &str = words.trim_end();
        while let Some(c) = words.chars().next().filter(|_| x < gutter) {
            x += c.width().unwrap_or(0);
            words = &words[c.len_utf8()..];
        }
        let joins = matches!(meets, Some(RowMeets::Wrapped | RowMeets::Broken));
        if joins || meets == Some(RowMeets::Inset) {
            x += words.len() - words.trim_start().len();
            words = words.trim_start();
        }
        let row = CopyRow {
            x: area.x + x as u16,
            drawn: words.to_string(),
            whole: None,
            // Joined with nothing, a chrome row adds not even its line.
            joins: joins || chrome,
            in_word: chrome || meets == Some(RowMeets::Broken),
        };
        rows.push(ScreenRow { y: area.y + i as u16, x: 0, right: u16::MAX, row });
    }
}
