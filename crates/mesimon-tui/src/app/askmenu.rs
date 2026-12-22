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
//!
//! A word starting `T-` lists the board's tickets the same way (T-1822):
//! anywhere in the field, while the cursor ends it. Digits find by key,
//! letters by a title word, and the pick writes its key and a space.
//! There Enter always completes, a key typed whole as a partial one
//! (T-1835): the key and its space close the list, and the next Enter
//! sends.

use super::*;
use mesimon_core::askmenu::{self, Builtin, Choices};
use mesimon_core::board::AgentProvider;
use mesimon_core::tier::ModelChoice;

/// What the person did to the list that the field's words do not say. Each
/// is kept with the text it was done on and the word it was done at (its
/// start byte, [`word_start`]): one draft may hold a `/` command and several
/// `T-` words (T-1822), and Esc or a pick on one is not on another. It
/// lapses once the text changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct AskMenuMarks {
    /// Esc closed the list on this text, at this word.
    closed: Option<(String, usize)>,
    /// `↑`/`↓` picked the row of this name on this text, at this word: kept
    /// while the field is away (`^]` and back) and the row is still listed.
    sel: Option<(String, usize, String)>,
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

    /// Esc shut the list on these words, at this word.
    fn shut(&self, text: &str, at: usize) -> bool {
        self.closed.as_ref().is_some_and(|(on, w)| on == text && *w == at)
    }

    /// The row the arrows picked on these words, at this word.
    fn picked(&self, text: &str, at: usize) -> Option<&str> {
        self.sel.as_ref().filter(|(on, w, _)| on == text && *w == at).map(|(.., n)| n.as_str())
    }
}

/// Where the word the cursor is in or ends starts: after a space, a `(` or
/// its line's start. The marks' anchor, the same for every list.
pub(crate) fn word_start(text: &str, cursor: usize) -> usize {
    let cursor = cursor.min(text.len());
    let before = text.get(..cursor).unwrap_or_default();
    before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace() || *c == '(')
        .map_or(0, |(i, c)| i + c.len_utf8())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The agent's commands, by the name typed so far.
    Commands,
    /// One command's values: the word typed after its name.
    Options { command: &'static str },
    /// Nothing in the list by the name typed.
    Unknown { typed: String },
    /// The board's tickets, by the `T-` word the cursor ends (T-1822).
    Tickets,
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
    /// A ticket's column; empty on a command.
    pub(crate) column: String,
    /// Characters of `about` the typed letters matched: a ticket's title
    /// word.
    pub(crate) about_at: Vec<usize>,
    /// What the field's `span` becomes once the row is taken.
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
    /// The bytes of the field a taken row replaces: the first line, or
    /// the `T-` word (and the one space after it).
    span: (usize, usize),
}

impl Menu {
    pub(crate) fn title(&self) -> String {
        match &self.phase {
            Phase::Commands => format!("COMMANDS ∙ {}/{}", self.sel + 1, self.rows.len()),
            Phase::Options { command } => {
                format!("/{command} ∙ {}/{}", self.sel + 1, self.rows.len())
            }
            Phase::Unknown { typed } => format!("/{typed}"),
            Phase::Tickets => format!("TICKETS ∙ {}/{}", self.sel + 1, self.rows.len()),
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
    let at = word_start(text, cursor);
    if cursor > head || marks.shut(text, at) {
        return None;
    }
    let picked = marks.picked(text, at);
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
                    span: (0, head),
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
                        column: String::new(),
                        about_at: Vec::new(),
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
            let (phase, span) = (Phase::Commands, (0, head));
            Some(Menu { phase, rows, sel, enter, tab, walks, older: false, span })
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
                        column: String::new(),
                        about_at: Vec::new(),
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
            Some(Menu { phase, rows, sel, enter, tab, walks, older, span: (0, head) })
        }
    }
}

/// One ticket the `T-` list may offer: a live one, the page's own left
/// out by the caller. Archived tickets are never listed (T-1833): search
/// covers them. Its words are a person's or an agent's, so they are drawn
/// as [`Listed::of`] scrubs them.
#[derive(Debug, Clone)]
pub(crate) struct Listed<'a> {
    pub(crate) key: &'a str,
    pub(crate) title: String,
    /// The column's name, as the board draws it (uppercase).
    pub(crate) column: String,
}

impl<'a> Listed<'a> {
    /// A board ticket as the list shows it: the title and the column
    /// scrubbed to one line (`scrub_cells`), the column uppercase, as
    /// `App::ticket_tip` draws them.
    pub(crate) fn of(t: &'a mesimon_core::board::Ticket) -> Self {
        #[cfg(test)]
        LISTED.with(|n| n.set(n.get() + 1));
        let clean = |s: &str| crate::text::one_line(&mesimon_core::text::scrub_cells(s, false));
        Listed {
            key: &t.short_key,
            title: clean(&t.title),
            column: clean(&t.column).to_uppercase(),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many tickets [`Listed::of`] has read on this thread: the work a
    /// key and a frame cost (T-1833).
    pub(crate) static LISTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a `T-` word asks the list for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyQuery {
    /// Keys whose number starts with these digits (none: every ticket).
    Digits(String),
    /// Tickets with a title word that starts with these letters, lowercased.
    Words(Vec<char>),
}

/// The word the cursor ends, on its line: from after a space, a `(` or the
/// line's start, up to the cursor, where no letter, digit or `-` follows.
/// Its start byte and its text.
fn word_at(text: &str, cursor: usize) -> Option<(usize, &str)> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    if text[cursor..].chars().next().is_some_and(|c| c.is_alphanumeric() || c == '-') {
        return None;
    }
    let start = word_start(text, cursor);
    Some((start, &text[start..cursor]))
}

/// A `T-` word's query: `T-` or `t-` with digits or a title word, or the
/// Hebrew layout's `א-` (the T key) with at least one digit. `א-` and
/// Hebrew letters is Hebrew writing, and asks for nothing.
fn key_query(word: &str) -> Option<KeyQuery> {
    let digits = |q: &str| q.chars().all(|c| c.is_ascii_digit());
    if let Some(q) = word.strip_prefix("T-").or_else(|| word.strip_prefix("t-")) {
        if digits(q) {
            return Some(KeyQuery::Digits(q.to_string()));
        }
        if q.chars().next().is_some_and(char::is_alphabetic) {
            return Some(KeyQuery::Words(q.chars().flat_map(char::to_lowercase).collect()));
        }
        return None;
    }
    let q = word.strip_prefix("א-")?;
    (!q.is_empty() && digits(q)).then(|| KeyQuery::Digits(q.to_string()))
}

/// Where a title word starts with `q`: the graphemes matched, counted as
/// the list draws them (`ui::askmenu`'s `marked`), so an accent or a flag
/// before the word moves nothing.
fn title_word(title: &str, q: &[char]) -> Option<Vec<usize>> {
    use unicode_segmentation::UnicodeSegmentation;
    let lower: Vec<String> = title.graphemes(true).map(str::to_lowercase).collect();
    (0..lower.len()).find_map(|i| {
        if i > 0 && lower[i - 1].chars().any(char::is_alphanumeric) {
            return None;
        }
        let mut got: Vec<char> = Vec::with_capacity(q.len());
        let mut end = i;
        while got.len() < q.len() && end < lower.len() {
            got.extend(lower[end].chars());
            end += 1;
        }
        got.starts_with(q).then(|| (i..end).collect())
    })
}

/// The cursor ends a `T-` word: the ticket list may open. Checked before
/// any ticket is read, so plain words cost nothing (T-1833).
pub(crate) fn asks_tickets(text: &str, cursor: usize) -> bool {
    word_at(text, cursor).and_then(|(_, word)| key_query(word)).is_some()
}

/// The ticket list the field's words open, or `None`: pure, as [`menu_of`].
/// It opens on a `T-` word the cursor ends, anywhere in the field, while
/// some ticket answers it: a key typed whole first, then newest first. Taking a row writes its key
/// and one space; Enter always takes it, a key typed whole too (T-1835).
/// The space closes the list, so the next Enter sends.
pub(crate) fn ticket_menu_of(
    text: &str,
    cursor: usize,
    tickets: &[Listed],
    marks: &AskMenuMarks,
) -> Option<Menu> {
    let (start, word) = word_at(text, cursor)?;
    if marks.shut(text, start) {
        return None;
    }
    let query = key_query(word)?;
    let number = |key: &str| key.strip_prefix("T-").and_then(|d| d.parse::<u64>().ok());
    let mut found: Vec<(bool, std::cmp::Reverse<u64>, Row)> = tickets
        .iter()
        .filter_map(|t| {
            let n = number(t.key)?;
            let digits = &t.key[2..];
            let (at, about_at, exact) = match &query {
                KeyQuery::Digits(q) => {
                    if !digits.starts_with(q.as_str()) {
                        return None;
                    }
                    ((2..2 + q.len()).collect(), Vec::new(), !q.is_empty() && digits == q)
                }
                KeyQuery::Words(q) => (Vec::new(), title_word(&t.title, q)?, false),
            };
            let row = Row {
                name: t.key.to_string(),
                at,
                hint: "",
                about: t.title.clone(),
                screen: false,
                column: t.column.clone(),
                about_at,
                fill: format!("{} ", t.key),
            };
            Some((!exact, std::cmp::Reverse(n), row))
        })
        .collect();
    if found.is_empty() {
        return None;
    }
    found.sort_by_key(|f| (f.0, f.1));
    let rows: Vec<Row> = found.into_iter().map(|(.., row)| row).collect();
    let picked = marks.picked(text, start);
    let sel = picked.and_then(|n| rows.iter().position(|r| r.name == n)).unwrap_or(0);
    let enter = Enter::Complete;
    // The one space after the word is the fill's own: never two.
    let end = cursor + usize::from(text[cursor..].starts_with(' '));
    let tab = text[start..end] != rows[sel].fill;
    let walks = rows.len() > 1;
    Some(Menu {
        phase: Phase::Tickets,
        rows,
        sel,
        enter,
        tab,
        walks,
        older: false,
        span: (start, end),
    })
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
            purpose: InputPurpose::Prompt { target, review: None, walk: None, tier, .. },
            buffer,
        } = &self.mode
        else {
            return None;
        };
        let ticket = target.ticket()?;
        Some((ticket, self.ask_provider(target, ticket, tier.as_deref()), buffer))
    }

    /// The agent an ask to this ticket goes to: the staged `^r` tier's,
    /// else the seat's.
    fn ask_provider(
        &self,
        target: &AskTarget,
        ticket: ulid::Ulid,
        tier: Option<&str>,
    ) -> AgentProvider {
        let book = self.tiers();
        let own = match target {
            AskTarget::Session(seat, id, _) if !seat.is_primary() => {
                self.board.session(*id).and_then(|s| s.kind.provider())
            }
            AskTarget::Offer { tier, .. } => book.get(tier).map(|t| t.provider),
            _ => None,
        };
        tier.and_then(|id| book.get(id))
            .map(|t| t.provider)
            .or(own)
            .unwrap_or_else(|| book.seat_provider(ticket))
    }

    /// The list open on the field now, if any: the agent's commands, else
    /// the board's live tickets by a `T-` word. No ticket is read unless
    /// the cursor ends one, and an archived one the board holds (a page
    /// open on it) is never listed (T-1833).
    pub(crate) fn ask_menu(&self) -> Option<Menu> {
        let (ticket, provider, buffer) = self.ask_menu_field()?;
        let models = self.tier_models.of(provider);
        let (text, cursor) = (buffer.as_str(), buffer.cursor());
        menu_of(text, cursor, provider, models, &self.ask_menu_marks).or_else(|| {
            if !asks_tickets(text, cursor) {
                return None;
            }
            let listed: Vec<Listed> = self
                .board
                .tickets
                .iter()
                .filter(|t| t.id != ticket && !t.is_archived())
                .map(Listed::of)
                .collect();
            ticket_menu_of(text, cursor, &listed, &self.ask_menu_marks)
        })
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
        let at = word_start(&text, buffer.cursor());
        if menu.walks && mods.is_empty() && matches!(code, KeyCode::Up | KeyCode::Down) {
            let n = menu.rows.len();
            let sel =
                if code == KeyCode::Down { (menu.sel + 1) % n } else { (menu.sel + n - 1) % n };
            self.ask_menu_marks.sel = Some((text, at, menu.rows[sel].name.clone()));
            return true;
        }
        let key = crate::keys::to_key_text(code, mods);
        match self.text_verb(Scope::Input, key) {
            Some(Verb::Cancel) => {
                self.ask_menu_marks.closed = Some((text, at));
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
            buffer.replace_span(menu.span.0, menu.span.1, &row.fill);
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
        let marks = AskMenuMarks { sel: Some(("/c".into(), 0, second)), ..Default::default() };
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
        let marks = AskMenuMarks { sel: Some(("/stats".into(), 0, other)), ..Default::default() };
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
        assert!(open("/clear", CLAUDE).unwrap().tab, "Tab adds the hint's space");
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
        let shut = AskMenuMarks { closed: Some(("/co".into(), 0)), ..Default::default() };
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

    // ------------------------------------------------ `T-` keys (T-1822)

    /// The approved frames' board, live tickets only: the caller leaves
    /// archived ones out (T-1833).
    const BOARD: [(&str, &str, &str); 9] = [
        ("T-1688", "Fix the auth redirect loop", "DONE"),
        ("T-1701", "Fix the card's age after a move", "DONE"),
        ("T-1712", "Expire superseded Claude command receipts", "BACKLOG"),
        ("T-1703", "Standing seat history survives a restart", "DONE"),
        ("T-1730", "Keep linked boards from publishing at cursor zero", "TODO"),
        ("T-1744", "Settle Claude maintenance asks", "REVIEW"),
        ("T-1761", "The ticket page's ask field lists the agent's commands", "MERGED"),
        ("T-1787", "Codex reviewer loses its thread when the worktree goes", "DONE"),
        ("T-1795", "Resume a prompted Codex reviewer after its worktree is reclaimed", "MERGED"),
    ];

    fn board() -> Vec<Listed<'static>> {
        BOARD
            .iter()
            .map(|&(key, title, column)| Listed { key, title: title.into(), column: column.into() })
            .collect()
    }

    fn keys_at(text: &str, cursor: usize) -> Option<Menu> {
        ticket_menu_of(text, cursor, &board(), &AskMenuMarks::default())
    }

    fn keys(text: &str) -> Option<Menu> {
        keys_at(text, text.len())
    }

    fn names(m: &Menu) -> Vec<&str> {
        m.rows.iter().map(|r| r.name.as_str()).collect()
    }

    /// Newest first; a key typed whole above them all.
    #[test]
    fn keys_list_newest_first() {
        let m = keys("look at T-17").expect("the list");
        assert_eq!(m.phase, Phase::Tickets);
        assert_eq!(
            names(&m),
            ["T-1795", "T-1787", "T-1761", "T-1744", "T-1730", "T-1712", "T-1703", "T-1701"]
        );
        assert_eq!(m.title(), "TICKETS ∙ 1/8");
        assert_eq!(m.rows[6].column, "DONE");
        assert_eq!(m.rows[0].column, "MERGED");
        assert_eq!(m.rows[0].at, vec![2, 3], "the typed digits raised");
        assert_eq!(names(&keys("T-").unwrap())[..2], ["T-1795", "T-1787"]);
        assert_eq!(keys("T-").unwrap().rows.len(), 9);
        assert_eq!(names(&keys("T-1703").unwrap()), ["T-1703"], "typed whole");
        // An exact key outranks newer ones: T-17 typed whole.
        let mut board = board();
        board.push(Listed { key: "T-17", title: "Old".into(), column: "DONE".into() });
        let m = ticket_menu_of("T-17", 4, &board, &AskMenuMarks::default()).unwrap();
        assert_eq!(m.rows[0].name, "T-17");
        assert_eq!(m.enter, Enter::Complete);
    }

    /// The word the cursor ends, anywhere: after a space, a `(` or a line's
    /// start, on any line, with no letter, digit or `-` after the cursor.
    #[test]
    fn a_key_word_starts_after_a_space_a_paren_or_a_line() {
        assert!(keys("T-17").is_some(), "the field's start");
        assert!(keys("see (T-17").is_some(), "after a paren");
        assert!(keys("first line\nT-17").is_some(), "a later line's start");
        assert!(keys("/loop 5m check T-17").is_some(), "after a command's words");
        assert!(keys("t-17").is_some(), "lowercase too");
        assert!(keys("aT-17").is_none(), "inside a word");
        assert!(keys("x-T-17").is_none());
        assert!(keys("look at T").is_none(), "T alone");
        // The cursor must end the word.
        assert!(keys_at("T-17 now", 4).is_some(), "a space after it");
        assert!(keys_at("T-17, now", 4).is_some(), "a comma after it");
        assert!(keys_at("T-175", 4).is_none(), "a digit after the cursor");
        assert!(keys_at("T-17 now", 8).is_none(), "the cursor in another word");
        // Completion takes the word and the one space after it.
        let m = keys_at("see T-17 now", 8).unwrap();
        assert_eq!(m.span, (4, 9));
        assert_eq!(m.rows[0].fill, "T-1795 ");
    }

    /// Letters after `T-` find a title word; with no match there is no
    /// list, so `T-shirt` stays the person's.
    #[test]
    fn title_words_find_and_t_shirt_opens_nothing() {
        assert!(keys("buy a T-shirt").is_none(), "no title word starts with shirt");
        let m = keys("T-codex").expect("two titles hold Codex");
        assert_eq!(names(&m), ["T-1795", "T-1787"]);
        assert_eq!(m.rows[1].about_at, vec![0, 1, 2, 3, 4], "the title word raised");
        assert!(m.rows[0].at.is_empty());
        assert_eq!(m.enter, Enter::Complete);
        assert_eq!(names(&keys("T-AGE").unwrap()), ["T-1761", "T-1701"], "agent's, age");
        assert!(keys("T-gent").is_none(), "a word's start only");
        assert!(keys("T-99999").is_none(), "a key the board lacks");
        assert!(keys("T-17a").is_none());
    }

    /// A title word is found in graphemes, as `marked` raises them: an
    /// accent before the word moves nothing (Carbon's HOLD, finding 2).
    #[test]
    fn a_title_word_is_raised_in_graphemes() {
        let board =
            [Listed { key: "T-2", title: "Cafe\u{301} crash".into(), column: "TODO".into() }];
        let m = ticket_menu_of("T-crash", 7, &board, &AskMenuMarks::default()).unwrap();
        assert_eq!(m.rows[0].about_at, vec![5, 6, 7, 8, 9], "crash is graphemes 5..10");
    }

    /// Esc and the arrows belong to the word they were pressed on: another
    /// word in the same draft keeps its own list (finding 3).
    #[test]
    fn marks_belong_to_their_word() {
        let text = "see T-17 and T-170";
        let shut = AskMenuMarks { closed: Some((text.into(), 13)), ..Default::default() };
        assert!(ticket_menu_of(text, 18, &board(), &shut).is_none(), "shut where Esc was");
        assert!(ticket_menu_of(text, 8, &board(), &shut).is_some(), "the other word's list");
        let text = "see T-17 and T-17";
        let picked =
            AskMenuMarks { sel: Some((text.into(), 13, "T-1761".into())), ..Default::default() };
        let there = ticket_menu_of(text, 17, &board(), &picked).unwrap();
        assert_eq!(there.rows[there.sel].name, "T-1761");
        let here = ticket_menu_of(text, 8, &board(), &picked).unwrap();
        assert_eq!(here.sel, 0, "the pick stays on its word");
        assert_eq!(word_start("/co\nand T-", 3), 0);
        assert_eq!(word_start("/co\nand T-", 10), 8);
        assert_eq!(word_start("/co", 2), 0, "inside a word: its start");
    }

    /// Enter never sends while the list is open: a partly typed key and a
    /// whole one alike complete (T-1835).
    #[test]
    fn enter_completes_a_partial_key_and_a_whole_one() {
        assert_eq!(keys("T-17").unwrap().enter, Enter::Complete);
        assert_eq!(keys("T-176").unwrap().enter, Enter::Complete);
        let whole = keys("T-1761").unwrap();
        assert_eq!(whole.enter, Enter::Complete, "a whole key completes too");
        assert_eq!(whole.keys(), "tab complete ∙ enter complete ∙ esc close list");
        assert!(whole.tab, "Tab adds the space");
        let spaced = keys_at("T-1761 now", 6).unwrap();
        assert_eq!(spaced.enter, Enter::Complete, "a space after it: the cursor steps over it");
        assert_eq!(spaced.span, (0, 7));
        assert_eq!(keys("t-1761").unwrap().enter, Enter::Complete, "as typed: t- is not the key");
        // Picked away from the key typed, Enter takes the pick.
        let marks =
            AskMenuMarks { sel: Some(("T-17".into(), 0, "T-1761".into())), ..Default::default() };
        let m = ticket_menu_of("T-17", 4, &board(), &marks).unwrap();
        assert_eq!(m.rows[m.sel].name, "T-1761");
        assert_eq!(m.enter, Enter::Complete);
        // Esc shut it on these words.
        let shut = AskMenuMarks { closed: Some(("T-17".into(), 0)), ..Default::default() };
        assert!(ticket_menu_of("T-17", 4, &board(), &shut).is_none());
        assert!(ticket_menu_of("T-176", 5, &board(), &shut).is_some(), "a new digit opens it");
    }

    /// The Hebrew layout: `א-` and digits is `T-` and digits, never sent
    /// as typed; `א-` with Hebrew letters is Hebrew writing.
    #[test]
    fn the_hebrew_layout_finds_keys_by_digits_alone() {
        let m = keys("א-1761").expect("the T key's letter");
        assert_eq!(names(&m), ["T-1761"]);
        assert_eq!(m.enter, Enter::Complete, "a mapped key is written first");
        assert_eq!(m.rows[0].fill, "T-1761 ");
        assert_eq!(keys("ראה א-17").unwrap().rows.len(), 8);
        assert!(keys("א-").is_none(), "no digit yet");
        assert!(keys("א-בית").is_none(), "Hebrew writing");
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
}
