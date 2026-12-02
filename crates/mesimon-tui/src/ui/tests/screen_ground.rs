use super::*;
use crate::prefs::AgentScreen;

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
