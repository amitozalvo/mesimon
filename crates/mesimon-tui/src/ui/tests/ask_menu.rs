//! The ticket page's ask field lists the agent's commands (T-1761): the
//! frames the person approved, the list hung over the field's top rule on
//! the pane's rows, the field, the delivery row and every other row as the
//! page draws them without it; the footer's Tab, Enter and Esc saying what
//! they do to the list.

use super::*;

/// R10: `/co` on the live page, 120x30. Only the rows the list covers and
/// the footer differ from the field without it.
#[test]
fn golden_ticket_slash_menu_120() {
    let (mut app, path) = app_live("tlive-slash", false);
    ask_field(&mut app, "later then", false);
    let without = render(&app, 120, 30);
    ask_field(&mut app, "/co", false);
    let lines = render(&app, 120, 30);
    let field = lines.iter().position(|l| l.starts_with(" ❯  /co")).expect("the field");
    let title = lines.iter().position(|l| l.contains("COMMANDS ∙ 1/")).expect("the list");
    assert!(title < field - 1, "above the box's top rule: {lines:#?}");
    assert!(lines[field - 1].contains(&"─".repeat(78)), "the rule stays whole: {lines:#?}");
    assert!(lines[title + 1].contains(" › /compact"), "{lines:#?}");
    assert!(lines[field - 2].contains("tab complete ∙ enter complete ∙ ↑↓ select ∙ esc close list"));
    let foot = lines.last().unwrap();
    assert!(foot.contains("enter complete") && foot.contains("esc close list"), "{foot}");
    assert!(foot.contains("tab complete"), "{foot}");
    // Every row the list does not cover is the page without it.
    for (y, (a, b)) in without.iter().zip(&lines).enumerate() {
        if (title..field - 1).contains(&y) || y == field || y == lines.len() - 1 {
            continue;
        }
        assert_eq!(a, b, "row {y} moved");
    }
    golden("ticket_slash_menu_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// R10 at 80x24: the list narrows with the field and keeps its keys.
#[test]
fn golden_ticket_slash_menu_80() {
    let (mut app, path) = app_live("tlive-slash-80", false);
    ask_field(&mut app, "/co", false);
    let lines = render(&app, 80, 24);
    assert!(lines.iter().any(|l| l.contains("COMMANDS ∙ 1/")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains(" › /compact")), "{lines:#?}");
    golden("ticket_slash_menu_80x24", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// R10: a command's values under it, `/effort `'s.
#[test]
fn golden_ticket_slash_options_120() {
    let (mut app, path) = app_live("tlive-slash-opts", false);
    ask_field(&mut app, "/effort h", false);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("/effort ∙ 1/")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains(" › high")), "{lines:#?}");
    golden("ticket_slash_options_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A name the list lacks: one row, which names no agent (T-406).
#[test]
fn an_unknown_name_says_it_goes_as_typed() {
    let (mut app, path) = app_live("tlive-slash-unknown", false);
    ask_field(&mut app, "/frobnicate", false);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("nothing in the list by that name")), "{lines:#?}");
    let foot = lines.last().unwrap();
    assert!(foot.contains("enter send") && foot.contains("esc close list"), "{foot}");
    assert!(!foot.contains("tab complete"), "nothing to complete: {foot}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The command's own hint, dim after the cursor, once its name is whole.
#[test]
fn a_whole_name_shows_its_hint_after_the_cursor() {
    let (mut app, path) = app_live("tlive-slash-hint", false);
    ask_field(&mut app, "/compact ", false);
    let lines = render(&app, 120, 30);
    let row = lines.iter().find(|l| l.starts_with(" ❯  /compact")).expect("the field");
    assert!(row.contains("/compact <optional custom summarization instructions>"), "{row}");
    assert!(!lines.iter().any(|l| l.contains("COMMANDS")), "no list: {lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Every cell of the list is on the list's own ground (the verifier's walk
/// of `981be549`): the live pane's seam row is painted after the field, and
/// the list hung over it drew one row, or its top edge, on the page's.
#[test]
fn every_cell_of_the_list_is_on_its_ground() {
    for theme in [Flavor::Graphite, Flavor::Chalk] {
        for typed in ["/", "/co", "/effort h", "/frobnicate", "look at T-17"] {
            let (mut app, path) = app_live("tlive-slash-ground", false);
            key_board(&mut app);
            app.theme = Theme::new(theme, Profile::TrueColor);
            ask_field(&mut app, typed, false);
            let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
            terminal.draw(|f| crate::ui::draw(f, &app)).unwrap();
            let buf = terminal.backend().buffer();
            let corner = |sym: &str| {
                (0..30u16)
                    .flat_map(|y| (0..120u16).map(move |x| (x, y)))
                    .find(|&(x, y)| buf[(x, y)].symbol() == sym)
                    .unwrap_or_else(|| panic!("{typed:?}: no {sym}"))
            };
            let (x0, y0) = corner("╭");
            let (x1, y1) = corner("╯");
            let ground = app.theme.tip_ground().unwrap_or(Color::Reset);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    assert_eq!(
                        buf[(x, y)].bg,
                        ground,
                        "{theme:?} {typed:?}: cell ({x}, {y}) {:?} is off the list's ground",
                        buf[(x, y)].symbol()
                    );
                }
            }
            let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
        }
    }
}

// ------------------------------------------------------ `T-` keys (T-1822)

/// The approved frames' tickets, on the live page's board: six live, two
/// archived, which the list never offers (T-1833).
fn key_board(app: &mut App) {
    let rows = [
        (1795, "Resume a prompted Codex reviewer after its worktree is reclaimed", "MERGED", false),
        (1787, "Codex reviewer loses its thread when the worktree goes", "DONE", false),
        (1761, "The ticket page's ask field lists the agent's commands", "MERGED", false),
        (1744, "Settle Claude maintenance asks", "REVIEW", false),
        (1730, "Keep linked boards from publishing at cursor zero", "TODO", false),
        (1712, "Expire superseded Claude command receipts", "BACKLOG", false),
        (1703, "Standing seat history survives a restart", "DONE", true),
        (1701, "Fix the card's age after a move", "DONE", true),
    ];
    for (n, title, column, archived) in rows {
        let mut t = ticket(n, &format!("T-{n}"), title, column, "z");
        if archived {
            t.archived = Some(mesimon_core::board::Archived {
                at: "@1000".into(),
                by: "local".into(),
                until: None,
                needs_you: false,
            });
        }
        app.board_mut().tickets.push(t);
    }
}

/// `look at T-17` on the live page, 120x30: the approved frame. Only the
/// rows the list covers and the footer differ from the field without it.
#[test]
fn golden_ticket_key_menu_120() {
    let (mut app, path) = app_live("tlive-keys", false);
    key_board(&mut app);
    // A key the board lacks: the field as the list opens on, no list.
    ask_field(&mut app, "look at T-99", false);
    assert!(app.ask_menu().is_none(), "the baseline opens no list");
    let without = render(&app, 120, 30);
    ask_field(&mut app, "look at T-17", false);
    let lines = render(&app, 120, 30);
    let field = lines.iter().position(|l| l.starts_with(" ❯  look at T-17")).expect("the field");
    let title = lines.iter().position(|l| l.contains("TICKETS ∙ 1/6")).expect("the list");
    assert!(title < field - 1, "above the box's top rule: {lines:#?}");
    assert!(lines[field - 1].contains(&"─".repeat(78)), "the rule stays whole: {lines:#?}");
    assert!(lines[title + 1].contains(" › T-1795  Resume a prompted"), "{lines:#?}");
    assert!(lines[title + 6].contains("T-1712"), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("T-1703") || l.contains("T-1701")), "archived");
    assert!(lines[field - 2].contains("tab complete ∙ enter complete ∙ ↑↓ select ∙ esc close list"));
    let foot = lines.last().unwrap();
    assert!(foot.contains("enter complete") && foot.contains("esc close list"), "{foot}");
    for (y, (a, b)) in without.iter().zip(&lines).enumerate() {
        // The field's top rule is checked too: only the list's rows, the
        // field's words and the footer differ.
        if (title..field - 1).contains(&y) || y == field || y == lines.len() - 1 {
            continue;
        }
        assert_eq!(a, b, "row {y} moved");
    }
    golden("ticket_key_menu_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The same at 80x24: the list narrows with the field, the title gives way.
#[test]
fn golden_ticket_key_menu_80() {
    let (mut app, path) = app_live("tlive-keys-80", false);
    key_board(&mut app);
    ask_field(&mut app, "look at T-17", false);
    let lines = render(&app, 80, 24);
    assert!(lines.iter().any(|l| l.contains("TICKETS ∙ 1/6")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains(" › T-1795")), "{lines:#?}");
    golden("ticket_key_menu_80x24", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A title cut where its matched word starts: the `~` marker stays the
/// title's own ink, never raised (Carbon's HOLD, finding 2).
#[test]
fn the_truncation_marker_is_never_raised() {
    let (mut app, path) = app_live("tlive-keys-cut", false);
    // At 120 columns a `DONE` row leaves the title 61 cells: the marker is
    // grapheme 60, where `fix` starts.
    let title = format!("{}fix the bug", "a ".repeat(30));
    app.board_mut().tickets.push(ticket(1799, "T-1799", &title, "DONE", "z"));
    ask_field(&mut app, "T-fix", false);
    let menu = app.ask_menu().expect("the list");
    assert_eq!(menu.rows[0].about_at, vec![60, 61, 62]);
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| crate::ui::draw(f, &app)).unwrap();
    let buf = terminal.backend().buffer();
    let row = (0..30u16)
        .find(|&y| (0..120u16).map(|x| buf[(x, y)].symbol()).collect::<String>().contains("T-1799"))
        .expect("the row");
    let line: Vec<_> = (0..120u16).map(|x| &buf[(x, row)]).collect();
    let marker = line.iter().position(|c| c.symbol() == "~").expect("the title is cut");
    assert!(
        !line[marker].modifier.contains(Modifier::BOLD),
        "the ~ marker is drawn raised: {:?}",
        line[marker]
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}
