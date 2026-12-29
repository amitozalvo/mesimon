//! Terminal capability detection (06 §2.9). The colour-profile and light/dark
//! ladders run once, at startup, before the daemon connect and before raw
//! mode — never while a session is focused, and never in the daemon.
//!
//! The terminal is asked its colours EXACTLY ONCE, at a fresh start. A board
//! that follows the OS appearance (`appearance.rs`, T-485) arrives with the
//! OS's answer, and that picks its theme; the terminal's own background is
//! still wanted, since the OS says dark over a terminal pinned to white
//! (T-2181). A `U` asks nothing (T-953). The live re-ask that once lived here
//! (`GroundWatch`, `MESIMON_GROUND_WATCH=1`) is gone for good — every query
//! was a write to the tty and a timed read back, and a reply that came in
//! late landed on stdin as keystrokes. `osc::ReplySwallow` still stands in
//! front of the keymap for the startup reply.
//!
//! The answer is a GROUND, not a flavor: the terminal only knows light or
//! dark, and which theme sits on each is the user's (`prefs.rs`, two slots).
//! Resolving one to the other is `lib.rs`'s job at startup and
//! `App::follow_appearance`'s afterwards. The same startup answer also
//! supplies RGB for the live preview's inherited body background.
//!
//! Deferred rungs, deliberately: `CSI ? 996 n` + `CSI ? 2031` (one Contour
//! extension; with 2031 never armed there is no unsolicited DSR to disarm
//! before a PTY attach, which is the trap 06 §2.9 names), and the two
//! terminfo rungs (terminfo is a guaranteed false negative under tmux; the
//! env rungs carry the real weight).

use std::time::Duration;

use ratatui::style::Color;

use crate::theme::{Flavor, Ground, Profile};

pub(crate) struct Detected {
    pub profile: Profile,
    /// What the OS said, else what the terminal said, else `Dark`.
    pub ground: Ground,
    /// The terminal's default background, as the startup query read it or
    /// the process a `U` replaced knew it.
    pub background: Option<Color>,
    /// `MESIMON_THEME`: the user's word, pinned for the process.
    pub forced: Option<Flavor>,
}

/// Who already said light or dark, before the terminal is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Known {
    Nothing,
    /// The OS, for a board that follows it: its word picks the theme.
    Os(Ground),
    /// The process a `U` replaced: the terminal is not asked.
    Reload(Ground, Option<Color>),
}

pub(crate) fn detect(known: Known) -> Detected {
    detect_with(known, query_palette)
}

fn detect_with(known: Known, query: impl FnOnce() -> Option<(Ground, Color)>) -> Detected {
    let profile = profile_from_env();
    // Mono never queries the tty — there is nothing to colour, so there is
    // no flavor to pin either.
    if profile == Profile::Mono {
        return Detected { profile, ground: Ground::Dark, background: None, forced: None };
    }
    let forced = forced_flavor();
    // Asked even under a pin: the picker sets the slot the terminal is on,
    // and a one-shot query corrects nothing.
    let (ground, background) = match known {
        Known::Reload(ground, background) => (ground, background),
        Known::Os(ground) => (ground, query().map(|(_, bg)| bg)),
        Known::Nothing => query().map_or((Ground::Dark, None), |(g, bg)| (g, Some(bg))),
    };
    Detected { profile, ground, background, forced }
}

/// The variable a `U` re-exec hands the new image the ground in (T-953).
pub(crate) const RELOAD_GROUND: &str = "MESIMON_RELOAD_GROUND";

/// The background that goes with it, `rrggbb` (T-2181).
pub(crate) const RELOAD_BACKGROUND: &str = "MESIMON_RELOAD_BACKGROUND";

pub(crate) fn background_word(background: Option<Color>) -> String {
    match background {
        Some(Color::Rgb(r, g, b)) => format!("{r:02x}{g:02x}{b:02x}"),
        _ => String::new(),
    }
}

fn background_from_word(word: &str) -> Option<Color> {
    let hex = Some(word).filter(|w| w.len() == 6 && w.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some(Color::Rgb(r, g, b))
}

/// What the process this one replaced already knew: the terminal is
/// the same across an `exec`, so a reload asks it nothing, and no reply can
/// come in late (all three sightings of T-953 were on that road). Taken
/// once and unset, so nothing this board starts — a `mesimon open` from
/// its shell, a pane — inherits it.
pub(crate) fn take_reload() -> Option<Known> {
    let take = |key: &str| {
        let word = std::env::var_os(key)?;
        std::env::remove_var(key);
        Some(word.to_string_lossy().into_owned())
    };
    let background = take(RELOAD_BACKGROUND).and_then(|w| background_from_word(&w));
    Some(Known::Reload(ground_from_word(&take(RELOAD_GROUND)?)?, background))
}

fn ground_from_word(word: &str) -> Option<Ground> {
    [Ground::Dark, Ground::Light].into_iter().find(|g| g.word() == word)
}

#[derive(Default)]
struct ColorEnv<'a> {
    no_color: bool,
    forced: Option<&'a str>,
    colorterm: Option<&'a str>,
    term: Option<&'a str>,
    program: Option<&'a str>,
    version: Option<&'a str>,
    multiplexed: bool,
}

/// The board and doctor use the same decision, without a terminal query.
fn color_from_env() -> (Profile, &'static str) {
    let var = |key| std::env::var(key).ok();
    color_profile(ColorEnv {
        no_color: std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
        forced: var("MESIMON_COLOR").as_deref(),
        colorterm: var("COLORTERM").as_deref(),
        term: var("TERM").as_deref(),
        program: var("TERM_PROGRAM").as_deref(),
        version: var("TERM_PROGRAM_VERSION").as_deref(),
        multiplexed: std::env::var_os("TMUX").is_some() || std::env::var_os("STY").is_some(),
    })
}

fn profile_from_env() -> Profile {
    color_from_env().0
}

/// First hit wins: explicit choices, COLORTERM, terminal evidence, TERM's
/// indexed fallback. An inherited outer emulator is not evidence that a
/// multiplexer passes RGB. Never `$COLORFGBG` or a macOS bundle id (D19).
fn color_profile(e: ColorEnv<'_>) -> (Profile, &'static str) {
    if e.no_color {
        return (Profile::Mono, "NO_COLOR");
    }
    if let Some(v) = e.forced {
        let profile = match v {
            "never" | "mono" => Some(Profile::Mono),
            "8" => Some(Profile::Ansi8),
            "16" => Some(Profile::Ansi16),
            "256" => Some(Profile::Ansi256),
            "truecolor" | "24bit" => Some(Profile::TrueColor),
            _ => None,
        };
        if let Some(profile) = profile {
            return (profile, "MESIMON_COLOR / --color");
        }
    }
    if matches!(e.colorterm, Some("truecolor" | "24bit")) {
        return (Profile::TrueColor, "COLORTERM");
    }
    let term = e.term.unwrap_or("");
    // These describe the actual endpoint and veto an inherited GUI name.
    match term {
        "dumb" => return (Profile::Mono, "TERM=dumb"),
        "linux" => return (Profile::Ansi8, "TERM=linux"),
        _ => {}
    }
    let multiplexed = e.multiplexed
        || term.starts_with("screen")
        || term.starts_with("tmux")
        || matches!(e.program, Some("tmux" | "screen"));
    if term.ends_with("-direct") || term.ends_with("-truecolor") {
        return (Profile::TrueColor, "TERM RGB entry");
    }
    if !multiplexed {
        if matches!(term, "xterm-ghostty" | "xterm-kitty" | "alacritty" | "foot") {
            return (Profile::TrueColor, "TERM RGB terminal");
        }
        if matches!(e.program, Some("ghostty" | "kitty" | "WezTerm" | "cmux")) {
            return (Profile::TrueColor, "TERM_PROGRAM RGB terminal");
        }
        let major = e.version.and_then(|v| v.split('.').next()?.parse::<u32>().ok());
        if e.program == Some("iTerm.app") && major.is_some_and(|v| v >= 3) {
            return (Profile::TrueColor, "iTerm2 3+");
        }
        // Terminal.app 2.15 / build 465 gained RGB in macOS Tahoe.
        // TERM_PROGRAM_VERSION is its build, not its marketing version.
        // See https://www.ratatui.rs/examples/layout/flex/ . Do not use the
        // host OS version: over SSH that is not the terminal's machine.
        if e.program == Some("Apple_Terminal") && major.is_some_and(|v| v >= 465) {
            return (Profile::TrueColor, "Terminal.app build 465+");
        }
    }
    if term.contains("256color") {
        (Profile::Ansi256, "TERM 256-color entry")
    } else {
        (Profile::Ansi16, "conservative fallback")
    }
}

/// Read-only diagnostics: the profile the board will use, and why. This
/// must work in pipes and never query the terminal or read its preferences.
pub fn doctor_line() -> String {
    let (profile, reason) = color_from_env();
    color_words(profile, reason)
}

fn color_words(profile: Profile, reason: &str) -> String {
    let name = match profile {
        Profile::TrueColor => "24-bit RGB",
        Profile::Ansi256 => "256 colors",
        Profile::Ansi16 => "16 colors",
        Profile::Ansi8 => "8 colors",
        Profile::Mono => "monochrome",
    };
    format!("{name} ({reason})")
}

/// The top of the theme ladder: `MESIMON_THEME`, any `Flavor::name` or the
/// two aliases `dark`/`light`. It pins the process — an explicit choice is
/// not a starting point to be corrected by an OS flip — but not the prefs
/// file, which a pick in the menu still writes for the next launch.
fn forced_flavor() -> Option<Flavor> {
    Flavor::from_name(&std::env::var("MESIMON_THEME").ok()?)
}

/// One colour round-trip through terminal-colorsaurus (which reads
/// `/dev/tty`, sidestepping the T-4 stdin race). `None` is "no usable
/// answer" — unsupported, timed out, or unparseable — and is discarded
/// silently (06 §2.9).
///
/// A terminal that says its background and not its foreground fails the pair,
/// so there the background is asked alone. Not after a timeout: a terminal
/// that slow would only be waited on twice.
fn query_palette() -> Option<(Ground, Color)> {
    use terminal_colorsaurus::Error;
    let opts = || {
        let mut opts = terminal_colorsaurus::QueryOptions::default();
        // 06 §2.9: 150 ms budget. Terminals that can't answer are detected as
        // such well before the timeout; the ladder must not stall startup.
        opts.timeout = Duration::from_millis(150);
        opts
    };
    // `OSC 10` and `OSC 11`, then `DA1`: a reply that misses the budget is
    // still coming, and `osc::ReplySwallow` takes it out of the key stream.
    let asked = std::time::Instant::now();
    let answer = terminal_colorsaurus::color_palette(opts());
    crate::osc::log(&format!("asked OSC 10, OSC 11, DA1: {answer:?} in {:?}", asked.elapsed()));
    let rgb = |c: terminal_colorsaurus::Color| {
        let (r, g, b) = c.scale_to_8bit();
        Color::Rgb(r, g, b)
    };
    match answer {
        Ok(palette) => {
            let ground = match palette.theme_mode() {
                terminal_colorsaurus::ThemeMode::Light => Ground::Light,
                terminal_colorsaurus::ThemeMode::Dark => Ground::Dark,
            };
            Some((ground, rgb(palette.background)))
        }
        Err(Error::UnsupportedTerminal(_) | Error::Parse(_)) => {
            let answer = terminal_colorsaurus::background_color(opts());
            crate::osc::log(&format!("asked OSC 11 alone, DA1: {answer:?}"));
            let background = rgb(answer.ok()?);
            Some((Ground::of_terminal(Some(background), Ground::Dark), background))
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_terminals_keep_the_palette_without_colorterm() {
        for term in ["xterm-ghostty", "xterm-kitty", "alacritty", "foot", "xterm-direct"] {
            assert_eq!(
                color_profile(ColorEnv { term: Some(term), ..Default::default() }).0,
                Profile::TrueColor,
                "{term}"
            );
        }
        for program in ["ghostty", "kitty", "WezTerm", "cmux"] {
            assert_eq!(
                color_profile(ColorEnv {
                    program: Some(program),
                    term: Some("xterm-256color"),
                    ..Default::default()
                })
                .0,
                Profile::TrueColor,
                "{program}"
            );
        }
    }

    #[test]
    fn apple_terminal_rgb_depends_on_its_build_not_the_host_os() {
        for (version, expected) in [
            (None, Profile::Ansi256),
            (Some(""), Profile::Ansi256),
            (Some("unknown"), Profile::Ansi256),
            (Some("2.15"), Profile::Ansi256),
            (Some("464"), Profile::Ansi256),
            (Some("465"), Profile::TrueColor),
            (Some("470.2"), Profile::TrueColor),
            (Some("488"), Profile::TrueColor),
        ] {
            assert_eq!(
                color_profile(ColorEnv {
                    program: Some("Apple_Terminal"),
                    version,
                    term: Some("xterm-256color"),
                    ..Default::default()
                })
                .0,
                expected,
                "{version:?}"
            );
        }
        for (version, expected) in [("2.9", Profile::Ansi256), ("3.6.11", Profile::TrueColor)] {
            assert_eq!(
                color_profile(ColorEnv {
                    program: Some("iTerm.app"),
                    version: Some(version),
                    term: Some("xterm-256color"),
                    ..Default::default()
                })
                .0,
                expected
            );
        }
    }

    #[test]
    fn outer_terminal_names_do_not_upgrade_multiplexers_or_basic_terminals() {
        for (term, multiplexed, expected) in [
            ("screen-256color", false, Profile::Ansi256),
            ("tmux-256color", false, Profile::Ansi256),
            ("xterm-256color", true, Profile::Ansi256),
            ("xterm-kitty", true, Profile::Ansi16),
            ("dumb", false, Profile::Mono),
            ("linux", false, Profile::Ansi8),
        ] {
            assert_eq!(
                color_profile(ColorEnv {
                    term: Some(term),
                    program: Some("ghostty"),
                    multiplexed,
                    ..Default::default()
                })
                .0,
                expected,
                "{term}"
            );
        }
        assert_eq!(
            color_profile(ColorEnv {
                term: Some("xterm-256color"),
                program: Some("tmux"),
                version: Some("488"),
                ..Default::default()
            })
            .0,
            Profile::Ansi256
        );
    }

    #[test]
    fn explicit_choices_and_colorterm_keep_their_precedence() {
        let rgb = || ColorEnv {
            program: Some("ghostty"),
            term: Some("xterm-ghostty"),
            colorterm: Some("truecolor"),
            ..Default::default()
        };
        assert_eq!(
            color_profile(ColorEnv { no_color: true, forced: Some("truecolor"), ..rgb() }),
            (Profile::Mono, "NO_COLOR")
        );
        for (forced, expected) in [
            ("never", Profile::Mono),
            ("mono", Profile::Mono),
            ("8", Profile::Ansi8),
            ("16", Profile::Ansi16),
            ("256", Profile::Ansi256),
            ("24bit", Profile::TrueColor),
            ("truecolor", Profile::TrueColor),
        ] {
            assert_eq!(
                color_profile(ColorEnv { forced: Some(forced), ..rgb() }),
                (expected, "MESIMON_COLOR / --color")
            );
        }
        assert_eq!(
            color_profile(ColorEnv { forced: Some("auto"), ..rgb() }),
            (Profile::TrueColor, "COLORTERM")
        );
        assert_eq!(
            color_profile(ColorEnv {
                term: Some("tmux-256color"),
                multiplexed: true,
                colorterm: Some("24bit"),
                ..Default::default()
            }),
            (Profile::TrueColor, "COLORTERM")
        );
    }

    #[test]
    fn generic_term_names_do_not_promise_rgb_and_doctor_explains_the_choice() {
        for (term, expected) in [("xterm-256color", Profile::Ansi256), ("xterm", Profile::Ansi16)] {
            let (profile, reason) = color_profile(ColorEnv {
                term: Some(term),
                program: Some("unknown"),
                ..Default::default()
            });
            assert_eq!(profile, expected);
            let words = color_words(profile, reason);
            assert!(words.is_ascii() && words.contains(reason));
            assert!(!words.contains("24-bit"));
        }
    }

    /// Every flavor name pins, and so do the two old aliases.
    #[test]
    fn the_env_var_names_every_flavor() {
        for f in Flavor::ALL {
            assert_eq!(Flavor::from_name(f.name()), Some(f));
        }
        assert_eq!(Flavor::from_name("dark"), Some(Flavor::Graphite));
        assert_eq!(Flavor::from_name("light"), Some(Flavor::Chalk));
    }

    /// T-953: a ground handed over by a reload sends no query; without one
    /// the query is asked. The handed word is a ground's own and nothing else.
    #[test]
    fn only_a_reload_asks_the_terminal_nothing() {
        let asked = std::cell::Cell::new(0);
        let query = || {
            asked.set(asked.get() + 1);
            Some((Ground::Dark, Color::Rgb(12, 24, 36)))
        };
        // Mono never asks either way; the test is about the colour roads.
        if profile_from_env() == Profile::Mono {
            return;
        }
        let white = Some(Color::Rgb(255, 255, 255));
        let known = detect_with(Known::Reload(Ground::Light, white), query);
        assert_eq!(known.ground, Ground::Light);
        assert_eq!(known.background, white);
        assert_eq!(asked.get(), 0, "a reload asked the terminal");
        let fresh = detect_with(Known::Nothing, query);
        assert_eq!(fresh.ground, Ground::Dark);
        assert_eq!(fresh.background, Some(Color::Rgb(12, 24, 36)));
        assert_eq!(asked.get(), 1, "a fresh start did not ask");
        // The OS picks the theme; the ground under it is still the terminal's.
        let os = detect_with(Known::Os(Ground::Light), query);
        assert_eq!(os.ground, Ground::Light);
        assert_eq!(os.background, Some(Color::Rgb(12, 24, 36)));
        assert_eq!(asked.get(), 2);
        for bg in [white, Some(Color::Rgb(1, 2, 3)), None] {
            assert_eq!(background_from_word(&background_word(bg)), bg);
        }
        assert_eq!(background_from_word("+12345"), None);
        for g in [Ground::Dark, Ground::Light] {
            assert_eq!(ground_from_word(g.word()), Some(g));
        }
        assert_eq!(ground_from_word(""), None);
        assert_eq!(ground_from_word("Dark"), None);
    }

    /// The pty tests' child: the startup colour query on the terminal it was
    /// born on, then the readers `DETECT_PTY_CHILD` names, the real ones,
    /// sharing one filter as `lib.rs::run` has them.
    #[test]
    #[ignore = "run by the tests below, inside their pty"]
    fn pty_child() {
        use crate::app::{tests::board_three_columns, App, Mode};
        use crate::loader::{Behind, End, Inks, Loader, Mode as Show};
        use crate::osc::{Feed, ReplySwallow};
        use ratatui::crossterm::event::{self, Event};
        use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
        let Ok(reader) = std::env::var("DETECT_PTY_CHILD") else { return };
        let palette = query_palette();
        if reader == "query" {
            return print!("palette {palette:?}\r\n");
        }
        enable_raw_mode().expect("raw mode");
        print!("asked {palette:?}, reading\r\n");
        let mut swallow = ReplySwallow::default();
        let keys = |swallow: &mut ReplySwallow| loop {
            assert!(event::poll(Duration::from_secs(20)).expect("poll"), "no more keys");
            let Event::Key(key) = event::read().expect("read") else { continue };
            if let Feed::Pass(keys) = swallow.feed(key.code, key.modifiers) {
                return keys;
            }
        };
        if reader == "keys" {
            print!("passed {:?}\r\n", keys(&mut swallow));
            return disable_raw_mode().expect("cooked mode");
        }
        let theme = crate::theme::Theme::new(Flavor::Graphite, Profile::TrueColor);
        let term = ratatui::Terminal::new(crate::quiet::Quiet::new(std::io::stdout())).unwrap();
        crate::loader::step(crate::loader::Step::Dial);
        let show =
            Loader::start(term, Inks::of(&theme), Show::Open, Behind::Ground, swallow, || {
                print!("given back\r\n")
            });
        print!("loader up\r\n");
        // The test's word that the opener went in, not a guess at when.
        let read = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("go");
        while !read.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (mut term, _, mut swallow) = show.finish(End::Ready).unwrap();
        print!("handed over\r\n");
        let said = match reader.as_str() {
            "home" => format!("{:?}", crate::home::ask(&mut term, &theme, &mut swallow)),
            "intro" => {
                let ask = crate::intro::animate_asked(Some("en".as_ref()));
                format!("{:?}", crate::intro::before_board(&mut term, &theme, ask, &mut swallow))
            }
            _ => {
                let mut board = board_three_columns();
                board.register_tag(1, "BUG").expect("registered");
                board.register_tag(10, "LATER").expect("registered");
                let (mut app, sent) = App::for_test_logged(board, theme, false);
                (app.cursor_col, app.cursor_row) = (0, Some(0));
                app.reply_swallow = swallow;
                // The real key is `1`: the last thing sent, and one tag.
                while !matches!(app.mode, Mode::Input { .. })
                    && !sent.borrow().iter().any(|c| c.contains("SetTag"))
                {
                    let Event::Key(key) = event::read().expect("read") else { continue };
                    app.on_key(key.code, key.modifiers).unwrap();
                }
                while event::poll(Duration::from_millis(100)).expect("poll") {
                    if let Event::Key(key) = event::read().expect("read") {
                        app.on_key(key.code, key.modifiers).unwrap();
                    }
                }
                let sent = sent.borrow();
                let tags: Vec<_> = sent.iter().filter(|c| c.contains("SetTag")).collect();
                format!("{} typing {}", tags.len(), matches!(app.mode, Mode::Input { .. }))
            }
        };
        print!("the reader said {said}.\r\n");
        disable_raw_mode().expect("cooked mode");
    }

    /// [`pty_child`] on a pty of its own, under a `HOME` of its own.
    struct Pty {
        child: std::process::Child,
        master: std::fs::File,
        out: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        home: std::path::PathBuf,
    }

    const ASKED: &str = "\x1b]10;?\x07\x1b]11;?\x07\x1b[c";
    const LATE: &str = "\x1b]10;rgb:dcaa/dcab/dcaa\x07\x1b]11;rgb:53ec/53ec/53ec\x07\x1b[?62;4c";

    impl Pty {
        fn start(reader: &str) -> Pty {
            use std::io::Read;
            use std::os::fd::{FromRawFd, OwnedFd};
            use std::os::unix::process::CommandExt;
            let (mut m, mut s) = (0, 0);
            let (name, termp) = (std::ptr::null_mut(), std::ptr::null_mut());
            let mut size = libc::winsize { ws_row: 40, ws_col: 120, ws_xpixel: 0, ws_ypixel: 0 };
            // openpty takes *mut winsize on Darwin and *const winsize on Linux.
            let winp = std::ptr::from_mut(&mut size);
            // macOS lets its kernel's "open it again" (`EREDRIVEOPEN`, -6) out
            // of an open that meets the tty's last session still ending.
            while unsafe { libc::openpty(&mut m, &mut s, name, termp, winp) } != 0 {
                let error = std::io::Error::last_os_error();
                assert_eq!(error.raw_os_error(), Some(-6), "openpty: {error}");
                std::thread::sleep(Duration::from_millis(5));
            }
            let master = unsafe { std::fs::File::from_raw_fd(m) };
            let slave = unsafe { OwnedFd::from_raw_fd(s) };
            let tty = || std::process::Stdio::from(slave.try_clone().expect("slave"));
            let home = std::env::temp_dir().join(format!("msmn-pty-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&home).unwrap();
            let exe = mesimon_core::exe::current_exe().expect("exe");
            let mut cmd = std::process::Command::new(exe);
            cmd.args(["--exact", "detect::tests::pty_child", "--ignored", "--nocapture"])
                .env("DETECT_PTY_CHILD", reader)
                .env("HOME", &home)
                .env("TERM", "xterm-256color")
                .env_remove("TMUX")
                .stdin(tty())
                .stdout(tty())
                .stderr(tty());
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn().expect("spawn the child");
            let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let (mut reader, sink) = (master.try_clone().expect("master"), out.clone());
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                while let Ok(n @ 1..) = reader.read(&mut buf) {
                    sink.lock().expect("out").extend_from_slice(&buf[..n]);
                }
            });
            let pty = Pty { child, master, out, home };
            pty.shows(ASKED);
            pty
        }

        fn text(&self) -> String {
            String::from_utf8_lossy(&self.out.lock().expect("out")).into_owned()
        }

        fn shows(&self, what: &str) {
            let until = std::time::Instant::now() + Duration::from_secs(30);
            while !self.text().contains(what) {
                assert!(std::time::Instant::now() < until, "no {what:?} in {:?}", self.text());
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn write(&mut self, bytes: &str) {
            use std::io::Write;
            self.master.write_all(bytes.as_bytes()).expect("write");
        }

        /// The query's budget passes; the late reply's first `split` bytes
        /// reach the loader, and the rest is what is returned.
        fn split_in_the_loader(reader: &str, split: usize) -> (Pty, &'static str) {
            let mut pty = Pty::start(reader);
            pty.shows("asked None, reading");
            pty.shows("loader up");
            pty.write(&LATE[..split]);
            std::thread::sleep(Duration::from_millis(250));
            (pty, &LATE[split..])
        }

        fn hand_over(&mut self) {
            std::fs::write(self.home.join("go"), "").unwrap();
            self.shows("handed over");
        }
    }

    impl Drop for Pty {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    /// T-953: the colour query at startup misses its 150 ms budget, and the
    /// terminal's answer — `OSC 10` first, then `OSC 11`, then `DA1`, as
    /// iTerm2 gives it — lands in the key stream afterwards. Not one of its
    /// bytes is a key: the `z` typed after it is the only thing that passes.
    #[test]
    fn a_colour_reply_after_the_budget_is_never_keys() {
        let mut pty = Pty::start("keys");
        // The child gave up on its own: the answer comes after its budget.
        pty.shows("asked None, reading");
        pty.write(LATE);
        std::thread::sleep(Duration::from_millis(200));
        pty.write("z");
        pty.shows("passed [(Char('z'), KeyModifiers(0x0))]");
    }

    /// A late reply the loader began to read and the next screen ends
    /// (T-2181): cut after the opener, inside the number, and inside the
    /// colour. The board tagged a ticket and opened a rename; the real `1`
    /// straight after it is its one tag.
    #[test]
    fn a_reply_split_between_the_loader_and_the_board_is_never_keys() {
        for split in [2, 3, 12] {
            let (mut pty, rest) = Pty::split_in_the_loader("board", split);
            pty.hand_over();
            pty.write(&format!("{rest}1"));
            pty.shows("the reader said ");
            let text = pty.text();
            assert!(text.contains("the reader said 1 typing false."), "split {split}: {text:?}");
        }
    }

    /// The same into the opening, which any key skips and a second one ends,
    /// and the home folder's question, where the first real keys choose.
    #[test]
    fn a_reply_split_before_the_opening_or_the_home_question_is_never_keys() {
        let (mut pty, rest) = Pty::split_in_the_loader("intro", 2);
        pty.hand_over();
        pty.write(rest);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!pty.text().contains("the reader said"), "a colour reply ended the opening");
        let marker = pty.home.join(".local/state/mesimon/welcomed");
        assert!(!marker.exists(), "a colour reply skipped the opening");
        pty.write("\x03");
        pty.shows("the reader said Ok(())");

        let (mut pty, rest) = Pty::split_in_the_loader("home", 2);
        pty.hand_over();
        pty.write(&format!("{rest}j\r"));
        pty.shows("the reader said Ok(true)");
    }

    /// Ctrl+C leaves the loader wherever a late reply stopped: none, a held
    /// opener, a half-read colour, a whole one.
    #[test]
    fn ctrl_c_leaves_the_loader_through_a_late_reply() {
        for split in [0, 2, 12, LATE.len()] {
            let (mut pty, _) = Pty::split_in_the_loader("board", split);
            pty.write("\x03");
            pty.shows("given back");
            assert_eq!(pty.child.wait().unwrap().code(), Some(130), "split {split}");
        }
    }

    /// A terminal that says its background and not its foreground is still
    /// known by its background; one that says neither is not.
    #[test]
    fn a_background_without_a_foreground_is_kept() {
        for (reply, palette) in [
            ("\x1b]11;rgb:ffff/ffff/ffff\x07", "palette Some((Light, Rgb(255, 255, 255)))"),
            ("\x1b]11;rgb:1000/1000/1000\x07", "palette Some((Dark, Rgb(15, 15, 15)))"),
            ("", "palette None"),
        ] {
            let mut pty = Pty::start("query");
            pty.write(&format!("{reply}\x1b[?62;4c"));
            pty.shows(&format!("{ASKED}\x1b]11;?\x07\x1b[c"));
            pty.write(&format!("{reply}\x1b[?62;4c"));
            pty.shows(palette);
        }
    }
}
