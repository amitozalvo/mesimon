//! The per-machine preferences file: `~/.local/state/mesimon/prefs.json`.
//!
//! Two slots — the theme for a DARK terminal and the theme for a LIGHT one —
//! because that is how the author already runs their editor (one scheme when
//! macOS is dark, another when it is light). Which slot is worn is the
//! ground: the terminal's answer at launch, or, while the two slots hold
//! different themes (`Prefs::follows_os`, T-625), the OS's appearance for
//! as long as the board is open. The Settings rows edit both slots; a pick
//! never changes the ground.
//!
//! A third pick, `theme`, is one theme for both grounds (T-863), kept apart
//! from the two slots: whichever was picked last is worn. A `theme` pick
//! leaves the slots as they were, and a slot's pick drops `theme`, so the
//! other slot goes back to its own pick, never to the shared one.
//!
//! It sits at the state ROOT beside `update-check.json`: one binary per
//! machine, so one preference per machine, and README promise 1 already
//! covers `~/.local/state/mesimon/` where `~/.config/` would be a new write
//! (and would collide with promise 2, "no config mutation").
//!
//! **A preference, not a cache** — the inverse of the stamp's rule. A file
//! written by a newer mesimon is READ where it can be and never overwritten
//! (its writes are barred for the session, like the four state files); an
//! unreadable one falls to the defaults with a notice, and the next pick
//! rewrites it. Saving MERGES into the loaded document, so a name this build
//! does not know in the other slot survives a pick in this one.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use mesimon_core::channel::Channel;
use mesimon_core::notify::Sound;
use mesimon_core::prefs::PrefKey;
use mesimon_core::snooze::Weekday;

use crate::theme::{Flavor, Ground, Slot};

pub(crate) const SCHEMA: u64 = 1;

/// The editor row's word for the ladder (T-864).
pub(crate) const AUTO: &str = "auto";

/// A pref's words in one table, in declaration order: `key` (the word in
/// the file, and the word `doctor` says) and `from_key` back, and with
/// `ring` the `next` stop Enter cycles to, which is that same order.
macro_rules! pref_words {
    ($ty:ident { $($v:ident => $w:literal),+ $(,)? }) => {
        impl $ty {
            pub const fn key(self) -> &'static str {
                match self {
                    $($ty::$v => $w),+
                }
            }

            pub fn from_key(s: &str) -> Option<Self> {
                match s {
                    $($w => Some($ty::$v),)+
                    _ => None,
                }
            }
        }
    };
    (ring $ty:ident { $($v:ident => $w:literal),+ $(,)? }) => {
        pref_words!($ty { $($v => $w),+ });
        impl $ty {
            /// Every value, in ring order.
            pub const ALL: &[$ty] = &[$($ty::$v),+];

            pub fn next(self) -> Self {
                let i = Self::ALL.iter().position(|v| *v == self).unwrap_or(0);
                Self::ALL[(i + 1) % Self::ALL.len()]
            }
        }
    };
}

/// Where the board's reply row shows (T-237), one value rather than two
/// flags because the ladder has an invariant (`All` implies the cursor
/// card's) that two flags could spell wrong. Remembered in the machine file
/// since T-365. The cursor card's by default since T-1132, when `p` went:
/// Settings › Appearance cycles it, `P` widens it to every card and back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeekLevel {
    /// The cursor card's latest reply.
    #[default]
    Cursor,
    /// Every card's (`P`).
    All,
    Off,
}

pref_words!(ring PeekLevel {
    Cursor => "cursor",
    All => "all",
    Off => "off",
});

/// The live terminal at the foot of a ticket page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AgentScreen {
    #[default]
    Horizon,
    Shoreline,
    /// No scene: the pane sits on the page's own ground and ink (T-1782).
    None,
}

pref_words!(ring AgentScreen {
    Horizon => "horizon",
    Shoreline => "shoreline",
    None => "none",
});

/// What the terminal's tab reads (T-492): nothing of ours, the board's
/// name alone, or `mesimon ∙ <board>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabTitle {
    Off,
    /// `<board>`.
    Project,
    /// `mesimon ∙ <board>`.
    #[default]
    Mesimon,
}

pref_words!(ring TabTitle {
    Off => "off",
    Project => "project",
    Mesimon => "mesimon",
});

impl TabTitle {
    /// The row's word for it.
    pub const fn name(self) -> &'static str {
        match self {
            TabTitle::Off => "off",
            TabTitle::Project => "project name",
            TabTitle::Mesimon => "mesimon ∙ project name",
        }
    }

    pub const fn is_on(self) -> bool {
        !matches!(self, TabTitle::Off)
    }
}

/// How iTerm2 marks the tab while any ticket needs you (T-492): not at
/// all, its indicator dot, or the whole tab's chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabColor {
    Off,
    Dot,
    #[default]
    Tab,
}

pref_words!(ring TabColor {
    Off => "off",
    Dot => "dot",
    Tab => "tab",
});

impl TabColor {
    pub const fn name(self) -> &'static str {
        match self {
            TabColor::Off => "off",
            TabColor::Dot => "the tab's dot",
            TabColor::Tab => "the whole tab",
        }
    }
}

/// What the subscription quota line above the board's keys shows (T-327).
/// Near a limit by default: the line is silent until a provider warns, which
/// is when it is worth a glance — and every window is one row away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UsageLine {
    #[default]
    Near,
    Every,
    Headline,
    Off,
}

pref_words!(ring UsageLine {
    Near => "near",
    Every => "every",
    Headline => "headline",
    Off => "off",
});

impl UsageLine {
    /// The row's word for it.
    pub const fn name(self) -> &'static str {
        match self {
            UsageLine::Near => "near a limit",
            UsageLine::Every => "every window",
            UsageLine::Headline => "the headline",
            UsageLine::Off => "off",
        }
    }
}

/// What a card's corner says (T-327): how long the card has sat, or what its
/// ticket's agents have cost — `$` on the board flips it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardCorner {
    #[default]
    Age,
    Cost,
}

pref_words!(ring CardCorner {
    Age => "age",
    Cost => "cost",
});

/// The period a cost corner and the ticket page count, by the cost
/// chart's calendar (each UTC hour's start through the local clock).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum CostPeriod {
    All,
    Today,
    Week,
    #[default]
    Month,
}

pref_words!(ring CostPeriod {
    All => "all",
    Today => "today",
    Week => "week",
    Month => "month",
});

impl CostPeriod {
    /// The words a row, a label and the page say for it.
    pub const fn name(self) -> &'static str {
        match self {
            CostPeriod::All => "all time",
            CostPeriod::Today => "today",
            CostPeriod::Week => "this week",
            CostPeriod::Month => "this month",
        }
    }
}

/// How a ticket's `Summary` section shows on its card (T-696): the
/// progress underline on every card and the rows under the selected
/// card's reply, the rows alone, or nothing on the cards — `^j` lists it
/// whichever is set. Full by default: the underline is the reason the
/// section exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SummaryShow {
    #[default]
    Full,
    /// The rows under the selected card's reply only; no underline.
    Hover,
    /// Nothing on the cards.
    None,
}

pref_words!(ring SummaryShow {
    Full => "full",
    Hover => "hover",
    None => "none",
});

/// How the board lays its tickets out (T-1240): its columns side by side,
/// or a table, one row per ticket under its column's header. Appearance
/// keeps the choice in the board's preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BoardView {
    #[default]
    Columns,
    Table,
}

pref_words!(ring BoardView {
    Columns => "columns",
    Table => "table",
});

/// A card's second line names the ticket's pull requests (T-739): always,
/// only as news until the cursor rests on the card (the new reply's decay),
/// or never — the ticket page lists them either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardPrs {
    #[default]
    Always,
    News,
    Off,
}

pref_words!(ring CardPrs {
    Always => "always",
    News => "news",
    Off => "off",
});

/// How often the board fetches the remote (T-739). Off by default: the
/// fetch writes remote-tracking refs, which promise 1 allows only once a
/// person turns it on. The daemon reads the same key off the files
/// (`gitstatus::fetch_every_resolved`); the TUI only shows and sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FetchEvery {
    #[default]
    Off,
    One,
    Five,
    Fifteen,
}

pref_words!(ring FetchEvery {
    Off => "off",
    One => "1m",
    Five => "5m",
    Fifteen => "15m",
});

impl FetchEvery {
    /// The word the Settings row and the status line show.
    pub fn show(self) -> &'static str {
        match self {
            FetchEvery::Off => "off",
            FetchEvery::One => "1 min",
            FetchEvery::Five => "5 min",
            FetchEvery::Fifteen => "15 min",
        }
    }
}

/// Who posts a banner (T-676): mesimon's own helper, with the mascot, or
/// the terminal the board runs in, by an escape and signed as itself — so
/// a managed Mac that audits every launch has nothing of ours to audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotifyVia {
    #[default]
    Mesimon,
    Terminal,
}

pref_words!(ring NotifyVia {
    Mesimon => "mesimon",
    Terminal => "terminal",
});

/// When the quota line names a window's reset time (T-327).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UsageResets {
    /// Beside a window the provider warns about.
    #[default]
    Near,
    Always,
    Never,
}

pref_words!(ring UsageResets {
    Near => "near",
    Always => "always",
    Never => "never",
});

impl UsageResets {
    pub const fn name(self) -> &'static str {
        match self {
            UsageResets::Near => "near a limit",
            UsageResets::Always => "always",
            UsageResets::Never => "never",
        }
    }
}

#[derive(Clone)]
pub(crate) struct Prefs {
    pub dark: Flavor,
    pub light: Flavor,
    /// The `dark and light` pick (T-863): worn on both grounds while it is
    /// set, over the two slots. A view from `overlay` carries none: its
    /// slots are what each ground wears.
    pub both: Option<Flavor>,
    /// A ticket back from a snooze wears needs-you until looked at (T-74).
    /// On by default; the Esc menu's row flips it. Same file, no schema
    /// move: an absent key reads as the default and a save keeps it.
    pub snooze_needs_you: bool,
    /// The day a week starts on — what the snooze ring's last rung, `next
    /// Monday 9:00`, means by "next week". Monday by default; the Settings
    /// row cycles Monday → Sunday → Saturday. Same file, no schema move.
    pub week_start: Weekday,
    /// The merge train (2026-09-04): while every claude on the board is idle,
    /// mesimon fast-forwards finished REVIEW branches and asks idle agents
    /// whose branch fell behind to rebase + test. ON by default since T-610
    /// (the author's settings review): it prompts an agent with no per-press
    /// gesture, and this row is where the consent is taken back. A file that
    /// says `false` keeps it off. The TUI pushes it to the daemon; the
    /// daemon never reads this file.
    pub merge_train: bool,
    /// After a train merge, paste the merged notice into that agent (starts
    /// a turn). On by default; only meaningful while the train is on.
    pub merge_train_notice: bool,
    /// The private tmux server's status line sits at the TOP of an agent's
    /// pane (T-264) — where the board's own header was — instead of tmux's
    /// default bottom. Off by default; the TUI pushes it to the daemon, which
    /// owns the server and never reads this file.
    pub status_top: bool,
    /// The edge around the live terminal preview, per machine.
    pub agent_screen: AgentScreen,
    /// The terminal's own tab or window title says which board this is
    /// (T-492): off, the board's name, or `mesimon ∙ <board>`. Off by
    /// default: a title is the terminal's, and renaming somebody's tab is a
    /// thing they ask for. Per machine, like the status line — the title
    /// belongs to the terminal the board runs in, not to a repo. The two
    /// after it shape the words and are read only while it is on.
    pub tab_title: TabTitle,
    /// `2 need you ∙ <board>` while any ticket does. On by default.
    pub tab_title_needs_you: bool,
    /// The ticket whose pane is on screen, through a focus. On by default.
    pub tab_title_focus: bool,
    /// A progress ring in the tab (OSC 9;4): spinning while an agent is
    /// mid-turn, red while one needs you. Off by default, the title's rule.
    pub tab_progress: bool,
    /// iTerm2 paints the whole tab (`OSC 6`) in the theme's hint-line
    /// colour — the footer band's, `selected` — and repaints it when the
    /// theme changes (T-528). The needs-you whole-tab colour paints over
    /// it while any ticket needs you. Off by default; inert elsewhere.
    pub tab_theme: bool,
    /// iTerm2 marks the tab in the theme's attention colour while any
    /// ticket needs you: its indicator dot (`OSC 21337`) or the whole
    /// tab's chrome (`OSC 6`). Off by default; inert on every other
    /// terminal.
    pub tab_color: TabColor,
    /// iTerm2's tab subtitle (`OSC 21337 status=`) counts what needs you
    /// and what is working. Off by default; inert elsewhere.
    pub tab_subtitle: bool,
    /// iTerm2's tab icon is the shin — resting, or the needs-you pose
    /// while any ticket does — through `SetProfileProperty`, which
    /// changes this session's copy of the profile and never the saved
    /// one. Off by default; inert elsewhere.
    pub tab_icon: bool,
    /// Hold this machine awake while an agent is mid-turn (T-288). OFF by
    /// default and deliberately, for `notify`'s reason one level up: changing
    /// what a machine does about power is a thing the user asks for, never a
    /// thing an update starts doing. Held only while a board is open, and
    /// only where `caffeine::find` found a rung.
    pub keep_awake: bool,
    /// Hold this machine awake on AC power for 15 minutes after interactive
    /// Remote Control use (T-1527). Global only, off by default; held by each
    /// paired board's daemon.
    pub keep_awake_remote: bool,
    /// A snake plays itself in the board's empty cells after an hour with
    /// no key or click (T-870). OFF by default (T-884): a game is a thing
    /// the person asks for, never a thing the board starts by itself.
    pub idle_snake: bool,
    /// Board Enter opens the ticket page by default. Turning this off
    /// makes Enter go to the agent.
    pub enter_ticket_page: bool,
    /// The board says it out loud (T-282): an OS banner and a sound when an
    /// agent needs you. OFF by default and deliberately — the board is quiet
    /// on purpose, and a channel out is a thing the user asks for, never a
    /// thing an update starts doing. Nothing else in this group is read
    /// while it is off.
    pub notify: bool,
    /// Also when a turn finishes (`Idle{EndTurn}`), not only when an agent is
    /// blocked. On by default: it is the half that answers "can I go do
    /// something else", and the needs-you half is on already.
    pub notify_done: bool,
    /// Show the banner even while the board's own terminal has focus. Off by
    /// default — the card is already saying it in the one saturated colour,
    /// and a banner over the board it duplicates is noise. The SOUND plays
    /// either way; this row is only about the banner.
    pub notify_focused: bool,
    /// Say it even about the ticket whose agent pane you are attached to
    /// (T-292). Off by default: what happened in that pane is on the screen
    /// in front of you, so a banner points at nothing and the chime is for a
    /// turn you just watched land. Unlike [`Prefs::notify_focused`] this row
    /// governs the SOUND too — on the board a chime still says "go look",
    /// and inside the pane there is nowhere to go.
    pub notify_in_pane: bool,
    /// Say what the crown is woken for on the agents it started — their
    /// finished turn, their question or plan where the crown answers, a
    /// raised hand — to the person as well (T-678). Off by default: the
    /// crown is told, and it acts on it or raises its own hand.
    pub notify_crown: bool,
    /// May a banner QUOTE the agent — its last line, and a raised hand's own
    /// sentence (T-292)? On by default: the words are why the banner was
    /// worth sending, and the ticket alone is what T-292 was filed against.
    /// Off is for a machine whose lock screen other people see: the board,
    /// the ticket's key and its title still go, and so does mesimon's own
    /// reason word, which is from a fixed set and describes no work.
    pub notify_words: bool,
    /// The sound for a blocked agent, and the sound for a turn landing. Two,
    /// so the difference is audible without looking. `Sound::Off` is a rung
    /// of each ring, so either can be silenced on its own.
    pub notify_sound_needs_you: Sound,
    pub notify_sound_done: Sound,
    /// iTerm2 bounces its dock icon once when an agent needs you (T-492).
    /// Off by default, under the notifications switch like the rest of
    /// its group; inert on every other terminal and inside an outer tmux.
    pub notify_dock_bounce: bool,
    /// Who posts the banner (T-676): mesimon's helper by default, or the
    /// terminal. Per machine, and never a fallback from one to the other:
    /// a terminal that cannot post shows nothing.
    pub notify_via: NotifyVia,
    /// The rung `p`/`P` left the board's reply row on (T-365), so the next
    /// board opens the way this one was left. Off by default — absent is
    /// how every board opened before the key existed — and the setter's
    /// write is conditional like the week's: a rung this build does not
    /// know survives until a press replaces it.
    pub peek: PeekLevel,
    /// Offer the starter `CROWN.md` playbook when crowning a ticket with no
    /// `CROWN.md` present yet (T-1554). ON by default; `i` in the offer or
    /// Settings › Crown turns it off (machine-wide, or per board with `b`).
    pub crown_offer: bool,
    /// The board's *Add a crown* card (T-2079). ON until `d d` deletes it,
    /// and then off on every board of this machine for good. No Settings row:
    /// `^o` with no ticket under the cursor makes a crown either way.
    pub crown_card: bool,
    /// The crown's actions strike their tickets with a bolt and land on
    /// their titles (T-544). ON by default: it is how a person follows the
    /// crowned agent without opening its pane. Per machine — motion on a
    /// screen is about the person watching it, not about a repo.
    pub crown_lightning: bool,
    /// The ticket page's shin in its larger drawing where the terminal has
    /// room for it (T-1575). ON by default; off keeps the small one and the
    /// narrow rail. Per machine: it is about the terminal.
    pub shin_detail: bool,
    /// A card moved by anything but this board's own keys plays its move
    /// (T-817): out where it was, a trail, in where it went, then a bold
    /// glyph until the cursor rests on it. ON by default; per machine,
    /// as the crown's lightning is — motion is about the person watching.
    pub card_moves: bool,
    /// Column widths (T-1135): the columns' `Width` rows and the cursor
    /// grow apply. OFF by default; per machine, as the card moves are — it
    /// is about the person reading.
    pub column_widths: bool,
    /// The cursor's column takes XL's share of the board while the cursor
    /// is in it (T-1135), under `column_widths`. OFF by default; per machine.
    pub cursor_grow: bool,
    /// The board reads the mouse (T-716): clicks, the wheel and hover. ON
    /// by default; off leaves the terminal its own text selection. Per
    /// machine — it is about the terminal.
    pub mouse: bool,
    /// The subscription quota line above the board's keys (T-327) and what it
    /// may use: silent until a provider warns by default, every window and
    /// both providers on, a reset time beside a warning. Per machine — a
    /// quota is one sign-in's, whichever board shows it. Nothing is read for
    /// a provider that is off, or while the line is.
    pub usage_line: UsageLine,
    pub usage_5h: bool,
    pub usage_week: bool,
    pub usage_model: bool,
    pub usage_resets: UsageResets,
    pub usage_claude: bool,
    pub usage_codex: bool,
    /// agy's windows on the line (T-1237): its sessions' own reports.
    pub usage_agy: bool,
    /// What the cards' corner says: age by default, cost on `$` (T-327).
    pub card_corner: CardCorner,
    /// What period that cost counts, this month by default.
    pub cost_period: CostPeriod,
    /// The release channel the update check follows (T-946), `None` while
    /// the file names none: then the running build's own channel, read by
    /// `release_channel()`. Kept absent rather than defaulted so an unstable
    /// build can tell a machine that never chose from one that chose stable.
    pub release_channel: Option<Channel>,
    /// How a ticket's summary shows on its card (T-696).
    pub summary: SummaryShow,
    /// A resting card shows what its agent said since the person last
    /// looked, one muted line under its title (T-720). ON by default; per
    /// machine, a view preference like the summary's.
    pub new_replies: bool,
    /// How often the board fetches the remote (T-739); off by default.
    pub fetch_every: FetchEvery,
    /// A card's second line names its pull requests (T-739); always, by
    /// default.
    pub card_prs: CardPrs,
    /// The editor `^g` opens (T-864): one by name, or `None` for `auto`,
    /// the ladder `external::Editors` reads. Per machine.
    pub editor: Option<&'static str>,
    /// The document as loaded, so a save keeps what it does not understand.
    doc: Map<String, Value>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            dark: Flavor::Graphite,
            light: Flavor::Chalk,
            both: None,
            snooze_needs_you: true,
            week_start: Weekday::Monday,
            merge_train: true,
            merge_train_notice: true,
            status_top: false,
            agent_screen: AgentScreen::default(),
            tab_title: TabTitle::Mesimon,
            tab_title_needs_you: false,
            tab_title_focus: true,
            tab_progress: false,
            tab_theme: true,
            tab_color: TabColor::Tab,
            tab_subtitle: true,
            tab_icon: true,
            keep_awake: false,
            keep_awake_remote: false,
            idle_snake: false,
            enter_ticket_page: true,
            notify: true,
            notify_done: true,
            notify_focused: false,
            notify_in_pane: false,
            notify_crown: false,
            notify_words: true,
            notify_sound_needs_you: Sound::Chime,
            notify_sound_done: Sound::Tick,
            notify_dock_bounce: false,
            notify_via: NotifyVia::Mesimon,
            peek: PeekLevel::Cursor,
            crown_offer: true,
            crown_card: true,
            crown_lightning: true,
            shin_detail: true,
            card_moves: true,
            column_widths: false,
            cursor_grow: false,
            mouse: true,
            usage_line: UsageLine::Near,
            usage_5h: true,
            usage_week: true,
            usage_model: true,
            usage_resets: UsageResets::Near,
            usage_claude: true,
            usage_codex: true,
            usage_agy: true,
            card_corner: CardCorner::Age,
            cost_period: CostPeriod::default(),
            release_channel: None,
            summary: SummaryShow::Full,
            new_replies: true,
            fetch_every: FetchEvery::Off,
            card_prs: CardPrs::Always,
            editor: None,
            doc: Map::new(),
        }
    }
}

// The JSON keys are `PrefKey::name()`, one list for both files (T-361).
const SNOOZE_KEY: &str = PrefKey::SnoozeNeedsYou.name();
const WEEK_START_KEY: &str = PrefKey::WeekStart.name();
const MERGE_TRAIN_KEY: &str = PrefKey::MergeTrain.name();
const MERGE_TRAIN_NOTICE_KEY: &str = PrefKey::MergeTrainNotice.name();
const STATUS_TOP_KEY: &str = PrefKey::StatusTop.name();
const TAB_TITLE_KEY: &str = PrefKey::TabTitle.name();
const TAB_TITLE_NEEDS_YOU_KEY: &str = PrefKey::TabTitleNeedsYou.name();
const TAB_TITLE_FOCUS_KEY: &str = PrefKey::TabTitleFocus.name();
const TAB_PROGRESS_KEY: &str = PrefKey::TabProgress.name();
const TAB_THEME_KEY: &str = PrefKey::TabTheme.name();
const TAB_COLOR_KEY: &str = PrefKey::TabColor.name();
const TAB_SUBTITLE_KEY: &str = PrefKey::TabSubtitle.name();
const TAB_ICON_KEY: &str = PrefKey::TabIcon.name();
const NOTIFY_DOCK_BOUNCE_KEY: &str = PrefKey::NotifyDockBounce.name();
const NOTIFY_VIA_KEY: &str = PrefKey::NotifyVia.name();
const KEEP_AWAKE_KEY: &str = PrefKey::KeepAwake.name();
const KEEP_AWAKE_REMOTE_KEY: &str = PrefKey::KeepAwakeRemote.name();
const IDLE_SNAKE_KEY: &str = PrefKey::IdleSnake.name();
const ENTER_TICKET_PAGE_KEY: &str = PrefKey::EnterTicketPage.name();
/// T-870's key for the snake switch. Every save from that build wrote its
/// `true` whether or not the person chose it, so it is never read: the
/// switch moved to a new key (T-884), and a save drops this one.
const IDLE_SNAKE_RETIRED_KEY: &str = "idle_snake";
const NOTIFY_KEY: &str = PrefKey::Notify.name();
const NOTIFY_DONE_KEY: &str = PrefKey::NotifyDone.name();
const NOTIFY_FOCUSED_KEY: &str = PrefKey::NotifyFocused.name();
const NOTIFY_IN_PANE_KEY: &str = PrefKey::NotifyInPane.name();
const NOTIFY_CROWN_KEY: &str = PrefKey::NotifyCrown.name();
const NOTIFY_WORDS_KEY: &str = PrefKey::NotifyWords.name();
const NOTIFY_SOUND_NEEDS_YOU_KEY: &str = PrefKey::NotifySoundNeedsYou.name();
const NOTIFY_SOUND_DONE_KEY: &str = PrefKey::NotifySoundDone.name();
const PEEK_KEY: &str = PrefKey::Peek.name();
const CROWN_OFFER_KEY: &str = PrefKey::CrownOffer.name();
const CROWN_CARD_KEY: &str = PrefKey::CrownCard.name();
const CROWN_LIGHTNING_KEY: &str = PrefKey::CrownLightning.name();
const SHIN_DETAIL_KEY: &str = PrefKey::ShinDetail.name();
const CARD_MOVES_KEY: &str = PrefKey::CardMoves.name();
const COLUMN_WIDTHS_KEY: &str = PrefKey::ColumnWidths.name();
const CURSOR_GROW_KEY: &str = PrefKey::CursorGrow.name();
const MOUSE_KEY: &str = PrefKey::Mouse.name();
const USAGE_LINE_KEY: &str = PrefKey::UsageLine.name();
const USAGE_5H_KEY: &str = PrefKey::UsageFiveHour.name();
const USAGE_WEEK_KEY: &str = PrefKey::UsageWeekly.name();
const USAGE_MODEL_KEY: &str = PrefKey::UsageModel.name();
const USAGE_RESETS_KEY: &str = PrefKey::UsageResets.name();
const USAGE_CLAUDE_KEY: &str = PrefKey::UsageClaude.name();
const USAGE_CODEX_KEY: &str = PrefKey::UsageCodex.name();
const USAGE_AGY_KEY: &str = PrefKey::UsageAgy.name();
const CARD_CORNER_KEY: &str = PrefKey::CardCorner.name();
pub(crate) const COST_PERIOD_KEY: &str = PrefKey::CostPeriod.name();
const SUMMARY_KEY: &str = PrefKey::Summary.name();
const NEW_REPLIES_KEY: &str = PrefKey::NewReplies.name();
const FETCH_EVERY_KEY: &str = PrefKey::FetchEvery.name();
const CARD_PRS_KEY: &str = PrefKey::CardPrs.name();
const BOARD_VIEW_KEY: &str = PrefKey::BoardView.name();
const EDITOR_KEY: &str = PrefKey::Editor.name();
const RELEASE_CHANNEL_KEY: &str = PrefKey::ReleaseChannel.name();

impl Prefs {
    /// The channel the update check follows: the one chosen, or where none
    /// is, the running build's (an `install.sh --channel unstable` install
    /// follows unstable with nothing written).
    pub fn release_channel(&self) -> Channel {
        self.release_channel.unwrap_or_else(Channel::running)
    }

    // The three bools are plain fields: `body()` writes every one on each
    // save. The week's day has a setter because its write is conditional —
    // a foreign day in the file survives until a pick replaces it.
    /// An explicit channel choice (T-946): the field and the document's word
    /// both, so a word this build does not know is replaced by the choice —
    /// unlike an ordinary save, which keeps such a word as a newer build's.
    pub(crate) fn set_release_channel(&mut self, c: Channel) {
        self.release_channel = Some(c);
        self.doc.insert(RELEASE_CHANNEL_KEY.into(), Value::from(c.word()));
    }

    /// The release channel's entry as a save of these prefs writes it: a
    /// word this build does not know outlives the field (`body`'s rule), a
    /// chosen channel is its word, and nothing chosen is no entry.
    pub(crate) fn release_word(&self) -> Option<Value> {
        let held = self.doc.get(RELEASE_CHANNEL_KEY);
        match (self.release_channel, held) {
            (_, Some(v)) if v.as_str().and_then(Channel::from_word).is_none() => Some(v.clone()),
            (Some(c), _) => Some(Value::from(c.word())),
            (None, held) => held.cloned(),
        }
    }

    /// Take the release channel's entry as another writer left it (T-946):
    /// a known word is the choice, an unfamiliar one is kept as a newer
    /// build's with nothing chosen here, and none is none — never the word
    /// these prefs held before.
    pub(crate) fn take_saved_release_word(&mut self, word: Option<&Value>) {
        match word {
            None => {
                self.release_channel = None;
                self.doc.remove(RELEASE_CHANNEL_KEY);
            }
            Some(v) => match v.as_str().and_then(Channel::from_word) {
                Some(c) => self.set_release_channel(c),
                None => {
                    self.release_channel = None;
                    self.doc.insert(RELEASE_CHANNEL_KEY.into(), v.clone());
                }
            },
        }
    }

    /// Only a pick writes the period into the document. Other saves keep
    /// the key exactly as loaded, including an absent or unfamiliar word.
    pub(crate) fn set_cost_period(&mut self, period: CostPeriod) {
        self.cost_period = period;
        self.doc.insert(COST_PERIOD_KEY.into(), Value::from(period.key()));
    }

    /// The same raw key we loaded and will save, until a pick or a
    /// reconcile changes it.
    pub(crate) fn cost_period_word(&self) -> Option<Value> {
        self.doc.get(COST_PERIOD_KEY).cloned()
    }

    /// Take up the `cost_period` key exactly as another board left it on
    /// disk (T-1894 review): the word itself, not only what this build reads
    /// it as, so a foreign word cached here never goes back over a choice
    /// made since, and one made elsewhere is kept as made.
    pub(crate) fn take_cost_period_word(&mut self, word: Option<Value>) {
        match word {
            Some(w) => self.doc.insert(COST_PERIOD_KEY.into(), w),
            None => self.doc.remove(COST_PERIOD_KEY),
        };
        self.cost_period = cost_period_in(&self.doc);
    }

    pub(crate) fn set_week_start(&mut self, day: Weekday) {
        self.week_start = day;
        self.doc.insert(WEEK_START_KEY.into(), Value::from(day.key()));
    }

    /// The two sound names take the week's shape rather than the bools': a
    /// name from a newer build's ring survives in the file until a pick here
    /// replaces it.
    pub(crate) fn set_sound_needs_you(&mut self, s: Sound) {
        self.notify_sound_needs_you = s;
        self.doc.insert(NOTIFY_SOUND_NEEDS_YOU_KEY.into(), Value::from(s.key()));
    }

    pub(crate) fn set_sound_done(&mut self, s: Sound) {
        self.notify_sound_done = s;
        self.doc.insert(NOTIFY_SOUND_DONE_KEY.into(), Value::from(s.key()));
    }

    /// The editor's pick (T-864) — like the week's day, a name a newer
    /// build knows survives in the file until a pick here replaces it.
    pub(crate) fn set_editor(&mut self, pick: Option<&'static str>) {
        self.editor = pick;
        self.doc.insert(EDITOR_KEY.into(), Value::from(pick.unwrap_or(AUTO)));
    }

    /// The reply row's rung (T-365) — a press replaces whatever the file
    /// held, a rung from a newer build included.
    pub(crate) fn set_peek(&mut self, level: PeekLevel) {
        self.peek = level;
        self.doc.insert(PEEK_KEY.into(), Value::from(level.key()));
    }

    /// Which providers the daemon should read for this board (T-327): the
    /// provider switches, while the line is on at all.
    pub(crate) fn usage_wants(&self) -> mesimon_core::usage::Wants {
        let on = self.usage_line != UsageLine::Off;
        mesimon_core::usage::Wants {
            claude: on && self.usage_claude,
            codex: on && self.usage_codex,
        }
    }

    /// What a ground wears: the `dark and light` pick while there is one,
    /// else the ground's own slot.
    pub(crate) fn for_ground(&self, g: Ground) -> Flavor {
        self.both.unwrap_or(match g {
            Ground::Dark => self.dark,
            Ground::Light => self.light,
        })
    }

    /// What one of the picker's three states holds: a slot's own pick, kept
    /// while `both` is worn, or the `both` pick — which two equal slots an
    /// older build wrote also read as.
    pub(crate) fn pick(&self, slot: Slot) -> Option<Flavor> {
        match slot {
            Slot::One(Ground::Dark) => Some(self.dark),
            Slot::One(Ground::Light) => Some(self.light),
            Slot::Both => both_of(self.both, Some(self.dark), Some(self.light)),
        }
    }

    /// The board follows the OS's light/dark appearance exactly while the
    /// two slots differ (T-625). T-485's switch is gone: two themes are the
    /// ask to follow, and with one for both there is nothing to follow. A
    /// `follow_os` an older build wrote stays in the file, unread.
    pub(crate) fn follows_os(&self) -> bool {
        self.for_ground(Ground::Dark) != self.for_ground(Ground::Light)
    }

    /// A slot's pick: worn on its ground from now on, so a `both` pick
    /// stops being worn and the other ground goes back to its own (T-863).
    pub(crate) fn set(&mut self, g: Ground, f: Flavor) {
        match g {
            Ground::Dark => self.dark = f,
            Ground::Light => self.light = f,
        }
        // A pick replaces whatever the slot held, a name from a newer build
        // included — this is the one write that outranks it.
        self.doc.insert(g.word().into(), Value::from(f.name()));
        self.both = None;
        self.doc.remove(PrefKey::Theme.name());
    }

    /// The `dark and light` pick: worn on both grounds, the slots kept.
    pub(crate) fn set_both(&mut self, f: Flavor) {
        self.both = Some(f);
        self.doc.insert(PrefKey::Theme.name().into(), Value::from(f.name()));
    }

    /// The machine's value overlaid with what one board sets (T-361). The
    /// result is a VIEW: it is what every reader reads and it is never
    /// saved — the machine file gets the machine copy, the board file the
    /// board's — so the `doc` it carries is the machine's, unused.
    pub(crate) fn overlay(&self, board: &BoardPrefs) -> Prefs {
        let mut p = self.clone();
        // Each ground's wear, the board's own first, then flattened: the
        // view's slots are what is worn and it holds no `both`.
        p.dark = board.for_ground(Ground::Dark).unwrap_or(self.for_ground(Ground::Dark));
        p.light = board.for_ground(Ground::Light).unwrap_or(self.for_ground(Ground::Light));
        p.both = None;
        for (key, slot) in [
            (PrefKey::SnoozeNeedsYou, &mut p.snooze_needs_you),
            (PrefKey::MergeTrain, &mut p.merge_train),
            (PrefKey::MergeTrainNotice, &mut p.merge_train_notice),
            (PrefKey::KeepAwake, &mut p.keep_awake),
            (PrefKey::Notify, &mut p.notify),
            (PrefKey::NotifyDone, &mut p.notify_done),
            (PrefKey::NotifyFocused, &mut p.notify_focused),
            (PrefKey::NotifyInPane, &mut p.notify_in_pane),
            (PrefKey::NotifyCrown, &mut p.notify_crown),
            (PrefKey::NotifyWords, &mut p.notify_words),
            (PrefKey::NotifyDockBounce, &mut p.notify_dock_bounce),
            (PrefKey::CrownOffer, &mut p.crown_offer),
        ] {
            if let Some(v) = board.bool(key) {
                *slot = v;
            }
        }
        if let Some(v) = board.sound(PrefKey::NotifySoundNeedsYou) {
            p.notify_sound_needs_you = v;
        }
        if let Some(v) = board.sound(PrefKey::NotifySoundDone) {
            p.notify_sound_done = v;
        }
        if let Some(v) = board.word(PrefKey::FetchEvery).and_then(FetchEvery::from_key) {
            p.fetch_every = v;
        }
        p
    }

    /// What this copy holds for one key, as a word: `on`/`off`, a theme's
    /// name, a sound's name, a day. The row's detail quotes it as "the
    /// machine's".
    pub(crate) fn word(&self, key: PrefKey) -> &'static str {
        let onoff = |b: bool| if b { "on" } else { "off" };
        match key {
            PrefKey::Dark => self.dark.name(),
            PrefKey::Light => self.light.name(),
            PrefKey::Theme => self.both.map_or("", Flavor::name),
            PrefKey::SnoozeNeedsYou => onoff(self.snooze_needs_you),
            PrefKey::WeekStart => self.week_start.name(),
            PrefKey::MergeTrain => onoff(self.merge_train),
            PrefKey::MergeTrainNotice => onoff(self.merge_train_notice),
            PrefKey::StatusTop => {
                if self.status_top {
                    "top"
                } else {
                    "bottom"
                }
            }
            PrefKey::AgentScreen => self.agent_screen.key(),
            PrefKey::TabTitle => self.tab_title.key(),
            PrefKey::TabTitleNeedsYou => onoff(self.tab_title_needs_you),
            PrefKey::TabTitleFocus => onoff(self.tab_title_focus),
            PrefKey::TabProgress => onoff(self.tab_progress),
            PrefKey::TabTheme => onoff(self.tab_theme),
            PrefKey::TabColor => self.tab_color.key(),
            PrefKey::TabSubtitle => onoff(self.tab_subtitle),
            PrefKey::TabIcon => onoff(self.tab_icon),
            PrefKey::KeepAwake => onoff(self.keep_awake),
            PrefKey::KeepAwakeRemote => onoff(self.keep_awake_remote),
            PrefKey::IdleSnake => onoff(self.idle_snake),
            PrefKey::EnterTicketPage => onoff(self.enter_ticket_page),
            PrefKey::Notify => onoff(self.notify),
            PrefKey::NotifyDone => onoff(self.notify_done),
            PrefKey::NotifyFocused => onoff(self.notify_focused),
            PrefKey::NotifyInPane => onoff(self.notify_in_pane),
            PrefKey::NotifyCrown => onoff(self.notify_crown),
            PrefKey::NotifyWords => onoff(self.notify_words),
            PrefKey::NotifySoundNeedsYou => self.notify_sound_needs_you.name(),
            PrefKey::NotifySoundDone => self.notify_sound_done.name(),
            PrefKey::NotifyDockBounce => onoff(self.notify_dock_bounce),
            PrefKey::NotifyVia => self.notify_via.key(),
            PrefKey::Peek => self.peek.key(),
            PrefKey::CrownOffer => onoff(self.crown_offer),
            PrefKey::CrownCard => onoff(self.crown_card),
            PrefKey::CrownLightning => onoff(self.crown_lightning),
            PrefKey::ShinDetail => onoff(self.shin_detail),
            PrefKey::CardMoves => onoff(self.card_moves),
            PrefKey::ColumnWidths => onoff(self.column_widths),
            PrefKey::CursorGrow => onoff(self.cursor_grow),
            PrefKey::Mouse => onoff(self.mouse),
            PrefKey::NewReplies => onoff(self.new_replies),
            PrefKey::UsageLine => self.usage_line.key(),
            PrefKey::UsageFiveHour => onoff(self.usage_5h),
            PrefKey::UsageWeekly => onoff(self.usage_week),
            PrefKey::UsageModel => onoff(self.usage_model),
            PrefKey::UsageResets => self.usage_resets.key(),
            PrefKey::UsageClaude => onoff(self.usage_claude),
            PrefKey::UsageCodex => onoff(self.usage_codex),
            PrefKey::UsageAgy => onoff(self.usage_agy),
            PrefKey::CardCorner => self.card_corner.key(),
            PrefKey::CostPeriod => self.cost_period.key(),
            PrefKey::Summary => self.summary.key(),
            PrefKey::FetchEvery => self.fetch_every.key(),
            PrefKey::CardPrs => self.card_prs.key(),
            PrefKey::BoardView => "", // Kept only in BoardPrefs.
            PrefKey::Editor => self.editor.unwrap_or(AUTO),
            PrefKey::ReleaseChannel => self.release_channel().word(),
        }
    }

    pub(crate) fn cycle_agent_screen(&mut self) {
        self.agent_screen = self.agent_screen.next();
        self.doc.remove(PrefKey::AgentScreen.name());
    }

    fn body(&self) -> String {
        let mut doc = self.doc.clone();
        doc.remove(BOARD_VIEW_KEY);
        doc.insert("schema_version".into(), Value::from(SCHEMA));
        for (key, f) in [("dark", self.dark), ("light", self.light)] {
            // A name this build does not know is a newer build's pick for
            // that slot; the fallback it read as is not written over it.
            let foreign = doc
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|s| Flavor::from_name(s).is_none());
            if !foreign {
                doc.insert(key.into(), Value::from(f.name()));
            }
        }
        // `set` took a dropped `both` out of the document; one this build
        // could not read stays, as a slot's foreign name does.
        if let Some(f) = self.both {
            doc.insert(PrefKey::Theme.name().into(), Value::from(f.name()));
        }
        doc.insert(SNOOZE_KEY.into(), Value::from(self.snooze_needs_you));
        doc.insert(MERGE_TRAIN_KEY.into(), Value::from(self.merge_train));
        doc.insert(MERGE_TRAIN_NOTICE_KEY.into(), Value::from(self.merge_train_notice));
        doc.insert(STATUS_TOP_KEY.into(), Value::from(self.status_top));
        // Keep foreign words until the person cycles the Agent screen row.
        doc.entry(PrefKey::AgentScreen.name())
            .or_insert_with(|| Value::from(self.agent_screen.key()));
        let foreign_title = doc
            .get(TAB_TITLE_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| TabTitle::from_key(v).is_none());
        if !foreign_title {
            doc.insert(TAB_TITLE_KEY.into(), Value::from(self.tab_title.key()));
        }
        let foreign_color = doc
            .get(TAB_COLOR_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| TabColor::from_key(v).is_none());
        if !foreign_color {
            doc.insert(TAB_COLOR_KEY.into(), Value::from(self.tab_color.key()));
        }
        doc.insert(TAB_TITLE_NEEDS_YOU_KEY.into(), Value::from(self.tab_title_needs_you));
        doc.insert(TAB_TITLE_FOCUS_KEY.into(), Value::from(self.tab_title_focus));
        doc.insert(TAB_PROGRESS_KEY.into(), Value::from(self.tab_progress));
        doc.insert(TAB_THEME_KEY.into(), Value::from(self.tab_theme));
        doc.insert(TAB_SUBTITLE_KEY.into(), Value::from(self.tab_subtitle));
        doc.insert(TAB_ICON_KEY.into(), Value::from(self.tab_icon));
        doc.insert(NOTIFY_DOCK_BOUNCE_KEY.into(), Value::from(self.notify_dock_bounce));
        doc.insert(KEEP_AWAKE_KEY.into(), Value::from(self.keep_awake));
        doc.insert(KEEP_AWAKE_REMOTE_KEY.into(), Value::from(self.keep_awake_remote));
        doc.remove(IDLE_SNAKE_RETIRED_KEY);
        doc.insert(IDLE_SNAKE_KEY.into(), Value::from(self.idle_snake));
        doc.insert(ENTER_TICKET_PAGE_KEY.into(), Value::from(self.enter_ticket_page));
        doc.insert(NOTIFY_KEY.into(), Value::from(self.notify));
        doc.insert(NOTIFY_DONE_KEY.into(), Value::from(self.notify_done));
        doc.insert(NOTIFY_FOCUSED_KEY.into(), Value::from(self.notify_focused));
        doc.insert(NOTIFY_IN_PANE_KEY.into(), Value::from(self.notify_in_pane));
        doc.insert(NOTIFY_CROWN_KEY.into(), Value::from(self.notify_crown));
        doc.insert(NOTIFY_WORDS_KEY.into(), Value::from(self.notify_words));
        doc.insert(CROWN_OFFER_KEY.into(), Value::from(self.crown_offer));
        doc.insert(CROWN_CARD_KEY.into(), Value::from(self.crown_card));
        doc.insert(CROWN_LIGHTNING_KEY.into(), Value::from(self.crown_lightning));
        doc.insert(SHIN_DETAIL_KEY.into(), Value::from(self.shin_detail));
        doc.insert(CARD_MOVES_KEY.into(), Value::from(self.card_moves));
        doc.insert(COLUMN_WIDTHS_KEY.into(), Value::from(self.column_widths));
        doc.insert(CURSOR_GROW_KEY.into(), Value::from(self.cursor_grow));
        doc.insert(MOUSE_KEY.into(), Value::from(self.mouse));
        doc.insert(NEW_REPLIES_KEY.into(), Value::from(self.new_replies));
        for (key, v) in [
            (USAGE_5H_KEY, self.usage_5h),
            (USAGE_WEEK_KEY, self.usage_week),
            (USAGE_MODEL_KEY, self.usage_model),
            (USAGE_CLAUDE_KEY, self.usage_claude),
            (USAGE_CODEX_KEY, self.usage_codex),
            (USAGE_AGY_KEY, self.usage_agy),
        ] {
            doc.insert(key.into(), Value::from(v));
        }
        // The two named usage words keep a newer build's word, as a foreign
        // theme name is kept.
        if !doc
            .get(USAGE_LINE_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| UsageLine::from_key(v).is_none())
        {
            doc.insert(USAGE_LINE_KEY.into(), Value::from(self.usage_line.key()));
        }
        if !doc
            .get(USAGE_RESETS_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| UsageResets::from_key(v).is_none())
        {
            doc.insert(USAGE_RESETS_KEY.into(), Value::from(self.usage_resets.key()));
        }
        if !doc
            .get(NOTIFY_VIA_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| NotifyVia::from_key(v).is_none())
        {
            doc.insert(NOTIFY_VIA_KEY.into(), Value::from(self.notify_via.key()));
        }
        if !doc
            .get(CARD_CORNER_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| CardCorner::from_key(v).is_none())
        {
            doc.insert(CARD_CORNER_KEY.into(), Value::from(self.card_corner.key()));
        }
        // Written only once chosen: absent is "the build's own" (above).
        if let Some(c) = self.release_channel {
            if !doc
                .get(RELEASE_CHANNEL_KEY)
                .and_then(Value::as_str)
                .is_some_and(|v| Channel::from_word(v).is_none())
            {
                doc.insert(RELEASE_CHANNEL_KEY.into(), Value::from(c.word()));
            }
        }
        if !doc
            .get(SUMMARY_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| SummaryShow::from_key(v).is_none())
        {
            doc.insert(SUMMARY_KEY.into(), Value::from(self.summary.key()));
        }
        if !doc
            .get(FETCH_EVERY_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| FetchEvery::from_key(v).is_none())
        {
            doc.insert(FETCH_EVERY_KEY.into(), Value::from(self.fetch_every.key()));
        }
        if !doc
            .get(CARD_PRS_KEY)
            .and_then(Value::as_str)
            .is_some_and(|v| CardPrs::from_key(v).is_none())
        {
            doc.insert(CARD_PRS_KEY.into(), Value::from(self.card_prs.key()));
        }
        for (key, s) in [
            (NOTIFY_SOUND_NEEDS_YOU_KEY, self.notify_sound_needs_you),
            (NOTIFY_SOUND_DONE_KEY, self.notify_sound_done),
        ] {
            // A sound this build does not know is a newer build's pick; like
            // a foreign theme name, the default it read as is not written
            // over it.
            let foreign =
                doc.get(key).and_then(Value::as_str).is_some_and(|v| Sound::from_key(v).is_none());
            if !foreign {
                doc.insert(key.into(), Value::from(s.key()));
            }
        }
        // A day this build does not know is a newer build's; like a foreign
        // theme name, the default it read as is not written over it.
        let foreign = doc
            .get(WEEK_START_KEY)
            .and_then(Value::as_str)
            .is_some_and(|s| Weekday::from_key(s).is_none());
        if !foreign {
            doc.insert(WEEK_START_KEY.into(), Value::from(self.week_start.key()));
        }
        // The editor's name, the week's rule again.
        let foreign = doc
            .get(EDITOR_KEY)
            .and_then(Value::as_str)
            .is_some_and(|s| s != AUTO && crate::external::known_word(s).is_none());
        if !foreign {
            doc.insert(EDITOR_KEY.into(), Value::from(self.editor.unwrap_or(AUTO)));
        }
        // The reply row's rung, the week's rule again.
        let foreign = doc
            .get(PEEK_KEY)
            .and_then(Value::as_str)
            .is_some_and(|s| PeekLevel::from_key(s).is_none());
        if !foreign {
            doc.insert(PEEK_KEY.into(), Value::from(self.peek.key()));
        }
        Value::Object(doc).to_string() + "\n"
    }
}

#[derive(Default)]
pub(crate) struct Loaded {
    pub prefs: Prefs,
    /// A newer build wrote it: read what is readable, write nothing back.
    pub write_barred: bool,
    /// One line for the status row at startup, or nothing.
    pub notice: Option<String>,
}

/// One board's overrides of the machine's preferences (T-361):
/// `~/.local/state/mesimon/<proj16>/prefs.json`, the TUI's second file.
/// SPARSE — it holds only the keys this board sets, and an absent key means
/// "inherit the machine's" for a shared preference. Board view defaults
/// to columns. Kept as the loaded document, like `Prefs::doc`,
/// so a key this build does not know survives a save; a value this build
/// cannot parse (a newer build's theme name, say) reads as inherit and is
/// not written over until a pick of that key replaces it. A machine-only key
/// (`PrefKey::board_overridable` false) in the file is ignored by `overlay`
/// and kept by `save`, in case a newer build made it overridable.
#[derive(Default, Clone)]
pub(crate) struct BoardPrefs {
    doc: Map<String, Value>,
}

pub(crate) const BOARD_SCHEMA: u64 = 1;

impl BoardPrefs {
    pub(crate) fn board_view(&self) -> BoardView {
        self.word(PrefKey::BoardView).and_then(BoardView::from_key).unwrap_or_default()
    }

    pub(crate) fn set_board_view(&mut self, view: BoardView) {
        self.set_word(PrefKey::BoardView, view.key());
    }

    pub(crate) fn bool(&self, key: PrefKey) -> Option<bool> {
        if !key.board_overridable() {
            return None;
        }
        self.doc.get(key.name()).and_then(Value::as_bool)
    }

    pub(crate) fn sound(&self, key: PrefKey) -> Option<Sound> {
        if !key.board_overridable() {
            return None;
        }
        self.doc.get(key.name()).and_then(Value::as_str).and_then(Sound::from_key)
    }

    pub(crate) fn flavor(&self, g: Ground) -> Option<Flavor> {
        self.doc.get(g.word()).and_then(Value::as_str).and_then(Flavor::from_name)
    }

    /// This board's `dark and light` pick (T-863).
    pub(crate) fn both(&self) -> Option<Flavor> {
        self.doc.get(PrefKey::Theme.name()).and_then(Value::as_str).and_then(Flavor::from_name)
    }

    /// What this board has a ground wear, or `None` to inherit the machine's.
    pub(crate) fn for_ground(&self, g: Ground) -> Option<Flavor> {
        self.both().or(self.flavor(g))
    }

    /// What this board holds for one of the picker's states: `Prefs::pick`
    /// on the sparse file, `None` where it inherits.
    pub(crate) fn pick(&self, slot: Slot) -> Option<Flavor> {
        match slot {
            Slot::One(g) => self.flavor(g),
            Slot::Both => {
                both_of(self.both(), self.flavor(Ground::Dark), self.flavor(Ground::Light))
            }
        }
    }

    /// A named value's word, as the file spells it (T-739): the caller
    /// parses it, so a word a newer build wrote reads as unset here.
    pub(crate) fn word(&self, key: PrefKey) -> Option<&str> {
        if !key.board_overridable() {
            return None;
        }
        self.doc.get(key.name()).and_then(Value::as_str)
    }

    /// Present AND readable by this build — what "set for this board" means.
    pub(crate) fn is_set(&self, key: PrefKey) -> bool {
        match key {
            PrefKey::Dark => self.flavor(Ground::Dark).is_some(),
            PrefKey::Light => self.flavor(Ground::Light).is_some(),
            PrefKey::Theme => self.both().is_some(),
            PrefKey::NotifySoundNeedsYou | PrefKey::NotifySoundDone => self.sound(key).is_some(),
            PrefKey::WeekStart
            | PrefKey::StatusTop
            | PrefKey::AgentScreen
            | PrefKey::TabTitle
            | PrefKey::TabTitleNeedsYou
            | PrefKey::TabTitleFocus
            | PrefKey::TabProgress
            | PrefKey::TabTheme
            | PrefKey::TabColor
            | PrefKey::TabSubtitle
            | PrefKey::TabIcon
            | PrefKey::NotifyVia
            | PrefKey::Peek
            | PrefKey::UsageLine
            | PrefKey::UsageFiveHour
            | PrefKey::UsageWeekly
            | PrefKey::UsageModel
            | PrefKey::UsageResets
            | PrefKey::UsageClaude
            | PrefKey::UsageCodex
            | PrefKey::UsageAgy
            | PrefKey::CardCorner
            | PrefKey::CostPeriod
            | PrefKey::Summary
            | PrefKey::CardPrs
            | PrefKey::KeepAwakeRemote
            | PrefKey::ReleaseChannel => false,
            PrefKey::FetchEvery => self.word(key).and_then(FetchEvery::from_key).is_some(),
            PrefKey::BoardView => self.word(key).and_then(BoardView::from_key).is_some(),
            _ => self.bool(key).is_some(),
        }
    }

    pub(crate) fn set_bool(&mut self, key: PrefKey, v: bool) {
        debug_assert!(key.board_overridable() && key.is_bool());
        self.doc.insert(key.name().into(), Value::from(v));
    }

    pub(crate) fn set_sound(&mut self, key: PrefKey, s: Sound) {
        debug_assert!(matches!(key, PrefKey::NotifySoundNeedsYou | PrefKey::NotifySoundDone));
        self.doc.insert(key.name().into(), Value::from(s.key()));
    }

    /// A slot's pick on this board: as on the machine, it drops the board's
    /// `both` (T-863).
    pub(crate) fn set_flavor(&mut self, g: Ground, f: Flavor) {
        self.doc.insert(g.word().into(), Value::from(f.name()));
        self.doc.remove(PrefKey::Theme.name());
    }

    /// This board's `dark and light` pick, its slots kept.
    pub(crate) fn set_both(&mut self, f: Flavor) {
        self.doc.insert(PrefKey::Theme.name().into(), Value::from(f.name()));
    }

    /// A named value, by its word (T-739).
    pub(crate) fn set_word(&mut self, key: PrefKey, word: &str) {
        debug_assert!(key.board_overridable() && !key.is_bool());
        self.doc.insert(key.name().into(), Value::from(word));
    }

    /// Back to inheriting: the key leaves the file.
    pub(crate) fn clear(&mut self, key: PrefKey) {
        self.doc.remove(key.name());
    }

    pub(crate) fn overridden(&self) -> Vec<PrefKey> {
        PrefKey::ALL
            .iter()
            .copied()
            .filter(|k| *k != PrefKey::BoardView && self.is_set(*k))
            .collect()
    }

    fn body(&self) -> String {
        let mut doc = self.doc.clone();
        doc.insert("schema_version".into(), Value::from(BOARD_SCHEMA));
        Value::Object(doc).to_string() + "\n"
    }
}

#[derive(Default)]
pub(crate) struct LoadedBoard {
    pub prefs: BoardPrefs,
    pub write_barred: bool,
    pub notice: Option<String>,
}

/// Where this repo's overrides live, or `None` where the state dir cannot
/// be derived (the repo path does not resolve).
/// The `both` pick: the slot itself, or two equal grounds, which is how
/// an older build wrote one theme for both (T-863).
fn both_of(both: Option<Flavor>, dark: Option<Flavor>, light: Option<Flavor>) -> Option<Flavor> {
    both.or(match (dark, light) {
        (Some(d), Some(l)) if d == l => Some(d),
        _ => None,
    })
}

pub(crate) fn board_prefs_path(repo: &Path) -> Option<PathBuf> {
    mesimon_daemon::Paths::for_repo(repo).ok().map(|p| p.prefs_file())
}

pub(crate) fn load_board(path: &Path) -> LoadedBoard {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LoadedBoard::default(),
        Err(_) => return board_unreadable(),
    };
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(&text) else {
        return board_unreadable();
    };
    let schema = doc.get("schema_version").and_then(Value::as_u64).unwrap_or(0);
    let prefs = BoardPrefs { doc };
    if schema > BOARD_SCHEMA {
        return LoadedBoard {
            prefs,
            write_barred: true,
            notice: Some(
                "this board's prefs.json was written by a newer mesimon ∙ board picks last this session only"
                    .into(),
            ),
        };
    }
    LoadedBoard { prefs, write_barred: false, notice: None }
}

fn board_unreadable() -> LoadedBoard {
    LoadedBoard {
        prefs: BoardPrefs::default(),
        write_barred: false,
        notice: Some(
            "this board's prefs.json is unreadable ∙ its overrides are off until the next pick rewrites it"
                .into(),
        ),
    }
}

pub(crate) fn save_board(path: &Path, prefs: &BoardPrefs) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    mesimon_daemon::store::write_atomic(path, &prefs.body(), 0o644)
}

/// `mesimon doctor`'s `board prefs` line (T-361): the board's layout and
/// overrides, with the machine's values for the shared preferences.
pub fn board_doctor_line(repo: &Path) -> String {
    let Some(path) = board_prefs_path(repo) else {
        return "none (the repo path does not resolve)".into();
    };
    board_doctor_line_at(&path, || load_home().prefs)
}

fn board_doctor_line_at(path: &Path, machine_prefs: impl FnOnce() -> Prefs) -> String {
    let loaded = load_board(path);
    let set = loaded.prefs.overridden();
    let mut parts = Vec::new();
    if loaded.prefs.is_set(PrefKey::BoardView) {
        parts.push(format!("board_view: {}", loaded.prefs.board_view().key()));
    }
    if !set.is_empty() {
        let machine = machine_prefs();
        let resolved = machine.overlay(&loaded.prefs);
        let ours: Vec<String> =
            set.iter().map(|k| format!("{}: {}", k.name(), resolved.word(*k))).collect();
        let theirs: Vec<&str> = set.iter().map(|k| machine.word(*k)).collect();
        parts.push(format!("{} ∙ (machine: {})", ours.join(" ∙ "), theirs.join(", ")));
    }
    if parts.is_empty() {
        parts.push("none ∙ Settings ∙ b sets one for this board".into());
    }
    if let Some(n) = loaded.notice {
        parts.push(n);
    }
    parts.join(" ∙ ")
}

/// `~/.local/state/mesimon/prefs.json` — keyed off `HOME` rather than
/// `Paths`, like the update stamp, so `mesimon doctor` can answer without a
/// repo.
pub(crate) fn prefs_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/mesimon/prefs.json"))
}

/// An unstable build on a machine that never chose a channel chose
/// unstable by installing it: record that (T-946), so the promotion to a
/// stable build, which would otherwise follow its own channel, keeps the
/// machine on unstable. True when it wrote the choice into `prefs`.
pub(crate) fn adopt_release_channel(prefs: &mut Prefs, running: Channel) -> bool {
    if prefs.release_channel.is_some() || running != Channel::Unstable {
        return false;
    }
    prefs.release_channel = Some(Channel::Unstable);
    true
}

/// The update road's channel when no board is open (`mesimon update`):
/// the machine file's, after `adopt_release_channel` has had its say and
/// been saved. A record that could not be saved is the error, never
/// dropped: the caller installs nothing on it, or a promotion would land on
/// a machine that then follows stable.
pub(crate) fn follow_release_channel_home() -> Result<Channel, String> {
    follow_release_channel_at(prefs_path().as_deref(), Channel::running())
}

pub(crate) fn follow_release_channel_at(
    path: Option<&Path>,
    running: Channel,
) -> Result<Channel, String> {
    // No HOME: no file to keep a choice in, and no update road either
    // (`release::why_unfit` refuses first).
    let Some(path) = path else { return Ok(running) };
    let mut l = load(path);
    // A word this build does not know is a choice a newer build made: never
    // replaced automatically, and never read as no choice (T-946 round 3).
    if l.prefs.release_channel.is_none() && running == Channel::Unstable {
        if let Some(word) = l.prefs.doc.get(RELEASE_CHANNEL_KEY) {
            return Err(format!(
                "prefs.json names the release channel {word}, which this build does not know ∙ \
                 the channel was not recorded; mesimon channel unstable chooses one"
            ));
        }
    }
    if adopt_release_channel(&mut l.prefs, running) {
        if l.write_barred {
            return Err(
                "prefs.json was written by a newer mesimon ∙ the channel was not recorded".into()
            );
        }
        save(path, &l.prefs).map_err(|e| {
            format!("the channel was not recorded ∙ could not write {}: {e}", path.display())
        })?;
        // Success is unstable on disk, read back, and nothing else.
        if load(path).prefs.release_channel != Some(Channel::Unstable) {
            return Err(format!(
                "the channel was not recorded ∙ {} does not hold unstable after the save",
                path.display()
            ));
        }
    }
    Ok(l.prefs.release_channel.unwrap_or(running))
}

/// The release channel's raw entry in the file at `path` (T-946): `Some(None)`
/// for none (or no file), `None` when the file cannot be read, which is no
/// news about the channel.
pub(crate) fn saved_release_word(path: &Path) -> Option<Option<Value>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(&text) else { return None };
    Some(doc.get(RELEASE_CHANNEL_KEY).cloned())
}

/// The global `keep_awake_remote` value on disk (T-1527): `Some(false)` when
/// absent (or no file), `None` when unreadable so a transient error never flips
/// the in-memory switch.
pub(crate) fn saved_keep_awake_remote(path: &Path) -> Option<bool> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(&text) else { return None };
    Some(doc.get(KEEP_AWAKE_REMOTE_KEY).and_then(Value::as_bool).unwrap_or(false))
}

/// Only an absent key takes the default. Older builds also wrote "all"
/// on unrelated saves. Keep it, and keep reading unknown words as all time.
fn cost_period_in(doc: &serde_json::Map<String, Value>) -> CostPeriod {
    match doc.get(COST_PERIOD_KEY) {
        None => CostPeriod::default(),
        Some(v) => v.as_str().and_then(CostPeriod::from_key).unwrap_or(CostPeriod::All),
    }
}

/// The `cost_period` on disk (T-1894), for a save to take up a choice another
/// open board made since this one looked: the default when absent (or no file),
/// `None` when unreadable so a transient error never flips the choice.
#[cfg(test)]
pub(crate) fn saved_cost_period(path: &Path) -> Option<CostPeriod> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(CostPeriod::default()),
        Err(_) => return None,
    };
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(&text) else { return None };
    Some(cost_period_in(&doc))
}

/// The `cost_period` key on disk as written (T-1894 review): `Some(None)`
/// when absent (or no file), `None` when unreadable.
pub(crate) fn saved_cost_period_word(path: &Path) -> Option<Option<Value>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(None),
        Err(_) => return None,
    };
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(&text) else { return None };
    Some(doc.get(COST_PERIOD_KEY).cloned())
}

/// `mesimon channel <word>` (T-946): the choice saved through this file's
/// own writer, which is what `install.sh --channel` calls, so the shell never
/// writes JSON. That one field is replaced, a word this build does not know
/// included; every other key is kept as it was. Then the file is read back:
/// `Ok` means `channel` is what it holds now, and nothing else does.
pub(crate) fn save_release_channel(path: &Path, channel: Channel) -> Result<(), String> {
    let mut l = load(path);
    if l.write_barred {
        return Err("prefs.json was written by a newer mesimon ∙ not changed".into());
    }
    l.prefs.set_release_channel(channel);
    save(path, &l.prefs).map_err(|e| format!("could not write {}: {e}", path.display()))?;
    match load(path).prefs.release_channel {
        Some(c) if c == channel => Ok(()),
        other => Err(format!(
            "{} holds {} after the save, not {}",
            path.display(),
            other.map_or("no channel", Channel::word),
            channel.word()
        )),
    }
}

/// The file where it lives, or the defaults where there is none — what
/// every `doctor` line starts from.
pub(crate) fn load_home() -> Loaded {
    prefs_path().map(|p| load(&p)).unwrap_or_default()
}

pub(crate) fn load(path: &Path) -> Loaded {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::default(),
        Err(_) => return unreadable(),
    };
    let Ok(Value::Object(doc)) = serde_json::from_str::<Value>(&text) else {
        return unreadable();
    };
    let schema = doc.get("schema_version").and_then(Value::as_u64).unwrap_or(0);
    let slot = |key: &str, fallback: Flavor| {
        doc.get(key).and_then(Value::as_str).and_then(Flavor::from_name).unwrap_or(fallback)
    };
    let snooze_needs_you = doc.get(SNOOZE_KEY).and_then(Value::as_bool).unwrap_or(true);
    let merge_train = doc.get(MERGE_TRAIN_KEY).and_then(Value::as_bool).unwrap_or(true);
    let merge_train_notice =
        doc.get(MERGE_TRAIN_NOTICE_KEY).and_then(Value::as_bool).unwrap_or(true);
    let status_top = doc.get(STATUS_TOP_KEY).and_then(Value::as_bool).unwrap_or(false);
    let tab_title = doc
        .get(TAB_TITLE_KEY)
        .and_then(Value::as_str)
        .and_then(TabTitle::from_key)
        .unwrap_or_default();
    let tab_color = doc
        .get(TAB_COLOR_KEY)
        .and_then(Value::as_str)
        .and_then(TabColor::from_key)
        .unwrap_or_default();
    let flag =
        |key: &str, fallback: bool| doc.get(key).and_then(Value::as_bool).unwrap_or(fallback);
    let tab_title_needs_you = flag(TAB_TITLE_NEEDS_YOU_KEY, false);
    let tab_title_focus = flag(TAB_TITLE_FOCUS_KEY, true);
    let tab_progress = flag(TAB_PROGRESS_KEY, false);
    let tab_theme = flag(TAB_THEME_KEY, true);
    let tab_subtitle = flag(TAB_SUBTITLE_KEY, true);
    let tab_icon = flag(TAB_ICON_KEY, true);
    let notify_dock_bounce = flag(NOTIFY_DOCK_BOUNCE_KEY, false);
    let crown_offer = flag(CROWN_OFFER_KEY, true);
    let crown_card = flag(CROWN_CARD_KEY, true);
    let crown_lightning = flag(CROWN_LIGHTNING_KEY, true);
    let shin_detail = flag(SHIN_DETAIL_KEY, true);
    let card_moves = flag(CARD_MOVES_KEY, true);
    let column_widths = flag(COLUMN_WIDTHS_KEY, false);
    let cursor_grow = flag(CURSOR_GROW_KEY, false);
    let mouse = flag(MOUSE_KEY, true);
    let new_replies = flag(NEW_REPLIES_KEY, true);
    let keep_awake = doc.get(KEEP_AWAKE_KEY).and_then(Value::as_bool).unwrap_or(false);
    let keep_awake_remote = flag(KEEP_AWAKE_REMOTE_KEY, false);
    let idle_snake = flag(IDLE_SNAKE_KEY, false);
    let enter_ticket_page = flag(ENTER_TICKET_PAGE_KEY, true);
    let notify = doc.get(NOTIFY_KEY).and_then(Value::as_bool).unwrap_or(true);
    let notify_done = doc.get(NOTIFY_DONE_KEY).and_then(Value::as_bool).unwrap_or(true);
    let notify_focused = doc.get(NOTIFY_FOCUSED_KEY).and_then(Value::as_bool).unwrap_or(false);
    let notify_in_pane = doc.get(NOTIFY_IN_PANE_KEY).and_then(Value::as_bool).unwrap_or(false);
    let notify_crown = doc.get(NOTIFY_CROWN_KEY).and_then(Value::as_bool).unwrap_or(false);
    let notify_words = doc.get(NOTIFY_WORDS_KEY).and_then(Value::as_bool).unwrap_or(true);
    let sound = |key: &str, fallback: Sound| {
        doc.get(key).and_then(Value::as_str).and_then(Sound::from_key).unwrap_or(fallback)
    };
    let notify_sound_needs_you = sound(NOTIFY_SOUND_NEEDS_YOU_KEY, Sound::Chime);
    let notify_sound_done = sound(NOTIFY_SOUND_DONE_KEY, Sound::Tick);
    let week_start = doc
        .get(WEEK_START_KEY)
        .and_then(Value::as_str)
        .and_then(Weekday::from_key)
        .unwrap_or_default();
    let peek =
        doc.get(PEEK_KEY).and_then(Value::as_str).and_then(PeekLevel::from_key).unwrap_or_default();
    let usage_line = doc
        .get(USAGE_LINE_KEY)
        .and_then(Value::as_str)
        .and_then(UsageLine::from_key)
        .unwrap_or_default();
    let usage_resets = doc
        .get(USAGE_RESETS_KEY)
        .and_then(Value::as_str)
        .and_then(UsageResets::from_key)
        .unwrap_or_default();
    let usage_5h = flag(USAGE_5H_KEY, true);
    let usage_week = flag(USAGE_WEEK_KEY, true);
    let usage_model = flag(USAGE_MODEL_KEY, true);
    let usage_claude = flag(USAGE_CLAUDE_KEY, true);
    let usage_codex = flag(USAGE_CODEX_KEY, true);
    let usage_agy = flag(USAGE_AGY_KEY, true);
    let notify_via = doc
        .get(NOTIFY_VIA_KEY)
        .and_then(Value::as_str)
        .and_then(NotifyVia::from_key)
        .unwrap_or_default();
    let card_corner = doc
        .get(CARD_CORNER_KEY)
        .and_then(Value::as_str)
        .and_then(CardCorner::from_key)
        .unwrap_or_default();
    let cost_period = cost_period_in(&doc);
    let release_channel =
        doc.get(RELEASE_CHANNEL_KEY).and_then(Value::as_str).and_then(Channel::from_word);
    let summary = doc
        .get(SUMMARY_KEY)
        .and_then(Value::as_str)
        .and_then(SummaryShow::from_key)
        .unwrap_or_default();
    let fetch_every = doc
        .get(FETCH_EVERY_KEY)
        .and_then(Value::as_str)
        .and_then(FetchEvery::from_key)
        .unwrap_or_default();
    let card_prs = doc
        .get(CARD_PRS_KEY)
        .and_then(Value::as_str)
        .and_then(CardPrs::from_key)
        .unwrap_or_default();
    let editor = doc.get(EDITOR_KEY).and_then(Value::as_str).and_then(crate::external::known_word);
    let prefs = Prefs {
        dark: slot("dark", Flavor::Graphite),
        light: slot("light", Flavor::Chalk),
        both: doc.get(PrefKey::Theme.name()).and_then(Value::as_str).and_then(Flavor::from_name),
        snooze_needs_you,
        week_start,
        merge_train,
        merge_train_notice,
        status_top,
        agent_screen: doc
            .get(PrefKey::AgentScreen.name())
            .and_then(Value::as_str)
            .and_then(AgentScreen::from_key)
            .unwrap_or_default(),
        tab_title,
        tab_title_needs_you,
        tab_title_focus,
        tab_progress,
        tab_theme,
        tab_color,
        tab_subtitle,
        tab_icon,
        keep_awake,
        keep_awake_remote,
        idle_snake,
        enter_ticket_page,
        notify,
        notify_done,
        notify_focused,
        notify_in_pane,
        notify_crown,
        notify_words,
        notify_sound_needs_you,
        notify_sound_done,
        notify_dock_bounce,
        notify_via,
        peek,
        crown_offer,
        crown_card,
        crown_lightning,
        shin_detail,
        card_moves,
        column_widths,
        cursor_grow,
        mouse,
        new_replies,
        usage_line,
        usage_5h,
        usage_week,
        usage_model,
        usage_resets,
        usage_claude,
        usage_codex,
        usage_agy,
        card_corner,
        cost_period,
        release_channel,
        summary,
        fetch_every,
        card_prs,
        editor,
        doc,
    };
    if schema > SCHEMA {
        return Loaded {
            prefs,
            write_barred: true,
            notice: Some(
                "prefs.json was written by a newer mesimon ∙ picks last this session only".into(),
            ),
        };
    }
    Loaded { prefs, write_barred: false, notice: None }
}

fn unreadable() -> Loaded {
    Loaded {
        prefs: Prefs::default(),
        write_barred: false,
        notice: Some(
            "prefs.json is unreadable ∙ themes on defaults until the next pick rewrites it".into(),
        ),
    }
}

/// Temp + fsync + rename, the store's road. World-readable on purpose: two
/// theme names hold no secret, unlike the state dir's 0600 argv files.
pub(crate) fn save(path: &Path, prefs: &Prefs) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    mesimon_daemon::store::write_atomic(path, &prefs.body(), 0o644)
}

/// What `mesimon doctor` says. Never asks the terminal which ground it is
/// on: doctor runs in pipes, and an OSC 11 query there is exactly the tty
/// write the query-hygiene rules forbid. The OS is asked when the board
/// follows it (a subprocess, no tty), so the line says what it would wear.
pub fn doctor_line() -> String {
    let loaded = load_home();
    let p = &loaded.prefs;
    let mut line = match p.both {
        Some(f) => format!("{} for dark and light", f.name()),
        None => format!("dark: {} ∙ light: {}", p.dark.name(), p.light.name()),
    };
    if loaded.prefs.follows_os() {
        line = match crate::appearance::probe() {
            Some(g) => format!("{line} ∙ follows the OS appearance (now {})", g.word()),
            None => format!("{line} ∙ follows the OS appearance (which did not answer)"),
        };
    } else {
        line = format!("{line} ∙ one theme for both, so the OS is not asked");
    }
    if let Some(f) = std::env::var("MESIMON_THEME").ok().as_deref().and_then(Flavor::from_name) {
        line = format!("pinned to {} by MESIMON_THEME ∙ {line}", f.name());
    }
    line.push_str(&format!(" ∙ agent screen {}", p.agent_screen.key()));
    if let Some(n) = loaded.notice {
        line = format!("{line} ∙ {n}");
    }
    line
}

/// What `mesimon doctor` says about the snooze preferences (T-74): how a
/// woken ticket returns, and which day "next week" starts on.
/// `mesimon doctor`'s `merge train` line: on or off, and whether it tells
/// the agent after a merge. Fresh from the file, no daemon needed.
pub fn train_doctor_line() -> String {
    let loaded = load_home();
    let p = &loaded.prefs;
    if !p.merge_train {
        "off (Settings turns it on: merges quiet REVIEW branches, asks idle agents to rebase)"
            .into()
    } else if p.merge_train_notice {
        "on ∙ tells the agent after a merge ∙ armed only while a board is open".into()
    } else {
        "on ∙ silent after a merge ∙ armed only while a board is open".into()
    }
}

/// `mesimon doctor`'s `cost covers` line (T-1894): the period the `$`
/// corner and the ticket page count, and whether the corner shows cost.
pub fn cost_period_doctor_line() -> String {
    cost_period_words(&load_home().prefs)
}

fn cost_period_words(p: &Prefs) -> String {
    let corner = match p.card_corner {
        CardCorner::Cost => "the corner shows cost",
        CardCorner::Age => "the corner shows age ($ turns it to cost)",
    };
    format!("{} ∙ {corner}", p.cost_period.name())
}

/// `mesimon doctor`'s `status line` line (T-264): which side of an agent's
/// pane the private tmux server's bar sits on.
pub fn status_line_doctor_line() -> String {
    if load_home().prefs.status_top {
        "top of the pane (Settings moves it back to the bottom)".into()
    } else {
        "bottom of the pane, tmux's default (Settings moves it to the top)".into()
    }
}

/// `mesimon doctor`'s `terminal` line (T-492): what the board does to the
/// terminal's own tab — the title's shape and the integrations beside it
/// — and, on iTerm2, the one thing a user cannot tell from the tab: the
/// `(job)` suffix is the profile's own Title setting, not ours, and the
/// tab's icon is that profile's too (no escape sets one).
pub fn tab_title_doctor_line() -> String {
    let p = load_home().prefs;
    let mut parts: Vec<String> = Vec::new();
    match p.tab_title {
        TabTitle::Off => parts.push("tab title off ∙ the tab keeps its own".into()),
        t => {
            let mut words = vec![t.name()];
            if p.tab_title_needs_you {
                words.push("how many need you");
            }
            if p.tab_title_focus {
                words.push("the ticket in focus");
            }
            parts.push(format!("tab title: {}", words.join(", ")));
        }
    }
    let onoff = |b: bool| if b { "on" } else { "off" };
    parts.push(format!("progress ring {}", onoff(p.tab_progress)));
    parts.push(format!("theme colour {}", onoff(p.tab_theme)));
    parts.push(format!("needs-you colour {}", p.tab_color.key()));
    parts.push(format!("subtitle {}", onoff(p.tab_subtitle)));
    parts.push(format!("icon {}", onoff(p.tab_icon)));
    // The mouse is the terminal's too (T-716): while the board reads it,
    // a drag selects text only with ⌥ or shift held.
    parts.push(format!("mouse {}", onoff(p.mouse)));
    match crate::title::terminal() {
        crate::title::Terminal::ITerm2 { status: true } => {
            parts.push("iTerm2 3.7 ∙ every row answers".into())
        }
        crate::title::Terminal::ITerm2 { status: false } => parts.push(format!(
            "iTerm2 {} ∙ the dot, the subtitle and the icon need the 3.7 beta",
            crate::title::iterm2_version_word()
        )),
        crate::title::Terminal::OuterTmux => {
            parts.push("inside your own tmux ∙ only the title reaches the tab".into())
        }
        crate::title::Terminal::Kitty
        | crate::title::Terminal::WezTerm
        | crate::title::Terminal::Ghostty
        | crate::title::Terminal::WinTerm
        | crate::title::Terminal::Other => {}
    }
    if matches!(crate::title::terminal(), crate::title::Terminal::ITerm2 { .. }) {
        parts.push("a (job) suffix is Settings › Profiles › General › Title".into());
    }
    parts.push("Settings › Terminal".into());
    parts.join(" ∙ ")
}

/// `mesimon doctor`'s `replies` line (T-365): the rung the board's reply
/// row is on — Settings cycles it, `P` widens and narrows it (T-1132) —
/// and whether a resting card shows a new one (T-720).
pub fn peek_doctor_line() -> String {
    let prefs = load_home().prefs;
    let rung: String = match prefs.peek {
        PeekLevel::Off => "hidden ∙ P shows every card's latest reply".into(),
        PeekLevel::Cursor => "under the cursor card ∙ P widens it to every card".into(),
        PeekLevel::All => "under every card ∙ P narrows it to the cursor card".into(),
    };
    let fresh = if prefs.new_replies {
        "a new one under its resting card"
    } else {
        "no new one under a resting card"
    };
    format!("{rung} ∙ {fresh} ∙ Settings › Appearance")
}

/// `mesimon doctor`'s `snake while idle` line (T-870): whether the board
/// plays by itself after an idle hour.
pub fn idle_snake_doctor_line() -> String {
    if load_home().prefs.idle_snake {
        "on ∙ after an hour with no key or click ∙ never while a ticket needs you".into()
    } else {
        "off ∙ the board holds still however long you are away".into()
    }
}

/// `mesimon doctor`'s `summary` line (T-696): how a ticket's `Summary`
/// section shows on its card.
pub fn summary_doctor_line() -> String {
    match load_home().prefs.summary {
        SummaryShow::Full => "underline on every card, rows under the selected card's reply".into(),
        SummaryShow::Hover => "rows under the selected card's reply ∙ no underline".into(),
        SummaryShow::None => "nothing on the cards ∙ ^j lists it".into(),
    }
}

/// `mesimon doctor`'s `usage` line (T-327): what the quota line shows, and
/// each provider's last reading as the machine's shared file holds it — no
/// daemon needed, and no probe run.
pub fn usage_doctor_line() -> String {
    let prefs = load_home().prefs;
    let usage = mesimon_daemon::usage::read_shared();
    let now = mesimon_core::clock::now_ms();
    let mut parts = vec![format!("line: {}", prefs.usage_line.name())];
    for (p, on) in [
        (mesimon_core::usage::Provider::Claude, prefs.usage_claude),
        (mesimon_core::usage::Provider::Codex, prefs.usage_codex),
        (mesimon_core::usage::Provider::Agy, prefs.usage_agy),
    ] {
        let account = usage.get(p);
        let said = if !on {
            "off".to_string()
        } else if let Some(problem) = &account.problem {
            problem.short().to_string()
        } else if let Some(r) = &account.reading {
            let windows: Vec<String> =
                r.windows.iter().map(|w| format!("{} {}", w.label, w.percent_word())).collect();
            let plan = r.plan.as_deref().map(|p| format!("{p}: ")).unwrap_or_default();
            format!(
                "{plan}{} (read {})",
                if windows.is_empty() { "no windows reported".into() } else { windows.join(", ") },
                crate::text::age_ago(now, r.read_at_ms)
            )
        } else {
            "not read yet (a board reads it while open)".to_string()
        };
        parts.push(format!("{} {said}", p.word()));
    }
    parts.join(" ∙ ")
}

pub fn snooze_doctor_line() -> String {
    let prefs = load_home().prefs;
    let back = if prefs.snooze_needs_you {
        "a woken ticket returns with needs-you"
    } else {
        "a woken ticket returns quietly"
    };
    format!("{back} ∙ the week starts on {} (Settings changes both)", prefs.week_start.name())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("msmn-prefs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("prefs.json")
    }

    #[test]
    fn an_unfamiliar_agent_screen_word_survives_until_a_pick() {
        let path = scratch("agent-screen");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"agent_screen":"future"}"#).unwrap();
        let mut prefs = load(&path).prefs;
        assert_eq!(prefs.agent_screen, AgentScreen::Horizon);
        save(&path, &prefs).unwrap();
        let raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["agent_screen"], "future");
        assert!(raw.get("fade_reach").is_none());
        assert!(raw.get("screen_depth").is_none());

        prefs.cycle_agent_screen();
        save(&path, &prefs).unwrap();
        assert_eq!(load(&path).prefs.agent_screen, AgentScreen::Shoreline);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_saved_none_agent_screen_loads_and_saves_as_none() {
        // T-1762 rewrote "none" to "horizon" on load; T-1782 makes it a
        // choice again, so a file from either era reads as written.
        let machine = scratch("agent-screen-none");
        let board = machine.with_file_name("board.json");
        std::fs::create_dir_all(machine.parent().unwrap()).unwrap();
        let older = r#"{"agent_screen":"none","future_key":true}"#;
        std::fs::write(&machine, older).unwrap();
        std::fs::write(&board, older).unwrap();

        let loaded = load(&machine);
        let loaded_board = load_board(&board);
        assert!(loaded.notice.is_none() && !loaded.write_barred);
        assert!(loaded_board.notice.is_none() && !loaded_board.write_barred);
        assert_eq!(loaded.prefs.agent_screen, AgentScreen::None);
        assert_eq!(std::fs::read_to_string(&machine).unwrap(), older);

        save(&machine, &loaded.prefs).unwrap();
        save_board(&board, &loaded_board.prefs).unwrap();
        for path in [&machine, &board] {
            let raw: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(raw["agent_screen"], "none");
            assert_eq!(raw["future_key"], true);
        }
        assert_eq!(load(&machine).prefs.agent_screen, AgentScreen::None);

        let mut prefs = load(&machine).prefs;
        prefs.cycle_agent_screen();
        assert_eq!(prefs.agent_screen, AgentScreen::Horizon);
        std::fs::remove_dir_all(machine.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_missing_file_is_the_defaults_and_says_nothing() {
        let l = load(&scratch("missing"));
        assert_eq!((l.prefs.dark, l.prefs.light), (Flavor::Graphite, Flavor::Chalk));
        assert_eq!(l.prefs.agent_screen, AgentScreen::Horizon);
        assert!(!l.write_barred);
        assert!(l.notice.is_none());
    }

    #[test]
    fn a_pick_round_trips() {
        let p = scratch("roundtrip");
        let mut prefs = Prefs::default();
        prefs.set(Ground::Light, Flavor::Blue);
        save(&p, &prefs).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.for_ground(Ground::Light), Flavor::Blue);
        assert_eq!(l.prefs.for_ground(Ground::Dark), Flavor::Graphite);
        assert!(l.notice.is_none());
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("\"schema_version\":1"));
        assert!(text.ends_with('\n'));
    }

    /// The OS is followed exactly while the slots differ (T-625), and a
    /// `follow_os` an older build wrote survives a save unread.
    #[test]
    fn the_os_is_followed_while_the_slots_differ() {
        let p = scratch("follow");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"follow_os":false}"#).unwrap();
        let mut prefs = load(&p).prefs;
        assert!(prefs.follows_os(), "graphite and chalk differ");
        prefs.set(Ground::Light, Flavor::Graphite);
        assert!(!prefs.follows_os(), "one theme for both");
        save(&p, &prefs).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("\"follow_os\":false"));
        let mut board = BoardPrefs::default();
        board.set_flavor(Ground::Dark, Flavor::Blue);
        assert!(prefs.overlay(&board).follows_os(), "a board's pick reads resolved");
    }

    /// `dark and light` is a pick of its own (T-863): worn over the two
    /// slots and leaving them as they were, and dropped by a slot's pick,
    /// after which the other ground wears its own pick again — on the
    /// machine's file and on a board's.
    #[test]
    fn the_last_of_both_and_a_ground_is_worn() {
        let p = scratch("both");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&p);
        let mut prefs = load(&p).prefs;
        prefs.set(Ground::Light, Flavor::Amber);
        prefs.set_both(Flavor::Blue);
        assert_eq!(prefs.for_ground(Ground::Dark), Flavor::Blue);
        assert_eq!(prefs.for_ground(Ground::Light), Flavor::Blue);
        assert!(!prefs.follows_os());
        save(&p, &prefs).unwrap();
        let back = load(&p).prefs;
        assert_eq!(
            (back.both, back.dark, back.light),
            (Some(Flavor::Blue), Flavor::Graphite, Flavor::Amber)
        );
        let mut prefs = back;
        prefs.set(Ground::Dark, Flavor::Green);
        assert_eq!(prefs.for_ground(Ground::Light), Flavor::Amber, "its own, not blue");
        save(&p, &prefs).unwrap();
        let back = load(&p).prefs;
        assert_eq!(back.both, None);
        assert!(std::fs::read_to_string(&p).unwrap().find("\"theme\"").is_none());
        // A board: its both over the machine's slots, its slot pick drops it.
        let mut board = BoardPrefs::default();
        board.set_flavor(Ground::Light, Flavor::Chalk);
        board.set_both(Flavor::Nord);
        let view = back.overlay(&board);
        assert_eq!((view.dark, view.light), (Flavor::Nord, Flavor::Nord));
        assert!(board.is_set(PrefKey::Theme));
        board.set_flavor(Ground::Dark, Flavor::Blue);
        let view = back.overlay(&board);
        assert_eq!((view.dark, view.light), (Flavor::Blue, Flavor::Chalk));
        assert!(!board.is_set(PrefKey::Theme));
        // An older build's two equal slots read as a `both` pick to mark.
        let mut old = Prefs::default();
        old.light = old.dark;
        assert_eq!(old.pick(Slot::Both), Some(Flavor::Graphite));
        let _ = std::fs::remove_file(&p);
    }

    /// The notification group (T-282): every key round-trips, and the file
    /// says the defaults out loud so a hand edit has something to edit.
    #[test]
    fn the_notification_preferences_round_trip() {
        let p = scratch("notify");
        let mut prefs = Prefs::default();
        assert!(prefs.notify, "on by default (T-612)");
        assert!(prefs.notify_done);
        assert!(!prefs.notify_focused);
        assert!(!prefs.notify_in_pane, "quiet inside the agent's own pane by default");
        assert!(!prefs.notify_crown, "the crown is told of its own agents by default");
        assert!(prefs.notify_words, "the agent's words are quoted by default");
        prefs.notify = false;
        prefs.notify_done = false;
        prefs.notify_focused = true;
        prefs.notify_in_pane = true;
        prefs.notify_crown = true;
        prefs.notify_words = false;
        prefs.set_sound_needs_you(Sound::Hero);
        prefs.set_sound_done(Sound::Off);
        save(&p, &prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.notify);
        assert!(!l.prefs.notify_done);
        assert!(l.prefs.notify_focused);
        assert!(l.prefs.notify_in_pane);
        assert!(l.prefs.notify_crown);
        assert!(!l.prefs.notify_words);
        assert_eq!(l.prefs.notify_sound_needs_you, Sound::Hero);
        assert_eq!(l.prefs.notify_sound_done, Sound::Off);
        assert!(l.notice.is_none());
    }

    /// Who posts the banner (T-676): a file without the key reads as today
    /// (mesimon's helper), a pick round-trips, and a word this build does
    /// not know reads as the default and is not written over.
    #[test]
    fn who_delivers_the_banner_defaults_to_mesimon_and_round_trips() {
        let p = scratch("notify-via");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"notify":true}"#).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.notify_via, NotifyVia::Mesimon, "absent is today's road");
        l.prefs.notify_via = l.prefs.notify_via.next();
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.notify_via, NotifyVia::Terminal);
        assert_eq!(l.prefs.word(PrefKey::NotifyVia), "terminal");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["notify_via"], "terminal");
        std::fs::write(&p, r#"{"schema_version":1,"notify_via":"pigeon"}"#).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.notify_via, NotifyVia::Mesimon, "a foreign word reads as the default");
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["notify_via"], "pigeon", "and is not written over");
        let mut board = BoardPrefs::default();
        board.doc.insert("notify_via".into(), Value::from("terminal"));
        assert_eq!(l.prefs.overlay(&board).notify_via, NotifyVia::Mesimon, "the machine's alone");
    }

    /// The release channel (T-946): absent reads as the running build's own
    /// and is not written by a save of something else, a pick round-trips,
    /// a foreign word survives, and a board cannot set it.
    #[test]
    fn the_release_channel_follows_the_build_until_chosen() {
        let p = scratch("release-channel");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"notify":true}"#).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.release_channel, None);
        assert_eq!(l.prefs.release_channel(), Channel::running(), "absent is the build's own");
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(v.get("release_channel").is_none(), "absent stays absent");
        l.prefs.release_channel = Some(Channel::Unstable);
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.release_channel(), Channel::Unstable);
        assert_eq!(l.prefs.word(PrefKey::ReleaseChannel), "unstable");
        std::fs::write(&p, r#"{"schema_version":1,"release_channel":"nightly"}"#).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.release_channel, None, "a foreign word reads as unchosen");
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["release_channel"], "nightly", "and is not written over");
        let mut board = BoardPrefs::default();
        board.doc.insert("release_channel".into(), Value::from("unstable"));
        assert_eq!(l.prefs.overlay(&board).release_channel, None, "the machine's alone");
    }

    /// The once-only record (T-946): only an unstable build writes it, only
    /// over an absent key, and never over a choice.
    #[test]
    fn only_an_unstable_build_adopts_an_unchosen_channel() {
        let mut p = Prefs::default();
        assert!(!adopt_release_channel(&mut p, Channel::Stable), "a stable build records nothing");
        assert_eq!(p.release_channel, None);
        assert!(adopt_release_channel(&mut p, Channel::Unstable));
        assert_eq!(p.release_channel, Some(Channel::Unstable));
        assert!(!adopt_release_channel(&mut p, Channel::Unstable), "once");
        let mut chosen = Prefs { release_channel: Some(Channel::Stable), ..Prefs::default() };
        assert!(!adopt_release_channel(&mut chosen, Channel::Unstable), "never over a choice");
        assert_eq!(chosen.release_channel, Some(Channel::Stable));
    }

    /// The update road's record (T-946): an unstable build with no choice
    /// records unstable; a choice is kept; a record that cannot be saved is
    /// the error, so `mesimon update` installs nothing on it.
    #[test]
    fn the_update_road_records_the_channel_or_says_why_not() {
        let p = scratch("follow-channel");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        assert_eq!(follow_release_channel_at(Some(&p), Channel::Stable), Ok(Channel::Stable));
        assert!(!p.exists(), "a stable build with no choice writes nothing");
        assert_eq!(follow_release_channel_at(Some(&p), Channel::Unstable), Ok(Channel::Unstable));
        assert_eq!(load(&p).prefs.release_channel, Some(Channel::Unstable), "recorded");
        save_release_channel(&p, Channel::Stable).unwrap();
        assert_eq!(
            follow_release_channel_at(Some(&p), Channel::Unstable),
            Ok(Channel::Stable),
            "a choice outranks the build"
        );
        // Automatic adoption never replaces an unfamiliar word (round 3).
        std::fs::write(&p, r#"{"schema_version":1,"release_channel":"nightly"}"#).unwrap();
        let refused = follow_release_channel_at(Some(&p), Channel::Unstable);
        assert!(refused.as_ref().is_err_and(|e| e.contains("does not know")), "{refused:?}");
        assert_eq!(saved_release_word(&p), Some(Some(Value::from("nightly"))), "replaced");
        // An unfamiliar word on disk is replaced by an explicit choice, and
        // another unfamiliar key beside it is kept (T-946 round 2).
        std::fs::write(
            &p,
            r#"{"schema_version":1,"release_channel":"nightly","from_a_newer_build":7}"#,
        )
        .unwrap();
        save_release_channel(&p, Channel::Unstable).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["release_channel"], "unstable", "the unfamiliar word outlived the choice");
        assert_eq!(v["from_a_newer_build"], 7);
        // A file a newer build wrote: read, never written, and said.
        std::fs::write(&p, r#"{"schema_version":99,"notify":true}"#).unwrap();
        let barred = follow_release_channel_at(Some(&p), Channel::Unstable);
        assert!(barred.as_ref().is_err_and(|e| e.contains("newer mesimon")), "{barred:?}");
        assert!(save_release_channel(&p, Channel::Unstable).is_err());
        // A file that cannot be written: its parent is a file.
        let blocked = p.with_file_name("not-a-dir").join("prefs.json");
        std::fs::write(blocked.parent().unwrap(), "x").unwrap();
        let failed = follow_release_channel_at(Some(&blocked), Channel::Unstable);
        assert!(failed.as_ref().is_err_and(|e| e.contains("not recorded")), "{failed:?}");
        assert!(save_release_channel(&blocked, Channel::Unstable).is_err());
    }

    /// A sound name this build does not know is a newer build's pick: it
    /// reads as the default and survives a save of something else — the
    /// week's day rule, and the theme slots' before it.
    #[test]
    fn an_unknown_sound_falls_back_and_survives_a_save() {
        let p = scratch("notify-unknown");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            r#"{"schema_version":1,"notify_sound_needs_you":"Klaxon","notify_sound_done":"Tink"}"#,
        )
        .unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.notify_sound_needs_you, Sound::Chime, "the default stands in");
        assert_eq!(
            l.prefs.notify_sound_done,
            Sound::Tink,
            "a pick from before Chime and Tick is kept"
        );
        l.prefs.set_sound_done(Sound::Purr);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["notify_sound_needs_you"], "Klaxon", "not written over");
        assert_eq!(v["notify_sound_done"], "Purr", "and the pick landed");
    }

    /// A name this build does not know falls to that slot's default — and
    /// survives a save of the OTHER slot, because the file is theirs too.
    #[test]
    fn an_unknown_name_falls_back_and_survives_a_save() {
        let p = scratch("unknown");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"sepia","light":"chalk","x":1}"#).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.dark, Flavor::Graphite);
        l.prefs.set(Ground::Light, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        // The slot we did not pick keeps the name we did not know, the field
        // we never understood is still there, and the pick landed.
        assert_eq!(v["dark"], "sepia");
        assert_eq!(v["light"], "amber");
        assert_eq!(v["x"], 1);
        // Picking THAT slot is what replaces the foreign name.
        l.prefs.set(Ground::Dark, Flavor::Blue);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["dark"], "blue");
    }

    #[test]
    fn a_newer_schema_is_read_and_never_written() {
        let p = scratch("newer");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":9,"dark":"green","light":"blue"}"#).unwrap();
        let l = load(&p);
        assert!(l.write_barred);
        assert!(l.notice.as_deref().unwrap_or("").contains("newer"));
        assert_eq!((l.prefs.dark, l.prefs.light), (Flavor::Green, Flavor::Blue));
    }

    /// The snooze preference (T-74): absent reads as on, a flip round-trips,
    /// and a theme pick on an older-shaped file keeps what it found.
    #[test]
    fn the_snooze_preference_defaults_on_and_round_trips() {
        let p = scratch("snooze");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.snooze_needs_you, "absent is the default: on");
        l.prefs.snooze_needs_you = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.snooze_needs_you);
        assert_eq!(l.prefs.dark, Flavor::Blue, "the theme slots are untouched");
        // A later theme pick writes the flag it loaded, not the default.
        let mut l = l;
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["snooze_needs_you"], false);
        assert_eq!(v["dark"], "amber");
    }

    /// The merge train: absent is ON since T-610, and so is the notice; an
    /// off of either round-trips and survives a theme pick.
    #[test]
    fn the_merge_train_defaults_on_and_round_trips() {
        let p = scratch("train");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.merge_train, "absent is the default: on");
        assert!(l.prefs.merge_train_notice, "absent is the default: on");
        assert!(Prefs::default().merge_train);
        l.prefs.merge_train = false;
        l.prefs.merge_train_notice = false;
        save(&p, &l.prefs).unwrap();
        let mut l = load(&p);
        assert!(!l.prefs.merge_train, "an off is kept");
        assert!(!l.prefs.merge_train_notice);
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["merge_train"], false);
        assert_eq!(v["merge_train_notice"], false);
        assert_eq!(v["dark"], "amber");
    }

    /// agy's place on the usage line (T-1237): absent is on, an off is kept.
    #[test]
    fn agys_usage_defaults_on_and_round_trips() {
        let p = scratch("usage-agy");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.usage_agy, "absent is the default: on");
        l.prefs.usage_agy = false;
        save(&p, &l.prefs).unwrap();
        assert!(!load(&p).prefs.usage_agy, "an off is kept");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["usage_agy"], false);
    }

    /// The crown's lightning (T-544): absent is on, an off round-trips, and
    /// a board cannot take it — motion is the person's, not the repo's.
    #[test]
    fn crown_lightning_defaults_on_and_round_trips() {
        let p = scratch("lightning");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.crown_lightning, "absent is the default: on");
        assert_eq!(l.prefs.word(PrefKey::CrownLightning), "on");
        l.prefs.crown_lightning = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.crown_lightning);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["crown_lightning"], false);
        assert!(!PrefKey::CrownLightning.board_overridable());
    }

    /// The shin's detail (T-1575): absent is the larger drawing, the small
    /// one round-trips, and a board cannot take it: it is about the terminal.
    #[test]
    fn shin_detail_defaults_high_and_round_trips() {
        let p = scratch("shin-detail");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.shin_detail, "absent is the default: the larger one");
        assert_eq!(l.prefs.word(PrefKey::ShinDetail), "on");
        l.prefs.shin_detail = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.shin_detail);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["shin_detail"], false);
        assert!(!PrefKey::ShinDetail.board_overridable());
    }

    /// Card moves (T-817): absent is on, an off round-trips, and a board
    /// cannot take it, the lightning's rule.
    #[test]
    fn card_moves_default_on_and_round_trip() {
        let p = scratch("card-moves");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.card_moves, "absent is the default: on");
        assert_eq!(l.prefs.word(PrefKey::CardMoves), "on");
        l.prefs.card_moves = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.card_moves);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["card_moves"], false);
        assert!(!PrefKey::CardMoves.board_overridable());
    }

    /// Column widths and the cursor's grown column (T-1135): absent is off,
    /// an on round-trips, and both are the machine's, as the card moves are.
    #[test]
    fn column_widths_default_off_and_round_trip() {
        let p = scratch("column-widths");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(!l.prefs.column_widths && !l.prefs.cursor_grow, "absent is the default: off");
        assert_eq!(l.prefs.word(PrefKey::ColumnWidths), "off");
        assert_eq!(l.prefs.word(PrefKey::CursorGrow), "off");
        l.prefs.column_widths = true;
        l.prefs.cursor_grow = true;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(l.prefs.column_widths && l.prefs.cursor_grow);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["column_widths"], true);
        assert_eq!(v["cursor_grow"], true);
        assert!(!PrefKey::ColumnWidths.board_overridable());
        assert!(!PrefKey::CursorGrow.board_overridable());
    }

    /// New replies on resting cards (T-720): absent is on, an off
    /// round-trips, and a board cannot take it — how a person reads a
    /// board is the machine's, like the summary's showing.
    #[test]
    fn new_replies_default_on_and_round_trip() {
        let p = scratch("new-replies");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.new_replies, "absent is the default: on");
        assert_eq!(l.prefs.word(PrefKey::NewReplies), "on");
        l.prefs.new_replies = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.new_replies);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["new_replies"], false);
        assert!(!PrefKey::NewReplies.board_overridable());
    }

    /// The idle snake (T-870): absent is off (T-884), T-870's unasked
    /// `idle_snake: true` reads as absent and a save drops it, an on
    /// round-trips, and a board cannot take it — whether a person wants
    /// their board to play while they are away is theirs, not the board's.
    #[test]
    fn idle_snake_defaults_off_and_round_trips() {
        let p = scratch("idlesnake");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","idle_snake":true}"#).unwrap();
        let mut l = load(&p);
        assert!(!l.prefs.idle_snake, "absent is the default: off; the old key is not read");
        assert_eq!(l.prefs.word(PrefKey::IdleSnake), "off");
        l.prefs.idle_snake = true;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(l.prefs.idle_snake);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["snake_while_idle"], true);
        assert!(v.get("idle_snake").is_none(), "a save drops the old key");
        assert!(!PrefKey::IdleSnake.board_overridable());
    }

    /// The ticket page is the default, and an explicit agent choice round-trips.
    #[test]
    fn enter_ticket_page_defaults_on_and_round_trips() {
        let p = scratch("enterticketpage");
        assert!(Prefs::default().enter_ticket_page);
        assert!(load(&p).prefs.enter_ticket_page, "a missing file uses the default");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.enter_ticket_page, "a missing key uses the default");
        assert_eq!(l.prefs.word(PrefKey::EnterTicketPage), "on");
        l.prefs.enter_ticket_page = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.enter_ticket_page);
        assert_eq!(l.prefs.word(PrefKey::EnterTicketPage), "off");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["enter_opens_ticket_page"], false);
        assert!(!PrefKey::EnterTicketPage.board_overridable());
    }

    /// The mouse (T-716): absent is on, an off round-trips, and a board
    /// cannot take it — which terminal reads the mouse is the machine's.
    #[test]
    fn mouse_defaults_on_and_round_trips() {
        let p = scratch("mouse");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.mouse, "absent is the default: on");
        assert_eq!(l.prefs.word(PrefKey::Mouse), "on");
        l.prefs.mouse = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.mouse);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["mouse"], false);
        assert!(!PrefKey::Mouse.board_overridable());
    }

    /// The status line's side (T-264): absent is the bottom (tmux's own
    /// default), a flip round-trips and survives a theme pick.
    #[test]
    fn the_status_line_defaults_to_the_bottom_and_round_trips() {
        let p = scratch("statusline");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(!l.prefs.status_top, "absent is the default: bottom");
        l.prefs.status_top = true;
        save(&p, &l.prefs).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.status_top);
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["status_line_top"], true);
        assert_eq!(v["dark"], "amber");
    }

    /// Keeping the machine awake (T-288): absent is off — a file written
    /// before the preference existed must not start changing what a machine
    /// does about power — and a pick survives a save of something else.
    #[test]
    fn keeping_the_machine_awake_defaults_to_off_and_round_trips() {
        let p = scratch("keepawake");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(!l.prefs.keep_awake, "absent is off");
        l.prefs.keep_awake = true;
        save(&p, &l.prefs).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.keep_awake);
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["keep_awake"], true);
        assert_eq!(v["dark"], "amber");
    }

    /// Global Remote Control keep-awake (T-1527): off by default, round-trips
    /// in machine prefs, and never overridden per board.
    #[test]
    fn keeping_awake_for_remote_control_defaults_off_and_is_machine_only() {
        let p = scratch("keepawakeremote");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(!l.prefs.keep_awake_remote, "absent is off");
        l.prefs.keep_awake_remote = true;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(l.prefs.keep_awake_remote);
        assert!(!PrefKey::KeepAwakeRemote.board_overridable());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["keep_awake_remote"], true);
    }

    /// Starter `CROWN.md` offer (T-1554): absent is on, an off round-trips in
    /// machine prefs, and a board override can silence or re-enable it locally.
    #[test]
    fn crown_starter_offer_defaults_on_and_is_board_overridable() {
        let p = scratch("crownoffer");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.crown_offer, "absent is on");
        assert_eq!(l.prefs.word(PrefKey::CrownOffer), "on");
        l.prefs.crown_offer = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.crown_offer);
        assert_eq!(l.prefs.word(PrefKey::CrownOffer), "off");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["crown_offer"], false);
        assert!(PrefKey::CrownOffer.board_overridable());
        let mut board = BoardPrefs::default();
        board.doc.insert("crown_offer".into(), Value::from(true));
        assert!(l.prefs.overlay(&board).crown_offer, "board override re-enables offer");
    }

    /// The board's *Add a crown* card (T-2079): absent is on, and deleting it
    /// is kept for the machine, never for one board.
    #[test]
    fn the_crown_card_is_shown_until_deleted_on_the_machine() {
        let p = scratch("crowncard");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert!(l.prefs.crown_card, "absent is on");
        l.prefs.crown_card = false;
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert!(!l.prefs.crown_card);
        assert_eq!(l.prefs.word(PrefKey::CrownCard), "off");
        assert!(!PrefKey::CrownCard.board_overridable());
    }

    /// The terminal integrations (T-492): absent is off — a file written
    /// before the preferences existed must not start renaming tabs — the
    /// two shaping switches are on, a pick survives a save of something
    /// else, and a word this build does not know is kept.
    #[test]
    fn the_terminal_integrations_default_on_and_round_trip() {
        let p = scratch("tabtitle");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.tab_title, TabTitle::Mesimon, "absent reads the default (T-612)");
        assert!(!l.prefs.tab_title_needs_you && l.prefs.tab_title_focus);
        assert!(l.prefs.tab_subtitle && l.prefs.tab_icon && l.prefs.tab_theme);
        assert!(!l.prefs.tab_progress, "progress stays off: OSC 9;4 is a notification elsewhere");
        assert_eq!(l.prefs.tab_color, TabColor::Tab);
        assert!(!l.prefs.notify_dock_bounce);
        l.prefs.tab_title = TabTitle::Project;
        l.prefs.tab_title_focus = false;
        l.prefs.tab_progress = true;
        l.prefs.tab_theme = false;
        l.prefs.tab_color = TabColor::Dot;
        save(&p, &l.prefs).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.tab_title, TabTitle::Project);
        assert_eq!(l.prefs.tab_color, TabColor::Dot);
        assert!(!l.prefs.tab_title_focus && l.prefs.tab_progress && !l.prefs.tab_theme);
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["tab_title"], "project");
        assert_eq!(v["tab_color"], "dot");
        assert_eq!(v["tab_progress"], true);
        assert_eq!(v["tab_theme"], false);
        assert_eq!(v["dark"], "amber");
        std::fs::write(&p, r#"{"schema_version":1,"tab_title":"badge","tab_color":"glow"}"#)
            .unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.tab_title, TabTitle::Mesimon, "a foreign word reads as the default");
        assert_eq!(l.prefs.tab_color, TabColor::Tab);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["tab_title"], "badge", "and is not written over");
        assert_eq!(v["tab_color"], "glow");
    }

    /// The editor's pick (T-864): absent is `auto`, a name round-trips,
    /// `auto` is written as itself, and a name this build does not know
    /// reads as `auto` and survives a save of something else.
    #[test]
    fn the_editor_pick_defaults_to_auto_and_round_trips() {
        let p = scratch("editor");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1}"#).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.editor, None, "absent is auto");
        l.prefs.set_editor(Some("code"));
        save(&p, &l.prefs).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.editor, Some("code"));
        assert_eq!(l.prefs.word(PrefKey::Editor), "code");
        l.prefs.set_editor(None);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["editor"], "auto");
        std::fs::write(&p, r#"{"schema_version":1,"editor":"lapce"}"#).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.editor, None, "a foreign name reads as auto");
        l.prefs.mouse = false;
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["editor"], "lapce", "and is not written over");
    }

    /// The week-start preference: absent is Monday, a pick round-trips as
    /// its lower-case name, a day this build does not know falls to Monday
    /// and survives a save of something else.
    #[test]
    fn the_week_start_defaults_to_monday_and_round_trips() {
        let p = scratch("weekstart");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.week_start, Weekday::Monday, "absent is the default");
        l.prefs.set_week_start(Weekday::Sunday);
        save(&p, &l.prefs).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.week_start, Weekday::Sunday);
        assert!(l.prefs.snooze_needs_you, "the neighbour is untouched");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["week_start"], "sunday");
        // A foreign day reads as the default and a theme pick keeps it.
        std::fs::write(
            &p,
            r#"{"schema_version":1,"dark":"blue","light":"chalk","week_start":"wednesday"}"#,
        )
        .unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.week_start, Weekday::Monday);
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["week_start"], "wednesday", "not written over");
        // Picking a day IS what replaces it.
        l.prefs.set_week_start(Weekday::Saturday);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["week_start"], "saturday");
    }

    #[test]
    fn unrelated_saves_leave_the_default_cost_period_unset() {
        let path = scratch("unset-cost-period");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut prefs = load(&path).prefs;
        prefs.set(Ground::Dark, Flavor::Amber);
        save(&path, &prefs).unwrap();
        assert_eq!(saved_cost_period_word(&path), Some(None));
        save_release_channel(&path, Channel::Stable).unwrap();
        assert_eq!(saved_cost_period_word(&path), Some(None));
        let mut prefs = load(&path).prefs;
        assert_eq!(prefs.cost_period, CostPeriod::Month);
        prefs.set_cost_period(CostPeriod::Month);
        save(&path, &prefs).unwrap();
        assert_eq!(saved_cost_period_word(&path), Some(Some(Value::from("month"))));
    }

    #[test]
    fn this_month_is_the_default_only_without_a_saved_cost_period() {
        let p = scratch("cost-default");
        let mut prefs = load(&p).prefs;
        assert_eq!(prefs.cost_period.key(), "month");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        assert_eq!(load(&p).prefs.cost_period.key(), "month");
        for word in ["all", "today", "week", "month"] {
            let next = prefs.cost_period.next();
            assert_eq!(next.key(), word);
            prefs.set_cost_period(next);
            save(&p, &prefs).unwrap();
            assert_eq!(saved_cost_period_word(&p), Some(Some(Value::from(word))));
            prefs = load(&p).prefs;
            assert_eq!(prefs.cost_period, next);
        }
        prefs.take_cost_period_word(Some(Value::from("all")));
        assert_eq!(prefs.cost_period, CostPeriod::All);
        prefs.take_cost_period_word(None);
        assert_eq!(prefs.cost_period.name(), "this month");
    }

    /// The cost period (T-1894 review): a pick
    /// round-trips, and a word this build does not know reads as
    /// all time, survives a save of something else, and is replaced by a
    /// pick here, which `saved_cost_period` then reads back.
    #[test]
    fn the_cost_period_round_trips_and_a_pick_replaces_a_foreign_word() {
        let p = scratch("costperiod");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            r#"{"schema_version":1,"dark":"blue","light":"chalk","cost_period":"future"}"#,
        )
        .unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.cost_period, CostPeriod::All);
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["cost_period"], "future", "not written over by a theme pick");
        l.prefs.set_cost_period(CostPeriod::Today);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["cost_period"], "today", "a pick replaces it");
        assert_eq!(saved_cost_period(&p), Some(CostPeriod::Today));
        assert_eq!(load(&p).prefs.cost_period, CostPeriod::Today);
        let mut prefs = load(&p).prefs;
        assert_eq!(cost_period_words(&prefs), "today ∙ the corner shows age ($ turns it to cost)");
        prefs.card_corner = CardCorner::Cost;
        prefs.set_cost_period(CostPeriod::Week);
        assert_eq!(cost_period_words(&prefs), "this week ∙ the corner shows cost");
    }

    /// The reply row's rung (T-365): absent is off — every board opened
    /// hidden before the key existed — a press round-trips as its word, a
    /// rung this build does not know reads as off and survives a save of
    /// something else until a press replaces it.
    #[test]
    fn the_reply_row_defaults_to_the_cursor_card_and_round_trips() {
        let p = scratch("peek");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk"}"#).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.peek, PeekLevel::Cursor, "absent is the cursor card's (T-1132)");
        l.prefs.set_peek(PeekLevel::All);
        save(&p, &l.prefs).unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.peek, PeekLevel::All);
        assert_eq!(l.prefs.dark, Flavor::Blue, "the theme slots are untouched");
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["peek"], "all", "a theme pick keeps the rung it loaded");
        assert_eq!(v["dark"], "amber");
        // A foreign rung reads as the default and a theme pick keeps it.
        std::fs::write(&p, r#"{"schema_version":1,"dark":"blue","light":"chalk","peek":"column"}"#)
            .unwrap();
        let mut l = load(&p);
        assert_eq!(l.prefs.peek, PeekLevel::Cursor);
        l.prefs.set(Ground::Dark, Flavor::Amber);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["peek"], "column", "not written over");
        // A press IS what replaces it.
        l.prefs.set_peek(PeekLevel::Cursor);
        save(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["peek"], "cursor");
        assert_eq!(load(&p).prefs.word(PrefKey::Peek), "cursor");
    }

    #[test]
    fn board_view_round_trips_in_the_board_file_only() {
        let p = scratch("board-view");
        let board_path = p.with_file_name("board.json");
        let mut board = load_board(&board_path).prefs;
        assert_eq!(board.board_view(), BoardView::Columns);
        board.set_board_view(BoardView::Table);
        save_board(&board_path, &board).unwrap();
        let loaded = load_board(&board_path).prefs;
        assert_eq!(loaded.board_view(), BoardView::Table);
        assert!(loaded.is_set(PrefKey::BoardView));
        assert!(loaded.overridden().is_empty());

        board.set_word(PrefKey::BoardView, "grid");
        assert_eq!(board.board_view(), BoardView::Columns);
        assert!(!board.is_set(PrefKey::BoardView));
    }

    #[test]
    fn legacy_machine_board_view_is_accepted_and_dropped_on_save() {
        let p = scratch("legacy-machine-board-view");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"board_view":"table","card_moves":false}"#).unwrap();
        let loaded = load(&p);
        assert!(loaded.notice.is_none() && !loaded.write_barred);
        assert!(!loaded.prefs.card_moves);
        save(&p, &loaded.prefs).unwrap();
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(doc.get(BOARD_VIEW_KEY).is_none());
        assert_eq!(doc[CARD_MOVES_KEY], false);
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn board_doctor_line_reports_layout_alone_and_with_an_override() {
        let path = scratch("board-doctor-view");
        let mut board = BoardPrefs::default();
        board.set_board_view(BoardView::Table);
        save_board(&path, &board).unwrap();
        assert_eq!(
            board_doctor_line_at(&path, || panic!("board view has no machine value")),
            "board_view: table"
        );

        board.set_bool(PrefKey::MergeTrain, false);
        save_board(&path, &board).unwrap();
        let machine = Prefs { merge_train: true, ..Prefs::default() };
        assert_eq!(
            board_doctor_line_at(&path, || machine),
            "board_view: table ∙ merge_train: off ∙ (machine: on)"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn garbage_is_the_defaults_with_a_notice() {
        let p = scratch("garbage");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "not json").unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.dark, Flavor::Graphite);
        assert!(!l.write_barred, "garbage is rewritten by the next pick");
        assert!(l.notice.as_deref().unwrap_or("").contains("unreadable"));
    }

    /// One board's file overlays only what it sets (T-361): the machine's
    /// train on, the board's off, everything else the machine's — and the
    /// resolved view is what a reader reads, never what a save writes.
    #[test]
    fn a_board_file_overlays_only_what_it_sets() {
        let mut machine = Prefs { merge_train: true, notify: true, ..Default::default() };
        machine.set(Ground::Dark, Flavor::Blue);
        let mut board = BoardPrefs::default();
        board.set_bool(PrefKey::MergeTrain, false);
        board.set_flavor(Ground::Light, Flavor::Amber);
        board.set_sound(PrefKey::NotifySoundDone, Sound::Hero);
        board.set_word(PrefKey::FetchEvery, "5m");
        let r = machine.overlay(&board);
        assert!(!r.merge_train, "the board's off wins");
        assert!(r.notify, "untouched keys are the machine's");
        assert_eq!(r.dark, Flavor::Blue);
        assert_eq!(r.light, Flavor::Amber);
        assert_eq!(r.notify_sound_done, Sound::Hero);
        assert_eq!(r.fetch_every, FetchEvery::Five, "a named value overlays too (T-739)");
        assert_eq!(
            board.overridden(),
            [PrefKey::Light, PrefKey::MergeTrain, PrefKey::NotifySoundDone, PrefKey::FetchEvery]
        );
        board.set_word(PrefKey::FetchEvery, "hourly");
        assert_eq!(machine.overlay(&board).fetch_every, FetchEvery::Off, "a foreign word inherits");
        assert!(!board.is_set(PrefKey::FetchEvery), "and is not an override this build reads");
        assert_eq!(r.word(PrefKey::MergeTrain), "off");
        assert_eq!(machine.word(PrefKey::MergeTrain), "on");
    }

    /// A board pick round-trips through its own file, and clearing it
    /// drops the key — absent IS inherit, so the file never spells it.
    #[test]
    fn a_board_pick_round_trips_and_clear_drops_the_key() {
        let p = scratch("board-roundtrip");
        let mut b = BoardPrefs::default();
        b.set_bool(PrefKey::KeepAwake, true);
        save_board(&p, &b).unwrap();
        let l = load_board(&p);
        assert_eq!(l.prefs.bool(PrefKey::KeepAwake), Some(true));
        assert!(l.notice.is_none() && !l.write_barred);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("\"schema_version\":1"));
        assert!(text.ends_with('\n'));
        let mut b = l.prefs;
        b.clear(PrefKey::KeepAwake);
        save_board(&p, &b).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert!(v.get("keep_awake").is_none(), "{v}");
        assert!(load_board(&p).prefs.overridden().is_empty());
    }

    /// A value this build cannot read is a newer build's pick: it reads as
    /// INHERIT (the machine's value stands, one level up from the machine
    /// file's "the default stands") and survives a save of something else.
    #[test]
    fn a_foreign_board_value_reads_as_inherit_and_survives_a_save() {
        let p = scratch("board-foreign");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":1,"dark":"sepia","notify_sound_done":"Klaxon"}"#)
            .unwrap();
        let mut l = load_board(&p);
        assert!(!l.prefs.is_set(PrefKey::Dark));
        assert!(!l.prefs.is_set(PrefKey::NotifySoundDone));
        let machine = Prefs::default();
        assert_eq!(machine.overlay(&l.prefs).dark, Flavor::Graphite);
        l.prefs.set_bool(PrefKey::Notify, true);
        save_board(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["dark"], "sepia", "not written over");
        assert_eq!(v["notify_sound_done"], "Klaxon");
        assert_eq!(v["notify"], true);
    }

    /// The Claude road is no setting (T-588): a file from alpha.36 that
    /// still carries `claude_integration` loads with the key ignored, and a
    /// save keeps it as it found it, as any key this build does not read.
    #[test]
    fn an_old_claude_integration_key_is_ignored_and_kept_as_found() {
        let old = r#"{"schema_version":1,"claude_integration":"mod"}"#;
        let kept = |p: &Path| {
            let v: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
            assert_eq!(v["claude_integration"], "mod", "not rewritten for it");
        };
        let p = scratch("claude-road");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, old).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.card_corner, CardCorner::Age, "the rest reads as ever");
        save(&p, &l.prefs).unwrap();
        kept(&p);
        let b = scratch("claude-road-board");
        std::fs::create_dir_all(b.parent().unwrap()).unwrap();
        std::fs::write(&b, old).unwrap();
        let board = load_board(&b).prefs;
        assert!(PrefKey::ALL.iter().all(|k| !board.is_set(*k)), "this board sets nothing");
        save_board(&b, &board).unwrap();
        kept(&b);
    }

    #[test]
    fn a_newer_board_schema_is_read_and_never_written() {
        let p = scratch("board-newer");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"schema_version":9,"merge_train":true}"#).unwrap();
        let l = load_board(&p);
        assert!(l.write_barred);
        assert!(l.notice.as_deref().unwrap_or("").contains("newer"));
        assert_eq!(l.prefs.bool(PrefKey::MergeTrain), Some(true));
    }

    /// The three machine-only keys in a board file (a newer build may have
    /// made them overridable) are ignored by the overlay and kept by a save.
    #[test]
    fn machine_only_keys_in_a_board_file_are_ignored_and_kept() {
        let p = scratch("board-machine-only");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            r#"{"schema_version":1,"status_line_top":true,"tab_title":"mesimon","tab_progress":true,"week_start":"sunday","peek":"all"}"#,
        )
        .unwrap();
        let mut l = load_board(&p);
        assert!(l.prefs.overridden().is_empty());
        let r = Prefs::default().overlay(&l.prefs);
        assert!(!r.status_top);
        assert_eq!(r.tab_title, TabTitle::Mesimon, "the board file's own value is not read");
        assert!(!r.tab_progress);
        assert_eq!(r.week_start, Weekday::Monday);
        assert_eq!(r.peek, PeekLevel::Cursor);
        l.prefs.set_bool(PrefKey::Notify, true);
        save_board(&p, &l.prefs).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["status_line_top"], true);
        assert_eq!(v["week_start"], "sunday");
        assert_eq!(v["peek"], "all");
    }

    #[test]
    fn board_garbage_is_no_overrides_with_a_notice() {
        let p = scratch("board-garbage");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "not json").unwrap();
        let l = load_board(&p);
        assert!(l.prefs.overridden().is_empty());
        assert!(!l.write_barred);
        assert!(l.notice.as_deref().unwrap_or("").contains("unreadable"));
    }

    /// The summary's showing (T-696) round-trips through the file, reads
    /// `full` when absent, and keeps a word from a newer build until a
    /// press replaces it — the week's rule.
    #[test]
    fn the_summary_show_round_trips_and_a_foreign_word_survives() {
        let p = scratch("summary-show");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&p);
        let mut l = load(&p);
        assert_eq!(l.prefs.summary, SummaryShow::Full, "absent is full");
        l.prefs.summary = SummaryShow::Hover;
        save(&p, &l.prefs).unwrap();
        assert_eq!(load(&p).prefs.summary, SummaryShow::Hover);
        assert_eq!(load(&p).prefs.word(PrefKey::Summary), "hover");
        std::fs::write(&p, r#"{"schema_version":1,"summary":"later"}"#).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.summary, SummaryShow::Full, "unknown reads as the default");
        save(&p, &l.prefs).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("\"later\""), "kept");
    }

    /// The card's pull-request line (T-739) round-trips and reads `always`
    /// when absent, the summary's rule for a foreign word.
    #[test]
    fn the_card_prs_showing_round_trips() {
        let p = scratch("card-prs");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&p);
        let mut l = load(&p);
        assert_eq!(l.prefs.card_prs, CardPrs::Always, "absent is always");
        l.prefs.card_prs = CardPrs::News;
        save(&p, &l.prefs).unwrap();
        assert_eq!(load(&p).prefs.card_prs, CardPrs::News);
        assert_eq!(load(&p).prefs.word(PrefKey::CardPrs), "news");
        assert_eq!(CardPrs::Off.next(), CardPrs::Always);
        std::fs::write(&p, r#"{"schema_version":1,"card_prs":"loud"}"#).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.card_prs, CardPrs::Always, "unknown reads as the default");
        save(&p, &l.prefs).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("\"loud\""), "kept");
    }

    /// The fetch cadence (T-739) round-trips, reads `off` when absent, and
    /// keeps a foreign word until a press replaces it: the summary's rule.
    #[test]
    fn the_fetch_cadence_round_trips_and_a_foreign_word_survives() {
        let p = scratch("fetch-every");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&p);
        let mut l = load(&p);
        assert_eq!(l.prefs.fetch_every, FetchEvery::Off, "absent is off");
        l.prefs.fetch_every = FetchEvery::Five;
        save(&p, &l.prefs).unwrap();
        assert_eq!(load(&p).prefs.fetch_every, FetchEvery::Five);
        assert_eq!(load(&p).prefs.word(PrefKey::FetchEvery), "5m");
        assert_eq!(FetchEvery::Fifteen.next(), FetchEvery::Off, "the ring closes on off");
        std::fs::write(&p, r#"{"schema_version":1,"fetch_every":"hourly"}"#).unwrap();
        let l = load(&p);
        assert_eq!(l.prefs.fetch_every, FetchEvery::Off, "unknown reads as the default");
        save(&p, &l.prefs).unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("\"hourly\""), "kept");
    }
}
