//! A column stacked under its left neighbour (T-1465): two columns in one
//! place, one above the other. The geometry, the split of the place's rows,
//! the folded pair's two-name spine, and the keys that walk and move across
//! the pair's edge.

use super::*;
use crate::mouse::{Hit, Target};

/// Six columns, TODO under BACKLOG and DONE under REVIEW, as the approved
/// frames drew them.
fn six(backlog: usize, todo: usize) -> Board {
    let mut b = Board::default();
    for (i, name) in
        ["ideas", "backlog", "todo", "in progress", "review", "done"].iter().enumerate()
    {
        b.columns.push(Column::new(*name, format!("{i}")));
    }
    for c in b.columns.iter_mut() {
        c.settings.stacked = c.name == "todo" || c.name == "done";
    }
    let mut n = 0u128;
    let mut add = |b: &mut Board, column: &str, count: usize, title: &str| {
        for i in 0..count {
            n += 1;
            let key = format!("T-{n}");
            b.tickets.push(ticket(n, &key, &format!("{title} {i:02}"), column, &format!("{i:02}")));
        }
    };
    add(&mut b, "ideas", 1, "Release beta");
    add(&mut b, "backlog", backlog, "Backlog card");
    add(&mut b, "todo", todo, "Todo card");
    add(&mut b, "in progress", 2, "Working on");
    add(&mut b, "review", 2, "In review");
    add(&mut b, "done", 3, "Finished");
    b
}

fn col(app: &App, name: &str) -> usize {
    app.columns().iter().position(|c| c == name).unwrap()
}

/// The row a column's header is drawn on, by the spots the frame left.
fn header_y(app: &App, name: &str) -> u16 {
    let spots = app.spots.borrow();
    spots.head_rows.iter().find(|(n, _)| n == name).map(|(_, r)| r.y).unwrap()
}

fn line_with(lines: &[String], needle: &str) -> Option<usize> {
    lines.iter().position(|l| l.contains(needle))
}

/// At 120 wide all six columns are open: the two pairs leave room for every
/// place, where side by side REVIEW and DONE fold to spines.
#[test]
fn golden_two_pairs_open_every_column_at_120() {
    let app = app_graphite(six(5, 2));
    let lines = render(&app, 120, 30);
    for name in ["IDEAS", "BACKLOG", "TODO", "IN PROGRESS", "REVIEW", "DONE"] {
        assert!(line_with(&lines, name).is_some(), "{name} open:\n{}", lines.join("\n"));
    }
    // The lower header stands under the upper column's cards, a blank between.
    let backlog = line_with(&lines, "BACKLOG").unwrap();
    let todo = line_with(&lines, "TODO").unwrap();
    let last = line_with(&lines, "Backlog card 04").unwrap();
    assert_eq!(backlog, 2);
    assert_eq!(todo, last + 2, "one blank between the upper's last card and the lower header");
    assert_eq!(header_y(&app, "todo") as usize, todo);
    // Each column has its own rectangle, the lower one under the upper.
    let spots = app.spots.borrow();
    let rect = |c: usize| spots.members.iter().find(|(i, _)| *i == c).unwrap().1;
    let (up, low) = (rect(col(&app, "backlog")), rect(col(&app, "todo")));
    assert_eq!((up.x, up.width), (low.x, low.width), "one place");
    assert!(up.bottom() < low.y, "the separator row is neither column's");
    // The header chip's `j` aims at the upper one first (T-681's order).
    let order: Vec<usize> = spots.columns.iter().map(|c| c.0).collect();
    assert!(order.windows(2).any(|w| w == [1, 2]), "{order:?}");
    drop(spots);
    golden("stacked_two_pairs_120x30", &lines);
}

/// The default board, nothing stacked: the place loop draws it cell for cell
/// as before, so every board golden stays.
#[test]
fn nothing_stacked_draws_the_board_as_before() {
    let mut board = six(5, 2);
    for c in board.columns.iter_mut() {
        c.settings.stacked = false;
    }
    let app = app_graphite(board);
    let lines = render(&app, 120, 30);
    let header = &lines[2];
    for name in ["IDEAS", "BACKLOG", "TODO", "IN PROGRESS"] {
        assert!(header.contains(name), "{header}");
    }
    assert!(app.spots.borrow().spines.len() == 2, "review and done fold, as today");
}

/// Both long: equal halves (the owner's call), each half its own cue.
#[test]
fn golden_both_long_share_the_place_in_halves() {
    let mut app = app_graphite(six(12, 7));
    app.cursor_col = 2;
    app.cursor_row = Some(1);
    let lines = render(&app, 120, 30);
    let todo = header_y(&app, "todo");
    // The place: rows 2..28, two kept for the footer, so 24 to share; the
    // upper takes 12, the separator then the lower header.
    assert_eq!(todo, 2 + 12 + 1, "{}", lines.join("\n"));
    let cues: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l[..l.len().min(70)].contains("↓"))
        .map(|(y, _)| y)
        .collect();
    assert_eq!(cues.len(), 2, "a cue in each half:\n{}", lines.join("\n"));
    assert!(cues[0] < todo as usize && cues[1] > todo as usize);
    assert!(line_with(&lines, "Todo card 01").is_some(), "the cursor card in view");
    golden("stacked_both_long_120x30", &lines);
}

/// The reviewer's B2: a lower column whose share is exactly enough for one
/// card draws it — the footer's rows are kept once, under the place.
#[test]
fn a_lower_column_of_one_card_draws_it_under_a_long_upper() {
    let app = app_graphite(six(12, 1));
    let lines = render(&app, 120, 20);
    assert!(line_with(&lines, "Todo card 00").is_some(), "{}", lines.join("\n"));
    let todo = header_y(&app, "todo") as usize;
    assert_eq!(line_with(&lines, "Todo card 00"), Some(todo + 2));
}

/// A folded pair is one spine carrying both names, each run its count and
/// its letters (B5), at the board's smallest height; both are bolt targets
/// and the lower run's title is the lower column's click.
#[test]
fn a_folded_pair_is_one_spine_with_both_names_at_min_height() {
    let mut board = six(5, 2);
    board.columns.iter_mut().find(|c| c.name == "review").unwrap().settings.collapsed = true;
    let app = app_graphite(board);
    let buf = cells(&app, 120, crate::layout::MIN_H);
    let spots = app.spots.borrow();
    let review = spots.spines.iter().find(|s| s.column == "review").expect("review's run");
    let done = spots.spines.iter().find(|s| s.column == "done").expect("done's run");
    assert_eq!(review.contact.0, done.contact.0, "one spine");
    assert!(review.bottom <= done.contact.1, "the upper run stops above the lower");
    let x = review.contact.0;
    let column: String =
        (0..crate::layout::MIN_H).map(|y| buf[(x, y)].symbol().to_string()).collect();
    assert!(column.contains("2 REVIEW"), "review's count, then its name: {column:?}");
    assert!(column.contains("3 DONE"), "done's count, then its name: {column:?}");
    assert_eq!(spots.head("done"), Some(done.contact), "a bolt aimed at done lands on its run");
    let done_y = done.contact.1;
    drop(spots);
    let hit = app.hits.borrow().at(x, done_y);
    assert!(
        matches!(hit, Hit::Spot(s) if s.target == Target::Column(col(&app, "done"))),
        "{hit:?}"
    );
    golden("stacked_pair_folded_120x20", &lines_of(&buf));
}

/// Narrow: the pair falls off the window as one place.
#[test]
fn golden_a_narrow_terminal_folds_the_pair_as_one() {
    let app = app_graphite(six(5, 2));
    let lines = render(&app, 100, 24);
    let spots = app.spots.borrow();
    let names: Vec<&str> = spots.spines.iter().map(|s| s.column.as_str()).collect();
    assert_eq!(names, ["review", "done"], "{}", lines.join("\n"));
    drop(spots);
    golden("stacked_narrow_100x24", &lines);
}

/// Open the column dialog on `name`'s header.
fn dialog_on(app: &mut App, name: &str) {
    app.cursor_col = col(app, name);
    app.cursor_row = None;
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::ColumnSettings { .. }));
}

fn row_of<'a>(lines: &'a [String], label: &str) -> &'a str {
    let y = lines
        .iter()
        .position(|l| unframed(l).starts_with(label))
        .unwrap_or_else(|| panic!("no {label} row:\n{}", lines.join("\n")));
    &lines[y]
}

/// The lower column's dialog: its Collapsed and Width are the pair's and
/// say so; Stack names the column it is under.
#[test]
fn golden_the_lower_columns_dialog_shows_the_shared_rows() {
    let mut app = app_graphite(six(5, 2));
    app.seed_pref(|p| p.column_widths = true);
    dialog_on(&mut app, "todo");
    let lines = render(&app, 120, 34);
    assert!(row_of(&lines, "Collapsed").contains("with backlog"));
    assert!(row_of(&lines, "Width").contains("with backlog"));
    assert!(row_of(&lines, "Stack").contains("● under backlog"));
    golden("stacked_lower_dialog_120x34", &lines);
    // The upper one's rows say which column shares them.
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    dialog_on(&mut app, "backlog");
    let lines = render(&app, 120, 34);
    assert!(row_of(&lines, "Collapsed").contains("with todo"));
    assert!(row_of(&lines, "Stack").contains("● off   ○ under ideas"));
    // The first column has no Stack row.
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    dialog_on(&mut app, "ideas");
    let lines = render(&app, 120, 34);
    assert!(!lines.iter().any(|l| unframed(l).starts_with("Stack")), "{}", lines.join("\n"));
}

/// B1: inside the dialog's 82 cells a long column name never costs Width
/// its fourth option, nor Collapsed its third: the tail is cut, or dropped,
/// first, and the Stack row's own long word does not widen the grid.
#[test]
fn a_long_column_name_never_drops_an_option() {
    let long = "a really very long column name";
    let mut board = six(5, 2);
    board.columns.iter_mut().find(|c| c.name == "backlog").unwrap().name = long.into();
    for t in board.tickets.iter_mut().filter(|t| t.column == "backlog") {
        t.column = long.into();
    }
    let mut app = app_graphite(board);
    app.seed_pref(|p| p.column_widths = true);
    dialog_on(&mut app, "todo");
    let lines = render(&app, 120, 34);
    let width = row_of(&lines, "Width");
    assert!(width.contains("○ S") && width.contains("● M") && width.contains("○ XL"), "{width}");
    let collapsed = row_of(&lines, "Collapsed");
    assert!(collapsed.contains("○ when empty"), "{collapsed}");
    assert!(collapsed.contains("with a"), "the tail cut, not gone: {collapsed}");
    // Every row keeps the frame's right edge where the dialog's other
    // rows have it.
    let edge = |row: &str| row.chars().enumerate().filter(|(_, c)| *c == '│').nth(1).map(|p| p.0);
    let frame = edge(row_of(&lines, "Sort once"));
    for label in ["Collapsed", "Width", "Stack"] {
        assert_eq!(
            edge(row_of(&lines, label)),
            frame,
            "inside the frame: {}",
            row_of(&lines, label)
        );
    }
    // The grid is the one an unstacked dialog draws: Width's options sit
    // where they always did.
    let plain_grid = {
        let mut app = app_graphite(six(5, 2));
        app.seed_pref(|p| p.column_widths = true);
        dialog_on(&mut app, "in progress");
        let lines = render(&app, 120, 34);
        row_of(&lines, "Width").find("○ XL").unwrap()
    };
    assert_eq!(width.find("○ XL").unwrap(), plain_grid);
}

/// Enter on the lower column's Collapsed writes the upper column's, and
/// Stack off unstacks the lower one: the board answers both.
#[test]
fn the_shared_rows_write_the_upper_column() {
    let mut app = app_graphite(six(5, 2));
    dialog_on(&mut app, "todo");
    let pick = |app: &mut App, verb: mesimon_core::keymap::Verb| {
        let row = mesimon_core::keymap::column_items(&app.ctx())
            .iter()
            .position(|m| m.verb == verb)
            .unwrap();
        if let Mode::ColumnSettings { idx, .. } = &mut app.mode {
            *idx = row;
        }
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    };
    pick(&mut app, mesimon_core::keymap::Verb::ColumnCollapse);
    assert!(app.board.column("backlog").unwrap().settings.collapsed, "the upper's setting");
    assert!(!app.board.column("todo").unwrap().settings.collapsed, "not the lower's own");
    assert_eq!(app.ctx().col_collapse_word, "always", "the lower's dialog reads the pair's");
    // The cursor that set it stays where it was (non-blocking catch): the
    // pair folded, but the cursor's own walk into it keeps it open.
    assert_eq!(app.cursor_col, col(&app, "todo"));
    pick(&mut app, mesimon_core::keymap::Verb::ColumnStack);
    assert!(!app.board.column("todo").unwrap().settings.stacked);
    assert_eq!(app.board.places().len(), 5, "todo alone, done still under review");
}

fn at(app: &App) -> (String, Option<usize>) {
    (app.columns()[app.cursor_col].clone(), app.cursor_row)
}

fn key(app: &mut App, c: char) {
    let mods = if c.is_ascii_uppercase() { KeyModifiers::SHIFT } else { KeyModifiers::NONE };
    app.handle_key(KeyCode::Char(c), mods).expect("key");
    // Each key sees the frame it was pressed on, as on a real screen.
    let _ = render(app, 120, 30);
}

/// `j`/`k` walk down through the pair and back: the upper's last card, the
/// lower header, its cards; `k` off the lower header is the upper's last
/// card, never the board's top row.
#[test]
fn j_and_k_walk_across_the_pair() {
    let mut app = app_graphite(six(2, 2));
    app.cursor_col = col(&app, "backlog");
    app.cursor_row = Some(1);
    let _ = render(&app, 120, 30);
    key(&mut app, 'j');
    assert_eq!(at(&app), ("todo".into(), None), "the lower header");
    key(&mut app, 'j');
    assert_eq!(at(&app), ("todo".into(), Some(0)));
    key(&mut app, 'k');
    assert_eq!(at(&app), ("todo".into(), None));
    key(&mut app, 'k');
    assert_eq!(at(&app), ("backlog".into(), Some(1)), "the upper's last card");
    // An empty upper column: its header, then the lower header.
    let mut app = app_graphite(six(0, 2));
    app.cursor_col = col(&app, "backlog");
    app.cursor_row = None;
    key(&mut app, 'j');
    assert_eq!(at(&app), ("todo".into(), None));
    key(&mut app, 'k');
    assert_eq!(at(&app), ("backlog".into(), None), "the empty upper's header");
}

/// `}` walks the column ends down through the pair (T-1777): the upper's
/// last card, the lower's first, its last, then stays; `{` walks the same
/// stops back up to the upper's first card, then stays.
#[test]
fn braces_walk_the_column_ends_across_the_pair() {
    let mut app = app_graphite(six(3, 3));
    app.cursor_col = col(&app, "backlog");
    app.cursor_row = Some(0);
    let _ = render(&app, 120, 30);
    let down = [("backlog", 2), ("todo", 0), ("todo", 2), ("todo", 2)];
    for (name, row) in down {
        key(&mut app, '}');
        assert_eq!(at(&app), (name.into(), Some(row)), "down to {name} {row}");
    }
    let up = [("todo", 0), ("backlog", 2), ("backlog", 0), ("backlog", 0)];
    for (name, row) in up {
        key(&mut app, '{');
        assert_eq!(at(&app), (name.into(), Some(row)), "up to {name} {row}");
    }
}

/// A column with nothing stacked under it has its two ends and no more:
/// the braces never step sideways.
#[test]
fn braces_stop_at_an_unstacked_columns_ends() {
    let mut app = app_graphite(six(1, 1));
    app.cursor_col = col(&app, "in progress");
    app.cursor_row = Some(0);
    let _ = render(&app, 120, 30);
    key(&mut app, '}');
    assert_eq!(at(&app), ("in progress".into(), Some(1)));
    key(&mut app, '}');
    assert_eq!(at(&app), ("in progress".into(), Some(1)), "nothing below");
    key(&mut app, '{');
    assert_eq!(at(&app), ("in progress".into(), Some(0)));
    key(&mut app, '{');
    assert_eq!(at(&app), ("in progress".into(), Some(0)), "nothing above");
}

/// An empty column's end is its header, and a one-card column is one stop:
/// the walk passes each once.
#[test]
fn braces_land_on_an_empty_header_and_pass_one_card_once() {
    let mut app = app_graphite(six(1, 0));
    app.cursor_col = col(&app, "backlog");
    app.cursor_row = Some(0);
    let _ = render(&app, 120, 30);
    key(&mut app, '}');
    assert_eq!(at(&app), ("todo".into(), None), "the empty lower's header");
    key(&mut app, '}');
    assert_eq!(at(&app), ("todo".into(), None), "nothing below it");
    key(&mut app, '{');
    assert_eq!(at(&app), ("backlog".into(), Some(0)), "the one card, once");
    key(&mut app, '{');
    assert_eq!(at(&app), ("backlog".into(), Some(0)));
}

/// On a header with cards, `}` is its last card and `{` the column above's
/// last card; the upper's header has nothing above it.
#[test]
fn braces_from_a_header() {
    let mut app = app_graphite(six(2, 3));
    app.cursor_col = col(&app, "todo");
    app.cursor_row = None;
    let _ = render(&app, 120, 30);
    key(&mut app, '}');
    assert_eq!(at(&app), ("todo".into(), Some(2)));
    app.cursor_row = None;
    key(&mut app, '{');
    assert_eq!(at(&app), ("backlog".into(), Some(1)), "the column above's last card");
    app.cursor_row = None;
    key(&mut app, '{');
    assert_eq!(at(&app), ("backlog".into(), None), "nothing above the upper");
}

/// `h`/`l` step by place: into a pair, the member level with the cursor
/// card, and the card nearest its row (B4); off a header, or into a folded
/// pair, the upper one.
#[test]
fn h_and_l_land_level_with_the_cursor() {
    let mut app = app_graphite(six(1, 3));
    let _ = render(&app, 120, 30);
    // BACKLOG holds one card, so IN PROGRESS's first card is level with it
    // and its second with TODO, whose header stands under that one card.
    app.cursor_col = col(&app, "in progress");
    app.cursor_row = Some(0);
    let _ = render(&app, 120, 30);
    key(&mut app, 'h');
    assert_eq!(at(&app), ("backlog".into(), Some(0)), "level with BACKLOG's card");
    app.cursor_col = col(&app, "in progress");
    app.cursor_row = Some(1);
    let _ = render(&app, 120, 30);
    key(&mut app, 'h');
    assert_eq!(at(&app), ("todo".into(), Some(0)), "level with TODO, its nearest card");
    // From IDEAS' card, level with BACKLOG: the upper.
    app.cursor_col = col(&app, "ideas");
    app.cursor_row = Some(0);
    let _ = render(&app, 120, 30);
    key(&mut app, 'l');
    assert_eq!(at(&app), ("backlog".into(), Some(0)));
    // `l` past the pair is IN PROGRESS, not TODO.
    key(&mut app, 'l');
    assert_eq!(at(&app).0, "in progress");
    // Back from a long upper: level with TODO's cards.
    let mut app = app_graphite(six(1, 4));
    app.cursor_col = col(&app, "todo");
    app.cursor_row = Some(2);
    let _ = render(&app, 120, 30);
    key(&mut app, 'l');
    assert_eq!(at(&app), ("in progress".into(), Some(1)), "its last card, as h/l clamp");
    let from = app.cursor_card.get().unwrap().y;
    key(&mut app, 'h');
    // TODO's index 1 would be the same index; the card nearest the row the
    // cursor stood on is its first.
    assert_eq!(at(&app), ("todo".into(), Some(0)), "level with the cursor, not its index");
    let landed = app.cursor_card.get().unwrap().y;
    assert!(landed.abs_diff(from) <= 2, "{from} → {landed}");
    // On a header there is no cursor card: the upper one.
    app.cursor_col = col(&app, "in progress");
    app.cursor_row = None;
    let _ = render(&app, 120, 30);
    key(&mut app, 'h');
    assert_eq!(at(&app).0, "backlog");
    // Into a folded pair: the upper one.
    let mut board = six(1, 3);
    board.columns.iter_mut().find(|c| c.name == "review").unwrap().settings.collapsed = true;
    let mut app = app_graphite(board);
    app.cursor_col = col(&app, "in progress");
    app.cursor_row = Some(1);
    let _ = render(&app, 120, 30);
    key(&mut app, 'l');
    assert_eq!(at(&app).0, "review");
}

/// `J` over the upper's foot lands the card at the lower's top, `K` over
/// the lower's top at the upper's foot; `H`/`L` and `>` aim by place.
#[test]
fn cards_move_across_the_pair_and_by_place() {
    let mut app = app_graphite(six(2, 2));
    app.cursor_col = col(&app, "backlog");
    app.cursor_row = Some(1);
    let id = app.selected_ticket().unwrap().id;
    let _ = render(&app, 120, 30);
    key(&mut app, 'J');
    let t = app.board.ticket(id).unwrap();
    assert_eq!(t.column, "todo");
    assert_eq!(app.board.column_tickets("todo")[0].id, id, "at the lower's top");
    app.cursor_col = col(&app, "todo");
    app.cursor_row = Some(0);
    let _ = render(&app, 120, 30);
    key(&mut app, 'K');
    assert_eq!(app.board.ticket(id).unwrap().column, "backlog");
    assert_eq!(app.board.column_tickets("backlog").last().unwrap().id, id, "at the foot");
    // `H` from the lower one is the place to the left, not its upper.
    app.cursor_col = col(&app, "todo");
    app.cursor_row = Some(0);
    let id = app.selected_ticket().unwrap().id;
    let _ = render(&app, 120, 30);
    key(&mut app, 'H');
    assert_eq!(app.board.ticket(id).unwrap().column, "ideas");
    // `>` from IN PROGRESS's card aims past it; from REVIEW `<` aims at
    // the pair's member level with the card.
    app.cursor_col = col(&app, "ideas");
    app.cursor_row = Some(0);
    let _ = render(&app, 120, 30);
    key(&mut app, '>');
    assert!(matches!(app.mode, Mode::Move { col: 1, .. }), "BACKLOG, level with it");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    app.mode = Mode::Normal;
    app.cursor_col = col(&app, "done");
    app.cursor_row = Some(0);
    let _ = render(&app, 120, 30);
    key(&mut app, '<');
    assert!(matches!(app.mode, Mode::Move { col: 3, .. }), "IN PROGRESS, the place beside");
}

/// `H`/`L` on a header step over a pair beside it whole (B3), keeping it
/// stacked; a pair member's own move unstacks its pair (the owner's call).
#[test]
fn moving_a_column_steps_over_a_pair_and_breaks_only_its_own() {
    let mut app = app_graphite(six(1, 1));
    app.cursor_col = col(&app, "ideas");
    app.cursor_row = None;
    key(&mut app, 'L');
    assert_eq!(app.columns(), ["backlog", "todo", "ideas", "in progress", "review", "done"]);
    assert_eq!(app.cursor_col, 2, "the cursor rides with it");
    assert_eq!(app.board.places().len(), 4, "both pairs stand");
    // IN PROGRESS right past REVIEW/DONE.
    app.cursor_col = col(&app, "in progress");
    app.cursor_row = None;
    key(&mut app, 'L');
    assert_eq!(app.columns(), ["backlog", "todo", "ideas", "review", "done", "in progress"]);
    assert_eq!(app.board.places().len(), 4);
    // TODO, a lower one, right: its own pair breaks, the other stands.
    app.cursor_col = col(&app, "todo");
    app.cursor_row = None;
    key(&mut app, 'L');
    assert_eq!(app.columns(), ["backlog", "ideas", "todo", "review", "done", "in progress"]);
    assert!(!app.board.column("todo").unwrap().settings.stacked);
    assert!(app.board.column("done").unwrap().settings.stacked);
}

/// The board never opens a folded pair by landing on it (T-276): the
/// launch's cursor leaves the whole place, its lower column included.
#[test]
fn the_launch_leaves_a_folded_pair_whole() {
    let mut b = Board::default();
    for (i, name) in ["a", "b", "c"].iter().enumerate() {
        b.columns.push(Column::new(*name, format!("{i}")));
    }
    b.columns[0].settings.collapsed = true;
    b.columns[1].settings.stacked = true;
    b.tickets.push(ticket(1, "T-1", "In b", "b", "a"));
    b.tickets.push(ticket(2, "T-2", "In c", "c", "a"));
    let app = app_graphite(b);
    assert_eq!(app.columns()[app.cursor_col], "c", "not b, folded with a");
}

/// A needs-you card a half hides is counted on its column's header in the
/// needs-you colour; a folded pair's run marks it on its own name.
#[test]
fn a_hidden_needs_you_card_is_marked_in_either_half() {
    let mut board = six(12, 7);
    // Backlog card 10 is ticket 12: hidden below BACKLOG's cue.
    let mut s = session(
        91,
        ulid_n(12),
        SessionKind::Claude,
        SessionState::RequiresAction { reason: Reason::Permission },
    );
    s.waiting_since = Some(1);
    board.sessions.push(s);
    let app = app_graphite(board);
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let y = header_y(&app, "backlog");
    assert!(lines[y as usize].contains("!1"), "{}", lines[y as usize]);
    let x = lines[y as usize].find("!1").unwrap() as u16;
    assert_eq!(buf[(x, y)].fg, app.theme.attn_text().fg.unwrap());
    // Folded: the mark rides DONE's run when DONE's card needs you.
    let mut board = six(1, 1);
    board.columns.iter_mut().find(|c| c.name == "review").unwrap().settings.collapsed = true;
    let done = board.tickets.iter().find(|t| t.column == "done").unwrap().id;
    let mut s = session(
        92,
        done,
        SessionKind::Claude,
        SessionState::RequiresAction { reason: Reason::Permission },
    );
    s.waiting_since = Some(1);
    board.sessions.push(s);
    let app = app_graphite(board);
    let buf = cells(&app, 120, 30);
    let spots = app.spots.borrow();
    let run = spots.spines.iter().find(|s| s.column == "done").unwrap();
    let review = spots.spines.iter().find(|s| s.column == "review").unwrap();
    let mark_y = review.bottom + 1;
    assert_eq!(buf[(run.contact.0, mark_y)].symbol(), "!", "DONE's run opens with the mark");
    assert_ne!(buf[(review.contact.0, review.contact.1 - 2)].symbol(), "!", "not REVIEW's");
}

/// A stacked member's last card keeps its second tag (T-1592): the `▀` hangs
/// in the blank row under the member, which is drawn into, not clipped.
#[test]
fn a_two_tag_card_at_the_foot_of_a_stacked_column_keeps_its_hang() {
    let mut b = six(2, 2);
    b.register_tag(1, "BUG").unwrap();
    b.register_tag(2, "UI").unwrap();
    for t in &mut b.tickets {
        if t.column == "backlog" || t.column == "todo" {
            t.set_tag(1, Some("BUG".into()));
            t.set_tag(2, Some("UI".into()));
        }
    }
    let app = app_graphite(b);
    let buf = cells(&app, 120, 30);
    for name in ["Backlog card 01", "Todo card 01"] {
        let (x, y) = (0..30u16)
            .find_map(|y| {
                let row: String = (0..120u16).map(|x| buf[(x, y)].symbol()).collect();
                row.find(name).map(|byte| (row[..byte].chars().count() as u16 - 2, y))
            })
            .unwrap_or_else(|| panic!("{name} drawn"));
        assert_eq!(buf[(x, y)].symbol(), "▁", "{name}: foot");
        assert_eq!(buf[(x, y + 1)].symbol(), "▀", "{name}: hang");
    }
}
