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
