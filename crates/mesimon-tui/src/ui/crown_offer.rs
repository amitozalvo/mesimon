//! Two-step starter `CROWN.md` offer (`♛ CROWN`) and playbook disclosure
//! preview (`♛ CROWN PLAYBOOK`, T-1554).
//!
//! Step 1 (`Mode::CrownOffer`) fits `60×20` with zero scroll and four `setup.rs`
//! choice rows. Step 2 (`Mode::CrownPlaybook`) draws the full playbook inside a
//! `code_bg` box with top and bottom breathing rows, lossless word wrapping to
//! the inner width, and an explicit vertical scroll indicator whenever wrapped
//! rows exceed the viewport.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use mesimon_core::command::CrownScope;
use mesimon_core::keymap::Scope;

use crate::app::{App, Mode, PlaybookPreview};
use crate::glyphs::Tier;
use crate::text::truncate;

use super::dialog::{self, Edges};

pub(super) fn draw(f: &mut Frame, app: &App) {
    match app.mode {
        Mode::CrownOffer { idx, scope } => draw_offer(f, app, idx, scope),
        Mode::CrownPlaybook { scope, scroll, .. } => draw_playbook(f, app, scope, scroll),
        _ => {}
    }
}

fn crown_title(app: &App, label: impl Into<String>) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if app.theme.glyph_tier() != Tier::Ascii {
        spans.push(Span::styled("♛ ".to_string(), app.theme.crown_text()));
    }
    spans.extend(dialog::title(&app.theme.rest, label));
    spans
}

fn ascii_safe(tier: Tier, s: &str) -> String {
    if tier != Tier::Ascii {
        return s.to_string();
    }
    s.replace('∙', "·")
        .replace('›', ">")
        .replace('…', "...")
        .replace("↑↓", "jk")
        .replace('↑', "^")
        .replace('↓', "v")
        .replace('·', "*")
}

fn draw_offer(f: &mut Frame, app: &App, idx: usize, scope: CrownScope) {
    let theme = &app.theme;
    let tier = theme.glyph_tier();
    let idx = idx.min(3);

    // 1 top air + 2 intro + 1 air + 2 sub-intro + 1 air + 4 options + 1 air + 1 detail = 13 inner rows.
    let inner_rows = 13u16;
    let screen = f.area();
    let mut area = dialog::centred(screen, inner_rows, dialog::MAX_W);
    let whole_y = screen.bottom().saturating_sub(2);
    area.height = area.height.min(whole_y.saturating_sub(area.y)).max(3);
    let inner_w = usize::from(area.width.saturating_sub(2));

    let mut tail = dialog::keys(app, Scope::CrownOffer, &theme.rest, inner_w.saturating_sub(4));
    if tier == Tier::Ascii {
        for span in &mut tail {
            span.content = ascii_safe(tier, &span.content).into();
        }
    }

    let inner = dialog::frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        Edges { title: crown_title(app, "CROWN"), tail },
    );

    let text_w = inner_w.saturating_sub(1);
    let scope_right = match scope {
        CrownScope::Global => "all boards",
        CrownScope::Board => "this board",
    };
    let options: [(&str, &str); 4] = [
        ("Add default CROWN.md (recommended)", scope_right),
        (
            if tier == Tier::Ascii { "View or edit playbook..." } else { "View or edit playbook…" },
            "inspect first",
        ),
        ("Skip for now", "basic rules only"),
        ("Don't ask again", "basic rules only"),
    ];

    let mut lines: Vec<Line<'static>> = vec![
        Line::default(),
        Line::from(Span::styled(
            format!(
                " {}",
                truncate("This ticket can now coordinate other tickets across", text_w)
            ),
            theme.dim1(),
        )),
        Line::from(Span::styled(
            format!(" {}", truncate("the board as you.", text_w)),
            theme.dim1(),
        )),
        Line::default(),
        Line::from(Span::styled(
            format!(" {}", truncate("Add a starter playbook so it delegates, reviews,", text_w)),
            theme.dim2(),
        )),
        Line::from(Span::styled(
            format!(" {}", truncate("and escalates well.", text_w)),
            theme.dim2(),
        )),
        Line::default(),
    ];

    let row_w = inner_w.saturating_sub(2);
    let chevron = if tier == Tier::Ascii { "> " } else { "› " };
    for (i, (label_raw, right_raw)) in options.iter().enumerate() {
        let on = i == idx;
        let ramp = if on { &theme.sel } else { &theme.rest };
        let mark = if on { chevron } else { "  " };
        let label_style = if on {
            Style::default().fg(ramp.base).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(ramp.dim1)
        };
        let label = truncate(label_raw, row_w.saturating_sub(2));
        let used_left = 2 + label.width();
        let right_budget = row_w.saturating_sub(used_left + 2);
        let ground = if on { theme.selected_row() } else { Style::default() };

        let mut spans = vec![
            Span::raw(" "),
            Span::styled(mark, Style::default().fg(ramp.dim2).patch(ground)),
            Span::styled(label, label_style.patch(ground)),
        ];
        if right_budget >= right_raw.width() {
            let gap = row_w.saturating_sub(used_left + right_raw.width() + 1);
            spans.push(Span::styled(" ".repeat(gap), ground));
            spans.push(Span::styled(
                format!("{right_raw} "),
                Style::default().fg(ramp.dim2).patch(ground),
            ));
        } else {
            let pad = row_w.saturating_sub(used_left);
            spans.push(Span::styled(" ".repeat(pad), ground));
        }
        spans.push(Span::raw(" "));
        lines.push(Line::from(spans));
    }

    lines.push(Line::default());

    let detail_raw = match (idx, scope) {
        (0, CrownScope::Global) => "~/.local/state/mesimon/CROWN.md ∙ b this board",
        (0, CrownScope::Board) => ".mesimon/CROWN.md ∙ b all boards",
        (1, _) => "Read the full starter playbook or edit it before saving",
        (2, _) => "Without a playbook, your crown only gets basic board rules",
        _ => "Won't offer again ∙ Settings › Crown adds one anytime",
    };
    let detail_clean = ascii_safe(tier, detail_raw);
    let detail_line = if 1 + detail_clean.width() <= inner_w {
        format!(" {detail_clean}")
    } else {
        truncate(&detail_clean, inner_w)
    };
    lines.push(Line::from(Span::styled(detail_line, theme.dim2())));

    f.render_widget(Paragraph::new(lines), inner);
}

fn split_preserving_spaces(s: &str) -> Vec<(&str, &str)> {
    let mut pairs = Vec::new();
    let mut idx = 0usize;
    let len = s.len();
    while idx < len {
        let ws_start = idx;
        while idx < len {
            let ch = s[idx..].chars().next().unwrap();
            if !ch.is_whitespace() {
                break;
            }
            idx += ch.len_utf8();
        }
        let ws = &s[ws_start..idx];
        if idx >= len {
            break;
        }
        let word_start = idx;
        while idx < len {
            let ch = s[idx..].chars().next().unwrap();
            if ch.is_whitespace() {
                break;
            }
            idx += ch.len_utf8();
        }
        pairs.push((ws, &s[word_start..idx]));
    }
    pairs
}

fn normalize_ws(ws: &str) -> String {
    let mut out = String::with_capacity(ws.len());
    for ch in ws.chars() {
        if ch == '\t' {
            out.push_str("    ");
        } else {
            out.push(' ');
        }
    }
    out
}

/// Lossless display-cell word wrap: preserves `text` verbatim when every source
/// line already fits `width`, preserves literal multi-space runs (such as inside
/// fenced blocks or inline code), and on narrower viewports joins hard-wrapped
/// continuation lines of markdown bullets/paragraphs before wrapping so narrow
/// screens never leave single-word orphan lines or horizontal `~` clipping.
pub(crate) fn wrap_playbook_lines(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    if text.lines().all(|l| l.width() <= width) {
        let verbatim: Vec<String> = text.lines().map(str::to_string).collect();
        return if verbatim.is_empty() { vec![String::new()] } else { verbatim };
    }

    let mut logical: Vec<(String, bool)> = Vec::new();
    let mut in_fence = false;
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            logical.push((raw.to_string(), true));
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() {
            logical.push((raw.to_string(), in_fence));
            continue;
        }
        let is_new_block = trimmed.starts_with('#')
            || trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed.starts_with("> ");
        if !is_new_block {
            if let Some((prev, prev_fenced)) = logical.last_mut() {
                let prev_trim = prev.trim();
                if !*prev_fenced
                    && !prev_trim.is_empty()
                    && !prev_trim.starts_with('#')
                    && !prev_trim.starts_with("```")
                    && !prev.ends_with("  ")
                {
                    prev.push(' ');
                    prev.push_str(raw.trim_start_matches(' ').trim_end_matches(' '));
                    continue;
                }
            }
        }
        logical.push((raw.to_string(), false));
    }

    let mut out = Vec::new();
    for (raw, is_fenced) in &logical {
        if raw.trim().is_empty() {
            out.push(String::new());
            continue;
        }
        if raw.width() <= width {
            out.push(raw.clone());
            continue;
        }
        let lead_spaces = raw.bytes().take_while(|b| *b == b' ').count();
        let bullet_hang =
            if !*is_fenced && raw[lead_spaces..].starts_with("- ") { 2 } else { 0 };
        let cont_indent = (lead_spaces + bullet_hang).min(width.saturating_sub(4));
        let cont_prefix = " ".repeat(cont_indent);

        let first_prefix = " ".repeat(lead_spaces.min(width.saturating_sub(2)));
        let mut cur = first_prefix;
        let mut cur_w = cur.width();
        let mut first_word_on_line = true;

        for (ws_raw, word) in split_preserving_spaces(&raw[lead_spaces..]) {
            let sep_owned = if first_word_on_line || ws_raw.is_empty() {
                String::new()
            } else {
                normalize_ws(ws_raw)
            };
            let mut pending_sep = sep_owned.as_str();
            let mut rem = word;
            while !rem.is_empty() {
                let ww = rem.width();
                let sep_str = if first_word_on_line { "" } else { pending_sep };
                let sep_w = sep_str.len();
                if cur_w + sep_w + ww <= width {
                    cur.push_str(sep_str);
                    cur.push_str(rem);
                    cur_w += sep_w + ww;
                    first_word_on_line = false;
                    break;
                }
                if !first_word_on_line {
                    out.push(cur);
                    cur = cont_prefix.clone();
                    cur_w = cur.width();
                    first_word_on_line = true;
                    pending_sep = "";
                    continue;
                }
                // Single token wider than remaining line width: split cleanly by grapheme.
                let avail = width.saturating_sub(cur_w).max(1);
                let mut head_bytes = 0usize;
                let mut head_w = 0usize;
                for (byte_idx, g) in rem.grapheme_indices(true) {
                    let gw = g.width();
                    if head_w + gw > avail && head_bytes > 0 {
                        break;
                    }
                    head_bytes = byte_idx + g.len();
                    head_w += gw;
                    if head_w >= avail {
                        break;
                    }
                }
                cur.push_str(&rem[..head_bytes]);
                out.push(cur);
                rem = &rem[head_bytes..];
                cur = cont_prefix.clone();
                cur_w = cur.width();
                first_word_on_line = true;
                pending_sep = "";
            }
        }
        if !first_word_on_line || !cur.trim().is_empty() {
            out.push(cur);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn draw_playbook(f: &mut Frame, app: &App, scope: CrownScope, scroll: usize) {
    let theme = &app.theme;
    let tier = theme.glyph_tier();
    let exists = app.crown_doc_on_disk(scope);
    let preview = app.playbook_preview(scope);

    // Measure width first so line wrapping matches the exact inner code width.
    let screen = f.area();
    let probe = dialog::centred(screen, 10, dialog::MAX_W);
    let inner_w = usize::from(probe.width.saturating_sub(2));
    // 2 cells left margin + 1 cell left pad + text + 1 cell right pad inside `code_bg`.
    let code_text_w = inner_w.saturating_sub(4).max(8);

    let raw_body = match preview {
        PlaybookPreview::Active(text) | PlaybookPreview::Starter(text) => text,
        PlaybookPreview::Loading => {
            if tier == Tier::Ascii {
                "loading CROWN.md..."
            } else {
                "loading CROWN.md…"
            }
        }
        PlaybookPreview::Error(msg) => msg,
    };
    let wrapped = wrap_playbook_lines(raw_body, code_text_w);
    let total = wrapped.len().max(1);

    // Reserve at least 3 screen rows outside the frame so `whole_y` holds:
    // on 120×30 -> max_outer_h = 27, max_inner_h = 25 -> chrome 4 + 21 starter lines = 25!
    // on 60×20  -> max_outer_h = 16, max_inner_h = 14 -> chrome 4 + 10 visible lines = 14!
    let max_outer_h = if screen.height >= 28 {
        screen.height.saturating_sub(3)
    } else {
        screen.height.saturating_sub(4)
    }
    .max(6);
    let max_inner_h = usize::from(max_outer_h.saturating_sub(2));
    // Chrome inside frame: 1 top `code_bg` air + 1 bottom `code_bg` air + 1 indicator/gap + 1 path = 4.
    let chrome_rows = 4usize;
    let code_room = max_inner_h.saturating_sub(chrome_rows).max(1);
    let take = total.min(code_room);
    let inner_rows = (chrome_rows + take) as u16;

    let max_scroll = total.saturating_sub(take);
    app.crown_playbook_scrolls.set(max_scroll > 0);
    app.crown_playbook_max_scroll.set(max_scroll);
    app.ctx_dirty();

    let mut area = dialog::centred(screen, inner_rows, dialog::MAX_W);
    let whole_y = screen.bottom().saturating_sub(2);
    area.height = area.height.min(whole_y.saturating_sub(area.y)).max(3);

    let mut tail = dialog::keys(app, Scope::CrownPlaybook, &theme.rest, inner_w.saturating_sub(4));
    if tier == Tier::Ascii {
        for span in &mut tail {
            span.content = ascii_safe(tier, &span.content).into();
        }
    }

    let inner = dialog::frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        Edges { title: crown_title(app, "CROWN PLAYBOOK"), tail },
    );

    let offset = scroll.min(max_scroll);
    let above = offset;
    let below = total.saturating_sub(offset + take);

    let widest = wrapped.iter().map(|l| l.width()).max().unwrap_or(0);
    let block = (widest + 2).min(inner_w.saturating_sub(2)).max(4);
    let code = match theme.code_bg() {
        Some(bg) => theme.dim1().bg(bg),
        None => theme.dim1(),
    };
    let blank_box_row =
        || Line::from(vec![Span::raw("  "), Span::styled(" ".repeat(block), code)]);

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(inner_rows as usize);
    // 1 blank breathing row at top of `code_bg` box.
    lines.push(blank_box_row());
    for row in wrapped.into_iter().skip(offset).take(take) {
        let body_line = format!(" {row}");
        let pad = block.saturating_sub(body_line.width());
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(format!("{body_line}{}", " ".repeat(pad)), code),
        ]));
    }
    // 1 blank breathing row at bottom of `code_bg` box.
    lines.push(blank_box_row());

    // Scroll indicator row when overflowing vertically; blank gap otherwise.
    if max_scroll > 0 {
        let raw_ind = match (above, below) {
            (0, n) => format!(" ↓ {} ∙ jk scroll", line_count_word(n, "more line", "more lines")),
            (a, 0) => format!(" ↑ {} ∙ jk scroll", line_count_word(a, "line above", "lines above")),
            (a, b) => format!(" ↑ {a} above ∙ ↓ {b} more ∙ jk scroll"),
        };
        let ind = ascii_safe(tier, &raw_ind);
        lines.push(Line::from(Span::styled(truncate(&ind, inner_w), theme.dim2())));
    } else {
        lines.push(Line::default());
    }

    // Path / scope footer line directly above bottom border.
    let (lead, path_word, scope_word) = match (exists, scope) {
        (false, CrownScope::Global) => (" Saves to ", "~/.local/state/mesimon/CROWN.md", " ∙ all boards"),
        (false, CrownScope::Board) => (" Saves to ", ".mesimon/CROWN.md", " ∙ this board only"),
        (true, CrownScope::Global) => (" Active: ", "~/.local/state/mesimon/CROWN.md", " ∙ all boards"),
        (true, CrownScope::Board) => (" Active: ", ".mesimon/CROWN.md", " ∙ this board only"),
    };
    let scope_word_clean = ascii_safe(tier, scope_word);
    let full = format!("{lead}{path_word}{scope_word_clean}");
    if full.width() <= inner_w {
        lines.push(Line::from(vec![
            Span::styled(lead, theme.dim2()),
            Span::styled(path_word, theme.dim1()),
            Span::styled(scope_word_clean, theme.dim2()),
        ]));
    } else {
        lines.push(Line::from(Span::styled(truncate(&full, inner_w), theme.dim2())));
    }

    f.render_widget(Paragraph::new(lines), inner);
}

fn line_count_word(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}
