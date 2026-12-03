//! Scrubbing user and agent text at the boundaries.
//!
//! Every string that reaches a cell or leaves for another process passes
//! through a scrubber here, and the hazard lists live nowhere else.
//! Before this there were seven sanitizers with four different lists, and
//! only one of them stripped the bidi overrides that reverse what a card
//! shows.

/// `1 repo` / `19 repos`: a count with its noun, the English plural by `s`.
pub fn plural(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// Format characters that draw nothing and reorder or hide what is around
/// them: zero-width spaces, joiners and marks (U+200B-200F), the bidi
/// overrides (U+202A-202E), the word joiner, invisible operators and bidi
/// isolates (U+2060-206F), variation selectors (U+FE00-FE0F), the BOM and
/// the combining keycap.
pub fn is_format_hazard(c: char) -> bool {
    matches!(
        c as u32,
        0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFE00..=0xFE0F | 0xFEFF | 0x20E3
    )
}

/// Box drawing and block elements (U+2500-259F): terminals disagree with
/// `unicode-width` on them, and a one-column disagreement strands a painted
/// cell past the card edge that the diff never repaints.
pub fn is_cell_hazard(c: char) -> bool {
    (0x2500..=0x259F).contains(&(c as u32))
}

/// Text that will be drawn in cells. Controls go (`\t` becomes a space;
/// `\n` survives only when `newlines`, for a zone that reads block
/// structure), and so do format and cell hazards.
pub fn scrub_cells(raw: &str, newlines: bool) -> String {
    scrub_cells_with(raw, newlines, false)
}

/// Message text drawn in the transcript or its preview. Spell box and block
/// characters as code points so they stay readable at either terminal width
/// and an inline code span containing one keeps its contents.
pub fn scrub_message_cells(raw: &str) -> String {
    scrub_cells_with(raw, true, true)
}

fn scrub_cells_with(raw: &str, newlines: bool, show_code_points: bool) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '\n' if newlines => out.push('\n'),
            '\t' => out.push(' '),
            c if c.is_control() || is_format_hazard(c) => {}
            c if is_cell_hazard(c) => {
                if show_code_points {
                    write!(out, "U+{:04X}", u32::from(c)).expect("write to String");
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Text leaving mesimon for another process (a prompt into an agent's box).
/// Controls and format hazards go; what a shape draws is the reader's
/// business, so box drawing survives. Only ever REMOVES: the result is a
/// subsequence of the input.
pub fn scrub_text(raw: &str) -> String {
    raw.chars().filter(|&c| !c.is_control() && !is_format_hazard(c)).collect()
}

/// `scrub_text` for text that may span lines (T-380: the ask editor's
/// prompt). `"\r\n"` is one line break and keeps its `'\n'`; every other
/// control goes, a lone `'\r'` included — it is the byte that submits early.
/// A bracketed paste carries a `'\n'` as a line break into an agent's box,
/// measured live against claude and codex (2026-09-14): the box shows the
/// lines, and the separate Enter submits them as one turn. Still only ever
/// REMOVES — `'\n'` is `"\r\n"`'s own second byte.
pub fn scrub_lines(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .chars()
        .filter(|&c| c == '\n' || (!c.is_control() && !is_format_hazard(c)))
        .collect()
}

/// The longest prefix of `s` within `max` bytes, never split mid-character.
pub fn cap_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The longest suffix of `s` within `max` bytes, never split mid-character:
/// `cap_bytes` from the other end, for a tail whose newest words are last.
pub fn tail_bytes(s: &str, max: usize) -> &str {
    let mut from = s.len().saturating_sub(max);
    while !s.is_char_boundary(from) {
        from += 1;
    }
    &s[from..]
}

/// At most `max` characters, cut at the last whole word and marked `…`.
pub fn clip_words(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max).collect();
    // Back up to the last whole word, unless that would leave almost
    // nothing — half a long word still reads better than three characters.
    let cut = match head.rfind(char::is_whitespace) {
        Some(i) if i * 2 >= max => i,
        _ => head.len(),
    };
    format!("{}…", head[..cut].trim_end())
}

/// `s` as one word to a POSIX shell: single-quoted, a quote inside spelled
/// `'\''`. For a command line a person is shown or a shell is handed.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `s` with every whitespace character taken out: how words read off a
/// screen are compared, where a wrap's join cannot say where a blank was.
pub fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Trimmed, or `None` when nothing is left — there is no such thing as a
/// blank tag or an empty prompt.
pub fn nonblank(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Initial 64-bit FNV-1a offset basis.
pub const FNV1A_INIT: u64 = 0xcbf2_9ce4_8422_2325;

/// Fold `bytes` into an in-progress 64-bit FNV-1a `hash`.
pub fn fnv1a_step(hash: u64, bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(hash, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// FNV-1a over `bytes`, 64 bits. Stable across builds and platforms, which
/// a key that is persisted or compared between two processes needs; no
/// secret is kept by it.
pub fn fnv1a(bytes: impl IntoIterator<Item = u8>) -> u64 {
    fnv1a_step(FNV1A_INIT, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sh_quote_closes_and_reopens_around_a_quote() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn hazards_are_scrubbed_from_cells() {
        let dirty = "a\u{202e}b\u{200b}c\u{2588}d\te\x07f\ng";
        assert_eq!(scrub_cells(dirty, false), "abcd efg");
        assert_eq!(scrub_cells(dirty, true), "abcd ef\ng");
        assert_eq!(scrub_message_cells(dirty), "abcU+2588d ef\ng");
    }

    #[test]
    fn text_for_a_process_keeps_shapes_and_is_a_subsequence() {
        let dirty = "see \u{2502} this\u{202e}\r\n";
        let out = scrub_text(dirty);
        assert_eq!(out, "see \u{2502} this");
        let mut it = dirty.chars();
        assert!(out.chars().all(|c| it.any(|d| d == c)), "not a subsequence");
    }

    #[test]
    fn lines_for_a_process_keep_their_breaks_and_nothing_else() {
        let dirty = "one\r\ntwo\rthree\n\nfour\u{1b}[31m\t\u{202e}";
        let out = scrub_lines(dirty);
        assert_eq!(out, "one\ntwothree\n\nfour[31m");
        let mut it = dirty.chars();
        assert!(out.chars().all(|c| it.any(|d| d == c)), "not a subsequence");
    }

    #[test]
    fn caps_land_on_char_boundaries() {
        assert_eq!(cap_bytes("héllo", 2), "h");
        assert_eq!(cap_bytes("héllo", 3), "hé");
        assert_eq!(cap_bytes("hi", 10), "hi");
        assert_eq!(tail_bytes("héllo", 4), "llo", "the é's second byte is not a start");
        assert_eq!(tail_bytes("héllo", 5), "éllo");
        assert_eq!(tail_bytes("hi", 10), "hi");
        assert_eq!(tail_bytes("hi", 0), "");
        assert_eq!(nonblank("  "), None);
        assert_eq!(nonblank(" x "), Some("x".into()));
    }

    /// The published FNV-1a vectors: keys made by it are persisted
    /// (`crown-acts.jsonl`) and compared across builds, so it never drifts.
    #[test]
    fn fnv1a_is_the_published_function() {
        assert_eq!(fnv1a([]), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(*b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(*b"foobar"), 0x8594_4171_f739_67e8);
    }
}
