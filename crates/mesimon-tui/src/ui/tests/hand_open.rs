//! A hand opened in place with its detail (T-1884), the approved preview's
//! take 3: it unfolds under its own bar on the frame clock, never holding a
//! key back; its answer is the same wire answer and folds it back by
//! itself; a drag begun in its detail copies the detail's words alone. The
//! fixtures are the preview's hands and its six clipboards the expected
//! values (`review-artifacts/T-1884/motion/INDEX.md`).
use super::hand_detail::{ink_of, row, sheet_walk};
use super::phase2_answers::*;
use super::*;
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use serde_json::Value;

pub(super) const BIG: (u16, u16) = (120, 40);
pub(super) const SMALL: (u16, u16) = (80, 24);
pub(super) const T0: u64 = 1_800_000_000_000;

thread_local! {
    static CLOCK: std::cell::Cell<u64> = const { std::cell::Cell::new(T0) };
}

pub(super) fn now() -> u64 {
    CLOCK.with(std::cell::Cell::get)
}

pub(super) fn set_clock(ms: u64) {
    CLOCK.with(|c| c.set(T0 + ms));
}

const SHIP: &str = "Ship unstable from 5f92faf2 now, or fix one hint first?";
const SHIP_DETAIL: &str = "**Gate at 5f92faf2**, stamped in target/suite-passed.json:
- hooks 5,385 of 5,385 ∙ mod 419 of 419 ∙ no reruns
- Mesophon 266 of 266 ∙ clippy clean
- Remote round 2: relay, Postgres and Chromium all passed

**The hint**, on a remote-held ticket opened fresh:
- now: the footer says enter start agent, and Enter refuses safely
- fixed: the footer says open it there or via Remote Control

Ship now: I cut the release from this stamp and file the hint.
Fix first: I fix it and re-stamp both roads, about 20 minutes, then ship.";

const TRIAL: &str = "python3 -B ~/.local/state/mesimon/0f3c2a91d7e45b18/worktrees/T-1729-ticket-page-layout-and-style/target/approval/0d670902/trial.py";
const TRY_DETAIL: &str = "Run in any terminal:
Then:
1. Space opens T-1.
2. Look at the ticket header and the pane edges, at 80×24 and full screen.
3. Esc twice quits. Nothing is saved.";

const REPLY_DETAIL: &str = "The reply as it stands:

  Hi Dana,

  The Q4 export lands tomorrow morning. Please hold
  the vendor form until then; I will send the file
  as soon as it is ready.

  Thanks";

const SUITE_DETAIL: &str = "Full suite at 656bd8ba, hooks road: 5,611 passed, 1 failed.
- hook_e2e::interrupt_settles failed at 41 s, waiting for Stop
- rerun alone: passed in 6 s
- it is on the known list of e2es that flake under parallel load";

const SHEET_DETAIL: &str = "Frame 1 of 6, the sheet at 80×24 with three changes:

   SETUP PROPOSAL ∙ 3 changes
   Column REVIEW     on done   stays  -> MERGED
   Tag QA            group 2   absent -> QA
   Tier fast         model     sonnet -> haiku

   enter approve ∙ r reject with a note ∙ esc close

Frames 2 to 6 (a note added, refused, undone, 120×30, the phone) and the plan are on the linked page.";

/// The preview's hands (`captures/hands.toml`): id, its raise, its detail
/// and command.
fn kinds() -> Vec<(&'static str, Value, &'static str, &'static str)> {
    vec![
        (
            "decision",
            json!({"kind":"decision","why":"The release gate is green and stamped. One cosmetic hint is wrong on a remote-held ticket; fixing it first costs a re-stamp.","options":["Ship now, track the hint","Fix the hint, re-stamp first"],"recommend":"Ship now, track the hint"}),
            SHIP_DETAIL,
            "",
        ),
        (
            "step",
            json!({"kind":"step","why":"It opens a practice board on the held build; your real board is untouched. The layout decision comes after."}),
            TRY_DETAIL,
            TRIAL,
        ),
        (
            "question",
            json!({"kind":"question","why":"She asked when the Q4 export lands. I send it as written unless you change it."}),
            REPLY_DETAIL,
            "",
        ),
        (
            "notice",
            json!({"kind":"notice","why":"Nothing to do; this is for your record. The rerun is named in the delivery."}),
            SUITE_DETAIL,
            "",
        ),
        (
            "link",
            json!({"kind":"decision","why":"One plain line per change, then Approve or Reject with an optional note. The closed sheet is below; all six frames are behind the link.","options":["Build it","Keep today’s sheet"],"recommend":"Build it","url":"https://claude.ai/artifact/Pq7sample"}),
            SHEET_DETAIL,
            "",
        ),
    ]
}

fn reason(kind: &str) -> &'static str {
    match kind {
        "decision" => SHIP,
        "step" => "Try the held ticket-page build, then mark it done",
        "question" => "Anything to change before I send Dana this reply?",
        "notice" => "One test failed once in the full suite and passed alone",
        _ => "Build the simpler proposal sheet?",
    }
}

/// A page on the preview's `kind` hand, its detail served as kept (or not),
/// on the test's clock.
fn hand_of(kind: &str) -> Value {
    let (_, ask, detail, command) = kinds().into_iter().find(|k| k.0 == kind).unwrap();
    let mut h = hand(kind, reason(kind), ask, 1730973600000);
    h["detail_bytes"] = json!(detail.len() + command.len());
    h
}

fn page_kept(kind: &str, size: (u16, u16), kept: bool) -> Page {
    let (_, _, detail, command) = kinds().into_iter().find(|k| k.0 == kind).unwrap();
    let h = hand_of(kind);
    let daemon = Daemon::default();
    daemon.texts.borrow_mut().push((kind.into(), detail.into(), command.into(), kept));
    set_clock(0);
    let mut p = Page::served(snapshot(vec![h]), size, Profile::TrueColor, daemon);
    p.app.now = now;
    p.frame();
    p
}

pub(super) fn page(kind: &str, size: (u16, u16)) -> Page {
    page_kept(kind, size, true)
}

/// A page on `hands`, the first the cursor's, each detail in `texts` served
/// as kept (or not).
fn page_of(hands: Vec<Value>, texts: Vec<(&str, &str, &str, bool)>, size: (u16, u16)) -> Page {
    let daemon = Daemon::default();
    for (id, detail, command, kept) in texts {
        daemon.texts.borrow_mut().push((id.into(), detail.into(), command.into(), kept));
    }
    set_clock(0);
    let mut p = Page::served(snapshot(hands), size, Profile::TrueColor, daemon);
    p.app.now = now;
    p.frame();
    p
}

/// `hand_of(kind)`, answered: on the board's closed hands.
fn answered(mut p: Page, kind: &str) -> Page {
    let mut closed = hand_of(kind);
    closed["status"] = json!("delivered");
    closed["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
    closed["closed_ms"] = json!(1730973900000u64);
    // What the person sent, delivered.
    let (answer, text) = match kind {
        "step" => ("done", "I’ve done it"),
        "question" => ("answer", "Send it as it is"),
        _ => ("answer", "Ship now, track the hint"),
    };
    closed["responses"] = json!([{"kind":answer,"text":text,"revision":1,"operation":uuid_n(9),
        "position":0,"queued_ms":1730973800000u64,"sent_ms":1730973801000u64,
        "recipient":{"session":uuid_n(51),"conversation":"cat-51"}}]);
    let mut b = snapshot(Vec::new());
    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(b);
    p.app.poll_hand_texts();
    p.frame();
    p
}

/// The page's lines at `ms` on the clock.
pub(super) fn at(p: &Page, ms: u64) -> Vec<String> {
    set_clock(ms);
    p.lines()
}

pub(super) fn holds(lines: &[String], words: &str) -> bool {
    lines.iter().any(|l| l.contains(words))
}

/// Takes the clock past any motion and draws a frame.
pub(super) fn settle(p: &Page, ms: u64) -> Vec<String> {
    at(p, ms + crate::app::hand_open::HAND_GROW_MS)
}

#[test]
fn the_hand_unfolds_in_place_and_esc_folds_it_back_as_it_was() {
    for size in [BIG, SMALL] {
        let mut p = page("decision", size);
        let closed = at(&p, 0);
        let anchor = row(&closed, "+ detail ∙ enter more");
        let head = row(&closed, "raised a hand");
        assert!(!holds(&closed, "Gate at"), "{size:?}: the detail is folded");
        p.enter();
        // The keys are the hand's at once: the footer reads ANSWER.
        let first = at(&p, 0);
        assert!(first.last().unwrap().contains("ANSWER"), "{size:?}");
        assert!(p.app.animating(), "{size:?}: it moves");
        let rule = row(&first, "─ detail");
        assert!(!holds(&first, "Gate at"), "{size:?}: frame zero holds no detail yet");
        if size == BIG {
            // Nothing above the rule moves: the head and the why stay put,
            // and the rule stands where `+ detail` stood.
            assert_eq!(row(&first, "raised a hand"), head);
            assert_eq!(rule, anchor);
        }
        let mid = at(&p, 90);
        assert!(holds(&mid, "Ship now, track the hint"), "{size:?}: the answer rows come first");
        let open = settle(&p, 0);
        assert!(!p.app.animating(), "{size:?}");
        assert!(holds(&open, "Gate at 5f92faf2"), "{size:?}\n{}", open.join("\n"));
        if size == SMALL {
            assert!(holds(&open, "more rows ∙ jk scroll"), "the detail windows");
            assert!(!holds(&open, "SESSIONS"), "SESSIONS steps aside");
        } else {
            assert_eq!(row(&open, "raised a hand"), head);
            assert!(holds(&open, "Fix first: I fix it"), "the whole detail");
        }
        // The bar keeps the needs-you ink in every frame.
        for ms in [0, 60, 120, 180] {
            set_clock(ms);
            let buf = p.frame();
            assert_eq!(ink_of(&buf, SHIP).fg, p.app.theme.attn_text().fg, "{size:?} {ms}");
        }
        set_clock(1000);
        p.press(KeyCode::Esc);
        assert!(p.app.answers.sheet.is_none(), "{size:?}: Esc folds it");
        assert!(p.app.animating(), "{size:?}: the fold moves");
        assert!(holds(&at(&p, 1000), "─ detail"), "{size:?}: it folds from open");
        assert_eq!(settle(&p, 1000), closed, "{size:?}: closed, exactly as it was");
        p.untouched();
    }
}

#[test]
fn an_answer_key_mid_unfold_answers_and_the_hand_folds_by_itself() {
    // Both key tiers, with the board's own hold on a held Enter (the test
    // page turns it off): a terminal that reports no repeats, as tmux, is
    // where the walk dropped the key (T-1884 WALK FAIL 1).
    for (rich, at) in [(false, 60), (false, 110), (true, 60)] {
        for size in [BIG, SMALL] {
            let mut p = page("decision", size);
            p.app.rich_keys = rich;
            p.app.send_hold_ms = crate::app::hand_answers::SEND_HOLD_MS;
            p.enter();
            at_frames(&p, at);
            let reached = p.app.hand_open_fraction("decision").unwrap();
            assert!(reached > 0.0 && reached < 1.0, "{size:?} {at}: mid-unfold");
            p.press(KeyCode::Char('1'));
            p.sent(json!([{"id":"decision","revision":1,"kind":"answer","text":"Ship now, track the hint"}]));
            assert!(p.app.answers.sheet.is_none(), "{size:?} {at}: answered, it folds by itself");
            let m = p.app.answers.open.motion.clone().unwrap();
            assert!(!m.opening && (m.from - reached).abs() < 1e-6, "{size:?}: from where it was");
            let done = settle(&p, at);
            assert!(!holds(&done, "─ detail") && holds(&done, "+ detail ∙ enter more"), "{size:?}");
            // Once: nothing more goes out as the fold finishes.
            assert_eq!(p.writes().len(), 1, "{size:?} {at}: sent once");
        }
    }
}

/// Draws every 16 ms frame up to `ms`, as the frame clock does.
fn at_frames(p: &Page, ms: u64) {
    for t in (0..=ms).step_by(16) {
        at(p, t);
    }
    at(p, ms);
}

#[test]
fn with_card_moves_off_or_unfocused_it_opens_and_folds_in_one_frame() {
    for still in ["card moves off", "unfocused"] {
        for size in [BIG, SMALL] {
            let mut p = page("decision", size);
            if still == "unfocused" {
                p.app.focused = false;
            } else {
                p.app.seed_pref(|prefs| prefs.card_moves = false);
            }
            p.enter();
            assert!(!p.app.animating(), "{still} {size:?}");
            assert!(holds(&at(&p, 0), "Gate at 5f92faf2"), "{still} {size:?}: open at once");
            p.press(KeyCode::Esc);
            assert!(!p.app.animating(), "{still} {size:?}");
            assert!(holds(&at(&p, 0), "+ detail ∙ enter more"), "{still} {size:?}: closed at once");
        }
    }
}

#[test]
fn a_resize_mid_motion_lands_where_an_open_at_the_new_size_does() {
    let mut p = page("decision", BIG);
    p.enter();
    at(&p, 90);
    p.size = SMALL;
    at(&p, 120);
    let landed = settle(&p, 90);
    let mut q = page("decision", SMALL);
    q.app.seed_pref(|prefs| prefs.card_moves = false);
    q.enter();
    assert_eq!(landed, at(&q, 0));
}

pub(super) fn mouse(p: &mut Page, kind: MouseEventKind, at: (u16, u16)) {
    let ev = MouseEvent { kind, column: at.0, row: at.1, modifiers: KeyModifiers::NONE };
    p.app.on_mouse(ev).expect("mouse");
}

/// The cells of `lines` from the first non-blank cell after the bar on the
/// row holding `first` to the last drawn cell on the row holding `last`.
fn span(lines: &[String], first: &str, last: &str) -> ((u16, u16), (u16, u16)) {
    let (y0, y1) = (row(lines, first), row(lines, last));
    let cells = |y: usize| lines[y].chars().collect::<Vec<_>>();
    let a =
        cells(y0).iter().enumerate().position(|(x, c)| x > 0 && !c.is_whitespace() && *c != '▎');
    let b = cells(y1).iter().rposition(|c| !c.is_whitespace());
    ((a.unwrap() as u16, y0 as u16), (b.unwrap() as u16, y1 as u16))
}

/// What a drag from the row holding `first` to the end of the row holding
/// `last` copies, the wheel turned over the hand until both rows are on
/// screen (a question's field takes `j`).
fn dragged(p: &mut Page, first: &str, last: &str) -> String {
    for _ in 0..30 {
        let lines = p.lines();
        if holds(&lines, first) && holds(&lines, last) {
            break;
        }
        let over = (10, row(&lines, "─ detail").min(lines.len() - 6) as u16 + 2);
        mouse(p, MouseEventKind::ScrollDown, over);
    }
    let (a, b) = span(&p.lines(), first, last);
    mouse(p, MouseEventKind::Down(MouseButton::Left), a);
    p.frame();
    mouse(p, MouseEventKind::Drag(MouseButton::Left), b);
    p.frame();
    mouse(p, MouseEventKind::Up(MouseButton::Left), b);
    assert_eq!(p.app.status, "selection copied");
    crate::clipboard::COPIED.with(|c| c.borrow().last().cloned()).unwrap()
}

/// The preview's six clipboards: three rows of evidence, the line above the
/// command and the command whole, and a sentence the board wrapped (120×40)
/// or three rows the agent quotes (80×24). No bar, rule, answer row or rail.
#[test]
fn a_drag_in_the_detail_copies_the_previews_clipboards() {
    let evidence = "• hooks 5,385 of 5,385 ∙ mod 419 of 419 ∙ no reruns\n• Mesophon 266 of 266 ∙ clippy clean\n• Remote round 2: relay, Postgres and Chromium all passed";
    let command = format!("Run in any terminal:\n{TRIAL}");
    let cases = [
        (BIG, "decision", "• hooks", "• Remote", evidence.to_string()),
        (BIG, "step", "Run in any", "trial.py", command.clone()),
        (BIG, "link", "Frames 2 to 6", "the linked page", "Frames 2 to 6 (a note added, refused, undone, 120×30, the phone) and the plan are on the linked page.".into()),
        (SMALL, "decision", "• hooks", "• Remote", evidence.to_string()),
        (SMALL, "step", "Run in any", "trial.py", command),
        (SMALL, "question", "The Q4 export", "as soon as", "The Q4 export lands tomorrow morning. Please hold\nthe vendor form until then; I will send the file\nas soon as it is ready.".into()),
    ];
    for (size, kind, first, last, want) in cases {
        let mut p = page(kind, size);
        p.enter();
        settle(&p, 0);
        assert_eq!(dragged(&mut p, first, last), want, "{kind} {size:?}");
        p.untouched();
    }
}

/// A drag begun outside the detail, and a double-click, copy as before.
#[test]
fn a_drag_begun_outside_the_detail_copies_as_before() {
    let mut p = page("decision", BIG);
    p.enter();
    let lines = settle(&p, 0);
    let (a, _) = span(&lines, SHIP, SHIP);
    let (_, b) = span(&lines, "• hooks", "• hooks");
    mouse(&mut p, MouseEventKind::Down(MouseButton::Left), a);
    p.frame();
    mouse(&mut p, MouseEventKind::Drag(MouseButton::Left), b);
    p.frame();
    let text = p.app.selected_text.borrow().clone();
    assert!(text.contains(SHIP) && text.contains("▎"), "row-wise, as today: {text}");
}

/// A step's command is a stop: `^n` picks it, Enter leaves it, Esc lets it
/// go; it is drawn whole, on as many rows as it takes (T-2164); `c` copies
/// it as one line, its rows flash and the pick lets go, so the next Enter
/// answers the step.
#[test]
fn a_steps_command_is_a_stop_copied_whole_that_enter_leaves() {
    for size in [BIG, SMALL] {
        let mut p = page("step", size);
        p.enter();
        let mut open = settle(&p, 0);
        while !holds(&open, "Then:") {
            p.press(KeyCode::Char('j'));
            let next = p.lines();
            assert_ne!(next, open, "{size:?}: j reads on");
            open = next;
        }
        let (from, to) = (row(&open, "python3 -B"), row(&open, "Then:"));
        let drawn: String =
            open[from..to].iter().map(|l| l.split("    ✓").next().unwrap().trim()).collect();
        assert!(drawn.starts_with(TRIAL), "{size:?}: whole: {drawn}");
        assert_eq!(sheet_walk(&mut p), [TRIAL], "{size:?}");
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        p.app.status.clear();
        let foot = p.lines().last().unwrap().clone();
        assert!(foot.contains("LINK") && foot.contains("c copy"), "{size:?}: the pick's keys");
        assert!(!foot.contains("enter"), "{size:?}: Enter is not offered: {foot}");
        p.enter();
        p.untouched();
        assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.link.is_some()), "{size:?}");
        p.press(KeyCode::Esc);
        assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.link.is_none()), "{size:?}");
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        p.press(KeyCode::Char('c'));
        assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.link.is_none()), "{size:?}");
        assert!(p.app.command_ack_ms().is_some(), "{size:?}: its row flashes");
        p.enter();
        p.sent(json!([{"id":"step","revision":1,"kind":"done","text":"I’ve done it"}]));
        assert!(p.app.answers.sheet.is_none(), "{size:?}: answered, it folds by itself");
    }
}

/// Esc lets the picked command go, then folds the hand.
#[test]
fn esc_lets_the_command_go_then_folds_the_hand() {
    let mut p = page("step", BIG);
    p.enter();
    settle(&p, 0);
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    p.press(KeyCode::Esc);
    assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.link.is_none()));
    p.press(KeyCode::Esc);
    assert!(p.app.answers.sheet.is_none());
    p.untouched();
}

/// `j`/`k` scroll a detail longer than the room; the arrows choose.
#[test]
fn jk_scroll_the_words_and_the_arrows_choose() {
    let mut p = page("decision", SMALL);
    p.enter();
    let open = settle(&p, 0);
    assert!(open.last().unwrap().contains("jk scroll"), "{}", open.last().unwrap());
    let dock = row(&open, "Ship now, track the hint");
    p.press(KeyCode::Char('j'));
    let scrolled = p.lines();
    assert_ne!(scrolled, open, "j scrolls");
    assert_eq!(row(&scrolled, "Ship now, track the hint"), dock, "the answer stays docked");
    assert_eq!(p.app.answers.sheet.as_ref().unwrap().cursor, 0, "j moved no choice");
    p.press(KeyCode::Down);
    assert_eq!(p.app.answers.sheet.as_ref().unwrap().cursor, 1, "the arrows choose");
    let under = |lines: &[String]| lines[row(lines, "raised a hand") + 1].clone();
    assert!(under(&open).contains(SHIP));
    assert!(!under(&scrolled).contains(SHIP), "the question scrolled under the head");
    p.press(KeyCode::Char('k'));
    assert!(under(&p.lines()).contains(SHIP), "k brings it back");
}

/// A detail this computer does not hold says so where the detail would be.
#[test]
fn a_detail_not_kept_here_says_so() {
    for size in [BIG, SMALL] {
        let mut p = page_kept("decision", size, false);
        p.enter();
        let open = settle(&p, 0);
        assert!(holds(&open, "This computer no longer keeps this detail."), "{size:?}");
        assert!(!holds(&open, "Gate at"), "{size:?}");
    }
}

/// Every kind open, at both sizes: minted deliberately and read.
#[test]
fn open_hand_frames() {
    for size in [BIG, SMALL] {
        for (kind, ..) in kinds() {
            let mut p = page(kind, size);
            golden(&format!("person_hands/detail_closed_{kind}_{}x{}", size.0, size.1), &p.lines());
            p.enter();
            settle(&p, 0);
            golden(&format!("person_hands/detail_open_{kind}_{}x{}", size.0, size.1), &p.lines());
        }
    }
}

/// WALK FAIL 5: a word the board broke across rows is copied whole (a path,
/// a hash, a URL); only a wrap at a space joins with one. The seventh
/// clipboard.
#[test]
fn a_word_the_board_broke_is_copied_whole() {
    let word = format!("https://example.com/builds/{}/END7z", "a1b2c3d4e5f6".repeat(17));
    assert_eq!(word.len(), 237);
    let detail = format!("Fetch it once, then check its digest:\n{word}");
    for size in [BIG, SMALL] {
        let mut h = hand_of("notice");
        h["detail_bytes"] = json!(detail.len());
        let mut p = page_of(vec![h], vec![("notice", &detail, "", true)], size);
        p.enter();
        let open = settle(&p, 0);
        assert!(row(&open, "END7z") > row(&open, "https://example.com"), "{size:?}: it wraps");
        let want = format!("Fetch it once, then check its digest:\n{word}");
        assert_eq!(dragged(&mut p, "Fetch it once", "END7z"), want, "{size:?}");
        p.untouched();
    }
}

/// WALK FAIL 6: a question's field types `j` and `k`; the reader's page
/// keys page its long detail, and the cue names them, from the keymap.
#[test]
fn a_questions_long_detail_pages_on_the_readers_keys() {
    let mut p = page("question", SMALL);
    p.enter();
    let open = settle(&p, 0);
    let cue = &open[row(&open, "more rows")];
    assert!(cue.contains("∙ pgdn pgup page") && !cue.contains("jk"), "{cue}");
    assert!(!holds(&open, "as soon as it is ready"), "the end is below");
    p.press(KeyCode::PageDown);
    let paged = p.lines();
    assert!(holds(&paged, "as soon as it is ready"), "{}", paged.join("\n"));
    p.press(KeyCode::PageUp);
    assert_eq!(p.lines(), open, "back where it was");
    assert!(p.app.answers.sheet.as_ref().unwrap().field.as_str().is_empty(), "nothing typed");
    // `j` is the field's.
    p.press(KeyCode::Char('j'));
    assert_eq!(p.app.answers.sheet.as_ref().unwrap().field.as_str(), "j");
    p.untouched();
}

/// WALK FAIL 4: at 80×24 the opened hand's detail is in view, its first two
/// rows at least, with up to nine hands on the page: NEEDS YOU keeps the
/// open hand's row and the rail scrolls to it. Its head, question and why
/// stay.
#[test]
fn at_80x24_the_detail_is_in_view_however_many_hands_ask() {
    for n in [1, 3, 9] {
        let mut hands = vec![hand_of("decision")];
        for i in 1..n {
            let id = format!("other{i}");
            let ask = json!({"kind":"decision","why":"Another ask.","options":["Yes","No"]});
            hands.push(hand(&id, &format!("Another ask {i}"), ask, 1730973700000 + i as u64));
        }
        let mut p = page_of(hands, vec![("decision", SHIP_DETAIL, "", true)], SMALL);
        p.enter();
        let open = settle(&p, 0);
        let shown = open.join("\n");
        for words in [SHIP, "The release gate is green", "─ detail", "Gate at 5f92faf2", "• hooks"]
        {
            assert!(holds(&open, words), "{n} hands: {words}\n{shown}");
        }
        let head = row(&open, "raised a hand");
        assert!(open[head + 1].contains(SHIP), "{n}: the question under the head\n{shown}");
        p.press(KeyCode::Esc);
        let folded = settle(&p, 400);
        assert!(holds(&folded, "enter more") && !holds(&folded, "─ detail"), "{n}: folded");
    }
}

/// WALK FAIL 2: an answered hand's `+ detail ∙ enter more` opens it where it
/// is on Enter, to read: its detail, and a step's command a stop `c` copies whole.
/// Nothing in it sends; Esc folds it.
#[test]
fn an_answered_hand_opens_in_place_to_read_its_detail() {
    for size in [BIG, SMALL] {
        let p = page("step", size);
        let mut p = answered(p, "step");
        let closed = settle(&p, 0);
        assert!(holds(&closed, "+ detail ∙ enter more"), "{size:?}\n{}", closed.join("\n"));
        assert!(holds(&closed, "answered"), "{size:?}");
        assert!(holds(&closed, "Your report"), "{size:?} closed\n{}", closed.join("\n"));
        p.enter();
        assert!(matches!(p.app.mode, crate::app::Mode::Normal), "{size:?}: no reader");
        let open = settle(&p, 200);
        let shown = open.join("\n");
        assert!(
            holds(&open, "─ detail") && holds(&open, "Run in any terminal:"),
            "{size:?}\n{shown}"
        );
        assert!(holds(&open, "answered"), "{size:?}: its head says so");
        assert!(!holds(&open, "Clarify") && !holds(&open, "❯"), "no answer rows");
        // Its report stays in view while it is open (T-1884).
        assert!(holds(&open, "Your report") && holds(&open, "I’ve done it"), "{size:?}\n{shown}");
        assert_eq!(sheet_walk(&mut p), [TRIAL], "{size:?}: the command, whole");
        p.app.status.clear();
        let foot = p.lines().last().unwrap().clone();
        assert!(foot.contains("esc close") && !foot.contains("enter"), "{foot}");
        assert!(!foot.contains("choose"), "{size:?}: nothing to choose: {foot}");
        for k in [KeyCode::Enter, KeyCode::Char('1'), KeyCode::Char('n')] {
            p.press(k);
        }
        p.untouched();
        assert!(p.app.answers.sheet.is_some(), "{size:?}: nothing in it acts");
        p.press(KeyCode::Esc);
        assert!(p.app.answers.sheet.is_none(), "{size:?}: Esc folds it");
        let folded = settle(&p, 600);
        assert!(
            holds(&folded, "+ detail ∙ enter more") && !holds(&folded, "─ detail"),
            "{}",
            folded.join("\n")
        );
        p.untouched();
    }
}

/// ... and where this computer no longer keeps its body, its row promises
/// nothing and says so; Enter reads the hand's words.
#[test]
fn an_answered_hand_whose_detail_is_gone_says_so_and_opens_nothing() {
    let p = page_kept("decision", BIG, false);
    let mut p = answered(p, "decision");
    let closed = settle(&p, 0);
    assert!(!holds(&closed, "enter more"), "{}", closed.join("\n"));
    assert!(holds(&closed, "+ the detail is no longer on this computer"));
    p.enter();
    assert!(p.app.answers.sheet.is_none());
    assert!(matches!(p.app.mode, crate::app::Mode::Editor(_)), "the reader, as before");
}

/// WALK FAIL 3, T-1931: a hand without a detail goes onto the
/// whole screen as one with a detail does, and Enter opens it in place
/// as before (`hand_detail.rs`).
#[test]
fn a_hand_without_a_detail_goes_onto_the_whole_screen() {
    let mut h = hand_of("decision");
    h["detail_bytes"] = json!(0);
    let mut p = page_of(vec![h], Vec::new(), BIG);
    onto_whole_screen(&mut p);
    assert!(p.app.hand_full(), "on the whole screen");
    assert!(matches!(p.app.mode, crate::app::Mode::Normal));
}

/// Carbon C1a: a hand folding is drawn under its own head alone. A opens
/// and folds (Esc, or an answer), the cursor goes to B within the fold:
/// nothing of A is drawn under B, and B's answer is B's.
#[test]
fn a_fold_is_drawn_under_its_own_hand_only() {
    for leave in [KeyCode::Esc, KeyCode::Char('1')] {
        for size in [BIG, SMALL] {
            let b = hand(
                "b",
                "Pick the paper",
                json!({"kind":"decision","why":"For the cover.","options":["Matte","Silk"]}),
                1730973900000,
            );
            let mut p = page_of(
                vec![hand_of("decision"), b],
                vec![("decision", SHIP_DETAIL, "", true)],
                size,
            );
            p.enter();
            settle(&p, 0);
            p.press(leave);
            at(&p, 260);
            p.press(KeyCode::Char('j'));
            assert_eq!(p.app.rail_hand().map(|(r, _)| r.id), Some("b".to_string()), "{size:?}");
            for ms in [260, 300, 340, 400] {
                let lines = at(&p, ms);
                let shown = lines.join("\n");
                assert!(
                    !holds(&lines, "Gate at") && !holds(&lines, "─ detail"),
                    "{leave:?} {size:?} {ms}\n{shown}"
                );
                assert!(
                    !holds(&lines, "Ship now, track the hint"),
                    "{leave:?} {size:?} {ms}: A's choices\n{shown}"
                );
            }
            p.enter();
            p.press(KeyCode::Char('2'));
            let wire = p.writes();
            let last = wire.last().unwrap();
            assert_eq!(last["answers"][0]["id"], "b", "{leave:?} {size:?}: {wire:?}");
            assert_eq!(last["answers"][0]["text"], "Silk");
        }
    }
}

/// Carbon C1b: `→ latest ask` clicked while another hand is open moves
/// the cursor there, and the open hand folds first: its rows never stand
/// under the other's question, and a key answers the hand on screen.
#[test]
fn latest_ask_clicked_with_a_hand_open_folds_it_and_answers_the_one_shown() {
    let mut board = super::phase2_answers::renewed_board(false);
    let mut a = hand_of("decision");
    a["at_ms"] = json!(1730973500000u64);
    let mut hands = board.ticket(ulid_n(5)).unwrap().open_hands.clone();
    hands.insert(0, serde_json::from_value(a).unwrap());
    board.ticket_mut(ulid_n(5)).unwrap().open_hands = hands;
    let daemon = Daemon::default();
    daemon.texts.borrow_mut().push(("decision".into(), SHIP_DETAIL.into(), String::new(), true));
    set_clock(0);
    let mut p = Page::served(board, BIG, Profile::TrueColor, daemon);
    p.app.now = now;
    p.app.focus_answer("decision");
    p.enter();
    let open = settle(&p, 0);
    assert!(holds(&open, "Gate at"), "A is open\n{}", open.join("\n"));
    let at_link = super::spot_of(&open, "latest ask");
    super::click(&mut p.app, at_link);
    assert_eq!(p.app.rail_hand().map(|(r, _)| r.id), Some("paper".to_string()));
    assert!(p.app.answers.sheet.is_none(), "A folded first");
    let lines = settle(&p, 400);
    assert!(!holds(&lines, "Gate at") && !holds(&lines, "─ detail"), "{}", lines.join("\n"));
    p.press(KeyCode::Char('1'));
    p.enter();
    p.press(KeyCode::Char('1'));
    for w in p.writes() {
        assert_ne!(w["answers"][0]["id"], "decision", "A answered under B: {w}");
    }
}

/// Carbon C2: a resize across the open, the unfold, the fold or folded
/// never panics: to the smallest page, and a row above and below every
/// size the rail's reserve was cached at.
#[test]
fn a_resize_in_any_state_of_the_hand_never_panics() {
    let others = |n: usize| -> Vec<Value> {
        (1..=n)
            .map(|i| {
                let ask = json!({"kind":"decision","why":"Another.","options":["Yes","No"]});
                hand(&format!("o{i}"), &format!("Another ask {i}"), ask, 1730973700000 + i as u64)
            })
            .collect()
    };
    let min = (crate::layout::MIN_W, crate::layout::MIN_H);
    for cached in [(80, 40), (80, 24), (120, 40), (60, 20)] {
        let targets = [min, (cached.0, cached.1 - 1), (cached.0, cached.1 + 1), (80, 20), (60, 20)];
        for target in targets {
            for state in ["open", "unfolding", "folding", "folded"] {
                for key in [KeyCode::Esc, KeyCode::Char('1')] {
                    let mut hands = vec![hand_of("decision")];
                    hands.extend(others(3));
                    let mut p = page_of(hands, vec![("decision", SHIP_DETAIL, "", true)], cached);
                    // The reserve is cached on the narrow page; the hand is
                    // opened on the wide one, which keeps no reserve.
                    p.size = (120, 40);
                    p.frame();
                    // A reserve as large as the old page leaves (a session
                    // being read there caches half of it, Carbon's road).
                    p.app.answers.open.closed_reserve.set(Some(cached.1 - 5));
                    p.enter();
                    match state {
                        "open" => drop(settle(&p, 0)),
                        "unfolding" => drop(at(&p, 60)),
                        "folding" => {
                            settle(&p, 0);
                            p.press(KeyCode::Esc);
                            at(&p, 240);
                        }
                        _ => {
                            settle(&p, 0);
                            p.press(KeyCode::Esc);
                            settle(&p, 400);
                        }
                    }
                    p.size = target;
                    let t0 = now() - T0;
                    for ms in [0, 30, 90] {
                        at(&p, t0 + ms);
                    }
                    p.press(key);
                    for ms in [100, 150, 400] {
                        at(&p, t0 + ms);
                    }
                }
            }
        }
    }
}

/// Carbon C3: once the answered board lands, nothing of the folding hand
/// is in the needs-you ink: its rule's bar neither.
#[test]
fn an_answered_hands_fold_has_nothing_saturated() {
    // Answered here, or folded with Esc and answered elsewhere (the phone, a
    // second client) within the fold: Carbon R2-B3.
    for (size, leave) in
        [BIG, SMALL].into_iter().flat_map(|s| [(s, KeyCode::Char('1')), (s, KeyCode::Esc)])
    {
        let mut p = page("decision", size);
        p.enter();
        settle(&p, 0);
        p.press(leave);
        assert!(p.app.answers.sheet.is_none());
        // The answered board lands at once.
        let mut done = hand_of("decision");
        done["status"] = json!("delivered");
        done["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
        done["closed_ms"] = json!(1730973900000u64);
        let mut b = snapshot(Vec::new());
        b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
            serde_json::from_value(json!([done])).unwrap();
        p.refresh(b);
        let attn = p.app.theme.attn_text().fg;
        let t0 = now() - T0;
        for ms in (0..=180).step_by(20) {
            set_clock(t0 + ms);
            let buf = p.frame();
            for y in 0..buf.area.height {
                for x in 0..buf.area.width {
                    let cell = &buf[(x, y)];
                    assert!(
                        cell.fg != attn.unwrap() || cell.symbol().trim().is_empty(),
                        "{size:?} {leave:?} {ms} ms: ({x},{y}) '{}' in the needs-you ink\n{}",
                        cell.symbol(),
                        p.lines().join("\n")
                    );
                }
            }
        }
    }
}

/// Carbon C4: `n` while the step's command is picked opens the note where
/// it is drawn, the pick let go, as a key the page's LINK scope does not
/// take reaches the surface; the words on the wire are the ones on screen.
#[test]
fn n_with_a_stop_picked_opens_a_note_that_is_drawn() {
    for size in [BIG, SMALL] {
        let mut p = page("step", size);
        p.enter();
        settle(&p, 0);
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert!(p.app.answers.sheet.as_ref().unwrap().link.is_some());
        p.press(KeyCode::Char('n'));
        assert!(p.app.answers.sheet.as_ref().unwrap().link.is_none(), "{size:?}: let go");
        p.typed("seen");
        let lines = p.lines();
        assert!(holds(&lines, "seen"), "{size:?}: the note is drawn\n{}", lines.join("\n"));
        p.enter();
        p.enter();
        p.sent(
            json!([{"id":"step","revision":1,"kind":"done","text":"I’ve done it","note":"seen"}]),
        );
    }
}

/// Carbon, for the person: `^n` on a step's command draws it in the pick's
/// ink, as the preview does, its `~` included; no cell keeps the mark's
/// underline colour for the terminal to draw.
#[test]
fn a_picked_command_is_drawn_in_the_pick_ink() {
    for size in [BIG, SMALL] {
        let mut p = page("step", size);
        p.enter();
        let mut lines = settle(&p, 0);
        while !holds(&lines, "trial.py") {
            p.press(KeyCode::Char('j'));
            let next = p.lines();
            assert_ne!(next, lines, "{size:?}: j reads on");
            lines = next;
        }
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let buf = p.frame();
        let lines = p.lines();
        let y = lines.iter().position(|l| l.contains("python3 -B")).expect("the command row");
        let x0 = lines[y].find("python3").map(|b| lines[y][..b].chars().count()).unwrap() as u16;
        let end = row(&lines, "trial.py");
        assert!(end > y, "{size:?}: on more rows than one");
        let plain = p.app.theme.base().fg.unwrap();
        let x1 = lines[end].find("trial.py").map(|b| lines[end][..b].chars().count()).unwrap();
        let ends = [(x0, y as u16), (x1 as u16, end as u16)];
        for at in ends {
            assert_ne!(buf[at].fg, plain, "{size:?}: {at:?} in the pick ink");
        }
        for cell in buf.content() {
            assert!(!crate::rich::is_pick_mark(cell.underline_color), "{size:?}: a mark left");
        }
        // Let go, every row is the page's ink again, underlined by no colour.
        p.press(KeyCode::Esc);
        let buf = p.frame();
        for at in ends {
            let c = &buf[at];
            assert_eq!(c.fg, plain, "{size:?}: {at:?}");
            assert!(!c.modifier.contains(ratatui::style::Modifier::UNDERLINED), "{size:?}: {at:?}");
            assert_eq!(c.underline_color, ratatui::style::Color::Reset, "{size:?}: {at:?}");
        }
    }
}

/// Carbon, for the person: a drag begun in the right rail on a row the
/// open detail shares is the rail's, never the detail's copy.
#[test]
fn a_drag_begun_in_the_rail_copies_nothing_of_the_detail() {
    let mut p = page("decision", BIG);
    p.enter();
    let lines = settle(&p, 0);
    let rail = super::rail_heading_x(&lines);
    // From the rail beside the detail's first row down over its rows: the
    // board's own screen selection, exactly as with no hand open.
    let y = lines.iter().position(|l| l.contains("Gate at")).unwrap() as u16;
    let (a, b) = ((rail + 2, y), (rail + 10, y + 3));
    let mut buf = p.frame();
    let want = crate::mouse::paint_selection(&mut buf, a, b, &p.app.theme);
    mouse(&mut p, MouseEventKind::Down(MouseButton::Left), a);
    mouse(&mut p, MouseEventKind::Drag(MouseButton::Left), b);
    p.frame();
    mouse(&mut p, MouseEventKind::Up(MouseButton::Left), b);
    let got = crate::clipboard::COPIED.with(|c| c.borrow().last().cloned()).unwrap_or_default();
    assert_eq!(got, want, "the screen's selection, not the detail's copy");
}

/// Carbon R2-B1: `}` leaves a hand whose asker is off the rail in place;
/// Enter then opens it. The open hand is the lit, selected hand, drawn under
/// its own head, and only words the person saw go on the wire.
#[test]
fn a_hand_left_with_its_asker_off_the_rail_opens_lit_and_sends_only_what_is_drawn() {
    for kind in ["question", "decision"] {
        for size in [BIG, SMALL] {
            let mut h = hand_of(kind);
            h["by"] = json!(format!("agent:{}", uuid_n(77)));
            let (_, _, detail, command) = kinds().into_iter().find(|k| k.0 == kind).unwrap();
            let mut p = page_of(vec![h], vec![(kind, detail, command, true)], size);
            p.press(KeyCode::Char('}'));
            assert_eq!(p.app.hand_left.borrow().as_deref(), Some(kind), "{kind} {size:?}: left");
            p.enter();
            let open = settle(&p, 0);
            let drawn = holds(&open, "─ detail");
            if kind == "question" {
                p.typed("jk");
            } else {
                p.press(KeyCode::Char('1'));
            }
            let before = p.lines();
            if kind == "question" {
                p.enter();
            }
            let wire = p.writes();
            if !wire.is_empty() {
                let shown = before.join("\n");
                assert!(drawn, "{kind} {size:?}: sent from an undrawn hand: {wire:?}\n{shown}");
                if kind == "question" {
                    assert!(holds(&before, "jk"), "{kind} {size:?}: unseen words sent\n{shown}");
                }
            }
            // Opening made it the lit, selected hand: it is drawn.
            assert!(drawn, "{kind} {size:?}: open and drawn\n{}", open.join("\n"));
            assert!(p.app.hand_left.borrow().is_none(), "{kind} {size:?}");
        }
    }
}

/// No key reaches a sheet the frame just drawn did not put on screen,
/// however it came to be open: it folds, its words kept, and the key means
/// what the page says (T-1884).
#[test]
fn a_sheet_the_frame_did_not_draw_takes_no_key() {
    // Each key or paste a sheet would take, and the ticket's verbs on the
    // same keys: the one that finds the sheet undrawn is consumed there.
    let inputs: [(&str, Option<KeyCode>); 6] = [
        ("enter", Some(KeyCode::Enter)),
        ("1", Some(KeyCode::Char('1'))),
        ("r", Some(KeyCode::Char('r'))),
        ("n", Some(KeyCode::Char('n'))),
        ("a", Some(KeyCode::Char('a'))),
        ("paste", None),
    ];
    for kind in ["question", "decision"] {
        for (what, key) in inputs {
            let mut p = page(kind, BIG);
            let t0 = p.app.board.ticket(ulid_n(5)).unwrap();
            let (title, note, tags) =
                (t0.title.clone(), format!("{:?}", t0.description()), format!("{:?}", t0.tags));
            p.enter();
            settle(&p, 0);
            if kind == "question" {
                p.typed("unseen");
            }
            assert!(p.app.answers.shown.get(), "{kind}: drawn while the page is up");
            // A back door: a frame of another screen, the sheet left open,
            // and the page back with no frame drawn since.
            let page_screen = p.app.screen.clone();
            p.app.screen = crate::app::Screen::Board;
            p.frame();
            p.app.screen = page_screen;
            assert!(!p.app.answers.shown.get(), "{kind}: that frame did not draw it");
            let what = format!("{kind} {what}");
            match key {
                Some(key) => p.app.handle_key(key, KeyModifiers::NONE).unwrap(),
                None => {
                    assert!(p.app.on_paste(" --release").unwrap(), "{what}: the paste consumed")
                }
            }
            no_ticket_verb(&p, &what, &title, &note, &tags);
            assert!(p.writes().is_empty(), "{what}: {:?}", p.writes());
            assert!(p.app.answers.sheet.is_none(), "{what}: folded");
            assert_eq!(p.app.status, crate::app::hand_answers::UNDRAWN_FOLDED, "{what}");
            // Its words kept as a draft, a paste of a line with them.
            if kind == "question" {
                let want = if key.is_none() { "unseen --release" } else { "unseen" };
                let kept =
                    p.app.answers.drafts.iter().any(|d| d.id == kind && d.field.as_str() == want);
                assert!(kept, "{what}: the words kept");
            }
        }
    }
}

/// The verifier, for the person's eye: a written answer folds as a choice
/// does, and both as Esc folds the hand, frame by frame from where it stood;
/// the hand reads as sent from the frame it was sent, never a frame of it
/// still open nor the page's `enter answer`.
#[test]
fn an_answer_folds_as_esc_does_and_reads_as_sent_at_once() {
    for kind in ["question", "decision"] {
        for size in [BIG, SMALL] {
            let run = |answer: bool| -> Vec<(usize, String)> {
                let mut hands = vec![hand_of(kind)];
                for i in 1..=3 {
                    let ask = json!({"kind":"decision","why":"Another.","options":["Yes","No"]});
                    let id = format!("o{i}");
                    hands.push(hand(
                        &id,
                        &format!("Another ask {i}"),
                        ask,
                        1730973000000 + i as u64,
                    ));
                }
                let long: String =
                    (1..=15).map(|i| format!("Line {i:02} of the draft\n")).collect();
                let mut p = page_of(hands, vec![(kind, long.as_str(), "", true)], size);
                p.app.focus_answer(kind);
                p.enter();
                settle(&p, 0);
                if kind == "question" {
                    p.typed("Fine as it is");
                }
                let t = now() - T0;
                at(&p, t);
                match (answer, kind) {
                    (false, _) => p.press(KeyCode::Esc),
                    (true, "question") => p.enter(),
                    (true, _) => p.press(KeyCode::Char('1')),
                }
                assert_eq!(p.writes().len(), usize::from(answer), "{kind} {size:?}");
                [0, 16, 33, 60, 120, 200]
                    .iter()
                    .map(|ms| {
                        let l = at(&p, t + ms);
                        let y = l
                            .iter()
                            .position(|r| r.contains("raised a hand") && r.starts_with(" ▎"))
                            .unwrap();
                        (y, l.join("\n"))
                    })
                    .collect()
            };
            let (esc, sent) = (run(false), run(true));
            for (i, ((ye, _), (ys, shown))) in esc.iter().zip(&sent).enumerate() {
                assert_eq!(ye, ys, "{kind} {size:?} frame {i}: as Esc folds it\n{shown}");
                let head = shown.lines().nth(*ys).unwrap();
                assert!(
                    head.contains("sending to agy"),
                    "{kind} {size:?} {i}: reads as sent\n{shown}"
                );
                assert!(
                    !shown.contains("enter answer"),
                    "{kind} {size:?} {i}: no open hand's words\n{shown}"
                );
            }
        }
    }
}

/// Whatever `^n` picks in an open hand, a link of its why or its detail or
/// an inline command, is drawn picked, in the pick's ink (T-1884).
#[test]
fn every_stop_n_picks_is_drawn_picked() {
    let ask = json!({"kind":"decision","why":"The notes are at https://example.com/notes today.",
        "options":["Yes","No"]});
    let mut h = hand("w", "Ship it?", ask, 1730973600000);
    let detail = "Run `make check` first.\nThe logs are at https://example.com/logs/build-7 now.";
    h["detail_bytes"] = json!(detail.len());
    let mut p = page_of(vec![h], vec![("w", detail, "", true)], BIG);
    p.enter();
    settle(&p, 0);
    let plain = p.frame();
    let mut seen = Vec::new();
    for _ in 0..3 {
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let buf = p.frame();
        let lines = p.lines();
        let (s, hand) = p.app.sheet_hand().unwrap();
        let stop = s.link.and_then(|i| p.app.sheet_stops(hand).get(i).cloned()).unwrap();
        let word = match stop {
            crate::app::hand_open::Stop::Link(t) | crate::app::hand_open::Stop::Command(t) => t,
        };
        let y = lines.iter().position(|l| l.contains(&word)).unwrap_or_else(|| panic!("{word}"));
        let x = lines[y][..lines[y].find(&word).unwrap()].chars().count() as u16;
        let now_ms = (p.app.now)();
        let pick = p.app.theme.link_pick(now_ms, word.chars().count(), 0).fg.unwrap();
        assert_eq!(buf[(x, y as u16)].fg, pick, "{word}: in the pick's ink");
        assert_ne!(plain[(x, y as u16)].fg, pick, "{word}: and not before");
        seen.push(word);
    }
    assert_eq!(
        seen,
        ["https://example.com/notes", "https://example.com/logs/build-7", "make check"]
    );
}

const LINK_DETAIL: &str =
    "See **T-2** for the change.\n| road | issue |\n|---|---|\n| hooks | T-3 |";

fn linked_hand(detail: &str) -> Value {
    let mut h = paper();
    h["ask"]["why"] = json!("Compare T-1 before deciding.");
    h["detail_bytes"] = json!(detail.len());
    h
}

/// Point at the actual drawn key. Its preceding space belongs to no link.
fn point_at_ticket(p: &Page, n: u16) -> (u16, u16) {
    p.app.pointer.set(None);
    let key = format!("T-{n}");
    let lines = p.lines();
    let y = row(&lines, &key);
    let x = lines[y][..lines[y].find(&key).unwrap()].width() as u16;
    let y = y as u16;
    p.app.pointer.set(Some((x - 1, y)));
    p.frame();
    assert!(p.app.tip_pointed.borrow().is_none(), "space before {key}");
    p.app.pointer.set(Some((x, y)));
    let frame = p.text();
    let pointed = p.app.tip_pointed.borrow();
    let (ty, first, last, link) = pointed.as_ref().unwrap_or_else(|| panic!("{key}\n{frame}"));
    assert_eq!((*ty, *first, *last), (y, x, x + 2));
    assert_eq!(link.text, key);
    assert_eq!(link.target, crate::app::LinkTarget::Ticket(ulid_n(n.into())));
    assert!(frame.contains("^click open"), "{frame}");
    (x, y)
}

#[test]
fn hand_ticket_tips_in_the_conversation_keep_each_messages_targets() {
    let raise = json!({"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
        "created_at":"2024-11-07T10:00:00Z","tool_calls":[{"name":"call_mcp_tool","args":{
        "ServerName":"mesimon","ToolName":"raise_hand","Arguments":{"reason":PAPER}}}]});
    let after = json!({"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
        "created_at":"2024-11-07T10:00:03Z","content":"Follow up in T-4."});
    let path = write_transcript("hand-ticket-tips", &format!("{raise}\n{after}\n"));
    let detail = format!("{LINK_DETAIL}{}", "\nMore evidence.".repeat(10));
    let mut b = snapshot(vec![linked_hand(&detail)]);
    let s = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    s.transcript_path = Some(path.to_string_lossy().into_owned());
    let daemon = Daemon::default();
    daemon.texts.borrow_mut().push(("paper".into(), detail, "".into(), true));
    let mut p = Page::served(b, BIG, Profile::TrueColor, daemon);
    p.app.seed_pref(|prefs| prefs.card_moves = false);
    p.enter();
    point_at_ticket(&p, 1);
    point_at_ticket(&p, 2);
    point_at_ticket(&p, 3);
    point_at_ticket(&p, 4);
    p.app.pointer.set(None);
    assert_eq!(
        dragged(&mut p, "See T-2", "hooks"),
        "See T-2 for the change.\nroad    issue\nhooks   T-3"
    );
    // In a shorter preview the why and detail both move into the splice.
    p.size = (120, 22);
    p.frame();
    assert!(p.app.answers.open.windowed.get());
    point_at_ticket(&p, 1);
    let (column, row) = point_at_ticket(&p, 2);
    p.app
        .on_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::CONTROL,
        })
        .unwrap();
    assert_eq!(p.app.ticket_page(), Some(ulid_n(2)));
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn hand_ticket_tips_follow_the_why_and_detail_onto_the_whole_screen() {
    let mut p =
        page_of(vec![linked_hand(LINK_DETAIL)], vec![("paper", LINK_DETAIL, "", true)], SMALL);
    p.enter();
    settle(&p, 0);
    point_at_ticket(&p, 2);
    point_at_ticket(&p, 3);
    onto_whole_screen(&mut p);
    whole_screen(&p);
    point_at_ticket(&p, 1);
    point_at_ticket(&p, 2);
    point_at_ticket(&p, 3);
    p.app.pointer.set(None);
    assert_eq!(
        dragged(&mut p, "Compare", "See T-2"),
        "Compare T-1 before deciding.\nSee T-2 for the change."
    );
}

/// T-2037: a table in a hand's detail is drawn in columns, copied as drawn,
/// and a link in one of its cells is a stop drawn picked.
#[test]
fn a_table_in_the_detail_is_set_in_columns_and_its_link_is_picked() {
    let ask = json!({"kind":"decision","why":"Both are green.","options":["Yes","No"]});
    let mut h = hand("w", "Ship it?", ask, 1730973600000);
    let detail = "| road | passed | log |\n|---|---:|---|\n| hooks | 5,611 | https://example.com/h |\n| mod | 419 | none |";
    h["detail_bytes"] = json!(detail.len());
    for size in [BIG, SMALL] {
        let mut p = page_of(vec![h.clone()], vec![("w", detail, "", true)], size);
        p.enter();
        let lines = settle(&p, 0);
        assert!(!lines.iter().any(|l| l.contains("---") || l.contains("| road")), "{lines:#?}");
        assert!(holds(&lines, "hooks    5,611   https://example.com/h"), "{lines:#?}");
        assert_eq!(
            dragged(&mut p, "road", "none"),
            "road    passed   log\nhooks    5,611   https://example.com/h\nmod        419   none"
        );
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let buf = p.frame();
        let lines = p.lines();
        let word = "https://example.com/h";
        let y = lines.iter().position(|l| l.contains(word)).unwrap();
        let x = lines[y][..lines[y].find(word).unwrap()].chars().count() as u16;
        let pick = p.app.theme.link_pick((p.app.now)(), word.len(), 0).fg.unwrap();
        assert_eq!(buf[(x, y as u16)].fg, pick, "{size:?}: in the pick's ink");
    }
}

/// Carbon R3-B1's page: 80×24, NEEDS YOU holding four asks so the closed
/// room is small, the hand's head, question and why five to seven rows,
/// its detail two lines.
fn carbon_page(kind: &str) -> Page {
    let why = "The release gate is green and stamped on both roads. One cosmetic hint is \
               wrong on a remote-held ticket, and fixing it first costs a re-stamp of the \
               whole suite, about twenty minutes, before anything ships, and the notes \
               go out with it.";
    let ask = match kind {
        "question" => json!({"kind":"question","why":why}),
        _ => json!({"kind":"decision","why":why,"options":["Ship now","Fix first"]}),
    };
    let mut hands = vec![hand(
        kind,
        "Ship unstable from 5f92faf2 now, or fix the one wrong hint first?",
        ask,
        1730973600000,
    )];
    let detail = "Gate at 5f92faf2: hooks 5,385 of 5,385.\nMesophon 266 of 266, clippy clean.";
    hands[0]["detail_bytes"] = json!(detail.len());
    for i in 1..=3 {
        let ask = json!({"kind":"decision","why":"Another.","options":["Yes","No"]});
        hands.push(hand(
            &format!("o{i}"),
            &format!("Another ask {i}"),
            ask,
            1730973000000 + i as u64,
        ));
    }
    let mut p = page_of(hands, vec![(kind, detail, "", true)], SMALL);
    p.app.focus_answer(kind);
    p.frame();
    p
}

/// What a ticket verb would leave: none may have run, and the wire holds
/// answers alone.
fn no_ticket_verb(p: &Page, what: &str, title: &str, note: &str, tags: &str) {
    for w in p.writes() {
        assert_eq!(w["cmd"], "send_hand_answers", "{what}: {w}");
    }
    assert!(matches!(p.app.mode, crate::app::Mode::Normal), "{what}: {:?}", p.app.mode);
    assert!(!p.app.status.contains("archives"), "{what}: archive armed");
    let t = p.app.board.ticket(ulid_n(5)).unwrap();
    assert_eq!(
        (t.title.as_str(), format!("{:?}", t.description())),
        (title, note.to_string()),
        "{what}"
    );
    assert_eq!(format!("{:?}", t.tags), tags, "{what}");
}

/// Carbon R3-B1: in the first frames of the unfold, the hand visibly
/// opening, a key or a paste reaches the hand or does nothing; none reaches
/// the ticket, and nothing but the answer goes on the wire.
#[test]
fn the_first_frames_of_the_unfold_send_no_key_to_the_ticket() {
    type Input = (&'static str, fn(&mut Page));
    let inputs: [Input; 5] = [
        ("paste", |p| {
            // Taken without an error; whether it redrew is either answer
            // here (it reaches the hand or does nothing), and where it
            // landed is asserted after the input.
            let _redrawn: bool = p.app.on_paste("use --release").unwrap();
        }),
        ("r…", |p| {
            p.typed("run it");
            p.enter();
        }),
        ("n…", |p| {
            p.typed("no change");
            p.enter();
        }),
        ("a", |p| p.press(KeyCode::Char('a'))),
        ("1", |p| p.press(KeyCode::Char('1'))),
    ];
    for kind in ["question", "decision"] {
        for ms in [0, 16] {
            for (what, input) in &inputs {
                let mut p = carbon_page(kind);
                let t0 = p.app.board.ticket(ulid_n(5)).unwrap();
                let (title, note, tags) =
                    (t0.title.clone(), format!("{:?}", t0.description()), format!("{:?}", t0.tags));
                let t = now() - T0;
                p.enter();
                at(&p, t + ms);
                let what = format!("{kind} {ms} ms {what}");
                assert!(p.app.answers.shown.get(), "{what}: the hand opening is drawn");
                input(&mut p);
                no_ticket_verb(&p, &what, &title, &note, &tags);
                if *what.split(' ').next_back().unwrap() == *"paste" && kind == "question" {
                    // Into the hand's field, open or kept as its draft.
                    let open = p
                        .app
                        .answers
                        .sheet
                        .as_ref()
                        .is_some_and(|s| s.field.as_str().contains("--release"));
                    let kept =
                        p.app.answers.drafts.iter().any(|d| d.field.as_str().contains("--release"));
                    assert!(open || kept, "{what}: the paste reached the hand");
                }
            }
        }
    }
}

/// On every frame of the unfold, at every size, for a detail that fits and
/// one that does not: with a sheet installed, no key runs a ticket verb.
#[test]
fn no_frame_of_the_unfold_lets_a_key_reach_the_ticket() {
    let long: String = (1..=15).map(|i| format!("Line {i:02} of the draft\n")).collect();
    for size in [SMALL, BIG, (60, 20)] {
        for detail in ["Two lines.\nOf detail.", long.as_str()] {
            for kind in ["question", "decision"] {
                for ms in (0..=180).step_by(16) {
                    for key in ['r', 'n', 'a', '1'] {
                        let mut hands = vec![hand_of(kind)];
                        for i in 1..=3 {
                            let ask =
                                json!({"kind":"decision","why":"Another.","options":["Yes","No"]});
                            hands.push(hand(
                                &format!("o{i}"),
                                &format!("Another ask {i}"),
                                ask,
                                1730973000000 + i as u64,
                            ));
                        }
                        let mut p = page_of(hands, vec![(kind, detail, "", true)], size);
                        p.app.focus_answer(kind);
                        p.frame();
                        let t0 = p.app.board.ticket(ulid_n(5)).unwrap();
                        let (title, note, tags) = (
                            t0.title.clone(),
                            format!("{:?}", t0.description()),
                            format!("{:?}", t0.tags),
                        );
                        let t = now() - T0;
                        p.enter();
                        assert!(p.app.answers.sheet.is_some());
                        at(&p, t + ms);
                        let what = format!(
                            "{kind} {size:?} {} rows {ms} ms '{key}'",
                            detail.lines().count()
                        );
                        assert!(p.app.answers.shown.get(), "{what}: the hand opening is drawn");
                        p.press(KeyCode::Char(key));
                        no_ticket_verb(&p, &what, &title, &note, &tags);
                    }
                }
            }
        }
    }
}

/// The words of each document the open hand was spliced into.
fn spliced_docs(p: &Page) -> Vec<Vec<String>> {
    let words =
        |l: &ratatui::text::Line<'static>| l.spans.iter().map(|s| s.content.as_ref()).collect();
    let docs = p.app.answers.spliced_doc.borrow();
    docs.values().map(|d| d.lines(0..d.len()).map(words).collect()).collect()
}

/// Carbon, round 3: an answered hand opened to read whose own answer is too
/// tall to dock draws it once.
#[test]
fn a_tall_answer_on_a_hand_opened_to_read_is_drawn_once() {
    for size in [SMALL, BIG] {
        let mut p = page("question", size);
        let mut closed = hand_of("question");
        closed["status"] = json!("delivered");
        closed["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
        closed["closed_ms"] = json!(1730973900000u64);
        let text: String = (1..=14).map(|i| format!("Reply line {i}\n")).collect();
        closed["responses"] = json!([{"kind":"answer","text":text.trim_end(),"revision":1,
            "operation":uuid_n(9),"position":0,"queued_ms":1730973800000u64,"sent_ms":1730973801000u64,
            "recipient":{"session":uuid_n(51),"conversation":"cat-51"}}]);
        let mut b = snapshot(Vec::new());
        b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
            serde_json::from_value(json!([closed])).unwrap();
        p.refresh(b);
        p.app.poll_hand_texts();
        settle(&p, 0);
        p.press(KeyCode::Enter);
        assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.read), "{size:?}: open to read");
        for ms in [0, 60, 200, 600] {
            p.app.answers.spliced_doc.borrow_mut().clear();
            let lines = settle(&p, ms);
            if ms == 600 {
                let docs = spliced_docs(&p);
                assert!(
                    docs.iter().any(|d| holds(d, "Reply line 14")),
                    "{size:?}: open, its words spliced"
                );
            }
            // The document the open hand was spliced into, past what the
            // window shows: its answer once at most, its label above its
            // words, never the page's own copy of them under the hand.
            for doc in spliced_docs(&p) {
                let all = doc.join("\n");
                let last = doc.iter().filter(|l| l.contains("Reply line 14")).count();
                assert!(last <= 1, "{size:?} {ms}: its words twice\n{all}");
                let labels: Vec<usize> = doc
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.contains("Your answer"))
                    .map(|(i, _)| i)
                    .collect();
                assert!(labels.len() <= 1, "{size:?} {ms}: its label twice\n{all}");
                if let (Some(&label), Some(words)) =
                    (labels.first(), doc.iter().position(|l| l.contains("Reply line")))
                {
                    assert!(label < words, "{size:?} {ms}: its label under its words\n{all}");
                }
            }
            let n = lines.iter().filter(|l| l.contains("Your answer")).count();
            assert!(n <= 1, "{size:?} {ms}: drawn {n} times\n{}", lines.join("\n"));
            // A label scrolled out above is not drawn again under the words.
            let label = lines.iter().position(|l| l.contains("Your answer"));
            let words = lines.iter().position(|l| l.contains("Reply line"));
            if let (Some(label), Some(words)) = (label, words) {
                assert!(
                    label < words,
                    "{size:?} {ms}: drawn under its words\n{}",
                    lines.join("\n")
                );
            }
        }
    }
}

/// Astra's page: `kind`'s hand raised in its asker's conversation with
/// forty ordinary rows after it, at 80×24.
fn tail_page(kind: &str, file: &str) -> Page {
    let (_, _, detail, command) = kinds().into_iter().find(|k| k.0 == kind).unwrap();
    let raise = json!({"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
        "created_at":"2024-11-07T10:00:00Z","tool_calls":[{"name":"call_mcp_tool","args":{
        "ServerName":"mesimon","ToolName":"raise_hand","Arguments":{"reason":reason(kind)}}}]});
    let rows: Vec<String> = (1..=40).map(|i| format!("- Ordinary row {i:02}")).collect();
    let after = json!({"step_index":2,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
        "created_at":"2024-11-07T10:00:03Z","content":rows.join("\n")});
    let user = json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE",
        "created_at":"2024-11-07T10:00:00Z","content":"<USER_REQUEST>\nGo.\n</USER_REQUEST>"});
    let path =
        std::env::temp_dir().join(format!("mesimon-t1884-{file}-{}.jsonl", std::process::id()));
    std::fs::write(&path, format!("{user}\n{raise}\n{after}\n")).unwrap();
    let mut b = snapshot(vec![hand_of(kind)]);
    let s = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    s.transcript_path = Some(path.to_string_lossy().into_owned());
    let daemon = Daemon::default();
    daemon.texts.borrow_mut().push((kind.into(), detail.into(), command.into(), true));
    set_clock(0);
    let mut p = Page::served(b, SMALL, Profile::TrueColor, daemon);
    p.app.now = now;
    p.app.poll_page_transcript();
    p.frame();
    p
}

/// The narrow page's PREVIEW rows alone, the rail's naming of the ask left
/// out.
fn preview_rows(lines: &[String]) -> Vec<String> {
    let at = lines.iter().position(|l| l.trim() == "PREVIEW").expect("a PREVIEW pane");
    lines[at + 1..].to_vec()
}

/// Astra B1: End takes the page to the conversation's tail, the cursor
/// still on the ask; opening the hand then brings it into view, and an
/// answer goes on the wire only from a frame that shows the hand.
#[test]
fn an_answer_is_sent_only_from_a_frame_that_shows_its_hand() {
    for kind in ["decision", "question"] {
        for whole in [false, true] {
            for ms in [16, 200] {
                let mut p = tail_page(kind, &format!("{kind}-{ms}"));
                let what = format!("{kind} whole {whole} {ms} ms");
                assert!(
                    holds(&preview_rows(&settle(&p, 0)), "raised a hand"),
                    "{what}: the ask on the page"
                );
                p.press(KeyCode::End);
                let away = preview_rows(&settle(&p, 1000));
                assert!(!holds(&away, "raised a hand"), "{what}: End left it\n{}", away.join("\n"));
                assert!(holds(&away, "Ordinary row 40"), "{what}\n{}", away.join("\n"));
                let t = now() - T0;
                p.enter();
                if whole {
                    p.press(KeyCode::Tab);
                }
                assert!(p.app.answers.sheet.is_some(), "{what}: open");
                // On the whole screen (T-1931) the screen is the hand's.
                let frame = at(&p, t + ms);
                let seen = if whole { frame } else { preview_rows(&frame) };
                if kind == "question" {
                    p.app.on_paste("Send it as written").unwrap();
                    p.enter();
                } else {
                    p.press(KeyCode::Char('1'));
                }
                let sent = p.writes().iter().any(|w| w["cmd"] == "send_hand_answers");
                let shown = holds(&seen, "raised a hand");
                assert!(
                    !sent || shown,
                    "{what}: sent from a frame without its hand\n{}",
                    seen.join("\n")
                );
                // Opening a hand brings it into view: the answer went.
                assert!(sent, "{what}: the answer\n{}", seen.join("\n"));
            }
        }
    }
}

// ---- T-1931, T-2029: Enter, then `tab`: the hand on the whole screen --------

/// The cursor's hand taken onto the whole screen: open in place, then `tab`
/// (T-2029: on a closed hand `tab` is the conversation's full screen).
pub(super) fn onto_whole_screen(p: &mut Page) {
    if p.app.answers.sheet.is_none() {
        p.enter();
    }
    p.press(KeyCode::Tab);
}

/// The whole screen's rows: the HAND header, and nothing of the page's
/// rail, its headings or the shin's rows beside the hand.
fn whole_screen(p: &Page) -> Vec<String> {
    let lines = settle(p, now() - T0);
    assert!(p.app.hand_full(), "on the whole screen:\n{}", lines.join("\n"));
    assert!(lines[0].contains(" HAND "), "{}", lines.join("\n"));
    for gone in ["SESSIONS", "NEEDS YOU", "PREVIEW"] {
        assert!(!holds(&lines, gone), "{gone}:\n{}", lines.join("\n"));
    }
    lines
}

/// Every kind of hand goes onto the whole screen (T-1931), with or
/// without a detail, an answered one to read: its head, its question
/// barless, its detail under the rule where it has one, a step's command a
/// stop copied whole, the answer rows docked under it.
#[test]
fn every_hand_goes_onto_the_whole_screen() {
    for size in [BIG, SMALL] {
        for kind in ["decision", "step", "question", "notice", "link"] {
            let mut p = page(kind, size);
            onto_whole_screen(&mut p);
            let lines = whole_screen(&p);
            let lead: String = reason(kind).chars().take(24).collect();
            let at = row(&lines, &lead);
            assert!(!lines[at].contains('▎'), "{kind} {size:?}: no bar beside the words");
            assert!(lines[at - 1].contains("raised a hand") && lines[at - 1].contains('▎'));
            assert!(holds(&lines, "─ detail"), "{kind} {size:?}");
            assert!(holds(&lines, "Clarify") || kind == "notice", "{kind} {size:?}");
            if kind == "step" {
                assert_eq!(sheet_walk(&mut p).last().map(String::as_str), Some(TRIAL), "{size:?}");
            }
        }
        // A hand without a detail: its why whole, no rule.
        let mut h = hand_of("decision");
        h["detail_bytes"] = json!(0);
        let mut p = page_of(vec![h], Vec::new(), size);
        onto_whole_screen(&mut p);
        let lines = whole_screen(&p);
        assert!(
            !holds(&lines, "─ detail") && holds(&lines, "fixing it first costs"),
            "{size:?}\n{}",
            lines.join("\n")
        );
        assert!(holds(&lines, "Ship now, track the hint"), "{size:?}");
        // An answered hand, to read: its answer docked, nothing to send.
        let mut p = answered(page("decision", size), "decision");
        onto_whole_screen(&mut p);
        let lines = whole_screen(&p);
        assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.read), "{size:?}");
        assert!(holds(&lines, "Your answer") && holds(&lines, "Gate at"), "{size:?}");
        p.press(KeyCode::Char('1'));
        assert!(p.writes().iter().all(|w| w["cmd"] != "send_hand_answers"), "{size:?}");
    }
}

/// An answer sent from the whole screen is the hand's it shows (T-1931):
/// the cursor on the second of two hands, Enter, `tab`, then `2`; the screen goes
/// back to the page with it.
#[test]
fn an_answer_from_the_whole_screen_lands_on_its_hand() {
    for size in [BIG, SMALL] {
        let b = hand(
            "b",
            "Pick the paper",
            json!({"kind":"decision","why":"For the cover.","options":["Matte","Silk"]}),
            1730973900000,
        );
        let texts = vec![("decision", SHIP_DETAIL, "", true)];
        let mut p = page_of(vec![hand_of("decision"), b], texts, size);
        p.press(KeyCode::Char('j'));
        assert_eq!(p.app.rail_hand().map(|(r, _)| r.id), Some("b".to_string()), "{size:?}");
        onto_whole_screen(&mut p);
        let lines = whole_screen(&p);
        assert!(holds(&lines, "Pick the paper") && !holds(&lines, SHIP), "{size:?}: B alone");
        p.press(KeyCode::Char('2'));
        let wire = p.writes();
        let last = wire.iter().rev().find(|w| w["cmd"] == "send_hand_answers").expect("sent");
        assert_eq!(last["answers"][0]["id"], "b", "{size:?}: {wire:?}");
        assert_eq!(last["answers"][0]["text"], "Silk");
        assert!(!p.app.hand_full(), "{size:?}: back on the page");
    }
}

/// `tab` or Esc from the whole screen leaves the page where it was (T-1931):
/// the cursor's row and the page's window, the hand open in place with its
/// step and draft; Esc then folds it to the page before it opened.
#[test]
fn leaving_the_whole_screen_leaves_the_page_where_it_was() {
    for size in [BIG, SMALL] {
        for back in [KeyCode::Esc, KeyCode::Tab] {
            for stepped in [false, true] {
                let b = hand(
                    "b",
                    "Pick the paper",
                    json!({"kind":"decision","why":"For the cover.","options":["Matte","Silk"]}),
                    1730973900000,
                );
                let texts = vec![("decision", SHIP_DETAIL, "", true)];
                let mut p = page_of(vec![hand_of("decision"), b], texts, size);
                p.press(KeyCode::Char('j'));
                let closed = settle(&p, 0);
                p.enter();
                if stepped {
                    p.press(KeyCode::Down);
                }
                let what = format!("{size:?} {back:?} stepped {stepped}");
                let before = settle(&p, now() - T0);
                let rail = p.app.rail_hand().map(|(r, _)| r.id);
                let sheet = format!("{:?}", p.app.answers.sheet);
                onto_whole_screen(&mut p);
                whole_screen(&p);
                p.press(back);
                assert!(!p.app.hand_full(), "{what}");
                assert_eq!(settle(&p, now() - T0), before, "{what}: the page as it was");
                assert_eq!(p.app.rail_hand().map(|(r, _)| r.id), rail, "{what}: the cursor row");
                assert_eq!(format!("{:?}", p.app.answers.sheet), sheet, "{what}: its step");
                p.press(KeyCode::Esc);
                assert!(p.app.answers.sheet.is_none(), "{what}: folded");
                assert_eq!(settle(&p, now() - T0), closed, "{what}: as before it opened");
                p.untouched();
            }
        }
    }
}

/// A drag over the hand's words on the whole screen copies its words alone
/// (T-1931): no bar, no rail, a row the board wrapped joined to the one
/// above; on to the detail, the rule left out.
#[test]
fn a_drag_on_the_whole_screen_copies_the_hands_words_alone() {
    let why = "The release gate is green and stamped. One cosmetic hint is wrong on a remote-held ticket; fixing it first costs a re-stamp.";
    for size in [BIG, SMALL] {
        let mut p = page("decision", size);
        onto_whole_screen(&mut p);
        whole_screen(&p);
        assert_eq!(dragged(&mut p, SHIP, "re-stamp."), format!("{SHIP}\n{why}"), "{size:?}");
        let both = dragged(&mut p, SHIP, "• hooks");
        assert!(both.ends_with("• hooks 5,385 of 5,385 ∙ mod 419 of 419 ∙ no reruns"), "{both}");
        assert!(
            !both.contains('▎') && !both.contains("detail") && !both.contains("NEEDS"),
            "{both}"
        );
        p.untouched();
    }
}

/// The hand goes onto the whole screen in 180 ms (T-1931): its head rises
/// from its row on the page to the top as the page recedes, the header the
/// hand's from half way. Leaving, the page is back at once.
/// With Card moves off it is one frame; a key never waits for it.
#[test]
fn the_hand_rises_to_the_whole_screen_and_back() {
    let head = |lines: &[String]| row(lines, "raised a hand");
    for size in [BIG, SMALL] {
        let mut p = page("decision", size);
        p.enter();
        let before = settle(&p, 0);
        let on_page = head(&before);
        let t = now() - T0;
        onto_whole_screen(&mut p);
        at(&p, t);
        let early = at(&p, t + 48);
        assert!(
            early[0].contains("TICKET"),
            "{size:?}: the page's header at first\n{}",
            early.join("\n")
        );
        assert!((2..on_page).contains(&head(&early)), "{size:?}: rising\n{}", early.join("\n"));
        let late = at(&p, t + 112);
        assert!(late[0].contains(" HAND "), "{size:?}: the hand's from half way");
        assert!(head(&late) <= head(&early), "{size:?}");
        let up = settle(&p, t + 112);
        assert_eq!(head(&up), 2, "{size:?}: at the top");
        // The way back is the page as it stands, the hand open on it (Plan
        // frame e): no screen of the hand's sinks.
        let t = now() - T0;
        p.press(KeyCode::Esc);
        let mut was = 0;
        for ms in [0, 48, 112, 179] {
            let down = at(&p, t + ms);
            assert!(
                down[0].contains("TICKET"),
                "{size:?} {ms}: the page at once\n{}",
                down.join("\n")
            );
            assert!((was..=on_page).contains(&head(&down)), "{size:?} {ms}: down to its row");
            was = head(&down);
        }
        assert_eq!(settle(&p, t + 1000), before, "{size:?}: the page as it was");
        // A key mid-rise answers at once.
        let t = now() - T0;
        onto_whole_screen(&mut p);
        at(&p, t + 16);
        p.press(KeyCode::Char('1'));
        assert!(p.writes().iter().any(|w| w["cmd"] == "send_hand_answers"), "{size:?}");
        // Card moves off: there in one frame.
        let mut p = page("decision", size);
        p.app.prefs.card_moves = false;
        onto_whole_screen(&mut p);
        let t = now() - T0;
        assert_eq!(head(&at(&p, t + 1)), 2, "{size:?}: one frame");
    }
}

/// A plain hand of words alone leaves the whole screen on Esc and `tab`
/// as an ask does (T-1931), back to its sheet open in place.
#[test]
fn a_plain_hand_leaves_the_whole_screen_on_esc_and_tab() {
    for size in [BIG, SMALL] {
        for back in [KeyCode::Esc, KeyCode::Tab] {
            let plain =
                hand("plain", "The proofs are back from the printer.", Value::Null, 1730973600000);
            let mut p = page_of(vec![plain], Vec::new(), size);
            p.enter();
            let what = format!("{size:?} {back:?}");
            let before = settle(&p, now() - T0);
            onto_whole_screen(&mut p);
            assert!(holds(&whole_screen(&p), "The proofs are back"), "{what}");
            p.press(back);
            assert!(!p.app.hand_full() && p.app.answers.sheet.is_some(), "{what}: back in place");
            assert_eq!(settle(&p, now() - T0), before, "{what}: the page as it was");
            p.untouched();
        }
    }
}

/// A hand answered and still on its way to its agent, with no detail, has
/// nothing inside (T-2131): the page draws the answer, and Enter leaves it.
#[test]
fn a_hand_answered_on_its_way_without_a_detail_opens_nothing() {
    for size in [BIG, SMALL] {
        let mut h = hand(
            "paper",
            "Which paper for the winter catalogue?",
            json!({"kind":"decision","why":"The printer holds both until Friday.","options":["Matte","Silk"]}),
            1730973600000,
        );
        h["status"] = json!("queued");
        h["responses"] = json!([{"kind":"answer","text":"Matte","revision":1,"operation":uuid_n(9),
            "position":0,"queued_ms":1730973800000u64}]);
        let mut p = page_of(vec![h], Vec::new(), size);
        let before = settle(&p, now() - T0);
        assert!(holds(&before, "Matte"), "{size:?}\n{}", before.join("\n"));
        p.enter();
        assert!(p.app.answers.sheet.is_none(), "{size:?}");
        assert!(matches!(p.app.mode, crate::app::Mode::Normal), "{size:?}: no reader");
        assert_eq!(settle(&p, now() - T0), before, "{size:?}");
        p.untouched();
    }
}

// ---- T-1931 fix round: Carbon's HOLD, the verifier's walk, the person ------

/// B1: a click mid-rise waits out the motion (T-1931): the hand's rows are
/// drawn a row low while the choice under the pointer is where the hand
/// will stand, so a click on the drawn `1` sends nothing. Once it stands,
/// a click on `1` sends it.
#[test]
fn a_click_mid_rise_sends_nothing_and_one_at_rest_sends_its_choice() {
    for size in [BIG, SMALL] {
        let b = hand(
            "b",
            "Pick the paper",
            json!({"kind":"decision","why":"For the cover.","options":["Matte","Silk"]}),
            1730973540000,
        );
        let texts = vec![("decision", SHIP_DETAIL, "", true)];
        let mut p = page_of(vec![b, hand_of("decision")], texts, size);
        p.press(KeyCode::Char('j'));
        assert_eq!(p.app.rail_hand().map(|(r, _)| r.id), Some("decision".to_string()), "{size:?}");
        let t = now() - T0;
        onto_whole_screen(&mut p);
        // The first frame whose hand stands one row below its rest.
        let low = (0..180).step_by(2).find_map(|ms| {
            let lines = at(&p, t + ms);
            (row(&lines, "raised a hand") == 3).then_some(lines)
        });
        let lines = low.unwrap_or_else(|| panic!("{size:?}: no frame a row low"));
        let (a, _) = span(&lines, "Ship now, track", "Ship now, track");
        mouse(&mut p, MouseEventKind::Down(MouseButton::Left), a);
        mouse(&mut p, MouseEventKind::Up(MouseButton::Left), a);
        assert!(
            p.writes().iter().all(|w| w["cmd"] != "send_hand_answers"),
            "{size:?}: sent mid-rise: {:?}\n{}",
            p.writes(),
            lines.join("\n")
        );
        assert!(p.app.hand_full(), "{size:?}: still open");
        let rest = settle(&p, t + 180);
        let (a, _) = span(&rest, "Ship now, track", "Ship now, track");
        mouse(&mut p, MouseEventKind::Down(MouseButton::Left), a);
        mouse(&mut p, MouseEventKind::Up(MouseButton::Left), a);
        let sent = p.writes().into_iter().find(|w| w["cmd"] == "send_hand_answers").expect("sent");
        assert_eq!(sent["answers"][0]["id"], "decision", "{size:?}");
        assert_eq!(sent["answers"][0]["text"], "Ship now, track the hint", "{size:?}");
    }
}

/// B2: leaving the whole screen draws the page as it now stands (T-1931,
/// Plan frame e): answered there or left with Esc and answered elsewhere,
/// no frame of the way back has the needs-you ink or the hand's old screen.
#[test]
fn leaving_the_whole_screen_has_nothing_saturated_and_no_old_screen() {
    for (size, leave) in
        [BIG, SMALL].into_iter().flat_map(|s| [(s, KeyCode::Char('1')), (s, KeyCode::Esc)])
    {
        let mut p = page("decision", size);
        onto_whole_screen(&mut p);
        whole_screen(&p);
        p.press(leave);
        if leave == KeyCode::Esc {
            p.press(leave);
        }
        assert!(p.app.answers.sheet.is_none() && !p.app.hand_full(), "{size:?} {leave:?}");
        let mut done = hand_of("decision");
        done["status"] = json!("delivered");
        done["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
        done["closed_ms"] = json!(1730973900000u64);
        let mut b = snapshot(Vec::new());
        b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
            serde_json::from_value(json!([done])).unwrap();
        p.refresh(b);
        let attn = p.app.theme.attn_text().fg.unwrap();
        let t0 = now() - T0;
        for ms in (0..=180).step_by(16) {
            set_clock(t0 + ms);
            let buf = p.frame();
            let lines = p.lines();
            assert!(
                !lines[0].contains(" HAND "),
                "{size:?} {leave:?} {ms} ms: the old screen\n{}",
                lines.join("\n")
            );
            for y in 0..buf.area.height {
                for x in 0..buf.area.width {
                    let cell = &buf[(x, y)];
                    assert!(
                        cell.fg != attn || cell.symbol().trim().is_empty(),
                        "{size:?} {leave:?} {ms} ms: ({x},{y}) '{}' in the needs-you ink\n{}",
                        cell.symbol(),
                        lines.join("\n")
                    );
                }
            }
        }
    }
}

/// B2: the hand's screen never follows the person to another page (T-1931):
/// Esc three times, `j`, Space within the 180 ms, and the page opened is drawn as
/// it is.
#[test]
fn another_page_opened_mid_motion_draws_none_of_the_hand() {
    let mut p = page("decision", BIG);
    onto_whole_screen(&mut p);
    let t = now() - T0;
    whole_screen(&p);
    set_clock(t + 180);
    p.press(KeyCode::Esc);
    p.frame();
    p.press(KeyCode::Esc);
    p.press(KeyCode::Esc);
    p.press(KeyCode::Char('j'));
    p.press(KeyCode::Char(' '));
    for ms in [16, 48, 96, 160] {
        let lines = at(&p, t + 180 + ms);
        assert!(
            !lines[0].contains(" HAND ") && !holds(&lines, "Gate at"),
            "{ms} ms\n{}",
            lines.join("\n")
        );
    }
}

/// A step's hand with its detail and command kept, closed by `closed_by`.
fn closed_step(closed_by: &str) -> Page {
    let mut p = page("step", BIG);
    let mut closed = hand_of("step");
    closed["status"] = json!("delivered");
    closed["closed_by"] = json!(closed_by);
    closed["closed_ms"] = json!(1730973900000u64);
    let mut b = snapshot(Vec::new());
    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(b);
    p.app.poll_hand_texts();
    p.frame();
    p
}

/// B3: a hand lowered by the person or withdrawn by its agent, its detail
/// and command kept, opens on Enter to read, `tab` its whole screen (T-1931),
/// never the reader: its detail and its command, nothing to send. An
/// answered one opens as before.
#[test]
fn a_lowered_or_withdrawn_hand_reads_on_the_whole_screen() {
    let agent = format!("agent:{}", uuid_n(51));
    for by in ["local", agent.as_str(), mesimon_core::person_hand::ANSWERED] {
        let mut p = closed_step(by);
        onto_whole_screen(&mut p);
        assert!(matches!(p.app.mode, crate::app::Mode::Normal), "{by}: no reader");
        let lines = whole_screen(&p);
        let shown = lines.join("\n");
        assert!(
            holds(&lines, "─ detail") && holds(&lines, "Run in any terminal:"),
            "{by}\n{shown}"
        );
        // Its head says how it closed, as on the page.
        let said = if by == "local" {
            "lowered by you"
        } else if by == agent {
            "withdrawn by"
        } else {
            "answered"
        };
        assert!(lines[row(&lines, "raised a hand")].contains(said), "{by}: {said}\n{shown}");
        assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.read), "{by}: to read");
        assert_eq!(sheet_walk(&mut p).last().map(String::as_str), Some(TRIAL), "{by}: the command");
        p.press(KeyCode::Esc);
        p.press(KeyCode::Esc);
        assert!(p.app.answers.sheet.is_none() && !p.app.hand_full(), "{by}");
    }
}

/// B3: a hand whose lower is still on its way opens on the whole screen to
/// read (T-1931), as an answer on its way does.
#[test]
fn a_hand_whose_lower_is_on_its_way_reads_on_the_whole_screen() {
    let mut h = hand_of("step");
    h["status"] = json!("queued");
    let mut p = page_of(vec![h], vec![("step", TRY_DETAIL, TRIAL, true)], BIG);
    onto_whole_screen(&mut p);
    assert!(matches!(p.app.mode, crate::app::Mode::Normal), "no reader");
    let lines = whole_screen(&p);
    assert!(holds(&lines, "Run in any terminal:"), "{}", lines.join("\n"));
    assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.read));
}

/// B4: a drag on the whole screen copies the hand's words as written
/// (T-1931): a path the board broke rejoins with nothing, the question and
/// the why keep their line break, and an indented list row rejoins its
/// item with a space; two list items stay two lines.
#[test]
fn a_drag_on_the_whole_screen_copies_words_as_written() {
    let url =
        "https://portal.example.com/vendors/forms/submissions/quarterly/2026/spring-portfolio";
    let ask = |why: &str| json!({"kind":"decision","why":why,"options":["Yes","No"]});
    // A path longer than the row, broken mid-word.
    let mut p = page_of(
        vec![hand("h", "Open the portal?", ask(&format!("The form: {url}")), 1730973600000)],
        Vec::new(),
        SMALL,
    );
    onto_whole_screen(&mut p);
    whole_screen(&p);
    assert_eq!(dragged(&mut p, "The form:", "rtfolio"), format!("The form: {url}"));
    // A question that fills its row, the why on the next.
    let q = "Ship unstable from 5f92faf2 right now, or fix the remote-held footer first?";
    let why = "The release gate is green and stamped.";
    let mut p = page_of(vec![hand("h", q, ask(why), 1730973600000)], Vec::new(), SMALL);
    onto_whole_screen(&mut p);
    whole_screen(&p);
    assert_eq!(dragged(&mut p, "Ship unstable", "and stamped."), format!("{q}\n{why}"));
    // A list item wrapped under its number, and the item after it.
    let mut p = page_of(vec![super::hand_detail::uploaded()], Vec::new(), SMALL);
    onto_whole_screen(&mut p);
    whole_screen(&p);
    assert_eq!(
        dragged(&mut p, "1. Release Desk", "2. If it shows"),
        "1. Release Desk › Fernlight › Previews › Desktop: wait for build 5120 to finish processing. If the store e-mails a problem, tell me what it says.\n2. If it shows Missing Signature: Manage › no unsigned plugins at all ›"
    );
}

/// The verifier's walk: an answered hand on the whole screen offers `c copy
/// your answer` (Plan frame d), and `c` copies it.
#[test]
fn c_copies_your_answer_on_a_hand_opened_to_read() {
    for size in [BIG, SMALL] {
        let mut p = answered(page("decision", size), "decision");
        onto_whole_screen(&mut p);
        let lines = whole_screen(&p);
        let foot = lines.last().unwrap();
        assert!(
            foot.contains("c copy your answer") && foot.contains("esc close"),
            "{size:?}: {foot}"
        );
        let before = crate::clipboard::COPIED.with(|c| c.borrow().len());
        p.press(KeyCode::Char('c'));
        let copied = crate::clipboard::COPIED.with(|c| c.borrow().get(before).cloned());
        assert_eq!(copied.as_deref(), Some("Ship now, track the hint"), "{size:?}");
        assert!(p.app.answers.sheet.is_some() && p.app.hand_full(), "{size:?}: still open");
    }
}

/// The verifier's walk: `?` on the whole screen shows the keys, as the
/// footer offers, and in place too.
#[test]
fn question_mark_shows_the_keys_on_the_whole_screen_and_in_place() {
    for full in [true, false] {
        let mut p = page("decision", BIG);
        p.enter();
        if full {
            p.press(KeyCode::Tab);
        }
        settle(&p, now() - T0);
        p.press(KeyCode::Char('?'));
        assert!(p.app.help, "full {full}: the keys\n{}", p.lines().join("\n"));
        p.press(KeyCode::Esc);
        assert!(
            !p.app.help && p.app.answers.sheet.is_some(),
            "full {full}: Esc shuts the keys alone"
        );
        // Neighbour: in the answer field `?` is a character.
        let mut p = page("step", BIG);
        p.enter();
        if full {
            p.press(KeyCode::Tab);
        }
        settle(&p, now() - T0);
        p.press(KeyCode::Down);
        p.press(KeyCode::Enter);
        p.press(KeyCode::Char('?'));
        let s = p.app.answers.sheet.as_ref().expect("open");
        assert!(
            !p.app.help && s.field.as_str() == "?",
            "full {full}: typed\n{}",
            p.lines().join("\n")
        );
    }
}

/// The person's note: the blank row above the answer rows wears no bar,
/// on the whole screen and in place; the bar starts on the first answer
/// row, and the head keeps its own.
#[test]
fn the_row_above_the_answers_wears_no_bar() {
    for (size, full) in [(BIG, true), (SMALL, true), (BIG, false), (SMALL, false)] {
        let mut p = page("decision", size);
        p.enter();
        if full {
            p.press(KeyCode::Tab);
        }
        let lines = settle(&p, now() - T0);
        let first = row(&lines, "❯ 1  Ship now");
        let shown = lines.join("\n");
        assert!(lines[first].trim_start().starts_with('▎'), "{size:?} {full}\n{shown}");
        assert!(
            !lines[first - 1].contains('▎'),
            "{size:?} {full}: a bar above the answers\n{shown}"
        );
        assert_eq!(lines[first - 1].trim(), "", "{size:?} {full}: a blank row\n{shown}");
        assert!(
            lines[row(&lines, "raised a hand")].contains('▎'),
            "{size:?} {full}: the head's bar"
        );
    }
}

// ---- T-1931 second HOLD: Carbon's B6, B7 and guard note --------------------

/// The decision hand with its detail on a conversation long enough to
/// scroll, the cursor on the hand.
fn scrolling_decision(name: &str, size: (u16, u16)) -> Page {
    let mut b = long_board(name, 0);
    b.ticket_mut(ulid_n(5)).unwrap().open_hands =
        serde_json::from_value(json!([hand_of("decision")])).unwrap();
    let daemon = Daemon::default();
    daemon.texts.borrow_mut().push(("decision".into(), SHIP_DETAIL.into(), String::new(), true));
    set_clock(0);
    let mut p = Page::served(b, size, Profile::TrueColor, daemon);
    p.app.now = now;
    p.frame();
    p
}

/// B6: with `?` up over an open hand, the next key shuts the keys and is
/// spent there (T-1931): `j` and `PgDn` leave the rail on the hand, `u`
/// and `U` send nothing, a digit sends nothing; the hand stays open on its
/// choice and answers as before.
#[test]
fn a_key_after_question_mark_on_an_open_hand_only_shuts_the_keys() {
    let keys = [
        KeyCode::Char('j'),
        KeyCode::PageDown,
        KeyCode::Char('u'),
        KeyCode::Char('U'),
        KeyCode::Char('1'),
    ];
    for full in [false, true] {
        for key in keys {
            let what = format!("full {full} {key:?}");
            let mut p = scrolling_decision(&format!("t1931-b6-{full}-{key:?}"), SMALL);
            assert_eq!(p.app.rail_hand().map(|(r, _)| r.id).as_deref(), Some("decision"), "{what}");
            p.enter();
            if full {
                p.press(KeyCode::Tab);
            }
            settle(&p, now() - T0);
            if !full {
                assert!(p.app.ctx().answer_scrolls, "{what}: the detail scrolls in place");
            }
            p.app.seed_archive_undo(ulid_n(77));
            p.app.force_update_ready();
            p.press(KeyCode::Char('?'));
            assert!(p.app.help, "{what}: the keys");
            p.press(key);
            settle(&p, now() - T0);
            assert!(!p.app.help, "{what}: the keys shut");
            p.untouched();
            assert_eq!(
                p.app.rail_hand().map(|(r, _)| r.id).as_deref(),
                Some("decision"),
                "{what}: the rail"
            );
            assert_eq!(
                p.app.answers.sheet.as_ref().map(|s| s.id.as_str()),
                Some("decision"),
                "{what}: open"
            );
            assert_eq!(p.app.hand_full(), full, "{what}");
            // Neighbour: the next key is the hand's again.
            p.press(KeyCode::Char('1'));
            let sent =
                p.writes().into_iter().find(|w| w["cmd"] == "send_hand_answers").expect("sent");
            assert_eq!(sent["answers"][0]["id"], "decision", "{what}");
        }
    }
}

/// B6: `?` shows the keys on a hand reworded under an open field, the field
/// closed (T-1931): the footer offers `? keys` there. Neighbour: on the
/// live field `?` is still a character (`question_mark_shows_the_keys_…`).
#[test]
fn question_mark_shows_the_keys_on_a_hand_reworded_under_its_field() {
    for full in [true, false] {
        let mut p = page("step", BIG);
        p.enter();
        if full {
            p.press(KeyCode::Tab);
        }
        settle(&p, now() - T0);
        p.press(KeyCode::Down);
        p.press(KeyCode::Enter);
        assert!(
            p.app.answers.sheet.as_ref().is_some_and(|s| s.is_typing()),
            "full {full}: the field"
        );
        let mut h = hand_of("step");
        h["revision"] = json!(2);
        h["reason"] = json!("Try the new held build, then mark it done");
        p.refresh(snapshot(vec![h]));
        let lines = settle(&p, now() - T0);
        assert!(
            lines.last().unwrap().contains("? keys"),
            "full {full}: offered\n{}",
            lines.join("\n")
        );
        p.press(KeyCode::Char('?'));
        assert!(p.app.help, "full {full}: the keys\n{}", p.lines().join("\n"));
        p.press(KeyCode::Esc);
        assert!(!p.app.help && p.app.answers.sheet.is_some(), "full {full}");
    }
}

/// `hand_of(kind)` closed by `closed_by` at revision 2, its first revision
/// on its history, with `responses`.
fn renewed(mut p: Page, kind: &str, closed_by: &str, responses: Value) -> Page {
    let mut old = hand_of(kind);
    old.as_object_mut().unwrap().remove("status");
    let mut closed = hand_of(kind);
    closed["revision"] = json!(2);
    closed["history"] = json!([old]);
    closed["status"] = json!("delivered");
    closed["closed_by"] = json!(closed_by);
    closed["closed_ms"] = json!(1730973900000u64);
    closed["responses"] = responses;
    let mut b = snapshot(Vec::new());
    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(b);
    p.app.poll_hand_texts();
    p.frame();
    p
}

fn response(kind: &str, text: &str, revision: u64, op: u128) -> Value {
    json!({"kind":kind,"text":text,"revision":revision,"operation":uuid_n(op),"position":0,
        "queued_ms":1730973800000u64,"sent_ms":1730973801000u64,
        "recipient":{"session":uuid_n(51),"conversation":"cat-51"}})
}

fn copied_after(p: &mut Page, key: KeyCode) -> Option<String> {
    let before = crate::clipboard::COPIED.with(|c| c.borrow().len());
    p.press(key);
    crate::clipboard::COPIED.with(|c| c.borrow().get(before).cloned())
}

/// B7: `c` copies the answer the view draws (T-1931): on a hand renewed
/// and answered on its second revision, that answer alone, never the
/// first revision's question; of two operations, the last one's.
#[test]
fn c_copies_only_the_answer_the_view_draws() {
    let cases = [
        json!([
            response("clarify", "Is the silk heavier?", 1, 9),
            response("answer", "Ship now, track the hint", 2, 10)
        ]),
        json!([
            response("answer", "Fix the hint, re-stamp first", 2, 9),
            response("answer", "Ship now, track the hint", 2, 10)
        ]),
    ];
    for (i, responses) in cases.into_iter().enumerate() {
        for size in [BIG, SMALL] {
            let mut p = renewed(
                page("decision", size),
                "decision",
                mesimon_core::person_hand::ANSWERED,
                responses.clone(),
            );
            onto_whole_screen(&mut p);
            let lines = whole_screen(&p);
            let shown = lines.join("\n");
            assert!(holds(&lines, "Ship now, track the hint"), "{i} {size:?}\n{shown}");
            assert!(
                !holds(&lines, "Is the silk heavier?") && !holds(&lines, "re-stamp first"),
                "{i} {size:?}\n{shown}"
            );
            assert!(lines.last().unwrap().contains("c copy your answer"), "{i} {size:?}\n{shown}");
            assert_eq!(
                copied_after(&mut p, KeyCode::Char('c')).as_deref(),
                Some("Ship now, track the hint"),
                "{i} {size:?}"
            );
        }
    }
}

/// B7: a renewed hand lowered on its second revision draws no answer, so
/// it offers no `c copy your answer` and `c` copies nothing (T-1931).
#[test]
fn a_hand_lowered_after_its_renewal_offers_no_answer_to_copy() {
    for size in [BIG, SMALL] {
        let responses = json!([response("clarify", "Is the silk heavier?", 1, 9)]);
        let mut p = renewed(page("decision", size), "decision", "local", responses);
        onto_whole_screen(&mut p);
        let lines = whole_screen(&p);
        let shown = lines.join("\n");
        assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.read), "{size:?}\n{shown}");
        assert!(
            !holds(&lines, "Your answer") && !holds(&lines, "Is the silk heavier?"),
            "{size:?}\n{shown}"
        );
        assert!(!lines.last().unwrap().contains("copy"), "{size:?}: {}", lines.last().unwrap());
        assert_eq!(copied_after(&mut p, KeyCode::Char('c')), None, "{size:?}");
    }
}

/// Neighbour of `c_copies_your_answer_on_a_hand_opened_to_read`: with a
/// link picked, `c` copies the link, not the answer.
#[test]
fn c_on_a_hand_opened_to_read_copies_a_picked_link_first() {
    let mut p = answered(page("link", BIG), "link");
    onto_whole_screen(&mut p);
    whole_screen(&p);
    p.app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(
        copied_after(&mut p, KeyCode::Char('c')).as_deref(),
        Some("https://claude.ai/artifact/Pq7sample")
    );
    p.press(KeyCode::Esc);
    assert_eq!(
        copied_after(&mut p, KeyCode::Char('c')).as_deref(),
        Some("Ship now, track the hint")
    );
}

/// Plan frame (d): `^n link` is in the keys of a hand with stops, open or
/// opened to read, and in its footer where the room holds it after the
/// answer's own keys: always on a hand opened to read (T-1931). Neighbour:
/// a hand with none offers no `^n`.
#[test]
fn a_hand_with_stops_offers_ctrl_n_in_its_footer_and_keys() {
    for size in [BIG, SMALL] {
        for kind in ["link", "step"] {
            for read in [true, false] {
                let mut p = page(kind, size);
                if read {
                    p = answered(p, kind);
                }
                onto_whole_screen(&mut p);
                let lines = whole_screen(&p);
                let foot = lines.last().unwrap();
                if read || size == BIG {
                    assert!(foot.contains("^n link"), "{size:?} {kind} read {read}: {foot}");
                }
                p.press(KeyCode::Char('?'));
                let keys = p.lines();
                assert!(
                    keys.iter().any(|l| l.contains("^n") && l.contains("link")),
                    "{size:?} {kind} read {read}: the keys\n{}",
                    keys.join("\n")
                );
            }
        }
        let h = hand(
            "paper",
            "Which paper?",
            json!({"kind":"decision","why":"For the cover.","options":["Matte","Silk"]}),
            1730973600000,
        );
        let mut p = page_of(vec![h], Vec::new(), size);
        onto_whole_screen(&mut p);
        let lines = whole_screen(&p);
        assert!(!lines.last().unwrap().contains("^n"), "{size:?}: {}", lines.last().unwrap());
    }
}

/// Carbon's guard note: a plain hand still to answer, its row undrawn,
/// never opens to read on Enter (T-1931): it goes to the reader, as a hand
/// that cannot open here always has. Neighbour: drawn, it opens on the
/// whole screen to answer.
#[test]
fn an_undrawn_plain_hand_to_answer_never_opens_to_read() {
    for drawn in [false, true] {
        let mut h = hand("plain", "The proofs are on your desk", json!(null), 1730973600000);
        h.as_object_mut().unwrap().remove("ask");
        let mut p = page_of(vec![h], Vec::new(), BIG);
        assert_eq!(p.app.rail_hand().map(|(r, _)| r.id).as_deref(), Some("plain"));
        if !drawn {
            // A key with no frame drawn after it: the hand's row is not
            // known to be on screen until one is.
            p.app.handle_key(KeyCode::F(12), KeyModifiers::NONE).unwrap();
            assert!(!p.app.hand_visible(ulid_n(5)), "undrawn");
            p.app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
        } else {
            onto_whole_screen(&mut p);
        }
        let read = p.app.answers.sheet.as_ref().map(|s| s.read);
        if drawn {
            assert_eq!(read, Some(false), "drawn: open to answer");
            assert!(p.app.hand_full());
        } else {
            assert_ne!(read, Some(true), "undrawn: never to read");
        }
    }
}
