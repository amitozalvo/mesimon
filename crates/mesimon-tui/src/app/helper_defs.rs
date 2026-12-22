//! Settings › Helpers (T-2039): the board's helper definitions as a list, one
//! helper's page (name, prompt, delete), and the note editor on a prompt.
//!
//! Every edit is one command against the entry as this client last read it
//! (`Board::save_helper`), so an entry changed meanwhile is refused by the
//! daemon rather than written over. The prompt's room says so while it is
//! open, as a note's does.

use super::*;
use mesimon_core::helper::{HelperDef, HELPER_NAME_MAX, HELPER_TEXT_MAX_BYTES};
use mesimon_core::text::scrub_cells;

/// A name field's bytes: `HELPER_NAME_MAX` characters of any script. More
/// characters than that are refused in words at Enter.
const NAME_BYTES: usize = HELPER_NAME_MAX * 4;

/// The rows of a helper's page.
const NAME: usize = 0;
const PROMPT: usize = 1;
const DELETE: usize = 2;

/// `1 line`, `14 lines`.
fn lines_word(text: &str) -> String {
    match text.lines().count() {
        1 => "1 line".into(),
        n => format!("{n} lines"),
    }
}

/// A prompt's first words, on one row: the row's own cut ends it.
fn preview(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    scrub_cells(line.trim(), false).chars().take(200).collect()
}

/// `name` padded to the list's name column, in cells.
fn name_cell(name: &str) -> String {
    use unicode_width::UnicodeWidthStr;
    let name = scrub_cells(name, false);
    let name = crate::text::truncate(&name, HELPER_NAME_MAX);
    format!("{name}{}", " ".repeat(HELPER_NAME_MAX.saturating_sub(name.width())))
}

impl App {
    pub(super) fn fill_helper_ctx(&self, c: &mut Ctx) {
        c.helper_names = self
            .board
            .valid_helpers()
            .iter()
            .map(|h| scrub_cells(&h.name, false))
            .collect::<Vec<_>>()
            .join(" ");
        c.helpers_enter_word = match &self.mode {
            Mode::Helpers { idx, naming: None } if *idx >= self.board.helpers.len() => "new helper",
            Mode::Helpers { idx, naming: None } if self.helper_opens(*idx) => "edit",
            Mode::HelperEdit { idx: DELETE, armed: true, .. } => "confirm",
            Mode::HelperEdit { idx: DELETE, .. } => "delete",
            Mode::HelperEdit { field: None, .. } => "edit",
            _ => "",
        };
    }

    /// Whether the entry on row `idx` has a page: one is found by its id, so
    /// an entry with none, or with another's, is the file's to mend.
    fn helper_opens(&self, idx: usize) -> bool {
        let helpers = &self.board.helpers;
        helpers.get(idx).is_some_and(|h| {
            !h.id.trim().is_empty() && helpers.iter().filter(|o| o.id == h.id).count() == 1
        })
    }

    /// The list's rows: each entry of the file, then the row that makes one.
    pub(crate) fn helper_rows(&self) -> Vec<(String, String)> {
        let mut rows: Vec<(String, String)> = self
            .board
            .helper_entries()
            .into_iter()
            .map(|(h, unused)| {
                let detail = match unused {
                    Some(why) => format!("not used: {why}"),
                    None => format!(
                        "{} ∙ on a ticket's page as + {}",
                        lines_word(&h.text),
                        scrub_cells(&h.name, false)
                    ),
                };
                (format!("{}  {}", name_cell(&h.name), preview(&h.text)), detail)
            })
            .collect();
        rows.push((
            "+ new helper".into(),
            "a name, then the prompt it starts on ∙ mesimon ships none".into(),
        ));
        rows
    }

    /// The helper the page is about, as the board has it now.
    pub(crate) fn edited_helper(&self) -> Option<&HelperDef> {
        let Mode::HelperEdit { id, .. } = &self.mode else { return None };
        self.board.helpers.iter().find(|h| h.id == *id)
    }

    /// The page's rows.
    pub(crate) fn helper_page_rows(&self) -> Vec<(String, String)> {
        let (Some(h), Mode::HelperEdit { armed, .. }) = (self.edited_helper(), &self.mode) else {
            return Vec::new();
        };
        let delete =
            if *armed { "Delete helper ∙ enter again confirms" } else { "Delete helper" };
        vec![
            (
                format!("Name: {}", scrub_cells(&h.name, false)),
                "helpers already on a ticket keep the name they started with".into(),
            ),
            (
                format!("Prompt: {}", preview(&h.text)),
                format!("{} ∙ whoever starts it adds words after it", lines_word(&h.text)),
            ),
            (delete.into(), "none starts from here on ∙ those on a ticket stay".into()),
        ]
    }

    fn helper_index(&self, id: &str) -> usize {
        let helpers = &self.board.helpers;
        helpers.iter().position(|h| h.id == id).unwrap_or(helpers.len())
    }

    /// A page whose helper another client or an applied proposal removed is
    /// closed onto the list, and the list's cursor stays on a row.
    pub(super) fn settle_helper_page(&mut self) {
        let last = self.board.helpers.len();
        let gone = self.edited_helper().is_none();
        match &mut self.mode {
            Mode::HelperEdit { .. } if gone => {
                self.mode = Mode::Helpers { idx: last, naming: None };
                self.status = "that helper was deleted".into();
            }
            // The name being typed is the last row's.
            Mode::Helpers { idx, naming } => {
                *idx = if naming.is_some() { last } else { (*idx).min(last) }
            }
            _ => {}
        }
    }

    pub(super) fn step_helpers(&mut self, down: bool) {
        let rows = self.board.helpers.len() + 1;
        match &mut self.mode {
            Mode::Helpers { idx, .. } => *idx = step(*idx, rows, down),
            Mode::HelperEdit { idx, armed, .. } => {
                *idx = step(*idx, DELETE + 1, down);
                *armed = false;
            }
            _ => {}
        }
    }

    pub(super) fn helpers_back(&mut self) {
        match &self.mode {
            Mode::HelperEdit { id, .. } => {
                self.mode = Mode::Helpers { idx: self.helper_index(id), naming: None }
            }
            _ => self.return_to_settings(Verb::Helpers),
        }
    }

    /// Enter on the list or on a helper's page.
    pub(super) fn helpers_act(&mut self) -> Result<()> {
        match self.mode.clone() {
            Mode::Helpers { idx, naming: None } if idx >= self.board.helpers.len() => {
                self.mode = Mode::Helpers { idx, naming: Some(EditBuffer::new(NAME_BYTES)) };
                self.status = format!("a short name ∙ at most {HELPER_NAME_MAX} characters");
            }
            Mode::Helpers { idx, naming: None } if self.helper_opens(idx) => {
                let id = self.board.helpers[idx].id.clone();
                self.mode = Mode::HelperEdit { id, idx: NAME, field: None, armed: false };
            }
            Mode::HelperEdit { id, idx, field: None, armed } => {
                let Some(h) = self.edited_helper().cloned() else { return Ok(()) };
                match idx {
                    NAME => {
                        let field = Some(EditBuffer::from_text(h.name, NAME_BYTES));
                        self.mode = Mode::HelperEdit { id, idx, field, armed: false };
                    }
                    PROMPT => self.open_helper_prompt(h),
                    _ if !armed => {
                        self.mode = Mode::HelperEdit { id, idx, field: None, armed: true };
                    }
                    _ => {
                        let at = self.helper_index(&id);
                        let name = scrub_cells(&h.name, false);
                        match self.req(Command::DeleteHelper { helper: h }) {
                            Response::Err { message } => {
                                self.status = message;
                                self.mode = Mode::HelperEdit { id, idx, field: None, armed: false };
                            }
                            _ => {
                                self.mode = Mode::Helpers { idx: at, naming: None };
                                self.refresh()?;
                                self.status = format!("{name} deleted");
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A name being typed, for a new helper or on a page.
    pub(super) fn key_helper_field(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        let (Mode::Helpers { naming: field, .. } | Mode::HelperEdit { field, .. }) = &mut self.mode
        else {
            return Ok(());
        };
        let Some(buf) = field else { return Ok(()) };
        edit_buffer_key(buf, code, mods);
        let typed = buf.as_str().to_string();
        let ctx = self.ctx();
        let verb = crate::keys::to_key_text(code, mods)
            .and_then(|k| keymap::resolve(Scope::Input, k, &ctx));
        match verb {
            Some(Verb::Save | Verb::SaveStart) => self.commit_helper_name(&typed),
            Some(Verb::Cancel) => {
                self.close_helper_field();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn close_helper_field(&mut self) {
        if let Mode::Helpers { naming: field, .. } | Mode::HelperEdit { field, .. } = &mut self.mode
        {
            *field = None;
        }
    }

    /// A refused name leaves the field open, with why.
    fn commit_helper_name(&mut self, typed: &str) -> Result<()> {
        let was = self.edited_helper().cloned();
        if was.is_none() && typed.trim().is_empty() {
            self.close_helper_field();
            return Ok(());
        }
        let id = was.as_ref().map_or_else(|| ulid::Ulid::new().to_string(), |h| h.id.clone());
        let name = match HelperDef::checked_name(&id, typed, &self.board.helpers) {
            Ok(name) => name,
            Err(message) => {
                self.status = message;
                return Ok(());
            }
        };
        let Some(was) = was else {
            // Nothing is on the board until its prompt is written.
            self.open_helper_prompt(HelperDef { id, name, text: String::new() });
            return Ok(());
        };
        if name != was.name {
            let helper = HelperDef { name: name.clone(), ..was.clone() };
            if let Response::Err { message } =
                self.req(Command::SaveHelper { was: Some(was), helper })
            {
                self.status = message;
                return Ok(());
            }
            self.refresh()?;
            self.status = format!("renamed {name}");
        }
        self.close_helper_field();
        Ok(())
    }

    /// The note editor on a helper's prompt: a new helper's is empty.
    fn open_helper_prompt(&mut self, helper: HelperDef) {
        if helper.text.len() > HELPER_TEXT_MAX_BYTES {
            self.status = format!(
                "this prompt is {} bytes ∙ the limit is {HELPER_TEXT_MAX_BYTES} ∙ shorten it in \
                 columns.toml",
                helper.text.len()
            );
            return;
        }
        let name = scrub_cells(&helper.name, false);
        let title = EditBuffer::from_text(name, usize::MAX);
        let body = TextArea::from_text(&helper.text, HELPER_TEXT_MAX_BYTES);
        self.status.clear();
        self.mode =
            Mode::Editor(Editor::new(EditorPurpose::Helper { helper }, title, body, Field::Body));
    }

    /// What became of the prompt in the room since it was opened.
    pub(crate) fn helper_moved(&self, opened: &HelperDef) -> Option<&'static str> {
        match self.board.helpers.iter().find(|h| h.id == opened.id) {
            Some(now) if now.text != opened.text => Some("changed elsewhere ∙ saving overwrites"),
            None if !opened.text.is_empty() => Some("deleted elsewhere ∙ saving brings it back"),
            _ => None,
        }
    }

    /// Save the room's prompt under the name the helper has now. True when it
    /// saved; a refusal is said, and the words stay in the room.
    pub(super) fn write_helper_prompt(&mut self, ed: &mut Editor) -> Result<bool> {
        let EditorPurpose::Helper { helper } = &ed.purpose else { return Ok(false) };
        let was = self.board.helpers.iter().find(|h| h.id == helper.id).cloned();
        let name = was.as_ref().unwrap_or(helper).name.clone();
        let next = HelperDef { id: helper.id.clone(), name, text: ed.body.as_str().to_string() };
        let said = scrub_cells(&next.name, false);
        if let Response::Err { message } =
            self.req(Command::SaveHelper { was, helper: next.clone() })
        {
            self.status = message;
            return Ok(false);
        }
        self.refresh()?;
        // As the board keeps it, or the room would read it as another's edit.
        let kept = self.board.helpers.iter().find(|h| h.id == next.id).cloned().unwrap_or(next);
        ed.purpose = EditorPurpose::Helper { helper: kept };
        ed.saved();
        self.status = format!("{said} saved");
        Ok(true)
    }

    /// Out of the room: to the helper's page, or to the list where it was a
    /// new one's (`new`, or never saved).
    pub(super) fn leave_helper_prompt(&mut self, id: &str, new: bool) {
        self.mode = if new || !self.board.helpers.iter().any(|h| h.id == id) {
            Mode::Helpers { idx: self.helper_index(id), naming: None }
        } else {
            Mode::HelperEdit { id: id.to_string(), idx: PROMPT, field: None, armed: false }
        };
    }
}
