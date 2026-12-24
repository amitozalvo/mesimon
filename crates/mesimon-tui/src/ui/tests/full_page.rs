//! The ticket page's preview full screen (T-2029): `tab` slides the rail
//! off, the arrows walk the raised hands of the session read, and a drag
//! copies the conversation's words alone.
use super::hand_open::{at, holds, mouse, now, set_clock, settle, BIG, SMALL, T0};
use super::phase2_answers::*;
use super::*;
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

pub(super) const WIDE: (u16, u16) = (150, 40);
pub(super) const LONG: &str = "The spring sheet came back with the margins one millimetre short on the left, so I moved every plate and measured the whole signature again before writing this down for the printer.";
const URL: &str = "https://portal.example.com/vendors/forms/submissions/quarterly/2026/spring-portfolio/plates/left-margin/measurements/second-pass/signature-04";
const THIRD: &str = "Which cover stock?";

/// One conversation with three hands waiting, `gap` lines of talk between
/// them, and a hand another session of the ticket raised.
fn talk(name: &str, gap: usize) -> Board {
    talk_of(name, gap, "is on the wall.").0
}

/// `talk` with each line of talk ending in `tail`, and its transcript.
pub(super) fn talk_of(name: &str, gap: usize, tail: &str) -> (Board, std::path::PathBuf) {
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
            say(&mut lines, format!("Proof {n}-{i} {tail}"));
        }
        let i = lines.len();
        raised.push(T1 + 1000 * i as u64);
        lines.push(agy_call(i, T1 + 1000 * i as u64, reason));
    }
    say(&mut lines, format!("Last part. {LONG}"));
    for i in 0..gap {
        say(&mut lines, format!("Proof 3-{i} {tail}"));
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
    (board, path)
}

fn page(name: &str, gap: usize, size: (u16, u16)) -> Page {
    set_clock(0);
    let mut p = Page::new(talk(name, gap), size);
    p.app.now = now;
    p.frame();
    p
}

/// A frame past every motion.
pub(super) fn rest(p: &mut Page) -> Vec<String> {
    // A slide's clock starts with its first frame.
    p.frame();
    settle_preview(&mut p.app);
    settle(p, now() - T0)
}

fn lit(p: &Page) -> Option<String> {
    p.app.rail_hand().map(|(row, _)| row.id)
}

/// The cursor on the session whose conversation has the hands.
pub(super) fn on_session(p: &mut Page) {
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

/// The page with the one hand `h`, its agent's conversation long or none to
/// read, over the agent's live pane or not.
fn one_hand(
    name: &str,
    h: serde_json::Value,
    transcript: bool,
    live: Option<bool>,
    size: (u16, u16),
) -> Page {
    let mut b = talk(name, 14);
    let mut h = h;
    h["at_ms"] = json!(b.ticket(ulid_n(5)).unwrap().open_hands[0].at_ms);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands = serde_json::from_value(json!([h])).unwrap();
    if !transcript {
        let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
        rec.transcript_path = None;
    }
    set_clock(0);
    let mut p = Page::new(b, size);
    p.app.now = now;
    if let Some(dialog) = live {
        p.app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(dialog)));
    }
    p
}

/// Where the terminal's cursor stands in the frame drawn now.
fn caret(p: &Page) -> (u16, u16) {
    let mut t = Terminal::new(TestBackend::new(p.size.0, p.size.1)).unwrap();
    t.draw(|f| crate::ui::draw(f, &p.app)).unwrap();
    let at = t.backend().cursor_position();
    (at.x, at.y)
}

/// A hand open full screen has the pane's rows: the choice Enter sends and
/// the words being typed are on screen on every press, however long the
/// list and however short the page, and the pane is back once it folds.
#[test]
fn an_open_hand_over_the_pane_keeps_its_choice_and_its_caret_in_view() {
    let options: Vec<String> = (1..=9).map(|n| format!("Stock number {n}")).collect();
    let why = "The printer lists nine stocks for the cover.";
    let ask = json!({"kind":"decision","why":why,"options":options});
    for size in [(60, 20), SMALL] {
        for transcript in [false, true] {
            for live in [None, Some(false), Some(true)] {
                let what = format!("{size:?} transcript {transcript} pane {live:?}");
                let h = hand("stock", "Which stock for the cover?", ask.clone(), T1);
                let name = format!("pane-{}-{transcript}-{live:?}", size.0);
                let mut p = one_hand(&name, h, transcript, live, size);
                p.press(KeyCode::Tab);
                let closed = rest(&mut p);
                p.enter();
                let on = |n: usize| format!("❯ {n}  Stock number {n}");
                let walk = (2..=9).map(|n| (KeyCode::Down, n));
                let back = (1..=8).rev().map(|n| (KeyCode::Up, n));
                let to_seven = (2..=7).map(|n| (KeyCode::Down, n));
                for (key, n) in walk.chain(back).chain(to_seven) {
                    p.press(key);
                    let lines = rest(&mut p);
                    let shown = lines.join("\n");
                    assert!(holds(&lines, &on(n)), "{what}: {n}\n{shown}");
                    assert!(holds(&lines, "agy raised a hand"), "{what}: its head\n{shown}");
                }
                // Its note, typed past one row.
                p.press(KeyCode::Char('n'));
                for word in ["Matte ", "side ", "out, ", "and ", "trim ", "the ", "left ", "edge "]
                {
                    p.typed(word);
                    p.typed(word);
                    let lines = rest(&mut p);
                    let (x, y) = caret(&p);
                    let before: String = lines[y as usize].chars().take(x as usize).collect();
                    let shown = lines.join("\n");
                    assert!(before.trim_end().ends_with(word.trim()), "{what}: {word:?}\n{shown}");
                }
                p.press(KeyCode::Esc);
                assert!(holds(&rest(&mut p), &on(7)), "{what}: back on the choice");
                p.untouched();
                p.press(KeyCode::Esc);
                assert_eq!(rest(&mut p), closed, "{what}: the page and its pane as they were");
                // What Enter sends is what the frame showed lit.
                let h = hand("stock", "Which stock for the cover?", ask.clone(), T1);
                let mut p = one_hand(&format!("{name}-send"), h, transcript, live, size);
                p.press(KeyCode::Tab);
                p.enter();
                for _ in 0..6 {
                    p.press(KeyCode::Down);
                }
                assert!(holds(&rest(&mut p), &on(7)), "{what}");
                p.enter();
                p.sent(json!([answer("stock", "answer", "Stock number 7")]));
            }
        }
    }
}

/// A press held while the hand under it opens, goes to the whole screen or
/// comes back answers nothing: the answers of the new layout were not under
/// it, whether its release comes mid-rise or after.
#[test]
fn a_press_held_across_a_hands_layouts_sends_nothing() {
    let row_of = |p: &mut Page| spot_of(&rest(p), "1  ");
    for size in [(60, 20), SMALL, BIG] {
        for mid_rise in [true, false] {
            let what = format!("{size:?} mid-rise {mid_rise}");
            let ask = json!({"kind":"decision","why":PAPER_WHY,"options":[MATTE,"Silk"]});
            let h = hand("paper", PAPER, ask, T1);
            let mut p = one_hand(&format!("press-{}-{mid_rise}", size.0), h, true, None, size);
            p.press(KeyCode::Tab);
            rest(&mut p);
            p.enter();
            let placed = row_of(&mut p);
            p.press(KeyCode::Tab);
            let alone = row_of(&mut p);
            assert!(p.app.hand_full() && placed != alone, "{what}: the answers move");
            p.press(KeyCode::Esc);
            rest(&mut p);
            p.press(KeyCode::Esc);
            rest(&mut p);
            // Into each layout, the pointer down where it has an answer.
            for (key, at) in [
                (KeyCode::Enter, placed),
                (KeyCode::Tab, alone),
                (KeyCode::Tab, placed),
                (KeyCode::Tab, alone),
                (KeyCode::Esc, placed),
            ] {
                mouse(&mut p, MouseEventKind::Down(MouseButton::Left), at);
                p.press(key);
                p.frame();
                if !mid_rise {
                    rest(&mut p);
                }
                mouse(&mut p, MouseEventKind::Up(MouseButton::Left), at);
                p.untouched();
                assert_eq!(row_of(&mut p), at, "{what} {key:?}: an answer is under it");
                // The pointer moved on still down marks nothing either.
                mouse(&mut p, MouseEventKind::Drag(MouseButton::Left), (at.0 + 4, at.1));
                mouse(&mut p, MouseEventKind::Up(MouseButton::Left), (at.0 + 4, at.1));
                assert_eq!(p.app.selection.get(), None, "{what} {key:?}");
                p.untouched();
            }
            // One whole click there is the person's answer.
            click(&mut p, placed);
            p.sent(json!([answer("paper", "answer", MATTE)]));
        }
    }
}

/// A press held in a field while Esc closes it answers nothing: the choices
/// take clicks again, and one of them is under the pointer. So for a note, the
/// question back and a step's reply; a whole click then sends once.
#[test]
fn a_press_held_as_a_field_gives_way_to_the_choices_sends_nothing() {
    const NOTE: &str = "Matte side out";
    let options: Vec<String> = (1..=9).map(|n| format!("Stock number {n}")).collect();
    let why = "The printer lists nine stocks for the cover.";
    let nine = json!({"kind":"decision","why":why,"options":options});
    let step = json!({"kind":"step","why":"They print once it is approved."});
    for (field, full) in [("note", false), ("note", true), ("ask", false), ("ask", true)]
        .into_iter()
        .chain([("reply", false), ("reply", true)])
    {
        let what = format!("{field} alone {full}");
        let ask = if field == "reply" { &step } else { &nine };
        let h = hand("stock", "Which stock for the cover?", ask.clone(), T1);
        let mut p = one_hand(&format!("field-{field}-{full}"), h, false, Some(false), SMALL);
        p.press(KeyCode::Tab);
        rest(&mut p);
        p.enter();
        if full {
            p.press(KeyCode::Tab);
        }
        if field != "reply" {
            for _ in 0..6 {
                p.press(KeyCode::Down);
            }
        }
        let rows = rest(&mut p);
        // Every row that is an answer once the field is closed.
        let answers = |p: &Page| -> Vec<(u16, u16)> {
            (0..p.size.1).map(|y| (12, y)).filter(|at| answer_at(p, *at)).collect()
        };
        let spots = answers(&p);
        assert!(spots.len() > 1, "{what}\n{}", rows.join("\n"));
        let open = |p: &mut Page| {
            match field {
                "note" => p.press(KeyCode::Char('n')),
                "ask" => p.key(KeyCode::Enter, KeyModifiers::SHIFT),
                _ => {
                    p.press(KeyCode::Down);
                    p.enter();
                }
            }
            p.typed(NOTE);
            let lines = rest(p);
            assert!(holds(&lines, NOTE), "{what}\n{}", lines.join("\n"));
            spot_of(&lines, NOTE)
        };
        // On the words typed, and on every row a choice comes back to.
        let words = open(&mut p);
        p.press(KeyCode::Esc);
        rest(&mut p);
        if field == "note" {
            assert!(answer_at(&p, words), "{what}: a choice comes back under the note");
        }
        for at in std::iter::once(words).chain(spots.iter().copied()) {
            if field == "reply" {
                p.press(KeyCode::Up);
            }
            open(&mut p);
            mouse(&mut p, MouseEventKind::Down(MouseButton::Left), at);
            p.press(KeyCode::Esc);
            rest(&mut p);
            mouse(&mut p, MouseEventKind::Up(MouseButton::Left), at);
            p.untouched();
            assert!(!p.app.sheet_typing(), "{what} {at:?}: the choices stand");
        }
        if field == "note" {
            click(&mut p, words);
            assert_eq!(p.writes().len(), 1, "{what}: a whole click is the answer");
            assert_eq!(p.writes()[0]["cmd"], "send_hand_answers", "{what}");
        } else {
            click(&mut p, spots[0]);
            assert_eq!(p.writes().len(), 1, "{what}: a whole click is the answer");
        }
    }
}

/// Whether a click on `at` in the frame last drawn is an answer row's.
fn answer_at(p: &Page, at: (u16, u16)) -> bool {
    matches!(p.app.hits.borrow().at(at.0, at.1),
        crate::mouse::Hit::Spot(s) if matches!(s.target, crate::mouse::Target::Answer(_)))
}

/// A hand whose asker has no row on the rail keeps the cursor when `↓` lets
/// go of it. `↑` and the pill then land on it: lit, and the person's again,
/// its head out of sight or still in it.
#[test]
fn a_hand_let_go_with_its_asker_off_the_rail_is_landed_on_again() {
    for size in [BIG, SMALL] {
        for gap in [14, 0] {
            for by_pill in [false, true] {
                let what = format!("{size:?} gap {gap} pill {by_pill}");
                let mut b = talk(&format!("left-{}-{gap}-{by_pill}", size.0), gap);
                let ended = SessionState::Exited { reason: ExitReason::Dismissed };
                b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().state = ended;
                // The last hand alone, so a short tail leaves it in sight.
                b.ticket_mut(ulid_n(5)).unwrap().open_hands.retain(|h| h.id == "cover");
                set_clock(0);
                let mut p = Page::new(b, size);
                p.app.now = now;
                p.press(KeyCode::Tab);
                rest(&mut p);
                assert_eq!(p.app.selected_hand(ulid_n(5)), Some("cover"), "{what}");
                p.press(KeyCode::Down);
                let foot = rest(&mut p);
                assert_eq!(p.app.selected_hand(ulid_n(5)), None, "{what}: let go");
                assert_eq!(lit(&p).as_deref(), Some("cover"), "{what}: the cursor stays");
                assert_eq!(holds(&foot, THIRD), gap == 0, "{what}\n{}", foot.join("\n"));
                match (by_pill, gap) {
                    (false, _) => p.press(KeyCode::Up),
                    (true, 14) => click(&mut p, spot_of(&foot, "raised hand ↑")),
                    // In sight there is no pill to press.
                    (true, _) => continue,
                }
                let lines = rest(&mut p);
                assert_eq!(p.app.selected_hand(ulid_n(5)), Some("cover"), "{what}");
                assert!(p.app.hand_left.borrow().is_none(), "{what}");
                assert!(holds(&lines, THIRD), "{what}\n{}", lines.join("\n"));
                p.enter();
                assert!(p.app.answers.sheet.is_some(), "{what}: Enter opens it");
                p.untouched();
            }
        }
    }
}

/// What a head says at its right stands as little as two cells off its
/// words, and is not copied there either: a raised hand's key, and the
/// steps after a message.
#[test]
fn a_drag_leaves_out_what_a_heads_right_edge_says_two_cells_off() {
    // Sixty columns, a step: the head, two cells, its key.
    let h = hand("step", "Try the build", json!({"kind":"step","why":"It is short."}), T1);
    let mut p = one_hand("edge-hand", h, true, None, (60, 24));
    p.press(KeyCode::Tab);
    let lines = rest(&mut p);
    let y = lines.iter().position(|l| l.contains("agy raised a hand")).unwrap() as u16;
    let head = lines[y as usize].clone();
    let (words, _) = head.split_once("  enter answer").expect("its key");
    assert!(!words.ends_with(' '), "two cells and no more: {head:?}");
    let got = drag(&mut p, (0, y), (59, y));
    assert_eq!(got, words.trim_start_matches(['▎', ' ']), "{head:?}");

    // A message whose steps fill the rest of its row.
    let mut b = talk("edge-steps", 0);
    let step = |i: usize, name: &str| {
        json!({"step_index":i,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
            "created_at":iso(T1 + 1000 * i as u64),
            "tool_calls":[{"name":name,"args":{"Path":"/repo/a.rs"}}]})
    };
    let mut lines = vec![agy_prompt(0, T1 - 9000, "Print the winter catalogue")];
    lines.push(json!({"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
        "created_at":iso(T1 + 1000),"content":"Checking the plates."}));
    let tools = ["read_file", "run_command", "list_directory", "search_repository", "write_file"];
    lines.extend(tools.iter().enumerate().map(|(i, name)| step(i + 2, name)));
    let jsonl: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let path = write_transcript("t2029-edge-steps", &jsonl);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands.clear();
    let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path = Some(path.display().to_string());
    set_clock(0);
    let mut app = app_graphite(b);
    app.now = now;
    hand_rail::open_ticket(&mut app);
    select_first_session(&mut app);
    app.poll_page_transcript();
    let on_mouse = |app: &mut App, kind, at: (u16, u16)| {
        let modifiers = KeyModifiers::NONE;
        app.on_mouse(MouseEvent { kind, column: at.0, row: at.1, modifiers }).unwrap();
        render(app, 60, 24)
    };
    app.prefs.card_moves = false;
    render(&app, 60, 24);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
    app.poll_page_transcript();
    let lines = render(&app, 60, 24);
    let y = lines.iter().position(|l| l.contains(" steps ∙ ")).expect("its steps") as u16;
    let head = lines[y as usize].clone();
    assert!(head.contains(">1y  4 steps ∙ read_file"), "two cells and no more: {head:?}");
    on_mouse(&mut app, MouseEventKind::Down(MouseButton::Left), (0, y));
    on_mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), (59, y));
    on_mouse(&mut app, MouseEventKind::Up(MouseButton::Left), (59, y));
    let got = crate::clipboard::COPIED.with(|c| c.borrow().last().cloned()).unwrap();
    assert_eq!(got, "agy  >1y", "{head:?}");
}
