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
