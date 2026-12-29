//! `tab` on a long conversation lays out what its window shows and no more
//! (T-2073).
use super::full_page::{on_session, rest, talk_of, LONG, WIDE};
use super::hand_open::{now, set_clock, BIG, SPLIT};
use super::phase2_answers::*;
use super::*;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A long conversation whose every line wraps apart at the two widths. Laid
/// out ahead of the reader or not at all, `ahead`.
pub(super) fn long(name: &str, size: (u16, u16), ahead: bool) -> (Page, std::path::PathBuf) {
    long_of(name, size, ahead, 90)
}

/// `long`, `gap` lines of talk between two hands.
pub(super) fn long_of(
    name: &str,
    size: (u16, u16),
    ahead: bool,
    gap: usize,
) -> (Page, std::path::PathBuf) {
    set_clock(0);
    let (board, path) = talk_of(&format!("speed-{name}-{}-{ahead}", size.0), gap, LONG);
    // Its earlier pages are read on a thread, and a hand stays on the row it
    // was first seen on as they land above it: a frame drawn before the
    // thread is done leaves the page elsewhere than one drawn after. So the
    // page has no conversation until all of its messages are held.
    let mut unread = board.clone();
    unread.sessions.iter_mut().for_each(|s| s.transcript_path = None);
    let mut p = Page::new(unread, size);
    p.app.now = now;
    p.app.page_ahead = if ahead { Duration::from_secs(60) } else { Duration::ZERO };
    p.refresh(board);
    let since = Instant::now();
    while said(&p) < 4 * gap + 9 {
        assert!(since.elapsed() < Duration::from_secs(10), "all of it is read");
        p.app.poll_page_transcript();
        std::thread::sleep(Duration::from_millis(1));
    }
    on_session(&mut p);
    select_hand_from_top(&mut p.app, 0);
    p.frame();
    (p, path)
}

/// The conversation's messages, and those with rows at both widths.
fn laid(p: &Page) -> (usize, usize) {
    let cache = p.app.page_messages.borrow();
    let t = p.app.page_transcripts.values().next().unwrap();
    let both = t.messages().iter().filter(|m| cache[&(uuid_n(51), m.key)].laid.len() == 2);
    (t.messages().len(), both.count())
}

fn said(p: &Page) -> usize {
    p.app.page_transcripts.values().map(|t| t.messages().len()).sum()
}

pub(super) fn loose(p: &Page) -> usize {
    p.app.page_composed.borrow().values().map(|c| c.loose.len()).sum()
}

/// The first frame after `tab` lays out the messages around its window, not
/// the conversation; the page at rest does the others, and from then on
/// `tab` lays out none, either way.
#[test]
fn tab_lays_out_only_what_its_window_reaches() {
    for size in [BIG, SPLIT, WIDE] {
        for hand in [true, false] {
            let (mut p, _) = long(&format!("count-{hand}"), size, true);
            if !hand {
                on_session(&mut p);
            }
            rest(&mut p);
            rest(&mut p);
            p.app.page_ahead = Duration::ZERO;
            let links: Vec<_> =
                p.app.page_messages.borrow().values().map(|m| Rc::as_ptr(&m.links)).collect();
            p.press(KeyCode::Tab);
            p.frame();
            let (all, both) = laid(&p);
            assert!(all > 300, "{size:?}: {all} messages");
            assert!(both > 0 && both < all / 3, "{size:?} hand {hand}: {both} of {all}");
            p.app.page_ahead = Duration::from_secs(60);
            let full = rest(&mut p);
            rest(&mut p);
            assert_eq!((loose(&p), laid(&p)), (0, (all, all)), "{size:?} hand {hand}");
            // Their links were read once.
            let kept = p.app.page_messages.borrow();
            assert!(kept.values().all(|m| links.contains(&Rc::as_ptr(&m.links))));
            drop(kept);
            p.app.page_ahead = Duration::ZERO;
            p.press(KeyCode::Tab);
            p.frame();
            assert_eq!(loose(&p), 0, "{size:?} hand {hand}: back");
            rest(&mut p);
            p.press(KeyCode::Tab);
            p.frame();
            assert_eq!(loose(&p), 0, "{size:?} hand {hand}: and in again");
            assert_eq!(rest(&mut p), full, "{size:?} hand {hand}");
        }
    }
}

/// Whatever is pressed before the page is laid out whole, and whatever its
/// agent says meanwhile, the page reads as one laid out whole does.
fn reads_as_one_laid_out_whole(size: (u16, u16)) {
    use KeyCode::{Char, Down, End, Home, PageDown, PageUp, Tab, Up};
    let walks: [&[KeyCode]; 5] = [
        &[PageUp, PageUp, PageUp, PageUp, PageUp, PageUp, PageUp, PageDown, Char('k'), End],
        &[Home, PageDown, PageDown, PageDown, PageDown, PageDown, Down, Up],
        &[Char('h'), PageDown, Char('l'), PageUp, PageUp],
        &[PageUp, PageUp, Tab, PageUp, PageDown, Tab, End, PageUp],
        &[Down, KeyCode::Enter, KeyCode::Esc, Down, Up, PageUp],
    ];
    {
        for (n, keys) in walks.iter().enumerate() {
            for hand in [true, false] {
                let name = format!("walk-{n}-{hand}");
                let (mut p, file) = long(&name, size, false);
                let (mut whole, whole_file) = long(&name, size, true);
                let mut stood_in = false;
                assert_eq!(rest(&mut p), rest(&mut whole), "{size:?} walk {n}: as opened");
                for (i, key) in [Tab].iter().chain(keys.iter()).enumerate() {
                    for q in [&mut p, &mut whole] {
                        if i == 0 && !hand {
                            on_session(q);
                        }
                        q.press(*key);
                    }
                    let (a, b) = (rest(&mut p), rest(&mut whole));
                    assert_eq!(a, b, "{size:?} walk {n} hand {hand}: {i} {key:?}");
                    stood_in |= loose(&p) > 0;
                    // A turn at work lands words between two presses.
                    if i != 1 || hand {
                        continue;
                    }
                    for (q, path) in [(&mut p, &file), (&mut whole, &whole_file)] {
                        use std::io::Write;
                        let line = json!({"step_index":5000 + i,"source":"MODEL",
                            "type":"PLANNER_RESPONSE","status":"DONE",
                            "created_at":iso(T1 + 9_000_000 + 1000 * i as u64),
                            "content":format!("While you read, {i}. {LONG}")});
                        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
                        writeln!(file, "{line}").unwrap();
                        let (had, since) = (said(q), Instant::now());
                        while said(q) == had {
                            assert!(since.elapsed() < Duration::from_secs(10), "it lands");
                            q.app.poll_page_transcript();
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        // As any key does first (`on_event`).
                        q.frame();
                        q.app.land_arrivals();
                    }
                }
                assert!(stood_in, "{size:?} walk {n} hand {hand}: messages stood in");
                p.app.page_ahead = Duration::from_secs(60);
                rest(&mut p);
                assert_eq!(rest(&mut p), rest(&mut whole), "{size:?} walk {n} hand {hand}: filled");
            }
        }
    }
}

#[test]
fn a_big_page_not_laid_out_whole_reads_as_one_that_is() {
    reads_as_one_laid_out_whole(BIG);
}

#[test]
fn a_small_page_not_laid_out_whole_reads_as_one_that_is() {
    reads_as_one_laid_out_whole(SPLIT);
}

#[test]
fn a_wide_page_not_laid_out_whole_reads_as_one_that_is() {
    reads_as_one_laid_out_whole(WIDE);
}

/// A terminal that counts what it is sent.
struct Counted(Rc<std::cell::Cell<usize>>);

impl std::io::Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.set(self.0.get() + bytes.len());
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Times `tab` both ways on a real transcript, in the build under test:
/// `MESIMON_TAB_TRANSCRIPT=<jsonl> cargo test -p mesimon-tui --lib time_tab -- --ignored --nocapture`.
#[test]
#[ignore = "a timing harness, run by hand on a transcript of yours"]
fn time_tab_on_a_transcript() {
    let path = std::env::var("MESIMON_TAB_TRANSCRIPT").expect("a transcript's path");
    let mut board = snapshot(vec![paper()]);
    let rec = board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.kind = SessionKind::Claude;
    rec.transcript_path = Some(path);
    rec.state = SessionState::Running;
    let mut p = Page::new(board, (200, 55));
    p.app.now = mesimon_core::clock::now_ms;
    p.app.repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    select_first_session(&mut p.app);
    // Through the board's own terminal writer, its bytes counted.
    let wrote = Rc::new(std::cell::Cell::new(0));
    let viewport = ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 200, 55));
    let writer = crate::quiet::Quiet::new(Counted(Rc::clone(&wrote)));
    let mut terminal =
        Terminal::with_options(writer, ratatui::TerminalOptions { viewport }).unwrap();
    let mut held = (0, Instant::now());
    while held.1.elapsed() < Duration::from_secs(2) {
        p.app.poll_page_transcript();
        let n = p.app.page_transcripts.values().map(|t| t.messages().len()).sum();
        if n != held.0 {
            held = (n, Instant::now());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut frame = |app: &App| {
        let t = Instant::now();
        crate::quiet::draw(&mut terminal, |f| super::super::super::draw(f, app)).unwrap();
        t.elapsed()
    };
    let first = frame(&p.app);
    let rows = p.app.page_composed.borrow().values().map(|c| c.rows.len()).sum::<usize>();
    eprintln!("{} messages, {rows} rows; the page's first frame {first:?}", held.0);
    eprintln!("a frame at rest {:?}", frame(&p.app));
    for c in p.app.page_composed.borrow_mut().values_mut() {
        c.stamp = 0;
    }
    eprintln!("a frame after a message landed {:?}", frame(&p.app));
    let rounds = std::env::var("ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(3);
    for round in 0..rounds {
        // From the second round its agent works: a live pane, and words
        // landing before every frame.
        if round == 1 {
            p.app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
            frame(&p.app);
        }
        for way in ["in", "out"] {
            let t = Instant::now();
            p.app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
            let polled = Instant::now();
            p.app.poll_page_transcript();
            let (key, poll) = (polled - t, polled.elapsed());
            let mut busy = |app: &App| {
                // Words landed since the last frame.
                if round > 0 {
                    app.page_composed.borrow_mut().values_mut().for_each(|c| c.stamp = 0);
                }
                frame(app)
            };
            wrote.set(0);
            let frames = [busy(&p.app), busy(&p.app), busy(&p.app)];
            let bytes = wrote.get();
            while p.app.full_slide().is_some() {
                frame(&p.app);
            }
            // The page at rest: how long a key pressed then may wait.
            let after: Vec<_> = (0..200).map(|_| frame(&p.app)).collect();
            let most = after.iter().max().unwrap();
            eprintln!("{round} {way}: key {key:?} poll {poll:?} frames {frames:?} {bytes} bytes, at rest at most {most:?}");
        }
    }
}
