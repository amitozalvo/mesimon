use super::*;
use crate::prefs::AgentScreen;

#[test]
fn blue_ticket_paints_to_the_preview_edges() {
    let (mut app, path) = app_live("blue-preview-edges", false);
    app.theme = Theme::new(Flavor::Blue, Profile::TrueColor);
    app.seed_pref(|p| p.screen.style = AgentScreen::Shoreline);
    let background = Color::Rgb(39, 56, 73);
    let mut shot = live_shot(false);
    shot.bg = background;
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    let frame = cells(&app, 189, 60);
    let rows = lines_of(&frame);
    let row = |word: &str| rows.iter().position(|s| s.contains(word)).unwrap() as u16;
    let page = app.theme.selected_bg.unwrap();
    let preview = app.theme.bg.unwrap();
    let pane = app.live_rect.get().unwrap();
    let last = 152; // final preview column in the owner's 189-column frame
    assert_eq!(pane.right(), last + 2);

    let title = " TICKET (T-3) - Fix OSC-11 detection";
    let title_end = title.width() as u16;
    assert!(rows[0].starts_with(&format!("{title}  mesimon")), "{}", rows[0]);
    for x in 0..title_end {
        assert_eq!(frame[(x, 0)].bg, page);
    }
    let padding_and_first_letter = [title_end, title_end + 1, title_end + 2]
        .map(|x| (frame[(x, 0)].symbol(), frame[(x, 0)].bg));
    assert_eq!(padding_and_first_letter, [(" ", page), (" ", preview), ("m", preview)]);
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
        assert_eq!(fill, background);
        assert_eq!(frame[(last, y)].bg, fill, "last full tmux cell y={y}");
        assert_eq!(frame[(last + 1, y)].fg, fill, "Shoreline over the frame y={y}");
        assert_eq!(frame[(last + 1, y)].bg, page);
        assert_eq!(frame[(last + 2, y)].bg, page);
        assert_eq!(frame[(0, y)].bg, background, "terminal margin y={y}");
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
        Color::Reset => " reset".into(),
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
                    "{:>3}  {} {}  {}        {}      |{}| {} {}",
                    y,
                    buf[(rect.x, y)].symbol(),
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
        app.terminal_background = app.theme.bg;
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
                Profile::TrueColor | Profile::Ansi256 => {
                    let tide = style == AgentScreen::Shoreline;
                    let end = rect.right() - u16::from(tide);
                    for y in rect.y + 1..rect.bottom() {
                        for x in 0..end {
                            assert_eq!(buf[(x, y)].bg, Color::Reset);
                        }
                        if tide {
                            assert_eq!(buf[(end, y)].bg, Color::Reset);
                            assert_eq!(buf[(end, y)].fg, app.theme.selected_bg.unwrap_or(page));
                            assert!(buf[(end, y)].modifier.contains(Modifier::REVERSED));
                        }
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
fn pane_defaults_and_painted_spaces_survive_all_three_edges() {
    use crate::live::{Live, Shot};
    let (mut app, path) = app_live("pane-background", false);
    app.theme = Theme::new(Flavor::Chalk, Profile::TrueColor);
    let highlight = Color::Rgb(140, 40, 30);
    let fg = Color::Rgb(238, 238, 238);
    let marked = format!("\x1b[48;2;140;40;30mhighlight{}\n{}", " ".repeat(79), " ".repeat(88));
    let raw = format!("{marked}\n\x1b[49mpane default");
    for bg in [Color::Rgb(39, 56, 73), Color::Indexed(31), Color::Reset] {
        let shot = Shot { rows: crate::live::parse(&raw), cols: 88, fg, bg, cursor: None };
        app.live = Some(Live::fixed(uuid_n(31), shot));
        for style in [AgentScreen::None, AgentScreen::Horizon, AgentScreen::Shoreline] {
            app.seed_pref(|p| {
                p.screen.style = style;
                p.screen.depth = 70;
                p.screen.reach = 5;
            });
            let frame = cells(&app, 120, 30);
            let rows = lines_of(&frame);
            let row = |word: &str| rows.iter().position(|s| s.contains(word)).unwrap() as u16;
            let marked_y = row("highlight");
            let default_y = row("pane default");
            let rect = app.live_rect.get().unwrap();
            let last = rect.right() - if style == AgentScreen::Shoreline { 3 } else { 1 };
            assert_eq!(default_y, marked_y + 2, "{bg:?} {style:?}");
            assert_eq!(frame[(1, default_y)].fg, fg);
            for x in 1..=last {
                assert_eq!(frame[(x, default_y)].bg, bg, "{bg:?} {style:?} x={x}");
                assert_eq!(frame[(x, marked_y)].bg, highlight, "{style:?} x={x}");
                assert_eq!(frame[(x, marked_y + 1)].bg, highlight, "{style:?} x={x}");
            }
            assert_eq!(frame[(last, marked_y)].symbol(), " ");
            assert_eq!(frame[(last, default_y)].symbol(), " ");
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn shoreline_uses_input_paint_beside_a_wide_codex_message() {
    use crate::live::{Live, Shot};
    let (mut app, path) = app_live("codex-shoreline", false);
    app.seed_pref(|p| p.screen.style = AgentScreen::Shoreline);
    let message = Color::Rgb(40, 39, 55);
    let pane_bg = Color::Rgb(23, 25, 27);
    let text = format!("Codex message{}", " ".repeat(138));
    let transcript = format!("\x1b[48;2;40;39;55m{}\x1b[0m", vec![text; 6].join("\n"));
    for flavor in [Flavor::Void, Flavor::Blue] {
        app.theme = Theme::new(flavor, Profile::TrueColor);
        let outside = app.theme.selected_bg.unwrap();
        let page = app.theme.bg.unwrap();
        for (sgr, bg, reported) in [
            ("\x1b[48;2;39;56;73m", Color::Rgb(39, 56, 73), pane_bg),
            ("", Color::Reset, Color::Reset),
        ] {
            let raw = format!(
                "{transcript}\nplain context\n{sgr}› ask{}\nfooter{}",
                " ".repeat(146),
                " ".repeat(145),
            );
            let shot = Shot {
                rows: crate::live::parse(&raw),
                cols: 151,
                bg: reported,
                cursor: Some((2, 7)),
                ..Default::default()
            };
            app.live = Some(Live::fixed(uuid_n(31), shot));
            let frame = cells(&app, 189, 60);
            let rect = app.live_rect.get().unwrap();
            let right = rect.right() - 1;
            let lines = lines_of(&frame);
            let y_of = |text| lines.iter().position(|row| row.contains(text)).unwrap() as u16;
            let transcript_y = y_of("Codex message");
            let context_y = y_of("plain context");
            assert_eq!(lines[transcript_y as usize].find("Codex message"), Some(1));
            assert_eq!(frame[(151, transcript_y)].bg, message);
            assert_eq!(frame[(151, context_y)].bg, reported);
            assert_eq!(frame[(151, y_of("footer"))].bg, bg);
            let crest = (rect.x..=right)
                .map(|x| &frame[(x, rect.y)])
                .find(|cell| cell.symbol() != " ")
                .unwrap();
            if bg == Color::Reset {
                assert_eq!((crest.fg, crest.bg), (page, bg));
                assert!(crest.modifier.contains(Modifier::REVERSED));
            } else {
                assert_eq!((crest.fg, crest.bg), (bg, page));
            }
            for y in rect.y + 1..rect.bottom() {
                assert_eq!(frame[(0, y)].bg, bg, "{flavor:?} left y={y}");
                assert_eq!(frame[(right - 1, y)].bg, bg, "{flavor:?} last fill y={y}");
                let tooth = &frame[(right, y)];
                if bg == Color::Reset {
                    assert_eq!((tooth.fg, tooth.bg), (outside, bg));
                    assert!(tooth.modifier.contains(Modifier::REVERSED));
                } else {
                    assert_eq!((tooth.fg, tooth.bg), (bg, outside));
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn depth_and_reach_shade_the_sampled_edge_in_both_styles() {
    use crate::live::{Live, Shot};
    let (mut app, path) = app_live("sampled-edge-controls", false);
    let sample = Color::Rgb(39, 56, 73);
    let footer = format!("\nstatus{}", " ".repeat(145)).repeat(12);
    for (sgr, bg, reported) in
        [("\x1b[48;2;39;56;73m", sample, Color::Rgb(72, 39, 24)), ("", Color::Reset, Color::Reset)]
    {
        let raw = format!(
            "\x1b[48;2;68;68;68mCodex message{}\x1b[0m\n\n{sgr}› ask{}{footer}",
            " ".repeat(138),
            " ".repeat(146),
        );
        let shot = Shot {
            rows: crate::live::parse(&raw),
            cols: 151,
            bg: reported,
            cursor: Some((2, 2)),
            ..Default::default()
        };
        app.live = Some(Live::fixed(uuid_n(31), shot));
        for (flavor, shallow, faded) in [
            (Flavor::Void, Color::Rgb(4, 6, 7), Color::Rgb(1, 1, 2)),
            (Flavor::Blue, Color::Rgb(4, 6, 129), Color::Rgb(1, 1, 134)),
        ] {
            app.theme = Theme::new(flavor, Profile::TrueColor);
            let page = app.theme.bg.unwrap();
            let outside = app.theme.selected_bg.unwrap();
            // When the inherited RGB equals the page, there is no transition.
            app.terminal_background = (bg == Color::Reset).then_some(page);
            for style in [AgentScreen::Horizon, AgentScreen::Shoreline] {
                let [full, low_depth, long_reach] =
                    [(100, 0), (10, 0), (100, 10)].map(|(depth, reach)| {
                        app.seed_pref(|p| {
                            p.screen.style = style;
                            p.screen.depth = depth;
                            p.screen.reach = reach;
                        });
                        let frame = cells(&app, 189, 60);
                        (frame, app.live_rect.get().unwrap())
                    });
                let rect = full.1;
                let top = rect.y + 1;
                let bottom = rect.bottom() - 1;
                assert!(bottom >= top + 10);
                let tide = style == AgentScreen::Shoreline;
                let end = rect.right() - 2 * u16::from(tide);
                for ((frame, area), left, tail, right) in [
                    (full.clone(), bg, bg, bg),
                    (low_depth, shallow, shallow, shallow),
                    (long_reach, faded, sample, page),
                ] {
                    assert_eq!(area, rect);
                    let expected = |colour| if bg == Color::Reset { bg } else { colour };
                    assert_eq!(frame[(0, top)].bg, expected(left), "{flavor:?} {style:?}");
                    assert_eq!(frame[(0, bottom)].bg, expected(tail), "{flavor:?} {style:?}");
                    for y in top..=bottom {
                        for x in 1..end {
                            assert_eq!(frame[(x, y)], full.0[(x, y)], "terminal cell ({x}, {y})");
                        }
                        if tide {
                            let tooth = &frame[(end + 1, y)];
                            assert_eq!(frame[(end, y)].bg, expected(right));
                            let pair =
                                if bg == Color::Reset { (outside, bg) } else { (right, outside) };
                            assert_eq!((tooth.fg, tooth.bg), pair);
                            assert_eq!(
                                tooth.modifier.contains(Modifier::REVERSED),
                                bg == Color::Reset
                            );
                        }
                    }
                    if tide {
                        let seam = &frame[(4, rect.y)];
                        assert_ne!(seam.symbol(), " ");
                        let pair = if bg == Color::Reset { (page, bg) } else { (left, page) };
                        assert_eq!((seam.fg, seam.bg), pair);
                        assert_eq!(seam.modifier.contains(Modifier::REVERSED), bg == Color::Reset);
                    } else {
                        assert_eq!(
                            (frame[(4, rect.y)].symbol(), frame[(4, rect.y)].bg),
                            (" ", page)
                        );
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn inherited_blue_edge_shades_with_the_sample_or_original_tint() {
    let (mut app, path) = app_live("inherited-blue-controls", false);
    app.theme = Theme::new(Flavor::Blue, Profile::TrueColor);
    for bg in [None, Some(Color::Rgb(0, 0, 0))] {
        app.terminal_background = bg;
        for style in [AgentScreen::Horizon, AgentScreen::Shoreline] {
            let [full, depth, reach] = [(100, 0), (10, 0), (100, 10)].map(|(depth, reach)| {
                app.seed_pref(|p| {
                    p.screen.style = style;
                    p.screen.depth = depth;
                    p.screen.reach = reach;
                });
                let frame = cells(&app, 120, 30);
                (frame, app.live_rect.get().unwrap())
            });
            let rect = full.1;
            let top = rect.y + 1;
            let tide = style == AgentScreen::Shoreline;
            let end = rect.right() - 2 * u16::from(tide);
            assert_eq!(full.0[(0, top)].symbol(), " ");
            assert_eq!(full.0[(0, top)].bg, Color::Reset);
            for (frame, measured, fallback) in [(&depth, 122, 126), (&reach, 132, 133)] {
                assert_eq!(frame.1, rect);
                let left = &frame.0[(0, top)];
                assert_eq!(
                    (left.symbol(), left.bg),
                    (" ", Color::Rgb(0, 0, if bg.is_some() { measured } else { fallback }))
                );
                if tide {
                    assert_ne!(frame.0[(end, top)].bg, full.0[(end, top)].bg);
                    let tooth = &frame.0[(end + 1, top)];
                    assert_eq!(tooth.symbol(), full.0[(end + 1, top)].symbol());
                    assert_eq!(tooth.fg, frame.0[(end, top)].bg);
                    for x in 0..end {
                        assert_eq!(frame.0[(x, rect.y)].symbol(), full.0[(x, rect.y)].symbol());
                    }
                }
                for y in top..rect.bottom() {
                    for x in 1..end {
                        assert_eq!(frame.0[(x, y)], full.0[(x, y)], "pane cell ({x}, {y})");
                    }
                }
            }
            assert_ne!(reach.0[(0, top)].bg, reach.0[(0, rect.bottom() - 1)].bg);
        }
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

#[test]
fn queued_and_multiline_editor_rows_use_the_pane_background() {
    let (mut app, path) = app_live("ground-queued", false);
    app.theme = Theme::new(Flavor::Chalk, Profile::TrueColor);
    app.rich_keys = true;
    app.pending = vec![queued_words(3, &["T-3"], "queued words")];
    for bg in [Color::Rgb(201, 193, 182), Color::Reset] {
        let mut shot = live_shot(false);
        shot.bg = bg;
        app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
        for editor in [false, true] {
            if editor {
                ask_field_on(&mut app, ulid_n(3), "typed words\nsecond line", true, false);
            }
            let words: &[&str] = if editor {
                &["typed words", "second line", "queued"]
            } else {
                &["queued words", "after its turn"]
            };
            for style in [AgentScreen::None, AgentScreen::Horizon, AgentScreen::Shoreline] {
                app.seed_pref(|p| {
                    p.screen.style = style;
                    p.screen.reach = 5;
                });
                let frame = cells(&app, 120, 30);
                let rows = lines_of(&frame);
                for &word in words {
                    let (y, row) = rows
                        .iter()
                        .enumerate()
                        .find(|(_, row)| row.contains(word))
                        .unwrap_or_else(|| panic!("{word}: {rows:#?}"));
                    let x = row[..row.find(word).unwrap()].width() as u16;
                    assert_eq!(frame[(x, y as u16)].bg, bg, "{style:?} {word}");
                }
            }
        }
        // Both rounds start from the closed box.
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn typed_ask_uses_the_live_pane_colour_pair() {
    use crate::live::{contrast, fixed_rgb, Live, Shot};

    let (mut app, path) = app_live("draft-pane-ink", false);
    ask_field_on(&mut app, ulid_n(3), "", false, false);
    for c in "Winter proof".chars() {
        app.handle_key(KeyCode::Char(c), KeyModifiers::NONE).unwrap();
    }
    let rule = "─".repeat(78);
    let raw = format!("{rule}\n❯ \x1b[7;2mPane placeholder\x1b[0m\n{rule}\n  Pane footer");
    let white = Color::Rgb(255, 255, 255);
    let black = Color::Rgb(0, 0, 0);
    let dark = Color::Rgb(39, 56, 73);
    let light = Color::Rgb(250, 248, 244);
    for (flavor, fg, bg) in [
        (Flavor::Chalk, white, dark),
        (Flavor::Graphite, black, light),
        (Flavor::Chalk, Color::Reset, Color::Reset),
    ] {
        app.theme = Theme::new(flavor, Profile::TrueColor);
        app.live = Some(Live::fixed(
            uuid_n(31),
            Shot { rows: crate::live::parse(&raw), cols: 78, cursor: Some((2, 1)), fg, bg },
        ));
        for style in [AgentScreen::None, AgentScreen::Horizon, AgentScreen::Shoreline] {
            app.seed_pref(|p| p.screen.style = style);
            let frame = cells(&app, 120, 30);
            let (x, y) = lines_of(&frame)
                .iter()
                .enumerate()
                .find_map(|(y, row)| {
                    row.find("Winter proof").map(|at| (row[..at].width() as u16, y as u16))
                })
                .expect("the draft is drawn");
            let cell = &frame[(x, y)];
            assert_eq!(cell.symbol(), "W");
            for (term_fg, term_bg) in [(white, dark), (black, light)] {
                let (drawn_fg, drawn_bg) = displayed_colours(cell, term_fg, term_bg);
                let ratio = contrast(fixed_rgb(drawn_fg).unwrap(), fixed_rgb(drawn_bg).unwrap());
                assert_eq!(
                    (cell.fg, cell.bg),
                    (fg, bg),
                    "{style:?} {flavor:?}, displayed contrast {ratio:.2}:1"
                );
                assert!(ratio >= 4.5, "{style:?} {flavor:?}: {ratio:.2}:1");
            }
            assert!(!cell.modifier.intersects(Modifier::REVERSED | Modifier::DIM));
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn typed_ask_replaces_both_colours_of_a_painted_placeholder() {
    use crate::live::{contrast, fixed_rgb, Live, Shot};

    let (mut app, path) = app_live("draft-painted-placeholder", false);
    app.theme = Theme::new(Flavor::Chalk, Profile::TrueColor);
    let rule = "─".repeat(78);
    let raw = format!(
        "{rule}\n❯ \x1b[38;2;34;37;43;48;2;250;248;244mPane placeholder\x1b[0m\n{rule}\n  Pane footer"
    );
    let white = Color::Rgb(255, 255, 255);
    let dark = Color::Rgb(39, 56, 73);
    let placeholder = (Color::Rgb(34, 37, 43), Color::Rgb(250, 248, 244));
    let words = "Winter proof";
    for (fg, bg) in [(white, dark), (Color::Reset, Color::Reset)] {
        let shot = Shot { rows: crate::live::parse(&raw), cols: 78, cursor: Some((2, 1)), fg, bg };
        app.live = Some(Live::fixed(uuid_n(31), shot.clone()));
        for style in [AgentScreen::None, AgentScreen::Horizon, AgentScreen::Shoreline] {
            app.seed_pref(|p| p.screen.style = style);
            let closed = cells(&app, 120, 30);
            let closed_rect = app.live_rect.get().expect("the closed preview");
            ask_field_on(&mut app, ulid_n(3), "", false, false);
            for c in words.chars() {
                app.handle_key(KeyCode::Char(c), KeyModifiers::NONE).unwrap();
            }
            let frame = cells(&app, 120, 30);
            let (x, y) = lines_of(&frame)
                .iter()
                .enumerate()
                .find_map(|(y, row)| row.find(words).map(|at| (row[..at].width() as u16, y as u16)))
                .expect("the draft is drawn");
            let cell = &frame[(x, y)];
            assert_eq!(cell.symbol(), "W");
            let (shown_fg, shown_bg) = displayed_colours(cell, white, dark);
            let ratio = contrast(fixed_rgb(shown_fg).unwrap(), fixed_rgb(shown_bg).unwrap());
            assert_eq!((cell.fg, cell.bg), (fg, bg), "{style:?}, displayed contrast {ratio:.2}:1");
            assert!(ratio >= 4.5, "{style:?}: {ratio:.2}:1");
            for x in x..x + words.width() as u16 {
                let cell = &frame[(x, y)];
                assert_eq!((cell.fg, cell.bg), (fg, bg), "{style:?}, draft column {x}");
            }
            for x in [x - 1, x + words.width() as u16] {
                let cell = &frame[(x, y)];
                assert_eq!((cell.fg, cell.bg), placeholder, "{style:?}, beside the draft");
            }
            app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
            assert_eq!(app.live_shot(uuid_n(31)).as_deref(), Some(&shot), "original capture");
            let restored = cells(&app, 120, 30);
            assert_eq!(app.live_rect.get(), Some(closed_rect));
            for y in closed_rect.y..closed_rect.bottom() {
                for x in closed_rect.x..closed_rect.right() {
                    assert_eq!(restored[(x, y)], closed[(x, y)], "closed preview at {x},{y}");
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

fn displayed_colours(cell: &ratatui::buffer::Cell, fg: Color, bg: Color) -> (Color, Color) {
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
        Shot {
            rows: crate::live::parse(&draft),
            cols: 78,
            cursor: Some((12, 1)),
            ..Default::default()
        },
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
                        let reference = displayed_colours(footer, term_fg, term_bg);
                        let pair = displayed_colours(cell, term_fg, term_bg);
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
