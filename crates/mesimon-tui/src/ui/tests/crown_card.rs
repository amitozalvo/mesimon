//! The *Add a crown* card and a new crown's page (T-2079): where the card
//! stands and when it does not, its shimmer, the keys on it, its goodbye,
//! the starter offer, and `START HERE` with its examples.

use super::*;
use crate::app::RailRow;
use crate::mouse::Target;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(3_200_000) };
}

fn at(ms: u64) {
    NOW.with(|n| n.set(3_200_000 + ms));
}

type Sent = Rc<RefCell<Vec<String>>>;

fn with_card(board: Board) -> (App, Sent) {
    let (mut app, sent) =
        App::for_test_with(board, Theme::new(Flavor::Graphite, Profile::TrueColor), |_| {});
    app.seed_pref(|p| p.crown_card = true);
    app.rich_keys = true;
    at(0);
    app.now = || NOW.with(Cell::get);
    (app, sent)
}

fn empty() -> Board {
    let mut b = fixture(false);
    b.tickets.clear();
    b.sessions.clear();
    b
}

fn key(app: &mut App, code: KeyCode) {
    app.on_key(code, KeyModifiers::NONE).unwrap();
}

/// Through `on_key`, as the terminal's keys come: the card reads what a
/// person did around each one.
fn press(app: &mut App, c: char) {
    key(app, KeyCode::Char(c));
}

fn ctrl_o(app: &mut App) {
    app.on_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
}

fn has(lines: &[String], words: &str) -> bool {
    lines.iter().any(|l| l.contains(words))
}

fn spot(app: &App, want: Target) -> (u16, u16) {
    let hits = app.hits.borrow();
    for y in 0..60 {
        for x in 0..200 {
            if let crate::mouse::Hit::Spot(s) = hits.at(x, y) {
                if s.target == want {
                    return (x, y);
                }
            }
        }
    }
    panic!("{want:?} is on the frame");
}

/// From the last ticket of its column, `j` walks onto the card.
fn onto_card(app: &mut App) {
    app.cursor_col = 0;
    app.cursor_row = Some(app.board.column_tickets("todo").len().saturating_sub(1));
    render(app, 120, 30);
    press(app, 'j');
    assert!(app.on_crown_card(), "{:?}", app.cursor_row);
}

fn spawns(sent: &Sent) -> usize {
    sent.borrow().iter().filter(|c| c.contains("SpawnSession")).count()
}

/// Under the tickets of the column new ones go to, in a place of its own,
/// with its key shown only under the cursor.
#[test]
fn golden_the_crown_card_at_rest_and_under_the_cursor() {
    let (mut app, _) = with_card(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    for (w, h) in [(120, 30), (80, 24)] {
        let rest = render(&app, w, h);
        assert!(has(&rest, "♛ Add a crown") && has(&rest, "CROWN"), "{rest:#?}");
        assert!(!has(&rest, "^o") && !has(&rest, "one agent runs"), "{rest:#?}");
        golden(&format!("crown_card_rest_{w}x{h}"), &rest);
    }
    onto_card(&mut app);
    for (w, h) in [(120, 30), (80, 24)] {
        let on = render(&app, w, h);
        for words in ["^o", "one agent runs the rest", "enter make a crown", "d delete"] {
            assert!(has(&on, words), "{words}: {on:#?}");
        }
        golden(&format!("crown_card_on_{w}x{h}"), &on);
    }
    let (app, _) = with_card(empty());
    golden("crown_card_empty_board_80x24", &render(&app, 80, 24));
}

/// Gone with the preference, a crown now or ever, tools off, the practice
/// board and a column too short for it.
#[test]
fn the_card_stands_only_where_a_crown_could_be_made_and_never_was() {
    let (app, _) = with_card(fixture(false));
    assert!(has(&render(&app, 120, 30), "Add a crown"));
    assert!(!has(&render(&app, 60, 12), "Add a crown"), "no room");
    let hidden = |shape: &dyn Fn(&mut App)| {
        let (mut app, _) = with_card(fixture(false));
        shape(&mut app);
        !has(&render(&app, 120, 30), "Add a crown")
    };
    assert!(hidden(&|a| a.seed_pref(|p| p.crown_card = false)));
    assert!(hidden(&|a| a.board_mut().crown = Some(ulid_n(1))));
    assert!(hidden(&|a| a.board_mut().had_crown = true));
    assert!(hidden(&|a| a.board_mut().mcp_tools = false));
    assert!(hidden(&|a| a.set_practice(true)));
}

/// The shimmer calls a person over and stops once they came. A board that
/// opened with its cursor there has not been walked to.
#[test]
fn the_shimmer_runs_until_the_cursor_is_walked_onto_the_card() {
    let inks = |app: &App, ms: u64| {
        at(ms);
        let buf = cells(app, 120, 30);
        let y = lines_of(&buf).iter().position(|l| l.contains("Add a crown")).unwrap() as u16;
        (0..24).map(|x| (buf[(x, y)].fg, buf[(x, y)].bg)).collect::<Vec<_>>()
    };
    let (mut app, _) = with_card(fixture(false));
    assert_ne!(inks(&app, 600), inks(&app, 900), "it moves");
    onto_card(&mut app);
    assert_eq!(inks(&app, 600), inks(&app, 900), "walked onto: still");
    press(&mut app, 'k');
    assert!(!app.on_crown_card());
    assert_eq!(inks(&app, 600), inks(&app, 900), "and still once left");

    // The empty board opens on it.
    let (mut app, _) = with_card(empty());
    render(&app, 120, 30);
    assert!(app.on_crown_card(), "landed by default");
    assert_ne!(inks(&app, 600), inks(&app, 900), "landing is not a visit");
    press(&mut app, 'l');
    assert_ne!(inks(&app, 600), inks(&app, 900));
    press(&mut app, 'h');
    assert!(app.on_crown_card());
    assert_eq!(inks(&app, 600), inks(&app, 900), "walking back is");
}

/// `d` arms and `d` deletes, saved at once; the card says its goodbye and
/// goes by the clock or by any key, and a third `d` takes nothing with it.
#[test]
fn d_d_on_the_card_says_goodbye_and_deletes_no_ticket() {
    let (mut app, _) = with_card(fixture(false));
    onto_card(&mut app);
    press(&mut app, 'd');
    assert!(app.crown_card_doomed() && app.prefs.crown_card);
    assert!(has(&render(&app, 120, 30), "d again deletes"), "{:#?}", render(&app, 120, 30));
    press(&mut app, 'd');
    assert!(!app.prefs.crown_card, "saved with the second d");
    for (w, h) in [(120, 30), (80, 24)] {
        let bye = render(&app, w, h);
        assert!(has(&bye, "You can crown") && has(&bye, "^o."), "{bye:#?}");
        golden(&format!("crown_card_bye_{w}x{h}"), &bye);
    }
    let tickets = app.board.tickets.len();
    press(&mut app, 'd');
    assert_eq!(app.scope(), mesimon_core::keymap::Scope::Board, "the third d is the goodbye's");
    assert!(!has(&render(&app, 120, 30), "You can crown any ticket"));
    assert!(app.selected_ticket().is_some(), "the cursor is back on a ticket");
    assert_eq!(app.board.tickets.len(), tickets);

    let (mut app, _) = with_card(fixture(false));
    onto_card(&mut app);
    press(&mut app, 'd');
    press(&mut app, 'd');
    at(2_400);
    app.pump().unwrap();
    assert!(has(&render(&app, 120, 30), "You can crown any ticket"));
    at(2_950);
    app.pump().unwrap();
    assert!(!has(&render(&app, 120, 30), "You can crown any ticket"));
}

/// The card is the foot of its column: `j` there stays, and `k` goes back up.
/// With a column stacked under its own, `j` goes on to that one's header.
#[test]
fn j_on_the_card_stays_and_never_bounces_to_a_ticket() {
    let (mut app, _) = with_card(fixture(false));
    onto_card(&mut app);
    for _ in 0..3 {
        press(&mut app, 'j');
        assert!(app.on_crown_card(), "{:?}", app.cursor_row);
    }
    key(&mut app, KeyCode::Down);
    assert!(app.on_crown_card());
    press(&mut app, 'k');
    assert_eq!(app.selected_ticket().map(|t| t.id), Some(ulid_n(2)));

    let (mut app, _) = with_card(empty());
    render(&app, 120, 30);
    press(&mut app, 'j');
    assert!(app.on_crown_card(), "the empty column's too");

    let (mut app, _) = with_card(stacked_pair(2));
    onto_card(&mut app);
    press(&mut app, 'j');
    assert_eq!((app.cursor_col, app.cursor_row), (1, None), "the lower column's header");
}

/// `fixture` with `later` under `todo` in one place, `n` tickets in it.
fn stacked_pair(n: u128) -> Board {
    let mut b = fixture(false);
    let mut later = Column::new("later", "00");
    later.settings.stacked = true;
    b.columns.push(later);
    for i in 0..n {
        let id = 100 + i;
        b.tickets.push(ticket(id, &format!("T-{id}"), "Later work", "later", &format!("{i:02}")));
    }
    b
}

/// At every height, alone and in a stacked pair, the cursor stands on the
/// card exactly where the frame drew it: Enter makes no crown from a card
/// nobody can see, and a frame that takes the card's rows away takes the
/// cursor back to a ticket.
#[test]
fn the_cursor_never_rests_on_a_card_that_is_not_drawn() {
    let boards = [fixture(false), empty(), stacked_pair(0), stacked_pair(2), stacked_pair(12)];
    let (mut shown, mut hidden) = (0, 0);
    for (which, board) in boards.into_iter().enumerate() {
        for h in 12..34 {
            let (mut app, sent) = with_card(board.clone());
            app.cursor_col = 0;
            app.cursor_row = None;
            render(&app, 120, h);
            for _ in 0..4 {
                press(&mut app, 'j');
                let drawn = has(&render(&app, 120, h), "Add a crown");
                let at = format!("board {which} at {h}: {:?}", (app.cursor_col, app.cursor_row));
                assert!(drawn || !app.at_crown_card(), "{at}");
                if app.on_crown_card() {
                    break;
                }
            }
            if app.on_crown_card() {
                shown += 1;
                // The terminal shrinks under it.
                render(&app, 120, 12);
                if !has(&render(&app, 120, 12), "Add a crown") {
                    app.pump().unwrap();
                    assert!(!app.at_crown_card());
                    key(&mut app, KeyCode::Enter);
                    assert!(!sent.borrow().iter().any(|c| c.contains("NewCrown")));
                }
            } else if !has(&render(&app, 120, h), "Add a crown") {
                hidden += 1;
            }
        }
    }
    assert!(shown > 20 && hidden > 5, "both happen: {shown} shown, {hidden} hidden");
}

/// Any other key after the first `d` keeps the card, and Esc on it is the
/// board's own.
#[test]
fn the_card_keeps_the_boards_esc_and_a_cancelled_d() {
    let (mut app, _) = with_card(fixture(false));
    onto_card(&mut app);
    press(&mut app, 'd');
    key(&mut app, KeyCode::Esc);
    assert!(app.on_crown_card() && app.prefs.crown_card);
    key(&mut app, KeyCode::Esc);
    assert!(matches!(app.mode, Mode::Menu { .. }), "{:?}", app.mode);
}

/// Enter on the card, `^o` on it and `^o` in an empty column all make a
/// crown named Crown, offer the playbook and then open its page with the
/// box closed. No agent starts.
#[test]
fn enter_and_ctrl_o_make_a_crown_and_open_its_page() {
    let roads: [fn(&mut App); 3] = [
        |app| {
            onto_card(app);
            key(app, KeyCode::Enter);
        },
        |app| {
            onto_card(app);
            ctrl_o(app);
        },
        |app| {
            app.seed_pref(|p| p.crown_card = false);
            app.cursor_col = 0;
            app.cursor_row = None;
            ctrl_o(app);
        },
    ];
    for (i, road) in roads.into_iter().enumerate() {
        let mut b = fixture(false);
        if i == 2 {
            b.tickets.retain(|t| t.column != "todo");
        }
        let (mut app, sent) = with_card(b);
        render(&app, 120, 30);
        road(&mut app);
        let crown = app.board.crown_holder().expect("a crown").clone();
        assert_eq!((crown.title.as_str(), crown.column.as_str()), ("Crown", "CROWN"), "road {i}");
        assert!(matches!(app.mode, Mode::CrownOffer { .. }), "road {i}: {:?}", app.mode);
        assert!(matches!(app.screen, Screen::Board), "the offer first");
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == crown.id));
        assert_eq!(app.mode, Mode::Normal, "the box is not opened");
        assert_eq!(spawns(&sent), 0, "no agent");
    }
}

/// `^o` on a ticket is about that ticket, and with a crown on the board and
/// no ticket under the cursor it is nothing.
#[test]
fn ctrl_o_on_a_ticket_crowns_it_and_makes_no_second_crown() {
    let (mut app, sent) = with_card(fixture(false));
    app.seed_pref(|p| p.crown_offer = false);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    ctrl_o(&mut app);
    assert_eq!(app.board.crown, Some(ulid_n(3)));
    assert!(matches!(app.screen, Screen::Board), "no page of its own accord");
    app.board_mut().tickets.retain(|t| t.column != "todo");
    app.cursor_col = 0;
    app.cursor_row = None;
    ctrl_o(&mut app);
    assert_eq!(app.board.crown, Some(ulid_n(3)));
    assert!(!sent.borrow().iter().any(|c| c.contains("NewCrown")));
}

/// A click selects the card, as a ticket's first does, and the second makes
/// the crown.
#[test]
fn a_second_click_on_the_card_makes_the_crown() {
    let (mut app, _) = with_card(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    render(&app, 120, 30);
    let here = spot(&app, Target::CrownCard);
    click(&mut app, here);
    assert!(app.on_crown_card() && app.board.crown.is_none());
    render(&app, 120, 30);
    let here = spot(&app, Target::CrownCard);
    click(&mut app, here);
    assert!(app.board.crown.is_some());
}

/// A crown nobody has started, on its page.
fn new_crown(board: Board, w: u16, h: u16) -> (App, Sent, ulid::Ulid) {
    let (mut app, sent) = with_card(board);
    app.seed_pref(|p| p.crown_offer = false);
    render(&app, w, h);
    app.cursor_col = 0;
    let n = app.board.column_tickets("todo").len();
    app.cursor_row = Some(n);
    ctrl_o(&mut app);
    let id = app.board.crown.expect("crowned");
    assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == id));
    app.status.clear();
    (app, sent, id)
}

#[test]
fn golden_start_here_on_an_empty_board_and_on_one_with_tickets() {
    for (name, board) in [("empty", empty()), ("busy", fixture(false))] {
        for (w, h) in [(120, 30), (80, 24)] {
            let (mut app, _, _) = new_crown(board.clone(), w, h);
            let page = render(&app, w, h);
            assert!(has(&page, "START HERE") && !has(&page, "PREVIEW"), "{page:#?}");
            assert!(has(&page, "proposes changes to the board"), "{page:#?}");
            assert!(has(&page, "Suggest columns, merge rules and helpers for this project."));
            assert_eq!(has(&page, "Break this goal into tickets: …"), name == "empty");
            assert_eq!(has(&page, "Look through TODO and tell me"), name == "busy");
            assert!(!page.iter().any(|l| l.contains("~ ")), "nothing cut: {page:#?}");
            golden(&format!("start_here_{name}_{w}x{h}"), &page);
            app.on_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
            key(&mut app, KeyCode::Up);
            key(&mut app, KeyCode::Up);
            golden(&format!("start_here_{name}_picked_{w}x{h}"), &render(&app, w, h));
        }
    }
}

fn typed(app: &App) -> String {
    match &app.mode {
        Mode::Input { purpose: InputPurpose::Prompt { .. }, buffer } => buffer.as_str().into(),
        other => panic!("the box is open: {other:?}"),
    }
}

/// The arrows and a click write an example in the box and send nothing; the
/// person's own words come back a step past either end.
#[test]
fn an_example_fills_the_box_and_only_enter_sends_it() {
    let (mut app, sent, _) = new_crown(fixture(false), 120, 30);
    let asked = |sent: &Sent| sent.borrow().iter().filter(|c| c.contains("Prompt")).count();
    app.on_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
    assert_eq!(typed(&app), "");
    for c in "mine".chars() {
        press(&mut app, c);
    }
    key(&mut app, KeyCode::Up);
    assert_eq!(typed(&app), "Suggest columns, merge rules and helpers for this project.");
    key(&mut app, KeyCode::Up);
    assert_eq!(typed(&app), "Work through TODO. Ask me only when you need a decision.");
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    assert_eq!(typed(&app), "mine", "past the first: the draft");
    key(&mut app, KeyCode::Down);
    assert_eq!(typed(&app), "Look through TODO and tell me what to start first.");
    press(&mut app, '!');
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Up);
    assert!(typed(&app).ends_with("start first.!"), "edited, it is theirs: {}", typed(&app));
    key(&mut app, KeyCode::Esc);

    let (mut app, _, _) = {
        let (app, _, id) = new_crown(fixture(false), 120, 30);
        (app, (), id)
    };
    render(&app, 120, 30);
    let here = spot(&app, Target::Example(1));
    click(&mut app, here);
    assert_eq!(typed(&app), "Work through TODO. Ask me only when you need a decision.");
    render(&app, 120, 30);
    let here = spot(&app, Target::Example(0));
    click(&mut app, here);
    assert_eq!(typed(&app), "Look through TODO and tell me what to start first.");
    assert_eq!((asked(&sent), spawns(&sent)), (0, 0), "nothing sent");
}

/// The third example is about proposals, and goes where they are off. The
/// whole of it goes once the crown has an agent.
#[test]
fn the_examples_follow_the_board_and_leave_with_the_first_start() {
    let (mut app, _, id) = new_crown(empty(), 120, 30);
    assert_eq!(app.crown_examples(id)[0], "Break this goal into tickets: ");
    app.board_mut().crown_proposes = false;
    assert_eq!(app.crown_examples(id).len(), 2);
    assert!(!has(&render(&app, 120, 30), "proposes changes"));
    app.board_mut().crown_proposes = true;
    app.board_mut().sessions.push(session(9, id, SessionKind::Claude, SessionState::Running));
    assert!(app.crown_examples(id).is_empty());
    assert!(!has(&render(&app, 120, 30), "START HERE"));
}

/// Enter on `+ agent session` starts the agent and stays on the page, on
/// any ticket; the next one, on its session's row, goes in. A new crown's
/// title is sent, for it to greet with; an ordinary ticket's waits.
#[test]
fn the_first_enter_starts_and_stays_and_the_second_opens_the_session() {
    for crown in [false, true] {
        let (mut app, sent, id) = if crown {
            new_crown(fixture(false), 120, 30)
        } else {
            let (mut app, sent) = with_card(fixture(false));
            app.board_mut().sessions.clear();
            app.open_page(ulid_n(2));
            (app, sent, ulid_n(2))
        };
        assert!(matches!(app.rail_row(), Some(RailRow::NewAgent)), "crown {crown}");
        key(&mut app, KeyCode::Enter);
        app.refresh().unwrap();
        assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == id));
        assert!(
            sent.borrow()
                .iter()
                .any(|c| c.contains("SpawnSession")
                    && c.contains(&format!("submit_prompt: {crown}"))),
            "{:?}",
            sent.borrow()
        );
        let focused = |sent: &Sent| sent.borrow().iter().any(|c| c.contains("Focus"));
        assert!(!focused(&sent), "crown {crown}: {:?}", sent.borrow());
        assert!(matches!(app.rail_row(), Some(RailRow::Session(_))), "on its row");
        key(&mut app, KeyCode::Enter);
        assert!(focused(&sent), "crown {crown}: the second goes in: {:?}", sent.borrow());
    }
}

/// A crown with words of the person's on it is started like any ticket.
#[test]
fn only_the_boards_own_crown_ticket_is_sent_to_greet() {
    let (mut app, _, id) = new_crown(fixture(false), 120, 30);
    assert!(app.greets_on_start(id));
    app.board_mut().ticket_mut(id).unwrap().title = "Ship the beta".into();
    assert!(!app.greets_on_start(id));
}

/// The box under the examples asks what the crown should do: Enter with
/// nothing in it, or only blanks, starts nothing, sends nothing and leaves
/// it open. With the box closed Enter starts the crown.
#[test]
fn enter_on_an_empty_box_under_start_here_does_nothing() {
    for (w, h) in [(120, 30), (80, 24)] {
        let (mut app, sent, _) = new_crown(empty(), w, h);
        let started =
            |s: &Sent| s.borrow().iter().any(|c| c.contains("Prompt") || c.contains("Spawn"));
        app.on_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
        assert!(has(&render(&app, w, h), "what should it do?"));
        key(&mut app, KeyCode::Enter);
        assert_eq!(typed(&app), "", "still open");
        press(&mut app, ' ');
        key(&mut app, KeyCode::Enter);
        assert_eq!(typed(&app), " ");
        assert!(!started(&sent), "{:?}", sent.borrow());
        press(&mut app, 'x');
        key(&mut app, KeyCode::Enter);
        assert!(started(&sent), "words go: {:?}", sent.borrow());

        let (mut app, sent, _) = new_crown(empty(), w, h);
        key(&mut app, KeyCode::Enter);
        assert!(started(&sent), "closed, Enter starts it");
    }
}

/// On a narrow terminal the page of a crown nobody has started opens on
/// `START HERE` every time, not only as it is made; Esc goes to the list and
/// then to the board. Once it has an agent its page opens as any does.
#[test]
fn a_narrow_page_reopens_on_start_here_until_the_crown_has_an_agent() {
    let (mut app, _, id) = new_crown(fixture(false), 80, 24);
    for visit in 0..3 {
        assert!(has(&render(&app, 80, 24), "START HERE"), "visit {visit}");
        key(&mut app, KeyCode::Esc);
        // The rail slides back in.
        render(&app, 80, 24);
        at(1_000 * (visit + 1));
        let list = render(&app, 80, 24);
        assert!(has(&list, "SESSIONS") && !has(&list, "START HERE"), "{list:#?}");
        key(&mut app, KeyCode::Esc);
        assert!(matches!(app.screen, Screen::Board));
        render(&app, 80, 24);
        assert_eq!(app.selected_ticket().map(|t| t.id), Some(id));
        key(&mut app, KeyCode::Enter);
    }
    key(&mut app, KeyCode::Esc);
    key(&mut app, KeyCode::Esc);
    let mut rec = session(
        9,
        id,
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::EndTurn },
    );
    rec.transcript_path = Some("/nowhere.jsonl".into());
    app.board_mut().sessions.push(rec);
    app.open_page(id);
    assert!(!app.page_full(), "with an agent, its list");

    // Beside the rail there is room: nothing opens full screen.
    let (mut app, _, id) = new_crown(fixture(false), 120, 30);
    key(&mut app, KeyCode::Esc);
    app.open_page(id);
    assert!(!app.page_full() && has(&render(&app, 120, 30), "START HERE"));
}

/// The smallest terminal has every example whole.
#[test]
fn golden_start_here_fits_the_smallest_terminal() {
    for (name, board) in [("empty", empty()), ("busy", fixture(false))] {
        let (mut app, _, _) = new_crown(board, 60, 20);
        let page = render(&app, 60, 20);
        assert!(!page.iter().any(|l| l.trim_end().ends_with('~')), "nothing cut: {page:#?}");
        assert!(has(&page, " project."), "the last one's last words: {page:#?}");
        golden(&format!("start_here_{name}_60x20"), &page);
        let here = spot(&app, Target::Example(2));
        click(&mut app, here);
        assert!(typed(&app).starts_with("Suggest columns"));
        assert!(has(&render(&app, 60, 20), " project."), "picked, under the open box");
    }
}

/// A folded TODO shows no card, so the card stands under the first open
/// column that takes new tickets, and the crown it makes goes there too.
#[test]
fn a_folded_column_gives_the_card_to_the_next_open_one() {
    let mut board = fixture(false);
    board.column_mut("todo").unwrap().settings.collapsed = true;
    let (mut app, _) = with_card(board);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "Add a crown"), "{lines:#?}");
    let (host, _) = app.crown_card().expect("a host");
    assert_ne!(app.columns()[host], "todo");
    app.seed_pref(|p| p.crown_offer = false);
    app.cursor_col = host;
    app.cursor_row = Some(app.board.column_tickets(&app.columns()[host]).len());
    ctrl_o(&mut app);
    let crown = app.board.crown.expect("crowned");
    assert_eq!(app.board.ticket(crown).unwrap().column, "CROWN");
    assert!(!app.board.place_pinned(&[host, host + 1]), "and it is not folded away");
}

/// An agent up with its title still in the box says so, on the wide page
/// and in the narrow list, and stops the moment a prompt reaches it.
/// The title is named only while it is known to be there.
#[test]
fn a_started_agent_says_its_title_is_typed_and_unsent() {
    let idle = SessionState::Idle { stop_reason: StopReason::Unknown };
    let (mut app, _) = with_card(fixture(false));
    app.board_mut().sessions.clear();
    let mut rec = session(31, ulid_n(2), SessionKind::Claude, idle);
    rec.typed_title = Some("Fix login redirect".into());
    rec.awaits_first_prompt = true;
    app.board_mut().sessions.push(rec);
    app.page_on_session(ulid_n(2), uuid_n(31));
    let pane = |words: &str| {
        let rule = "─".repeat(78);
        let rows = format!("{rule}\n❯ {words}\n{rule}\n  ? for shortcuts");
        let x = 2 + words.chars().count() as u16;
        crate::live::Live::fixed(
            uuid_n(31),
            crate::live::Shot {
                rows: crate::live::parse(&rows),
                cols: 78,
                cursor: Some((x, 1)),
                ..Default::default()
            },
        )
    };
    let whole = "title typed, unsent ∙ enter opens the session";
    // Narrow, nothing of the pane is read: the record says it.
    let list = render(&app, 80, 24);
    assert!(has(&list, whole), "{list:#?}");
    golden("title_unsent_80x24", &list);
    // Wide, the window shows the box.
    app.live = Some(pane("Fix login redirect"));
    let page = render(&app, 120, 30);
    assert_eq!(page.iter().filter(|l| l.contains(whole)).count(), 1, "{page:#?}");
    assert_eq!(page.iter().filter(|l| l.contains("title typed, unsent")).count(), 2, "and its row");
    golden("title_unsent_120x30", &page);

    // The person cleared the box, or wrote something else in it.
    for words in ["", "Something else"] {
        app.live = Some(pane(words));
        let page = render(&app, 120, 30);
        assert!(!has(&page, "title typed"), "{words:?}: {page:#?}");
        assert!(has(&page, "nothing sent yet ∙ enter opens the session"), "{words:?}: {page:#?}");
    }
    // They have been in the pane, and this frame cannot see its box.
    app.live = None;
    app.board_mut().sessions[0].title_opened = true;
    let list = render(&app, 80, 24);
    assert!(!has(&list, "title typed") && has(&list, "nothing sent yet"), "{list:#?}");
    app.live = Some(pane("Fix login redirect"));
    assert!(has(&render(&app, 120, 30), whole), "seen in its box, it is there");

    // The open field's Enter sends, so the line stops naming the other one.
    app.on_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
    let asking = render(&app, 120, 30);
    assert!(has(&asking, "title typed, unsent") && !has(&asking, whole), "{asking:#?}");
    key(&mut app, KeyCode::Esc);

    // A prompt reached it: the daemon says so, and nothing is left of it.
    let rec = &mut app.board_mut().sessions[0];
    rec.awaits_first_prompt = false;
    rec.state = SessionState::Running;
    for (w, h) in [(120, 30), (80, 24)] {
        let page = render(&app, w, h);
        assert!(!has(&page, "title typed") && !has(&page, "nothing sent yet"), "{page:#?}");
    }
}
