//! The ask field's command list (T-1761), hung over the field on the ticket
//! page: a tip's box (its ground, frame and keys in the bottom edge), the
//! picked row marked `›`, the letters the typed name matched raised. The
//! `T-` list of tickets (T-1822) is the same box: key, title, column.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::askmenu::{Menu, Phase, SCREEN_MARK, UNKNOWN_ROW};
use crate::app::App;

/// The most rows the list shows at once; the window follows the pick.
const SHOWN: usize = 8;
const NAME_W: usize = 22;
const HINT_W: usize = 20;
const VALUE_W: usize = 16;
/// A ticket's key (`T-1822`), and the most a column's name takes.
const KEY_W: usize = 7;
const COLUMN_W: usize = 12;

/// One cell run: text and its style.
type Run = (String, Style);

/// The list over the field: `x..right` wide, its bottom edge on the row
/// above `bottom`, no higher than `top`. Nothing when two rows of it do
/// not fit.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    buf: &mut Buffer,
    app: &App,
    menu: &Menu,
    x: u16,
    right: u16,
    bottom: u16,
    top: u16,
    clear: u16,
) {
    let theme = &app.theme;
    let w = right.saturating_sub(x);
    let room = bottom.saturating_sub(top) as usize;
    if w < 24 || room < 3 {
        return;
    }
    let inner = (w - 2) as usize;
    let mut rows: Vec<(Vec<Run>, bool)> = Vec::new();
    // The window: as many rows as fit, the pick inside it.
    let window = |n: usize| {
        let shown = n.min(SHOWN).min(room - 2);
        (shown, menu.sel.saturating_sub(shown - 1).min(n - shown))
    };
    let ink = |c: Color| Style::default().fg(c);
    let raised = ink(theme.rest.base).add_modifier(Modifier::BOLD);
    let marked = |text: &str, at: &[usize], width: usize, rest: Style| -> Vec<Run> {
        let cut = crate::text::truncate(text, width);
        // A cut text ends in the `~` marker, which is never a matched letter.
        let marker = (text.width() > width).then(|| cut.graphemes(true).count().saturating_sub(1));
        let mut runs: Vec<Run> = cut
            .graphemes(true)
            .enumerate()
            .map(|(i, g)| {
                let hit = at.contains(&i) && Some(i) != marker;
                (g.to_string(), if hit { raised } else { rest })
            })
            .collect();
        runs.push((" ".repeat(width.saturating_sub(cut.width())), rest));
        runs
    };
    let col = |text: &str, width: usize, style: Style| -> Run {
        let cut = crate::text::truncate(text, width);
        let pad = width.saturating_sub(cut.width());
        (format!("{cut}{}", " ".repeat(pad)), style)
    };
    match &menu.phase {
        Phase::Commands => {
            let screens = menu.rows.iter().any(|r| r.screen);
            let tag_w = if screens { SCREEN_MARK.width() } else { 0 };
            let fixed = 3 + NAME_W + 1 + usize::from(screens) + tag_w;
            let hint_w = HINT_W.min(inner.saturating_sub(fixed + 1 + 16));
            let about_w = inner.saturating_sub(fixed + hint_w + usize::from(hint_w > 0));
            for (i, r) in menu.rows.iter().enumerate() {
                let picked = i == menu.sel;
                let name = if picked { ink(theme.rest.base) } else { ink(theme.rest.dim1) };
                let mut runs = vec![(mark(picked), name)];
                runs.extend(marked(&r.name, &r.at, NAME_W, name));
                runs.push((" ".into(), name));
                if hint_w > 0 {
                    runs.push(col(r.hint, hint_w, ink(theme.rest.dim3)));
                    runs.push((" ".into(), name));
                }
                runs.push(col(&r.about, about_w, ink(theme.rest.dim2)));
                if screens {
                    runs.push((" ".into(), name));
                    runs.push(col(
                        if r.screen { SCREEN_MARK } else { "" },
                        tag_w,
                        ink(theme.rest.dim2),
                    ));
                }
                rows.push((runs, picked));
            }
        }
        Phase::Options { .. } => {
            let about_w = inner.saturating_sub(3 + VALUE_W + 1);
            for (i, r) in menu.rows.iter().enumerate() {
                let picked = i == menu.sel;
                let name = if picked { ink(theme.rest.base) } else { ink(theme.rest.dim1) };
                let mut runs = vec![(mark(picked), name)];
                runs.extend(marked(&r.name, &r.at, VALUE_W, name));
                runs.push((" ".into(), name));
                runs.push(col(&r.about, about_w, ink(theme.rest.dim2)));
                rows.push((runs, picked));
            }
            if menu.older {
                let words = "an older model: type its name";
                rows.push((vec![col(&format!("   {words}"), inner, ink(theme.rest.dim3))], false));
            }
        }
        Phase::Tickets => {
            // The column as wide as the longest listed, one cell of margin
            // before the edge, and the title the rest. Only the window's
            // rows are styled: the rest stay blank (T-1833).
            let col_w = menu.rows.iter().map(|r| r.column.width()).max().unwrap_or(0).min(COLUMN_W);
            let title_w = inner.saturating_sub(3 + KEY_W + 1 + 1 + col_w + 1);
            let (shown, first) = window(menu.rows.len());
            for (i, r) in menu.rows.iter().enumerate() {
                let picked = i == menu.sel;
                if !(first..first + shown).contains(&i) {
                    rows.push((Vec::new(), picked));
                    continue;
                }
                let name = if picked { ink(theme.rest.base) } else { ink(theme.rest.dim1) };
                let mut runs = vec![(mark(picked), name)];
                runs.extend(marked(&r.name, &r.at, KEY_W, name));
                runs.push((" ".into(), name));
                runs.extend(marked(&r.about, &r.about_at, title_w, ink(theme.rest.dim2)));
                runs.push((" ".into(), name));
                runs.push(col(&r.column, col_w, ink(theme.rest.dim3)));
                rows.push((runs, picked));
            }
        }
        Phase::Unknown { .. } => {
            rows.push((
                vec![col(&format!("   {UNKNOWN_ROW}"), inner, ink(theme.rest.dim2))],
                false,
            ));
        }
    }
    let (shown, first) = window(rows.len());
    let h = shown as u16 + 2;
    let y = bottom - h;
    let ground = theme.tip_ground();
    let frame = theme.tip_frame();
    let g = crate::glyphs::frame_set(theme.glyph_tier());
    let put = |buf: &mut Buffer, cx: u16, cy: u16, ch: &str, style: Style| {
        let cell = &mut buf[(cx, cy)];
        cell.reset();
        cell.set_symbol(ch);
        cell.set_style(Style { bg: ground.or(Some(Color::Reset)), ..style });
    };
    let text = |buf: &mut Buffer, mut cx: u16, cy: u16, end: u16, s: &str, style: Style| -> u16 {
        for grapheme in s.graphemes(true) {
            let gw = grapheme.width() as u16;
            if gw == 0 || cx + gw > end {
                break;
            }
            put(buf, cx, cy, grapheme, style);
            for tail in 1..gw {
                put(buf, cx + tail, cy, " ", style);
            }
            cx += gw;
        }
        cx
    };
    // The frame and the blank inside, on the box's ground.
    for cy in y..y + h {
        for cx in x..right {
            let (top_e, bot_e) = (cy == y, cy == y + h - 1);
            let (l, r) = (cx == x, cx == right - 1);
            let ch = match (top_e, bot_e, l, r) {
                (true, _, true, _) => g.tl,
                (true, _, _, true) => g.tr,
                (_, true, true, _) => g.bl,
                (_, true, _, true) => g.br,
                (true, _, _, _) | (_, true, _, _) => g.h,
                (_, _, true, _) | (_, _, _, true) => g.v,
                _ => ' ',
            };
            put(buf, cx, cy, ch.encode_utf8(&mut [0; 4]), frame);
        }
    }
    // What a wider zone draws beside the box on its rows is cut there, on
    // its own ground: no word's tail against the right edge.
    for cy in y..y + h {
        for cx in right..clear.min(buf.area.right()) {
            buf[(cx, cy)].set_symbol(" ");
        }
    }
    // The title in the top edge, after one cell of rule.
    let title = format!(" {} ", menu.title());
    text(buf, x + 2, y, right - 2, &title, theme.tip_keys());
    for (i, (runs, _)) in rows[first..first + shown].iter().enumerate() {
        let cy = y + 1 + i as u16;
        let mut cx = x + 1;
        for (s, style) in runs {
            cx = text(buf, cx, cy, right - 1, s, *style);
        }
    }
    // The list's keys in the bottom edge, two cells of rule before the
    // corner, as a dialog's are.
    let keys = format!(" {} ", menu.keys());
    let kw = keys.width() as u16;
    if kw + 4 <= w {
        text(buf, right - 2 - kw, y + h - 1, right - 2, &keys, theme.tip_keys());
    }
}

fn mark(picked: bool) -> String {
    if picked { " › " } else { "   " }.to_string()
}

/// The command's own hint, dim after the cursor at `at`, up to `right`.
pub(super) fn draw_hint(buf: &mut Buffer, app: &App, at: (u16, u16), right: u16) {
    let Some(hint) = app.ask_hint() else { return };
    let style = Style::default().fg(app.theme.rest.dim3);
    let mut cx = at.0;
    for grapheme in hint.graphemes(true) {
        let gw = grapheme.width() as u16;
        if gw == 0 || cx + gw > right {
            break;
        }
        let cell = &mut buf[(cx, at.1)];
        cell.set_symbol(grapheme);
        cell.set_fg(style.fg.unwrap_or(Color::Reset));
        cx += gw;
    }
}
