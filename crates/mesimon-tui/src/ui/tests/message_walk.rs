//! `h` and `l` on the full-screen conversation (T-2035): each step puts one
//! of the person's messages at the window's top and the rest of the
//! conversation steps back for a moment.
use super::hand_open::{at, holds, now, set_clock, settle, BIG, SMALL, SPLIT, T0};
use super::phase2_answers::*;
use super::*;
use crate::app::message_walk::{DIM_MS, HOLD_MS};

const ASKS: [&str; 4] =
    ["Print the winter catalogue.", "Is the postage right?", "Check the proof.", "Export again."];

/// A conversation of the person's four messages, `gap` of the agent's after
/// each, `tail` after the last, and a raised hand after the second.
fn talk(name: &str, gap: usize, tail: usize) -> Board {
    let mut lines: Vec<serde_json::Value> = Vec::new();
    let mut raised = 0;
    for (n, ask) in ASKS.into_iter().enumerate() {
        let i = lines.len();
        lines.push(agy_prompt(i, T1 + 1000 * i as u64, ask));
        for r in 0..if n + 1 == ASKS.len() { tail } else { gap } {
            let i = lines.len();
            lines.push(json!({"step_index":i,"source":"MODEL","type":"PLANNER_RESPONSE",
                "status":"DONE","created_at":iso(T1 + 1000 * i as u64),
                "content":format!("Reply {n}-{r} is on the wall.")}));
        }
        if n == 1 {
            let i = lines.len();
            raised = T1 + 1000 * i as u64;
            lines.push(agy_call(i, raised, PAPER));
        }
    }
    let jsonl: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let path = write_transcript(&format!("t2035-{name}"), &jsonl);
    let mut paper = paper();
    paper["at_ms"] = json!(raised);
    let mut board = snapshot(vec![paper]);
    let rec = board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path = Some(path.display().to_string());
    board
}

/// The conversation full screen, at its foot, no hand lit.
fn page(name: &str, gap: usize, tail: usize, size: (u16, u16)) -> Page {
    set_clock(0);
    let mut p = Page::new(talk(name, gap, tail), size);
    p.app.now = now;
    p.frame();
    select_first_session(&mut p.app);
    p.press(KeyCode::Tab);
    rest(&mut p);
    p
}

/// A frame past every motion.
fn rest(p: &mut Page) -> Vec<String> {
    p.frame();
    settle_preview(&mut p.app);
    settle(p, now() - T0 + DIM_MS)
}

/// The person's message at the window's top, if one is: a blank row over it,
/// but over the first.
fn top(lines: &[String]) -> Option<usize> {
    let head = if lines[6].trim().is_empty() { 7 } else { 6 };
    ASKS.iter().position(|ask| lines[head + 1].contains(ask) && lines[head].contains("you"))
}

fn step(p: &mut Page, key: KeyCode) -> Option<usize> {
    p.press(key);
    let lines = rest(p);
    top(&lines)
}

fn at_foot(p: &Page) -> bool {
    let v = p.app.preview.view.get();
    v.offset == v.max
}

/// The ink of each row's first word, by the words on it.
fn ink(p: &Page, words: &str) -> Color {
    let buf = p.frame();
    let (x, y) = spot_of(&lines_of(&buf), words);
    buf[(x, y)].fg
}

#[test]
fn h_goes_to_the_message_before_and_l_to_the_one_after() {
    for (h, l) in [('h', 'l'), ('←', '→')] {
        let (h, l) = match h {
            'h' => (KeyCode::Char(h), KeyCode::Char(l)),
            _ => (KeyCode::Left, KeyCode::Right),
        };
        for size in [BIG, SMALL] {
            let mut p = page(&format!("walk-{}-{h:?}", size.0), 14, 14, size);
            assert!(at_foot(&p), "{size:?}");
            let up: Vec<_> = (0..5).map(|_| step(&mut p, h)).collect();
            assert_eq!(up, [Some(3), Some(2), Some(1), Some(0), Some(0)], "{size:?}");
            let down: Vec<_> = (0..3).map(|_| step(&mut p, l)).collect();
            assert_eq!(down, [Some(1), Some(2), Some(3)], "{size:?}");
            // Past the last one is the foot, and there it stays.
            for _ in 0..2 {
                assert_eq!(step(&mut p, l), None, "{size:?}");
                assert!(at_foot(&p) && p.app.walk_recess().is_none(), "{size:?}");
            }
            p.untouched();
        }
    }
}

/// A message on screen where the window has no room to move is walked to
/// like any other: the light says which.
#[test]
fn no_message_is_passed_over_on_a_window_that_cannot_move() {
    let mut p = page("short", 0, 1, BIG);
    let v = p.app.preview.view.get();
    assert_eq!(v.max, 0, "it all fits");
    let stands = ASKS.map(|ask| ink(&p, ask));
    let mut lit = |key: char| -> Vec<bool> {
        p.press(KeyCode::Char(key));
        at(&p, now() - T0 + 200);
        let row = ASKS.iter().zip(stands).map(|(ask, was)| ink(&p, ask) == was).collect();
        rest(&mut p);
        row
    };
    let only = |n: usize| (0..4).map(|i| i == n).collect::<Vec<_>>();
    for n in [3, 2, 1, 0, 0] {
        assert_eq!(lit('h'), only(n), "h to {n}");
    }
    for n in [1, 2, 3] {
        assert_eq!(lit('l'), only(n), "l to {n}");
    }
}

/// The rest steps back and returns, the message stays as it is, and so do
/// the heading and the pills. A held key keeps the rest back.
#[test]
fn the_rest_of_the_conversation_steps_back_and_returns() {
    let mut p = page("dim", 14, 14, BIG);
    let before = |p: &Page| (ink(p, "Reply 3-0"), ink(p, "Export again."), ink(p, "agy "));
    p.press(KeyCode::Char('h'));
    rest(&mut p);
    let stands = before(&p);
    p.press(KeyCode::Char('l'));
    p.press(KeyCode::Char('h'));
    let t = now() - T0;
    // The page glides on the wall clock; its rows are where they will rest.
    settle_preview(&mut p.app);
    let mut kept = Vec::new();
    for ms in [0, 45, 90, HOLD_MS - 1, HOLD_MS + 175, DIM_MS] {
        at(&p, t + ms);
        let (reply, message, heading) = before(&p);
        assert_eq!((message, heading), (stands.1, stands.2), "{ms} ms");
        assert_eq!(p.app.animating(), ms < DIM_MS, "{ms} ms");
        kept.push(reply);
    }
    let back = p.app.theme.recede(stands.0);
    assert_eq!([kept[0], kept[2], kept[3], kept[5]], [stands.0, back, back, stands.0]);
    assert!(![stands.0, back].contains(&kept[1]) && ![stands.0, back].contains(&kept[4]));
    // Pressed again while it is back, it does not come forward first.
    p.press(KeyCode::Char('h'));
    at(&p, now() - T0 + 100);
    p.press(KeyCode::Char('h'));
    assert_eq!(p.app.walk_recess(), Some(1.0));
    // The reader's own move ends it at once.
    p.press(KeyCode::Char('j'));
    assert_eq!(p.app.walk_recess(), None);
}

/// With card moves off the rest is back and returns with nothing between,
/// and the frame that returns it is booked.
#[test]
fn with_card_moves_off_the_rest_is_back_for_a_beat() {
    let mut p = page("still", 14, 14, BIG);
    p.app.prefs.card_moves = false;
    p.press(KeyCode::Char('h'));
    let t = now() - T0;
    for (ms, k) in [(0, Some(1.0)), (HOLD_MS - 1, Some(1.0)), (HOLD_MS, None)] {
        at(&p, t + ms);
        assert_eq!(p.app.walk_recess(), k, "{ms} ms");
        assert_eq!(p.app.walk_returns_in(), k.map(|_| HOLD_MS - ms), "{ms} ms");
        assert!(!p.app.walk_dimming(), "{ms} ms: no fast frames");
    }
}

/// After a scroll the walk begins from what is on screen, and it lets a lit
/// hand go; the arrows still find that hand.
#[test]
fn a_scroll_starts_the_walk_over_and_a_step_lets_the_hand_go() {
    let mut p = page("again", 14, 14, BIG);
    for want in [3, 2] {
        assert_eq!(step(&mut p, KeyCode::Char('h')), Some(want));
    }
    p.press(KeyCode::Char('k'));
    rest(&mut p);
    // The message it stood on is the nearest one up from the foot.
    assert_eq!(step(&mut p, KeyCode::Char('h')), Some(2));
    p.press(KeyCode::Up);
    assert!(holds(&rest(&mut p), "▎ ! agy raised a hand"));
    assert_eq!(p.app.rail_hand().map(|(row, _)| row.id).as_deref(), Some("paper"));
    assert_eq!(step(&mut p, KeyCode::Char('l')), Some(2), "down from the hand");
    assert!(p.app.rail_hand().is_none(), "let go");
    p.untouched();
}

/// The heading names the keys full screen at every width, and only where the
/// conversation has a message of the person's.
#[test]
fn the_heading_says_hl_only_where_there_is_something_to_walk() {
    for size in [BIG, SPLIT] {
        let mut p = page(&format!("hint-{}", size.0), 14, 14, size);
        let says = "hl your messages ∙ tab back ∙ { } page preview";
        assert!(rest(&mut p)[4].contains(says), "{size:?}");
        p.press(KeyCode::Tab);
        assert!(!holds(&rest(&mut p), "your messages"), "{size:?}: beside the rail");
        let before = p.app.preview.view.get();
        p.press(KeyCode::Char('h'));
        assert_eq!(p.app.preview.view.get(), before, "{size:?}: h is no key there");
    }
    // No room for the rail, no `tab` (T-2180).
    let mut p = page("hint-small", 14, 14, SMALL);
    let head = rest(&mut p)[4].clone();
    assert!(head.contains("hl your messages ∙ { } page preview"), "{head}");
    let b = talk("none", 14, 14);
    let path = {
        let rec = b.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap();
        std::path::PathBuf::from(rec.transcript_path.as_ref().unwrap())
    };
    let said = std::fs::read_to_string(&path).unwrap();
    let replies: String =
        said.lines().filter(|l| !l.contains("USER_INPUT")).map(|l| format!("{l}\n")).collect();
    std::fs::write(&path, replies).unwrap();
    set_clock(0);
    let mut p = Page::new(b, BIG);
    p.app.now = now;
    p.frame();
    select_first_session(&mut p.app);
    p.press(KeyCode::Tab);
    let foot = rest(&mut p);
    assert!(foot[4].contains("tab back") && !foot[4].contains("your messages"), "{}", foot[4]);
    p.press(KeyCode::Char('h'));
    assert_eq!(rest(&mut p), foot);
}

/// Over the agent's live pane the walk is the same, and the pane keeps its
/// own ink.
#[test]
fn the_live_pane_keeps_its_ink() {
    let mut p = page("live", 14, 14, BIG);
    p.app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    let foot = rest(&mut p);
    let pane = |p: &Page| {
        let buf = p.frame();
        let r = p.app.live_rect.get().expect("a pane");
        (r.y + 1..r.bottom()).map(|y| (0..BIG.0).map(|x| buf[(x, y)].fg).collect()).collect()
    };
    let still: Vec<Vec<Color>> = pane(&p);
    for want in [3, 2, 1, 0] {
        p.press(KeyCode::Char('h'));
        settle_preview(&mut p.app);
        let lines = at(&p, now() - T0 + 200);
        assert_eq!(top(&lines), Some(want), "{}\n{}", foot.join("\n"), lines.join("\n"));
        assert_eq!(p.app.walk_recess(), Some(1.0));
        assert_eq!(pane(&p), still);
    }
}

fn record(p: &Page) -> std::path::PathBuf {
    let rec = p.app.board.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path.as_ref().unwrap().into()
}

/// A long reply that lands while the rest is back, under a reader at the
/// foot: the window follows it, and once the message is out of sight nothing
/// is back any more. `h` then finds that message again.
#[test]
fn a_reply_that_pushes_the_message_out_of_sight_ends_the_walk() {
    for size in [BIG, SMALL] {
        let mut p = page(&format!("grow-{}", size.0), 14, 2, size);
        let stands = ink(&p, "Reply 3-1");
        p.press(KeyCode::Char('h'));
        assert!(at_foot(&p), "{size:?}: no room to put it at the top");
        settle_preview(&mut p.app);
        let t = now() - T0;
        at(&p, t + 100);
        assert_eq!(p.app.walk_recess(), Some(1.0), "{size:?}");
        assert_eq!(ink(&p, "Reply 3-1"), p.app.theme.recede(stands), "{size:?}");
        let path = record(&p);
        let next = std::fs::read_to_string(&path).unwrap().lines().count() as u64;
        let long: Vec<_> = (0..60).map(|n| format!("Plate {n} is dry.")).collect();
        append_reply(&mut p, &path, next, &long.join("\n\n"));
        let mut gone = None;
        for ms in (100..DIM_MS).step_by(10) {
            let lines = at(&p, t + ms);
            let there = holds(&lines, "Export again.");
            assert_eq!(p.app.walk_recess().is_some(), there, "{size:?} {ms} ms");
            if !there {
                gone = gone.or(Some(ms));
                let last = lines.iter().rfind(|l| l.contains("Plate ")).expect("the reply");
                assert_eq!(ink(&p, last.trim()), stands, "{size:?} {ms} ms");
            }
        }
        assert!(gone.is_some_and(|ms| ms < HOLD_MS), "{size:?}: pushed out while it was back");
        assert!(at_foot(&p), "{size:?}: it follows");
        assert_eq!(step(&mut p, KeyCode::Char('h')), Some(3), "{size:?}: not passed over");
    }
}

/// Another conversation under the same session, its newest message where the
/// one walked to was in the file: `h` begins at its foot. Read from another
/// file, or from the same one written over.
#[test]
fn another_conversation_under_the_session_starts_the_walk_over() {
    for in_place in [false, true] {
        let mut p = page(&format!("replaced-{in_place}"), 14, 2, BIG);
        p.press(KeyCode::Char('h'));
        rest(&mut p);
        let walked = p.app.full_page.walked.get().expect("on the last message").message;
        let path = record(&p);
        // The same bytes before the last message, its words another's, and
        // one reply less.
        let mut lines: Vec<String> =
            std::fs::read_to_string(&path).unwrap().lines().map(str::to_string).collect();
        lines.pop();
        let new = "Publish them.";
        assert_eq!(new.len(), ASKS[3].len());
        let said: String = lines.iter().map(|l| format!("{}\n", l.replace(ASKS[3], new))).collect();
        if in_place {
            std::fs::write(&path, said).unwrap();
        } else {
            let other = path.with_file_name("other.jsonl");
            std::fs::write(&other, said).unwrap();
            let rec = p.app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
            rec.transcript_path = Some(other.display().to_string());
        }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while !holds(&p.lines(), new) {
            assert!(std::time::Instant::now() < until, "in place {in_place}: never read");
            std::thread::sleep(std::time::Duration::from_millis(5));
            p.app.poll_page_transcript();
        }
        rest(&mut p);
        assert!(at_foot(&p));
        p.press(KeyCode::Char('h'));
        let lines = rest(&mut p);
        assert!(holds(&lines, new), "in place {in_place}: passed over\n{}", lines.join("\n"));
        let now_on = p.app.full_page.walked.get().map(|w| w.message);
        assert_eq!(now_on, Some(walked), "in place {in_place}: the same place in the file");
    }
}
