//! The ticket page's preview full screen (T-2029): `tab` slides the rail
//! off, the arrows walk the raised hands of the session read, and a drag
//! copies the conversation's words alone.
use super::hand_open::{at, holds, mouse, now, set_clock, settle, BIG, SMALL, T0};
use super::phase2_answers::*;
use super::*;
use ratatui::crossterm::event::{MouseButton, MouseEventKind};

const WIDE: (u16, u16) = (150, 40);
const LONG: &str = "The spring sheet came back with the margins one millimetre short on the left, so I moved every plate and measured the whole signature again before writing this down for the printer.";
const URL: &str = "https://portal.example.com/vendors/forms/submissions/quarterly/2026/spring-portfolio/plates/left-margin/measurements/second-pass/signature-04";
const THIRD: &str = "Which cover stock?";

/// One conversation with three hands waiting, `gap` lines of talk between
/// them, and a hand another session of the ticket raised.
fn talk(name: &str, gap: usize) -> Board {
    let mut lines = vec![agy_prompt(0, T1 - 9000, "Print the winter catalogue")];
    let say = |lines: &mut Vec<serde_json::Value>, words: String| {
        let i = lines.len();
        lines.push(json!({"step_index":i,"source":"MODEL","type":"PLANNER_RESPONSE",
            "status":"DONE","created_at":iso(T1 + 1000 * i as u64),"content":words}));
    };
    let mut raised = Vec::new();
    for (n, reason) in [PAPER, RUN, THIRD].into_iter().enumerate() {
        say(&mut lines, format!("Part {n}. {LONG}"));
        for i in 0..gap {
            say(&mut lines, format!("Proof {n}-{i} is on the wall."));
        }
        let i = lines.len();
        raised.push(T1 + 1000 * i as u64);
        lines.push(agy_call(i, T1 + 1000 * i as u64, reason));
    }
    say(&mut lines, format!("Last part. {LONG}"));
    for i in 0..gap {
        say(&mut lines, format!("Proof 3-{i} is on the wall."));
    }
    say(&mut lines, format!("The sheet: {URL}"));
    let jsonl: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let path = write_transcript(&format!("t2029-{name}"), &jsonl);
    let (mut a, mut b) = (paper(), run());
    a["at_ms"] = json!(raised[0]);
    b["at_ms"] = json!(raised[1]);
    let ask = json!({"kind":"decision","why":"The binder holds both.","options":["Card","Cloth"]});
    let c = hand("cover", THIRD, ask, raised[2]);
    let mut other = hand("other", "Is the invoice mine?", json!(null), raised[2] + 500);
    other["by"] = json!(format!("agent:{}", uuid_n(52)));
    other["conversation"] = json!("cat-52");
    let mut board = snapshot(vec![a, b, c, other]);
    let rec = board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path = Some(path.display().to_string());
    board.sessions.push(session(52, ulid_n(5), SessionKind::Claude, SessionState::Running));
    board
}

fn page(name: &str, gap: usize, size: (u16, u16)) -> Page {
    set_clock(0);
    let mut p = Page::new(talk(name, gap), size);
    p.app.now = now;
    p.frame();
    p
}

/// A frame past every motion.
fn rest(p: &mut Page) -> Vec<String> {
    // A slide's clock starts with its first frame.
    p.frame();
    settle_preview(&mut p.app);
    settle(p, now() - T0)
}

fn lit(p: &Page) -> Option<String> {
    p.app.rail_hand().map(|(row, _)| row.id)
}

/// The cursor on the session whose conversation has the hands.
fn on_session(p: &mut Page) {
    select_first_session(&mut p.app);
    p.frame();
}

/// What a drag from `a` to `b` copies.
fn drag(p: &mut Page, a: (u16, u16), b: (u16, u16)) -> String {
    mouse(p, MouseEventKind::Down(MouseButton::Left), a);
    p.frame();
    mouse(p, MouseEventKind::Drag(MouseButton::Left), b);
    p.frame();
    mouse(p, MouseEventKind::Up(MouseButton::Left), b);
    crate::clipboard::COPIED.with(|c| c.borrow().last().cloned()).unwrap()
}

fn click(p: &mut Page, at: (u16, u16)) {
    mouse(p, MouseEventKind::Down(MouseButton::Left), at);
    mouse(p, MouseEventKind::Up(MouseButton::Left), at);
}

/// The conversation's rows as one text, from its window's top.
fn words(lines: &[String], width: usize) -> String {
    let rows = lines[5..lines.len() - 1].iter().filter(|l| !l.contains("raised hand"));
    let rows = rows.map(|l| l.chars().take(width).collect::<String>().trim().to_string());
    rows.filter(|l| !l.is_empty() && !l.starts_with("agy")).collect::<Vec<_>>().join(" ")
}

/// `tab` leaves the conversation alone on the page: no rail, no shin, its
/// words at the whole width. `tab` or Esc is the page as it was, and the
/// Esc after it the board.
#[test]
fn tab_takes_the_rail_away_and_tab_or_esc_brings_it_back() {
    for size in [BIG, SMALL, WIDE] {
        for back in [KeyCode::Tab, KeyCode::Esc] {
            let mut p = page(&format!("toggle-{}-{back:?}", size.0), 14, size);
            let before = rest(&mut p);
            assert!(holds(&before, "SESSIONS") && holds(&before, "NEEDS YOU"), "{size:?}");
            p.press(KeyCode::Tab);
            let full = rest(&mut p);
            let shown = full.join("\n");
            for gone in ["SESSIONS", "NEEDS YOU", "PREVIEW", "Is the invoice mine?", "▄▀▀▀▄▄"]
            {
                assert!(!holds(&full, gone), "{size:?} {gone}\n{shown}");
            }
            assert_eq!(full[..3], before[..3], "{size:?}: the ticket's header stays");
            assert!(full[4].contains("✓ ᐱ agy") && full[4].contains("tab back"), "{shown}");
            assert!(full.last().unwrap().contains("esc back"), "{shown}");
            assert_eq!(lit(&p).as_deref(), Some("paper"), "{size:?}: its hand still lit");
            p.press(back);
            assert_eq!(rest(&mut p), before, "{size:?} {back:?}: the page as it was");
            p.press(KeyCode::Esc);
            assert!(matches!(p.app.screen, Screen::Board), "{size:?}");
            p.untouched();
        }
    }
}

/// The frames the person approved: on a hand, between hands, at the foot,
/// and a hand open in it.
#[test]
fn full_page_frames() {
    for size in [BIG, SMALL, WIDE] {
        let shot = |p: &mut Page, what: &str| {
            let name = format!("full_page/{what}_{}x{}", size.0, size.1);
            golden(&name, &rest(p));
        };
        let mut p = page(&format!("frames-{}", size.0), 14, size);
        p.press(KeyCode::Tab);
        shot(&mut p, "first_hand");
        p.press(KeyCode::Down);
        shot(&mut p, "between");
        p.enter();
        shot(&mut p, "open");
        p.press(KeyCode::Esc);
        p.press(KeyCode::Down);
        rest(&mut p);
        p.press(KeyCode::Down);
        shot(&mut p, "foot");
    }
}

/// The arrows go between the hands of the conversation read, never another
/// session's: down past the last to the foot with no hand lit, up from
/// there to the last, and up from the first nowhere.
#[test]
fn the_arrows_walk_that_sessions_raised_hands() {
    for size in [BIG, SMALL] {
        let mut p = page(&format!("walk-{}", size.0), 14, size);
        p.press(KeyCode::Tab);
        rest(&mut p);
        let mut seen = vec![lit(&p)];
        for key in [KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Down] {
            p.press(key);
            let lines = rest(&mut p);
            if let Some(id) = lit(&p) {
                let words = if id == "run" { RUN } else { THIRD };
                assert!(holds(&lines, words), "{size:?} {id}\n{}", lines.join("\n"));
            } else {
                let v = p.app.preview.view.get();
                assert_eq!(v.offset, v.max, "{size:?}: the foot");
            }
            seen.push(lit(&p));
        }
        let ids = |ids: &[Option<&str>]| -> Vec<Option<String>> {
            ids.iter().map(|id| id.map(str::to_string)).collect()
        };
        assert_eq!(seen, ids(&[Some("paper"), Some("run"), Some("cover"), None, None]), "{size:?}");
        let mut seen = Vec::new();
        for _ in 0..4 {
            p.press(KeyCode::Up);
            rest(&mut p);
            seen.push(lit(&p));
        }
        assert_eq!(seen, ids(&[Some("cover"), Some("run"), Some("paper"), Some("paper")]));
        // Enter answers the hand they lit, and the page again has its row.
        p.press(KeyCode::Down);
        rest(&mut p);
        p.enter();
        assert_eq!(p.app.answers.sheet.as_ref().map(|s| s.id.as_str()), Some("run"), "{size:?}");
        p.press(KeyCode::Esc);
        assert!(p.app.page_full(), "{size:?}: Esc folds the hand first");
        p.press(KeyCode::Tab);
        rest(&mut p);
        assert_eq!(p.app.selected_hand(ulid_n(5)), Some("run"), "{size:?}");
        // The other session's hand is walked in its own conversation alone.
        select_open_hand(&mut p.app, "other");
        p.press(KeyCode::Tab);
        for key in [KeyCode::Up, KeyCode::Up] {
            p.press(key);
            rest(&mut p);
            assert_eq!(lit(&p).as_deref(), Some("other"), "{size:?}");
        }
        p.untouched();
    }
}

/// With none of its hands waiting the arrows move nothing, there is no
/// pill, and `j` `k` scroll.
#[test]
fn a_session_with_no_raised_hand_has_no_walk() {
    let mut b = talk("none", 14);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands.retain(|h| h.id == "other");
    set_clock(0);
    let mut p = Page::new(b, BIG);
    p.app.now = now;
    on_session(&mut p);
    p.press(KeyCode::Tab);
    let foot = rest(&mut p);
    assert!(!holds(&foot, "raised hand ") && !holds(&foot, "raised hands"), "{}", foot.join("\n"));
    for key in [KeyCode::Up, KeyCode::Down] {
        p.press(key);
        assert_eq!(rest(&mut p), foot, "{key:?}");
    }
    p.press(KeyCode::Char('k'));
    p.press(KeyCode::Char('k'));
    assert_ne!(rest(&mut p), foot, "k scrolls");
    p.press(KeyCode::Char('j'));
    p.press(KeyCode::Char('j'));
    assert_eq!(rest(&mut p), foot, "and j back");
}

/// The pills say how many hands wait past the window's edges, each on a row
/// with no words, and a click on one goes to the nearest.
#[test]
fn the_pills_count_the_hands_out_of_sight_and_a_click_goes_there() {
    for size in [BIG, SMALL] {
        let mut p = page(&format!("pills-{}", size.0), 14, size);
        p.press(KeyCode::Tab);
        let lines = rest(&mut p);
        assert!(holds(&lines, "2 raised hands ↓") && !holds(&lines, "↑ "), "{}", lines.join("\n"));
        let click = |p: &mut Page, words: &str| {
            let lines = rest(p);
            let at = spot_of(&lines, words);
            let row = lines[at.1 as usize].replace("Jump to bottom ∙ ] ↓", "");
            assert_eq!(row.trim(), words, "{size:?}: alone on its row");
            mouse(p, MouseEventKind::Down(MouseButton::Left), at);
            mouse(p, MouseEventKind::Up(MouseButton::Left), at);
            rest(p);
            lit(p)
        };
        assert_eq!(click(&mut p, "2 raised hands ↓").as_deref(), Some("run"), "{size:?}");
        let lines = rest(&mut p);
        assert!(holds(&lines, " raised hand ↑") && holds(&lines, " raised hand ↓"), "{size:?}");
        assert_eq!(click(&mut p, "raised hand ↓").as_deref(), Some("cover"), "{size:?}");
        assert_eq!(click(&mut p, "2 raised hands ↑").as_deref(), Some("run"), "{size:?}");
        assert_eq!(click(&mut p, "raised hand ↑").as_deref(), Some("paper"), "{size:?}");
        // In the needs-you ink, the lit hand's page receding around it.
        let buf = p.frame();
        let (x, y) = spot_of(&lines_of(&buf), "2 raised hands ↓");
        assert_eq!(Some(buf[(x, y)].fg), p.app.theme.attn_text().fg, "{size:?}");
        p.untouched();
    }
}

/// The words the reader has at the top stay there both ways, wrapped again
/// at the other width; at the foot the page stays at the foot.
#[test]
fn the_readers_place_is_kept_across_the_two_widths() {
    for size in [BIG, WIDE] {
        let mut p = page(&format!("place-{}", size.0), 14, size);
        on_session(&mut p);
        let foot = rest(&mut p);
        assert!(holds(&foot, "signature-04"), "{size:?}");
        p.press(KeyCode::Tab);
        assert!(holds(&rest(&mut p), "signature-04"), "{size:?}: still at the foot");
        p.press(KeyCode::Tab);
        assert_eq!(rest(&mut p), foot, "{size:?}");
        for _ in 0..2 {
            p.press(KeyCode::PageUp);
            rest(&mut p);
        }
        let top: String = words(&rest(&mut p), 80).chars().take(40).collect();
        for full in [true, false] {
            p.press(KeyCode::Tab);
            let lines = rest(&mut p);
            let width = if full { size.0 as usize } else { 80 };
            // On the window's first row that has words: the row it was, or
            // the longer one its words are part of now.
            let at = words(&lines, width).find(&top).expect("still in view");
            assert!(at < width, "{size:?} full {full}: {at}\n{}", lines.join("\n"));
        }
    }
}

/// The rail slides off over 180 ms and back: the words stand from the first
/// frame where they will rest, the rail goes right over them, and a press
/// mid-way turns it round from where it is.
#[test]
fn the_rail_slides_off_over_words_that_stand_still() {
    for size in [BIG, WIDE] {
        let rail_at =
            |lines: &[String]| lines[4].find("NEEDS YOU").map(|b| lines[4][..b].chars().count());
        let mut p = page(&format!("slide-{}", size.0), 14, size);
        let stands = rail_at(&rest(&mut p)).unwrap();
        let t = now() - T0;
        p.press(KeyCode::Tab);
        let frames: Vec<_> = [0, 48, 112].iter().map(|ms| at(&p, t + ms)).collect();
        assert!(p.app.animating(), "{size:?}: it moves");
        let done = settle(&p, t);
        assert!(p.app.full_slide().is_none(), "{size:?}: 180 ms");
        assert_eq!(rail_at(&frames[0]), Some(stands), "{size:?}: from its place");
        let x: Vec<_> = frames.iter().map(|f| rail_at(f).unwrap_or(size.0 as usize)).collect();
        assert!(x[0] < x[1] && x[1] < x[2], "{size:?}: to the right {x:?}");
        for (f, x) in frames.iter().zip(&x) {
            for (y, line) in f.iter().enumerate().take(size.1 as usize - 1).skip(5) {
                let left =
                    |l: &str| l.chars().take(x - 6).collect::<String>().trim_end().to_string();
                assert_eq!(left(line), left(&done[y]), "{size:?} row {y}: the words stand");
            }
        }
        // Back, and round again half way: no jump.
        let t = now() - T0;
        p.press(KeyCode::Tab);
        at(&p, t);
        let half = rail_at(&at(&p, t + 48)).unwrap();
        p.press(KeyCode::Tab);
        assert_eq!(rail_at(&at(&p, t + 48)), Some(half), "{size:?}: turned round in place");
        assert_eq!(settle(&p, t + 48), done, "{size:?}");
        // A key mid-slide is not held back; the pointer waits for the rest.
        let t = now() - T0;
        p.press(KeyCode::Tab);
        at(&p, t);
        let mid = at(&p, t + 48);
        let over = spot_of(&mid, "SESSIONS");
        mouse(&mut p, MouseEventKind::Down(MouseButton::Left), (over.0, over.1 + 2));
        mouse(&mut p, MouseEventKind::Up(MouseButton::Left), (over.0, over.1 + 2));
        assert_eq!(lit(&p).as_deref(), Some("paper"), "{size:?}: no click lands mid-slide");
        p.press(KeyCode::Char('j'));
        assert_eq!(lit(&p).as_deref(), Some("run"), "{size:?}: the key does");
    }
}

/// Where the page has no preview heading to say it, its footer offers the
/// key, from the first frame.
#[test]
fn a_narrow_pages_footer_offers_the_full_screen_at_once() {
    let (app, path) = app_live("t2029-narrow", false);
    for (w, says) in [(120, false), (80, true), (120, false), (80, true)] {
        let lines = render(&app, w, 24);
        let foot = lines.last().unwrap();
        assert_eq!(foot.contains("enter focus ∙ tab full screen"), says, "{w}: {foot}");
        assert_eq!(lines[4].contains("tab full screen"), !says, "{w}: {}", lines[4]);
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// With Card moves off, or the window unfocused, it is one frame.
#[test]
fn with_card_moves_off_the_full_screen_is_one_frame() {
    for size in [BIG, SMALL] {
        let mut p = page(&format!("still-{}", size.0), 14, size);
        p.app.prefs.card_moves = false;
        let before = p.lines();
        p.press(KeyCode::Tab);
        let full = p.lines();
        assert!(full[4].contains("tab back") && !holds(&full, "SESSIONS"), "{size:?}");
        assert!(p.app.full_slide().is_none());
        p.press(KeyCode::Tab);
        assert_eq!(p.lines(), before, "{size:?}");
    }
}

/// A drag down the conversation copies its words alone: wrapped rows as the
/// one line they were, a broken address whole, no gutter, no pill and none
/// of the rail.
#[test]
fn a_drag_copies_the_conversations_words_alone() {
    for size in [BIG, SMALL, WIDE] {
        let mut p = page(&format!("drag-{}", size.0), 1, size);
        on_session(&mut p);
        p.press(KeyCode::Tab);
        let lines = rest(&mut p);
        let last = lines.iter().rposition(|l| l.contains("signature-04")).expect("the foot");
        let from = lines.iter().rposition(|l| l.contains("Last part.")).expect("the last part");
        // From the left edge past the last cell of the last row.
        let got = drag(&mut p, (0, from as u16), (size.0 - 2, last as u16));
        let want = format!(
            "Last part. {LONG}\n\nagy  >1y\nProof 3-0 is on the wall.\n\nagy  >1y\nThe sheet: {URL}"
        );
        assert_eq!(got, want, "{size:?}\n{}", lines.join("\n"));
        // Over a raised hand: its words, not its bar or its key.
        p.press(KeyCode::Up);
        let lines = rest(&mut p);
        let head = lines.iter().position(|l| l.contains("▎ ! agy raised")).unwrap() as u16;
        let got = drag(&mut p, (0, head), (size.0 - 2, head + 2));
        assert_eq!(
            got,
            format!("! agy raised a hand  >1y ∙ 2 choices\n{THIRD}\nThe binder holds both.")
        );
        // From the pill's row, up or down, the pill is not in it; and the
        // person's own line comes without its mark.
        let first = rest(&mut p);
        let pill = first.iter().position(|l| l.contains(" ↑")).expect("a pill over") as u16;
        let next = pill
            + first[pill as usize + 1..].iter().position(|l| !l.is_empty()).unwrap() as u16
            + 1;
        let got = drag(&mut p, (size.0 / 2, pill), (size.0 - 2, next));
        assert!(!got.contains("raised hand") && !got.starts_with(['\n', ' ']), "{size:?}: {got}");
        for _ in 0..4 {
            p.press(KeyCode::PageUp);
            rest(&mut p);
        }
        let lines = rest(&mut p);
        let y = lines.iter().position(|l| l.contains("❯ Print the")).expect("the prompt") as u16;
        assert_eq!(drag(&mut p, (0, y), (size.0 - 2, y)), "Print the winter catalogue");
        p.untouched();
    }
}

/// The full screen is its ticket's: the board, and the page opened after it,
/// have none.
#[test]
fn leaving_the_ticket_leaves_the_full_screen() {
    let mut p = page("leave", 14, BIG);
    p.press(KeyCode::Tab);
    rest(&mut p);
    p.app.open_page(ulid_n(3));
    assert!(!p.app.page_full());
    p.app.open_page(ulid_n(5));
    assert!(!p.app.page_full());
    assert!(holds(&rest(&mut p), "SESSIONS"));
}

/// `X` acts on an applied proposal only while its head is on the page: with
/// the rail gone and End past it, no key the person cannot see dismisses it.
#[test]
fn x_never_dismisses_a_proposal_out_of_sight() {
    use super::change_proposals::{applied_hand, applied_on, crowned};
    for size in [BIG, SMALL] {
        let spoken = talk(&format!("applied-{}", size.0), 14);
        let spoken = spoken.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap();
        let mut b = crowned();
        let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
        rec.kind = SessionKind::Agy;
        rec.agy_conversation_id = spoken.agy_conversation_id.clone();
        rec.transcript_path = spoken.transcript_path.clone();
        let mut hand = applied_hand("delivered");
        hand["at_ms"] = json!(T1 + 3500);
        set_clock(0);
        let mut p = applied_on(b, hand, size);
        p.app.now = now;
        p.press(KeyCode::Tab);
        let head = rest(&mut p);
        assert!(holds(&head, "X dismiss"), "{size:?}\n{}", head.join("\n"));
        p.press(KeyCode::End);
        let foot = rest(&mut p);
        assert!(p.app.rail_hand().is_some(), "{size:?}: End keeps it selected");
        assert!(!holds(&foot, "X dismiss"), "{size:?}\n{}", foot.join("\n"));
        p.press(KeyCode::Char('X'));
        p.untouched();
        // Landed on again it is in front of the person, and `X` is its.
        p.press(KeyCode::Tab);
        on_session(&mut p);
        select_hand_from_top(&mut p.app, 0);
        p.press(KeyCode::Tab);
        assert!(holds(&rest(&mut p), "X dismiss"), "{size:?}");
        p.press(KeyCode::Char('X'));
        let sent = p.writes();
        assert_eq!(sent.len(), 1, "{size:?}: {sent:?}");
        assert_eq!(sent[0]["cmd"], "dismiss_proposal", "{size:?}");
    }
}

/// End leaves the hand selected and out of sight. The pill and `↑` then
/// bring back the nearest one, though it is the one already selected.
#[test]
fn a_selected_hand_out_of_sight_is_shown_again() {
    for size in [BIG, SMALL] {
        for by_key in [true, false] {
            let mut b = talk(&format!("again-{}-{by_key}", size.0), 14);
            b.ticket_mut(ulid_n(5)).unwrap().open_hands.retain(|h| h.id == "paper");
            set_clock(0);
            let mut p = Page::new(b, size);
            p.app.now = now;
            p.press(KeyCode::Tab);
            assert!(holds(&rest(&mut p), PAPER), "{size:?}");
            p.press(KeyCode::End);
            let foot = rest(&mut p);
            assert_eq!(lit(&p).as_deref(), Some("paper"), "{size:?}: End lets nothing go");
            assert!(!holds(&foot, PAPER), "{size:?}");
            if by_key {
                p.press(KeyCode::Up);
            } else {
                click(&mut p, spot_of(&foot, "raised hand ↑"));
            }
            let shown = rest(&mut p);
            assert!(holds(&shown, PAPER), "{size:?} {by_key}\n{}", shown.join("\n"));
            assert!(!holds(&shown, "raised hand ↑"), "{size:?}");
            assert_eq!(lit(&p).as_deref(), Some("paper"));
            // On it and in sight, `↑` has nowhere further to go.
            p.press(KeyCode::Up);
            assert_eq!(rest(&mut p), shown, "{size:?}");
        }
        // Presses faster than frames still go one hand at a time.
        let mut p = page(&format!("fast-{}", size.0), 14, size);
        p.press(KeyCode::Tab);
        rest(&mut p);
        for _ in 0..2 {
            p.app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
        }
        assert_eq!(lit(&p).as_deref(), Some("cover"), "{size:?}");
        p.untouched();
    }
}

/// With no transcript to read, over the agent's live pane or without one,
/// the hands are the page's rows: all of them, scrolled, with the pills that
/// count the ones out of sight, a click on one going there.
#[test]
fn hands_with_no_transcript_scroll_and_have_their_pills() {
    for size in [(60, 20), SMALL] {
        for live in [true, false] {
            let what = format!("{size:?} live {live}");
            let mut b = talk(&format!("bare-{}-{live}", size.0), 0);
            let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
            rec.transcript_path = None;
            let long = |n: usize| format!("Question {n}? {LONG} {LONG}");
            let hands: Vec<_> = (0..4)
                .map(|n| hand(&format!("h{n}"), &long(n), json!(null), T1 + 1000 * n as u64))
                .collect();
            b.ticket_mut(ulid_n(5)).unwrap().open_hands =
                serde_json::from_value(json!(hands)).unwrap();
            set_clock(0);
            let mut p = Page::new(b, size);
            p.app.now = now;
            if live {
                p.app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
            }
            p.press(KeyCode::Tab);
            let top = rest(&mut p);
            let shown = top.join("\n");
            assert!(p.app.page_full() && lit(&p).as_deref() == Some("h0"), "{what}\n{shown}");
            assert!(holds(&top, "Question 0?") && holds(&top, "raised hands ↓"), "{what}\n{shown}");
            assert!(!holds(&top, " ↑ "), "{what}\n{shown}");
            // Down by the pill to the nearest out of sight, its head on
            // screen each time, until none is.
            let below = |lines: &[String]| {
                ["raised hands ↓", "raised hand ↓"].into_iter().find(|w| holds(lines, w))
            };
            let (mut lines, mut clicks) = (top, 0);
            while let Some(words) = below(&lines) {
                let was = lit(&p);
                click(&mut p, spot_of(&lines, words));
                lines = rest(&mut p);
                let shown = lines.join("\n");
                let n = lit(&p).filter(|_| lit(&p) > was).expect("on to a later hand");
                let head = format!("Question {}?", &n[1..]);
                assert!(holds(&lines, &head), "{what} {n}\n{shown}");
                clicks += 1;
            }
            assert!(clicks >= 1, "{what}");
            assert!(holds(&lines, "Question 3?"), "{what}");
            // The foot: the ones over it counted, and the pill goes up.
            for _ in 0..4 {
                if lit(&p).is_some() {
                    p.press(KeyCode::Down);
                    rest(&mut p);
                }
            }
            let foot = rest(&mut p);
            assert_eq!(lit(&p), None, "{what}");
            assert!(!holds(&foot, "raised hand ↓"), "{what}\n{}", foot.join("\n"));
            let words = if holds(&foot, "raised hands ↑") {
                "raised hands ↑"
            } else {
                "raised hand ↑"
            };
            click(&mut p, spot_of(&foot, words));
            assert!(lit(&p).is_some(), "{what}");
            rest(&mut p);
            // `k` scrolls them, to the first.
            for _ in 0..60 {
                p.press(KeyCode::Char('k'));
            }
            assert!(holds(&rest(&mut p), "Question 0?"), "{what}");
            p.untouched();
        }
    }
}

/// An answer's label and a hint are the page's words, not the talk's: a drag
/// leaves them out, and an answer or its note the board wrapped is one line.
#[test]
fn a_drag_copies_an_answer_without_its_label_or_a_hint() {
    let answer = format!("Matte. {LONG}");
    let note = "Ring me before the plates are cut, whatever the hour, and leave the proofs on the long table by the window where the light is good.";
    for size in [(60, 40), BIG, WIDE] {
        for transcript in [true, false] {
            let what = format!("{size:?} transcript {transcript}");
            let mut b = talk(&format!("answer-{}-{transcript}", size.0), 0);
            if !transcript {
                let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
                rec.transcript_path = None;
            }
            let mut p = paper();
            p["at_ms"] = json!(
                serde_json::to_value(&b.ticket(ulid_n(5)).unwrap().open_hands[0]).unwrap()["at_ms"]
            );
            p["detail_bytes"] = json!(40);
            p["status"] = json!("delivered");
            p["responses"] = json!([{"kind":"answer","revision":1,"operation":uuid_n(9),
                "position":0,"queued_ms":T1 + 9000,"text":answer,"note":note}]);
            b.ticket_mut(ulid_n(5)).unwrap().open_hands =
                serde_json::from_value(json!([p])).unwrap();
            set_clock(0);
            let mut p = Page::new(b, size);
            p.app.now = now;
            p.press(KeyCode::Tab);
            let lines = rest(&mut p);
            let shown = lines.join("\n");
            assert!(holds(&lines, "Your answer"), "{what}\n{shown}");
            assert!(holds(&lines, "+ detail"), "{what}\n{shown}");
            let head = lines.iter().position(|l| l.contains("raised a hand")).unwrap() as u16;
            let last = lines.iter().position(|l| l.contains("light is good.")).unwrap() as u16;
            let got = drag(&mut p, (0, head), (size.0 - 2, last));
            assert!(
                got.ends_with(&format!("{PAPER_WHY}\n{answer}\nNote: {note}")),
                "{what}\n{got}"
            );
            assert!(got.contains(PAPER) && !got.contains("Your answer"), "{what}\n{got}");
            assert!(!got.contains("detail") && !got.contains("enter"), "{what}\n{got}");
        }
    }
}

/// A press or a drag begun beside the rail is let go by `tab`: its release
/// mid-slide leaves nothing lit on the page the slide ends on.
#[test]
fn a_drag_does_not_outlive_the_layout_it_began_on() {
    for size in [BIG, SMALL] {
        let mut p = page(&format!("held-{}", size.0), 14, size);
        rest(&mut p);
        let copied = || crate::clipboard::COPIED.with(|c| c.borrow().len());
        let before = copied();
        mouse(&mut p, MouseEventKind::Down(MouseButton::Left), (6, 8));
        mouse(&mut p, MouseEventKind::Drag(MouseButton::Left), (30, 10));
        p.frame();
        assert!(p.app.selection.get().is_some(), "{size:?}: a drag is on");
        p.press(KeyCode::Tab);
        p.frame();
        mouse(&mut p, MouseEventKind::Up(MouseButton::Left), (30, 10));
        rest(&mut p);
        assert_eq!(p.app.selection.get(), None, "{size:?}");
        // Nor does the pointer, still down, begin one on the new layout.
        mouse(&mut p, MouseEventKind::Drag(MouseButton::Left), (40, 12));
        mouse(&mut p, MouseEventKind::Up(MouseButton::Left), (40, 12));
        assert_eq!(p.app.selection.get(), None, "{size:?}");
        assert_eq!(copied(), before, "{size:?}: nothing copied");
        p.untouched();
    }
}

/// With the help card over the full-screen page a drag reads the card, not
/// the conversation it covers.
#[test]
fn a_drag_on_a_dialog_copies_nothing_from_under_it() {
    for size in [BIG, SMALL] {
        let mut p = page(&format!("help-{}", size.0), 14, size);
        p.press(KeyCode::Tab);
        rest(&mut p);
        assert!(!p.app.answers.open.rows.borrow().is_empty(), "{size:?}: the page has rows");
        p.press(KeyCode::Char('?'));
        let lines = rest(&mut p);
        assert!(p.app.help, "{size:?}");
        let y = size.1 / 2;
        let drawn = lines[y as usize].trim().to_string();
        let got = drag(&mut p, (0, y), (size.0 - 1, y));
        assert_eq!(got.trim(), drawn, "{size:?}: the screen's own row");
        assert!(p.app.answers.open.rows.borrow().is_empty(), "{size:?}");
    }
}

/// The window losing focus mid-slide ends the slide there: nothing left
/// moving, and the mouse is the page's again.
#[test]
fn losing_focus_ends_the_slide() {
    use ratatui::crossterm::event::Event;
    for size in [BIG, SMALL] {
        let mut p = page(&format!("focus-{}", size.0), 14, size);
        rest(&mut p);
        let t = now() - T0;
        p.press(KeyCode::Tab);
        at(&p, t);
        at(&p, t + 48);
        assert!(p.app.full_slide().is_some(), "{size:?}");
        assert!(p.app.on_event(Event::FocusLost).unwrap(), "{size:?}: a frame is due");
        assert!(p.app.full_slide().is_none(), "{size:?}");
        let lines = p.lines();
        assert!(lines[4].contains("tab back") && !holds(&lines, "SESSIONS"), "{size:?}");
        click(&mut p, spot_of(&lines, "raised hands ↓"));
        assert_eq!(lit(&p).as_deref(), Some("run"), "{size:?}: the click lands");
    }
}

/// L1 through the slide: the shin's cells are where the frame says it
/// stands, on every frame out and back.
#[test]
fn the_shin_rides_the_rail_by_the_law() {
    for size in [BIG, SMALL, WIDE] {
        let mut p = page(&format!("law-{}", size.0), 14, size);
        rest(&mut p);
        let mut rode = false;
        for way in ["out", "back"] {
            let t = now() - T0;
            p.press(KeyCode::Tab);
            for ms in (0..=184).step_by(8) {
                set_clock(t + ms);
                let buf = p.frame();
                let mascot = p.app.mascot.borrow().clone();
                let blocks = |b: &ratatui::buffer::Buffer| {
                    b.content.iter().any(|c| matches!(c.symbol(), "▄" | "█"))
                };
                rode |= ms > 0 && p.app.full_slide().is_some() && blocks(&buf);
                let frame: DrawnFrame =
                    (buf.clone(), p.app.frames.borrow().clone(), mascot, None, Default::default());
                for y in 0..size.1 {
                    for x in 0..size.0 {
                        for ch in buf[(x, y)].symbol().chars() {
                            assert!(
                                structure_allowed(&frame, x, y, ch),
                                "{size:?} {way} {ms} ms: {ch:?} at {x},{y}\n{}",
                                lines_of(&buf).join("\n")
                            );
                        }
                    }
                }
            }
        }
        assert!(rode || size == SMALL, "{size:?}: the shin was on a moving frame");
    }
}
