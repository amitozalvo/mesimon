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
struct Scale {
    messages: usize,
    closed: usize,
    acts: usize,
}

/// The larger real boards of 2026-12-26: 256 closed hands on one crown
/// ticket, 7,000 acts in the two logs.
const REAL: Scale = Scale { messages: 3_400, closed: 256, acts: 6_000 };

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
                json!({"kind":"decision","why":"The gate is green. Waiting costs a day.",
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
    set_clock(0);
    let (board, acts, path) = crown(name, s);
    let mut unread = board.clone();
    unread.sessions.iter_mut().for_each(|s| s.transcript_path = None);
    let mut p = Page::new(unread, SIZE);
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
const SHORT: Scale = Scale { messages: 80, closed: 9, acts: 120 };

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

/// The page as it is, and as it is laid out with nothing kept of the last
/// layout, cell for cell.
fn reads_as_laid_anew(p: &Page, step: &str) {
    // A page turn slides on the wall clock: there first.
    p.frame();
    while p.app.preview.glide.get().is_some() {
        std::thread::sleep(Duration::from_millis(5));
        p.frame();
    }
    let (kept, held) = (p.frame(), document(&p.app));
    for c in p.app.page_composed.borrow_mut().values_mut() {
        (c.stamp, c.epoch, c.pieces) = (0, None, Rc::default());
    }
    let anew = p.frame();
    assert!(held == document(&p.app), "{step}: the document");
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
    let hands = SHORT.closed + 3;
    assert!(all > 150, "{all} messages");

    let before = laid(&p);
    p.press(KeyCode::Up);
    p.frame();
    let step = made(&p, &before).expect("the hand's page is another");
    assert!((1..=hands).contains(&step), "{step} of {all} on a step");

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
    assert!((1..=hands + 1).contains(&act), "{act} of {all} for an act");

    let before = laid(&p);
    say(&path, 800);
    p.app.page_transcripts.get_mut(&uuid_n(51)).unwrap().read_now();
    p.typed("!");
    p.frame();
    let words = made(&p, &before).expect("the words are a message");
    assert!((1..=hands + 1).contains(&words), "{words} of {all} for the crown's words");
}
