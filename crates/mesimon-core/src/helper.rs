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
        let name = Self::checked_name(&id, &raw.name, taken)?;
        let text = nonblank(&scrub_lines(&raw.text)).ok_or("a helper needs a prompt")?;
        if text.len() > HELPER_TEXT_MAX_BYTES {
            return Err(format!(
                "a helper prompt is {} bytes ∙ the limit is {HELPER_TEXT_MAX_BYTES}",
                text.len()
            ));
        }
        Ok(HelperDef { id, name, text })
    }

    /// `raw` as the name of helper `id`, or why not: `checked`'s half that a
    /// name typed before its prompt is held to (T-2039).
    pub fn checked_name(id: &str, raw: &str, taken: &[HelperDef]) -> Result<String, String> {
        let name = crate::text::nonblank(&crate::text::scrub_cells(raw, false))
            .ok_or("a helper needs a name")?;
        if name.chars().count() > HELPER_NAME_MAX {
            return Err(format!("a helper name is at most {HELPER_NAME_MAX} characters"));
        }
        if taken.iter().any(|h| h.id != id && same_name(&h.name, &name)) {
            return Err(format!("there is already a helper called {name}"));
        }
        Ok(name)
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
        self.helper_entries().into_iter().filter(|(_, why)| why.is_none()).map(|(h, _)| h).collect()
    }

    /// Every entry of the file, with why it is never used where it is not
    /// (T-2039): Settings lists those too, since a name one holds is taken.
    pub fn helper_entries(&self) -> Vec<(&HelperDef, Option<String>)> {
        let mut out: Vec<(&HelperDef, Option<String>)> = Vec::new();
        for h in &self.helpers {
            let mut used = out.iter().filter(|(_, why)| why.is_none()).map(|(o, _)| o);
            let why = if used.clone().any(|o| o.id == h.id) {
                Some("another helper has its id".to_string())
            } else if used.any(|o| same_name(&o.name, &h.name)) {
                Some("another helper has its name".to_string())
            } else {
                match HelperDef::checked(h.clone(), &[]) {
                    Ok(kept) if kept == *h => None,
                    Ok(_) => Some("it holds characters the board does not keep".to_string()),
                    Err(why) => Some(why),
                }
            };
            out.push((h, why));
        }
        out
    }

    /// Keep `next` (T-2039): a new helper where `was` is `None`, else in the
    /// place of the entry that still reads as `was`, its id kept. An entry
    /// changed or removed since is refused, and nothing changes.
    pub fn save_helper(&mut self, was: Option<&HelperDef>, next: HelperDef) -> Result<(), String> {
        let at = was.map(|w| self.helper_at(w)).transpose()?;
        let mut others = self.helpers.clone();
        if let (Some(at), Some(was)) = (at, was) {
            if was.id != next.id {
                return Err("a helper keeps its id".into());
            }
            others.remove(at);
        }
        let next = HelperDef::checked(next, &others)?;
        match at {
            Some(at) => self.helpers[at] = next,
            // The answer to the first try was lost.
            None if self.helpers.contains(&next) => {}
            None if others.iter().any(|h| h.id == next.id) => {
                return Err("another helper has its id".into())
            }
            None => self.helpers.push(next),
        }
        Ok(())
    }

    /// Remove the entry that still reads as `was` (T-2039). It starts no new
    /// helper from here on; one on a ticket needs no definition.
    pub fn delete_helper(&mut self, was: &HelperDef) -> Result<(), String> {
        let at = self.helper_at(was)?;
        self.helpers.remove(at);
        Ok(())
    }

    fn helper_at(&self, was: &HelperDef) -> Result<usize, String> {
        self.helpers.iter().position(|h| h == was).ok_or_else(|| {
            let name = crate::text::scrub_cells(&was.name, false);
            match self.helpers.iter().any(|h| h.id == was.id) {
                true => format!("helper {name} was changed meanwhile ∙ nothing was saved"),
                false => format!("helper {name} is gone ∙ nothing was saved"),
            }
        })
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

    /// T-2039: what Settings saves and deletes, by the entry it was shown.
    #[test]
    fn a_save_keeps_the_id_and_the_place_and_refuses_what_moved_meanwhile() {
        let (a, b) = (def("1", "Review", "read it"), def("2", "Docs", "write them"));
        let mut board = Board { helpers: vec![a.clone(), b.clone()], ..Board::default() };
        let renamed = def("1", "Checker", "read it");
        board.save_helper(Some(&a), def("1", " Chec\u{1b}ker ", "read it\n")).unwrap();
        assert_eq!(board.helpers, [renamed.clone(), b.clone()], "same id, same place, scrubbed");
        let before = board.helpers.clone();
        let mut refused = |was: Option<&HelperDef>, next: HelperDef, words: &str| {
            let why = board.save_helper(was, next).unwrap_err();
            assert!(why.contains(words), "{why}");
        };
        refused(Some(&a), def("1", "Review", "x"), "changed meanwhile");
        refused(Some(&def("9", "Gone", "x")), def("9", "Gone", "y"), "is gone");
        refused(Some(&b), def("3", "Docs", "x"), "keeps its id");
        refused(Some(&b), def("2", "CHECKER", "x"), "already a helper called CHECKER");
        refused(Some(&b), def("2", "Docs", " \n"), "needs a prompt");
        refused(None, def("3", "docs", "x"), "already a helper called docs");
        refused(None, def("3", &"n".repeat(17), "x"), "at most 16");
        refused(None, def("2", "Other", "x"), "has its id");
        assert_eq!(board.helpers, before, "a refusal changes nothing");
        let new = def("3", "Tests", "run\nthem");
        board.save_helper(None, new.clone()).unwrap();
        board.save_helper(None, new.clone()).unwrap();
        assert_eq!(board.helpers, [renamed.clone(), b.clone(), new], "a repeated new one is one");
        assert!(board.delete_helper(&a).unwrap_err().contains("changed meanwhile"));
        board.delete_helper(&renamed).unwrap();
        assert_eq!(board.helpers.len(), 2);
        assert!(board.helper_named("Checker").is_none());
    }

    #[test]
    fn an_entry_that_is_never_used_says_why() {
        let long = "n".repeat(17);
        let board = Board {
            helpers: vec![
                def("1", "Review", "read it"),
                def("2", "REVIEW", "shadow"),
                def("1", "Docs", "same id"),
                def("3", &long, "x"),
                def("4", "Trail ", "x"),
            ],
            ..Board::default()
        };
        let why: Vec<_> = board.helper_entries().into_iter().map(|(_, w)| w).collect();
        assert!(why[0].is_none());
        for (at, words) in [(1, "its name"), (2, "its id"), (3, "at most 16"), (4, "characters")] {
            assert!(why[at].as_deref().unwrap().contains(words), "{at}: {why:?}");
        }
    }
}
