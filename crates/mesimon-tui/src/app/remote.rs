//! Remote Control (T-2071): one mode, one page at a time, each asking one
//! thing. The first page is the two choices, a phone or an assistant, until
//! something is connected; then it is what is connected and the board's own
//! switches. Picking a choice is the consent: it turns Remote Control on for
//! this board, after the sign-in where this Mac has none.
//!
//! A page is derived whole from the daemon's word and the mode at every
//! frame (`remote_view`): its lines, which of them the cursor may stand on
//! and the word Enter wears there. The cursor is a row's identity, never its
//! number, so a row that comes or goes under it moves nothing onto it. Some
//! pages follow each other by themselves (`remote_tick`): the sign-in to
//! what was picked, the QR to the phone it brought, the code to the three
//! words, the words to the assistant's page. Only a page that is waiting for
//! that moves, and an Enter already on its way when it does acts on nothing.

use super::*;
use mesimon_core::assistant::{self, Offer, Row, Stage, Switch, Switches};
use mesimon_core::mesophon::{LocalAction, RemoteAwake};
use mesimon_core::text::scrub_cells;
use unicode_width::UnicodeWidthStr;

use crate::text::truncate;

/// How long after a page opened by itself an Enter is one already on its way.
const ON_ITS_WAY_MS: u64 = 500;
/// How often a page that waits on the daemon asks it again.
const LOOK_MS: u64 = 1_000;
/// A code just asked for is not asked for again before this: a snapshot
/// from before it may still land.
const MINT_AGAIN_MS: u64 = 5_000;
/// The inner cells of the page at its full width.
pub(crate) const PAGE_W: u16 = 74;
/// Its inner rows.
pub(crate) const PAGE_ROWS: u16 = 20;
/// The cells a board's or an assistant's name may take in a sentence.
const NAME_CELLS: usize = 24;
/// The three words' letters.
const PIN_LETTERS: usize = 3 * assistant::WORD_LEN;
/// The words and the blanks between them, in the plain field.
const WORDS_MAX_BYTES: usize = 96;
/// Where a connector is added, by its maker's own page.
const CLAUDE_CONNECTORS: &str = "https://claude.ai/customize/connectors";
const CHATGPT_HOME: &str = "https://chatgpt.com/";

/// Whose steps the code page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Claude,
    ChatGpt,
}

impl Who {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Who::Claude => "Claude",
            Who::ChatGpt => "ChatGPT",
        }
    }
}

/// Where the mode was opened from, and what its last Esc goes back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteFrom {
    Menu,
    /// The header's `remote` chip.
    Header,
    /// The sharing dialog's row, where board sharing is on.
    Teams,
}

/// What was picked before the sign-in, and goes on after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Phone,
    Assistant,
}

/// Why a code page opened in place of the three words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    OutOfTime(String),
    WrongWords(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    /// The two choices, or what is connected.
    Home,
    Account(Option<Next>),
    Phone,
    Qr,
    /// A phone that just paired, by grant.
    Paired(String),
    /// Picked an assistant, and whether this Mac knows one is not known yet.
    Joining,
    Code(Option<Ended>),
    /// A waiting assistant's three words, by grant.
    Words(String),
    /// One press for an assistant this Mac already connected.
    Attach(Offer),
    /// More than one of those.
    Offers,
    Phones,
    Assistants,
    /// One assistant's switches; `fresh` right after it was connected.
    Access {
        grant: String,
        fresh: bool,
    },
}

/// A line the cursor stands on, by what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteRow {
    SetUpPhone,
    ConnectAssistant,
    Phones,
    Assistants,
    Shelf,
    Awake,
    Disable,
    Name,
    Relay,
    Key,
    SignIn,
    GetKey,
    NewKey,
    SignOut,
    ShowQr,
    CopyLink,
    CopyCode,
    Done,
    Retry,
    Address,
    AssistCode,
    Offer(String),
    TurnOn,
    Draft(Switch),
    WithCode,
    Device(String),
    Grant(String),
    Allow(Switch),
    TryIt,
    Disconnect,
}

/// The mode's own state.
#[derive(Debug, Clone, PartialEq)]
pub struct Remote {
    pub page: Page,
    /// The pages Esc goes back through.
    stack: Vec<Page>,
    pub cursor: Option<RemoteRow>,
    /// Where the cursor's row stood, for the day it is gone.
    at: usize,
    /// The first of two presses was made on the cursor's row.
    pub armed: bool,
    /// The field the cursor's row is, while it is one.
    pub(crate) field: Option<EditBuffer>,
    /// The three words' letters, where they fill the fifteen places.
    pub(crate) pin: Option<String>,
    pub why: bool,
    who: Who,
    /// The name of the assistant whose words are typed, kept for the page
    /// that says it is gone.
    named: String,
    /// What an assistant turned on with one press starts with.
    draft: Switches,
    /// The connection those switches are for: another offer starts from its
    /// own.
    draft_for: String,
    /// The one press was made on this page, or was out as it opened: only
    /// then is a refusal this page's to say. One from an earlier visit may
    /// be over, and pressing again asks.
    pressed: bool,
    /// What the last press was refused with.
    pub message: Option<String>,
    /// The grants there were when the page began to wait for a new one.
    known: Vec<String>,
    /// When the page opened by itself, by the app's clock.
    opened: Option<u64>,
    minted: Option<u64>,
    looked: Option<u64>,
    /// The row the cursor was on is gone: the next Enter is not this one's.
    displaced: bool,
    from: RemoteFrom,
    /// The page as the last tick had it.
    last: Option<RemoteView>,
}

/// The register of a run of words on a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ink {
    Strong,
    Base,
    Dim1,
    Dim2,
    /// The one saturated colour: the `!` of an assistant that waits for the
    /// person, and nothing else here.
    Attn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Body {
    Words(Vec<(String, Ink)>),
    /// The row's field, after its lead.
    Field(&'static str),
    /// The three words' fifteen places.
    Pin,
}

/// One line of a page: words at the left, a value at the right edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteLine {
    pub row: Option<RemoteRow>,
    pub indent: usize,
    pub body: Body,
    pub value: String,
    pub value_ink: Ink,
    /// The key a click on the line presses.
    pub press: Option<Key>,
    /// The sentence of the line above goes on here.
    pub flows: bool,
}

impl RemoteLine {
    fn blank() -> Self {
        Self::text(0, Ink::Dim1, "")
    }

    fn text(indent: usize, ink: Ink, words: impl Into<String>) -> Self {
        Self {
            row: None,
            indent,
            body: Body::Words(vec![(words.into(), ink)]),
            value: String::new(),
            value_ink: Ink::Dim2,
            press: None,
            flows: false,
        }
    }

    /// A choice: a label, and what it reads now.
    fn row(row: RemoteRow, label: impl Into<String>, value: impl Into<String>) -> Self {
        Self { row: Some(row), value: value.into(), ..Self::text(3, Ink::Base, label) }
    }

    /// The second line of `row`, under its label.
    fn under(row: RemoteRow, words: impl Into<String>) -> Self {
        Self { row: Some(row), ..Self::text(3, Ink::Dim2, words) }
    }

    fn value(mut self, ink: Ink, words: impl Into<String>) -> Self {
        (self.value, self.value_ink) = (words.into(), ink);
        self
    }

    fn press(mut self, key: Key) -> Self {
        self.press = Some(key);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Picture {
    /// The pairing link as a QR, at the page's right.
    Qr(String),
    /// A resting shin, at the page's left.
    Shin,
}

/// A page as it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteView {
    pub title: String,
    /// The lines from the page's second row down.
    pub lines: Vec<RemoteLine>,
    /// The lines on its last rows.
    pub foot: Vec<RemoteLine>,
    pub picture: Option<Picture>,
}

impl RemoteView {
    fn new(title: impl Into<String>) -> Self {
        Self { title: title.into(), lines: Vec::new(), foot: Vec::new(), picture: None }
    }

    fn head(&mut self, words: impl Into<String>) {
        self.lines.push(RemoteLine::text(2, Ink::Strong, words));
    }

    fn gap(&mut self, rows: usize) {
        self.lines.extend((0..rows).map(|_| RemoteLine::blank()));
    }

    fn push(&mut self, line: RemoteLine) {
        self.lines.push(line);
    }

    fn say(&mut self, indent: usize, ink: Ink, words: &str) {
        self.lines.extend(wrapped(indent, ink, words));
    }

    fn foot(&mut self, words: &str) {
        self.foot.extend(wrapped(2, Ink::Dim2, words));
    }

    /// The rows the cursor may stand on, in order.
    pub(crate) fn rows(&self) -> Vec<RemoteRow> {
        let mut rows: Vec<RemoteRow> = Vec::new();
        for row in self.lines.iter().filter_map(|l| l.row.as_ref()) {
            if rows.last() != Some(row) {
                rows.push(row.clone());
            }
        }
        rows
    }
}

/// `words` over as many lines as the page's width asks for.
fn wrapped(indent: usize, ink: Ink, words: &str) -> Vec<RemoteLine> {
    let width = PAGE_W as usize - indent - 1;
    crate::peek::wrap(words, width, 4)
        .into_iter()
        .enumerate()
        .map(|(i, line)| RemoteLine { flows: i > 0, ..RemoteLine::text(indent, ink, line) })
        .collect()
}

fn on(on: bool) -> &'static str {
    if on {
        "● on"
    } else {
        "○ off"
    }
}

/// A switch's row, its value a step quieter while it is off.
fn switch_line(row: RemoteRow, label: impl Into<String>, is_on: bool) -> RemoteLine {
    RemoteLine::row(row, label, "").value(if is_on { Ink::Base } else { Ink::Dim2 }, on(is_on))
}

fn switch_words(switch: Switch) -> &'static str {
    match switch {
        Switch::Notes => "Notes, descriptions and latest lines",
        Switch::Offline => "Offline copy while this Mac is away",
        Switch::Starts => "Starting agents",
        Switch::Crown => "Words to the crown",
        Switch::Hands => "Answers to the crown's raised hands",
    }
}

/// What a switch lets happen, where its name leaves that out.
fn switch_foot(switch: Switch, name: &str) -> String {
    match switch {
        Switch::Notes => String::new(),
        Switch::Offline => "The relay keeps a sealed copy for 7 days.".into(),
        Switch::Starts => {
            format!("{name} starts agents without asking you, three at once at most.")
        }
        Switch::Crown => {
            format!("{name}'s words reach the crown, and its replies go back to {name}.")
        }
        Switch::Hands => {
            format!("{name} answers the crown for you. Your own answer comes first.")
        }
    }
}

/// `a`, `a and b`, `a, b and c`; `none` past `cells`.
fn joined(names: &[String], cells: usize) -> Option<String> {
    let names: Vec<String> =
        names.iter().map(|n| truncate(&scrub_cells(n, false), NAME_CELLS)).collect();
    let line = match names.as_slice() {
        [] => return None,
        [one] => one.clone(),
        [most @ .., last] => format!("{} and {last}", most.join(", ")),
    };
    (line.width() <= cells).then_some(line)
}

/// The boards an assistant is on, in a sentence.
fn boards_words(names: &[String]) -> String {
    joined(names, 40).unwrap_or_else(|| match names.len() {
        0 => "another board".into(),
        n => format!("{n} boards"),
    })
}

/// Minutes to `until`, as the page counts them down.
fn left(until: Option<u64>, now: u64) -> Option<String> {
    let ms = until?.saturating_sub(now);
    Some(format!("{} min left", ms.div_ceil(60_000).max(1)))
}

/// The three words out of a paste: letters in any case, whatever stands
/// between them, and only when they are exactly the fifteen there are
/// places for.
pub(crate) fn pasted_words(text: &str) -> Option<String> {
    let mut letters = String::new();
    for c in text.trim().chars() {
        if c.is_ascii_alphabetic() {
            letters.push(c.to_ascii_lowercase());
        } else if !(c.is_whitespace() || matches!(c, '-' | ',' | '.')) {
            return None;
        }
    }
    (letters.len() == PIN_LETTERS).then_some(letters)
}

/// The letters as the daemon hears them: three words.
fn spaced(pin: &str) -> String {
    let chars: Vec<char> = pin.chars().collect();
    let words: Vec<String> =
        chars.chunks(assistant::WORD_LEN).map(|w| w.iter().collect()).collect();
    words.join(" ")
}

impl Remote {
    pub(crate) fn at(page: Page, from: RemoteFrom) -> Self {
        Self {
            page,
            stack: Vec::new(),
            cursor: None,
            at: 0,
            armed: false,
            field: None,
            pin: None,
            why: false,
            who: Who::Claude,
            named: String::new(),
            draft: Switches::AT_CONNECT,
            draft_for: String::new(),
            pressed: false,
            message: None,
            known: Vec::new(),
            opened: None,
            minted: None,
            looked: None,
            displaced: false,
            from,
            last: None,
        }
    }

    /// Whether keys are letters here.
    pub(crate) fn typing(&self) -> bool {
        self.field.is_some() || self.pin.is_some()
    }
}

impl App {
    pub(crate) fn remote(&self) -> Option<&Remote> {
        match &self.mode {
            Mode::Remote(r) => Some(r),
            _ => None,
        }
    }

    fn remote_mut(&mut self) -> Option<&mut Remote> {
        match &mut self.mode {
            Mode::Remote(r) => Some(r),
            _ => None,
        }
    }

    // ---- opening, moving between pages, leaving -----------------------------

    /// Remote Control, on its first page. What this Mac's other boards hold
    /// is read now: no broadcast reads another board's file (T-2072).
    pub(crate) fn open_remote(&mut self, from: RemoteFrom) {
        self.mode = Mode::Remote(Box::new(Remote::at(Page::Home, from)));
        self.remote_look();
        self.remote_show(Page::Home);
    }

    /// The daemon's own word, asked for: an older daemon answers the same
    /// with less in it.
    fn remote_look(&mut self) {
        let now = (self.now)();
        if let Some(r) = self.remote_mut() {
            r.looked = Some(now);
        }
        if let Response::Mesophon { info } =
            self.req(Command::Mesophon { action: LocalAction::Status })
        {
            self.set_control(info);
        }
    }

    /// `page` in place of the one up, with nothing of the last one's.
    fn remote_show(&mut self, page: Page) {
        let grants = self.remote_grants(&page);
        // A waiting assistant's words fill the places only where each is as
        // long as they are drawn.
        let words = match &page {
            Page::Words(grant) => {
                Some(self.assistant(grant).map(|a| (a.word_lens.clone(), cut(&a.name))))
            }
            _ => None,
        };
        let offered = match &page {
            Page::Attach(offer) => Some(offer.connection.clone()),
            _ => None,
        };
        let pressed = offered.is_some() && self.control.assistant_attaching == offered;
        let Some(r) = self.remote_mut() else { return };
        r.page = page;
        r.known = grants;
        r.pressed = pressed;
        if let Some(connection) = offered.filter(|c| *c != r.draft_for) {
            (r.draft, r.draft_for) = (Switches::AT_CONNECT, connection);
        }
        (r.armed, r.displaced, r.why) = (false, false, false);
        (r.message, r.opened, r.field, r.pin) = (None, None, None, None);
        match words {
            Some(waiting) => {
                let (lens, name) = waiting.unwrap_or_default();
                r.named = name;
                if assistant::word_places(&lens) {
                    r.pin = Some(String::new());
                } else {
                    r.field = Some(EditBuffer::new(WORDS_MAX_BYTES));
                }
            }
            None => {}
        }
        let first = self.remote_first();
        self.remote_land(first);
    }

    /// The same, by itself and not by a key: Esc still goes back past it,
    /// and an Enter on its way to the page before is not this one's.
    fn remote_turn(&mut self, page: Page) {
        self.remote_show(page);
        let now = (self.now)();
        if let Some(r) = self.remote_mut() {
            r.opened = Some(now);
        }
    }

    fn remote_push(&mut self, page: Page) {
        if let Some(r) = self.remote_mut() {
            let last = r.page.clone();
            r.stack.push(last);
        }
        self.remote_show(page);
    }

    /// Back at the first page, with nothing behind it.
    fn remote_home(&mut self) {
        if let Some(r) = self.remote_mut() {
            r.stack.clear();
        }
        self.remote_show(Page::Home);
    }

    /// Esc: the first of two presses taken back, the field shut, the page
    /// before, or out to what opened this.
    pub(super) fn remote_back(&mut self) {
        let Some(r) = self.remote_mut() else { return };
        if std::mem::take(&mut r.armed) {
            return;
        }
        if r.field.is_some() && r.cursor == Some(RemoteRow::NewKey) {
            r.field = None;
            return;
        }
        let paired = matches!(r.page, Page::Paired(_));
        let from = r.from;
        match r.stack.pop() {
            Some(page) if !paired => {
                let was = r.page.clone();
                self.remote_show(page);
                self.remote_return(&was);
            }
            _ => match from {
                RemoteFrom::Header => self.mode = Mode::Normal,
                RemoteFrom::Menu => {
                    self.mode = Mode::Menu { idx: self.menu_row(Verb::Sharing) };
                }
                RemoteFrom::Teams => {
                    let idx = self
                        .sharing_rows()
                        .iter()
                        .position(|row| *row == SharingRow::RemoteControl)
                        .unwrap_or(0);
                    self.mode = Mode::Sharing { idx, editing: None, armed: false };
                }
            },
        }
    }

    /// The cursor on the row that opened the page just left.
    fn remote_return(&mut self, was: &Page) {
        let wanted: Vec<RemoteRow> = match was {
            Page::Phone | Page::Phones => vec![RemoteRow::Phones, RemoteRow::SetUpPhone],
            Page::Account(Some(Next::Phone)) => vec![RemoteRow::SetUpPhone],
            Page::Joining | Page::Code(_) | Page::Attach(_) | Page::Offers => {
                vec![RemoteRow::WithCode, RemoteRow::Assistants, RemoteRow::ConnectAssistant]
            }
            Page::Account(Some(Next::Assistant)) | Page::Assistants => {
                vec![RemoteRow::Assistants, RemoteRow::ConnectAssistant]
            }
            Page::Access { grant, .. } | Page::Words(grant) => {
                vec![RemoteRow::Grant(grant.clone()), RemoteRow::Assistants]
            }
            _ => Vec::new(),
        };
        let rows = self.remote_view().rows();
        if let Some(row) = wanted.into_iter().find(|w| rows.contains(w)) {
            self.remote_land(Some(row));
        }
    }

    /// The grants a page waits for a new one of.
    fn remote_grants(&self, page: &Page) -> Vec<String> {
        match page {
            Page::Qr => self.control.devices.iter().map(|d| d.grant.clone()).collect(),
            _ => self.control.assistants.iter().map(|a| a.grant.clone()).collect(),
        }
    }

    /// Where the cursor starts on the page that is up.
    fn remote_first(&self) -> Option<RemoteRow> {
        let r = self.remote()?;
        let rows = self.remote_view().rows();
        let want = match &r.page {
            Page::Home if self.remote_waiting().is_some() => Some(RemoteRow::Assistants),
            Page::Home if self.remote_known_here().is_some() => Some(RemoteRow::ConnectAssistant),
            // What is missing is where the typing starts.
            Page::Account(_) if self.team_signed_in() => Some(RemoteRow::NewKey),
            Page::Account(_) if self.team_name_draft.is_empty() => Some(RemoteRow::Name),
            Page::Account(_) if self.team_relay_draft.is_empty() => Some(RemoteRow::Relay),
            Page::Account(_) => Some(RemoteRow::Key),
            // Never on a switch: an Enter too many changes nothing.
            Page::Access { .. } => Some(RemoteRow::TryIt),
            _ => None,
        };
        want.filter(|w| rows.contains(w)).or_else(|| match &r.page {
            Page::Account(_) if rows.contains(&RemoteRow::SignIn) => Some(RemoteRow::SignIn),
            _ => rows.first().cloned(),
        })
    }

    /// The cursor onto `row`, its field open where it is one.
    fn remote_land(&mut self, row: Option<RemoteRow>) {
        let at = row
            .as_ref()
            .and_then(|row| self.remote_view().rows().iter().position(|r| r == row))
            .unwrap_or(0);
        let field = match &row {
            Some(RemoteRow::Name) => Some((self.team_name_draft.clone(), TEAM_FIELD_MAX_BYTES)),
            Some(RemoteRow::Relay) => Some((self.team_relay_draft.clone(), TEAM_FIELD_MAX_BYTES)),
            Some(RemoteRow::Key) => Some((self.team_code_draft.clone(), ACCESS_CODE_MAX_BYTES)),
            _ => None,
        };
        let Some(r) = self.remote_mut() else { return };
        (r.cursor, r.at, r.armed) = (row, at, false);
        if !matches!(r.page, Page::Words(_)) {
            r.field = field.map(|(text, limit)| EditBuffer::from_text(text, limit));
        }
    }

    // ---- what follows by itself ---------------------------------------------

    /// Whatever the page up was waiting for, once it is there. `true` when
    /// something on it changed.
    pub(crate) fn remote_tick(&mut self) -> bool {
        let Some(r) = self.remote() else { return false };
        let now = (self.now)();
        let page = r.page.clone();
        let (known, minted, looked) = (r.known.clone(), r.minted, r.looked);
        let failed = r.message.is_some();
        let due = |at: Option<u64>, every: u64| at.is_none_or(|t| now.saturating_sub(t) >= every);
        match &page {
            Page::Account(Some(next)) if self.team_signed_in() => self.remote_onward(*next),
            Page::Qr => {
                if let Some(d) = self.control.devices.iter().find(|d| !known.contains(&d.grant)) {
                    let grant = d.grant.clone();
                    self.remote_turn(Page::Paired(grant));
                } else if self.control.connected
                    && self.control.pairing_hold.is_none()
                    && !failed
                    && self.remote_code(now).is_none()
                    && due(minted, MINT_AGAIN_MS)
                {
                    self.remote_mint(LocalAction::Pair);
                }
            }
            Page::Joining if self.control.connected && self.remote_offers_known() => {
                self.remote_choose_assistant();
            }
            Page::Joining if !failed && due(looked, LOOK_MS) => self.remote_look(),
            // Who is connected now comes with the daemon's own word.
            Page::Phones if due(looked, 2 * LOOK_MS) => self.remote_look(),
            Page::Code(_) => {
                let new = |a: &&Row| a.stage == Stage::Waiting && !known.contains(&a.grant);
                if let Some(a) = self.control.assistants.iter().find(new) {
                    let grant = a.grant.clone();
                    self.remote_turn(Page::Words(grant));
                } else if self.control.connected
                    && self.control.assistant_hold.is_none()
                    && !failed
                    && self.remote_assist_code(now).is_none()
                    && due(minted, MINT_AGAIN_MS)
                {
                    let switches = Switches::AT_CONNECT;
                    self.remote_mint(LocalAction::AssistantPair { switches });
                }
            }
            Page::Words(grant) => match self.assistant(grant).map(|a| a.stage) {
                Some(Stage::Waiting) => {}
                Some(Stage::Active) => self.remote_connected(grant.clone()),
                None => self.remote_ended(),
            },
            Page::Attach(offer) => {
                let new = |a: &&Row| a.stage == Stage::Active && !known.contains(&a.grant);
                if self.control.assistant_attaching.is_none() {
                    if let Some(a) = self.control.assistants.iter().find(new) {
                        let grant = a.grant.clone();
                        self.remote_connected(grant);
                    }
                } else if let Some(o) =
                    self.control.assistant_offers.iter().find(|o| o.connection == offer.connection)
                {
                    let o = o.clone();
                    if let Some(r) = self.remote_mut() {
                        r.page = Page::Attach(o);
                    }
                }
            }
            // The page's own subject is gone: disconnected from elsewhere.
            Page::Access { grant, .. } if self.assistant(grant).is_none() => {
                self.remote_back();
            }
            _ => {}
        }
        self.remote_settle();
        if self.remote().is_none() {
            return true;
        }
        // A code's minutes run with nothing else happening, so what was last
        // drawn is what this is held against.
        let view = self.remote_view();
        let Some(r) = self.remote_mut() else { return true };
        let moved = r.last.as_ref() != Some(&view);
        r.last = Some(view);
        moved
    }

    /// The cursor stays on its row, not its number: rows come and go with
    /// what is connected. Where its row is gone it stands on the nearest,
    /// disarmed, and the next Enter, which may already be on its way, acts
    /// on nothing.
    fn remote_settle(&mut self) {
        let Some(r) = self.remote() else { return };
        let rows = self.remote_view().rows();
        let at = r.cursor.as_ref().and_then(|c| rows.iter().position(|row| row == c));
        match (at, rows.is_empty()) {
            (Some(at), _) => {
                if let Some(r) = self.remote_mut() {
                    r.at = at;
                }
            }
            (None, true) => {
                if let Some(r) = self.remote_mut() {
                    r.cursor = None;
                }
            }
            (None, false) => {
                let had = r.cursor.is_some();
                let row = rows[r.at.min(rows.len() - 1)].clone();
                self.remote_land(Some(row));
                let now = (self.now)();
                if let Some(r) = self.remote_mut() {
                    // The one press's own answer changes its row: that is
                    // a page that turned, not a list that moved.
                    if matches!(r.page, Page::Attach(_)) {
                        r.opened = Some(now);
                    } else {
                        r.displaced = had;
                    }
                }
            }
        }
    }

    fn remote_mint(&mut self, action: LocalAction) {
        let now = (self.now)();
        if let Some(r) = self.remote_mut() {
            r.minted = Some(now);
        }
        self.remote_action(action);
    }

    /// An action, its refusal kept for the page to say.
    fn remote_action(&mut self, action: LocalAction) -> bool {
        let refused = match self.req(Command::Mesophon { action }) {
            Response::Mesophon { info } => {
                self.set_control(info);
                self.settle_header();
                None
            }
            Response::Err { message } => Some(message),
            _ => Some("Remote Control is unavailable on this daemon".into()),
        };
        let done = refused.is_none();
        if let Some(r) = self.remote_mut() {
            r.armed = false;
            r.message = refused;
        }
        done
    }

    /// The assistant just connected, on the page it is changed on later.
    fn remote_connected(&mut self, grant: String) {
        if let Some(r) = self.remote_mut() {
            r.stack = vec![Page::Home];
        }
        self.remote_turn(Page::Access { grant, fresh: true });
    }

    /// The words' assistant is gone without them: a new code, right there.
    fn remote_ended(&mut self) {
        let Some(r) = self.remote() else { return };
        // The fifth wrong try drops it, and says so; anything else is the
        // time it had.
        let wrong = r.message.as_deref().is_some_and(|m| m.contains("disconnected"));
        let name = r.named.clone();
        let ended = if wrong { Ended::WrongWords(name) } else { Ended::OutOfTime(name) };
        if let Some(r) = self.remote_mut() {
            // Its own steps, by the name it came with.
            let gpt = r.named.to_ascii_lowercase().contains("chatgpt");
            r.who = if gpt { Who::ChatGpt } else { Who::Claude };
        }
        self.remote_turn(Page::Code(Some(ended)));
    }

    // ---- reading the daemon's word ------------------------------------------

    fn remote_offers_known(&self) -> bool {
        // A daemon from before knows what it offers once it is connected.
        self.control.assistant_offers_known.unwrap_or(true)
    }

    fn remote_waiting(&self) -> Option<&Row> {
        self.control.assistants.iter().find(|a| a.stage == Stage::Waiting)
    }

    /// The assistant this Mac already connected elsewhere, by name, or how
    /// many there are.
    fn remote_known_here(&self) -> Option<String> {
        if self.control.assistant_hold.is_some() {
            return None;
        }
        let names: Vec<&String> = if self.control.enabled {
            self.control.assistant_offers.iter().map(|o| &o.name).collect()
        } else {
            self.control.assistants_nearby.iter().collect()
        };
        match names.as_slice() {
            [] => None,
            [one] => Some(format!("{} is already connected on this Mac. One press.", cut(one))),
            _ => Some("Already connected on this Mac. One press.".into()),
        }
    }

    fn remote_code(&self, now: u64) -> Option<&str> {
        self.control
            .code
            .as_deref()
            .filter(|_| self.control.code_until_ms.is_none_or(|until| now < until))
    }

    fn remote_assist_code(&self, now: u64) -> Option<&str> {
        self.control
            .assistant_code
            .as_deref()
            .filter(|_| self.control.assistant_code_until_ms.is_none_or(|until| now < until))
    }

    /// The first page is what is connected, once something is.
    fn remote_returning(&self) -> bool {
        self.control.enabled
            && !(self.control.devices.is_empty() && self.control.assistants.is_empty())
    }

    /// The board's name as a page's sentence has it.
    fn remote_board(&self) -> String {
        cut(&self.board_name())
    }

    fn remote_relay(&self, relay: &str) -> String {
        if mesimon_core::team::is_hosted(relay) {
            "Mesimon hosted".into()
        } else if relay.is_empty() {
            "not set".into()
        } else {
            // The pin after it is for the machine.
            let host = relay.split_whitespace().next().unwrap_or("");
            truncate(&scrub_cells(host, false), 40)
        }
    }

    /// Where an assistant is told to connect: the relay's own address.
    fn remote_mcp(&self) -> String {
        format!("{}/mcp", self.control.origin.trim_end_matches('/'))
    }

    // ---- choosing -----------------------------------------------------------

    /// A choice off the first page: the sign-in where there is none, then
    /// Remote Control on for this board, then the choice itself.
    fn remote_pick(&mut self, next: Next) {
        if self.team_signed_in() {
            self.remote_onward(next);
        } else {
            self.remote_push(Page::Account(Some(next)));
        }
    }

    fn remote_onward(&mut self, next: Next) {
        // After the sign-in this page takes its place; off the first page
        // it is one further.
        if !matches!(self.remote().map(|r| &r.page), Some(Page::Account(_))) {
            if let Some(r) = self.remote_mut() {
                let last = r.page.clone();
                r.stack.push(last);
            }
        }
        let signed_in = matches!(self.remote().map(|r| &r.page), Some(Page::Account(_)));
        if !self.control.enabled && !self.remote_action(LocalAction::Enable) {
            // The refusal is the first page's to say.
            let message = self.remote().and_then(|r| r.message.clone());
            self.remote_home();
            if let Some(r) = self.remote_mut() {
                r.message = message;
            }
            return;
        }
        match next {
            Next::Phone => self.remote_show(Page::Phone),
            Next::Assistant => self.remote_choose_assistant(),
        }
        let now = (self.now)();
        if signed_in {
            if let Some(r) = self.remote_mut() {
                r.opened = Some(now);
            }
        }
    }

    /// One press where this Mac knows an assistant, a code where it does
    /// not, and neither before it can say which.
    fn remote_choose_assistant(&mut self) {
        let waited = matches!(self.remote().map(|r| &r.page), Some(Page::Joining));
        let page = if !(self.control.connected && self.remote_offers_known()) {
            Page::Joining
        } else {
            match self.control.assistant_offers.as_slice() {
                [] => Page::Code(None),
                [one] => Page::Attach(one.clone()),
                _ => Page::Offers,
            }
        };
        if waited {
            self.remote_turn(page);
        } else {
            self.remote_show(page);
        }
        self.remote_tick();
    }

    /// `x`: off for this board, while nothing is connected to it.
    pub(super) fn remote_turn_off(&mut self) {
        if self.remote_action(LocalAction::Disable) {
            let board = self.remote_board();
            self.remote_home();
            self.status = format!("Remote Control is off for {board}");
        }
    }

    pub(super) fn remote_account(&mut self) {
        self.remote_push(Page::Account(None));
    }

    pub(super) fn remote_swap(&mut self) {
        if let Some(r) = self.remote_mut() {
            r.who = match r.who {
                Who::Claude => Who::ChatGpt,
                Who::ChatGpt => Who::Claude,
            };
        }
    }

    pub(super) fn remote_why(&mut self) {
        if let Some(r) = self.remote_mut() {
            r.why = !r.why;
        }
    }

    /// ↑/↓ over the page's rows. On the three words, where there are none,
    /// ↑ copies the sentence that asks for them.
    pub(super) fn remote_step(&mut self, down: bool) {
        let Some(r) = self.remote() else { return };
        if matches!(r.page, Page::Words(_)) {
            if !down && !r.why {
                self.status = self.copy("the question", ASK_FOR_WORDS);
            }
            return;
        }
        let rows = self.remote_view().rows();
        if rows.is_empty() {
            return;
        }
        let to = step(r.at.min(rows.len() - 1), rows.len(), down);
        let row = rows[to].clone();
        self.remote_land(Some(row));
        if let Some(r) = self.remote_mut() {
            r.displaced = false;
        }
    }

    /// The cursor's place among the page's rows, as a click counts them.
    pub(super) fn remote_idx(&self) -> Option<usize> {
        let r = self.remote()?;
        self.remote_view().rows().iter().position(|row| Some(row) == r.cursor.as_ref())
    }

    /// Enter: the row under the cursor.
    pub(super) fn remote_act(&mut self) -> Result<()> {
        let now = (self.now)();
        let Some(r) = self.remote_mut() else { return Ok(()) };
        if r.opened.is_some_and(|at| now.saturating_sub(at) < ON_ITS_WAY_MS) {
            return Ok(());
        }
        if std::mem::take(&mut r.displaced) {
            self.status = "the list changed under the cursor ∙ enter again acts on this row".into();
            return Ok(());
        }
        if let Page::Words(grant) = &r.page {
            let grant = grant.clone();
            self.remote_confirm(grant);
            return Ok(());
        }
        let (Some(row), armed) = (r.cursor.clone(), r.armed) else { return Ok(()) };
        if self.remote_enter_word().is_empty() {
            return Ok(());
        }
        let two_press = matches!(
            row,
            RemoteRow::Disable | RemoteRow::SignOut | RemoteRow::Device(_) | RemoteRow::Disconnect
        );
        if two_press && !armed {
            if let Some(r) = self.remote_mut() {
                (r.armed, r.message) = (true, None);
            }
            return Ok(());
        }
        match row {
            RemoteRow::SetUpPhone => self.remote_pick(Next::Phone),
            RemoteRow::ConnectAssistant => self.remote_pick(Next::Assistant),
            RemoteRow::Phones if self.control.devices.is_empty() => self.remote_pick(Next::Phone),
            RemoteRow::Phones => self.remote_push(Page::Phones),
            RemoteRow::Assistants if self.control.assistants.is_empty() => {
                self.remote_pick(Next::Assistant)
            }
            RemoteRow::Assistants => self.remote_push(Page::Assistants),
            RemoteRow::Shelf => {
                let on = self.control.shelf != Some(true);
                self.remote_action(LocalAction::Shelf { on });
            }
            RemoteRow::Awake => {
                let ctx = self.ctx();
                self.dispatch(Verb::KeepAwakeRemote, Key::Enter, Scope::Remote, &ctx)?;
            }
            RemoteRow::Disable => self.remote_turn_off(),
            RemoteRow::Name | RemoteRow::Relay => self.remote_step(true),
            RemoteRow::Key | RemoteRow::SignIn => {
                if self.team_name_draft.trim().is_empty() {
                    self.remote_land(Some(RemoteRow::Name));
                } else if self.team_relay_draft.trim().is_empty() {
                    self.remote_land(Some(RemoteRow::Relay));
                } else {
                    self.team_name_draft = self.team_name_draft.trim().to_string();
                    self.team_relay_draft = self.team_relay_draft.trim().to_string();
                    self.team_code_draft = self.team_code_draft.trim().to_string();
                    self.team_sign_in()?;
                }
            }
            RemoteRow::NewKey => {
                let sent = self.remote_mut().and_then(|r| r.field.take());
                match sent.map(|buf| mesimon_core::text::scrub_text(buf.as_str().trim())) {
                    None => {
                        if let Some(r) = self.remote_mut() {
                            r.field = Some(EditBuffer::new(ACCESS_CODE_MAX_BYTES));
                        }
                    }
                    Some(code) if code.is_empty() => {}
                    Some(code) => self.send(Command::RedeemCode { code })?,
                }
            }
            RemoteRow::GetKey => {
                let url = mesimon_core::team::CHECKOUT_URL;
                if self.opener.is_some() {
                    self.open_outside(url.into());
                } else {
                    self.status = self.copy("license page", url);
                }
            }
            RemoteRow::SignOut => {
                self.remote_home();
                self.send(Command::TeamSignOut)?;
            }
            RemoteRow::ShowQr => {
                self.remote_push(Page::Qr);
                self.remote_tick();
            }
            RemoteRow::CopyLink => {
                let link = self.remote_link(now).unwrap_or_default();
                self.status = self.copy("link", &link);
            }
            RemoteRow::CopyCode => {
                let code = self.remote_code(now).unwrap_or_default().to_string();
                self.status = self.copy("code", &code);
            }
            RemoteRow::Done => self.remote_home(),
            RemoteRow::Retry => {
                if let Some(r) = self.remote_mut() {
                    (r.message, r.minted, r.looked) = (None, None, None);
                }
                self.remote_tick();
            }
            RemoteRow::Address => {
                let copied = self.copy("address", &self.remote_mcp());
                let who = self.remote().map_or(Who::Claude, |r| r.who);
                if self.opener.is_some() {
                    self.open_outside(
                        match who {
                            Who::Claude => CLAUDE_CONNECTORS,
                            Who::ChatGpt => CHATGPT_HOME,
                        }
                        .into(),
                    );
                    self.status = format!("{copied} ∙ {}", self.status);
                } else {
                    self.status = copied;
                }
            }
            RemoteRow::AssistCode => {
                let code = self.remote_assist_code(now).unwrap_or_default().to_string();
                self.status = self.copy("code", &code);
            }
            RemoteRow::Offer(connection) => {
                let offer =
                    self.control.assistant_offers.iter().find(|o| o.connection == connection);
                if let Some(offer) = offer.cloned() {
                    self.remote_push(Page::Attach(offer));
                }
            }
            RemoteRow::TurnOn => self.remote_attach(),
            RemoteRow::Draft(switch) => {
                if let Some(r) = self.remote_mut() {
                    let to = !r.draft.get(switch);
                    r.draft.set(switch, to);
                }
            }
            RemoteRow::WithCode => {
                self.remote_push(Page::Code(None));
                self.remote_tick();
            }
            RemoteRow::Device(grant) => {
                self.remote_action(LocalAction::Revoke { grant });
                self.remote_settle();
                if let Some(r) = self.remote_mut() {
                    r.displaced = false;
                }
            }
            RemoteRow::Grant(grant) => {
                let waits = self.assistant(&grant).is_some_and(|a| a.stage == Stage::Waiting);
                self.remote_push(if waits {
                    Page::Words(grant)
                } else {
                    Page::Access { grant, fresh: false }
                });
            }
            RemoteRow::Allow(switch) => {
                if let Some(a) = self.remote_subject() {
                    let (grant, on) = (a.grant.clone(), !a.switches.get(switch));
                    self.remote_action(LocalAction::AssistantSwitch { grant, switch, on });
                }
            }
            RemoteRow::TryIt => {
                let ask = format!("What needs me on {}?", self.board_name());
                self.status = self.copy("the question", &ask);
            }
            RemoteRow::Disconnect => {
                if let Some(grant) = self.remote_subject().map(|a| a.grant.clone()) {
                    let name = self.remote_subject().map(|a| cut(&a.name)).unwrap_or_default();
                    if self.remote_action(LocalAction::AssistantRevoke { grant }) {
                        let board = self.remote_board();
                        self.remote_back();
                        self.status = format!("{name} is disconnected from {board}");
                    }
                }
            }
        }
        Ok(())
    }

    /// The one press (T-2072), with the switches that are on screen.
    fn remote_attach(&mut self) {
        let Some(r) = self.remote_mut() else { return };
        let Page::Attach(offer) = &r.page else { return };
        let (connection, name, switches) = (offer.connection.clone(), offer.name.clone(), r.draft);
        r.message = None;
        if self.control.assistant_attaching.is_some() {
            return;
        }
        if let Some(r) = self.remote_mut() {
            r.pressed = true;
        }
        self.remote_action(LocalAction::AssistantAttach { connection, switches });
        let refused = self.remote().and_then(|r| r.message.clone());
        if refused.as_deref().is_some_and(|m| m.ends_with("is already on this board")) {
            let held = self.control.assistants.iter().find(|a| a.name == name);
            if let Some(grant) = held.map(|a| a.grant.clone()) {
                if let Some(r) = self.remote_mut() {
                    r.stack = vec![Page::Home];
                }
                self.remote_show(Page::Access { grant, fresh: false });
                if let Some(r) = self.remote_mut() {
                    r.message = refused;
                }
                return;
            }
        }
        self.remote_tick();
    }

    /// The words as typed, and only when every place is filled: there are
    /// five tries.
    fn remote_confirm(&mut self, grant: String) {
        let Some(r) = self.remote() else { return };
        let words = match (&r.pin, &r.field) {
            (Some(pin), _) if pin.len() == PIN_LETTERS => spaced(pin),
            (None, Some(field)) if !field.as_str().trim().is_empty() => {
                mesimon_core::text::scrub_text(field.as_str().trim())
            }
            _ => return,
        };
        let tries = self.assistant(&grant).and_then(|a| a.tries_left);
        if self.remote_action(LocalAction::AssistantConfirm { grant: grant.clone(), words }) {
            self.remote_tick();
            return;
        }
        // How many tries stand is the daemon's to say.
        self.remote_look();
        let now = self.assistant(&grant).map(|a| (a.tries_left, cut(&a.name)));
        let board = self.remote_board();
        if let Some(r) = self.remote_mut() {
            if let Some(pin) = r.pin.as_mut() {
                pin.clear();
            }
            if let Some(field) = r.field.as_mut() {
                *field = EditBuffer::new(WORDS_MAX_BYTES);
            }
            if let Some((Some(left), name)) = now {
                if tries.is_some_and(|before| left < before) {
                    let tries = if left == 1 { "1 try".into() } else { format!("{left} tries") };
                    r.message =
                        Some(format!("Those aren't {name}'s words for {board}. {tries} left."));
                }
            }
        }
        self.remote_tick();
    }

    // ---- typing -------------------------------------------------------------

    /// A key while a field is up: the page's own keys first, then letters.
    pub(super) fn key_remote(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        let ctx = self.ctx();
        let key = crate::keys::to_key_text(code, mods);
        if let Some((key, verb)) =
            key.and_then(|k| Some((k, keymap::resolve(Scope::RemoteField, k, &ctx)?)))
        {
            return self.dispatch(verb, key, Scope::RemoteField, &ctx);
        }
        let word = crate::keys::word_wise(mods);
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let Some(r) = self.remote_mut() else { return Ok(()) };
        if let Some(pin) = r.pin.as_mut() {
            match crate::keys::text_code(code, mods) {
                KeyCode::Backspace if word => {
                    let to = pin.len().saturating_sub(1) / assistant::WORD_LEN;
                    pin.truncate(to * assistant::WORD_LEN);
                }
                KeyCode::Backspace => {
                    pin.pop();
                }
                KeyCode::Char('u') if ctrl => pin.clear(),
                KeyCode::Char(c)
                    if !ctrl && !word && c.is_ascii_alphabetic() && pin.len() < PIN_LETTERS =>
                {
                    pin.push(c.to_ascii_lowercase());
                    r.message = None;
                }
                _ => {}
            }
        } else if let Some(field) = r.field.as_mut() {
            edit_buffer_key(field, code, mods);
            self.remote_typed();
        }
        Ok(())
    }

    /// The sign-in's fields are the drafts themselves, so nothing typed is
    /// lost on the way to another row.
    fn remote_typed(&mut self) {
        let Some(r) = self.remote() else { return };
        let Some(text) = r.field.as_ref().map(|f| mesimon_core::text::scrub_text(f.as_str()))
        else {
            return;
        };
        match r.cursor {
            Some(RemoteRow::Name) => self.team_name_draft = text,
            Some(RemoteRow::Relay) => self.team_relay_draft = text,
            Some(RemoteRow::Key) => self.team_code_draft = text,
            _ => {}
        }
    }

    /// A paste, where a field is up. The three words are taken whole or not
    /// at all: never part of what someone copied.
    pub(super) fn remote_paste(&mut self, text: &str) -> bool {
        let Some(r) = self.remote_mut() else { return false };
        if let Some(pin) = r.pin.as_mut() {
            match pasted_words(text) {
                Some(letters) => {
                    *pin = letters;
                    r.message = None;
                }
                None => r.message = Some("Paste only the three words".into()),
            }
            return true;
        }
        let Some(field) = r.field.as_mut() else { return false };
        let trimmed = field.paste(text).trimmed;
        let limit = field.limit();
        self.remote_typed();
        if trimmed {
            self.status = format!("paste trimmed ∙ it holds at most {}", limit_words(limit));
        }
        true
    }

    // ---- the words the frame carries ----------------------------------------

    /// What the keymap reads off the page.
    pub(super) fn fill_remote_ctx(&self, ctx: &mut Ctx) {
        let Some(r) = self.remote() else { return };
        ctx.remote_enter = self.remote_enter_word();
        ctx.remote_esc = match &r.page {
            _ if r.armed => "keep",
            _ if r.field.is_some() && r.cursor == Some(RemoteRow::NewKey) => "cancel",
            Page::Home if r.from == RemoteFrom::Teams => "back",
            Page::Home | Page::Paired(_) => "close",
            Page::Words(_) => "not now",
            Page::Access { fresh: true, .. } => "done",
            _ => "back",
        };
        let turning = self.control.assistant_attaching.is_some();
        ctx.remote_short = r.armed
            || match &r.page {
                Page::Home => !self.remote_returning(),
                Page::Phone | Page::Qr | Page::Paired(_) | Page::Joining | Page::Code(_) => true,
                Page::Attach(_) => turning || self.remote_not_live(r).is_some(),
                _ => false,
            };
        ctx.remote_sides = matches!(r.page, Page::Code(None)) && r.message.is_none();
        ctx.remote_account = r.page == Page::Home && self.team_signed_in() && !r.armed;
        ctx.remote_idle = self.remote_idle();
        ctx.remote_words = matches!(r.page, Page::Words(_));
        ctx.remote_why = r.why;
    }

    /// On for this board, and nothing connected to it.
    fn remote_idle(&self) -> bool {
        self.remote().is_some_and(|r| r.page == Page::Home)
            && self.team_signed_in()
            && self.control.enabled
            && !self.remote_returning()
    }

    /// The assistant the access page is about.
    fn remote_subject(&self) -> Option<&Row> {
        match &self.remote()?.page {
            Page::Access { grant, .. } => self.assistant(grant),
            _ => None,
        }
    }

    /// The press's refusal, whichever way it came: with its answer, or from
    /// the relay after it. The relay's is said of its own connection alone.
    fn remote_refusal<'a>(&'a self, r: &'a Remote) -> Option<&'a str> {
        let Page::Attach(offer) = &r.page else { return r.message.as_deref() };
        let refused = self.control.assistant_attach_refused.as_ref();
        let here = r.pressed && refused.is_none_or(|c| *c == offer.connection);
        let relays = self.control.assistant_attach_refusal.as_deref().filter(|_| here);
        r.message.as_deref().or(relays)
    }

    /// The refusal only a new code answers.
    fn remote_not_live<'a>(&'a self, r: &'a Remote) -> Option<&'a str> {
        self.remote_refusal(r).filter(|m| m.contains("no longer live"))
    }

    fn remote_enter_word(&self) -> &'static str {
        let Some(r) = self.remote() else { return "" };
        if matches!(r.page, Page::Words(_)) {
            return "let it in";
        }
        let busy = self.team.busy.is_some();
        let turn = |on: bool| if on { "turn off" } else { "turn on" };
        let Some(row) = &r.cursor else { return "" };
        match row {
            RemoteRow::SetUpPhone | RemoteRow::ConnectAssistant | RemoteRow::Offer(_) => "choose",
            RemoteRow::Phones | RemoteRow::Assistants | RemoteRow::Grant(_) => "open",
            RemoteRow::Shelf => turn(self.control.shelf == Some(true)),
            RemoteRow::Awake => turn(self.prefs.keep_awake_remote),
            RemoteRow::Disable => "turn off",
            RemoteRow::Name | RemoteRow::Relay => "next",
            RemoteRow::Key | RemoteRow::SignIn if busy => "",
            RemoteRow::Key | RemoteRow::SignIn => "sign in",
            RemoteRow::NewKey if busy => "",
            RemoteRow::NewKey if r.field.is_some() => "save",
            RemoteRow::NewKey => "edit",
            RemoteRow::GetKey if self.opener.is_some() => "open",
            RemoteRow::GetKey => "copy",
            RemoteRow::SignOut => "sign out",
            RemoteRow::ShowQr => "show QR code",
            RemoteRow::CopyLink
            | RemoteRow::CopyCode
            | RemoteRow::Address
            | RemoteRow::AssistCode
            | RemoteRow::TryIt => "copy",
            RemoteRow::Done => "done",
            RemoteRow::Retry => "try again",
            RemoteRow::TurnOn if self.control.assistant_attaching.is_some() => "",
            RemoteRow::TurnOn if self.remote_refusal(r).is_some() => "try again",
            RemoteRow::TurnOn => "turn on",
            RemoteRow::Draft(switch) => turn(r.draft.get(*switch)),
            RemoteRow::WithCode if self.remote_not_live(r).is_some() => "connect",
            RemoteRow::WithCode => "choose",
            RemoteRow::Device(_) | RemoteRow::Disconnect => "disconnect",
            RemoteRow::Allow(switch) => {
                turn(self.remote_subject().is_some_and(|a| a.switches.get(*switch)))
            }
        }
    }

    // ---- the pages ----------------------------------------------------------

    /// The page that is up, line by line.
    pub(crate) fn remote_view(&self) -> RemoteView {
        let Some(r) = self.remote() else { return RemoteView::new("") };
        match &r.page {
            Page::Home if self.remote_returning() => self.remote_back_view(r),
            Page::Home => self.remote_first_view(r),
            Page::Account(next) => self.remote_account_view(r, *next),
            Page::Phone => self.remote_phone_view(r),
            Page::Qr => self.remote_qr_view(r),
            Page::Paired(grant) => self.remote_paired_view(grant),
            Page::Joining => self.remote_joining_view(r),
            Page::Code(ended) => self.remote_code_view(r, ended.as_ref()),
            Page::Words(grant) => self.remote_words_view(r, grant),
            Page::Attach(offer) => self.remote_attach_view(r, offer),
            Page::Offers => self.remote_offers_view(),
            Page::Phones => self.remote_phones_view(r),
            Page::Assistants => self.remote_assistants_view(),
            Page::Access { fresh, .. } => self.remote_access_view(r, *fresh),
        }
    }

    /// Who is signed in, on the first page's last line.
    fn remote_signed(&self, v: &mut RemoteView) {
        if let Some(d) = self.team.device.as_ref().filter(|d| d.registered) {
            let name = truncate(&scrub_cells(&d.display_name, false), 40);
            v.foot(&format!("Signed in as {name}"));
        }
    }

    fn remote_first_view(&self, r: &Remote) -> RemoteView {
        let mut v = RemoteView::new("REMOTE CONTROL");
        let board = self.remote_board();
        v.head(format!("Reach {board} from anywhere"));
        v.gap(2);
        let row = RemoteRow::SetUpPhone;
        v.push(RemoteLine::row(row.clone(), "Set up your phone", "›"));
        v.push(RemoteLine::under(row, "See what needs you, approve and answer."));
        v.gap(2);
        if let Some(hold) = &self.control.assistant_hold {
            v.push(RemoteLine::text(3, Ink::Dim2, "Connect an assistant"));
            // A sentence to a line, as the hold is made of them.
            for sentence in hold.split_inclusive(". ") {
                v.say(3, Ink::Dim2, sentence.trim());
            }
        } else {
            let row = RemoteRow::ConnectAssistant;
            v.push(RemoteLine::row(row.clone(), "Connect an assistant", "›"));
            v.push(RemoteLine::under(
                row,
                self.remote_known_here()
                    .unwrap_or_else(|| "Ask Claude or ChatGPT about this board.".into()),
            ));
        }
        if let Some(message) = r.message.as_deref().or(self.remote_trouble()) {
            v.gap(2);
            v.say(3, Ink::Base, message);
        }
        if self.remote_idle() {
            v.foot(&format!("On for {board}, nothing connected yet ∙ x turn off"));
            if let Some(line) = v.foot.last_mut() {
                line.press = Some(Key::Char('x'));
            }
        }
        self.remote_signed(&mut v);
        v
    }

    /// What stands in Remote Control's way here, when it is more than the
    /// relay being out of reach.
    fn remote_trouble(&self) -> Option<&str> {
        self.control.pairing_hold.as_deref().or_else(|| {
            self.control.error.as_deref().filter(|e| !e.starts_with("relay unavailable"))
        })
    }

    fn remote_back_view(&self, r: &Remote) -> RemoteView {
        let mut v = RemoteView::new("REMOTE CONTROL");
        let c = &self.control;
        let state = if c.pairing_hold.is_some() {
            "waiting"
        } else if c.connected {
            "● connected"
        } else if c.error.is_none() {
            "connecting…"
        } else {
            "can't reach the relay"
        };
        let board = self.remote_board();
        v.push(RemoteLine::text(2, Ink::Strong, board.clone()).value(Ink::Dim2, state));
        match r.message.as_deref().or(self.remote_trouble()) {
            Some(trouble) => v.say(2, Ink::Base, trouble),
            None if !c.connected && c.error.is_some() => {
                v.push(RemoteLine::text(2, Ink::Dim1, self.remote_away()));
            }
            None => v.gap(1),
        }
        v.gap(1);
        let names = |names: Vec<String>, none: &str| match names.as_slice() {
            [] => none.to_string(),
            names => {
                let line = names.join(", ");
                if line.width() <= 44 {
                    format!("{line} ›")
                } else {
                    format!("{} ›", names.len())
                }
            }
        };
        let phones = c.devices.iter().map(|d| cut(&d.name)).collect();
        v.push(RemoteLine::row(RemoteRow::Phones, "Phones", names(phones, "set up ›")));
        if let Some(hold) = &c.assistant_hold {
            v.push(RemoteLine::text(3, Ink::Dim2, "Assistants"));
            v.say(3, Ink::Dim2, hold);
        } else if let Some(waiting) = self.remote_waiting() {
            let mut line = RemoteLine::row(
                RemoteRow::Assistants,
                "",
                format!("{}: type its three words ›", cut(&waiting.name)),
            );
            line.indent = 1;
            line.body =
                Body::Words(vec![("! ".into(), Ink::Attn), ("Assistants".into(), Ink::Base)]);
            v.push(line.clone().value(Ink::Base, line.value.clone()));
        } else {
            let on = c.assistants.iter().map(|a| cut(&a.name)).collect();
            v.push(RemoteLine::row(RemoteRow::Assistants, "Assistants", names(on, "connect ›")));
        }
        v.gap(2);
        if let Some(shelf) = c.shelf {
            let label = format!("Phones see {board} while this Mac sleeps");
            v.push(switch_line(RemoteRow::Shelf, label, shelf));
        }
        if c.awake.is_some() {
            v.push(switch_line(
                RemoteRow::Awake,
                "Keep this Mac awake on power, for all boards",
                self.prefs.keep_awake_remote,
            ));
        }
        let armed = r.armed && r.cursor == Some(RemoteRow::Disable);
        v.push(RemoteLine::row(
            RemoteRow::Disable,
            format!("Turn off Remote Control for {board}"),
            if armed { AGAIN } else { "" },
        ));
        match r.cursor {
            Some(RemoteRow::Disable) if armed => {
                v.foot(&format!("Every phone and assistant here loses {board} at once."));
            }
            Some(RemoteRow::Awake) => match c.awake {
                Some(RemoteAwake::Battery) => v.foot("On battery now, so this Mac may sleep."),
                Some(RemoteAwake::PowerUnknown) => {
                    v.foot("The power source is unknown, so this Mac may sleep.")
                }
                Some(RemoteAwake::Unavailable) => v.foot(
                    "Nothing on this machine can hold it awake; mesimon doctor says what would.",
                ),
                _ => v.foot("For 15 minutes after you last used it from away."),
            },
            _ => {}
        }
        self.remote_signed(&mut v);
        v
    }

    /// What still works with the relay out of reach.
    fn remote_away(&self) -> String {
        let c = &self.control;
        let on: Vec<&Row> = c.assistants.iter().filter(|a| a.stage == Stage::Active).collect();
        let phones = match (c.devices.is_empty(), c.shelf == Some(true)) {
            (true, _) => None,
            (false, true) => Some("Phones show the last copy."),
            (false, false) => Some("Phones can't show it now."),
        };
        let assistants = match on.as_slice() {
            [] => None,
            [one] if one.switches.offline => {
                Some(format!("{} answers from its last copy.", cut(&one.name)))
            }
            [one] => Some(format!("{} gets no answers until it is back.", cut(&one.name))),
            _ => Some("Assistants without a copy wait until it is back.".into()),
        };
        [phones.map(str::to_owned), assistants].into_iter().flatten().collect::<Vec<_>>().join(" ")
    }

    fn remote_account_view(&self, r: &Remote, next: Option<Next>) -> RemoteView {
        let mut v = RemoteView::new("ACCOUNT & PLAN");
        let busy = self.team.busy.as_deref().unwrap_or("");
        let error = self.team.error.as_deref().unwrap_or("");
        let opens = if self.opener.is_some() { "open in browser" } else { "copy" };
        if let Some(d) = self.team.device.as_ref().filter(|d| d.registered) {
            v.head("Signed in on this Mac");
            v.gap(1);
            let name = truncate(&scrub_cells(&d.display_name, false), 40);
            v.push(RemoteLine::text(3, Ink::Base, "Display name").value(Ink::Dim2, name));
            let relay = self.remote_relay(&d.relay);
            v.push(RemoteLine::text(3, Ink::Base, "Relay").value(Ink::Dim2, relay));
            v.gap(1);
            let editing = r.field.is_some() && r.cursor == Some(RemoteRow::NewKey);
            let mut key = RemoteLine::row(RemoteRow::NewKey, "Enter a new license key", "");
            if editing {
                key.body = Body::Field("New license key    ");
            } else if busy == "redeeming" {
                key.value = "checking…".into();
            }
            v.push(key);
            if let Some(words) = error.strip_prefix("redeeming: ") {
                v.say(3, Ink::Base, &key_refusal(words));
            } else if self.team.granted {
                v.say(3, Ink::Dim1, "The new license key is accepted.");
            } else if self.team.lapsed {
                v.say(3, Ink::Base, "Access has lapsed. A new license key restores it.");
            }
            if mesimon_core::team::is_hosted(&d.relay) {
                v.push(RemoteLine::row(RemoteRow::GetKey, "Get a license key", opens));
            }
            v.gap(1);
            let armed = r.armed && r.cursor == Some(RemoteRow::SignOut);
            v.push(RemoteLine::row(
                RemoteRow::SignOut,
                "Sign out of this Mac",
                if armed { AGAIN } else { "" },
            ));
            if armed {
                v.foot("Phones and assistants stop reaching every board on this Mac.");
            }
            return v;
        }
        v.head("Sign in on this Mac");
        v.gap(1);
        let field = |row: RemoteRow, label: &'static str, lead: &'static str, value: String| {
            let mut line = RemoteLine::row(row.clone(), label, value);
            if r.cursor.as_ref() == Some(&row) {
                (line.body, line.value) = (Body::Field(lead), String::new());
            }
            line
        };
        let name = match self.team_name_draft.trim() {
            "" => "not set".to_string(),
            name => truncate(name, 40),
        };
        v.push(field(RemoteRow::Name, "Display name", "Display name   ", name));
        let relay = self.remote_relay(self.team_relay_draft.trim());
        v.push(field(RemoteRow::Relay, "Relay", "Relay          ", relay));
        v.gap(1);
        let signing = busy == "signing in";
        if self.sign_in_wants_key() {
            let mut key = field(
                RemoteRow::Key,
                "License key",
                "License key    ",
                if self.team_code_draft.is_empty() { "not set" } else { "set" }.into(),
            );
            if signing {
                key.body = Body::Words(vec![("Signing in…".into(), Ink::Base)]);
                key.value.clear();
            }
            v.push(key);
        } else {
            let label = if signing { "Signing in…" } else { "Sign in" };
            v.push(RemoteLine::row(RemoteRow::SignIn, label, ""));
        }
        let refused = match error.strip_prefix("signing in: ") {
            _ if signing => None,
            Some(words) => Some(key_refusal(words)),
            None if error.is_empty() => None,
            None => Some(error.to_string()),
        };
        match refused {
            Some(words) => v.say(3, Ink::Base, &words),
            None => v.gap(1),
        }
        v.gap(1);
        if mesimon_core::team::is_hosted(self.team_relay_draft.trim()) {
            v.push(RemoteLine::row(RemoteRow::GetKey, "Get a license key", opens));
        }
        if r.cursor == Some(RemoteRow::Relay) {
            v.foot("A relay of your own: its host and port, a space, then its pin.");
        }
        v.foot("The relay gets your display name and public key.");
        if next.is_some() {
            let board = self.remote_board();
            v.foot(&format!("Remote Control then turns on for {board} only."));
        }
        v
    }

    fn remote_phone_view(&self, r: &Remote) -> RemoteView {
        let mut v = RemoteView::new("SET UP YOUR PHONE");
        v.head(format!("Open {} on your phone", self.remote_board()));
        v.gap(1);
        v.push(RemoteLine::text(
            3,
            Ink::Dim1,
            "1  Scan the QR code on the next screen with your camera.",
        ));
        v.push(RemoteLine::text(3, Ink::Dim1, "2  Open the page it finds and press Connect."));
        v.gap(2);
        v.push(RemoteLine::row(RemoteRow::ShowQr, "Show the QR code", "›"));
        if let Some(message) = r.message.as_deref().or(self.remote_trouble()) {
            v.gap(1);
            v.say(3, Ink::Base, message);
        }
        v.foot("End-to-end encrypted, with a 7-day relay copy for when this Mac sleeps.");
        v
    }

    fn remote_link(&self, now: u64) -> Option<String> {
        let code = self.remote_code(now)?;
        (!self.control.origin.is_empty())
            .then(|| mesimon_core::mesophon::pair_link(&self.control.origin, code))
    }

    /// The words stand beside the picture, so none is longer than the half
    /// it leaves them.
    fn remote_qr_view(&self, r: &Remote) -> RemoteView {
        let mut v = RemoteView::new("SET UP YOUR PHONE");
        let now = (self.now)();
        let Some(link) = self.remote_link(now) else {
            v.head("Scan with your camera");
            v.gap(2);
            self.remote_wait(&mut v, r, "Making your code…");
            return v;
        };
        v.head("Scan with your camera");
        v.push(RemoteLine::text(2, Ink::Dim1, "Then press Connect on the page."));
        v.gap(2);
        v.push(RemoteLine::text(2, Ink::Base, "Waiting for your phone…"));
        v.push(RemoteLine::text(
            2,
            Ink::Dim2,
            left(self.control.code_until_ms, now).unwrap_or_default(),
        ));
        v.gap(2);
        v.push(RemoteLine::text(2, Ink::Dim2, "No camera?"));
        v.push(RemoteLine::row(RemoteRow::CopyLink, "Copy the link", ""));
        v.push(RemoteLine::row(RemoteRow::CopyCode, "Copy the code", ""));
        let code = self.remote_code(now).unwrap_or_default();
        let groups: Vec<&str> = code.split('-').collect();
        for part in groups.chunks(4) {
            v.push(RemoteLine::text(5, Ink::Dim2, truncate(&part.join("-"), 30)));
        }
        v.picture = Some(Picture::Qr(link));
        v
    }

    /// A page with nothing to show yet: what it waits for, or why it stopped.
    fn remote_wait(&self, v: &mut RemoteView, r: &Remote, making: &str) {
        let trouble = r.message.as_deref().or(self.remote_trouble());
        if let Some(message) = trouble {
            v.say(2, Ink::Base, message);
            v.gap(1);
            v.push(RemoteLine::row(RemoteRow::Retry, "Try again", ""));
        } else if self.control.connected {
            v.push(RemoteLine::text(2, Ink::Base, making));
        } else if self.control.error.is_some() {
            v.push(RemoteLine::text(2, Ink::Base, "Can't reach the relay. Trying again…"));
        } else {
            v.push(RemoteLine::text(2, Ink::Base, "Connecting to the relay…"));
        }
    }

    fn remote_paired_view(&self, grant: &str) -> RemoteView {
        let mut v = RemoteView::new("SET UP YOUR PHONE");
        let name = self
            .control
            .devices
            .iter()
            .find(|d| d.grant == grant)
            .map_or_else(|| "Your phone".to_string(), |d| cut(&d.name));
        let mut lines = vec![RemoteLine::blank(); 8];
        lines[2] = RemoteLine::text(26, Ink::Strong, format!("{name} is ready"));
        let board = self.remote_board();
        lines[4] = RemoteLine::text(
            26,
            Ink::Dim1,
            truncate(&format!("It shows {board} now. Come back any time at"), 47),
        );
        let origin = self.control.origin.trim_start_matches("https://").to_string();
        lines[5] = RemoteLine::text(26, Ink::Base, truncate(&origin, 47));
        v.lines = lines;
        v.gap(2);
        v.push(RemoteLine::row(RemoteRow::Done, "Done", ""));
        if self.control.assistants.is_empty() && self.control.assistant_hold.is_none() {
            v.push(RemoteLine::row(RemoteRow::ConnectAssistant, "Connect an assistant", "›"));
        }
        v.picture = Some(Picture::Shin);
        v
    }

    fn remote_joining_view(&self, r: &Remote) -> RemoteView {
        let mut v = RemoteView::new("CONNECT AN ASSISTANT");
        v.head(format!("Connect an assistant to {}", self.remote_board()));
        v.gap(1);
        self.remote_wait(&mut v, r, "Checking what this Mac already knows…");
        v
    }

    fn remote_code_view(&self, r: &Remote, ended: Option<&Ended>) -> RemoteView {
        let mut v = RemoteView::new("CONNECT AN ASSISTANT");
        let now = (self.now)();
        let code = self.remote_assist_code(now);
        let copy_code = |v: &mut RemoteView, code: &str| {
            let mut line = RemoteLine::row(RemoteRow::AssistCode, code, "copy");
            line.indent = 5;
            v.push(line);
        };
        let until = left(self.control.assistant_code_until_ms, now).unwrap_or_default();
        if let Some(ended) = ended {
            let (name, head) = match ended {
                Ended::OutOfTime(name) => (name, format!("{name} ran out of time")),
                Ended::WrongWords(name) => (name, format!("Those weren't {name}'s words")),
            };
            v.head(head);
            v.push(RemoteLine::text(2, Ink::Dim1, "It read nothing. Here is a new code."));
            v.gap(1);
            let Some(code) = code else {
                self.remote_wait(&mut v, r, "Making a new code…");
                return v;
            };
            let place = if r.who == Who::ChatGpt { "Plugins" } else { "Connectors" };
            let step = format!("1  In {name}, open mesimon under {place}. Press Connect.");
            v.push(RemoteLine::text(2, Ink::Base, step));
            v.gap(1);
            v.push(RemoteLine::text(2, Ink::Base, "2  Paste this code on the page that opens."));
            copy_code(&mut v, code);
            v.gap(2);
            v.push(
                RemoteLine::text(2, Ink::Dim1, format!("Waiting for {name}…"))
                    .value(Ink::Dim2, until),
            );
            return v;
        }
        let Some(code) = code else {
            v.head(format!("Connect an assistant to {}", self.remote_board()));
            v.gap(1);
            self.remote_wait(&mut v, r, "Making your code…");
            return v;
        };
        let claude = r.who == Who::Claude;
        let ink = |on: bool| if on { Ink::Strong } else { Ink::Dim2 };
        let dot = |on: bool| if on { "●" } else { "○" };
        let mut sides = RemoteLine::text(2, Ink::Dim2, "").value(Ink::Dim2, "← → switch");
        sides.body = Body::Words(vec![
            (format!("{} Claude", dot(claude)), ink(claude)),
            ("     ".into(), Ink::Dim2),
            (format!("{} ChatGPT", dot(!claude)), ink(!claude)),
        ]);
        v.push(sides.press(Key::Right));
        v.gap(1);
        let (add, paste) = if claude {
            (
                "1  In Claude: Customize › Connectors › + Add › Add custom connector.",
                "2  Paste this address. Press Continue, Add, then Connect.",
            )
        } else {
            (
                "1  In ChatGPT on the web: Plugins › + › Add custom MCP server.",
                "2  Paste this address and connect.",
            )
        };
        v.push(RemoteLine::text(2, Ink::Base, add));
        v.gap(1);
        v.push(RemoteLine::text(2, Ink::Base, paste));
        let copies = match (self.opener.is_some(), claude) {
            (false, _) => "copy",
            (true, true) => "copy, open Claude",
            (true, false) => "copy, open ChatGPT",
        };
        let mut address = RemoteLine::row(RemoteRow::Address, self.remote_mcp(), copies);
        address.indent = 5;
        v.push(address);
        v.gap(1);
        v.push(RemoteLine::text(2, Ink::Base, "3  Paste this code on the page that opens."));
        copy_code(&mut v, code);
        v.gap(2);
        v.push(
            RemoteLine::text(2, Ink::Dim1, format!("Waiting for {}…", r.who.name()))
                .value(Ink::Dim2, until),
        );
        if !claude {
            v.foot("ChatGPT offers this on its Business, Enterprise and Edu plans.");
        }
        v
    }

    fn remote_words_view(&self, r: &Remote, grant: &str) -> RemoteView {
        let mut v = RemoteView::new("CONNECT AN ASSISTANT");
        let a = self.assistant(grant);
        let name = a.map_or_else(|| r.who.name().to_string(), |a| cut(&a.name));
        let mut head = RemoteLine::text(1, Ink::Strong, "");
        head.body = Body::Words(vec![
            ("! ".into(), Ink::Attn),
            (format!("{name} wants to join {}", self.remote_board()), Ink::Strong),
        ]);
        v.push(head);
        v.gap(1);
        v.push(RemoteLine::text(
            3,
            Ink::Dim1,
            format!("This opened because {name} used your code."),
        ));
        v.push(RemoteLine::text(3, Ink::Base, "Type its three words here to let it in."));
        v.gap(2);
        let mut field = RemoteLine::text(18, Ink::Base, "");
        if r.pin.is_some() {
            field.body = Body::Pin;
        } else {
            (field.indent, field.body) = (3, Body::Field("Three words: "));
        }
        v.push(field);
        v.gap(1);
        match &r.message {
            Some(message) => v.say(3, Ink::Base, message),
            None => v.gap(1),
        }
        v.gap(1);
        if r.why {
            v.say(
                3,
                Ink::Dim1,
                &format!(
                    "Someone else could try to use your code. The words show only in your own \
                     chat, so they prove this {name} is yours. Never type words that someone \
                     sent you."
                ),
            );
        } else {
            v.push(RemoteLine::text(
                3,
                Ink::Dim2,
                format!("No words yet? In your own {name} chat, ask:"),
            ));
            v.push(
                RemoteLine::text(3, Ink::Dim1, format!("“{ASK_FOR_WORDS}”"))
                    .value(Ink::Dim2, "↑ copy")
                    .press(Key::Up),
            );
        }
        let now = (self.now)();
        let s = a.map(|a| a.switches).unwrap_or_default();
        let may = match s {
            s if s == Switches::AT_CONNECT => "read cards and notes, and file tickets",
            s if s == Switches::default() => "read cards and file tickets",
            _ => "read cards, file tickets, and what you turned on",
        };
        let until = a.and_then(|a| {
            left(a.until_ms, now)
                .or_else(|| Some(format!("{} min left", a.waits_secs?.div_ceil(60).max(1))))
        });
        v.foot.push(
            RemoteLine::text(2, Ink::Dim2, format!("Lets {name} {may}."))
                .value(Ink::Dim2, until.unwrap_or_default()),
        );
        v
    }

    fn remote_attach_view(&self, r: &Remote, offer: &Offer) -> RemoteView {
        let mut v = RemoteView::new("CONNECT AN ASSISTANT");
        let name = cut(&offer.name);
        let on_boards = boards_words(&offer.boards);
        if let Some(refused) = self.remote_not_live(r) {
            v.head(format!("Connect {name} again"));
            v.push(RemoteLine::text(2, Ink::Dim1, format!("It was on for {on_boards}.")));
            v.gap(1);
            v.say(3, Ink::Base, refused);
            v.gap(1);
            let label = format!("Connect {name} with a code");
            v.push(RemoteLine::row(RemoteRow::WithCode, label, ""));
            return v;
        }
        let turning =
            self.control.assistant_attaching.as_deref() == Some(offer.connection.as_str());
        v.head(format!("{name} is already connected on this Mac"));
        v.push(RemoteLine::text(
            2,
            Ink::Dim1,
            format!("On {on_boards}. Nothing to redo in {name}."),
        ));
        v.gap(1);
        if let Some(refused) = self.remote_refusal(r).filter(|_| !turning) {
            // Its sentences a line each, as they are read.
            for sentence in refused.split_inclusive(". ") {
                v.say(3, Ink::Base, sentence.trim());
            }
            v.gap(1);
        }
        let board = self.remote_board();
        v.push(RemoteLine::row(
            RemoteRow::TurnOn,
            if turning {
                format!("Turning on for {board}…")
            } else {
                format!("Turn on for {board}")
            },
            "",
        ));
        v.gap(1);
        for switch in Switch::ALL {
            let mut line =
                switch_line(RemoteRow::Draft(switch), switch_words(switch), r.draft.get(switch));
            if turning {
                line.row = None;
            }
            v.push(line);
        }
        if !turning {
            v.gap(1);
            let mut other = RemoteLine::row(
                RemoteRow::WithCode,
                "Connect a different assistant",
                "with a code ›",
            );
            other.body = Body::Words(vec![("Connect a different assistant".into(), Ink::Dim1)]);
            v.push(other);
        }
        if let Some(RemoteRow::Draft(switch)) = &r.cursor {
            v.foot(&switch_foot(*switch, &name));
        }
        v
    }

    fn remote_offers_view(&self) -> RemoteView {
        let mut v = RemoteView::new("CONNECT AN ASSISTANT");
        v.head("Already connected on this Mac");
        v.push(RemoteLine::text(
            2,
            Ink::Dim1,
            format!("Pick one to turn on for {}.", self.remote_board()),
        ));
        v.gap(1);
        let now = (self.now)();
        for o in &self.control.assistant_offers {
            let row = RemoteRow::Offer(o.connection.clone());
            let asked = assistant::asked(o.last_asked_ms, now);
            v.push(RemoteLine::row(row.clone(), cut(&o.name), format!("{asked} ›")));
            let boards: Vec<String> = o.boards.iter().map(|b| cut(b)).collect();
            v.push(RemoteLine::under(row, truncate(&boards.join(", "), 60)));
            v.gap(1);
        }
        v.gap(1);
        let mut other =
            RemoteLine::row(RemoteRow::WithCode, "Connect a different assistant", "with a code ›");
        other.body = Body::Words(vec![("Connect a different assistant".into(), Ink::Dim1)]);
        v.push(other);
        v
    }

    fn remote_phones_view(&self, r: &Remote) -> RemoteView {
        let mut v = RemoteView::new("PHONES");
        let board = self.remote_board();
        v.head(format!("Phones on {board}"));
        v.gap(1);
        for d in &self.control.devices {
            let row = RemoteRow::Device(d.grant.clone());
            let armed = r.armed && r.cursor.as_ref() == Some(&row);
            let state = match (armed, d.here) {
                (true, _) => AGAIN,
                (_, true) => "here now",
                _ => "paired",
            };
            v.push(RemoteLine::row(row, cut(&d.name), state));
            if armed {
                v.foot(&format!("{} loses {board} at once.", cut(&d.name)));
            }
        }
        v.gap(1);
        v.push(RemoteLine::row(RemoteRow::SetUpPhone, "Add a phone or browser", "›"));
        if let Some(message) = &r.message {
            v.foot(message);
        }
        v
    }

    fn remote_assistants_view(&self) -> RemoteView {
        let mut v = RemoteView::new("ASSISTANTS");
        v.head(format!("Assistants on {}", self.remote_board()));
        v.gap(1);
        let now = (self.now)();
        // Whoever waits for the person comes first.
        let mut all: Vec<&Row> = self.control.assistants.iter().collect();
        all.sort_by_key(|a| a.stage != Stage::Waiting);
        for a in all {
            let row = RemoteRow::Grant(a.grant.clone());
            if a.stage == Stage::Waiting {
                let until = left(a.until_ms, now).map_or(String::new(), |t| format!(" ∙ {t}"));
                let mut line = RemoteLine::row(row, "", "");
                line.indent = 1;
                line.body = Body::Words(vec![("! ".into(), Ink::Attn), (cut(&a.name), Ink::Base)]);
                v.push(line.value(Ink::Base, format!("type its three words{until} ›")));
            } else {
                let asked = assistant::asked(a.last_asked_ms, now);
                v.push(RemoteLine::row(row, cut(&a.name), format!("{asked} ›")));
            }
        }
        v.gap(1);
        if let Some(hold) = &self.control.assistant_hold {
            v.say(3, Ink::Dim2, hold);
        } else {
            v.push(RemoteLine::row(RemoteRow::ConnectAssistant, "Connect another assistant", "›"));
        }
        v
    }

    fn remote_access_view(&self, r: &Remote, fresh: bool) -> RemoteView {
        let Some(a) = self.remote_subject() else { return RemoteView::new("ASSISTANT") };
        let name = cut(&a.name);
        let board = self.remote_board();
        let mut v = RemoteView::new(name.to_uppercase());
        let head = if fresh { format!("{name} is on for {board}") } else { name.clone() };
        let asked = assistant::asked(a.last_asked_ms, (self.now)());
        v.push(RemoteLine::text(2, Ink::Strong, head).value(Ink::Dim2, asked));
        match &r.message {
            Some(message) => v.say(2, Ink::Base, message),
            None => v.push(RemoteLine::text(
                2,
                Ink::Dim1,
                "Reads the cards and files tickets. The rest is up to you.",
            )),
        }
        v.gap(1);
        for switch in Switch::ALL {
            let row = RemoteRow::Allow(switch);
            v.push(switch_line(row, switch_words(switch), a.switches.get(switch)));
        }
        v.gap(1);
        let ask = format!("Try “What needs me on {board}?”");
        v.push(RemoteLine::row(RemoteRow::TryIt, ask, "copy"));
        let armed = r.armed && r.cursor == Some(RemoteRow::Disconnect);
        v.push(RemoteLine::row(
            RemoteRow::Disconnect,
            format!("Disconnect from {board}"),
            if armed { AGAIN } else { "" },
        ));
        match &r.cursor {
            Some(RemoteRow::Disconnect) if armed => v.foot(&match a.also.as_deref() {
                Some([]) => "This was its last board, so it signs out of mesimon.".to_string(),
                Some(also) => format!("{name} stays on for {}.", boards_words(also)),
                // Which boards else is not this board's to say now.
                None => format!("{name} is refused on {board} from that moment."),
            }),
            Some(RemoteRow::Allow(switch)) => v.foot(&switch_foot(*switch, &name)),
            _ => {}
        }
        v
    }
}

/// The value beside a row whose first press was made: the second does it.
const AGAIN: &str = "press enter again";

/// What the person asks their assistant for the words with.
const ASK_FOR_WORDS: &str = "Show me the three words from mesimon";

/// A name inside a page's sentence.
fn cut(name: &str) -> String {
    truncate(&scrub_cells(name, false), NAME_CELLS)
}

/// The relay's refusal of a license key, in the page's words; any other
/// reason in its own.
fn key_refusal(words: &str) -> String {
    if words == KEY_WANTED {
        "This relay needs a license key.".into()
    } else if words.contains("license key") {
        "That key wasn't accepted. Check it and try again.".into()
    } else {
        words.to_string()
    }
}

/// The relay's own word for a sign-in that came without one.
const KEY_WANTED: &str = "this relay needs a license key";

#[cfg(test)]
impl App {
    /// `page` up as it opens, the cursor on `row` where one is asked for.
    pub(crate) fn remote_open_for_test(&mut self, page: Page, row: Option<RemoteRow>) {
        self.remote_show(page);
        if row.is_some() {
            self.remote_land(row);
        }
    }

    pub(crate) fn remote_say_for_test(&mut self, words: &str) {
        self.remote_mut().expect("Remote Control").message = Some(words.into());
    }
}
