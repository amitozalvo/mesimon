//! A hand opened in place with its detail (T-1884): the open and the fold
//! on the frame clock, the rows a drag in the detail copies, the step's
//! command as a stop, and the detail's scroll where it is longer than the
//! room. The rows themselves are drawn by `ui::ticket::answers`.
use super::hand_answers::Sheet;
use super::*;
use mesimon_core::person_hand::OpenHand;
use ulid::Ulid;

/// How long a hand takes to open or fold: the editor's `GROW`.
pub(crate) const HAND_GROW_MS: u64 = 180;

/// A hand opening or folding, on the app's clock.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HandMotion {
    pub ticket: Ulid,
    pub id: String,
    pub opening: bool,
    pub at_ms: u64,
    /// How open the hand was when this motion began, 0 to 1: a fold asked
    /// mid-open starts from where the hand had reached.
    pub from: f32,
}

impl HandMotion {
    /// How open the hand is at `now`, eased out, 0 to 1.
    pub fn open_at(&self, now: u64) -> f32 {
        let t = (now.saturating_sub(self.at_ms) as f32 / HAND_GROW_MS as f32).min(1.0);
        let e = 1.0 - (1.0 - t) * (1.0 - t);
        if self.opening {
            self.from + (1.0 - self.from) * e
        } else {
            self.from * (1.0 - e)
        }
    }

    pub fn done(&self, now: u64) -> bool {
        now.saturating_sub(self.at_ms) >= HAND_GROW_MS
    }
}

/// A detail row as the board's drag copies it (T-1884).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CopyRow {
    /// Cells from the bar's column to the row's words.
    pub x: u16,
    /// The words drawn.
    pub drawn: String,
    /// The line this row is a piece of, for one kept as written (a command,
    /// a fence's line): a drag copies from it, not from the rows on screen.
    pub code: Option<CodeRow>,
    /// A row the board wrapped: copied, it joins the row above with a space,
    /// or with nothing where the wrap broke a word (`in_word`).
    pub joins: bool,
    pub in_word: bool,
}

/// A row's place in a line kept as written (T-2164). The rows of one line
/// share its `text`, which is how they are known from an equal line's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CodeRow {
    pub text: std::rc::Rc<str>,
    /// Characters of `text` before the row's own.
    pub at: usize,
}

/// A detail row where this frame drew it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScreenRow {
    pub y: u16,
    /// The bar's column.
    pub x: u16,
    /// The preview pane's right edge: a drag begun past it is the rail's.
    pub right: u16,
    pub row: CopyRow,
}

/// The rows an open hand last drew under its rule and its answer rows:
/// what its fold draws once the sheet is gone.
#[derive(Clone, Debug, Default)]
pub(crate) struct Folding {
    pub id: String,
    /// The hand's bar in the needs-you ink.
    pub lit: bool,
    pub detail: Vec<ratatui::text::Line<'static>>,
    pub dock: Vec<ratatui::text::Line<'static>>,
}

/// What the open hand keeps between frames for its detail.
#[derive(Default)]
pub(crate) struct Open {
    pub motion: Option<HandMotion>,
    /// Rows the windowed detail is scrolled by (`j`/`k`), and the most the
    /// last frame allowed.
    pub scroll: std::cell::Cell<usize>,
    pub max_scroll: std::cell::Cell<usize>,
    /// The detail ran past the room this frame: `j`/`k` scroll it.
    pub windowed: std::cell::Cell<bool>,
    /// The rows PgDn/PgUp move: the window's, a row kept.
    pub page: std::cell::Cell<usize>,
    /// The detail rows on screen this frame, for a drag that starts there.
    pub rows: std::cell::RefCell<Vec<ScreenRow>>,
    pub folding: std::cell::RefCell<Option<Folding>>,
    /// When `c` copied the picked command: its row flashes as a pick's does.
    pub copied: Option<u64>,
    /// The rows the narrow page's rail last left the preview with no hand
    /// open: where SESSIONS steps aside from (T-1884).
    pub closed_reserve: std::cell::Cell<Option<u16>>,
    /// The rows SESSIONS has still to give the open hand this frame: its
    /// rows are laid for the room it opens into.
    pub room_gain: std::cell::Cell<usize>,
    /// The hand the last look found open, whether on the whole screen
    /// (T-1931) and whether one of its fields had the keys: its rise onto
    /// it, the lit head's row on the page drawn this frame, and a page drawn
    /// under the rise.
    pub stood: std::cell::RefCell<Option<(String, bool, bool)>>,
    pub full_motion: std::cell::Cell<Option<FullMotion>>,
    pub lit_at: std::cell::Cell<Option<u16>>,
    pub underlay: std::cell::Cell<bool>,
}

/// The hand rising onto the whole screen of its ticket's page (T-1931), on
/// the app's clock. The way back is the page's own: the hand folds where it
/// stands on it, as T-1884's does (Plan frame e).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FullMotion {
    pub ticket: Ulid,
    pub at_ms: u64,
}

impl FullMotion {
    /// How far onto the whole screen at `now`, eased out, 0 to 1; `None`
    /// once it stands.
    pub fn full_at(&self, now: u64) -> Option<f32> {
        let t = now.saturating_sub(self.at_ms) as f32 / HAND_GROW_MS as f32;
        (t < 1.0).then_some(1.0 - (1.0 - t) * (1.0 - t))
    }
}

/// One stop `^n`/`^p` walks in the open hand: a link, or a step's command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Link(String),
    Command(String),
}

impl App {
    /// How open hand `id` is drawn now, 0 to 1, while it opens or folds;
    /// `None` when it stands still.
    pub(crate) fn hand_open_fraction(&self, id: &str) -> Option<f32> {
        let now = (self.now)();
        let m = self.answers.open.motion.as_ref()?;
        (m.id == id && !m.done(now) && self.ticket_page() == Some(m.ticket)).then(|| m.open_at(now))
    }

    /// Whether the cursor's hand is `id`: an open hand's rows and its fold
    /// draw only under its own head (T-1884).
    pub(crate) fn on_cursor(&self, id: &str) -> bool {
        self.rail_hand().is_some_and(|(row, _)| row.id == id)
            && self.hand_left.borrow().as_deref() != Some(id)
    }

    /// The hand folding with no sheet left, and how open it still is: only
    /// while the cursor is still on it.
    pub(crate) fn hand_folding(&self) -> Option<(String, f32)> {
        let m = self.answers.open.motion.as_ref()?;
        if m.opening || !self.on_cursor(&m.id) {
            return None;
        }
        self.hand_open_fraction(&m.id).map(|f| (m.id.clone(), f))
    }

    /// Whether a hand is opening or folding, or its copied command
    /// flashing: the page's frames run fast.
    pub(crate) fn hand_moving(&self) -> bool {
        self.answers.open.motion.as_ref().is_some_and(|m| !m.done((self.now)()))
            || self.command_ack_ms().is_some()
            || self.full_fraction().is_some()
            || self.full_slide().is_some()
    }

    /// The hand gone onto the whole screen since the last look begins its
    /// rise now (T-1931): at the key or click that sent it, or at the frame
    /// that first drew a change the wire made. Card moves off or the
    /// terminal unfocused, it is there at once; gone off it, nothing moves.
    ///
    /// A hand opened, folded or gone to the other layout lays its answers
    /// elsewhere, and a field opened or closed takes their clicks away or
    /// gives them back: a press held across either is let go (T-2029).
    pub(crate) fn mark_full_motion(&self) {
        let full = self.hand_full();
        let open = &self.answers.open;
        let stands =
            self.sheet_hand().map(|(s, h)| (s.id.clone(), full, Self::sheet_typing_live(s, h)));
        if *open.stood.borrow() == stands {
            return;
        }
        self.let_go_press();
        let was_full = open.stood.replace(stands).is_some_and(|(_, full, _)| full);
        if was_full != full {
            let rise = self
                .ticket_page()
                .filter(|_| full && self.page_motion())
                .map(|ticket| FullMotion { ticket, at_ms: (self.now)() });
            open.full_motion.set(rise);
        }
    }

    /// How far the hand has risen onto the whole screen (T-1931), 0 to 1,
    /// while it rises on its own ticket's page; `None` when it stands.
    pub(crate) fn full_fraction(&self) -> Option<f32> {
        let m = self.answers.open.full_motion.get()?;
        if self.ticket_page() != Some(m.ticket) || !self.hand_full() {
            return None;
        }
        m.full_at((self.now)())
    }

    /// Ms into the copied command's flash, while it runs.
    pub(crate) fn command_ack_ms(&self) -> Option<u64> {
        let since = (self.now)().saturating_sub(self.answers.open.copied?);
        (since < crate::theme::LINK_ACK_MS).then_some(since)
    }

    /// Hand `h` begins to open or fold. Only a hand with a detail moves,
    /// and only where the page's words may (`page_motion`): anywhere else it
    /// is there in one frame, as the answer sheet always was.
    pub(crate) fn move_hand(&mut self, ticket: Ulid, h: &OpenHand, opening: bool) {
        self.answers.lift.set(0);
        if opening {
            self.answers.open.scroll.set(0);
        }
        if !self.page_motion() || !super::hand_texts::has_detail(h) {
            self.answers.open.motion = None;
            return;
        }
        let now = (self.now)();
        let from = match self.hand_open_fraction(&h.id) {
            Some(f) => f,
            None if opening => 0.0,
            None => 1.0,
        };
        self.answers.open.motion =
            Some(HandMotion { ticket, id: h.id.clone(), opening, at_ms: now, from });
    }

    /// The open hand folded where it is, its draft kept: the fold runs
    /// from wherever it had opened to (T-1884).
    pub(crate) fn fold_in_place(&mut self, answered: bool) {
        let open = self.sheet_hand().map(|(s, h)| (s.ticket, h.clone()));
        if answered {
            // An answered hand folds the rows it drew, as Esc does, in the
            // answered ink (`answers::splice`): cut at once, they would drop
            // the page under a window standing at its end (T-1884).
            if let Some(k) = self.answers.open.folding.borrow_mut().as_mut() {
                k.lit = false;
            }
        }
        if let Some((ticket, h)) = open {
            self.move_hand(ticket, &h, false);
        }
    }

    /// The open hand's stops for `^n`/`^p`: its links, the web links of
    /// its why and its detail (the reader's, before the hand opened in
    /// place), then a step's command, which `c` copies whole and Enter
    /// leaves alone.
    pub(crate) fn sheet_stops(&self, h: &OpenHand) -> Vec<Stop> {
        let mut urls = Self::sheet_links(h);
        // A hand without a detail walks its links as it always did in place;
        // its why's are walked on the whole screen (T-1931).
        if !super::hand_texts::has_detail(h) && !self.hand_full() {
            return urls.into_iter().map(Stop::Link).collect();
        }
        let mut words: Vec<String> = h.ask.iter().map(|a| a.why.clone()).collect();
        if let Some(super::hand_texts::Text::Ready { detail, kept: true, .. }) = self.hand_text(h) {
            words.push(detail.clone());
        }
        let mut commands = Vec::new();
        for text in words {
            for link in mesimon_core::links::extract(&crate::peek::sanitize(&text)) {
                match link.target {
                    mesimon_core::links::Found::Url(url) if !urls.contains(&url) => urls.push(url),
                    mesimon_core::links::Found::Command(c) if !commands.contains(&c) => {
                        commands.push(c)
                    }
                    _ => {}
                }
            }
        }
        let mut stops: Vec<Stop> = urls.into_iter().map(Stop::Link).collect();
        stops.extend(commands.into_iter().map(Stop::Command));
        if let Some(c) = self.hand_command(h) {
            stops.retain(|s| *s != Stop::Command(c.clone()));
            stops.push(Stop::Command(c));
        }
        stops
    }

    /// Whether a stop is picked in the open hand's rows: the footer is the
    /// pick's (`LINK`), as a page pick's is.
    pub(crate) fn sheet_picked(&self) -> bool {
        self.sheet_hand().is_some_and(|(s, h)| s.link.is_some() && !Self::sheet_typing_live(s, h))
    }

    /// Whether the open sheet's pick is the step's command, drawn picked.
    pub(crate) fn command_picked(&self, s: &Sheet, h: &OpenHand) -> bool {
        let Some(command) = self.hand_command(h) else { return false };
        s.link.and_then(|i| self.sheet_stops(h).get(i).cloned()) == Some(Stop::Command(command))
    }

    /// `j`/`k` in the open hand whose detail is windowed: the words move
    /// under the head, the answer rows stay. True when the key was taken.
    pub(crate) fn scroll_detail(&mut self, down: bool) -> bool {
        self.shift_detail(down, 1)
    }

    /// PgDn/PgUp in the open hand whose detail is windowed: a page of its
    /// words, a row kept. True when the key was taken.
    pub(crate) fn page_detail(&mut self, down: bool) -> bool {
        let page = self.answers.open.page.get().max(1);
        self.shift_detail(down, page)
    }

    /// The windowed detail moved `rows` down or up, within its scroll.
    fn shift_detail(&mut self, down: bool, rows: usize) -> bool {
        let o = &self.answers.open;
        if !o.windowed.get() {
            return false;
        }
        let at = o.scroll.get();
        o.scroll.set(if down {
            (at + rows).min(o.max_scroll.get())
        } else {
            at.saturating_sub(rows)
        });
        true
    }

    /// The name of the other computer that holds `ticket`'s session, where
    /// one does: a hand's detail is kept there.
    pub(crate) fn detail_host(&self, ticket: Ulid) -> Option<String> {
        self.remote_host(ticket).map(|h| h.split(" · ").next().unwrap_or_default().to_string())
    }
}
