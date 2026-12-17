//! Claude Code's companion (`/buddy`) beside the composer (T-1874): the
//! crown's pane on this board, captured with `capture-pane -e` on Claude
//! Code 2.1.347 at 151 columns, its words neutral. The duck stands at the
//! box's right, so the box's rules stop short of the edge with its art past
//! them, and its name sits on the mode row under it.
use super::*;

const PANE: &str = include_str!("../../../testdata/panes/claude_buddy_151.ansi");
/// The `❯` row.
const PROMPT: u16 = 5;

fn buddy_shot() -> crate::live::Shot {
    crate::live::Shot {
        rows: crate::live::parse(PANE.trim_end_matches('\n')),
        cols: 151,
        cursor: Some((2, PROMPT)),
        claude: true,
        ..Default::default()
    }
}

/// The companion's rows as the pane holds them, from the hat to the name,
/// its inner spaces no-break ones.
const DUCK: [&str; 6] = ["[___]", "__", "<(◉\u{a0})___", "(\u{a0}\u{a0}._>", "`--´", "duck"];

/// The column `word` starts at on `line`, in cells.
fn column(line: &str, word: &str) -> Option<usize> {
    line.find(word).map(|b| line[..b].width())
}

#[test]
fn the_box_beside_the_companion_is_read_without_it() {
    let shot = buddy_shot();
    // The rules with the duck past them are the box's rules: Claude Code's
    // box, not a lone prompt row the page frames with rules of its own.
    assert_eq!(shot.box_rows(), Some((4, 6)));
    assert_eq!(shot.beside_box(), Some(137));
    // The placeholder, with the cursor parked before it, is no words, and
    // the duck on the prompt row is none either.
    assert_eq!(shot.box_text(), None);
    let mut typed = shot.clone();
    typed.cursor = Some((40, PROMPT));
    assert_eq!(typed.box_text().as_deref(), Some("Summarise what changed today"));
}

/// The page at a zone as wide as the pane (188 columns: 151 for the pane):
/// the closed box keeps its three rows, its rule at the box's own width,
/// and every row of the duck stands where the pane has it, its name under
/// it though the mode row's key hint went. Open, the field is typed in the
/// box's columns and no row moves.
#[test]
fn the_companion_beside_the_closed_box_is_drawn_as_the_pane_has_it() {
    let (mut app, path) = app_live("tlive-buddy", false);
    app.live = Some(crate::live::Live::fixed(uuid_n(31), buddy_shot()));
    let lines = render(&app, 188, 40);
    let raw: Vec<String> = buddy_shot().rows.iter().map(|r| r.text.clone()).collect();
    let hat = lines.iter().position(|l| l.contains("[___]")).expect("the hat: {lines:#?}");
    // The page draws the pane one column in.
    for (k, part) in DUCK.iter().enumerate() {
        let want =
            column(&raw[3 + k], part).unwrap_or_else(|| panic!("{part} in the pane: {raw:#?}")) + 1;
        assert_eq!(column(&lines[hat + k], part), Some(want), "{part}: {lines:#?}");
    }
    // One rule, the box's: hyphens to its own right edge, none under it.
    let rule = &lines[hat + 1];
    assert_eq!(rule.trim_end_matches(|c| c != '-').width(), 138, "{rule:?}");
    assert!(!lines[hat + 2].contains('-') && !lines[hat + 3].contains('-'), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("shift+tab to cycle")), "{lines:#?}");

    ask_field(&mut app, "later then", true);
    let open = render(&app, 188, 40);
    assert!(open[hat + 2].starts_with(" ❯ later then"), "{open:#?}");
    for (k, part) in DUCK.iter().enumerate() {
        assert_eq!(column(&open[hat + k], part), column(&lines[hat + k], part), "{open:#?}");
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// At 120 columns the zone is 87 wide and the capture, from before the
/// fit, 151: the duck is past the zone, and the closed box is its one
/// rule, as any box's. Before T-1874 the rules with the duck past them
/// read as no rules, the prompt row as Codex's, and the page drew three
/// rules stacked.
#[test]
fn a_companion_past_the_zone_leaves_the_closed_box_one_rule() {
    let (mut app, path) = app_live("tlive-buddy-narrow", false);
    app.live = Some(crate::live::Live::fixed(uuid_n(31), buddy_shot()));
    let lines = render(&app, 120, 40);
    let rules: Vec<usize> = (0..lines.len())
        .filter(|&i| {
            lines[i].trim_start().starts_with("──") || lines[i].trim_start().starts_with("--")
        })
        .collect();
    assert_eq!(rules.len(), 1, "{lines:#?}");
    assert!(lines[rules[0] + 1].contains("~/code/mesimon"), "{lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The duck whole on `lines`: each of its rows on the row under the last,
/// at the column the pane has it, the page one column in.
fn assert_whole_duck(lines: &[String], why: &str) {
    let raw: Vec<String> = buddy_shot().rows.iter().map(|r| r.text.clone()).collect();
    let hat = lines
        .iter()
        .position(|l| l.contains("[___]"))
        .unwrap_or_else(|| panic!("{why}: the hat: {lines:#?}"));
    for (k, part) in DUCK.iter().enumerate() {
        let want = column(&raw[3 + k], part).expect("in the pane") + 1;
        assert_eq!(column(&lines[hat + k], part), Some(want), "{why}: {part}: {lines:#?}");
    }
}

/// Round 1, blocker 1: a field that grows past one line moves the box's
/// columns down and leaves the art where it is, and a queue taller than the
/// box takes the art of the rows under it: the duck is never cut by a blank
/// row.
#[test]
fn a_growing_field_or_a_tall_queue_leaves_the_duck_whole() {
    let (mut app, path) = app_live("tlive-buddy-grow", false);
    app.live = Some(crate::live::Live::fixed(uuid_n(31), buddy_shot()));
    ask_field(&mut app, "first line\nsecond line", true);
    let open = render(&app, 188, 40);
    assert!(open.iter().any(|l| l.contains("second line")), "{open:#?}");
    assert_whole_duck(&open, "two lines open");

    let (mut app, queued) = app_live("tlive-buddy-queued", false);
    app.live = Some(crate::live::Live::fixed(uuid_n(31), buddy_shot()));
    let words = "commit it, then rebase onto main and run cargo ut and the hook e2e; \
                 if any of them fails, say which and stop there, and do not push anything";
    app.pending = vec![queued_words(3, &["T-3"], &format!("{words} {words}"))];
    let closed = render(&app, 188, 40);
    let y = closed.iter().position(|l| l.contains("queued ∙")).expect("the queue's row");
    assert!(
        closed[y - 2].contains("commit it") || closed[y - 3].contains("commit it"),
        "{closed:#?}"
    );
    assert_whole_duck(&closed, "a queue of three rows");
    assert!(closed[y + 1].contains("~/code/mesimon"), "the footer under the queue: {closed:#?}");
    for p in [path, queued] {
        let _ = std::fs::remove_dir_all(p.parent().expect("dir"));
    }
}

/// Round 1, blocker 2: a zone wider than the box but narrower than the art
/// (177 and 181 columns: 140 and 144 for the pane) closes the box to one
/// rule across the pane, as with no room at all: the art of the box's own
/// rows goes with them. The rows over and under the box are drawn as the
/// pane has them, as before the companion (round 2).
#[test]
fn a_zone_narrower_than_the_art_closes_the_box_to_one_rule() {
    let (mut app, path) = app_live("tlive-buddy-tight", false);
    app.live = Some(crate::live::Live::fixed(uuid_n(31), buddy_shot()));
    for w in [177, 181] {
        let lines = render(&app, w, 40);
        let rules: Vec<&String> =
            lines.iter().filter(|l| l.trim_start().starts_with("--")).collect();
        assert_eq!(rules.len(), 1, "{w}: {lines:#?}");
        assert!(rules[0].trim().width() > 137, "{w}: across the pane: {lines:#?}");
        assert!(!rules[0].contains('_'), "{w}: {lines:#?}");
        for part in ["<(◉", "._>"] {
            assert!(!lines.iter().any(|l| l.contains(part)), "{w}: {part}: {lines:#?}");
        }
        let at = lines.iter().position(|l| l.trim_start().starts_with("--")).unwrap();
        assert!(lines[at + 1].contains("~/code/mesimon"), "{w}: {lines:#?}");
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A pane with the duck beside a box of `cols` columns, its mode row
/// `mode`, the art's offsets the 151-column capture's.
fn duck_pane(cols: usize, mode: &str) -> crate::live::Shot {
    let pad = |row: &str, at: usize| format!("{row}{}", " ".repeat(at.saturating_sub(row.width())));
    let rule = "─".repeat(cols);
    let rows = [
        "⏺ Done.".to_string(),
        String::new(),
        format!("{}[___]", " ".repeat(cols + 5)),
        format!("{rule}     __"),
        format!("{}<(◉\u{a0})___", pad("❯\u{a0}", cols + 3)),
        format!("{rule}    (\u{a0}\u{a0}._>"),
        format!("{}`--´", pad("  ~/code/mesimon | ⎇ main", cols + 4)),
        mode.to_string(),
    ];
    crate::live::Shot {
        rows: crate::live::parse(&rows.join("\n")),
        cols: (cols + 14) as u16,
        cursor: Some((2, 4)),
        claude: true,
        ..Default::default()
    }
}

/// Round 1, blocker 3: only the box's own columns lose their key hints; the
/// companion's name stays at its column even with one space before it (a
/// 55-column pane in accept-edits mode), and a pane with no companion keeps
/// its rows as they always were (`live::tests`, Codex's and agy's footers).
#[test]
fn the_companions_name_keeps_its_column_however_the_hint_before_it_goes() {
    let mode = "  ⏵⏵ accept edits on (shift+tab to cycle) \u{a0}duck\u{a0}";
    let shot = duck_pane(41, mode);
    assert_eq!(shot.beside_box(), Some(41));
    let page = shot.for_page();
    let row = &page.rows[7].text;
    assert_eq!(column(row, "duck"), column(mode, "duck"), "{row:?}");
    assert!(!row.contains("shift+tab"), "{row:?}");
    assert!(row.starts_with("  ⏵⏵ accept edits on "), "{row:?}");
}

/// Round 1, blocker 4: a pane with no companion reads its box as before.
/// A session named with two spaces is a named box, and a draft line of
/// `─`, two spaces and words neither closes it nor cuts the draft.
#[test]
fn a_pane_without_a_companion_reads_its_box_as_before() {
    let rule = "─".repeat(80);
    let named = format!("{} foo  bar ─", "─".repeat(70));
    let shot = |text: String, cursor| crate::live::Shot {
        rows: crate::live::parse(&text),
        cols: 80,
        cursor: Some(cursor),
        claude: true,
        ..Default::default()
    };
    let s = shot(format!("⏺ Done.\n{named}\n❯ held seat\n{rule}\n  ? for shortcuts"), (11, 2));
    assert_eq!((s.box_rows(), s.beside_box()), (Some((1, 3)), None));
    assert_eq!(s.box_text().as_deref(), Some("held seat"));
    let total = format!("{}  Total: 42", "─".repeat(10));
    let s = shot(format!("⏺ Done.\n{rule}\n❯ Explain this header:\n{total}\n{rule}"), (13, 3));
    assert_eq!((s.box_rows(), s.beside_box()), (Some((1, 4)), None));
    let words = format!("Explain this header: {} Total: 42", "─".repeat(10));
    assert_eq!(s.box_text(), Some(words));
}

/// Round 2: only a Claude pane is read for a companion. The captured duck
/// on a pane of another provider reads as it always has.
#[test]
fn only_a_claude_pane_is_read_for_a_companion() {
    let shot = crate::live::Shot { claude: false, ..buddy_shot() };
    assert_eq!((shot.beside_box(), shot.box_rows()), (None, Some((5, 5))));
}

/// Round 2, Astra's first input: a pasted table whose separators are
/// labelled rules round a `!` row is no box beside a companion. On Codex
/// the prompt the cursor is on is still the box; on Claude, with the
/// cursor hidden or on that prompt, the box is what it always was.
#[test]
fn a_pasted_table_is_no_companions_box() {
    let sep = "─".repeat(12);
    let table = format!("{sep} Q1  Q2 ──  Before\n!\n{sep} Q1  Q2 ──  After");
    let shot = |text: String, cursor, claude| crate::live::Shot {
        rows: crate::live::parse(&text),
        cols: 80,
        cursor,
        claude,
        ..Default::default()
    };
    let codex = shot(format!("{table}\n\n› my real draft"), Some((2, 4)), false);
    assert_eq!(codex.box_rows(), Some((4, 4)));
    for cursor in [None, Some((1, 1))] {
        let claude = shot(table.clone(), cursor, true);
        let main = shot(table.clone(), cursor, false);
        assert_eq!(claude.beside_box(), None, "{cursor:?}");
        assert_eq!(claude.box_rows(), main.box_rows(), "{cursor:?}");
    }
}

/// Round 2, Astra's fourth input: a status row with words past the box's
/// columns (141 spaces, `BUILD OK!!`) under the captured duck, in a zone of
/// 150 cells. The duck fits and is drawn whole; the row is drawn as the
/// pane has it, to the zone's edge.
#[test]
fn a_status_row_past_the_box_keeps_its_words_and_the_duck() {
    let (mut app, path) = app_live("tlive-buddy-status", false);
    let mut shot = buddy_shot();
    shot.rows.push(crate::live::parse(&format!("{}BUILD OK!!", " ".repeat(141))).remove(0));
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    let lines = render(&app, 187, 40);
    assert_whole_duck(&lines, "a status row past the box");
    let row = lines.iter().find(|l| l.contains("BUILD OK")).unwrap_or_else(|| panic!("{lines:#?}"));
    assert_eq!(column(row, "BUILD OK!"), Some(142), "{row:?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Compare all three field states with recognition off, including paint
/// and padding. The original ten closed peeks also have e60033fb's golden.
#[test]
fn panes_without_a_companion_match_the_pre_buddy_peek() {
    let rule = "─".repeat(80);
    let short = "─".repeat(12);
    let slot = "─".repeat(66);
    let cases = [
        ("menu", 80, format!("{short}  Before\n❯ 1. Keep my draft\n{short}  After")),
        ("narrow menu", 20, format!("{short}  Before\n❯ 1. Keep\n{short}  After")),
        ("draft", 80, format!("{rule}\n❯ Explain this:\n{short}  Total: 42\n{rule}\n  main")),
        ("table", 80, format!("{short} Q1  Q2 ──  Before\n!\n{short} Q1  Q2 ──  After")),
        ("labels", 80, format!("{slot}  Before\n❯ my draft\n{slot}  After")),
        ("short labels", 21, "────────  Before\n!\n────────  After".into()),
        ("corners", 80, format!("{slot}  ╭╮\n❯ my draft\n{slot}  ╰╯")),
        ("footer", 80, format!("{rule}\n❯ draft\n{rule}\n{:<70}BUILD OK!!", "? for shortcuts")),
        (
            "wide edge",
            80,
            format!("{}🐉\n› codex\n  ? for shortcuts  ⚠ 2 warnings", "x".repeat(78)),
        ),
        ("agy", 80, format!("{rule}\n> agy\n{rule}\n{:<70}auto · Pro", "? for shortcuts")),
    ];
    // A closing frame puts the rows below it through cut_hints. The
    // resulting leading '!' must never enable companion recognition.
    let dialog = "❯ Pick something\n╰────────╯\n────────  ab\n? for shortcuts  !        xy\n────────  cd\n          ef\n          \u{a0}g\u{a0}";
    let layout = |width: usize, prompt: &str| {
        let rule = "─".repeat(width - 14);
        let at = width - 12;
        format!("{rule}  ab\n{prompt:<at$}xy\n{rule}  cd\n{0:at$}ef\n{0:at$}\u{a0}g\u{a0}", "")
    };
    let art = layout(80, "!");
    let more = [
        ("hint under frame", 22, Some(3), dialog.to_owned()),
        ("hint after blank", 22, Some(3), dialog.replace("╰────────╯", "")),
        ("hidden cursor", 80, None, art.clone()),
        ("cursor elsewhere", 80, Some(3), art.clone()),
        ("option in art", 80, Some(1), layout(80, "❯ 12. Keep")),
        ("bubble", 80, Some(1), art.replace("ab", "╭╮").replace("cd", "╰╯")),
        ("pasted art", 80, Some(3), format!("{rule}\n❯ draft\n{art}\n{rule}")),
        ("short pane", 80, Some(1), art.lines().take(4).collect::<Vec<_>>().join("\n")),
        ("long draft", 80, Some(1), format!("{rule}\n❯ draft\n{}{rule}", "  more\n".repeat(14))),
        ("named", 80, Some(1), format!("{slot} my  session ─\n❯ draft\n{rule}")),
        ("ascii", 80, Some(1), "+-------+\n| words |\n+-------+".into()),
        ("wide before slot", 80, Some(1), format!("{}🐉\n› draft", "x".repeat(65))),
        ("wide at slot", 80, Some(1), format!("{}🐉\n› draft", "x".repeat(66))),
        ("combining", 80, Some(1), format!("{}e\u{301}\n› draft", "x".repeat(79))),
        ("narrow", 21, Some(1), layout(21, "!")),
    ];
    let cases = cases.map(|(name, cols, raw)| (name, cols, Some(1), raw));
    for state in ["closed", "open", "queued"] {
        let (mut app, path) = app_live("tlive-pre-buddy", false);
        if state == "open" {
            ask_field(&mut app, "first line\nsecond line", true);
        } else if state == "queued" {
            app.pending = vec![queued_words(3, &["T-3"], &vec!["ok"; 75].join(" "))];
        }
        for kind in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
            app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().kind = kind;
            let mut rows = Vec::new();
            for (i, (name, cols, cursor, raw)) in cases.iter().chain(&more).enumerate() {
                let mut peek = |claude: bool| {
                    let shot = crate::live::Shot {
                        rows: crate::live::parse(raw),
                        cols: *cols,
                        cursor: cursor.map(|y| (0, y)),
                        claude,
                        ..Default::default()
                    };
                    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
                    let frame = cells(&app, 120, 40);
                    let rect = app.live_rect.get().expect("pane peek");
                    let mut pane = ratatui::buffer::Buffer::empty(rect);
                    for y in rect.y..rect.bottom() {
                        for x in rect.x..rect.right() {
                            pane[(x, y)] = frame[(x, y)].clone();
                        }
                    }
                    pane
                };
                let mut pane = peek(kind == SessionKind::Claude);
                assert_eq!(pane, peek(false), "{kind:?} {state} {name}");
                if state != "closed" || i >= cases.len() {
                    continue;
                }
                rows.push(format!("[{name}]"));
                pane.area.y = 0;
                rows.extend(lines_of(&pane));
            }
            if state == "closed" {
                golden("pane_without_buddy_e60033fb", &rows);
            }
        }
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }
}

/// Two blank capture rows fold to one. A four-row queue over the three-row
/// box must leave the whole status row together below the duck.
#[test]
fn a_wrapped_queue_keeps_the_status_after_folded_blanks() {
    let (mut app, path) = app_live("tlive-buddy-fold", false);
    let mut shot = buddy_shot();
    shot.rows.extend(crate::live::parse(&format!("\n\n{}BUILD OK!!", " ".repeat(141))));
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    app.pending = vec![queued_words(3, &["T-3"], &vec!["ok"; 75].join(" "))];
    let lines = render(&app, 188, 40);
    let y = lines.iter().position(|l| l.contains("queued ∙")).unwrap();
    assert!(lines[y - 2].contains("ok") && lines[y - 1].contains("ok"));
    assert_whole_duck(&lines, "two queued lines");
    assert_eq!(column(&lines[y + 4], "BUILD OK!!"), Some(142), "{lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A hint comes out of the entire status row, even if the last word
/// crosses the column where the box above it ends.
#[test]
fn cutting_a_hint_keeps_the_status_and_name_whole() {
    let (mut app, path) = app_live("tlive-buddy-hint", false);
    let mut shot = buddy_shot();
    shot.rows.extend(crate::live::parse(&format!("{:<141}BUILD OK!!", "? for shortcuts")));
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    let mut actual = Vec::new();
    for w in [177, 181, 187, 188] {
        let lines = render(&app, w, 40);
        let at = |s| lines.iter().find_map(|line| column(line, s));
        actual.push((w, at("BUILD OK!!"), at("duck")));
        assert!(at("fable 6%").is_some(), "{w}: {lines:#?}");
    }
    assert_eq!(
        actual,
        [
            (177, Some(125), Some(122)),
            (181, Some(125), Some(122)),
            (187, Some(125), Some(143)),
            (188, Some(125), Some(143)),
        ]
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Even with the rest of the figure in place, an option, bubble corners
/// on the rules, or a missing name returns to the ordinary peek.
#[test]
fn only_the_captured_companion_layout_claims_the_box() {
    for (i, row) in [
        (5, format!("{:<140}<(◉\u{a0})___", "❯ 1. Keep my draft")),
        (4, format!("{}     ╭╮", "─".repeat(137))),
        (6, format!("{}     ╰╯", "─".repeat(137))),
        (8, format!("{}Before", " ".repeat(141))),
    ] {
        let mut shot = buddy_shot();
        shot.rows[i] = crate::live::parse(&row).remove(0);
        assert_eq!(shot.beside_box(), None, "{row}");
    }
}

#[test]
fn a_growing_editor_moves_the_entire_status_below_the_duck() {
    let (mut app, path) = app_live("tlive-buddy-editor", false);
    let mut shot = buddy_shot();
    let status = format!("{} BUILD OK!!", "x".repeat(140));
    shot.rows.extend(crate::live::parse(&status));
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    ask_field(&mut app, "first line\nsecond line", true);
    let lines = render(&app, 188, 40);
    assert_whole_duck(&lines, "a long status under the two-line field");
    let y = lines.iter().position(|line| line.contains("auto mode on")).unwrap();
    assert!(lines[y + 1].contains(&status), "{lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

#[test]
fn lam_alef_stays_inside_the_closed_box() {
    let (mut app, path) = app_live("tlive-buddy-lam-alef", false);
    let mut shot = buddy_shot();
    let draft = format!("❯ {}\u{0644}\u{0627}", "a".repeat(134));
    let art = "   <(◉\u{a0})___";
    let row = crate::live::parse(&format!("{draft}{art}")).remove(0);
    assert_eq!(draft.width(), 137);
    let (head, tail) = crate::live::split_row(&row, 137);
    assert_eq!((head.text, tail.text), (draft, art.to_owned()));
    shot.rows[PROMPT as usize] = row;
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    let lines = render(&app, 188, 40);
    assert_whole_duck(&lines, "Lam-Alef at the split");
    assert!(!lines.iter().any(|l| l.contains('\u{0627}')));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}
