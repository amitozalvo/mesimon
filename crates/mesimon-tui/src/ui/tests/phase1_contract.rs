use super::*;
use serde_json::json;

fn board(n: usize, closed: bool) -> Board {
    let mut b = fixture(false);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let mut value = serde_json::to_value(&*t).unwrap();
    let by = format!("agent:{}", uuid_n(51));
    let entries = [
        json!({"id":"h1","at_ms":1730973600000u64,"by":by,"reason":"Keep the accent?"}),
        json!({"id":"h2","at_ms":1730973660000u64,"by":by,"reason":"Which width?"}),
        json!({"id":"h3","at_ms":1730973720000u64,"by":by,"reason":"Ship the change?"}),
    ];
    value["open_hands"] = json!(&entries[if closed { 2 } else { 0 }..n]);
    if closed {
        let mut one = entries[0].clone();
        one["closed_by"] = json!("local");
        one["closed_ms"] = json!(1730973780000u64);
        let mut two = entries[1].clone();
        two["closed_by"] = json!(by);
        two["closed_ms"] = json!(1730973840000u64);
        value["closed_hands"] = json!([one, two]);
    }
    *t = serde_json::from_value(value).unwrap();
    b
}

// Fixture setup for tests about transcript content and actions. Navigation
// tests below the fixture use literal arrow sequences and visible labels.
fn walk_to_row(app: &mut App, wanted: impl Fn(&crate::app::RailRow<'_>) -> bool) {
    let Screen::Ticket { ticket, rail_idx } = app.screen else { panic!("ticket page") };
    let to = app.rail_rows(ticket).iter().position(wanted).expect("fixture row");
    let key = if to < rail_idx { KeyCode::Up } else { KeyCode::Down };
    // Full screen the rail is `s`'s list (T-2180).
    let listed = app.page_forced() && to != rail_idx;
    if listed {
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE).unwrap();
    }
    for _ in 0..to.abs_diff(rail_idx) {
        app.handle_key(key, KeyModifiers::NONE).unwrap();
    }
    if listed {
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    }
    app.poll_page_transcript();
}

fn select_hand_from_top(app: &mut App, n: usize) {
    walk_to_row(app, |row| matches!(row, crate::app::RailRow::Hand(i) if *i == n));
}

fn select_first_session(app: &mut App) {
    walk_to_row(app, |row| matches!(row, crate::app::RailRow::Session(_)));
}

fn select_open_hand(app: &mut App, id: &str) {
    let ticket = app.ticket_page().unwrap();
    let at = app.visit_hands(ticket).iter().position(|h| h.id == id).expect("fixture hand");
    select_hand_from_top(app, at);
    assert_eq!(app.selected_hand(ticket), Some(id));
}

/// Words on the selected row of the hand rail in a painted frame: the row
/// wearing the selection's highlight (no glyph says which; the person), its
/// hand's own `!` or `¡` mark taken off.
fn marked_rail_reason(buf: &ratatui::buffer::Buffer) -> Option<String> {
    let frame = lines_of(buf);
    let (at, head) = frame.iter().enumerate().find(|(_, row)| row.contains("NEEDS YOU"))?;
    let x = head[..head.find("NEEDS YOU")?].width() as u16;
    let ground = buf[(x, at as u16)].bg;
    frame[at + 1..]
        .iter()
        .enumerate()
        .map(|(i, line)| (at + 1 + i, line.chars().skip(x as usize).collect::<String>()))
        .take_while(|(_, line)| {
            !["SESSIONS", "NOTES", "PREVIEW", "raised a hand"]
                .iter()
                .any(|word| line.contains(word))
        })
        .find(|(y, line)| !line.trim().is_empty() && buf[(x, *y as u16)].bg != ground)
        .map(|(_, line)| line.trim_start_matches([' ', '!', '¡']).trim_end().to_string())
}

fn rail_heading_x(lines: &[String]) -> u16 {
    let header =
        if lines.iter().any(|s| s.contains("NEEDS YOU")) { "NEEDS YOU" } else { "SESSIONS" };
    spot_of(lines, header).0
}

// Session transcript assertions read the left pane alone: the same reason
// legitimately appears a second time on its new rail row.
fn wide_preview(app: &App, height: u16) -> Vec<String> {
    let lines = render(app, 120, height);
    let rail = rail_heading_x(&lines).saturating_sub(1) as usize;
    lines.iter().map(|l| l.chars().take(rail).collect::<String>().trim_end().to_owned()).collect()
}

#[path = "hand_rail.rs"]
mod hand_rail;

fn assert_question_ink(cell: &ratatui::buffer::Cell, theme: &Theme) {
    assert_eq!(cell.bg, theme.bg.unwrap_or(Color::Reset), "question changed the transcript ground");
    assert!(
        !cell.modifier.intersects(
            Modifier::REVERSED
                | Modifier::UNDERLINED
                | Modifier::DIM
                | Modifier::HIDDEN
                | Modifier::SLOW_BLINK
                | Modifier::RAPID_BLINK
        ),
        "question ink: {cell:?}"
    );
    if cell.fg != Color::Reset {
        assert_ne!(cell.fg, cell.bg, "question letters disappeared");
    }
}

fn frame(n: usize, page: bool, closed: bool, w: u16, h: u16, want: &str) {
    let mut fixture = board(n, closed);
    // Shells on the rail leave the whole pasted frame representable in a
    // ticket note (no block-element art).
    if page && (w, h) == (120, 24) {
        let shell = |n| session(n, ulid_n(5), SessionKind::Bash, SessionState::Running);
        fixture.sessions.extend((52..56).map(shell));
    }
    let mut app = app_graphite(fixture);
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    if page {
        press(&mut app, ' ');
        select_hand_from_top(&mut app, usize::from(!closed));
    }
    let buffer = cells(&app, w, h);
    let actual = lines_of(&buffer);
    // These are the pre-build frames, deliberately outside the golden updater.
    assert_eq!(actual.join("\n") + "\n", want);
    if page {
        for (index, reason) in
            ["Keep the accent?", "Which width?", "Ship the change?"].iter().enumerate()
        {
            // A wide page repeats the words on the rail. Inspect the
            // conversation itself for its focused and historical inks.
            let (x, y) = if w >= 120 {
                spot_of(&wide_preview(&app, h), reason)
            } else {
                spot_of(&actual, reason)
            };
            let cell = &buffer[(x, y)];
            if closed && index < 2 {
                assert_eq!(Some(cell.fg), app.theme.attn_faded().fg, "{reason}");
            } else if !closed && w >= 120 && index != 1 {
                assert!(
                    cell.fg != app.theme.attn || cell.modifier.contains(Modifier::DIM),
                    "{reason}"
                );
            } else if w >= 120 {
                assert_question_ink(cell, &app.theme);
            } else {
                assert_eq!(cell.fg, app.theme.attn, "{reason}");
            }
        }
    }
}

macro_rules! screen {
    ($(#[$attr:meta])* $name:ident,$n:expr,$page:expr,$closed:expr,$w:expr,$h:expr,$file:literal) => {
        #[test]
        $(#[$attr])*
        fn $name() {
            frame(
                $n,
                $page,
                $closed,
                $w,
                $h,
                include_str!(concat!("../../../testdata/golden/person_hands/", $file, ".txt")),
            );
        }
    };
}
screen!(
    #[ignore = "phase 1 contract"]
    card_one,
    1,
    false,
    false,
    120,
    30,
    "board_one_120x30"
);
screen!(
    #[ignore = "phase 1 contract"]
    card_three,
    3,
    false,
    false,
    120,
    30,
    "board_three_120x30"
);
screen!(page_second_selected, 3, true, false, 120, 24, "ticket_three_120x24");
screen!(page_person_lowered_and_asker_withdrew, 3, true, true, 120, 30, "ticket_closed_120x30");
screen!(page_narrow, 3, true, false, 80, 24, "ticket_three_80x24");

#[test]
#[ignore = "phase 1 contract"]
fn leaving_a_page_does_not_acknowledge_a_hand() {
    let mut app = app_graphite(fixture_raised());
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    app.on_key(KeyCode::Char(' '), KeyModifiers::NONE).unwrap();
    assert!(matches!(app.screen, Screen::Ticket { .. }));
    assert!(app.board.ticket(ulid_n(5)).unwrap().has_open_hand());
    app.on_key(KeyCode::Char('q'), KeyModifiers::NONE).unwrap();
    assert!(matches!(app.screen, Screen::Board));
    assert!(app.board.ticket(ulid_n(5)).unwrap().has_open_hand());
}

#[test]
fn lower_names_the_selected_id_even_when_two_askers_used_the_same_words() {
    for (steps, id) in [(0, "h1"), (1, "h2"), (2, "h3")] {
        let mut b = board(3, false);
        b.sessions.push(session(
            52,
            ulid_n(5),
            SessionKind::Codex,
            SessionState::Exited { reason: ExitReason::Killed },
        ));
        let t = b.ticket_mut(ulid_n(5)).unwrap();
        t.open_hands[1].reason = t.open_hands[0].reason.clone();
        t.open_hands[1].by = format!("agent:{}", uuid_n(52));
        let (mut app, sent) =
            App::for_test_logged(b, Theme::new(Flavor::Graphite, Profile::TrueColor), false);
        app.cursor_col = 2;
        app.cursor_row = Some(0);
        press(&mut app, ' ');
        select_hand_from_top(&mut app, steps);
        render(&app, 120, 30);
        assert!(!sent.borrow().iter().any(|s| s.starts_with("LowerHand")));
        lower_from_sheet(&mut app);
        let log = sent.borrow();
        let lowers: Vec<_> = log.iter().filter(|s| s.starts_with("LowerHand")).collect();
        assert_eq!(lowers.len(), 1, "{log:?}");
        assert!(lowers[0].contains(&format!("\"{id}\"")), "{:?}", lowers[0]);
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn hand_rows_interleave_with_their_askers_words_once_at_raise_time() {
    let mut b = fixture(false);
    let t = b.ticket_mut(ulid_n(3)).unwrap();
    let mut v = serde_json::to_value(&*t).unwrap();
    let asker = format!("agent:{}", uuid_n(31));
    v["open_hands"] = json!([
        {"id":"h1","by":asker,"at_ms":1730973660000u64,"reason":"Revised width?"},
        {"id":"h2","by":asker,"at_ms":1730973780000u64,"reason":"Keep the label?"},
        {"id":"h3","by":format!("agent:{}",uuid_n(32)),"at_ms":1730973840000u64,"reason":"Another seat's question"}
    ]);
    *t = serde_json::from_value(v).unwrap();
    let events = [
        json!({"type":"user","uuid":"1","timestamp":"2024-11-07T10:00:00Z","message":{"role":"user","content":"Measure the label."}}),
        json!({"type":"assistant","uuid":"2","timestamp":"2024-11-07T10:01:00Z","message":{"role":"assistant","content":[{"type":"tool_use","id":"call","name":"mcp__mesimon__raise_hand","input":{"reason":"Original width?"}}]}}),
        json!({"type":"assistant","uuid":"3","timestamp":"2024-11-07T10:02:00Z","message":{"role":"assistant","content":[{"type":"text","text":"Measured both labels."}]}}),
        json!({"type":"user","uuid":"4","timestamp":"2024-11-07T10:04:00Z","message":{"role":"user","content":"Count the columns."}}),
    ];
    let body = events.iter().map(|r| format!("{r}\n")).collect::<String>();
    let path = write_transcript("phase1-order", &body);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    select_first_session(&mut app);
    let page = wide_preview(&app, 50).join("\n");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    let mut cursor = 0;
    for words in [
        "Measure the label.",
        "Revised width?",
        "Measured both labels.",
        "Keep the label?",
        "Count the columns.",
    ] {
        assert_eq!(page.matches(words).count(), 1, "{words}: {page}");
        cursor += page[cursor..].find(words).expect("raise-time order") + words.len();
    }
    assert!(!page.contains("Original width?") && !page.contains("Another seat's question"));
}

#[path = "cold_read.rs"]
mod cold_read;

#[path = "last_read.rs"]
mod last_read;

#[path = "hand_invariant.rs"]
mod hand_invariant;

#[path = "phase2_answers.rs"]
mod phase2_answers;

#[path = "hand_rule_probe.rs"]
mod hand_rule_probe;

#[path = "change_proposals.rs"]
mod change_proposals;

#[path = "hand_detail.rs"]
mod hand_detail;

#[path = "hand_open.rs"]
mod hand_open;
#[path = "hand_whole.rs"]
mod hand_whole;

#[path = "crown_page_speed.rs"]
mod crown_page_speed;
#[path = "full_page.rs"]
mod full_page;
#[path = "full_page_speed.rs"]
mod full_page_speed;

#[path = "nav_pass.rs"]
mod nav_pass;

#[path = "message_walk.rs"]
mod message_walk;

#[path = "hand_at_once.rs"]
mod hand_at_once;

/// T-1595: with a hand selected, the conversation around it is muted and
/// `^n` walks the hand's own links, not the muted messages under it; the
/// walked key hangs its tip. A hand with no link leaves the walk the
/// window's, and the session's row walks the whole window as before.
#[test]
fn a_selected_hands_links_are_the_walk() {
    fn app_with(reason: &str, live: bool) -> (App, std::path::PathBuf) {
        let mut b = board(1, false);
        b.ticket_mut(ulid_n(5)).unwrap().open_hands[0].reason = reason.into();
        let mut rows = vec![json!({
            "uuid": "one", "type": "assistant", "timestamp": "2024-11-07T10:00:00Z",
            "message": {"role": "assistant", "content": [{
                "type": "tool_use", "id": "one", "name": "mcp__mesimon__raise_hand",
                "input": {"reason": reason}
            }]}
        })];
        for n in 0..16 {
            rows.push(json!({
                "uuid": format!("prompt-{n}"), "type": "user",
                "timestamp": format!("2024-11-07T10:02:{n:02}Z"),
                "message": {"role": "user", "content": format!("Review proof {n} with T-2.")}
            }));
        }
        let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
        let path = write_transcript(&format!("hand-walk-{live}-{}", reason.len()), &text);
        b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
            Some(path.to_string_lossy().into_owned());
        let mut app = app_graphite(b);
        hand_rail::open_ticket(&mut app);
        app.poll_page_transcript();
        if live {
            app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
        }
        app.now = || 1_000_000;
        (app, path)
    }
    let walked = |app: &App| app.picked_link().map(|l| l.copied().1.to_string());
    for (w, h) in [(120u16, 30u16), (80, 24)] {
        for live in [false, true] {
            let (mut app, path) = app_with("Merge after T-1 lands?", live);
            select_open_hand(&mut app, "h1");
            let _ = render(&app, w, h);
            next_link(&mut app);
            assert_eq!(walked(&app).as_deref(), Some("T-1"), "{w}x{h} live={live}");
            let _ = cells(&app, w, h);
            app.now = || 1_000_000 + 10 * crate::theme::TIP_RISE_MS;
            let tip = lines_of(&cells(&app, w, h)).join("\n");
            assert!(tip.contains("│ Decay treatments"), "{w}x{h} live={live}:\n{tip}");
            // Its only link: past it, none, never a muted one.
            next_link(&mut app);
            assert_eq!(walked(&app), None, "{w}x{h} live={live}");

            // On the wide page's session row the window is the walk, newest
            // first (the narrow one previews that row otherwise).
            if w >= 120 {
                select_first_session(&mut app);
                let _ = render(&app, w, h);
                next_link(&mut app);
                assert_eq!(walked(&app).as_deref(), Some("T-2"), "{w}x{h} live={live}");
            }
            std::fs::remove_dir_all(path.parent().unwrap()).unwrap();

            // A hand with no link of its own: the muted words still walk.
            let (mut app, path) = app_with("Merge it now?", live);
            select_open_hand(&mut app, "h1");
            let _ = render(&app, w, h);
            next_link(&mut app);
            assert_eq!(walked(&app).as_deref(), Some("T-2"), "{w}x{h} live={live}");
            std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
        }
    }
}

/// T-1595 on the rows a conversation with no transcript draws: of two
/// hands, the selected one's link is walked, not the muted other's.
#[test]
fn of_two_hands_without_a_transcript_the_selected_ones_links_walk() {
    let mut b = board(2, false);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    t.open_hands[0].reason = "Keep T-1 as it is?".into();
    t.open_hands[1].reason = "Close T-2 after?".into();
    for (w, h) in [(120u16, 30u16), (80, 24)] {
        let mut app = app_graphite(b.clone());
        hand_rail::open_ticket(&mut app);
        app.now = || 1_000_000;
        for (id, key) in [("h1", "T-1"), ("h2", "T-2")] {
            select_open_hand(&mut app, id);
            let _ = render(&app, w, h);
            next_link(&mut app);
            assert_eq!(app.picked_link().map(|l| l.copied().1.to_string()).as_deref(), Some(key));
            next_link(&mut app);
            assert!(app.picked_link().is_none(), "{w}x{h} {id}: walked past its hand");
        }
    }
}

/// T-1595 review: a pick belongs to the row it was made on. Stepping to
/// another hand of the same asker, linked or not, or to its session lets
/// it go, so Enter is the landed row's and the old key tips to the pointer.
#[test]
fn a_rail_step_lets_the_hands_pick_go() {
    for (second, transcript) in [
        ("Close T-2 after?", false),
        ("Close it after?", false),
        ("Close T-2 after?", true),
        ("Close it after?", true),
    ] {
        let mut b = board(2, false);
        let t = b.ticket_mut(ulid_n(5)).unwrap();
        t.open_hands[0].reason = "Keep T-1 as it is?".into();
        t.open_hands[1].reason = second.into();
        let mut path = None;
        if transcript {
            let rows: String = ["Keep T-1 as it is?", second]
                .iter()
                .enumerate()
                .map(|(n, reason)| {
                    let row = json!({
                        "uuid": format!("r{n}"), "type": "assistant",
                        "timestamp": format!("2024-11-07T10:0{n}:00Z"),
                        "message": {"role": "assistant", "content": [{
                            "type": "tool_use", "id": format!("r{n}"),
                            "name": "mcp__mesimon__raise_hand", "input": {"reason": reason}
                        }]}
                    });
                    format!("{row}\n")
                })
                .collect();
            let p = write_transcript(&format!("hand-step-{}", second.len()), &rows);
            b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path =
                Some(p.to_string_lossy().into_owned());
            path = Some(p);
        }
        let mut app = app_graphite(b);
        hand_rail::open_ticket(&mut app);
        app.poll_page_transcript();
        app.now = || 1_000_000;
        let case = format!("{second:?} transcript={transcript}");

        select_open_hand(&mut app, "h1");
        let _ = render(&app, 120, 30);
        next_link(&mut app);
        assert_eq!(app.picked_link().map(|l| l.copied().1.to_string()).as_deref(), Some("T-1"));

        select_open_hand(&mut app, "h2");
        let frame = render(&app, 120, 30);
        assert!(app.picked_link().is_none(), "{case}: the pick followed onto h2");
        // The old key is plain words again: the pointer tips it.
        let (x, y) = frame
            .iter()
            .enumerate()
            .filter_map(|(y, l)| l.find("Keep T-1").map(|i| (l[..i].width(), y)))
            .min()
            .expect("h1's words on screen");
        app.pointer.set(Some((x as u16 + 5, y as u16)));
        let hover = render(&app, 120, 30).join("\n");
        assert!(hover.contains("│ Decay treatments"), "{case}: T-1 tips on h2:\n{hover}");
        app.pointer.set(None);

        // And on the session's row, Enter is the row's.
        select_open_hand(&mut app, "h1");
        let _ = render(&app, 120, 30);
        next_link(&mut app);
        assert!(app.picked_link().is_some(), "{case}");
        select_first_session(&mut app);
        let _ = render(&app, 120, 30);
        assert!(app.picked_link().is_none(), "{case}: the pick followed onto the session");
        if let Some(p) = path {
            std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        }
    }
}

/// Whether `text` offers an `X` on a hand: `X dismiss` (a decided
/// proposal's) or `X lower` (the sheet's, gone since T-1962).
fn offers_x(text: &str) -> bool {
    text.contains("X dismiss") || text.contains("X lower")
}

/// The person lowers the selected hand from its sheet (T-1962): Enter opens
/// it, the cursor goes down to its "Lower the hand" row, Enter lowers it.
/// `X` is a decided proposal's alone, on the page and in the sheet.
fn lower_from_sheet(app: &mut App) {
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    to_lower_row(app);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
}

/// Moves the open sheet's cursor to its "Lower the hand" row by arrow keys.
fn to_lower_row(app: &mut App) {
    let (s, h) = app.sheet_hand().map(|(s, h)| (s.clone(), h.clone())).expect("a sheet open");
    let rows = app.sheet_rows(&s, &h);
    let at = rows.iter().position(|r| r.label == "Lower the hand").expect("a Lower row");
    for _ in s.cursor..at {
        app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    }
    let s = app.answers.sheet.as_ref().unwrap();
    assert_eq!(s.cursor, at, "the cursor on the Lower row");
}
