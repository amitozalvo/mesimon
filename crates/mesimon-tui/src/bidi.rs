//! Right-to-left words stay in their own card (T-2058).
//!
//! A terminal that reorders right-to-left text (iTerm2 does by default) does
//! it over the whole screen row, and knows nothing of columns. Blanks and
//! frame glyphs have no direction of their own, so a Hebrew prompt and the
//! next card's age (`12m`) or Hebrew title make ONE right-to-left run: the
//! two change places and the prompt is drawn in the other card.
//!
//! What stops a run is a cell with a left-to-right direction. The Unicode
//! mark for it (U+200E) has no width and iTerm2 drops it, so the first blank
//! after such words becomes U+2800, the braille pattern with no dots: one
//! cell, nothing drawn, and left-to-right by its Unicode class.

use ratatui::buffer::{Buffer, Cell, CellWidth};

const BARRIER: &str = "\u{2800}";

/// This many blanks end a field; fewer may be a person's own spacing.
const GAP: usize = 3;

/// Hebrew, Arabic and the scripts between them, and their presentation forms.
fn is_rtl(cell: &Cell) -> bool {
    cell.symbol().chars().next().is_some_and(|c| {
        matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFE}')
    })
}

/// Box drawing and blocks: a border or a card's bar, never a person's text
/// (`scrub_cells` takes them out of it).
fn is_frame(cell: &Cell) -> bool {
    cell.symbol().chars().next().is_some_and(|c| matches!(c, '\u{2500}'..='\u{259F}'))
}

/// Ends every right-to-left field of a finished frame at its own last cell,
/// and starts its row left to right where the terminal takes a row's
/// direction from its first letter.
pub(crate) fn isolate(buf: &mut Buffer) {
    let width = usize::from(buf.area.width).max(1);
    for row in buf.content.chunks_mut(width) {
        let Some(first) = row.iter().position(is_rtl) else { continue };
        let lead = blanks(&row[..first]).next();
        if let Some(x) = lead {
            row[x].set_symbol(BARRIER);
        }
        let mut from = first;
        while let Some(end) = field_end(row, from) {
            row[end].set_symbol(BARRIER);
            let Some(next) = row[end..].iter().position(is_rtl) else { break };
            from = end + next;
        }
    }
}

/// The first blank after the field that holds `from`, or none where the
/// field runs to the row's end.
fn field_end(row: &[Cell], from: usize) -> Option<usize> {
    let (mut start, mut len) = (0, 0);
    for x in blanks(&row[from..]).map(|x| x + from) {
        if len == 0 || x != start + len {
            (start, len) = (x, 0);
        }
        len += 1;
        if len == GAP || row.get(x + 1).is_some_and(is_frame) {
            return Some(start);
        }
    }
    None
}

/// The blank cells of `cells`, less the ones a wide glyph covers: those are
/// the glyph's and are never written.
fn blanks(cells: &[Cell]) -> impl Iterator<Item = usize> + '_ {
    let mut covered = 0;
    cells.iter().enumerate().filter_map(move |(x, cell)| {
        if x < covered {
            return None;
        }
        covered = x + usize::from(cell.cell_width()).max(1);
        (cell.symbol() == " ").then_some(x)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The row as the terminal is told it, a barrier shown as `_`.
    fn told(row: &str) -> String {
        let mut buf = Buffer::with_lines([row]);
        isolate(&mut buf);
        let mut covered = 0;
        let mut out = String::new();
        for (x, cell) in buf.content.iter().enumerate() {
            if x >= covered {
                covered = x + usize::from(cell.cell_width()).max(1);
                out.push_str(cell.symbol());
            }
        }
        out.replace(BARRIER, "_")
    }

    #[test]
    fn a_hebrew_prompt_ends_before_the_next_card() {
        // Digits and Hebrew are what a run would join across the gap.
        assert_eq!(told("    › שלום עולם     12m"), "_   › שלום עולם_    12m");
        assert_eq!(told("  › שלום     ▋ עולם  ▋ 3"), "_ › שלום_    ▋ עולם_ ▋ 3");
        // A title that fills its card leaves two blanks before the next bar.
        assert_eq!(told(" ▋ שלום  ▋ 12"), "_▋ שלום_ ▋ 12");
        assert_eq!(told("│ שלום │ 12"), "│_שלום_│ 12");
    }

    #[test]
    fn a_field_keeps_its_own_spacing_digits_and_marks() {
        assert_eq!(told(" › שלום 12!  עולם    3"), "_› שלום 12!  עולם_   3");
        assert_eq!(told(" שלום עולם"), "_שלום עולם");
    }

    #[test]
    fn a_wide_glyph_s_second_cell_is_not_the_blank() {
        assert_eq!(told(" שלום 🎉    12"), "_שלום 🎉_   12");
    }

    #[test]
    fn a_row_with_no_right_to_left_text_is_untouched() {
        for row in ["  › ask claude     ▋ 12m", "  ⠋ work   │ é 漢   3"] {
            assert_eq!(told(row), row);
        }
    }
}
