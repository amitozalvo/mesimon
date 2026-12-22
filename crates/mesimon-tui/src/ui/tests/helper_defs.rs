//! Settings › Helpers (T-2039): the list, a helper's page and its prompt's
//! room, driven by keys, and drawn at both sizes.

use super::*;
use crate::app::EditorPurpose;
use mesimon_core::command::{Command, Response};
use mesimon_core::helper::HelperDef;

type Sent = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

const PROMPT: &str = "Read the diff against main.\n\nSay what breaks, in a note.";

fn def(id: &str, name: &str, text: &str) -> HelperDef {
    HelperDef { id: id.into(), name: name.into(), text: text.into() }
}

fn app_with(helpers: Vec<HelperDef>) -> (App, Sent) {
    let mut b = fixture(false);
    b.helpers = helpers;
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let (mut app, sent) = App::for_test_logged(b, theme, false);
    app.settings_section = mesimon_core::keymap::SettingsSection::Agents;
    app.mode = Mode::Settings { idx: app.settings_row(mesimon_core::keymap::Verb::Helpers) };
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.mode, Mode::Helpers { idx: 0, naming: None });
    (app, sent)
}

fn two() -> Vec<HelperDef> {
    vec![def("h-review", "reviewer", PROMPT), def("h-docs", "docs", "Write the docs.")]
}

fn press(app: &mut App, code: KeyCode) {
    app.on_key(code, KeyModifiers::NONE).unwrap();
}

fn ctrl(app: &mut App, c: char) {
    app.on_key(KeyCode::Char(c), KeyModifiers::CONTROL).unwrap();
}

fn type_in(app: &mut App, words: &str) {
    words.chars().for_each(|c| press(app, KeyCode::Char(c)));
}

/// The name field emptied, then `name` and Enter.
fn retype(app: &mut App, name: &str) {
    ctrl(app, 'u');
    type_in(app, name);
    press(app, KeyCode::Enter);
}

fn saves(sent: &Sent) -> usize {
    let named = |c: &&String| c.contains("SaveHelper") || c.contains("DeleteHelper");
    sent.borrow().iter().filter(named).count()
}

fn has(rows: &[String], words: &str) {
    assert!(rows.iter().any(|r| r.contains(words)), "{words:?}: {rows:#?}");
}

/// The list, a page, the armed delete and the room, whole at both sizes and
/// with nothing in the needs-you colour the board under them does not have.
#[test]
fn golden_settings_helpers() {
    for (w, h) in [(80, 24), (120, 30)] {
        let shot = |app: &App, name: &str| golden(&format!("{name}_{w}x{h}"), &render(app, w, h));
        let (mut app, _) = app_with(two());
        let rows = render(&app, w, h);
        has(&rows, "reviewer          Read the diff against main.");
        has(&rows, "3 lines ∙ on a ticket's page as + reviewer");
        has(&rows, "+ new helper");
        shot(&app, "helpers_list");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        let rows = render(&app, w, h);
        has(&rows, "HELPER ∙ REVIEWER");
        has(&rows, "enter edit ∙ esc back");
        shot(&app, "helper_page");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        has(&render(&app, w, h), "Delete helper ∙ enter again confirms");
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        let rows = render(&app, w, h);
        has(&rows, "HELPER PROMPT");
        has(&rows, "Say what breaks, in a note.");
        shot(&app, "helper_prompt");
    }
    let (app, _) = app_with(Vec::new());
    let rows = render(&app, 80, 24);
    has(&rows, "mesimon ships none");
    assert!(app.board.helpers.is_empty(), "no helper but the person's");
}

/// The Settings row names what the board has.
#[test]
fn the_settings_row_opens_the_list_and_esc_returns_to_it() {
    let (mut app, _) = app_with(two());
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.mode, Mode::Settings { .. }), "{:?}", app.mode);
    has(&render(&app, 120, 30), "reviewer docs");
    let (mut app, _) = app_with(Vec::new());
    press(&mut app, KeyCode::Esc);
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("Helpers") && r.contains("none yet")), "{rows:#?}");
}

/// A name, then a prompt of several lines: one command, once both are there.
#[test]
fn a_new_helper_is_saved_once_it_has_a_name_and_a_prompt() {
    let (mut app, sent) = app_with(two());
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    for (typed, why) in [
        ("REVIEWER", "there is already a helper called REVIEWER"),
        ("seventeen letters", "at most 16 characters"),
    ] {
        retype(&mut app, typed);
        assert!(matches!(app.mode, Mode::Helpers { naming: Some(_), .. }), "{:?}", app.mode);
        assert!(app.status.contains(why), "{}", app.status);
        has(&render(&app, 80, 24), why);
    }
    retype(&mut app, "tests");
    let Mode::Editor(ed) = &app.mode else { panic!("the room: {:?}", app.mode) };
    assert!(matches!(ed.purpose, EditorPurpose::Helper { .. }));
    has(&render(&app, 120, 30), "write its prompt");
    ctrl(&mut app, 's');
    assert!(app.status.contains("needs a prompt"), "{}", app.status);
    assert!(matches!(app.mode, Mode::Editor(_)), "the room stays");
    assert_eq!(app.board.helpers, two(), "a refusal saves nothing");
    app.on_paste("Run the tests.\r\nName each red one.").unwrap();
    ctrl(&mut app, 's');
    assert_eq!(app.mode, Mode::Helpers { idx: 2, naming: None }, "{}", app.status);
    let made = app.board.helpers[2].clone();
    assert_eq!(
        (made.name.as_str(), made.text.as_str()),
        ("tests", "Run the tests.\nName each red one.")
    );
    assert!(made.id.parse::<ulid::Ulid>().is_ok(), "{}", made.id);
    assert_eq!(saves(&sent), 2, "the blank one and this one");
    // Left before its prompt, a new helper is nothing.
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    retype(&mut app, "later");
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.mode, Mode::Helpers { idx: 3, naming: None });
    assert_eq!((app.board.helpers.len(), saves(&sent)), (3, 2));
}

#[test]
fn a_rename_and_a_new_prompt_keep_the_id() {
    let (mut app, _) = app_with(two());
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    retype(&mut app, "docs");
    assert!(app.status.contains("already a helper called docs"), "{}", app.status);
    retype(&mut app, "");
    assert!(app.status.contains("needs a name"), "{}", app.status);
    retype(&mut app, "checker");
    assert_eq!(app.board.helpers[0], def("h-review", "checker", PROMPT));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    // Unsaved words take two presses to leave; the first keeps them.
    type_in(&mut app, "Slowly. ");
    press(&mut app, KeyCode::Esc);
    assert!(matches!(app.mode, Mode::Editor(_)));
    ctrl(&mut app, 's');
    assert!(matches!(app.mode, Mode::HelperEdit { idx: 1, .. }), "{:?}", app.mode);
    let kept = &app.board.helpers[0];
    assert_eq!((kept.id.as_str(), kept.name.as_str()), ("h-review", "checker"));
    assert_eq!(kept.text, format!("Slowly. {PROMPT}"));
    // Emptied, it is refused and stays as it was.
    press(&mut app, KeyCode::Enter);
    let Mode::Editor(ed) = &mut app.mode else { panic!() };
    ed.body = crate::text::TextArea::from_text(" \n", 100);
    ctrl(&mut app, 's');
    assert!(app.status.contains("needs a prompt"), "{}", app.status);
    assert!(app.board.helpers[0].text.starts_with("Slowly."));
}

#[test]
fn a_delete_takes_two_presses_and_any_move_disarms_it() {
    let (mut app, sent) = app_with(two());
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    assert_eq!(saves(&sent), 0, "disarmed by the move");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.board.helpers, two()[1..]);
    assert_eq!(app.mode, Mode::Helpers { idx: 0, naming: None });
    assert!(app.status.contains("reviewer deleted"), "{}", app.status);
}

/// What another client or an approved proposal did meanwhile: the room says
/// so and saving is the person's choice; a page of one that is gone closes.
#[test]
fn an_edit_from_elsewhere_is_said_in_the_room_and_closes_a_gone_page() {
    let send = |app: &mut App, command| {
        assert!(matches!(app.req(command), Response::Ok));
        app.refresh().unwrap();
    };
    let room = |theirs: Command| {
        let (mut app, _) = app_with(two());
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        type_in(&mut app, "Mine. ");
        send(&mut app, theirs);
        app
    };
    let theirs = def("h-review", "critic", "Theirs.");
    let mut app = room(Command::SaveHelper { was: Some(two().remove(0)), helper: theirs });
    has(&render(&app, 120, 30), "changed elsewhere ∙ saving overwrites");
    ctrl(&mut app, 's');
    assert_eq!(app.board.helpers[0], def("h-review", "critic", &format!("Mine. {PROMPT}")));
    let mut app = room(Command::DeleteHelper { helper: two().remove(0) });
    has(&render(&app, 120, 30), "deleted elsewhere ∙ saving brings it back");
    ctrl(&mut app, 's');
    assert_eq!(app.board.helpers[1], def("h-review", "reviewer", &format!("Mine. {PROMPT}")));
    let (mut app, _) = app_with(two());
    press(&mut app, KeyCode::Enter);
    send(&mut app, Command::DeleteHelper { helper: two().remove(0) });
    assert!(matches!(app.mode, Mode::Helpers { naming: None, .. }), "{:?}", app.mode);
    assert!(app.status.contains("deleted"), "{}", app.status);
}

/// An entry the board never uses is listed with why, scrubbed, and one with
/// no id of its own opens no page.
#[test]
fn an_unused_entry_says_why_and_never_reaches_the_screen_raw() {
    let bad = vec![
        def("h-review", "reviewer", "Read\u{1b}[31m it."),
        def("", "no\u{1b}id", "x"),
        def("h-docs", "a name that is far too long", "x"),
    ];
    let (mut app, _) = app_with(bad);
    let rows = render(&app, 120, 30);
    assert!(!rows.join("\n").contains('\u{1b}'));
    has(&rows, "not used: it holds characters the board does not keep");
    press(&mut app, KeyCode::Down);
    has(&render(&app, 120, 30), "not used: a helper needs an id");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.mode, Mode::Helpers { idx: 1, naming: None });
    press(&mut app, KeyCode::Down);
    has(&render(&app, 120, 30), "not used: a helper name is at most 16 characters");
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.mode, Mode::HelperEdit { .. }), "it can be renamed here");
}

/// More helpers than rows: the list scrolls with its cursor, the detail and
/// the last row in view.
#[test]
fn a_long_list_keeps_the_cursor_in_view() {
    let many = (0..30).map(|n| def(&format!("h{n}"), &format!("helper-{n}"), "Look.")).collect();
    let (mut app, _) = app_with(many);
    has(&render(&app, 80, 24), "+ helper-0");
    for _ in 0..30 {
        press(&mut app, KeyCode::Down);
    }
    let rows = render(&app, 80, 24);
    has(&rows, "+ new helper");
    has(&rows, "mesimon ships none");
    has(&rows, "helper-29");
}
