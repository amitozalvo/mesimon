use super::*;
use crate::prefs::AgentScreen;

#[test]
fn blue_ticket_paints_to_the_preview_edges() {
    let (mut app, path) = app_live("blue-preview-edges", false);
    app.theme = Theme::new(Flavor::Blue, Profile::TrueColor);
    app.seed_pref(|p| p.screen.style = AgentScreen::Shoreline);
    let frame = cells(&app, 189, 60);
    let rows = lines_of(&frame);
    let row = |word: &str| rows.iter().position(|s| s.contains(word)).unwrap() as u16;
    let page = app.theme.selected_bg.unwrap();
    let preview = app.theme.bg.unwrap();
    let pane = app.live_rect.get().unwrap();
    let last = 152; // final preview column in the owner's 189-column frame
    assert_eq!(pane.right(), last + 2);

    let title = " TICKET (T-3) - Fix OSC-11 detection";
    assert!(rows[0].starts_with(&format!("{title} mesimon")), "{}", rows[0]);
    for x in 0..=title.width() as u16 {
        assert_eq!(frame[(x, 0)].bg, page);
    }
    assert_eq!(frame[(title.width() as u16 + 1, 0)].bg, preview);
    let heading = row("SESSIONS");
    let selected = row("✻ claude");
    for x in last..=last + 3 {
        assert_eq!(frame[(x, selected)].bg, preview, "selected rail x={x}");
    }
    assert_eq!(frame[(last + 1, heading)].bg, page);

    let prompt = row("Go on; measure");
    assert_eq!(frame[(0, prompt)].bg, preview);
    assert_eq!(frame[(1, prompt)].symbol(), "❯");
    for x in 1..=last {
        assert_eq!(frame[(x, prompt)].bg, page, "person row x={x}");
    }
    assert_eq!(frame[(last, row("Research is mostly done"))].bg, preview);
    for x in 0..=last {
        assert_eq!(frame[(x, pane.y)].bg, preview, "seam x={x}");
    }
    for y in pane.y + 1..pane.bottom() {
        let fill = frame[(last - 1, y)].bg;
        assert_ne!(fill, preview);
        assert_eq!(frame[(last, y)].bg, fill, "last full tmux cell y={y}");
        assert_eq!(frame[(last + 1, y)].fg, fill, "Shoreline over the frame y={y}");
        assert_eq!(frame[(last + 1, y)].bg, page);
        assert_eq!(frame[(last + 2, y)].bg, page);
        assert_ne!(frame[(0, y)].bg, preview, "terminal margin y={y}");
    }
    for style in [AgentScreen::None, AgentScreen::Horizon] {
        app.seed_pref(|p| p.screen.style = style);
        let frame = cells(&app, 189, 60);
        let pane = app.live_rect.get().unwrap();
        assert_eq!(pane.right(), last + 1);
        for y in pane.y..pane.bottom() {
            assert_eq!(frame[(last + 1, y)].bg, page, "{style:?} y={y}");
        }
        assert_eq!(frame[(last, pane.bottom() - 1)].bg, frame[(last - 1, pane.bottom() - 1)].bg);
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn multiline_empty_seat_keeps_the_preview_ground_on_each_line() {
    let mut app = app_graphite(fixture(false));
    let ticket = ulid_n(2);
    app.screen = Screen::Ticket { ticket, rail_idx: 0 };
    ask_field_on(&mut app, ticket, "first line\nsecond line", true, false);
    let frame = cells(&app, 120, 30);
    let rows = lines_of(&frame);
    let y = rows.iter().position(|s| s.contains("first line")).unwrap();
    assert!(rows[y + 1].contains("second line"));
    let last = 120 - super::super::ticket::rail_w(120, app.prefs.shin_detail) - 3;
    for x in 0..=last {
        for line in y..=y + 1 {
            assert_eq!(Some(frame[(x, line as u16)].bg), app.theme.bg, "{x},{line}");
        }
    }
}

/// Colours and tide cells are part of these goldens. A text-only picture
/// cannot distinguish Horizon from a blank row drawn on the page's ground.
#[test]
fn golden_agent_screen_reach_five() {
    let (mut app, path) = app_live("screen-ground", false);
    let rgb = |c| match c {
        Color::Rgb(r, g, b) => format!("{r:02x}{g:02x}{b:02x}"),
        other => panic!("expected true colour, got {other:?}"),
    };
    for style in [AgentScreen::Shoreline, AgentScreen::Horizon] {
        app.seed_pref(|p| {
            p.screen.style = style;
            p.screen.reach = 5;
        });
        let mut rows = Vec::new();
        for flavor in [Flavor::Graphite, Flavor::Chalk, Flavor::Void] {
            app.theme = Theme::new(flavor, Profile::TrueColor);
            let buf = cells(&app, 120, 30);
            let rect = app.live_rect.get().unwrap();
            let edge = rect.right() - 1;
            let glyphs: String =
                (rect.x..rect.right()).map(|x| buf[(x, rect.y)].symbol()).collect();
            rows.push(format!("{}   seam |{}|", flavor.name(), glyphs));
            rows.push(
                "row  left      5 from edge   last fill   edge (glyph, ink, background)".into(),
            );
            let last = edge - u16::from(style == AgentScreen::Shoreline);
            for y in rect.y + 1..rect.bottom() {
                let side = &buf[(edge, y)];
                rows.push(format!(
                    "{:>3}  {}    {}        {}      |{}| {} {}",
                    y,
                    rgb(buf[(rect.x, y)].bg),
                    rgb(buf[(last - 5, y)].bg),
                    rgb(buf[(last, y)].bg),
                    side.symbol(),
                    if side.symbol() == " " { "      ".into() } else { rgb(side.fg) },
                    rgb(side.bg)
                ));
            }
        }
        golden(&format!("ticket_{}_reach5", style.key()), &rows);
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn the_terminal_profiles_keep_the_seam_and_own_only_their_cells() {
    let (mut app, path) = app_live("screen-profiles", false);
    for profile in
        [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
    {
        app.theme = Theme::new(Flavor::Graphite, profile);
        app.seed_pref(|p| p.screen.style = AgentScreen::None);
        let old = cells(&app, 120, 30);
        let before = app.live_rect.get().unwrap();
        for style in [AgentScreen::Horizon, AgentScreen::Shoreline] {
            app.seed_pref(|p| {
                p.screen.style = style;
                p.screen.reach = 5;
                p.screen.depth = 50;
            });
            let buf = cells(&app, 120, 30);
            let rect = app.live_rect.get().unwrap();
            assert_eq!(rect.y + 1, before.y);
            assert_eq!(rect.bottom(), before.bottom());
            for x in 0..120 {
                assert_eq!(buf[(x, 29)], old[(x, 29)], "footer {profile:?} {x}");
            }
            for y in rect.y..rect.bottom() {
                for x in rect.right()..120 {
                    assert_eq!(buf[(x, y)], old[(x, y)], "rail {profile:?} {x},{y}");
                }
            }
            let page = app.theme.bg.unwrap_or(Color::Reset);
            match profile {
                Profile::TrueColor => {
                    assert_ne!(buf[(0, rect.bottom() - 1)].bg, page);
                }
                Profile::Ansi256 => {
                    let end = rect.right() - u16::from(style == AgentScreen::Shoreline);
                    for y in rect.y + 1..rect.bottom() {
                        for x in 0..end {
                            assert_eq!(buf[(x, y)].bg, Color::Indexed(233));
                        }
                    }
                    if style == AgentScreen::Shoreline {
                        assert_eq!(buf[(end, rect.y + 1)].fg, Color::Indexed(233));
                    }
                }
                _ => {
                    for x in 0..rect.right() {
                        assert_eq!(buf[(x, rect.y)].symbol(), " ");
                    }
                    for y in before.y..before.bottom() {
                        for x in 0..rect.right() {
                            assert_eq!(buf[(x, y)], old[(x, y)], "{profile:?} {x},{y}");
                        }
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn unreadable_live_ink_uses_the_theme_base_and_authored_backgrounds_survive() {
    let (mut app, path) = app_live("screen-contrast", false);
    app.seed_pref(|p| p.screen.reach = 5);
    for flavor in Flavor::ALL {
        app.theme = Theme::new(flavor, Profile::TrueColor);
        let page = app.theme.bg.unwrap();
        let (r, g, b) = crate::live::fixed_rgb(page).unwrap();
        // Each line a real non-fade status row. Even a run on the exact page
        // colour is the agent's own surface and must retain its foreground.
        let raw=format!("────────────────────────\n❯ \n────────────────────────\n\x1b[38;2;{r};{g};{b}mplain \x1b[48;2;{r};{g};{b}mauthored\x1b[0m");
        app.live = Some(crate::live::Live::fixed(
            uuid_n(31),
            crate::live::Shot { rows: crate::live::parse(&raw), cols: 80, cursor: Some((2, 1)) },
        ));
        let frame = cells(&app, 120, 30);
        let y =
            lines_of(&frame).iter().position(|row| row.contains("plain authored")).unwrap() as u16;
        let cell = &frame[(1, y)];
        let contrast = crate::live::contrast(
            crate::live::fixed_rgb(cell.fg).unwrap(),
            crate::live::fixed_rgb(cell.bg).unwrap(),
        );
        assert!(contrast >= 1.5, "{flavor:?}: {contrast}");
        let authored = &frame[(7, y)];
        assert_eq!((authored.fg, authored.bg), (page, page), "{flavor:?}");
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn the_editor_above_a_dialog_stays_inside_the_agent_screen() {
    let (mut app, path) = app_live("dialog-on-screen", true);
    let mut shot = live_shot(true);
    let top = shot.rows.iter().position(|r| r.text.starts_with('╭')).unwrap();
    shot.rows.drain(..top);
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    ask_field(&mut app, "first line\nsecond line", false);
    for style in [AgentScreen::Shoreline, AgentScreen::Horizon] {
        app.seed_pref(|p| p.screen.style = style);
        for height in [20, 30] {
            let buf = cells(&app, 120, height);
            let rows = lines_of(&buf);
            let surface = app.live_rect.get().unwrap();
            let first = rows.iter().position(|r| r.contains("first line")).expect("typed words");
            assert!(first > usize::from(surface.y), "{style:?} {height}: {rows:#?}");
            assert!(rows[first + 1].contains("second line"));
            assert!(rows[first + 2].contains("now  shift+tab"));
            assert!(rows.iter().any(|r| r.contains("3. No,")), "last option stays visible");
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// The walk-agy screen, with an unsubmitted draft so that the disabled key
/// and its explanation both sit directly on the terminal ground.
fn check_ground_contrast(flavor: Flavor) {
    use crate::live::{contrast, fixed_rgb, Live, Shot};

    let thought = "Checking the proof before running the layout tests.";
    let (mut app, path) = agy_thinking_page(flavor.name(), thought);
    app.theme = Theme::new(flavor, Profile::TrueColor);
    let rule = "─".repeat(78);
    // An agent's own status row can cross the 1.5:1 fallback on the page
    // and miss it on the ground. Exercise both sides on every palette.
    let shades: String = (0..=255).step_by(4).map(|v| format!("\x1b[38;2;{v};{v};{v}mx")).collect();
    let raw = format!(
        "{thought}\n\n• Read(proof.md)\n• Bash(cargo test)\n⣿ Running command... 2s\n{rule}\n> unfinished\n{rule}\n{shades}"
    );
    app.live = Some(Live::fixed(
        uuid_n(31),
        Shot { rows: crate::live::parse(&raw), cols: 78, cursor: Some((12, 6)) },
    ));
    let page = app.theme.bg.unwrap();
    let base = app.theme.rest.base;
    let ratio = |fg, bg| contrast(fixed_rgb(fg).unwrap(), fixed_rgb(bg).unwrap());
    let find = |frame: &ratatui::buffer::Buffer, word: &str| {
        let lines = lines_of(frame);
        let (y, row) = lines
            .iter()
            .enumerate()
            .find(|(_, row)| row.contains(word))
            .unwrap_or_else(|| panic!("missing {word} on {flavor:?}: {lines:#?}"));
        let x = row[..row.find(word).unwrap()].chars().count();
        frame[(x as u16, y as u16)].clone()
    };
    app.seed_pref(|p| p.screen.style = AgentScreen::None);
    let none = cells(&app, 120, 30);
    for style in [AgentScreen::Horizon, AgentScreen::Shoreline] {
        for reach in [0, 5] {
            app.seed_pref(|p| {
                p.screen.style = style;
                p.screen.reach = reach;
                p.screen.depth = 100;
            });
            let frame = cells(&app, 120, 30);
            let status = |buf: &ratatui::buffer::Buffer| {
                lines_of(buf).iter().position(|r| r.starts_with(" xxxxx")).expect("agent greys")
                    as u16
            };
            let (before_y, after_y) = (status(&none), status(&frame));
            for x in 1..=64 {
                let old = &none[(x, before_y)];
                let new = &frame[(x, after_y)];
                let target = ratio(old.fg, page).min(ratio(base, new.bg));
                if ratio(new.fg, new.bg) < target {
                    // A tinted body's contrast can fall between two neutral RGB steps.
                    // Only the closest neutral under the cap is admissible here.
                    let (r, g, b) = fixed_rgb(new.fg).unwrap();
                    assert_eq!((r, g), (g, b), "{flavor:?} {style:?} agent grey {x}");
                    let next = if matches!(flavor.ground(), crate::theme::Ground::Light) {
                        r.checked_sub(1)
                    } else {
                        r.checked_add(1)
                    }
                    .unwrap();
                    assert!(
                        ratio(Color::Rgb(next, next, next), new.bg) > ratio(base, new.bg),
                        "{flavor:?} {style:?} agent grey {x} could improve"
                    );
                }
            }
            for word in [
                "Read(proof.md)",
                "Bash(cargo test)",
                "Running command",
                "shift+enter ",
                "held ∙",
                "----",
            ] {
                let old = find(&none, word);
                let new = find(&frame, word);
                let target = ratio(old.fg, old.bg).min(ratio(base, new.bg));
                let actual = ratio(new.fg, new.bg);
                assert!(
                    actual >= target,
                    "{flavor:?} {style:?} reach {reach} {word}: {actual:.4} < {target:.4}"
                );
                if word == "Running command" {
                    assert_eq!(new.fg, base, "{flavor:?}: the body ink stays itself");
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

macro_rules! theme_contrast {
    ($($name:ident: $flavor:ident),+ $(,)?) => {
        $(#[test]
        fn $name() { check_ground_contrast(Flavor::$flavor); })+
    };
}

theme_contrast! {
    contrast_chalk: Chalk, contrast_solarized: Solarized, contrast_latte: Latte,
    contrast_gruvbox_light: GruvboxLight, contrast_graphite: Graphite, contrast_void: Void,
    contrast_blue: Blue, contrast_amber: Amber, contrast_green: Green, contrast_nord: Nord,
    contrast_mocha: Mocha, contrast_tokyo: Tokyo, contrast_rose: Rose, contrast_gruvbox: Gruvbox,
    contrast_ice: Ice,
}

#[test]
fn the_ground_keeps_queued_and_multiline_editor_inks_readable() {
    use crate::live::{contrast, fixed_rgb};

    let (mut app, path) = app_live("ground-queued", false);
    app.theme = Theme::new(Flavor::Chalk, Profile::TrueColor);
    app.rich_keys = true;
    app.pending = vec![queued_words(3, &["T-3"], "queued words")];
    let page = app.theme.bg.unwrap();
    let base = app.theme.rest.base;
    let ratio = |fg, bg| contrast(fixed_rgb(fg).unwrap(), fixed_rgb(bg).unwrap());
    for editor in [false, true] {
        if editor {
            ask_field_on(&mut app, ulid_n(3), "typed words\nsecond line", true, false);
        }
        app.seed_pref(|p| p.screen.style = AgentScreen::None);
        let none = cells(&app, 120, 30);
        app.seed_pref(|p| {
            p.screen.style = AgentScreen::Shoreline;
            p.screen.reach = 5;
        });
        let styled = cells(&app, 120, 30);
        let rows = lines_of(&styled);
        let words: &[&str] = if editor {
            &["typed words", "second line", "queued", "shift+tab"]
        } else {
            &["❯  queued words", "queued words", "after its turn", "^y send now"]
        };
        for &word in words {
            let (y, row) = rows
                .iter()
                .enumerate()
                .find(|(_, row)| row.contains(word))
                .unwrap_or_else(|| panic!("{word}: {rows:#?}"));
            let x = row[..row.find(word).unwrap()].chars().count() as u16;
            let old = &none[(x, y as u16)];
            let new = &styled[(x, y as u16)];
            assert_eq!(old.symbol(), new.symbol());
            assert!(
                ratio(new.fg, new.bg) >= ratio(old.fg, page).min(ratio(base, new.bg)),
                "{word}"
            );
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn page_contrast_when_the_seam_clips_a_fade_row() {
    use crate::live::{contrast, fixed_rgb, Live, Shot};
    let (mut app, path) = app_live("ground-short", false);
    app.theme = Theme::new(Flavor::Chalk, Profile::TrueColor);
    let rule = "─".repeat(78);
    let raw = format!(
        "oldest\nolder\nthird\nsecond\nnewest\n{rule}\n❯ \n{rule}\n{}",
        (0..12).map(|i| format!("status {i}")).collect::<Vec<_>>().join("\n")
    );
    app.live = Some(Live::fixed(
        uuid_n(31),
        Shot { rows: crate::live::parse(&raw), cols: 80, cursor: Some((2, 6)) },
    ));
    let page = app.theme.bg.unwrap();
    let ratio = |fg, bg| contrast(fixed_rgb(fg).unwrap(), fixed_rgb(bg).unwrap());
    // At this height "second" fits in both fades, but None fits one more
    // preceding row. Comparing the same ordinal would accept 3.09 vs 5.02.
    let cell = |app: &App| {
        let buf = cells(app, 120, 25);
        let y = lines_of(&buf).iter().position(|r| r.trim_start().starts_with("second")).unwrap();
        buf[(1, y as u16)].clone()
    };
    app.seed_pref(|p| p.screen.style = AgentScreen::None);
    let old = cell(&app);
    app.seed_pref(|p| p.screen.style = AgentScreen::Horizon);
    let new = cell(&app);
    let target = ratio(old.fg, page).min(ratio(app.theme.rest.base, new.bg));
    assert!(ratio(new.fg, new.bg) >= target);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn authored_dim_text_meets_the_local_target_across_the_edge_ramp() {
    use crate::live::{contrast, fixed_rgb, Live, Shot};

    let (mut app, path) = app_live("ground-authored", false);
    let rule = "─".repeat(85);
    let raw = format!("{rule}\n❯ \n{rule}\n\x1b[38;5;244m{}\x1b[0m", "x".repeat(85));
    app.live = Some(Live::fixed(
        uuid_n(31),
        Shot { rows: crate::live::parse(&raw), cols: 85, cursor: Some((2, 1)) },
    ));
    for profile in [Profile::TrueColor, Profile::Ansi256] {
        app.theme = Theme::new(Flavor::Solarized, profile);
        app.seed_pref(|p| p.screen.style = AgentScreen::None);
        let none = cells(&app, 120, 30);
        app.seed_pref(|p| {
            p.screen.style = AgentScreen::Shoreline;
            p.screen.reach = 5;
        });
        let frame = cells(&app, 120, 30);
        let y = lines_of(&frame).iter().position(|r| r.starts_with(" xxx")).unwrap() as u16;
        let rgb = |color| fixed_rgb(color).unwrap();
        for x in 1..=85 {
            let prev = &none[(x, y)];
            let new = &frame[(x, y)];
            assert_eq!((prev.symbol(), new.symbol()), ("x", "x"));
            let bg = rgb(new.bg);
            let cap = contrast(rgb(app.theme.rest.base), bg);
            let target = contrast(rgb(prev.fg), rgb(app.theme.bg.unwrap())).min(cap);
            let current = contrast(rgb(prev.fg), bg);
            if current >= target {
                assert_eq!(new.fg, prev.fg, "already readable {profile:?} x={x}");
            } else {
                assert!((target..=cap).contains(&contrast(rgb(new.fg), bg)), "{profile:?} x={x}");
            }
            if profile == Profile::Ansi256 {
                assert!(matches!(new.fg, Color::Indexed(_)));
            } else {
                let (r, g, b) = rgb(new.fg);
                assert!(r == g && g == b, "Solarized's body tint leaked into the agent's grey");
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn authored_red_green_and_neutral_keep_their_hues_on_light_grounds() {
    use crate::live::{fixed_rgb, Live, Shot};
    let (mut app, path) = app_live("ground-agent-hues", false);
    let rule = "─".repeat(78);
    let mut failures = Vec::new();
    for flavor in [Flavor::Solarized, Flavor::Chalk] {
        for profile in [Profile::TrueColor, Profile::Ansi256] {
            app.theme = Theme::new(flavor, profile);
            let colors = if profile == Profile::TrueColor {
                ["38;2;90;0;0", "38;2;0;75;0", "38;2;53;53;53"]
            } else {
                ["38;5;160", "38;5;34", "38;5;239"]
            };
            let [red, green, grey] = colors;
            let raw = format!(
                "{rule}\n❯ \n{rule}\n\x1b[{red}mERROR\x1b[{green}mADDED\x1b[{grey}mGREY\x1b[38;5;137mMIXED\x1b[0m"
            );
            app.live = Some(Live::fixed(
                uuid_n(31),
                Shot { rows: crate::live::parse(&raw), cols: 78, cursor: Some((2, 1)) },
            ));
            app.seed_pref(|p| {
                if profile == Profile::TrueColor {
                    p.screen.style = AgentScreen::Shoreline;
                    p.screen.depth = 70;
                    p.screen.reach = 3;
                } else {
                    p.screen.style = AgentScreen::Horizon;
                    p.screen.depth = 50;
                    p.screen.reach = 5;
                }
            });
            let frame = cells(&app, 120, 30);
            let y =
                lines_of(&frame).iter().position(|r| r.contains("ERRORADDEDGREY")).unwrap() as u16;
            if flavor == Flavor::Solarized && profile == Profile::Ansi256 {
                // Muted orange has no darker cube rung on its hue line.
                let mixed = &frame[(15, y)];
                assert_eq!(mixed.fg, Color::Indexed(137));
                let ratio =
                    |fg, bg| crate::live::contrast(fixed_rgb(fg).unwrap(), fixed_rgb(bg).unwrap());
                assert!(
                    ratio(mixed.fg, mixed.bg)
                        < ratio(mixed.fg, app.theme.bg.unwrap())
                            .min(ratio(app.theme.rest.base, mixed.bg))
                );
            }
            for (x, word) in [(1, "ERROR"), (6, "ADDED"), (11, "GREY")] {
                let ink = frame[(x, y)].fg;
                let (r, g, b) = fixed_rgb(ink).unwrap();
                if flavor == Flavor::Solarized && profile == Profile::Ansi256 {
                    match word {
                        "ERROR" => assert_eq!(ink, Color::Indexed(124)),
                        "ADDED" => assert_eq!(ink, Color::Indexed(28)),
                        _ => {}
                    }
                }
                let hue_kept = match word {
                    "ERROR" => r > g && g == b,
                    "ADDED" => g > r && r == b,
                    _ => r == g && g == b,
                };
                if !hue_kept || (profile == Profile::Ansi256 && !matches!(ink, Color::Indexed(_))) {
                    failures.push(format!("{flavor:?} {profile:?} {word}: {ink:?}"));
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Read the *displayed* colours, including the defaults SGR 39/49 select.
fn displayed_key_colours(cell: &ratatui::buffer::Cell, fg: Color, bg: Color) -> (Color, Color) {
    let resolve = |c, default| match c {
        Color::Reset => default,
        Color::Indexed(i) => crate::live::indexed_rgb(i),
        c => c,
    };
    let pair = (resolve(cell.fg, fg), resolve(cell.bg, bg));
    if cell.modifier.contains(Modifier::REVERSED) {
        (pair.1, pair.0)
    } else {
        pair
    }
}

/// The whole chip, including the padding on each side, is one style.
fn ticket_key_cell<'a>(
    frame: &'a ratatui::buffer::Buffer,
    key: &str,
    action: &str,
) -> &'a ratatui::buffer::Cell {
    let label = format!(" {key}  {action}");
    let (x, y) = lines_of(frame)
        .iter()
        .enumerate()
        .find_map(|(y, line)| {
            line.find(&label).map(|offset| (line[..offset].width() as u16, y as u16))
        })
        .unwrap_or_else(|| panic!("missing keycap {label}"));
    let cell = &frame[(x + 1, y)];
    for col in x..x + key.width() as u16 + 2 {
        assert_eq!(frame[(col, y)].style(), cell.style(), "{label} at {col},{y}");
    }
    cell
}

#[test]
fn closed_keycaps_match_the_footers_resolved_contrast() {
    use crate::live::{contrast, fixed_rgb, Live, Shot};
    let (mut enabled, path) = app_live("keycap-enabled", false);
    enabled.rich_keys = true;
    let (mut held, held_path) = app_live("keycap-held", false);
    held.rich_keys = true;
    let rule = "─".repeat(78);
    let draft = format!("{rule}\n❯ unfinished\n{rule}\n  ? for shortcuts");
    held.live = Some(Live::fixed(
        uuid_n(31),
        Shot { rows: crate::live::parse(&draft), cols: 78, cursor: Some((12, 1)) },
    ));
    let (mut trust, trust_path) = app_live_trust("keycap-trust");
    let black = Color::Rgb(0, 0, 0);
    let white = Color::Rgb(255, 255, 255);
    let ratio = |(fg, bg)| contrast(fixed_rgb(fg).unwrap(), fixed_rgb(bg).unwrap());
    for flavor in Flavor::ALL {
        for profile in
            [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
        {
            for style in [AgentScreen::Horizon, AgentScreen::Shoreline, AgentScreen::None] {
                let frames = [&mut enabled, &mut held, &mut trust].map(|app| {
                    app.theme = Theme::new(flavor, profile);
                    app.seed_pref(|p| p.screen.style = style);
                    cells(app, 120, 30)
                });
                let footer = lines_of(&frames[0]).pop().unwrap();
                let x = footer[..footer.find("shift+enter").expect("enabled footer key")].width();
                let footer = &frames[0][(x as u16, 29)];
                let cases = [
                    ("shift+enter", "ask agent"),
                    ("shift+enter", "held"),
                    ("w", "trust this folder"),
                ];
                for (frame, (key, action)) in frames.iter().zip(cases) {
                    let cell = ticket_key_cell(frame, key, action);
                    let context = format!("{flavor:?}/{profile:?} {style:?} {key} {action}");
                    for (term_fg, term_bg) in [(white, black), (black, white)] {
                        let reference = displayed_key_colours(footer, term_fg, term_bg);
                        let pair = displayed_key_colours(cell, term_fg, term_bg);
                        if profile == Profile::TrueColor && flavor == Flavor::Chalk {
                            // These colours were sampled from the owner's footer.
                            assert_eq!(
                                pair,
                                (Color::Rgb(27, 30, 35), Color::Rgb(231, 227, 218)),
                                "{context}"
                            );
                        }
                        if crate::live::fixed_rgb(footer.fg).is_some()
                            && crate::live::fixed_rgb(footer.bg).is_some()
                        {
                            assert_eq!(pair, reference, "{context}");
                        }
                        assert!(
                            ratio(pair) >= ratio(reference),
                            "{context}: {pair:?} vs footer {reference:?}"
                        );
                    }
                }
            }
        }
    }
    for path in [path, held_path, trust_path] {
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
