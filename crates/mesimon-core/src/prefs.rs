//! The names of the machine preferences (T-361).
//!
//! `prefs.json` is the TUI's file and its fields live there; this module
//! holds only the KEYS, so the keymap can name a settings row by the
//! preference it edits and so one list says which of them a board may
//! override. A board's overrides live in a second, sparse `prefs.json` under
//! that repo's state dir — private to the machine, never shared through a
//! team board — and an absent key there means "inherit the machine's".

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefKey {
    /// The theme for a dark terminal and the one for a light terminal: a
    /// pick of either drops `Theme` (T-863).
    Dark,
    Light,
    /// One theme for dark and light terminals both (T-863): while it is set
    /// it is what both grounds wear, and `Dark` and `Light` are kept and not
    /// worn. A pick here does not change them.
    Theme,
    SnoozeNeedsYou,
    WeekStart,
    MergeTrain,
    MergeTrainNotice,
    StatusTop,
    AgentScreen,
    FadeReach,
    ScreenDepth,
    /// The terminal's own tab or window title names the board (T-492): a
    /// named value — `off`, `project` (the board's name alone) or
    /// `mesimon` (`mesimon ∙ <board>`). Off by default, per machine — a
    /// title is the terminal's, not a board's. The keys after it are the
    /// rest of the terminal integrations, each its own row.
    TabTitle,
    /// The tab title counts the tickets that need you.
    TabTitleNeedsYou,
    /// The tab title names the ticket whose pane is on screen.
    TabTitleFocus,
    /// A progress ring in the tab (OSC 9;4): spinning while an agent
    /// works, red while one needs you.
    TabProgress,
    /// iTerm2 paints the whole tab in the theme's hint-line colour (T-528),
    /// under the needs-you mark when that row paints the whole tab too.
    TabTheme,
    /// iTerm2 marks the tab in the attention colour while any ticket
    /// needs you: `off`, `dot` (the tab's indicator) or `tab` (its chrome).
    TabColor,
    /// iTerm2's tab subtitle counts what needs you and what is working.
    TabSubtitle,
    /// iTerm2's tab icon is the shin, resting or needs-you by state.
    TabIcon,
    KeepAwake,
    /// Hold this machine awake on AC power for 15 minutes after interactive
    /// Remote Control use (T-1527). Global only, off by default.
    KeepAwakeRemote,
    /// A snake plays itself over the board after an hour with no key or
    /// click (T-870), only once the person turns it on (T-884). About the
    /// person, so the machine's alone.
    IdleSnake,
    /// Board Enter opens the ticket page by default. The agent option goes
    /// directly to the agent. This preference belongs to the machine.
    EnterTicketPage,
    /// The ticket page shows its description whole, or folded to its first
    /// row (T-1302): `tab` on the page flips it, for every ticket at once.
    /// On by default; about how the person reads, so the machine's alone.
    PageDescription,
    Notify,
    NotifyDone,
    NotifyFocused,
    NotifyInPane,
    /// Say what the crown is woken for, on the agents it started, to the
    /// person as well (T-678). Off by default: the crown is told instead.
    NotifyCrown,
    NotifyWords,
    NotifySoundNeedsYou,
    NotifySoundDone,
    /// iTerm2 bounces its dock icon once when an agent needs you (T-492).
    /// A notification, so it sits in that list and under that switch.
    NotifyDockBounce,
    /// Who posts the banner (T-676): a named value — `mesimon` (the
    /// helper, with the mascot; the default) or `terminal` (the terminal
    /// the board runs in, by an escape, signed as itself). About the
    /// terminal, so per machine.
    NotifyVia,
    /// The board's reply row (T-365): which rung `p`/`P` left it on.
    Peek,
    /// Offer the starter `CROWN.md` playbook when crowning a ticket with no
    /// `CROWN.md` present yet (T-1554). On by default; `i` in the offer or
    /// Settings › Crown turns it off for the machine (or per board with `b`).
    CrownOffer,
    /// The crown's actions strike their tickets with a bolt (T-544). On by
    /// default; off keeps the board still and the card's word alone says
    /// what the crown did.
    CrownLightning,
    /// The ticket page's shin in its larger drawing where the terminal has
    /// room for it (T-1575, "appearance setting for shin animation
    /// resolution, default the high res one"). On by default; off keeps the
    /// small one and the narrow rail everywhere. The machine's alone: it is
    /// about the terminal.
    ShinDetail,
    /// A card that moves by anything but this board's own keys plays its
    /// move (T-817): it fades out where it was, a trail runs through the
    /// gaps, it fades in where it went and its glyph is bold until the
    /// cursor rests on it. On by default; off lets the card simply be
    /// where it went.
    CardMoves,
    /// Column widths (T-1135, user: "gate this feature opt in in settings"):
    /// the switch that turns the columns' `Width` rows and the cursor's
    /// grown column on. Off by default, so a board keeps its equal split
    /// until the person asks. The machine's alone, as the card moves are.
    ColumnWidths,
    /// The cursor's column takes XL's share of the board while the cursor
    /// is in it (T-1135): a switch under `ColumnWidths`, off by default.
    CursorGrow,
    /// The subscription quota line above the board's keys (T-327): a named
    /// value — `near` (only while a provider warns, the default), `every`
    /// window, the `headline` alone, or `off`. The six after it say which
    /// windows and which providers it may use, and when it names a reset.
    UsageLine,
    UsageFiveHour,
    UsageWeekly,
    UsageModel,
    /// `near` (with a warning), `always` or `never`.
    UsageResets,
    UsageClaude,
    UsageCodex,
    /// agy's windows on the usage line (T-1237), as its sessions report them.
    UsageAgy,
    /// What a card's corner says (T-327): its `age` (the default) or its
    /// ticket's estimated `cost` — `$` on the board flips it.
    CardCorner,
    /// How a ticket's `Summary` section shows on its card (T-696): the
    /// underline and the rows, the rows alone, or nothing. Per machine, a
    /// view preference like the replies' rung.
    Summary,
    /// A resting card names what its agent said since the person last
    /// looked, one muted line under its title (T-720). On by default; per
    /// machine, a view preference like the summary's.
    NewReplies,
    /// The board reads the mouse (T-716): clicks, the wheel and hover. On
    /// by default; off gives the terminal its own text selection back,
    /// which reading the mouse takes. Per machine: it is about the terminal.
    Mouse,
    /// How often the board fetches the remote (T-739): `off`, or every `1m`,
    /// `5m` or `15m`. The fetch is what lets a pull request merged on a
    /// forge read merged here (T-267), so it is about the repo and a board
    /// may set its own. Off by default: promise 1 names it as the one
    /// write outside the allowlist a person turns on.
    FetchEvery,
    /// A card's second line names the ticket's pull requests (T-739):
    /// `always`, only as `news` until the cursor rests on the card, or
    /// `off`. Per machine, a view preference like the summary's.
    CardPrs,
    /// The editor `^g` and a link to a file open (T-864): `auto` (the
    /// ladder: `$VISUAL`, `$EDITOR`, git's `core.editor`, the editor the
    /// terminal is in, `vi`) or one by name. About the person, so per
    /// machine.
    Editor,
    /// Which release channel the update check follows (T-946): `stable` or
    /// `unstable`. About the machine's install, so per machine.
    ReleaseChannel,
    /// How the board lays its tickets out (T-1240): `columns` (the
    /// default) or a `table`, one row per ticket under its column's
    /// header. `b` on the board flips it for that board alone, so a board
    /// may set its own.
    BoardView,
}

impl PrefKey {
    pub const ALL: [PrefKey; 58] = [
        PrefKey::Dark,
        PrefKey::Light,
        PrefKey::Theme,
        PrefKey::SnoozeNeedsYou,
        PrefKey::WeekStart,
        PrefKey::MergeTrain,
        PrefKey::MergeTrainNotice,
        PrefKey::StatusTop,
        PrefKey::AgentScreen,
        PrefKey::FadeReach,
        PrefKey::ScreenDepth,
        PrefKey::TabTitle,
        PrefKey::TabTitleNeedsYou,
        PrefKey::TabTitleFocus,
        PrefKey::TabProgress,
        PrefKey::TabTheme,
        PrefKey::TabColor,
        PrefKey::TabSubtitle,
        PrefKey::TabIcon,
        PrefKey::KeepAwake,
        PrefKey::KeepAwakeRemote,
        PrefKey::IdleSnake,
        PrefKey::EnterTicketPage,
        PrefKey::PageDescription,
        PrefKey::Notify,
        PrefKey::NotifyDone,
        PrefKey::NotifyFocused,
        PrefKey::NotifyInPane,
        PrefKey::NotifyCrown,
        PrefKey::NotifyWords,
        PrefKey::NotifySoundNeedsYou,
        PrefKey::NotifySoundDone,
        PrefKey::NotifyDockBounce,
        PrefKey::NotifyVia,
        PrefKey::Peek,
        PrefKey::CrownOffer,
        PrefKey::CrownLightning,
        PrefKey::ShinDetail,
        PrefKey::CardMoves,
        PrefKey::ColumnWidths,
        PrefKey::CursorGrow,
        PrefKey::UsageLine,
        PrefKey::UsageFiveHour,
        PrefKey::UsageWeekly,
        PrefKey::UsageModel,
        PrefKey::UsageResets,
        PrefKey::UsageClaude,
        PrefKey::UsageCodex,
        PrefKey::UsageAgy,
        PrefKey::CardCorner,
        PrefKey::Summary,
        PrefKey::NewReplies,
        PrefKey::Mouse,
        PrefKey::FetchEvery,
        PrefKey::CardPrs,
        PrefKey::Editor,
        PrefKey::ReleaseChannel,
        PrefKey::BoardView,
    ];

    /// The JSON key in both files.
    pub const fn name(self) -> &'static str {
        match self {
            PrefKey::Dark => "dark",
            PrefKey::Light => "light",
            PrefKey::Theme => "theme",
            PrefKey::SnoozeNeedsYou => "snooze_needs_you",
            PrefKey::WeekStart => "week_start",
            PrefKey::MergeTrain => "merge_train",
            PrefKey::MergeTrainNotice => "merge_train_notice",
            PrefKey::StatusTop => "status_line_top",
            PrefKey::AgentScreen => "agent_screen",
            PrefKey::FadeReach => "fade_reach",
            PrefKey::ScreenDepth => "screen_depth",
            PrefKey::TabTitle => "tab_title",
            PrefKey::TabTitleNeedsYou => "tab_title_needs_you",
            PrefKey::TabTitleFocus => "tab_title_focus",
            PrefKey::TabProgress => "tab_progress",
            PrefKey::TabTheme => "tab_theme",
            PrefKey::TabColor => "tab_color",
            PrefKey::TabSubtitle => "tab_subtitle",
            PrefKey::TabIcon => "tab_icon",
            PrefKey::KeepAwake => "keep_awake",
            PrefKey::KeepAwakeRemote => "keep_awake_remote",
            PrefKey::IdleSnake => "snake_while_idle",
            PrefKey::EnterTicketPage => "enter_opens_ticket_page",
            PrefKey::PageDescription => "ticket_page_description",
            PrefKey::Notify => "notify",
            PrefKey::NotifyDone => "notify_done",
            PrefKey::NotifyFocused => "notify_focused",
            PrefKey::NotifyInPane => "notify_in_pane",
            PrefKey::NotifyCrown => "notify_crown",
            PrefKey::NotifyWords => "notify_words",
            PrefKey::NotifySoundNeedsYou => "notify_sound_needs_you",
            PrefKey::NotifySoundDone => "notify_sound_done",
            PrefKey::NotifyDockBounce => "notify_dock_bounce",
            PrefKey::NotifyVia => "notify_via",
            PrefKey::Peek => "peek",
            PrefKey::CrownOffer => "crown_offer",
            PrefKey::CrownLightning => "crown_lightning",
            PrefKey::ShinDetail => "shin_detail",
            PrefKey::CardMoves => "card_moves",
            PrefKey::ColumnWidths => "column_widths",
            PrefKey::CursorGrow => "cursor_grow",
            PrefKey::UsageLine => "usage_line",
            PrefKey::UsageFiveHour => "usage_5h",
            PrefKey::UsageWeekly => "usage_week",
            PrefKey::UsageModel => "usage_model",
            PrefKey::UsageResets => "usage_resets",
            PrefKey::UsageClaude => "usage_claude",
            PrefKey::UsageCodex => "usage_codex",
            PrefKey::UsageAgy => "usage_agy",
            PrefKey::CardCorner => "card_corner",
            PrefKey::Summary => "summary",
            PrefKey::NewReplies => "new_replies",
            PrefKey::Mouse => "mouse",
            PrefKey::FetchEvery => "fetch_every",
            PrefKey::CardPrs => "card_prs",
            PrefKey::Editor => "editor",
            PrefKey::ReleaseChannel => "release_channel",
            PrefKey::BoardView => "board_view",
        }
    }

    /// May one board set this on its own? The machine keeps: where the
    /// tmux status line sits and the eight terminal integrations (T-492),
    /// which are about the terminal the board runs in and not about a
    /// repo; which day a week starts on, which is about the person; and
    /// the reply row's rung (T-365), which is about how the person reads a
    /// board and has no Settings row to set it per board — `p` and `P` set
    /// it. The dock bounce is a notification and follows its group. The
    /// crown's lightning (T-544) is motion on the screen, which is about
    /// the person watching it, so one switch holds for every board, and the
    /// card moves' (T-817) for the same reason. The usage line's seven
    /// (T-327) are about the person's subscription,
    /// which is one sign-in whichever board shows it. Who posts the banner
    /// (T-676) is a question about the terminal, so it is the machine's,
    /// and the editor (T-864) is the person's, as is where Board Enter
    /// goes on a card and whether the ticket page folds its
    /// description (T-1302). The release channel (T-946)
    /// is about the binary installed, which every board on the machine runs.
    pub fn board_overridable(self) -> bool {
        !matches!(
            self,
            PrefKey::StatusTop
                | PrefKey::AgentScreen
                | PrefKey::FadeReach
                | PrefKey::ScreenDepth
                | PrefKey::TabTitle
                | PrefKey::TabTitleNeedsYou
                | PrefKey::TabTitleFocus
                | PrefKey::TabProgress
                | PrefKey::TabTheme
                | PrefKey::TabColor
                | PrefKey::TabSubtitle
                | PrefKey::TabIcon
                | PrefKey::NotifyVia
                | PrefKey::WeekStart
                | PrefKey::Peek
                | PrefKey::CrownLightning
                | PrefKey::ShinDetail
                | PrefKey::CardMoves
                | PrefKey::ColumnWidths
                | PrefKey::CursorGrow
                | PrefKey::UsageLine
                | PrefKey::UsageFiveHour
                | PrefKey::UsageWeekly
                | PrefKey::UsageModel
                | PrefKey::UsageResets
                | PrefKey::UsageClaude
                | PrefKey::UsageCodex
                | PrefKey::UsageAgy
                | PrefKey::CardCorner
                | PrefKey::Summary
                | PrefKey::NewReplies
                | PrefKey::Mouse
                | PrefKey::CardPrs
                | PrefKey::Editor
                | PrefKey::KeepAwakeRemote
                | PrefKey::IdleSnake
                | PrefKey::EnterTicketPage
                | PrefKey::PageDescription
                | PrefKey::ReleaseChannel
        )
    }

    /// The words a status line calls it.
    pub fn label(self) -> &'static str {
        match self {
            PrefKey::Dark => "dark theme",
            PrefKey::Light => "light theme",
            PrefKey::Theme => "theme for dark and light",
            PrefKey::SnoozeNeedsYou => "snooze needs-you",
            PrefKey::WeekStart => "week start",
            PrefKey::MergeTrain => "auto merge",
            PrefKey::MergeTrainNotice => "auto merge notice",
            PrefKey::StatusTop => "status line",
            PrefKey::AgentScreen => "agent screen",
            PrefKey::FadeReach => "fade reach",
            PrefKey::ScreenDepth => "depth",
            PrefKey::TabTitle => "terminal tab title",
            PrefKey::TabTitleNeedsYou => "tab title counts needs-you",
            PrefKey::TabTitleFocus => "tab title follows the open session",
            PrefKey::TabProgress => "tab progress ring",
            PrefKey::TabTheme => "tab colour from the theme",
            PrefKey::TabColor => "tab colour when needs you",
            PrefKey::TabSubtitle => "tab subtitle",
            PrefKey::TabIcon => "tab icon",
            PrefKey::KeepAwake => "keep awake",
            PrefKey::KeepAwakeRemote => "keep awake for remote control",
            PrefKey::IdleSnake => "snake while idle",
            PrefKey::EnterTicketPage => "enter on a card",
            PrefKey::PageDescription => "description on the ticket page",
            PrefKey::Notify => "notifications",
            PrefKey::NotifyDone => "notify when a turn lands",
            PrefKey::NotifyFocused => "notify while focused",
            PrefKey::NotifyInPane => "notify in the pane",
            PrefKey::NotifyCrown => "notify for the crown's agents",
            PrefKey::NotifyWords => "notify with the agent's words",
            PrefKey::NotifySoundNeedsYou => "needs-you sound",
            PrefKey::NotifySoundDone => "done sound",
            PrefKey::NotifyDockBounce => "dock bounce",
            PrefKey::NotifyVia => "Delivered by",
            PrefKey::Peek => "replies",
            PrefKey::Summary => "summary on cards",
            PrefKey::NewReplies => "new replies on cards",
            PrefKey::CrownOffer => "crown starter offer",
            PrefKey::CrownLightning => "crown lightning",
            PrefKey::ShinDetail => "mascot detail",
            PrefKey::CardMoves => "card moves",
            PrefKey::ColumnWidths => "column widths",
            PrefKey::CursorGrow => "cursor column grows",
            PrefKey::UsageLine => "usage line",
            PrefKey::UsageFiveHour => "usage line's 5-hour window",
            PrefKey::UsageWeekly => "usage line's weekly window",
            PrefKey::UsageModel => "usage line's per-model windows",
            PrefKey::UsageResets => "usage line's reset times",
            PrefKey::UsageClaude => "usage line's claude",
            PrefKey::UsageCodex => "usage line's codex",
            PrefKey::UsageAgy => "usage line's agy",
            PrefKey::CardCorner => "card corner",
            PrefKey::Mouse => "mouse",
            PrefKey::FetchEvery => "fetch from the remote",
            PrefKey::CardPrs => "pull requests on cards",
            PrefKey::Editor => "editor",
            PrefKey::ReleaseChannel => "Release channel",
            PrefKey::BoardView => "board view",
        }
    }

    /// A plain switch, as opposed to a named value (a theme, a sound, a day).
    pub fn is_bool(self) -> bool {
        !matches!(
            self,
            PrefKey::Dark
                | PrefKey::Light
                | PrefKey::Theme
                | PrefKey::AgentScreen
                | PrefKey::FadeReach
                | PrefKey::ScreenDepth
                | PrefKey::TabTitle
                | PrefKey::TabColor
                | PrefKey::WeekStart
                | PrefKey::NotifySoundNeedsYou
                | PrefKey::NotifySoundDone
                | PrefKey::NotifyVia
                | PrefKey::Peek
                | PrefKey::UsageLine
                | PrefKey::UsageResets
                | PrefKey::CardCorner
                | PrefKey::Summary
                | PrefKey::FetchEvery
                | PrefKey::CardPrs
                | PrefKey::Editor
                | PrefKey::ReleaseChannel
                | PrefKey::BoardView
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-588: the Claude road is no setting, on either layer.
    #[test]
    fn the_claude_road_is_no_pref() {
        assert!(PrefKey::ALL.iter().all(|k| k.name() != "claude_integration"));
    }

    #[test]
    fn key_names_are_unique_and_the_terminal_keys_are_machine_only() {
        let mut names: Vec<_> = PrefKey::ALL.iter().map(|k| k.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PrefKey::ALL.len());
        let machine_only: Vec<_> =
            PrefKey::ALL.iter().filter(|k| !k.board_overridable()).copied().collect();
        assert_eq!(
            machine_only,
            [
                PrefKey::WeekStart,
                PrefKey::StatusTop,
                PrefKey::AgentScreen,
                PrefKey::FadeReach,
                PrefKey::ScreenDepth,
                PrefKey::TabTitle,
                PrefKey::TabTitleNeedsYou,
                PrefKey::TabTitleFocus,
                PrefKey::TabProgress,
                PrefKey::TabTheme,
                PrefKey::TabColor,
                PrefKey::TabSubtitle,
                PrefKey::TabIcon,
                PrefKey::KeepAwakeRemote,
                PrefKey::IdleSnake,
                PrefKey::EnterTicketPage,
                PrefKey::PageDescription,
                PrefKey::NotifyVia,
                PrefKey::Peek,
                PrefKey::CrownLightning,
                PrefKey::ShinDetail,
                PrefKey::CardMoves,
                PrefKey::ColumnWidths,
                PrefKey::CursorGrow,
                PrefKey::UsageLine,
                PrefKey::UsageFiveHour,
                PrefKey::UsageWeekly,
                PrefKey::UsageModel,
                PrefKey::UsageResets,
                PrefKey::UsageClaude,
                PrefKey::UsageCodex,
                PrefKey::UsageAgy,
                PrefKey::CardCorner,
                PrefKey::Summary,
                PrefKey::NewReplies,
                PrefKey::Mouse,
                PrefKey::CardPrs,
                PrefKey::Editor,
                PrefKey::ReleaseChannel,
            ]
        );
    }
}
