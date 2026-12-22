//! A board's named helpers (T-2032): `[[helpers]]` in `columns.toml`.
//!
//! A helper is a second agent on a ticket, beside its primary, started on a
//! prompt the person wrote once. A session carries the helper's name
//! (`SessionRecord::role`) and its own tier, and the two together are its
//! slot on the ticket.

use serde::{Deserialize, Serialize};

use crate::board::Board;

/// The longest a helper's name may be, in characters: a tier name's bound.
pub const HELPER_NAME_MAX: usize = crate::tier::NAME_MAX;

/// The longest a helper's prompt may be, in bytes: any prompt template's.
pub const HELPER_TEXT_MAX_BYTES: usize = crate::command::PROMPT_MAX_BYTES;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperDef {
    /// A ULID string, minted once and never edited: a rename keeps it.
    pub id: String,
    pub name: String,
    /// What the helper is started on.
    pub text: String,
}

impl HelperDef {
    /// `raw` as the board keeps it, or why it cannot: the name and prompt
    /// scrubbed and trimmed, neither blank nor over its bound (refused,
    /// never cut), and the id and name no other definition's in `taken`.
    /// The entry with this id is the one being edited.
    pub fn checked(raw: HelperDef, taken: &[HelperDef]) -> Result<HelperDef, String> {
        use crate::text::{nonblank, scrub_cells, scrub_lines};
        let id = nonblank(&scrub_cells(&raw.id, false)).ok_or("a helper needs an id")?;
        if id != raw.id {
            return Err("a helper's id is not one the board minted".into());
        }
        let name = nonblank(&scrub_cells(&raw.name, false)).ok_or("a helper needs a name")?;
        if name.chars().count() > HELPER_NAME_MAX {
            return Err(format!("a helper name is at most {HELPER_NAME_MAX} characters"));
        }
        if taken.iter().any(|h| h.id != id && same_name(&h.name, &name)) {
            return Err(format!("there is already a helper called {name}"));
        }
        let text = nonblank(&scrub_lines(&raw.text)).ok_or("a helper needs a prompt")?;
        if text.len() > HELPER_TEXT_MAX_BYTES {
            return Err(format!(
                "a helper prompt is {} bytes ∙ the limit is {HELPER_TEXT_MAX_BYTES}",
                text.len()
            ));
        }
        Ok(HelperDef { id, name, text })
    }
}

impl HelperDef {
    /// A helper's first prompt (T-2033): its text, then the words of whoever
    /// started it, a blank line between.
    pub fn first_prompt(&self, words: &str) -> String {
        match crate::text::nonblank(words) {
            Some(words) => format!("{}\n\n{words}", self.text),
            None => self.text.clone(),
        }
    }
}

/// The helper a note from another computer says wrote it, as this board keeps
/// it (T-2033): scrubbed and capped. One left blank still says a helper did.
pub fn shared_helper_name(name: &str) -> String {
    let name: String =
        crate::text::scrub_cells(name, false).chars().take(HELPER_NAME_MAX).collect();
    crate::text::nonblank(&name).unwrap_or_else(|| "helper".into())
}

/// Two names a person would read as one: the one rule by which a definition is
/// found and a slot on a ticket is taken.
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Board {
    /// The definitions a helper may start from. A hand-edited entry that
    /// `checked` refuses, or that repeats an earlier one's id or name, is
    /// left in the file and never used.
    pub fn valid_helpers(&self) -> Vec<&HelperDef> {
        let mut out: Vec<&HelperDef> = Vec::new();
        for h in &self.helpers {
            let repeats = out.iter().any(|o| o.id == h.id || same_name(&o.name, &h.name));
            if !repeats && HelperDef::checked(h.clone(), &[]).as_ref() == Ok(h) {
                out.push(h);
            }
        }
        out
    }

    pub fn helper_def(&self, id: &str) -> Option<&HelperDef> {
        self.valid_helpers().into_iter().find(|h| h.id == id)
    }

    pub fn helper_named(&self, name: &str) -> Option<&HelperDef> {
        self.valid_helpers().into_iter().find(|h| same_name(&h.name, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(id: &str, name: &str, text: &str) -> HelperDef {
        HelperDef { id: id.into(), name: name.into(), text: text.into() }
    }

    #[test]
    fn a_definition_is_scrubbed_bounded_and_unique() {
        let kept = HelperDef::checked(def("1", " Re\u{1b}view ", " Read\u{7}\nit "), &[]).unwrap();
        assert_eq!((kept.name.as_str(), kept.text.as_str()), ("Review", "Read\nit"));
        assert_eq!(HelperDef::checked(kept.clone(), std::slice::from_ref(&kept)), Ok(kept.clone()));
        let refused = |d: HelperDef| HelperDef::checked(d, std::slice::from_ref(&kept)).is_err();
        assert!(refused(def("2", "review", "x")), "another's name, whatever its case");
        assert!(refused(def("2", "\u{1b}\u{7}", "x")), "blank once scrubbed");
        assert!(refused(def("2", "Docs", " \n\u{7}")), "no prompt");
        assert!(refused(def("", "Docs", "x")));
        assert!(refused(def("2", &"é".repeat(17), "x")));
        assert!(!refused(def("2", &"é".repeat(16), "x")), "characters, not bytes");
        assert!(refused(def("2", "Docs", &"x".repeat(HELPER_TEXT_MAX_BYTES + 1))));
        assert!(!refused(def("2", "Docs", &"x".repeat(HELPER_TEXT_MAX_BYTES))));
    }

    #[test]
    fn the_first_prompt_is_the_text_then_the_starters_words() {
        let d = def("1", "Review", "Read the diff.");
        assert_eq!(d.first_prompt("the auth part\n"), "Read the diff.\n\nthe auth part");
        assert_eq!(d.first_prompt(" \n"), "Read the diff.");
    }

    #[test]
    fn lookups_never_answer_with_a_broken_or_repeated_entry() {
        let b = Board {
            helpers: vec![
                def("1", "Review", "read it"),
                def("2", "REVIEW", "shadow"),
                def("1", "Docs", "same id"),
                def("3", "Bad\u{1b}", "x"),
                def("4", "Empty", " "),
                def("5", "Tests", "write them"),
            ],
            ..Board::default()
        };
        assert_eq!(b.helper_named("review").unwrap().text, "read it");
        assert_eq!(b.helper_def("5").unwrap().name, "Tests");
        assert_eq!(b.valid_helpers().len(), 2);
        assert!(b.helper_def("2").is_none() && b.helper_named("Empty").is_none());
    }
}
