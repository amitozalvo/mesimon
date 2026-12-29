//! The keymap as data (04 §2.16), and the single source every hint renders from.
//!
//! Three things used to drift independently: the `match` arms in `app.rs`, the
//! footer literals in `ui/`, and doc 04's tables. This module makes that
//! impossible by construction:
//!
//! 1. `resolve(scope, key, ctx)` is the ONLY way a keypress becomes a [`Verb`],
//!    and the TUI dispatches on `Verb` with an exhaustive match — so a binding
//!    that exists here but is unhandled is a compile error, and a handler for a
//!    verb that is not in the table cannot be reached.
//! 2. Every binding carries an availability predicate over [`Ctx`]. The same
//!    predicate gates the key AND the hint, so a key that is hinted always
//!    works. Deliberately silent prefixes reveal their hints in the chord tail.
//!    "Can't move when no ticket is selected" is one line here, not two places
//!    that agree by luck.
//! 3. `footer(scope, ctx, width)` and `overlay(scope, ctx)` both read this
//!    table. There are no hint literals left in `ui/`.
//!
//! The validators in the test module enforce 04 §2.0's mechanical rules: the
//! legacy-floor atom set, the banned atoms, and "no key bound in both a scope
//! and its parent" (rule 3 — with no override escape hatch, because the
//! shipped keymap does not need one).

use std::borrow::Cow;
use std::fmt;

use crate::board::AgentProvider;
use crate::prefs::PrefKey;

/// The one word every hint, status line and row label uses for a coding
/// agent. Mesimon runs more than one provider (T-406), so the words a
/// person reads never name one: the provider is a Settings row, and
/// `Provider:` is the only place it is spelled.
pub const AGENT_WORD: &str = "agent";

/// One key atom on 04 §2.0's legacy floor. Deliberately NOT crossterm's
/// `KeyCode`: core stays free of the input stack, and the TUI does the one
/// conversion at the edge (`tui/src/keys.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Printable ASCII. An uppercase letter IS the Shift+letter atom.
    Char(char),
    /// `ctrl+<a-z>` and `ctrl+]`. An UPPERCASE letter is the ctrl+shift+letter
    /// atom, and it is off the legacy floor on [`Key::ShiftEnter`]'s clause:
    /// a terminal without the kitty tier sends the bare control byte, which
    /// is the lowercase atom and another verb, so every binding on one is
    /// gated on `Ctx::rich_keys` (`ambiguous_atoms_are_inert_without_rich_keys`).
    Ctrl(char),
    Enter,
    /// The ONE atom off the legacy floor: terminals without the kitty
    /// disambiguate tier report it as a bare `Enter`. Every binding that uses
    /// it is gated on `Ctx::rich_keys`, so on a terminal that cannot tell the
    /// two apart the key is unbound and unhinted rather than quietly wrong
    /// (`shift_enter_is_inert_without_rich_keys`).
    ShiftEnter,
    Esc,
    Tab,
    BackTab,
    Space,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    /// Option/Alt held on a direction. `alt+h` and `alt+←` are the SAME atom,
    /// the way the two spellings of `ctrl+]` are — the keymap wants a
    /// direction, and the terminal may spell it either way. Shift on an
    /// arrow is a third spelling (T-1118, `tui/src/keys.rs::to_key`): `⇧←`
    /// carries the card the way `H` does, outside a text field.
    ///
    /// The second family off the legacy floor, and it is admitted on a
    /// different clause from [`Key::ShiftEnter`]. That atom is *ambiguous*: a
    /// terminal that cannot report it sends a plain `Enter`, which is another
    /// verb, so it had to be gated on `Ctx::rich_keys` to keep from acting
    /// wrongly. Alt is merely *absent* — a terminal that swallows Option
    /// (macOS Terminal composes `˙` for `⌥h`; iTerm2 needs `Option Key Sends:
    /// Esc+`) delivers no atom at all, and the key is inert rather than wrong.
    /// Inert is affordable exactly while no capability stands behind the
    /// atom: every move these four make, a legacy-floor spelling on the same
    /// screen also makes — `> <` on the board, `HJKL` in the tag picker,
    /// where the two spellings share one binding. They buy speed, never
    /// capability (`alt_is_admitted_only_for_a_nudge`).
    AltLeft,
    AltRight,
    AltUp,
    AltDown,
    Home,
    End,
    PageUp,
    PageDown,
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Key::Char(c) => write!(f, "{c}"),
            // The case IS the shift: `^s` and `^S` are two atoms.
            Key::Ctrl(c) => write!(f, "^{c}"),
            Key::Enter => write!(f, "enter"),
            Key::ShiftEnter => write!(f, "shift+enter"),
            Key::Esc => write!(f, "esc"),
            Key::Tab => write!(f, "tab"),
            Key::BackTab => write!(f, "shift+tab"),
            Key::Space => write!(f, "space"),
            Key::Backspace => write!(f, "backspace"),
            Key::Delete => write!(f, "delete"),
            Key::AltLeft => write!(f, "alt+←"),
            Key::AltRight => write!(f, "alt+→"),
            Key::AltUp => write!(f, "alt+↑"),
            Key::AltDown => write!(f, "alt+↓"),
            Key::Left => write!(f, "←"),
            Key::Right => write!(f, "→"),
            Key::Up => write!(f, "↑"),
            Key::Down => write!(f, "↓"),
            Key::Home => write!(f, "home"),
            Key::End => write!(f, "end"),
            Key::PageUp => write!(f, "pgup"),
            Key::PageDown => write!(f, "pgdn"),
        }
    }
}

/// Which keymap owns the frame. `Global` is the parent of every screen scope;
/// `Input` is a barrier that inherits nothing (04 §2.0 rule 3), and so is
/// `DiffView`, which is the second half of the `z` chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The board's duplicate dialog owns every key, including text.
    Duplicate,
    SleepConfirm,
    Global,
    Board,
    Ticket,
    Diff,
    /// After `z` in the diff viewer — a chord tail, not a screen.
    DiffView,
    /// After `d` on the board or ticket screen — a chord tail, not a screen.
    /// Deleting takes two deliberate presses (`d d`), so a stray `d` on a
    /// card costs nothing.
    DeleteChord,
    /// After `a`, when `a` would archive. Same reason as the delete chord: a
    /// card leaving the board is worth one deliberate second press. Restoring
    /// does NOT come through here — undoing a mistake must never be harder
    /// than making it.
    ArchiveChord,
    /// After `z` on the board (T-74): a chord tail you
    /// STAY in while `z` walks the preset ring — `1h`, `4h`, `tomorrow
    /// 9:00`, `next Monday 9:00` — until Enter snoozes or Esc (or any stray
    /// key) cancels. A snooze is an archive with a deadline, so like the
    /// archive chord it costs a deliberate second press.
    SnoozeChord,
    /// After `x` on a row of `^h` (T-2055): setting a pull request aside
    /// lifts what the ticket waits for, so it takes a second press. Taking
    /// one back does not come through here.
    AsideChord,
    /// After `m` on the ticket page (T-431): the merge dialog. A chord tail
    /// drawn as a framed dialog, because the first `m` used to change one
    /// clause of the identity line and nobody read it as a question — they
    /// pressed `m` expecting the merge and got the ask. `m` again performs
    /// what the dialog names (merge, ask for a rebase, tell the agent), Esc
    /// declines, any stray key cancels; while the merge itself runs the
    /// dialog holds every key, so the page cannot be left mid-merge.
    MergeChord,
    /// After `^t` on the board, the ticket screen, or inside the composer —
    /// a chord tail, not a screen. `^t` rather than `t` because this must
    /// work while a title is being typed, and a Ctrl-letter is the only
    /// legacy-floor atom that a text field cannot swallow (`keys.rs` matches
    /// Ctrl before the printable arm). `Ctrl+<digit>` is a banned atom
    /// (`no_banned_atoms`) and its one whitelisted spelling `Ctrl+5` is
    /// already `Back`, so the digits live one press inside this tail.
    TagChord,
    Move,
    /// The Esc menu: everything that acts on the board as a whole, plus the
    /// two lists that are not the board. Board-wide actions deliberately have
    /// no key of their own — they are rare, they are not about the selection,
    /// and a menu row can say what it will do in full words.
    Menu,
    Drawer,
    Archived,
    /// The Theme section's page (T-717): the flavors on the left of the
    /// Settings dialog's page, a small board drawn in the one under the
    /// cursor beside them. Enter keeps it and the board repaints; Esc goes
    /// back to the sections.
    Theme,
    /// A Settings section's page (T-717): its rows, one line each, the
    /// cursor on one of them. Esc goes back to the sections.
    Settings,
    /// The Settings dialog's section list (T-717), reached from the menu's
    /// `Settings` row: the page beside it is the section under the cursor,
    /// and Enter steps into it. The preferences live there, so the menu
    /// proper stays the list of things to DO. Esc pops back to the menu,
    /// on the row that opened it.
    Sections,
    /// The agent-prompt list, one level under Settings (T-353): the three
    /// sentences mesimon itself types into an agent's box, each editable in
    /// place. Its own door for the notifications list's reason — the rows
    /// are wide and the Settings list is already at the edge of a `MIN_H`
    /// terminal — and its own scope because the footer must say PROMPTS
    /// there and not SETTINGS.
    Prompts,
    /// The agent-brief offer's confirm dialog (T-217, re-aimed at the system
    /// prompt by T-224): the text every claude mesimon starts would carry,
    /// shown verbatim, over the board. The one modal confirmation in mesimon
    /// — every other one is a chord tail or the `m` key's arm, and neither
    /// can show a paragraph of text. Enter and Esc are the list dialogs' own
    /// `Act`/`Back`; `c` and `i` are its two extra answers.
    Brief,
    /// The release notes, reached from a menu row: `CHANGELOG.md` compiled
    /// into the binary (`relnotes.rs`), one painted band per release, read
    /// top to bottom. A screen, not a dialog — it is the one document in
    /// mesimon that is only ever read, so it gets the whole terminal.
    Releases,
    /// The links dialog (T-256): what the ticket's notes point at — URLs,
    /// ticket keys, files — one row each, over the board or the ticket page.
    /// `^k` opens it; Enter opens the row. A list dialog like the archived
    /// one, and like it a list the board is not.
    Links,
    /// The summary dialog (T-696): the rows of the ticket's notes' `Summary`
    /// sections — the boxes and the plain lines — one row each, over the
    /// board or the ticket page. `^j` opens it; Space ticks a box, Enter
    /// opens the row's line in its note, `a` asks the agent about it. The
    /// links dialog's shapes with one key that mutates.
    Summary,
    /// The pull requests dialog (T-759): every PR or MR the forge bound to
    /// the ticket, one row each, with the ticket page's words unfolded —
    /// the page stops at three. `^h` opens it over the board or the page;
    /// Enter opens the row's PR in the browser.
    PullRequests,
    /// The column settings dialog (T-117): one column's every setting in a
    /// list of its own, reached from the column's header or the menu. The
    /// Settings list's shapes, plus `h`/`l` on its sort row. Its Name row
    /// is a text field while it is being typed in, and then the scope is
    /// `Input`.
    ColumnSettings,
    /// The board's own top row (T-305): `k` off a column header lands here,
    /// where Enter reads the section under the cursor and `j` goes back to
    /// the column. Left/right select the enabled wake indicator or checkout
    /// git clause; Enter opens its settings row or diff. The column header is
    /// `Ctx::col_header`, a different place a cursor can be.
    Header,
    /// The board's search picker (T-349): `/` on the board opens a field
    /// over a ranked list of every ticket, live cards first and archived
    /// after them. A text barrier like `Input` — every printable key is
    /// query — and its own scope rather than `Input`'s because nothing it
    /// does is saving: Enter goes to a card, `tab` widens or narrows what is
    /// being searched, and the footer under it must say exactly those.
    Search,
    /// Scope barrier: owns every key, inherits nothing.
    Input,
    /// The full-screen note editor (a title line over a multi-line markdown
    /// body): a second text barrier. Reached by `Tab` from the composer,
    /// where it keeps the composer's keys, and by `n`/`N` on a ticket.
    Editor,
    /// The sharing dialog (T-334, one place since T-335): who this machine
    /// is on the relay, this board's sharing, and the boards this device
    /// belongs to — three sections of one list, reached from the menu's one
    /// `Sharing` row. Its rows are the board's members and the relay's
    /// boards, so the mode builds them; Enter's hint reads what the row
    /// under the cursor will do (`Ctx::sharing_enter_word`), and a row that
    /// is a text field (the relay, the name, an invite code) makes the
    /// scope `Input` while it is open.
    Sharing,
    /// Remote Control (T-2071): one page at a time in one frame, from the
    /// two first choices to a phone's code, an assistant's and what each may
    /// do. The mode builds the pages, so Enter's and Esc's words, and which
    /// of the page's own keys stand, come off the page (`Ctx::remote_*`).
    Remote,
    /// Its fields: a name, a relay, a license key, an assistant's three
    /// words. A text barrier like `Input`, with the page's Enter and Esc,
    /// and on the three words `?` for what they are for.
    RemoteField,
    /// The agent tiers list (T-443), one level under Settings → Agents: the
    /// machine's tiers, or with `b` this board's view of them, and a row to
    /// make one. Its rows are the tiers, so the mode builds them; a name
    /// being typed makes the scope `Input`.
    Tiers,
    /// One tier's page (T-443): name, provider, model, effort, delete. The
    /// column dialog's shapes — `h`/`l` step the provider and the effort.
    TierEdit,
    /// The helpers list (T-2039), one level under Settings › Agents: the
    /// board's helpers and a row to make one. A name being typed makes the
    /// scope `Input`, a prompt the editor's.
    Helpers,
    /// One helper's page (T-2039): name, prompt, delete.
    HelperEdit,
    /// The boards list (T-733), one level under Settings → Crown: the boards
    /// this one reaches, the boards open on this machine that it could, and
    /// a row that takes a folder. Its rows are the links and the machine's
    /// daemons, so the mode builds them; Enter's hint reads what the row
    /// under the cursor does (`Ctx::boards_enter_word`), and the folder row
    /// being typed in makes the scope `Input`.
    Boards,
    /// Settings › Behaviour › Import (T-1532): the boards open on this
    /// machine, then what comes from the one chosen, three switches and the
    /// Import row. Enter's hint reads what the row under the cursor does
    /// (`Ctx::import_enter_word`); Space switches on the switches page.
    Import,
    /// The Usage dialog (T-327), from the menu's Usage row: each provider's
    /// every quota window with its reset, how old the reading is, and why a
    /// provider has none. `r` reads again now, `s` opens the line's
    /// settings, Esc goes back to the menu.
    Usage,
    /// The guided tour (T-763), from the menu's row: the lessons down the
    /// left, a practice board beside them playing the one under the cursor,
    /// and Enter hands that board the keys. While it has them they are its
    /// own (the tour's keymap is not asked), so this scope is the lesson
    /// list's alone.
    Tour,
    /// Setup (T-816), over a board that was just made: one question at a
    /// time, the practice board under it playing the answer.
    Setup,
    /// Games over the live board; no global or board mutations fall through.
    Arcade,
    /// The note reader (T-1139): `tab` on a card with a description opens
    /// it drawn as markdown, read-only, in the editor's own dialog. `jk`
    /// scroll, `{ }` page, `w` turns the wrap off and `hl` then scroll
    /// sideways, `tab` walks the notes, Enter edits the one on screen.
    Reader,
    /// A link or command picked on the ticket page's conversation or in the
    /// note reader (T-1192): one set of keys for both. Asked first while a
    /// pick is live; a key it does not bind is the surface's, so nothing
    /// else stops working.
    Link,
    /// The notice before the first ticket in a folder no worktree can be cut
    /// from (T-2134): Enter goes on to the ticket, Esc makes none.
    SharedFolder,
    /// Step 1 of the starter `CROWN.md` offer (`♛ CROWN`, T-1554): reached on
    /// `^o` when neither `CROWN.md` exists yet (while `crown_offer` is on).
    CrownOffer,
    /// Step 2 of the starter `CROWN.md` offer and Settings › Crown › Playbook
    /// (`♛ CROWN PLAYBOOK`, T-1554): full wrapped playbook disclosure preview.
    CrownPlaybook,
    /// The answer sheet hung from a typed ask on the ticket page (T-1607):
    /// its choices, or the answer waiting to be sent with its note, Keep
    /// and Back rows. Nothing typed here reaches the agent; Enter acts on
    /// the row under the cursor.
    Answer,
    /// The sheet's text step (T-1607): the person's question back about the
    /// ask, or the written answer to a question ask. Only the words typed.
    Clarify,
    /// The one-line note field on the answer sheet's confirm step (T-1607).
    AnswerNote,
    /// A crown's setup proposal unfolded on its hand (T-1573 S3): its groups
    /// and changes to keep or skip, then Apply and Reject.
    Change,
    Cost,
    /// The ticket page's rail as a list over its full screen (T-2180).
    PageList,
    /// The standing warnings (T-2177): the list, and the selected one's
    /// words and action.
    Warnings,
}

impl Scope {
    /// Every scope, for the validators. Beside the enum so a new variant is
    /// added here in the same edit; `scope_list_is_complete` catches the one
    /// that is not.
    pub const ALL: [Scope; 56] = [
        Scope::Global,
        Scope::Board,
        Scope::Ticket,
        Scope::Diff,
        Scope::DiffView,
        Scope::DeleteChord,
        Scope::ArchiveChord,
        Scope::SnoozeChord,
        Scope::TagChord,
        Scope::Move,
        Scope::Menu,
        Scope::Drawer,
        Scope::Archived,
        Scope::Theme,
        Scope::Settings,
        Scope::Sections,
        Scope::Prompts,
        Scope::Brief,
        Scope::Releases,
        Scope::Links,
        Scope::ColumnSettings,
        Scope::Header,
        Scope::Input,
        Scope::Editor,
        Scope::Duplicate,
        Scope::Search,
        Scope::Sharing,
        Scope::MergeChord,
        Scope::Tiers,
        Scope::TierEdit,
        Scope::Usage,
        Scope::Summary,
        Scope::PullRequests,
        Scope::Tour,
        Scope::Setup,
        Scope::Arcade,
        Scope::Boards,
        Scope::Reader,
        Scope::Link,
        Scope::CrownOffer,
        Scope::CrownPlaybook,
        Scope::Import,
        Scope::Answer,
        Scope::Clarify,
        Scope::AnswerNote,
        Scope::Change,
        Scope::Cost,
        Scope::Helpers,
        Scope::HelperEdit,
        Scope::AsideChord,
        Scope::Remote,
        Scope::RemoteField,
        Scope::SharedFolder,
        Scope::SleepConfirm,
        Scope::PageList,
        Scope::Warnings,
    ];

    /// The scope a key falls through to when this one does not bind it.
    pub fn parent(self) -> Option<Scope> {
        match self {
            Scope::Board
            | Scope::Ticket
            | Scope::Diff
            | Scope::Menu
            | Scope::Drawer
            | Scope::Archived
            | Scope::Theme
            | Scope::Settings
            | Scope::Sections
            | Scope::Prompts
            | Scope::Brief
            | Scope::SharedFolder
            | Scope::CrownOffer
            | Scope::CrownPlaybook
            | Scope::Releases
            | Scope::Links
            | Scope::PageList
            | Scope::ColumnSettings
            | Scope::Header
            | Scope::Sharing
            | Scope::Remote
            | Scope::Tiers
            | Scope::TierEdit
            | Scope::Helpers
            | Scope::HelperEdit
            | Scope::Boards
            | Scope::Import
            | Scope::Cost
            | Scope::Usage
            | Scope::Warnings
            | Scope::Summary
            | Scope::Reader
            | Scope::PullRequests
            | Scope::Answer
            | Scope::Change
            | Scope::Tour => Some(Scope::Global),
            Scope::Global
            | Scope::Arcade
            | Scope::Move
            | Scope::DiffView
            | Scope::Duplicate
            | Scope::DeleteChord
            | Scope::ArchiveChord
            | Scope::SnoozeChord
            | Scope::AsideChord
            | Scope::TagChord
            | Scope::Input
            | Scope::RemoteField
            | Scope::Clarify
            | Scope::AnswerNote
            | Scope::Editor
            | Scope::Search
            | Scope::MergeChord
            | Scope::SleepConfirm
            // Asked before the surface's own scope, which is the fall
            // through (T-1192): `q` must stay the page's, not quit.
            | Scope::Link
            // Setup (T-816) is not left but by its last page's Enter: no
            // Settings, reload or suspend reaches past it, only its own keys
            // and `?`.
            | Scope::Setup => None,
        }
    }

    /// The word the footer wears.
    pub fn word(self) -> &'static str {
        match self {
            Scope::Global => "MESIMON",
            Scope::Board => "BOARD",
            Scope::Ticket => "TICKET",
            Scope::Diff | Scope::DiffView => "DIFF",
            Scope::Duplicate => "DUPLICATE",
            Scope::DeleteChord => "DELETE",
            Scope::ArchiveChord => "ARCHIVE",
            Scope::SnoozeChord => "SNOOZE",
            Scope::AsideChord => "SET ASIDE",
            Scope::MergeChord => "MERGE",
            Scope::TagChord => "TAG",
            Scope::Move => "MOVE",
            Scope::Menu => "MENU",
            Scope::Drawer => "EXTERNAL",
            Scope::Archived => "ARCHIVED",
            Scope::Theme => "THEME",
            Scope::Settings | Scope::Sections => "SETTINGS",
            Scope::Prompts => "PROMPTS",
            Scope::Sharing => "SHARING",
            Scope::Remote | Scope::RemoteField => "REMOTE CONTROL",
            Scope::Tiers => "TIERS",
            Scope::TierEdit => "TIER",
            Scope::Helpers => "HELPERS",
            Scope::HelperEdit => "HELPER",
            Scope::Boards => "BOARDS",
            Scope::Import => "IMPORT",
            Scope::Cost => "COST",
            Scope::Usage => "USAGE",
            Scope::Warnings => "WARNINGS",
            Scope::Brief => "AGENT BRIEF",
            Scope::SharedFolder => "SHARED CHECKOUT",
            Scope::SleepConfirm => "PARK AGENT",
            Scope::CrownOffer => "CROWN",
            Scope::CrownPlaybook => "CROWN PLAYBOOK",
            Scope::Releases => "RELEASES",
            Scope::Links => "LINKS",
            Scope::PageList => "LIST",
            Scope::Summary => "SUMMARY",
            Scope::Reader => "NOTE",
            Scope::Link => "LINK",
            Scope::PullRequests => "PULL REQUESTS",
            Scope::ColumnSettings => "COLUMN",
            Scope::Header => "HEADER",
            Scope::Search => "SEARCH",
            Scope::Input => "INPUT",
            Scope::Editor => "EDIT",
            Scope::Tour => "TOUR",
            Scope::Setup => "SETUP",
            Scope::Arcade => "PLAY",
            Scope::Answer => "ANSWER",
            Scope::Clarify => "CLARIFY",
            Scope::AnswerNote => "NOTE",
            Scope::Change => "CHANGE",
        }
    }
}

/// Every action the keymap can name. The TUI matches this exhaustively, which
/// is what proves the table and the handler agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    /// The idle snake's `^g` (T-870): take the snake from the cpu, or
    /// hand it back.
    GameTake,
    GamePause,
    // ---- board sharing (T-334, T-335) ----
    /// The menu row that opens the sharing dialog: identity, this board,
    /// the boards this device belongs to.
    Sharing,
    Mesophon,
    ColumnAgentBehaviour,
    // ---- global ----
    Help,
    Reload,
    /// A newer release is published: fetch it, verify it, and put it at our
    /// own path. The restart afterwards is still [`Verb::Reload`] — this
    /// verb only ever moves the file that verb's watch is already watching.
    InstallUpdate,
    Redraw,
    Suspend,
    // ---- navigation (target resolved by scope) ----
    CursorLeft,
    CursorRight,
    CursorUp,
    CursorDown,
    First,
    Last,
    /// `}` on the board (T-1777): the cursor to the next column end below
    /// it — its column's last card, else the first card of the column
    /// below (a stacked pair's lower one; the next column in the table).
    ColumnEndDown,
    /// `{`: the same walk upward — the first card, else the last card of
    /// the column above.
    ColumnEndUp,
    /// Enter: act on the selection. Board = get me working, ticket = focus,
    /// drawer = adopt + resume, archived = open, header = read the section
    /// under the cursor (T-305: the git clause's diff).
    Act,
    /// Leave this screen. Board = quit mesimon.
    Back,
    Quit,
    // ---- board ----
    OpenTicket,
    TicketScreen,
    Rename,
    /// `c` (T-674): copy the ticket's key to the clipboard; a second press
    /// on the same ticket copies its title, a third the two together, and
    /// round again. Any other verb starts the cycle over.
    CopyTicket,
    /// `C` (T-1579): add the ticket to this client's collection, or take it
    /// off; every press copies the whole collection's keys, `T-1, T-3`.
    CollectTicket,
    /// Open a duplicate draft for the selected board card.
    Duplicate,
    /// `d` arms deletion. Only the board offers `D` to discard a branch.
    DeletePrefix,
    Delete,
    DeleteDiscard,
    Undo,
    /// `>` / `<` — the handler reads which one off the key.
    Grab,
    /// `alt+hjkl` / `alt+<arrow>` — move the card one step that way, right
    /// now, with no ghost to aim and no Enter to commit. Same shape as
    /// [`Verb::Grab`]: the handler reads the direction off the key.
    Nudge,
    /// `.` — do the last action again on the card under the cursor. Move is
    /// the only action it repeats today; the verb is deliberately the general
    /// one, so the second repeatable action is a variant and a match arm.
    Repeat,
    Peek,
    /// `P` on the board: `p` widened from the cursor card to every card
    /// (T-237). Shift never switches verbs — the same reply row, on every
    /// card at once — and a second `P` narrows back to the cursor card.
    PeekAll,
    /// Esc on the board — opens the menu below.
    Menu,
    ExternalDrawer,
    ArchivedList,
    /// `/` on the board: the search picker (T-349). The one key that opens
    /// a text field which names no ticket — what is being typed is a
    /// question about the board, not a title for it.
    Search,
    /// `tab` inside the picker: whether archived tickets are in the list at
    /// all. They are by default, ranked under every live card; the toggle is
    /// for the reader who wants the picker to be a picture of the live board
    /// and nothing else.
    SearchArchived,
    /// `^k` on the board or the ticket page: the LINKS dialog over the
    /// ticket's notes (T-256). Nothing to list is a status line, never an
    /// empty dialog — the archived list's rule.
    Links,
    /// `^K`: the first of those links, opened with no dialog. Shift hardens
    /// the verb on one axis and never changes it — `^s`/`^S`'s shape — and
    /// on the legacy floor the press arrives as `^k`, the safe half.
    LinkFirst,
    /// `c` in the links dialog: copy the row's target. Native clipboard locally,
    /// terminal request remotely; keep the dialog open for manual selection.
    LinkCopy,
    /// `^j` on the board or the ticket page: the SUMMARY dialog over the
    /// ticket's notes' `Summary` sections (T-696). Nothing to list is a
    /// status line, never an empty dialog — the links dialog's rule.
    Summary,
    /// Space in the summary dialog: flip the row's box and write the note.
    /// The one key in the dialog that mutates; inert on a plain row.
    SummaryTick,
    /// `a` (and Shift+Enter where the terminal can spell it) in the summary
    /// dialog: close it and open the ticket's prompt field with the row's
    /// words quoted, for the person to finish and send.
    SummaryAsk,
    /// `^n` (T-1192): pick the next link or command on the ticket page's
    /// conversation or in the note reader; past the last, none again.
    LinkNext,
    /// `^p`: the same walk backward.
    LinkPrev,
    /// Enter on a picked link: a link opens; a command opens the ask field
    /// with `!` and the command in it (T-1192).
    LinkAct,
    /// Esc on a picked link: it is let go, and the surface stays.
    LinkLetGo,
    /// `^h` on the board or the ticket page: the PULL REQUESTS dialog over
    /// the ticket's pull requests (T-759). Inert while the forge has bound
    /// none, so the dialog is never opened empty.
    PullRequests,
    /// `x` on a row of `^h` (T-2055): arms the aside chord, or takes the row's
    /// pull request back at once when it is set aside already.
    PrAsidePrefix,
    PrAside,
    /// Open the settings submenu from the menu: the preferences, one level
    /// down, so a menu row is either an action or the door to the settings
    /// and never a toggle between actions.
    Settings,
    /// Tab in the picker (T-485): cycle which state the pick is saved for —
    /// the terminal's current one, the other, both. Both slots are
    /// reachable without changing the terminal, which a board that follows
    /// the OS appearance needs and a board that does not still wants.
    ThemeSlot,
    /// The crown's actions strike their tickets with a bolt (T-544): a
    /// switch on the Appearance list, on by default, per machine.
    CrownLightning,
    /// The ticket page's shin in its larger drawing where there is room
    /// (T-1575): a switch on the Appearance list, on by default, per machine.
    ShinDetail,
    /// A card moved by anything but this board's own keys plays its move
    /// (T-817): a switch on the Appearance list, on by default, per machine.
    CardMoves,
    AgentScreen,
    /// Column widths (T-1135): the opt-in switch on the Appearance list, off
    /// by default, per machine, that the `Width` rows and `CursorGrow` sit
    /// behind.
    ColumnWidths,
    /// The cursor's column takes XL's share while the cursor is in it
    /// (T-1135): a switch on the Appearance list, shown once `ColumnWidths`
    /// is on, off by default, per machine.
    CursorGrow,
    /// The board reads the mouse (T-716): a switch on the Behaviour list,
    /// on by default, per machine.
    Mouse,
    /// The Behaviour row that cycles the editor `^g` and a link to a file
    /// open (T-864): `auto`, then each known editor this machine has.
    EditorChoice,
    // ---- columns (T-117) ----
    /// `O`: a new column after the cursor's, named first in the same dialog.
    AddColumn,
    /// The dialog's rows. Each is a toggle or a cycle that KEEPS the dialog
    /// open and relabels off the snapshot — the Settings list's rule — bar
    /// `ColumnName` (the name edited in place) and `SortColumn` (one-shot).
    ColumnName,
    /// The Description row (T-467): a text field in place, the Name row's
    /// shape, saved whole through `SetColumnSettings`.
    ColumnDescription,
    ColumnCollapse,
    /// The Width row (T-1135): S, M, L or XL, the column's share of the board.
    ColumnWidth,
    /// The Stack row (T-1465): off, or under the column to its left.
    ColumnStack,
    SortColumn,
    ColumnWorkspace,
    ColumnClaudeMode,
    ColumnCodexSandbox,
    ColumnCodexApproval,
    ColumnAgyMode,
    ColumnTools,
    ColumnOnWorking,
    ColumnOnDone,
    /// The column dialog's `Branch merged` row (T-1037): where a merge
    /// mesimon makes moves a ticket from here.
    ColumnOnMerged,
    /// The column dialog's `Last box ticked` row (T-2065): where a ticket
    /// goes when its last summary box is ticked while it sits here.
    ColumnOnTicked,
    /// The column's idle park (T-543): Enter cycles `COLUMN_SLEEP_MINUTES`.
    ColumnSleepAfter,
    ColumnFreeWorktree,
    ColumnRequiresMerge,
    /// The column dialog's `Needs passed pipeline` row (T-739).
    ColumnRequiresPipeline,
    /// The column dialog's `Moves in when` row (T-739): what the forge
    /// saw that lands a ticket here; `deployed to` opens the environment's
    /// field in place, the Description row's shape.
    ColumnArrives,
    /// The column's summary-box gate (T-735): entry and an archive from it.
    ColumnBlockedTags,
    ColumnRequiresTicked,
    /// The column dialog's `Filed here` row (T-764).
    ColumnRefusesNew,
    ColumnReclaim,
    ColumnTrain,
    /// Open the release notes from the menu. Same argument, read even less
    /// often: what changed is a question for after an update, not a key.
    ReleaseNotes,
    /// Open the guided tour from the menu (T-763).
    Tour,
    /// Settings › About (T-850): open mesimon's repository in the browser.
    ProjectPage,
    /// Settings › About (T-946): which release channel the update check
    /// follows, `stable` or `unstable`.
    ReleaseChannel,
    /// Setup's `s` (T-816): leave this question on its default and go on.
    SetupSkip,
    /// Setup's Space on "What comes along" (T-1532): the switch under the
    /// cursor.
    SetupSwitch,
    // ---- sessions ----
    /// Shift+Enter on the board: open a one-line field on the selected card
    /// and put what is typed there in front of the ticket's live claude,
    /// submitted, without leaving the board. The composer's
    /// [`Verb::SaveStart`] is the same gesture one step earlier — there the
    /// ticket and the agent do not exist yet, so the press mints both and
    /// asks the title; here they do, so it only asks. On a ticket whose
    /// claude seat is EMPTY the press is the composer's second half over
    /// again (2026-09-03): start claude with the title as its first prompt,
    /// submitted, and stay — a ticket saved with plain Enter gets the same
    /// key later instead of a different one. Where another claude holds the
    /// checkout the same press opens the field at `queued` (T-294): the
    /// start is the loudest thing this key does, so it is the one that asks.
    /// On a COLUMN HEADER (T-378) the same field opens under the header and
    /// the words go to every agent seated in the column — the same sentence,
    /// plural; it never starts one.
    Prompt,
    /// `w` on a card whose agent stopped at its harness's folder trust
    /// dialog (T-844): the dialog's own keys toward its Yes row, pressed by
    /// the daemon for the person, the screen read before each. The same
    /// walk a paired phone's trust card asks for. Never an automation.
    AcceptTrust,
    Sleep,
    SleepConfirm,
    SleepAllDone,
    // ---- ticket lifecycle ----
    /// `a` — arms the archive chord, or restores at once when the ticket is
    /// already archived.
    ArchivePrefix,
    Archive,
    ArchiveAllDone,
    /// The Esc-menu row that turns auto merge on for this board (T-1126),
    /// offered — and suggested in the header — only while the train is
    /// off on a board that merges into main and at least one finished
    /// branch is what it would merge right now. Taking it is this board's
    /// own `MergeTrain` on, pushed to the daemon.
    MergeTrainOffer,
    /// `z` — arms the snooze chord on the first preset (T-74).
    SnoozePrefix,
    /// `z` inside the chord — the next preset on the ring.
    SnoozeNext,
    /// Enter inside the chord — snooze until the preset's deadline.
    SnoozeConfirm,
    /// Esc inside the chord — never mind.
    SnoozeCancel,
    /// The menu row that flips whether a woken ticket returns lit
    /// (needs-you) or quietly; remembered in `prefs.json`.
    SnoozeQuiet,
    /// The Settings row that moves the private tmux server's status line
    /// between the bottom of an agent's pane and the top (T-264);
    /// remembered in `prefs.json`, pushed to the daemon, which owns the
    /// server.
    StatusLine,
    /// The Terminal rows (T-492), each a `prefs.json` key, per machine,
    /// written by the TUI alone: what the tab reads (off, the board's
    /// name, `mesimon ∙ <board>`), whether it counts needs-you, whether it
    /// follows the open session, the progress ring, iTerm2's tab in the
    /// theme's colour (T-528), iTerm2's needs-you colour, iTerm2's subtitle
    /// and iTerm2's icon.
    TabTitle,
    TabTitleNeedsYou,
    TabTitleFocus,
    TabProgress,
    TabTheme,
    TabColor,
    TabSubtitle,
    TabIcon,
    /// The notifications row for iTerm2's dock bounce (T-492).
    NotifyDockBounce,
    /// The notifications row for who posts the banner (T-676): mesimon's
    /// helper or the terminal.
    NotifyVia,
    /// The subscription quota (T-327). `Usage` is the Settings › Usage row
    /// that opens the detail dialog (a menu row until T-717); `UsageRefresh`
    /// its `r` and the page's, which reads every provider the settings name
    /// now. The seven after it are the page's rows, each a `prefs.json`
    /// key, per machine: what the line shows, its three windows, when it
    /// names a reset, and its providers.
    Usage,
    UsageRefresh,
    /// The standing warnings (T-2177). `Warnings` opens their dialog from
    /// the board, a ticket page or the header (`i`, a click on the chip,
    /// the Esc menu's row). In it, Enter is `Act` (the row's fix, or its
    /// ticket), and `WarningCheck` asks for its condition to be tested now,
    /// `WarningCopy` copies its command or path, `WarningHide` puts one
    /// that needs nothing out of the count until it changes.
    Warnings,
    WarningCheck,
    WarningCopy,
    WarningHide,
    /// `$` on the board, and the Usage settings' last row: a card's corner
    /// shows the ticket's estimated cost rather than its age.
    CardCorner,
    /// The Appearance row under Card corner (T-1894): the period that cost
    /// counts, all time, today, this week or this month. `prefs.json`, per machine.
    CostCovers,
    OpenCost,
    CostMove,
    CostWindow,
    CostEnter,
    CostPeriod,
    /// The Appearance row for this board's layout (T-1240): columns side
    /// by side or a table with one row per ticket under its column's header.
    BoardView,
    /// The Appearance row for a ticket's summary on its card (T-696): the
    /// underline and the rows, the rows alone, or nothing. `prefs.json`,
    /// per machine.
    SummaryShow,
    /// The Appearance row for a resting card's new reply (T-720): what its
    /// agent said since the person last looked, one muted line under the
    /// title. On by default, per machine.
    NewReplies,
    /// The Appearance row for a card's pull-request line (T-739): always,
    /// news or off. `prefs.json`, per machine.
    CardPrs,
    UsageShow,
    UsageFiveHour,
    UsageWeekly,
    UsageModel,
    UsageResets,
    UsageClaude,
    UsageCodex,
    /// agy's windows on the line (T-1237).
    UsageAgy,
    /// `t` — take the ticket off the merge train, or put it back (T-227).
    /// Flips `Ticket::manual_merge` through `Command::SetManualMerge`.
    ManualMerge,
    /// `^o` — crown the ticket, or take the crown off it (T-411): its agent
    /// may then edit every other ticket through the keyed forms of its
    /// tools. `Command::CrownTicket` / `Command::Uncrown`. A person's
    /// gesture and nobody else's: the tier refuses both commands.
    Crown,
    /// The Settings row that cycles the day a week starts on (Monday →
    /// Sunday → Saturday) — what the snooze ring's last rung means by "next
    /// week"; remembered in `prefs.json`.
    WeekStart,
    /// `b` in the Settings dialog (T-361): flips it between the machine's
    /// preferences and this board's overrides of them. Offered only on a
    /// section where a row can be overridden, and inert elsewhere.
    PrefScope,
    /// The Agents row that opens the agent-prompt list (T-353) — another
    /// door, for the four sentences mesimon types into an agent's box.
    AgentPrompts,
    /// Its rows, one a template: each opens it as a text field, in place.
    /// Enter saves it, an emptied field puts mesimon's own words back.
    PromptRebase,
    PromptMerged,
    PromptBackgroundTasks,
    ToggleBackgroundTaskNotice,
    PromptNote,
    PromptCrownWake,
    /// The two sentences between boards (T-733): a linked board's crown's
    /// ask as this crown reads it, and its reply.
    PromptBoardAsk,
    PromptBoardReply,
    /// A connected assistant's ask as the crown reads it (T-2062).
    PromptAssistantAsk,
    /// The Settings row that holds this machine awake while an agent is
    /// mid-turn (T-288); remembered in `prefs.json`, held by the BOARD, so
    /// the daemon is never told and a closed board sleeps.
    KeepAwake,
    /// The Settings row that holds this machine awake on AC power for 15
    /// minutes after interactive Remote Control use (T-1527); global only,
    /// held by each paired board's daemon.
    KeepAwakeRemote,
    /// The Settings row for the idle snake (T-870).
    IdleSnake,
    /// The Settings row for where board Enter goes on a card whose agent is
    /// running (T-1173): its pane, or the ticket page as on any other card.
    EnterTicketPage,
    /// Its five rows. The first is the master switch: off means the board
    /// says nothing out loud, and the other four are not offered.
    NotifyToggle,
    /// Whether a turn LANDING is one of the two moments, or only a blocked
    /// agent is.
    NotifyDone,
    /// The two sound rings, each cycled by Enter — and each PLAYS the sound
    /// it names as you walk it, the theme picker's rule that the cursor is
    /// the preview.
    NotifySoundNeedsYou,
    NotifySoundDone,
    /// Whether the banner also shows while the board's own terminal has
    /// focus. The sound plays either way; this row is only the banner.
    NotifyFocused,
    /// Whether anything is said about the ticket whose agent pane you are
    /// attached to (T-292). The one notification row that governs the SOUND
    /// as well: the pane already showed you, and there is nowhere to go look.
    NotifyInPane,
    /// Whether what the crown is woken for on an agent it started — a
    /// finished turn, a question or plan it answers, a raised hand — is
    /// said to the person as well (T-678).
    NotifyCrown,
    /// Whether a banner may quote the AGENT (T-292) — its last line, and a
    /// raised hand's own sentence — or name only the ticket. mesimon's own
    /// reason word is not the agent's words and is never withheld.
    NotifyWords,
    /// The Settings row that turns the merge train on or off (2026-09-04):
    /// while every claude is idle, mesimon fast-forwards finished REVIEW
    /// branches and asks idle agents whose branch fell behind to rebase;
    /// remembered in `prefs.json`, pushed to the daemon, armed only while
    /// this board is open.
    MergeTrain,
    /// The Settings row under it: whether a train merge also pastes the
    /// merged notice into that agent.
    MergeTrainNotice,
    /// The Behaviour row for the periodic fetch (T-739): off, or every 1,
    /// 5 or 15 minutes. `prefs.json`, board-overridable.
    FetchEvery,
    /// The Behaviour row for where the board's worktree branches land
    /// (T-810): into main, or through pull requests. Board state like
    /// `McpTools`, in `columns.toml`; Enter toggles it.
    MergeInto,
    /// Name the board's integration branch (T-954).
    SetMergeBranch,
    /// Person-only action to fast-forward the default branch from integration.
    PromoteMain,
    /// The Settings row that turns the agent tool surface on or off for this
    /// board (T-217). Board state, not a preference: it is per repo, it
    /// lives in `columns.toml`, and the daemon reads it at every spawn.
    McpTools,
    /// The Settings row for the default agent tier (T-443) — what a ticket
    /// that picked nothing starts on, which is also who starts it. It took
    /// the `Provider` row's place: the built-ins run each provider at its own
    /// defaults. Machine or board scope.
    DefaultTier,
    /// The Settings door to the tiers list (T-443).
    Tiers,
    /// The Settings door to the board's helpers (T-2039).
    Helpers,
    /// `^r` (T-443): the ticket's next agent tier — saved at once on an
    /// unstarted ticket (`empty_seat`, on the board, ticket page or note
    /// editor, T-1535), and staged as a pick riding the draft or the ask in
    /// the composer and the ask field (T-1269), like `^p`.
    TierNext,
    /// `^R` (T-1242): `TierNext` the other way round the ring, wherever
    /// `^r` is — off the legacy floor, so only where the terminal tells
    /// ctrl+shift+r from ctrl+r.
    TierPrev,
    /// `i` on a tier page's Model row (T-951): a model name typed in place,
    /// for one the provider's list does not offer (an older model).
    TierModelName,
    /// `r` on an agy tier's page (T-1327): asks the daemon to read `agy
    /// models` again now, on a worker, after a sign-in change.
    TierModelsRefresh,
    /// The Settings row for the crown's spawn budget (T-412): how many agent
    /// seats the crowned agent may have started at once. Board state like
    /// `McpTools`, in `columns.toml`; Enter cycles it.
    CrownBudget,
    /// The Settings row under it (T-590): whether the crown may archive and
    /// restore tickets (`archive_ticket`). Board state like `CrownBudget`,
    /// off by default; Enter toggles it.
    CrownArchives,
    /// The Settings row under it (T-712): whether the crown may watch
    /// tickets it did not start (`watch_ticket`), so the board wakes it for
    /// them. Board state like `CrownArchives`, off by default; Enter
    /// toggles it.
    CrownWatches,
    /// The Settings row under it (T-969): whether the crown's `get_ticket`
    /// carries a session's context fill. Board state like `CrownWatches`,
    /// on by default; Enter toggles it.
    CrownContext,
    /// Open the guided tour from Settings › Crown.
    CrownTour,
    /// The Settings row under it (T-969): whether the crown's `get_ticket`
    /// carries a ticket's cost. Board state like `CrownArchives`, off by
    /// default; Enter toggles it.
    CrownCost,
    /// The Settings row under it (T-973): whether the crown may sample an
    /// agent it started (`sample_agent`). Board state like `CrownWatches`,
    /// on by default; Enter toggles it.
    CrownSamples,
    /// The Settings row under it (T-1573): whether the crown may propose
    /// setup changes (`propose_change`). Board state like `CrownSamples`,
    /// on by default; Enter toggles it.
    CrownProposes,
    /// The Behaviour row under Merge into (T-859): whether a pull request
    /// someone else opened is a ticket's when its agent reviewed it or its
    /// `Summary` names it. Board state like `MergeInto`, on by default;
    /// Enter toggles it.
    ReviewedPrs,
    /// The Settings door under it (T-733): the boards this one reaches —
    /// whose crowns the crown's `ask_board` reaches and whose asks land on
    /// this crown's card. Opens the boards list; the pairs live in the
    /// machine's `links.toml`, not the board's file.
    CrownLinks,
    /// Settings › Behaviour › Import (T-1532): another open board's
    /// columns, tags or settings, onto this one. Opens the import list.
    Import,
    /// The Settings row under it (T-224): whether every claude mesimon
    /// starts on this board carries `brief::TEXT` in its system prompt.
    /// Board state like `McpTools`, and the switch the offer's dialog turns.
    SystemPrompt,
    /// Deliver a waiting prompt immediately.
    SendQueuedAsk,
    /// Drop a waiting prompt (T-1189).
    TakeBackAsk,
    /// `c` in that dialog — the text on the screen to the terminal's
    /// clipboard, for a user who would rather put the words somewhere of
    /// their own. Writes nothing and stamps nothing, so the dialog stays
    /// open behind it.
    BriefCopy,
    /// Settings › Crown › Playbook door (T-1554): opens `♛ CROWN PLAYBOOK`.
    CrownPlaybook,
    /// Settings › Crown › Starter offer switch (T-1554): `PrefKey::CrownOffer`.
    CrownOfferPref,
    /// `e` in `Scope::CrownPlaybook`: open the starter (or existing file) in
    /// `Scope::Editor` before saving.
    CrownOfferEdit,
    /// `b` in `Scope::CrownOffer` / `Scope::CrownPlaybook`: toggle target
    /// between Global and Board.
    CrownOfferScope,
    /// Remote Control's own keys (T-2071): the other assistant's steps, the
    /// account page, off for this board, and what the three words are for.
    RemoteSwap,
    RemoteAccount,
    RemoteTurnOff,
    RemoteWhy,
    /// Re-read the user's shell startup files, so the environment new panes
    /// get is the one their terminal would give them.
    ReloadShellEnv,
    /// Restart the private tmux server (T-690): the Esc menu's row while
    /// macOS has cut it off from the checkout's folder. Every session parks
    /// and wakes back; the `!` terminals close.
    RestartServer,
    /// Fetch the checkout's upstream remote now (T-124) — the Esc menu's
    /// `Fetch origin` row. The header's `↓` only moves after a fetch, and
    /// the periodic one is opt-in, so this is the road most boards take.
    GitFetch,
    /// `^t` — open the tag tail. Works on the board, the ticket screen, and
    /// inside the composer.
    TagPrefix,
    /// Move the picker cursor. The direction is read off the key, the way
    /// the board's `hjkl` motions are.
    TagLeft,
    TagRight,
    TagUp,
    TagDown,
    /// Take the tag under the cursor with you: along its axis, which is the
    /// order the row draws and the digit cycles, or onto the axis above or
    /// below. The picker's grid nudged the way the board's is.
    TagCarryLeft,
    TagCarryRight,
    TagCarryUp,
    TagCarryDown,
    /// A digit: jump to that group's row, and step along it on a repeat.
    TagGroup,
    /// Put the cell's tag on the ticket (or take it off again).
    TagToggle,
    /// Cycle the cell's tag through the tint ramp.
    TagColor,
    /// The same ramp, the other way (`shift+tab`): ten tints is a long walk
    /// back past the one just skipped.
    TagColorBack,
    /// Rename the cell's tag.
    TagRename,
    /// Delete the cell's tag from the registry and every ticket. Two presses.
    TagForget,
    /// Leave the picker.
    TagDone,
    /// A digit on the board or the ticket screen: step the selected ticket
    /// along that group's tags without opening the picker. The same meaning
    /// the digit already has inside `^t`, minus the chord.
    TagCycle,
    Merge,
    /// The merge dialog's `m` (T-431): performs the stage the dialog names.
    MergeConfirm,
    OpenDiff,
    // ---- diff ----
    ScrollDown,
    ScrollUp,
    PageDown,
    PageUp,
    HalfPageDown,
    HalfPageUp,
    /// The ticket page's reading zone to its foot (T-1174): `end`, and a
    /// click on the conversation's jump pill.
    Foot,
    NextFile,
    /// Switch the checkout diff between changes and upstream commit lists.
    GitCommits,
    /// Enter on a push / pull row: that commit's own diff, on the same
    /// screen, `q` back to the list.
    OpenCommit,
    PrevFile,
    Refresh,
    ViewPrefix,
    Density,
    SwapPanes,
    /// `!` — the project's TERMINAL (T-273): the user's own shell on the
    /// private tmux server, persistent, in the checkout root — or in the
    /// ticket's worktree from a worktree ticket's page or branch diff. One
    /// verb on three screens; the screen says which directory.
    Terminal,
    // ---- move ----
    Cancel,
    // ---- drawer ----
    AdoptObserve,
    /// `n`: open the note the cursor means in the editor — the selected
    /// rail note, else the ticket's description, else a fresh one that
    /// becomes the description on save.
    NoteEdit,
    /// `N`: always a fresh note. Same axis as `n`, one step harder.
    NoteNew,
    // ---- input ----
    Save,
    /// Shift+Enter in the composer: save AND start claude on the new ticket
    /// with the title as its first prompt, submitted. On a ticket that
    /// already has an agent the same key is [`Verb::Prompt`] instead, and
    /// while a prompt field is open this verb sends it — one key, one
    /// sentence: ask claude, stay on the board.
    SaveStart,
    CycleWorkspace,
    /// `^p` in the composer and the ask field (T-434): the launch these
    /// words end in runs in plan mode — a fresh claude with
    /// `--permission-mode plan`, a parked one woken with it, an idle pane
    /// parked and woken with it. A toggle: the row under the field wears
    /// `plan mode` while it is on. The crown's tools take the same flag.
    PlanMode,
    EditLeft,
    EditRight,
    EditHome,
    EditEnd,
    EditBackspace,
    EditDelete,
    EditDeleteWord,
    EditKillToStart,
    /// `↑` in a prompt field: the previous thing this board asked an agent,
    /// oldest at the far end. The draft under the cursor is kept, not lost.
    HistoryPrev,
    /// `↓` walks the other way, and one step past the newest ask puts the
    /// kept draft back — the field returns to what was being written.
    HistoryNext,
    /// `Tab` in the composer: grow it into the editor, title carried over,
    /// cursor in the description. On a board card: the same dialog, on the
    /// ticket's description. In the ask field (T-380): the same room on the
    /// prompt, cursor at its end, where Enter is a line break and `^s` sends.
    Describe,
    /// `Tab` on a hand open in place (T-1931): that hand alone on the whole
    /// screen, and back; its sheet and draft stay as they are.
    HandRead,
    /// `Tab` on the ticket page (T-2029): the preview full screen, the rail
    /// gone, and back.
    FullPage,
    /// The rail as a list over the full-screen page (T-2180).
    PageList,
    /// `h` `l` on that full screen (T-2035): the person's message before the
    /// one last walked to, and the one after it.
    PromptPrev,
    PromptNext,
    // ---- editor ----
    /// `^s`: save. Composing, the description is kept and the dialog folds
    /// back into the one-line composer it grew out of, where Enter mints. In
    /// a note editor it stays open, and a second press on a saved note tells
    /// the ticket's claude the note changed.
    EditorSave,
    /// `^S` (ctrl+shift+s), composing only: Shift on the editor's save axis
    /// — mint the ticket with its description AND start claude on it with the
    /// title submitted, staying on the board. The one-line composer's
    /// Shift+Enter, in the bigger room (2026-09-04, user request).
    EditorSaveStart,
    /// `enter`: in the title, move to the body; in the body, a newline.
    EditorNewline,
    EditorUp,
    EditorDown,
    /// `^g`: hand the body to the user's own editor (`$VISUAL`, `$EDITOR`,
    /// `vi`) in the terminal, and take back what it wrote — saved at once
    /// on a note, the way a `git commit` message is committed by the
    /// editor's write. The key is the one Claude Code teaches for exactly
    /// this ("open in external editor").
    EditorExternal,
    EditorPaste,
    AttachFile,
    /// `tab` in the note editor (T-440): the ticket's next note, in the
    /// rail's order and round again from the description. A note with
    /// unsaved changes stays put and says so — the draft is never dropped
    /// by a key the finger presses in a row.
    NextNote,
    /// `shift+tab` in the note reader (T-1139): the previous note. The
    /// editor's walk back rides its workspace binding (T-1113); the reader
    /// has no workspace pick, so the two ways share one binding there.
    PrevNote,
    /// `w` in the note reader (T-1139): the wrap off, or on again.
    ReaderWrap,
    /// A digit on the answer sheet (T-1607): that choice, and on to the
    /// answer waiting to be sent.
    AnswerChoose,
    /// `c` on a typed ask or its sheet (T-1607): the person's question back.
    AnswerClarify,
    /// `n` on the answer sheet's confirm step (T-1607): the note field.
    AnswerNote,
    /// `d` on a kept answer's sheet (T-1607): the kept answer dropped.
    AnswerCopy,
}

/// 04 §2.0's legend. `Grace` actions land in the undo band; `Arm` actions name
/// what the next press does and only then perform it (the `m` idiom).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Plain,
    Grace,
    Arm,
}

/// Overlay grouping — the `?` sections, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Navigate,
    Ticket,
    Sessions,
    Worktree,
    View,
    App,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::Navigate => "MOVE AROUND",
            Group::Ticket => "TICKETS",
            Group::Sessions => "SESSIONS",
            Group::Worktree => "BRANCH",
            Group::View => "VIEW",
            Group::App => "APP",
        }
    }

    pub const ALL: [Group; 6] =
        [Group::Navigate, Group::Ticket, Group::Sessions, Group::Worktree, Group::View, Group::App];
}

/// A chip on the board's own top row (T-305), left to right as drawn: the
/// checkout's git clause, the keep-awake mark, Remote Control's mark (T-666),
/// the board's merge workflow (T-811), the boards this one reaches (T-905).
/// Each is there only while its fact holds, so the header's `h` and `l` step
/// to the nearest chip that is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HeaderChip {
    #[default]
    Git,
    Awake,
    Remote,
    Workflow,
    Links,
}

impl HeaderChip {
    pub const ALL: [HeaderChip; 5] = [
        HeaderChip::Git,
        HeaderChip::Awake,
        HeaderChip::Remote,
        HeaderChip::Workflow,
        HeaderChip::Links,
    ];

    /// Whether the header draws this chip now.
    pub fn present(self, c: &Ctx) -> bool {
        match self {
            HeaderChip::Git => c.git_repo,
            HeaderChip::Awake => c.keep_awake || (c.keep_awake_remote && c.remote_mark),
            HeaderChip::Remote => c.remote_mark,
            HeaderChip::Workflow => c.workflow_mark,
            HeaderChip::Links => c.links_mark,
        }
    }

    /// The nearest drawn chip to the left, or `None` at the edge.
    pub fn left(self, c: &Ctx) -> Option<HeaderChip> {
        Self::ALL[..self as usize].iter().rev().copied().find(|h| h.present(c))
    }

    /// The nearest drawn chip to the right, or `None` at the edge.
    pub fn right(self, c: &Ctx) -> Option<HeaderChip> {
        Self::ALL[self as usize + 1..].iter().copied().find(|h| h.present(c))
    }

    /// The chip's name in a hint that steps onto it.
    pub fn word(self) -> &'static str {
        match self {
            HeaderChip::Git => "repository",
            HeaderChip::Awake => "keep awake",
            HeaderChip::Remote => "remote control",
            HeaderChip::Workflow => "merge into",
            HeaderChip::Links => "boards",
        }
    }
}

/// The Settings dialog's sections (T-717), in the order the list on its
/// left names them. The section under that list's cursor is the page drawn
/// beside it; Theme's page is the picker, every other's is its rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsSection {
    #[default]
    Theme,
    Appearance,
    Notifications,
    Behaviour,
    Agents,
    /// The crowned agent's reach (T-411, T-590, T-712).
    Crown,
    /// What the board does to the terminal's own tab (T-492).
    Terminal,
    /// The subscription quota line above the board's keys (T-327).
    Usage,
    /// What this build is, and where its project lives (T-850).
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 9] = [
        Self::Theme,
        Self::Appearance,
        Self::Notifications,
        Self::Behaviour,
        Self::Agents,
        Self::Crown,
        Self::Terminal,
        Self::Usage,
        Self::About,
    ];

    /// Its name in the section list.
    pub fn name(self) -> &'static str {
        match self {
            Self::Theme => "Theme",
            Self::Appearance => "Appearance",
            Self::Notifications => "Notifications",
            Self::Behaviour => "Behaviour",
            Self::Agents => "Agents",
            Self::Crown => "Crown",
            Self::Terminal => "Terminal",
            Self::Usage => "Usage",
            Self::About => "About",
        }
    }

    /// Its place in [`Self::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    /// Whether a row of it can be set for this board (T-361), which is
    /// where `b` is offered.
    pub fn board_scoped(self) -> bool {
        matches!(
            self,
            Self::Theme | Self::Appearance | Self::Notifications | Self::Behaviour | Self::Agents
        )
    }

    /// The section a row lives in, which is the one whose page lists it
    /// (`section_verbs`); `Theme` for anything that is not a row.
    pub fn for_verb(verb: Verb) -> Self {
        Self::ALL.into_iter().find(|s| section_verbs(*s).contains(&verb)).unwrap_or(Self::Theme)
    }
}

/// The Day chart can show a full month or the week opened with Enter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CostView {
    Hour,
    Day,
    Week,
    Month,
    WeekDays,
}

impl CostView {
    pub fn bar(self) -> &'static str {
        match self {
            Self::Hour => "hour",
            Self::Day | Self::WeekDays => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    pub fn window(self) -> &'static str {
        match self {
            Self::Hour => "day",
            Self::Day => "month",
            Self::WeekDays => "week",
            Self::Week => "quarter",
            Self::Month => "year",
        }
    }
}

/// What the screen can currently do. Every availability predicate and every
/// state-dependent hint word reads from this and nothing else, so the footer,
/// the `?` overlay and the key dispatch can never disagree about whether an
/// action applies.
#[derive(Debug, Clone, Default)]
pub struct Ctx {
    /// The guided tour's lesson under the cursor has something to try on
    /// its practice board (T-763).
    pub tour_tryable: bool,
    /// This is the tour's practice board.
    pub practice: bool,
    /// Setup is past its first question (T-816): `h` goes back one.
    pub setup_back: bool,
    /// Setup is on its last page.
    pub setup_ready: bool,
    /// Setup's first question is on screen: `s` leaves it on its default.
    pub setup_skip: bool,
    /// Setup like another board has no board to take from: Enter waits
    /// for one to be chosen (T-1532).
    pub setup_blocked: bool,
    /// Setup's "What comes along" is on screen: Space switches (T-1532).
    pub setup_switches: bool,
    /// A ticket nothing else stamped works in a worktree on this board
    /// (`Board::workspace`, T-816).
    pub board_worktree: bool,
    pub settings_section: SettingsSection,
    /// The board's three agent-prompt templates (T-353), as the rows label
    /// themselves off them. `Default` is "mesimon's own words", which is what
    /// every board that has never edited one carries.
    pub prompts: crate::prompts::PromptSet,
    /// One of those templates is open as a text field right now, so its row's
    /// detail teaches the placeholders instead of showing the sentence.
    pub prompt_editing: bool,
    pub background_task_prompt_selected: bool,
    pub agent_provider: AgentProvider,
    /// `Board::crown_budget` (T-412), for the Settings row's words.
    pub crown_budget: u8,
    /// `Board::merge_into` (T-810): the Behaviour row, and why the
    /// pull-request rows are inert under main.
    pub merge_into: crate::board::MergeInto,
    /// `Board::crown_archives` (T-590), for the row under that.
    pub crown_archives: bool,
    /// `Board::crown_watches` (T-712), for the row under that.
    pub crown_watches: bool,
    /// `Board::crown_context` and `Board::crown_cost` (T-969), for the two
    /// rows under that.
    pub crown_context: bool,
    pub crown_cost: bool,
    /// `Board::crown_samples` (T-973), for the row under those.
    pub crown_samples: bool,
    /// `Board::crown_proposes` (T-1573), for the row under that.
    pub crown_proposes: bool,
    /// `Board::reviewed_prs` (T-859): the Behaviour row under Merge into.
    pub reviewed_prs: bool,
    pub column_agents: bool,
    pub col_naming: bool,
    pub col_offers_word: &'static str,
    // ---- board selection ----
    /// A card is under the cursor. Without it there is nothing to rename,
    /// move, delete, archive or start a session on.
    pub has_ticket: bool,
    /// What the next `c` copies (T-674): 0 the key, 1 the title, 2 both.
    pub copy_step: u8,
    /// How many tickets this client has collected with `C` (T-1579). While
    /// any are, the board's Esc clears them before it opens the menu.
    pub collected: usize,
    /// The ticket under the cursor (or the page's) is in the collection.
    pub subject_collected: bool,
    /// More than one column exists — otherwise there is nowhere to move to.
    pub multi_column: bool,
    /// The selected ticket has at least one session record.
    pub ticket_has_sessions: bool,
    /// The ticket page lists hands for the person (phase 1): its rail is
    /// sessions and more than sessions to walk.
    pub ticket_has_hands: bool,
    /// The selected ticket has a live claude session.
    pub ticket_has_agent: bool,
    /// Another computer holds this ticket's session or worktree.
    pub ticket_remote_held: bool,
    /// One of those claude sessions holds a PANE — so there is a box a
    /// prompt can land in. Narrower than `ticket_has_agent`, which counts a
    /// `Sleeping` session: parked is live, but it has no process to type at.
    /// Live and not this is exactly Sleeping, which is how `c` knows to say
    /// `wake` and Shift+Enter to say `wake + ask` (2026-09-04).
    pub ticket_promptable: bool,
    /// No live claude, but a corpse whose conversation survives — a crash,
    /// a kill, a logout (T-1119): Shift+Enter says `resume + ask`, and the
    /// daemon resumes that record rather than starting a second beside it.
    pub ticket_dead_agent: bool,
    /// At least one of the selected ticket's sessions is awake.
    pub ticket_awake: bool,
    /// The selected ticket is archived.
    pub ticket_archived: bool,
    // ---- board affordances ----
    pub can_undo: bool,
    /// What `u` would undo right now — "undo delete", "undo archive".
    pub undo_word: &'static str,
    /// `.` has an action to do again AND doing it here would change
    /// something. Both halves matter: repeating a move onto a card that is
    /// already in that column is not a repeat, it is a shuffle.
    pub can_repeat: bool,
    /// What `.` would do again — "move again". Same shape as `undo_word`,
    /// and for the same reason: a hint is a `&'static str`, so the word comes
    /// from a fixed set and the column name lives in the status line.
    pub repeat_word: &'static str,
    /// `alt+<direction>` has somewhere to send the card under the cursor —
    /// another column, or another row in this one. A board of one column
    /// holding one card offers the gesture nothing, and the hint goes with
    /// the key.
    pub can_nudge: bool,
    pub bulk_sleep: usize,
    /// What sleeping those sessions would hand back. The suggestion does not
    /// gate on it — the menu row's detail spends it as the payoff word.
    pub bulk_sleep_bytes: u64,
    pub bulk_archive: usize,
    /// The disk archiving those tickets frees: their landed worktrees
    /// (T-679). Spent like `bulk_sleep_bytes`, as the row's payoff word.
    pub bulk_archive_bytes: u64,
    /// Finished branches the merge train would merge into main right now
    /// if it were on (T-1126): the train's own `lane` read over this
    /// board's worktrees, counted only while the board merges into main
    /// and auto merge is off. Zero everywhere else, which is what keeps the
    /// offer off a board that has the train, merges through pull requests,
    /// or declined it for these tickets in Settings.
    pub train_offer: usize,
    pub has_archived: bool,
    pub peek_on: bool,
    /// `P` is showing every card's reply, not only the cursor card's.
    pub peek_all: bool,
    /// The reply row's rung as Settings names it (T-1132): `cursor`, `all`
    /// or `off`; empty reads as `cursor`, the default.
    pub peek_word: &'static str,
    /// The live theme's one-line blurb, for the Theme section's line.
    pub theme_blurb: &'static str,
    /// `MESIMON_THEME` is pinning the live theme; a pick still saves.
    pub theme_pinned: bool,
    /// Under the picker: the state Tab switches to next — `"dark"`,
    /// `"light"` or `"both"` (T-485). Empty elsewhere.
    pub theme_tab_word: &'static str,
    /// The two slots' picks, resolved (`Flavor::name`). While they differ
    /// the board follows the OS's light/dark appearance (T-625, which took
    /// T-485's switch away): with one theme for both there is nothing to
    /// follow.
    pub theme_dark: &'static str,
    pub theme_light: &'static str,
    /// The picks differ, but the OS gave no answer when asked — the board
    /// keeps its launch ground and the Theme row says so.
    pub theme_os_barred: bool,
    /// The crown's actions strike their tickets with a bolt (T-544).
    pub crown_lightning: bool,
    /// The ticket page's shin may be the larger one (T-1575).
    pub shin_detail: bool,
    /// A moved card plays its move (T-817).
    pub card_moves: bool,
    /// Column widths are on (T-1135): the `Width` rows and the cursor grow.
    pub column_widths: bool,
    /// The cursor's column grows to XL (T-1135).
    pub cursor_grow: bool,
    /// The board reads the mouse (T-716).
    pub mouse: bool,
    /// A resting card shows its agent's new reply under its title (T-720).
    pub new_replies: bool,
    /// A card's pull-request line (T-739): `always`, `news` or `off`.
    pub card_prs_word: &'static str,
    /// The ticket page's preview zone holds more rows than it can show, so
    /// there is somewhere to page to. Measured by the last draw (the zone's
    /// height is a fact of the frame, not of the board), which is also what
    /// keeps `{ }` inert — and unhinted — under a reply that fits.
    pub preview_scrolls: bool,
    /// The ticket page's zone shows a row of the conversation with a link
    /// on it (T-1143): `^n` walks those rows' links.
    pub ticket_links: bool,
    /// A link or command is picked on the page or in the reader (T-1192):
    /// the `Link` scope's keys are asked first.
    pub link_picked: bool,
    /// The picked command can go to the ticket's agent: an ask field opens
    /// for it (no ask already waiting, the seat not mid-launch).
    pub link_askable: bool,
    pub update_ready: bool,
    /// A newer release than this build is published, and taking the offer
    /// downloads it. Never true beside `update_ready`: a binary already
    /// waiting on disk is a restart, not a second download.
    pub release_available: bool,
    /// The tag it would fetch — `v0.1.0-alpha.5`. Both the chip and the row
    /// name it, because "an update is available" with no version is a claim
    /// you cannot look up, decline, or report a bug against.
    pub release_tag: String,
    /// Homebrew installed this binary, so the offer is `brew upgrade mesimon`
    /// and the row copies it rather than downloading (T-463).
    pub release_by_brew: bool,
    /// The update check follows the unstable channel (T-946): the machine's
    /// `release_channel`, or the running build's own where none is chosen.
    pub release_unstable: bool,
    /// The running build is an unstable one (its version says `unstable`).
    pub running_unstable: bool,
    /// A shell startup file has changed since the environment mesimon is
    /// handing to new panes was captured.
    pub shell_env_stale: bool,
    /// Reading the shell environment failed, so panes are getting the fallback.
    /// Offered on the same row, because "ask again" is the same act.
    pub shell_env_failed: bool,
    /// macOS has cut the private tmux server off from the checkout's folder
    /// (T-690): the daemon's `server_cut_off` notice stands, every agent
    /// dies at launch, and the one repair is a server restart.
    pub server_cut_off: bool,
    // ---- the agent tier (T-217) ----
    /// This board hands its sessions the MCP tool surface. Board state, per
    /// repo — the Settings row's label and detail are the only readers.
    pub mcp_tools: bool,
    /// Sessions this board starts carry the agent brief in their system
    /// prompt (T-224). Board state, per repo — the Settings row's label and
    /// the offer read it.
    pub system_prompt: bool,
    // ---- the board's own checkout (T-124) ----
    /// There is a repository under the board at all — the checkout has been
    /// sampled. `v` on the board diffs its uncommitted work (T-221), and
    /// where there is no repository the key is inert rather than a message.
    pub git_repo: bool,
    /// The diff belongs to the checkout, so upstream history is available.
    pub checkout_diff: bool,
    pub git_commits: bool,
    /// The push / pull list has a commit under its cursor to open.
    pub commit_row: bool,
    /// Somewhere to fetch from: the checkout's upstream, or on a workspace
    /// any repo compared with a remote (T-455). Gates `f` on the push /
    /// pull lists.
    pub git_fetchable: bool,
    /// A fetch is running now — the row stands down until it lands.
    pub git_fetching: bool,
    /// The row's detail, spelled by the app: `2 to push ∙ 1 to pull ∙ fetched
    /// 4m ago`. Words live here; the header carries the glyph form.
    pub git_fetch_note: String,
    /// The rail cursor is on a NOTE row, not a session.
    pub sel_note: bool,
    /// That note is one the board keeps for a published page (T-1410):
    /// Enter opens the page, `n` still edits the note.
    pub sel_note_page: bool,
    /// That note is one the board keeps for an agy artifact file (T-1410):
    /// Enter opens the file with the system's opener.
    pub sel_note_file: bool,
    /// The subject ticket has somewhere `^k` could look: a description
    /// (`notes[0]`) or a claude whose transcript can be read (T-307). The
    /// bodies are not on the board, so this is the cheap proxy for "there
    /// might be a link" — one that holds none still gets a status line,
    /// never an empty dialog.
    pub ticket_linkable: bool,
    /// The subject ticket's notes hold a link that leads somewhere (T-1132)
    /// — what names `^k` in the board's footer.
    /// Read off the bodies the summaries already fetch, so unlike
    /// `ticket_linkable` it is an answer, not a proxy; the agent's words
    /// and the pull requests `^k` also lists are not counted.
    pub ticket_note_links: bool,
    /// The subject ticket's notes hold a `Summary` section with at least one
    /// row (T-696), as the TUI's cache last read them — never the disk. What
    /// `^j` gates on.
    pub ticket_summarised: bool,
    /// The note reader's document is longer than its window (T-1139).
    pub reader_scrolls: bool,
    /// The note reader draws its lines unwrapped (`w`, T-1139).
    pub reader_unwrapped: bool,
    /// Unwrapped, a line is wider than the window, so `hl` has cells to
    /// scroll (T-1139).
    pub reader_sideways: bool,
    /// The note on the reader holds a link it can open (T-1139): `^n`
    /// walks them.
    pub reader_links: bool,
    /// The reader holds a raised hand's words (T-1786): `tab` goes back.
    pub reader_hand: bool,
    /// The link under the cursor of `^k`, or the one picked on the page or
    /// the reader, is a shell command (T-1141): `c`
    /// copies it; `^k`'s Enter opens nothing, a pick's asks the agent.
    pub link_command: bool,
    pub link_unresolved: bool,
    /// The forge has bound at least one pull request to the subject ticket
    /// (T-739), as the last snapshot said. What `^h` gates on.
    pub has_prs: bool,
    /// The row under `^h`'s cursor has an address, which is what a pull
    /// request is set aside by (T-2055), and it is set aside now.
    pub pr_address: bool,
    pub pr_aside: bool,
    /// The summary dialog's cursor row is a box (a task item), so Space has
    /// something to flip. False on a plain row, where it is inert.
    pub summary_on_task: bool,
    /// The summary dialog's cursor row holds a link the links dialog would
    /// list — a URL first, else a ticket key, a file, a picture — so Enter
    /// opens that rather than the note's line.
    pub summary_on_link: bool,
    /// Enter follows a resolved automatic checklist row.
    pub summary_on_child: bool,
    // ---- ticket screen ----
    /// The rail has a selected session.
    pub sel_session: bool,
    /// How many rows the ticket page's rail holds — the sessions, the
    /// `+ agent session` row when it stands, then every note. What `jk`
    /// gates on: a rail of one row is not a list to walk.
    pub ticket_rail_rows: usize,
    pub sel_sleeping: bool,
    pub sel_dead: bool,
    /// The selected rail session is a live shell (T-366): `x` closes it
    /// rather than parking it, and says so.
    pub sel_shell: bool,
    /// The rail cursor is on the `+ agent session` row (T-300) — the
    /// phantom row the rail carries while the ticket's claude seat is empty
    /// and it can still be filled. Enter there starts the session, which is
    /// why the row exists at all: the two spawn keys under an empty rail
    /// asked the reader to know which of `c` and `s` they wanted before
    /// they knew what either was.
    pub sel_new_agent: bool,
    /// The ticket's start is parked behind its worktree (T-1156): the
    /// press was made, and neither Enter nor Shift+Enter starts another.
    pub ticket_launching: bool,
    /// The ticket's agent's box holds words mesimon did not type (T-1156):
    /// a person's draft, a shell line, a paste. Shift+Enter would type over
    /// or beside them, so the page holds it and says why.
    pub ticket_box_held: bool,
    /// The rail cursor is on the ticket's terminal (T-366): the `!` shell,
    /// alive, a row under the sessions. Enter steps into it and `x` closes
    /// it; it is no session of the ticket (T-2030).
    pub sel_terminal: bool,
    /// The page's cursor is on a helper (T-2034): its session's row, the
    /// offer to start it, or a hand it raised. The ask words then name it,
    /// and the seat facts above (`ticket_has_agent`, `ticket_queued`, ...)
    /// are that helper's. `None` is the ticket's own agent.
    pub helper: Option<&'static HelperWords>,
    /// The rail cursor is on the offer to start `helper`.
    pub sel_helper_offer: bool,
    // ---- worktree ----
    pub has_worktree: bool,
    /// The SUBJECT ticket's workspace is still open to change: no session
    /// and no worktree binding yet (the daemon's `set_workspace` lock,
    /// mirrored). Shift+Tab sets it then — on the board, on the ticket
    /// page, and in the description editor, which is where it lived until
    /// T-309. It closes for good the moment work starts on the ticket.
    pub workspace_open: bool,
    /// The subject ticket has no agent at all — none live, parked or stopping,
    /// and no corpse an ask would resume — so `^r` can set its launch tier
    /// directly without disturbing a seat (T-1535).
    pub empty_seat: bool,
    /// That ticket asks for a worktree of its own (`WorkspaceStrategy`,
    /// defaulted). The hint names where the press would leave it, the way
    /// `t`'s does — so this is what tells the two words apart.
    pub workspace_worktree: bool,
    /// `m` would actually do something on the next press.
    pub merge_actionable: bool,
    pub merge_word: &'static str,
    /// The merge dialog's verb (T-431): what its `m` performs — `merge`,
    /// `ask the agent`, `tell the agent` — and empty while the merge itself
    /// is running, which is what withholds every key of the dialog until
    /// git answers.
    pub merge_confirm: &'static str,
    /// Space edits the name unless one of the two boxes has focus.
    pub duplicate_checkbox: bool,
    pub duplicate_copying: bool,
    // ---- diff ----
    pub two_pane: bool,
    pub worktree_present: bool,
    pub density_word: &'static str,
    // ---- text input ----
    /// The field is naming a NEW ticket, not renaming one. Only then is the
    /// workspace still open to change (it locks the moment work starts).
    pub composing: bool,
    /// The field is a prompt bound for a live agent, not a ticket title. It
    /// saves nothing and creates nothing, so every word the input scope
    /// spends on saving is wrong here — `enter` sends.
    pub prompting: bool,
    /// Something has been asked from this board before, so `↑` in a prompt
    /// field has somewhere to go. Gates the key AND its hint: a field with
    /// no history offers no history.
    pub prompt_history: bool,
    /// The ask field's ticket is a shared-checkout ticket, so Shift+Tab can
    /// make the ask WAIT for the checkout to go quiet (2026-09-04). Never a
    /// worktree ticket: its checkout is its own. A pane is NOT required
    /// since T-294 — the delivery wakes a parked claude, or starts one.
    pub ask_queueable: bool,
    /// The ask field's ring has an `immediately` stop (T-601): its ticket's
    /// agent is a Claude pane, where Claude Code's send-now can reach it.
    pub ask_immediate_able: bool,
    /// The ask field sits at `immediately` and its agent is mid-turn
    /// (T-1188): Enter interrupts it, and its word says how.
    pub ask_interrupts: bool,
    /// The ask field's words are a shell line (T-1211): Enter runs them in
    /// the agent's box.
    pub ask_shell: bool,
    /// The ask field's toggle sits at `queued` — Enter parks the words.
    pub ask_queued: bool,
    /// The ask field's toggle sits at `accept plan` (T-420): Enter accepts
    /// the agent's plan, and parks the words for the turn after it.
    pub ask_accepts_plan: bool,
    /// The ask field's target can take an `accept plan` (T-420): its agent
    /// is on the dialog or known to be planning, so Shift+Tab's ring has
    /// three stops, not two.
    pub ask_plan_able: bool,
    /// The ask field's target is ON its plan dialog (T-420): the field can
    /// do one thing there, accept, so Shift+Tab is inert and unhinted —
    /// `queued` beside a dialog reads as a choice and is not one (user,
    /// 2026-09-23: "queued doesn't make sense here and can confuse users").
    /// False for agy's bound artifact field (`ask_agy_plan`), where Shift+Tab
    /// cycles `accept plan / send plan back / now / queued`.
    pub ask_plan_ready: bool,
    /// The ask field is bound to a single witnessed agy plan artifact.
    pub ask_agy_plan: bool,
    /// The agy plan review field is set to `send plan back` (reject).
    pub ask_agy_review: bool,
    /// The open ask's choices count (2–9) while a decision's choices are
    /// listed, else 0 (T-1607, T-1633).
    pub answer_choices: u8,
    /// The open ask's answer takes a note (`n`): a decision, a step.
    pub answer_notes: bool,
    /// The open hand can be asked about (Shift+Enter): an open ask, or a
    /// hand of words alone whose conversation is known (T-1633).
    pub answer_clarifiable: bool,
    /// The text field is a written answer, not a question back.
    pub answer_writing: bool,
    /// The active hand text field supports clipboard pictures.
    pub answer_pictures: bool,
    /// The written answer's field is empty: its Shift+Enter asks the agent
    /// first rather than breaking a line (T-1633).
    pub answer_field_empty: bool,
    /// The open hand is one of words alone: its one row lowers it (T-1633).
    pub answer_lowers: bool,
    /// The open hand's cursor is on its question-back row (T-1633).
    pub answer_on_clarify: bool,
    pub answer_on_reply: bool,
    /// One of the open hand's text fields takes the keys (T-1633): its
    /// newline keys are offered, Alt+Enter where Shift+Enter is not spelled.
    pub answer_typing: bool,
    /// The open hand's words outlived its revision or the hand itself:
    /// `c` copies them (T-1633).
    pub answer_stale: bool,
    /// The open hand's detail runs past the room: `j`/`k` scroll it (T-1884).
    pub answer_scrolls: bool,
    /// ... and its field holds the keys: `pgdn`/`pgup` page it (T-1884).
    pub answer_pages: bool,
    /// The open hand is on the whole screen (T-1931): `tab` goes back.
    pub answer_full: bool,
    /// The focused hand opens in place with its detail on `tab` (T-1884).
    pub hand_detail: bool,
    /// The open hand is an answered one, opened to read (T-1884): it has no
    /// rows to choose or send.
    pub answer_reading: bool,
    /// The hand opened to read holds the person's answer: `c` copies it
    /// (T-1931).
    pub answer_said: bool,
    /// The open hand has stops, its links or a step's command: `^n` walks
    /// them (T-1931, Plan frame d).
    pub answer_links: bool,
    /// The ticket page's preview is full screen (T-2029), and the session it
    /// shows has raised hands for `↑` `↓`.
    pub page_full: bool,
    pub page_full_hands: bool,
    /// And messages of the person's for `h` `l` (T-2035).
    pub page_full_prompts: bool,
    /// The window has no room for the page's rail beside its preview, so the
    /// page is full screen and stays there (T-2180).
    pub page_forced: bool,
    /// Esc goes back to the page, or to its conversation, not to the board.
    pub page_back: bool,
    /// What `s` lists that full screen does not show (T-2180).
    pub page_list_word: &'static str,
    /// The cursor is on a NEEDS YOU row (T-1633): Shift+Enter there is the
    /// hand's, never the agent's ask field.
    pub hand_focused: bool,
    /// What Enter does on the open proposal's row (T-1573 S3, T-1836):
    /// `show` or `hide` a long `CROWN.md` diff, `edit note`, `approve`,
    /// `reject`; empty on a row where it does nothing.
    pub change_enter: &'static str,
    /// The terminal spells Shift+Enter itself (the kitty tier, or
    /// Terminal.app's Escape + Return): elsewhere the hints name Alt+Enter,
    /// whose Escape + Return is the same atom (T-1633).
    pub shift_enter_native: bool,
    /// The agy plan review field is at `accept plan` with follow-up words typed.
    pub ask_accepts_plan_words: bool,
    /// The ask field's (or the ask room's) words are bound for ONE ticket's
    /// agent, not a column's seats (T-853): a picture belongs to a ticket,
    /// so only there can one be pasted into the words.
    pub ask_ticket: bool,
    /// The ask field is open on the ticket page (T-1262): `^]` leaves the
    /// page with its words kept, where the board's field has no page to
    /// leave.
    pub page_asking: bool,
    /// The ticket page's ask field lists the agent's commands (T-1761):
    /// Tab takes the picked row, Enter takes it unless the field holds it
    /// whole, `↑`/`↓` pick, Esc shuts the list and keeps the words.
    pub ask_menu: bool,
    /// The list is open on a name it does not hold: Enter sends it as typed.
    pub ask_menu_unknown: bool,
    /// With the list open, Enter sends rather than completes.
    pub ask_menu_sends: bool,
    /// Tab would change the field: the picked row is not in it as written.
    pub ask_menu_tab: bool,
    /// The list has more than one row for `↑`/`↓` to walk.
    pub ask_menu_walk: bool,
    /// The ticket page keeps a draft its ask field was left with (T-1262):
    /// Shift+Enter opens the field on it.
    pub ticket_draft: bool,
    /// A claude is mid-turn in the subject ticket's shared checkout, so a
    /// press that would START or WAKE a session there stops and asks first
    /// (T-294). The TUI's own read of `quiet::is_working`, and a HINT: it
    /// decides whether a field opens, never how the words are delivered.
    /// False on a worktree ticket — its checkout is its own.
    pub checkout_busy: bool,
    /// The subject ticket's first waiting ask (not yet pasted) is the
    /// person's own words (T-1872): Shift+Enter reopens the field on it, a
    /// blank Enter there drops it, `^y` sends it now and `^u` drops it.
    /// Anyone else's words that go by themselves are no key's.
    pub ticket_queued: bool,
    /// That ask is HELD (`Pending::is_held`, T-551): it waits on a person's
    /// send — the crown's or a linked board's words, or a follow-up a
    /// question stopped — and nothing delivers it otherwise, so `^y` says
    /// `send`, not `send now`. `^y` and `^u` act on it; the field does not
    /// open on it unless it is the person's own.
    pub ticket_held: bool,
    /// The subject ticket's agent never got its first prompt (T-570,
    /// `SessionRecord::unsent_words`): Shift+Enter resends it, with no
    /// field — the words are the brief and what rode with it.
    pub ticket_unsent: bool,
    /// The subject ticket's agent sits on its plan dialog — `≡` on the card
    /// (T-420): Shift+Enter's field opens at `accept plan`, and a blank
    /// Enter there presses the harness's own default on the dialog.
    pub ticket_plan_ready: bool,
    /// The subject ticket's agent sits on its harness's folder trust dialog
    /// (T-844): `RequiresAction { Trust }`, TRUST on the card. `w` presses
    /// the dialog's own Yes for the person; Enter still attaches.
    pub ticket_trust_ready: bool,
    pub codex_trust: bool,
    /// The subject ticket's agent is KNOWN to be planning without a dialog
    /// up yet: its argv carries plan mode (T-420). A queued ask there
    /// defaults to accepting the plan it ends on; Shift+Tab flips it. A
    /// session that entered plan mode from inside its pane is not known.
    pub ticket_planning: bool,
    /// The text field's launch can take PLAN MODE (T-434): the composer,
    /// or the ask field on a seat whose next turn mesimon starts — empty (a
    /// start), parked (a wake), or a live agent between turns (a claude
    /// parked and woken with the flag, a codex given `/plan`, T-847). Never
    /// a seat already planning (`ticket_plan_able`: the field is about
    /// accepting then), never a column.
    pub plan_able: bool,
    /// The field's `^p` is ON: the launch it ends in runs in plan mode. The
    /// row under the field says so; the hint says what the next press does.
    pub plan_armed: bool,
    // ---- agent tiers (T-443) ----
    /// `^n` has somewhere to go: the subject ticket's ring (or the field's)
    /// holds more than the tier it is on.
    pub tier_cycle: bool,
    /// The Default tier row: the tier this board starts a ticket on, in
    /// either scope (T-751), its launch in words, whether the board sets
    /// one and the machine's name.
    pub tier_default: String,
    pub tier_default_summary: String,
    pub tier_default_here: bool,
    pub tier_machine_default: String,
    /// The Tiers door's label: the names the list holds, in its scope.
    pub tier_names: String,
    /// Which providers a column may need settings for: the default tier's
    /// and every tier a person made. The column dialog shows a provider's
    /// rows while it is in use — Claude's unless nothing uses it, Codex's
    /// only where something does, which is what a bare `Ctx` reads as.
    pub claude_unused: bool,
    pub codex_in_use: bool,
    /// agy's rows, as Codex's: only where a tier the board can start uses
    /// it (T-1234).
    pub agy_in_use: bool,
    /// The tiers list's Enter word for the row under the cursor, and the
    /// tier page's; empty is inert. `tier_on_step` is the page's cursor on
    /// a row `h`/`l` steps (provider, effort, a model ring of more than one
    /// stop); `tier_on_model` on the Model row, where `i` types a name.
    pub tiers_enter_word: &'static str,
    pub tier_edit_enter_word: &'static str,
    pub tier_on_step: bool,
    pub tier_on_model: bool,
    /// `r` on an agy tier's page (T-1327): no `agy models` read is already running.
    pub tier_models_refresh: bool,
    /// The tiers list's cursor is on a tier its scope orders, beside another
    /// one (T-562): the machine's tiers, or a board's own.
    pub tier_can_nudge: bool,
    // ---- the board's helpers (T-2039) ----
    /// The Helpers door's label: their names, space-joined.
    pub helper_names: String,
    /// What Enter does on the helpers list's row, or on a helper's page;
    /// empty is inert.
    pub helpers_enter_word: &'static str,
    // ---- linked boards (T-733) ----
    /// The Reaches boards door's label: the names of the boards this one
    /// reaches, space-joined; empty where it reaches none.
    pub crown_links: String,
    // ---- import (T-1532) ----
    /// The Import door's word: how many other boards are open, or that the
    /// walk is still looking.
    pub import_word: String,
    /// What Enter does on the import row under the cursor; empty where it
    /// does nothing.
    pub import_enter_word: &'static str,
    /// The import's switches page is on screen: Space switches.
    pub import_switches: bool,
    /// The boards list's Enter word for the row under the cursor (`link`,
    /// `unlink`, `unlink ∙ enter again confirms`, `type a folder`); empty is
    /// inert.
    pub boards_enter_word: &'static str,
    // ---- search (T-349) ----
    /// The picker is up. Every binding in its scope is gated on it, so a bare
    /// `Ctx` hints none of them — the tag picker's `tag_naming` rule.
    pub searching: bool,
    /// How many tickets the query currently means. Enter and the motions
    /// stand down at zero: a picker showing `no matches` offers no row to go
    /// to, and the footer must not promise one.
    pub search_hits: usize,
    /// Archived tickets are in the list (the default). The toggle names
    /// where the press LEAVES the picker, `t`'s idiom.
    pub search_archived: bool,
    // ---- tags ----
    /// A tag name is being typed. While true every binding in the tag tail
    /// stands down, so the digits are text and not axis picks.
    pub tag_naming: bool,
    /// The cursor is on a real tag, not the `+ new` cell — so there is
    /// something to wear, recolour, rename or delete.
    pub tag_on_entry: bool,
    pub picking_blocked_tags: bool,
    /// The cursor's tag is already on this ticket, so Enter takes it off.
    pub tag_worn: bool,
    /// At least one group holds at least one tag. The quick-cycle digits
    /// share a single binding, so `avail` cannot speak for one group — an
    /// empty board of tags is the only state where every digit is inert, and
    /// `^t` is still how the first tag gets made.
    pub tags_exist: bool,
    /// `d` is armed: the next `d` deletes that tag board-wide.
    pub tag_forget_armed: bool,
    // ---- snooze ----
    /// The armed preset's label (`1h`, `tomorrow 9:00`…) while the snooze
    /// chord is up, so Enter's hint can name the pick; empty otherwise.
    /// Static because a hint is — the presets are a fixed ring.
    pub snooze_word: &'static str,
    /// A woken ticket returns lit (the preference; the menu row flips it).
    pub snooze_needs_you: bool,
    /// The tmux status line sits at the top of a pane (the preference; the
    /// Settings row flips it).
    pub status_top: bool,
    /// The Terminal rows' words (T-492): what the tab reads (`TabTitle::name`,
    /// empty in a bare `Ctx`), whether that is on at all, and the switches.
    pub tab_title_word: &'static str,
    pub tab_title: bool,
    pub tab_title_needs_you: bool,
    pub tab_title_focus: bool,
    pub tab_progress: bool,
    /// iTerm2's tab wears the theme's hint-line colour (T-528).
    pub tab_theme: bool,
    /// iTerm2's needs-you colour (`TabColor::name`, empty in a bare `Ctx`).
    pub tab_color_word: &'static str,
    pub tab_subtitle: bool,
    pub tab_icon: bool,
    /// The usage line's settings (T-327), as the rows label themselves: what
    /// it shows, its windows, when it names a reset, its providers.
    pub usage_line_word: &'static str,
    pub usage_5h: bool,
    pub usage_week: bool,
    pub usage_model: bool,
    pub usage_resets_word: &'static str,
    pub usage_claude: bool,
    pub usage_codex: bool,
    pub usage_agy: bool,
    /// A read is in flight: `r` would only start a second.
    pub usage_reading: bool,
    /// The cards' corner shows each ticket's cost, not its age (`$`).
    pub card_cost: bool,
    /// The period that cost counts (T-1894): `all`, `today` or `week`.
    pub cost_period_word: &'static str,
    /// Where the chosen period begins, when it is not local midnight (a
    /// half-hour zone: `00:30`), so the row can say why.
    pub cost_since: Option<String>,
    /// The daemon cannot count a period: the board shows all time.
    pub cost_period_unsupported: bool,
    /// The board is drawn as a table (T-1240).
    pub board_table: bool,
    pub agent_screen: &'static str,
    /// How a ticket's summary shows on its card (T-696): `full`, `hover`
    /// or `none` — the row's word.
    pub summary_word: &'static str,
    /// The Usage dialog has ticket rows to select and open.
    pub usage_tickets: bool,
    /// The standing warnings in the count (T-2177): none hides the chip,
    /// the key and the menu row together.
    pub warnings: usize,
    /// What the Warnings dialog's selected row offers: Enter fixes it,
    /// Enter opens its ticket, `r` tests it again (and one is out), `c`
    /// has a command or a path to copy, `x` may hide it, and its words run
    /// past the dialog's foot.
    pub warning_fixes: bool,
    pub warning_opens: bool,
    pub warning_checks: bool,
    pub warning_checking: bool,
    pub warning_copies: bool,
    pub warning_hides: bool,
    pub warning_more: bool,
    pub cost_view: Option<CostView>,
    pub cost_parent: bool,
    /// The board runs in iTerm2, directly (no outer tmux): the rows that
    /// only iTerm2 answers say so when it is not.
    pub iterm2: bool,
    /// And that iTerm2 is 3.7 or later, which the session-status rows (the
    /// dot, the subtitle) and the icon need — 3.6 ignores both escapes.
    pub iterm2_status: bool,
    /// iTerm2 bounces its dock icon when an agent needs you (T-492).
    pub notify_dock_bounce: bool,
    /// The terminal posts the banner, not mesimon's helper (T-676).
    pub notify_via_terminal: bool,
    /// And the terminal the board runs in can post one (iTerm2, kitty,
    /// WezTerm or Ghostty, directly): the row says so when it cannot.
    pub terminal_posts: bool,
    /// Hold this machine awake while an agent is mid-turn (T-288) — the
    /// preference; the Settings row flips it.
    pub keep_awake: bool,
    /// Hold this machine awake on AC power for 15 minutes after interactive
    /// Remote Control use (T-1527) — global preference.
    pub keep_awake_remote: bool,
    /// The idle snake (T-870): the preference the Settings row flips, and
    /// whether a person holds the snake now (its steering keys are theirs)
    /// rather than the cpu.
    pub idle_snake: bool,
    /// Board Enter opens the ticket page on every card when set.
    pub enter_ticket_page: bool,
    pub game_human: bool,
    /// The header chip the cursor is on, while the header has it.
    pub header_chip: HeaderChip,
    /// Remote Control is on, so the header draws its mark (T-641) and the
    /// mark is a chip the header's cursor can stand on (T-666).
    pub remote_mark: bool,
    /// The board names its merge workflow on its top row (T-811): pull
    /// requests, or main while the merge train is armed.
    pub workflow_mark: bool,
    /// This board reaches another (T-733), so the header counts them and
    /// the count is a chip (T-905).
    pub links_mark: bool,
    /// And whether anything on this machine CAN hold it: false where the
    /// ladder found no rung, or `MESIMON_CAFFEINATE=off` said not to. False
    /// in a bare `Ctx` and in every test app, where no keeper was ever
    /// built — so the row keeps its plain words in a golden, the
    /// `editor_word` rule.
    pub keep_awake_barred: bool,
    /// The day the week starts on — `snooze::Weekday::name()`, so the ring's
    /// last rung and the Settings row agree on the word. Empty in a bare
    /// `Ctx` (the row falls to a plain label); `App::ctx` always sets it.
    pub week_start_word: &'static str,
    /// The notification preferences (T-282), each one row's word. `notify`
    /// gates the other five: an off list is a single row.
    pub notify: bool,
    pub notify_done: bool,
    pub notify_focused: bool,
    pub notify_in_pane: bool,
    pub notify_crown: bool,
    pub notify_words: bool,
    /// The two sound names — `notify::Sound::name()`, so the row, `doctor`
    /// and the ring agree on the spelling. Empty in a bare `Ctx`;
    /// `App::ctx` always sets them.
    pub notify_sound_needs_you: &'static str,
    pub notify_sound_done: &'static str,
    /// The Settings dialog's scope switch (T-361): offered where a row can
    /// be set for this board, and which side it is on. `board_overrides` is
    /// every key this board sets, each with the MACHINE's word for it, so a
    /// row's detail can say what inheriting would give back.
    pub pref_scope_offered: bool,
    pub pref_scope_board: bool,
    pub board_overrides: Vec<(PrefKey, &'static str)>,
    /// The merge train preference (the row's word), and whether the daemon
    /// says it is ARMED — the row's detail says `arming…` between the two.
    pub merge_train: bool,
    pub merge_train_notice: bool,
    /// How often the board fetches the remote (T-739): the pref's word,
    /// `off`, `1m`, `5m` or `15m`.
    pub fetch_every_word: &'static str,
    pub merge_train_armed: bool,
    /// The train can reach the subject ticket: an attached worktree binding
    /// on it, and the train on (the preference, or the daemon saying it is
    /// armed). What makes `t` worth offering (T-227).
    pub train_reaches: bool,
    /// The subject ticket wears `manual_merge`: the train leaves it alone,
    /// and `t` puts it back on.
    pub manual_merge: bool,
    /// The subject ticket wears the crown (T-411): `^o` takes it off rather
    /// than putting it on.
    pub crowned: bool,
    // ---- editor ----
    /// The note editor is up. Every editor binding is gated on it.
    pub editing: bool,
    /// The editor is composing a NEW ticket (title + description), so the
    /// composer's keys — workspace, tags — are live in it.
    pub editor_composing: bool,
    /// The editor holds an ASK (T-380): the one-line field's prompt in the
    /// bigger room. Nothing in it is saved — `^s` sends, `^S` and `^t` are
    /// off, and Shift+Tab is the field's own now/queued toggle.
    pub editor_asking: bool,
    /// The cursor is in the body, not the title line.
    pub editor_body: bool,
    /// The editor holds changes not yet saved.
    pub editor_dirty: bool,
    /// The editor is on a user-authored `CROWN.md` file (T-1515), or on a
    /// helper's prompt (T-2039): text of no ticket's, which takes no
    /// picture, tier or workspace.
    pub editor_crown_doc: bool,
    /// The ticket page's rail cursor is on a `♛ CROWN.md` row (T-1515).
    pub sel_crown_doc: bool,
    /// The rail cursor is on a ghost `CROWN.md` row: a missing global or
    /// board playbook on the crowned ticket (T-1557).
    pub sel_crown_ghost: bool,
    /// The last frame's reading zone drew the ghost's starter, so `enter`
    /// adds it as shown; otherwise `enter` opens it in the editor (T-1557).
    pub crown_ghost_previewed: bool,
    /// The ghost's preview shows the daemon's refusal: `enter` reads the
    /// path again, and a starter it can then add is shown first (T-1557).
    pub crown_ghost_refused: bool,
    /// `PrefKey::CrownOffer` resolved value (T-1554).
    pub crown_offer: bool,
    /// The board cursor is on the *Add a crown* card (T-2079): Enter makes
    /// one, `d d` deletes the card.
    pub crown_card: bool,
    /// The open field stands under a new crown's examples (T-2079).
    pub crown_examples: bool,
    /// On the board with no ticket under the cursor, and this board has no
    /// crown and could have one: `^o` makes it (T-2079).
    pub new_crown: bool,
    /// Summary word for present `CROWN.md` files in Settings › Crown › Playbook:
    /// `""`/`"none"`, `"global"`, `"board"`, or `"global + board"` (T-1554).
    pub crown_playbook_word: &'static str,
    /// `Mode::CrownOffer` / `Mode::CrownPlaybook` is targeting `CrownScope::Board` (T-1554).
    pub crown_offer_board: bool,
    /// `Mode::CrownPlaybook`'s selected scope already exists on disk (T-1554).
    pub crown_offer_exists: bool,
    /// `Mode::CrownPlaybook`'s wrapped preview overflows the terminal height (T-1554).
    pub crown_offer_scrolls: bool,
    /// `Mode::CrownPlaybook` was opened from Settings › Crown › Playbook (T-1554).
    pub crown_offer_from_settings: bool,
    /// `Mode::CrownPlaybook` is waiting for a refreshed active `CROWN.md` body (T-1554).
    pub crown_playbook_loading: bool,
    /// `Mode::CrownPlaybook`'s last read got no answer: `enter` reads again
    /// and draws what it found, and saves nothing (T-1557).
    pub crown_playbook_unread: bool,
    /// The editor is on a note that exists, of a ticket with more than one
    /// (T-440): `tab` walks to the next.
    pub editor_cycles: bool,
    /// The program `^g` hands the note's body to — the basename of
    /// `$VISUAL`, else `$EDITOR`, else `vi` — as the footer's word for it
    /// (`^g nvim`). Empty means no external editor is wired up (every test
    /// app, so a developer's own `$EDITOR` never reaches a golden), and the
    /// key is inert and unhinted.
    pub editor_word: &'static str,
    /// The Settings row's pick (T-864): `auto` or an editor's name. Empty
    /// in a bare `Ctx`, which the row reads as `auto`.
    pub editor_pick: &'static str,
    /// Where `auto`'s editor came from (`external::Source::words`), or
    /// empty where nothing was looked for (every test app).
    pub editor_from: &'static str,
    /// The editor opens a window of its own and the board waits for its
    /// tab to close.
    pub editor_window: bool,
    // ---- the column under the cursor (T-117) ----
    /// The board cursor rests on a column HEADER — `k` off the top card, or
    /// an empty column, whose only position is its header. No ticket is
    /// selected, so every ticket verb stands down, and four verbs take the
    /// column as their subject instead: Enter (its settings), `r` (rename),
    /// `HJKL` (move the column), `d` (delete). The hint word switches on
    /// this; the column NAME is not a hint (a hint is a `&'static str`) and
    /// goes in the status line and the dialog's title.
    pub col_header: bool,
    /// The column settings dialog's rows read the column they are on off
    /// these (a `MenuItem` label is a plain `fn(&Ctx)`, so the column is
    /// mirrored here rather than captured). `col_name` and the two rule
    /// targets are the user's own words, so they are `String`s; the rest are
    /// words from a fixed set.
    pub col_name: String,
    /// The column's description (T-467), the user's words; empty when none.
    pub col_description: String,
    /// The dialog is on a column that does not exist yet (`O`): only the
    /// Name row stands.
    pub col_new: bool,
    /// The cursor is on the dialog's `Sort once` row, where `h`/`l` step the
    /// order and Enter runs it.
    pub col_on_sort: bool,
    pub col_sort_word: &'static str,
    pub col_collapse_word: &'static str,
    /// The column's width word (T-1135): `S`, `M`, `L` or `XL`. On a
    /// stacked pair both words are the upper column's (T-1465).
    pub col_width_word: &'static str,
    /// The column to the dialog column's left (T-1465); empty on the first.
    pub col_left: String,
    /// The dialog column is stacked under `col_left`.
    pub col_stacked: bool,
    /// The other column of the dialog column's pair; empty when it is
    /// alone. Collapsed and Width then belong to both.
    pub col_pair: String,
    pub col_workspace_word: &'static str,
    pub col_claude_mode_word: &'static str,
    pub col_codex_sandbox_word: &'static str,
    pub col_codex_approval_word: &'static str,
    pub col_agy_mode_word: &'static str,
    /// What `inherit` resolves to — the user's own default mode, off the
    /// snapshot. Empty when unknown.
    pub col_inherit_mode: String,
    pub col_tools_word: &'static str,
    pub col_on_working: String,
    pub col_on_done: String,
    pub col_on_merged: String,
    pub col_on_ticked: String,
    /// The column's own idle park in minutes; zero is off (T-543).
    pub col_sleep_after: u32,
    pub col_free_worktree: bool,
    pub col_requires_merge: bool,
    /// The column refuses entry unless the pipeline passed (T-739).
    pub col_requires_pipeline: bool,
    /// What lands a ticket here on its own (T-739): `Arrival::word`.
    pub col_arrives_word: &'static str,
    /// The environment the column waits for, when `deployed to`.
    pub col_arrives_env: String,
    /// `ColumnSettings::requires_ticked` (T-735).
    pub col_requires_ticked: bool,
    pub col_blocked_tags: String,
    /// `ColumnSettings::refuses_new` (T-764).
    pub col_refuses_new: bool,
    pub col_train_word: &'static str,
    /// Live tickets in the dialog's column: a delete is refused while any.
    pub col_live: usize,
    /// A seat in the cursor's column can take an `accept plan` (T-429): its
    /// agent is on the plan dialog or known to be planning. The header's
    /// field then opens at `accept plan` and offers the stop, and every
    /// plan-able seat in the column parks with the flag on Enter.
    pub col_plan_able: bool,
    // ---- terminal ----
    /// The terminal answered the kitty-protocol probe. Shift+Enter can also
    /// be supported independently through `legacy_shift_enter`; that does
    /// not admit the other ambiguous Shift+Control chords.
    pub rich_keys: bool,
    /// Escape + Return is a distinct legacy Shift+Enter spelling.
    pub legacy_shift_enter: bool,
    // ---- board sharing (T-334) ----
    /// This machine has a relay identity (`Snapshot.team.device`).
    pub team_signed_in: bool,
    /// This board is shared or joined; `team_owner` when this daemon owns it.
    pub team_shared: bool,
    pub team_owner: bool,
    /// Active members, this machine included.
    pub team_members: usize,
    /// The sync word: `synced` | `syncing` | `offline` | `frozen` | `gone`
    /// | `error`. Empty when the board is not shared.
    pub team_sync: String,
    /// What Enter does on the sharing dialog's row under the cursor —
    /// `edit`, `sign in`, `publish`, `invite`, `copy`, `remove`, `join`,
    /// `open`, … — or empty where the row is only read (a heading, your
    /// own member row, this board's own row).
    pub sharing_enter_word: &'static str,
    /// What Enter does on Remote Control's page (T-2071), empty where there
    /// is nothing to press, and what Esc does there.
    pub remote_enter: &'static str,
    pub remote_esc: &'static str,
    /// The page has one or two choices: it is walked as any list is, and
    /// says nothing of it.
    pub remote_short: bool,
    /// The page has the two assistants' steps to go between.
    pub remote_sides: bool,
    pub remote_account: bool,
    /// On for this board with nothing connected: `x` turns it off.
    pub remote_idle: bool,
    /// The three words are being typed, and whether `?` has them explained.
    pub remote_words: bool,
    pub remote_why: bool,
    // ---- a joined board (T-335) ----
    /// This board is a joined team board on a root with no checkout: no
    /// sessions, no worktrees, no git, no merges. `Binding::live` stands
    /// every repository verb down on it, unhinted, in one place.
    pub content_only: bool,
    /// This device is a viewer on the board: it reads and cannot edit, and
    /// `Binding::live` stands every ticket edit down. The footer's sync
    /// clause says why.
    pub team_viewer: bool,
    /// The owner's display name, for a joined board's menu row.
    pub team_owner_name: String,
    /// Boards this device belongs to, as the relay lists them.
    pub team_boards: usize,
    /// Whether the build channel and environment enable board sharing
    /// (`team::enabled`). When off, the menu's `Sharing` row is Remote Control's
    /// alone, or not a row. The daemon holds the same gate: it refuses a
    /// share or a join and syncs no board already shared or joined.
    pub teams: bool,
    pub mesophon: bool,
}

impl Ctx {
    /// The terminal can spell Shift+Enter: the kitty probe answered, or it
    /// sends Escape + Return. The off-floor clause every `ShiftEnter`
    /// binding is gated on; the Ctrl+Shift chords stay on `rich_keys`.
    pub fn shift_enter(&self) -> bool {
        self.rich_keys || self.legacy_shift_enter
    }

    /// Terminal.app reports its native Shift+Enter as Escape + Return.
    /// Everywhere else without rich keys name the explicit Alt chord.
    pub fn spell(&self, key: &'static str) -> &'static str {
        if key == "shift+enter" && !(self.rich_keys || self.shift_enter_native) {
            "alt+enter"
        } else if key == "↑" && self.crown_examples && !self.ask_menu_walk {
            "↑↓"
        } else {
            key
        }
    }

    /// Live (non-archived) subject ticket with an empty seat and no launch
    /// parked (`T-1535`).
    pub fn unstarted(&self) -> bool {
        !self.ticket_archived && self.empty_seat && !self.ticket_launching
    }
}

/// The four `_word` fields are the hint's text when the verb is live, and
/// empty by default; the hint supplies the plain word then.
fn or<'a>(word: &'a str, fallback: &'a str) -> &'a str {
    if word.is_empty() {
        fallback
    } else {
        word
    }
}

/// A hint word, or `""` to stay silent while still being bound.
type Hint = fn(&Ctx) -> &'static str;
/// Whether the binding applies right now.
type Avail = fn(&Ctx) -> bool;

pub struct Binding {
    /// Every atom that triggers this verb, primary first.
    pub keys: &'static [Key],
    pub verb: Verb,
    /// How the key is spelled in hints — `"hjkl"`, `"> <"`, `"D"`. A chord
    /// prefix shows only itself (`d`, `a`): pressing it swaps the footer to
    /// the tail's own scope, which then names the key still to press. Nothing
    /// ever renders `d d`.
    pub show: &'static str,
    pub hint: Hint,
    pub avail: Avail,
    pub class: Class,
    pub group: Group,
    /// Does this action change board state? The `--observer` client (D22) is
    /// the `mutates == false` subset, generated from this field.
    pub mutates: bool,
    /// Footer priority: lower comes first, 0 means overlay-only. The footer
    /// fills to the terminal width in this order.
    pub prio: u8,
}

impl Binding {
    fn verb_for(&self, ctx: &Ctx) -> Verb {
        if self.verb == Verb::CopyTicket && lowercase_collect(ctx) {
            Verb::CollectTicket
        } else {
            self.verb
        }
    }

    /// A first Alt+Enter supplies the legacy capability before resolution.
    /// Preview that event for ask/start hints only, with all other guards
    /// (including hand focus and repository access) still checked by live.
    fn hinted(&self, ctx: &Ctx) -> bool {
        if !ctx.shift_enter() && matches!(self.verb, Verb::Prompt | Verb::SaveStart) {
            self.live(&Ctx { legacy_shift_enter: true, ..ctx.clone() })
        } else {
            self.live(ctx)
        }
    }

    /// Does this binding apply right now? The binding's own predicate, and
    /// then the two board-wide rules a joined team board adds (T-335), kept
    /// here so no binding has to remember them:
    ///
    /// - a **content-only** board (a joined board with no checkout) has no
    ///   sessions, worktrees, git or merges, so every binding in
    ///   `Group::Sessions` and `Group::Worktree` and every git verb stands
    ///   down — except a list dialog's own Enter, which is a row's, not a
    ///   session's;
    /// - a **viewer** reads and cannot edit, so every ticket mutation
    ///   stands down.
    ///
    /// Every reader of a binding's availability — `resolve`, the footer, the
    /// overlay, `hint_for` — asks this and never `avail` directly, which is
    /// what makes a hidden key an inert one.
    pub fn live(&self, ctx: &Ctx) -> bool {
        if !(self.avail)(ctx) {
            return false;
        }
        if ctx.content_only && needs_repository(self) {
            return false;
        }
        if ctx.team_viewer && edits_content(self) {
            return false;
        }
        true
    }
}

/// A binding a viewer may not have: every ticket mutation, and the chord
/// prefixes whose only tail is one — a tail that can do nothing is a dead
/// end, not a chord.
fn edits_content(b: &Binding) -> bool {
    (b.mutates && b.group == Group::Ticket)
        || matches!(
            b.verb,
            Verb::DeletePrefix
                | Verb::ArchivePrefix
                | Verb::SnoozePrefix
                | Verb::PrAsidePrefix
                | Verb::Duplicate
                | Verb::TagPrefix
        )
}

/// A binding that means nothing without a checkout: a session, a worktree,
/// the diff, a fetch, a merge — anything a board with no repository behind
/// it cannot do. A dialog's Enter (`Verb::Act`) is the row's, whatever group
/// the ticket page files it under.
fn needs_repository(b: &Binding) -> bool {
    if b.verb == Verb::Act {
        return false;
    }
    matches!(b.group, Group::Sessions | Group::Worktree)
        || matches!(
            b.verb,
            Verb::OpenDiff
                | Verb::GitFetch
                | Verb::GitCommits
                | Verb::OpenCommit
                | Verb::Terminal
                | Verb::Peek
                | Verb::PeekAll
                | Verb::ExternalDrawer
        )
}

impl MenuItem {
    /// The row's own predicate, then the content-only rule: a row about
    /// sessions, the shell environment or the agent brief is not offered on
    /// a board that cannot run one.
    pub fn live(&self, ctx: &Ctx) -> bool {
        if !(self.avail)(ctx) {
            return false;
        }
        if ctx.content_only
            && matches!(
                self.verb,
                Verb::ExternalDrawer
                    | Verb::SleepAllDone
                    | Verb::ReloadShellEnv
                    | Verb::RestartServer
                    | Verb::ManualMerge
                    | Verb::MergeConfirm
                    | Verb::Crown
            )
        {
            return false;
        }
        true
    }
}

/// `^y`'s word (T-551). `now` is the contrast with the queue's own
/// delivery — a person's ask goes by itself when the checkout is quiet, and
/// the key only hurries it. A HELD ask has no later: nothing sends it but
/// this key, so `send now` would promise a delivery that never comes, and
/// the card's row under `you send` is 22 cells, which `^y send ∙ ^u take
/// back` fills exactly.
fn send_hint(c: &Ctx) -> &'static str {
    if c.ticket_held {
        "send"
    } else {
        "send now"
    }
}

/// The workspace toggle's word on the board and the ticket page (T-309), and
/// the one place the two screens can agree. It names the DESTINATION — `t`'s
/// idiom — because the card's mark and the page's state row already say where
/// the ticket stands. EMPTY while the press cannot act: the choice is locked.
/// The key stays live there so it can say why; only the hint stands down.
/// (A workspace of repositories held it too until T-368: a worktree there
/// now cuts one worktree per nested repo.)
/// `C`'s word (T-1579): what this press does to the ticket.
fn collect_hint(c: &Ctx) -> &'static str {
    if c.subject_collected {
        "uncollect"
    } else {
        "collect"
    }
}

/// `C` collects a live ticket, never an archived one (a snooze is an archive
/// with a deadline), and never while a link is picked.
fn collect_avail(c: &Ctx) -> bool {
    c.has_ticket && !c.ticket_archived && !c.link_picked
}

/// Shift widens `c` (T-1579): many tickets instead of one. Overlay-only
/// like `c`; while a collection exists the footer's Esc says so. Inert
/// under a picked link, so `c` and `C` never name two things.
const COLLECT: Binding = Binding {
    keys: &[Key::Char('C')],
    verb: Verb::CollectTicket,
    show: "C",
    hint: collect_hint,
    avail: collect_avail,
    class: Class::Plain,
    group: Group::Ticket,
    mutates: false,
    prio: 0,
};

fn lowercase_collect(c: &Ctx) -> bool {
    c.collected > 0 && collect_avail(c)
}

/// Lowercase `c` follows the copy cycle until a collection is open.
fn copy_hint(c: &Ctx) -> &'static str {
    if lowercase_collect(c) {
        return collect_hint(c);
    }
    match c.copy_step {
        0 => "copy id",
        1 => "copy title",
        _ => "copy id + title",
    }
}

/// The page's words about one helper (T-2034), with its name where the ticket
/// agent's say `agent`. A hint is a `&'static str`, so each name's words are
/// made once and kept: a board has a handful of names, each of them bounded.
#[derive(Debug, PartialEq, Eq)]
pub struct HelperWords {
    pub name: String,
    ask: String,
    heading: String,
    wake_ask: String,
    resume_ask: String,
    start: String,
    start_ask: String,
}

impl HelperWords {
    /// `name`'s words. The name is drawn as given: the caller scrubs it.
    pub fn of(name: &str) -> &'static HelperWords {
        static KEPT: std::sync::Mutex<Vec<&'static HelperWords>> =
            std::sync::Mutex::new(Vec::new());
        let mut kept = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(words) = kept.iter().find(|w| w.name == name) {
            return words;
        }
        let words: &'static HelperWords = Box::leak(Box::new(HelperWords {
            name: name.to_string(),
            ask: format!("ask {name}"),
            heading: format!("ASK {}", name.to_uppercase()),
            wake_ask: format!("wake + ask {name}"),
            resume_ask: format!("resume + ask {name}"),
            start: format!("start {name}"),
            start_ask: format!("start + ask {name}"),
        }));
        kept.push(words);
        words
    }

    /// An ask field on this helper, empty: `ask reviewer`.
    pub fn ask(&self) -> &str {
        &self.ask
    }

    /// The same ask grown into the editor: `ASK REVIEWER`.
    pub fn heading(&self) -> &str {
        &self.heading
    }
}

/// The ask key's word for ONE seat, at every stage of it: the board card's
/// Shift+Enter and the ticket page's (T-476) say the same thing, because
/// they open the same field on the same seat.
///
/// A parked agent has no box to type into, and until 2026-09-04 that left
/// the key inert there — `c`, wait, come back, ask. Now the press opens the
/// same field and the daemon wakes the agent on the way (user: "ask claude
/// on sleeping agent auto wakes it for the user"); the hint says the extra
/// thing it does. Live but paneless is exactly Sleeping.
fn ask_hint(c: &Ctx) -> Option<&'static str> {
    Some(if c.ticket_unsent {
        // The launch's words never reached the agent (T-570): the press
        // sends them again rather than opening a field.
        "resend"
    } else if c.ticket_queued {
        "edit the queued ask"
    } else if c.ticket_draft {
        // Words `^]` kept when the page was left mid-ask (T-1262): the
        // collapsed box's one sign of them, the field opens on them.
        "edit draft"
    } else if c.ticket_plan_ready {
        // The agent is on its plan dialog (T-420): the field opens at
        // `accept plan`, a blank Enter presses the harness's default, words
        // wait for the turn after. The same shape as `start + ask`: the
        // extra thing the press does, then the ask.
        "accept plan + ask"
    } else if c.ticket_has_agent && !c.ticket_promptable {
        c.helper.map_or("wake + ask agent", |h| &h.wake_ask)
    } else if c.ticket_has_agent {
        c.helper.map_or("ask agent", |h| &h.ask)
    } else if c.ticket_dead_agent {
        // A crashed (killed, logged-out) claude whose conversation is still
        // there (T-1119): the press resumes it with the words, as a wake
        // does, so the conversation the person was in goes on.
        c.helper.map_or("resume + ask agent", |h| &h.resume_ask)
    } else if c.ticket_remote_held || (c.helper.is_some() && !c.sel_helper_offer) {
        // Nobody to start: another computer's ticket, or a helper that left.
        return None;
    } else {
        // An empty seat (T-379): the press opens the field, and the daemon
        // starts claude on the way — the words are its first prompt, a
        // blank field is the title. The same shape as `wake + ask`: the
        // extra thing the press does, then the ask. Until T-379 a quiet
        // checkout spawned on the title with no field (`ask the agent the
        // title`), and only a busy one (T-294) stopped to open it.
        c.helper.map_or("start + ask agent", |h| &h.start_ask)
    })
}

fn workspace_hint(c: &Ctx) -> &'static str {
    if !c.workspace_open {
        ""
    } else if c.workspace_worktree {
        "shared checkout"
    } else {
        "own worktree"
    }
}

fn unstarted_tier_avail(c: &Ctx) -> bool {
    c.has_ticket && c.unstarted() && c.tier_cycle
}

/// The ticket page's `^r`: the selected row's, a helper's own or its offer's
/// (T-2034). The ticket's seated agent steps its tier in its ask field alone
/// (T-1269).
fn page_tier_avail(c: &Ctx) -> bool {
    match c.helper {
        Some(_) => c.tier_cycle,
        None => unstarted_tier_avail(c),
    }
}

/// A helper on the ticket keeps its provider, so `^r` walks its tiers alone.
fn page_tier_hint(c: &Ctx) -> &'static str {
    if c.helper.is_some() && !c.sel_helper_offer {
        "tier"
    } else {
        "agent/tier"
    }
}

fn editor_tier_avail(c: &Ctx) -> bool {
    c.editing
        && !c.editor_crown_doc
        && (c.editor_composing || c.editor_asking || c.unstarted())
        && c.tier_cycle
}

const fn always(_: &Ctx) -> bool {
    true
}

/// The digit row, in the order the groups are numbered: `0` addresses group
/// 10, the row it points at rather than the number it spells. One list, shared
/// by the picker's axis pick and the board's quick cycle, because those two
/// are the same gesture with and without the chord — and because
/// `Key::Char('1')` is "whichever key types a 1 on this layout", which the
/// shifted spellings `!@#$…` are not.
const DIGITS: &[Key] = &[
    Key::Char('1'),
    Key::Char('2'),
    Key::Char('3'),
    Key::Char('4'),
    Key::Char('5'),
    Key::Char('6'),
    Key::Char('7'),
    Key::Char('8'),
    Key::Char('9'),
    Key::Char('0'),
];

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

static GLOBAL: &[Binding] = &[
    Binding {
        keys: &[Key::Char('?')],
        verb: Verb::Help,
        show: "?",
        hint: |_| "keys",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        // The right cluster's last word on every screen where `?` resolves
        // (`footer_split`); a barrier scope inherits nothing and so says
        // nothing — there `?` is text or a cancel.
        prio: 255,
    },
    Binding {
        keys: &[Key::Char('U')],
        verb: Verb::Reload,
        show: "U",
        // The header carries this offer; the footer stays out of it.
        hint: |_| "reload the new build",
        avail: |c| c.update_ready,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('u')],
        verb: Verb::Undo,
        show: "u",
        hint: |c| or(c.undo_word, "undo"),
        avail: |c| c.can_undo,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 15,
    },
    Binding {
        keys: &[Key::Ctrl('l')],
        verb: Verb::Redraw,
        show: "^L",
        hint: |_| "redraw",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('z')],
        verb: Verb::Suspend,
        show: "^Z",
        hint: |_| "suspend mesimon",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
];

static ARCADE: &[Binding] = &[
    Binding {
        keys: &[Key::Char('?')],
        verb: Verb::Help,
        show: "?",
        hint: |_| "keys",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 255,
    },
    Binding {
        keys: &[Key::Esc, Key::Char('q')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "stop",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 10,
    },
    // The idle snake (T-870) plays itself; `^g` is how a person takes it,
    // and how they hand it back.
    Binding {
        keys: &[Key::Ctrl('g')],
        verb: Verb::GameTake,
        show: "^g",
        hint: |c| if c.game_human { "cpu plays" } else { "you play" },
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 5,
    },
    Binding {
        keys: &[Key::Space],
        verb: Verb::GamePause,
        show: "space",
        hint: |_| "play/pause",
        avail: |c| c.game_human,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[
            Key::Left,
            Key::Char('h'),
            Key::Right,
            Key::Char('l'),
            Key::Up,
            Key::Char('k'),
            Key::Down,
            Key::Char('j'),
        ],
        verb: Verb::CursorLeft,
        show: "hjkl",
        hint: |_| "steer",
        avail: |c| c.game_human,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 9,
    },
];

static BOARD: &[Binding] = &[
    Binding {
        // The standing warnings (T-2177): the chip spells the key, so the
        // footer does not.
        keys: &[Key::Char('i')],
        verb: Verb::Warnings,
        show: "i",
        hint: |_| "warnings",
        avail: |c| c.warnings > 0,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
    // `,` opens Settings (T-717), the shortcut many apps give their
    // preferences; overlay-only, since the menu's row names it already.
    Binding {
        keys: &[Key::Char(',')],
        verb: Verb::Settings,
        show: ",",
        hint: |_| "settings",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('y')],
        verb: Verb::SendQueuedAsk,
        show: "^y",
        hint: send_hint,
        avail: |c| c.ticket_queued || c.ticket_held,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Ctrl('u')],
        verb: Verb::TakeBackAsk,
        show: "^u",
        hint: |_| "drop",
        avail: |c| c.ticket_queued || c.ticket_held,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('y')],
        verb: Verb::Duplicate,
        show: "y",
        hint: |_| "duplicate ticket",
        avail: |c| c.has_ticket && !c.col_header && !c.ticket_archived,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // Bare arrows are aliases of hjkl (04 §2.0's atom list, §2.4's table).
        // `directional()` reads the axis back off whichever atom arrived.
        keys: &[
            Key::Char('h'),
            Key::Left,
            Key::Char('l'),
            Key::Right,
            Key::Char('j'),
            Key::Down,
            Key::Char('k'),
            Key::Up,
        ],
        verb: Verb::CursorLeft, // placeholder; resolve() re-reads the key
        show: "hjkl",
        hint: |_| "move around",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('g')],
        verb: Verb::First,
        show: "g",
        hint: |_| "top of column",
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('G')],
        verb: Verb::Last,
        show: "G",
        hint: |_| "bottom of column",
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The column ends (T-1777): `}` the last card, then the first and
        // the last of the column below (a stacked pair's lower one, the
        // next column in the table); `{` the same stops upward. The
        // conversation they used to open (T-921) is the ticket page's.
        // Overlay-only, as `g`/`G` are.
        keys: &[Key::Char('}'), Key::Char('{')],
        verb: Verb::ColumnEndDown,
        show: "{ }",
        hint: |_| "column ends",
        avail: |c| c.has_ticket || c.col_header || c.crown_card,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        // The board setting chooses Enter's destination for every card.
        hint: |c| {
            if c.crown_card {
                "make a crown"
            } else if c.col_header {
                "column settings"
            } else if c.enter_ticket_page || c.content_only {
                "ticket"
            } else {
                "agent"
            }
        },
        avail: |c| c.has_ticket || c.col_header || c.crown_card,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        // The folder trust dialog (T-844): Claude Code asks before it works
        // in a folder for the first time, before any hook fires, so the
        // card read SETUP and only the pane could answer. The key is the
        // same accept a paired phone's trust card sends: the dialog's own
        // keys toward `Yes, I trust this folder`, never a blind Enter, and
        // the brief goes in by itself once the composer paints. `w` for
        // the WORKSPACE the dialog is about ("Accessing workspace:" is its
        // heading); free on every screen. Overlay-only (`prio: 0`): the key
        // rides the card's own row, `trust folder? ∙ w confirm`, under
        // the title that reads TRUST (the author, after `w trust workspace`
        // in the footer: "it should say it directly on the card itself or
        // users won't be able to understand what to do"), so the hint is
        // the answer to the question beside it, not a footer word.
        keys: &[Key::Char('w')],
        verb: Verb::AcceptTrust,
        show: "w",
        hint: |c| if c.codex_trust { "trust folder and hooks" } else { "confirm" },
        avail: |c| c.ticket_trust_ready,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 0,
    },
    Binding {
        // Shift on the Enter axis again, and the same sentence the composer's
        // Shift+Enter says: ask claude, and do not go anywhere. There Enter
        // saves and Shift+Enter saves AND asks; here Enter goes to the agent
        // and Shift+Enter asks it from where you are standing — the harder
        // press is always the one that gets a prompt in front of an agent
        // without spending the terminal on it.
        //
        // It sits next to `enter` in the footer on purpose: the two are one
        // choice (go there / ask from here), and reading them apart is what
        // made the gesture invisible before.
        keys: &[Key::ShiftEnter],
        verb: Verb::Prompt,
        show: "shift+enter",
        // An empty seat opens the same field (T-379): the words become the
        // first prompt, a blank Enter is the title, and the toggle row
        // says when — `now` on a quiet checkout, `queued` while another
        // claude works in the same one (T-294), so the start waits its
        // turn rather than becoming a second writer in one index. The
        // one-key start on the title is the composer's Shift+Enter, not
        // this one.
        hint: |c| {
            // On a column header (T-378) the words reach every seat in the
            // column — paned, parked, or empty and started on them (T-405):
            // the same sentence, plural — a column is not one ticket's seat.
            if c.col_header {
                // A seat on its plan dialog in the column (T-429): the
                // field opens at `accept plan`, and every such seat takes
                // the press — the first now, the rest as the checkout
                // goes quiet.
                return if c.col_plan_able { "accept plans + ask" } else { "ask every agent" };
            }
            ask_hint(c).unwrap_or_default()
        },
        // Every ticket, at every stage of its seat: empty (the title is the
        // prompt), parked (wake, then ask), paned (ask). ShiftEnter needs
        // either extended keys or the distinct Escape+Return spelling:
        // plain Enter keeps its own action. The fallback hint previews
        // the distinct Alt chord. A column header is the fourth
        // home (T-378), the same verb widened rather than a second binding
        // on the atom: every seat in the column, at every stage of its own
        // (T-405) — so a column offers the key wherever it has a ticket,
        // and only a column with none offers nothing.
        avail: |c| {
            c.shift_enter()
                && ((c.has_ticket && ask_hint(c).is_some()) || (c.col_header && c.col_live > 0))
        },
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 12,
    },
    Binding {
        keys: &[Key::Space],
        verb: Verb::TicketScreen,
        show: "space",
        hint: |_| "ticket",
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 11,
    },
    Binding {
        keys: &[Key::Char('o')],
        verb: Verb::OpenTicket,
        show: "o",
        // "new", not "open": it mints a card. "open ticket" read as opening
        // the one under the cursor (T-158). Off the footer while the cursor
        // is on a card since T-1132 (`footer_items`): an empty column
        // already says `o`, and those cells went to the card's own keys.
        hint: |_| "new ticket",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 30,
    },
    Binding {
        // Overlay-only (`prio: 0`), as the session key it replaced was
        // (T-674: `c` started or attached an agent, which `enter` on the
        // ticket page already does). The hint names what this press copies.
        keys: &[Key::Char('c')],
        verb: Verb::CopyTicket,
        show: "c",
        hint: copy_hint,
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    COLLECT,
    Binding {
        // The footer names the immediate nudge; the overlay also teaches
        // the adjacent-column move with a cancellable preview. The hint says
        // what sets it apart from `HJKL` on the next row: the cursor goes
        // home, not with the card (T-534). The press count is `MOVE`'s hint.
        keys: &[Key::Char('>'), Key::Char('<')],
        verb: Verb::Grab,
        show: "> <",
        hint: |_| "move card, stay on original column",
        // The user's rule: no selection, no move — and no second column to
        // move to means the same thing.
        avail: |c| c.has_ticket && c.multi_column,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The same move `> <` makes, minus the aiming: one press takes the
        // card one column over or one row along, and the cursor rides with
        // it. This is the one the footer teaches now. "now" left with `> <`:
        // it was drawing a contrast with the aiming gesture that the footer no
        // longer sets up, and moving the card IS the verb.
        //
        // `can_nudge` is the wider predicate on purpose — `> <` needs a second
        // column, a nudge also reorders inside one — so the footer offers it
        // on the one-column board where `> <` had nothing to say.
        //
        // `HJKL` joined the key list 2026-09-04 (user request), the picker's
        // arrangement: `hjkl` steps the cursor, `HJKL` steps it carrying the
        // card, and the four Alt atoms are the same entry, so the accelerator
        // cannot reach a move the floor does not make. The footer names the
        // shifted spelling now, because every terminal can send it — the
        // `option` one worked on the machine this ships to and read as a
        // dead key on the ones that eat the modifier.
        keys: &[
            Key::Char('H'),
            Key::Char('J'),
            Key::Char('K'),
            Key::Char('L'),
            Key::AltLeft,
            Key::AltRight,
            Key::AltUp,
            Key::AltDown,
        ],
        verb: Verb::Nudge,
        show: "HJKL",
        // The same entry moves the COLUMN when the cursor is on its header
        // (T-117): one nudge, the thing under the cursor, one step.
        hint: |c| if c.col_header { "move column" } else { "move card" },
        avail: |c| c.can_nudge,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 60,
    },
    Binding {
        // Vim's `.`, and the same bargain: the aiming was the expensive part
        // of the last gesture, so the repeat spends no keys on it.
        //
        // Overlay-only. `.` is the one binding whose availability was already
        // its own advertisement — `can_repeat` is false until you have moved
        // something, so the footer entry could only ever appear *after* the
        // gesture it accelerates, to a hand that had just performed it. The
        // hint word still changes with what would repeat; `?` carries it.
        keys: &[Key::Char('.')],
        verb: Verb::Repeat,
        show: ".",
        hint: |c| or(c.repeat_word, "again"),
        avail: |c| c.has_ticket && c.can_repeat,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // `o` mints a card in the column; `O` mints a COLUMN after it (T-117)
        // — the same act one level wider, the way `x`/`X` widen the sleep.
        // The footer teaches this on column headers; the key and help entry
        // remain available anywhere on the board.
        keys: &[Key::Char('O')],
        verb: Verb::AddColumn,
        show: "O",
        hint: |_| "new column",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 45,
    },
    Binding {
        keys: &[Key::Char('r')],
        verb: Verb::Rename,
        show: "r",
        hint: |c| if c.col_header { "rename column" } else { "rename" },
        avail: |c| c.has_ticket || c.col_header,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        // Off the footer while the cursor is on a card since T-1132
        // (`footer_items`): a ticket's rename is rare enough to look up.
        prio: 70,
    },
    // Uppercase is an alias only on tickets. A column still takes just r.
    Binding {
        keys: &[Key::Char('R')],
        verb: Verb::Rename,
        show: "R",
        hint: |_| "",
        avail: |c| c.has_ticket && !c.col_header,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The same verb the ticket page's `v` carries, on the screen whose
        // subject is the repository rather than a ticket: the board diffs the
        // CHECKOUT's uncommitted work (T-221). Which diff you get is answered
        // by which screen you pressed it on, never by what the cursor is over
        // — a worktree ticket's branch diff is still `space` then `v`.
        //
        // `Group::View` and not `Worktree`: the board has no other Worktree
        // binding, so one here would mint a `BRANCH` section in `?` over a
        // working-tree diff. `p show replies ∙ v diff` is what it is.
        //
        // Overlay-only (`prio: 0`), because the hint sits where it operates:
        // `chrome::git_clause` draws it beside the checkout's own `∙ 3
        // changed`, which is the thing it reads — the ticket rail's `c s x`
        // and the PREVIEW heading's `{ } page` are the same idiom (T-158).
        keys: &[Key::Char('v')],
        verb: Verb::OpenDiff,
        show: "v",
        hint: |_| "diff",
        avail: |c| c.git_repo,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The project's terminal (T-273): a shell in the checkout, on the
        // private tmux server, that outlives the visit — `git fetch` and
        // `git push` without leaving the board or opening a tab. Overlay-only
        // on every screen (T-277, user: "keep only on ? help menu"): it drew
        // in the header's git clause beside `v diff` for a day, and a key
        // that is always there is what `?` lists. `always`: a board with no
        // repository still has a directory to stand in.
        keys: &[Key::Char('!')],
        verb: Verb::Terminal,
        show: "!",
        hint: |_| "terminal",
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The ticket page's `m`, on the board's card (T-697): same verb, same
        // dialog, same refusals. Live while unhinted for the same reason it
        // is there — a press says why it cannot merge — and hinted in the
        // footer beside `t`, since the board has no identity line to carry it.
        keys: &[Key::Char('m')],
        verb: Verb::Merge,
        show: "m",
        hint: |c| if c.merge_actionable { or(c.merge_word, "merge") } else { "" },
        avail: |c| c.has_ticket,
        class: Class::Arm,
        group: Group::Worktree,
        mutates: true,
        prio: 61,
    },
    Binding {
        // The train's per-ticket door (T-227, user: "let the user cancel it
        // per ticket easily"). One press takes the card off the train, the
        // next puts it back; the card's `auto-merge ∙ next` row becomes
        // `auto-merge ∙ off` and `m` is the only road for it. Hinted in the
        // footer, on both screens, exactly while the train can reach the
        // ticket or has been told not to: a key nobody is told about is not
        // an easy cancel, and the hint is itself the indication that mesimon
        // has plans for this branch. `t` is train; the user's "double esc"
        // could not be it, since Esc is the menu here and `back` on the
        // ticket page. A toggle, not a chord: both directions are visible on
        // the card and reversible with the same key.
        keys: &[Key::Char('t')],
        verb: Verb::ManualMerge,
        show: "t",
        hint: |c| if c.manual_merge { "auto-merge" } else { "merge by hand" },
        avail: |c| c.has_ticket && (c.train_reaches || c.manual_merge),
        class: Class::Plain,
        group: Group::Worktree,
        mutates: true,
        // Overlay-only on the board since T-1132 (author: "if someone wanna
        // look for it, they can use ?"); the card's merge row still says
        // where the branch is going.
        prio: 0,
    },
    Binding {
        // The crown (T-411, user: "a 'king' session ... that will allow the
        // ticket to control ALL tickets of the board" ∙ "key, ctrl +
        // letter"). One ticket per board wears it; its agent may then edit
        // every other ticket through the keyed forms of its tools. A toggle
        // on a Ctrl-letter no shell habit lands on (`^b` is tmux, `^r` is
        // history, `^w` deletes a word, `^d` is EOF); `o` for coordinator.
        // Live only where the board hands its agents tools at all — a crown
        // over no tools is a promise the daemon could not keep — and never
        // on an archived card, which is off the board. Overlay-only: the
        // crown is rare, and the card wearing it says so itself.
        keys: &[Key::Ctrl('o')],
        verb: Verb::Crown,
        show: "^o",
        // With no ticket under the cursor it makes one (T-2079): a ticket
        // named Crown, crowned as it is filed.
        hint: |c| {
            if c.new_crown {
                "new crown"
            } else if c.crowned {
                "uncrown"
            } else {
                "crown"
            }
        },
        avail: |c| (c.has_ticket && !c.ticket_archived && c.mcp_tools) || c.new_crown,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // `Tab` on a card is the composer's `Tab` a ticket late: the card
        // grows into the description editor, the same dialog over the board
        // (2026-09-03, T-163). It took `needs you`'s key — the attention
        // walk had one hint in the footer and was never once pressed, and
        // the description is what the board's cursor most often wants next.
        // Hinted, unlike `n` under it: this is the gesture the footer
        // teaches, and `n` is the note axis the overlay keeps.
        keys: &[Key::Tab],
        verb: Verb::Describe,
        show: "tab",
        hint: |_| "description",
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 65,
    },
    Binding {
        // The composer's workspace pick, reachable for as long as it means
        // anything (T-309): a ticket that has not started yet can still be
        // told to take a worktree of its own, and until now the only way in
        // was the description editor. Same key, same toggle, one screen out.
        // Overlay-only — the board's footer is already at its width at 120
        // columns, and the card says which way the ticket is set (the branch
        // mark, dormant while nothing is cut yet).
        //
        // `m`'s shape, and for `m`'s reason: LIVE while unhinted, because a
        // locked ticket has something worth saying — "T-9 has a session" —
        // and the press that comes from muscle memory deserves it. Silence
        // is what the first cut shipped, and it read as a broken key
        // (user, 2026-09-07). The invariant is unbroken: a key that is
        // HINTED always works.
        keys: &[Key::BackTab],
        verb: Verb::CycleWorkspace,
        show: "shift+tab",
        hint: workspace_hint,
        avail: |c| c.has_ticket && !c.ticket_archived,
        class: Class::Plain,
        group: Group::Worktree,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The ticket's next agent tier on an unstarted card (T-443, T-1535):
        // mirroring `shift+tab`, while no agent holds the seat (`empty_seat`)
        // `^r` steps the tier ring and saves at once. Seated tickets stay off
        // the board keymap (T-1269) so a stray `^r` cannot switch or relaunch
        // a session. Overlay-only on the board: the open card wears the tier
        // and flashes on a pick, and the status line says what changed.
        keys: &[Key::Ctrl('r')],
        verb: Verb::TierNext,
        show: "^r",
        hint: |_| "agent/tier",
        avail: unstarted_tier_avail,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 0,
    },
    Binding {
        // `^r` the other way round the ring (T-1242). Off the legacy floor
        // on `^S`'s clause: a terminal without the kitty tier sends the bare
        // `^r`, which steps forward — the same ring, the long way.
        keys: &[Key::Ctrl('R')],
        verb: Verb::TierPrev,
        show: "^R",
        hint: |_| "tier back",
        avail: |c| unstarted_tier_avail(c) && c.rich_keys,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 0,
    },
    Binding {
        // `n` opens the note the cursor means: the selected rail note on the
        // ticket page, else the description, else a fresh note that becomes
        // the description. Overlay-only here: the board's footer is for
        // moving and opening, the argument `a` and `d` make — and `tab`,
        // above, is the description's own hinted key.
        keys: &[Key::Char('n')],
        verb: Verb::NoteEdit,
        show: "n",
        hint: |c| if c.sel_note { "edit note" } else { "note" },
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // Shift on the note axis: the same target, harder — always a NEW
        // note, never the one under the cursor. Overlay-only; `n` teaches
        // the axis.
        keys: &[Key::Char('N')],
        verb: Verb::NoteNew,
        show: "N",
        // Silent on the board (the shape `space` and `> <` use): the ticket
        // page's overlay teaches it, and the board's overlay at 30 rows had
        // exactly one row to spare — spending two pushed `p` off the end.
        hint: |_| "",
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // Overlay-only, with `c` and `s` above: the whole session group is
        // the ticket page's subject, and a footer that offers to sleep them
        // but not to start them was teaching half a gesture.
        keys: &[Key::Char('x')],
        verb: Verb::Sleep,
        show: "x",
        hint: |c| {
            if c.ticket_awake {
                "sleep sessions"
            } else {
                "wake sessions"
            }
        },
        avail: |c| c.has_ticket && c.ticket_has_sessions,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The bulk sleep the header is already offering, one press instead of
        // esc + enter. Board-wide actions have no key as a rule (they are not
        // about the selection, and a menu row has room to say what it will
        // do) — this is the second exception, on the same terms as `U`:
        // overlay-only (`prio: 0`), so the footer never carries it and the
        // chip that names it is the only place it is taught. `X` IS
        // shift-of-`x` (2026-09-04, user): the same verb, sleep sessions,
        // widened from the selection to the done column — shift never
        // switches verbs, and the `Z` it replaced had become one, once `z`
        // snoozed the ticket beside it. Gated on the menu row's own
        // predicate, so the key works exactly when the offer stands.
        keys: &[Key::Char('X')],
        verb: Verb::SleepAllDone,
        show: "X",
        hint: |_| "sleep the finished agents",
        avail: |c| c.bulk_sleep > 0,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 0,
    },
    Binding {
        // Overlay-only, and so is the ticket screen's. The composer's copy is
        // the one the footer names (`prio: 35`, gated on `Ctx::composing`),
        // because tagging is something you do once while the ticket is being
        // made — the moment the words are already in your head. After that it
        // is maintenance, and maintenance can be looked up.
        keys: &[Key::Ctrl('t')],
        verb: Verb::TagPrefix,
        show: "^t",
        hint: |_| "tags",
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The ticket's links (T-256): what its notes and its agent's latest
        // words point at, listed. A Ctrl-letter like `^t`, and overlay-only
        // like it — the footer is the selection's, and this is looked up. A
        // ticket with neither a note nor a transcript has nothing to list,
        // so the key is inert there; one whose words hold no link gets a
        // status line, not an empty dialog.
        keys: &[Key::Ctrl('k')],
        verb: Verb::Links,
        show: "^k",
        hint: |_| "links",
        avail: |c| c.has_ticket && c.ticket_linkable,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // Shift on the same axis: the first link, no dialog — the Jira
        // ticket a card mirrors, one press from the board. Off the legacy
        // floor on `^S`'s clause: a terminal without the kitty tier sends
        // the bare `^k`, which opens the dialog, and that is the safe half.
        keys: &[Key::Ctrl('K')],
        verb: Verb::LinkFirst,
        show: "^K",
        hint: |_| "open first link",
        avail: |c| c.has_ticket && c.ticket_linkable && c.rich_keys,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The ticket's summary (T-696): the boxes and lines its notes put
        // under a `Summary` heading, listed and ticked. `^k`'s neighbour on
        // the keyboard and its twin in every other way — overlay-only, the
        // dialog closes on the key that opened it. Inert, and unhinted,
        // while the notes hold no section: the underline that would show
        // one is not on the card either.
        keys: &[Key::Ctrl('j')],
        verb: Verb::Summary,
        show: "^j",
        hint: |_| "summary",
        avail: |c| c.has_ticket && c.ticket_summarised,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The ticket's pull requests (T-759): every one the forge bound,
        // with its pipeline, review and deployments — the card's brief and
        // the page's three rows, unfolded. Overlay-only like `^k` and `^j`,
        // and inert while there is none. `^h` is 0x08 on the legacy floor;
        // a terminal that sends 0x08 for Backspace opens this dialog there,
        // which is a limit of that terminal and not a second key.
        keys: &[Key::Ctrl('h')],
        verb: Verb::PullRequests,
        show: "^h",
        hint: |_| "prs",
        avail: |c| c.has_ticket && c.has_prs,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The picker's digit, reached without the picker: one press steps the
        // selected card along that group's tags and off the end back to
        // untagged. Overlay-only (`prio: 0`) on the Nudge precedent — it is an
        // accelerator for `^t`, which the footer teaches one entry up, and the
        // footer's cells are better spent on verbs with no second spelling.
        //
        // Bare digits, not shift+digits: a terminal has no shift+digit atom
        // (`keys::to_key` hands Shift+1 over as `!`), and the ten shifted
        // symbols are a different physical key on every layout, where
        // `Key::Char('1')` is whichever key types a 1.
        keys: DIGITS,
        verb: Verb::TagCycle,
        show: "1-0",
        hint: |_| "cycle tag",
        avail: |c| c.has_ticket && c.tags_exist,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // Overlay-only: archiving is rare next to the verbs it was crowding,
        // it is two presses anyway, and the ticket page still offers it in
        // words. `d delete` next door stays hinted — that one is destructive,
        // and a key the footer never mentions is a key nobody expects to be.
        keys: &[Key::Char('a')],
        verb: Verb::ArchivePrefix,
        show: "a",
        hint: |c| {
            if c.ticket_archived {
                "restore"
            } else {
                "archive"
            }
        },
        avail: |c| c.has_ticket,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // Overlay-only like `a`: a snooze IS an archive, with a deadline.
        // `z` is "zzz" beside `Z` (sleep the done agents) — two zzz's, one
        // for the card and one for its agents — and it is free here: the
        // only other `z` is the diff viewer's view prefix, a reading screen
        // with no ticket verbs, and neither is reachable from the other.
        keys: &[Key::Char('z')],
        verb: Verb::SnoozePrefix,
        show: "z",
        hint: |_| "snooze",
        avail: |c| c.has_ticket && !c.ticket_archived,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // Overlay-only, and the whole card-destroying set went with it: the
        // board's footer is for moving and opening, and destroying a ticket
        // is done from the page that shows you what you are destroying. Both
        // presses of the chord still land from here.
        keys: &[Key::Char('d')],
        verb: Verb::DeletePrefix,
        show: "d",
        hint: |c| if c.col_header { "delete column" } else { "delete" },
        // The *Add a crown* card goes the same way (T-2079).
        avail: |c| c.has_ticket || c.col_header || c.crown_card,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // Overlay-only (T-237, user: "no need to hint this"): the reply
        // row, widened from the cursor card to every card on the board;
        // pressing it again narrows back to the cursor card, never to
        // nothing. `p` went in T-1132 (author: "peek should be on by
        // default, with no p to disable it"): the cursor card's rung is
        // Settings › Appearance's `Replies on cards`.
        keys: &[Key::Char('P')],
        verb: Verb::PeekAll,
        show: "P",
        hint: |c| {
            if c.peek_all {
                "replies on the cursor card only"
            } else {
                "show every reply"
            }
        },
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 0,
    },
    Binding {
        // Overlay-only, the replies' reason (T-327): the corner of every
        // card says what the ticket cost instead of how long it has sat, and
        // back. A view preference the board itself shows working, kept in
        // `prefs.json` like the replies' rung and also a Settings › Usage row.
        keys: &[Key::Char('$')],
        verb: Verb::CardCorner,
        show: "$",
        hint: |c| if c.card_cost { "show ages" } else { "show costs" },
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The one key every reader already owns: vim, less, a browser and
        // every chat box put a search behind `/`. Unconditional — there is
        // nothing to select and no repository to have — so it is not a menu
        // row either (`menu_omits_fetch_and_actions_with_contextual_keys`).
        //
        // Overlay-only (`prio: 0`), on two counts. The footer's left cluster
        // is the SELECTION's — enter, space, `o`, the nudge, rename — and
        // this key is not about the card under the cursor; and a footer slot
        // at 120 columns costs another key its place, which here would have
        // been `tab describe`. Trading a hint nobody can guess for the one
        // hint everybody already guesses is the wrong way round. `c`, `v`,
        // `n`, `p`, `a`, `d`, `z` and `^k` sit in the overlay for the same
        // reason, and `?` is one press away from anywhere.
        keys: &[Key::Char('/')],
        verb: Verb::Search,
        show: "/",
        hint: |_| "search",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        // Overlay-only. The menu is not about the selection and the footer
        // now is; the header's suggestion chip already spells `(esc)` on the
        // occasions the menu has something to offer, and `?` names it the
        // rest of the time.
        keys: &[Key::Esc],
        verb: Verb::Menu,
        show: "esc",
        // One Esc on the board (an atom is bound once per scope): while a
        // collection exists (T-1579) it clears that first, and the footer
        // adds the count (`esc clear 2`).
        hint: |c| if c.collected > 0 { "clear" } else { "menu" },
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        // In the footer's RIGHT cluster beside `? keys` (T-158): the app
        // keys stand apart from the card's, so the board's one door to the
        // board-wide actions is named without competing with the selection.
        prio: 254,
    },
    Binding {
        // Overlay-only, last of the pass. `q` and `^c` are the two spellings
        // of leaving that every terminal program has taught for decades, and
        // `?` still names them — the footer is for what this program does
        // that another one would not.
        keys: &[Key::Char('q'), Key::Ctrl('c')],
        verb: Verb::Quit,
        show: "q",
        // On the tour's practice board (T-763), leaving is going back to
        // the lessons.
        hint: |c| if c.practice { "back to the tour" } else { "quit" },
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
];

static COST: &[Binding] = &[
    Binding {
        keys: &[Key::Char('h'), Key::Left, Key::Char('l'), Key::Right],
        verb: Verb::CostMove,
        show: "hl",
        hint: |c| c.cost_view.map_or("", CostView::bar),
        avail: |c| c.cost_view.is_some(),
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CostWindow,
        show: "jk",
        hint: |c| c.cost_view.map_or("", CostView::window),
        avail: |c| c.cost_view.is_some(),
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::CostEnter,
        show: "enter",
        hint: |c| match c.cost_view {
            Some(CostView::Month | CostView::Week) => "days",
            _ => "hours",
        },
        avail: |c| {
            matches!(
                c.cost_view,
                Some(CostView::Day | CostView::WeekDays | CostView::Month | CostView::Week)
            )
        },
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Tab],
        verb: Verb::CostPeriod,
        show: "tab",
        hint: |_| "period",
        avail: |c| c.cost_view.is_some(),
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 40,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |c| if c.cost_parent { "back" } else { "close" },
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 250,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Char('$')],
        verb: Verb::Back,
        show: "q $",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 0,
    },
];

static TICKET: &[Binding] = &[
    Binding {
        // The standing warnings (T-2177): the chip spells the key, so the
        // footer does not.
        keys: &[Key::Char('i')],
        verb: Verb::Warnings,
        show: "i",
        hint: |_| "warnings",
        avail: |c| c.warnings > 0,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('$')],
        verb: Verb::OpenCost,
        show: "$",
        hint: |_| "cost graph",
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The preview full screen, the rail gone, and back (T-2029). Said
        // on the preview's own heading, so the footer keeps its room. In a
        // window too small for the rail there is no going back (T-2180).
        keys: &[Key::Tab],
        verb: Verb::FullPage,
        show: "tab",
        hint: |c| if c.page_full { "back" } else { "full screen" },
        avail: |c| !c.page_forced,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 0,
    },
    Binding {
        // Full screen the rail is one key away (T-2180): its hands,
        // sessions, helpers and notes in a dialog, the page behind it.
        keys: &[Key::Char('s')],
        verb: Verb::PageList,
        show: "s",
        hint: |c| or(c.page_list_word, "notes"),
        avail: |c| c.page_full,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 7,
    },
    Binding {
        // The person's own messages, full screen (T-2035): said on the
        // conversation's heading beside `tab`, at every width.
        keys: &[Key::Char('h'), Key::Left, Key::Char('l'), Key::Right],
        verb: Verb::PromptPrev, // placeholder; resolve() re-reads the key
        show: "hl",
        hint: |_| "your messages",
        avail: |c| c.page_full && c.page_full_prompts,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    // `,` opens Settings (T-717), the shortcut many apps give their
    // preferences; overlay-only, since the menu's row names it already.
    Binding {
        keys: &[Key::Char(',')],
        verb: Verb::Settings,
        show: ",",
        hint: |_| "settings",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('y')],
        verb: Verb::SendQueuedAsk,
        show: "^y",
        hint: send_hint,
        avail: |c| c.ticket_queued || c.ticket_held,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Ctrl('u')],
        verb: Verb::TakeBackAsk,
        show: "^u",
        hint: |_| "drop",
        avail: |c| c.ticket_queued || c.ticket_held,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 10,
    },
    Binding {
        // A vertical list takes ↓ ↑ and nothing sideways. Gated on the rail
        // having somewhere to go rather than on there being sessions
        // (T-300): the rail is sessions, then the `+ agent session` row,
        // then the hands for the person (phase 1), then the notes, and a ticket with no session at all still holds
        // two rows to walk. One row is not a list, and the key is inert
        // there — which is what keeps the hint honest.
        // Full screen there is no rail (T-2029): the rows are the
        // conversation's.
        keys: &[Key::Char('j'), Key::Char('k')],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |c| {
            if c.page_full {
                "scroll"
            } else if c.ticket_has_sessions && !c.ticket_has_hands {
                "select session"
            } else {
                "select row"
            }
        },
        avail: |c| if c.page_full { c.preview_scrolls } else { c.ticket_rail_rows > 1 },
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        // The same walk, unhinted beside `jk`; full screen (T-2029) the
        // raised hands of the session read.
        keys: &[Key::Up, Key::Down],
        verb: Verb::CursorDown,
        show: "↑↓",
        hint: |c| if c.page_full { "raised hands" } else { "" },
        avail: |c| if c.page_full { c.page_full_hands } else { c.ticket_rail_rows > 1 },
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 9,
    },
    Binding {
        // The diff's page keys, on the preview zone: a long reply is read
        // here, not picked, and `jk` is already the rail's. Same verb, same
        // spelling. The closing brace also leaves a focused hand, so its
        // binding can be live when the reply fits and this hint stays off.
        keys: &[Key::Char('{'), Key::PageDown, Key::PageUp],
        verb: Verb::PageDown,
        show: "{ }",
        hint: |_| "page preview",
        avail: |c| c.preview_scrolls,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        // On the PREVIEW heading (T-158), beside the zone it pages.
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('}')],
        verb: Verb::HalfPageDown,
        show: "}",
        hint: |c| if c.preview_scrolls { "" } else { "leave hand" },
        avail: |c| c.preview_scrolls || c.hand_focused,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The zone to its foot. The conversation's pill shows the primary
        // key (T-1174). On a focused hand `]` also leaves it for its asker's
        // conversation, at the latest, as `]` there would land (T-1963), so
        // it is live there even where the reply fits; unhinted there, as the
        // pill is not drawn over a hand.
        keys: &[Key::Char(']')],
        verb: Verb::Foot,
        show: "]",
        hint: |c| if c.preview_scrolls && !c.hand_focused { "jump to bottom" } else { "" },
        avail: |c| c.preview_scrolls || c.hand_focused,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        // End, the foot's alias (T-1174), on a hand too, which it keeps, as
        // PageDown does; unhinted, `]` spells the foot. Only where the zone
        // scrolls: a stationary End would unpin a fitting hand (T-1919).
        keys: &[Key::End],
        verb: Verb::Foot,
        show: "end",
        hint: |_| "",
        avail: |c| c.preview_scrolls,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The conversation's links (T-1143), the rows on screen only:
        // `^n` forward and `^p` back (T-1192), round to none either way.
        // A picked one's keys are the `Link` scope's.
        keys: &[Key::Ctrl('n'), Key::Ctrl('p')],
        verb: Verb::LinkNext,
        show: "^n",
        hint: |_| "link",
        avail: |c| c.ticket_links,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 12,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| {
            if let Some(helper) = c.helper.filter(|_| c.sel_helper_offer) {
                &helper.start
            } else if c.sel_new_agent {
                "start agent"
            } else if c.sel_crown_ghost && c.crown_ghost_previewed {
                "add starter"
            } else if c.sel_crown_ghost && c.crown_ghost_refused {
                "retry"
            } else if c.sel_crown_ghost {
                "edit starter"
            } else if c.sel_crown_doc && c.team_viewer {
                "read"
            } else if c.sel_crown_doc {
                "edit"
            } else if c.sel_note && c.sel_note_page {
                "open page"
            } else if c.sel_note && c.sel_note_file {
                "open file"
            } else if c.sel_note && c.team_viewer {
                // A viewer opens the note to read it; the editor's save
                // stands down (`Binding::live`).
                "read note"
            } else if c.sel_note {
                "edit note"
            } else if c.sel_dead {
                "resume"
            } else if c.sel_sleeping {
                "wake"
            } else {
                "focus"
            }
        },
        avail: |c| {
            c.sel_session
                || c.sel_note
                || c.sel_crown_doc
                || c.sel_crown_ghost
                || c.sel_new_agent
                || c.sel_helper_offer
                || c.sel_terminal
        },
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 20,
    },
    Binding {
        // The board's `w` (T-844), on the page about the same ticket: the
        // agent's trust dialog accepted from here. Overlay-only like the
        // board's: the key rides the owed row's `trust folder?`.
        keys: &[Key::Char('w')],
        verb: Verb::AcceptTrust,
        show: "w",
        hint: |c| if c.codex_trust { "trust folder and hooks" } else { "confirm" },
        avail: |c| c.ticket_trust_ready,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The board's ask key, on the page that shows the same ticket
        // (T-476): the same verb, the same field, the same sentence — ask
        // this ticket's agent from where you are standing, without spending
        // the terminal on a handover. Beside `enter` here as there: go
        // there / ask from here is one choice, read together. The field
        // hangs under the zone's content — the transcript or the note being
        // read — and stays at the zone's foot when that content overflows,
        // the way the card's hangs under the card. "Which agent" has one
        // answer on this page since one claude per ticket, so the rail's
        // selected row does not change where the words go: they reach the
        // ticket's agent, exactly as the board's key sends them.
        keys: &[Key::ShiftEnter],
        verb: Verb::Prompt,
        show: "shift+enter",
        hint: |c| {
            if c.sel_shell || c.sel_terminal {
                "capture output"
            } else {
                ask_hint(c).unwrap_or_default()
            }
        },
        // The ShiftEnter clause, as on the board: where the terminal spells
        // this as a plain Enter the key must be inert AND unhinted, or the
        // press would act on the rail row instead of opening a field.
        // A parked start or a held box (T-1156) stops the agent's road
        // only: a shell's or terminal's capture stays.
        // A NEEDS YOU row's Shift+Enter is the hand's (T-1633): it asks
        // about that hand, or is inert, never this field.
        avail: |c| {
            c.has_ticket
                && !c.hand_focused
                && c.shift_enter()
                && (c.sel_shell
                    || c.sel_terminal
                    || (!(c.ticket_launching || c.ticket_box_held) && ask_hint(c).is_some()))
        },
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 21,
    },
    Binding {
        // The board's `c` (T-674), on the page about the same ticket.
        keys: &[Key::Char('c')],
        verb: Verb::CopyTicket,
        show: "c",
        hint: copy_hint,
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    // The board's `C`, on the page about the same ticket.
    COLLECT,
    Binding {
        // The project's terminal (T-273), from the ticket's page: in the
        // ticket's worktree when it has one — the directory that is hard to
        // reach — else the checkout. Not a session of the ticket (`s` is
        // that, and is why `!` stayed out of T-300's gate: a place to stand
        // is not a seat on the ticket): nothing joins the rail, and the
        // shell is the same one the board's `!` finds. Overlay-only (T-277):
        // the word still says which directory in `?`, the footer stays the
        // rail's.
        keys: &[Key::Char('!')],
        verb: Verb::Terminal,
        show: "!",
        hint: |c| if c.has_worktree { "terminal in worktree" } else { "terminal" },
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('x')],
        verb: Verb::Sleep,
        show: "x",
        // A sleeper's `x` still wakes it. Enter on the same row already
        // reads "wake", so the trailer can omit the extra hint.
        hint: |c| {
            if c.sel_sleeping {
                ""
            } else if c.sel_terminal {
                "close terminal"
            } else if c.sel_shell {
                // A shell's sleep is its close (T-366): the pane is the
                // record, and nothing is parked.
                "close shell"
            } else {
                "sleep"
            }
        },
        avail: |c| (c.sel_session && !c.sel_dead) || c.sel_terminal,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        // Under the rail (T-158): the row it acts on is right above it.
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('v')],
        verb: Verb::OpenDiff,
        show: "v",
        hint: |_| "diff",
        avail: |c| c.has_worktree,
        class: Class::Plain,
        group: Group::Worktree,
        mutates: false,
        prio: 60,
    },
    Binding {
        keys: &[Key::Char('m')],
        verb: Verb::Merge,
        show: "m",
        // The identity line renders this next to the branch state it acts on,
        // which is why the footer never asks for it (prio 0).
        //
        // The one binding that stays live while unhinted. Everywhere else
        // "not available" means inert, because there is nothing useful to
        // say; here there is — "the agent is still working", "no branch on
        // this ticket" — and answering beats silence for the press that comes
        // from muscle memory. The invariant that matters is unbroken: a key
        // that is HINTED always works.
        hint: |c| if c.merge_actionable { or(c.merge_word, "merge") } else { "" },
        avail: always,
        class: Class::Arm,
        group: Group::Worktree,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The board's `t`, on the ticket page (T-227): same verb, same
        // words, beside the `m` it hands the merge to.
        keys: &[Key::Char('t')],
        verb: Verb::ManualMerge,
        show: "t",
        hint: |c| if c.manual_merge { "auto-merge" } else { "merge by hand" },
        avail: |c| c.has_ticket && (c.train_reaches || c.manual_merge),
        class: Class::Plain,
        group: Group::Worktree,
        mutates: true,
        prio: 62,
    },
    Binding {
        // The board's `^o`, on the ticket page (T-411): same verb, same
        // words, overlay-only as on the board (T-597): the mark before the
        // title is the page's only word on the crown.
        keys: &[Key::Ctrl('o')],
        verb: Verb::Crown,
        show: "^o",
        hint: |c| if c.crowned { "uncrown" } else { "crown" },
        avail: |c| c.has_ticket && !c.ticket_archived && c.mcp_tools,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The board's shift+tab, on the ticket page (T-309): same verb, same
        // toggle. HINTED here where it is overlay-only on the board — the
        // ticket page's footer has the room and this page is where a ticket
        // is set up before anyone starts on it. The word is the DESTINATION,
        // `t`'s idiom above: where the press would leave the ticket, since
        // the state row beside it already says where it stands.
        keys: &[Key::BackTab],
        verb: Verb::CycleWorkspace,
        show: "shift+tab",
        hint: workspace_hint,
        avail: |c| c.has_ticket && !c.ticket_archived,
        class: Class::Plain,
        group: Group::Worktree,
        mutates: true,
        prio: 64,
    },
    Binding {
        // The board's `^r` on the ticket page (T-443, T-1535): same verb, same
        // press, gated on `empty_seat` so seated tickets stay protected
        // (T-1269). Drawn beside the tier on the state row, where it operates,
        // so overlay-only in the footer. On a helper (T-2034) it moves that
        // helper, and on its offer the tier the offer starts on.
        keys: &[Key::Ctrl('r')],
        verb: Verb::TierNext,
        show: "^r",
        hint: page_tier_hint,
        avail: page_tier_avail,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 0,
    },
    Binding {
        // `^r` the other way round the ring (T-1242). Off the legacy floor
        // on `^S`'s clause: a terminal without the kitty tier sends the bare
        // `^r`, which steps forward — the same ring, the long way.
        keys: &[Key::Ctrl('R')],
        verb: Verb::TierPrev,
        show: "^R",
        hint: |_| "tier back",
        avail: |c| page_tier_avail(c) && c.rich_keys,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('r'), Key::Char('R')],
        verb: Verb::Rename,
        show: "r",
        hint: |_| "rename",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 70,
    },
    Binding {
        // `n` opens the note the cursor means: the selected rail note on the
        // ticket page, else the description, else a fresh note that becomes
        // the description.
        keys: &[Key::Char('n')],
        verb: Verb::NoteEdit,
        show: "n",
        // One word whether the description exists or not: at 120 columns
        // anything longer than `describe` is what the footer drops, and a
        // described ticket is the common case once this exists. `describe`
        // is true either way — the editor opens on what is there.
        hint: |c| {
            if c.sel_crown_ghost {
                "edit first"
            } else if c.sel_crown_doc {
                "edit"
            } else if c.sel_note && (c.sel_note_page || c.sel_note_file) {
                "edit note"
            } else if c.sel_note {
                // Enter already advertises the same edit. Keep n as an alias.
                ""
            } else {
                "describe"
            }
        },
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 95,
    },
    Binding {
        // The editor's `^g` without the editor first (T-2057): the selected note
        // opens in the person's own editor, and leaving it saves and lands
        // back here.
        keys: &[Key::Ctrl('g')],
        verb: Verb::EditorExternal,
        show: "^g",
        hint: |c| c.editor_word,
        avail: |c| (c.sel_note || c.sel_crown_doc) && !c.editor_word.is_empty(),
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 22,
    },
    Binding {
        // Shift on the note axis: the same target, harder — always a NEW
        // note, never the one under the cursor. Overlay-only; `n` teaches
        // the axis.
        keys: &[Key::Char('N')],
        verb: Verb::NoteNew,
        show: "N",
        hint: |_| "new note",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // Overlay-only; the composer is where the footer teaches this. See the
        // board's copy.
        keys: &[Key::Ctrl('t')],
        verb: Verb::TagPrefix,
        show: "^t",
        hint: |_| "tags",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // The board's links key on the ticket's own page, overlay-only like
        // the board's. The state row named it while a fetched body held a
        // link until T-312; `?` is the one home now.
        keys: &[Key::Ctrl('k')],
        verb: Verb::Links,
        show: "^k",
        hint: |_| "links",
        avail: |c| c.ticket_linkable,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // See the board's copy.
        keys: &[Key::Ctrl('K')],
        verb: Verb::LinkFirst,
        show: "^K",
        hint: |_| "open first link",
        avail: |c| c.ticket_linkable && c.rich_keys,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The board's summary key on the ticket's own page (T-696).
        keys: &[Key::Ctrl('j')],
        verb: Verb::Summary,
        show: "^j",
        hint: |_| "summary",
        avail: |c| c.ticket_summarised,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The board's pull requests key on the ticket's own page (T-759).
        keys: &[Key::Ctrl('h')],
        verb: Verb::PullRequests,
        show: "^h",
        hint: |_| "prs",
        avail: |c| c.has_prs,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The board's quick cycle, on the screen that shows the same ticket.
        // `has_ticket` is what the board gates on; here the ticket is the
        // screen, so only the registry can be empty.
        keys: DIGITS,
        verb: Verb::TagCycle,
        show: "1-0",
        hint: |_| "cycle tag",
        avail: |c| c.tags_exist,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 0,
    },
    Binding {
        // On a page the only deletable object is the selected note. Keep
        // both note keys together even in the narrow footer.
        keys: &[Key::Char('d')],
        verb: Verb::DeletePrefix,
        show: "d",
        hint: |_| "delete note",
        avail: |c| c.sel_note,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 20,
    },
    Binding {
        // Keep q under MOVE AROUND in help. Esc has a reserved place
        // beside ? in the footer even when the ticket has many actions.
        keys: &[Key::Char('q'), Key::Ctrl(']'), Key::Ctrl('5')],
        verb: Verb::Back,
        show: "q",
        hint: |c| if c.page_back { "back" } else { "board" },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |c| if c.page_back { "back" } else { "board" },
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 254,
    },
];

static DIFF: &[Binding] = &[
    Binding {
        keys: &[Key::Tab],
        verb: Verb::GitCommits,
        show: "tab",
        // The word is the OTHER view's title word, because that is where the
        // key is drawn (T-347): the identity row spells `push / pull` or
        // `uncommitted` and this hint sits beside it. `push / pull commits` /
        // `uncommitted changes` said the same thing one clause longer, and
        // the longer pair did not fit a 60-column title row.
        hint: |c| if c.git_commits { "uncommitted" } else { "push / pull" },
        avail: |c| c.checkout_diff,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        // Overlay-only: drawn on the identity row beside the `↑N ↓N` that is
        // the reason to press it — a hint sits where it operates, like
        // `n N file` beside FILES.
        prio: 0,
    },
    Binding {
        // A vertical list takes ↓ ↑ and nothing sideways.
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::ScrollDown,
        show: "jk",
        // The diff is read, not picked, so here j/k scroll and the hint says
        // so out loud. The push / pull lists are the one part that is picked:
        // there the same keys walk the commits, and the window follows.
        hint: |c| if c.git_commits { "commit" } else { "scroll" },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0, // Beside the hunk pane, or above the lists.
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::OpenCommit,
        show: "enter",
        hint: |_| "open",
        avail: |c| c.git_commits && c.commit_row,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0, // Above the lists, beside `jk commit`.
    },
    Binding {
        // Every repo the lists compare, fetched at once (T-455): the remote
        // is what the TO PULL side reads, so the key sits above the lists.
        // Stands down while a fetch runs; the rows say `fetching…`.
        keys: &[Key::Char('f')],
        verb: Verb::GitFetch,
        show: "f",
        hint: |_| "fetch",
        avail: |c| c.git_commits && c.git_fetchable && !c.git_fetching,
        class: Class::Plain,
        group: Group::Worktree,
        // It writes remote-tracking refs: not an observer's to press.
        mutates: true,
        prio: 0, // Above the lists, beside `jk commit`.
    },
    Binding {
        keys: &[Key::Char('n'), Key::Char('N')],
        verb: Verb::NextFile,
        show: "n N",
        hint: |_| "file",
        avail: |c| !c.git_commits,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0, // Beside FILES, or the file heading in the single-pane view.
    },
    Binding {
        keys: &[Key::Char('}'), Key::Char('{'), Key::PageDown, Key::PageUp],
        verb: Verb::PageDown,
        show: "{ }",
        hint: |_| "page",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0, // Beside the hunk pane.
    },
    Binding {
        keys: &[Key::Char('z')],
        verb: Verb::ViewPrefix,
        show: "z",
        hint: |_| "context, layout…",
        avail: |c| !c.git_commits,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 35,
    },
    Binding {
        keys: &[Key::Char('R')],
        verb: Verb::Refresh,
        show: "R",
        hint: |_| "refresh",
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 40,
    },
    Binding {
        // The project's terminal (T-273) on the diff's own target: a branch
        // diff with its worktree present opens the worktree's, the checkout
        // diff the checkout's — the same directory the diff reads. Until
        // T-273 this was `$SHELL` in the foreground, gone on return.
        // Overlay-only since T-277, like the other two.
        keys: &[Key::Char('!')],
        verb: Verb::Terminal,
        show: "!",
        hint: |c| if c.worktree_present { "terminal in worktree" } else { "terminal" },
        avail: always,
        class: Class::Plain,
        group: Group::Worktree,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc, Key::Ctrl(']'), Key::Ctrl('5')],
        verb: Verb::Back,
        show: "q",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

static DIFF_VIEW: &[Binding] = &[
    Binding {
        keys: &[Key::Char('z')],
        verb: Verb::Density,
        show: "z",
        hint: |c| or(c.density_word, "context lines"),
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('s')],
        verb: Verb::SwapPanes,
        show: "s",
        hint: |_| "swap list / diff",
        avail: |c| !c.two_pane,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 20,
    },
];

/// The release notes screen: read-only, so the diff's reading keys on the
/// diff's verbs — `App::dispatch` routes them on the screen. `n N` step by
/// release the way they step by file there; nothing here mutates.
static RELEASES: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::ScrollDown,
        show: "jk",
        hint: |_| "scroll",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('n'), Key::Char('N')],
        verb: Verb::NextFile,
        show: "n N",
        hint: |_| "next / previous release",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('}'), Key::Char('{'), Key::PageDown, Key::PageUp],
        verb: Verb::PageDown,
        show: "{ }",
        hint: |_| "page",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "q",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The guided tour's lesson list (T-763). Enter hands the practice board
/// the keys, where the lesson has something to try; the board gives them
/// back on its own Esc.
static TOUR: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "lesson",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "try it",
        avail: |c| c.tour_tryable,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('r')],
        verb: Verb::Repeat,
        show: "r",
        hint: |_| "replay",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// Setup (T-816): one question at a time, and a barrier, so no board key
/// reaches past it. Its way out is the last page's Enter, which applies the
/// answers; q and Esc leave with nothing applied, and ^c quits as it does
/// on the board (T-850, the author: "can't quit setup without applying").
/// The next open of the folder asks again.
static SETUP: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "choose",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| if c.setup_ready { "done" } else { "next" },
        avail: |c| !c.setup_blocked,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Space],
        verb: Verb::SetupSwitch,
        show: "space",
        hint: |_| "switch",
        avail: |c| c.setup_switches,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Char('s')],
        verb: Verb::SetupSkip,
        show: "s",
        hint: |_| "skip",
        avail: |c| c.setup_skip,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('h'), Key::Left],
        verb: Verb::CursorLeft,
        show: "h",
        hint: |_| "back",
        avail: |c| c.setup_back,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 40,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "q",
        hint: |_| "quit setup",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
    // Overlay-only, as on the board: the spelling of leaving a program.
    Binding {
        keys: &[Key::Ctrl('c')],
        verb: Verb::Quit,
        show: "^c",
        hint: |_| "quit mesimon",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
    // A barrier inherits no `?`: Setup carries its own.
    Binding {
        keys: &[Key::Char('?')],
        verb: Verb::Help,
        show: "?",
        hint: |_| "keys",
        avail: always,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 255,
    },
];

static DUPLICATE: &[Binding] = &[
    Binding {
        keys: &[Key::Tab, Key::Down],
        verb: Verb::CursorDown,
        show: "tab",
        hint: |_| "next",
        avail: |c| !c.duplicate_copying,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::BackTab, Key::Up],
        verb: Verb::CursorUp,
        show: "shift+tab",
        hint: |_| "previous",
        avail: |c| !c.duplicate_copying,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Space],
        verb: Verb::Act,
        show: "space",
        hint: |_| "toggle",
        avail: |c| !c.duplicate_copying && c.duplicate_checkbox,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Save,
        show: "enter",
        hint: |_| "duplicate",
        avail: |c| !c.duplicate_copying,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 30,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::Cancel,
        show: "esc",
        hint: |_| "cancel",
        avail: |c| !c.duplicate_copying,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 40,
    },
];

/// The note confirmation uses the dialog frame instead of the board status.
pub const NOTE_DELETE_PROMPT: &str = "d again to delete note";
pub const NOTE_DELETE_CANCEL: &str = "any other key cancels";

/// The `d` chord tail. Nothing else is bound here: any other key cancels, so
/// the only way to delete is to mean it twice.
static DELETE: &[Binding] = &[
    Binding {
        keys: &[Key::Char('d')],
        verb: Verb::Delete,
        show: "d",
        hint: |c| {
            if c.sel_note {
                "delete note"
            } else if c.col_header {
                "delete column"
            } else {
                "delete ticket"
            }
        },
        avail: always,
        class: Class::Grace,
        group: Group::Ticket,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('D')],
        verb: Verb::DeleteDiscard,
        show: "D",
        hint: |_| "delete + discard the branch",
        avail: |c| c.has_worktree && !c.sel_note,
        class: Class::Grace,
        group: Group::Worktree,
        mutates: true,
        prio: 20,
    },
];

/// The `a` chord tail, reached only when `a` would archive. Like the delete
/// chord, nothing else is bound here: any other key cancels.
static ARCHIVE: &[Binding] = &[Binding {
    keys: &[Key::Char('a')],
    verb: Verb::Archive,
    show: "a",
    hint: |_| "archive it",
    avail: always,
    class: Class::Grace,
    group: Group::Ticket,
    mutates: true,
    prio: 10,
}];

/// The aside chord's one key (T-2055); any other cancels.
static ASIDE: &[Binding] = &[Binding {
    keys: &[Key::Char('x')],
    verb: Verb::PrAside,
    show: "x",
    hint: |_| "set aside",
    avail: always,
    class: Class::Grace,
    group: Group::Ticket,
    mutates: true,
    prio: 10,
}];

/// The merge dialog's keys (T-431). `m` performs what the dialog names —
/// the second `m` of the old two-press flow, now with a frame around the
/// question — Esc and `q` decline. Nothing else is bound: a stray key
/// cancels, the chord tails' rule. Every key is withheld while the merge
/// runs (`merge_confirm` empty), so the bottom edge goes quiet for exactly
/// the seconds git takes, and the answer to "did it hear me" is the spinner.
static MERGE_CHORD: &[Binding] = &[
    Binding {
        keys: &[Key::Char('m')],
        verb: Verb::MergeConfirm,
        show: "m",
        hint: |c| c.merge_confirm,
        avail: |c| !c.merge_confirm.is_empty(),
        class: Class::Plain,
        group: Group::Worktree,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Esc, Key::Char('q')],
        verb: Verb::Cancel,
        show: "esc",
        // Only the first optional message offers a skip.
        hint: |c| match c.merge_confirm {
            "merge" => "cancel",
            "send it" => "skip",
            _ => "not now",
        },
        avail: |c| !c.merge_confirm.is_empty(),
        class: Class::Plain,
        group: Group::Worktree,
        mutates: false,
        prio: 20,
    },
];

static SLEEP_CONFIRM: &[Binding] = &[
    Binding {
        keys: &[Key::Char('x')],
        verb: Verb::SleepConfirm,
        show: "x",
        hint: |_| "discard and park",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::Cancel,
        show: "esc",
        hint: |_| "cancel",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 10,
    },
];

/// The `z` chord tail (T-74). A tail you stay in: `z` walks the preset
/// ring, Enter takes the pick, Esc leaves — and, like the other chords, a
/// key bound to nothing here cancels rather than acts.
static SNOOZE: &[Binding] = &[
    Binding {
        keys: &[Key::Char('z')],
        verb: Verb::SnoozeNext,
        show: "z",
        hint: |_| "next",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::SnoozeConfirm,
        show: "enter",
        hint: |c| crate::snooze::hint_for_label(c.snooze_word),
        avail: always,
        class: Class::Grace,
        group: Group::Ticket,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::SnoozeCancel,
        show: "esc",
        hint: |_| "cancel",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 30,
    },
];

/// A tag-list entry's own keys: on an entry, outside the name field and
/// the column's blocked-tags picker.
fn tag_entry_avail(c: &Ctx) -> bool {
    !c.tag_naming && c.tag_on_entry && !c.picking_blocked_tags
}

/// The `^t` chord tail. Like the delete and archive chords this inherits
/// nothing, so a stray key cancels rather than acting — but unlike them it is
/// a place you stay: a digit picks an axis and advances it, and the tail
/// holds so the next digit can pick another axis without a second `^t`.
///
/// Every binding stands down while `tag_naming`, which is what lets the same
/// digits be text inside the name field one keystroke later.
static TAG: &[Binding] = &[
    Binding {
        keys: &[
            Key::Char('h'),
            Key::Char('j'),
            Key::Char('k'),
            Key::Char('l'),
            Key::Left,
            Key::Down,
            Key::Up,
            Key::Right,
        ],
        verb: Verb::TagLeft,
        show: "hjkl",
        hint: |_| "move",
        avail: |c| !c.tag_naming,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        // The board's nudge, in the picker's grid: one press takes the tag
        // under the cursor one cell along its axis or one axis over, and the
        // cursor rides with it. Along the row it is order — what the row
        // draws and what a repeated digit walks. Across rows it is the axis
        // itself, and before this a tag created on the wrong one had no
        // repair: `d` is the only other way off an axis and it strips the tag
        // from every ticket on the way out.
        //
        // `HJKL` and the four Alt directions ride ONE binding on purpose.
        // Alt is admitted only where no capability stands behind it
        // (`alt_is_admitted_only_for_a_nudge`), and sharing the key list is
        // the strongest form of that: the accelerator cannot reach a move the
        // legacy floor does not already make, because it is the same entry.
        // Shift stays on its axis too — `hjkl` steps, `HJKL` steps carrying.
        keys: &[
            Key::Char('H'),
            Key::Char('J'),
            Key::Char('K'),
            Key::Char('L'),
            Key::AltLeft,
            Key::AltDown,
            Key::AltUp,
            Key::AltRight,
        ],
        verb: Verb::TagCarryLeft,
        show: "HJKL",
        hint: |_| "move tag",
        avail: tag_entry_avail,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 15,
    },
    Binding {
        keys: DIGITS,
        verb: Verb::TagGroup,
        show: "1-0",
        hint: |_| "group",
        avail: |c| !c.tag_naming,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::TagToggle,
        show: "enter",
        hint: |c| {
            if c.tag_naming {
                "save"
            } else if !c.tag_on_entry {
                "new tag"
            } else if c.tag_worn {
                "remove"
            } else {
                "add"
            }
        },
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 30,
    },
    Binding {
        // `shift+tab` walks the ramp the other way — one binding, so the
        // footer spends no cell on it (`directional` tells them apart).
        keys: &[Key::Tab, Key::BackTab],
        verb: Verb::TagColor,
        show: "tab",
        hint: |_| "colour",
        avail: tag_entry_avail,
        class: Class::Plain,
        group: Group::View,
        mutates: true,
        prio: 40,
    },
    Binding {
        keys: &[Key::Char('r')],
        verb: Verb::TagRename,
        show: "r",
        hint: |_| "rename",
        avail: tag_entry_avail,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 50,
    },
    Binding {
        // Deleting reaches every ticket wearing the tag, so it takes two
        // deliberate presses — the same grace the `d` and `a` chords give a
        // single card, for a change with a wider blast radius.
        keys: &[Key::Char('d')],
        verb: Verb::TagForget,
        show: "d",
        hint: |c| {
            // `show` already prints the key; the footer composes "d <hint>".
            if c.tag_forget_armed {
                "again to delete it everywhere"
            } else {
                "delete"
            }
        },
        avail: tag_entry_avail,
        class: Class::Grace,
        group: Group::Ticket,
        mutates: true,
        prio: 60,
    },
    Binding {
        // One Esc binding, two meanings, because an atom may not appear twice
        // in a scope whatever its `avail`. Naming backs out of the field;
        // otherwise it closes the picker.
        keys: &[Key::Esc, Key::Ctrl('t')],
        verb: Verb::TagDone,
        show: "esc",
        hint: |c| {
            if c.tag_naming {
                "cancel"
            } else {
                "done"
            }
        },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

static MOVE: &[Binding] = &[
    Binding {
        keys: &[Key::Char('>'), Key::Char('<')],
        verb: Verb::Grab,
        show: "> <",
        hint: |_| "repeat to move",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Esc, Key::Char('q')],
        verb: Verb::Cancel,
        show: "other key",
        hint: |_| "cancel",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 250,
    },
];

static MENU: &[Binding] = &[
    Binding {
        // A vertical list takes ↓ ↑ and nothing sideways.
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "choose",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The Settings dialog's section list (T-717): the menu's three shapes,
/// and `b` (T-361), the scope switch, hinted and live only on a section
/// with a row a board can set. `l` and → step into the page as Enter does,
/// and say nothing: Enter is the hinted spelling.
static SECTIONS: &[Binding] = &[
    Binding {
        keys: &[Key::Char('b')],
        verb: Verb::PrefScope,
        show: "b",
        hint: |c| if c.pref_scope_board { "machine" } else { "this board" },
        avail: |c| c.pref_scope_offered,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "section",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('l'), Key::Right],
        verb: Verb::CursorRight,
        show: "l",
        hint: |_| "open",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "open",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// A Settings section's page (T-717): the cursor over its rows, Enter
/// changes the one under it, and Esc goes back to the section list — as do
/// `h` and ←, unhinted, the mirror of the list's `l`.
static SETTING_ROWS: &[Binding] = &[
    Binding {
        keys: &[Key::Char('b')],
        verb: Verb::PrefScope,
        show: "b",
        hint: |c| if c.pref_scope_board { "machine" } else { "this board" },
        avail: |c| c.pref_scope_offered,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('h'), Key::Left],
        verb: Verb::CursorLeft,
        show: "h",
        hint: |_| "sections",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    // The Usage page's readout reads again on `r`, as its dialog's does.
    Binding {
        keys: &[Key::Char('r')],
        verb: Verb::UsageRefresh,
        show: "r",
        hint: |c| if c.usage_reading { "reading" } else { "read now" },
        avail: |c| c.settings_section == SettingsSection::Usage && !c.usage_reading,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 25,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "change",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "sections",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The agent-prompt list's keys (T-353), the shapes of a list one level
/// under Settings: Esc goes back to the Agents page.
static SETTINGS: &[Binding] = &[
    Binding {
        keys: &[Key::Space],
        verb: Verb::ToggleBackgroundTaskNotice,
        show: "space",
        hint: |c| if c.prompts.background_task_notice_off { "turn on" } else { "turn off" },
        avail: |c| c.background_task_prompt_selected,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 25,
    },
    Binding {
        keys: &[Key::Char('b')],
        verb: Verb::PrefScope,
        show: "b",
        hint: |c| if c.pref_scope_board { "machine" } else { "this board" },
        avail: |c| c.pref_scope_offered,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "choose",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The CLAUDE.md dialog's four answers (T-217). Enter and Esc are the list
/// dialogs' own verbs, which is what keeps "one verb per key across screens"
/// true; `c` and `i` are the two this surface adds.
///
/// The three answers wear `Group::Sessions` — the drawer's precedent, where a
/// dialog's keys take the group of what they act on, and what these act on is
/// what every future session gets told. `Group::App` would have been the
/// tempting read and is structurally wrong: `footer_split` reserves it for the
/// right-hand cluster, so an answer in it lands in the FOOTER rather than in
/// the frame's own edge, which is where a dialog teaches itself.
///
/// `c` writes nothing and stamps nothing — copying is not evidence of pasting
/// — so it is the one key here that leaves the dialog standing. `i` is the
/// only way to answer "never", and it is affordable exactly because
/// `mesimon doctor` prints the brief whatever the stamp says and the Settings
/// row still turns it on.
static BRIEF: &[Binding] = &[
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        // The switch's fate, not the key's: the dialog above already says
        // where the text goes, and this is the half the user is deciding.
        hint: |_| "turn on",
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('c')],
        verb: Verb::BriefCopy,
        show: "c",
        hint: |_| "copy",
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        // Not "back": this dialog is a question, and Esc's answer is "not
        // now" — different from `i`'s "not ever", and it has to read so.
        hint: |_| "not now",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The shared checkout notice's two answers (T-2134).
static SHARED_FOLDER: &[Binding] = &[
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "create ticket",
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "cancel",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

static CROWN_OFFER: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "↑↓",
        hint: |_| "choose",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 15,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "skip",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('b')],
        verb: Verb::CrownOfferScope,
        show: "b",
        hint: |c| if c.crown_offer_board { "all boards" } else { "this board" },
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 0,
    },
];

static CROWN_PLAYBOOK: &[Binding] = &[
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| if c.crown_playbook_unread { "retry" } else { "save" },
        avail: |c| !c.crown_offer_exists,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('e')],
        verb: Verb::CrownOfferEdit,
        show: "e",
        hint: |_| "edit",
        avail: |c| !c.crown_playbook_loading,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Char('b')],
        verb: Verb::CrownOfferScope,
        show: "b",
        hint: |c| if c.crown_offer_board { "global" } else { "board" },
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 25,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "scroll",
        avail: |c| c.crown_offer_scrolls,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
];

/// The sharing dialog's three shapes are the menu's (T-334), with Enter's
/// hint read off the row under the cursor — the rows are the board's
/// members and the relay's boards and the mode builds them, so the keymap
/// cannot know which of `sign in`, `publish`, `invite`, `copy`, `remove`,
/// `join`, `open` the press is. A row that is only read has no word, and
/// the same emptiness makes Enter inert there.
static SHARING: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.sharing_enter_word,
        avail: |c| !c.sharing_enter_word.is_empty(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// Remote Control's pages (T-2071). Enter's word is the page's, as the
/// sharing dialog's is its row's. `x` is named by the line of the page that
/// says Remote Control is on with nothing connected, not by the frame.
static REMOTE: &[Binding] = &[
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.remote_enter,
        avail: |c| !c.remote_enter.is_empty(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Left, Key::Right, Key::Char('h'), Key::Char('l'), Key::Tab],
        verb: Verb::RemoteSwap,
        show: "← →",
        hint: |_| "assistant",
        avail: |c| c.remote_sides,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 12,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |c| if c.remote_short { "" } else { "select" },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Char('k'), Key::Up],
        verb: Verb::CursorUp,
        show: "jk",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('a')],
        verb: Verb::RemoteAccount,
        show: "a",
        hint: |_| "account",
        avail: |c| c.remote_account,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('x')],
        verb: Verb::RemoteTurnOff,
        show: "x",
        hint: |_| "turn off",
        avail: |c| c.remote_idle,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |c| if c.remote_esc.is_empty() { "close" } else { c.remote_esc },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// A field on one of those pages: every other key is a character of it.
static REMOTE_FIELD: &[Binding] = &[
    Binding {
        keys: &[Key::Char('?')],
        verb: Verb::RemoteWhy,
        show: "?",
        hint: |c| if c.remote_why { "hide" } else { "why three words" },
        avail: |c| c.remote_words,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 5,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.remote_enter,
        avail: |c| !c.remote_enter.is_empty(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 10,
    },
    Binding {
        keys: &[Key::Down, Key::Tab],
        verb: Verb::CursorDown,
        show: "↑↓",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Up, Key::BackTab],
        verb: Verb::CursorUp,
        show: "↑↓",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |c| if c.remote_esc.is_empty() { "back" } else { c.remote_esc },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The tiers list (T-443): the Sharing list's shapes — a row per tier and
/// one to make one, Enter's word read off the row under the cursor — plus
/// the Settings dialog's `b`, because the list has two scopes, and the
/// board's nudge, because the list has an order (T-562).
static TIERS: &[Binding] = &[
    Binding {
        keys: &[Key::Char('b')],
        verb: Verb::PrefScope,
        show: "b",
        hint: |c| if c.pref_scope_board { "machine" } else { "this board" },
        avail: |c| c.pref_scope_offered,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        // The board's nudge on a list with one axis (T-562, user: "same
        // keys"): `jk` steps the cursor, `JK` steps it carrying the tier,
        // and the Alt atoms are the shifted letters' twins in the same entry
        // (`alt_is_admitted_only_for_a_nudge`). The order is the one `^n`
        // cycles and the Default tier row steps through.
        keys: &[Key::Char('J'), Key::Char('K'), Key::AltUp, Key::AltDown],
        verb: Verb::Nudge,
        show: "JK",
        hint: |_| "move",
        avail: |c| c.tier_can_nudge,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 15,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.tiers_enter_word,
        avail: |c| !c.tiers_enter_word.is_empty(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The boards list (T-733), one level under Settings → Crown: the Tiers
/// list's shapes — `jk` select, Enter does what the row says (link an open
/// board, unlink a linked one on the second press, type a folder), Esc back.
static BOARDS: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.boards_enter_word,
        avail: |c| !c.boards_enter_word.is_empty(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The helpers list and a helper's page (T-2039), one level under Settings ›
/// Agents: the boards list's three keys, Enter doing what the row says.
static HELPERS: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.helpers_enter_word,
        avail: |c| !c.helpers_enter_word.is_empty(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The import list (T-1532), one level under Settings › Behaviour: the
/// boards open on this machine, then the switches for the one chosen.
static IMPORT: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Space],
        verb: Verb::SetupSwitch,
        show: "space",
        hint: |_| "switch",
        avail: |c| c.import_switches,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.import_enter_word,
        avail: |c| !c.import_enter_word.is_empty(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// One tier's page (T-443): the column dialog's shapes — `h`/`l` step the
/// provider, the model and the effort both ways, Enter steps forward, edits
/// a field in place, or deletes on the second press; `i` types a model the
/// provider's list lacks (T-951).
static TIER_EDIT: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('h'), Key::Left, Key::Char('l'), Key::Right],
        verb: Verb::CursorLeft,
        show: "h l",
        hint: |_| "step",
        avail: |c| c.tier_on_step,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 15,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.tier_edit_enter_word,
        avail: |c| !c.tier_edit_enter_word.is_empty(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('i')],
        verb: Verb::TierModelName,
        show: "i",
        hint: |_| "type a name",
        avail: |c| c.tier_on_model,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 25,
    },
    Binding {
        keys: &[Key::Char('r')],
        verb: Verb::TierModelsRefresh,
        show: "r",
        hint: |_| "refresh",
        avail: |c| c.tier_models_refresh,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The theme picker's three shapes are the menu's. `Act` does not mutate:
/// nothing the daemon owns changes, and the file it writes is this
/// machine's own preference.
static THEME: &[Binding] = &[
    // The scope switch (T-746): offered here as on the section list, so a
    // pick a board's own theme would hide can be made the board's.
    Binding {
        keys: &[Key::Char('b')],
        verb: Verb::PrefScope,
        show: "b",
        hint: |c| if c.pref_scope_board { "machine" } else { "this board" },
        avail: |c| c.pref_scope_offered,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 40,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "preview",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "keep",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    // Which state the pick is for (T-485): the hint names the next stop,
    // so the footer teaches the cycle one press at a time.
    Binding {
        keys: &[Key::Tab],
        verb: Verb::ThemeSlot,
        show: "tab",
        hint: |c| match c.theme_tab_word {
            "light" => "for light",
            "dark" => "for dark",
            _ => "for both",
        },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('h'), Key::Left],
        verb: Verb::CursorLeft,
        show: "h",
        hint: |_| "sections",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "sections",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// One row of the Esc menu. A row is a [`Verb`], not a key — which is how the
/// menu can offer actions that have no binding at all (the two lists) beside
/// actions that do (peek), showing the key so the menu teaches it.
pub struct MenuItem {
    pub verb: Verb,
    /// Full words: the menu has room the footer does not, and the counts the
    /// header chip carries are spelled out here.
    pub label: fn(&Ctx) -> String,
    /// A one-line consequence, or `""`.
    pub detail: fn(&Ctx) -> String,
    pub avail: Avail,
    /// The key that also does this, for the row's right edge.
    pub key: &'static str,
}

/// The three spellings in which a row's detail may name Enter (T-677). A
/// detail says one fact the label lacks — what the value means, what it
/// costs, or why the row is inert — and the footer already says what Enter
/// does, so these are the presses a footer word cannot carry.
pub const HINT_ENTER_WORDS: [&str; 3] =
    ["enter again confirms", "enter tries again", "enter copies it"];

/// Every string literal in `src` (Rust source; comments skipped) that names
/// Enter outside [`HINT_ENTER_WORDS`]. The tests that hold the hint rule read
/// the item lists and the sharing rows through it.
pub fn hints_explaining_enter(src: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '\'' => {
                // A char literal ('"' among them) or a lifetime: neither
                // opens a string.
                if chars.next() == Some('\\') {
                    for c in chars.by_ref() {
                        if c == '\'' {
                            break;
                        }
                    }
                } else if chars.peek() == Some(&'\'') {
                    chars.next();
                }
            }
            '"' => {
                let mut lit = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        c => lit.push(c),
                    }
                }
                let low = lit.to_lowercase();
                if low.contains("enter ") && !HINT_ENTER_WORDS.iter().any(|w| low.contains(w)) {
                    found.push(lit);
                }
            }
            _ => {}
        }
    }
    found
}

static MENU_ITEMS: &[MenuItem] = &[
    MenuItem {
        // What is wrong outranks what is on offer (T-2177).
        verb: Verb::Warnings,
        label: |c| format!("Warnings ({})", c.warnings),
        detail: |_| "what stopped working, and how to fix it".into(),
        avail: |c| c.warnings > 0,
        key: "i",
    },
    MenuItem {
        verb: Verb::Reload,
        label: |_| "Restart on the new build".into(),
        detail: |_| "a newer mesimon is on disk ∙ sessions keep running".into(),
        avail: |c| c.update_ready,
        key: "U",
    },
    MenuItem {
        verb: Verb::InstallUpdate,
        label: |c| {
            if c.release_by_brew {
                format!("Upgrade to {} with brew", c.release_tag)
            } else {
                format!("Install {}", c.release_tag)
            }
        },
        // Says where it stops. The download is not the restart: a board that
        // swapped its own binary out from under a running session without
        // saying so would be the trespass `U` exists to avoid. A binary brew
        // installed is brew's to replace, so that row hands over the command.
        detail: |c| {
            if c.release_by_brew {
                "copies brew upgrade mesimon, to run in a shell".into()
            } else {
                "downloads and verifies it ∙ nothing restarts yet".into()
            }
        },
        // The tag is half the row, so a flag without one is not an offer.
        avail: |c| c.release_available && !c.release_tag.is_empty(),
        key: "",
    },
    MenuItem {
        verb: Verb::RestartServer,
        label: |_| "Restart the private tmux server".into(),
        // The why, and the cost: every session parks (and wakes back by
        // the road a sleep does), and a `!` terminal is gone with the
        // server. The advisory row already said the folder.
        detail: |_| "macOS cut it off from your files ∙ sessions park, ! terminals close".into(),
        avail: |c| c.server_cut_off,
        key: "",
    },
    MenuItem {
        verb: Verb::ReloadShellEnv,
        label: |c| {
            if c.shell_env_failed {
                "Try the shell environment again".into()
            } else {
                "Reload the shell environment".into()
            }
        },
        // The chip already said what changed; the row says what taking it
        // reaches. A pane's environment is fixed at exec, so "live panes keep
        // theirs" is not a caveat to bury — it is the difference between this
        // working and the user concluding it did nothing.
        detail: |c| {
            if c.shell_env_failed {
                "your shell did not answer ∙ panes are on a fallback".into()
            } else {
                "new sessions and wakes get it ∙ live panes keep theirs".into()
            }
        },
        avail: |c| c.shell_env_stale || c.shell_env_failed,
        key: "",
    },
    MenuItem {
        verb: Verb::SleepAllDone,
        label: |c| format!("Sleep {} on finished tickets", plural(c.bulk_sleep, "agent")),
        detail: |c| match gib(c.bulk_sleep_bytes) {
            Some(g) => format!("frees ~{g:.1}GiB ∙ they wake where they left off"),
            None => "frees their memory ∙ they wake where they left off".into(),
        },
        avail: |c| c.bulk_sleep > 0,
        key: "X",
    },
    MenuItem {
        verb: Verb::ArchiveAllDone,
        label: |c| {
            let noun = if c.bulk_archive == 1 { "ticket" } else { "tickets" };
            format!("Archive {} finished {noun}", c.bulk_archive)
        },
        detail: |c| match gib(c.bulk_archive_bytes) {
            Some(g) => format!("frees ~{g:.1}GiB on disk ∙ restore any of them later"),
            None => "the columns that offer it ∙ restore any of them later".into(),
        },
        avail: |c| c.bulk_archive > 0,
        key: "",
    },
    // Auto merge, offered when it has work (T-1126): on your own the board
    // starts with it off, since the train lands an agent's branch in main
    // with no review, and a finished branch waiting in REVIEW is the moment
    // the choice is worth making. The row IS the Settings switch, one level
    // up where a chip can take it; Settings › Behaviour turns it off again.
    MenuItem {
        verb: Verb::MergeTrainOffer,
        label: |c| format!("Auto merge {}", plural(c.train_offer, "finished ticket")),
        detail: |_| "into main while this board is open ∙ Settings turns it off".into(),
        avail: |c| c.train_offer > 0,
        key: "",
    },
    MenuItem {
        verb: Verb::ExternalDrawer,
        label: |_| "External sessions".into(),
        detail: |_| "agent sessions in this repo that mesimon did not start".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::ArchivedList,
        label: |_| "Archived tickets".into(),
        detail: |_| "off the board, still here".into(),
        avail: |c| c.has_archived,
        key: "",
    },
    // Board sharing (T-334; one row since T-335). The row names where the
    // board stands and opens the one dialog: signed out it says so and the
    // dialog starts on the identity; shared it names the members and the
    // sync; joined it names the owner. Sign-in, publishing, inviting,
    // joining and leaving are all rows of that dialog. With board sharing
    // held (T-653) the row is Remote Control's alone and says so (T-637):
    // the page it opens is Remote Control's, with the account inside.
    MenuItem {
        verb: Verb::Sharing,
        label: |c| {
            if !c.teams {
                if c.team_signed_in {
                    "Remote Control".into()
                } else {
                    "Remote Control: not signed in".into()
                }
            } else if c.team_shared && !c.team_owner {
                format!("Shared by {} ∙ {}", c.team_owner_name, c.team_sync)
            } else if c.team_shared {
                format!("Shared with {} ∙ {}", plural(c.team_members, "member"), c.team_sync)
            } else if c.team_signed_in {
                "Sharing".into()
            } else {
                "Sharing: not signed in".into()
            }
        },
        detail: |c| {
            if !c.teams && !c.team_signed_in {
                "this board on your phone, or in Claude or ChatGPT ∙ needs a license key".into()
            } else if !c.teams {
                "pair a phone or connect an assistant to this board".into()
            } else if !c.team_signed_in {
                "sign in to a relay to share this board or join one".into()
            } else if c.team_shared && !c.team_owner {
                format!("{} ∙ your boards ∙ leave", plural(c.team_members, "member"))
            } else if c.team_shared {
                "invite codes, members, your boards, stop sharing".into()
            } else if c.team_boards > 0 {
                format!("share this board ∙ {} you belong to", plural(c.team_boards, "board"))
            } else {
                "share this board, or join one with a code".into()
            }
        },
        avail: |c| (c.teams || c.mesophon) && !c.practice,
        key: "",
    },
    // The door to the preferences. Never a suggestion — a setting is not
    // something worth doing right now — and it names what is behind it, so
    // nobody opens it to find out.
    MenuItem {
        verb: Verb::Settings,
        label: |_| "Settings".into(),
        // Names what is behind the door, and fits the row: the detail's
        // budget is 56 cells, so it names some of the eight sections.
        detail: |_| "theme, notifications, agents, crown, usage".into(),
        avail: always,
        key: ",",
    },
    // The guided tour (T-763): the board's moves, each played on a practice
    // board and, where it can be, tried there. Never a suggestion — a
    // newcomer finds it in the menu, and nobody else is told twice.
    MenuItem {
        verb: Verb::Tour,
        label: |_| "Guided tour".into(),
        detail: |_| "every move, shown and tried on a practice board".into(),
        // Not from inside the tour's own practice board.
        avail: |c| !c.practice,
        key: "",
    },
    // What this build is, in its own words. Never a
    // suggestion either — the header's update chip is the one that says a
    // NEWER one exists, and this row reads the notes the binary carries.
    MenuItem {
        verb: Verb::ReleaseNotes,
        label: |_| "Release notes".into(),
        detail: |_| "what changed in each version, newest first".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::Quit,
        label: |c| {
            if c.practice {
                "Back to the tour".into()
            } else {
                "Quit mesimon".into()
            }
        },
        detail: |c| {
            if c.practice {
                "the practice board keeps nothing".into()
            } else {
                "sessions keep running".into()
            }
        },
        avail: always,
        key: "q",
    },
];

/// The Settings dialog's rows (T-717): every preference, and nothing that
/// acts on the board. A row is a switch, a choice or a door, so choosing
/// one keeps the page open — the value beside it changes and the change is
/// on the screen. A row's `label` is its name alone; [`value`] is what the
/// page draws beside it. Rows are `MenuItem`s so the menu's laws read them;
/// none is ever a suggestion (`every_suggestion_is_a_menu_row` holds them
/// apart).
static SETTINGS_ITEMS: &[MenuItem] = &[
    // The quota's detail dialog (T-327), a door on the Usage page since
    // T-717, which opens on each provider's windows: behind it, the pace of
    // the headline week and this board's cost by ticket.
    MenuItem {
        verb: Verb::Usage,
        label: |_| "Details".into(),
        detail: |_| "every window's reset, the week's pace, this board's cost by ticket".into(),
        avail: always,
        key: "",
    },
    // Holding the machine awake (T-288). It sits under BEHAVIOUR, beside the
    // merge train: appearance is what the board shows and says, and this is
    // something it DOES outside its own window while it is open — dying with
    // the process the same way the train's arming does.
    MenuItem {
        verb: Verb::KeepAwake,
        label: |_| "Keep this machine awake".into(),
        // The barred word comes FIRST in both positions: a row promising
        // something this machine cannot do is worse than one that says so.
        detail: |c| {
            if c.keep_awake_barred {
                "nothing on this machine can hold it awake ∙ mesimon doctor says what would".into()
            } else if c.keep_awake {
                "no idle sleep while an agent works or its tasks run ∙ only while this board is open".into()
            } else {
                "the machine sleeps on its own clock, agents or not".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::KeepAwakeRemote,
        label: |_| "Awake on Remote Control".into(),
        detail: |c| {
            if c.keep_awake_barred {
                "nothing on this machine can hold it awake ∙ mesimon doctor says what would".into()
            } else if c.keep_awake_remote {
                "no idle sleep on AC power for 15 min after remote use ∙ even if you close this board"
                    .into()
            } else {
                "the machine may sleep once agents are idle, taking Remote Control offline".into()
            }
        },
        avail: always,
        key: "",
    },
    // The idle snake (T-870): after an hour with no key or click, a snake
    // plays itself in the board's empty cells, and `^g` hands it to the
    // person. Off by default (T-884): the board starts no game by itself,
    // so on is for whoever wants it to play while they are away.
    MenuItem {
        verb: Verb::IdleSnake,
        label: |_| "Snake while idle".into(),
        detail: |c| {
            if c.idle_snake {
                "after an hour with no key or click ∙ never while a ticket needs you".into()
            } else {
                "the board holds still however long you are away".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::StatusLine,
        label: |_| "Status line".into(),
        detail: |_| "tmux's bar over an agent's pane".into(),
        avail: always,
        key: "",
    },
    // The crown's lightning (T-544). On by default: it is how a person
    // sees what the crowned agent is doing without opening its pane. Off
    // is for whoever would rather the board held still; the touched card
    // keeps its word either way, so nothing is hidden by turning it off.
    MenuItem {
        verb: Verb::CrownLightning,
        label: |_| "Crown's actions".into(),
        detail: |c| {
            if c.crown_lightning {
                "a bolt on each card the crown touches".into()
            } else {
                "the card still says what the crown did".into()
            }
        },
        avail: always,
        key: "",
    },
    // The shin's detail (T-1575): the larger drawing by default, where the
    // terminal has room; the small one on a small terminal either way.
    MenuItem {
        verb: Verb::ShinDetail,
        label: |_| "Mascot".into(),
        detail: |c| {
            if c.shin_detail {
                "the larger one where the terminal has room".into()
            } else {
                "the small one, and the sessions column at its narrowest".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::AgentScreen,
        label: |_| "Agent screen".into(),
        detail: |_| "the edge around the agent's live terminal".into(),
        avail: always,
        key: "",
    },
    // A card's move (T-817), by automove, an agent, the merge train, a phone
    // or a teammate: on by default, since an instant move is easy to miss.
    // This board's own keys never play one; the cursor rides those.
    MenuItem {
        verb: Verb::CardMoves,
        label: |_| "Card moves".into(),
        detail: |c| {
            if c.card_moves {
                "a moved card's glyph is bold until the cursor rests on it".into()
            } else {
                "a moved card is simply where it went".into()
            }
        },
        avail: always,
        key: "",
    },
    // Column widths (T-1135, user: "gate this feature opt in in settings"):
    // the switch the Width rows and the cursor grow sit behind, off by
    // default so a board keeps its equal split until asked.
    MenuItem {
        verb: Verb::ColumnWidths,
        label: |_| "Column widths".into(),
        detail: |c| {
            if c.column_widths {
                "each column's Width row shares the board ∙ S, M, L, XL".into()
            } else {
                "every column takes an equal share of the board".into()
            }
        },
        avail: always,
        key: "",
    },
    // The cursor's column grows (T-1135, user: "grow on movement (hjkl)"):
    // off by default, since it moves an edge on every h and l.
    MenuItem {
        verb: Verb::CursorGrow,
        label: |_| "Cursor column".into(),
        detail: |c| {
            if c.cursor_grow {
                "takes XL's share while the cursor is in it ∙ h l move one edge".into()
            } else {
                "keeps the width its column was given".into()
            }
        },
        avail: |c| c.column_widths,
        key: "",
    },
    // The terminal's own tab (T-492). Everything off by default: the tab
    // is the terminal's, and a board that renames it uninvited is a board
    // that wrote where it was not asked to. Per machine, the status line's
    // reason: which terminal the board runs in is not a fact about a repo.
    // The two shaping rows are gated on the title, the notifications
    // list's rule, so the list never offers settings for a thing that is
    // off.
    MenuItem {
        verb: Verb::TabTitle,
        label: |_| "Tab title".into(),
        detail: |c| {
            if c.tab_title {
                String::new()
            } else {
                "the tab keeps its own title".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::TabTitleNeedsYou,
        label: |_| "Counts who needs you".into(),
        detail: |_| "2 need you ∙ project, while any ticket does".into(),
        avail: |c| c.tab_title,
        key: "",
    },
    MenuItem {
        verb: Verb::TabTitleFocus,
        label: |_| "Follows the open session".into(),
        detail: |_| "the ticket's key and title while you are in its pane or shell".into(),
        avail: |c| c.tab_title,
        key: "",
    },
    MenuItem {
        verb: Verb::TabProgress,
        label: |_| "Progress ring".into(),
        detail: |_| {
            "spins while an agent works, red while one needs you ∙ iTerm2, ghostty, kitty, WezTerm"
                .into()
        },
        avail: always,
        key: "",
    },
    // The tab in the theme's hint-line colour (T-528): the footer's band,
    // so the tab strip reads as the board's own chrome and a theme change
    // repaints it. The needs-you row's whole-tab colour paints over it.
    MenuItem {
        verb: Verb::TabTheme,
        label: |_| "Colour from the theme".into(),
        detail: |c| {
            if c.iterm2 {
                "the whole tab in the theme's hint-line colour".into()
            } else {
                "iTerm2 only ∙ this terminal is not iTerm2, so the row is inert".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::TabColor,
        label: |_| "Colour when needs you".into(),
        detail: |c| {
            if c.iterm2 && c.iterm2_status {
                "the theme's attention colour, on the tab's dot or the whole tab".into()
            } else if c.iterm2 {
                "the whole tab works here ∙ the dot needs the iTerm2 3.7 beta".into()
            } else {
                "iTerm2 only ∙ this terminal is not iTerm2, so the row is inert".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::TabSubtitle,
        label: |_| "Subtitle".into(),
        detail: |c| {
            if c.iterm2 && c.iterm2_status {
                "under the title: how many need you, how many are working".into()
            } else if c.iterm2 {
                "needs the iTerm2 3.7 beta ∙ this iTerm2 is older, so the row is inert".into()
            } else {
                "iTerm2 only ∙ this terminal is not iTerm2, so the row is inert".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::TabIcon,
        label: |_| "Icon".into(),
        detail: |c| {
            if c.iterm2 && c.iterm2_status {
                "resting, or the needs-you pose while any ticket does ∙ iTerm2's own is back on quit"
                    .into()
            } else if c.iterm2 {
                "needs the iTerm2 3.7 beta ∙ this iTerm2 is older, so the row is inert".into()
            } else {
                "iTerm2 only ∙ this terminal is not iTerm2, so the row is inert".into()
            }
        },
        avail: always,
        key: "",
    },
    // The mouse (T-716). On by default: a click puts the cursor where it
    // lands and a second click acts, the wheel walks, a click off a dialog
    // closes it. Reading the mouse takes the terminal's own text selection,
    // so a drag selects on the board and copies on release — and off is for
    // whoever would rather have the terminal's own back outright.
    MenuItem {
        verb: Verb::EnterTicketPage,
        label: |_| "Enter on a card".into(),
        detail: |_| "ticket page is the default ∙ space always opens it".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::Mouse,
        label: |_| "Mouse".into(),
        detail: |c| {
            if c.mouse {
                "a drag selects text and copies it".into()
            } else {
                "keys only ∙ the terminal selects text as usual".into()
            }
        },
        avail: always,
        key: "",
    },
    // The editor `^g` hands a note to and a link to a file opens in
    // (T-864). `auto` is the ladder and says what it found; a name runs
    // that editor whatever the environment says.
    MenuItem {
        verb: Verb::EditorChoice,
        label: |_| "Editor".into(),
        detail: |c| {
            let wait =
                if c.editor_window { " ∙ the note comes back when its tab closes" } else { "" };
            if c.editor_word.is_empty() {
                String::new()
            } else if or(c.editor_pick, "auto") == "auto" && !c.editor_from.is_empty() {
                format!("{}, from {}{wait}", c.editor_word, c.editor_from)
            } else if c.editor_window {
                wait.trim_start_matches(" ∙ ").into()
            } else {
                "opens in this terminal".into()
            }
        },
        avail: always,
        key: "",
    },
    // The usage line (T-327): what it shows, then what it may use. Every row
    // is a switch or a ring, and nothing is read for a provider that is off.
    MenuItem {
        verb: Verb::UsageShow,
        label: |_| "Show".into(),
        detail: |c| match or(c.usage_line_word, "near a limit") {
            "near a limit" => "silent until a provider warns".into(),
            "every window" => "each provider's windows, above the keys".into(),
            "the headline" => "one number a provider, the one it picks".into(),
            _ => "nothing above the keys ∙ the menu's Usage still reads".into(),
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::UsageFiveHour,
        label: |_| "5-hour window".into(),
        detail: |_| "the rolling session window, 5h on the line".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::UsageWeekly,
        label: |_| "Weekly window".into(),
        detail: |_| "the week over every model".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::UsageModel,
        label: |_| "Per-model windows".into(),
        detail: |_| "one week per model, named as the provider names it".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::UsageResets,
        label: |_| "Reset times".into(),
        detail: |c| match or(c.usage_resets_word, "near a limit") {
            "near a limit" => "beside a window the provider warns about".into(),
            _ => String::new(),
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::UsageClaude,
        label: |_| "Claude".into(),
        detail: |_| "a quiet claude -p asks /usage ∙ no prompt, no tokens".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::UsageCodex,
        label: |_| "Codex".into(),
        detail: |_| "a session's own reports, else a quiet app-server".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::UsageAgy,
        label: |_| "agy".into(),
        detail: |_| "its sessions' own reports ∙ none while no agy runs".into(),
        avail: always,
        key: "",
    },
    // Where the README is (T-850): what mesimon does, the agent brief word
    // for word, and where to report a problem. Setup sends a person here
    // rather than reading them any of it.
    MenuItem {
        verb: Verb::ProjectPage,
        label: |_| "Project page".into(),
        detail: |_| "the README, the docs and where to report a problem".into(),
        avail: always,
        key: "",
    },
    // The release channel (T-946): what the update check offers. Stable
    // waits for an unstable build to be overtaken rather than going back
    // to an older version, and Homebrew's formula is stable alone.
    MenuItem {
        verb: Verb::ReleaseChannel,
        label: |_| "Release channel".into(),
        detail: |c| {
            if c.release_by_brew {
                "Homebrew installs follow stable".into()
            } else if c.running_unstable && !c.release_unstable {
                format!("stays on {} until a newer stable ships", env!("CARGO_PKG_VERSION"))
            } else if c.release_unstable {
                "builds before they reach stable".into()
            } else {
                String::new()
            }
        },
        avail: always,
        key: "",
    },
    // The agent's latest reply under a card (T-237, T-365): the cursor
    // card's by default, every card's, or none. A row since T-1132, when
    // `p` went; `P` on the board still widens and narrows it.
    MenuItem {
        verb: Verb::Peek,
        label: |_| "Replies on cards".into(),
        detail: |c| match or(c.peek_word, "cursor") {
            "all" => "every card's latest reply ∙ P narrows it to the cursor card".into(),
            "off" => "titles only ∙ P shows every card's".into(),
            _ => "the cursor card's latest reply ∙ P shows every card's".into(),
        },
        avail: always,
        key: "",
    },
    // A ticket's summary on its card (T-696): what the `Summary` section
    // shows there — everything, the rows alone, or nothing.
    MenuItem {
        verb: Verb::SummaryShow,
        label: |_| "Summary on cards".into(),
        detail: |c| match or(c.summary_word, "full") {
            "hover" => "rows under the selected card's reply, no underline".into(),
            "none" => "nothing on the cards ∙ ^j lists it".into(),
            _ => "underline on every card, rows under the selected card".into(),
        },
        avail: always,
        key: "",
    },
    // A resting card's new reply (T-720): the board says what an agent
    // said without the person opening the card. On by default; off keeps
    // every resting card to its one line, the heavy check alone saying
    // there is something new.
    MenuItem {
        verb: Verb::NewReplies,
        label: |_| "New replies".into(),
        detail: |c| {
            if c.new_replies {
                "a line under a card whose agent said something you have not seen".into()
            } else {
                "the heavy check alone says a card has news".into()
            }
        },
        avail: always,
        key: "",
    },
    // A card's pull requests (T-739): one glyph per PR with its number on a
    // line under the title, always, only as news, or never.
    MenuItem {
        verb: Verb::CardPrs,
        label: |_| "Pull requests on cards".into(),
        detail: |c| match or(c.card_prs_word, "always") {
            _ if !c.merge_into.pull_requests() => PRS_INERT.into(),
            "news" => "the line only until you rest on the card, as a new reply".into(),
            "off" => "the branch mark alone says merged ∙ the ticket page lists them".into(),
            _ => "a line under every card with a PR, newest first".into(),
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::BoardView,
        label: |_| "Board view".into(),
        detail: |c| {
            if c.board_table {
                "a row per ticket under its column".into()
            } else {
                "the columns side by side".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::CardCorner,
        label: |_| "Card corner".into(),
        detail: |c| {
            if c.card_cost {
                "each ticket's cost at API prices, an estimate ∙ $ on the board".into()
            } else {
                "how long the card has sat ∙ $ on the board shows cost".into()
            }
        },
        avail: always,
        key: "$",
    },
    MenuItem {
        verb: Verb::CostCovers,
        label: |_| "Cost covers".into(),
        // One fact a line, in the 52 cells Settings has at 60 columns.
        detail: |c| {
            if !c.card_cost {
                "shows once $ on the board turns the corner to cost".into()
            } else if c.cost_period_unsupported && c.cost_period_word != "all" {
                "this daemon counts all time only".into()
            } else {
                match (c.cost_period_word, c.cost_since.as_deref()) {
                    ("today", None) => "since local midnight".into(),
                    ("today", Some(at)) => format!("since {at}: costs are kept by the UTC hour"),
                    ("week", None) => format!("since {}, your week's first day", c.week_start_word),
                    ("week", Some(at)) => {
                        format!("since {} {at}: costs are kept by the UTC hour", c.week_start_word)
                    }
                    ("month", None) => "since the first day of this month".into(),
                    ("month", Some(at)) => format!("since the 1st at {at}, in whole UTC hours"),
                    _ => "every agent and conversation the ticket ever had".into(),
                }
            }
        },
        avail: always,
        key: "",
    },
    // How a snoozed ticket comes back.
    MenuItem {
        verb: Verb::SnoozeQuiet,
        label: |_| "Comes back".into(),
        detail: |c| {
            if c.snooze_needs_you {
                "lit until you look at it".into()
            } else {
                "it reappears unlit".into()
            }
        },
        avail: always,
        key: "",
    },
    // Which day "next week" starts on: the snooze ring's last rung.
    MenuItem {
        verb: Verb::WeekStart,
        label: |_| "Week starts on".into(),
        detail: |c| format!("z's last rung: next {} 9:00", or(c.week_start_word, "Monday")),
        avail: always,
        key: "",
    },
    // The merge train (2026-09-04): the one standing consent for mesimon to
    // prompt an agent with no per-press gesture, which is why it is a
    // preference; on by default since T-610, and this row takes it back.
    // The periodic fetch (T-739): off by default, since it writes
    // remote-tracking refs and promise 1 names it as the write a person
    // turns on. It is what lets a pull request merged on a forge read
    // merged on the card (T-267) without a pull by hand, and a deploy of a
    // later commit read as deploying every PR it carries (T-801), which git
    // answers only for history a fetch brought.
    MenuItem {
        verb: Verb::FetchEvery,
        label: |_| "Fetch from the remote".into(),
        detail: |c| match c.fetch_every_word {
            "off" => "only f in the push / pull view fetches ∙ a PR reads deployed only where \
                      its own commit was"
                .into(),
            _ => "remote-tracking refs only, never your branches ∙ a merged PR shows as merged"
                .into(),
        },
        avail: always,
        key: "",
    },
    // One workflow per board (T-810): a worktree branch lands in main by
    // the train and m, or through its pull request, merged on the forge.
    // Board state like the agent tools, in `columns.toml`.
    MenuItem {
        verb: Verb::MergeInto,
        label: |_| "Merge into".into(),
        detail: |c| {
            if c.merge_into.pull_requests() {
                "a branch lands through its PR, merged on the forge ∙ the board reads GitHub or \
                 GitLab"
                    .into()
            } else if let Some(branch) = c.merge_into.integration_branch() {
                format!("a branch lands in {branch}; promote it to main when ready")
            } else {
                "a branch lands by the merge train or m ∙ no forge is read".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::SetMergeBranch,
        label: |_| "Integration branch".into(),
        detail: |c| c.merge_into.integration_branch().unwrap_or("not set").to_string(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::PromoteMain,
        label: |_| "Promote to main".into(),
        detail: |c| {
            c.merge_into.integration_branch().map_or_else(
                || "choose an integration branch first".into(),
                |branch| format!("fast-forward main from {branch}"),
            )
        },
        avail: |c| c.merge_into.integration_branch().is_some(),
        key: "",
    },
    // Whose pull requests a ticket carries (T-859): the account's own, or
    // also one someone else opened that the ticket's agent reviewed through
    // the CLI or named in a note's Summary. Board state like Merge into;
    // shown only for pull requests, where the board reads the forge.
    MenuItem {
        verb: Verb::ReviewedPrs,
        label: |_| "Reviewed pull requests".into(),
        detail: |c| {
            if c.reviewed_prs {
                "a PR the agent reviewed or named in its Summary is the ticket's too ∙ it holds \
                 no merge or gate"
                    .into()
            } else {
                "a ticket's PRs are the ones this account opened".into()
            }
        },
        avail: |c| c.merge_into.pull_requests(),
        key: "",
    },
    MenuItem {
        verb: Verb::MergeTrain,
        label: |_| "Auto merge".into(),
        detail: |c| {
            if c.merge_into.pull_requests() {
                "asks an idle agent to rebase where the forge reports a conflict ∙ the forge merges"
                    .into()
            } else if c.merge_train && c.merge_train_armed {
                "merges quiet REVIEW branches, asks idle agents to rebase ∙ armed while this board is open".into()
            } else if c.merge_train {
                "merges quiet REVIEW branches, asks idle agents to rebase ∙ arming…".into()
            } else {
                "merges quiet REVIEW branches and asks idle agents to rebase, while this board is open".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::MergeTrainNotice,
        label: |_| "Tells the agent".into(),
        detail: |c| {
            if c.merge_train_notice {
                "pastes the merged notice into the agent, which starts a turn".into()
            } else {
                "the card's ⎇✓ says it ∙ the agent is not told".into()
            }
        },
        avail: |c| c.merge_train,
        key: "",
    },
    // The agent tool surface (T-217). The one row here that is NOT a
    // preference: it is board state in `columns.toml`, per repo, because
    // "may agents on this board see their ticket" is a property of the
    // board — so it acts over the wire and reads back off the snapshot.
    // The default tier (T-443) took the Provider row's place, and it is the
    // one row here with two scopes: the machine's tiers are every board's,
    // and a board may pick its own default over them.
    MenuItem {
        verb: Verb::DefaultTier,
        label: |_| "Default tier".into(),
        detail: |c| {
            // The row reads what runs on this board in either scope (T-751),
            // so a board's own pick names the machine's beside it.
            if c.tier_default_here {
                let here = if c.pref_scope_board { "set here" } else { "set on this board" };
                format!("{here} ∙ machine: {} ∙ {}", c.tier_machine_default, c.tier_default_summary)
            } else if !c.pref_scope_board {
                format!(
                    "what a ticket starts on unless it picks its own ∙ {}",
                    c.tier_default_summary
                )
            } else {
                format!("inherited from the machine ∙ {}", c.tier_default_summary)
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::Tiers,
        label: |_| "Tiers".into(),
        detail: |c| {
            if c.pref_scope_board {
                "this board's tiers, and its own versions of the machine's".into()
            } else {
                "a name for a launch: provider, model, effort".into()
            }
        },
        avail: always,
        key: "",
    },
    // The board's helpers (T-2039): the person's own prompts, in
    // `columns.toml`. mesimon ships none (promise 3).
    MenuItem {
        verb: Verb::Helpers,
        label: |_| "Helpers".into(),
        detail: |_| "more agents for a ticket, each started on a prompt you wrote".into(),
        avail: always,
        key: "",
    },
    // The crown's spawn budget (T-412). Board state in `columns.toml` like
    // the provider row: the cap on agents an agent may have running at once
    // is a property of the board, not of the person's terminal.
    MenuItem {
        verb: Verb::CrownBudget,
        label: |_| "Starts agents".into(),
        detail: |_| {
            "agents the crown may have running at once ∙ a sleeping one frees its seat".into()
        },
        avail: always,
        key: "",
    },
    // Whether the crown may take a card off the board (T-590). Off by
    // default: `archive_ticket` is refused and only the person archives.
    // On, it archives and restores, and an archive reclaims a merged
    // worktree. The row gates that one tool and says nothing else.
    MenuItem {
        verb: Verb::CrownArchives,
        label: |_| "Archives tickets".into(),
        detail: |c| {
            if c.crown_archives {
                "archive and restore, reclaiming a merged worktree".into()
            } else {
                "only a person archives".into()
            }
        },
        avail: always,
        key: "",
    },
    // Whether the crown may watch a ticket it did not start (T-712). On by
    // default (T-732): a watched ticket's delivery, finished turn, raised
    // hand and merge wake it, and nothing is sent to that agent. Off,
    // `watch_ticket` is refused, the crown hears only of the agents it
    // started, and every watch ends.
    MenuItem {
        verb: Verb::CrownWatches,
        label: |_| "Watches tickets".into(),
        detail: |c| {
            if c.crown_watches {
                "a watched ticket's finish, hand and merge wake it ∙ its agent hears nothing".into()
            } else {
                "it hears only of the agents it started".into()
            }
        },
        avail: always,
        key: "",
    },
    // What the crown's `get_ticket` carries of a ticket's agent and spend
    // (T-969). Context on by default: the transcript's last request against
    // the model's window. Cost off by default: the card's estimate. Each
    // row gates its one field and says nothing else.
    MenuItem {
        verb: Verb::CrownContext,
        label: |_| "Reads context".into(),
        detail: |c| {
            if c.crown_context {
                "how full each agent's context window is, off its transcript".into()
            } else {
                "it reads no agent's context fill".into()
            }
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::CrownCost,
        label: |_| "Reads cost".into(),
        detail: |c| {
            if c.crown_cost {
                "each ticket's all-time estimate at API list prices".into()
            } else {
                "it reads no ticket's cost".into()
            }
        },
        avail: always,
        key: "",
    },
    // Whether the crown may sample an agent it started (T-973). On by
    // default: its turn, tools, last text and pane rows, read when the
    // crown asks, and nothing is sent to the agent. Off, `sample_agent` is
    // refused.
    MenuItem {
        verb: Verb::CrownSamples,
        label: |_| "Samples agents".into(),
        detail: |c| {
            if c.crown_samples {
                "an agent it started: its turn, tools, last text, pane rows".into()
            } else {
                "it reads no agent's pane or transcript".into()
            }
        },
        avail: always,
        key: "",
    },
    // Whether the crown may propose setup changes (T-1573). On by default
    // (D3): a proposal is a hand of changes to crown rules, tiers and
    // columns, and only the person's Apply writes them. Off,
    // `propose_change` is refused.
    MenuItem {
        verb: Verb::CrownProposes,
        label: |_| "Proposes setup".into(),
        detail: |c| {
            if c.crown_proposes {
                "crown rules, tiers, columns and new tags, written only by your Apply".into()
            } else {
                "it proposes no change to this board's setup".into()
            }
        },
        avail: always,
        key: "",
    },
    // The boards this one reaches (T-733): the door to the list that links
    // and unlinks them. The pairs are the machine's, read by every board's
    // daemon, so one link reaches both ways and the detail says so.
    MenuItem {
        verb: Verb::CrownLinks,
        label: |_| "Reaches boards".into(),
        detail: |c| {
            if c.crown_links.is_empty() {
                "its asks stay on this board ∙ a board open on this machine can be linked".into()
            } else {
                "its asks reach their crowns, and theirs reach it".into()
            }
        },
        avail: always,
        key: "",
    },
    // Another open board's structure onto this one (T-1532): the door to
    // the import list. The board's own file is written, never the other's.
    MenuItem {
        verb: Verb::Import,
        label: |_| "Import".into(),
        detail: |_| {
            "columns, tags or settings from a board open in mesimon ∙ no ticket moves".into()
        },
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::CrownPlaybook,
        label: |_| "Playbook".into(),
        detail: |c| match c.crown_playbook_word {
            "global + board" => "~/.local/state/mesimon/CROWN.md, then .mesimon/CROWN.md".into(),
            "global" => "~/.local/state/mesimon/CROWN.md ∙ .mesimon/CROWN.md not set".into(),
            "board" => ".mesimon/CROWN.md ∙ ~/.local/state/mesimon/CROWN.md not set".into(),
            _ => "no CROWN.md ∙ crown gets basic board rules only".into(),
        },
        avail: |c| !c.practice,
        key: "",
    },
    MenuItem {
        verb: Verb::CrownOfferPref,
        label: |_| "Starter offer".into(),
        detail: |c| {
            if c.crown_offer {
                "offered when crowning with no CROWN.md".into()
            } else {
                "crowning without CROWN.md stays silent".into()
            }
        },
        avail: |c| !c.practice,
        key: "",
    },
    MenuItem {
        verb: Verb::CrownTour,
        label: |_| "Learn more…".into(),
        detail: |_| "use ^o to crown any ticket ∙ take the guided tour".into(),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::McpTools,
        label: |_| "Agent tools".into(),
        // Off says the consequence, not the mechanism, and names the one
        // thing that surprises: a pane's argv is fixed at exec, so the
        // sessions already running keep whatever they were born with.
        detail: |c| {
            if c.mcp_tools {
                "the board tools every spawn carries".into()
            } else {
                "a new session cannot see its ticket ∙ live panes keep theirs".into()
            }
        },
        avail: always,
        key: "",
    },
    // The agent brief (T-224): one sentence in the system prompt of every
    // claude mesimon starts here, telling it to read its ticket first. Board
    // state like the row above, off by default, and it needs the tools it
    // names — so the row says so rather than offering a switch that does
    // nothing.
    MenuItem {
        verb: Verb::SystemPrompt,
        label: |_| "Agent brief".into(),
        detail: |c| {
            if !c.mcp_tools {
                "needs the agent tools on ∙ the brief names get_ticket".into()
            } else if c.system_prompt {
                "one line in every spawn's system prompt".into()
            } else {
                "one line: read the ticket first ∙ shown to you before it is on".into()
            }
        },
        avail: always,
        key: "",
    },
    // The four sentences mesimon itself types into an agent's box (T-353,
    // T-414). A door, like Notifications: rows that are each a text field do
    // not fit a list `draw_list` sizes at two lines a row. Last of the
    // agent rows, above the crown's group (T-610), because the rows above
    // decide whether mesimon says anything to an agent at all and this
    // decides what it says once it does.
    MenuItem {
        verb: Verb::AgentPrompts,
        label: |_| "Agent prompts".into(),
        detail: |_| {
            "what mesimon types at an agent about a rebase, a merge, a note, a crown wake".into()
        },
        avail: always,
        key: "",
    },
];

/// The agent-prompt list, one level under Settings > Agents (T-353).
///
/// One row per sentence mesimon writes for an agent, in the order they
/// happen: the rebase ask, then the merged notice, then the note nudge, then
/// the crown wake (T-414). Each
/// row's label says WHOSE words stand there and its detail says when it is
/// sent and what it says — the value of the setting IS the sentence, so the
/// sentence is what the list shows. Enter opens it as a text field in place
/// (the column dialog's Name row), and a field emptied and saved puts
/// mesimon's own words back.
pub static PROMPT_ITEMS: &[MenuItem] = &[
    MenuItem {
        verb: Verb::PromptRebase,
        label: |c| prompt_label(c, crate::prompts::AgentPrompt::Rebase),
        detail: |c| prompt_detail(c, crate::prompts::AgentPrompt::Rebase),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::PromptMerged,
        label: |c| prompt_label(c, crate::prompts::AgentPrompt::Merged),
        detail: |c| prompt_detail(c, crate::prompts::AgentPrompt::Merged),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::PromptBackgroundTasks,
        label: |c| prompt_label(c, crate::prompts::AgentPrompt::BackgroundTaskNotice),
        detail: |c| prompt_detail(c, crate::prompts::AgentPrompt::BackgroundTaskNotice),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::PromptNote,
        label: |c| prompt_label(c, crate::prompts::AgentPrompt::NoteUpdated),
        detail: |c| prompt_detail(c, crate::prompts::AgentPrompt::NoteUpdated),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::PromptCrownWake,
        label: |c| prompt_label(c, crate::prompts::AgentPrompt::CrownWake),
        detail: |c| prompt_detail(c, crate::prompts::AgentPrompt::CrownWake),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::PromptBoardAsk,
        label: |c| prompt_label(c, crate::prompts::AgentPrompt::BoardAsk),
        detail: |c| prompt_detail(c, crate::prompts::AgentPrompt::BoardAsk),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::PromptBoardReply,
        label: |c| prompt_label(c, crate::prompts::AgentPrompt::BoardReply),
        detail: |c| prompt_detail(c, crate::prompts::AgentPrompt::BoardReply),
        avail: always,
        key: "",
    },
    MenuItem {
        verb: Verb::PromptAssistantAsk,
        label: |c| prompt_label(c, crate::prompts::AgentPrompt::AssistantAsk),
        detail: |c| prompt_detail(c, crate::prompts::AgentPrompt::AssistantAsk),
        avail: always,
        key: "",
    },
];

/// `Rebase ask: mesimon's words` — the name, then whose text stands there;
/// `over the limit` where the person's is too long to send (T-896).
fn prompt_label(ctx: &Ctx, which: crate::prompts::AgentPrompt) -> String {
    let whose = if which == crate::prompts::AgentPrompt::BackgroundTaskNotice
        && ctx.prompts.background_task_notice_off
    {
        "off"
    } else if ctx.prompts.over_limit(which).is_some() {
        "over the limit"
    } else if ctx.prompts.is_custom(which) {
        "your words"
    } else {
        "mesimon's words"
    };
    format!("{}: {whose}", which.label())
}

/// When it is sent and what it says, or — while the field is open — the
/// placeholders that get filled in and the way back to mesimon's words. A
/// template over the limit (T-896) says its count and that mesimon's words
/// go in its place: never a sentence cut mid-word.
fn prompt_detail(ctx: &Ctx, which: crate::prompts::AgentPrompt) -> String {
    if ctx.prompt_editing {
        format!("{} get filled in ∙ empty it for mesimon's words", which.fields_hint())
    } else if let Some(bytes) = ctx.prompts.over_limit(which) {
        format!(
            "{} ∙ mesimon's words go until it fits",
            crate::command::too_long_words("yours", bytes)
        )
    } else {
        format!("{} ∙ {}", which.when(), ctx.prompts.text(which))
    }
}

/// The notifications list, one level under Settings (T-282).
///
/// One idea per row, in the order somebody would meet them: whether at
/// all, then who posts it (T-676), then which moments, then what they
/// sound like, then the exceptions about the banner. Every row after the
/// first is gated on it, so the list is a single row until it is turned on — the `MergeTrainNotice`
/// shape, which is what keeps a preference list from offering settings for
/// a thing that is off.
pub static NOTIFY_ITEMS: &[MenuItem] = &[
    MenuItem {
        verb: Verb::NotifyToggle,
        label: |_| "Notifications".into(),
        // Off names the reach, because a channel out of the board is a thing
        // to consent to and not a thing to discover afterwards.
        detail: |c| {
            if c.notify {
                "an OS banner and a sound ∙ only while this board is open".into()
            } else {
                "an OS banner and a sound when an agent needs you".into()
            }
        },
        avail: always,
        key: "",
    },
    // Who posts the banner (T-676), under the switch: on a managed Mac every
    // launch of mesimon's helper is one audited prompt, and the terminal can
    // post the same banner signed as itself. No fallback between the two —
    // a terminal that cannot post shows nothing, and the row says so.
    MenuItem {
        verb: Verb::NotifyVia,
        label: |_| "Delivered by".into(),
        detail: |c| {
            if !c.notify_via_terminal {
                "mesimon posts it with the mascot; a managed Mac may audit the launch".into()
            } else if c.terminal_posts {
                "your terminal posts it, signed as itself; no mascot".into()
            } else {
                "this terminal cannot post banners; none will show".into()
            }
        },
        avail: |c| c.notify,
        key: "",
    },
    MenuItem {
        verb: Verb::NotifyDone,
        label: |_| "A turn finishes".into(),
        detail: |c| {
            if c.notify_done {
                "the card's ✔, said out loud".into()
            } else {
                String::new()
            }
        },
        avail: |c| c.notify,
        key: "",
    },
    // What a banner actually SAYS (T-292), before what it sounds like: the
    // ticket's title and the agent's own line are the reason the channel was
    // worth opening, and a banner lands on a lock screen other people see.
    // The ticket is never withheld — that half is the feature.
    MenuItem {
        verb: Verb::NotifyWords,
        label: |_| "The agent's words".into(),
        detail: |c| {
            if c.notify_words {
                "its last line, on the banner".into()
            } else {
                "the ticket and the reason only".into()
            }
        },
        avail: |c| c.notify,
        key: "",
    },
    MenuItem {
        verb: Verb::NotifySoundNeedsYou,
        label: |_| "Needs you".into(),
        detail: |_| "a pick plays it".into(),
        avail: |c| c.notify,
        key: "",
    },
    MenuItem {
        verb: Verb::NotifySoundDone,
        label: |_| "Turn finishes".into(),
        detail: |_| "a pick plays it".into(),
        avail: |c| c.notify && c.notify_done,
        key: "",
    },
    MenuItem {
        verb: Verb::NotifyFocused,
        label: |_| "While the board is in front".into(),
        detail: |c| {
            if c.notify_focused {
                "a banner over a board that already shows it".into()
            } else {
                "the sound still plays".into()
            }
        },
        avail: |c| c.notify,
        key: "",
    },
    // The same idea one level finer (T-292), and the one row that governs
    // the sound as well: on the board a chime still says "go look", and
    // inside the agent's own pane there is nowhere left to go.
    MenuItem {
        verb: Verb::NotifyInPane,
        label: |_| "In the agent's own pane".into(),
        detail: |c| {
            if c.notify_in_pane {
                "about the pane you are attached to".into()
            } else {
                "the pane already showed you ∙ no sound either".into()
            }
        },
        avail: |c| c.notify,
        key: "",
    },
    // Whose news a crown worker's is (T-678): what wakes the crown is the
    // crown's to act on, so the person hears it only on this row's word.
    MenuItem {
        verb: Verb::NotifyCrown,
        label: |_| "Crown's agents".into(),
        detail: |c| {
            if c.notify_crown {
                "the crown is woken as well".into()
            } else {
                "its turns, questions and hands ∙ never a permission".into()
            }
        },
        avail: |c| c.notify,
        key: "",
    },
    // iTerm2's dock bounce (T-492): a rung that needs no program, and the
    // one every other terminal ignores. Under the switch like the rest.
    MenuItem {
        verb: Verb::NotifyDockBounce,
        label: |_| "Dock bounce".into(),
        detail: |c| {
            if c.iterm2 {
                "iTerm2 bounces its dock icon once ∙ silent while it is in front".into()
            } else {
                "iTerm2 only ∙ this terminal is not iTerm2, so the row is inert".into()
            }
        },
        avail: |c| c.notify,
        key: "",
    },
];

/// `3 agents`, `1 agent` — a count and its noun. Every suggestion carries a
/// number, and `1 tickets` in the header would be the first thing seen.
use crate::text::plural;

/// Whole GiB, or None below a tenth of one — a payoff that rounds to
/// `~0.0GiB` is not a payoff, so the detail says it in words instead.
fn gib(bytes: u64) -> Option<f64> {
    (bytes >= 107_374_182).then(|| bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

/// A standing offer: something worth doing right now, named in the header's
/// right-hand cluster and taken from the Esc menu. Highest priority first.
///
/// A suggestion is NOT an independent surface — it is a pointer at a menu row.
/// Its availability is the row's own `avail`, so a suggestion can never be
/// shown without the menu offering the thing it suggests, and `menu_items`
/// floats the suggested rows to the top in this same order. The `›` mark is
/// the visual language that joins the two: chip and row wear it, and nothing
/// else does.
pub struct Suggestion {
    pub verb: Verb,
    /// The header's short form, with its count. Lowercase — it is a clause in
    /// the header line, not a title.
    pub headline: fn(&Ctx) -> String,
    /// The key that also takes it, echoed in the chip because a key that works
    /// right now should not need a menu to be found. Empty for the rest.
    pub key: &'static str,
}

static SUGGESTIONS: &[Suggestion] = &[
    // What stopped working is the warnings chip's (T-2177): the server
    // macOS cut off and a shell environment that could not be read are
    // said there once, with their fix, and offered here no more.
    Suggestion { verb: Verb::Reload, headline: |_| "update ready".into(), key: "U" },
    Suggestion {
        // Below `Reload` because they are two stages of one story and the
        // later stage wins: a binary already on disk is reloaded, never
        // downloaded again.
        verb: Verb::InstallUpdate,
        headline: |c| format!("{} available", c.release_tag),
        key: "",
    },
    Suggestion {
        verb: Verb::ReloadShellEnv,
        // A change is an offer; a failed read is a warning (T-2177).
        headline: |_| "shell env changed".into(),
        key: "",
    },
    Suggestion {
        // Above the two tidy-ups: landing finished work is the work's own
        // next step, and freeing memory or disk can wait for it.
        verb: Verb::MergeTrainOffer,
        headline: |_| "turn on auto merge?".into(),
        key: "",
    },
    Suggestion {
        verb: Verb::SleepAllDone,
        headline: |c| format!("sleep {}", plural(c.bulk_sleep, "agent")),
        key: "X",
    },
    Suggestion {
        verb: Verb::ArchiveAllDone,
        headline: |c| format!("archive {}", plural(c.bulk_archive, "ticket")),
        key: "",
    },
];

/// Why a row about pull requests does nothing on a board that merges into
/// main (T-810): no forge is read there, so no PR, pipeline or deployment.
pub const PRS_INERT: &str =
    "needs Merge into: pull requests (Settings → Behaviour), so the row is inert";

/// The menu row a verb belongs to, if any.
fn menu_row(verb: Verb) -> Option<&'static MenuItem> {
    MENU_ITEMS.iter().find(|m| m.verb == verb)
}

/// The standing offers right now, highest priority first. Each one's
/// availability IS its menu row's — that is the whole connection.
pub fn suggestions(ctx: &Ctx) -> Vec<&'static Suggestion> {
    SUGGESTIONS
        .iter()
        .filter(|s| menu_row(s.verb).is_some_and(|m| m.live(ctx)))
        .filter(|s| !(s.verb == Verb::ReloadShellEnv && ctx.shell_env_failed))
        .collect()
}

/// Whether the Esc menu offers `verb` right now: what a warning's fix asks
/// (`warning::act`), so a fix is never shown without the row that does it.
pub fn menu_live(verb: Verb, ctx: &Ctx) -> bool {
    menu_row(verb).is_some_and(|m| m.live(ctx))
}

/// Is this menu row the thing a header chip is pointing at? The menu marks
/// those rows, so the chip and the row are visibly one offer.
pub fn is_suggested(verb: Verb, ctx: &Ctx) -> bool {
    suggestions(ctx).iter().any(|s| s.verb == verb)
}

/// A Settings section's rows that apply right now, in the page's order.
/// Theme has none: its page is the picker. A row whose `avail` is false is
/// not on the page at all (the notifications rows while they are off).
pub fn settings_items(ctx: &Ctx) -> Vec<&'static MenuItem> {
    section_rows(ctx.settings_section).into_iter().filter(|m| m.live(ctx)).collect()
}

/// Every row a Settings section can show, live or not, in the page's order:
/// what the `help` tool (T-1105) lists, so a row hidden by this board's
/// state is still named where a person asks about it.
pub fn section_rows(section: SettingsSection) -> Vec<&'static MenuItem> {
    section_verbs(section)
        .iter()
        .filter_map(|v| SETTINGS_ITEMS.iter().chain(NOTIFY_ITEMS).find(|m| m.verb == *v))
        .collect()
}

/// The column settings dialog's every row, live or not (T-1105).
pub fn column_rows() -> &'static [MenuItem] {
    COLUMN_ITEMS
}

/// The Esc menu's every row, live or not (T-1105).
pub fn menu_rows() -> &'static [MenuItem] {
    MENU_ITEMS
}

/// The verbs of a Settings section's rows, in the page's order.
fn section_verbs(section: SettingsSection) -> &'static [Verb] {
    match section {
        SettingsSection::Theme => &[],
        SettingsSection::Appearance => &[
            Verb::BoardView,
            Verb::StatusLine,
            Verb::CrownLightning,
            Verb::ShinDetail,
            Verb::CardMoves,
            Verb::Peek,
            Verb::ColumnWidths,
            Verb::CursorGrow,
            Verb::SummaryShow,
            Verb::NewReplies,
            Verb::CardPrs,
            Verb::CardCorner,
            Verb::CostCovers,
            Verb::AgentScreen,
        ],
        SettingsSection::Notifications => &[
            Verb::NotifyToggle,
            Verb::NotifyVia,
            Verb::NotifyDone,
            Verb::NotifyFocused,
            Verb::NotifyInPane,
            Verb::NotifyCrown,
            Verb::NotifyWords,
            Verb::NotifyDockBounce,
            Verb::NotifySoundNeedsYou,
            Verb::NotifySoundDone,
        ],
        SettingsSection::Behaviour => &[
            // Beside the train: the other switch over something the board
            // does outside its own window while it is open, and dead with
            // the process the same way.
            Verb::KeepAwake,
            Verb::KeepAwakeRemote,
            // What the board does with its empty cells while nobody is
            // at the keys.
            Verb::IdleSnake,
            // How the board is driven: where Enter goes, and whether the
            // mouse is read too.
            Verb::EnterTicketPage,
            Verb::Mouse,
            // What `^g` and a file link open.
            Verb::EditorChoice,
            Verb::SnoozeQuiet,
            Verb::WeekStart,
            // The workflow before the rows that serve it: fetch and train.
            Verb::MergeInto,
            Verb::SetMergeBranch,
            Verb::PromoteMain,
            Verb::ReviewedPrs,
            Verb::FetchEvery,
            Verb::MergeTrain,
            Verb::MergeTrainNotice,
            // Last: a door off the page, not a setting of its own.
            Verb::Import,
        ],
        SettingsSection::Agents => &[
            Verb::DefaultTier,
            Verb::Tiers,
            Verb::Helpers,
            Verb::McpTools,
            Verb::SystemPrompt,
            Verb::AgentPrompts,
        ],
        SettingsSection::Crown => &[
            Verb::CrownBudget,
            Verb::CrownArchives,
            Verb::CrownWatches,
            Verb::CrownContext,
            Verb::CrownCost,
            Verb::CrownSamples,
            Verb::CrownProposes,
            Verb::CrownLinks,
            Verb::CrownPlaybook,
            Verb::CrownOfferPref,
            Verb::CrownTour,
        ],
        SettingsSection::Terminal => &[
            Verb::TabTitle,
            Verb::TabTitleNeedsYou,
            Verb::TabTitleFocus,
            Verb::TabProgress,
            Verb::TabTheme,
            Verb::TabColor,
            Verb::TabSubtitle,
            Verb::TabIcon,
        ],
        SettingsSection::Usage => &[
            Verb::Usage,
            Verb::UsageShow,
            Verb::UsageFiveHour,
            Verb::UsageWeekly,
            Verb::UsageModel,
            Verb::UsageResets,
            Verb::UsageClaude,
            Verb::UsageCodex,
            Verb::UsageAgy,
        ],
        SettingsSection::About => &[Verb::ProjectPage, Verb::ReleaseChannel],
    }
}

/// The heading drawn over a Settings row (T-610, T-717): a quiet line the
/// page shows above `verb` and the cursor never lands on, because it is
/// not a row of `settings_items` — the cursor, `settings_row` and Enter
/// count rows only. It names the group the rows under it share, so their
/// own names can stay short.
pub fn settings_heading(verb: Verb) -> Option<&'static str> {
    match verb {
        Verb::NotifyDone => Some("WHEN"),
        Verb::NotifyWords => Some("BANNER"),
        Verb::NotifySoundNeedsYou => Some("SOUND"),
        Verb::SnoozeQuiet => Some("SNOOZE"),
        Verb::MergeInto => Some("MERGE"),
        Verb::FetchEvery => Some("REMOTE"),
        Verb::MergeTrain => Some("AUTO MERGE"),
        Verb::Import => Some("BOARD"),
        Verb::UsageShow => Some("QUOTA LINE"),
        Verb::TabTitle => Some("TITLE"),
        Verb::TabProgress => Some("TAB"),
        Verb::UsageFiveHour => Some("WINDOWS"),
        Verb::UsageClaude => Some("PROVIDERS"),
        _ => None,
    }
}

/// What a Settings row's page draws beside its name (T-717): the state,
/// so the name can stay a name. Every row on a page has one
/// (`every_setting_has_a_value`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A switch: on or off.
    Switch(bool),
    /// One of a few states, every one drawn so the others are in view; the
    /// row's Enter steps to the next, as it always did. An option may be
    /// worded at run time (`under BACKLOG`, T-1465), and `tail` is a dim
    /// word after them — what else the setting belongs to (`with TODO`) —
    /// which gives way before any option does.
    Choice { options: Vec<Cow<'static, str>>, at: usize, tail: Option<String> },
    /// A state with more steps than fit on the line: its word alone.
    Word(String),
    /// A door to a list of its own: what is behind it.
    Door(String),
}

impl Value {
    /// A choice among fixed words, with no tail.
    pub fn choice(options: &'static [&'static str], at: usize) -> Self {
        Value::Choice {
            options: options.iter().map(|o| Cow::Borrowed(*o)).collect(),
            at,
            tail: None,
        }
    }
}

/// mesimon's repository, as its manifests name it.
pub const PROJECT_PAGE: &str = env!("CARGO_PKG_REPOSITORY");

/// The value a Settings row shows (T-717), from the same `Ctx` its detail
/// reads; `None` for a verb that is not a Settings row.
pub fn value(verb: Verb, c: &Ctx) -> Option<Value> {
    let choice = |options: &'static [&'static str], word: &str| {
        Value::choice(options, options.iter().position(|o| *o == word).unwrap_or(0))
    };
    let pick = |options: &'static [&'static str], at: bool| Value::choice(options, usize::from(at));
    Some(match verb {
        Verb::StatusLine => pick(&["top", "bottom"], !c.status_top),
        Verb::CrownLightning => pick(&["lightning", "still"], !c.crown_lightning),
        Verb::ShinDetail => pick(&["high-res", "low-res"], !c.shin_detail),
        Verb::AgentScreen => choice(&["horizon", "shoreline", "none"], c.agent_screen),
        Verb::CardMoves => pick(&["animated", "instant"], !c.card_moves),
        Verb::Peek => choice(&["cursor", "all", "off"], or(c.peek_word, "cursor")),
        Verb::ColumnWidths => Value::Switch(c.column_widths),
        Verb::CursorGrow => pick(&["grows", "as set"], !c.cursor_grow),
        Verb::SummaryShow => choice(&["full", "hover", "none"], or(c.summary_word, "full")),
        Verb::FetchEvery => choice(
            &["off", "1 min", "5 min", "15 min"],
            match c.fetch_every_word {
                "1m" => "1 min",
                "5m" => "5 min",
                "15m" => "15 min",
                _ => "off",
            },
        ),
        Verb::NewReplies => Value::Switch(c.new_replies),
        Verb::CardPrs => choice(&["always", "news", "off"], or(c.card_prs_word, "always")),
        Verb::CardCorner => pick(&["age", "cost"], c.card_cost),
        Verb::CostCovers => Value::choice(
            &["all time", "today", "this week", "this month"],
            match c.cost_period_word {
                "today" => 1,
                "week" => 2,
                "month" => 3,
                _ => 0,
            },
        ),
        Verb::BoardView => pick(&["columns", "table"], c.board_table),
        Verb::ReleaseChannel => pick(&["stable", "unstable"], c.release_unstable),
        Verb::NotifyToggle => Value::Switch(c.notify),
        Verb::NotifyVia => pick(&["mesimon", "your terminal"], c.notify_via_terminal),
        Verb::NotifyDone => Value::Switch(c.notify_done),
        Verb::NotifyFocused => pick(&["banner", "sound only"], !c.notify_focused),
        Verb::NotifyInPane => pick(&["said", "silent"], !c.notify_in_pane),
        Verb::NotifyCrown => pick(&["you too", "the crown"], !c.notify_crown),
        Verb::NotifyWords => pick(&["quoted", "withheld"], !c.notify_words),
        Verb::NotifyDockBounce => Value::Switch(c.notify_dock_bounce),
        Verb::NotifySoundNeedsYou => Value::Word(or(c.notify_sound_needs_you, "Chime").into()),
        Verb::NotifySoundDone => Value::Word(or(c.notify_sound_done, "Tick").into()),
        Verb::KeepAwake => Value::Switch(c.keep_awake),
        Verb::KeepAwakeRemote => Value::Switch(c.keep_awake_remote),
        Verb::IdleSnake => Value::Switch(c.idle_snake),
        Verb::EnterTicketPage => pick(&["agent", "ticket page"], c.enter_ticket_page),
        Verb::Mouse => Value::Switch(c.mouse),
        Verb::EditorChoice => Value::Word(or(c.editor_pick, "auto").into()),
        Verb::SnoozeQuiet => pick(&["lit", "quiet"], !c.snooze_needs_you),
        Verb::WeekStart => Value::Word(or(c.week_start_word, "Monday").into()),
        Verb::MergeTrain => Value::Switch(c.merge_train),
        Verb::MergeTrainNotice => Value::Switch(c.merge_train_notice),
        Verb::DefaultTier => Value::Word(or(&c.tier_default, crate::tier::CLAUDE).into()),
        Verb::Tiers => Value::Door(or(&c.tier_names, "none yet").into()),
        Verb::Helpers => Value::Door(or(&c.helper_names, "none yet").into()),
        Verb::McpTools => Value::Switch(c.mcp_tools),
        Verb::ProjectPage => Value::Door(PROJECT_PAGE.trim_start_matches("https://").into()),
        Verb::SystemPrompt => Value::Switch(c.system_prompt),
        Verb::AgentPrompts => Value::Door(match c.prompts.custom_count() {
            0 => "mesimon's words".into(),
            n => format!("{n} of {} yours", crate::prompts::AgentPrompt::ALL.len()),
        }),
        Verb::CrownBudget => Value::Word(if c.crown_budget == 0 {
            "off".into()
        } else {
            format!("{} at once", c.crown_budget)
        }),
        Verb::MergeInto => match c.merge_into {
            crate::board::MergeInto::Branch(_) => Value::Word(c.merge_into.word()),
            _ => choice(&["main", "pull requests"], &c.merge_into.word()),
        },
        Verb::SetMergeBranch => {
            Value::Word(c.merge_into.integration_branch().unwrap_or("not set").to_string())
        }
        Verb::PromoteMain => Value::Word("ready".into()),
        Verb::ReviewedPrs => Value::Switch(c.reviewed_prs),
        Verb::CrownArchives => Value::Switch(c.crown_archives),
        Verb::CrownWatches => Value::Switch(c.crown_watches),
        Verb::CrownContext => Value::Switch(c.crown_context),
        Verb::CrownCost => Value::Switch(c.crown_cost),
        Verb::CrownSamples => Value::Switch(c.crown_samples),
        Verb::CrownProposes => Value::Switch(c.crown_proposes),
        Verb::CrownLinks => Value::Door(or(&c.crown_links, "none").into()),
        Verb::Import => Value::Door(c.import_word.clone()),
        Verb::CrownPlaybook => Value::Door(or(c.crown_playbook_word, "none").into()),
        Verb::CrownOfferPref => Value::Switch(c.crown_offer),
        Verb::CrownTour => Value::Door("guided tour".into()),
        Verb::TabTitle => Value::choice(
            &["off", "project", "mesimon ∙ project"],
            match c.tab_title_word {
                "" | "off" => 0,
                "project name" => 1,
                _ => 2,
            },
        ),
        Verb::TabTitleNeedsYou => Value::Switch(c.tab_title_needs_you),
        Verb::TabTitleFocus => Value::Switch(c.tab_title_focus),
        Verb::TabProgress => Value::Switch(c.tab_progress),
        Verb::TabTheme => Value::Switch(c.tab_theme),
        Verb::TabColor => Value::choice(
            &["off", "dot", "whole tab"],
            match c.tab_color_word {
                "" | "off" => 0,
                "the tab's dot" => 1,
                _ => 2,
            },
        ),
        Verb::TabSubtitle => Value::Switch(c.tab_subtitle),
        Verb::TabIcon => Value::Switch(c.tab_icon),
        Verb::Usage => Value::Door("pace and cost".into()),
        Verb::UsageShow => Value::Word(or(c.usage_line_word, "near a limit").into()),
        Verb::UsageFiveHour => Value::Switch(c.usage_5h),
        Verb::UsageWeekly => Value::Switch(c.usage_week),
        Verb::UsageModel => Value::Switch(c.usage_model),
        Verb::UsageResets => {
            choice(&["near a limit", "always", "never"], or(c.usage_resets_word, "near a limit"))
        }
        Verb::UsageClaude => Value::Switch(c.usage_claude),
        Verb::UsageCodex => Value::Switch(c.usage_codex),
        Verb::UsageAgy => Value::Switch(c.usage_agy),
        _ => return column_value(verb, c),
    })
}

/// The Theme section's line (T-625): one theme for both grounds, or two
/// that switch with the OS — which the OS is followed by exactly while the
/// two picks differ. The barred word first.
pub fn theme_detail(c: &Ctx) -> String {
    if c.theme_pinned {
        "pinned by MESIMON_THEME ∙ a pick here still saves for the next launch".into()
    } else if c.theme_dark == c.theme_light {
        format!("{} ∙ for dark and light terminals", c.theme_blurb)
    } else if c.theme_os_barred {
        format!("dark: {} ∙ light: {} ∙ the OS did not say which", c.theme_dark, c.theme_light)
    } else {
        format!("dark: {} ∙ light: {} ∙ follows the OS", c.theme_dark, c.theme_light)
    }
}

/// The machine preference a Settings row edits (T-361), possibly through
/// a board override. Doors and board-only rows have no machine preference.
pub fn pref_key(verb: Verb) -> Option<PrefKey> {
    Some(match verb {
        Verb::SnoozeQuiet => PrefKey::SnoozeNeedsYou,
        Verb::WeekStart => PrefKey::WeekStart,
        Verb::MergeTrain => PrefKey::MergeTrain,
        Verb::MergeTrainNotice => PrefKey::MergeTrainNotice,
        Verb::StatusLine => PrefKey::StatusTop,
        Verb::CrownOfferPref => PrefKey::CrownOffer,
        Verb::CrownLightning => PrefKey::CrownLightning,
        Verb::ShinDetail => PrefKey::ShinDetail,
        Verb::AgentScreen => PrefKey::AgentScreen,
        Verb::CardMoves => PrefKey::CardMoves,
        Verb::ColumnWidths => PrefKey::ColumnWidths,
        Verb::CursorGrow => PrefKey::CursorGrow,
        Verb::Mouse => PrefKey::Mouse,
        Verb::EditorChoice => PrefKey::Editor,
        Verb::TabTitle => PrefKey::TabTitle,
        Verb::TabTitleNeedsYou => PrefKey::TabTitleNeedsYou,
        Verb::TabTitleFocus => PrefKey::TabTitleFocus,
        Verb::TabProgress => PrefKey::TabProgress,
        Verb::TabTheme => PrefKey::TabTheme,
        Verb::TabColor => PrefKey::TabColor,
        Verb::TabSubtitle => PrefKey::TabSubtitle,
        Verb::TabIcon => PrefKey::TabIcon,
        Verb::NotifyDockBounce => PrefKey::NotifyDockBounce,
        Verb::NotifyVia => PrefKey::NotifyVia,
        Verb::KeepAwake => PrefKey::KeepAwake,
        Verb::KeepAwakeRemote => PrefKey::KeepAwakeRemote,
        Verb::IdleSnake => PrefKey::IdleSnake,
        Verb::EnterTicketPage => PrefKey::EnterTicketPage,
        Verb::NotifyToggle => PrefKey::Notify,
        Verb::NotifyDone => PrefKey::NotifyDone,
        Verb::NotifyFocused => PrefKey::NotifyFocused,
        Verb::NotifyInPane => PrefKey::NotifyInPane,
        Verb::NotifyCrown => PrefKey::NotifyCrown,
        Verb::NotifyWords => PrefKey::NotifyWords,
        Verb::NotifySoundNeedsYou => PrefKey::NotifySoundNeedsYou,
        Verb::NotifySoundDone => PrefKey::NotifySoundDone,
        Verb::UsageShow => PrefKey::UsageLine,
        Verb::UsageFiveHour => PrefKey::UsageFiveHour,
        Verb::UsageWeekly => PrefKey::UsageWeekly,
        Verb::UsageModel => PrefKey::UsageModel,
        Verb::UsageResets => PrefKey::UsageResets,
        Verb::UsageClaude => PrefKey::UsageClaude,
        Verb::UsageCodex => PrefKey::UsageCodex,
        Verb::UsageAgy => PrefKey::UsageAgy,
        Verb::CardCorner => PrefKey::CardCorner,
        Verb::CostCovers => PrefKey::CostPeriod,
        Verb::Peek => PrefKey::Peek,
        Verb::SummaryShow => PrefKey::Summary,
        Verb::NewReplies => PrefKey::NewReplies,
        Verb::CardPrs => PrefKey::CardPrs,
        Verb::FetchEvery => PrefKey::FetchEvery,
        Verb::ReleaseChannel => PrefKey::ReleaseChannel,
        _ => return None,
    })
}

/// Where a row's value comes from in board scope (T-361, T-717): the word
/// the page draws at the row's right edge — `machine` for a key only the
/// machine keeps, `set here` for one this board sets, `inherited` for one
/// it does not. `None` in machine scope and for board state, which is the
/// board's in every scope.
pub fn scope_word(item: &MenuItem, c: &Ctx) -> Option<&'static str> {
    if !c.pref_scope_board {
        return None;
    }
    let key = pref_key(item.verb)?;
    Some(if !key.board_overridable() {
        "machine"
    } else if c.board_overrides.iter().any(|(k, _)| *k == key) {
        "set here"
    } else {
        "inherited"
    })
}

/// A row's detail, the one line the page shows for the selected row. A
/// row reads what runs on this board in either scope (T-751), so a value
/// this board sets says the machine's beside it: in board scope with
/// Enter's cycle ending back on it — the one fact `scope_word` cannot
/// carry — and in machine scope as the board's own. The ONE place scope
/// words join a detail, so no row's own `detail` knows about scopes.
pub fn item_detail(item: &MenuItem, c: &Ctx) -> String {
    let base = (item.detail)(c);
    if item.verb == Verb::BoardView {
        return format!("this board only ∙ {base}");
    }
    let Some(key) = pref_key(item.verb).filter(|k| k.board_overridable()) else {
        return base;
    };
    let Some((_, machine)) = c.board_overrides.iter().find(|(k, _)| *k == key) else {
        return base;
    };
    let (head, tail) = if c.pref_scope_board {
        (format!("machine: {machine}"), " ∙ inherit last")
    } else {
        (format!("set on this board ∙ machine: {machine}"), "")
    };
    if base.is_empty() {
        format!("{head}{tail}")
    } else {
        format!("{head} ∙ {base}{tail}")
    }
}

/// The agent-prompt list's rows (T-353). All four, always: a sentence
/// mesimon can send is a sentence somebody can rewrite, whatever else is on.
pub fn prompt_items(ctx: &Ctx) -> Vec<&'static MenuItem> {
    PROMPT_ITEMS.iter().filter(|m| m.live(ctx)).collect()
}

/// Which template a prompt-list row edits. The list and the enum are one
/// order (`AgentPrompt::ALL`), and this is the seam that says so.
pub fn prompt_of(verb: Verb) -> Option<crate::prompts::AgentPrompt> {
    use crate::prompts::AgentPrompt;
    match verb {
        Verb::PromptRebase => Some(AgentPrompt::Rebase),
        Verb::PromptMerged => Some(AgentPrompt::Merged),
        Verb::PromptBackgroundTasks => Some(AgentPrompt::BackgroundTaskNotice),
        Verb::PromptNote => Some(AgentPrompt::NoteUpdated),
        Verb::PromptCrownWake => Some(AgentPrompt::CrownWake),
        Verb::PromptBoardAsk => Some(AgentPrompt::BoardAsk),
        Verb::PromptBoardReply => Some(AgentPrompt::BoardReply),
        Verb::PromptAssistantAsk => Some(AgentPrompt::AssistantAsk),
        _ => None,
    }
}

/// The column settings dialog's rows (T-117): one column's every setting,
/// every automation the daemon runs on a ticket there among them — this
/// list is what "no magic" means. `MenuItem`s, so the menu laws read them;
/// the column is mirrored onto `Ctx`'s `col_*` fields. A new column (`O`)
/// has only its Name row until it exists. Since T-806 the dialog draws as
/// a Settings page does: a row's label is its name alone, its state is
/// `value`, and `column_group` puts it under a heading — so the order here
/// is the order of the sections.
static COLUMN_ITEMS: &[MenuItem] = &[
    MenuItem {
        verb: Verb::ColumnName,
        label: |c| {
            if c.col_new || c.col_name.is_empty() {
                "Name".into()
            } else {
                format!("Name: {}", c.col_name)
            }
        },
        detail: |c| {
            if c.col_new {
                "added after the cursor's column".into()
            } else {
                "every ticket in it follows".into()
            }
        },
        avail: |c| c.col_new || c.col_naming,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnDescription,
        label: |_| "Description".into(),
        detail: |_| "what this column is for ∙ agents read it to pick a column".into(),
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnCollapse,
        label: |_| "Collapsed".into(),
        detail: |c| {
            shared_detail(c).unwrap_or_else(|| "a one-cell spine until the cursor enters it".into())
        },
        avail: |c| !c.col_new,
        key: "",
    },
    // T-1135: the column's share of the board's width, behind the Settings
    // switch.
    MenuItem {
        verb: Verb::ColumnWidth,
        label: |_| "Width".into(),
        detail: |c| {
            shared_detail(c).unwrap_or_else(|| {
                "its share of the space above the floor ∙ S none, M one, L two, XL four".into()
            })
        },
        avail: |c| !c.col_new && c.column_widths,
        key: "",
    },
    // T-1465: two columns in one place, this one below.
    MenuItem {
        verb: Verb::ColumnStack,
        label: |_| "Stack".into(),
        detail: |c| format!("shares {}'s place on the board, below it", c.col_left),
        avail: |c| !c.col_new && !c.col_left.is_empty(),
        key: "",
    },
    MenuItem {
        verb: Verb::SortColumn,
        label: |_| "Sort once".into(),
        detail: |_| "h l pick the order ∙ one sort, now".into(),
        avail: |c| !c.col_new,
        key: "",
    },
    // T-764: a column a ticket only reaches by moving.
    MenuItem {
        verb: Verb::ColumnRefusesNew,
        label: |_| "Filed here".into(),
        detail: |c| {
            if c.col_refuses_new {
                "o here files into the nearest column that takes them, left first".into()
            } else {
                "one column on the board always does".into()
            }
        },
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnWorkspace,
        label: |_| "Workspace".into(),
        detail: |_| "new tickets filed here ∙ existing tickets keep their workspace".into(),
        avail: |c| !c.col_new && !c.col_refuses_new,
        key: "",
    },
    // What the forge saw that lands a ticket here (T-739): a column per
    // environment and nobody syncs the board by hand.
    MenuItem {
        verb: Verb::ColumnArrives,
        label: |_| "Moves in when".into(),
        detail: |c| match c.col_arrives_word {
            word if word == crate::board::Arrival::Merged.word() => {
                if c.merge_into.pull_requests() {
                    "Moves here when at least one tracked PR has merged and none are open.".into()
                } else {
                    "PR boards only. Local merges use Branch merged on the source column.".into()
                }
            }
            _ if !c.merge_into.pull_requests() => PRS_INERT.into(),
            "nothing" => {
                "a PR opened, its pipeline passing, every PR merged or a deployment".into()
            }
            "deployed to" => "the merge commit reached that environment on the forge".into(),
            _ => "the card moves here on its own when the forge says so".into(),
        },
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnRequiresMerge,
        label: |_| "Needs merged branch".into(),
        detail: |_| {
            "a card with unmerged work or an open pull request is refused at the door".into()
        },
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnRequiresPipeline,
        label: |_| "Needs passed pipeline".into(),
        detail: |c| {
            if c.merge_into.pull_requests() {
                "a failing, running or unread pipeline is refused at the door".into()
            } else {
                PRS_INERT.into()
            }
        },
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnBlockedTags,
        label: |_| "Block entry with tags".into(),
        detail: |_| "entry is refused while the ticket wears any selected tag".into(),
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnRequiresTicked,
        label: |_| "Needs boxes ticked".into(),
        detail: |_| {
            "every summary box ∙ an unticked one also keeps the card from being archived here"
                .into()
        },
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnOnWorking,
        label: |_| "Agent starts working".into(),
        detail: |_| "the card moves there on its own".into(),
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnOnDone,
        label: |_| "Turn end or plan".into(),
        detail: |_| "when a turn ends or a plan awaits approval".into(),
        avail: |c| !c.col_new,
        key: "",
    },
    // T-1037: a merged ticket left in REVIEW was nobody's to close.
    MenuItem {
        verb: Verb::ColumnOnMerged,
        label: |_| "Branch merged".into(),
        detail: |c| {
            if c.merge_into.pull_requests() {
                "local merges only ∙ for PR merges, set Moves in when on the destination".into()
            } else {
                "by auto merge, the crown or m ∙ the card moves there on its own".into()
            }
        },
        avail: |c| !c.col_new,
        key: "",
    },
    // T-2065: an umbrella whose slices all landed was nobody's to close.
    MenuItem {
        verb: Verb::ColumnOnTicked,
        label: |_| "Last box ticked".into(),
        detail: |_| "with nothing left to merge ∙ waits for its agents and hands".into(),
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnFreeWorktree,
        label: |_| "Free worktree".into(),
        detail: |_| {
            "on arrival ∙ merged and clean, after panes close ∙ keeps card and branch".into()
        },
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnReclaim,
        label: |_| "Offer".into(),
        detail: |_| "for finished tickets here: sleep their agents, archive them, or both".into(),
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnTrain,
        label: |_| "Auto merge".into(),
        detail: |c| {
            if !c.merge_train {
                "needs auto merge on (Settings → Behaviour)".into()
            } else {
                match c.col_train_word {
                    "auto-merge" => {
                        "ff-merges finished branches here, asks idle agents to rebase".into()
                    }
                    "rebase asks" => "asks an idle agent here to rebase when the base moves".into(),
                    _ => "auto merge does not act here".into(),
                }
            }
        },
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnAgentBehaviour,
        label: |_| "Agent behaviour".into(),
        detail: |_| "mode, tools and sleep for an agent working here".into(),
        avail: |c| !c.col_new,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnClaudeMode,
        label: |_| "Mode".into(),
        detail: |_| "--permission-mode for an agent started here ∙ a wake picks a change up".into(),
        avail: |c| !c.col_new && !c.claude_unused,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnCodexSandbox,
        label: |_| "Codex sandbox".into(),
        detail: |_| {
            "native sandbox policy ∙ inherit keeps Codex configuration ∙ applies on launch/wake"
                .into()
        },
        avail: |c| !c.col_new && c.codex_in_use,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnCodexApproval,
        label: |_| "Codex approvals".into(),
        detail: |_| {
            "native approval policy ∙ never refuses requests requiring approval ∙ applies on launch/wake".into()
        },
        avail: |c| !c.col_new && c.codex_in_use,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnAgyMode,
        label: |_| "agy mode".into(),
        detail: |c| match c.col_agy_mode_word {
            "" | "inherit" => {
                "agy --mode for an agent started here ∙ inherit keeps your agy default".into()
            }
            "default" => "edits and commands ask ∙ applies on launch/wake".into(),
            "accept-edits" => "edits go ahead, commands ask ∙ applies on launch/wake".into(),
            "auto" => "edits and sandboxed commands go ahead ∙ applies on launch/wake".into(),
            _ => "agy plans and changes nothing ∙ applies on launch/wake".into(),
        },
        avail: |c| !c.col_new && c.agy_in_use,
        key: "",
    },
    MenuItem {
        verb: Verb::ColumnTools,
        label: |_| "Tools".into(),
        detail: |c| {
            if !c.mcp_tools {
                "agent tools are off for this board (Settings)".into()
            } else {
                match c.col_tools_word {
                    "read only" => {
                        "get_ticket, list_board, read_note ∙ enforced on every call".into()
                    }
                    "notes + tags" => {
                        "read, plus write_note, edit_note and tag_ticket ∙ no move, no create"
                            .into()
                    }
                    "off" => "no tools at all ∙ an agent here cannot see its ticket".into(),
                    _ => "every tool: move_ticket and create_ticket too".into(),
                }
            }
        },
        avail: |c| !c.col_new,
        key: "",
    },
    // T-543, the board's only idle timer since T-610; it parks a Codex
    // agent too (T-828), so every provider's board shows it (T-849).
    MenuItem {
        verb: Verb::ColumnSleepAfter,
        label: |_| "Sleep after".into(),
        detail: |_| "any agent idle at its prompt".into(),
        avail: |c| !c.col_new,
        key: "",
    },
];

/// The column dialog's sections (T-806): the heading a row sits under, drawn
/// where the section changes. `None` is the untitled top (the description);
/// `Some("")` a section set apart by its blank line alone (the agent door).
pub fn column_group(verb: Verb) -> Option<&'static str> {
    Some(match verb {
        Verb::ColumnCollapse | Verb::ColumnWidth | Verb::ColumnStack | Verb::SortColumn => "LOOK",
        Verb::ColumnRefusesNew | Verb::ColumnWorkspace => "NEW TICKETS",
        Verb::ColumnArrives
        | Verb::ColumnRequiresMerge
        | Verb::ColumnRequiresPipeline
        | Verb::ColumnBlockedTags
        | Verb::ColumnRequiresTicked => "COMING IN",
        Verb::ColumnOnWorking
        | Verb::ColumnOnDone
        | Verb::ColumnOnMerged
        | Verb::ColumnOnTicked => "GOING OUT",
        Verb::ColumnReclaim | Verb::ColumnTrain | Verb::ColumnFreeWorktree => "FINISHED TICKETS",
        Verb::ColumnAgentBehaviour => "",
        Verb::ColumnClaudeMode
        | Verb::ColumnCodexSandbox
        | Verb::ColumnCodexApproval
        | Verb::ColumnAgyMode
        | Verb::ColumnTools => "LAUNCH",
        Verb::ColumnSleepAfter => "IDLE",
        _ => return None,
    })
}

/// What the column dialog draws beside a row's name (T-806), as `value`
/// does for a Settings row. The Name row has none: it is drawn alone, as a
/// field.
/// A stacked pair's shared row (T-1465): which two columns it is for.
/// `c` read as the COLUMN dialog on `name` (left neighbour `left`) holding
/// `cs` (T-1573 S3): the board's own flags as they are, every column field
/// the dialog's detail lines read taken from `cs`. A proposal's `does` row
/// is the dialog's own line for the setting as the change would leave it.
pub fn column_ctx(c: &Ctx, name: &str, left: &str, cs: &crate::board::ColumnSettings) -> Ctx {
    use crate::board::AgentTools;
    let mut c = c.clone();
    c.col_new = false;
    c.col_naming = false;
    c.col_name = name.to_string();
    c.col_left = left.to_string();
    // A stacked pair's shared rows speak for the pair; a proposal names the
    // one column it changes.
    c.col_pair = String::new();
    c.col_stacked = false;
    c.col_refuses_new = cs.refuses_new;
    c.col_arrives_word = cs.arrives_on.word();
    c.col_train_word = cs.train.word();
    c.col_agy_mode_word = cs.agy_mode.word();
    c.col_tools_word = match cs.agent_tools {
        AgentTools::Full => "full",
        AgentTools::Annotate => "notes + tags",
        AgentTools::Read => "read only",
        AgentTools::Off => "off",
    };
    c
}

/// What a column setting does, in the COLUMN dialog's own words (T-1573 S3):
/// the detail line of the row that sets `key` (a `proposal::SETTINGS` key),
/// read on `c` (see [`column_ctx`]). The settings the dialog has no row of
/// their own for get one line here.
pub fn column_setting_detail(key: &str, c: &Ctx) -> String {
    let verb = match key {
        "description" => Verb::ColumnDescription,
        "collapsed" => Verb::ColumnCollapse,
        "collapsed_when_empty" => {
            return "a one-cell spine while it holds no ticket".into();
        }
        "width" => Verb::ColumnWidth,
        "stacked" if c.col_left.is_empty() => {
            return "shares the place of the column to its left, below it".into();
        }
        "stacked" => Verb::ColumnStack,
        "refuses_new" => Verb::ColumnRefusesNew,
        "workspace" => Verb::ColumnWorkspace,
        "arrives_on" => Verb::ColumnArrives,
        // The environment is the second half of `Moves in when`'s
        // `deployed to`, which says what reaching it means.
        "arrives_env" => {
            let mut d = c.clone();
            d.col_arrives_word = "deployed to";
            return column_setting_detail("arrives_on", &d);
        }
        "requires_merge" => Verb::ColumnRequiresMerge,
        "requires_pipeline" => Verb::ColumnRequiresPipeline,
        "blocked_tags" => Verb::ColumnBlockedTags,
        "requires_ticked" => Verb::ColumnRequiresTicked,
        "on_working" => Verb::ColumnOnWorking,
        "on_done" => Verb::ColumnOnDone,
        "on_merged" => Verb::ColumnOnMerged,
        "on_ticked" => Verb::ColumnOnTicked,
        "free_worktree" => Verb::ColumnFreeWorktree,
        // The dialog's one `Offer` row sets both.
        "reclaim" | "offers" => Verb::ColumnReclaim,
        "train" => Verb::ColumnTrain,
        "claude_mode" => Verb::ColumnClaudeMode,
        "codex_sandbox" => Verb::ColumnCodexSandbox,
        "codex_approval" => Verb::ColumnCodexApproval,
        "agy_mode" => Verb::ColumnAgyMode,
        "agent_tools" => Verb::ColumnTools,
        "sleep_after_minutes" => Verb::ColumnSleepAfter,
        _ => return String::new(),
    };
    COLUMN_ITEMS.iter().find(|m| m.verb == verb).map(|m| (m.detail)(c)).unwrap_or_default()
}

fn shared_detail(c: &Ctx) -> Option<String> {
    if c.col_pair.is_empty() {
        return None;
    }
    let (upper, lower) =
        if c.col_stacked { (&c.col_pair, &c.col_name) } else { (&c.col_name, &c.col_pair) };
    Some(format!("one setting for {upper} and {lower} ∙ a change here changes both"))
}

fn column_value(verb: Verb, c: &Ctx) -> Option<Value> {
    // The pair's rows say which other column they belong to (T-1465).
    let shared = |v: Value| match v {
        Value::Choice { options, at, .. } if !c.col_pair.is_empty() => {
            Value::Choice { options, at, tail: Some(format!("with {}", c.col_pair)) }
        }
        v => v,
    };
    let choice = |options: &'static [&'static str], word: &str| {
        Value::choice(options, options.iter().position(|o| *o == word).unwrap_or(0))
    };
    let moves = |to: &str| {
        Value::Word(if to.is_empty() { "stays".into() } else { format!("moves to {to}") })
    };
    let mode = || {
        if c.col_claude_mode_word.is_empty() || c.col_claude_mode_word == "inherit" {
            format!("inherit ({})", or(&c.col_inherit_mode, "unset"))
        } else {
            c.col_claude_mode_word.to_string()
        }
    };
    Some(match verb {
        Verb::ColumnDescription => Value::Word(or(&c.col_description, "none").into()),
        Verb::ColumnCollapse => {
            shared(choice(&["off", "always", "when empty"], or(c.col_collapse_word, "off")))
        }
        Verb::ColumnWidth => {
            shared(choice(&crate::board::ColumnWidth::WORDS, or(c.col_width_word, "M")))
        }
        Verb::ColumnStack => Value::Choice {
            options: vec!["off".into(), format!("under {}", c.col_left).into()],
            at: usize::from(c.col_stacked),
            tail: None,
        },
        Verb::SortColumn => Value::Word(or(c.col_sort_word, "newest first").into()),
        Verb::ColumnRefusesNew => Value::Switch(!c.col_refuses_new),
        // A column that says nothing works where the board does (T-816).
        Verb::ColumnWorkspace => choice(
            &["worktree", "shared checkout"],
            or(c.col_workspace_word, if c.board_worktree { "worktree" } else { "shared checkout" }),
        ),
        Verb::ColumnArrives => Value::Word(match c.col_arrives_word {
            "deployed to" => format!("deployed to {}", or(&c.col_arrives_env, "…")),
            "" => "nothing".into(),
            w => w.into(),
        }),
        Verb::ColumnFreeWorktree => Value::Switch(c.col_free_worktree),
        Verb::ColumnRequiresMerge => Value::Switch(c.col_requires_merge),
        Verb::ColumnRequiresPipeline => Value::Switch(c.col_requires_pipeline),
        Verb::ColumnBlockedTags => Value::Word(or(&c.col_blocked_tags, "none").into()),
        Verb::ColumnRequiresTicked => Value::Switch(c.col_requires_ticked),
        Verb::ColumnOnWorking => moves(&c.col_on_working),
        Verb::ColumnOnDone => moves(&c.col_on_done),
        Verb::ColumnOnMerged => moves(&c.col_on_merged),
        Verb::ColumnOnTicked => moves(&c.col_on_ticked),
        Verb::ColumnReclaim => {
            choice(&["off", "sleep", "archive", "sleep + archive"], or(c.col_offers_word, "off"))
        }
        Verb::ColumnTrain => Value::choice(
            &["off", "rebase only", "on"],
            match c.col_train_word {
                "rebase asks" => 1,
                "auto-merge" => 2,
                _ => 0,
            },
        ),
        // The door says what is behind it: the launch, the tools, the park.
        Verb::ColumnAgentBehaviour => {
            let tools = format!("tools {}", or(c.col_tools_word, "full"));
            let sleep = match c.col_sleep_after {
                0 => "sleep off".to_string(),
                m => format!("sleep {m} min"),
            };
            Value::Door(if c.claude_unused && !c.codex_in_use && c.agy_in_use {
                format!("agy {} ∙ {tools} ∙ {sleep}", or(c.col_agy_mode_word, "inherit"))
            } else if c.claude_unused {
                format!("sandbox {} ∙ {tools} ∙ {sleep}", or(c.col_codex_sandbox_word, "inherit"))
            } else {
                let mode = match c.col_claude_mode_word {
                    "" | "inherit" => or(&c.col_inherit_mode, "inherit"),
                    w => w,
                };
                format!("mode {mode} ∙ {tools} ∙ {sleep}")
            })
        }
        Verb::ColumnClaudeMode => Value::Word(mode()),
        Verb::ColumnCodexSandbox => Value::Word(or(c.col_codex_sandbox_word, "inherit").into()),
        Verb::ColumnCodexApproval => Value::Word(or(c.col_codex_approval_word, "inherit").into()),
        Verb::ColumnAgyMode => Value::Word(or(c.col_agy_mode_word, "inherit").into()),
        Verb::ColumnTools => {
            choice(&["full", "notes + tags", "read only", "off"], or(c.col_tools_word, "full"))
        }
        Verb::ColumnSleepAfter => Value::Word(match c.col_sleep_after {
            0 => "off".into(),
            m => format!("{m} min"),
        }),
        _ => return None,
    })
}

/// The column dialog's rows that apply right now.
pub fn column_items(ctx: &Ctx) -> Vec<&'static MenuItem> {
    COLUMN_ITEMS
        .iter()
        .filter(|m| {
            // The agent page's rows are the ones under its two headings.
            let agent = matches!(column_group(m.verb), Some("LAUNCH" | "IDLE"));
            m.live(ctx)
                && if ctx.col_new || ctx.col_naming {
                    m.verb == Verb::ColumnName
                } else {
                    agent == ctx.column_agents
                }
        })
        .collect()
}

/// The menu rows that apply right now.
pub fn menu_items(ctx: &Ctx) -> Vec<&'static MenuItem> {
    // Suggested rows float to the top, in suggestion order, so Esc followed by
    // Enter takes the highest-priority offer without a single motion key.
    // Above them all, the standing warnings' row (T-2177): what stopped
    // working outranks what is on offer.
    let top: Vec<&'static MenuItem> = menu_row(Verb::Warnings)
        .filter(|m| m.live(ctx))
        .into_iter()
        .chain(suggestions(ctx).into_iter().filter_map(|s| menu_row(s.verb)))
        .collect();
    let mut rows = top.clone();
    rows.extend(MENU_ITEMS.iter().filter(|m| m.live(ctx) && !top.iter().any(|t| t.verb == m.verb)));
    rows
}

static DRAWER: &[Binding] = &[
    Binding {
        // A vertical list takes ↓ ↑ and nothing sideways.
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "adopt + resume here",
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('o')],
        verb: Verb::AdoptObserve,
        show: "o",
        hint: |_| "adopt, observe only",
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc, Key::Char('e')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

static ARCHIVED: &[Binding] = &[
    Binding {
        // A vertical list takes ↓ ↑ and nothing sideways.
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "open",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('a')],
        verb: Verb::Archive,
        show: "a",
        hint: |_| "restore",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc, Key::Char('V')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The links dialog (T-256): the archived list's shapes, plus `c copy`, plus
/// `^k` as a second spelling of `Back` so the key that opened it closes it
/// (the drawer's `e`, the archived list's `V`). `Act` does not mutate:
/// nothing the daemon owns changes when a link opens.
/// The Usage dialog (T-327): `jk` and Enter pick one of this board's
/// costliest tickets and open it, while there are any; `r` reads every
/// provider the settings name again now, `s` opens the line's settings, Esc
/// goes back to the menu that opened it.
static USAGE: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: |c| c.usage_tickets,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "open",
        avail: |c| c.usage_tickets,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Char('r')],
        verb: Verb::UsageRefresh,
        show: "r",
        hint: |c| if c.usage_reading { "reading" } else { "read now" },
        avail: |c| !c.usage_reading,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The Warnings dialog (T-2177): the list on `jk`, and the selected row's
/// own action, named by what it does. A row offers at most one of Enter's
/// two meanings, and `r` only where its cause is outside mesimon.
static WARNINGS: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: |c| c.warnings > 1,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| if c.warning_fixes { "fix" } else { "open ticket" },
        avail: |c| c.warning_fixes || c.warning_opens,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Char('r')],
        verb: Verb::WarningCheck,
        show: "r",
        hint: |c| if c.warning_checking { "checking" } else { "check again" },
        avail: |c| c.warning_checks && !c.warning_checking,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('c')],
        verb: Verb::WarningCopy,
        show: "c",
        hint: |_| "copy",
        avail: |c| c.warning_copies,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('x')],
        verb: Verb::WarningHide,
        show: "x",
        hint: |_| "hide",
        avail: |c| c.warning_hides,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 40,
    },
    Binding {
        keys: &[Key::PageDown, Key::PageUp],
        verb: Verb::PageDown,
        show: "pgdn pgup",
        hint: |_| "more",
        avail: |c| c.warning_more,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 50,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc, Key::Char('i')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The column settings dialog (T-117): the Settings list's shapes on one
/// column — `jk` selects, Enter does the row (a toggle advances, the sort
/// runs, the delete arms then sends), Esc goes back — plus `h`/`l` on the
/// `Sort once` row only, where they step the order the next Enter will use.
/// The order is local to the dialog and costs no wire, and the two keys are
/// gated on the row so they are inert and unhinted everywhere else.
static COLUMN: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Char('h'), Key::Left, Key::Char('l'), Key::Right],
        verb: Verb::CursorLeft,
        show: "h l",
        hint: |_| "other order",
        avail: |c| c.col_on_sort,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| {
            if c.col_on_sort {
                "sort now"
            } else {
                "choose"
            }
        },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The rail as a list over the full-screen page (T-2180). Enter shows the
/// row on the page and starts, wakes or edits nothing.
static PAGE_LIST: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "show",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc, Key::Char('s')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

static LINKS: &[Binding] = &[
    Binding {
        // A vertical list takes ↓ ↑ and nothing sideways.
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "open",
        // A command is copied, never run (T-1141).
        avail: |c| !c.link_command && !c.link_unresolved,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('c')],
        verb: Verb::LinkCopy,
        show: "c",
        hint: |_| "copy",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc, Key::Ctrl('k')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The open ask (T-1607, T-1633), unfolded in place under its bar. The
/// digits' hint counts the choices; every send is at once.
static ANSWER: &[Binding] = &[
    Binding {
        // The open hand on the whole screen and back (T-1931), its step
        // and draft as they stand; in the footer where it has room.
        keys: &[Key::Tab],
        verb: Verb::HandRead,
        show: "tab",
        hint: |c| if c.answer_full { "back" } else { "hand alone" },
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 251,
    },
    Binding {
        // A detail longer than the room scrolls under the hand's head
        // (T-1884); the arrows still choose. Otherwise `j`/`k` choose too,
        // unnamed, as the arrows' twins (`sheet_key`).
        keys: &[Key::Char('j'), Key::Char('k')],
        verb: Verb::ScrollDown,
        show: "jk",
        hint: |_| "scroll",
        avail: |c| c.answer_scrolls,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 26,
    },
    Binding {
        // The reader's page keys page the detail too (T-1884).
        keys: &[Key::PageDown, Key::PageUp],
        verb: Verb::PageDown,
        show: "pgdn pgup",
        hint: |_| "page",
        avail: |c| c.answer_scrolls,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        // `j`/`k` choose as the arrows do while nothing scrolls (`sheet_key`).
        keys: &[Key::Down, Key::Up],
        verb: Verb::CursorDown,
        show: "↑↓",
        hint: |_| "choose",
        avail: |c| !c.answer_reading,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[
            Key::Char('1'),
            Key::Char('2'),
            Key::Char('3'),
            Key::Char('4'),
            Key::Char('5'),
            Key::Char('6'),
            Key::Char('7'),
            Key::Char('8'),
            Key::Char('9'),
        ],
        verb: Verb::AnswerChoose,
        show: "1-9",
        hint: |_| "send that",
        avail: |c| c.answer_choices > 0,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: true,
        prio: 11,
    },
    Binding {
        // The open hand's stops: its links, then a step's command (T-1884),
        // `^n` forward and `^p` back; a picked one's `c` copies it. After
        // the answer's own keys, before `c` (Plan frame d).
        keys: &[Key::Ctrl('n'), Key::Ctrl('p')],
        verb: Verb::LinkNext,
        show: "^n",
        hint: |_| "link",
        avail: |c| c.answer_links,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 31,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| {
            if c.answer_on_reply {
                "write reply"
            } else if c.answer_on_clarify {
                "ask agent"
            } else if c.answer_lowers {
                "lower"
            } else if c.answer_stale || !c.answer_clarifiable {
                "select"
            } else {
                "send"
            }
        },
        avail: |c| !c.answer_reading,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('n')],
        verb: Verb::AnswerNote,
        show: "n",
        hint: |_| "note",
        avail: |c| c.answer_notes,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 25,
    },
    Binding {
        keys: &[Key::ShiftEnter],
        verb: Verb::AnswerClarify,
        show: "shift+enter",
        hint: |_| "ask agent",
        // Spelled Alt+Enter where the terminal sends Enter for Shift+Enter
        // (`chrome::spell`): its Escape + Return is this atom, never an
        // Enter, so it is offered there too (T-1633).
        avail: |c| c.answer_clarifiable && (c.shift_enter() || !c.shift_enter_native),
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('c')],
        verb: Verb::AnswerCopy,
        show: "c",
        hint: |c| if c.answer_said { "copy your answer" } else { "copy" },
        avail: |c| c.answer_stale || c.answer_said,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 32,
    },
    Binding {
        keys: &[Key::Esc, Key::Ctrl(']')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// A crown's setup proposal unfolded on its hand (T-1573 S3, T-1836).
/// Enter acts on the row (a long `CROWN.md` diff opens or closes, the note
/// opens, Approve, Reject), `n` writes the note from any row. Digits do
/// nothing here.
static CHANGE: &[Binding] = &[
    Binding {
        // The open hand on the whole screen and back (T-1931), its step
        // and draft as they stand; the footer keeps its room.
        keys: &[Key::Tab],
        verb: Verb::HandRead,
        show: "tab",
        hint: |c| if c.answer_full { "back" } else { "hand alone" },
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "↑↓",
        hint: |_| "move",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| c.change_enter,
        avail: |c| !c.change_enter.is_empty(),
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('n')],
        verb: Verb::AnswerNote,
        show: "n",
        hint: |_| "note",
        avail: |c| c.answer_notes,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 25,
    },
    Binding {
        keys: &[Key::ShiftEnter],
        verb: Verb::AnswerClarify,
        show: "shift+enter",
        hint: |_| "ask agent",
        // Spelled Alt+Enter where the terminal sends Enter for Shift+Enter
        // (`chrome::spell`): its Escape + Return is this atom, never an
        // Enter, so it is offered there too (T-1633).
        avail: |c| c.answer_clarifiable && (c.shift_enter() || !c.shift_enter_native),
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Esc, Key::Ctrl(']')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

const HAND_PASTE: Binding = Binding {
    keys: &[Key::Ctrl('v')],
    verb: Verb::EditorPaste,
    show: "^v",
    hint: |_| "paste",
    avail: |c| c.answer_pictures,
    class: Class::Plain,
    group: Group::Ticket,
    mutates: false,
    prio: 0,
};

/// The note editor's `^g` in a hand's fields (T-2060): the words go to the
/// person's own editor and come back into the field, unsent.
const HAND_EXTERNAL: Binding = Binding {
    keys: &[Key::Ctrl('g')],
    verb: Verb::EditorExternal,
    show: "^g",
    hint: |c| c.editor_word,
    avail: |c| !c.editor_word.is_empty(),
    class: Class::Plain,
    group: Group::Ticket,
    mutates: false,
    prio: 22,
};

/// The open ask's text fields (T-1607, T-1633): the written answer and the
/// question back. A barrier, as every field is.
static CLARIFY: &[Binding] = &[
    Binding {
        // The open hand on the whole screen and back (T-1931), its step
        // and draft as they stand; the footer keeps its room.
        keys: &[Key::Tab],
        verb: Verb::HandRead,
        show: "tab",
        hint: |c| if c.answer_full { "back" } else { "hand alone" },
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        // A detail longer than the room, while the field types `j`/`k`:
        // the reader's page keys page it (T-1884).
        keys: &[Key::PageDown, Key::PageUp],
        verb: Verb::PageDown,
        show: "pgdn pgup",
        hint: |_| "page",
        avail: |c| c.answer_pages,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    HAND_PASTE,
    HAND_EXTERNAL,
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Save,
        show: "enter",
        hint: |_| "send",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 10,
    },
    // Shift+Enter (Alt+Enter where the terminal spells no Shift+Enter): a
    // newline, but in an empty written answer the question back (T-1633).
    Binding {
        keys: &[Key::ShiftEnter],
        verb: Verb::EditorNewline,
        show: "shift+enter",
        hint: |c| {
            if c.answer_writing && c.answer_field_empty {
                "ask agent"
            } else {
                "newline"
            }
        },
        avail: |c| {
            c.answer_typing
                && (c.shift_enter() || !c.shift_enter_native)
                && (!(c.answer_writing && c.answer_field_empty) || c.answer_clarifiable)
        },
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 15,
    },
    // A newline every terminal spells: raw mode reads LF as Ctrl+J.
    Binding {
        keys: &[Key::Ctrl('j')],
        verb: Verb::EditorNewline,
        show: "^j",
        hint: |_| "newline",
        avail: |c| c.answer_typing && !c.shift_enter_native,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 16,
    },
    Binding {
        keys: &[Key::Esc, Key::Ctrl(']')],
        verb: Verb::Back,
        show: "esc",
        hint: |c| if c.answer_writing && !c.answer_on_reply { "close" } else { "back" },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The open ask's note field (T-1607, T-1633): one line, in its foot row.
static ANSWER_NOTE: &[Binding] = &[
    Binding {
        // The open hand on the whole screen and back (T-1931), its step
        // and draft as they stand; the footer keeps its room.
        keys: &[Key::Tab],
        verb: Verb::HandRead,
        show: "tab",
        hint: |c| if c.answer_full { "back" } else { "hand alone" },
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    HAND_PASTE,
    HAND_EXTERNAL,
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Save,
        show: "enter",
        hint: |_| "attach",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Ctrl('u')],
        verb: Verb::EditKillToStart,
        show: "^u",
        hint: |_| "clear",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Esc, Key::Ctrl(']')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "cancel",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The pull requests dialog (T-759): the links dialog's shapes. Enter
/// opens the row's PR with the board's opener, and `^h` closes the dialog
/// it opened.
static PULL_REQUESTS: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "open",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        keys: &[Key::Char('c')],
        verb: Verb::LinkCopy,
        show: "c",
        hint: |_| "copy",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('x')],
        verb: Verb::PrAsidePrefix,
        show: "x",
        hint: |c| if c.pr_aside { "take back" } else { "set aside" },
        avail: |c| c.pr_address,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 40,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc, Key::Ctrl('h')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The summary dialog (T-696): the links dialog's shapes, plus Space on a
/// box, `a` to ask the agent about a row, and `^j` as a second spelling of
/// `Back`. Space is the one key here that mutates — it writes the note —
/// and it is inert on a plain row, which has no box to flip.
static SUMMARY: &[Binding] = &[
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::CursorDown,
        show: "jk",
        hint: |_| "select",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Space],
        verb: Verb::SummaryTick,
        show: "space",
        hint: |_| "tick",
        avail: |c| c.summary_on_task,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 15,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| {
            if c.summary_on_child {
                "ticket"
            } else if c.summary_on_link {
                "link"
            } else {
                "note"
            }
        },
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        // The legacy-floor spelling of the ask, hinted; Shift+Enter below is
        // the board's own gesture for the same thing where the terminal can
        // report it.
        keys: &[Key::Char('a')],
        verb: Verb::SummaryAsk,
        show: "a",
        hint: |_| "ask agent",
        avail: always,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 25,
    },
    Binding {
        keys: &[Key::ShiftEnter],
        verb: Verb::SummaryAsk,
        show: "shift+enter",
        hint: |_| "ask agent",
        avail: |c| c.shift_enter(),
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('c')],
        verb: Verb::LinkCopy,
        show: "c",
        hint: |_| "copy",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc, Key::Ctrl('j')],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The note reader (T-1139, author: "tab on ticket with notes show readonly
/// formatted presentation of the MD ∙ {} and hjkl and arrow keys for motion
/// ∙ enter to edit"). A card's dialog hung under the card, the note drawn as
/// the ticket page draws one. The wrap is on, so `hl` only scroll once `w`
/// takes it off ("shouldn't we disable wordwrap? or at least allow user to
/// toggle it, and then it becomes needed"). The keys the transcript
/// dialog had otherwise ("let's use { } to cycle the notes and tab to cycle
/// links inside the current note like in transcript popup"; the popup went
/// in T-1777): `{ }` walk the notes, `^n ^p` the note's links (T-1192), and a picked one's keys are
/// the `Link` scope's.
static READER: &[Binding] = &[
    Binding {
        keys: &[Key::Enter],
        verb: Verb::NoteEdit,
        show: "enter",
        hint: |_| "edit",
        // A raised hand's words are the agent's, never edited (T-1786).
        avail: |c| !c.reader_hand,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 5,
    },
    Binding {
        // The editor's `^g` without the editor first (T-2057): the note being read
        // opens in the person's own editor, and leaving it saves and lands
        // back here.
        keys: &[Key::Ctrl('g')],
        verb: Verb::EditorExternal,
        show: "^g",
        hint: |c| c.editor_word,
        avail: |c| !c.reader_hand && !c.editor_word.is_empty(),
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 22,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down, Key::Char('k'), Key::Up],
        verb: Verb::ScrollDown,
        show: "jk",
        hint: |_| "scroll",
        avail: |c| c.reader_scrolls,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        // The braces the transcript dialog stepped messages with (T-921,
        // gone in T-1777), a note for a message: `}` the next, `{` the
        // previous, round again (`directional`).
        keys: &[Key::Char('}'), Key::Char('{')],
        verb: Verb::NextNote,
        show: "{ }",
        hint: |_| "note",
        avail: |c| c.editor_cycles,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 8,
    },
    Binding {
        // The page's link walk (T-1192), forward and back in one binding,
        // that goes on to the next note past the last link and to the
        // previous one back past the top: one ring of stops.
        keys: &[Key::Ctrl('n'), Key::Ctrl('p')],
        verb: Verb::LinkNext,
        show: "^n",
        hint: |c| if c.reader_links { "link" } else { "next note" },
        avail: |c| c.reader_links || c.editor_cycles,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 12,
    },
    Binding {
        // The page keys page; `{ }` are the notes'. Overlay-only.
        keys: &[Key::PageDown, Key::PageUp],
        verb: Verb::PageDown,
        show: "pgdn pgup",
        hint: |_| "page",
        avail: |c| c.reader_scrolls,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('h'), Key::Left, Key::Char('l'), Key::Right],
        verb: Verb::CursorLeft,
        show: "hl",
        hint: |_| "sideways",
        avail: |c| c.reader_sideways,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 25,
    },
    Binding {
        keys: &[Key::Char('w')],
        verb: Verb::ReaderWrap,
        show: "w",
        hint: |c| if c.reader_unwrapped { "wrap" } else { "unwrap" },
        avail: always,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 30,
    },
    Binding {
        // A hand's reader goes back the way it came (T-1786).
        keys: &[Key::Tab],
        verb: Verb::Back,
        show: "tab",
        hint: |_| "back",
        avail: |c| c.reader_hand,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 249,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// A picked link or command (T-1192), on the ticket page's conversation
/// or in the note reader: the same keys on both (the author: "consolidate
/// them"; the transcript dialog was the third until T-1777). Asked before
/// the surface's own scope while a pick is live, so a key it does not bind
/// is the surface's — the walk itself included, which each surface steps
/// its own way. Enter on a command hands it to the agent the way the person
/// did by hand (shift+enter, then `!` and the command); `c` copies either;
/// Esc lets the pick go and leaves the surface where it was.
static LINK: &[Binding] = &[
    Binding {
        keys: &[Key::Enter],
        verb: Verb::LinkAct,
        show: "enter",
        hint: |c| if c.link_command { "ask agent" } else { "open" },
        avail: |c| c.link_picked && !c.link_unresolved && (!c.link_command || c.link_askable),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 5,
    },
    Binding {
        keys: &[Key::Char('c')],
        verb: Verb::LinkCopy,
        show: "c",
        hint: |_| "copy",
        avail: |c| c.link_picked,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 10,
    },
    Binding {
        // Hinted here, walked by the surface (`App::key_link`).
        keys: &[Key::Ctrl('n'), Key::Ctrl('p')],
        verb: Verb::LinkNext,
        show: "^n ^p",
        hint: |_| "link",
        avail: |c| c.link_picked,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::LinkLetGo,
        show: "esc",
        hint: |_| "let go",
        avail: |c| c.link_picked,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
];

/// The board's own top row (T-305), reached by `k` off a column header. It is
/// a cursor position, not a screen: nothing is drawn over the board, the
/// cursor column keeps its painted band, and `j` walks straight back into it.
///
/// Left/right step between the drawn chips (`HeaderChip`): the git clause,
/// the wake indicator, Remote Control's mark, the merge workflow's, the
/// linked boards' count. Past the
/// last chip either way they step down onto the column under it (T-681): a
/// sideways press never strands the cursor up here, where `j` is easy to
/// miss; silent there, because `j`'s hint already names the way down. Enter
/// opens the checkout diff, the keep-awake settings row, Remote Control's
/// dialog, the Merge into row or the Reaches boards list; `k` stays inert
/// above the top row.
static HEADER: &[Binding] = &[
    Binding {
        // The standing warnings (T-2177): the chip spells the key, so the
        // footer does not.
        keys: &[Key::Char('i')],
        verb: Verb::Warnings,
        show: "i",
        hint: |_| "warnings",
        avail: |c| c.warnings > 0,
        class: Class::Plain,
        group: Group::App,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('h'), Key::Left],
        verb: Verb::CursorLeft,
        show: "h",
        hint: |c| c.header_chip.left(c).map_or("", HeaderChip::word),
        avail: |c| c.header_chip.present(c),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Char('l'), Key::Right],
        verb: Verb::CursorRight,
        show: "l",
        hint: |c| c.header_chip.right(c).map_or("", HeaderChip::word),
        avail: |c| c.header_chip.present(c),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 15,
    },
    Binding {
        keys: &[Key::Char('j'), Key::Down],
        verb: Verb::CursorDown,
        show: "j",
        hint: |_| "back to the board",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |c| match c.header_chip {
            HeaderChip::Git => "diff",
            HeaderChip::Awake => "keep awake settings",
            HeaderChip::Remote => "remote control",
            HeaderChip::Workflow => "merge into settings",
            HeaderChip::Links => "reaches boards",
        },
        avail: |c| c.header_chip.present(c),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        // The board's search reaches its own top row (T-349). The row is a
        // cursor position on the board, not a screen, and a reader standing
        // on the git clause who wants a ticket should not have to walk back
        // down first — being unable to search from a place you can be
        // standing is a dead end, and this is the only one `/` would have
        // left. Overlay-only here for the same reason it is on the board.
        keys: &[Key::Char('/')],
        verb: Verb::Search,
        show: "/",
        hint: |_| "search",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Char('q'), Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "back",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
];

/// The ask field's Enter (and the ask room's `^s`) at `immediately` over a
/// running turn (T-1188): Claude Code's send-now moves the running command
/// to the background, or stops the turn where it cannot (T-601's measure).
pub const INTERRUPT_HINT: &str =
    "sends into the turn: a running command goes to the background, or the turn stops";

/// What the press that sends an ask does, in the footer's word: the field's
/// Enter and the editor's `^s` say the same one.
fn ask_word(c: &Ctx) -> &'static str {
    if c.ask_queued {
        "queue"
    } else if c.ask_interrupts {
        // T-1188: what send-now does to a running turn.
        INTERRUPT_HINT
    } else if c.ask_shell {
        // T-1211: a shell line runs.
        "run"
    } else {
        "send"
    }
}

static INPUT: &[Binding] = &[
    Binding {
        keys: &[Key::Ctrl('o')],
        verb: Verb::AttachFile,
        show: "^o",
        hint: |_| "attach file",
        avail: |c| c.prompting && c.ask_ticket && !c.ask_shell,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 21,
    },
    Binding {
        keys: &[Key::Enter],
        verb: Verb::Save,
        show: "enter",
        // A prompt field saves nothing: there is no ticket being named and
        // nothing lands on the board. The word has to be the one the press
        // actually does, or the footer is teaching the wrong screen.
        hint: |c| {
            if c.ask_menu && !c.ask_menu_sends {
                "complete"
            } else if c.prompting {
                if c.ask_agy_review {
                    "send plan back"
                } else if c.ask_accepts_plan_words {
                    "accept plan + send"
                } else if c.ask_accepts_plan {
                    "accept plan"
                } else {
                    ask_word(c)
                }
            } else {
                "save"
            }
        },
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 10,
    },
    Binding {
        // Shift on the save axis: the same target, one step further —
        // Enter mints the ticket, Shift+Enter mints it AND puts an agent on
        // it with the title as the prompt it has already been asked. Only
        // when composing (a rename has nothing to start) and only when the
        // terminal can tell this key from Enter at all.
        //
        // The ask field leaves the key unbound since T-1191 (the author:
        // "shift+enter on the input will send it instead of adding a new
        // line like in claude code / codex"), so the field types it, as a
        // line break, the one the agents' own boxes take on it. It sent
        // until then, on the reasoning that the finger which opened the
        // field with Shift+Enter is still holding shift. On the board the
        // field is one line (T-1212) and `App::key_input` makes the key
        // Enter on a blank field, the ask room on words.
        keys: &[Key::ShiftEnter],
        verb: Verb::SaveStart,
        show: "shift+enter",
        hint: |_| "save + ask agent",
        avail: |c| c.composing && c.shift_enter(),
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 15,
    },
    Binding {
        // Tags while the title is still being typed. A Ctrl-letter is the
        // only legacy-floor atom a text field cannot swallow, which is the
        // whole reason the tag key is `^t` and not `t`.
        //
        // This is the ONE place the footer names `^t` — the board's copy and
        // the ticket screen's are overlay-only — so it has to survive the
        // truncation, and at prio 35 it did not: 120 cells ran out inside
        // `shift+tab`'s long hint one entry earlier and the tag key was never
        // once on screen. Ahead of the workspace toggle now, which is the
        // trade this makes.
        keys: &[Key::Ctrl('t')],
        verb: Verb::TagPrefix,
        show: "^t",
        hint: |_| "tags",
        avail: |c| c.composing,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 25,
    },
    Binding {
        // Plan mode for the launch the field ends in (T-434, user: "set
        // plan mode from composer … only if agent is idle. maybe ^p?
        // indicate will enter plan mode"). A Ctrl-letter because a text
        // field swallows every plain one, the `^t` reason; `^p` because
        // Input is a barrier scope, so the picker's `^p` (a list motion)
        // never meets it. The hint says what the NEXT press does — the
        // `x` rule — and the row under the field wears the state, where
        // the workspace pick and the delivery word already sit. Gated on
        // `plan_able`, which is the TUI's read of the seat: a key that is
        // hinted works, and a working claude, a planning one or a codex
        // seat offers no key rather than a refusal.
        keys: &[Key::Ctrl('p')],
        verb: Verb::PlanMode,
        show: "^p",
        hint: |c| if c.plan_armed { "plan mode off" } else { "plan mode" },
        avail: |c| (c.composing || c.prompting) && c.plan_able,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 29,
    },
    Binding {
        // `^r` in the field (T-443): the tier the launch these words end in
        // runs on, a pick that rides the draft or the ask like `^p` — the
        // row under the field wears it, Enter sends it, Esc drops it. Gated
        // on `tier_cycle`, the TUI's read of the field's ring: a column's
        // field, and a seat with nothing else to be, offer no key.
        keys: &[Key::Ctrl('r')],
        verb: Verb::TierNext,
        show: "^r",
        hint: |_| "agent/tier",
        avail: |c| (c.composing || c.prompting) && c.tier_cycle,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 30,
    },
    Binding {
        // The field's `^r` the other way round (T-1242); `^S`'s clause.
        // Overlay-only: the footer's `^r` already says the pick is there.
        keys: &[Key::Ctrl('R')],
        verb: Verb::TierPrev,
        show: "^R",
        hint: |_| "tier back",
        avail: |c| (c.composing || c.prompting) && c.tier_cycle && c.rich_keys,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 0,
    },
    Binding {
        // The composer grows: `Tab` opens the full editor with the title
        // carried over and the cursor in the description. The ask field
        // grows the same way (T-380, "tab on ask agent to show big composer
        // to edit prompt like ticket creation"): the prompt becomes the
        // body, cursor at its end, Enter breaks a line there and `^s`
        // sends. Not a rename — it has no second field. Behind `^t` (25) on
        // purpose: that key was moved ahead of `shift+tab` to survive the
        // 120-column cut, and a longer item ahead of it would push it off
        // again.
        keys: &[Key::Tab],
        verb: Verb::Describe,
        show: "tab",
        hint: |c| {
            if c.ask_menu && c.ask_menu_tab {
                "complete"
            } else if c.prompting {
                "expand"
            } else {
                "describe"
            }
        },
        avail: |c| c.composing || c.prompting,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 28,
    },
    Binding {
        // A picture into the one-line ask (T-853): the field grows into the
        // room, where pictures live, and the clipboard is read there — the
        // room's own `^v`, one key earlier. A ticket's ask alone, as in the
        // room.
        keys: &[Key::Ctrl('v')],
        verb: Verb::EditorPaste,
        show: "^v",
        hint: |_| "paste",
        avail: |c| c.prompting && c.ask_ticket,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::Cancel,
        show: "esc",
        // The first Esc on the command list (T-1761) shuts it and keeps the
        // words; the next cancels.
        hint: |c| if c.ask_menu || c.ask_menu_unknown { "close list" } else { "cancel" },
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 20,
    },
    Binding {
        // The page's way back (T-1262), from inside its ask field: the
        // field closes, its words are kept, and the page's Shift+Enter
        // opens on them. Esc beside it still drops them.
        keys: &[Key::Ctrl(']'), Key::Ctrl('5')],
        verb: Verb::Back,
        show: "^]",
        hint: |_| "keep draft",
        avail: |c| c.page_asking,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 21,
    },
    Binding {
        keys: &[Key::BackTab],
        verb: Verb::CycleWorkspace,
        show: "shift+tab",
        // Set at creation because the choice locks the moment a session or
        // a worktree exists — this is the first place it is open, and since
        // T-309 the board and the ticket page keep offering it for as long
        // as it stays open. In the ASK field the same key cycles the
        // delivery instead — `now` / `queued` — on the row under the field
        // (2026-09-04); one binding, because a key is bound once per scope,
        // and one gesture: shift+tab is "the other way" for whatever the
        // field is about.
        hint: |c| {
            // `immediately` (T-601), Claude Code's send-now, where the field
            // is on a Claude pane.
            if c.prompting && c.ask_agy_plan {
                "accept plan / send plan back / now / queued"
            } else if c.prompting && c.ask_plan_able && c.ask_immediate_able {
                "accept plan / queued / now / immediately"
            } else if c.prompting && c.ask_plan_able {
                "accept plan / queued / now"
            } else if c.prompting && c.ask_immediate_able {
                "now / queued / immediately"
            } else if c.prompting {
                "now / queued"
            } else {
                "shared checkout / own worktree"
            }
        },
        avail: |c| c.composing || (c.prompting && c.ask_queueable && !c.ask_plan_ready),
        class: Class::Plain,
        group: Group::Worktree,
        mutates: false,
        prio: 30,
    },
    Binding {
        // The prompt field's own history, the way a shell's is: `↑` recalls
        // the previous ask, `↓` walks forward again, and one step past the
        // newest restores the draft that was under the cursor when the walk
        // began. Prompt-only — a title being composed has no "previous". The
        // hint stands only once there is something to recall, because a
        // hinted key that does nothing is the one thing the footer may not
        // teach.
        keys: &[Key::Up],
        verb: Verb::HistoryPrev,
        show: "↑",
        // With the command list open the arrows walk its rows (T-1761), and
        // over a new crown's box its examples (T-2079): each fills the
        // field, to edit or send, and a step past them is the draft again.
        hint: |c| {
            if c.ask_menu_walk {
                "select"
            } else if c.crown_examples {
                "examples"
            } else {
                "earlier asks"
            }
        },
        avail: |c| c.prompting && (c.prompt_history || c.ask_menu_walk || c.crown_examples),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 40,
    },
    Binding {
        // Silent: `↑ earlier asks` one cell over already implies its opposite,
        // the shape `> <` and `shift+enter` use.
        keys: &[Key::Down],
        verb: Verb::HistoryNext,
        show: "↓",
        hint: |_| "",
        avail: |c| c.prompting && (c.prompt_history || c.ask_menu_walk || c.crown_examples),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Left],
        verb: Verb::EditLeft,
        show: "←",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Right],
        verb: Verb::EditRight,
        show: "→",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Home, Key::Ctrl('a')],
        verb: Verb::EditHome,
        show: "^A",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::End, Key::Ctrl('e')],
        verb: Verb::EditEnd,
        show: "^E",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Backspace],
        verb: Verb::EditBackspace,
        show: "backspace",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Delete],
        verb: Verb::EditDelete,
        show: "delete",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('w'), Key::Ctrl('h')],
        verb: Verb::EditDeleteWord,
        show: "^W",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('u')],
        verb: Verb::EditKillToStart,
        show: "^U",
        hint: |_| "",
        avail: always,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
];

/// The search picker (T-349). A text barrier like `Input` and `Editor`: it
/// owns every key, it inherits nothing, and an atom it does not bind is a
/// character of the query. What it binds is exactly the four things a picker
/// does — walk the list, go to a row, widen or narrow what is searched, and
/// leave — plus the same line-editing atoms every other field here carries,
/// so a reader's `^w` and `^u` mean what they mean everywhere else.
///
/// `jk` cannot be the motion (they are query text), so the list walks on the
/// arrows and on `^n`/`^p` — telescope's own pair, and every readline list
/// before it. Everything is gated on `searching`, so a bare `Ctx` hints none
/// of it and the footer belongs to the picker only while the picker is up.
static SEARCH: &[Binding] = &[
    Binding {
        keys: &[Key::Down, Key::Ctrl('n'), Key::Up, Key::Ctrl('p')],
        verb: Verb::CursorDown, // placeholder; resolve() re-reads the key
        show: "^n ^p",
        hint: |_| "select",
        avail: |c| c.searching && c.search_hits > 1,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 20,
    },
    Binding {
        // Enter is "take me there": the cursor lands on the card and the
        // board is underneath it again. An ARCHIVED hit has no card to land
        // on, so it opens the ticket page instead — the archived dialog's
        // Enter, reached from the picker. The hint says which BEFORE the
        // press, the board's own Enter rule.
        keys: &[Key::Enter],
        verb: Verb::Act,
        show: "enter",
        hint: |_| "go to ticket",
        avail: |c| c.searching && c.search_hits > 0,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 10,
    },
    Binding {
        // The archived half of the list, in or out. It names the
        // DESTINATION — the workspace toggle's idiom — because the rows
        // already say which of them are archived.
        keys: &[Key::Tab],
        verb: Verb::SearchArchived,
        show: "tab",
        hint: |c| {
            if c.search_archived {
                "live tickets only"
            } else {
                "with archived"
            }
        },
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::View,
        mutates: false,
        prio: 30,
    },
    Binding {
        keys: &[Key::Esc],
        verb: Verb::Back,
        show: "esc",
        hint: |_| "close",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 250,
    },
    Binding {
        keys: &[Key::Left],
        verb: Verb::EditLeft,
        show: "←",
        hint: |_| "",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Right],
        verb: Verb::EditRight,
        show: "→",
        hint: |_| "",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Home, Key::Ctrl('a')],
        verb: Verb::EditHome,
        show: "^A",
        hint: |_| "",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::End, Key::Ctrl('e')],
        verb: Verb::EditEnd,
        show: "^E",
        hint: |_| "",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Backspace],
        verb: Verb::EditBackspace,
        show: "backspace",
        hint: |_| "",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Delete],
        verb: Verb::EditDelete,
        show: "delete",
        hint: |_| "",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('w'), Key::Ctrl('h')],
        verb: Verb::EditDeleteWord,
        show: "^W",
        hint: |_| "",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('u')],
        verb: Verb::EditKillToStart,
        show: "^U",
        hint: |_| "",
        avail: |c| c.searching,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
];

/// The note editor: a text barrier like `Input`, with the composer's keys
/// alive only while it is composing a ticket. `Tab` is never a body character
/// (`sanitize_note` turns one into a space); on a ticket with more than one
/// note it walks them (T-440), and elsewhere it is unbound. `{ }` are text
/// here — paging is `pgup`/`pgdn`.
static EDITOR: &[Binding] = &[
    Binding {
        keys: &[Key::Ctrl('o')],
        verb: Verb::AttachFile,
        show: "^o",
        hint: |_| "attach file",
        avail: |c| c.editor_asking && c.editor_body && c.ask_ticket && !c.ask_shell,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 21,
    },
    Binding {
        keys: &[Key::Ctrl('v')],
        verb: Verb::EditorPaste,
        show: "^v",
        hint: |_| "paste",
        // In the ask room (T-853) a picture goes with the words to one
        // ticket's agent, kept with that ticket; a column's seats have no
        // ticket to keep it, so there the key stays off.
        avail: |c| c.editor_body && !c.editor_crown_doc && (!c.editor_asking || c.ask_ticket),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        // Save, and leave the dialog — either way (2026-09-04, user request:
        // "^s should just save, and exit the composer to go back to the
        // small composer" … "either way ^s saves and exits the dialog").
        // Composing, the description is KEPT and the dialog folds back into
        // the one-line composer it grew out of — the draft is the
        // composer's, and Enter or Shift+Enter there mints it, description
        // and all. On a note the body is written and the editor closes; a
        // clean one just closes. It stayed open before, with a second press
        // telling claude — that second press is `^S` now, beside it. Always
        // live: there is always something to keep or a dialog to leave.
        // `^s` is a legacy-floor atom; raw mode clears IXON, so the terminal
        // does not eat it as flow control.
        keys: &[Key::Ctrl('s')],
        verb: Verb::EditorSave,
        show: "^s",
        // Asking (T-380), the same key SENDS: the room holds a prompt, and
        // the field's Enter word — `send`, or `queue` at the toggle's other
        // setting — is the one thing the press does.
        hint: |c| {
            if !c.editor_asking {
                "save"
            } else if c.ask_agy_review {
                "send plan back"
            } else if c.ask_accepts_plan_words {
                "accept plan + send"
            } else if c.ask_accepts_plan {
                "accept plan"
            } else {
                ask_word(c)
            }
        },
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 10,
    },
    Binding {
        // Shift on the save axis: `^s` saves and leaves, `^S` saves, leaves
        // AND puts the words in front of claude. Composing, that is the
        // one-line composer's Shift+Enter in the bigger room — mint, and
        // claude on the ticket with the title submitted. On a ticket that
        // exists it depends on who is there (2026-09-04, "if no claude
        // session in ticket, treat like new"): a claude with a pane is TOLD
        // the note changed (`NoteToAgent`, the old second press of `^s`),
        // an empty seat gets a claude started on the title exactly as a new
        // ticket would, and a Sleeping claude — which holds the seat and
        // has no pane to type at — leaves the key inert and unhinted, as the
        // board's Shift+Enter is there (`c` wakes it). Only where the
        // terminal can tell ctrl+shift+s from ctrl+s: on the legacy floor
        // the press ARRIVES as `^s`, which saves and leaves, and the finger
        // finds Shift+Enter on the small composer or the board. Same clause
        // as Shift+Enter's, and it buys the same one sentence.
        keys: &[Key::Ctrl('S')],
        verb: Verb::EditorSaveStart,
        show: "^S",
        // On a note the key follows who is on the ticket — the editor's
        // ticket IS the subject, so the board's own two facts say it: a
        // paned claude is told the note changed (`NoteToAgent`), a ticket
        // with NO claude gets one started on the title the way a composed
        // ticket would (2026-09-04, "if no claude session in ticket, treat
        // like new"), and a Sleeping one — live, no pane — leaves it inert.
        hint: |c| {
            if !c.editor_composing && c.ticket_promptable {
                "save + tell agent"
            } else {
                "save + ask agent"
            }
        },
        // Off in the ask room (T-380): `^s` already sends there, and a
        // second key that sends teaches nothing twice.
        avail: |c| {
            c.editing
                && c.rich_keys
                && !c.editor_asking
                && !c.editor_crown_doc
                && (c.editor_composing || c.ticket_promptable || !c.ticket_has_agent)
        },
        class: Class::Plain,
        group: Group::Sessions,
        mutates: true,
        prio: 12,
    },
    Binding {
        // Two presses when there is something to lose; the first says so.
        // `^]` (both spellings) is the same verb (2026-09-03, user request):
        // it is the pop-outward key everywhere else — tmux's detach, the
        // ticket page's way back to the board — and a note is the deepest
        // the board goes. On a Hebrew layout ctrl+physical-`]` sends a bare
        // Esc, which is THIS binding's other key, so the mirrored bracket
        // lands on the same verb rather than on nothing. Shown as `esc`.
        keys: &[Key::Esc, Key::Ctrl(']'), Key::Ctrl('5')],
        verb: Verb::Cancel,
        show: "esc",
        hint: |c| if c.editor_dirty { "discard" } else { "close" },
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 20,
    },
    Binding {
        // The body in the user's own editor (T-181, 2026-09-03: "vim editing
        // in notes / description"). `$VISUAL`, then `$EDITOR`, then `vi` —
        // git's ladder — and the hint names the program that will open, so
        // the footer reads `^g nvim`. On a note the text that comes back is
        // SAVED at once: leaving the editor is the commit, as it is for a
        // commit message, and a `^s` owed afterwards would be the one step
        // every `$EDITOR` integration the user knows does not ask for.
        // Composing, the body comes back into the draft and `^s` still
        // mints. `^g` is Claude Code's own key for "open in external
        // editor", so the finger already knows it, and it is a ctrl-letter,
        // which is the only floor atom a text field cannot swallow. Inert
        // where no editor word is set (every test app).
        keys: &[Key::Ctrl('g')],
        verb: Verb::EditorExternal,
        show: "^g",
        hint: |c| c.editor_word,
        avail: |c| c.editing && !c.editor_word.is_empty(),
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 22,
    },
    Binding {
        keys: &[Key::Ctrl('t')],
        verb: Verb::TagPrefix,
        show: "^t",
        hint: |_| "tags",
        avail: |c| c.editing && c.editor_composing,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: true,
        prio: 25,
    },
    Binding {
        // The one-line field's `^p` (T-434) in the bigger room: the same
        // toggle, composing or asking, spelled on the context row beside
        // the pick it sits with. Gated on the same `plan_able`.
        keys: &[Key::Ctrl('p')],
        verb: Verb::PlanMode,
        show: "^p",
        hint: |c| if c.plan_armed { "plan mode off" } else { "plan mode" },
        avail: |c| c.editing && (c.editor_composing || c.editor_asking) && c.plan_able,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 26,
    },
    Binding {
        // The one-line field's `^r` (T-443) in the bigger room, plus an
        // unstarted ticket's note editor (T-1535), mirroring `shift+tab`.
        keys: &[Key::Ctrl('r')],
        verb: Verb::TierNext,
        show: "^r",
        hint: |_| "agent/tier",
        avail: editor_tier_avail,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 27,
    },
    Binding {
        // The room's `^r` the other way round (T-1242); `^S`'s clause.
        keys: &[Key::Ctrl('R')],
        verb: Verb::TierPrev,
        show: "^R",
        hint: |_| "tier back",
        avail: |c| editor_tier_avail(c) && c.rich_keys,
        class: Class::Plain,
        group: Group::Sessions,
        mutates: false,
        prio: 0,
    },
    Binding {
        // Composing, the pick rides with the draft; on a ticket that exists
        // it is set on the daemon at once (`SetWorkspace`), and only while
        // nothing has locked it — the choice closes the moment a session or
        // a worktree exists, the same rule `set_workspace` refuses by. The
        // same `workspace_open` now carries the key on the board and the
        // ticket page (T-309); here it stays SILENT in the edge (author
        // 2026-09-04): the key is spelled on the context row beside the
        // pick it cycles (`editor::context_line`), the way the one-line
        // composer's card spells it, so the bottom edge said it a second
        // time. Bound, not hinted — the `c` precedent on the ticket page.
        // In the ask room (T-380) it is the field's own toggle, now /
        // queued, spelled on the same context row, and offered exactly
        // where the one-line field offers it — never by the ticket's
        // workspace being open, which is another verb's reason. The editor
        // walks no notes (T-1139, author: "don't allow to move between
        // notes while writing"): `tab` and `shift+tab` walk them in the
        // reader, so T-1113's walk back on this key is gone.
        keys: &[Key::BackTab],
        verb: Verb::CycleWorkspace,
        show: "shift+tab",
        hint: |_| "",
        avail: |c| {
            c.editing
                && !c.editor_crown_doc
                && if c.editor_asking {
                    c.ask_queueable
                } else {
                    c.editor_composing || c.workspace_open
                }
        },
        class: Class::Plain,
        group: Group::Worktree,
        mutates: true,
        prio: 0,
    },
    Binding {
        // In the title, Enter is the way down to the body (a title is one
        // line); in the body it is a newline, and says nothing — every
        // editor the user has ever used already taught it.
        keys: &[Key::Enter],
        verb: Verb::EditorNewline,
        show: "enter",
        hint: |c| if c.editor_body { "" } else { "to body" },
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 35,
    },
    Binding {
        // Shift+Enter is the SAME newline (2026-09-03, user request). The
        // editor is a body, and every chat-shaped box the user types into —
        // an agent's own included — has taught the finger that Shift+Enter
        // breaks a line; here it briefly meant "save + ask agent" while
        // composing, and the press that wanted a blank line minted a ticket
        // and started an agent. That sentence still has its board home a
        // press after `^s` (an empty seat's Shift+Enter asks the title), so
        // nothing is lost and the atom stays on one idea. Gated on
        // distinct Enter support like every ShiftEnter binding; otherwise the
        // key ARRIVES as `Enter`, which is the same verb — the one place the
        // degradation is exact. Unhinted: `enter` beside it already says it.
        keys: &[Key::ShiftEnter],
        verb: Verb::EditorNewline,
        show: "shift+enter",
        hint: |_| "",
        avail: |c| c.editing && c.shift_enter(),
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Up, Key::Down],
        verb: Verb::EditorDown,
        show: "↑↓",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::PageUp, Key::PageDown],
        verb: Verb::PageDown,
        show: "pgup pgdn",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Left],
        verb: Verb::EditLeft,
        show: "←",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Right],
        verb: Verb::EditRight,
        show: "→",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Home, Key::Ctrl('a')],
        verb: Verb::EditHome,
        show: "^A",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::End, Key::Ctrl('e')],
        verb: Verb::EditEnd,
        show: "^E",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Navigate,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Backspace],
        verb: Verb::EditBackspace,
        show: "backspace",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Delete],
        verb: Verb::EditDelete,
        show: "delete",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('w'), Key::Ctrl('h')],
        verb: Verb::EditDeleteWord,
        show: "^W",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
    Binding {
        keys: &[Key::Ctrl('u')],
        verb: Verb::EditKillToStart,
        show: "^U",
        hint: |_| "",
        avail: |c| c.editing,
        class: Class::Plain,
        group: Group::Ticket,
        mutates: false,
        prio: 0,
    },
];

/// Every binding declared directly in `scope` (not its parent).
pub fn bindings(scope: Scope) -> &'static [Binding] {
    match scope {
        Scope::Global => GLOBAL,
        Scope::Board => BOARD,
        Scope::Ticket => TICKET,
        Scope::Diff => DIFF,
        Scope::DiffView => DIFF_VIEW,
        Scope::Duplicate => DUPLICATE,
        Scope::DeleteChord => DELETE,
        Scope::ArchiveChord => ARCHIVE,
        Scope::SnoozeChord => SNOOZE,
        Scope::AsideChord => ASIDE,
        Scope::MergeChord => MERGE_CHORD,
        Scope::TagChord => TAG,
        Scope::Move => MOVE,
        Scope::Menu => MENU,
        Scope::Drawer => DRAWER,
        Scope::Archived => ARCHIVED,
        Scope::Theme => THEME,
        // The same three shapes: a list dialog's keys are the list's, and
        // which list Enter is choosing in is the mode's to know, not the
        // keymap's.
        Scope::Sections => SECTIONS,
        Scope::Settings => SETTING_ROWS,
        Scope::Prompts => SETTINGS,
        Scope::Sharing => SHARING,
        Scope::Remote => REMOTE,
        Scope::RemoteField => REMOTE_FIELD,
        Scope::Tiers => TIERS,
        Scope::TierEdit => TIER_EDIT,
        Scope::Helpers | Scope::HelperEdit => HELPERS,
        Scope::Boards => BOARDS,
        Scope::Import => IMPORT,
        Scope::Cost => COST,
        Scope::Warnings => WARNINGS,
        Scope::Usage => USAGE,
        Scope::Brief => BRIEF,
        Scope::SharedFolder => SHARED_FOLDER,
        Scope::SleepConfirm => SLEEP_CONFIRM,
        Scope::CrownOffer => CROWN_OFFER,
        Scope::CrownPlaybook => CROWN_PLAYBOOK,
        Scope::Releases => RELEASES,
        Scope::Links => LINKS,
        Scope::PageList => PAGE_LIST,
        Scope::Summary => SUMMARY,
        Scope::Reader => READER,
        Scope::Link => LINK,
        Scope::PullRequests => PULL_REQUESTS,
        Scope::ColumnSettings => COLUMN,
        Scope::Header => HEADER,
        Scope::Search => SEARCH,
        Scope::Input => INPUT,
        Scope::Editor => EDITOR,
        Scope::Tour => TOUR,
        Scope::Setup => SETUP,
        Scope::Arcade => ARCADE,
        Scope::Answer => ANSWER,
        Scope::Clarify => CLARIFY,
        Scope::AnswerNote => ANSWER_NOTE,
        Scope::Change => CHANGE,
    }
}

/// `scope` then its parent chain.
pub fn chain(scope: Scope) -> Vec<Scope> {
    let mut out = vec![scope];
    let mut s = scope;
    while let Some(p) = s.parent() {
        out.push(p);
        s = p;
    }
    out
}

/// The one path from a keypress to an action. Returns `None` when the key is
/// unbound here OR bound but unavailable — an unavailable key does nothing,
/// exactly as its absent hint promises.
pub fn resolve(scope: Scope, key: Key, ctx: &Ctx) -> Option<Verb> {
    for s in chain(scope) {
        for b in bindings(s) {
            if b.keys.contains(&key) && b.live(ctx) {
                return Some(directional(b.verb_for(ctx), key));
            }
        }
    }
    None
}

/// The key a click on `b`'s hint presses (T-716): its first atom, when every
/// atom it lists does the same thing. A hint that spells several moves at
/// once (`hjkl move`, `{ } page`) names no one key, so a click on it presses
/// nothing rather than guessing a direction.
pub fn click_key(b: &Binding) -> Option<Key> {
    let first = *b.keys.first()?;
    let verb = directional(b.verb, first);
    b.keys.iter().all(|k| directional(b.verb, *k) == verb).then_some(first)
}

/// Multi-key bindings whose verb depends on which atom arrived. Keeping this
/// here (rather than in the handler) means the table stays the whole truth.
fn directional(verb: Verb, key: Key) -> Verb {
    match (verb, key) {
        (Verb::CursorLeft | Verb::CursorRight | Verb::CursorUp | Verb::CursorDown, k) => match k {
            Key::Char('h') | Key::Left => Verb::CursorLeft,
            Key::Char('l') | Key::Right => Verb::CursorRight,
            Key::Char('k') | Key::Up | Key::Ctrl('p') => Verb::CursorUp,
            _ => Verb::CursorDown,
        },
        (Verb::TagLeft | Verb::TagRight | Verb::TagUp | Verb::TagDown, k) => match k {
            Key::Char('h') | Key::Left => Verb::TagLeft,
            Key::Char('l') | Key::Right => Verb::TagRight,
            Key::Char('k') | Key::Up => Verb::TagUp,
            _ => Verb::TagDown,
        },
        // One binding, two spellings of every direction: the shifted letter
        // every terminal can send, and the Alt atom the ones that can send it
        // do (`alt_is_admitted_only_for_a_nudge`).
        (Verb::TagCarryLeft | Verb::TagCarryRight | Verb::TagCarryUp | Verb::TagCarryDown, k) => {
            match k {
                Key::Char('H') | Key::AltLeft => Verb::TagCarryLeft,
                Key::Char('L') | Key::AltRight => Verb::TagCarryRight,
                Key::Char('K') | Key::AltUp => Verb::TagCarryUp,
                _ => Verb::TagCarryDown,
            }
        }
        (Verb::TagColor, Key::BackTab) => Verb::TagColorBack,
        (Verb::PromptPrev, Key::Char('l') | Key::Right) => Verb::PromptNext,
        (Verb::ScrollDown, Key::Char('k') | Key::Up) => Verb::ScrollUp,
        (Verb::EditorDown, Key::Up) => Verb::EditorUp,
        // The displayed paging pair uses quarter pages; physical page keys
        // retain full pages, including inside the editor (T-318).
        (Verb::PageDown, Key::Char('}')) => Verb::HalfPageDown,
        (Verb::PageDown, Key::Char('{')) => Verb::HalfPageUp,
        (Verb::PageDown, Key::PageUp) => Verb::PageUp,
        (Verb::ColumnEndDown, Key::Char('{')) => Verb::ColumnEndUp,
        (Verb::LinkNext, Key::Ctrl('p') | Key::Char('N')) => Verb::LinkPrev,
        (Verb::NextFile, Key::Char('N')) => Verb::PrevFile,
        (Verb::NextNote, Key::Char('{')) => Verb::PrevNote,
        (v, _) => v,
    }
}

/// The cursor card's own dialogs on the board's footer (T-1132): `^k`,
/// `^h` and `^j` are overlay-only, and the footer names one exactly while
/// the ticket has what it opens — links in its notes, a pull request, a
/// summary — at the priority given here, after the ticket page, in every
/// hint's own look (`chrome::footer_spans`).
pub fn ticket_fact(b: &Binding, ctx: &Ctx) -> Option<u8> {
    match b.verb {
        Verb::Links if ctx.ticket_note_links => Some(21),
        Verb::PullRequests if ctx.has_prs => Some(22),
        Verb::Summary if ctx.ticket_summarised => Some(23),
        _ => None,
    }
}

/// What the board's footer leaves to `?` (T-1132, author: "it's all over
/// the place"): `u`, whose word rides the row above beside the card it
/// would bring back; `m`, whose stage the card's merge row already says
/// (author, of `m ask the agent to rebase`: hide it, as `t`); and — while
/// the cursor is on a card, whose own keys want the cells — `o` and `r`.
/// A header and an empty board keep those two.
fn board_drops(b: &Binding, ctx: &Ctx) -> bool {
    match b.verb {
        Verb::Undo | Verb::Merge => true,
        Verb::TicketScreen => ctx.enter_ticket_page || ctx.content_only,
        Verb::OpenTicket | Verb::Rename => ctx.has_ticket,
        _ => false,
    }
}

/// The available bindings of a scope chain, most footer-worthy first. Bindings
/// with `prio == 0` are overlay-only and never appear here, save the board's
/// `ticket_fact`s; the board's `board_drops` never do.
pub fn footer_items(scope: Scope, ctx: &Ctx) -> Vec<&'static Binding> {
    let mut out: Vec<(u8, &'static Binding)> = Vec::new();
    // Board is no scope's parent, so its own keys are the board's footer.
    let board = scope == Scope::Board;
    for s in chain(scope) {
        for b in bindings(s) {
            let prio = if board && b.verb == Verb::DeletePrefix && ctx.crown_card {
                // Hinted, where a ticket's is not (T-2079): the card has no
                // page to find the key on.
                12
            } else if board && b.prio == 0 {
                ticket_fact(b, ctx).unwrap_or(0)
            } else if scope == Scope::Ticket && ctx.page_forced && b.verb == Verb::NoteEdit {
                // Beside the list, or the edge would drop it (T-2180).
                8
            } else if scope == Scope::Ticket
                && ctx.page_forced
                && (matches!(b.verb, Verb::SendQueuedAsk | Verb::TakeBackAsk)
                    || b.verb == Verb::Prompt && ctx.ticket_unsent)
            {
                // Words of the person's still owed to the agent lead, as
                // they do beside the rail.
                6
            } else if scope == Scope::Ticket
                && ctx.page_forced
                && !ctx.sel_note
                && b.verb == Verb::Act
            {
                // And the way into the agent, before the scroll keys; a
                // starter's Enter before its `n edit first`.
                if ctx.sel_crown_ghost {
                    7
                } else {
                    9
                }
            } else if scope == Scope::Ticket && ctx.page_forced && b.keys.contains(&Key::Up) {
                // On the conversation's heading, in `tab`'s place.
                0
            } else if b.verb == Verb::HistoryPrev && ctx.crown_examples {
                5
            } else if scope == Scope::Ticket && ctx.sel_note {
                // Keep the note actions together at 80 columns, even with
                // undo, links or a queued prompt. Only artifacts need n.
                match b.verb {
                    Verb::CursorDown => 7,
                    Verb::Act | Verb::DeletePrefix => 8,
                    Verb::NoteEdit | Verb::EditorExternal => 9,
                    _ => b.prio,
                }
            } else {
                b.prio
            };
            if prio > 0
                && b.hinted(ctx)
                && !(b.hint)(ctx).is_empty()
                && (b.verb != Verb::AddColumn || ctx.col_header)
                && !(board && board_drops(b, ctx))
            {
                out.push((prio, b));
            }
        }
    }
    out.sort_by_key(|(p, _)| *p);
    out.into_iter().map(|(_, b)| b).collect()
}

/// The footer's two clusters: what this screen does (left, in priority
/// order) and the app-level keys (right — `Group::App`: `esc menu`,
/// `? keys`). The right cluster is reserved first and never crowded out,
/// because it is how everything else is found; a dialog's frame carries its
/// own left cluster and leaves the right one to the footer under it.
pub fn footer_split(scope: Scope, ctx: &Ctx) -> (Vec<&'static Binding>, Vec<&'static Binding>) {
    footer_items(scope, ctx).into_iter().partition(|b| b.group != Group::App)
}

/// A dialog frame's keys, fitted to `budget` cells: the left cluster, the
/// scope's own keys kept first and the ones it inherits from a parent in the
/// room left, and what is kept in priority order (T-1012: an inherited
/// `u undo archive` once pushed the tier page's `i type a name` off its
/// edge). When all fit, this is the left cluster as it is.
pub fn frame_keys(scope: Scope, ctx: &Ctx, budget: usize) -> Vec<&'static Binding> {
    let (all, _) = footer_split(scope, ctx);
    let mine = |b: &Binding| bindings(scope).iter().any(|x| std::ptr::eq(x, b));
    let width = |b: &Binding| ctx.spell(b.show).chars().count() + 1 + (b.hint)(ctx).chars().count();
    let mut keep = vec![false; all.len()];
    let mut used = 0usize;
    for own in [true, false] {
        for (i, b) in all.iter().enumerate() {
            if mine(b) != own {
                continue;
            }
            let add = if used == 0 { width(b) } else { width(b) + 3 };
            if used + add <= budget {
                used += add;
                keep[i] = true;
            }
        }
    }
    all.into_iter().zip(keep).filter_map(|(b, k)| k.then_some(b)).collect()
}

/// The ticket page's shorter notice offer when the reclamation reason
/// and the branch name also have to fit.
pub const SHORT_NOTICE: &str = "message agent";

/// From either checkout view, these presses return to a card and open
/// its branch. Only the first press belongs to the diff screen.
pub const CHECKOUT_REVIEW: [(&str, &str); 3] =
    [("q", " back ∙ "), ("space", " on its card ∙ "), ("v", " branch diff")];

/// The help overlay dismisses on any key. Name the conventional one.
pub const HELP_CLOSE: (&str, &str) = ("esc", "close");

/// The footer line for this scope and state, filled to `width`: the left
/// cluster in priority order up to the first key that does not fit (T-1132:
/// a shorter key after it never takes the gap, so the row is always the
/// top of the list), then the right cluster. `? keys` closes the line wherever `?` resolves — and only there:
/// inside a text field or a chord tail `?` is text or a cancel, and a hint
/// that names a key must be a key that works.
pub fn footer(scope: Scope, ctx: &Ctx, width: usize) -> String {
    const SEP: &str = " ∙ ";
    let (own, app) = footer_split(scope, ctx);
    let word = |b: &Binding| format!("{} {}", ctx.spell(b.show), (b.hint)(ctx));
    let right = app.iter().map(|b| word(b)).collect::<Vec<_>>().join(SEP);
    let reserved = if right.is_empty() { 0 } else { right.chars().count() + 3 };
    let budget = width.saturating_sub(reserved);
    let mut line = String::new();
    for b in own {
        let item = word(b);
        let add = if line.is_empty() { item.chars().count() } else { item.chars().count() + 3 };
        if line.chars().count() + add > budget {
            break;
        }
        if !line.is_empty() {
            line.push_str(SEP);
        }
        line.push_str(&item);
    }
    match (line.is_empty(), right.is_empty()) {
        (true, _) => right,
        (false, true) => line,
        (false, false) => format!("{line}{SEP}{right}"),
    }
}

/// One binding's spelling and word, for the places that name a single key in
/// running text (an empty column's nudge, the ticket screen's branch line).
/// Returns `None` when the verb does not apply here — the caller then says
/// nothing rather than naming a key that would do nothing.
pub fn hint_for(scope: Scope, verb: Verb, ctx: &Ctx) -> Option<(&'static str, &'static str)> {
    binding_for(scope, verb, ctx).map(|b| (ctx.spell(b.show), (b.hint)(ctx)))
}

/// The binding behind `hint_for`, for a surface that spells several keys
/// through one span builder (the ticket rail's trailer rows). Same rule:
/// `None` when the verb does not apply here or has nothing to say.
pub fn binding_for(scope: Scope, verb: Verb, ctx: &Ctx) -> Option<&'static Binding> {
    for s in chain(scope) {
        for b in bindings(s) {
            if b.verb_for(ctx) == verb && b.hinted(ctx) {
                if (b.hint)(ctx).is_empty() {
                    return None;
                }
                return Some(b);
            }
        }
    }
    None
}

/// Everything available right now, grouped for the `?` overlay. Unlike the
/// footer this includes `prio == 0` bindings — the overlay is the complete
/// answer, which is the whole reason it exists.
pub fn overlay(scope: Scope, ctx: &Ctx) -> Vec<(Group, Vec<(&'static str, &'static str)>)> {
    let mut out: Vec<(Group, Vec<(&'static str, &'static str)>)> = Vec::new();
    for g in Group::ALL {
        let mut rows: Vec<(&'static str, &'static str)> = Vec::new();
        for s in chain(scope) {
            for b in bindings(s) {
                if b.group != g || !b.hinted(ctx) {
                    continue;
                }
                let hint = (b.hint)(ctx);
                if hint.is_empty() {
                    continue;
                }
                let hint = if scope == Scope::Board && b.verb == Verb::OpenDiff {
                    "checkout diff"
                } else {
                    hint
                };
                rows.push((ctx.spell(b.show), hint));
            }
        }
        if !rows.is_empty() {
            out.push((g, rows));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcade_keys_are_local_and_do_not_replace_board_navigation() {
        let ctx = Ctx { has_ticket: true, ..Default::default() };
        // T-870: nothing on the board opens the snake; it comes on its own.
        assert_eq!(resolve(Scope::Board, Key::Ctrl('g'), &ctx), None);
        assert!(!MENU_ITEMS.iter().any(|i| i.verb == Verb::GameTake));
        assert_eq!(resolve(Scope::Board, Key::Char('g'), &ctx), Some(Verb::First));
        assert_eq!(resolve(Scope::Board, Key::Char('G'), &ctx), Some(Verb::Last));
        assert_eq!(Scope::Arcade.parent(), None);
        for key in [
            Key::Char('c'),
            Key::Char('d'),
            Key::Char('o'),
            Key::Char('>'),
            Key::Enter,
            Key::Ctrl('o'),
        ] {
            assert_eq!(resolve(Scope::Arcade, key, &ctx), None);
        }
        assert!(bindings(Scope::Arcade).iter().all(|b| !b.mutates));
        // While the cpu plays, the steering keys are nobody's: `^g` takes
        // the snake, and only then do they steer and `space` pause.
        assert_eq!(resolve(Scope::Arcade, Key::Ctrl('g'), &ctx), Some(Verb::GameTake));
        assert_eq!(hint_for(Scope::Arcade, Verb::GameTake, &ctx), Some(("^g", "you play")));
        assert_eq!(resolve(Scope::Arcade, Key::Left, &ctx), None);
        assert_eq!(resolve(Scope::Arcade, Key::Space, &ctx), None);
        let human = Ctx { game_human: true, ..ctx.clone() };
        assert_eq!(hint_for(Scope::Arcade, Verb::GameTake, &human), Some(("^g", "cpu plays")));
        assert_eq!(resolve(Scope::Arcade, Key::Left, &human), Some(Verb::CursorLeft));
        assert_eq!(resolve(Scope::Arcade, Key::Up, &human), Some(Verb::CursorUp));
        assert_eq!(resolve(Scope::Arcade, Key::Space, &human), Some(Verb::GamePause));
        assert_eq!(resolve(Scope::Arcade, Key::Esc, &ctx), Some(Verb::Back));
        assert_eq!(hint_for(Scope::Arcade, Verb::Back, &ctx), Some(("esc", "stop")));
        assert_eq!(SettingsSection::for_verb(Verb::IdleSnake), SettingsSection::Behaviour);
        assert_eq!(pref_key(Verb::IdleSnake), Some(PrefKey::IdleSnake));
    }

    /// On the board and ticket page, `c` follows the copy cycle when the
    /// list is empty and toggles a live ticket while the list has entries.
    #[test]
    fn c_copies_and_names_what_it_copies() {
        for scope in [Scope::Board, Scope::Ticket] {
            let mut ctx = Ctx { has_ticket: true, ..Ctx::default() };
            assert_eq!(resolve(scope, Key::Char('c'), &ctx), Some(Verb::CopyTicket));
            for (step, word) in [(0, "copy id"), (1, "copy title"), (2, "copy id + title")] {
                ctx.copy_step = step;
                assert_eq!(hint_for(scope, Verb::CopyTicket, &ctx), Some(("c", word)));
            }

            ctx.collected = 1;
            assert_eq!(resolve(scope, Key::Char('c'), &ctx), Some(Verb::CollectTicket));
            assert_eq!(resolve(scope, Key::Char('C'), &ctx), Some(Verb::CollectTicket));
            assert_eq!(hint_for(scope, Verb::CopyTicket, &ctx), None);
            assert_eq!(hint_for(scope, Verb::CollectTicket, &ctx), Some(("c", "collect")));

            ctx.ticket_archived = true;
            assert_eq!(resolve(scope, Key::Char('c'), &ctx), Some(Verb::CopyTicket));
            assert_eq!(resolve(scope, Key::Char('C'), &ctx), None);
        }
    }

    /// T-406: mesimon runs more than one provider, so no hint names one.
    /// Every seat word is `agent`, whichever provider is seated or default,
    /// and the Settings `Provider:` row is the one place a name is spelled.
    #[test]
    fn agent_hints_never_name_a_provider() {
        for provider in [AgentProvider::Codex, AgentProvider::ClaudeCode] {
            let mut ctx = Ctx {
                agent_provider: provider,
                has_ticket: true,
                rich_keys: true,
                ..Ctx::default()
            };
            assert_eq!(
                hint_for(Scope::Board, Verb::Prompt, &ctx),
                Some(("shift+enter", "start + ask agent"))
            );
            ctx.ticket_has_agent = true;
            ctx.ticket_promptable = true;
            assert_eq!(
                hint_for(Scope::Board, Verb::Prompt, &ctx),
                Some(("shift+enter", "ask agent"))
            );
        }
        // The provider is spelled where a tier is: the Default tier row's
        // detail (T-443, the `Provider:` row's successor).
        let ctx = Ctx {
            settings_section: SettingsSection::Agents,
            tier_default: "claude".into(),
            tier_default_summary: "Claude Code ∙ default".into(),
            ..Ctx::default()
        };
        let row = settings_items(&ctx).into_iter().find(|r| r.verb == Verb::DefaultTier).unwrap();
        assert_eq!((row.label)(&ctx), "Default tier");
        assert_eq!(value(Verb::DefaultTier, &ctx), Some(Value::Word("claude".into())));
        assert!((row.detail)(&ctx).contains("Claude Code"));
    }

    /// The agent-prompt list (T-353): three rows, one per sentence mesimon
    /// types into an agent's box, each saying whose words stand there and
    /// what they say. The door is in Agents, and it counts.
    #[test]
    fn the_prompt_list_says_whose_words_and_what_they_say() {
        use crate::prompts::AgentPrompt;
        let mut ctx = Ctx { settings_section: SettingsSection::Agents, ..Default::default() };
        let door = settings_items(&ctx).into_iter().find(|m| m.verb == Verb::AgentPrompts).unwrap();
        assert_eq!((door.label)(&ctx), "Agent prompts");
        assert_eq!(value(door.verb, &ctx), Some(Value::Door("mesimon's words".into())));
        assert_eq!(SettingsSection::for_verb(Verb::AgentPrompts), SettingsSection::Agents);

        let rows = prompt_items(&ctx);
        assert_eq!(
            rows.iter().filter_map(|m| prompt_of(m.verb)).collect::<Vec<_>>(),
            AgentPrompt::ALL,
            "the list and the enum are one order"
        );
        assert_eq!((rows[0].label)(&ctx), "Rebase ask: mesimon's words");
        let detail = (rows[0].detail)(&ctx);
        assert!(detail.starts_with("when the base branch moved past this one"), "{detail}");
        assert!(detail.contains("{branch}"), "the row shows the sentence as written: {detail}");

        // One rewritten: that row and the door both say so, and the other
        // two still stand on mesimon's words.
        ctx.prompts.set(AgentPrompt::Merged, Some("done, {branch} is in".into()));
        assert_eq!(value(door.verb, &ctx), Some(Value::Door("1 of 8 yours".into())));
        let rows = prompt_items(&ctx);
        assert_eq!((rows[1].label)(&ctx), "Merged notice: your words");
        assert!((rows[1].detail)(&ctx).ends_with("done, {branch} is in"));
        assert_eq!((rows[3].label)(&ctx), "Note nudge: mesimon's words");

        // Open as a field, the detail teaches the placeholders instead.
        ctx.prompt_editing = true;
        assert_eq!(
            (rows[0].detail)(&ctx),
            "{branch} {base} get filled in ∙ empty it for mesimon's words"
        );

        // Its scope is the list dialogs' three keys, and q pops it.
        assert_eq!(resolve(Scope::Prompts, Key::Enter, &ctx), Some(Verb::Act));
        assert_eq!(resolve(Scope::Prompts, Key::Esc, &ctx), Some(Verb::Back));
        assert_eq!(resolve(Scope::Prompts, Key::Char('q'), &ctx), Some(Verb::Back));
        assert_eq!(Scope::Prompts.word(), "PROMPTS");
    }

    /// `Scope::ALL` is what every validator below walks, so a scope missing
    /// from it is validated by nothing. The match is exhaustive: adding a
    /// variant fails to compile here, and the length check then fails until
    /// `ALL` names it too.
    #[test]
    fn pending_move_only_binds_confirmation_and_cancellation() {
        let ctx = Ctx::default();
        for key in [Key::Char('>'), Key::Char('<')] {
            assert_eq!(resolve(Scope::Move, key, &ctx), Some(Verb::Grab));
        }
        for key in [
            Key::Enter,
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Char('1'),
            Key::Char('j'),
            Key::Char('?'),
            Key::Ctrl('c'),
        ] {
            assert_eq!(resolve(Scope::Move, key, &ctx), None);
        }
        assert_eq!(hint_for(Scope::Move, Verb::Grab, &ctx), Some(("> <", "repeat to move")));
        assert_eq!(Scope::Move.parent(), None);
    }

    /// T-1139: the note reader's keys. Enter edits (or opens the selected
    /// link) and `w` toggles always; the motions are live only where they
    /// have somewhere to go, and `hl` only once the wrap is off and a line
    /// runs past the window. `{ }` walk the notes, `tab` the links.
    #[test]
    fn the_reader_reads_and_enter_edits() {
        let bare = Ctx::default();
        assert_eq!(resolve(Scope::Reader, Key::Enter, &bare), Some(Verb::NoteEdit));
        assert_eq!(resolve(Scope::Reader, Key::Char('w'), &bare), Some(Verb::ReaderWrap));
        assert_eq!(resolve(Scope::Reader, Key::Esc, &bare), Some(Verb::Back));
        assert_eq!(resolve(Scope::Reader, Key::Char('?'), &bare), Some(Verb::Help));
        for k in [Key::Char('j'), Key::Char('}'), Key::Char('l'), Key::Tab, Key::BackTab] {
            assert_eq!(resolve(Scope::Reader, k, &bare), None, "{k}");
        }
        let long = Ctx { reader_scrolls: true, ..Default::default() };
        assert_eq!(resolve(Scope::Reader, Key::Char('j'), &long), Some(Verb::ScrollDown));
        assert_eq!(resolve(Scope::Reader, Key::Up, &long), Some(Verb::ScrollUp));
        assert_eq!(resolve(Scope::Reader, Key::PageDown, &long), Some(Verb::PageDown));
        assert_eq!(resolve(Scope::Reader, Key::PageUp, &long), Some(Verb::PageUp));
        assert_eq!(resolve(Scope::Reader, Key::Char('}'), &long), None, "{{ }} are the notes'");
        let wide = Ctx { reader_unwrapped: true, reader_sideways: true, ..Default::default() };
        assert_eq!(resolve(Scope::Reader, Key::Char('h'), &wide), Some(Verb::CursorLeft));
        assert_eq!(resolve(Scope::Reader, Key::Right, &wide), Some(Verb::CursorRight));
        assert_eq!(hint_for(Scope::Reader, Verb::ReaderWrap, &wide), Some(("w", "wrap")));
        assert_eq!(hint_for(Scope::Reader, Verb::ReaderWrap, &bare), Some(("w", "unwrap")));
        let ring = Ctx { editor_cycles: true, ..Default::default() };
        assert_eq!(resolve(Scope::Reader, Key::Char('}'), &ring), Some(Verb::NextNote));
        assert_eq!(resolve(Scope::Reader, Key::Char('{'), &ring), Some(Verb::PrevNote));
        assert_eq!(resolve(Scope::Reader, Key::Ctrl('n'), &ring), Some(Verb::LinkNext));
        assert_eq!(hint_for(Scope::Reader, Verb::LinkNext, &ring), Some(("^n", "next note")));
        let linked = Ctx { reader_links: true, ..Default::default() };
        assert_eq!(resolve(Scope::Reader, Key::Ctrl('n'), &linked), Some(Verb::LinkNext));
        assert_eq!(resolve(Scope::Reader, Key::Ctrl('p'), &linked), Some(Verb::LinkPrev));
        assert_eq!(resolve(Scope::Reader, Key::Tab, &linked), None, "tab is free (T-1192)");
        // A raised hand's reader goes back on it (T-1786).
        let hand = Ctx { reader_hand: true, ..linked.clone() };
        assert_eq!(resolve(Scope::Reader, Key::Tab, &hand), Some(Verb::Back));
        assert_eq!(resolve(Scope::Reader, Key::Enter, &hand), None, "nothing to edit");
        assert_eq!(hint_for(Scope::Reader, Verb::NoteEdit, &linked), Some(("enter", "edit")));
    }

    #[test]
    fn scope_list_is_complete() {
        fn index(s: Scope) -> usize {
            match s {
                Scope::Global => 0,
                Scope::Board => 1,
                Scope::Ticket => 2,
                Scope::Diff => 3,
                Scope::DiffView => 4,
                Scope::DeleteChord => 5,
                Scope::ArchiveChord => 6,
                Scope::SnoozeChord => 7,
                Scope::TagChord => 8,
                Scope::Move => 9,
                Scope::Menu => 10,
                Scope::Drawer => 11,
                Scope::Archived => 12,
                Scope::Theme => 13,
                Scope::Settings => 14,
                Scope::Sections => 15,
                Scope::Prompts => 16,
                Scope::Brief => 17,
                Scope::Releases => 18,
                Scope::Links => 19,
                Scope::ColumnSettings => 20,
                Scope::Header => 21,
                Scope::Input => 22,
                Scope::Editor => 23,
                Scope::Duplicate => 24,
                Scope::Search => 25,
                Scope::Sharing => 26,
                Scope::MergeChord => 27,
                Scope::Tiers => 28,
                Scope::TierEdit => 29,
                Scope::Usage => 30,
                Scope::Summary => 31,
                Scope::PullRequests => 32,
                Scope::Tour => 33,
                Scope::Setup => 34,
                Scope::Arcade => 35,
                Scope::Boards => 36,
                Scope::Reader => 37,
                Scope::Link => 38,
                Scope::CrownOffer => 39,
                Scope::CrownPlaybook => 40,
                Scope::Import => 41,
                Scope::Answer => 42,
                Scope::Clarify => 43,
                Scope::AnswerNote => 44,
                Scope::Change => 45,
                Scope::Cost => 46,
                Scope::Helpers => 47,
                Scope::HelperEdit => 48,
                Scope::AsideChord => 49,
                Scope::Remote => 50,
                Scope::RemoteField => 51,
                Scope::SharedFolder => 52,
                Scope::SleepConfirm => 53,
                Scope::PageList => 54,
                Scope::Warnings => 55,
            }
        }
        for (i, s) in Scope::ALL.iter().enumerate() {
            assert_eq!(index(*s), i, "{s:?} is out of place in Scope::ALL");
        }
        let highest = Scope::ALL.iter().map(|s| index(*s)).max().unwrap_or(0);
        assert_eq!(Scope::ALL.len(), highest + 1);
    }

    #[test]
    fn duplicate_is_a_board_card_help_key_with_a_private_dialog() {
        let ctx = Ctx { has_ticket: true, ..Default::default() };
        let y = Key::Char('y');
        assert_eq!(resolve(Scope::Board, y, &ctx), Some(Verb::Duplicate));
        assert!(!footer_items(Scope::Board, &ctx).iter().any(|b| b.verb == Verb::Duplicate));
        let offered = |c: &Ctx| {
            overlay(Scope::Board, c)
                .iter()
                .any(|(_, rows)| rows.contains(&("y", "duplicate ticket")))
        };
        assert!(offered(&ctx));
        for c in [
            Ctx::default(),
            Ctx { col_header: true, ..ctx.clone() },
            Ctx { ticket_archived: true, ..ctx.clone() },
            Ctx { team_viewer: true, ..ctx.clone() },
        ] {
            assert_eq!(resolve(Scope::Board, y, &c), None);
            assert!(!offered(&c));
        }
        assert_eq!(resolve(Scope::Ticket, y, &ctx), None);
        assert_eq!(Scope::Duplicate.parent(), None);
        assert_eq!(resolve(Scope::Duplicate, y, &ctx), None);
        assert_eq!(resolve(Scope::Duplicate, Key::Space, &ctx), None);
        let check = Ctx { duplicate_checkbox: true, ..ctx };
        let keys = frame_keys(Scope::Duplicate, &check, 50);
        assert_eq!(keys.iter().map(|b| b.show).collect::<Vec<_>>(), ["tab", "space", "enter"]);
        let busy = Ctx { duplicate_copying: true, ..check };
        assert!(footer_items(Scope::Duplicate, &busy).is_empty());
    }

    /// 04 §2.0 rule 3: no key bound in both a scope and any ancestor, and none
    /// bound twice inside one scope. The shipped keymap declares no overrides,
    /// so this is absolute.
    #[test]
    fn no_key_bound_twice_in_a_chain() {
        for scope in Scope::ALL {
            let mut seen: Vec<(Key, Scope)> = Vec::new();
            for s in chain(scope) {
                for b in bindings(s) {
                    for k in b.keys {
                        if let Some((_, other)) = seen.iter().find(|(sk, _)| sk == k) {
                            panic!("{k:?} bound twice reaching {scope:?}: {s:?} and {other:?}");
                        }
                        seen.push((*k, s));
                    }
                }
            }
        }
    }

    /// 04 §2.0 rule 1: every atom is expressible on the legacy floor — the
    /// two exceptions are `Key::ShiftEnter` and the four Alt directions, and
    /// each one is held down by a test of its own below
    /// (`shift_enter_is_inert_without_rich_keys`,
    /// `alt_is_admitted_only_for_a_nudge`).
    #[test]
    fn every_atom_is_on_the_legacy_floor() {
        for scope in Scope::ALL {
            for b in bindings(scope) {
                for k in b.keys {
                    let ok = match k {
                        Key::Char(c) => c.is_ascii_graphic() || *c == ' ',
                        // ctrl+<a-z> plus the two ctrl+] spellings (0x1D
                        // arrives as Ctrl+5 on terminals without kitty).
                        Key::Ctrl(c) => c.is_ascii_lowercase() || *c == ']' || *c == '5',
                        Key::ShiftEnter => false,
                        Key::AltLeft | Key::AltRight | Key::AltUp | Key::AltDown => false,
                        _ => true,
                    };
                    assert!(
                        ok || OFF_FLOOR.contains(k),
                        "{k:?} in {scope:?} is not on the legacy floor"
                    );
                }
            }
        }
    }

    /// The legacy floor's escape clause, made load-bearing: an off-floor atom
    /// is only allowed because it disappears where the terminal cannot spell
    /// it. Without `rich_keys` every ShiftEnter binding must be unavailable —
    /// so the key is inert AND unhinted, and the terminal that reports it as a
    /// plain `Enter` gets exactly the plain `Enter` behaviour.
    #[test]
    fn shift_enter_is_inert_without_rich_keys() {
        ambiguous_atoms_are_inert_without_rich_keys(Key::ShiftEnter);
        let rich = Ctx { composing: true, rich_keys: true, ..Default::default() };
        // And it does resolve where the terminal can spell it.
        assert_eq!(resolve(Scope::Input, Key::ShiftEnter, &rich), Some(Verb::SaveStart));
        // A rename is not a composition: nothing to start.
        let renaming = Ctx { composing: false, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::ShiftEnter, &renaming), None);
    }

    /// The same clause, for the same reason, on the editor's `^S`: a terminal
    /// without the kitty tier sends the bare 0x13 for ctrl+shift+s, which is
    /// `^s` — keep the draft, another verb — so the shifted atom must be
    /// unbound and unhinted there, and the press degrades to exactly the
    /// unshifted key.
    #[test]
    fn ctrl_shift_s_is_inert_without_rich_keys() {
        ambiguous_atoms_are_inert_without_rich_keys(Key::Ctrl('S'));
        let rich =
            Ctx { editing: true, editor_composing: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('S'), &rich), Some(Verb::EditorSaveStart));
        assert_eq!(
            hint_for(Scope::Editor, Verb::EditorSaveStart, &rich),
            Some(("^S", "save + ask agent"))
        );
        // On a note the key follows who is on the ticket: a paned claude is
        // told, an empty seat gets one started ("treat like new"), and a
        // Sleeping claude — neither paned nor an empty seat — leaves it
        // inert, the board's Shift+Enter's rule.
        let paned = Ctx {
            editing: true,
            ticket_has_agent: true,
            ticket_promptable: true,
            rich_keys: true,
            ..Default::default()
        };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('S'), &paned), Some(Verb::EditorSaveStart));
        assert_eq!(
            hint_for(Scope::Editor, Verb::EditorSaveStart, &paned),
            Some(("^S", "save + tell agent"))
        );
        let empty = Ctx { editing: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('S'), &empty), Some(Verb::EditorSaveStart));
        assert_eq!(
            hint_for(Scope::Editor, Verb::EditorSaveStart, &empty),
            Some(("^S", "save + ask agent"))
        );
        let asleep =
            Ctx { editing: true, ticket_has_agent: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('S'), &asleep), None);
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSaveStart, &asleep), None);
        // And the case is the atom: `^s` and `^S` never collapse in the name.
        assert_ne!(Key::Ctrl('s').to_string(), Key::Ctrl('S').to_string());
    }

    /// `^K` is `^k` hardened — the first link with no dialog — and on the
    /// legacy floor the press ARRIVES as `^k`, which opens the dialog: the
    /// same clause as `^S`, the same safe degradation. Both screens.
    #[test]
    fn ctrl_shift_k_is_inert_without_rich_keys() {
        ambiguous_atoms_are_inert_without_rich_keys(Key::Ctrl('K'));
        for scope in [Scope::Board, Scope::Ticket] {
            let rich = Ctx {
                has_ticket: true,
                ticket_linkable: true,
                rich_keys: true,
                ..Default::default()
            };
            assert_eq!(resolve(scope, Key::Ctrl('K'), &rich), Some(Verb::LinkFirst), "{scope:?}");
            assert_eq!(resolve(scope, Key::Ctrl('k'), &rich), Some(Verb::Links), "{scope:?}");
            assert_eq!(hint_for(scope, Verb::LinkFirst, &rich), Some(("^K", "open first link")));
            let legacy = Ctx { rich_keys: false, ..rich.clone() };
            assert_eq!(resolve(scope, Key::Ctrl('k'), &legacy), Some(Verb::Links), "{scope:?}");
            // No note and no transcript, nothing to list: both spellings inert.
            let bare = Ctx { has_ticket: true, rich_keys: true, ..Default::default() };
            assert_eq!(resolve(scope, Key::Ctrl('k'), &bare), None, "{scope:?}");
            assert_eq!(resolve(scope, Key::Ctrl('K'), &bare), None, "{scope:?}");
        }
        // Inside the dialog the key that opened it closes it.
        assert_eq!(resolve(Scope::Links, Key::Ctrl('k'), &Ctx::default()), Some(Verb::Back));
        assert_eq!(resolve(Scope::Links, Key::Char('c'), &Ctx::default()), Some(Verb::LinkCopy));
    }

    /// `^R` is `^r` the other way round the ring (T-1242), wherever `^r` is;
    /// on the legacy floor the press ARRIVES as `^r` and steps forward.
    #[test]
    fn ctrl_shift_r_is_inert_without_rich_keys() {
        ambiguous_atoms_are_inert_without_rich_keys(Key::Ctrl('R'));
        let unstarted = Ctx {
            has_ticket: true,
            empty_seat: true,
            tier_cycle: true,
            rich_keys: true,
            ..Default::default()
        };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(
                resolve(scope, Key::Ctrl('R'), &unstarted),
                Some(Verb::TierPrev),
                "{scope:?}"
            );
            assert_eq!(
                resolve(scope, Key::Ctrl('r'), &unstarted),
                Some(Verb::TierNext),
                "{scope:?}"
            );
            let legacy = Ctx { rich_keys: false, ..unstarted.clone() };
            assert_eq!(resolve(scope, Key::Ctrl('R'), &legacy), None, "{scope:?}");
            assert_eq!(resolve(scope, Key::Ctrl('r'), &legacy), Some(Verb::TierNext), "{scope:?}");
            let archived = Ctx { ticket_archived: true, ..unstarted.clone() };
            assert_eq!(resolve(scope, Key::Ctrl('r'), &archived), None, "{scope:?}");
            assert_eq!(resolve(scope, Key::Ctrl('R'), &archived), None, "{scope:?}");
            let launching = Ctx { ticket_launching: true, ..unstarted.clone() };
            assert_eq!(resolve(scope, Key::Ctrl('r'), &launching), None, "{scope:?}");
        }
        let field =
            Ctx { prompting: true, tier_cycle: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('R'), &field), Some(Verb::TierPrev));
        assert_eq!(resolve(Scope::Input, Key::Ctrl('r'), &field), Some(Verb::TierNext));
        let legacy = Ctx { rich_keys: false, ..field.clone() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('R'), &legacy), None);
        assert_eq!(resolve(Scope::Input, Key::Ctrl('r'), &legacy), Some(Verb::TierNext));
        let room = Ctx {
            editing: true,
            editor_composing: true,
            tier_cycle: true,
            rich_keys: true,
            ..Default::default()
        };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('R'), &room), Some(Verb::TierPrev));
        let ringless = Ctx { tier_cycle: false, ..room };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('R'), &ringless), None);
        let note_empty = Ctx {
            editing: true,
            empty_seat: true,
            tier_cycle: true,
            rich_keys: true,
            ..Default::default()
        };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('r'), &note_empty), Some(Verb::TierNext));
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('R'), &note_empty), Some(Verb::TierPrev));
        let note_launching = Ctx { ticket_launching: true, ..note_empty.clone() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('r'), &note_launching), None);
        let note_archived = Ctx { ticket_archived: true, ..note_empty.clone() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('r'), &note_archived), None);
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('R'), &note_archived), None);
        let note_seated = Ctx { empty_seat: false, ..note_empty.clone() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('r'), &note_seated), None);
        let crown_doc = Ctx { editor_crown_doc: true, ..note_empty };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('r'), &crown_doc), None);
    }

    /// `^j` is the summary dialog (T-696) on both screens, gated on the
    /// cache holding a section — never on the terminal's tier, since the
    /// atom is a plain Ctrl chord on the legacy floor — and inside the
    /// dialog Space flips a box only while the cursor row has one.
    #[test]
    fn ctrl_j_opens_the_summary_and_space_ticks_a_box() {
        let on = Ctx { has_ticket: true, ticket_summarised: true, ..Default::default() };
        let off = Ctx { has_ticket: true, ..Default::default() };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(resolve(scope, Key::Ctrl('j'), &on), Some(Verb::Summary), "{scope:?}");
            assert_eq!(resolve(scope, Key::Ctrl('j'), &off), None, "{scope:?}");
            assert_eq!(hint_for(scope, Verb::Summary, &off), None, "{scope:?}");
        }
        let task = Ctx { summary_on_task: true, rich_keys: true, ..Default::default() };
        let plain = Ctx { rich_keys: false, ..Default::default() };
        assert_eq!(resolve(Scope::Summary, Key::Space, &task), Some(Verb::SummaryTick));
        assert_eq!(resolve(Scope::Summary, Key::Space, &plain), None);
        assert_eq!(resolve(Scope::Summary, Key::Enter, &plain), Some(Verb::Act));
        assert_eq!(hint_for(Scope::Summary, Verb::Act, &plain), Some(("enter", "note")));
        let linked = Ctx { summary_on_link: true, ..Default::default() };
        assert_eq!(hint_for(Scope::Summary, Verb::Act, &linked), Some(("enter", "link")));
        assert_eq!(resolve(Scope::Summary, Key::Char('a'), &plain), Some(Verb::SummaryAsk));
        assert_eq!(resolve(Scope::Summary, Key::ShiftEnter, &task), Some(Verb::SummaryAsk));
        assert_eq!(resolve(Scope::Summary, Key::ShiftEnter, &plain), None);
        assert_eq!(resolve(Scope::Summary, Key::Ctrl('j'), &plain), Some(Verb::Back));
        assert_eq!(resolve(Scope::Summary, Key::Char('c'), &plain), Some(Verb::LinkCopy));
    }

    /// `^h` is the pull requests dialog (T-759) on both screens, gated on
    /// the forge having bound one; in a text field the same atom stays
    /// delete-word, and inside the dialog it closes what it opened.
    #[test]
    fn ctrl_h_opens_the_pull_requests() {
        let on = Ctx { has_ticket: true, has_prs: true, ..Default::default() };
        let off = Ctx { has_ticket: true, ..Default::default() };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(resolve(scope, Key::Ctrl('h'), &on), Some(Verb::PullRequests), "{scope:?}");
            assert_eq!(hint_for(scope, Verb::PullRequests, &on), Some(("^h", "prs")));
            assert_eq!(resolve(scope, Key::Ctrl('h'), &off), None, "{scope:?}");
            assert_eq!(hint_for(scope, Verb::PullRequests, &off), None, "{scope:?}");
            assert_eq!(resolve(scope, Key::Backspace, &on), resolve(scope, Key::Backspace, &off));
        }
        let none = Ctx::default();
        assert_eq!(resolve(Scope::PullRequests, Key::Enter, &none), Some(Verb::Act));
        assert_eq!(resolve(Scope::PullRequests, Key::Char('j'), &none), Some(Verb::CursorDown));
        assert_eq!(resolve(Scope::PullRequests, Key::Ctrl('h'), &none), Some(Verb::Back));
        assert_eq!(resolve(Scope::PullRequests, Key::Char('c'), &none), Some(Verb::LinkCopy));
        // T-2055: a row with an address is set aside in two presses and
        // taken back in one; a viewer of a shared board does neither.
        let x = Key::Char('x');
        assert_eq!(resolve(Scope::PullRequests, x, &none), None);
        let row = Ctx { pr_address: true, ..Default::default() };
        let hint = |c: &Ctx| hint_for(Scope::PullRequests, Verb::PrAsidePrefix, c);
        assert_eq!(hint(&row), Some(("x", "set aside")));
        assert_eq!(hint(&Ctx { pr_aside: true, ..row.clone() }), Some(("x", "take back")));
        assert_eq!(hint(&Ctx { team_viewer: true, ..row.clone() }), None);
        assert_eq!(resolve(Scope::AsideChord, x, &row), Some(Verb::PrAside));
        assert_ne!(resolve(Scope::Input, Key::Ctrl('h'), &on), Some(Verb::PullRequests));
    }

    /// T-1156: a parked start or a held box stops the agent's road only;
    /// a shell row's capture keeps its key.
    #[test]
    fn a_parked_start_holds_the_agents_shift_enter_and_not_a_shells() {
        let mut ctx = Ctx { has_ticket: true, rich_keys: true, ..Ctx::default() };
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &ctx), Some(Verb::Prompt));
        ctx.ticket_launching = true;
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &ctx), None);
        ctx.sel_shell = true;
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &ctx), Some(Verb::Prompt));
        ctx = Ctx { has_ticket: true, rich_keys: true, ticket_box_held: true, ..Ctx::default() };
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &ctx), None);
        ctx.sel_terminal = true;
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &ctx), Some(Verb::Prompt));
    }

    /// The ambiguity clause itself: every binding on `atom` must be
    /// unavailable — and the atom unresolvable — wherever `rich_keys` is off.
    fn ambiguous_atoms_are_inert_without_rich_keys(atom: Key) {
        let legacy = Ctx {
            composing: true,
            editing: true,
            editor_composing: true,
            editor_dirty: true,
            rich_keys: false,
            ..Default::default()
        };
        let mut found = false;
        for scope in Scope::ALL {
            for b in bindings(scope) {
                if b.keys.contains(&atom) {
                    found = true;
                    assert!(
                        !(b.avail)(&legacy),
                        "{:?} in {scope:?} offers {atom:?} on the legacy floor",
                        b.verb
                    );
                }
            }
            assert_eq!(resolve(scope, atom, &legacy), None, "{scope:?}");
        }
        assert!(found, "no {atom:?} binding left — drop the atom too");
    }

    /// Shift+Enter says ONE sentence — "ask claude, and stay here" — and its
    /// three homes are that sentence at three moments: before the ticket
    /// exists (mint it, spawn, ask the title), on a ticket whose agent is
    /// already running (open a field), and inside that field (send). The atom
    /// is off the legacy floor, so what it buys has to be a single idea; this
    /// is the test that notices when a fourth home makes it two.
    /// The ask waits only where waiting means something: a shared-checkout
    /// ticket with an awake claude. Its toggle renames Enter, and a ticket
    /// with an ask already waiting is offered the field on it (2026-09-04).
    #[test]
    fn the_ask_field_queues_only_on_a_shared_checkout() {
        let prompting = Ctx { prompting: true, rich_keys: true, ..Ctx::default() };
        assert_eq!(resolve(Scope::Input, Key::BackTab, &prompting), None, "a worktree ticket");
        assert_eq!(hint_for(Scope::Input, Verb::CycleWorkspace, &prompting), None);
        let shared = Ctx { ask_queueable: true, ..prompting.clone() };
        assert_eq!(resolve(Scope::Input, Key::BackTab, &shared), Some(Verb::CycleWorkspace));
        assert_eq!(
            hint_for(Scope::Input, Verb::CycleWorkspace, &shared),
            Some(("shift+tab", "now / queued")),
            "T-294: the seat does not enter into it — a shared checkout is \
             the whole gate, since the delivery can wake or start a claude"
        );
        assert_eq!(hint_for(Scope::Input, Verb::Save, &shared), Some(("enter", "send")));
        let queued = Ctx { ask_queued: true, ..shared.clone() };
        assert_eq!(hint_for(Scope::Input, Verb::Save, &queued), Some(("enter", "queue")));
        // T-1211: a shell line runs, and waits as any ask does.
        let shell = Ctx { ask_shell: true, ..shared.clone() };
        assert_eq!(hint_for(Scope::Input, Verb::Save, &shell), Some(("enter", "run")));
        let shell_queued = Ctx { ask_shell: true, ..queued.clone() };
        assert_eq!(hint_for(Scope::Input, Verb::Save, &shell_queued), Some(("enter", "queue")));
        let onboard = Ctx {
            has_ticket: true,
            ticket_has_agent: true,
            ticket_promptable: true,
            rich_keys: true,
            ticket_queued: true,
            ..Ctx::default()
        };
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &onboard),
            Some(("shift+enter", "edit the queued ask"))
        );
    }

    /// T-551: `^y` / `^u` are live and hinted exactly while an ask waits,
    /// on the board and the ticket page alike, and a HELD ask's `^y` says
    /// `send` — nothing else will deliver it, so `now` has no later to
    /// contrast with. The pair is the card's keys row, and it fits the
    /// row's 22 cells only in the held words.
    #[test]
    fn a_held_ask_is_sent_not_sent_now() {
        let queued = Ctx { has_ticket: true, ticket_queued: true, ..Ctx::default() };
        let held = Ctx { ticket_held: true, ..queued.clone() };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(hint_for(scope, Verb::SendQueuedAsk, &queued), Some(("^y", "send now")));
            assert_eq!(hint_for(scope, Verb::SendQueuedAsk, &held), Some(("^y", "send")));
            assert_eq!(hint_for(scope, Verb::TakeBackAsk, &held), Some(("^u", "drop")));
            let quiet = Ctx { has_ticket: true, ..Ctx::default() };
            assert_eq!(hint_for(scope, Verb::SendQueuedAsk, &quiet), None, "{scope:?}");
            assert_eq!(hint_for(scope, Verb::TakeBackAsk, &quiet), None, "{scope:?}");
            assert_eq!(resolve(scope, Key::Ctrl('y'), &quiet), None, "the key is inert unhinted");
        }
        let row: Vec<String> = [Verb::SendQueuedAsk, Verb::TakeBackAsk]
            .iter()
            .filter_map(|v| hint_for(Scope::Board, *v, &held))
            .map(|(k, w)| format!("{k} {w}"))
            .collect();
        assert!(row.join(" ∙ ").chars().count() <= 22, "the card's row budget at 120");
    }

    /// T-420: on a card whose agent sits on its plan dialog the same key
    /// says what its field will do — accept the plan, then ask — and the
    /// field's Enter says `accept plan` while the toggle sits there. A
    /// waiting ask still wins the hint: editing it is the only way to
    /// change the flag it carries. On the dialog itself Shift+Tab is
    /// inert and unhinted (one stop is no ring); a seat merely KNOWN to be
    /// planning keeps the three-stop ring.
    /// The folder trust dialog's key (T-844): `w` on the board and the ticket
    /// page while the subject's agent stands on it, the same verb on both,
    /// hinted `confirm` beside the card's `trust folder?` and never in
    /// the footer; inert and unhinted on every other card.
    #[test]
    fn w_trusts_the_workspace_only_while_the_dialog_stands() {
        let standing = Ctx { has_ticket: true, ticket_trust_ready: true, ..Default::default() };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(resolve(scope, Key::Char('w'), &standing), Some(Verb::AcceptTrust));
            assert_eq!(
                hint_for(scope, Verb::AcceptTrust, &standing),
                Some(("w", "confirm")),
                "{scope:?}"
            );
            let b = binding_for(scope, Verb::AcceptTrust, &standing).expect("bound");
            assert_eq!(b.prio, 0, "{scope:?}: the hint sits on the card's row, off the footer");
        }
        let quiet = Ctx { has_ticket: true, ..Default::default() };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(resolve(scope, Key::Char('w'), &quiet), None);
            assert_eq!(hint_for(scope, Verb::AcceptTrust, &quiet), None);
        }
    }

    #[test]
    fn shift_enter_accepts_a_ready_plan_and_the_field_says_so() {
        let plan = Ctx {
            has_ticket: true,
            ticket_has_agent: true,
            ticket_promptable: true,
            ticket_plan_ready: true,
            rich_keys: true,
            ..Default::default()
        };
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &plan),
            Some(("shift+enter", "accept plan + ask"))
        );
        let queued = Ctx { ticket_queued: true, ..plan.clone() };
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &queued),
            Some(("shift+enter", "edit the queued ask"))
        );
        let accepting = Ctx {
            prompting: true,
            ask_queued: true,
            ask_accepts_plan: true,
            ask_plan_able: true,
            ask_plan_ready: true,
            ask_queueable: true,
            rich_keys: true,
            ..Default::default()
        };
        assert_eq!(hint_for(Scope::Input, Verb::Save, &accepting), Some(("enter", "accept plan")));
        assert_eq!(hint_for(Scope::Input, Verb::CycleWorkspace, &accepting), None);
        assert_eq!(resolve(Scope::Input, Key::BackTab, &accepting), None);
        let planning = Ctx { ask_plan_ready: false, ..accepting.clone() };
        assert_eq!(
            hint_for(Scope::Input, Verb::CycleWorkspace, &planning),
            Some(("shift+tab", "accept plan / queued / now"))
        );
        let plain = Ctx { ask_accepts_plan: false, ask_plan_able: false, ..planning };
        assert_eq!(hint_for(Scope::Input, Verb::Save, &plain), Some(("enter", "queue")));
        assert_eq!(
            hint_for(Scope::Input, Verb::CycleWorkspace, &plain),
            Some(("shift+tab", "now / queued"))
        );
    }

    /// The proposal's scope (T-1573 S3, T-1836): Enter's hint is the row's
    /// own, n adds a decision note and Shift+Enter asks without deciding.
    #[test]
    fn a_proposal_takes_a_question_but_no_skips_or_edits() {
        let open = Ctx {
            change_enter: "approve",
            answer_notes: true,
            answer_clarifiable: true,
            shift_enter_native: true,
            rich_keys: true,
            ..Default::default()
        };
        assert_eq!(hint_for(Scope::Change, Verb::Act, &open), Some(("enter", "approve")));
        assert_eq!(hint_for(Scope::Change, Verb::AnswerNote, &open), Some(("n", "note")));
        assert_eq!(hint_for(Scope::Change, Verb::Back, &open), Some(("esc", "close")));
        assert_eq!(resolve(Scope::Change, Key::ShiftEnter, &open), Some(Verb::AnswerClarify));
        for key in [Key::Space, Key::Char('e'), Key::Char('1')] {
            assert_eq!(resolve(Scope::Change, key, &open), None, "{key:?}");
        }
        let nothing = Ctx { change_enter: "", ..open };
        assert_eq!(resolve(Scope::Change, Key::Enter, &nothing), None);
        assert_eq!(resolve(Scope::Change, Key::Char('j'), &nothing), Some(Verb::CursorDown));
    }

    /// Every column setting a proposal may change has the COLUMN dialog's
    /// own words for what it does (T-1573 S3): none empty, none with a
    /// hole where an empty field of the dialog would have stood.
    #[test]
    fn every_proposed_setting_says_what_it_does() {
        let board = Ctx { merge_train: true, mcp_tools: true, ..Default::default() };
        for left in ["", "REVIEW"] {
            let c = column_ctx(&board, "QA", left, &Default::default());
            for s in crate::proposal::SETTINGS {
                let d = column_setting_detail(s.key, &c);
                assert!(!d.trim().is_empty(), "{} has no words", s.key);
                assert!(
                    !d.contains("  ") && !d.contains("''") && !d.contains(" 's"),
                    "{}: {d}",
                    s.key
                );
            }
        }
        let on = crate::board::ColumnSettings {
            train: crate::board::TrainReach::Merge,
            ..Default::default()
        };
        let c = column_ctx(&board, "REVIEW", "IN PROGRESS", &on);
        assert_eq!(
            column_setting_detail("train", &c),
            "ff-merges finished branches here, asks idle agents to rebase"
        );
        assert!(column_setting_detail("stacked", &c).contains("IN PROGRESS"));
    }

    /// `^p` (T-434): hinted exactly where the field's launch can take plan
    /// mode, in the one-line field and the room alike; the hint names the
    /// next press; a seat that cannot take it offers nothing; and the
    /// picker's `^p` — a list motion in a barrier scope of its own — is
    /// untouched.
    #[test]
    fn ctrl_p_arms_plan_mode_where_the_launch_can_take_it() {
        let composing = Ctx { composing: true, plan_able: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('p'), &composing), Some(Verb::PlanMode));
        assert_eq!(hint_for(Scope::Input, Verb::PlanMode, &composing), Some(("^p", "plan mode")));
        let armed = Ctx { plan_armed: true, ..composing.clone() };
        assert_eq!(hint_for(Scope::Input, Verb::PlanMode, &armed), Some(("^p", "plan mode off")));
        let codex = Ctx { plan_able: false, ..composing.clone() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('p'), &codex), None);
        assert_eq!(hint_for(Scope::Input, Verb::PlanMode, &codex), None);

        let asking = Ctx { prompting: true, plan_able: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('p'), &asking), Some(Verb::PlanMode));
        let working = Ctx { plan_able: false, ..asking.clone() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('p'), &working), None);
        // A rename has no launch to speak of.
        let renaming = Ctx { plan_able: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('p'), &renaming), None);

        for (room, armed) in [
            (
                Ctx {
                    editing: true,
                    editor_composing: true,
                    plan_able: true,
                    ..Default::default()
                },
                "plan mode",
            ),
            (
                Ctx {
                    editing: true,
                    editor_asking: true,
                    plan_able: true,
                    plan_armed: true,
                    ..Default::default()
                },
                "plan mode off",
            ),
        ] {
            assert_eq!(resolve(Scope::Editor, Key::Ctrl('p'), &room), Some(Verb::PlanMode));
            assert_eq!(hint_for(Scope::Editor, Verb::PlanMode, &room), Some(("^p", armed)));
        }
        let note = Ctx { editing: true, plan_able: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('p'), &note), None);

        let picker = Ctx { searching: true, search_hits: 3, ..Default::default() };
        assert_eq!(resolve(Scope::Search, Key::Ctrl('p'), &picker), Some(Verb::CursorUp));
    }

    #[test]
    fn legacy_shift_enter_enables_only_the_enter_chord() {
        let ctx = Ctx {
            has_ticket: true,
            composing: true,
            editing: true,
            editor_composing: true,
            legacy_shift_enter: true,
            ..Default::default()
        };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &ctx), Some(Verb::Prompt));
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &ctx), Some(Verb::Prompt));
        assert_eq!(resolve(Scope::Input, Key::ShiftEnter, &ctx), Some(Verb::SaveStart));
        assert_eq!(resolve(Scope::Editor, Key::ShiftEnter, &ctx), Some(Verb::EditorNewline));
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('S'), &ctx), None);
        assert_eq!(resolve(Scope::Board, Key::Ctrl('K'), &ctx), None);
    }

    #[test]
    fn shift_enter_asks_the_agent_at_every_stage() {
        let composing = Ctx { composing: true, rich_keys: true, ..Default::default() };
        let onboard = Ctx {
            has_ticket: true,
            ticket_has_agent: true,
            ticket_promptable: true,
            rich_keys: true,
            ..Default::default()
        };
        let prompting = Ctx { prompting: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::ShiftEnter, &composing), Some(Verb::SaveStart));
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &onboard), Some(Verb::Prompt));
        // A NEEDS YOU row's Shift+Enter is the hand's (T-1633): it never
        // opens the agent's ask field from there, clarifiable or not.
        let on_hand = Ctx { has_ticket: true, hand_focused: true, ..onboard.clone() };
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &on_hand), None);
        let on_session = Ctx { has_ticket: true, ..onboard.clone() };
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &on_session), Some(Verb::Prompt));
        // In the open hand it is the question back, where it can be asked.
        let open = Ctx { answer_clarifiable: true, ..prompting.clone() };
        assert_eq!(resolve(Scope::Answer, Key::ShiftEnter, &open), Some(Verb::AnswerClarify));
        assert_eq!(resolve(Scope::Answer, Key::ShiftEnter, &prompting), None);
        // The ask field's own Shift+Enter is unbound (T-1191): the field
        // types it as a line break, and the gesture that opened it no
        // longer sends it.
        assert_eq!(resolve(Scope::Input, Key::ShiftEnter, &prompting), None);
        // A column header (T-378) is the same home one row up, not a fourth
        // idea: the same verb, the same field, the same sentence said to
        // every seat in the column at once. T-405 made the plural reach an
        // EMPTY seat too, exactly as the singular does since T-379 — the one
        // press, said to a column instead of a card.
        let header = Ctx { col_header: true, col_live: 1, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &header), Some(Verb::Prompt));
        // The ticket page (T-476) is the card's home on the screen that
        // shows the same ticket: the same verb, the same field, and the same
        // words for the seat — and inert where the terminal cannot spell
        // the key, on the board's own clause.
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &onboard), Some(Verb::Prompt));
        assert_eq!(
            hint_for(Scope::Ticket, Verb::Prompt, &onboard),
            hint_for(Scope::Board, Verb::Prompt, &onboard)
        );
        let parked = Ctx { ticket_promptable: false, ..onboard.clone() };
        assert_eq!(
            hint_for(Scope::Ticket, Verb::Prompt, &parked),
            Some(("shift+enter", "wake + ask agent"))
        );
        let legacy = Ctx { rich_keys: false, ..onboard.clone() };
        assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &legacy), None);
        assert_eq!(
            hint_for(Scope::Ticket, Verb::Prompt, &legacy),
            Some(("alt+enter", "ask agent"))
        );
        // The editor the composer grows into is NOT a fourth home: there
        // Shift+Enter is a newline, composing or noting alike (2026-09-03),
        // because a body is where the finger expects it to break a line.
        // "Ask claude" from the editor is `^S` (2026-09-04: the composer's
        // Shift+Enter on the save key's own shift, gated the same way), and
        // the same key tells a ticket's claude about a note.
        let composing_full =
            Ctx { editing: true, editor_composing: true, rich_keys: true, ..Default::default() };
        let noting = Ctx { editing: true, rich_keys: true, ..Default::default() };
        assert_eq!(
            resolve(Scope::Editor, Key::ShiftEnter, &composing_full),
            Some(Verb::EditorNewline)
        );
        assert_eq!(resolve(Scope::Editor, Key::ShiftEnter, &noting), Some(Verb::EditorNewline));
        assert_eq!(
            resolve(Scope::Editor, Key::ShiftEnter, &composing_full),
            resolve(Scope::Editor, Key::Enter, &composing_full)
        );
        assert_eq!(hint_for(Scope::Editor, Verb::SaveStart, &composing_full), None);
        // And it is unhinted: `enter` beside it already teaches the verb.
        assert_eq!(
            hint_for(
                Scope::Editor,
                Verb::EditorNewline,
                &Ctx { editor_body: true, ..noting.clone() }
            ),
            None
        );
        // The board's press is hinted where it works…
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &onboard),
            Some(("shift+enter", "ask agent"))
        );
        // …and the field it opens says `send`, not `save`: nothing about a
        // prompt is a save, and the word is the only thing telling them apart.
        assert_eq!(hint_for(Scope::Input, Verb::Save, &prompting), Some(("enter", "send")));
        assert_eq!(hint_for(Scope::Input, Verb::Save, &composing), Some(("enter", "save")));
        // The second press is bound (the finger is still holding shift) and
        // deliberately unhinted — `enter send` beside it already teaches it.
        assert_eq!(hint_for(Scope::Input, Verb::SaveStart, &prompting), None);
        // A prompt field is not a composer: no workspace to cycle, no tags to
        // pick, because there is no ticket being made. Shift+Tab is bound
        // there only where the ask can WAIT (a shared-checkout ticket with a
        // pane), and then it cycles the delivery, not the workspace.
        assert_eq!(resolve(Scope::Input, Key::BackTab, &prompting), None);
        assert_eq!(resolve(Scope::Input, Key::Ctrl('t'), &prompting), None);
        let queueable = Ctx { ask_queueable: true, ..prompting.clone() };
        assert_eq!(resolve(Scope::Input, Key::BackTab, &queueable), Some(Verb::CycleWorkspace));
        assert_eq!(
            hint_for(Scope::Input, Verb::CycleWorkspace, &queueable),
            Some(("shift+tab", "now / queued"))
        );
        assert_eq!(resolve(Scope::Input, Key::Ctrl('t'), &queueable), None);
    }

    /// `↑`/`↓` in a prompt field walk what was asked before — and ONLY there,
    /// and only once there is something to walk. A composer has no earlier
    /// titles, and a field with an empty history must not hint a key that
    /// would do nothing.
    #[test]
    fn prompt_history_is_the_prompt_fields_and_needs_a_past() {
        let fresh = Ctx { prompting: true, ..Default::default() };
        let seasoned = Ctx { prompting: true, prompt_history: true, ..Default::default() };
        let composing = Ctx { composing: true, prompt_history: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Up, &fresh), None);
        assert_eq!(resolve(Scope::Input, Key::Down, &fresh), None);
        assert_eq!(hint_for(Scope::Input, Verb::HistoryPrev, &fresh), None);
        assert_eq!(resolve(Scope::Input, Key::Up, &seasoned), Some(Verb::HistoryPrev));
        assert_eq!(resolve(Scope::Input, Key::Down, &seasoned), Some(Verb::HistoryNext));
        assert_eq!(
            hint_for(Scope::Input, Verb::HistoryPrev, &seasoned),
            Some(("↑", "earlier asks"))
        );
        // `↓` is bound and silent: `↑`'s hint implies it.
        assert_eq!(hint_for(Scope::Input, Verb::HistoryNext, &seasoned), None);
        assert_eq!(resolve(Scope::Input, Key::Up, &composing), None);
    }

    /// A prompt needs a box to land in, and a parked claude has none —
    /// `Sleeping` is live and paneless. Until 2026-09-04 that made the key
    /// inert there; now the press is the same verb and the hint names the
    /// wake the daemon does on the way. The distinction still lives in the
    /// hint, which is what tells the user a pane is about to be spent.
    #[test]
    fn prompting_a_parked_agent_says_it_wakes() {
        let rich = |promptable| Ctx {
            has_ticket: true,
            ticket_has_agent: true,
            ticket_promptable: promptable,
            rich_keys: true,
            ..Default::default()
        };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &rich(true)), Some(Verb::Prompt));
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &rich(false)), Some(Verb::Prompt));
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &rich(true)),
            Some(("shift+enter", "ask agent"))
        );
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &rich(false)),
            Some(("shift+enter", "wake + ask agent"))
        );
        // And plain Enter is untouched either way: the two live side by side
        // in the footer, and only one of them spends the terminal.
        assert_eq!(resolve(Scope::Board, Key::Enter, &rich(true)), Some(Verb::Act));
    }

    /// An EMPTY seat opens the ask field and starts claude on Enter (T-379):
    /// the ticket exists but no claude does, so the press is `start + ask` —
    /// same verb, and the hint says the extra thing it does, the way the
    /// parked seat's `wake + ask` does. A parked claude is not an empty seat
    /// — the key wakes it and asks rather than starting a second — an empty
    /// column has no title to ask, and the legacy floor still gets nothing.
    #[test]
    fn shift_enter_on_an_empty_seat_starts_an_agent_on_the_title() {
        let empty = Ctx { has_ticket: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &empty), Some(Verb::Prompt));
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &empty),
            Some(("shift+enter", "start + ask agent"))
        );
        let parked = Ctx { ticket_has_agent: true, ..empty.clone() };
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &parked),
            Some(("shift+enter", "wake + ask agent"))
        );
        // T-294: with another claude working in the same checkout the same
        // field opens at `queued` — the busy checkout changes which DEFAULT
        // the field opens at, never the word.
        let busy = Ctx { checkout_busy: true, ..empty.clone() };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &busy), Some(Verb::Prompt));
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &busy),
            Some(("shift+enter", "start + ask agent"))
        );
        // A seat that is taken says what it always said.
        let busy_parked = Ctx { checkout_busy: true, ..parked.clone() };
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &busy_parked),
            Some(("shift+enter", "wake + ask agent"))
        );
        let no_card = Ctx { has_ticket: false, ..empty.clone() };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &no_card), None);
        // A header over an EMPTY COLUMN is the same nothing: there is no
        // seat there at all. A column of empty seats does offer the key
        // (T-405) — the press starts them, the way the singular does.
        let bare_header = Ctx { col_header: true, col_live: 0, ..no_card };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &bare_header), None);
        let unseated = Ctx { col_live: 2, ..bare_header.clone() };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &unseated), Some(Verb::Prompt));
        let legacy = Ctx { rich_keys: false, ..empty };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &legacy), None);
    }

    /// Shift+Enter hardens Enter on the same target rather than switching
    /// verbs: plain Enter still saves, and it saves the SAME ticket.
    #[test]
    fn shift_enter_stays_on_the_save_axis() {
        let rich = Ctx { composing: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Enter, &rich), Some(Verb::Save));
        assert_eq!(
            hint_for(Scope::Input, Verb::SaveStart, &rich),
            Some(("shift+enter", "save + ask agent"))
        );
    }

    /// Every atom the legacy floor cannot spell. The list is short on
    /// purpose: each entry is answered by a named test, and a fifth entry is
    /// a decision, not an addition.
    const OFF_FLOOR: &[Key] = &[
        Key::ShiftEnter,
        // ctrl+shift+s: Shift+Enter's clause, `ctrl_shift_s_is_inert_without_rich_keys`.
        Key::Ctrl('S'),
        // ctrl+shift+k: the same clause, `ctrl_shift_k_is_inert_without_rich_keys`.
        Key::Ctrl('K'),
        // ctrl+shift+r: the same clause, `ctrl_shift_r_is_inert_without_rich_keys`.
        Key::Ctrl('R'),
        Key::AltLeft,
        Key::AltRight,
        Key::AltUp,
        Key::AltDown,
    ];

    /// Alt's escape clause, and the reason it is not `rich_keys`. Shift+Enter
    /// had to be gated because a terminal that cannot report it does report
    /// something — a plain `Enter`, which saves without asking. Alt fails the
    /// other way: the terminal eats the modifier and NOTHING arrives, so the
    /// only cost is a hint for a key that does not press.
    ///
    /// What makes that affordable is that no CAPABILITY stands behind the
    /// atom, and THAT is the clause, not the count. So every Alt binding must
    /// be a nudge — it moves the thing under the cursor one step — and every
    /// one must hold a legacy-floor spelling of the same move bound beside it
    /// on the same screen: `> <` for the board's, and `HJKL` inside the
    /// picker's own key list, where the accelerator cannot drift from the
    /// floor because it IS the same entry. A third one needs the same two
    /// sentences, argued.
    ///
    /// The board's two swapped billing (2026-09-01, author direction): the
    /// FOOTER teaches the nudge and `> <` fell to the overlay. For three days
    /// the footer spelled it `option+hjkl`, so a terminal that ate the
    /// modifier read a move key that did nothing and found the working one
    /// only in `?`. Since 2026-09-04 `HJKL` sits in the nudge's own key list
    /// — the picker's arrangement, brought to the board — and the footer
    /// names THAT, so the hinted half of the clause is bought back: the key
    /// the footer teaches is one every terminal can send.
    ///
    /// The tiers list's (T-562) is the board's nudge again, argued the same
    /// way: it moves the row under the cursor one step, and `JK` is in its
    /// own key list. The list has one axis, so it carries the two Alt atoms
    /// of that axis — which is why the rule below is "every Alt atom has its
    /// shifted twin beside it, and every shifted direction its Alt", not
    /// "all four".
    #[test]
    fn alt_is_admitted_only_for_a_nudge() {
        const TWINS: &[(Key, Key)] = &[
            (Key::AltLeft, Key::Char('H')),
            (Key::AltDown, Key::Char('J')),
            (Key::AltUp, Key::Char('K')),
            (Key::AltRight, Key::Char('L')),
        ];
        let mut found: Vec<(Scope, Verb)> = Vec::new();
        for scope in Scope::ALL {
            for b in bindings(scope) {
                if b.keys.iter().any(|k| TWINS.iter().any(|(alt, _)| alt == k)) {
                    found.push((scope, b.verb));
                    // Twins or nothing: a direction with one spelling is a
                    // key that resolves to nothing while its twin works.
                    for (alt, floor) in TWINS {
                        assert_eq!(
                            b.keys.contains(alt),
                            b.keys.contains(floor),
                            "{:?} in {scope:?}: {alt:?} and {floor:?} go together",
                            b.verb
                        );
                    }
                }
            }
        }
        assert_eq!(
            found,
            vec![
                (Scope::Board, Verb::Nudge),
                (Scope::TagChord, Verb::TagCarryLeft),
                (Scope::Tiers, Verb::Nudge),
            ],
            "an alt binding that is not one of the three nudges"
        );

        // The board's. The capability it accelerates is on the floor twice
        // over — `> <` aiming, `HJKL` in the accelerator's own key list — and
        // the footer teaches the shifted spelling; `> <` keeps the overlay.
        let ctx =
            Ctx { has_ticket: true, multi_column: true, can_nudge: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('>'), &ctx), Some(Verb::Grab));
        assert_eq!(
            hint_for(Scope::Board, Verb::Grab, &ctx),
            Some(("> <", "move card, stay on original column"))
        );
        assert_eq!(resolve(Scope::Board, Key::AltLeft, &ctx), Some(Verb::Nudge));
        for k in [Key::Char('H'), Key::Char('J'), Key::Char('K'), Key::Char('L')] {
            assert_eq!(resolve(Scope::Board, k, &ctx), Some(Verb::Nudge), "{k:?}");
        }
        assert_eq!(hint_for(Scope::Board, Verb::Nudge, &ctx), Some(("HJKL", "move card")));
        let shown: Vec<&str> = footer_items(Scope::Board, &ctx).iter().map(|b| b.show).collect();
        assert!(shown.contains(&"HJKL"), "the footer must name the move: {shown:?}");
        assert!(!shown.contains(&"> <"), "the floor spelling is overlay-only now: {shown:?}");
        assert!(
            overlay(Scope::Board, &ctx).iter().any(|(_, ks)| ks.iter().any(|(k, _)| *k == "> <")),
            "the floor spelling must survive in the complete answer"
        );
        // And the nudge is the board's alone: no fall-through from Global.
        assert_eq!(resolve(Scope::Ticket, Key::AltLeft, &ctx), None);
        // Nothing to send anywhere: inert, and unhinted with it.
        let alone = Ctx { can_nudge: false, ..ctx };
        assert_eq!(resolve(Scope::Board, Key::AltLeft, &alone), None);
        assert_eq!(resolve(Scope::Board, Key::Char('H'), &alone), None);
        assert_eq!(hint_for(Scope::Board, Verb::Nudge, &alone), None);

        // The picker's. Both spellings reach the same verb, and the shifted
        // letter is the one the footer names.
        let tag = Ctx { has_ticket: true, tag_on_entry: true, ..Default::default() };
        for (k, v) in [
            (Key::Char('H'), Verb::TagCarryLeft),
            (Key::Char('L'), Verb::TagCarryRight),
            (Key::Char('K'), Verb::TagCarryUp),
            (Key::Char('J'), Verb::TagCarryDown),
            (Key::AltLeft, Verb::TagCarryLeft),
            (Key::AltRight, Verb::TagCarryRight),
            (Key::AltUp, Verb::TagCarryUp),
            (Key::AltDown, Verb::TagCarryDown),
        ] {
            assert_eq!(resolve(Scope::TagChord, k, &tag), Some(v), "{k:?}");
        }
        assert_eq!(hint_for(Scope::TagChord, Verb::TagCarryLeft, &tag), Some(("HJKL", "move tag")));
        // On the footer, in the cell `w 2nd tag beside` used to hold: the
        // picker's row runs the full width of a 120-column terminal, so this
        // one is here because the second-tag experiment ended, not for free.
        assert!(
            footer_items(Scope::TagChord, &tag).iter().any(|b| b.verb == Verb::TagCarryLeft),
            "the carry is the only tag mover and nothing on the footer says so"
        );
        let rows: Vec<&str> = overlay(Scope::TagChord, &tag)
            .into_iter()
            .flat_map(|(_, r)| r)
            .map(|(k, _)| k)
            .collect();
        assert!(rows.contains(&"HJKL"), "the picker's nudge is not in `?`: {rows:?}");
        // On the `+ new` cell there is no tag to carry; in a name field the
        // letters are text. Both spellings go down together, hint and all.
        let plus = Ctx { has_ticket: true, ..Default::default() };
        let naming = Ctx { tag_naming: true, ..tag };
        for c in [&plus, &naming] {
            assert_eq!(resolve(Scope::TagChord, Key::Char('H'), c), None);
            assert_eq!(resolve(Scope::TagChord, Key::AltLeft, c), None);
            assert_eq!(hint_for(Scope::TagChord, Verb::TagCarryLeft, c), None);
        }
    }

    /// T-562 (user: "reorder tiers in settings just like reordering tickets
    /// on board ∙ same keys"): the board's `JK` and Alt up/down move the tier
    /// under the cursor, `jk` still steps, and on a row the scope does not
    /// order — `+ new tier`, a machine tier seen from a board — both spellings
    /// are inert and the hint goes with them.
    #[test]
    fn the_tiers_list_moves_a_tier_on_the_boards_keys() {
        let on = Ctx { tier_can_nudge: true, tiers_enter_word: "edit", ..Default::default() };
        for k in [Key::Char('J'), Key::Char('K'), Key::AltUp, Key::AltDown] {
            assert_eq!(resolve(Scope::Tiers, k, &on), Some(Verb::Nudge), "{k:?}");
            assert_eq!(
                resolve(Scope::Board, k, &Ctx { can_nudge: true, ..on.clone() }),
                Some(Verb::Nudge)
            );
        }
        assert_eq!(resolve(Scope::Tiers, Key::Char('j'), &on), Some(Verb::CursorDown));
        assert_eq!(resolve(Scope::Tiers, Key::Char('H'), &on), None, "one axis");
        assert_eq!(hint_for(Scope::Tiers, Verb::Nudge, &on), Some(("JK", "move")));
        assert!(footer_items(Scope::Tiers, &on).iter().any(|b| b.verb == Verb::Nudge));
        let off = Ctx { tier_can_nudge: false, ..on };
        assert_eq!(resolve(Scope::Tiers, Key::Char('J'), &off), None);
        assert_eq!(resolve(Scope::Tiers, Key::AltUp, &off), None);
        assert_eq!(hint_for(Scope::Tiers, Verb::Nudge, &off), None);
        // The page under it has no order: `J` there is nothing.
        assert_eq!(
            resolve(Scope::TierEdit, Key::Char('J'), &Ctx { tier_can_nudge: true, ..off }),
            None
        );
    }

    /// 04 §2.0 rule 2, the part that bit us: no `ctrl+<digit>` other than the
    /// `Ctrl+5` that IS `ctrl+]` on legacy terminals. The rule used to ban
    /// Alt/Meta outright too — `Key::Alt` did not exist to be constructed —
    /// and `alt_is_admitted_only_for_a_nudge` is what replaced that ban:
    /// four atoms, two nudges, no capability behind either.
    #[test]
    fn no_banned_atoms() {
        for scope in Scope::ALL {
            for b in bindings(scope) {
                for k in b.keys {
                    if let Key::Ctrl(c) = k {
                        assert!(
                            !c.is_ascii_digit() || *c == '5',
                            "ctrl+{c} in {scope:?} is a banned atom"
                        );
                    }
                }
            }
        }
    }

    /// The picker's digit, reached without the picker — and the reason it is
    /// a bare digit rather than the shift+digit that was asked for. A
    /// terminal has no shift+digit atom: `keys::to_key` hands Shift+1 over as
    /// `!`, so the binding would really be the ten symbols `!@#$%^&*()`,
    /// which are a different physical key on every layout (Hebrew swaps
    /// `(`/`)`, AZERTY types digits WITH shift) — and `!` is the diff
    /// screen's worktree shell already. `Key::Char('1')` is "whichever key types a 1 here",
    /// which is right everywhere by construction.
    #[test]
    fn digits_cycle_tags_without_the_picker() {
        let ctx = Ctx { has_ticket: true, tags_exist: true, ..Default::default() };
        for k in DIGITS {
            assert_eq!(resolve(Scope::Board, *k, &ctx), Some(Verb::TagCycle), "board {k:?}");
            assert_eq!(resolve(Scope::Ticket, *k, &ctx), Some(Verb::TagCycle), "ticket {k:?}");
            // The gesture it accelerates keeps the same key inside the chord.
            assert_eq!(resolve(Scope::TagChord, *k, &ctx), Some(Verb::TagGroup), "picker {k:?}");
        }
        // An empty registry is the one state where every digit is inert, and
        // it is unhinted with it — `^t` is still how the first tag gets made.
        let no_tags = Ctx { has_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('1'), &no_tags), None);
        assert_eq!(hint_for(Scope::Board, Verb::TagCycle, &no_tags), None);
        // No selection, nothing to tag.
        let no_card = Ctx { tags_exist: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('1'), &no_card), None);
        // The diff screen chains to Global, not to Ticket: digits stay unbound
        // there, and a text field owns its own.
        assert_eq!(resolve(Scope::Diff, Key::Char('1'), &ctx), None);
        let composing = Ctx { composing: true, tags_exist: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Char('1'), &composing), None);
        let editing =
            Ctx { editing: true, editor_composing: true, tags_exist: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Char('1'), &editing), None);
        // The shifted spellings reach none of it, and `!` still opens a shell.
        for sym in "!@#$%^&*()".chars() {
            assert_ne!(resolve(Scope::Board, Key::Char(sym), &ctx), Some(Verb::TagCycle), "{sym}");
            assert_ne!(resolve(Scope::Ticket, Key::Char(sym), &ctx), Some(Verb::TagCycle), "{sym}");
        }
        // `!` is the project's terminal on every screen (T-273; before it, the
        // diff's shell-in-worktree): the atom Shift+1 really produces was
        // spoken for before this feature existed.
        assert_eq!(resolve(Scope::Board, Key::Char('!'), &ctx), Some(Verb::Terminal));
        assert_eq!(resolve(Scope::Ticket, Key::Char('!'), &ctx), Some(Verb::Terminal));
        assert_eq!(resolve(Scope::Diff, Key::Char('!'), &ctx), Some(Verb::Terminal));
    }

    /// The picker owns its scope: it inherits nothing, so a key it does not
    /// bind cancels rather than falling through to the board.
    #[test]
    fn tag_picker_is_a_barrier() {
        let ctx = Ctx { has_ticket: true, tag_on_entry: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Ctrl('t'), &ctx), Some(Verb::TagPrefix));
        assert_eq!(resolve(Scope::Ticket, Key::Ctrl('t'), &ctx), Some(Verb::TagPrefix));
        for (k, v) in [
            (Key::Char('h'), Verb::TagLeft),
            (Key::Char('l'), Verb::TagRight),
            (Key::Char('k'), Verb::TagUp),
            (Key::Char('j'), Verb::TagDown),
            (Key::Enter, Verb::TagToggle),
            (Key::Tab, Verb::TagColor),
            (Key::BackTab, Verb::TagColorBack),
            (Key::Char('r'), Verb::TagRename),
            (Key::Char('d'), Verb::TagForget),
            (Key::Esc, Verb::TagDone),
        ] {
            assert_eq!(resolve(Scope::TagChord, k, &ctx), Some(v), "{k:?}");
        }
        for d in ['0', '1', '5', '9'] {
            assert_eq!(resolve(Scope::TagChord, Key::Char(d), &ctx), Some(Verb::TagGroup), "{d}");
        }
        // Arrows alias the motions, as everywhere else.
        assert_eq!(resolve(Scope::TagChord, Key::Left, &ctx), Some(Verb::TagLeft));
        assert_eq!(resolve(Scope::TagChord, Key::Down, &ctx), Some(Verb::TagDown));
        // Nothing else binds.
        for k in [Key::Char('c'), Key::Char('?'), Key::Char('q'), Key::Char('x')] {
            assert_eq!(resolve(Scope::TagChord, k, &ctx), None, "{k:?}");
        }
        // On the `+ new` cell there is no tag to recolour, rename or delete.
        let empty = Ctx { has_ticket: true, ..Default::default() };
        for k in [Key::Tab, Key::BackTab, Key::Char('r'), Key::Char('d')] {
            assert_eq!(resolve(Scope::TagChord, k, &empty), None, "{k:?}");
        }
        assert_eq!(resolve(Scope::TagChord, Key::Enter, &empty), Some(Verb::TagToggle));
    }

    /// While a name is being typed the picker stands down and the field owns
    /// the keys — and the hints come from the TAG table, not from `INPUT`.
    /// Borrowing `Scope::Input` here leaked the composer's own hints
    /// ("shift+enter save + ask agent") into a field that does no such thing.
    #[test]
    fn naming_a_tag_shows_only_its_own_keys() {
        let naming =
            Ctx { has_ticket: true, tag_on_entry: true, tag_naming: true, ..Default::default() };
        // One atom, two meanings: the hint says which, and dispatch does it.
        assert_eq!(resolve(Scope::TagChord, Key::Enter, &naming), Some(Verb::TagToggle));
        assert_eq!(hint_for(Scope::TagChord, Verb::TagToggle, &naming), Some(("enter", "save")));
        assert_eq!(resolve(Scope::TagChord, Key::Esc, &naming), Some(Verb::TagDone));
        assert_eq!(hint_for(Scope::TagChord, Verb::TagDone, &naming), Some(("esc", "cancel")));
        // Every picker key is inert: the digits and letters are text now,
        // and a shifted letter is a letter.
        for k in [
            Key::Char('1'),
            Key::Char('h'),
            Key::Char('j'),
            Key::Char('H'),
            Key::Char('J'),
            Key::Char('r'),
            Key::Char('d'),
            Key::Tab,
            Key::BackTab,
        ] {
            assert_eq!(resolve(Scope::TagChord, k, &naming), None, "{k:?}");
        }
        // And the composer's own hints are nowhere near this scope.
        let hints: Vec<&str> = overlay(Scope::TagChord, &naming)
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .map(|(_, h)| h)
            .collect();
        assert!(!hints.iter().any(|h| h.contains("ask agent")), "{hints:?}");
        assert!(!hints.iter().any(|h| h.contains("worktree")), "{hints:?}");
    }

    /// `^t` reaches the composer. A bare letter could not: `INPUT` is a
    /// barrier that types anything it does not bind, and a Ctrl-letter is the
    /// only legacy-floor atom a text field cannot swallow. This is the whole
    /// reason the key is `^t`.
    #[test]
    fn tags_reach_the_composer() {
        let composing = Ctx { composing: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('t'), &composing), Some(Verb::TagPrefix));
        // A rename is not a composition, but tags still make no sense there:
        // the gesture is for the ticket being made.
        let renaming = Ctx { composing: false, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('t'), &renaming), None);
        // And the bare letter stays free for the field to type.
        assert_eq!(resolve(Scope::Input, Key::Char('t'), &composing), None);
        // The editor is the composer's second room: same key while composing,
        // and none while a note is being written on a ticket that exists.
        let editing = Ctx { editing: true, editor_composing: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('t'), &editing), Some(Verb::TagPrefix));
        let noting = Ctx { editing: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('t'), &noting), None);
        assert_eq!(resolve(Scope::Editor, Key::BackTab, &noting), None);
        // …until the ticket's workspace is open to change: then Shift+Tab
        // is the composer's pick, a press late — and it closes again the
        // moment work starts on the ticket.
        let open = Ctx { editing: true, workspace_open: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::BackTab, &open), Some(Verb::CycleWorkspace));
        // Bound but unhinted: the key is spelled on the context row beside
        // the pick, never in the dialog's edge.
        assert!(hint_for(Scope::Editor, Verb::CycleWorkspace, &open).is_none());
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('t'), &open), None, "tags stay the picker's");
    }

    /// T-309: the workspace pick is the composer's, but the choice it makes
    /// stays open for as long as the daemon would take it — no session, no
    /// worktree binding — so the same key answers on the board and on the
    /// ticket page, where a ticket is set up before anyone starts on it.
    /// One verb, one atom, three screens.
    #[test]
    fn the_workspace_choice_is_open_until_work_starts() {
        let open = Ctx { has_ticket: true, workspace_open: true, ..Default::default() };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(
                resolve(scope, Key::BackTab, &open),
                Some(Verb::CycleWorkspace),
                "{scope:?}"
            );
            // The word is the DESTINATION, `t`'s idiom: the card and the
            // state row say where the ticket stands, the hint says where the
            // press would leave it.
            assert_eq!(
                hint_for(scope, Verb::CycleWorkspace, &open),
                Some(("shift+tab", "own worktree")),
                "{scope:?}"
            );
            let already = Ctx { workspace_worktree: true, ..open.clone() };
            assert_eq!(
                hint_for(scope, Verb::CycleWorkspace, &already),
                Some(("shift+tab", "shared checkout")),
                "{scope:?}"
            );
            // Locked — a session or a worktree exists, which is exactly what
            // `set_workspace` refuses by. UNHINTED, but still live: `m`'s
            // shape, so the press can name the ticket and say why instead of
            // reading as a broken key (user, 2026-09-07).
            let shut = Ctx { workspace_open: false, ..open.clone() };
            assert_eq!(resolve(scope, Key::BackTab, &shut), Some(Verb::CycleWorkspace));
            assert_eq!(hint_for(scope, Verb::CycleWorkspace, &shut), None, "{scope:?}");
            // An archived ticket offers nothing at all (T-300's shape).
            let gone = Ctx { ticket_archived: true, ..open.clone() };
            assert_eq!(resolve(scope, Key::BackTab, &gone), None, "{scope:?}");
            // And no card at all is no subject.
            assert_eq!(resolve(scope, Key::BackTab, &Ctx::default()), None, "{scope:?}");
        }
        // The ticket page hints it in the footer; the board keeps it to the
        // overlay, where `n` and `s` already are — the board's row is at its
        // width at 120 columns and the card's own mark says which way the
        // ticket is set.
        assert!(
            footer_items(Scope::Ticket, &open).iter().any(|b| b.show == "shift+tab"),
            "{:?}",
            footer_items(Scope::Ticket, &open).iter().map(|b| b.show).collect::<Vec<_>>()
        );
        assert!(!footer_items(Scope::Board, &open).iter().any(|b| b.show == "shift+tab"));
        assert!(overlay(Scope::Board, &open)
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .any(|(k, h)| k == "shift+tab" && h == "own worktree"));
    }

    /// The ask room (T-380): the editor on a prompt. `^s` is the field's
    /// Enter — `send`, or `queue` at the toggle's other setting — and the
    /// two keys that save something to the board are off: `^S` (it would
    /// be a second send) and `^t` (a prompt wears no tags). Shift+Tab is
    /// the now/queued toggle exactly where the one-line field offers it,
    /// and the ticket's workspace being open does not bring it back.
    #[test]
    fn the_ask_room_sends_on_ctrl_s_and_keeps_the_saving_keys_off() {
        let asking =
            Ctx { editing: true, editor_asking: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('s'), &asking), Some(Verb::EditorSave));
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSave, &asking), Some(("^s", "send")));
        let queued = Ctx { ask_queued: true, ..asking.clone() };
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSave, &queued), Some(("^s", "queue")));
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('S'), &asking), None);
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('t'), &asking), None);
        // Enter is still a line break: that is what the room is for.
        assert_eq!(resolve(Scope::Editor, Key::Enter, &asking), Some(Verb::EditorNewline));
        // The toggle follows the field's own gate, not the workspace's.
        assert_eq!(resolve(Scope::Editor, Key::BackTab, &asking), None);
        let open = Ctx { workspace_open: true, ..asking.clone() };
        assert_eq!(resolve(Scope::Editor, Key::BackTab, &open), None);
        let queueable = Ctx { ask_queueable: true, ..asking.clone() };
        assert_eq!(resolve(Scope::Editor, Key::BackTab, &queueable), Some(Verb::CycleWorkspace));
        // A note editor is untouched by the flag.
        let noting = Ctx { editing: true, rich_keys: true, ..Default::default() };
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSave, &noting), Some(("^s", "save")));
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('S'), &noting), Some(Verb::EditorSaveStart));
    }

    /// `Tab` grows the one-line composer into the editor, and the ask field
    /// too (T-380) — a rename has no second field. On the board the same key
    /// on a card opens the same dialog on the ticket's own description
    /// (T-163), and nowhere else is `tab` a verb: the ticket page and the
    /// diff keep it inert, and `needs you` no longer has it.
    #[test]
    fn tab_opens_the_editor_from_the_composer_and_the_card() {
        let composing = Ctx { composing: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Tab, &composing), Some(Verb::Describe));
        assert_eq!(hint_for(Scope::Input, Verb::Describe, &composing), Some(("tab", "describe")));
        let prompting = Ctx { prompting: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Tab, &prompting), Some(Verb::Describe));
        assert_eq!(hint_for(Scope::Input, Verb::Describe, &prompting), Some(("tab", "expand")));
        assert_eq!(resolve(Scope::Input, Key::Tab, &Ctx::default()), None, "a rename");
        let card = Ctx { has_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Tab, &card), Some(Verb::Describe));
        assert_eq!(hint_for(Scope::Board, Verb::Describe, &card), Some(("tab", "description")));
        assert_eq!(resolve(Scope::Board, Key::Tab, &Ctx::default()), None, "no card, no tab");
        for scope in [Scope::Diff, Scope::Global] {
            assert_eq!(resolve(scope, Key::Tab, &card), None, "{scope:?}");
        }
        // On the ticket page `tab` is the preview's full screen (T-2029),
        // on a hand's row as on any other, said on the preview's heading and
        // never by the footer. A window with no room for the rail has no
        // page to go back to (T-2180).
        let on_footer =
            |c: &Ctx| footer_items(Scope::Ticket, c).iter().any(|b| b.verb == Verb::FullPage);
        for hand_focused in [false, true] {
            let page = Ctx { hand_focused, ..card.clone() };
            let full = Ctx { page_full: true, ..page.clone() };
            let forced = Ctx { page_forced: true, ..full.clone() };
            for (c, word) in [(&page, "full screen"), (&full, "back")] {
                assert_eq!(resolve(Scope::Ticket, Key::Tab, c), Some(Verb::FullPage));
                assert_eq!(hint_for(Scope::Ticket, Verb::FullPage, c), Some(("tab", word)));
            }
            assert_eq!(resolve(Scope::Ticket, Key::Tab, &forced), None);
            assert_eq!([&page, &full, &forced].map(on_footer), [false; 3]);
        }
        // In a hand open in place, whatever it holds, `tab` opens it on the
        // whole screen (T-1931) and, there, goes back.
        let full = Ctx { answer_full: true, ..card.clone() };
        for scope in [Scope::Answer, Scope::AnswerNote, Scope::Clarify, Scope::Change] {
            assert_eq!(resolve(scope, Key::Tab, &card), Some(Verb::HandRead), "{scope:?}");
            assert_eq!(hint_for(scope, Verb::HandRead, &card), Some(("tab", "hand alone")));
            assert_eq!(hint_for(scope, Verb::HandRead, &full), Some(("tab", "back")), "{scope:?}");
        }
        // `j`/`k` scroll a detail longer than the room; the arrows choose;
        // pgdn pgup page it, the field's keys too.
        let long = Ctx { answer_scrolls: true, ..card.clone() };
        assert_eq!(resolve(Scope::Answer, Key::Char('j'), &long), Some(Verb::ScrollDown));
        assert_eq!(resolve(Scope::Answer, Key::Char('k'), &long), Some(Verb::ScrollUp));
        assert_eq!(resolve(Scope::Answer, Key::Down, &long), Some(Verb::CursorDown));
        assert_eq!(resolve(Scope::Answer, Key::PageDown, &long), Some(Verb::PageDown));
        let typing = Ctx { answer_pages: true, ..card.clone() };
        assert_eq!(resolve(Scope::Clarify, Key::PageDown, &typing), Some(Verb::PageDown));
        assert_eq!(resolve(Scope::Clarify, Key::PageDown, &card), None);
        assert_eq!(hint_for(Scope::Clarify, Verb::PageDown, &typing), Some(("pgdn pgup", "page")));
        // Its shift is another verb entirely — the workspace pick, on the two
        // screens that have a card (`the_workspace_choice_is_open_until_work_starts`).
        for scope in [Scope::Diff, Scope::Global] {
            assert_eq!(resolve(scope, Key::BackTab, &card), None, "{scope:?}");
        }
        // Composing, Tab inside the editor is nothing: not a character (a
        // note holds no tabs) and not a verb. On a ticket's notes it walks
        // them (`tab_walks_the_notes_in_the_editor`).
        let editing = Ctx { editing: true, editor_composing: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Tab, &editing), None);
    }

    /// T-1139 (author: "don't allow to move between notes while writing"):
    /// the editor walks no notes — `tab` is unbound there and `shift+tab`
    /// is the workspace pick on a ring of notes too. The reader walks them.
    #[test]
    fn the_editor_never_walks_the_notes() {
        let ring = Ctx { editing: true, editor_cycles: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Tab, &ring), None);
        assert_eq!(resolve(Scope::Editor, Key::BackTab, &ring), None);
        let open = Ctx { workspace_open: true, ..ring.clone() };
        assert_eq!(resolve(Scope::Editor, Key::BackTab, &open), Some(Verb::CycleWorkspace));
        assert_eq!(hint_for(Scope::Editor, Verb::NextNote, &ring), None);
        assert_eq!(resolve(Scope::Reader, Key::Char('}'), &ring), Some(Verb::NextNote));
    }

    #[test]
    fn a_ticket_ask_takes_a_picture_and_a_column_ask_does_not() {
        let room =
            Ctx { editing: true, editor_body: true, editor_asking: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('v'), &room), None);
        assert_eq!(hint_for(Scope::Editor, Verb::EditorPaste, &room), None);
        let ticket = Ctx { ask_ticket: true, ..room.clone() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('v'), &ticket), Some(Verb::EditorPaste));
        assert_eq!(hint_for(Scope::Editor, Verb::EditorPaste, &ticket), Some(("^v", "paste")));
        let note = Ctx { editing: true, editor_body: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('v'), &note), Some(Verb::EditorPaste));
        let field = Ctx { prompting: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('v'), &field), None);
        let field = Ctx { prompting: true, ask_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('v'), &field), Some(Verb::EditorPaste));
        let title = Ctx { composing: true, ask_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('v'), &title), None);
    }

    /// The editor owns its keys the way the composer does: the screen keys
    /// under it are letters to type, and its own verbs answer.
    #[test]
    fn the_editor_is_a_barrier() {
        let ctx = Ctx { editing: true, editor_dirty: true, ..Default::default() };
        for k in [Key::Char('q'), Key::Char('?'), Key::Char('u'), Key::Char('j'), Key::Char('n')] {
            assert_eq!(resolve(Scope::Editor, k, &ctx), None, "{k:?} must type, not act");
        }
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('s'), &ctx), Some(Verb::EditorSave));
        // Composing, `^s` keeps the draft and folds back into the small
        // composer (2026-09-04), and it is live before the body is touched —
        // the carried title is not "dirty" against the editor's baseline, and
        // a `Tab` then `^s` with nothing typed used to press nothing.
        let composing = Ctx { editing: true, editor_composing: true, ..Default::default() };
        assert!(!composing.editor_dirty);
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('s'), &composing), Some(Verb::EditorSave));
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSave, &composing), Some(("^s", "save")));
        // A note says the same word, dirty or clean: it saves and leaves.
        let clean_note = Ctx { editing: true, ..Default::default() };
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSave, &clean_note), Some(("^s", "save")));
        let dirty_note = Ctx { editing: true, editor_dirty: true, ..Default::default() };
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSave, &dirty_note), Some(("^s", "save")));
        assert_eq!(resolve(Scope::Editor, Key::Esc, &ctx), Some(Verb::Cancel));
        // `^]` closes too, in both of its spellings.
        assert_eq!(resolve(Scope::Editor, Key::Ctrl(']'), &ctx), Some(Verb::Cancel));
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('5'), &ctx), Some(Verb::Cancel));
        assert_eq!(resolve(Scope::Editor, Key::Enter, &ctx), Some(Verb::EditorNewline));
        assert_eq!(resolve(Scope::Editor, Key::Up, &ctx), Some(Verb::EditorUp));
        assert_eq!(resolve(Scope::Editor, Key::Down, &ctx), Some(Verb::EditorDown));
        assert_eq!(resolve(Scope::Editor, Key::PageUp, &ctx), Some(Verb::PageUp));
        assert_eq!(resolve(Scope::Editor, Key::PageDown, &ctx), Some(Verb::PageDown));
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('u'), &ctx), Some(Verb::EditKillToStart));
        // And with the editor down, its scope answers nothing at all.
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('s'), &Ctx::default()), None);
    }

    #[test]
    fn braces_use_quarter_pages_and_physical_page_keys_use_full_pages() {
        let ctx = Ctx { preview_scrolls: true, ..Default::default() };
        for scope in [Scope::Ticket, Scope::Diff, Scope::Releases] {
            for (key, verb) in [
                (Key::Char('}'), Verb::HalfPageDown),
                (Key::Char('{'), Verb::HalfPageUp),
                (Key::PageDown, Verb::PageDown),
                (Key::PageUp, Verb::PageUp),
            ] {
                assert_eq!(resolve(scope, key, &ctx), Some(verb), "{scope:?} {key:?}");
                if scope == Scope::Ticket {
                    assert_eq!(resolve(scope, key, &Ctx::default()), None);
                }
            }
        }
        let editing = Ctx { editing: true, ..Default::default() };
        for key in [Key::Char('{'), Key::Char('}')] {
            assert_eq!(resolve(Scope::Editor, key, &editing), None, "braces remain text");
        }
    }

    /// T-2029: with the preview full screen there is no rail to walk, so
    /// the arrows are the raised hands and `jk` the rows, and Esc says it
    /// goes back to the page, not to the board.
    #[test]
    fn a_full_screen_preview_walks_hands_on_the_arrows_and_scrolls_on_jk() {
        let page = Ctx { ticket_rail_rows: 4, preview_scrolls: true, ..Default::default() };
        let full = Ctx { page_full: true, page_full_hands: true, page_back: true, ..page.clone() };
        let bare = Ctx { page_full_hands: false, ..full.clone() };
        let says = |c: &Ctx| footer(Scope::Ticket, c, 200);
        assert!(says(&page).starts_with("jk select row"), "{}", says(&page));
        assert!(says(&full).starts_with("s notes ∙ ↑↓ raised hands ∙ jk scroll"));
        assert!(says(&bare).starts_with("s notes ∙ jk scroll"), "{}", says(&bare));
        let on = |c: &Ctx| {
            [Key::Char('j'), Key::Char('k'), Key::Down, Key::Up]
                .map(|k| resolve(Scope::Ticket, k, c).is_some())
        };
        assert_eq!(
            [&page, &full, &bare].map(on),
            [[true; 4], [true; 4], [true, true, false, false]]
        );
        assert_eq!(hint_for(Scope::Ticket, Verb::Back, &page).map(|h| h.1), Some("board"));
        assert_eq!(hint_for(Scope::Ticket, Verb::Back, &full).map(|h| h.1), Some("back"));
    }

    /// T-2180: `s` lists the rail's rows, full screen alone, where the rail
    /// is not there to show them. In a window with no room for the rail the
    /// footer leads with it and the description, and Esc is the board's.
    #[test]
    fn a_page_with_no_room_for_its_rail_has_it_one_key_away() {
        let page = Ctx { page_list_word: "notes, helpers", ..Default::default() };
        let full = Ctx { page_full: true, page_full_hands: true, ..page.clone() };
        let forced = Ctx { page_forced: true, preview_scrolls: true, ..full.clone() };
        let s = |c: &Ctx| resolve(Scope::Ticket, Key::Char('s'), c);
        let list = Some(Verb::PageList);
        assert_eq!([&page, &full, &forced].map(s), [None, list, list]);
        let says = footer(Scope::Ticket, &forced, 200);
        assert!(says.starts_with("s notes, helpers ∙ n describe ∙ jk scroll"), "{says}");
        assert!(!says.contains("raised hands"), "the heading has it: {says}");
        assert_eq!(resolve(Scope::Ticket, Key::Up, &forced), Some(Verb::CursorUp));
        assert_eq!(hint_for(Scope::Ticket, Verb::Back, &forced).map(|h| h.1), Some("board"));
        assert_eq!(resolve(Scope::PageList, Key::Char('s'), &forced), Some(Verb::Back));
    }

    /// T-2035: `h` `l` and their arrows are the person's messages, only full
    /// screen and only where the conversation has some.
    #[test]
    fn h_and_l_walk_the_persons_messages_full_screen_alone() {
        let page = Ctx { page_full_prompts: true, ..Default::default() };
        let full = Ctx { page_full: true, ..page.clone() };
        let bare = Ctx { page_full_prompts: false, ..full.clone() };
        let (prev, next) = (Some(Verb::PromptPrev), Some(Verb::PromptNext));
        let keys = [Key::Char('h'), Key::Left, Key::Char('l'), Key::Right];
        let on = |c: &Ctx| keys.map(|k| resolve(Scope::Ticket, k, c));
        assert_eq!([&page, &full, &bare].map(on), [[None; 4], [prev, prev, next, next], [None; 4]]);
        let hint = |c: &Ctx| hint_for(Scope::Ticket, Verb::PromptPrev, c);
        assert_eq!([&page, &full, &bare].map(hint), [None, Some(("hl", "your messages")), None]);
        assert!(!footer(Scope::Ticket, &full, 200).contains("your messages"), "on the heading");
    }

    #[test]
    fn right_bracket_jumps_to_bottom_of_a_scrollable_ticket_preview() {
        let scrollable = Ctx { preview_scrolls: true, ..Default::default() };
        let bracket = Key::Char(']');
        assert_eq!(resolve(Scope::Ticket, bracket, &scrollable), Some(Verb::Foot));
        assert_eq!(resolve(Scope::Ticket, Key::End, &scrollable), Some(Verb::Foot));
        assert_eq!(resolve(Scope::Ticket, bracket, &Ctx::default()), None);
        // On a focused hand `]` is the foot, scrolling or not (T-1963; T-1919
        // made it `}`), and End stays the foot's, unbound where the reply fits.
        let hand = Ctx { hand_focused: true, ..Default::default() };
        let both = Ctx { hand_focused: true, ..scrollable.clone() };
        for ctx in [&hand, &both] {
            assert_eq!(resolve(Scope::Ticket, bracket, ctx), Some(Verb::Foot));
            assert_eq!(resolve(Scope::Ticket, Key::Char('}'), ctx), Some(Verb::HalfPageDown));
            assert_ne!(hint_for(Scope::Ticket, Verb::HalfPageDown, ctx).map(|h| h.0), Some("]"));
        }
        assert_eq!(hint_for(Scope::Ticket, Verb::HalfPageDown, &hand), Some(("}", "leave hand")));
        assert_eq!(resolve(Scope::Ticket, Key::End, &hand), None);
        assert_eq!(resolve(Scope::Ticket, Key::End, &both), Some(Verb::Foot));
        // The pill's `]`: the foot's spelling where no hand is focused.
        assert_eq!(hint_for(Scope::Ticket, Verb::Foot, &scrollable), Some(("]", "jump to bottom")));
        assert_eq!(hint_for(Scope::Ticket, Verb::Foot, &both), None);
    }

    /// `^g` opens the user's own editor on the body, and the footer names
    /// which one. With no editor word (every test app) the key is inert and
    /// unhinted, so a developer's `$EDITOR` never reaches a golden; and it
    /// is the editor's key, not the one-line composer's.
    #[test]
    fn ctrl_g_hands_the_body_to_the_users_editor() {
        let wired = Ctx { editing: true, editor_word: "nvim", ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('g'), &wired), Some(Verb::EditorExternal));
        assert_eq!(hint_for(Scope::Editor, Verb::EditorExternal, &wired), Some(("^g", "nvim")));
        let composing = Ctx { editor_composing: true, ..wired };
        assert_eq!(
            resolve(Scope::Editor, Key::Ctrl('g'), &composing),
            Some(Verb::EditorExternal),
            "the composer's description takes the same road"
        );
        let unwired = Ctx { editing: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('g'), &unwired), None);
        assert_eq!(hint_for(Scope::Editor, Verb::EditorExternal, &unwired), None);
        // A selected note or `CROWN.md` on the ticket page, and the note
        // reader, take the key too (T-2057); a viewer writes nothing.
        let note = Ctx { sel_note: true, editor_word: "nvim", ..Default::default() };
        let doc = Ctx { sel_crown_doc: true, editor_word: "nvim", ..Default::default() };
        for (scope, ctx) in [(Scope::Ticket, &note), (Scope::Ticket, &doc), (Scope::Reader, &note)]
        {
            assert_eq!(resolve(scope, Key::Ctrl('g'), ctx), Some(Verb::EditorExternal));
            assert_eq!(hint_for(scope, Verb::EditorExternal, ctx), Some(("^g", "nvim")));
            let view = Ctx { team_viewer: true, ..ctx.clone() };
            assert_eq!(resolve(scope, Key::Ctrl('g'), &view), None);
            let unwired = Ctx { editor_word: "", ..ctx.clone() };
            assert_eq!(resolve(scope, Key::Ctrl('g'), &unwired), None);
        }
        let line = footer(Scope::Ticket, &note, 80);
        assert!(line.contains("enter edit note ∙ d delete note ∙ ^g nvim"), "{line}");
        let session = Ctx { sel_session: true, editor_word: "nvim", ..Default::default() };
        assert_eq!(resolve(Scope::Ticket, Key::Ctrl('g'), &session), None);
        let hand = Ctx { reader_hand: true, ..note.clone() };
        assert_eq!(resolve(Scope::Reader, Key::Ctrl('g'), &hand), None, "the agent's words");
        // A hand's fields (T-2060): the answer, the question back, the note.
        let answering = Ctx { answer_typing: true, editor_word: "nvim", ..Default::default() };
        for scope in [Scope::Clarify, Scope::AnswerNote] {
            assert_eq!(resolve(scope, Key::Ctrl('g'), &answering), Some(Verb::EditorExternal));
            assert_eq!(hint_for(scope, Verb::EditorExternal, &answering), Some(("^g", "nvim")));
            assert_eq!(resolve(scope, Key::Ctrl('g'), &Ctx::default()), None);
        }
        let one_line = Ctx { composing: true, editor_word: "nvim", ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('g'), &one_line), None);
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('g'), &Ctx::default()), None);
    }

    /// `^s` says `save` and is always live in the editor: it saves what
    /// there is and leaves (2026-09-04 — it used to be inert on a clean note
    /// and say `tell claude` on a saved one; telling is `^S` now).
    #[test]
    fn ctrl_s_says_save_and_always_leaves() {
        let dirty = Ctx { editing: true, editor_dirty: true, ..Default::default() };
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSave, &dirty), Some(("^s", "save")));
        let clean = Ctx { editing: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('s'), &clean), Some(Verb::EditorSave));
        assert_eq!(hint_for(Scope::Editor, Verb::EditorSave, &clean), Some(("^s", "save")));
        assert_eq!(resolve(Scope::Board, Key::Ctrl('s'), &Ctx::default()), None);
        // Enter's word is the title's: it is the way down. In the body it is
        // silent — a newline needs no teaching.
        assert_eq!(
            hint_for(Scope::Editor, Verb::EditorNewline, &clean),
            Some(("enter", "to body"))
        );
        let body = Ctx { editing: true, editor_body: true, ..Default::default() };
        assert_eq!(hint_for(Scope::Editor, Verb::EditorNewline, &body), None);
    }

    /// Every binding is spelled and (unless deliberately silent) described.
    #[test]
    fn every_binding_is_spelled() {
        let ctx = Ctx::default();
        for scope in Scope::ALL {
            for b in bindings(scope) {
                assert!(!b.show.is_empty(), "{:?} in {scope:?} has no spelling", b.verb);
                assert!(!b.keys.is_empty(), "{:?} in {scope:?} binds nothing", b.verb);
                // A prio'd binding must say something, or the footer would
                // render a bare key with no meaning.
                if b.prio > 0 {
                    assert!(
                        !(b.hint)(&ctx).is_empty() || !(b.avail)(&ctx),
                        "{:?} in {scope:?} is in the footer with no hint",
                        b.verb
                    );
                }
            }
        }
    }

    /// The user's rule, encoded: with nothing selected, the board offers no
    /// verb that needs a selection. This is the test that would have caught
    /// "move" being hinted on an empty column.
    #[test]
    fn empty_board_hints_nothing_that_needs_a_ticket() {
        let ctx = Ctx { multi_column: true, ..Default::default() };
        let items = footer_items(Scope::Board, &ctx);
        let shown: Vec<&str> = items.iter().map(|b| b.show).collect();
        for absent in ["> <", "r", "d", "a", "c", "s", "x", "n", "N", "enter"] {
            assert!(!shown.contains(&absent), "{absent} hinted with no ticket selected: {shown:?}");
        }
        assert!(shown.contains(&"o"), "open-ticket must always be offered: {shown:?}");
        // The quit left the FOOTER, not the board: it still resolves and the
        // overlay still names it. The menu's `esc` is back, in the footer's
        // RIGHT cluster beside `? keys` (T-158) — the app keys, apart from
        // the card's, so the board's one door is named without competing
        // with the selection.
        let named = |k: &str| {
            overlay(Scope::Board, &ctx).iter().any(|(_, ks)| ks.iter().any(|(s, _)| *s == k))
        };
        assert!(!shown.contains(&"q"), "q is overlay-only: {shown:?}");
        assert!(named("q"), "the overlay is the complete answer and must name q");
        let (own, app) = footer_split(Scope::Board, &ctx);
        let right: Vec<&str> = app.iter().map(|b| b.show).collect();
        assert_eq!(right, vec!["esc", "?"], "the right cluster is the app's keys, in order");
        assert!(own.iter().all(|b| b.group != Group::App), "no app key in the left cluster");
        assert_eq!(resolve(Scope::Board, Key::Esc, &ctx), Some(Verb::Menu));
        assert_eq!(resolve(Scope::Board, Key::Char('q'), &ctx), Some(Verb::Quit));
        assert_eq!(resolve(Scope::Board, Key::Ctrl('c'), &ctx), Some(Verb::Quit));
    }

    /// And the other half: an unavailable key is inert, not merely unhinted.
    #[test]
    fn unavailable_keys_do_nothing() {
        let empty = Ctx { multi_column: true, ..Default::default() };
        for k in [
            Key::Char('>'),
            Key::Char('r'),
            Key::Char('d'),
            Key::Char('c'),
            Key::Char('n'),
            Key::Char('z'),
        ] {
            assert_eq!(resolve(Scope::Board, k, &empty), None, "{k:?} acted with no ticket");
        }
        let selected = Ctx { has_ticket: true, multi_column: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('>'), &selected), Some(Verb::Grab));
        // One column: nowhere to move to, so the grab stays inert.
        let one_col = Ctx { has_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('>'), &one_col), None);
    }

    /// `.` is bound to nothing until there is something to repeat, and its
    /// hint appears on exactly the same condition — the footer cannot offer a
    /// repeat of an action that was never taken.
    #[test]
    fn repeat_is_unbound_until_there_is_something_to_repeat() {
        let selected = Ctx { has_ticket: true, multi_column: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('.'), &selected), None);
        assert_eq!(hint_for(Scope::Board, Verb::Repeat, &selected), None);
        let armed = Ctx { can_repeat: true, repeat_word: "move again", ..selected };
        assert_eq!(resolve(Scope::Board, Key::Char('.'), &armed), Some(Verb::Repeat));
        assert_eq!(hint_for(Scope::Board, Verb::Repeat, &armed), Some((".", "move again")));
        // A repeat needs a card under the cursor like every other card verb.
        let no_card = Ctx { has_ticket: false, ..armed.clone() };
        assert_eq!(resolve(Scope::Board, Key::Char('.'), &no_card), None);
        // And it is the board's key alone: the ticket screen has no move to
        // repeat, so `.` must not reach it through the global scope.
        assert_eq!(resolve(Scope::Ticket, Key::Char('.'), &armed), None);
    }

    #[test]
    fn only_a_selected_editable_note_can_be_deleted_from_the_page() {
        let note = Ctx { sel_note: true, has_worktree: true, ..Default::default() };
        let view = Ctx { team_viewer: true, ..note.clone() };
        let session = Ctx { sel_session: true, ..Default::default() };
        for ctx in [&session, &view, &note] {
            assert_eq!(resolve(Scope::Ticket, Key::Char('a'), ctx), None);
            assert_eq!(resolve(Scope::Ticket, Key::Char('z'), ctx), None);
            let editable = ctx.sel_note && !ctx.team_viewer;
            assert_eq!(
                resolve(Scope::Ticket, Key::Char('d'), ctx),
                editable.then_some(Verb::DeletePrefix)
            );
            assert_eq!(
                hint_for(Scope::Ticket, Verb::DeletePrefix, ctx),
                editable.then_some(("d", "delete note"))
            );
        }
        let busy = Ctx {
            ticket_has_sessions: true,
            ticket_rail_rows: 3,
            ticket_queued: true,
            ticket_links: true,
            can_undo: true,
            undo_word: "undo archive",
            ..note.clone()
        };
        let line = footer(Scope::Ticket, &busy, 80);
        assert!(line.contains("enter edit note ∙ d delete note"), "{line}");
        assert_eq!(resolve(Scope::DeleteChord, Key::Char('D'), &note), None);
        assert_eq!(resolve(Scope::Ticket, Key::Char('n'), &note), Some(Verb::NoteEdit));
        assert_eq!(hint_for(Scope::Ticket, Verb::NoteEdit, &note), None);
        assert_eq!(hint_for(Scope::Ticket, Verb::Act, &note), Some(("enter", "edit note")));
    }

    /// The collisions this rework existed to remove. Each of these keys used
    /// to mean two different things depending on the screen.
    #[test]
    fn one_verb_one_key_across_screens() {
        let ctx = Ctx {
            has_ticket: true,
            ticket_has_sessions: true,
            ticket_rail_rows: 2,
            sel_session: true,
            multi_column: true,
            has_worktree: true,
            merge_actionable: true,
            merge_word: "merge",
            git_repo: true,
            ..Default::default()
        };
        for (key, verb) in [
            (Key::Char('c'), Verb::CopyTicket),
            (Key::Char('r'), Verb::Rename),
            (Key::Char('x'), Verb::Sleep),
            (Key::Char('n'), Verb::NoteEdit),
            // One verb, two subjects: the board's `v` diffs the checkout, the
            // ticket page's diffs that ticket's branch (T-221). What differs
            // is what the screen is about, never what the key means.
            (Key::Char('v'), Verb::OpenDiff),
        ] {
            assert_eq!(resolve(Scope::Board, key, &ctx), Some(verb), "board {key:?}");
            assert_eq!(resolve(Scope::Ticket, key, &ctx), Some(verb), "ticket {key:?}");
        }
        // `m` is merge and nothing else, on both screens (T-697) — the board
        // grab is `>` / `<`.
        assert_eq!(resolve(Scope::Ticket, Key::Char('m'), &ctx), Some(Verb::Merge));
        assert_eq!(resolve(Scope::Board, Key::Char('m'), &ctx), Some(Verb::Merge));
        // Merge stays pressable when it cannot merge, so it can say why — but
        // it is not hinted then, which is the invariant that matters.
        let quiet = Ctx { has_worktree: true, ..Default::default() };
        assert_eq!(resolve(Scope::Ticket, Key::Char('m'), &quiet), Some(Verb::Merge));
        assert_eq!(hint_for(Scope::Ticket, Verb::Merge, &quiet), None);
        assert!(hint_for(Scope::Ticket, Verb::Merge, &ctx).is_some());
        // The board's `m` keeps the ticket page's bargain on its card, and is
        // inert on an empty column, where it has no subject to answer for.
        let card = Ctx { has_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('m'), &card), Some(Verb::Merge));
        assert_eq!(hint_for(Scope::Board, Verb::Merge, &card), None);
        assert_eq!(hint_for(Scope::Board, Verb::Merge, &ctx), Some(("m", "merge")));
        assert_eq!(resolve(Scope::Board, Key::Char('m'), &Ctx::default()), None);
        // Kill is gone entirely: `x` is the only way to stop a session, and it
        // is reversible.
        assert!(!bindings(Scope::Ticket)
            .iter()
            .any(|b| b.class == Class::Arm && b.verb == Verb::Sleep));
    }

    /// The board's `v` needs a repository under it, and says so by being
    /// inert — the "a key that is hinted works" clause. The ticket page's `v`
    /// keeps its own gate, which is a worktree, not a checkout.
    #[test]
    fn v_needs_a_repository_and_is_the_same_verb_on_both_screens() {
        let bare = Ctx { has_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('v'), &bare), None, "no repo, no diff");
        assert_eq!(hint_for(Scope::Board, Verb::OpenDiff, &bare), None);

        let repo = Ctx { git_repo: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('v'), &repo), Some(Verb::OpenDiff));
        assert_eq!(hint_for(Scope::Board, Verb::OpenDiff, &repo), Some(("v", "diff")));
        // A card under the cursor changes nothing: the board's `v` is the
        // repository's, whatever the cursor is over.
        let carded = Ctx { git_repo: true, has_ticket: true, has_worktree: true, ..repo.clone() };
        assert_eq!(resolve(Scope::Board, Key::Char('v'), &carded), Some(Verb::OpenDiff));

        // The ticket page reads the worktree, not the checkout.
        let wt = Ctx { has_worktree: true, ..Default::default() };
        assert_eq!(resolve(Scope::Ticket, Key::Char('v'), &wt), Some(Verb::OpenDiff));
        assert_eq!(resolve(Scope::Ticket, Key::Char('v'), &repo), None, "a repo is not a branch");

        // It is a view, not a branch action: the board has no other Worktree
        // binding and must not grow a one-row BRANCH section in `?`.
        let b = bindings(Scope::Board).iter().find(|b| b.verb == Verb::OpenDiff).unwrap();
        assert_eq!(b.group, Group::View);
        assert!(!b.mutates, "a diff reads and nothing else");
    }

    #[test]
    fn x_says_what_it_will_do_to_the_row_under_it() {
        let live = Ctx { sel_session: true, ..Default::default() };
        let asleep = Ctx { sel_session: true, sel_sleeping: true, ..Default::default() };
        let corpse = Ctx { sel_session: true, sel_dead: true, ..Default::default() };
        for c in [&live, &asleep] {
            assert_eq!(resolve(Scope::Ticket, Key::Char('x'), c), Some(Verb::Sleep));
        }
        assert_eq!(hint_for(Scope::Ticket, Verb::Sleep, &live), Some(("x", "sleep")));
        // A sleeper's `x` wakes but is not hinted: `enter` on the row says
        // "wake" already.
        assert_eq!(hint_for(Scope::Ticket, Verb::Sleep, &asleep), None);
        assert_eq!(hint_for(Scope::Ticket, Verb::Act, &asleep), Some(("enter", "wake")));
        assert_eq!(resolve(Scope::Ticket, Key::Char('x'), &corpse), None);
        assert_eq!(hint_for(Scope::Ticket, Verb::Sleep, &corpse), None);
        assert_eq!(hint_for(Scope::Ticket, Verb::Act, &corpse), Some(("enter", "resume")));
        // Nothing is offered when nothing is selected.
        assert_eq!(hint_for(Scope::Ticket, Verb::Sleep, &Ctx::default()), None);
    }

    /// Deleting takes two deliberate presses, and the branch-discarding form
    /// is only reachable from inside the chord.
    #[test]
    fn delete_is_a_chord() {
        let ctx = Ctx { has_ticket: true, has_worktree: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('d'), &ctx), Some(Verb::DeletePrefix));
        assert_eq!(resolve(Scope::DeleteChord, Key::Char('d'), &ctx), Some(Verb::Delete));
        assert_eq!(resolve(Scope::DeleteChord, Key::Char('D'), &ctx), Some(Verb::DeleteDiscard));
        // No worktree, no discard form.
        let bare = Ctx { has_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::DeleteChord, Key::Char('D'), &bare), None);
        // A stray key inside the chord resolves to nothing, so the handler
        // cancels rather than acting.
        assert_eq!(resolve(Scope::DeleteChord, Key::Char('x'), &ctx), None);
        // On a column header the same chord deletes the COLUMN (T-117), and
        // says so; the discard form needs a worktree, which a header lacks.
        let header = Ctx { col_header: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('d'), &header), Some(Verb::DeletePrefix));
        assert_eq!(
            hint_for(Scope::Board, Verb::DeletePrefix, &header),
            Some(("d", "delete column"))
        );
        assert_eq!(
            hint_for(Scope::DeleteChord, Verb::Delete, &header),
            Some(("d", "delete column"))
        );
        assert_eq!(resolve(Scope::DeleteChord, Key::Char('D'), &header), None);
    }

    /// The column dialog's `Sort once` row owns `h` and `l` (T-117): they step
    /// the order and Enter runs it, and on every other row the two keys are
    /// inert and unhinted, so the list's vertical shape stays a list.
    #[test]
    fn the_sort_row_owns_h_and_l() {
        let sort = Ctx { col_on_sort: true, ..Default::default() };
        let other = Ctx::default();
        assert_eq!(resolve(Scope::ColumnSettings, Key::Char('l'), &sort), Some(Verb::CursorRight));
        assert_eq!(resolve(Scope::ColumnSettings, Key::Char('h'), &sort), Some(Verb::CursorLeft));
        assert_eq!(resolve(Scope::ColumnSettings, Key::Right, &sort), Some(Verb::CursorRight));
        assert_eq!(resolve(Scope::ColumnSettings, Key::Char('l'), &other), None);
        assert_eq!(hint_for(Scope::ColumnSettings, Verb::CursorLeft, &other), None);
        assert_eq!(hint_for(Scope::ColumnSettings, Verb::Act, &sort), Some(("enter", "sort now")));
        assert_eq!(hint_for(Scope::ColumnSettings, Verb::Act, &other), Some(("enter", "choose")));
        // A new column has its Name row and nothing else until it exists.
        let fresh = Ctx { col_new: true, ..Default::default() };
        let rows: Vec<Verb> = column_items(&fresh).iter().map(|m| m.verb).collect();
        assert_eq!(rows, vec![Verb::ColumnName]);
        // `Last box ticked` is the eighteenth (T-2065).
        assert_eq!(column_items(&other).len(), 18);
        assert!(column_items(&other).iter().any(|m| m.verb == Verb::ColumnOnTicked));
        // The Width row stands once column widths are on (T-1135).
        let widths = Ctx { column_widths: true, ..Default::default() };
        assert_eq!(column_items(&widths).len(), 19);
        assert!(column_items(&widths).iter().any(|m| m.verb == Verb::ColumnWidth));
        assert!(!column_items(&other).iter().any(|m| m.verb == Verb::ColumnWidth));
        assert!(!column_items(&other).iter().any(|m| m.verb == Verb::ColumnName));
        let agents = Ctx { column_agents: true, ..Default::default() };
        assert_eq!(
            column_items(&agents).iter().map(|m| m.verb).collect::<Vec<_>>(),
            [Verb::ColumnClaudeMode, Verb::ColumnTools, Verb::ColumnSleepAfter]
        );
        // A Codex-only board parks its agents by the same timer (T-828), so
        // the row and the door's word for it stay (T-849).
        let codex = Ctx {
            column_agents: true,
            claude_unused: true,
            codex_in_use: true,
            col_sleep_after: 30,
            ..Default::default()
        };
        assert_eq!(
            column_items(&codex).iter().map(|m| m.verb).collect::<Vec<_>>(),
            [
                Verb::ColumnCodexSandbox,
                Verb::ColumnCodexApproval,
                Verb::ColumnTools,
                Verb::ColumnSleepAfter
            ]
        );
        let door = Ctx { column_agents: false, ..codex };
        assert!(
            matches!(value(Verb::ColumnAgentBehaviour, &door), Some(Value::Door(d)) if d.ends_with("sleep 30 min"))
        );
        // agy's row stands only where a tier uses agy (T-1234), and an
        // agy-only board's door names its mode.
        assert!(!column_items(&agents).iter().any(|m| m.verb == Verb::ColumnAgyMode));
        let agy = Ctx {
            column_agents: true,
            claude_unused: true,
            agy_in_use: true,
            col_agy_mode_word: "plan",
            ..Default::default()
        };
        assert_eq!(
            column_items(&agy).iter().map(|m| m.verb).collect::<Vec<_>>(),
            [Verb::ColumnAgyMode, Verb::ColumnTools, Verb::ColumnSleepAfter]
        );
        let door = Ctx { column_agents: false, ..agy };
        assert!(
            matches!(value(Verb::ColumnAgentBehaviour, &door), Some(Value::Door(d)) if d.starts_with("agy plan ∙ "))
        );
    }

    /// The column dialog reads as a Settings page (T-806): every row past
    /// the Name field has a value beside its name and the name says no
    /// state of its own, and a section is one run of rows — a heading the
    /// list left would come back as a second heading of the same name.
    #[test]
    fn every_column_row_has_a_value_and_one_section() {
        let all = Ctx { codex_in_use: true, agy_in_use: true, ..Default::default() };
        for agents in [false, true] {
            let ctx = Ctx { column_agents: agents, ..all.clone() };
            let rows = column_items(&ctx);
            let mut seen: Vec<Option<&str>> = Vec::new();
            for m in &rows {
                let label = (m.label)(&ctx);
                assert!(value(m.verb, &ctx).is_some(), "{label} has no value");
                assert!(!label.contains(':'), "{label} spells its value");
                let g = column_group(m.verb);
                if seen.last() != Some(&g) {
                    assert!(!seen.contains(&g), "{g:?} is split around {label}");
                    seen.push(g);
                }
            }
        }
        // The card's own moves sit beside its way in, not behind the door.
        let main = column_items(&all);
        let at = |v: Verb| main.iter().position(|m| m.verb == v).unwrap();
        assert_eq!(column_group(Verb::ColumnOnDone), Some("GOING OUT"));
        assert_eq!(at(Verb::ColumnOnWorking), at(Verb::ColumnRequiresTicked) + 1);
    }

    /// A column header is a cursor position (T-117): over an empty column it
    /// adds exactly the four column verbs — settings, rename, move, delete —
    /// and the column-end walk (T-1777: `}` to its last card, `{` to the
    /// column above), and nothing a ticket needs, so `x`, `a`, `z`, tags,
    /// `c`, `s` and the rest stay as inert as they are on an empty column.
    #[test]
    fn a_header_offers_exactly_the_column_verbs() {
        let header =
            Ctx { col_header: true, multi_column: true, can_nudge: true, ..Default::default() };
        let empty = Ctx { col_header: false, can_nudge: false, ..header.clone() };
        let mut added: Vec<Verb> = Vec::new();
        for b in bindings(Scope::Board) {
            if (b.avail)(&header) && !(b.avail)(&empty) {
                added.push(b.verb);
            }
        }
        added.sort_by_key(|v| format!("{v:?}"));
        assert_eq!(
            added,
            vec![Verb::Act, Verb::ColumnEndDown, Verb::DeletePrefix, Verb::Nudge, Verb::Rename]
        );
        assert_eq!(hint_for(Scope::Board, Verb::Act, &header), Some(("enter", "column settings")));
        assert_eq!(hint_for(Scope::Board, Verb::Rename, &header), Some(("r", "rename column")));
        assert_eq!(hint_for(Scope::Board, Verb::Nudge, &header), Some(("HJKL", "move column")));
        let shown: Vec<&str> = footer_items(Scope::Board, &header).iter().map(|b| b.show).collect();
        for k in ["enter", "r", "HJKL", "o"] {
            assert!(shown.contains(&k), "{k} belongs on a header's footer: {shown:?}");
        }
        for k in ["x", "a", "z", "tab", "^t", "c", "s", "space", "> <", "shift+enter", "1-0"] {
            assert!(!shown.contains(&k), "{k} needs a ticket: {shown:?}");
        }
        // And on a header the ticket verbs are inert, not merely unhinted.
        for k in [Key::Char('x'), Key::Char('a'), Key::Char('z'), Key::Char('c'), Key::Char('s')] {
            assert_eq!(resolve(Scope::Board, k, &header), None, "{k:?}");
        }
        // T-378: where the terminal spells Shift+Enter, a column header
        // offers the column-wide ask — the same verb the card has, widened,
        // so the `added` list above is unchanged. An EMPTY COLUMN offers
        // nothing; a column of empty seats offers the key and starts them
        // (T-405).
        let rich = Ctx { rich_keys: true, col_live: 2, ..header.clone() };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &rich), Some(Verb::Prompt));
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &rich),
            Some(("shift+enter", "ask every agent"))
        );
        let shown: Vec<&str> = footer_items(Scope::Board, &rich).iter().map(|b| b.show).collect();
        assert!(shown.contains(&"shift+enter"), "{shown:?}");
        // The words never name the provider (T-406), whichever is default.
        let codex = Ctx { agent_provider: AgentProvider::Codex, ..rich.clone() };
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &codex),
            Some(("shift+enter", "ask every agent"))
        );
        // A seat on its plan dialog in the column (T-429): the hint says
        // the extra thing the press does, the way a card's does.
        let plans = Ctx { col_plan_able: true, ..rich.clone() };
        assert_eq!(
            hint_for(Scope::Board, Verb::Prompt, &plans),
            Some(("shift+enter", "accept plans + ask"))
        );
        let empty_column = Ctx { col_live: 0, ..rich.clone() };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &empty_column), None);
        assert_eq!(hint_for(Scope::Board, Verb::Prompt, &empty_column), None);
        let legacy = Ctx { rich_keys: false, ..rich };
        assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &legacy), None);
    }

    /// The board's own top row (T-305) is a cursor position one step above a
    /// column header, and it owns its walk and no more: `j` back into the
    /// column, `h`/`l` off either end down onto the board (T-681), Enter on
    /// the one section that is focusable, Esc to pop. Nothing is above it,
    /// and it is a board scope, so `?` and the app keys reach it while the
    /// board's own selection keys do not.
    #[test]
    fn the_top_row_owns_its_walk() {
        let repo = Ctx { git_repo: true, ..Default::default() };
        assert_eq!(resolve(Scope::Header, Key::Char('j'), &repo), Some(Verb::CursorDown));
        assert_eq!(resolve(Scope::Header, Key::Down, &repo), Some(Verb::CursorDown));
        assert_eq!(resolve(Scope::Header, Key::Enter, &repo), Some(Verb::Act));
        assert_eq!(hint_for(Scope::Header, Verb::Act, &repo), Some(("enter", "diff")));
        assert_eq!(resolve(Scope::Header, Key::Esc, &repo), Some(Verb::Back));
        assert_eq!(resolve(Scope::Header, Key::Char('?'), &repo), Some(Verb::Help));
        // One section: sideways is the way down, and nothing is above the top.
        for (k, verb) in [
            (Key::Char('h'), Verb::CursorLeft),
            (Key::Left, Verb::CursorLeft),
            (Key::Char('l'), Verb::CursorRight),
            (Key::Right, Verb::CursorRight),
        ] {
            assert_eq!(resolve(Scope::Header, k, &repo), Some(verb), "{k:?}");
            // Silent: `j` already says the way down.
            assert_eq!(hint_for(Scope::Header, verb, &repo), None);
        }
        for k in [Key::Char('k'), Key::Up] {
            assert_eq!(resolve(Scope::Header, k, &repo), None, "{k:?}");
        }
        // The board's own keys are the board's; none of them reaches up here.
        let full = Ctx { has_ticket: true, multi_column: true, ..repo.clone() };
        for k in [Key::Char('o'), Key::Char('v'), Key::Char('r'), Key::Char('d'), Key::Char('x')] {
            assert_eq!(resolve(Scope::Header, k, &full), None, "{k:?}");
        }
        // Enter is gated the way the board's `v` is: no repository, no clause
        // to stand on, so nothing to read.
        let bare = Ctx::default();
        assert_eq!(resolve(Scope::Header, Key::Enter, &bare), None);
        assert_eq!(hint_for(Scope::Header, Verb::Act, &bare), None);
        let shown: Vec<&str> = footer_items(Scope::Header, &repo).iter().map(|b| b.show).collect();
        assert_eq!(shown, vec!["j", "enter", "esc", "?"]);
    }

    /// The merge dialog (T-431) is a chord tail: `m` performs what it names,
    /// Esc and `q` decline, anything else resolves to nothing (and cancels).
    /// Every key is withheld while `merge_confirm` is empty — the merge is
    /// running — so the frame's edge goes quiet for exactly that wait.
    #[test]
    fn the_merge_dialog_is_a_barrier_with_one_verb_and_a_way_out() {
        let open = Ctx { merge_confirm: "merge", ..Default::default() };
        assert_eq!(resolve(Scope::MergeChord, Key::Char('m'), &open), Some(Verb::MergeConfirm));
        assert_eq!(hint_for(Scope::MergeChord, Verb::MergeConfirm, &open), Some(("m", "merge")));
        assert_eq!(resolve(Scope::MergeChord, Key::Esc, &open), Some(Verb::Cancel));
        assert_eq!(resolve(Scope::MergeChord, Key::Char('q'), &open), Some(Verb::Cancel));
        assert_eq!(hint_for(Scope::MergeChord, Verb::Cancel, &open), Some(("esc", "cancel")));
        let first = Ctx { merge_confirm: "send it", ..Default::default() };
        assert_eq!(hint_for(Scope::MergeChord, Verb::Cancel, &first), Some(("esc", "skip")));
        let told = Ctx { merge_confirm: "tell it again", ..Default::default() };
        assert_eq!(hint_for(Scope::MergeChord, Verb::Cancel, &told), Some(("esc", "not now")));
        for k in [Key::Char('j'), Key::Char('?'), Key::Enter, Key::Char('d')] {
            assert_eq!(resolve(Scope::MergeChord, k, &open), None, "{k:?} is a barrier");
        }
        let running = Ctx::default();
        assert_eq!(resolve(Scope::MergeChord, Key::Char('m'), &running), None);
        assert_eq!(resolve(Scope::MergeChord, Key::Esc, &running), None);
        assert!(footer_items(Scope::MergeChord, &running).is_empty());
        assert_eq!(Scope::MergeChord.word(), "MERGE");
        assert_eq!(Scope::MergeChord.parent(), None);
    }

    #[test]
    fn wake_header_navigation_and_settings_target_follow_the_selection() {
        let git = Ctx { git_repo: true, keep_awake: true, ..Default::default() };
        for key in [Key::Char('l'), Key::Right] {
            assert_eq!(resolve(Scope::Header, key, &git), Some(Verb::CursorRight));
        }
        assert_eq!(hint_for(Scope::Header, Verb::Act, &git), Some(("enter", "diff")));
        let awake = Ctx { header_chip: HeaderChip::Awake, ..git.clone() };
        for key in [Key::Char('h'), Key::Left] {
            assert_eq!(resolve(Scope::Header, key, &awake), Some(Verb::CursorLeft));
        }
        assert_eq!(resolve(Scope::Header, Key::Enter, &awake), Some(Verb::Act));
        assert_eq!(
            hint_for(Scope::Header, Verb::Act, &awake),
            Some(("enter", "keep awake settings"))
        );
        let alone = Ctx { git_repo: false, ..awake.clone() };
        assert_eq!(resolve(Scope::Header, Key::Enter, &alone), Some(Verb::Act));
        assert_eq!(resolve(Scope::Header, Key::Left, &alone), Some(Verb::CursorLeft));
        let disabled = Ctx { keep_awake: false, ..alone };
        assert_eq!(resolve(Scope::Header, Key::Enter, &disabled), None);
        assert_eq!(SettingsSection::for_verb(Verb::KeepAwake), SettingsSection::Behaviour);
    }

    #[test]
    fn header_remote_chip_is_reached_by_its_neighbours_and_named_in_their_hints() {
        let all = Ctx { git_repo: true, keep_awake: true, remote_mark: true, ..Default::default() };
        let awake = Ctx { header_chip: HeaderChip::Awake, ..all.clone() };
        assert_eq!(hint_for(Scope::Header, Verb::CursorLeft, &awake), Some(("h", "repository")));
        assert_eq!(
            hint_for(Scope::Header, Verb::CursorRight, &awake),
            Some(("l", "remote control"))
        );
        let remote = Ctx { header_chip: HeaderChip::Remote, ..all.clone() };
        assert_eq!(hint_for(Scope::Header, Verb::CursorLeft, &remote), Some(("h", "keep awake")));
        assert_eq!(
            resolve(Scope::Header, Key::Char('l'), &remote),
            Some(Verb::CursorRight),
            "the right edge steps down"
        );
        assert_eq!(hint_for(Scope::Header, Verb::CursorRight, &remote), None, "silently");
        assert_eq!(resolve(Scope::Header, Key::Enter, &remote), Some(Verb::Act));
        assert_eq!(hint_for(Scope::Header, Verb::Act, &remote), Some(("enter", "remote control")));
        // An absent chip between two drawn ones is stepped over.
        let no_awake = Ctx { keep_awake: false, ..all.clone() };
        assert_eq!(
            hint_for(Scope::Header, Verb::CursorRight, &no_awake),
            Some(("l", "remote control"))
        );
        let remote_alone = Ctx { keep_awake: false, ..remote.clone() };
        assert_eq!(
            hint_for(Scope::Header, Verb::CursorLeft, &remote_alone),
            Some(("h", "repository"))
        );
        // Remote Control off: no chip, so the key on it is inert.
        let off = Ctx { remote_mark: false, ..remote };
        assert_eq!(resolve(Scope::Header, Key::Enter, &off), None);
        assert_eq!(resolve(Scope::Header, Key::Char('l'), &awake), Some(Verb::CursorRight));
        let awake_off = Ctx { remote_mark: false, ..awake };
        // Awake is the right end now: `l` steps down, and says nothing.
        assert_eq!(resolve(Scope::Header, Key::Char('l'), &awake_off), Some(Verb::CursorRight));
        assert_eq!(hint_for(Scope::Header, Verb::CursorRight, &awake_off), None);
    }

    /// T-811: the workflow mark is the top row's last chip, reached from
    /// Remote Control's and opening the Merge into row.
    #[test]
    fn header_workflow_chip_is_the_last_and_opens_merge_into() {
        let all =
            Ctx { git_repo: true, remote_mark: true, workflow_mark: true, ..Default::default() };
        let remote = Ctx { header_chip: HeaderChip::Remote, ..all.clone() };
        assert_eq!(hint_for(Scope::Header, Verb::CursorRight, &remote), Some(("l", "merge into")));
        let flow = Ctx { header_chip: HeaderChip::Workflow, ..all.clone() };
        assert_eq!(hint_for(Scope::Header, Verb::CursorLeft, &flow), Some(("h", "remote control")));
        assert_eq!(hint_for(Scope::Header, Verb::CursorRight, &flow), None, "the right edge");
        assert_eq!(resolve(Scope::Header, Key::Enter, &flow), Some(Verb::Act));
        assert_eq!(
            hint_for(Scope::Header, Verb::Act, &flow),
            Some(("enter", "merge into settings"))
        );
        let alone = Ctx { remote_mark: false, ..flow.clone() };
        assert_eq!(hint_for(Scope::Header, Verb::CursorLeft, &alone), Some(("h", "repository")));
        let off = Ctx { workflow_mark: false, ..flow };
        assert_eq!(resolve(Scope::Header, Key::Enter, &off), None);
        assert_eq!(SettingsSection::for_verb(Verb::MergeInto), SettingsSection::Behaviour);
    }

    /// T-905: the linked boards' count is the top row's last chip, after the
    /// workflow's, and its Enter opens the Reaches boards list.
    #[test]
    fn header_links_chip_is_the_last_and_opens_reaches_boards() {
        let all =
            Ctx { git_repo: true, workflow_mark: true, links_mark: true, ..Default::default() };
        let flow = Ctx { header_chip: HeaderChip::Workflow, ..all.clone() };
        assert_eq!(hint_for(Scope::Header, Verb::CursorRight, &flow), Some(("l", "boards")));
        let links = Ctx { header_chip: HeaderChip::Links, ..all.clone() };
        assert_eq!(hint_for(Scope::Header, Verb::CursorLeft, &links), Some(("h", "merge into")));
        assert_eq!(hint_for(Scope::Header, Verb::CursorRight, &links), None, "the right edge");
        assert_eq!(hint_for(Scope::Header, Verb::Act, &links), Some(("enter", "reaches boards")));
        let alone = Ctx { workflow_mark: false, ..links.clone() };
        assert_eq!(hint_for(Scope::Header, Verb::CursorLeft, &alone), Some(("h", "repository")));
        let off = Ctx { links_mark: false, ..links };
        assert_eq!(resolve(Scope::Header, Key::Enter, &off), None);
    }

    /// Archiving takes two presses; restoring takes one. The chord tail binds
    /// nothing but `a`, so any other key inside it cancels.
    #[test]
    fn archive_is_a_chord_but_restore_is_not() {
        let live = Ctx { has_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('a'), &live), Some(Verb::ArchivePrefix));
        assert_eq!(resolve(Scope::ArchiveChord, Key::Char('a'), &live), Some(Verb::Archive));
        assert_eq!(resolve(Scope::ArchiveChord, Key::Char('x'), &live), None);
        // Already archived: still the prefix verb, but the hint says restore
        // and the handler acts at once — one press to undo a mistake.
        let gone = Ctx { has_ticket: true, ticket_archived: true, ..Default::default() };
        assert_eq!(hint_for(Scope::Board, Verb::ArchivePrefix, &gone), Some(("a", "restore")));
        assert_eq!(hint_for(Scope::Board, Verb::ArchivePrefix, &live), Some(("a", "archive")));
    }

    /// A snooze is an archive with a deadline, and it is a chord the same
    /// way: `z` arms, `z` again walks the ring, Enter takes the pick, Esc or
    /// any stray key leaves. The prefix is inert on an archived ticket (`a`
    /// restores there) and on an empty column; the tail names the pick.
    #[test]
    fn snooze_is_a_chord() {
        let live = Ctx { has_ticket: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('z'), &live), Some(Verb::SnoozePrefix));
        assert_eq!(resolve(Scope::Ticket, Key::Char('z'), &live), None);
        let armed = Ctx { has_ticket: true, snooze_word: "tomorrow 9:00", ..Default::default() };
        assert_eq!(resolve(Scope::SnoozeChord, Key::Char('z'), &armed), Some(Verb::SnoozeNext));
        assert_eq!(resolve(Scope::SnoozeChord, Key::Enter, &armed), Some(Verb::SnoozeConfirm));
        assert_eq!(resolve(Scope::SnoozeChord, Key::Esc, &armed), Some(Verb::SnoozeCancel));
        assert_eq!(resolve(Scope::SnoozeChord, Key::Char('x'), &armed), None);
        assert_eq!(resolve(Scope::SnoozeChord, Key::Char('?'), &armed), None, "a barrier");
        assert_eq!(
            hint_for(Scope::SnoozeChord, Verb::SnoozeConfirm, &armed),
            Some(("enter", "snooze until tomorrow 9:00"))
        );
        let gone = Ctx { has_ticket: true, ticket_archived: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('z'), &gone), None);
        assert_eq!(resolve(Scope::Ticket, Key::Char('z'), &gone), None);
        assert_eq!(resolve(Scope::Board, Key::Char('z'), &Ctx::default()), None);
        // The chord's word is its own, so the footer says SNOOZE while armed.
        assert_eq!(Scope::SnoozeChord.word(), "SNOOZE");
        assert_eq!(Scope::SnoozeChord.parent(), None);
    }

    /// A chord prefix advertises one key, never `d d` — pressing it swaps the
    /// footer to the tail, which names the key still to press.
    #[test]
    fn chord_prefixes_advertise_a_single_key() {
        for scope in Scope::ALL {
            for b in bindings(scope) {
                assert!(
                    !b.show.contains("d d")
                        && !b.show.contains("a a")
                        && !b.show.contains("z z")
                        && !b.show.contains("^t ^t")
                        && !b.show.contains("^t 1"),
                    "{:?} in {scope:?} spells a whole chord ({:?}) instead of one key",
                    b.verb,
                    b.show
                );
            }
        }
    }

    /// Undo is global: a delete from the ticket page is undoable wherever the
    /// user lands afterwards.
    #[test]
    fn undo_reaches_every_screen() {
        let ctx = Ctx { can_undo: true, ..Default::default() };
        for s in [
            Scope::Board,
            Scope::Ticket,
            Scope::Diff,
            Scope::Drawer,
            Scope::Menu,
            Scope::Theme,
            Scope::Releases,
        ] {
            assert_eq!(resolve(s, Key::Char('u'), &ctx), Some(Verb::Undo), "{s:?}");
        }
        let nothing = Ctx::default();
        assert_eq!(resolve(Scope::Board, Key::Char('u'), &nothing), None);
        // And it says which thing it would undo.
        let arch = Ctx { can_undo: true, undo_word: "undo archive", ..Default::default() };
        assert_eq!(hint_for(Scope::Board, Verb::Undo, &arch), Some(("u", "undo archive")));
    }

    /// T-1012: a dialog's frame keeps its own keys before inherited ones. The
    /// tier page's Model row, 60 cells, with Global's `u undo archive` (prio
    /// 15) offered: by prio alone it took `i type a name`'s place and
    /// `esc back`'s; kept own-first, `u` is the one left out, and what is
    /// kept stays in prio order.
    #[test]
    fn frame_keys_keep_a_dialogs_own_keys_before_inherited_ones() {
        let ctx = Ctx {
            can_undo: true,
            undo_word: "undo archive",
            tier_on_step: true,
            tier_on_model: true,
            tier_edit_enter_word: "next",
            ..Default::default()
        };
        let words = |bs: Vec<&Binding>| bs.iter().map(|b| b.show).collect::<Vec<_>>();
        let (by_prio, _) = footer_split(Scope::TierEdit, &ctx);
        assert_eq!(words(by_prio), ["jk", "h l", "u", "enter", "i", "esc"]);
        assert_eq!(
            words(frame_keys(Scope::TierEdit, &ctx, 60)),
            ["jk", "h l", "enter", "i", "esc"]
        );
        // With room for all, nothing moves.
        assert_eq!(
            words(frame_keys(Scope::TierEdit, &ctx, 200)),
            ["jk", "h l", "u", "enter", "i", "esc"]
        );
        // T-1327: an agy tier page offers `r refresh` when idle, stands down
        // otherwise, and never crowds `esc` off the 60-cell dialog border on
        // the Model row while showing on rows with room and in the footer.
        assert_eq!(resolve(Scope::TierEdit, Key::Char('r'), &ctx), None);
        let agy_model = Ctx { tier_models_refresh: true, can_undo: false, ..ctx };
        assert_eq!(
            resolve(Scope::TierEdit, Key::Char('r'), &agy_model),
            Some(Verb::TierModelsRefresh)
        );
        assert_eq!(
            words(frame_keys(Scope::TierEdit, &agy_model, 60)),
            ["jk", "h l", "enter", "i", "esc"]
        );
        assert!(footer(Scope::TierEdit, &agy_model, 120).contains("r refresh ∙ esc back"));
        let agy_provider = Ctx {
            tier_on_step: true,
            tier_edit_enter_word: "switch",
            tier_models_refresh: true,
            ..Default::default()
        };
        assert_eq!(
            words(frame_keys(Scope::TierEdit, &agy_provider, 60)),
            ["jk", "h l", "enter", "r", "esc"]
        );
    }

    /// T-2030: the `!` terminal's row is its own two keys, Enter in and `x`
    /// closed, and nothing on a ticket starts a shell of its own.
    #[test]
    fn a_terminal_row_is_entered_and_closed() {
        let on =
            Ctx { has_ticket: true, sel_terminal: true, rich_keys: true, ..Default::default() };
        assert_eq!(hint_for(Scope::Ticket, Verb::Act, &on), Some(("enter", "focus")));
        assert_eq!(hint_for(Scope::Ticket, Verb::Sleep, &on), Some(("x", "close terminal")));
        assert_eq!(
            hint_for(Scope::Ticket, Verb::Prompt, &on),
            Some(("shift+enter", "capture output"))
        );
        assert_eq!(resolve(Scope::Ticket, Key::Char('!'), &on), Some(Verb::Terminal));
        let off = Ctx { sel_terminal: false, ..on.clone() };
        assert_eq!(resolve(Scope::Ticket, Key::Char('x'), &off), None);
        for ctx in [on, Ctx { sel_session: true, ..off }] {
            for scope in [Scope::Board, Scope::Ticket] {
                assert_eq!(resolve(scope, Key::Char('s'), &ctx), None);
                assert_eq!(resolve(scope, Key::Char('S'), &ctx), None);
            }
        }
    }

    /// What replaced the pair of spawn hints under an empty rail (T-300): a
    /// row, and Enter. One act, one spelling.
    #[test]
    fn the_offer_is_a_row_and_the_key_that_said_it_stands_down() {
        let offered = Ctx { sel_new_agent: true, ticket_rail_rows: 1, ..Default::default() };
        assert_eq!(resolve(Scope::Ticket, Key::Enter, &offered), Some(Verb::Act));
        assert_eq!(hint_for(Scope::Ticket, Verb::Act, &offered), Some(("enter", "start agent")));
        // And the rail walks on rows, not on sessions: one row is not a list,
        // two are — whether or not either is a session.
        assert_eq!(resolve(Scope::Ticket, Key::Char('j'), &offered), None);
        let with_note = Ctx { ticket_rail_rows: 2, ..offered };
        assert_eq!(resolve(Scope::Ticket, Key::Char('j'), &with_note), Some(Verb::CursorDown));
        assert_eq!(
            hint_for(Scope::Ticket, Verb::CursorDown, &with_note),
            Some(("jk", "select row"))
        );
        let seated = Ctx { ticket_has_sessions: true, ..with_note };
        assert_eq!(
            hint_for(Scope::Ticket, Verb::CursorDown, &seated),
            Some(("jk", "select session"))
        );
    }

    /// Shift hardens, forces or widens the same verb. It never switches
    /// verbs — which is why the bulk sleep is `X` (the selection's `x`,
    /// widened to the done column) and not `Z`, which sat beside `z` once
    /// that snoozed the ticket: two verbs on one letter (2026-09-04, user).
    #[test]
    fn shift_stays_on_one_axis() {
        let t = Ctx { sel_session: true, ..Default::default() };
        assert_eq!(resolve(Scope::Ticket, Key::Char('c'), &t), Some(Verb::CopyTicket));
        // `C` widens `c` (T-1579): the copy reaches many tickets, the
        // collection's keys, where `c` copies one.
        let on = Ctx { has_ticket: true, ..t.clone() };
        assert_eq!(resolve(Scope::Ticket, Key::Char('C'), &on), Some(Verb::CollectTicket));
        assert_eq!(resolve(Scope::Board, Key::Char('C'), &on), Some(Verb::CollectTicket));
        // The picker's pair is the same bargain on a motion: `hjkl` steps,
        // `HJKL` steps carrying the tag. Same axis, same cell under the
        // cursor, harder.
        let tag = Ctx { has_ticket: true, tag_on_entry: true, ..Default::default() };
        assert_eq!(resolve(Scope::TagChord, Key::Char('l'), &tag), Some(Verb::TagRight));
        assert_eq!(resolve(Scope::TagChord, Key::Char('L'), &tag), Some(Verb::TagCarryRight));
        // And the board's, the same bargain on the card: `hjkl` steps the
        // cursor, `HJKL` steps it carrying the card.
        let board = Ctx { has_ticket: true, can_nudge: true, ..Default::default() };
        assert_eq!(resolve(Scope::Board, Key::Char('l'), &board), Some(Verb::CursorRight));
        assert_eq!(resolve(Scope::Board, Key::Char('L'), &board), Some(Verb::Nudge));
        // The old unrelated pairs are gone: no board key at all for the bulk
        // verbs, and none for the two lists.
        let full = Ctx {
            has_ticket: true,
            bulk_sleep: 3,
            bulk_archive: 3,
            has_archived: true,
            // `v` is live on the board now, so `V` has a lowercase twin to be
            // retired against rather than being absent from the scope.
            git_repo: true,
            ..Default::default()
        };
        assert_eq!(resolve(Scope::Board, Key::Char('v'), &full), Some(Verb::OpenDiff));
        for retired in [Key::Char('Z'), Key::Char('A'), Key::Char('V'), Key::Char('e')] {
            assert_eq!(resolve(Scope::Board, retired, &full), None, "{retired:?} is retired");
        }
        // The editor's save key, composing: `^s` keeps the draft, `^S` mints
        // it and starts claude — Enter / Shift+Enter's bargain on the save
        // key's own shift (2026-09-04).
        let composing_full =
            Ctx { editing: true, editor_composing: true, rich_keys: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::Ctrl('s'), &composing_full), Some(Verb::EditorSave));
        assert_eq!(
            resolve(Scope::Editor, Key::Ctrl('S'), &composing_full),
            Some(Verb::EditorSaveStart)
        );
        // `o` mints a card in the column, `O` mints a column after it (T-117)
        // — the same act one level wider, the way `x`/`X` widen the sleep.
        assert_eq!(resolve(Scope::Board, Key::Char('o'), &full), Some(Verb::OpenTicket));
        assert_eq!(resolve(Scope::Board, Key::Char('O'), &full), Some(Verb::AddColumn));
        // `P` widens the reply row to every card (T-237); the cursor card's
        // is on by default and `p` is unbound since T-1132. The board's and
        // nobody else's — the ticket page draws no cards, and `P` is
        // unbound there since the pin went.
        assert_eq!(resolve(Scope::Board, Key::Char('p'), &full), None);
        assert_eq!(resolve(Scope::Board, Key::Char('P'), &full), Some(Verb::PeekAll));
        assert_eq!(resolve(Scope::Ticket, Key::Char('P'), &full), None);
        // `n` edits the note the cursor means, `N` forces a fresh one: same
        // target, harder — on both screens.
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(resolve(scope, Key::Char('n'), &full), Some(Verb::NoteEdit), "{scope:?}");
            assert_eq!(resolve(scope, Key::Char('N'), &full), Some(Verb::NoteNew), "{scope:?}");
        }
        // The bulk sleep is the exception, and it is one the header teaches:
        // `x`'s own shift, gated on the same predicate as the row and the
        // chip, and kept off the footer so the board still reads as the
        // selection's.
        let seated = Ctx { ticket_has_sessions: true, ..full.clone() };
        assert_eq!(resolve(Scope::Board, Key::Char('x'), &seated), Some(Verb::Sleep));
        assert_eq!(resolve(Scope::Board, Key::Char('X'), &full), Some(Verb::SleepAllDone));
        assert_eq!(resolve(Scope::Board, Key::Char('X'), &Ctx::default()), None);
        assert_eq!(resolve(Scope::Ticket, Key::Char('X'), &full), None, "board-only");
        assert!(
            !footer_items(Scope::Board, &full).iter().any(|b| b.show == "X"),
            "the header chip carries this offer; the footer stays out of it"
        );
        assert_eq!(
            hint_for(Scope::Board, Verb::SleepAllDone, &full),
            Some(("X", "sleep the finished agents"))
        );
        // And `z` is the card's own zzz (T-74), with nothing on its shift:
        // snoozing a ticket and sleeping a column's agents are two verbs,
        // and shift may not carry a second one.
        assert_eq!(resolve(Scope::Board, Key::Char('z'), &full), Some(Verb::SnoozePrefix));
        assert!(!footer_items(Scope::Board, &full).iter().any(|b| b.show == "z"), "overlay-only");
    }

    /// Board-wide actions live in the menu, and the menu is one Esc away.
    #[test]
    fn menu_holds_the_board_wide_actions() {
        let ctx = Ctx {
            bulk_sleep: 2,
            bulk_archive: 2,
            has_archived: true,
            update_ready: true,
            teams: true,
            ..Default::default()
        };
        assert_eq!(resolve(Scope::Board, Key::Esc, &ctx), Some(Verb::Menu));
        let verbs: Vec<Verb> = menu_items(&ctx).iter().map(|m| m.verb).collect();
        for v in [
            Verb::ExternalDrawer,
            Verb::ArchivedList,
            Verb::SleepAllDone,
            Verb::ArchiveAllDone,
            Verb::Sharing,
            Verb::Settings,
            Verb::ReleaseNotes,
            Verb::Tour,
            Verb::Quit,
        ] {
            assert!(verbs.contains(&v), "{v:?} missing from the menu: {verbs:?}");
        }
        // The quota's dialog is Settings › Usage's door (T-717), and `,`
        // opens Settings from the board.
        assert!(!verbs.contains(&Verb::Usage));
        let usage = Ctx { settings_section: SettingsSection::Usage, ..ctx.clone() };
        assert_eq!(settings_items(&usage).first().map(|m| m.verb), Some(Verb::Usage));
        assert!(settings_items(&usage).iter().any(|m| m.verb == Verb::UsageAgy));
        assert_eq!(resolve(Scope::Board, Key::Char(','), &ctx), Some(Verb::Settings));
        // The preferences are one level down, in the Settings dialog's
        // sections, and not in the menu proper: a menu row is an action or a
        // door. Theme's page is the picker and has no rows.
        assert!(settings_items(&ctx).is_empty(), "the Theme section opens first");
        let mut prefs: Vec<Verb> = Vec::new();
        for (section, expected) in [
            (
                SettingsSection::Appearance,
                vec![
                    Verb::BoardView,
                    Verb::StatusLine,
                    Verb::CrownLightning,
                    Verb::ShinDetail,
                    Verb::CardMoves,
                    Verb::Peek,
                    Verb::ColumnWidths,
                    Verb::SummaryShow,
                    Verb::NewReplies,
                    Verb::CardPrs,
                    Verb::CardCorner,
                    Verb::CostCovers,
                    Verb::AgentScreen,
                ],
            ),
            (SettingsSection::Notifications, vec![Verb::NotifyToggle]),
            (
                SettingsSection::Terminal,
                vec![
                    Verb::TabTitle,
                    Verb::TabProgress,
                    Verb::TabTheme,
                    Verb::TabColor,
                    Verb::TabSubtitle,
                    Verb::TabIcon,
                ],
            ),
            (
                SettingsSection::Behaviour,
                vec![
                    Verb::KeepAwake,
                    Verb::KeepAwakeRemote,
                    Verb::IdleSnake,
                    Verb::EnterTicketPage,
                    Verb::Mouse,
                    Verb::EditorChoice,
                    Verb::SnoozeQuiet,
                    Verb::WeekStart,
                    Verb::MergeInto,
                    Verb::SetMergeBranch,
                    Verb::FetchEvery,
                    Verb::MergeTrain,
                    Verb::Import,
                ],
            ),
            (
                SettingsSection::Agents,
                vec![
                    Verb::DefaultTier,
                    Verb::Tiers,
                    Verb::Helpers,
                    Verb::McpTools,
                    Verb::SystemPrompt,
                    Verb::AgentPrompts,
                ],
            ),
            (
                SettingsSection::Crown,
                vec![
                    Verb::CrownBudget,
                    Verb::CrownArchives,
                    Verb::CrownWatches,
                    Verb::CrownContext,
                    Verb::CrownCost,
                    Verb::CrownSamples,
                    Verb::CrownProposes,
                    Verb::CrownLinks,
                    Verb::CrownPlaybook,
                    Verb::CrownOfferPref,
                    Verb::CrownTour,
                ],
            ),
        ] {
            let c = Ctx { settings_section: section, ..ctx.clone() };
            assert_eq!(settings_items(&c).iter().map(|m| m.verb).collect::<Vec<_>>(), expected);
            prefs.extend(expected);
        }
        let on: Vec<Verb> = settings_items(&Ctx {
            settings_section: SettingsSection::Behaviour,
            merge_train: true,
            ..ctx.clone()
        })
        .iter()
        .map(|m| m.verb)
        .collect();
        assert_eq!(&on[on.len() - 3..], [Verb::MergeTrain, Verb::MergeTrainNotice, Verb::Import]);
        for v in prefs {
            assert!(!verbs.contains(&v), "{v:?} is a preference and belongs in Settings");
        }
        assert_eq!(resolve(Scope::Settings, Key::Esc, &ctx), Some(Verb::Back));
        // Rows that do not apply stay out: nothing archived, nothing to sleep.
        let quiet = Ctx::default();
        let quiet_verbs: Vec<Verb> = menu_items(&quiet).iter().map(|m| m.verb).collect();
        assert!(!quiet_verbs.contains(&Verb::ArchivedList));
        assert!(!quiet_verbs.contains(&Verb::SleepAllDone));
        assert!(!quiet_verbs.contains(&Verb::Reload));
        assert!(!quiet_verbs.contains(&Verb::InstallUpdate));
        assert!(!quiet_verbs.contains(&Verb::ReloadShellEnv));
        assert!(!quiet_verbs.contains(&Verb::RestartServer));
        // And a flag with no tag behind it is not an offer either: the row
        // names the version, so half of it missing means there is no row.
        let stem: Vec<Verb> = menu_items(&Ctx { release_available: true, ..Default::default() })
            .iter()
            .map(|m| m.verb)
            .collect();
        assert!(!stem.contains(&Verb::InstallUpdate), "an offer with no version: {stem:?}");
        // Every menu row that names a key must name one the keymap really has.
        let every = SettingsSection::ALL
            .into_iter()
            .flat_map(|section| settings_items(&Ctx { settings_section: section, ..ctx.clone() }));
        for m in menu_items(&ctx).into_iter().chain(every) {
            if m.key.is_empty() {
                continue;
            }
            let found = chain(Scope::Board)
                .into_iter()
                .flat_map(bindings)
                .any(|b| b.show == m.key && b.verb == m.verb);
            assert!(found, "menu row {:?} names key {:?}, which is not bound", m.verb, m.key);
        }
    }

    /// A suggestion is a pointer at a menu row, and the menu is where it is
    /// taken. Enforced rather than reviewed: every suggestion names a verb the
    /// menu has, a suggestion is offered exactly when its row is, and the rows
    /// it points at sort first, in suggestion order. The header cannot offer
    /// something the menu will not do.
    #[test]
    fn every_suggestion_is_a_menu_row() {
        for s in SUGGESTIONS {
            assert!(
                MENU_ITEMS.iter().any(|m| m.verb == s.verb),
                "suggestion {:?} has no menu row to point at",
                s.verb
            );
            assert!(
                !SETTINGS_ITEMS.iter().any(|m| m.verb == s.verb),
                "suggestion {:?} points one level down, where the chip cannot take it",
                s.verb
            );
        }
        let all = Ctx {
            bulk_sleep: 3,
            bulk_sleep_bytes: 3 << 30,
            bulk_archive: 2,
            train_offer: 2,
            has_archived: true,
            update_ready: true,
            release_available: true,
            release_tag: "v0.1.0-alpha.5".into(),
            shell_env_stale: true,
            ..Default::default()
        };
        // Declared priority, in the header and at the top of the menu alike.
        let heads: Vec<String> = suggestions(&all).iter().map(|s| (s.headline)(&all)).collect();
        assert_eq!(
            heads,
            [
                "update ready",
                "v0.1.0-alpha.5 available",
                "shell env changed",
                "turn on auto merge?",
                "sleep 3 agents",
                "archive 2 tickets"
            ]
        );
        // A server macOS cut off is a standing warning (T-2177), said once
        // by the warnings' chip with its fix: no header offer repeats it,
        // the warnings' row leads the menu, and the restart's own row is
        // still there for the fix to press, only while the notice stands.
        let cut = Ctx { server_cut_off: true, warnings: 1, ..all.clone() };
        let heads: Vec<String> = suggestions(&cut).iter().map(|s| (s.headline)(&cut)).collect();
        assert_eq!(heads[0], "update ready");
        assert!(!is_suggested(Verb::RestartServer, &cut));
        assert_eq!(menu_items(&cut)[0].verb, Verb::Warnings);
        assert!(menu_live(Verb::RestartServer, &cut) && !menu_live(Verb::RestartServer, &all));
        assert!(!menu_live(Verb::Warnings, &all), "no warning, no row");
        // A shell environment that could not be read is one too; one that
        // merely changed is still the header's offer.
        let failed = Ctx { shell_env_failed: true, warnings: 1, ..all.clone() };
        assert!(!is_suggested(Verb::ReloadShellEnv, &failed));
        assert!(menu_live(Verb::ReloadShellEnv, &failed));
        assert!(is_suggested(Verb::ReloadShellEnv, &all));
        let one = Ctx { bulk_sleep: 1, bulk_archive: 1, train_offer: 1, ..Default::default() };
        let heads: Vec<String> = suggestions(&one).iter().map(|s| (s.headline)(&one)).collect();
        assert_eq!(
            heads,
            ["turn on auto merge?", "sleep 1 agent", "archive 1 ticket"],
            "counts of one read as one"
        );
        let rows: Vec<Verb> = menu_items(&all).iter().map(|m| m.verb).collect();
        assert_eq!(
            &rows[..6],
            &[
                Verb::Reload,
                Verb::InstallUpdate,
                Verb::ReloadShellEnv,
                Verb::MergeTrainOffer,
                Verb::SleepAllDone,
                Verb::ArchiveAllDone
            ],
            "suggested rows must lead the menu, in suggestion order: {rows:?}"
        );
        // And each suggested row is offered exactly when its suggestion is.
        for ctx in [
            Ctx::default(),
            all.clone(),
            Ctx { update_ready: true, ..Default::default() },
            Ctx {
                release_available: true,
                release_tag: "v0.1.0-alpha.5".into(),
                ..Default::default()
            },
            Ctx { release_available: true, ..Default::default() },
            Ctx { shell_env_stale: true, ..Default::default() },
            Ctx { shell_env_failed: true, ..Default::default() },
            Ctx { train_offer: 1, ..Default::default() },
        ] {
            for m in MENU_ITEMS {
                let suggested = is_suggested(m.verb, &ctx);
                if suggested {
                    assert!(
                        menu_items(&ctx).iter().any(|r| r.verb == m.verb),
                        "{:?} is suggested but not in the menu",
                        m.verb
                    );
                }
                if SUGGESTIONS.iter().any(|s| s.verb == m.verb) {
                    // But for a read that failed: that row is a warning's
                    // fix, and the chip that says so is the warnings'.
                    let warned = m.verb == Verb::ReloadShellEnv && ctx.shell_env_failed;
                    assert_eq!(
                        suggested,
                        (m.avail)(&ctx) && !warned,
                        "{:?} must be suggested exactly when its row applies",
                        m.verb
                    );
                }
            }
        }
        // Nothing to offer is the resting state: no chips, no marked rows.
        assert!(suggestions(&Ctx::default()).is_empty());
    }

    /// Every menu row says something, in both halves it fills. A row that
    /// renders empty words is a row that teaches nothing.
    #[test]
    fn every_menu_row_is_spelled() {
        let ctx = Ctx {
            bulk_sleep: 1,
            bulk_archive: 1,
            has_archived: true,
            update_ready: true,
            release_available: true,
            release_tag: "v0.1.0-alpha.5".into(),
            shell_env_stale: true,
            theme_blurb: "dark, the default",
            team_signed_in: true,
            team_shared: true,
            team_members: 2,
            team_sync: "synced".into(),
            ..Default::default()
        };
        for m in MENU_ITEMS.iter().chain(SETTINGS_ITEMS).chain(COLUMN_ITEMS) {
            let label = (m.label)(&ctx);
            assert!(!label.is_empty(), "{:?} has no label", m.verb);
            // A label built from a Ctx value can end up a stem — "Install "
            // with nothing after it. The row would render, and would teach
            // the wrong thing, so the trailing space is the tell.
            assert_eq!(label.trim_end(), label, "{:?} has a label with nothing after it", m.verb);
        }
        // The sleep payoff is spent in words when it would round to nothing,
        // and in GiB when it would not.
        let thin = Ctx { bulk_sleep: 1, ..Default::default() };
        let fat = Ctx { bulk_sleep: 1, bulk_sleep_bytes: 3 << 30, ..Default::default() };
        let sleep = MENU_ITEMS.iter().find(|m| m.verb == Verb::SleepAllDone).expect("row");
        assert!(!(sleep.detail)(&thin).contains("GiB"), "a ~0.0GiB payoff must not be claimed");
        assert!((sleep.detail)(&fat).contains("~3.0GiB"));
        // The archive's payoff is the disk its landed worktrees hold (T-679),
        // under the same rounding rule.
        let thin = Ctx { bulk_archive: 1, bulk_archive_bytes: 40 << 20, ..Default::default() };
        let fat = Ctx { bulk_archive: 1, bulk_archive_bytes: 12 << 30, ..Default::default() };
        let archive = MENU_ITEMS.iter().find(|m| m.verb == Verb::ArchiveAllDone).expect("row");
        assert!(!(archive.detail)(&thin).contains("GiB"), "a ~0.0GiB payoff must not be claimed");
        assert!((archive.detail)(&fat).contains("~12.0GiB on disk"));
        // A binary brew installed is offered the same version, and the row
        // says brew does the installing (T-463).
        let brew = Ctx {
            release_available: true,
            release_tag: "v0.1.0-alpha.5".into(),
            release_by_brew: true,
            ..Default::default()
        };
        let install = MENU_ITEMS.iter().find(|m| m.verb == Verb::InstallUpdate).expect("row");
        assert_eq!((install.label)(&ctx), "Install v0.1.0-alpha.5");
        assert_eq!((install.label)(&brew), "Upgrade to v0.1.0-alpha.5 with brew");
        assert!((install.detail)(&brew).contains("brew upgrade mesimon"));
    }

    #[test]
    fn menu_omits_fetch_and_actions_with_contextual_keys() {
        let tracking =
            Ctx { git_fetch_note: "2 to push ∙ never fetched".into(), ..Default::default() };
        for ctx in [Ctx::default(), tracking] {
            for verb in [Verb::GitFetch, Verb::Help, Verb::AddColumn] {
                assert!(!menu_items(&ctx).iter().any(|m| m.verb == verb));
                assert!(!settings_items(&ctx).iter().any(|m| m.verb == verb));
            }
            assert_eq!(resolve(Scope::Board, Key::Char('O'), &ctx), Some(Verb::AddColumn));
            assert_eq!(resolve(Scope::Board, Key::Char('?'), &ctx), Some(Verb::Help));
        }
    }

    #[test]
    fn new_column_is_hinted_only_on_column_headers() {
        for col_header in [false, true] {
            let ctx = Ctx { col_header, ..Default::default() };
            assert_eq!(
                footer_items(Scope::Board, &ctx).iter().any(|b| b.verb == Verb::AddColumn),
                col_header
            );
            assert_eq!(resolve(Scope::Board, Key::Char('O'), &ctx), Some(Verb::AddColumn));
        }
        let ctx = Ctx::default();
        for verb in [Verb::NextFile, Verb::PageDown, Verb::ScrollDown] {
            assert!(!footer_items(Scope::Diff, &ctx).iter().any(|b| b.verb == verb));
            assert!(binding_for(Scope::Diff, verb, &ctx).is_some());
        }
    }

    /// Bare arrows are aliases of the letter motions, everywhere the letters
    /// are bound (04 §2.0's atom list). This exists because the letters and
    /// the aliases were once written out by hand in each handler, and the
    /// move into the table dropped every arrow silently — nothing failed,
    /// the keys just stopped working.
    #[test]
    fn arrows_alias_the_letter_motions() {
        fn motion(v: Verb) -> bool {
            matches!(
                v,
                Verb::CursorLeft
                    | Verb::CursorRight
                    | Verb::CursorUp
                    | Verb::CursorDown
                    | Verb::ScrollUp
                    | Verb::ScrollDown
            )
        }
        let ctx = Ctx {
            has_ticket: true,
            multi_column: true,
            ticket_has_sessions: true,
            ..Default::default()
        };
        let mut checked = 0;
        for scope in Scope::ALL {
            if matches!(scope, Scope::Input | Scope::Editor) {
                continue; // a text field's arrows move the cursor, not a list
            }
            for (letter, arrow) in
                [('h', Key::Left), ('l', Key::Right), ('k', Key::Up), ('j', Key::Down)]
            {
                let Some(v) = resolve(scope, Key::Char(letter), &ctx) else {
                    continue;
                };
                if !motion(v) {
                    continue;
                }
                assert_eq!(
                    resolve(scope, arrow, &ctx),
                    Some(v),
                    "{scope:?}: {letter} works but {arrow:?} does not"
                );
                checked += 1;
            }
        }
        // Guard the guard: if the motions are ever renamed out from under
        // this, it must fail rather than vacuously pass.
        assert!(checked >= 12, "only {checked} motion aliases checked — is `motion` stale?");
    }

    /// The team list and the sharing row (T-334): the list offers the one
    /// gesture that applies, the menu row is there in every state but a
    /// joined board's, and the dialog's Enter is inert where a row is only
    /// read.
    /// The menu's one sharing row (T-335): it names where the board stands
    /// in each state, and the dialog's Enter reads its word off the row.
    #[test]
    fn the_sharing_row_names_where_the_board_stands() {
        let row = MENU_ITEMS.iter().find(|m| m.verb == Verb::Sharing).expect("row");
        let out = Ctx { teams: true, ..Default::default() };
        assert_eq!((row.label)(&out), "Sharing: not signed in");
        assert!((row.detail)(&out).contains("sign in"));
        let signed = Ctx { team_signed_in: true, team_boards: 2, ..out.clone() };
        assert_eq!((row.label)(&signed), "Sharing");
        assert!((row.detail)(&signed).contains("2 boards"));
        let owned = Ctx {
            team_shared: true,
            team_owner: true,
            team_members: 3,
            team_sync: "synced".into(),
            ..signed.clone()
        };
        assert_eq!((row.label)(&owned), "Shared with 3 members ∙ synced");
        let joined = Ctx {
            team_shared: true,
            team_owner: false,
            team_owner_name: "Amit".into(),
            team_members: 2,
            team_sync: "synced".into(),
            ..signed.clone()
        };
        assert_eq!((row.label)(&joined), "Shared by Amit ∙ synced");
        assert!((row.detail)(&joined).contains("leave"));
        // Board sharing held (T-653): the row is Remote Control's and says
        // so, whatever a board shared earlier still reports (T-637).
        let control = Ctx { mesophon: true, ..Default::default() };
        assert_eq!((row.label)(&control), "Remote Control: not signed in");
        assert!((row.detail)(&control).contains("license key"));
        let control_in = Ctx { team_signed_in: true, team_shared: true, ..control.clone() };
        assert_eq!((row.label)(&control_in), "Remote Control");
        assert!((row.detail)(&control_in).contains("pair a phone"));
        assert_eq!(resolve(Scope::Sharing, Key::Enter, &out), None);
        let acting = Ctx { sharing_enter_word: "publish", ..Default::default() };
        assert_eq!(resolve(Scope::Sharing, Key::Enter, &acting), Some(Verb::Act));
        assert!(footer_items(Scope::Sharing, &acting)
            .iter()
            .any(|b| (b.hint)(&acting) == "publish"));
    }

    /// The Sharing row is available for Teams or for Remote Control alone.
    #[test]
    fn the_team_doors_are_closed_unless_teams_is_on() {
        let doors = [Verb::Sharing];
        let off = Ctx::default();
        let on = Ctx { teams: true, ..Default::default() };
        for v in doors {
            let row =
                |c: &Ctx| menu_items(c).iter().chain(settings_items(c).iter()).any(|m| m.verb == v);
            assert!(!row(&off), "{v:?} is offered without teams");
            assert!(row(&on), "{v:?} is missing with teams");
        }
        let control_only = Ctx { mesophon: true, ..Default::default() };
        assert!(menu_items(&control_only).iter().any(|row| row.verb == Verb::Sharing));
        assert!(!menu_items(&control_only).iter().any(|row| row.verb == Verb::Mesophon));
    }

    /// `{ }` walk the column ends on the board (T-1777), a card's or a
    /// header's; the conversation they used to open is the ticket page's,
    /// and no scope is left to step it.
    #[test]
    fn braces_walk_the_column_ends_on_the_board() {
        let card = Ctx { has_ticket: true, ..Default::default() };
        let header = Ctx { col_header: true, ..Default::default() };
        for ctx in [&card, &header] {
            assert_eq!(resolve(Scope::Board, Key::Char('}'), ctx), Some(Verb::ColumnEndDown));
            assert_eq!(resolve(Scope::Board, Key::Char('{'), ctx), Some(Verb::ColumnEndUp));
        }
        let joined = Ctx { content_only: true, ..card.clone() };
        assert_eq!(
            resolve(Scope::Board, Key::Char('}'), &joined),
            Some(Verb::ColumnEndDown),
            "motion needs no repository"
        );
        assert_eq!(resolve(Scope::Board, Key::Char('}'), &Ctx::default()), None, "an empty board");
        assert_eq!(
            hint_for(Scope::Board, Verb::ColumnEndDown, &card),
            Some(("{ }", "column ends"))
        );
        assert!(
            !footer_items(Scope::Board, &card).iter().any(|b| b.verb == Verb::ColumnEndDown),
            "overlay-only, as g and G are"
        );
    }

    /// T-1141: a shell command is a link to copy, never to open: in `^k`
    /// Enter is unbound on one (its hint goes with it) and `c` copies.
    #[test]
    fn a_command_is_copied_and_enter_opens_nothing() {
        let command = Ctx { link_command: true, ..Default::default() };
        assert_eq!(resolve(Scope::Links, Key::Enter, &Ctx::default()), Some(Verb::Act));
        assert_eq!(resolve(Scope::Links, Key::Enter, &command), None);
        assert_eq!(hint_for(Scope::Links, Verb::Act, &command), None);
        assert_eq!(resolve(Scope::Links, Key::Char('c'), &command), Some(Verb::LinkCopy));
    }

    /// T-1192: a pick on the page or the reader has one set
    /// of keys. Enter opens a link and asks the agent with a command (only
    /// where an ask can go), `c` copies either, `^n ^p` walk, Esc lets go;
    /// with nothing picked the scope binds nothing, so every key is the
    /// surface's. The tier left `^n` for `^r` everywhere it was.
    #[test]
    fn a_pick_has_one_set_of_keys() {
        let none = Ctx::default();
        for key in [Key::Enter, Key::Char('c'), Key::Esc, Key::Ctrl('n'), Key::Ctrl('p')] {
            assert_eq!(resolve(Scope::Link, key, &none), None, "{key}");
        }
        let url = Ctx { link_picked: true, ..Default::default() };
        assert_eq!(resolve(Scope::Link, Key::Enter, &url), Some(Verb::LinkAct));
        assert_eq!(hint_for(Scope::Link, Verb::LinkAct, &url), Some(("enter", "open")));
        assert_eq!(resolve(Scope::Link, Key::Char('c'), &url), Some(Verb::LinkCopy));
        assert_eq!(resolve(Scope::Link, Key::Esc, &url), Some(Verb::LinkLetGo));
        assert_eq!(resolve(Scope::Link, Key::Ctrl('n'), &url), Some(Verb::LinkNext));
        assert_eq!(resolve(Scope::Link, Key::Ctrl('p'), &url), Some(Verb::LinkPrev));
        assert_eq!(resolve(Scope::Link, Key::Char('q'), &url), None, "q stays the surface's");
        let command = Ctx { link_command: true, link_askable: true, ..url.clone() };
        assert_eq!(resolve(Scope::Link, Key::Enter, &command), Some(Verb::LinkAct));
        assert_eq!(hint_for(Scope::Link, Verb::LinkAct, &command), Some(("enter", "ask agent")));
        let held = Ctx { link_askable: false, ..command };
        assert_eq!(resolve(Scope::Link, Key::Enter, &held), None, "no ask can go: c copies");
        assert_eq!(resolve(Scope::Link, Key::Char('c'), &held), Some(Verb::LinkCopy));
        let page = Ctx { ticket_links: true, ..Default::default() };
        assert_eq!(resolve(Scope::Ticket, Key::Ctrl('n'), &page), Some(Verb::LinkNext));
        assert_eq!(resolve(Scope::Ticket, Key::Ctrl('p'), &page), Some(Verb::LinkPrev));
        assert_ne!(resolve(Scope::Ticket, Key::Tab, &page), Some(Verb::LinkNext));
        // Seated tickets keep `^r` off the board and the page (T-1269), while
        // an empty seat offers `^r` / `^R` directly (T-1535).
        let seated =
            Ctx { has_ticket: true, tier_cycle: true, rich_keys: true, ..Default::default() };
        let empty = Ctx { empty_seat: true, ..seated.clone() };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(resolve(scope, Key::Ctrl('r'), &seated), None, "{scope:?}");
            assert_eq!(resolve(scope, Key::Ctrl('R'), &seated), None, "{scope:?}");
            assert_eq!(hint_for(scope, Verb::TierNext, &seated), None, "{scope:?}");
            assert_eq!(resolve(scope, Key::Ctrl('r'), &empty), Some(Verb::TierNext), "{scope:?}");
            assert_eq!(
                hint_for(scope, Verb::TierNext, &empty),
                Some(("^r", "agent/tier")),
                "{scope:?}"
            );
        }
        let field = Ctx { prompting: true, tier_cycle: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::Ctrl('r'), &field), Some(Verb::TierNext));
        assert_eq!(resolve(Scope::Input, Key::Ctrl('n'), &field), None);
    }

    /// `q` pops one level and `?` is reachable from every screen — the two
    /// rules a new user needs before any other key matters.
    #[test]
    fn q_pops_and_help_is_everywhere() {
        let ctx = Ctx::default();
        assert_eq!(resolve(Scope::Board, Key::Char('q'), &ctx), Some(Verb::Quit));
        for s in [
            Scope::Ticket,
            Scope::Diff,
            Scope::Drawer,
            Scope::Archived,
            Scope::Menu,
            Scope::Theme,
            Scope::Settings,
            Scope::Releases,
            Scope::Links,
            Scope::PageList,
            Scope::Summary,
            Scope::PullRequests,
            Scope::ColumnSettings,
            Scope::Header,
            Scope::Sharing,
            Scope::Remote,
            Scope::Tour,
            Scope::Setup,
            Scope::Warnings,
        ] {
            assert_eq!(resolve(s, Key::Char('q'), &ctx), Some(Verb::Back), "{s:?}");
            assert_eq!(resolve(s, Key::Esc, &ctx), Some(Verb::Back), "{s:?}");
        }
        assert_eq!(resolve(Scope::Move, Key::Char('q'), &ctx), Some(Verb::Cancel));
        for s in Scope::ALL {
            if matches!(
                s,
                Scope::Input
                    | Scope::RemoteField
                    | Scope::Move
                    | Scope::Search
                    | Scope::Editor
                    | Scope::DiffView
                    | Scope::Duplicate
                    | Scope::SleepConfirm
                    | Scope::DeleteChord
                    | Scope::ArchiveChord
                    | Scope::SnoozeChord
                    | Scope::AsideChord
                    | Scope::MergeChord
                    | Scope::TagChord
                    // Asked first while a pick is live; `?` falls to the
                    // surface's scope, which has it.
                    | Scope::Link
                    | Scope::Clarify
                    | Scope::AnswerNote
            ) {
                continue; // chord tails, pending move and text fields own every key
            }
            assert_eq!(resolve(s, Key::Char('?'), &ctx), Some(Verb::Help), "{s:?}");
        }
    }

    /// A row's detail says one fact the label lacks, never what Enter does:
    /// the footer under every dialog already says it (T-677). Read off this
    /// file's source, every literal a `detail:` closure can return.
    #[test]
    fn a_hint_never_explains_enter() {
        let src = include_str!("keymap.rs");
        let (mut lists, mut details) = (0, 0);
        // Spelled in two halves, so this test's own source is not a list.
        let opens = ["_ITEMS: &[MenuItem]", " = &["].concat();
        let mut rest = src;
        while let Some(at) = rest.find(&opens) {
            let list = &rest[at..];
            let list = &list[..list.find("\n];").expect("an item list ends")];
            lists += 1;
            for (i, _) in list.match_indices("detail:") {
                let body = &list[i..];
                let body = &body[..body.find("avail:").expect("a detail precedes avail")];
                details += 1;
                let bad = hints_explaining_enter(body);
                assert!(bad.is_empty(), "a hint explains Enter: {bad:?}");
            }
            rest = &rest[at + list.len()..];
        }
        assert_eq!(lists, 5, "MENU, SETTINGS, PROMPT, NOTIFY and COLUMN items");
        // And the words board scope puts around every one of them.
        let scoped = &src[src.find("pub fn item_detail(").unwrap()..];
        let scoped = &scoped[..scoped.find("\n}\n").unwrap()];
        assert!(hints_explaining_enter(scoped).is_empty(), "{scoped}");
        assert!(details > 70, "only {details} details read: the scan lost its lists");

        // The scanner itself: the three spellings pass, anything else does not.
        assert!(hints_explaining_enter(r#"x("a ∙ enter again confirms")"#).is_empty());
        assert!(hints_explaining_enter(r#"x("{error} ∙ enter tries again")"#).is_empty());
        assert!(hints_explaining_enter(r#"x("a ∙ enter copies it") // enter opens"#).is_empty());
        assert!(hints_explaining_enter("('\"', \"until the cursor enters it\")").is_empty());
        assert_eq!(hints_explaining_enter(r#"x("a ∙ Enter cycles")"#), ["a ∙ Enter cycles"]);
    }

    /// The footer never crowds out the one hint that finds the others.
    /// T-349: `/` is the board's, the picker owns every key after it, and
    /// what it owns is only the four things a picker does. `jk` are query
    /// text there, which is why the list walks on `^n`/`^p` and the arrows.
    #[test]
    fn the_search_picker_is_a_barrier_with_a_pickers_four_keys() {
        let ctx = Ctx::default();
        assert_eq!(resolve(Scope::Board, Key::Char('/'), &ctx), Some(Verb::Search));
        assert_eq!(hint_for(Scope::Board, Verb::Search, &ctx), Some(("/", "search")));
        // Overlay-only: the footer's left cluster belongs to the selection,
        // and `/` is not about the card under the cursor.
        assert!(!footer_items(Scope::Board, &ctx).iter().any(|b| b.verb == Verb::Search));
        assert!(overlay(Scope::Board, &ctx)
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .any(|(k, hint)| k == "/" && hint == "search"));
        // And the board's own top row, which is a place a cursor can be
        // standing (T-305) and would otherwise be the one dead end.
        assert_eq!(resolve(Scope::Header, Key::Char('/'), &ctx), Some(Verb::Search));
        // Board-only otherwise: `/` is a question about the board, and the
        // ticket page is already inside one ticket.
        assert_eq!(resolve(Scope::Ticket, Key::Char('/'), &ctx), None);
        assert_eq!(resolve(Scope::Diff, Key::Char('/'), &ctx), None);

        let open = Ctx { searching: true, search_hits: 3, search_archived: true, ..ctx.clone() };
        for (k, v) in [
            (Key::Ctrl('n'), Verb::CursorDown),
            (Key::Down, Verb::CursorDown),
            (Key::Ctrl('p'), Verb::CursorUp),
            (Key::Up, Verb::CursorUp),
            (Key::Enter, Verb::Act),
            (Key::Tab, Verb::SearchArchived),
            (Key::Esc, Verb::Back),
            (Key::Ctrl('w'), Verb::EditDeleteWord),
            (Key::Ctrl('u'), Verb::EditKillToStart),
        ] {
            assert_eq!(resolve(Scope::Search, k, &open), Some(v), "{k:?}");
        }
        // Every other atom is a character of the query — the letters the
        // board steers by, the digits that cycle tags, and `?` itself.
        for k in [
            Key::Char('j'),
            Key::Char('k'),
            Key::Char('q'),
            Key::Char('?'),
            Key::Char('1'),
            Key::Char('/'),
            Key::Space,
            Key::ShiftEnter,
        ] {
            assert_eq!(resolve(Scope::Search, k, &open), None, "{k:?}");
        }
        assert_eq!(Scope::Search.parent(), None);

        // A hinted key works: with nothing matched there is no row to go to
        // and no list to walk, and both stand down with their hints.
        let empty = Ctx { searching: true, search_hits: 0, ..ctx.clone() };
        assert_eq!(resolve(Scope::Search, Key::Enter, &empty), None);
        assert_eq!(resolve(Scope::Search, Key::Ctrl('n'), &empty), None);
        assert_eq!(hint_for(Scope::Search, Verb::Act, &empty), None);
        // One hit is not a list to walk either, and Enter still goes to it.
        let one = Ctx { searching: true, search_hits: 1, ..ctx.clone() };
        assert_eq!(resolve(Scope::Search, Key::Ctrl('n'), &one), None);
        assert_eq!(resolve(Scope::Search, Key::Enter, &one), Some(Verb::Act));
        // Esc always leaves, and the archived toggle always toggles: they are
        // the two keys that must work on an empty query.
        assert_eq!(resolve(Scope::Search, Key::Esc, &empty), Some(Verb::Back));
        assert_eq!(resolve(Scope::Search, Key::Tab, &empty), Some(Verb::SearchArchived));

        // The toggle names where the press LEAVES the list.
        assert_eq!(
            hint_for(Scope::Search, Verb::SearchArchived, &open),
            Some(("tab", "live tickets only"))
        );
        let live = Ctx { search_archived: false, ..open.clone() };
        assert_eq!(
            hint_for(Scope::Search, Verb::SearchArchived, &live),
            Some(("tab", "with archived"))
        );
        // Closed, the scope hints nothing at all.
        assert!(footer_items(Scope::Search, &ctx).is_empty());
    }

    #[test]
    fn footer_always_keeps_the_help_tail() {
        let ctx = Ctx {
            has_ticket: true,
            multi_column: true,
            ticket_has_sessions: true,
            can_undo: true,
            bulk_sleep: 3,
            bulk_archive: 3,
            composing: true,
            editing: true,
            rich_keys: true,
            ..Default::default()
        };
        for width in [40usize, 60, 80, 100, 140, 200] {
            let line = footer(Scope::Board, &ctx, width);
            assert!(line.ends_with("? keys"), "width {width}: {line}");
            assert!(line.chars().count() <= width, "width {width} overflowed: {line}");
        }
        // And ONLY where `?` resolves (T-158): every scope that inherits
        // Global ends on the tail; a barrier — a text field, a chord tail —
        // never promises a key that would type a `?` or cancel the chord.
        for scope in Scope::ALL {
            let line = footer(scope, &ctx, 200);
            let works = resolve(scope, Key::Char('?'), &ctx) == Some(Verb::Help);
            assert_eq!(
                line.ends_with("? keys"),
                works,
                "{scope:?}: `? keys` promised iff `?` works — {line}"
            );
            assert!(line.chars().count() <= 200);
        }
    }

    /// The board's footer on a card (T-1132): the card's own dialogs after
    /// the ticket page while it has what they open; `u`, `o`, `r` and `t`
    /// left to `?` (which still lists them); and the row cut at the first
    /// key that does not fit — `^k links` would fit where `shift+enter`
    /// did not, and does not take the gap.
    #[test]
    fn the_board_footer_names_the_cards_own_dialogs_in_order() {
        let card = Ctx {
            has_ticket: true,
            ticket_note_links: true,
            ticket_linkable: true,
            has_prs: true,
            ticket_summarised: true,
            can_undo: true,
            can_nudge: true,
            train_reaches: true,
            ..Default::default()
        };
        let verbs: Vec<Verb> = footer_items(Scope::Board, &card).iter().map(|b| b.verb).collect();
        assert_eq!(
            verbs,
            [
                Verb::Act,
                Verb::TicketScreen,
                Verb::Prompt,
                Verb::Links,
                Verb::PullRequests,
                Verb::Summary,
                Verb::Nudge,
                Verb::Describe,
                Verb::Menu,
                Verb::Help,
            ]
        );
        let overlay: Vec<&str> =
            overlay(Scope::Board, &card).into_iter().flat_map(|(_, r)| r).map(|(k, _)| k).collect();
        // `m` too, at any stage: the card's merge row says where it stands.
        let merging =
            Ctx { merge_actionable: true, merge_word: "ask the agent to rebase", ..card.clone() };
        assert!(!footer_items(Scope::Board, &merging).iter().any(|b| b.verb == Verb::Merge));
        assert_eq!(
            hint_for(Scope::Board, Verb::Merge, &merging),
            Some(("m", "ask the agent to rebase"))
        );
        for kept in ["u", "o", "r", "t"] {
            assert!(overlay.contains(&kept), "{kept} stays in `?`: {overlay:?}");
        }
        // Without what they open, they are not named.
        let bare = Ctx {
            ticket_note_links: false,
            has_prs: false,
            ticket_summarised: false,
            ..card.clone()
        };
        let verbs: Vec<Verb> = footer_items(Scope::Board, &bare).iter().map(|b| b.verb).collect();
        assert!(!verbs
            .iter()
            .any(|v| matches!(v, Verb::Links | Verb::PullRequests | Verb::Summary)));
        // The ticket page keeps its own `u`.
        assert!(footer_items(Scope::Ticket, &card).iter().any(|b| b.verb == Verb::Undo));
        // The cut: 40 cells for the left cluster at 60.
        let rich = Ctx { rich_keys: true, ticket_has_agent: true, ticket_promptable: true, ..card };
        assert_eq!(
            footer(Scope::Board, &rich, 60),
            "enter agent ∙ space ticket ∙ esc menu ∙ ? keys"
        );
    }

    /// The overlay is the complete answer: everything available, including the
    /// bindings the footer had no room for.
    #[test]
    fn overlay_covers_what_the_footer_drops() {
        let ctx = Ctx {
            has_ticket: true,
            multi_column: true,
            ticket_has_sessions: true,
            has_worktree: true,
            ..Default::default()
        };
        let rows: Vec<&str> =
            overlay(Scope::Board, &ctx).into_iter().flat_map(|(_, r)| r).map(|(k, _)| k).collect();
        for present in ["space", "g", "G", "?", "^L", "esc"] {
            assert!(rows.contains(&present), "{present} missing from the overlay: {rows:?}");
        }
        let footer: Vec<&str> = footer_items(Scope::Board, &ctx).iter().map(|b| b.show).collect();
        assert_eq!(&footer[..2], &["enter", "space"], "{footer:?}");
    }

    /// T-368, inverting T-225's `a_workspace_board_offers_no_worktree_choice`:
    /// a workspace board offers the workspace choice like any other board —
    /// a worktree ticket there cuts one worktree per nested repo — and the
    /// same key still flips an ask between `now` and `queued`. There is no
    /// workspace bit on `Ctx` any more, so this pins the composer, the
    /// editor, the board and the ticket page offering the key on nothing but
    /// the ordinary gates.
    #[test]
    fn a_workspace_board_offers_the_worktree_choice() {
        let composing = Ctx { editing: true, composing: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::BackTab, &composing), Some(Verb::CycleWorkspace));
        assert_eq!(
            hint_for(Scope::Input, Verb::CycleWorkspace, &composing),
            Some(("shift+tab", "shared checkout / own worktree"))
        );
        // The ask field's toggle is unaffected either way.
        let asking =
            Ctx { editing: true, prompting: true, ask_queueable: true, ..Default::default() };
        assert_eq!(resolve(Scope::Input, Key::BackTab, &asking), Some(Verb::CycleWorkspace));
        assert_eq!(
            hint_for(Scope::Input, Verb::CycleWorkspace, &asking),
            Some(("shift+tab", "now / queued"))
        );
        // agy's witnessed artifact plan review offers the four-stop ring and
        // distinct Enter labels for accept / accept+words / reject.
        let agy_accept = Ctx {
            editing: true,
            prompting: true,
            ask_queueable: true,
            ask_agy_plan: true,
            ask_accepts_plan: true,
            ..Default::default()
        };
        assert_eq!(hint_for(Scope::Input, Verb::Save, &agy_accept), Some(("enter", "accept plan")));
        assert_eq!(
            hint_for(Scope::Input, Verb::CycleWorkspace, &agy_accept),
            Some(("shift+tab", "accept plan / send plan back / now / queued"))
        );
        let agy_accept_words = Ctx { ask_accepts_plan_words: true, ..agy_accept.clone() };
        assert_eq!(
            hint_for(Scope::Input, Verb::Save, &agy_accept_words),
            Some(("enter", "accept plan + send"))
        );
        let agy_reject = Ctx { ask_accepts_plan: false, ask_agy_review: true, ..agy_accept };
        assert_eq!(
            hint_for(Scope::Input, Verb::Save, &agy_reject),
            Some(("enter", "send plan back"))
        );
        let editor = Ctx { editing: true, workspace_open: true, ..Default::default() };
        assert_eq!(resolve(Scope::Editor, Key::BackTab, &editor), Some(Verb::CycleWorkspace));
        let screen = Ctx { has_ticket: true, workspace_open: true, ..Default::default() };
        for scope in [Scope::Board, Scope::Ticket] {
            assert_eq!(
                hint_for(scope, Verb::CycleWorkspace, &screen),
                Some(("shift+tab", "own worktree")),
                "{scope:?}"
            );
            assert!(overlay(scope, &screen)
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .any(|(k, _)| k == "shift+tab"));
        }
        // And the column list keeps its workspace row.
        assert!(column_items(&Ctx::default()).iter().any(|m| m.verb == Verb::ColumnWorkspace));
    }

    /// `b` flips the Settings scope (T-361) exactly where a row can be set
    /// for this board: live and hinted on the sections that have one, from
    /// the section list or the page; inert everywhere else, the prompt list
    /// included.
    #[test]
    fn b_flips_the_settings_scope_only_where_a_row_can_be_overridden() {
        let offered = Ctx { pref_scope_offered: true, ..Default::default() };
        let not = Ctx::default();
        assert_eq!(resolve(Scope::Settings, Key::Char('b'), &offered), Some(Verb::PrefScope));
        assert_eq!(resolve(Scope::Sections, Key::Char('b'), &offered), Some(Verb::PrefScope));
        assert_eq!(resolve(Scope::Sections, Key::Char('b'), &not), None);
        let board = SettingsSection::ALL.into_iter().filter(|s| s.board_scoped());
        assert_eq!(board.count(), 5, "Theme, Appearance, Notifications, Behaviour, Agents");
        assert_eq!(resolve(Scope::Settings, Key::Char('b'), &not), None);
        assert_eq!(resolve(Scope::Prompts, Key::Char('b'), &not), None);
        assert_eq!(resolve(Scope::Board, Key::Char('b'), &offered), None);
        assert_eq!(hint_for(Scope::Settings, Verb::PrefScope, &offered), Some(("b", "this board")));
        let on = Ctx { pref_scope_board: true, ..offered };
        assert_eq!(hint_for(Scope::Settings, Verb::PrefScope, &on), Some(("b", "machine")));
        assert!(hint_for(Scope::Settings, Verb::PrefScope, &not).is_none());
    }

    #[test]
    fn the_board_view_has_only_an_appearance_row() {
        assert!(Scope::ALL.into_iter().flat_map(bindings).all(|b| b.verb != Verb::BoardView));
        for (board_table, detail) in
            [(false, "the columns side by side"), (true, "a row per ticket under its column")]
        {
            let ctx = Ctx {
                settings_section: SettingsSection::Appearance,
                board_table,
                ..Default::default()
            };
            let row = settings_items(&ctx).into_iter().find(|m| m.verb == Verb::BoardView).unwrap();
            assert!(row.key.is_empty());
            assert_eq!(item_detail(row, &ctx), format!("this board only ∙ {detail}"));
            let board_scope = Ctx { pref_scope_board: true, ..ctx.clone() };
            assert_eq!(item_detail(row, &board_scope), item_detail(row, &ctx));
            assert_eq!(scope_word(row, &board_scope), None);
            assert!(footer_items(Scope::Board, &ctx).iter().all(|b| b.show != "b"));
            assert!(overlay(Scope::Board, &ctx)
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .all(|(key, _)| key != "b"));
        }
    }

    /// The cursor grow row sits behind the column widths switch (T-1135,
    /// user: "gate this feature opt in in settings").
    #[test]
    fn the_cursor_grow_row_sits_behind_column_widths() {
        let off = Ctx { settings_section: SettingsSection::Appearance, ..Default::default() };
        let on = Ctx { column_widths: true, ..off.clone() };
        let verbs = |c: &Ctx| settings_items(c).iter().map(|m| m.verb).collect::<Vec<_>>();
        assert!(!verbs(&off).contains(&Verb::CursorGrow));
        assert!(verbs(&off).contains(&Verb::ColumnWidths));
        assert!(verbs(&on).contains(&Verb::CursorGrow));
    }

    /// Every preference row names its key, and every door and board-state
    /// row names none — so board scope cycles exactly the preferences.
    #[test]
    fn every_preference_row_has_a_pref_key() {
        let prefs = [
            Verb::StatusLine,
            Verb::CrownLightning,
            Verb::ShinDetail,
            Verb::CardMoves,
            Verb::Peek,
            Verb::ColumnWidths,
            Verb::CursorGrow,
            Verb::SummaryShow,
            Verb::NewReplies,
            Verb::CardPrs,
            Verb::TabTitle,
            Verb::TabTitleNeedsYou,
            Verb::TabTitleFocus,
            Verb::TabProgress,
            Verb::TabTheme,
            Verb::TabColor,
            Verb::TabSubtitle,
            Verb::TabIcon,
            Verb::KeepAwake,
            Verb::KeepAwakeRemote,
            Verb::IdleSnake,
            Verb::EnterTicketPage,
            Verb::SnoozeQuiet,
            Verb::WeekStart,
            Verb::MergeTrain,
            Verb::MergeTrainNotice,
            Verb::FetchEvery,
            Verb::UsageShow,
            Verb::UsageFiveHour,
            Verb::UsageWeekly,
            Verb::UsageModel,
            Verb::UsageResets,
            Verb::UsageClaude,
            Verb::UsageCodex,
            Verb::UsageAgy,
            Verb::CardCorner,
            Verb::CostCovers,
            Verb::AgentScreen,
            Verb::Mouse,
            Verb::EditorChoice,
            Verb::ReleaseChannel,
            Verb::CrownOfferPref,
        ];
        for item in SETTINGS_ITEMS {
            let expect = prefs.contains(&item.verb);
            assert_eq!(pref_key(item.verb).is_some(), expect, "{:?}", item.verb);
        }
        for item in NOTIFY_ITEMS {
            assert!(pref_key(item.verb).is_some(), "{:?}", item.verb);
        }
        assert_eq!(pref_key(Verb::Tiers), None, "a door");
        assert_eq!(pref_key(Verb::BoardView), None, "board-only preference");
        assert_eq!(pref_key(Verb::McpTools), None, "board state");
        assert_eq!(pref_key(Verb::MergeInto), None, "board state");
    }

    /// T-810: on a board that merges into main the rows about pull
    /// requests say why they do nothing, and the train's row says what it
    /// still does through pull requests.
    #[test]
    fn pull_request_rows_are_inert_on_a_board_that_merges_into_main() {
        use crate::board::MergeInto;
        let detail = |verb: Verb, into: MergeInto| {
            let item = SETTINGS_ITEMS.iter().chain(COLUMN_ITEMS).find(|m| m.verb == verb).unwrap();
            (item.detail)(&Ctx {
                merge_into: into,
                col_arrives_word: "pipeline passes",
                ..Default::default()
            })
        };
        for verb in [Verb::CardPrs, Verb::ColumnArrives, Verb::ColumnRequiresPipeline] {
            assert_eq!(detail(verb, MergeInto::Main), PRS_INERT, "{verb:?}");
            assert_ne!(detail(verb, MergeInto::PullRequests), PRS_INERT, "{verb:?}");
        }
        // T-859: the row says what the switch does either way, never Enter.
        let reviewed = |on: bool| {
            let item = SETTINGS_ITEMS.iter().find(|m| m.verb == Verb::ReviewedPrs).unwrap();
            (item.detail)(&Ctx {
                merge_into: MergeInto::PullRequests,
                reviewed_prs: on,
                ..Default::default()
            })
        };
        assert!(reviewed(true).contains("holds no merge or gate"), "{}", reviewed(true));
        assert!(reviewed(false).contains("this account opened"), "{}", reviewed(false));
        assert!(detail(Verb::MergeTrain, MergeInto::PullRequests).contains("the forge merges"));
        assert!(detail(Verb::MergeTrain, MergeInto::Main).contains("merges quiet REVIEW branches"));
        assert!(detail(Verb::MergeInto, MergeInto::Main).contains("no forge is read"));
        let c = Ctx { merge_into: MergeInto::PullRequests, ..Default::default() };
        assert_eq!(value(Verb::MergeInto, &c), Some(Value::choice(&["main", "pull requests"], 1)));
        assert_eq!(SettingsSection::for_verb(Verb::MergeInto), SettingsSection::Behaviour);
    }

    /// Every row a Settings page draws has a value beside its name (T-717)
    /// and lives in the section `for_verb` names, so a door back to it
    /// lands on its own page: `for_verb` reads the pages' own lists, so
    /// what this holds is that no row is listed on two pages. A choice
    /// marks one of its own options.
    #[test]
    fn every_setting_has_a_value() {
        let full = Ctx {
            notify: true,
            notify_done: true,
            merge_train: true,
            merge_into: crate::board::MergeInto::Branch("staging".into()),
            tab_title: true,
            ..Default::default()
        };
        let mut seen = 0;
        for section in SettingsSection::ALL {
            for item in settings_items(&Ctx { settings_section: section, ..full.clone() }) {
                assert_eq!(SettingsSection::for_verb(item.verb), section, "{:?}", item.verb);
                match value(item.verb, &full) {
                    Some(Value::Choice { options, at, .. }) => assert!(at < options.len()),
                    Some(_) => {}
                    None => panic!("{:?} has no value", item.verb),
                }
                seen += 1;
            }
        }
        let live_rows = SETTINGS_ITEMS.iter().filter(|item| item.live(&full)).count()
            + NOTIFY_ITEMS.iter().filter(|item| item.live(&full)).count();
        assert_eq!(seen, live_rows, "every live row is on a page");
        assert!(settings_items(&Ctx {
            settings_section: SettingsSection::Behaviour,
            merge_into: crate::board::MergeInto::Branch("staging".into()),
            ..Default::default()
        })
        .iter()
        .any(|item| item.verb == Verb::PromoteMain));
        assert_eq!(value(Verb::Quit, &full), None, "a menu row is not a setting");
    }

    /// Board scope's words (T-361, T-717): the row's right edge says where
    /// the value comes from — `machine`, `set here`, `inherited` — and the
    /// detail quotes the machine's value on a row this board sets. Nothing
    /// in machine scope, and nothing on board state.
    #[test]
    fn scope_words_say_inherited_set_or_machine() {
        let row = |v: Verb| SETTINGS_ITEMS.iter().find(|i| i.verb == v).expect("row");
        let machine = Ctx::default();
        assert_eq!(
            item_detail(row(Verb::KeepAwake), &machine),
            (row(Verb::KeepAwake).detail)(&machine)
        );
        let board = Ctx {
            pref_scope_board: true,
            board_overrides: vec![(PrefKey::KeepAwake, "off")],
            ..Default::default()
        };
        assert_eq!(scope_word(row(Verb::KeepAwake), &machine), None);
        let set = item_detail(row(Verb::KeepAwake), &board);
        assert!(set.starts_with("machine: off ∙ ") && set.ends_with(" ∙ inherit last"), "{set}");
        assert_eq!(scope_word(row(Verb::KeepAwake), &board), Some("set here"));
        assert_eq!(scope_word(row(Verb::MergeTrain), &board), Some("inherited"));
        let inherited = item_detail(row(Verb::MergeTrain), &board);
        assert_eq!(inherited, (row(Verb::MergeTrain).detail)(&board));
        assert_eq!(scope_word(row(Verb::StatusLine), &board), Some("machine"));
        assert_eq!(scope_word(row(Verb::McpTools), &board), None, "board state");
        let door = item_detail(row(Verb::McpTools), &board);
        assert_eq!(door, (row(Verb::McpTools).detail)(&board), "board state has no scope words");
        // Machine scope reads this board's value too (T-751), so a row the
        // board sets says so and names the machine's beside it.
        let overridden = Ctx { pref_scope_board: false, ..board };
        let here = item_detail(row(Verb::KeepAwake), &overridden);
        assert!(here.starts_with("set on this board ∙ machine: off ∙ "), "{here}");
        assert!(!here.contains("inherit last"), "{here}");
        let plain = item_detail(row(Verb::MergeTrain), &overridden);
        assert_eq!(plain, (row(Verb::MergeTrain).detail)(&overridden));
    }

    /// The Default tier row's detail (T-751): the row names this board's
    /// tier in either scope, so a board's own pick names the machine's
    /// beside it in both, and machine scope says it is the board's.
    /// Cost covers (T-1894): each state's detail line is the proposal's.
    #[test]
    fn cost_covers_says_what_the_period_counts() {
        let row = SETTINGS_ITEMS.iter().find(|i| i.verb == Verb::CostCovers).expect("row");
        let mut c = Ctx { week_start_word: "Monday", ..Ctx::default() };
        let mut lines = vec![];
        let mut said = |c: &Ctx| {
            let line = (row.detail)(c);
            lines.push(line.clone());
            line
        };
        assert_eq!(said(&c), "shows once $ on the board turns the corner to cost");
        c.card_cost = true;
        c.cost_period_word = "all";
        assert_eq!(said(&c), "every agent and conversation the ticket ever had");
        assert!(matches!(value(Verb::CostCovers, &c), Some(Value::Choice { at: 0, .. })));
        c.cost_period_word = "today";
        assert_eq!(said(&c), "since local midnight");
        c.cost_since = Some("00:30".into());
        assert_eq!(said(&c), "since 00:30: costs are kept by the UTC hour");
        c.cost_period_word = "week";
        c.week_start_word = "Saturday";
        assert_eq!(said(&c), "since Saturday 00:30: costs are kept by the UTC hour");
        c.cost_since = None;
        assert_eq!(said(&c), "since Saturday, your week's first day");
        assert!(matches!(value(Verb::CostCovers, &c), Some(Value::Choice { at: 2, .. })));
        c.cost_period_word = "month";
        assert_eq!(said(&c), "since the first day of this month");
        assert!(matches!(value(Verb::CostCovers, &c), Some(Value::Choice { at: 3, .. })));
        c.cost_since = Some("00:30".into());
        assert_eq!(said(&c), "since the 1st at 00:30, in whole UTC hours");
        c.cost_period_unsupported = true;
        assert_eq!(said(&c), "this daemon counts all time only");
        // Never cut: Settings has 52 detail cells at 60 columns.
        for line in &lines {
            assert!(line.chars().count() <= 52, "{line}");
        }
        assert_eq!(pref_key(Verb::CostCovers), Some(PrefKey::CostPeriod));
        assert_eq!(SettingsSection::for_verb(Verb::CostCovers), SettingsSection::Appearance);
    }

    #[test]
    fn default_tier_detail_names_the_other_layer() {
        let row = SETTINGS_ITEMS.iter().find(|i| i.verb == Verb::DefaultTier).expect("row");
        let here = Ctx {
            tier_default: "quick".into(),
            tier_default_summary: "sonnet".into(),
            tier_default_here: true,
            tier_machine_default: "coder".into(),
            ..Default::default()
        };
        assert_eq!(value(Verb::DefaultTier, &here), Some(Value::Word("quick".into())));
        assert_eq!(item_detail(row, &here), "set on this board ∙ machine: coder ∙ sonnet");
        let board = Ctx { pref_scope_board: true, ..here.clone() };
        assert_eq!(value(Verb::DefaultTier, &board), Some(Value::Word("quick".into())));
        assert_eq!(item_detail(row, &board), "set here ∙ machine: coder ∙ sonnet");
        let inherits = Ctx { tier_default_here: false, ..board };
        assert_eq!(item_detail(row, &inherits), "inherited from the machine ∙ sonnet");
    }

    /// A clicked hint presses one key (T-716): a binding's first atom when
    /// every atom does the same thing, nothing when its hint spells several
    /// directions at once.
    #[test]
    fn a_click_presses_a_hint_only_when_it_names_one_move() {
        let find = |scope: Scope, verb: Verb| {
            bindings(scope).iter().find(|b| b.verb == verb).expect("bound")
        };
        assert_eq!(click_key(find(Scope::Board, Verb::Act)), Some(Key::Enter));
        assert_eq!(click_key(find(Scope::Board, Verb::CursorLeft)), None, "hjkl is four moves");
        assert_eq!(click_key(find(Scope::Diff, Verb::PageDown)), None, "{{ }} is two");
        assert_eq!(click_key(find(Scope::Global, Verb::Help)), Some(Key::Char('?')));
        // Every hint a footer can show either presses its first key or
        // names a move it cannot pick: a click never lands on a wrong verb.
        for scope in Scope::ALL {
            for b in bindings(scope) {
                if let Some(k) = click_key(b) {
                    assert_eq!(k, b.keys[0], "{:?}", b.verb);
                    assert!(b
                        .keys
                        .iter()
                        .all(|a| directional(b.verb, *a) == directional(b.verb, k)));
                }
            }
        }
    }
}
