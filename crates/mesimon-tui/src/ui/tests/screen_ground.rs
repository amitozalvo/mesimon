use super::*;
use crate::prefs::AgentScreen;

/// The choices that draw a scene on the pane's sampled ground; None takes
/// the page's (`none_puts_the_pane_on_the_page_ground_and_ink`).
const SCENES: [AgentScreen; 2] = [AgentScreen::Horizon, AgentScreen::Shoreline];

#[test]
fn blue_ticket_paints_to_the_preview_edges() {
    let (mut app, path) = app_live("blue-preview-edges", false);
    app.theme = Theme::new(Flavor::Blue, Profile::TrueColor);
    app.seed_pref(|p| p.agent_screen = AgentScreen::Shoreline);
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
    assert_eq!(pane.right(), last + 1);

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
    for x in 1..last {
        assert_eq!(frame[(x, prompt)].bg, page, "person row x={x}");
    }
    assert_eq!(frame[(last, prompt)].bg, preview);
    assert_eq!(frame[(last, row("Research is mostly done"))].bg, preview);
    for x in 0..=last {
        assert_eq!(frame[(x, pane.y)].bg, preview, "seam x={x}");
    }
    for y in pane.y + 1..pane.bottom() {
        let fill = frame[(last - 1, y)].bg;
        assert_eq!(fill, background);
        assert_eq!(frame[(last, y)].bg, fill, "last full tmux cell y={y}");
        assert_eq!(frame[(last + 1, y)].symbol(), " ", "flat right edge y={y}");
        assert_eq!(frame[(last + 1, y)].bg, page);
        assert_eq!(frame[(last + 2, y)].bg, page);
        assert_eq!(frame[(0, y)].bg, background, "terminal margin y={y}");
    }
    app.seed_pref(|p| p.agent_screen = AgentScreen::Horizon);
    let frame = cells(&app, 189, 60);
    let pane = app.live_rect.get().unwrap();
    assert_eq!(pane.right(), last + 1);
    for y in pane.y..pane.bottom() {
        assert_eq!(frame[(last + 1, y)].bg, page, "Horizon y={y}");
    }
    assert_eq!(frame[(last, pane.bottom() - 1)].bg, frame[(last - 1, pane.bottom() - 1)].bg);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn ticket_prompt_bands_leave_matching_side_gaps() {
    let short = "Check the layout.";
    // At 120 columns both lines fill the available 84 text cells.
    let first =
        "Please compare the rendered ticket page with the transcript beside the session rail.";
    let last =
        "Check that the wrapped prompt keeps its words aligned and ends with the word intact.";
    let prompt = |id, text: &str| serde_json::json!({"uuid": id, "type": "user", "message": {"content": text}});
    let path = write_transcript(
        "ticket-prompt-gaps",
        &format!("{}\n{}\n", prompt("short", short), prompt("long", &format!("{first} {last}"))),
    );
    let mut board = fixture(false);
    attach_transcript(&mut board, &path);
    board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().state = SessionState::Sleeping;
    let mut app = App::for_test(board, Theme::new(Flavor::Blue, Profile::TrueColor));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(app.poll_page_transcript());
    let ground = app.theme.bg.unwrap();
    let band = app.theme.selected_bg.unwrap();
    for (width, edge) in [(120, 87), (80, 78)] {
        let frame = cells(&app, width, 30);
        let lines = lines_of(&frame);
        let (short_x, short_y) = spot_of(&lines, short);
        let (first_x, first_y) = spot_of(&lines, "Please compare");
        let (_, last_y) = spot_of(&lines, "intact.");
        assert_eq!((short_x, first_x), (3, 3));
        assert!(first_y < last_y);
        if width == 120 {
            let (sessions_x, sessions_y) = spot_of(&lines, "SESSIONS");
            assert!(sessions_x > edge && sessions_y < short_y);
            assert_eq!(last_y, first_y + 1);
            assert!(lines[first_y as usize].starts_with(&format!(" ❯ {first}")));
            assert!(lines[last_y as usize].starts_with(&format!("   {last}")));
            assert_eq!(frame[(edge - 1, last_y)].symbol(), ".");
        }
        for y in [short_y, first_y] {
            assert!(lines[(y - 1) as usize].trim_start().starts_with("you"));
            assert_eq!(frame[(1, y)].symbol(), "❯");
        }
        for y in std::iter::once(short_y).chain(first_y..=last_y) {
            assert_eq!(frame[(0, y)].bg, ground, "left gap at {width} columns, row {y}");
            assert_eq!(frame[(edge, y)].bg, ground, "right gap at {width} columns, row {y}");
            assert_eq!(frame[(edge, y)].symbol(), " ");
            assert!((1..edge).all(|x| frame[(x, y)].bg == band), "painted band on row {y}");
        }
        if width == 120 {
            golden("ticket_prompt_gaps_120x30", &lines);
        }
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
fn golden_agent_screen_default_edges() {
    let (mut app, path) = app_live("screen-ground", false);
    let rgb = |c| match c {
        Color::Reset => " reset".into(),
        Color::Rgb(r, g, b) => format!("{r:02x}{g:02x}{b:02x}"),
        other => panic!("expected true colour, got {other:?}"),
    };
    for &style in AgentScreen::ALL {
        app.seed_pref(|p| p.agent_screen = style);
        let mut rows = Vec::new();
        for flavor in [Flavor::Graphite, Flavor::Chalk, Flavor::Void] {
            app.theme = Theme::new(flavor, Profile::TrueColor);
            let buf = cells(&app, 120, 30);
            let rect = app.live_rect.get().unwrap();
            let last = rect.right() - 1;
            let edge = last + u16::from(style == AgentScreen::Shoreline);
            let glyphs: String = (rect.x..=edge).map(|x| buf[(x, rect.y)].symbol()).collect();
            rows.push(format!("{}   seam |{}|", flavor.name(), glyphs));
            rows.push(
                "row  left      5 from edge   last fill   edge (glyph, ink, background)".into(),
            );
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
        golden(&format!("ticket_{}_default_edge", style.key()), &rows);
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn the_terminal_profiles_keep_the_seam_and_own_only_their_cells() {
    let (mut app, path) = app_live("screen-profiles", false);
    for (width, height) in [(107, 24), (120, 30)] {
        for profile in
            [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
        {
            app.theme = Theme::new(Flavor::Graphite, profile);
            app.seed_pref(|p| p.agent_screen = AgentScreen::Horizon);
            let horizon = cells(&app, width, height);
            let rect = app.live_rect.get().unwrap();
            assert!((rect.x..rect.right()).all(|x| horizon[(x, rect.y)].symbol() == " "));

            app.seed_pref(|p| p.agent_screen = AgentScreen::Shoreline);
            let shoreline = cells(&app, width, height);
            assert_eq!(app.live_rect.get(), Some(rect));
            let footer = height - 1;
            for x in 0..width {
                assert_eq!(shoreline[(x, footer)], horizon[(x, footer)], "footer {profile:?} {x}");
            }
            for y in rect.y..rect.bottom() {
                for x in rect.right()..width {
                    assert_eq!(shoreline[(x, y)], horizon[(x, y)], "rail {profile:?} {x},{y}");
                }
            }
            match profile {
                Profile::TrueColor | Profile::Ansi256 => {
                    // Only the closed ask keycap owns a background in this pane.
                    let (start, row) = spot_of(&lines_of(&horizon), " alt+enter  ask agent ");
                    for y in rect.y + 1..rect.bottom() {
                        for x in 0..rect.right() {
                            let bg = if y == row && (start..start + 11).contains(&x) {
                                app.theme.ticket_keycap().bg.unwrap()
                            } else {
                                Color::Reset
                            };
                            assert_eq!(horizon[(x, y)].bg, bg, "{profile:?} {x},{y}");
                            assert_eq!(shoreline[(x, y)].bg, bg, "{profile:?} {x},{y}");
                        }
                    }
                }
                _ => {
                    for y in rect.y..rect.bottom() {
                        for x in 0..rect.right() {
                            assert_eq!(shoreline[(x, y)], horizon[(x, y)], "{profile:?} {x},{y}");
                        }
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn the_pane_fallback_fills_painted_and_empty_rows() {
    use crate::live::{Live, Shot};
    let (mut app, path) = app_live("pane-background", false);
    app.theme = Theme::new(Flavor::Chalk, Profile::TrueColor);
    let fg = Color::Rgb(238, 238, 238);
    let raw = format!(
        "\x1b[48;2;140;40;30mold surface{}\n{}\n\x1b[49mpane default",
        " ".repeat(77),
        " ".repeat(88),
    );
    for bg in [Color::Rgb(39, 56, 73), Color::Indexed(31), Color::Reset] {
        let shot =
            Shot { rows: crate::live::parse(&raw), cols: 88, fg, bg, cursor: None, claude: false };
        app.live = Some(Live::fixed(uuid_n(31), shot));
        for style in SCENES {
            app.seed_pref(|p| p.agent_screen = style);
            let frame = cells(&app, 120, 30);
            let rows = lines_of(&frame);
            let row = |word: &str| rows.iter().position(|s| s.contains(word)).unwrap() as u16;
            let marked_y = row("old surface");
            let default_y = row("pane default");
            let rect = app.live_rect.get().unwrap();
            let last = rect.right() - 1;
            assert_eq!(default_y, marked_y + 2, "{bg:?} {style:?}");
            assert_eq!(frame[(1, default_y)].fg, fg);
            for x in 1..=last {
                assert_eq!(frame[(x, default_y)].bg, bg, "{bg:?} {style:?} x={x}");
                assert_eq!(frame[(x, marked_y)].bg, bg, "{style:?} x={x}");
                assert_eq!(frame[(x, marked_y + 1)].bg, bg, "{style:?} x={x}");
            }
            assert_eq!(frame[(last, marked_y)].symbol(), " ");
            assert_eq!(frame[(last, default_y)].symbol(), " ");
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn sampled_input_fills_the_body_and_the_straight_shoreline_edge() {
    use crate::live::{Live, Shot};
    let (mut app, path) = app_live("codex-shoreline", false);
    app.seed_pref(|p| p.agent_screen = AgentScreen::Shoreline);
    let pane_bg = Color::Rgb(23, 25, 27);
    let text = format!("Codex message{}", " ".repeat(138));
    let transcript = format!("\x1b[48;2;40;39;55m{}\x1b[0m", vec![text; 6].join("\n"));
    for (flavor, width, height) in [
        (Flavor::Void, 110, 30),
        (Flavor::Blue, 110, 30),
        (Flavor::Void, 189, 60),
        (Flavor::Blue, 189, 60),
    ] {
        app.theme = Theme::new(flavor, Profile::TrueColor);
        let outside = app.theme.selected_bg.unwrap();
        let page = app.theme.bg.unwrap();
        for (sgr, bg, reported) in [
            ("\x1b[48;2;39;56;73m", Color::Rgb(39, 56, 73), pane_bg),
            ("", Color::Reset, Color::Reset),
        ] {
            let raw = format!(
                "{transcript}\n\x1b[48;2;77;50;24;38;2;122;223;151m+ added\x1b[0m \
                     \x1b[7;38;2;248;210;175;48;2;20;40;60mselected\x1b[0m \
                     \x1b[38;2;39;56;73mcontext\x1b[0m\n{sgr}› ask{}\nfooter{}",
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
            let frame = cells(&app, width, height);
            let rect = app.live_rect.get().unwrap();
            let right = rect.right() - 1;
            let lines = lines_of(&frame);
            let y_of = |text| lines.iter().position(|row| row.contains(text)).unwrap() as u16;
            let transcript_y = y_of("Codex message");
            let context_y = y_of("+ added");
            assert_eq!(lines[transcript_y as usize].find("Codex message"), Some(1));
            for y in [transcript_y, context_y, y_of("footer")] {
                for x in 1..right {
                    if y == context_y && (9..17).contains(&x) {
                        let cell = &frame[(x, y)];
                        assert!(cell.modifier.contains(Modifier::REVERSED));
                        assert_eq!(
                            (cell.fg, cell.bg),
                            (Color::Rgb(248, 210, 175), Color::Rgb(20, 40, 60))
                        );
                        continue;
                    }
                    assert_eq!(frame[(x, y)].bg, bg, "body cell ({x}, {y})");
                }
            }
            assert_eq!(frame[(1, context_y)].fg, Color::Rgb(122, 223, 151));
            if bg != Color::Reset {
                assert_eq!(frame[(18, context_y)].fg, app.theme.rest.base);
            }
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
                assert_eq!(frame[(right, y)].bg, bg, "{flavor:?} last fill y={y}");
                let edge = &frame[(right + 1, y)];
                assert_eq!(edge.symbol(), " ", "{flavor:?} {width} columns y={y}");
                assert_eq!(edge.bg, outside);
                assert!(!edge.modifier.contains(Modifier::REVERSED));
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn saved_fade_values_render_the_same_as_the_defaults() {
    let (mut app, path) = app_live("legacy-screen-prefs", false);
    app.theme = Theme::new(Flavor::Blue, Profile::TrueColor);
    let prefs_path = path.with_file_name("prefs.json");
    for bg in [Color::Reset, Color::Rgb(39, 56, 73)] {
        let mut shot = live_shot(false);
        shot.bg = bg;
        app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
        for &style in AgentScreen::ALL {
            app.seed_pref(|p| p.agent_screen = style);
            let baseline = cells(&app, 120, 30);
            let rect = app.live_rect.get();
            for legacy in [
                r#", "fade_reach": 10"#,
                r#", "screen_depth": 10"#,
                r#", "fade_reach": 10, "screen_depth": 10"#,
            ] {
                let json = format!(
                    r#"{{"schema_version": 1, "agent_screen": "{}"{legacy}}}"#,
                    style.key(),
                );
                std::fs::write(&prefs_path, &json).unwrap();
                let loaded = crate::prefs::load(&prefs_path);
                assert!(loaded.notice.is_none(), "{json}");
                assert_eq!(loaded.prefs.agent_screen, style);
                app.seed_pref(|p| *p = loaded.prefs);
                let frame = cells(&app, 120, 30);
                assert_eq!(app.live_rect.get(), rect, "{json}");
                assert!(frame == baseline, "{bg:?}: screen changed with {json}");
            }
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
    for &style in AgentScreen::ALL {
        app.seed_pref(|p| p.agent_screen = style);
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
            for style in SCENES {
                app.seed_pref(|p| p.agent_screen = style);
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
            Shot {
                rows: crate::live::parse(&raw),
                cols: 78,
                cursor: Some((2, 1)),
                fg,
                bg,
                claude: false,
            },
        ));
        for style in SCENES {
            app.seed_pref(|p| p.agent_screen = style);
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
fn typed_ask_uses_the_sampled_background_over_a_painted_placeholder() {
    use crate::live::{contrast, fixed_rgb, Live, Shot};

    let (mut app, path) = app_live("draft-painted-placeholder", false);
    app.theme = Theme::new(Flavor::Chalk, Profile::TrueColor);
    let rule = "─".repeat(78);
    let raw = format!(
        "{rule}\n❯ \x1b[38;2;34;37;43;48;2;250;248;244mPane placeholder\x1b[0m\n{rule}\n  Pane footer"
    );
    let white = Color::Rgb(255, 255, 255);
    let dark = Color::Rgb(39, 56, 73);
    let words = "Winter proof";
    for (fg, bg) in [(white, dark), (Color::Reset, Color::Reset)] {
        let shot = Shot {
            rows: crate::live::parse(&raw),
            cols: 78,
            cursor: Some((2, 1)),
            fg,
            bg,
            claude: false,
        };
        app.live = Some(Live::fixed(uuid_n(31), shot.clone()));
        for style in SCENES {
            app.seed_pref(|p| p.agent_screen = style);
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
                assert_eq!(cell.bg, bg, "{style:?}, beside the draft");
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

#[test]
fn pane_default_and_draft_are_visible_on_the_same_ansi_black_ground() {
    use crate::live::{Live, Shot};

    let (mut app, path) = app_live("ansi-black-preview", false);
    app.theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let rule = "─".repeat(78);
    let raw =
        format!("\x1b[97;40m{rule}\n{:<78}\n{rule}\x1b[0m\nPane default", "❯ Pane placeholder");
    app.live = Some(Live::fixed(
        uuid_n(31),
        Shot {
            rows: crate::live::parse(&raw),
            cols: 78,
            cursor: Some((2, 1)),
            fg: Color::Black,
            bg: Color::Rgb(255, 255, 255),
            claude: false,
        },
    ));
    ask_field_on(&mut app, ulid_n(3), "Local draft", false, false);
    let frame = cells(&app, 120, 30);
    let paint = |at| {
        let cell: &ratatui::buffer::Cell = &frame[at];
        (cell.symbol(), cell.fg, cell.bg, cell.modifier)
    };
    assert_eq!(
        [paint((1u16, 28u16)), paint((4u16, 26u16))],
        [
            ("P", Color::White, Color::Black, Modifier::empty()),
            ("L", Color::White, Color::Black, Modifier::empty()),
        ]
    );
    assert_eq!(frame[(78, 28)].bg, Color::Black);
    assert_eq!(frame[(78, 26)].bg, Color::Black);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn pane_default_and_draft_ink_follow_the_sample_across_theme_polarities() {
    use crate::live::{contrast, fixed_rgb, Live, Shot};

    let (mut app, path) = app_live("opposite-preview-ink", false);
    let slate = Color::Rgb(59, 66, 82);
    let paper = Color::Rgb(250, 248, 244);
    let white = Color::Rgb(238, 238, 238);
    let black = Color::Rgb(0, 0, 0);
    let rule = "─".repeat(78);
    for (flavor, fg, paint, sample, terminal_rgb, terminal_fg) in [
        (Flavor::Chalk, white, "", Color::Reset, slate, white),
        (Flavor::Chalk, white, "\x1b[48;2;59;66;82m", slate, paper, black),
        (Flavor::Chalk, Color::Reset, "\x1b[48;2;59;66;82m", slate, paper, black),
        (Flavor::Graphite, Color::Reset, "\x1b[48;2;250;248;244m", paper, slate, white),
    ] {
        app.theme = Theme::new(flavor, Profile::TrueColor);
        app.terminal_background = Some(terminal_rgb);
        let raw =
            format!("{rule}\n{paint}{:<78}\n{rule}\n{:<78}", "❯ Pane placeholder", "Pane default");
        app.live = Some(Live::fixed(
            uuid_n(31),
            Shot {
                rows: crate::live::parse(&raw),
                cursor: Some((2, 1)),
                cols: 78,
                fg,
                bg: Color::Reset,
                claude: false,
            },
        ));
        ask_field_on(&mut app, ulid_n(3), "Local draft", false, false);
        let frame = cells(&app, 120, 30);
        let lines = lines_of(&frame);
        for label in ["Pane default", "Local draft"] {
            let (y, x) = lines
                .iter()
                .enumerate()
                .find_map(|(y, row)| row.find(label).map(|at| (y as u16, row[..at].width() as u16)))
                .unwrap_or_else(|| panic!("missing {label}"));
            let cell = &frame[(x, y)];
            assert_eq!(cell.bg, sample, "{flavor:?} {label}");
            if fg != Color::Reset {
                assert_eq!(cell.fg, fg, "{flavor:?} {label}");
            }
            let (fg, bg) = displayed_colours(cell, terminal_fg, terminal_rgb);
            let ratio = contrast(fixed_rgb(fg).unwrap(), fixed_rgb(bg).unwrap());
            assert!(ratio >= 4.5, "{flavor:?} {label}: {ratio:.2}:1");
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn reverse_input_keeps_the_controls_chips_and_whole_draft_on_their_grounds() {
    use crate::live::{Live, Shot};

    let (mut app, path) = app_live("reverse-preview", false);
    app.theme = Theme::new(Flavor::Chalk, Profile::TrueColor);
    app.rich_keys = true;
    app.seed_pref(|p| p.agent_screen = AgentScreen::Shoreline);
    let rule = "─".repeat(78);
    let raw = format!(
        "{rule}\n\x1b[7m{:<78}\n{rule}\n{:<78}\x1b[0m",
        "❯ Pane placeholder", "Pane footer"
    );
    let term_fg = Color::Rgb(22, 22, 22);
    let term_bg = Color::Rgb(255, 255, 255);
    for fg in [Color::Reset, term_fg] {
        app.live = Some(Live::fixed(
            uuid_n(31),
            Shot {
                rows: crate::live::parse(&raw),
                cursor: Some((2, 1)),
                cols: 78,
                fg,
                bg: Color::Reset,
                claude: false,
            },
        ));
        let closed = cells(&app, 120, 30);
        let chip = ticket_key_cell(&closed, "shift+enter", "ask agent");
        let style = app.theme.ticket_keycap();
        assert_eq!((chip.fg, chip.bg), (style.fg.unwrap(), style.bg.unwrap()));
        assert!(!chip.modifier.contains(Modifier::REVERSED));
        let on_ground = |frame: &ratatui::buffer::Buffer, label: &str, start| {
            let y = lines_of(frame)
                .iter()
                .position(|line| line.contains(label))
                .unwrap_or_else(|| panic!("missing {label}")) as u16;
            for x in start..79 {
                let cell = &frame[(x, y)];
                assert_eq!(displayed_colours(cell, term_fg, term_bg).1, term_fg, "{label} at {x}");
            }
        };
        on_ground(&closed, "ask agent --", 16);

        app.pending = vec![queued_words(3, &["T-3"], "Saved draft")];
        let queued = cells(&app, 120, 30);
        on_ground(&queued, "Saved draft", 1);

        ask_field_on(&mut app, ulid_n(3), "", true, false);
        let empty = cells(&app, 120, 30);
        let prompt = lines_of(&empty)
            .iter()
            .position(|line| line.starts_with(" ❯") && line.contains("enter drops"))
            .unwrap() as u16;
        for x in 1..79 {
            assert_eq!(displayed_colours(&empty[(x, prompt)], term_fg, term_bg).1, term_fg);
        }

        ask_field_on(&mut app, ulid_n(3), "First draft line\nSecond draft line", true, false);
        let open = cells(&app, 120, 30);
        for (label, start) in [("First draft line", 1), ("Second draft line", 3), ("queued", 1)] {
            on_ground(&open, label, start);
        }
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
        app.pending.clear();
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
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
    let (mut trust, trust_path) = app_live_hooks("keycap-trust");
    let black = Color::Rgb(0, 0, 0);
    let white = Color::Rgb(255, 255, 255);
    let ratio = |(fg, bg)| contrast(fixed_rgb(fg).unwrap(), fixed_rgb(bg).unwrap());
    for flavor in Flavor::ALL {
        for profile in
            [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
        {
            for &style in AgentScreen::ALL {
                let frames = [&mut enabled, &mut held, &mut trust].map(|app| {
                    app.theme = Theme::new(flavor, profile);
                    app.seed_pref(|p| p.agent_screen = style);
                    cells(app, 120, 30)
                });
                let footer = lines_of(&frames[0]).pop().unwrap();
                let x = footer[..footer.find("shift+enter").expect("enabled footer key")].width();
                let footer = &frames[0][(x as u16, 29)];
                let cases = [
                    ("shift+enter", "ask agent"),
                    ("shift+enter", "held"),
                    ("w", "trust folder and hooks"),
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

/// None (T-1782) keeps Horizon's place for the pane and draws no scene: the
/// body, the margin, the seam and the typed draft are the page's own ground
/// and ink, whatever the pane samples. Painted runs take it too, as they take
/// the sample under a scene.
#[test]
fn none_puts_the_pane_on_the_page_ground_and_ink() {
    use crate::live::{Live, Shot};
    let (mut app, path) = app_live("screen-none", false);
    let raw = format!(
        "\x1b[48;2;140;40;30mold surface{}\n{}\n\x1b[49mpane default",
        " ".repeat(77),
        " ".repeat(88),
    );
    for flavor in [Flavor::Chalk, Flavor::Graphite, Flavor::Blue] {
        app.theme = Theme::new(flavor, Profile::TrueColor);
        let page = app.theme.bg.unwrap_or(Color::Reset);
        let ink = app.theme.rest.base;
        for (fg, bg) in
            [(Color::Rgb(238, 238, 238), Color::Rgb(72, 39, 24)), (Color::Reset, Color::Reset)]
        {
            let shot = Shot {
                rows: crate::live::parse(&raw),
                cols: 88,
                fg,
                bg,
                cursor: None,
                claude: false,
            };
            app.live = Some(Live::fixed(uuid_n(31), shot));
            app.seed_pref(|p| p.agent_screen = AgentScreen::Horizon);
            let _ = cells(&app, 120, 30);
            let horizon = app.live_rect.get().unwrap();

            app.seed_pref(|p| p.agent_screen = AgentScreen::None);
            let frame = cells(&app, 120, 30);
            let rect = app.live_rect.get().unwrap();
            assert_eq!(rect, horizon, "{flavor:?}: None keeps Horizon's layout");
            for y in rect.y..rect.bottom() {
                for x in rect.x..rect.right() {
                    assert_eq!(frame[(x, y)].bg, page, "{flavor:?} {bg:?} {x},{y}");
                    assert!(!frame[(x, y)].modifier.contains(Modifier::REVERSED));
                }
            }
            let rows = lines_of(&frame);
            let y = rows.iter().position(|r| r.contains("pane default")).unwrap() as u16;
            let x = rows[usize::from(y)].find("pane default").unwrap() as u16;
            assert_eq!(
                frame[(x, y)].fg,
                ink,
                "{flavor:?} {fg:?}: unstyled text takes the page ink"
            );

            ask_field_on(&mut app, ulid_n(3), "Winter proof", false, false);
            let frame = cells(&app, 120, 30);
            let (x, y) = lines_of(&frame)
                .iter()
                .enumerate()
                .find_map(|(y, row)| {
                    row.find("Winter proof").map(|at| (row[..at].width() as u16, y as u16))
                })
                .expect("the draft is drawn");
            assert_eq!((frame[(x, y)].fg, frame[(x, y)].bg), (ink, page), "{flavor:?} draft");
            app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// Authored pane ink under None (T-1782 review): a colour the agent chose for
/// the terminal's ground can match the page's, as ANSI black does Void's
/// #000000 or bright white Chalk's cream. Each authored ink on the live row
/// reads on every bundled page at the pane's own floor, measuring the sixteen
/// palette colours as xterm draws them; reverse video keeps its pair, and a
/// scene keeps the palette ink as authored.
#[test]
fn none_keeps_authored_pane_ink_readable_on_every_page() {
    use crate::live::{contrast, fixed_rgb, indexed_rgb, Live, Shot};
    const NAMED: [Color; 16] = [
        Color::Black,
        Color::Red,
        Color::Green,
        Color::Yellow,
        Color::Blue,
        Color::Magenta,
        Color::Cyan,
        Color::Gray,
        Color::DarkGray,
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::White,
    ];
    let xterm = |c: Color| {
        let index = match c {
            Color::Indexed(n) if n < 16 => Some(n),
            _ => NAMED.iter().position(|&n| n == c).map(|i| i as u8),
        };
        index.map_or_else(|| fixed_rgb(c), |n| fixed_rgb(indexed_rgb(n)))
    };
    let mut inks: Vec<String> = (30..=37).chain(90..=97).map(|n| n.to_string()).collect();
    inks.extend((0..16).map(|n| format!("38;5;{n}")));
    inks.extend(["38;2;0;0;0", "38;2;255;255;255", "38;5;16", "38;5;231"].map(String::from));
    let (mut app, path) = app_live("screen-none-inks", false);
    for chunk in inks.chunks(8) {
        let mut raw: Vec<String> =
            chunk.iter().map(|sgr| format!("\x1b[{sgr}mInk{sgr} Build failed\x1b[0m")).collect();
        raw.push("\x1b[7mInkReverse selection\x1b[0m".into());
        for (fg, bg) in
            [(Color::Reset, Color::Reset), (Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255))]
        {
            let shot = {
                // The live window starts under the pane's first row.
                let text = format!("pane top\n{}", raw.join("\n"));
                Shot {
                    rows: crate::live::parse(&text),
                    cols: 88,
                    fg,
                    bg,
                    cursor: None,
                    claude: false,
                }
            };
            app.live = Some(Live::fixed(uuid_n(31), shot));
            // Ansi8 and Mono paint no page: the pane stays on the terminal's.
            for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16] {
                for flavor in Flavor::ALL {
                    app.theme = Theme::new(flavor, profile);
                    let find = |frame: &ratatui::buffer::Buffer, label: &str| {
                        let rows = lines_of(frame);
                        let y = rows
                            .iter()
                            .position(|r| r.contains(label))
                            .unwrap_or_else(|| panic!("{label}: {rows:#?}"));
                        frame[(rows[y][..rows[y].find(label).unwrap()].width() as u16, y as u16)]
                            .clone()
                    };
                    app.seed_pref(|p| p.agent_screen = AgentScreen::None);
                    let none = cells(&app, 120, 40);
                    // The scene's draw does not depend on the profile's page.
                    let horizon = (profile == Profile::TrueColor).then(|| {
                        app.seed_pref(|p| p.agent_screen = AgentScreen::Horizon);
                        cells(&app, 120, 40)
                    });
                    if let Some(horizon) = &horizon {
                        let reverse = "InkReverse selection";
                        assert_eq!(find(horizon, reverse), find(&none, reverse), "{flavor:?}");
                    }
                    let Some(page) = app.theme.bg.and_then(xterm) else { continue };
                    for (sgr, row) in chunk.iter().zip(&raw) {
                        let label = format!("Ink{sgr} ");
                        let authored = crate::live::parse(row)[0].runs[0].1.fg.unwrap();
                        let palette = matches!(authored, Color::Indexed(n) if n < 16)
                            || NAMED.contains(&authored);
                        if let Some(horizon) = horizon.as_ref().filter(|_| palette) {
                            // A scene keeps the terminal's palette as authored,
                            // but for an ink that vanishes on paper (T-2181).
                            let drawn = find(horizon, &label).fg;
                            let paper = fixed_rgb(bg);
                            let lost = paper
                                .is_some_and(|bg| contrast(xterm(authored).unwrap(), bg) < 1.5);
                            if lost {
                                let ratio = contrast(xterm(drawn).unwrap(), paper.unwrap());
                                assert!(ratio >= 4.5, "{flavor:?} {sgr} {drawn:?}: {ratio:.2}:1");
                            } else {
                                assert_eq!(drawn, authored, "{flavor:?} {sgr}");
                            }
                        }
                        let cell = find(&none, &label);
                        assert_eq!(cell.bg, app.theme.bg.unwrap(), "{flavor:?} {profile:?} {sgr}");
                        if cell.fg == app.theme.rest.base {
                            continue; // the page's own ink
                        }
                        let ink = xterm(cell.fg).unwrap_or_else(|| {
                            panic!("{flavor:?} {profile:?} {sgr}: {:?}", cell.fg)
                        });
                        let ratio = contrast(ink, page);
                        assert!(
                            ratio >= 1.5,
                            "{flavor:?} {profile:?} \\e[{sgr}m drawn {:?}: {ratio:.2}:1",
                            cell.fg
                        );
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// Pale code from an agent on a white terminal (T-2181), whatever the board
/// wears and whether the terminal said its colour or the OS said light. A
/// dark terminal's inks stay as authored.
#[test]
fn pale_pane_code_reads_on_a_white_terminal_and_is_untouched_on_a_dark_one() {
    use crate::live::{contrast, fixed_rgb, Live, Shot};
    use crate::theme::Ground;

    let (mut app, path) = app_live("paper-code", false);
    // A dark theme's syntax colours: string, name, comment, number, plain.
    let inks =
        [(166, 227, 161), (249, 226, 175), (150, 150, 150), (250, 179, 135), (238, 238, 238)];
    let mut raw = String::from("pane top\n");
    for (i, (r, g, b)) in inks.iter().enumerate() {
        raw.push_str(&format!("\x1b[38;2;{r};{g};{b}mCode{i} let x = 1;\x1b[0m\n"));
    }
    raw.push_str("\x1b[97mCode5 bright white\x1b[0m\n\x1b[38;5;229mCode6 cube\x1b[0m");
    let rule = "─".repeat(78);
    // The page draws its key row where the pane has a box.
    let boxed = format!("pane top\n{rule}\n❯ \n{rule}");
    let shot = |raw: &str, cursor| Shot {
        rows: crate::live::parse(raw),
        cursor,
        cols: 78,
        fg: Color::Reset,
        bg: Color::Reset,
        claude: false,
    };
    app.rich_keys = true;
    let white = Color::Rgb(255, 255, 255);
    for profile in [Profile::TrueColor, Profile::Ansi256] {
        for flavor in [Flavor::Chalk, Flavor::Graphite, Flavor::Green] {
            for (ground, asked) in [
                (Ground::Light, Some(white)),
                (Ground::Light, None),
                (Ground::Dark, Some(Color::Rgb(0, 0, 0))),
                (Ground::Dark, None),
            ] {
                app.theme = Theme::new(flavor, profile).on_terminal(None, ground);
                app.ground = ground;
                app.terminal_background = asked;
                app.live = Some(Live::fixed(uuid_n(31), shot(&raw, None)));
                let frame = cells(&app, 120, 40);
                let lines = lines_of(&frame);
                for i in 0..7 {
                    let label = format!("Code{i} ");
                    let (y, x) = lines
                        .iter()
                        .enumerate()
                        .find_map(|(y, r)| r.find(&label).map(|at| (y, r[..at].width())))
                        .unwrap_or_else(|| panic!("missing {label}: {lines:#?}"));
                    let fg = frame[(x as u16, y as u16)].fg;
                    let what = format!("{flavor:?} {profile:?} {ground:?} {asked:?} {label}{fg:?}");
                    if ground == Ground::Light {
                        let ratio = contrast(fixed_rgb(fg).expect(&what), (255, 255, 255));
                        assert!(ratio >= 4.5, "{what}: {ratio:.2}:1");
                        // Taken for white and wrong: still a mid tone on black.
                        let dark = contrast(fixed_rgb(fg).unwrap(), (0, 0, 0));
                        assert!(dark >= 2.5, "{what}: {dark:.2}:1 on black");
                    } else if let Some((r, g, b)) = inks.get(i) {
                        assert_eq!(fg, Color::Rgb(*r, *g, *b), "{what}");
                    }
                }
                app.live = Some(Live::fixed(uuid_n(31), shot(&boxed, Some((2, 2)))));
                let frame = cells(&app, 120, 40);
                let lines = lines_of(&frame);
                // The page's own words on the pane's ground, beside its key.
                let y = lines.iter().position(|r| r.contains("ask agent --")).expect("key row");
                let x = lines[y][..lines[y].find("ask agent --").unwrap()].width();
                let cell = &frame[(x as u16, y as u16)];
                assert_eq!(cell.bg, Color::Reset, "the terminal's own ground");
                if ground == Ground::Light {
                    let ratio = contrast(fixed_rgb(cell.fg).unwrap(), (255, 255, 255));
                    assert!(ratio >= 4.5, "{flavor:?} {profile:?} key row: {ratio:.2}:1");
                }
            }
        }
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
