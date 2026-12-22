//! The agent brief: mesimon's one sentence for the agents it starts, delivered
//! through Claude Code's `--append-system-prompt` (T-224, 2026-09-05).
//!
//! T-217 offered to write the same instruction into the repo's `CLAUDE.md`. A
//! day later the author asked for this instead: the system prompt is a better
//! home — it reaches ONLY sessions mesimon starts (a CLAUDE.md speaks to every
//! session in the repo, mesimon's or not), it writes no file the user tracks
//! in git, it cannot drift from the binary that spawned it, and turning it off
//! is one Settings row. On by default since T-816: the README shows [`TEXT`]
//! verbatim under promise 3, which names it as the one paragraph mesimon adds
//! to a conversation (T-850: Setup no longer reads it out), and the Settings
//! row shows it again before turning it back on.
//!
//! `claudemd::SNIPPET` stays as the CLAUDE.md FORM of the same instruction:
//! `c` in the dialog copies it for a user who would rather keep the words in
//! their own file, and `mesimon doctor` prints it.

/// The Claude Code flag. A general flag, so it rides `--resume` as happily as
/// a fresh spawn — which is what lets a wake pick the switch up either way.
pub const FLAG: &str = "--append-system-prompt";

/// What is appended, verbatim — the bytes on the dialog are the bytes on the
/// argv, newlines included. Hard-wrapped at [`crate::claudemd::WRAP`] for the
/// same reason the snippet is: the dialog draws it as written.
///
/// It opens by saying WHO started the session, because the text lands in a
/// system prompt with no other mention of mesimon, and it says `get_ticket`
/// by name because that is the tool the sentence is about; `MESIMON_TICKET`
/// is not mentioned — the model does not read the environment.
pub const TEXT: &str = "\
This session was started by mesimon on a ticket. FIRST,
before reading code or planning, call the get_ticket
tool and read the ticket's description and notes: they
are the brief, and the prompt is often only the ticket's
title. Do not start work without them. Work stays on
this ticket; a ticket filed from here is worked by a
session of its own, never this one.";

/// What a ticket's helper is told in [`TEXT`]'s place (T-2033): what it is on
/// the ticket and what the board lets it do there. What to do is its first
/// prompt's, the helper's own text and the starter's words.
pub const FOR_HELPER: &str = "\
This session was started by mesimon as a helper on a
ticket, beside the ticket's own agent. The first prompt
is the helper's text and the words of whoever started
it. get_ticket reads the ticket, list_board the board,
read_note a note and read_attachment a picture or file
on one. write_note adds a note of this helper's own, and
only its own notes are its to edit. raise_hand asks
whoever started it, and lower_hand takes that back. The
ticket's column, tags, title and description belong to
its own agent and the person.";

/// The brief for a session: a helper's, or the ticket's own agent's.
pub fn text(helper: bool) -> &'static str {
    if helper {
        FOR_HELPER
    } else {
        TEXT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claudemd::WRAP;

    /// The confirm dialog shows this string verbatim inside a 64-wide frame,
    /// and a line past the measure would be re-wrapped on screen — then the
    /// bytes the user approved would not be the bytes on the argv.
    #[test]
    fn the_text_fits_the_dialog() {
        for line in TEXT.lines().chain(FOR_HELPER.lines()) {
            let cells = line.chars().count();
            assert!(cells <= WRAP, "`{line}` is {cells} cells; the dialog measures {WRAP}");
        }
    }

    /// The README shows the brief word for word (T-850): promise 3 points
    /// at it, and Setup sends a person there instead of reading it out.
    #[test]
    fn the_readme_shows_the_text() {
        let readme = include_str!("../../../README.md");
        assert!(readme.contains(&format!("```text\n{TEXT}\n```")), "README lost the brief");
    }

    /// T-2039: a helper's paragraph is shown as whole, in both places that
    /// promise it.
    #[test]
    fn the_readme_and_the_promises_show_the_helpers_text() {
        let shown = format!("```text\n{FOR_HELPER}\n```");
        for (page, text) in [
            ("README", include_str!("../../../README.md")),
            ("PROMISES", include_str!("../../../docs/PROMISES.md")),
        ] {
            assert!(text.contains(&shown), "{page} lost the helper's brief");
        }
    }

    /// T-2033: a helper's names its tools, and none that the board refuses it.
    #[test]
    fn the_helpers_text_names_its_own_tools_and_no_other() {
        for tool in crate::mcp::tools() {
            let name = tool["name"].as_str().unwrap();
            if name == "help" {
                continue; // a word of "helper"
            }
            let its_own = crate::mcp::HELPER_TOOLS.contains(&name);
            // `edit_note` is said in words.
            assert_eq!(FOR_HELPER.contains(name), its_own && name != "edit_note", "{name}");
        }
        assert!(FOR_HELPER.contains("mesimon") && !FOR_HELPER.ends_with('\n'));
        assert_eq!((text(true), text(false)), (FOR_HELPER, TEXT));
    }

    /// It names the tool and who started the session, or it teaches nothing.
    #[test]
    fn the_text_names_mesimon_and_the_tool() {
        assert!(TEXT.contains("mesimon"), "{TEXT}");
        assert!(TEXT.contains("get_ticket"), "{TEXT}");
        assert!(!TEXT.ends_with('\n'), "a trailing newline on an argv value is noise");
    }
}
