//! The ratatui board client. Owns its own terminal and the staged restore
//! discipline (docs/05 §13) — exercised on every focus handover (docs/19 §2).

mod app;
mod appearance;
mod caffeine;
mod caffeine_watch;
mod clipboard;
mod collect;
mod cost;
mod creature;
mod crownacts;
mod image_paste;
mod intro;
mod keys;
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub mod test_support;
// Public so an integration test can drive the real connect path (the
// build-skew daemon restart lives in it); the TUI itself uses it internally.
mod arcade;
mod arrive;
mod bidi;
mod boards;
mod chime;
pub mod client;
mod detect;
mod doc_rows;
mod external;
mod frame_clock;
mod glide;
mod glyphs;
mod handover;
mod home;
mod hyperlink;
mod layout;
mod live;
mod loader;
mod localtime;
mod mascot;
mod mouse;
mod notification_app;
mod notifier;
mod notify;
mod opener;
mod osc;
mod peek;
mod prefs;
mod qr;
mod quiet;
mod release;
mod rich;
mod setup;
mod strike;
mod tags;
mod text;
mod theme;
mod title;
mod tour;
mod transcript;
mod ui;
mod underline;
mod update;
mod viewshift;

use std::path::Path;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::crossterm::cursor::SetCursorStyle;
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, supports_keyboard_enhancement, Clear, ClearType,
    EnterAlternateScreen, LeaveAlternateScreen,
};

use app::App;
use client::Client;

/// The words a snooze preset wears on the card row and in the status line —
/// the keymap's own hint for it, so the footer, the card and the status all
/// say one thing. The week start names the last rung's day.
pub(crate) fn snooze_words(
    p: mesimon_core::snooze::Preset,
    week_start: mesimon_core::snooze::Weekday,
) -> &'static str {
    mesimon_core::snooze::hint_for_label(p.label(week_start))
}

/// What `mesimon doctor` says about holding the machine awake (T-288):
/// whether it is on, and which rung would hold it — named even while it is
/// off, and named plainly when nothing here can.
pub use caffeine::doctor_line as keep_awake_status;
/// The board's color profile and the environment evidence that selected it.
pub use detect::doctor_line as color_status;
/// What `mesimon doctor` says about the note editor's `^g`: which program
/// opens, and which variable named it.
pub use external::doctor_line as editor_status;
/// `mesimon welcome`: an older installer's intro, which plays nothing now (T-903).
pub use intro::welcome_command;
/// What `mesimon doctor` says about notifications (T-282): whether they
/// are on, which rungs of the two ladders answered, and both sounds.
pub use notify::doctor_line as notify_status;
/// What `mesimon doctor` says about the link opener (`^k`, T-256).
pub use opener::doctor_line as opener_status;
pub use prefs::board_doctor_line as board_prefs_status;
/// What `mesimon doctor` says about the period a cost counts (T-1894).
pub use prefs::cost_period_doctor_line as cost_period_status;
/// What `mesimon doctor` says about the theme picks (`prefs.rs`).
pub use prefs::doctor_line as theme_status;
/// What `mesimon doctor` says about the idle snake (T-870).
pub use prefs::idle_snake_doctor_line as idle_snake_status;
/// What `mesimon doctor` says about the board's reply row (T-365).
pub use prefs::peek_doctor_line as peek_status;
/// What `mesimon doctor` says about how a snoozed ticket comes back (T-74).
pub use prefs::snooze_doctor_line as snooze_status;
pub use prefs::status_line_doctor_line as status_line_status;
pub use prefs::summary_doctor_line as summary_status;
/// What `mesimon doctor` says about the terminal's own tab (T-492).
pub use prefs::tab_title_doctor_line as terminal_status;
pub use prefs::train_doctor_line as train_status;
/// What `mesimon doctor` says about the subscription quota (T-327): what the
/// line shows, and each provider's last reading from the machine's file.
pub use prefs::usage_doctor_line as usage_status;
/// `mesimon channel` — the release channel, said or chosen (T-946).
pub use release::channel_command;
/// What `mesimon doctor` says about release checks — whether they are on, and
/// when they last answered. Exported because the checker lives here, beside
/// the offer it raises, and the doctor must not carry a second copy of the
/// rules for when it runs.
pub use release::doctor_line as update_check_status;
/// `mesimon update` — the same checker and installer, asked from a shell.
pub use release::update_command;
/// The release check, as `mesimon daemon` hands it to its daemon (T-1994).
pub use release::{by_homebrew, host_install, host_offer};

pub fn run(repo_root: &Path) -> Result<()> {
    // The two slots are loaded HERE and never in `App::new`, so no test app
    // ever reads the developer's own file.
    let prefs_path = prefs::prefs_path();
    let loaded = prefs_path.as_deref().map(prefs::load).unwrap_or_else(|| prefs::Loaded {
        prefs: Default::default(),
        write_barred: false,
        notice: None,
    });
    // This board's overrides (T-361), the sparse file under the repo's
    // state dir. Same rule: loaded here, never in `App::new`.
    let board_prefs_path = prefs::board_prefs_path(repo_root);
    let board = board_prefs_path.as_deref().map(prefs::load_board).unwrap_or_default();
    let resolved = loaded.prefs.overlay(&board.prefs);
    // Capability detection runs exactly once, before raw mode and before any
    // PTY exists (06 §2.9 query hygiene; handovers reuse the cached answers).
    // A board that follows the OS appearance (T-485) — one whose two theme
    // slots differ (T-625) — asks the OS first, a subprocess, and wears its
    // answer; the terminal is asked its background either way (T-2181).
    // Nothing re-asks the terminal later, ever: `appearance::Watch`
    // is the live half, and it asks the OS on a thread of its own.
    crate::osc::set_tty_log(std::env::var_os("MESIMON_TTY_LOG").map(std::path::PathBuf::from));
    // A `U` re-exec hands its ground over, and then neither the OS nor the
    // terminal is asked (T-953).
    let known = detect::take_reload().unwrap_or_else(|| {
        let os = resolved.follows_os().then(appearance::probe).flatten();
        os.map_or(detect::Known::Nothing, detect::Known::Os)
    });
    let detected = detect::detect(known);
    // The pin outranks the slot; the slot is the ground's.
    let flavor = detected.forced.unwrap_or(resolved.for_ground(detected.ground));
    let term_program = std::env::var("TERM_PROGRAM").ok();
    let theme = theme::Theme::new(flavor, detected.profile)
        .on_terminal(detected.background, detected.ground)
        .for_terminal(term_program.as_deref());

    // A `U` hands its screen over with the board still on it (T-1102).
    let from = loader::take_reload_from();

    // Hard floor (07 §2.4): refuse to start below 60x20.
    if let Ok((w, h)) = ratatui::crossterm::terminal::size() {
        if w < layout::MIN_W || h < layout::MIN_H {
            if from.is_some() {
                let _ = execute!(std::io::stdout(), LeaveAlternateScreen);
            }
            eprintln!(
                "mesimon needs {}x{}; this terminal is {w}x{h}",
                layout::MIN_W,
                layout::MIN_H
            );
            std::process::exit(2);
        }
    }

    // The wait for the daemon, on the board's own screen in the board's own
    // colours (T-1102): the connect and the first snapshot block this thread,
    // so the screen plays on one of its own until `finish`. After a `U` the
    // alternate screen is already up with the old image's last frame on it,
    // so it is taken over, not entered.
    let mode = match from {
        Some(from) => {
            loader::step(loader::Step::Switch);
            loader::Mode::Reload { from }
        }
        None => {
            loader::step(loader::Step::Dial);
            loader::Mode::Open
        }
    };
    let inherited = matches!(mode, loader::Mode::Reload { .. });
    let (mut terminal, rich_keys) = init_terminal(!inherited)?;
    // One filter from here to the board: a colour reply that missed its
    // budget can start under one screen and end under the next (T-2181).
    let mut swallow = osc::ReplySwallow::default();
    // The home folder is asked about before the connect below, whose daemon
    // makes `.mesimon/` (T-2134).
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    if !inherited && home::asks(repo_root, home.as_deref()) {
        let make = home::ask(&mut terminal, &theme, &mut swallow);
        if !matches!(make, Ok(true)) {
            restore_terminal()?;
            make?;
            eprintln!("mesimon: nothing made here ∙ cd into a project and run mesimon");
            return Ok(());
        }
        quiet::clear(&mut terminal)?;
    }
    let inks = loader::Inks::of(&theme);
    // After a `U` the old image's muted board stays around the dialog
    // (T-1120). A screen that cannot keep one (mono) is cleared instead: a
    // theme that paints no ground repaints nothing blank, so what the old
    // image drew would stay under the new frame.
    let behind = if inherited { loader::Behind::kept(&inks) } else { loader::Behind::Ground };
    if inherited && theme.bg.is_none() && matches!(behind, loader::Behind::Ground) {
        quiet::clear(&mut terminal)?;
    }
    let show = loader::Loader::start(terminal, inks, mode, behind, swallow, give_back);
    let client = Client::connect(repo_root)?;
    let connected = client.connected();
    loader::step(loader::Step::Read);
    let mut app = App::new(Box::new(client), repo_root.to_path_buf(), theme)?;
    // The private server's socket, for the live window's own reads
    // (T-1143): set here, never in `App::new`, so no test reads a pane.
    app.tmux_sock = Some(mesimon_daemon::paths::Paths::for_repo(repo_root)?.tmux_sock());
    app.ground = detected.ground;
    app.terminal_background = detected.background;
    app.forced = detected.forced;
    // The OS probe, handed over here and never in `App::new`, so no test
    // app spawns a subprocess; `resolve_prefs` below is what arms the watch.
    app.appearance_probe = Some(appearance::probe);
    app.machine_prefs = loaded.prefs;
    app.prefs_path = prefs_path;
    app.prefs_write_barred = loaded.write_barred;
    app.seed_keep_awake_remote_seen();
    app.seed_cost_period_seen();
    app.board_prefs = board.prefs;
    app.board_prefs_path = board_prefs_path;
    app.board_prefs_write_barred = board.write_barred;
    app.resolve_prefs();
    app.arm_appearance();
    // The merge train preference reaches the daemon now, not on the first
    // event: an armed board that sits quiet would otherwise never say so.
    app.reconcile_train();
    // `reconcile_train` pushes only an ON, so one board never disarms
    // another's — but a board that SETS the train, off included, is a choice
    // about this repo's own daemon, and a daemon this board armed last
    // session must hear the off (T-361).
    if app.board_prefs.is_set(mesimon_core::prefs::PrefKey::MergeTrain) {
        app.push_automation();
    }
    // Same for the status line's side (T-264): a daemon that outlived the
    // last board holds bottom until a board says top.
    app.reconcile_status_line();
    // And the theme it wears, for a phone that follows it (T-1208).
    app.reconcile_worn_theme();
    let notices: Vec<String> = [loaded.notice, board.notice].into_iter().flatten().collect();
    if !notices.is_empty() {
        app.status = notices.join(" ∙ ");
    }
    // After the notices, so a channel that could not be recorded is said
    // beside them rather than under them (T-946).
    app.follow_release_channel();

    // The veil the board's first frames lift, when the wait was seen.
    let (mut terminal, veil, mut swallow) =
        show.finish(if connected { loader::End::Ready } else { loader::End::Failed })?;
    app.rich_keys = rich_keys;
    app.legacy_shift_enter = term_program.as_deref() == Some("Apple_Terminal");
    app.apple_terminal = app.legacy_shift_enter;
    // The intro (T-869): a machine that never saw it, the installer's or
    // this, sees it here once, before the board's first frame.
    // `MESIMON_ANIMATE=1` plays it again on a launch (T-1839), though not
    // on a `U`, which inherits the environment and is the same launch.
    // `en` or `he` picks the word whatever the clock says (T-1979).
    let animate = if inherited {
        intro::Ask::Nothing
    } else {
        intro::animate_asked(std::env::var_os("MESIMON_ANIMATE").as_deref())
    };
    intro::before_board(&mut terminal, &app.theme, animate, &mut swallow)?;
    app.reply_swallow = swallow;
    // Setup over a board that was just made (T-816), with the prefs and
    // the keys it draws in now known; it may ask git and the forge's CLI.
    arm_first_run(&mut app, crate::boards::discover, true);
    // Which terminal the tab belongs to (T-492) — set here and never in
    // `App::new`, so no test app reads a developer's terminal.
    app.terminal = title::terminal();
    // The editors `^g` and a file link open (T-864) — found here and never
    // in `App::new`, so no test app ever reads the developer's `$EDITOR`.
    app.editors = external::Editors::find(&app.repo_root);
    // What `^k` opens a URL with — same rule, same reason.
    app.opener = opener::find();
    // The zone a quota's reset time is told in (T-327) — same rule: a test
    // app tells it in UTC, so no golden reads a developer's clock.
    app.clock = localtime::at;
    // This terminal's shell, for the shell-env chip (T-1201) — same rule.
    app.shell = std::env::var("SHELL").ok();
    // Where the tier page reads each provider's model list (T-951) — same
    // rule: a test app reads none.
    app.model_homes = Some(app::ModelHomes {
        claude: mesimon_daemon::census::claude_home(),
        codex: mesimon_daemon::agents::codex::discovery::codex_home(),
        agy: mesimon_daemon::agents::agy::models_file(),
    });
    // How long the board waits for a key before its snake comes out
    // (T-870): an hour, or `MESIMON_IDLE_SNAKE_MS` for whoever wants to
    // see it sooner. Read here, so no test app reads the environment.
    if let Some(ms) = std::env::var("MESIMON_IDLE_SNAKE_MS").ok().and_then(|v| v.parse().ok()) {
        app.idle_after = std::time::Duration::from_millis(ms);
    }
    // Remote Control is in every build. Board sharing follows the build
    // channel and the MESIMON_TEAMS override (T-1612).
    app.mesophon_available = true;
    app.teams = mesimon_core::team::enabled();
    // The board's outward voice (T-282), on a thread of its own since T-291:
    // it owns a second daemon connection and keeps speaking through a
    // handover, when this loop is stopped inside `cmd.status()`. Started
    // here and never in `App::new` — the rule the two ladders and `opener`
    // already follow — so no test app and no golden raises a banner, makes a
    // sound, or opens a second connection.
    // Where the Windows host plays the sound, the rows name it as Windows
    // does (T-1094): one process-wide switch, set before the first frame.
    let channels = notify::find();
    mesimon_core::notify::Sound::use_windows_names(channels.player.is_windows());
    app.notifier = Some(notifier::Notifier::start(repo_root, channels, (&app.prefs).into()));
    // What holds the machine awake while an agent is mid-turn (T-288) —
    // resolved here and never in `App::new`, the same rule again, so no test
    // app takes a power assertion or forks a holder. Its observer keeps
    // tracking activity while the terminal is handed to an agent pane.
    app.caffeine = Some(caffeine_watch::Monitor::start(
        repo_root,
        caffeine::find(),
        app.prefs.keep_awake,
        &app.board,
        &app.pending,
    ));
    // The board as it stands seeds both threads (T-686): what it already
    // holds is not news, and the next push is a real edge.
    app.hand_board();
    let result = event_loop(&mut terminal, &mut app, veil);
    // The board is done with its terminal, so the notification thread's two
    // escape rungs stop writing to it NOW — taken under the same lock a
    // write takes, so nothing is half out — and then the thread itself goes.
    // A reload is why the order matters: `reexec` waits for the daemon it
    // just asked to stop, and a thread still holding a connection to it has
    // no business talking over that.
    app.saw_board(false);
    drop(app.notifier.take());
    // And the hold goes here, BEFORE `reexec`: the reload waits up to
    // `HANDOVER_MAX` for the daemon it asked to stop, and holding the
    // machine awake through that wait — or into the next image — is exactly
    // what a keep-awake feature must not do. (The pipe a spawned holder
    // reads closes on the `exec` anyway; this is the road that does not
    // depend on that.)
    drop(app.caffeine.take());
    // The live window's reader stops and gives the pane its size back
    // before any exec below, which would skip the drop (T-1143).
    app.finish_live();
    if result.is_ok() && app.pending_reexec {
        // The board as the person last saw it, for the reload's dialog to
        // stand over, muted (T-1120).
        let mut frame = None;
        let _ = quiet::draw(&mut terminal, |f| {
            ui::draw(f, &app);
            frame = Some(f.buffer_mut().clone());
        });
        let old = app.client.daemon_pid();
        let known = (app.ground, app.terminal_background);
        return reexec(repo_root, old, known, terminal, loader::Inks::of(&app.theme), frame);
    }
    restore_terminal()?;
    if let (Ok(()), Some(root)) = (&result, app.pending_switch.take()) {
        return switch_board(&root);
    }
    if result.is_ok() && app.quit {
        if app.board.sessions.iter().any(|session| session.is_awake_agent()) {
            println!("Your agents keep running. Type mesimon to come back.");
            println!("Use mesimon stop to stop the background service. Agents can keep running.");
        } else {
            println!("Type mesimon to come back.");
            println!("Use mesimon stop to stop the background service.");
        }
    }
    result
}

/// Enter on a team board (T-335): this process becomes `mesimon open
/// <root>` — a board is one process per root, and the joined board's daemon
/// is a different one, which the new client's connect spawns as usual.
/// This board's daemon stays up; nothing here asked it to stop.
fn switch_board(root: &Path) -> Result<()> {
    let _ = blank_primary_screen();
    eprintln!("mesimon: opening {}…", root.display());
    use std::os::unix::process::CommandExt;
    let exe = mesimon_core::exe::current_exe()?;
    let err = std::process::Command::new(exe).arg("open").arg(root).exec();
    Err(anyhow::anyhow!("exec of mesimon open failed: {err}"))
}

/// U on `update ready`: swap this process for the new binary at our own
/// path. The daemon was asked to shut down first; wait for it to be gone so
/// the fresh TUI's connect-spawn doesn't race the old flock.
///
/// The board's screen stays up the whole way (T-1102): the reload screen
/// plays its first station here while the old daemon finishes, and the new
/// image takes the same alternate screen over from the next. Before this the
/// terminal went back to the primary screen, which held whatever was last
/// printed there, under a line of text.
fn reexec(
    repo_root: &Path,
    old: Option<u32>,
    (ground, background): (theme::Ground, Option<ratatui::style::Color>),
    terminal: Term,
    inks: loader::Inks,
    board: Option<ratatui::buffer::Buffer>,
) -> Result<()> {
    loader::step(loader::Step::Stop);
    let from = loader::Mode::Reload { from: loader::VERSION.to_string() };
    let behind = board.map_or(loader::Behind::Ground, |b| loader::Behind::board(b, &inks));
    let swallow = osc::ReplySwallow::default();
    let show = loader::Loader::start(terminal, inks, from, behind, swallow, give_back);
    // Socket unlinked AND lock released, up to `HANDOVER_MAX` — the fresh
    // client only tolerates a few seconds of no daemon, and a shutdown
    // (every pending settle committed through automove) is not bounded by
    // that. Two seconds of socket-polling here was what a `U` during a
    // parallel e2e run overran (2026-09-04). A daemon still going past it
    // is the new client's to wait for, at the same station.
    let _ = client::await_daemon_gone(repo_root, old);
    loader::step(loader::Step::Switch);
    drop(show.stop()?);
    leave_for_exec()?;
    use std::os::unix::process::CommandExt;
    // The terminal is the same one: its ground goes along, so the new image
    // asks nothing a late reply could answer (T-953), and so does the
    // version it came from, which also says the screen is already up.
    let err = match mesimon_core::exe::current_exe() {
        Ok(exe) => std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .env(detect::RELOAD_GROUND, ground.word())
            .env(detect::RELOAD_BACKGROUND, detect::background_word(background))
            .env(loader::RELOAD_FROM, loader::VERSION)
            .exec(),
        Err(e) => e,
    };
    let _ = execute!(std::io::stdout(), LeaveAlternateScreen, SetCursorStyle::DefaultUserShape);
    Err(anyhow::anyhow!("exec of the new binary failed: {err}"))
}

/// The reload screen's way out (Ctrl+C, an error mid-wait): the terminal
/// back the way it was found.
fn give_back() {
    let _ = restore_terminal();
}

/// `veil`: the reload's mute (or an open's ground) over the board's first
/// frames, lifting as they draw (T-1120).
fn event_loop(terminal: &mut Term, app: &mut App, mut veil: Option<loader::Veil>) -> Result<()> {
    // The notification thread writes an escape to this same stdout on its
    // two escape rungs, so the draw and the write take one lock (T-291).
    // Cloned out of `App` here: the guard has to outlive the borrow the draw
    // takes.
    let console = app.notifier.as_ref().map(crate::notifier::Notifier::console);
    // The terminal's own tab (T-492): named and marked after the board
    // while its rows are on, under the same lock as the draw, so no escape
    // lands inside a frame or a banner. `finish` before every exit and
    // every suspend gives the terminal its own state back.
    let mut tab = title::Tab::default();
    let mut mouse = Capture::default();
    let mut dirty = true;
    let mut deadline = None;
    let mut retry_at =
        keyboard().supported.is_none().then(|| Instant::now() + Duration::from_secs(3));
    loop {
        if retry_at.is_some_and(|at| Instant::now() >= at) {
            retry_at = None;
            app.rich_keys = enable_keyboard()?;
            dirty |= app.rich_keys;
        }
        if dirty || deadline.is_some_and(|at| Instant::now() >= at) {
            let _held = console.as_deref().map(crate::notify::Console::drawing);
            let start = Instant::now();
            app.frame_at = Some(start);
            let (result, delay) = frame_clock::collect(|| {
                if app.fast_frames() {
                    frame_clock::after_ms(16);
                }
                quiet::draw_linked(terminal, |f| {
                    ui::draw(f, app);
                    if let Some(v) = veil.as_mut() {
                        if !v.apply(f.buffer_mut()) {
                            veil = None;
                        }
                        // The veil is over the words: none is a link yet.
                        return hyperlink::Links::default();
                    }
                    app.hyperlinks.take()
                })
            });
            result?;
            deadline = delay.and_then(|d| start.checked_add(d));
            let mut out = std::io::stdout();
            // The shin PNGs, on the first frame the icon row wants them:
            // a write under the state dir, so it happens here and not in
            // `App`. A failure leaves the row inert rather than the loop.
            if app.prefs.tab_icon && app.icons.is_none() {
                app.icons = title::shin_icons(&app.repo_root).ok();
            }
            tab.sync(&mut out, &app.tab_frame(false))?;
            mouse.sync(&mut out, app.prefs.mouse)?;
        }

        dirty = app.tick_until(deadline)?;

        // U on a ready update: fall out to `run`, which execs the new
        // binary once the terminal is restored.
        if app.pending_reexec {
            tab.finish(&mut std::io::stdout())?;
            return Ok(());
        }

        // ^L (04 §2.2): throw away what we think is on screen and repaint
        // from nothing. This is the Terminal.app probe-garbage recovery, and
        // the answer to any stray write from a program that escaped its pane.
        if std::mem::take(&mut app.force_redraw) {
            dirty = true;
            quiet::clear(terminal)?;
        }

        // ^Z: suspend THIS client only. The terminal goes back the way we
        // found it, we stop, and on SIGCONT we take it again — the daemon and
        // every session run through all of it untouched.
        if std::mem::take(&mut app.pending_suspend) {
            app.saw_board(false);
            // The shell's prompt is about to own the title: pop ours, and
            // the next frame's `sync` pushes it again on the way back.
            tab.finish(&mut std::io::stdout())?;
            restore_terminal()?;
            // SAFETY: raising a signal at a point of our choosing, with the
            // terminal already restored, is the whole contract of ^Z.
            unsafe {
                libc::raise(libc::SIGTSTP);
            }
            dirty = true;
            (*terminal, app.rich_keys) = init_terminal(true)?;
            mouse = Capture::default();
            app.saw_board(true);
            quiet::clear(terminal)?;
        }

        // Focus handover: leave the terminal entirely, attach, come back (docs/19 §2).
        while app.pending_attach.is_some() && app.prepare_handover() {
            let argv = app.pending_attach.take().expect("pending above");
            let cwd = app.pending_attach_cwd.take();
            // The pane goes back to its client's size before the client
            // attaches (T-1143): the window's reader stops here, and its
            // fit is undone on the way out. Its last picture is kept for
            // the way back.
            // The board is about to stop being what the terminal shows, for
            // however long the user stays in that pane (T-291). Said before
            // the restore, so nothing writes an escape into the gap.
            app.saw_board(false);
            // The pane's own title never reaches the tab — the private
            // server keeps `set-titles` off — so the tab reads the ticket
            // for as long as the user is in there (T-492).
            tab.sync(&mut std::io::stdout(), &app.tab_frame(true))?;
            restore_terminal()?;
            blank_primary_screen()?;
            let launched = Instant::now();
            let mut spawned = false;
            let ho = handover::run_attached(&argv, cwd.as_deref(), |pid| {
                spawned = true;
                app.client.presence(false, app.has_input.then_some(app.last_input), Some(pid))
            });
            let fast = !spawned || launched.elapsed() <= Duration::from_secs(1);
            if ho.is_ok() && cwd.is_none() {
                // tmux left its detach line on the primary screen, which we
                // had already blanked for the attach. Clear it before q can
                // bring that screen back.
                execute!(
                    std::io::stdout(),
                    Clear(ClearType::All),
                    ratatui::crossterm::cursor::MoveTo(0, 0)
                )?;
            }
            // Alt screen back up FIRST — the drain's settle sleep must not
            // leave the primary screen (stale logs) on display.
            dirty = true;
            (*terminal, app.rich_keys) = init_terminal(true)?;
            mouse = Capture::default();
            app.saw_board(true);
            app.drain_input();
            if ho.is_err() {
                app.handover_failed(fast);
                break;
            }
            app.after_handover()?; // may queue the post-GATE attach
        }

        // ^g in the note editor: the body goes to the user's own editor on
        // the terminal we give back for the duration (T-181) — the focus
        // handover's road, and the same blank-then-drain around it, since
        // vim leaves the alt screen the way tmux does.
        if let Some(req) = app.pending_external_edit.take() {
            app.saw_board(false);
            restore_terminal()?;
            blank_primary_screen()?;
            // A window editor leaves this terminal empty while it waits
            // (T-864): one line says where the note went and what brings
            // it back.
            if req.editor.is_window() {
                println!(
                    "editing in {} ∙ close its tab to come back to the board",
                    req.editor.word
                );
            }
            let out = external::edit_dir(&app.repo_root).and_then(|d| external::run(&req, &d));
            dirty = true;
            (*terminal, app.rich_keys) = init_terminal(true)?;
            mouse = Capture::default();
            app.saw_board(true);
            app.drain_input();
            app.external_edit_done(out)?;
        }

        // A link going outside the terminal (T-256): detached, no handover,
        // the board stays up. Only a spawn that fails at once comes back.
        if let Some(argv) = app.pending_open.take() {
            if let Err(e) = opener::launch(&argv, None) {
                app.status = format!("could not run {}: {e}", argv[0]);
            }
        }

        if app.quit {
            tab.finish(&mut std::io::stdout())?;
            return Ok(());
        }
    }
}

type Term = ratatui::Terminal<quiet::Quiet<std::io::Stdout>>;

/// Whether the terminal reports the mouse (T-716): on while the Mouse
/// setting is, so the setting takes at once. `restore_terminal` turns it
/// off before every handover — a tmux client or an editor sets its own —
/// and a fresh `Capture` after each `init_terminal` turns it back on.
#[derive(Default)]
struct Capture(bool);

impl Capture {
    fn sync(&mut self, out: &mut impl std::io::Write, want: bool) -> Result<()> {
        if self.0 != want {
            if want {
                execute!(out, EnableMouseCapture)?;
            } else {
                execute!(out, DisableMouseCapture)?;
            }
            self.0 = want;
        }
        Ok(())
    }
}

/// `fresh`: enter the alternate screen and clear it. A `U`'s new image
/// passes false: the screen is already up, and its last frame stays on it
/// until the first draw replaces it (T-1102).
fn init_terminal(fresh: bool) -> Result<(Term, bool)> {
    enable_raw_mode()?;
    let mut stdout = std::io::stdout();
    // No EnableMouseCapture here: the Mouse setting decides, and the loop's
    // `Capture` turns it on after every init (T-716).
    // Bracketed paste: the clipboard arrives as ONE `Event::Paste`, so a
    // multi-line paste into the composer is one title and a paste on the
    // board is inert, instead of both being typed as keystrokes (the
    // newline was an Enter, and it saved). `App::on_paste` takes it.
    // Focus reporting (DECSET 1004): the terminal says when somebody looks
    // away, which is what decides whether a notification is a banner or only
    // a sound (T-282). A terminal that ignores it sends nothing and the
    // presence rule falls back to the keyboard — never to silence.
    if fresh {
        execute!(stdout, EnterAlternateScreen)?;
    }
    execute!(stdout, SetCursorStyle::SteadyBar, EnableBracketedPaste, EnableFocusChange)?;
    // Kitty keyboard protocol distinguishes Shift+Enter and reports key
    // releases/repeats, so a fresh Up can leave the first ticket immediately.
    let rich_keys = enable_keyboard()?;
    let mut t = ratatui::Terminal::new(quiet::Quiet::new(stdout))?;
    if fresh {
        quiet::clear(&mut t)?;
    }
    Ok((t, rich_keys))
}

/// `restore_terminal` short of leaving the alternate screen, before a `U`'s
/// exec (T-1102): the keyboard flags popped and fenced, raw mode off (the
/// next image's `enable_raw_mode` would keep it as the terminal's own
/// state), and the reports the next image turns back on for itself.
fn leave_for_exec() -> Result<()> {
    if keyboard().pop(&mut std::io::stdout())? {
        settle_key_reports();
    }
    disable_raw_mode()?;
    execute!(std::io::stdout(), DisableBracketedPaste, DisableFocusChange, DisableMouseCapture)?;
    Ok(())
}

// The loader can restore on its own thread. Only a successful push belongs to us.
#[derive(Default)]
struct Keyboard {
    supported: Option<bool>,
    attempts: u8,
    pushed: bool,
}

fn keyboard() -> MutexGuard<'static, Keyboard> {
    static KEYS: LazyLock<Mutex<Keyboard>> = LazyLock::new(Mutex::default);
    KEYS.lock().unwrap_or_else(|e| e.into_inner())
}

fn enable_keyboard() -> Result<bool> {
    keyboard().enable(&mut std::io::stdout(), supports_keyboard_enhancement)
}

impl Keyboard {
    // DA1 alone settles support as false. Only silence earns another raw-mode
    // query, at most twice across the timer and all terminal returns.
    fn kitty_keyboard_supported(&mut self, probe: impl FnOnce() -> std::io::Result<bool>) -> bool {
        if self.supported.is_none() && self.attempts < 3 {
            self.attempts += 1;
            self.supported = probe().ok();
        }
        self.supported == Some(true)
    }

    fn enable(
        &mut self,
        out: &mut impl std::io::Write,
        probe: impl FnOnce() -> std::io::Result<bool>,
    ) -> Result<bool> {
        if !self.pushed && self.kitty_keyboard_supported(probe) {
            execute!(
                out,
                PushKeyboardEnhancementFlags(
                    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
                )
            )?;
            self.pushed = true;
        }
        Ok(self.pushed)
    }

    fn pop(&mut self, out: &mut impl std::io::Write) -> Result<bool> {
        if self.pushed {
            execute!(out, PopKeyboardEnhancementFlags)?;
        }
        Ok(std::mem::take(&mut self.pushed))
    }
}

/// Staged restore (05 §13 baseline): reverse order of init, idempotent enough
/// to call around every handover.
fn restore_terminal() -> Result<()> {
    leave_for_exec()?;
    execute!(std::io::stdout(), LeaveAlternateScreen, SetCursorStyle::DefaultUserShape)?;
    Ok(())
}

/// The pop is written, not yet obeyed, and the key that started this handover
/// is often still held: under the flags its RELEASE is reported as
/// `CSI code;mods:3 u`, and it lands on stdin after the loop has stopped
/// reading — where the tmux client inherits it. tmux 3.6a's CSI-u parser
/// (`tty_keys_extended_key`) stops at the `:`, so the report is not a key but
/// text, and `49;2:3u` was typed into the `!` shell on a machine where the
/// daemon's spawn took longer than a keypress (T-383). A cursor-position
/// query is the fence: the terminal answers it only after it has processed
/// the pop, so a report queued before the answer was sent under the flags and
/// is dropped here, and one after it is never sent. Nothing pending is
/// typeahead worth keeping — `handover::drain_stdin` discards the same on the
/// way back. Kitty-capable terminals answer CPR; crossterm gives up after 2 s
/// on one that does not, and the handover goes on.
fn settle_key_reports() {
    use ratatui::crossterm::event::{poll, read};
    // CSI 6 n. Every event crossterm reads past on the way to the answer is
    // kept in its queue, which the loop below empties.
    let _ = ratatui::crossterm::cursor::position();
    while matches!(poll(std::time::Duration::ZERO), Ok(true)) {
        if read().is_err() {
            break;
        }
    }
}

/// Handover-only: the primary screen holds pre-TUI output (build logs, shell
/// scrollback), and tmux's detach teardown restores it for at least one frame
/// before we can re-enter the alt screen (T-4 §4 — `?1049l` + `[detached …]`
/// land before the client exits). Push that content into scrollback and blank
/// the viewport so the unavoidable flash is empty, not a screenful of logs.
/// Scrolling (not `ED 2`) keeps the user's history reachable.
fn blank_primary_screen() -> Result<()> {
    use ratatui::crossterm::{cursor, style::Print};
    let (_, rows) = ratatui::crossterm::terminal::size().unwrap_or((80, 24));
    execute!(
        std::io::stdout(),
        cursor::MoveTo(0, rows.saturating_sub(1)),
        Print("\n".repeat(rows as usize)),
        cursor::MoveTo(0, 0),
    )?;
    Ok(())
}

/// The first run's Setup (T-816) armed and opened, with the walk of the
/// boards open on this machine (T-733) it lists for "Like another board"
/// (T-1532). `probes` lets it, and the notice before the first ticket
/// (T-2134), ask git, and Setup the forge's CLI.
pub(crate) fn arm_first_run(app: &mut App, walk: crate::boards::Scanner, probes: bool) {
    // The walk first: Setup takes it when it opens, and one opened
    // without it lists no board (round 1, B1).
    app.board_scanner = Some(walk);
    app.folder_probe = probes.then_some(mesimon_daemon::worktree::folder);
    app.setup_armed = true;
    app.setup_probes = probes;
    app.open_setup();
}

#[cfg(test)]
mod keyboard_tests {
    use super::Keyboard;
    use std::io;

    fn timeout() -> io::Result<bool> {
        Err(io::ErrorKind::TimedOut.into())
    }

    #[test]
    fn a_retry_enables_rich_keys_just_like_an_immediate_answer() {
        for missed in 0..=2 {
            let mut keys = Keyboard::default();
            let mut out = Vec::new();
            for _ in 0..missed {
                assert!(!keys.enable(&mut out, timeout).unwrap());
                assert!(!keys.pop(&mut out).unwrap());
            }
            let rich_keys = keys.enable(&mut out, || Ok(true)).unwrap();
            assert!(rich_keys);
            assert_eq!(out, b"\x1b[>3u");
        }
    }

    #[test]
    fn da1_alone_is_final_even_after_a_timeout() {
        for missed in [false, true] {
            let mut keys = Keyboard::default();
            let mut out = Vec::new();
            if missed {
                assert!(!keys.enable(&mut out, timeout).unwrap());
            }
            assert!(!keys.enable(&mut out, || Ok(false)).unwrap());
            assert!(!keys.enable(&mut out, || panic!("queried after DA1")).unwrap());
            assert!(!keys.pop(&mut out).unwrap());
            assert!(out.is_empty());
        }
    }

    #[test]
    fn the_timer_and_handovers_share_two_retries() {
        let mut keys = Keyboard::default();
        let mut probes = 0;
        for _ in 0..5 {
            assert!(!keys
                .enable(&mut io::sink(), || {
                    probes += 1;
                    timeout()
                })
                .unwrap());
        }
        assert_eq!(probes, 3);
    }

    #[test]
    fn handover_reuses_support_and_each_push_has_one_pop() {
        let mut keys = Keyboard::default();
        let mut out = Vec::new();
        assert!(keys.enable(&mut out, || Ok(true)).unwrap());
        assert!(keys.enable(&mut out, || panic!("duplicate query")).unwrap());
        assert!(keys.pop(&mut out).unwrap());
        assert!(!keys.pop(&mut out).unwrap());
        assert!(keys.enable(&mut out, || panic!("queried on return")).unwrap());
        assert!(keys.pop(&mut out).unwrap());
        assert_eq!(out, b"\x1b[>3u\x1b[<1u\x1b[>3u\x1b[<1u");
    }

    #[test]
    fn a_failed_push_leaves_nothing_to_pop() {
        let mut keys = Keyboard::default();
        assert!(keys.enable(&mut &mut [][..], || Ok(true)).is_err());
        assert!(!keys.pop(&mut io::sink()).unwrap());
    }
}
