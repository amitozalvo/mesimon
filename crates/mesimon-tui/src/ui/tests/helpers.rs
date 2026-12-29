//! Helpers on the board and the ticket page (T-2034): their row on a closed
//! card, their rows and offers on the rail, whom the ask field asks, and
//! their names on what they write and ask.

use super::*;
use crate::app::{AskTarget, EditorPurpose, RailRow};
use mesimon_core::board::{AgentProvider, Raised};
use mesimon_core::helper::HelperDef;
use mesimon_core::person_hand::OpenHand;
use mesimon_core::tier::Tier;

type Sent = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

const T3: u128 = 3;

fn tier(id: &str, provider: AgentProvider) -> Tier {
    Tier { id: id.into(), name: id.into(), provider, ..Tier::builtin(provider) }
}

fn def(id: &str, name: &str) -> HelperDef {
    HelperDef { id: id.into(), name: name.into(), text: format!("You are the {name}.") }
}

/// The fixture with two helpers defined and tiers to put them on.
fn board() -> Board {
    let mut b = fixture(false);
    b.mcp_tools = true;
    b.helpers = vec![def("h-review", "reviewer"), def("h-verify", "verifier")];
    b.tiers = vec![
        tier("astra", AgentProvider::Codex),
        tier("sol", AgentProvider::Codex),
        tier("terra", AgentProvider::Codex),
        tier("fable", AgentProvider::ClaudeCode),
    ];
    b
}

/// Seat helper `name` on T-3 as session `n`.
fn seat(b: &mut Board, n: u128, name: &str, on: &str, state: SessionState) {
    let kind = if on == "fable" { SessionKind::Claude } else { SessionKind::Codex };
    let mut s = session(n, ulid_n(T3), kind, state);
    s.role = Some(name.into());
    s.tier = on.into();
    b.sessions.push(s);
}

const DONE: SessionState = SessionState::Idle { stop_reason: StopReason::EndTurn };
const ASKS: SessionState = SessionState::RequiresAction { reason: Reason::Permission };
const CRASHED: SessionState =
    SessionState::Exited { reason: mesimon_core::board::ExitReason::Crashed };

fn hand(n: u128, reason: &str) -> OpenHand {
    OpenHand {
        details: Default::default(),
        id: format!("hand-{n}"),
        by: format!("agent:{}", uuid_n(n)),
        at_ms: 1,
        reason: reason.into(),
    }
}

fn logged(b: Board) -> (App, Sent) {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    App::for_test_logged(b, theme, false)
}

/// T-3's page with the cursor on the first row `want` takes.
fn page(b: Board, want: impl Fn(&RailRow) -> bool) -> (App, Sent) {
    let (mut app, sent) = logged(b);
    let at = app.rail_rows(ulid_n(T3)).iter().position(want).expect("the row");
    app.screen = Screen::Ticket { ticket: ulid_n(T3), rail_idx: at };
    (app, sent)
}

fn on_session(n: u128) -> impl Fn(&RailRow) -> bool {
    move |r| matches!(r, RailRow::Session(s) if s.id == uuid_n(n))
}

fn on_offer(name: &'static str) -> impl Fn(&RailRow) -> bool {
    move |r| matches!(r, RailRow::HelperOffer(h) if h.name == name)
}

fn rail(app: &App) -> Vec<String> {
    let rows = rail_cols(&render(app, 120, 30));
    rows.iter().map(|l| l.trim_end().to_string()).collect()
}

fn row_at(rows: &[String], needle: &str) -> usize {
    rows.iter().position(|r| r.contains(needle)).unwrap_or_else(|| panic!("{needle}: {rows:#?}"))
}

fn sent_has(sent: &Sent, needle: &str) -> bool {
    sent.borrow().iter().any(|c| c.contains(needle))
}

fn last_with(sent: &Sent, needle: &str) -> String {
    sent.borrow().iter().rev().find(|c| c.contains(needle)).cloned().unwrap_or_default()
}

fn key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    app.on_key(code, mods).unwrap();
}

fn type_in(app: &mut App, words: &str) {
    for c in words.chars() {
        key(app, KeyCode::Char(c), KeyModifiers::NONE);
    }
}

fn ask_key(app: &mut App) {
    app.rich_keys = true;
    key(app, KeyCode::Enter, KeyModifiers::SHIFT);
}

/// T-3's closed card on the board, the cursor on another.
fn card(b: Board) -> (Vec<String>, String) {
    let app = app_graphite(b);
    let lines = render(&app, 160, 30);
    let head = lines[0].clone();
    let at = row_at(&lines, "Fix OSC-11");
    // Its rows, down to the next card's.
    let rows = lines[at..at + 4].iter().map(|l| l.chars().skip(40).take(40).collect()).collect();
    (rows, head)
}

/// A rail longer than the page scrolls to whichever row the cursor is on:
/// the terminal's and the agent's own offer as well as a session's (T-2044).
#[test]
fn a_long_rail_scrolls_to_the_terminal_and_the_offers() {
    let mut b = board();
    b.sessions.retain(|s| s.ticket != ulid_n(T3));
    for n in 0..30 {
        seat(&mut b, 100 + n, &format!("Helper {n:02}"), "opus", SessionState::Running);
    }
    let (mut app, _) = logged(b);
    app.terminals = vec![mesimon_core::command::TerminalItem {
        ticket: Some(ulid_n(T3)),
        foreground: None,
        pane_key: Some("1:%9".into()),
    }];
    let rows = app.rail_rows(ulid_n(T3)).len();
    assert_eq!(rows, 34, "30 helpers, the terminal and three offers");
    for (at, words) in [(29, "Helper 29"), (30, "$ terminal"), (31, "+ agent"), (33, "+ verifier")]
    {
        app.screen = Screen::Ticket { ticket: ulid_n(T3), rail_idx: at };
        let buf = cells(&app, 120, 30);
        let y = row_at(&lines_of(&buf), words) as u16;
        assert_eq!(Some(buf[(100, y)].bg), app.theme.ticket_selection().bg, "{words}");
    }
}

/// The rows in order: the ticket's agent, its helpers by name and tier, its
/// shells, then the offers: the agent's own before a helper's, and a helper
/// only while the ticket has none of its name.
#[test]
fn the_rail_lists_helpers_under_the_agent_and_offers_the_rest() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    seat(&mut b, 35, "reviewer", "fable", DONE);
    let (app, _) = page(b, on_session(31));
    let rows = rail(&app);
    let at = |w: &str| row_at(&rows, w);
    assert!(rows[at("SESSIONS")].ends_with('4'), "{rows:#?}");
    let astra = rows[at("reviewer ∙ astra")].trim();
    assert!(astra.starts_with("⠋ > reviewer ∙ astra") && astra.ends_with(">1y"), "{astra}");
    assert!(rows[at("reviewer ∙ fable")].trim().starts_with("✓ ✻ reviewer ∙ fable"), "{rows:#?}");
    let order = ["✻ claude", "reviewer ∙ astra", "reviewer ∙ fable", "$ bash", "+ verifier"];
    assert!(order.windows(2).all(|w| at(w[0]) < at(w[1])), "{rows:#?}");
    assert!(rows[at("+ verifier")].ends_with("on claude"), "{rows:#?}");
    assert!(!rows.iter().any(|r| r.contains("+ reviewer") || r.contains("+ agent")), "{rows:#?}");
}

/// A crashed helper keeps a row of its own under the terminal and never
/// stands in for the agent: the agent's offer is still there.
#[test]
fn a_crashed_helper_is_a_row_under_the_terminal_and_blocks_nothing() {
    let mut b = board();
    b.sessions.retain(|s| s.ticket != ulid_n(T3));
    seat(&mut b, 34, "reviewer", "astra", CRASHED);
    seat(&mut b, 35, "verifier", "sol", SessionState::Running);
    let (mut app, _) = logged(b);
    app.terminals = vec![mesimon_core::command::TerminalItem {
        ticket: Some(ulid_n(T3)),
        foreground: None,
        pane_key: Some("1:%9".into()),
    }];
    let rows = app.rail_rows(ulid_n(T3));
    assert!(on_session(35)(&rows[0]), "the seated one first");
    assert!(matches!(rows[1], RailRow::Terminal(_)), "then the terminal");
    assert!(on_session(34)(&rows[2]), "then the exited");
    assert!(matches!(rows[3], RailRow::NewAgent), "and the agent can start");
    assert_eq!(rows.len(), 4, "neither helper is offered again");
    // What is drawn is what each index names.
    for (at, words) in
        ["verifier ∙ sol", "$ terminal", "reviewer ∙ astra", "+ agent"].into_iter().enumerate()
    {
        app.screen = Screen::Ticket { ticket: ulid_n(T3), rail_idx: at };
        let buf = cells(&app, 120, 30);
        let y = row_at(&lines_of(&buf), words) as u16;
        assert_eq!(Some(buf[(100, y)].bg), app.theme.ticket_selection().bg, "{words}");
    }
    assert!(rail(&app).iter().any(|r| r.contains("enter resumes")), "{:#?}", rail(&app));
}

/// An offer opens on the board's tier; `^r` and `^R` walk it with nothing
/// sent, and Enter starts that helper on the tier shown.
#[test]
fn an_offers_tier_is_cycled_before_enter_starts_it() {
    let (mut app, sent) = page(board(), on_offer("reviewer"));
    app.rich_keys = true;
    let shown = |app: &App| {
        let rows = rail(app);
        rows[row_at(&rows, "+ reviewer")].rsplit("on ").next().unwrap().to_string()
    };
    assert_eq!(shown(&app), "claude");
    assert!(rail(&app).iter().any(|r| r.contains("^r agent/tier")), "{:#?}", rail(&app));
    key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    let next = shown(&app);
    assert_ne!(next, "claude");
    key(&mut app, KeyCode::Char('R'), KeyModifiers::CONTROL | KeyModifiers::SHIFT);
    assert_eq!(shown(&app), "claude", "back");
    for _ in 0..app.tiers().cycle(None).len() {
        if shown(&app) != "astra" {
            key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        }
    }
    assert_eq!(shown(&app), "astra");
    let rows = rail(&app);
    assert!(rows[row_at(&rows, "+ verifier")].ends_with("on claude"), "its own: {rows:#?}");
    assert!(!sent_has(&sent, "Tier"), "the pick is the page's: {:?}", sent.borrow());
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let start = last_with(&sent, "StartHelper");
    assert!(start.contains("reviewer") && start.contains("Some(\"astra\")"), "{start}");
}

/// The ask key on an offer names it and sends the words with the start.
#[test]
fn words_on_an_offer_start_that_helper() {
    let (mut app, sent) = page(board(), on_offer("verifier"));
    ask_key(&mut app);
    let lines = render(&app, 120, 30).join("\n");
    assert!(lines.contains("start on its prompt"), "{lines}");
    type_in(&mut app, "drive it cold");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let start = last_with(&sent, "StartHelper");
    assert!(start.contains("verifier") && start.contains("drive it cold"), "{start}");
    assert!(!sent_has(&sent, "PromptSession"), "{:?}", sent.borrow());
}

/// A helper's `^r` moves that helper alone, and a tier the ticket already
/// has it on is refused where the person is, the words kept.
#[test]
fn a_helpers_tier_is_its_own_and_never_twice() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    seat(&mut b, 35, "reviewer", "sol", SessionState::Running);
    let (mut app, sent) = page(b, on_session(34));
    ask_key(&mut app);
    let pick = |app: &App| match &app.mode {
        Mode::Input { purpose: InputPurpose::Prompt { tier, .. }, .. } => tier.clone(),
        other => panic!("{other:?}"),
    };
    let ring = app.tiers().cycle(Some(AgentProvider::Codex)).len();
    for _ in 0..ring {
        if pick(&app).as_deref() != Some("sol") {
            key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        }
        assert_ne!(pick(&app).as_deref(), Some("fable"), "its provider's tiers alone");
    }
    assert_eq!(pick(&app).as_deref(), Some("sol"));
    assert_eq!(app.status, "this ticket already has reviewer (sol)");
    type_in(&mut app, "again");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.status, "this ticket already has reviewer (sol)");
    assert!(matches!(&app.mode, Mode::Input { buffer, .. } if buffer.as_str() == "again"));
    assert!(!sent_has(&sent, "PromptSession") && !sent_has(&sent, "Tier"), "{:?}", sent.borrow());

    // A tier it is not on goes to that helper's own record.
    let free = |t: Option<String>| t.is_some_and(|t| t != "sol");
    for _ in 0..ring {
        if !free(pick(&app)) {
            key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        }
    }
    assert!(free(pick(&app)), "{:?}", pick(&app));
    for _ in 0..5 {
        key(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
    }
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let set = last_with(&sent, "Tier");
    assert!(set.starts_with("SetSessionTier") && set.contains(&uuid_n(34).to_string()), "{set}");
    assert!(!sent_has(&sent, "SetTicketTier"), "{:?}", sent.borrow());
}

/// The field asks the row it was opened on, by name, and keeps each seat's
/// draft apart.
#[test]
fn the_page_field_asks_the_selected_session() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", DONE);
    let (mut app, sent) = page(b, on_session(34));
    ask_key(&mut app);
    assert!(render(&app, 120, 30).join("\n").contains("ask reviewer"));
    type_in(&mut app, "look again");
    // Left with its words: they are the helper's draft, not the agent's.
    key(&mut app, KeyCode::Char(']'), KeyModifiers::CONTROL);
    let at = |app: &App, n| app.rail_rows(ulid_n(T3)).iter().position(on_session(n)).unwrap();
    let open = |app: &mut App, n| {
        app.screen = Screen::Ticket { ticket: ulid_n(T3), rail_idx: at(app, n) };
        ask_key(app);
        match &app.mode {
            Mode::Input { purpose: InputPurpose::Prompt { target, .. }, buffer } => {
                (target.clone(), buffer.as_str().to_string())
            }
            other => panic!("{other:?}"),
        }
    };
    let (target, words) = open(&mut app, 31);
    assert!(
        matches!(target, AskTarget::Session(seat, id, _) if seat.is_primary() && id == uuid_n(31))
    );
    assert_eq!(words, "", "the agent's field is its own");
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    let (target, words) = open(&mut app, 34);
    assert!(
        matches!(target, AskTarget::Session(seat, id, _) if !seat.is_primary() && id == uuid_n(34))
    );
    assert_eq!(words, "look again");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let ask = last_with(&sent, "PromptSessionBound");
    assert!(ask.contains(&uuid_n(34).to_string()) && ask.contains("look again"), "{ask}");
    assert!(app.status.contains("asked reviewer"), "{}", app.status);
}

/// The session the field was opened on ends before the send: nothing goes to
/// whoever has the ticket now, the status says so, the words stay.
#[test]
fn a_replaced_session_refuses_the_words_and_keeps_them() {
    for helper in [true, false] {
        let mut b = board();
        seat(&mut b, 34, "reviewer", "astra", DONE);
        let n = if helper { 34 } else { 31 };
        let (mut app, sent) = page(b, on_session(n));
        ask_key(&mut app);
        type_in(&mut app, "ship it");
        let board = app.board_mut();
        let mut next = board.sessions.iter().find(|s| s.id == uuid_n(n)).unwrap().clone();
        board.sessions.retain(|s| s.id != uuid_n(n));
        next.id = uuid_n(99);
        board.sessions.push(next);
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.status, mesimon_core::command::BOUND_SESSION_GONE, "helper {helper}");
        assert!(matches!(&app.mode, Mode::Input { buffer, .. } if buffer.as_str() == "ship it"));
        assert!(!sent_has(&sent, "PromptSession"), "{:?}", sent.borrow());
    }
}

/// The session is still on its row but ended while the words were typed
/// (another client closed it): they start nothing and stay, whether this board
/// has heard or only the daemon has. On the row of one already ended the key
/// says `resume + ask`, and does.
#[test]
fn a_session_that_ends_under_the_field_takes_no_words() {
    let killed = SessionState::Exited { reason: mesimon_core::board::ExitReason::Killed };
    let end = |b: &mut Board, n: u128| {
        b.sessions.iter_mut().find(|s| s.id == uuid_n(n)).unwrap().state = killed.clone();
    };
    for n in [34, 31] {
        for heard in [true, false] {
            for room in [false, true] {
                let case = format!("session {n}, heard {heard}, room {room}");
                let mut b = board();
                seat(&mut b, 34, "reviewer", "astra", DONE);
                let live = b.clone();
                if !heard {
                    end(&mut b, n);
                }
                let (mut app, sent) = logged(b);
                *app.board_mut() = live;
                open_on(&mut app, n);
                type_in(&mut app, "ship it");
                if heard {
                    end(app.board_mut(), n);
                }
                if room {
                    key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
                    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
                } else {
                    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
                }
                assert_eq!(app.status, mesimon_core::command::BOUND_SESSION_ENDED, "{case}");
                let words = match &app.mode {
                    Mode::Input { buffer, .. } => buffer.as_str().to_string(),
                    Mode::Editor(ed) => ed.body.as_str().to_string(),
                    other => panic!("{case}: {other:?}"),
                };
                assert_eq!(words, "ship it", "{case}");
                assert_eq!(sent_has(&sent, "PromptSession"), !heard, "{case}");
                assert!(!sent_has(&sent, "resume: true"), "{case}: {:?}", sent.borrow());
            }
        }
        let mut b = board();
        seat(&mut b, 34, "reviewer", "astra", DONE);
        end(&mut b, n);
        let (mut app, sent) = logged(b);
        open_on(&mut app, n);
        type_in(&mut app, "go on");
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        let ask = last_with(&sent, "PromptSessionBound");
        assert!(ask.contains("resume: true") && ask.contains("go on"), "{n}: {ask}");
        assert_eq!(app.mode, Mode::Normal, "{n}: {}", app.status);
    }
}

/// From the board the words are the ticket's own agent's, helpers or none.
#[test]
fn the_boards_field_asks_the_tickets_own_agent() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    let (mut app, _) = logged(b);
    app.cursor_col = 1;
    ask_key(&mut app);
    let target = match &app.mode {
        Mode::Input { purpose: InputPurpose::Prompt { target, .. }, .. } => target.clone(),
        Mode::Editor(ed) => match &ed.purpose {
            EditorPurpose::Ask { target, .. } => target.clone(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert!(matches!(target, AskTarget::Ticket(t) if t == ulid_n(T3)), "{target:?}");
}

/// The closed card's helper row is for a helper at work, in trouble or
/// waiting on someone; a quiet one leaves the card as it was.
#[test]
fn a_closed_card_says_only_what_a_helper_is_doing() {
    let plain = card(board());
    for state in [DONE, SessionState::Sleeping, CRASHED] {
        let mut b = board();
        seat(&mut b, 34, "reviewer", "astra", state.clone());
        assert_eq!(card(b), plain, "{state:?} says nothing");
    }
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    seat(&mut b, 35, "verifier", "fable", SessionState::Failed { reason: FailReason::Server });
    let (rows, head) = card(b);
    assert_eq!(rows[0], plain.0[0], "the agent's mark and the title as they were");
    assert_eq!(rows[1].trim(), "✻ verifier x  > reviewer ⠋");
    assert_eq!(head, plain.1, "nobody is asked for");
}

/// The mark is the agent's own whatever a helper is at, needs-you excepted.
#[test]
fn a_helper_at_work_never_marks_the_card_and_one_that_asks_does() {
    let with = |own: SessionState, theirs: SessionState| {
        let mut b = board();
        b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().state = own;
        seat(&mut b, 34, "reviewer", "astra", theirs);
        let (rows, head) = card(b);
        (rows[0].trim().chars().next().unwrap(), head.contains("!1"))
    };
    let failed = || SessionState::Failed { reason: FailReason::Server };
    assert_eq!(with(DONE, SessionState::Running), ('✓', false));
    assert_eq!(with(SessionState::Running, DONE), ('⠋', false));
    assert_eq!(with(SessionState::Running, failed()), ('⠋', false));
    // Over the agent's own error, finish and work alike.
    for own in [failed(), DONE, SessionState::Running] {
        assert_eq!(with(own, ASKS), ('!', true));
    }
}

/// The header counts exactly the cards that wear the needs-you mark, by each
/// road a helper has to it.
#[test]
fn the_header_counts_the_cards_a_helper_marks() {
    let trust = SessionState::RequiresAction { reason: Reason::Trust };
    let question = SessionState::RequiresAction { reason: Reason::Question };
    for state in [ASKS, trust, question, DONE] {
        let mut b = board();
        seat(&mut b, 34, "reviewer", "astra", state.clone());
        if state == DONE {
            b.ticket_mut(ulid_n(T3)).unwrap().open_hands = vec![hand(34, "Which key?")];
        }
        assert_eq!(b.needs_you_count(), 1, "{state:?}");
        let (rows, head) = card(b);
        assert!(head.contains("!1"), "{state:?}: {head}");
        assert!(rows[0].trim().starts_with("! Fix"), "{state:?}: {rows:#?}");
        assert!(rows.iter().any(|r| r.trim() == "> reviewer !"), "{state:?}: {rows:#?}");
    }
}

/// Names are cut at ten cells, what does not fit is counted, and one that
/// needs someone is never what the count hides.
#[test]
fn a_full_helper_row_counts_the_rest() {
    let mut b = board();
    for (n, name) in [(34, "documentation"), (35, "reviewer"), (36, "verifier")] {
        seat(&mut b, n, name, "astra", SessionState::Running);
    }
    seat(&mut b, 37, "auditor", "fable", ASKS);
    let (rows, _) = card(b);
    let row = rows.iter().find(|r| r.contains("auditor")).expect("its row").trim();
    assert_eq!(row, "✻ auditor !  > documenta~ ⠋ +2");
}

/// Two helpers need someone and one fits (T-2039): it is the one whose hand
/// the card's words are, whichever started first; the other is counted.
#[test]
fn the_helper_whose_words_the_card_shows_is_named_first() {
    for (asks, raised) in [(34, 35), (35, 34)] {
        for for_crown in [false, true] {
            let mut b = board();
            let name = |n| if n == 34 { "documenter" } else { "researcher" };
            seat(&mut b, asks, name(asks), "astra", ASKS);
            seat(&mut b, raised, name(raised), "astra", DONE);
            seat(&mut b, 36, "accountant", "astra", ASKS);
            let t = b.ticket_mut(ulid_n(T3)).unwrap();
            if for_crown {
                t.helper_hands = vec![Raised {
                    at: "@1".into(),
                    by: format!("agent:{}", uuid_n(raised)),
                    reason: "Which key?".into(),
                    for_crown: true,
                }];
            } else {
                t.open_hands = vec![hand(raised, "Which key?")];
            }
            let app = app_graphite(b.clone());
            let lines = render(&app, 120, 30);
            let at = row_at(&lines, "Fix OSC-11");
            let closed = lines[at..at + 4].join("\n");
            let want = format!("> {} !", name(raised));
            assert!(closed.contains(&want) && closed.contains('+'), "{want}: {closed}");
            assert!(!closed.contains("accountant"), "it is counted: {closed}");
            let open = open_card(b, 120);
            assert!(open.iter().any(|r| r.starts_with(&want)), "{want}: {open:#?}");
        }
    }
}

/// T-3's open card, the board's cursor on it, on a screen `width` wide.
fn open_card(b: Board, width: u16) -> Vec<String> {
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    let lines = render(&app, width, 30);
    let at = row_at(&lines, "Fix OSC-11");
    let column = width as usize / 4;
    lines[at..at + 6]
        .iter()
        .map(|l| l.chars().skip(column).take(column).collect::<String>().trim().to_string())
        .collect()
}

/// The open card's sessions row has the helpers a closed card would name: a
/// quiet one leaves it as it was, beside the agent and alone.
#[test]
fn a_quiet_helper_is_on_no_card() {
    for alone in [false, true] {
        let bare = || {
            let mut b = board();
            b.sessions.retain(|s| s.ticket != ulid_n(T3) || (!alone && s.id == uuid_n(31)));
            b
        };
        for state in [DONE, SessionState::Sleeping, CRASHED] {
            let mut b = bare();
            seat(&mut b, 34, "reviewer", "astra", state.clone());
            assert_eq!(card(b.clone()), card(bare()), "closed, {state:?}, alone {alone}");
            for width in [120, 160] {
                let case = format!("{width}, {state:?}, alone {alone}");
                assert_eq!(open_card(b.clone(), width), open_card(bare(), width), "{case}");
            }
        }
        let mut b = bare();
        seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
        let want = if alone { "> reviewer ⠋" } else { "✻ claude ⠋  > reviewer ⠋" };
        let rows = open_card(b, 120);
        assert!(rows.iter().any(|r| r == want), "alone {alone}: {rows:#?}");
    }
}

/// A crashed helper with its hand up is named on the card its hand lights,
/// whoever else is on the ticket, the cursor on that card or not; a closed
/// card never lists the ticket's own agent.
#[test]
fn a_helper_that_asks_is_named_beside_any_others() {
    let mut b = board();
    seat(&mut b, 33, "verifier", "fable", SessionState::Running);
    seat(&mut b, 34, "reviewer", "astra", DONE);
    seat(&mut b, 35, "reviewer", "sol", CRASHED);
    b.ticket_mut(ulid_n(T3)).unwrap().open_hands = vec![hand(35, "Which key?")];
    let (closed, _) = card(b.clone());
    assert!(closed.iter().any(|r| r.trim().starts_with("> reviewer !")), "{closed:#?}");
    assert!(!closed.iter().any(|r| r.contains("claude")), "{closed:#?}");
    let open = open_card(b, 120);
    assert!(open.iter().any(|r| r.starts_with("> reviewer !")), "{open:#?}");
    assert!(!open.iter().any(|r| r.contains("claude")), "no room for all: {open:#?}");
}

/// A helper's hand names it where an agent's names its provider: the page's
/// strip, the conversation's head and the answer screen's.
#[test]
fn a_helpers_hand_is_under_its_name() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", DONE);
    b.ticket_mut(ulid_n(T3)).unwrap().open_hands = vec![hand(34, "Keep the old key names?")];
    let h = b.ticket(ulid_n(T3)).unwrap().open_hands[0].clone();
    for n in [31, 34] {
        let (app, _) = page(b.clone(), on_session(n));
        assert_eq!(app.asker_word(&h), "reviewer");
        let lines = render(&app, 120, 30).join("\n");
        assert!(!lines.contains("codex raised"), "{lines}");
        if n == 34 {
            assert!(lines.contains("! reviewer raised a hand"), "{lines}");
        }
    }
    // The hand's own row, its asker's conversation beside it.
    let (app, _) = page(b, |r| matches!(r, RailRow::Hand(_)));
    let lines = render(&app, 120, 30).join("\n");
    assert!(lines.contains("! reviewer raised a hand"), "{lines}");
}

/// `x` on the board parks the ticket's agents, the crashed left out; on a
/// sleeping ticket it wakes the ticket's own agent alone.
#[test]
fn the_boards_x_sleeps_every_agent_and_wakes_one() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    seat(&mut b, 35, "verifier", "fable", DONE);
    seat(&mut b, 36, "reviewer", "sol", CRASHED);
    let press_x = |b: Board| {
        let (mut app, sent) = logged(b);
        app.cursor_col = 1;
        key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
        let calls: Vec<String> = sent
            .borrow()
            .iter()
            .filter(|c| c.starts_with("SleepSession") || c.starts_with("WakeSession"))
            .cloned()
            .collect();
        calls
    };
    let slept = press_x(b.clone());
    assert_eq!(slept.len(), 3, "{slept:?}");
    for n in [31, 34, 35] {
        let id = uuid_n(n).to_string();
        assert!(slept.iter().any(|c| c.starts_with("Sleep") && c.contains(&id)), "{slept:?}");
    }
    for s in b.sessions.iter_mut().filter(|s| s.ticket == ulid_n(T3) && s.state.is_live()) {
        s.state = SessionState::Sleeping;
    }
    b.sessions.retain(|s| s.kind != SessionKind::Bash);
    let woke = press_x(b);
    assert_eq!(woke.len(), 1, "{woke:?}");
    assert!(woke[0].starts_with("Wake") && woke[0].contains(&uuid_n(31).to_string()), "{woke:?}");
}

// ------------------------------------------------- the cold review's cases

/// Put the page's cursor on session `n` and open its field.
fn open_on(app: &mut App, n: u128) -> (AskTarget, String) {
    let at = app.rail_rows(ulid_n(T3)).iter().position(on_session(n)).expect("its row");
    app.screen = Screen::Ticket { ticket: ulid_n(T3), rail_idx: at };
    ask_key(app);
    field(app)
}

fn field(app: &App) -> (AskTarget, String) {
    match &app.mode {
        Mode::Input { purpose: InputPurpose::Prompt { target, .. }, buffer } => {
            (target.clone(), buffer.as_str().to_string())
        }
        other => panic!("no field: {other:?} ∙ {}", app.status),
    }
}

/// Session `n` of the board ended, and `next` is its ticket's agent now.
fn replace_primary(b: &mut Board, n: u128, next: u128) {
    let old = b.sessions.iter_mut().find(|s| s.id == uuid_n(n)).unwrap();
    let mut new = old.clone();
    old.state = CRASHED;
    new.id = uuid_n(next);
    b.sessions.push(new);
}

fn until_read(app: &mut App) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.reads() {
        assert!(std::time::Instant::now() < end, "the read never ended");
        app.poll_image_paste();
        std::thread::yield_now();
    }
}

/// A clipboard or file read begun in one field answers no other: not another
/// session's, and not the same session's opened again.
#[test]
fn a_late_paste_lands_in_no_other_field() {
    use crate::image_paste::{Pasted, TEST_CLIPBOARD};
    let file = std::env::temp_dir().join(format!("mesimon-late-{}.txt", ulid::Ulid::new()));
    std::fs::write(&file, "figures").unwrap();
    for from_file in [false, true] {
        for next in [31, 34] {
            let mut b = board();
            seat(&mut b, 34, "reviewer", "astra", DONE);
            let (mut app, sent) = page(b, on_session(34));
            ask_key(&mut app);
            if from_file {
                key(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
                app.on_paste(file.to_str().unwrap()).unwrap();
                key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            } else {
                TEST_CLIPBOARD.set(Some(Pasted::Text("reviewer's words".into())));
                key(&mut app, KeyCode::Char('v'), KeyModifiers::CONTROL);
            }
            assert!(app.reads(), "file {from_file}: {}", app.status);
            key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
            assert_eq!(open_on(&mut app, next).1, "");
            until_read(&mut app);
            assert_eq!(field(&app).1, "", "file {from_file}, into {next}");
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            assert!(!sent_has(&sent, "PromptSession"), "{:?}", sent.borrow());
        }
    }
    std::fs::remove_file(file).unwrap();

    // A read left behind holds up neither the next field's send nor its own.
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", DONE);
    let (mut app, sent) = page(b, on_session(34));
    ask_key(&mut app);
    TEST_CLIPBOARD.set(Some(Pasted::Text("left".into())));
    key(&mut app, KeyCode::Char('v'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    open_on(&mut app, 31);
    TEST_CLIPBOARD.set(Some(Pasted::Text("mine".into())));
    key(&mut app, KeyCode::Char('v'), KeyModifiers::CONTROL);
    until_read(&mut app);
    assert_eq!(field(&app).1, "mine");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let ask = last_with(&sent, "PromptSessionBound");
    assert!(ask.contains("mine") && ask.contains(&uuid_n(31).to_string()), "{ask}");
}

/// An offer's tier is part of whom the words start: a read begun for one tier
/// is dropped when `^r` picks another, in the field and in the room, and the
/// start carries none of it.
#[test]
fn a_late_paste_does_not_follow_an_offer_to_another_tier() {
    use crate::image_paste::{Pasted, TEST_CLIPBOARD};
    let file = std::env::temp_dir().join(format!("mesimon-offer-{}.txt", ulid::Ulid::new()));
    std::fs::write(&file, "figures").unwrap();
    let words = |app: &App| match &app.mode {
        Mode::Input { purpose: InputPurpose::Prompt { images, .. }, buffer } => {
            (buffer.as_str().to_string(), images.len())
        }
        Mode::Editor(ed) => (ed.body.as_str().to_string(), ed.images.len()),
        other => panic!("{other:?}"),
    };
    for room in [false, true] {
        for from_file in [false, true] {
            for back in ['r', 'R'] {
                let case = format!("room {room}, file {from_file}, {back}");
                let (mut app, sent) = page(board(), on_offer("reviewer"));
                ask_key(&mut app);
                type_in(&mut app, "look");
                if room {
                    key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
                }
                if from_file {
                    key(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
                    app.on_paste(file.to_str().unwrap()).unwrap();
                    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
                } else {
                    TEST_CLIPBOARD.set(Some(Pasted::Text(" for the first tier".into())));
                    key(&mut app, KeyCode::Char('v'), KeyModifiers::CONTROL);
                }
                assert!(app.reads(), "{case}: {}", app.status);
                key(&mut app, KeyCode::Char(back), KeyModifiers::CONTROL);
                assert!(app.status.ends_with(" ∙ paste again"), "{case}: {}", app.status);
                until_read(&mut app);
                assert_eq!(words(&app), ("look".into(), 0), "{case}");
                if room {
                    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
                } else {
                    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
                }
                let start = last_with(&sent, "StartHelper");
                assert!(start.contains("text: \"look\""), "{case}: {start} {}", app.status);
            }
        }
    }
    std::fs::remove_file(file).unwrap();
}

/// A start on its way to a tier is the daemon's alone to know: its refusal
/// moves nothing, and the next `^r` steps past that tier.
#[test]
fn a_tier_the_daemon_refuses_is_stepped_past() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", DONE);
    // The daemon has the slot; this board shows nobody in it.
    let shown = b.clone();
    seat(&mut b, 35, "reviewer", "sol", SessionState::Spawning);
    let (mut app, sent) = page(b, on_session(34));
    *app.board_mut() = shown;
    let ring: Vec<String> =
        app.tiers().cycle(Some(AgentProvider::Codex)).into_iter().map(|t| t.id).collect();
    let at = ring.iter().position(|t| t == "sol").unwrap();
    let asked = |sent: &Sent| {
        let sent = sent.borrow();
        let tiers = sent.iter().filter(|c| c.starts_with("SetSessionTier"));
        tiers.map(|c| c.rsplit("tier: ").next().unwrap().to_string()).collect::<Vec<_>>()
    };
    key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(app.status, "this ticket already has reviewer (sol) ∙ ^r again for the next");
    assert_eq!(app.board.session(uuid_n(34)).unwrap().tier, "astra");
    key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    let next = &ring[(at + 1) % ring.len()];
    assert_eq!(next, "terra");
    assert_eq!(asked(&sent), ["\"sol\" }", "\"terra\" }"]);
}

/// An ended agent's row beside the ticket's new agent asks neither.
#[test]
fn a_replaced_agents_row_asks_nobody() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", DONE);
    replace_primary(&mut b, 31, 98);
    let (mut app, sent) = page(b, on_session(31));
    assert!(matches!(app.ask_target(ulid_n(T3)), AskTarget::Session(_, id, _) if id == uuid_n(31)));
    ask_key(&mut app);
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.status, "another agent has taken over ∙ ask it on its own row");
    assert!(!sent_has(&sent, "PromptSession"), "{:?}", sent.borrow());
    let (target, _) = open_on(&mut app, 98);
    assert!(matches!(target, AskTarget::Session(_, id, _) if id == uuid_n(98)));
}

/// Words kept with `^]` come back to the session or the tier they were for,
/// and to no other.
#[test]
fn a_kept_draft_is_for_whom_it_was_written() {
    let (mut app, _) = page(board(), on_session(31));
    ask_key(&mut app);
    type_in(&mut app, "for the first");
    key(&mut app, KeyCode::Char(']'), KeyModifiers::CONTROL);
    replace_primary(app.board_mut(), 31, 98);
    let (target, words) = open_on(&mut app, 98);
    assert!(matches!(target, AskTarget::Session(_, id, _) if id == uuid_n(98)));
    assert_eq!(words, "", "the new agent is not asked them");
    assert_eq!(app.status, "your draft was for an agent that is gone ∙ ↑ has its words");
    key(&mut app, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(field(&app).1, "for the first");

    // An offer's, by its tier: `^r` in the field takes the offer with it.
    let (mut app, sent) = page(board(), on_offer("reviewer"));
    let to = |app: &mut App, want: &str| {
        for _ in 0..8 {
            let on = rail(app);
            if on[row_at(&on, "+ reviewer")].ends_with(&format!("on {want}")) {
                return;
            }
            key(app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        }
        panic!("never on {want}");
    };
    to(&mut app, "astra");
    ask_key(&mut app);
    type_in(&mut app, "on astra");
    key(&mut app, KeyCode::Char(']'), KeyModifiers::CONTROL);
    let reopen = |app: &mut App| {
        let at = app.rail_rows(ulid_n(T3)).iter().position(on_offer("reviewer")).unwrap();
        app.screen = Screen::Ticket { ticket: ulid_n(T3), rail_idx: at };
        ask_key(app);
        field(app).1
    };
    app.screen = page(board(), on_offer("reviewer")).0.screen.clone();
    to(&mut app, "sol");
    assert_eq!(reopen(&mut app), "");
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    to(&mut app, "astra");
    assert_eq!(reopen(&mut app), "on astra");
    key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char(']'), KeyModifiers::CONTROL);
    app.screen = page(board(), on_offer("reviewer")).0.screen.clone();
    assert_eq!(reopen(&mut app), "on astra", "the offer kept the tier picked with the words");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!last_with(&sent, "StartHelper").contains("\"astra\""), "{:?}", sent.borrow());
}

/// A tier alone goes to the session the field is bound to.
#[test]
fn a_blank_tier_pick_names_the_session() {
    let (mut app, sent) = page(board(), on_session(31));
    ask_key(&mut app);
    key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let set = last_with(&sent, "Tier");
    assert!(set.starts_with("SetSessionTier") && set.contains(&uuid_n(31).to_string()), "{set}");
    assert!(!sent_has(&sent, "SetTicketTier"), "{:?}", sent.borrow());
}

/// The daemon finds the session gone once the picture is up: the field comes
/// back as it was, the picture in it, and `↑` holds no link to nothing.
#[test]
fn a_picture_for_a_session_that_left_stays_in_the_field() {
    use crate::image_paste::{Pasted, TEST_CLIPBOARD};
    for room in [false, true] {
        // The daemon's board has no such session; this one has not heard.
        let (mut app, sent) = logged(board());
        let mut late = (*app.board).clone();
        seat(&mut late, 34, "reviewer", "astra", DONE);
        *app.board_mut() = late;
        open_on(&mut app, 34);
        type_in(&mut app, "see ");
        TEST_CLIPBOARD.set(Some(Pasted::Image(vec![1, 2, 3])));
        key(&mut app, KeyCode::Char('v'), KeyModifiers::CONTROL);
        until_read(&mut app);
        if room {
            key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
        } else {
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        }
        assert!(sent_has(&sent, "UploadAttachment") && sent_has(&sent, "PromptSessionBound"));
        assert_eq!(app.status, mesimon_core::command::BOUND_SESSION_GONE);
        let (words, images) = match &app.mode {
            Mode::Input { purpose: InputPurpose::Prompt { images, .. }, buffer } => {
                (buffer.as_str().to_string(), images.clone())
            }
            Mode::Editor(ed) => (ed.body.as_str().to_string(), ed.images.clone()),
            other => panic!("{other:?}"),
        };
        assert_eq!(words, "see [Image #1]", "room {room}");
        assert_eq!(images.len(), 1);
        assert!(images[0].bytes.is_some(), "the picture itself, not a link to it");
        if !room {
            key(&mut app, KeyCode::Up, KeyModifiers::NONE);
            assert!(!field(&app).1.contains("mesimon-attachment:"), "{}", field(&app).1);
        }
    }
}

/// Queued and resent words name the helper, as sent ones do.
#[test]
fn every_receipt_names_the_helper() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    let (mut app, sent) = page(b.clone(), on_session(34));
    ask_key(&mut app);
    while !matches!(
        &app.mode,
        Mode::Input { purpose: InputPurpose::Prompt { queued: true, .. }, .. }
    ) {
        key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
    }
    type_in(&mut app, "later");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(last_with(&sent, "PromptSessionBound").contains("queued: true"));
    assert!(app.status.starts_with("queued for reviewer"), "{}", app.status);

    let helper = b.sessions.last_mut().unwrap();
    helper.state = DONE;
    helper.unsent =
        Some(mesimon_core::board::Unsent { text: "Look.".into(), ..Default::default() });
    let (mut app, sent) = page(b, on_session(34));
    ask_key(&mut app);
    assert!(last_with(&sent, "PromptSessionBound").contains("resend: true"), "{}", app.status);
    assert_eq!(app.status, "resending to reviewer");
}

/// A helper with a hand up has its row on the card its hand lights, whoever
/// the hand is for and whatever became of the helper; and the page shows it.
#[test]
fn a_helpers_hand_is_never_a_lit_card_without_its_row() {
    let killed = SessionState::Exited { reason: mesimon_core::board::ExitReason::Killed };
    for state in [DONE, SessionState::Sleeping, CRASHED, killed] {
        for for_crown in [true, false] {
            let mut b = board();
            seat(&mut b, 34, "reviewer", "astra", state.clone());
            let t = b.ticket_mut(ulid_n(T3)).unwrap();
            if for_crown {
                t.helper_hands = vec![Raised {
                    at: "@1".into(),
                    by: format!("agent:{}", uuid_n(34)),
                    reason: "Which key?".into(),
                    for_crown: true,
                }];
            } else {
                t.open_hands = vec![hand(34, "Which key?")];
            }
            let case = format!("{state:?}, crown {for_crown}");
            assert_eq!(b.needs_you_count(), 1, "{case}");
            let (rows, head) = card(b.clone());
            assert!(
                head.contains("!1") && rows[0].trim().starts_with("! Fix"),
                "{case}: {rows:#?}"
            );
            assert!(rows.iter().any(|r| r.trim() == "> reviewer !"), "{case}: {rows:#?}");
            let (app, _) = page(b, on_session(34));
            let lines = render(&app, 120, 30).join("\n");
            assert!(lines.contains("! reviewer raised a hand"), "{case}: {lines}");
        }
    }
}

/// `x` on the board leaves a crashed agent as it is.
#[test]
fn the_boards_x_skips_a_crashed_agent() {
    let mut b = board();
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().state = CRASHED;
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    let (mut app, sent) = logged(b);
    app.cursor_col = 1;
    key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
    let sent = sent.borrow();
    let slept: Vec<_> = sent.iter().filter(|c| c.starts_with("SleepSession")).collect();
    assert_eq!(slept.len(), 1, "{slept:?}");
    assert!(slept[0].contains(&uuid_n(34).to_string()), "{slept:?}");
    assert_eq!(app.status, "slept 1");
}

#[test]
fn parking_with_waiting_messages_requires_confirmation_on_the_board_and_helper_row() {
    for ticket_page in [false, true] {
        let mut b = board();
        seat(&mut b, 34, "reviewer", "astra", DONE);
        let (mut app, sent) = if ticket_page { page(b, on_session(34)) } else { logged(b) };
        if !ticket_page {
            app.cursor_col = 1;
        }
        app.pending = [41, 42]
            .map(|entry| {
                serde_json::from_value(serde_json::json!({
                    "ticket": ulid_n(T3), "action": "ask", "helper": uuid_n(34), "entry": entry,
                    "text": "Waiting for the reviewer"
                }))
                .unwrap()
            })
            .into();
        key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
        let lines = render(&app, 80, 24).join("\n");
        assert!(lines.contains("2 messages are waiting for this agent"), "{lines}");
        assert!(lines.contains("discard and park"), "{lines}");
        assert!(!sent.borrow().iter().any(|c| c.starts_with("SleepSession")));

        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.mode, Mode::Normal);
        assert_eq!(app.pending.len(), 2);
        assert!(!sent.borrow().iter().any(|c| c.starts_with("SleepSession")));

        key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
        let parked = last_with(&sent, "SleepSessionChecked");
        assert!(parked.contains(&uuid_n(34).to_string()), "{parked}");
        assert!(parked.contains("discard: [41, 42]"), "{parked}");
    }
}

/// Enter straight into a pane is the ticket's own agent, asleep beside a
/// helper at work.
#[test]
fn the_boards_enter_wakes_the_agent_not_a_busy_helper() {
    let mut b = board();
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().state = SessionState::Sleeping;
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    let (mut app, sent) = logged(b);
    app.cursor_col = 1;
    app.prefs.enter_ticket_page = false;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let sent = sent.borrow();
    assert!(!sent.iter().any(|c| c.contains(&uuid_n(34).to_string())), "{sent:?}");
    assert!(sent.iter().any(|c| c.contains(&uuid_n(31).to_string())), "{sent:?}");
}

/// The agent leads its helpers and the shells follow, a shell opened first
/// included.
#[test]
fn the_rail_leads_with_the_agent_over_an_older_shell() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", SessionState::Running);
    b.sessions.sort_by_key(|s| s.kind != SessionKind::Bash);
    let (app, _) = page(b, on_session(31));
    let kinds: Vec<_> = app
        .rail_rows(ulid_n(T3))
        .iter()
        .filter_map(|r| match r {
            RailRow::Session(s) => Some((s.kind, s.role.is_some())),
            _ => None,
        })
        .collect();
    let want =
        [(SessionKind::Claude, false), (SessionKind::Codex, true), (SessionKind::Bash, false)];
    assert_eq!(kinds, want);
}

/// The tier tells two of one name apart, so a wide name gives way to it.
#[test]
fn a_wide_name_never_hides_its_tier() {
    let name = "検証担当者検証担当者検証";
    assert_eq!(name.chars().count(), 12);
    let mut b = board();
    b.helpers = vec![def("h-w", name), def("h-x", "審査担当者審査担当者審査")];
    seat(&mut b, 34, name, "astra", SessionState::Running);
    seat(&mut b, 35, name, "fable", SessionState::Running);
    let (app, _) = page(b, on_session(31));
    let rows = rail(&app);
    for on in ["∙ astra", "∙ fable", "on claude"] {
        assert!(rows.iter().any(|r| r.contains(on)), "{on}: {rows:#?}");
    }
}

/// `^r` on a helper's row moves that helper there and then; a tier the ticket
/// has it on is refused in words, and the next press steps past it.
#[test]
fn a_helpers_row_takes_the_tier_key() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", DONE);
    seat(&mut b, 35, "reviewer", "sol", DONE);
    let (mut app, sent) = page(b, on_session(34));
    app.rich_keys = true;
    assert!(rail(&app).iter().any(|r| r.contains("^r tier")), "{:#?}", rail(&app));
    let on = |app: &App| app.board.session(uuid_n(34)).unwrap().tier.clone();
    let ring = app.tiers().cycle(Some(AgentProvider::Codex));
    let ids: Vec<_> = ring.iter().map(|t| t.id.clone()).collect();
    let at = ids.iter().position(|t| t == "astra").unwrap();
    let after = |n: usize| ids[(at + n) % ids.len()].clone();
    assert_eq!(after(1), "sol", "{ids:?}");
    key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(app.status, "this ticket already has reviewer (sol) ∙ ^r again for the next");
    assert!(!sent_has(&sent, "SetSessionTier") && on(&app) == "astra");
    key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    let set = last_with(&sent, "SetSessionTier");
    assert!(set.contains(&uuid_n(34).to_string()) && set.contains(&after(2)), "{set}");
    assert!(!sent_has(&sent, "SetTicketTier"), "{:?}", sent.borrow());
}

/// A tier's name is a person's text: nothing in it turns the row around.
#[test]
fn a_staged_tiers_name_is_scrubbed() {
    let mut b = board();
    b.tiers.truncate(1);
    b.tiers.push(Tier { name: "so\u{202e}l".into(), ..tier("sol", AgentProvider::Codex) });
    seat(&mut b, 34, "reviewer", "astra", DONE);
    let (mut app, _) = page(b, on_session(34));
    ask_key(&mut app);
    let mut staged = false;
    for _ in 0..3 {
        key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
        let (target, _) = field(&app);
        let word = app.field_tier_word(Some(&target), Some("sol")).unwrap();
        assert!(!word.contains('\u{202e}'), "{word:?}");
        assert!(!app.status.contains('\u{202e}'), "{:?}", app.status);
        staged |= app.status.contains("so");
        assert!(!render(&app, 120, 30).join("").contains('\u{202e}'));
    }
    assert!(staged);
}

/// The held rule says why in the words of the seat the field asks (T-2059):
/// a helper's open agy menu is a menu, whatever the ticket's own agent runs,
/// and over its full-screen viewer the refused key says so on the status line.
#[test]
fn a_helpers_open_menu_holds_the_field_in_the_menus_words() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", DONE);
    b.sessions.last_mut().unwrap().kind = SessionKind::Agy;
    let (mut app, _) = page(b, on_session(34));
    app.rich_keys = true;
    let shot = |pane: &str| {
        Some(crate::live::Live::fixed(
            uuid_n(34),
            crate::live::Shot {
                rows: crate::live::parse(pane),
                cols: 78,
                cursor: None,
                ..Default::default()
            },
        ))
    };
    let rule = "─".repeat(78);
    app.live = shot(&format!(
        "{rule}\n> Auto mode: edits & safe commands auto-approved (shift+tab…\n{rule}\n\
         Artifacts\n› proposal.md   open\n\
         Keyboard: ↑/↓ Navigate  enter Open  esc Done\n\
         auto · Gemini 4 Carbon · high"
    ));
    let lines = render(&app, 120, 30);
    assert!(app.ctx().ticket_box_held, "the helper's menu holds its field");
    assert!(lines.iter().any(|l| l.contains("held ∙ menu open in its pane")), "{lines:#?}");

    app.live = shot("proposal.md\n\n# Proposal\n\n↑/↓ Scroll · esc Back");
    let _ = render(&app, 120, 30);
    key(&mut app, KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(app.mode, Mode::Normal, "no ask field over the helper's viewer");
    assert!(app.status.contains("menu open in its pane"), "{}", app.status);
}

/// The offers with the definitions checked once (T-2153) are the ones the
/// check makes each time: whatever changes on the board, the page or this
/// machine, and however many times the rail asks.
#[test]
fn the_offers_are_checked_once_and_never_stale() {
    let plain = |app: &App| -> Vec<String> {
        let had = |name: &str| {
            let sessions = app.board.live_helpers(ulid_n(T3));
            let ended = app.board.helper_corpses(ulid_n(T3));
            sessions
                .chain(ended)
                .filter_map(|s| s.role.as_deref())
                .any(|r| mesimon_core::helper::same_name(r, name))
        };
        let t = app.board.ticket(ulid_n(T3)).unwrap();
        let off = app.board.column(&t.column).unwrap().settings.agent_tools
            == mesimon_core::board::AgentTools::Off;
        if !app.board.mcp_tools || off || t.is_archived() {
            return Vec::new();
        }
        let valid = app.board.valid_helpers();
        valid.into_iter().filter(|h| !had(&h.name)).map(|h| h.name.clone()).collect()
    };
    let offers = |app: &App| -> Vec<String> {
        let kept = app.helper_offers(ulid_n(T3)).into_iter().map(|h| h.name.clone()).collect();
        assert_eq!(kept, plain(app));
        kept
    };
    let checks = |app: &App| app.helpers_checked.borrow().checks;
    let (mut app, _) =
        App::for_test_logged(board(), Theme::new(Flavor::Graphite, Profile::TrueColor), false);
    app.screen = Screen::Ticket { ticket: ulid_n(T3), rail_idx: 0 };
    assert_eq!(offers(&app), ["reviewer", "verifier"]);
    let once = checks(&app);
    // Steps, frames, ticks and a snapshot that says the same: none checks.
    for key in ['j', 'j', 'k', 'j'] {
        press(&mut app, key);
        app.tick_reading(Some(std::time::Instant::now()), |_| Ok(None)).unwrap();
        render(&app, 120, 30);
    }
    app.board = std::sync::Arc::new((*app.board).clone());
    assert_eq!(offers(&app), ["reviewer", "verifier"]);
    assert_eq!(checks(&app), once, "checked again");

    // A definition changed in place, renamed, broken, repeated, added, moved
    // and removed.
    app.board_mut().helpers[1].text = "Verify it twice.".into();
    assert_eq!(app.helper_offers(ulid_n(T3))[1].text, "Verify it twice.");
    assert_eq!(checks(&app), once + 1);
    app.board_mut().helpers[1].name = "tester".into();
    assert_eq!(offers(&app), ["reviewer", "tester"]);
    app.board_mut().helpers[0].text = "a\u{1b}b".into();
    assert_eq!(offers(&app), ["tester"], "one the board would not keep");
    app.board_mut().helpers[0].text = "Read it.".into();
    app.board_mut().helpers.push(def("h-other", "TESTER"));
    assert_eq!(offers(&app), ["reviewer", "tester"], "a name taken");
    app.board_mut().helpers.swap(0, 1);
    assert_eq!(offers(&app), ["tester", "reviewer"]);
    app.board_mut().helpers.remove(0);
    assert_eq!(offers(&app), ["reviewer", "TESTER"]);
    let after = checks(&app);

    // What else decides an offer is read live, with no check of the prompts:
    // a helper started, stopped and gone,
    seat(app.board_mut(), 91, "reviewer", "astra", SessionState::Running);
    assert_eq!(offers(&app), ["TESTER"]);
    app.board_mut().sessions.last_mut().unwrap().state = CRASHED;
    assert_eq!(offers(&app), ["TESTER"], "still on the rail");
    app.board_mut().sessions.pop();
    assert_eq!(offers(&app), ["reviewer", "TESTER"]);
    // the agent programs on this machine,
    let row = |app: &App| rail_text(app);
    let with_all = row(&app);
    app.board_mut().tiers.retain(|t| t.provider == AgentProvider::Codex);
    app.board_mut().default_tier = Some("astra".into());
    assert_eq!(offers(&app), ["reviewer", "TESTER"]);
    assert_ne!(row(&app), with_all, "the row says what it would start on");
    // and what the board and its column allow.
    app.board_mut().mcp_tools = false;
    assert_eq!(offers(&app), [""; 0]);
    app.board_mut().mcp_tools = true;
    let column = app.board.ticket(ulid_n(T3)).unwrap().column.clone();
    let at = app.board.columns.iter().position(|c| c.name == column).unwrap();
    app.board_mut().columns[at].settings.agent_tools = mesimon_core::board::AgentTools::Off;
    assert_eq!(offers(&app), [""; 0]);
    app.board_mut().columns[at].settings.agent_tools = Default::default();
    assert_eq!(offers(&app), ["reviewer", "TESTER"]);
    assert_eq!(checks(&app), after, "none of it is the prompts'");
}

fn rail_text(app: &App) -> String {
    render(app, 120, 40).join("\n")
}

fn crown_wait(b: &mut Board, ticket: u128, n: u128, helper: bool) {
    use mesimon_core::seat::SeatKey;
    let id = ulid_n(ticket);
    let key = if helper { SeatKey::helper(id, uuid_n(n)) } else { SeatKey::primary(id) };
    let by = format!("agent:{}", uuid_n(n));
    b.ticket_mut(id).unwrap().set_mark(
        key,
        Some(Raised {
            by: by.clone(),
            at: "@100".into(),
            for_crown: true,
            reason: "Review the draft?".into(),
        }),
    );
    b.crown_waits.hands.insert(
        key,
        mesimon_core::board::CrownWait { id: ulid_n(n), by, quiet: true, by_notice: false },
    );
}

#[test]
fn golden_board_crown_wait() {
    let mut b = board();
    // Keep the two controls in the visible columns even at 80 cells.
    b.ticket_mut(ulid_n(5)).unwrap().column = "todo".into();
    b.ticket_mut(ulid_n(5)).unwrap().order = "c".into();
    crown_wait(&mut b, 5, 51, false);
    seat(&mut b, 34, "reviewer", "astra", DONE);
    crown_wait(&mut b, 3, 34, true);
    b.ticket_mut(ulid_n(4)).unwrap().open_hands.push(hand(41, "Which paper?"));
    assert_eq!(b.needs_you_tickets(), [ulid_n(4)].into());
    let mut app = app_graphite(b);
    app.cursor_col = 0;
    app.cursor_row = Some(1);
    for (w, h) in [(120, 30), (80, 24)] {
        let buf = cells(&app, w, h);
        let rows = lines_of(&buf);
        assert!(rows[0].contains("!1"));
        assert!(!rows.join("\n").contains("Review the draft?"));
        assert!(rows.iter().any(|s| s.contains("reviewer ↯")), "{rows:#?}");
        assert!(rows.iter().any(|s| s.contains("↯ Grapheme")), "{rows:#?}");
        let bolt = find_cell(&buf, "↯ Grapheme").unwrap();
        assert_eq!(buf[bolt].fg, app.theme.rest.dim2);
        golden(&format!("board_crown_wait_{w}x{h}"), &rows);
    }
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let rows = render(&app, 120, 30);
    click(&mut app, spot_of(&rows, "!1"));
    assert_eq!(app.ticket_page(), Some(ulid_n(4)));
}

#[test]
fn crown_wait_helper_keeps_spinner_and_has_a_quiet_page() {
    let mut b = board();
    seat(&mut b, 34, "reviewer", "astra", DONE);
    crown_wait(&mut b, 3, 34, true);
    let (rows, _) = card(b.clone());
    assert!(rows[0].contains("⠋ Fix"), "{rows:#?}");
    let (app, _) = page(b.clone(), on_session(34));
    let buf = cells(&app, 120, 30);
    let words = lines_of(&buf).join("\n");
    assert!(words.contains("waiting for crown") && words.contains("Review the draft?"), "{words}");
    assert_ne!(
        Some(buf[find_cell(&buf, "Review the draft?").unwrap()].fg),
        app.theme.attn_text().fg
    );
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().state = DONE;
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.peek = false;
    let rows = render(&app, 160, 30).join("\n");
    assert!(rows.contains("reviewer ↯") && !rows.contains("↯ Fix"), "{rows}");
    app.board_prefs.set_board_view(crate::prefs::BoardView::Table);
    assert!(render(&app, 120, 30).iter().any(|row| row.contains("↯ Fix")));
}

#[test]
fn crown_wait_incoming_bolt_without_owed_occupies_only_one_cell() {
    use super::super::card::{self, CardCtx, CrownMark};
    let mut b = board();
    crown_wait(&mut b, 5, 51, false);
    let t = b.ticket(ulid_n(5)).unwrap();
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    for row in [false, true] {
        let ctx = CardCtx {
            theme: &theme,
            width: 90,
            now_ms: 0,
            spin: 0,
            names_key: true,
            row,
            elsewhere: &Default::default(),
            waits: &b.crown_waits,
            no_worktree: false,
        };
        for (wake, owed) in [(true, false), (true, true), (false, false)] {
            let (lines, _) = card::render(
                &ctx,
                t,
                &[],
                false,
                None,
                true,
                false,
                false,
                None,
                true,
                None,
                &[],
                false,
                false,
                false,
                None,
                owed,
                None,
                None,
                None,
                None,
                CrownMark::None,
                None,
                None,
                None,
                None,
                None,
                false,
                None,
                &[],
                None,
                wake,
                false,
                false,
                None,
                None,
                None,
            );
            let words = lines.iter().map(|l| l.to_string()).collect::<String>();
            assert_eq!(words.matches('↯').count(), 1, "{words}");
            assert_eq!(words.contains("↯ Grapheme"), !wake, "{words}");
        }
    }
}
