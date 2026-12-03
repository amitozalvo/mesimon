//! User-owned starter `CROWN.md` template(s) offered on explicit consent when
//! crowning a ticket with no `CROWN.md` present yet (T-1554).
//!
//! `mcp::crown_view()` states only what the board does and what is the
//! person's, never how the crown should coordinate (T-930). `CROWN.md`
//! (`~/.local/state/mesimon/CROWN.md` and `<repo>/.mesimon/CROWN.md`, T-1515)
//! is where coordination method lives. Offering [`STARTER_TEXT`] verbatim in
//! the TUI before writing gives crowns strong coordination habits out of the
//! box while keeping every byte user-consented and user-editable.

/// One starter `CROWN.md` template in the pure-data catalog. v1 ships a single
/// [`DEFAULT`] entry; keeping a slice seam lets future project-specific
/// templates slot in without wire or schema changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrownTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub text: &'static str,
}

/// Verbatim v1 starter `CROWN.md` text, hard-wrapped at [`crate::claudemd::WRAP`]
/// (`56` cells) so the `64`-wide dialog renders the exact bytes it writes
/// without reflowing.
pub const STARTER_TEXT: &str = "\
# Crown playbook

- **Own the outcome:** you are in charge of project
  quality so the person can stay hands-off. Plan and
  coordinate here; delegate focused work to its own
  ticket so sessions stay clean and parallel.
- **Write self-contained briefs:** workers don't see
  this chat — put the goal, context, constraints, and
  what \"done\" looks like in each ticket description.
- **Keep the board clean:** use clear titles, keep cards
  in the right columns, park finished workers, and
  avoid ticket clutter so the board stays tidy.
- **Staff smartly:** pick workspace and tier from
  `list_board` to match the task (`sleep_agent` frees
  seats when idle).
- **Track state & let wakes work:** keep multi-ticket
  plans in a note here (`## Summary` checkboxes show on
  your card), then end your turn — never poll or wait.
- **Verify quality:** confirm results match the brief
  and hold up before closing a ticket (`hold_ticket` if
  you want to review before the merge train runs).
- **Keep the person hands-off:** handle routine
  coordination yourself; use `raise_hand` (one per item)
  for anything needing the person's decision, input, or
  action rather than leaving it only in pane text.";

/// Short per-board stub pre-seeded when global `CROWN.md` already exists and
/// the person creates `.mesimon/CROWN.md` from Settings, avoiding duplicate
/// coordination tokens across both files.
pub const BOARD_STUB_TEXT: &str = "\
# Board crown instructions

- **Workflow & conventions:**
- **Review & merge preferences:**";

/// What a missing global `CROWN.md` is for, read in the preview zone beside
/// its ghost row on the crowned ticket's page (T-1557). Board facts only:
/// `mcp::crown_view_with` composes both files into the crown's rules.
pub const GLOBAL_ABOUT: &str = "\
CROWN.md is where you tell a crown how to coordinate: how it plans, \
delegates, reviews, and when it asks you. This one applies on every board on \
this machine, and a board's own CROWN.md adds to it. Mesimon puts it in the \
crown's board rules, so habits written once carry to every crowned ticket and \
you stay hands-off.";

/// What a missing board `.mesimon/CROWN.md` is for (T-1557).
pub const BOARD_ABOUT: &str = "\
This one holds this repository's own crown conventions: its workflow, review \
and merge preferences, read after the global playbook. Use it for what is \
true here and nowhere else.";

/// Added under [`BOARD_ABOUT`] while no global `CROWN.md` exists, when the
/// board ghost offers the full [`STARTER_TEXT`] (T-1557).
pub const BOARD_NO_GLOBAL: &str = "With no global playbook yet, the starter below is the full one.";

/// The file the daemon writes for a non-blank, already sanitized body:
/// a final newline added when it fits and is missing (T-1557). Trailing spaces
/// and extra blank lines are the file's.
pub fn with_final_newline(text: &str) -> String {
    let mut disk = text.to_string();
    if !disk.is_empty() && disk.len() < crate::board::NOTE_MAX_BYTES && !disk.ends_with('\n') {
        disk.push('\n');
    }
    disk
}

/// A `CROWN.md` revision: FNV-1a over the file's bytes, then its length
/// (T-1515). The daemon reports it for every read and write.
pub fn disk_rev(bytes: &[u8], len: u64) -> u64 {
    crate::text::fnv1a(bytes.iter().copied().chain(len.to_le_bytes())).max(1)
}

/// The revision of the file a create or write of `body` puts on disk
/// (T-1557): what a reread must report for the file to be that body. A
/// readback's text is capped at 32 KiB, so only the revision tells two
/// long files apart.
pub fn written_rev(body: &str) -> u64 {
    let disk = with_final_newline(&crate::board::sanitize_note(body));
    disk_rev(disk.as_bytes(), disk.len() as u64)
}

pub const DEFAULT: CrownTemplate =
    CrownTemplate { id: "default", label: "Default", text: STARTER_TEXT };

pub const TEMPLATES: &[CrownTemplate] = &[DEFAULT];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claudemd::WRAP;
    use crate::mcp::CROWN_DOC_MAX_BYTES;
    use crate::text::scrub_lines;

    #[test]
    fn the_starter_fits_the_dialog_and_cap() {
        for (name, body) in [("starter", STARTER_TEXT), ("board stub", BOARD_STUB_TEXT)] {
            assert!(!body.is_empty(), "{name} must not be empty");
            assert!(!body.ends_with('\n'), "{name} trailing newline adds blank dialog noise");
            assert!(
                body.len() <= CROWN_DOC_MAX_BYTES,
                "{name} is {} bytes; inline cap is {CROWN_DOC_MAX_BYTES}",
                body.len()
            );
            assert_eq!(scrub_lines(body), body, "{name} must contain no control characters");
            for line in body.lines() {
                let cells = line.chars().count();
                assert!(
                    cells <= WRAP,
                    "{name} line `{line}` is {cells} cells; dialog measure is {WRAP}"
                );
            }
        }
        assert_eq!(TEMPLATES, &[DEFAULT]);
        for required in [
            "Own the outcome",
            "Write self-contained briefs",
            "Keep the board clean",
            "Staff smartly",
            "Track state & let wakes work",
            "Verify quality",
            "Keep the person hands-off",
            "raise_hand",
        ] {
            assert!(STARTER_TEXT.contains(required), "starter lost `{required}`");
        }
        for (name, about) in
            [("global", GLOBAL_ABOUT), ("board", BOARD_ABOUT), ("no global", BOARD_NO_GLOBAL)]
        {
            assert!(!about.is_empty() && !about.ends_with('\n'), "{name} about");
            assert!(!about.contains('\n'), "{name} about is one paragraph the zone wraps");
            assert_eq!(scrub_lines(about), about, "{name} about must be scrub-clean");
        }
        for required in ["Workflow & conventions", "Review & merge preferences"] {
            assert!(BOARD_STUB_TEXT.contains(required), "board stub lost `{required}`");
        }
    }
}
