//! The ticket page's ask field lists the agent's commands (T-1761): a `/`
//! at the start of the first line opens the list of the built-ins the agent
//! takes (`mesimon_core::askmenu`), a name typed after it narrows it, and
//! Tab or Enter writes the picked name into the field.
//!
//! Enter never sends a name the person did not type whole: on a partly
//! typed or Hebrew-layout name it completes, and only a name already in
//! the field goes. A name the list does not hold is sent as typed. Nothing
//! here is a key of its own: the field's Tab, Enter, Esc and arrows do the
//! list's work while it is open (`Ctx::ask_menu`), every other key of the
//! field does what it does without it.

use super::*;
use mesimon_core::askmenu::{self, Builtin, Choices};
use mesimon_core::board::AgentProvider;
use mesimon_core::tier::ModelChoice;

/// What the person did to the list that the field's words do not say. Each
/// is kept with the text it was done on, and lapses once the text changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct AskMenuMarks {
    /// Esc closed the list on this text.
    closed: Option<String>,
    /// `↑`/`↓` picked the row of this name on this text: kept while the
    /// field is away (`^]` and back) and the row is still listed.
    sel: Option<(String, String)>,
    /// Claude's model list was read for `/model` once this run.
    models_read: bool,
}

impl AskMenuMarks {
    /// The words changed, or the field closed: Esc's shutting and the
    /// arrows' pick were about words no longer there.
    pub(crate) fn lapse(&mut self) {
        self.closed = None;
        self.sel = None;
    }

    /// The field closed: a list Esc shut opens again with it. The pick
    /// stays with its words, for a draft `^]` kept.
    pub(crate) fn field_closed(&mut self) {
        self.closed = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The agent's commands, by the name typed so far.
    Commands,
    /// One command's values: the word typed after its name.
    Options { command: &'static str },
    /// Nothing in the list by the name typed.
    Unknown { typed: String },
}

/// What Enter does with the list open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Enter {
    /// The field already holds the picked name whole: the ask goes.
    Send,
    /// The picked name goes into the field, and nothing is sent.
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Row {
    /// As drawn: `/compact`, or a value.
    pub(crate) name: String,
    /// Characters of `name` the typed letters matched.
    pub(crate) at: Vec<usize>,
    pub(crate) hint: &'static str,
    pub(crate) about: String,
    /// It opens the agent's own screen.
    pub(crate) screen: bool,
    /// The first line once the row is taken.
    fill: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Menu {
    pub(crate) phase: Phase,
    pub(crate) rows: Vec<Row>,
    pub(crate) sel: usize,
    pub(crate) enter: Enter,
    /// Tab changes the field: the picked row is not already in it as Tab
    /// would write it. Where it would not, Tab is the field's own.
    pub(crate) tab: bool,
    /// More than one row: `↑`/`↓` move the pick. With one, they are the
    /// field's own.
    pub(crate) walks: bool,
    /// Claude's `/model`: older models are typed, not listed (T-951).
    pub(crate) older: bool,
    /// The bytes of the field a taken row replaces: the first line.
    head: usize,
}

impl Menu {
    pub(crate) fn title(&self) -> String {
        match &self.phase {
            Phase::Commands => format!("COMMANDS ∙ {}/{}", self.sel + 1, self.rows.len()),
            Phase::Options { command } => {
                format!("/{command} ∙ {}/{}", self.sel + 1, self.rows.len())
            }
            Phase::Unknown { typed } => format!("/{typed}"),
        }
    }

    /// The list's own keys, on its bottom rule.
    /// Each only where it acts.
    pub(crate) fn keys(&self) -> String {
        let enter = match self.enter {
            Enter::Send => "enter send",
            Enter::Complete => "enter complete",
        };
        [
            self.tab.then_some("tab complete"),
            Some(enter),
            self.walks.then_some("↑↓ select"),
            Some("esc close list"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ∙ ")
    }
}

/// The words of the unknown row: they name no agent (T-406).
pub(crate) const UNKNOWN_ROW: &str =
    "nothing in the list by that name ∙ enter sends it as you typed it";

/// The word under a row that opens the agent's own screen.
pub(crate) const SCREEN_MARK: &str = "its screen";

/// The command a typed name stands for: by its name, else an alias.
fn builtin(provider: AgentProvider, name: &str) -> Option<&'static Builtin> {
    let table = askmenu::builtins(provider);
    table
        .iter()
        .find(|b| b.name == name)
        .or_else(|| table.iter().find(|b| b.aliases.contains(&name)))
}

/// A command's values, each with its words.
fn values(b: &Builtin, models: Option<&[ModelChoice]>) -> Vec<(String, String)> {
    match b.choices {
        Choices::None => Vec::new(),
        Choices::Fixed(v) => v.iter().map(|v| (v.to_string(), String::new())).collect(),
        // The picker's own list, `default` first (the tier page's ring).
        Choices::Models => std::iter::once(("default".into(), "the agent's own default".into()))
            .chain(models.unwrap_or_default().iter().map(|m| {
                let words = [m.name.as_str(), m.about.as_str()]
                    .into_iter()
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ∙ ");
                (m.model.clone(), words)
            }))
            .collect(),
    }
}

/// The list the field's words open, or `None`: pure, for the keys, the
/// footer and the frame to read alike. `text` and `cursor` are the field's;
/// the list opens while the first line is a `/` and a name, or a command
/// with values, one space and the value being typed, and the cursor is in
/// that line.
pub(crate) fn menu_of(
    text: &str,
    cursor: usize,
    provider: AgentProvider,
    models: Option<&[ModelChoice]>,
    marks: &AskMenuMarks,
) -> Option<Menu> {
    let head = text.find('\n').unwrap_or(text.len());
    let line = &text[..head];
    let rest = line.strip_prefix('/')?;
    if cursor > head || marks.closed.as_deref() == Some(text) {
        return None;
    }
    let picked = marks.sel.as_ref().filter(|(on, _)| on == text).map(|(_, name)| name.as_str());
    let pick =
        |rows: &[Row]| picked.and_then(|n| rows.iter().position(|r| r.name == n)).unwrap_or(0);
    match rest.find(char::is_whitespace) {
        None => {
            let table = askmenu::builtins(provider);
            let names: Vec<(&str, &[&str])> = table.iter().map(|b| (b.name, b.aliases)).collect();
            let mut found = askmenu::find(rest, &names);
            if found.is_empty() {
                return Some(Menu {
                    phase: Phase::Unknown { typed: rest.to_string() },
                    rows: Vec::new(),
                    sel: 0,
                    enter: Enter::Send,
                    tab: false,
                    walks: false,
                    older: false,
                    head,
                });
            }
            // The name or alias typed whole is the first row, wherever the
            // list's own order put it. Compared as typed: a Hebrew-layout
            // name is never one.
            let exact = builtin(provider, rest);
            if let Some(i) =
                found.iter().position(|f| exact.is_some_and(|b| b.name == table[f.index].name))
            {
                let row = found.remove(i);
                found.insert(0, row);
            }
            let rows: Vec<Row> = found
                .into_iter()
                .map(|f| {
                    let b = &table[f.index];
                    let takes = !b.hint.is_empty() || b.choices != Choices::None;
                    Row {
                        name: format!("/{}", b.name),
                        at: f.at.iter().map(|i| i + 1).collect(),
                        hint: b.hint,
                        about: b.about.to_string(),
                        screen: b.screen,
                        fill: format!("/{}{}", b.name, if takes { " " } else { "" }),
                    }
                })
                .collect();
            let sel = pick(&rows);
            // Enter sends a name or alias the field holds whole, on its own
            // row, and that takes no value from the list; a command with
            // values opens them.
            let whole = exact.is_some_and(|b| rows[sel].name[1..] == *b.name);
            let opens = exact.is_some_and(|b| b.choices != Choices::None);
            let enter = if whole && !opens { Enter::Send } else { Enter::Complete };
            let tab = rows[sel].fill != line;
            let walks = rows.len() > 1;
            Some(Menu { phase: Phase::Commands, rows, sel, enter, tab, walks, older: false, head })
        }
        Some(space) => {
            let (name, after) = rest.split_at(space);
            let value = after.strip_prefix(' ')?;
            if value.contains(char::is_whitespace) || cursor < 1 + space + 1 {
                return None;
            }
            let b = askmenu::builtins(provider).iter().find(|b| b.name == name)?;
            let all = values(b, models);
            let names: Vec<(&str, &[&str])> =
                all.iter().map(|(v, _)| (v.as_str(), &[][..])).collect();
            let found = askmenu::find(value, &names);
            if found.is_empty() {
                return None;
            }
            let rows: Vec<Row> = found
                .into_iter()
                .map(|f| {
                    let (v, words) = &all[f.index];
                    Row {
                        name: v.clone(),
                        at: f.at,
                        hint: "",
                        about: words.clone(),
                        screen: false,
                        fill: format!("/{} {v}", b.name),
                    }
                })
                .collect();
            let sel = pick(&rows);
            let enter = if rows[sel].name == value { Enter::Send } else { Enter::Complete };
            let older = b.choices == Choices::Models;
            let tab = rows[sel].fill != line;
            let walks = rows.len() > 1;
            let phase = Phase::Options { command: b.name };
            Some(Menu { phase, rows, sel, enter, tab, walks, older, head })
        }
    }
}

/// The command's own hint, dim after the cursor, once its name and a space
/// are typed and nothing after them: what the agent takes next.
pub(crate) fn hint_of(text: &str, cursor: usize, provider: AgentProvider) -> Option<&'static str> {
    let name = text.strip_prefix('/')?.strip_suffix(' ')?;
    if cursor != text.len() || name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }
    builtin(provider, name).map(|b| b.hint).filter(|h| !h.is_empty())
}

/// Does sending `text` open the agent's own screen?
pub(crate) fn opens_screen(text: &str, provider: AgentProvider) -> bool {
    let line = text.split('\n').next().unwrap_or_default();
    let Some(rest) = line.trim_end().strip_prefix('/') else { return false };
    let name = rest.split(char::is_whitespace).next().unwrap_or_default();
    builtin(provider, name).is_some_and(|b| b.screen)
}

impl App {
    /// The field the list may open on: the ticket page's own ask to one
    /// ticket, not plan feedback, not a walk through earlier asks. The
    /// board's field, a column's ask, the room and every other field are
    /// never the list's. The agent is the one the staged `^r` tier starts,
    /// else the seat's.
    pub(crate) fn ask_menu_field(&self) -> Option<(ulid::Ulid, AgentProvider, &EditBuffer)> {
        if !matches!(self.screen, Screen::Ticket { .. }) {
            return None;
        }
        let Mode::Input {
            purpose:
                InputPurpose::Prompt {
                    target: AskTarget::Ticket(t),
                    review: None,
                    walk: None,
                    tier,
                    ..
                },
            buffer,
        } = &self.mode
        else {
            return None;
        };
        Some((*t, self.ask_provider(*t, tier.as_deref()), buffer))
    }

    /// The agent an ask to this ticket goes to: the staged `^r` tier's,
    /// else the seat's.
    fn ask_provider(&self, ticket: ulid::Ulid, tier: Option<&str>) -> AgentProvider {
        let book = self.tiers();
        tier.and_then(|id| book.get(id))
            .map(|t| t.provider)
            .unwrap_or_else(|| book.seat_provider(ticket))
    }

    /// The list open on the field now, if any.
    pub(crate) fn ask_menu(&self) -> Option<Menu> {
        let (_, provider, buffer) = self.ask_menu_field()?;
        let models = self.tier_models.of(provider);
        menu_of(buffer.as_str(), buffer.cursor(), provider, models, &self.ask_menu_marks)
    }

    /// The dim hint after the cursor, where the list is shut.
    pub(crate) fn ask_hint(&self) -> Option<&'static str> {
        let (_, provider, buffer) = self.ask_menu_field()?;
        if self.ask_menu().is_some() {
            return None;
        }
        hint_of(buffer.as_str(), buffer.cursor(), provider)
    }

    /// The list's half of the field's keys: `↑`/`↓` pick a row, Tab takes
    /// it, Esc shuts the list and keeps the words, and Enter takes the row
    /// unless the field already holds it whole. `true` when the key was the
    /// list's; any other key goes on to the field.
    pub(super) fn key_ask_menu(&mut self, code: KeyCode, mods: KeyModifiers) -> bool {
        let Some(menu) = self.ask_menu() else { return false };
        let Some((_, _, buffer)) = self.ask_menu_field() else { return false };
        let text = buffer.as_str().to_string();
        if menu.walks && mods.is_empty() && matches!(code, KeyCode::Up | KeyCode::Down) {
            let n = menu.rows.len();
            let sel =
                if code == KeyCode::Down { (menu.sel + 1) % n } else { (menu.sel + n - 1) % n };
            self.ask_menu_marks.sel = Some((text, menu.rows[sel].name.clone()));
            return true;
        }
        let key = crate::keys::to_key_text(code, mods);
        match self.text_verb(Scope::Input, key) {
            Some(Verb::Cancel) => {
                self.ask_menu_marks.closed = Some(text);
                true
            }
            Some(Verb::Describe) if menu.tab => {
                self.take_ask_row(&menu);
                true
            }
            Some(Verb::Save)
                if key == Some(keymap::Key::Enter) && menu.enter == Enter::Complete =>
            {
                self.take_ask_row(&menu);
                true
            }
            _ => false,
        }
    }

    fn take_ask_row(&mut self, menu: &Menu) {
        let Some(row) = menu.rows.get(menu.sel) else { return };
        if let Mode::Input { buffer, .. } = &mut self.mode {
            buffer.replace_head(menu.head, &row.fill);
        }
        self.read_ask_models();
    }

    /// Claude's `/model` lists the models its own picker does, read the
    /// way the tier page reads them, once a run, when the field first
    /// reaches the values.
    pub(super) fn read_ask_models(&mut self) {
        if self.ask_menu_marks.models_read {
            return;
        }
        let Some((_, provider, buffer)) = self.ask_menu_field() else { return };
        let Some(rest) = buffer.as_str().strip_prefix('/') else { return };
        let name = rest.split(' ').next().unwrap_or_default();
        if rest.contains(' ')
            && builtin(provider, name).is_some_and(|b| b.choices == Choices::Models)
            && self.tier_models.of(provider).is_none()
        {
            self.ask_menu_marks.models_read = true;
            self.reload_tier_models();
        }
    }

    /// An ask about to go that opens the agent's own screen: the session
    /// whose pane takes the keyboard once the daemon says the words were
    /// sent (`Response::Ok`). Only the ticket page's own ask, sent now, to
    /// the agent seated in the pane: a `^r` tier on another provider sends
    /// it to an agent not yet started, and a queued one waits for the
    /// turn, its screen with it.
    pub(super) fn ask_screen_session(
        &self,
        purpose: &InputPurpose,
        text: &str,
    ) -> Option<uuid::Uuid> {
        let InputPurpose::Prompt {
            target: AskTarget::Ticket(ticket),
            review: None,
            walk: None,
            queued: false,
            tier,
            ..
        } = purpose
        else {
            return None;
        };
        if !matches!(self.screen, Screen::Ticket { ticket: page, .. } if page == *ticket) {
            return None;
        }
        let provider = self.ask_provider(*ticket, tier.as_deref());
        if provider != self.tiers().seat_provider(*ticket) || !opens_screen(text, provider) {
            return None;
        }
        self.board.pane_target(*ticket)?;
        self.board.live_agent(*ticket).map(|s| s.id)
    }

    /// The pane that took the command takes the keyboard, the page's own
    /// focus: the screen it opened is used there, and `^5` comes back. Only
    /// onto the page it was sent from, at rest (`page_at_rest`), with the
    /// same agent in the seat: the reply comes late, and whatever the person
    /// opened or started typing meanwhile keeps the keyboard.
    pub(crate) fn focus_agent_screen(&mut self, ticket: ulid::Ulid, sid: uuid::Uuid) -> Result<()> {
        let here = matches!(self.screen, Screen::Ticket { ticket: page, .. } if page == ticket);
        if !here
            || !self.page_at_rest()
            || self.board.pane_target(ticket).is_none()
            || self.board.live_agent(ticket).map(|s| s.id) != Some(sid)
        {
            return Ok(());
        }
        self.focus_session(sid)
    }

    /// The ticket page with nothing over it and nothing armed: its own keys'
    /// scope, so no dialog, sheet, chord, tag picker or field (`scope`), and
    /// none of what the scope does not say: help, a text field, an undo or
    /// shell close waiting for its second press, Remote Control's dialogs,
    /// a focus already on its way.
    pub(crate) fn page_at_rest(&self) -> bool {
        matches!(self.screen, Screen::Ticket { .. })
            && self.mode == Mode::Normal
            && self.scope() == Scope::Ticket
            && !self.help
            && !self.text_field()
            && self.undo_armed.is_none()
            && self.shell_close_armed.is_none()
            && self.adopt_armed.is_none()
            && !self.mesophon_dialog
            && !self.key_dialog
            && self.focus_ask.is_none()
            && self.pending_attach.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: AgentProvider = AgentProvider::ClaudeCode;

    fn open(text: &str, p: AgentProvider) -> Option<Menu> {
        menu_of(text, text.len(), p, None, &AskMenuMarks::default())
    }

    #[test]
    fn a_partly_typed_name_completes_and_a_whole_one_sends() {
        let m = open("/cl", CLAUDE).expect("the list");
        assert_eq!(m.rows[0].name, "/clear");
        assert_eq!(m.enter, Enter::Complete);
        assert_eq!(m.rows[0].fill, "/clear ", "a hint, so a space for it");
        let m = open("/clear", CLAUDE).expect("the list");
        assert_eq!(m.enter, Enter::Send);
        // A command with values opens them rather than going bare.
        assert_eq!(open("/effort", CLAUDE).unwrap().enter, Enter::Complete);
        // Picked away from the name typed, Enter takes the pick.
        let second = open("/c", CLAUDE).unwrap().rows[1].name.clone();
        let marks = AskMenuMarks { sel: Some(("/c".into(), second)), ..Default::default() };
        let m = menu_of("/c", 2, CLAUDE, None, &marks).unwrap();
        assert_eq!(m.sel, 1);
        assert_eq!(m.enter, Enter::Complete);
    }

    /// B2 of the review: an alias typed whole is its command's row, first,
    /// and Enter sends it as typed; `/stats` once completed to
    /// `/list-agents`, whose name only holds its letters in order.
    #[test]
    fn an_alias_typed_whole_is_the_first_row_and_sends() {
        for alias in ["/stats", "/cost"] {
            let m = open(alias, CLAUDE).expect("the list");
            assert_eq!(m.rows[0].name, "/usage", "{alias}: {:?}", m.rows);
            assert_eq!(m.enter, Enter::Send, "{alias} goes as typed");
        }
        // Picked away from it, Enter takes the pick.
        let m = open("/stats", CLAUDE).unwrap();
        let other = m.rows.iter().find(|r| r.name != "/usage").expect("more rows").name.clone();
        let marks = AskMenuMarks { sel: Some(("/stats".into(), other)), ..Default::default() };
        assert_eq!(menu_of("/stats", 6, CLAUDE, None, &marks).unwrap().enter, Enter::Complete);
        // A partly typed alias still completes.
        let m = open("/stat", CLAUDE).unwrap();
        assert_eq!(m.rows[0].name, "/usage", "an alias prefix over a scattered name");
        assert_eq!(m.enter, Enter::Complete);
    }

    /// Each key is offered where it acts (the verifier's walk of
    /// `981be549`): Tab not on a name the field already holds as Tab would
    /// write it, `↑↓` not on a list of one.
    #[test]
    fn the_list_offers_only_the_keys_that_act() {
        let m = open("/co", CLAUDE).unwrap();
        assert!(m.tab && m.walks);
        assert_eq!(m.keys(), "tab complete ∙ enter complete ∙ ↑↓ select ∙ esc close list");
        let m = open("/context", CLAUDE).unwrap();
        assert!(!m.tab, "the field holds /context as Tab writes it");
        assert!(!m.keys().contains("tab"), "{}", m.keys());
        assert_eq!(open("/clear", CLAUDE).unwrap().tab, true, "Tab adds the hint's space");
        let one = open("/security-review", CLAUDE).unwrap();
        assert_eq!(one.rows.len(), 1);
        assert!(!one.walks && !one.keys().contains('↑'), "{}", one.keys());
        assert!(!open("/effort high", CLAUDE).unwrap().tab);
    }

    #[test]
    fn the_list_opens_only_on_a_first_line_name_under_the_cursor() {
        assert!(open("compact", CLAUDE).is_none());
        assert!(open(" /compact", CLAUDE).is_none());
        assert!(open("/compact now", CLAUDE).is_none(), "words after a name without values");
        assert!(menu_of("/co\nmore", 7, CLAUDE, None, &Default::default()).is_none());
        assert!(menu_of("/co\nmore", 2, CLAUDE, None, &Default::default()).is_some());
        let shut = AskMenuMarks { closed: Some("/co".into()), ..Default::default() };
        assert!(menu_of("/co", 3, CLAUDE, None, &shut).is_none(), "esc shut it on these words");
        assert!(menu_of("/com", 4, CLAUDE, None, &shut).is_some(), "a new letter opens it");
    }

    #[test]
    fn values_list_under_their_command() {
        let m = open("/effort ", CLAUDE).expect("its values");
        assert_eq!(m.phase, Phase::Options { command: "effort" });
        assert_eq!(m.rows[0].name, "low");
        assert_eq!(m.enter, Enter::Complete);
        let m = open("/effort hi", CLAUDE).unwrap();
        assert_eq!(m.rows[0].fill, "/effort high");
        assert_eq!(open("/effort high", CLAUDE).unwrap().enter, Enter::Send);
        assert!(open("/effort nope", CLAUDE).is_none(), "a value the list lacks is the person's");
        assert!(open("/effort high now", CLAUDE).is_none());
        // `/model`: `default`, then the picker's own models; older ones typed.
        let models = vec![ModelChoice {
            model: "opus".into(),
            name: "Opus 5.5".into(),
            about: "For complex work".into(),
            levels: Vec::new(),
        }];
        let m = menu_of("/model ", 7, CLAUDE, Some(&models), &Default::default()).unwrap();
        let names: Vec<_> = m.rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["default", "opus"]);
        assert_eq!(m.rows[1].about, "Opus 5.5 ∙ For complex work");
        assert!(m.older);
        // Codex's `/model` is its own screen: no values.
        assert!(open("/model ", AgentProvider::Codex).is_none());
    }

    /// R6: the row for a name the list lacks names no agent (T-406).
    #[test]
    fn the_unknown_row_names_no_agent() {
        for p in [CLAUDE, AgentProvider::Codex, AgentProvider::Agy] {
            let m = open("/frobnicate", p).expect("the unknown row");
            assert_eq!(m.phase, Phase::Unknown { typed: "frobnicate".into() });
            assert_eq!(m.enter, Enter::Send);
            for words in [UNKNOWN_ROW.to_string(), m.title(), m.keys()] {
                let lower = words.to_lowercase();
                for name in ["claude", "codex", "agy", "gemini"] {
                    assert!(!lower.contains(name), "{words:?} names {name}");
                }
            }
        }
    }

    #[test]
    fn a_hint_follows_a_name_and_its_space() {
        assert_eq!(
            hint_of("/compact ", 9, CLAUDE),
            Some("<optional custom summarization instructions>")
        );
        assert_eq!(hint_of("/compact", 8, CLAUDE), None);
        assert_eq!(hint_of("/compact x", 10, CLAUDE), None);
        assert_eq!(hint_of("/context ", 9, CLAUDE), None, "no hint, nothing drawn");
    }

    #[test]
    fn screens_are_read_off_the_first_word() {
        assert!(opens_screen("/review", AgentProvider::Codex));
        assert!(opens_screen("/mcp\n", AgentProvider::Agy));
        assert!(!opens_screen("/compact", AgentProvider::Codex));
        assert!(!opens_screen("please /review", AgentProvider::Codex));
    }
}
