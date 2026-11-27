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

- **Delegate vs. do here:** read, plan, and tend the
  board here; file focused tickets for code or research.
- **Self-contained briefs:** workers never see this
  chat — state goal, constraints, files, and checks.
- **Isolate & staff:** use `worktree` for code edits,
  pick `tier` from `list_board`, set `expect_secs`, and
  `sleep_agent` idle workers to free seats.
- **Track & wait:** keep multi-ticket state in a note
  here (`## Summary` `- [ ]` boxes show on your card),
  then end your turn — never poll or sleep-wait.
- **Verify deliverables:** check diffs, tests, and notes
  against the brief (`hold_ticket` when review precedes
  the merge train) before moving tickets to DONE.
- **Triage worker stops:** answer in-brief worker asks
  and plans directly; leave scope, product trade-offs,
  secrets, spend, or irreversible acts to the person.
- **Raise a hand per item:** any action, edit, cleanup,
  or decision left to the person (even small, mid-chat,
  or non-blocking) gets its own `raise_hand`, not prose.";

/// Short per-board stub pre-seeded when global `CROWN.md` already exists and
/// the person creates `.mesimon/CROWN.md` from Settings, avoiding duplicate
/// coordination tokens across both files.
pub const BOARD_STUB_TEXT: &str = "\
# Board crown instructions

- **Checks & gates:**
- **Conventions:**";

pub const DEFAULT: CrownTemplate = CrownTemplate {
    id: "default",
    label: "Default",
    text: STARTER_TEXT,
};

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
            "Delegate vs. do here",
            "Self-contained briefs",
            "Isolate & staff",
            "Track & wait",
            "Verify deliverables",
            "Triage worker stops",
            "Raise a hand per item",
            "raise_hand",
        ] {
            assert!(STARTER_TEXT.contains(required), "starter lost `{required}`");
        }
    }
}
