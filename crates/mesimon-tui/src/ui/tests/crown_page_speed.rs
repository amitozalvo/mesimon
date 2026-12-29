//! A long-running crown's page answers a key as fast as a short one's
//! (T-2092): what a keystroke costs there, timed by hand, and the checks
//! that its shortcuts draw what the long way draws.
use super::full_page::on_session;
use super::hand_open::{now, set_clock};
use super::phase2_answers::*;
use super::*;
use mesimon_core::crownact::{words_key, CrownAct, WOKE_CROWN};
use std::rc::Rc;
use std::time::{Duration, Instant};

const SIZE: (u16, u16) = (200, 55);

/// How long a crown has run: its messages, closed hands and acts.
#[derive(Clone, Copy)]
pub(super) struct Scale {
    messages: usize,
    closed: usize,
    acts: usize,
}

/// The larger real boards of 2026-12-26: 256 closed hands on one crown
/// ticket, 7,000 acts in the two logs.
pub(super) const REAL: Scale = Scale { messages: 3_400, closed: 256, acts: 6_000 };

const STEP_MS: u64 = 60_000;

fn wake_words(i: usize) -> String {
    format!("Wake {i}: worker {} delivered its branch and waits for a review.", i % 40)
}

fn reply(i: usize) -> String {
    format!(
        "Round {i}. The worker's branch holds **three commits**, and `cargo ut` passed on each.\n\n\
         - the first moves the reader off the draw thread, as the ticket asked\n\
         - the second keeps the old rows until the new ones land, so nothing blinks while they do\n\
         - the third is its test, red without the fix\n\n\
         I read the diff against the brief and found nothing it left out. The next one on the list is \
         the retry in the uploader, which two people reported last week, so its worker starts now.\n\n\
         Nothing here needs you."
    )
}

/// Why a crown's hand is up, as crowns write it: long, and full of links.
/// The page read it all again for each of them on every step (T-2153).
fn why(i: usize) -> String {
    format!(
        "The gate is green at round {i}. Waiting costs a day, and T-1 and T-2 wait behind it.\n\n\
         - https://example.com/checks/{i} is the run, https://example.com/diff/{i} its diff\n\
         - `cargo ut` passed on each commit, and `git diff --check` found nothing\n\
         - T-3 asked for the retry; https://example.com/notes/{i} says why it moved here\n\n\
         The second reader found one thing left open: the old rows stay up until the new ones land, \
         so a slow disk shows a page a moment old. I would ship it as it is, for the page says so \
         itself, and the fix is a day on its own. Read https://example.com/review/{i} before you \
         say wait. Nothing else on the board is held by this one."
    )
}

fn act(i: usize, at_ms: u64, act: &str, ticket: ulid::Ulid, words: Option<u64>) -> CrownAct {
    CrownAct {
        at_ms,
        crown: ulid_n(5),
        ticket,
        act: act.into(),
        detail: if act == WOKE_CROWN { format!("worker {i} delivered") } else { "REVIEW".into() },
        previous_title: None,
        words,
        cause: None,
        msg: None,
        why: String::new(),
    }
}

fn start_of(s: Scale) -> u64 {
    T1 - STEP_MS * s.messages as u64
}

/// The board, its crown's transcript and its acts.
fn crown(name: &str, s: Scale) -> (Board, Vec<CrownAct>, std::path::PathBuf) {
    let start = start_of(s);
    let at = |i: usize| start + STEP_MS * i as u64;
    let mut lines = String::new();
    let mut acts = Vec::new();
    let every = (s.messages / s.closed.max(1)).max(2);
    let mut closed = Vec::new();
    for i in 0..s.messages {
        let line = if i % 4 == 0 {
            let words = wake_words(i);
            acts.push(act(i, at(i) - 500, WOKE_CROWN, ulid_n(5), Some(words_key(&words))));
            agy_prompt(i, at(i), &words)
        } else {
            json!({"step_index":i,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
                "created_at":iso(at(i)),"content":reply(i)})
        };
        lines += &format!("{line}\n");
        if i % every == 1 && closed.len() < s.closed {
            let mut h = hand(
                &format!("old-{i}"),
                &format!("Ship round {i} now, or wait for the review?"),
                json!({"kind":"decision","why":why(i),"url":format!("https://example.com/round/{i}"),
                    "options":["Ship now","Wait"],"recommend":"Ship now"}),
                at(i) + 1_000,
            );
            h["status"] = json!("answered");
            h["closed_by"] = json!("answered");
            h["closed_ms"] = json!(at(i) + 30_000);
            closed.push(h);
        }
    }
    let rest = s.acts.saturating_sub(acts.len());
    let span = STEP_MS * s.messages as u64;
    for i in 0..rest {
        let ms = start + 2_000 + span * i as u64 / rest as u64;
        acts.push(act(i, ms, "moved", ulid_n(1 + (i % 4) as u128), None));
    }
    acts.sort_by_key(|a| a.at_ms);
    let path = write_transcript(&format!("t2092-{name}"), &lines);
    let mut b = snapshot(vec![paper(), run(), question()]);
    b.crown = Some(ulid_n(5));
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    t.closed_hands = serde_json::from_value(json!(closed)).unwrap();
    for (i, h) in t.open_hands.iter_mut().enumerate() {
        h.at_ms = at(s.messages - 60 + 20 * i) + 1_000;
    }
    let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path = Some(path.to_str().unwrap().into());
    rec.state = SessionState::Idle { stop_reason: StopReason::EndTurn };
    (b, acts, path)
}

/// The crown's page with all of it held, the cursor on its session.
fn page(name: &str, s: Scale) -> (Page, Vec<CrownAct>, std::path::PathBuf) {
    page_at(name, s, SIZE)
}

pub(super) fn page_at(
    name: &str,
    s: Scale,
    size: (u16, u16),
) -> (Page, Vec<CrownAct>, std::path::PathBuf) {
    set_clock(0);
    // No minute turns under a test: every message is made again at one.
    crate::ui::ticket::WALL_MS.set(Some(mesimon_core::clock::now_ms()));
    let (board, acts, path) = crown(name, s);
    let mut unread = board.clone();
    unread.sessions.iter_mut().for_each(|s| s.transcript_path = None);
    let mut p = Page::new(unread, size);
    p.app.now = now;
    p.app.page_ahead = Duration::ZERO;
    p.app.crown_acts.set(acts.clone());
    p.refresh(board);
    all_read(&mut p);
    on_session(&mut p);
    (p, acts, path)
}

fn all_read(p: &mut Page) {
    let since = Instant::now();
    while !p.app.page_transcripts.get(&uuid_n(51)).is_some_and(|t| t.all_held()) {
        assert!(since.elapsed() < Duration::from_secs(60), "all of it is read");
        p.app.poll_page_transcript();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Times keys as the board's loop spends them: the key, the page's read
/// before its frame, the frame through the board's own terminal writer.
struct Timed {
    terminal: Terminal<crate::quiet::Quiet<std::io::Sink>>,
}

impl Timed {
    fn new() -> Self {
        let viewport = ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, SIZE.0, SIZE.1));
        let options = ratatui::TerminalOptions { viewport };
        let writer = crate::quiet::Quiet::new(std::io::sink());
        Timed { terminal: Terminal::with_options(writer, options).unwrap() }
    }

    fn frame(&mut self, app: &App) {
        crate::quiet::draw(&mut self.terminal, |f| super::super::super::draw(f, app)).unwrap();
    }

    /// `n` rounds of `key`, `before` each unmeasured: the median and the
    /// worst, and the median of each part.
    fn keys(
        &mut self,
        what: &str,
        p: &mut Page,
        n: usize,
        mut before: impl FnMut(&mut Page, usize),
        key: impl Fn(usize) -> (KeyCode, KeyModifiers),
    ) {
        let mut took: [Vec<Duration>; 4] = Default::default();
        for i in 0..n {
            before(p, i);
            let (code, mods) = key(i);
            let from = Instant::now();
            p.app.handle_key(code, mods).unwrap();
            let pressed = Instant::now();
            p.app.poll_page_transcript();
            let polled = Instant::now();
            self.frame(&p.app);
            let drawn = Instant::now();
            took[0].push(drawn - from);
            took[1].push(pressed - from);
            took[2].push(polled - pressed);
            took[3].push(drawn - polled);
        }
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let [all, key, poll, frame] = took.map(|mut t| {
            t.sort();
            (ms(t[t.len() / 2]), ms(t[t.len() - 1]))
        });
        eprintln!(
            "{what:<44} {:>7.1} ms (worst {:>7.1}) = key {:>6.1} + poll {:>6.1} + frame {:>6.1}",
            all.0, all.1, key.0, poll.0, frame.0
        );
    }
}

fn running(p: &mut Page, on: bool) {
    let rec = p.app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.state = if on {
        SessionState::Running
    } else {
        SessionState::Idle { stop_reason: StopReason::EndTurn }
    };
    rec.state_changed_at = Some(T1 - 1);
}

/// Appends one record to the transcript and waits until it is read, but not
/// landed: the page's next poll lands it.
fn say(path: &std::path::Path, step: usize) {
    use std::io::Write;
    let line = json!({"step_index":step,"source":"MODEL","type":"PLANNER_RESPONSE",
        "status":"DONE","created_at":iso(T1 + 10_000 + step as u64),"content":reply(step)});
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{line}").unwrap();
}

/// The crown calls a tool after what it last said.
fn calls(path: &std::path::Path, step: usize) {
    use std::io::Write;
    let line = json!({"step_index":step,"source":"MODEL","type":"PLANNER_RESPONSE",
        "status":"DONE","created_at":iso(T1 + 10_000 + step as u64),
        "tool_calls":[{"name":"read_file","args":{"Path":"/repo/a.rs"}}]});
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{line}").unwrap();
}

/// The crown thinks: a thought after its last words, its turn running.
fn thinks(p: &mut Page, path: &std::path::Path) {
    use std::io::Write;
    let line = json!({"step_index":900_000,"source":"MODEL","type":"PLANNER_RESPONSE",
        "status":"DONE","created_at":iso(T1 + 5_000),"thinking":"Weighing the two briefs."});
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{line}").unwrap();
    running(p, true);
    let since = Instant::now();
    while p.app.page_transcripts[&uuid_n(51)].thinking().is_none() {
        assert!(since.elapsed() < Duration::from_secs(10), "it lands");
        p.app.poll_page_transcript();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// What a key costs on a crown's page, in the build under test:
/// `cargo test -p mesimon-tui --lib time_a_crown_page -- --ignored --nocapture`.
/// `MESIMON_CROWN_TRANSCRIPT=<jsonl>` times an Agy or a Claude transcript of
/// yours in the made one's place; only its counts are printed.
#[test]
#[ignore = "a timing harness, run by hand"]
fn time_a_crown_page() {
    let (mut p, mut acts, path) = page("time", REAL);
    if let Ok(real) = std::env::var("MESIMON_CROWN_TRANSCRIPT") {
        let mut b = (*p.app.board).clone();
        let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
        if std::env::var("MESIMON_CROWN_KIND").as_deref() != Ok("agy") {
            rec.kind = SessionKind::Claude;
        }
        rec.transcript_path = Some(real);
        p.refresh(b);
        let mut held = (0, Instant::now());
        while held.1.elapsed() < Duration::from_secs(3) {
            p.app.poll_page_transcript();
            let n = p.app.page_transcripts.values().map(|t| t.messages().len()).sum();
            if n != held.0 {
                held = (n, Instant::now());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    p.app.page_ahead = Duration::from_secs(60);
    let mut t = Timed::new();
    let from = Instant::now();
    t.frame(&p.app);
    let first = from.elapsed();
    t.frame(&p.app);
    let rows = p.app.page_composed.borrow().values().map(|c| c.rows.len()).sum::<usize>();
    let said = p.app.page_transcripts.values().map(|t| t.messages().len()).sum::<usize>();
    eprintln!(
        "{said} messages, {rows} rows, {} closed hands, {} acts; first frame {first:?}",
        REAL.closed, REAL.acts
    );
    let none = KeyModifiers::NONE;
    let letter = |i: usize| (KeyCode::Char((b'a' + (i % 26) as u8) as char), none);
    let nothing = |_: &mut Page, _: usize| {};
    let real = std::env::var("MESIMON_CROWN_TRANSCRIPT").is_ok();

    t.keys("rail step, session and hands", &mut p, 24, nothing, |i| {
        (if i % 6 < 3 { KeyCode::Up } else { KeyCode::Down }, none)
    });
    on_session(&mut p);
    t.keys("link step", &mut p, 16, nothing, |_| (KeyCode::Char('p'), KeyModifiers::CONTROL));
    p.app.page_link.replace(None);

    p.app.handle_key(KeyCode::Enter, KeyModifiers::ALT).unwrap();
    assert!(matches!(p.app.mode, crate::app::Mode::Input { .. }), "the composer is open");
    t.frame(&p.app);
    t.keys("composer key, idle", &mut p, 24, nothing, letter);
    let mut n = acts.len();
    let end = acts.last().unwrap().at_ms;
    t.keys(
        "composer key, an act landing before each",
        &mut p,
        8,
        |p, _| {
            n += 1;
            acts.push(act(n, end + n as u64, "moved", ulid_n(1), None));
            p.app.crown_acts.set(acts.clone());
        },
        letter,
    );
    if !real {
        thinks(&mut p, &path);
        t.frame(&p.app);
        t.keys("composer key, crown thinking", &mut p, 24, nothing, letter);
    }
    p.app.mode = crate::app::Mode::Normal;
    for thinking in [false, true] {
        if thinking && real {
            break;
        }
        running(&mut p, thinking);
        select_hand_from_top(&mut p.app, 0);
        p.frame();
        p.press(KeyCode::Enter);
        p.press(KeyCode::Char('n'));
        t.frame(&p.app);
        let what = if thinking { "hand note key, crown thinking" } else { "hand note key, idle" };
        t.keys(what, &mut p, 24, nothing, letter);
        let typed = p.app.answers.sheet.as_ref().and_then(|s| s.note_edit.as_ref());
        assert!(typed.is_some_and(|n| n.as_str().len() >= 24), "typed in the note");
        p.press(KeyCode::Esc);
        p.press(KeyCode::Esc);
        p.app.answers.sheet = None;
    }
    if !real {
        on_session(&mut p);
        p.app.handle_key(KeyCode::Enter, KeyModifiers::ALT).unwrap();
        t.keys(
            "composer key, the crown's words landing",
            &mut p,
            8,
            |p, i| {
                say(&path, 910_000 + i);
                p.app.page_transcripts.get_mut(&uuid_n(51)).unwrap().read_now();
            },
            letter,
        );
    }
}

/// A crown short enough to walk in a test, long enough to scroll.
pub(super) const SHORT: Scale = Scale { messages: 80, closed: 9, acts: 120 };

/// Everything the page's document is: its rows as drawn, its links, the
/// ticket keys its rows name and where its messages and hands start.
fn document(app: &App) -> impl PartialEq + std::fmt::Debug {
    use crate::doc_rows::DocRows;
    let composed = app.page_composed.borrow();
    let c = &composed[&uuid_n(51)];
    let doc = &c.doc;
    let keys: Vec<_> = doc.row_table.iter().map(|t| doc.tables.get(*t as usize).cloned()).collect();
    assert_eq!(keys.len(), c.rows.len());
    let links: Vec<_> = doc.links.iter().map(|l| format!("{l:?}")).collect();
    (c.rows.part(0..c.rows.len()), links, keys, c.starts.clone(), c.heads.clone())
}

/// A frame, and a page turn, which slides on the wall clock, over at once.
fn land(p: &Page) {
    p.frame();
    while let Some(g) = p.app.preview.glide.get() {
        let at = Instant::now() - crate::app::GLIDE;
        p.app.preview.glide.set(Some(crate::app::Glide { at, ..g }));
        p.frame();
    }
}

/// The page as it is, and as it is laid out with nothing kept of the last
/// layout, cell for cell.
fn reads_as_laid_anew(p: &Page, step: &str) {
    land(p);
    let stood = || p.app.mascot.borrow().as_ref().map(|m| m.rect);
    let (mut kept, held, there) = (p.frame(), document(&p.app), stood());
    for c in p.app.page_composed.borrow_mut().values_mut() {
        (c.stamp, c.epoch, c.pieces) = (0, None, Rc::default());
    }
    let mut anew = p.frame();
    assert!(held == document(&p.app), "{step}: the document");
    // The mascot acts out what a thread of its own last read of the agent,
    // on a clock of its own: not the conversation's to keep still.
    for at in [there, stood()].into_iter().flatten().flat_map(|r| r.positions()) {
        kept[at].reset();
        anew[at].reset();
    }
    assert!(kept == anew, "{step}:\n{:#?}\n{:#?}", lines_of(&kept), lines_of(&anew));
}

/// Whatever is pressed, typed, said, done by the crown or changed on the
/// board, a page that keeps what did not move reads as one laid out anew.
#[test]
fn a_page_that_keeps_its_messages_reads_as_one_laid_out_anew() {
    use KeyCode::{Char, Down, End, Enter, Esc, PageUp, Tab, Up};
    let (mut p, mut acts, path) = page("anew", SHORT);
    p.app.page_ahead = Duration::from_secs(60);
    reads_as_laid_anew(&p, "opened");
    let walk = [Up, Up, Up, Down, PageUp, PageUp, Down, Down, End, Tab, PageUp, Up, Tab];
    for (i, key) in walk.into_iter().enumerate() {
        p.press(key);
        reads_as_laid_anew(&p, &format!("step {i} {key:?}"));
    }
    on_session(&mut p);
    for i in 0..6 {
        p.key(Char(if i < 4 { 'p' } else { 'n' }), KeyModifiers::CONTROL);
        reads_as_laid_anew(&p, &format!("link {i}"));
    }
    // An act of the crown's now, and one dated far up the conversation.
    let end = acts.last().unwrap().at_ms;
    for (i, at) in [end + 1, start_of(SHORT) + STEP_MS * 31].into_iter().enumerate() {
        acts.push(act(900 + i, at, "moved", ulid_n(1), None));
        p.app.crown_acts.set(acts.clone());
        assert!(p.app.poll_page_transcript(), "the act landed");
        reads_as_laid_anew(&p, &format!("act {i}"));
    }
    for i in 0..3 {
        say(&path, 800 + i);
        p.app.page_transcripts.get_mut(&uuid_n(51)).unwrap().read_now();
        assert!(p.app.poll_page_transcript(), "the words landed");
        reads_as_laid_anew(&p, &format!("words {i}"));
        // Its calls count on the words above them, in place: the first
        // names its tool there, the next only counts.
        for call in 0..2 {
            calls(&path, 850 + i);
            p.app.page_transcripts.get_mut(&uuid_n(51)).unwrap().read_now();
            assert!(p.app.poll_page_transcript(), "the call landed");
            reads_as_laid_anew(&p, &format!("call {call} after words {i}"));
        }
    }
    // A hand opened and typed in, at rest and over the thinking block.
    for thinking in [false, true] {
        if thinking {
            thinks(&mut p, &path);
        }
        select_hand_from_top(&mut p.app, 1);
        for key in [Enter, Char('n'), Char('a'), Char(' '), Char('b'), Esc, Down] {
            p.press(key);
            reads_as_laid_anew(&p, &format!("in the hand, {key:?}, thinking {thinking}"));
        }
        while p.app.answers.sheet.is_some() {
            p.press(Esc);
            reads_as_laid_anew(&p, &format!("folding, thinking {thinking}"));
        }
        let block = p.app.page_arrive.borrow().drawn_block.is_some();
        assert_eq!(block, thinking, "the thinking block is laid on");
    }
}

/// A hand changed on the board changes on the page with the snapshot that
/// says so, whatever the page kept: reworded, answered elsewhere, closed.
#[test]
fn a_hand_changed_on_the_board_changes_on_the_page() {
    let (mut p, ..) = page("board", SHORT);
    select_hand_from_top(&mut p.app, 0);
    p.frame();
    let hands = |b: &mut Board| std::mem::take(&mut b.ticket_mut(ulid_n(5)).unwrap().open_hands);
    let mut b = (*p.app.board).clone();
    let mut open = hands(&mut b);
    open[0].reason = "Which paper for the inside pages?".into();
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    t.open_hands = open;
    p.refresh(b.clone());
    assert!(p.text().contains("Which paper for the inside pages?"), "{}", p.text());
    reads_as_laid_anew(&p, "reworded");
    let mut open = hands(&mut b);
    let mut closed = serde_json::to_value(open.remove(0)).unwrap();
    closed["closed_by"] = json!("local");
    closed["closed_ms"] = json!(T1);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    t.open_hands = open;
    t.closed_hands.push(serde_json::from_value(closed).unwrap());
    p.refresh(b);
    p.frame();
    let composed = p.app.page_composed.borrow();
    let c = &composed[&uuid_n(51)];
    let words = |l: &ratatui::text::Line| l.spans.iter().map(|s| s.content.as_ref()).collect();
    let all: Vec<String> = c.rows.lines(0..c.rows.len()).map(words).collect();
    let head = all.iter().position(|l| l.contains("Which paper for the inside")).unwrap() - 1;
    assert!(all[head].contains("lowered by you"), "{}", all[head]);
    drop(composed);
    reads_as_laid_anew(&p, "closed");
}

/// The messages of the last layout made for it, not kept from the one
/// before; `None` where the layout itself was kept.
fn made(p: &Page, before: &Laid) -> Option<usize> {
    let composed = p.app.page_composed.borrow();
    let c = &composed[&uuid_n(51)];
    if Rc::ptr_eq(&c.rows, &before.0) {
        return None;
    }
    let had: std::collections::HashSet<_> = before.1.iter().map(Rc::as_ptr).collect();
    Some(c.pieces.iter().filter(|piece| !had.contains(&Rc::as_ptr(piece))).count())
}

type Laid = (Rc<crate::doc_rows::Rows>, Rc<Vec<Rc<crate::app::Piece>>>);

fn laid(p: &Page) -> Laid {
    let composed = p.app.page_composed.borrow();
    let c = &composed[&uuid_n(51)];
    (Rc::clone(&c.rows), Rc::clone(&c.pieces))
}

/// A key costs the messages it changes, not the conversation: none while
/// words are typed, in the composer or in a hand; the hands and the message
/// of the picked link on a step; those and the new one when one lands.
#[test]
fn a_key_lays_out_the_messages_it_changes_and_no_more() {
    let (mut p, mut acts, path) = page("made", SHORT);
    p.app.page_ahead = Duration::from_secs(60);
    p.frame();
    let all = laid(&p).1.len();
    assert!(all > 150, "{all} messages");

    let before = laid(&p);
    p.press(KeyCode::Up);
    p.frame();
    let step = made(&p, &before).expect("the hand's page is another");
    assert!((1..=2).contains(&step), "{step} of {all} on a step");

    p.press(KeyCode::Enter);
    p.press(KeyCode::Char('n'));
    p.frame();
    let before = laid(&p);
    p.typed("a longer note");
    p.frame();
    assert_eq!(made(&p, &before), None, "typing in a hand");
    while p.app.answers.sheet.is_some() {
        p.press(KeyCode::Esc);
    }
    on_session(&mut p);
    p.app.handle_key(KeyCode::Enter, KeyModifiers::ALT).unwrap();
    p.frame();
    let before = laid(&p);
    p.typed("on its way");
    p.frame();
    assert_eq!(made(&p, &before), None, "typing in the composer");

    let end = acts.last().unwrap().at_ms;
    acts.push(act(900, end + 1, "moved", ulid_n(1), None));
    p.app.crown_acts.set(acts);
    p.typed("!");
    p.frame();
    let act = made(&p, &before).expect("the act is a message");
    assert!((1..=2).contains(&act), "{act} of {all} for an act");

    let before = laid(&p);
    say(&path, 800);
    p.app.page_transcripts.get_mut(&uuid_n(51)).unwrap().read_now();
    p.typed("!");
    p.frame();
    let words = made(&p, &before).expect("the words are a message");
    assert!((1..=2).contains(&words), "{words} of {all} for the crown's words");
}

/// Which messages of the last layout were made for it, as `made` counts
/// them: the raised hands, and the rest.
fn made_of(p: &Page, before: &Laid) -> (usize, usize) {
    let had: std::collections::HashSet<_> = before.1.iter().map(Rc::as_ptr).collect();
    let now = laid(p).1;
    let messages = p.app.page_transcripts[&uuid_n(51)].messages();
    assert_eq!(now.len(), messages.len());
    let new = now.iter().zip(messages).filter(|(piece, _)| !had.contains(&Rc::as_ptr(piece)));
    let (hands, rest): (Vec<_>, Vec<_>) = new.partition(|(_, m)| m.hand.is_some());
    (hands.len(), rest.len())
}

/// The open hands' ids, in the order the rail has them.
fn open_ids(p: &Page) -> Vec<String> {
    p.app.visit_hands(ulid_n(5)).into_iter().map(|h| h.id).collect()
}

/// A step to each open hand, from the first to the last and back.
fn walk_hands(p: &mut Page, mut each: impl FnMut(&mut Page, usize)) {
    let last = open_ids(p).len() - 1;
    for i in 0..2 * last {
        p.press(if i < last { KeyCode::Down } else { KeyCode::Up });
        each(p, i);
    }
}

/// `tab`, and its slide over.
pub(super) fn turn_full(p: &mut Page) {
    p.press(KeyCode::Tab);
    p.frame();
    set_clock(now() - super::hand_open::T0 + 1_000);
    p.frame();
}

/// The page at rest until no message waits for its width.
fn lay_the_rest(p: &mut Page) {
    super::full_page::rest(p);
    super::full_page::rest(p);
    assert_eq!(waiting(p), 0);
}

fn waiting(p: &Page) -> usize {
    p.app.page_composed.borrow()[&uuid_n(51)].loose.len()
}

/// A step from hand to hand makes the hand left and the hand reached, and
/// no other, however many the conversation holds (T-2153): beside the rail,
/// full screen, and full screen while most messages wait for the new width.
#[test]
fn a_step_between_hands_makes_those_two_and_no_more() {
    let (mut p, ..) = page("two-hands", SHORT);
    let hands = p.app.page_transcripts[&uuid_n(51)].messages().iter().filter(|m| m.hand.is_some());
    assert_eq!(hands.count(), SHORT.closed + 3);
    let step_costs = |p: &mut Page, what: &str| {
        select_hand_from_top(&mut p.app, 0);
        p.frame();
        // Once over them all first: what a step brings near is laid once.
        walk_hands(p, |p, _| land(p));
        let (mut before, mut most) = (laid(p), 0);
        walk_hands(p, |p, i| {
            land(p);
            let (hands, rest) = made_of(p, &before);
            assert!(hands <= 2, "{what}, step {i}: {hands} hands made");
            assert_eq!(rest, 0, "{what}, step {i}: no other message");
            (before, most) = (laid(p), most.max(hands));
        });
        assert!(most > 0, "{what}: the steps changed hands");
    };
    p.app.page_ahead = Duration::from_secs(60);
    step_costs(&mut p, "beside the rail");
    p.app.page_ahead = Duration::ZERO;
    turn_full(&mut p);
    assert!(p.app.page_full());
    assert!(waiting(&p) > 20, "{} wait for the width", waiting(&p));
    step_costs(&mut p, "just widened");
    assert!(waiting(&p) > 0, "still waiting");
    p.app.page_ahead = Duration::from_secs(60);
    lay_the_rest(&mut p);
    step_costs(&mut p, "full screen");
}

/// Where a hand has its links is held with them; its fold says which of
/// them a walk stops at (T-2153).
#[test]
fn a_hands_links_are_placed_once_for_every_fold() {
    let (p, ..) = page("stops", SHORT);
    p.frame();
    let cache = p.app.page_messages.borrow();
    let t = &p.app.page_transcripts[&uuid_n(51)];
    let closed = t.messages().iter().filter(|m| m.hand.is_some_and(|r| !r.up()));
    let mut seen = 0;
    for m in closed {
        let e = &cache[&(uuid_n(51), m.key)];
        assert!(e.links.len() >= 8, "its why is read for links: {}", e.links.len());
        assert_eq!(e.places.len(), e.links.len());
        let stops = |fold| e.places.iter().filter(|at| at.is_page_stop(fold)).count();
        assert_eq!(stops(crate::ui::Fold::Reason), 0, "all of them folded away");
        assert_eq!(stops(crate::ui::Fold::Words), e.links.len(), "all of them on the page");
        seen += 1;
    }
    assert_eq!(seen, SHORT.closed);
}

fn answered_with(h: &mut serde_json::Value, text: &str, note: Option<&str>, sent_ms: u64) {
    h["responses"] = json!([{"kind":"answer","text":text,"note":note,"revision":h["revision"],
        "operation":uuid_n(9),"position":0,"queued_ms":sent_ms - 500,"sent_ms":sent_ms}]);
}

/// A crown whose hands are in every state the page draws: open and typed,
/// of words alone, with the agent, a setup proposal, answered with a note,
/// lowered, withdrawn, renewed, and raised by an agent no longer here.
pub(super) fn every_state(name: &str, size: (u16, u16)) -> Page {
    let (mut p, ..) = page_at(name, SHORT, size);
    p.app.page_ahead = Duration::from_secs(60);
    let mut b = (*p.app.board).clone();
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let mut closed = serde_json::to_value(&t.closed_hands).unwrap();
    for (i, h) in closed.as_array_mut().unwrap().iter_mut().enumerate() {
        let at = h["at_ms"].as_u64().unwrap();
        match i % 5 {
            0 => answered_with(h, "Ship now", Some("After lunch, see T-2."), at + 20_000),
            1 => h["closed_by"] = json!("local"),
            2 => {
                h["closed_by"] = json!("withdrawn");
                h["status"] = json!("withdrawn");
                h["by"] = json!(format!("agent:{}", uuid_n(999)));
            }
            3 => {
                let mut old = h.clone();
                for gone in ["closed_by", "closed_ms", "status"] {
                    old.as_object_mut().unwrap().remove(gone);
                }
                answered_with(h, "Which gate?", None, at + 15_000);
                h["responses"][0]["kind"] = json!("clarify");
                h["history"] = json!([old]);
                h["at_ms"] = json!(at + 18_000);
                h["revision"] = json!(2);
            }
            _ => {}
        }
    }
    t.closed_hands = serde_json::from_value(closed).unwrap();
    let mut open = serde_json::to_value(&t.open_hands).unwrap();
    let open = open.as_array_mut().unwrap();
    let last = open.last().unwrap()["at_ms"].as_u64().unwrap();
    let mut more = [step(), legacy(), recovering("delivered"), notice()];
    let change = json!({"kind":"change","why":"The board has no lane for T-3's second read."});
    more[1]["id"] = json!("words");
    more[2]["id"] = json!("with-agent");
    let change = hand("change", "Add a QA column?", change, 0);
    for (i, mut h) in more.into_iter().chain([change]).enumerate() {
        h["at_ms"] = json!(last + 60_000 * (i as u64 + 1));
        open.push(h);
    }
    t.open_hands = serde_json::from_value(json!(open)).unwrap();
    p.refresh(b);
    p.app.poll_page_transcript();
    select_hand_from_top(&mut p.app, 0);
    p.frame();
    let all = words_of(&p);
    for state in [
        "Your answer",
        "Note: After lunch",
        "Your question for",
        "lowered by you",
        "an agent raised a hand",
        "latest ask",
        "renewed",
        "Nothing changes until you approve it.",
    ] {
        assert!(all.contains(state), "the page draws {state:?}:\n{all}");
    }
    p
}

/// The whole document's words.
fn words_of(p: &Page) -> String {
    let composed = p.app.page_composed.borrow();
    let rows = &composed[&uuid_n(51)].rows;
    let line = |l: &ratatui::text::Line| {
        l.spans.iter().map(|s| s.content.as_ref()).collect::<String>() + "\n"
    };
    rows.lines(0..rows.len()).map(line).collect()
}

/// A change to the ticket's hand `id` on the board, open or closed, landed.
fn hand_change(p: &mut Page, id: &str, change: impl FnOnce(&mut serde_json::Value)) {
    let mut b = (*p.app.board).clone();
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let mut hands = [json!(t.open_hands), json!(t.closed_hands)];
    let lists = hands.iter_mut().flat_map(|l| l.as_array_mut().unwrap());
    change({ lists }.find(|h| h["id"] == id).expect("the fixture's hand"));
    let [open, closed] = hands;
    t.open_hands = serde_json::from_value(open).unwrap();
    t.closed_hands = serde_json::from_value(closed).unwrap();
    p.refresh(b);
    p.app.poll_page_transcript();
}

/// Every hand state walked, picked, opened and folded at `size`: a hand
/// kept from the last layout reads, cell for cell and row for row, as one
/// laid out anew, whichever hand the person is on (T-2153).
fn kept_hands_read_as_laid_anew(name: &str, size: (u16, u16), full: bool) {
    use KeyCode::{Char, Enter, Esc};
    let mut p = every_state(name, size);
    let walked = |p: &mut Page, what: &str| {
        select_hand_from_top(&mut p.app, 0);
        p.frame();
        walk_hands(p, |p, i| reads_as_laid_anew(p, &format!("{what}, step {i}")));
        // And kept over a whole walk, not from one step to the next alone.
        walk_hands(p, |p, _| land(p));
        reads_as_laid_anew(p, &format!("{what}, walked"));
    };
    if full {
        p.app.page_ahead = Duration::ZERO;
        turn_full(&mut p);
        assert!(waiting(&p) > 20, "{} wait for the width", waiting(&p));
        reads_as_laid_anew(&p, "just widened");
        walked(&mut p, "just widened");
        p.app.page_ahead = Duration::from_secs(60);
        lay_the_rest(&mut p);
        reads_as_laid_anew(&p, "the new width laid");
    }
    walked(&mut p, "at rest");
    // A link picked in a hand, stepped through and left for another.
    for i in 0..6 {
        p.key(Char('p'), KeyModifiers::CONTROL);
        reads_as_laid_anew(&p, &format!("link {i}"));
        if i % 2 == 1 {
            p.press(KeyCode::Up);
            reads_as_laid_anew(&p, &format!("away from link {i}"));
        }
    }
    // A hand opened, and folded, no link picked in it.
    p.app.page_link.replace(None);
    select_hand_from_top(&mut p.app, 0);
    p.frame();
    for key in [Enter, KeyCode::Down, Esc] {
        p.press(key);
        reads_as_laid_anew(&p, &format!("{key:?} in the hand"));
    }
    while p.app.answers.sheet.is_some() {
        p.press(Esc);
    }
    if full {
        turn_full(&mut p);
        assert!(!p.app.page_full());
        reads_as_laid_anew(&p, "beside the rail again");
        walked(&mut p, "beside the rail again");
    }
}

#[test]
fn a_kept_hand_reads_as_one_laid_out_anew() {
    kept_hands_read_as_laid_anew("states", SIZE, false);
}

#[test]
fn a_kept_hand_reads_as_one_laid_out_anew_full_screen() {
    kept_hands_read_as_laid_anew("states-full", SIZE, true);
}

#[test]
fn a_kept_hand_reads_as_one_laid_out_anew_on_the_smallest_split_page() {
    kept_hands_read_as_laid_anew("states-narrow", super::hand_open::SPLIT, true);
}

/// Whatever the board changes of a hand the person is not on shows at once,
/// one thing at a time, though the page keeps that hand from step to step
/// (T-2153).
#[test]
fn a_kept_hand_follows_the_board() {
    let mut p = every_state("follows", SIZE);
    // On a hand that nothing below changes, the others kept.
    let on = |p: &mut Page| {
        select_open_hand(&mut p.app, "words");
        p.frame();
        p.frame();
    };
    // An answer's words alone lay nothing out again: the next step does,
    // here to the hand above, which nothing below changes either.
    let shows = |p: &mut Page, what: &str, has: &str, had: &str| {
        for key in [KeyCode::Up, KeyCode::Down] {
            p.press(key);
            p.frame();
        }
        let all = words_of(p);
        assert!(all.contains(has), "{what}: {has:?} in\n{all}");
        assert!(!all.contains(had), "{what}: {had:?} gone from\n{all}");
        reads_as_laid_anew(p, what);
    };
    on(&mut p);
    let (here, there) = ("Nothing changes until you approve it.", "Proposed on another computer");
    shows(&mut p, "proposed here", here, there);
    p.app.proposals.elsewhere.insert("change".into());
    shows(&mut p, "proposed elsewhere", there, here);

    let mut say = |id: &str, field: &str, now: &str, has: &str, had: &str| {
        hand_change(&mut p, id, |h| h["responses"][0][field] = json!(now));
        shows(&mut p, &format!("{id}'s {field}"), has, had);
    };
    say("with-agent", "text", "Uncoated", "Uncoated", SILK);
    say("with-agent", "note", "Ink is wet", "Note: Ink is wet", "Note: Heavier");
    let (report, seen) = ("Your report", "You acknowledged it");
    say("with-agent", "kind", "done", report, seen);
    say("with-agent", "kind", "acknowledge", seen, report);

    // Who closed it, and nothing else of it.
    let closed = p.app.board.ticket(ulid_n(5)).unwrap().closed_hands.iter();
    let lowered: Vec<_> =
        closed.filter(|c| c.closed_by == "local").map(|c| c.hand.id.clone()).collect();
    shows(&mut p, "lowered", "lowered by you", "from your phone");
    for id in lowered {
        hand_change(&mut p, &id, |h| h["closed_by"] = json!("device:1"));
    }
    shows(&mut p, "lowered elsewhere", "lowered from your phone", "lowered by you");

    // With its agent its ink is faded; its agent gone, it is the person's
    // again, the same words under it.
    let ink = |p: &Page| {
        p.frame();
        let composed = p.app.page_composed.borrow();
        let c = &composed[&uuid_n(51)];
        let (_, run) = c.heads.iter().find(|(id, _)| id == "with-agent").unwrap();
        let head = c.rows.lines(run.start..run.start + 1).next().unwrap().clone();
        head.spans.iter().find(|s| s.content.contains("raised a hand")).unwrap().style
    };
    let faded = ink(&p);
    hand_change(&mut p, "with-agent", |h| h["status"] = json!("asker_unavailable"));
    assert_ne!(ink(&p), faded, "the person's again");
    reads_as_laid_anew(&p, "its agent gone");
}

/// The times a kept hand says turn when their own clock does: at a minute's
/// end, and at twenty hours, which no minute's end marks (T-2153).
#[test]
fn a_kept_hands_times_turn_on_their_own_clock() {
    const MINUTE: u64 = 60_000;
    let mut p = every_state("times", SIZE);
    // The next minute but one, ten seconds in.
    let minute = (mesimon_core::clock::now_ms() / MINUTE + 2) * MINUTE;
    let wall_at = |ms: u64| crate::ui::ticket::WALL_MS.set(Some(ms));
    wall_at(minute + 10_000);
    // Raised and answered so that each is twenty hours old at its half.
    let raised = minute + 30_000 - 20 * 3_600_000;
    hand_change(&mut p, "with-agent", |h| {
        h["at_ms"] = json!(raised);
        answered_with(h, SILK, None, raised + 5_000);
    });
    let times = |p: &Page| {
        let all = words_of(p);
        let rows: Vec<&str> = all.lines().collect();
        let asked = rows.iter().rposition(|l| l.contains(PAPER)).unwrap();
        let answer = rows[asked..].iter().find(|l| l.contains("Your answer")).unwrap();
        (rows[asked - 1].trim().to_string(), answer.trim().to_string())
    };
    let step = |p: &mut Page, key, what: &str| {
        p.press(key);
        reads_as_laid_anew(p, what);
        times(p)
    };
    select_hand_from_top(&mut p.app, 0);
    p.frame();
    let clock = step(&mut p, KeyCode::Down, "a clock");
    assert!(clock.0.contains(':') && clock.1.contains(':'), "{clock:?}");
    // The same minute: the hand's time is an age, its answer's not yet.
    wall_at(minute + 32_000);
    let head = step(&mut p, KeyCode::Up, "the hand's turned");
    assert!(head.0.ends_with("20h") && head.1 == clock.1, "{head:?}");
    wall_at(minute + 40_000);
    let both = step(&mut p, KeyCode::Down, "its answer's too");
    assert!(both.1.ends_with("20h"), "{both:?}");
    // Another minute, and an hour on, with no step between.
    wall_at(minute + MINUTE + 1_000);
    p.frame();
    reads_as_laid_anew(&p, "a minute on");
    wall_at(minute + 61 * MINUTE);
    p.frame();
    reads_as_laid_anew(&p, "an hour on");
    assert!(times(&p).0.ends_with("21h"), "{:?}", times(&p));
    crate::ui::ticket::WALL_MS.set(None);
}
