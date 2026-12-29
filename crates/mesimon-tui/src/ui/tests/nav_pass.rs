//! Navigation already waiting shares a frame, and lands where a frame for
//! each step does (T-2153).
use super::crown_page_speed::{every_state, page_at, turn_full, REAL, SHORT};
use super::full_page::on_session;
use super::full_page_speed::{long, long_of, loose};
use super::hand_open::{page as open_page, set_clock, SMALL, SPLIT};
use super::phase2_answers::Page;
use super::*;
use crate::mouse::{Hit, Target};
use mesimon_core::keymap;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{
    Event, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind,
};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const WIDE: (u16, u16) = (120, 30);

struct Subject {
    app: App,
    size: (u16, u16),
}

impl Subject {
    fn new(mut app: App, size: (u16, u16)) -> Self {
        app.pass_for = Duration::from_secs(60);
        let s = Subject { app, size };
        s.frame();
        s
    }

    fn frame(&self) -> Buffer {
        cells(&self.app, self.size.0, self.size.1)
    }

    /// The board's loop over `events`, all of them waiting already: a tick,
    /// then a frame where it asks for one. `alone`, a tick is handed one
    /// event and finds nothing behind it. Returns the frames.
    fn run(&mut self, events: &[Event], alone: bool) -> usize {
        let mut waiting: VecDeque<Event> = events.iter().cloned().collect();
        let mut frames = 0;
        for _ in 0..20 * events.len() + 20 {
            if waiting.is_empty() && !self.app.input_waiting() {
                return frames;
            }
            let mut read = 0;
            let dirty = self.app.tick_reading(Some(Instant::now()), |_| {
                read += 1;
                Ok(if alone && read > 1 { None } else { waiting.pop_front() })
            });
            if dirty.unwrap() {
                self.frame();
                frames += 1;
                // A page turn slides on the wall clock, and a step starts
                // from where it has got to: here each is over at once.
                self.land();
            }
        }
        panic!("input was left: {waiting:?} {:?}", self.app.queued_event);
    }

    fn land(&self) {
        if self.app.pager().is_some_and(|p| p.glide.take().is_some()) {
            self.frame();
        }
    }

    /// Where the app came to rest, and its screen: its reads landed, no
    /// glide on the way and nobody pointing at it.
    fn rest(&mut self) -> (String, Buffer) {
        self.app.on_event(Event::FocusLost).unwrap();
        self.app.page_ahead = Duration::from_secs(60);
        for _ in 0..5 {
            self.app.tick_reading(Some(Instant::now()), |_| Ok(None)).unwrap();
            self.land();
            self.frame();
        }
        assert_eq!(waiting(&self.app), 0, "laid out whole");
        let mut screen = self.frame();
        // The mascot acts on a clock of its own.
        if let Some(m) = self.app.mascot.borrow().as_ref() {
            m.rect.positions().for_each(|at| screen[at].reset());
        }
        let a = &self.app;
        let sheet = a.answers.sheet.as_ref().map(|s| (s.id.clone(), s.cursor));
        let at = format!(
            "{:?} {:?} column {} card {:?} rail {:?} view {:?} sheet {sheet:?} {:?} detail {}",
            a.screen,
            a.scope(),
            a.cursor_col,
            a.cursor_row,
            a.rail_top,
            a.pager().map(|p| p.view.get().offset),
            a.diff.as_ref().map(|d| (d.file_idx, d.commit_idx)),
            a.answers.open.scroll.get(),
        );
        (at, screen)
    }
}

/// The messages of the conversation shown that stand at another width.
fn waiting(app: &App) -> usize {
    let composed = app.page_composed.borrow();
    app.preview_session().and_then(|s| composed.get(&s.id)).map_or(0, |c| c.loose.len())
}

fn wheel(down: bool, at: (u16, u16)) -> Event {
    pointer(if down { MouseEventKind::ScrollDown } else { MouseEventKind::ScrollUp }, at)
}

fn pointer(kind: MouseEventKind, at: (u16, u16)) -> Event {
    Event::Mouse(MouseEvent { kind, column: at.0, row: at.1, modifiers: KeyModifiers::NONE })
}

fn pressed(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn let_go(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new_with_kind(code, KeyModifiers::NONE, KeyEventKind::Release))
}

/// The first cell the last frame drew that `is` one of.
fn cell_of(app: &App, size: (u16, u16), is: impl Fn(Target) -> bool) -> (u16, u16) {
    let hits = app.hits.borrow();
    let all = (0..size.1).flat_map(|y| (0..size.0).map(move |x| (x, y)));
    all.into_iter()
        .find(|(x, y)| matches!(hits.at(*x, *y), Hit::Spot(s) if is(s.target)))
        .expect("it is drawn")
}

fn on_page(b: Board, ticket: u128, row: usize) -> App {
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(ticket), rail_idx: row };
    app
}

fn many_cards() -> Board {
    let mut b = fixture(false);
    for n in 100..140 {
        let column = if n % 4 == 0 { "todo" } else { "in progress" };
        b.tickets.push(ticket(
            n,
            &format!("T-{n}"),
            &format!("Card {n}"),
            column,
            &format!("z{n}"),
        ));
    }
    b
}

fn long_talk(name: &str) -> App {
    page_at(name, SHORT, WIDE).0.app
}

/// The crown's page with a second agent's conversation, a shell, a run of
/// notes, and a last hand whose agent has no row here.
fn two_agents(tag: &str) -> Page {
    let mut p = every_state(tag, WIDE);
    let mut b = (*p.app.board).clone();
    let path = b.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap().transcript_path.clone();
    for n in [171, 172] {
        let mut s = session(n, ulid_n(5), SessionKind::Agy, SessionState::Sleeping);
        s.transcript_path = path.clone();
        b.sessions.push(s);
    }
    b.sessions.push(session(173, ulid_n(5), SessionKind::Bash, SessionState::Running));
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    t.notes.extend((0..30).map(|k| note_meta(500 + k, &format!("run log {k}"), "agent:0000")));
    let last = t.open_hands.last_mut().unwrap();
    last.by = format!("agent:{}", uuid_n(999));
    p.refresh(b);
    for k in 0..30u128 {
        p.app.remember_note(ulid_n(500 + k), 1, Some(format!("run log {k}\n\n3 passed")));
    }
    // Both conversations read, so no frame waits for either.
    p.app.crown_acts.set(Vec::new());
    for n in [171, 172] {
        let is = |r: &crate::app::RailRow| matches!(r, crate::app::RailRow::Session(s) if s.id == uuid_n(n));
        let rail_idx = p.app.rail_rows(ulid_n(5)).iter().position(is).unwrap();
        p.app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx };
        let since = Instant::now();
        while !p.app.page_transcripts.get(&uuid_n(n)).is_some_and(|t| t.all_held()) {
            assert!(since.elapsed() < Duration::from_secs(60), "all of it is read");
            p.app.poll_page_transcript();
            std::thread::sleep(Duration::from_millis(1));
        }
        p.frame();
    }
    select_hand_from_top(&mut p.app, 0);
    p.frame();
    p
}

fn commits(app: &mut App) {
    use mesimon_core::command::GitCommit;
    install_checkout_diff(app);
    app.diff.as_mut().unwrap().commits = true;
    app.git = git_state("main", 40, 0, 0);
    let commit = |n: u128| GitCommit { oid: format!("{n:040}"), subject: format!("Commit {n}") };
    app.git.to_push = Some((0..40).map(commit).collect());
}

/// Every surface that scrolls or walks, somewhere in the middle of it.
const SURFACES: [&str; 27] = [
    "board",
    "stacked board",
    "crown card",
    "table",
    "conversation",
    "conversation, asking",
    "conversation, small",
    "raised hands",
    "two agents",
    "two agents, full page",
    "wide table",
    "full page",
    "just widened",
    "open hand",
    "notes",
    "diff",
    "commits",
    "releases",
    "cost",
    "menu",
    "settings",
    "sections",
    "theme",
    "archived",
    "column settings",
    "search",
    "proposal",
];

fn surface(name: &str, tag: &str) -> Subject {
    let tag = format!("nav-{}-{tag}", name.replace([' ', ','], "-"));
    let mode = |mode| {
        let mut app = app_graphite(fixture_archived());
        app.mode = mode;
        app
    };
    let app = match name {
        "board" => app_graphite(many_cards()),
        "stacked board" => {
            let mut b = many_cards();
            let mut later = Column::new("later", "00");
            later.settings.stacked = true;
            b.columns.push(later);
            for n in 200..212 {
                b.tickets.push(ticket(n, &format!("T-{n}"), "Later", "later", &format!("{n}")));
            }
            app_graphite(b)
        }
        // `Add a crown` under a short column and beside a long one.
        "crown card" => {
            let mut app = app_graphite(many_cards());
            app.prefs.crown_card = true;
            // Its shimmer moves by the clock.
            set_clock(0);
            app.now = super::hand_open::now;
            let app = Subject::new(app, SMALL);
            assert!(app.app.crown_card().is_some());
            return app;
        }
        "table" => {
            let mut app = app_graphite(many_cards());
            app.board_prefs.set_board_view(crate::prefs::BoardView::Table);
            app
        }
        "conversation" => long_talk(&tag),
        "conversation, asking" => {
            let mut app = long_talk(&tag);
            cells(&app, WIDE.0, WIDE.1);
            app.handle_key(KeyCode::Enter, KeyModifiers::ALT).unwrap();
            assert!(matches!(app.mode, Mode::Input { .. }));
            app
        }
        "conversation, small" => {
            return Subject::new(page_at(&tag, SHORT, SMALL).0.app, SMALL);
        }
        "raised hands" => every_state(&tag, WIDE).app,
        "two agents" => two_agents(&tag).app,
        "two agents, full page" => {
            let mut p = two_agents(&tag);
            select_hand_from_top(&mut p.app, 0);
            turn_full(&mut p);
            p.app
        }
        // Columns longer and shorter than the window, the pointer over any.
        "wide table" => {
            let mut b = many_cards();
            for n in 300..325 {
                b.tickets.push(ticket(n, &format!("T-{n}"), "More", "todo", &format!("y{n}")));
            }
            let mut app = app_graphite(b);
            app.board_prefs.set_board_view(crate::prefs::BoardView::Table);
            (app.cursor_col, app.cursor_row) = (0, Some(20));
            app
        }
        "full page" => {
            let mut p = every_state(&tag, WIDE);
            turn_full(&mut p);
            assert!(p.app.page_full());
            p.app
        }
        // `tab` a moment ago: all but the window stands at the old width.
        "just widened" => {
            let mut p = long(&tag, WIDE, false).0;
            on_session(&mut p);
            turn_full(&mut p);
            assert!(loose(&p) > 200, "{} to lay out", loose(&p));
            p.app
        }
        "open hand" => {
            let mut p: Page = open_page("decision", SMALL);
            p.enter();
            p.frame();
            set_clock(1_000);
            p.frame();
            assert!(p.app.answers.open.windowed.get(), "longer than its room");
            return Subject::new(p.app, SMALL);
        }
        "proposal" => {
            let mut p = every_state(&tag, SMALL);
            select_open_hand(&mut p.app, "change");
            p.frame();
            p.enter();
            p.frame();
            set_clock(5_000);
            return Subject::new(p.app, SMALL);
        }
        "notes" => {
            let mut app = app_long_rail();
            (1..165).for_each(|k| seed_run_log(&mut app, k));
            app
        }
        "diff" => {
            let mut app = on_page(fixture(false), 3, 0);
            install_long_diff(&mut app);
            app
        }
        "commits" => {
            let mut app = app_graphite(fixture(false));
            commits(&mut app);
            app
        }
        "releases" => {
            let mut app = app_graphite(fixture(false));
            install_releases(&mut app);
            return Subject::new(app, (80, 14));
        }
        "cost" => cost::fixture_for(1, Flavor::Graphite, Profile::TrueColor),
        "menu" => mode(Mode::Menu { idx: 3 }),
        "settings" => {
            let mut app = mode(Mode::Settings { idx: 1 });
            app.settings_section = keymap::SettingsSection::ALL[1];
            app
        }
        "sections" => mode(Mode::Sections),
        "theme" => mode(Mode::Theme { idx: 2, slot: crate::theme::Slot::Both }),
        "archived" => mode(Mode::Archived { idx: 0 }),
        "column settings" => {
            let mut app = app_graphite(fixture(false));
            press(&mut app, 'k');
            app.cursor_row = None;
            press(&mut app, ',');
            app
        }
        "search" => searching(app_graphite(many_cards()), "card"),
        _ => unreachable!("{name}"),
    };
    Subject::new(app, WIDE)
}

/// A run of navigation as a hand makes it: bursts one way and back, the
/// pointer drifting, keys coming up. A burst is `most` steps at the most.
fn some_input(s: &Subject, seed: u64, n: usize, most: u64) -> Vec<Event> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    let (w, h) = s.size;
    let mut out = Vec::new();
    while out.len() < n {
        let down = next(5) < 3;
        let burst = 1 + next(most) as usize;
        let spot = (next(u64::from(w)) as u16, next(u64::from(h)) as u16);
        match next(6) {
            0 | 1 => {
                for i in 0..burst as u16 {
                    let at = ((spot.0 + i / 4).min(w - 1), spot.1);
                    if next(3) > 0 {
                        out.push(pointer(MouseEventKind::Moved, at));
                    }
                    out.push(wheel(down, at));
                }
            }
            2 | 3 => {
                let code = if down { KeyCode::Down } else { KeyCode::Up };
                for _ in 0..burst {
                    out.push(pressed(code));
                    if next(2) == 0 {
                        out.push(let_go(code));
                    }
                }
            }
            4 => {
                let code = KeyCode::Char(if down { 'j' } else { 'k' });
                out.extend((0..burst).map(|_| pressed(code)));
            }
            _ => {
                let code = if down { KeyCode::PageDown } else { KeyCode::PageUp };
                out.extend((0..1 + burst / 4).map(|_| pressed(code)));
            }
        }
    }
    out
}

fn same(got: &(String, Buffer), want: &(String, Buffer), what: &str) {
    assert_eq!(got.0, want.0, "{what}");
    assert!(
        got.1 == want.1,
        "{what}: the screen\n{:#?}\n{:#?}",
        lines_of(&got.1),
        lines_of(&want.1)
    );
}

/// On every surface, whatever is waiting: the app ends where it does when
/// each report has a tick and a frame to itself.
#[test]
fn ready_navigation_lands_where_a_frame_for_each_step_does() {
    // Runs that each found one bound of a pass (`NavRun`) missing.
    let found = [
        ("board", 18),
        ("crown card", 20),
        ("wide table", 162),
        ("raised hands", 29),
        ("two agents", 82),
    ];
    for name in &SURFACES {
        let (mut shared, mut each) = (0, 0);
        let more = found.iter().filter(|(of, _)| of == name).map(|(_, seed)| *seed);
        for seed in (1..=4).chain(more) {
            let mut one = surface(name, &format!("{seed}-one"));
            let mut all = surface(name, &format!("{seed}-all"));
            let events = some_input(&one, seed, 60, 14);
            each += one.run(&events, true);
            shared += all.run(&events, false);
            same(&all.rest(), &one.rest(), &format!("{name}, seed {seed}: {events:?}"));
        }
        // An open proposal is read a line a frame (`only_moves`), and the
        // keys over a field are its own.
        let own = ["proposal", "conversation, asking", "search"].contains(name);
        let most = if own { each } else { each * 2 / 3 };
        assert!(shared <= most, "{name}: {shared} frames for {each}");
    }
}

/// Two rows up from a conversation left in its middle is a raised hand: what
/// the page goes back to is the row between them, which no pass skips.
#[test]
fn walking_into_the_hands_keeps_the_place_of_the_row_left() {
    let ends = |alone| {
        let mut s = Subject::new(two_agents(&format!("into-{alone}")).app, WIDE);
        let rows = s.app.rail_rows(ulid_n(5));
        let hands = rows.iter().take_while(|r| matches!(r, crate::app::RailRow::Hand(_))).count();
        s.app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: hands + 1 };
        s.frame();
        s.run(&[pressed(KeyCode::PageUp), pressed(KeyCode::PageUp)], alone);
        s.run(&vec![pressed(KeyCode::Up); 3], alone);
        s.run(&vec![pressed(KeyCode::Down); 3], alone);
        s.rest()
    };
    same(&ends(false), &ends(true), "back on the row it left");
}

/// The conversation of an agent the person dismissed, which has no row, its
/// hands still up, full screen.
fn agent_gone(tag: &str) -> Page {
    let mut p = every_state(tag, WIDE);
    let mut b = (*p.app.board).clone();
    let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.state = SessionState::Exited { reason: mesimon_core::board::ExitReason::Dismissed };
    p.refresh(b);
    select_hand_from_top(&mut p.app, 0);
    turn_full(&mut p);
    assert!(p.app.page_full() && p.app.preview_hands().len() > 5);
    p.app.prefs.card_moves = false;
    p
}

/// The top row the reader is left on, once everything is laid out.
fn left_on(s: &mut Subject) -> (usize, String) {
    let (_, screen) = s.rest();
    (s.app.preview.view.get().offset, lines_of(&screen)[2..12].join("\n"))
}

/// `tab` leaves most of a long conversation at its old width, where a row
/// counts for more or fewer than it will. A flick across that ends on the
/// line it ends on a frame at a time, and still shares frames.
#[test]
fn a_flick_right_after_tab_ends_on_the_same_line() {
    let up = |n| vec![wheel(false, (10, 12)); n];
    let ways: [(&str, Vec<Event>); 5] = [
        ("wheel", up(150)),
        (
            "pairs",
            up(150)
                .into_iter()
                .flat_map(|e| [pointer(MouseEventKind::Moved, (10, 12)), e])
                .collect(),
        ),
        ("rows", vec![pressed(KeyCode::Char('k')); 250]),
        ("pages", vec![pressed(KeyCode::PageUp); 20]),
        ("up and back", up(120).into_iter().chain(vec![wheel(true, (10, 12)); 60]).collect()),
    ];
    for (what, events) in ways {
        let go = |alone: bool| {
            let mut s = surface("just widened", &format!("{}-{alone}", what.replace(' ', "-")));
            let frames = s.run(&events, alone);
            assert!(waiting(&s.app) > 0, "{what}: some still wait for their width");
            (left_on(&mut s), frames)
        };
        let ((all, shared), (one, each)) = (go(false), go(true));
        assert_eq!(all, one, "{what}");
        assert!(shared * 2 <= each || what == "pages", "{what}: {shared} frames for {each}");
    }
}

/// The same on a longer one, at the pace the board runs at: 150 notches up
/// from the foot are 450 rows, whatever was laid out on the way.
#[test]
fn a_flick_up_a_long_conversation_after_tab_is_as_long_as_its_notches() {
    let mut p = long_of("nav-real", WIDE, false, 180).0;
    on_session(&mut p);
    turn_full(&mut p);
    assert!(loose(&p) > 600, "{} to lay out", loose(&p));
    let paced = app_graphite(fixture(false));
    let mut s = Subject::new(p.app, WIDE);
    (s.app.pass_for, s.app.page_ahead) = (paced.pass_for, paced.page_ahead);
    s.run(&vec![wheel(false, (10, 12)); 150], false);
    let (_, top) = left_on(&mut s);
    let v = s.app.preview.view.get();
    assert_eq!(v.max - v.offset, 450, "{top}");
    assert!(top.contains("Proof 3-63"), "{top}");
}

/// `tab` in and out of the full page between flicks of any length, nothing
/// laid out but what the frames on the way ask for: the page reads the same.
#[test]
fn flicks_between_tabs_land_where_a_frame_for_each_step_does() {
    // 37 and 53 crossed rows of the old width before `nears_loose`.
    let runs: [(&str, (u16, u16), &[u64]); 4] = [
        ("talk", WIDE, &[1, 2]),
        ("talk", SPLIT, &[1, 2]),
        ("hands", WIDE, &[37, 53]),
        ("agents", WIDE, &[2, 37]),
    ];
    for (name, size, seeds) in runs {
        for &seed in seeds {
            let go = |alone: bool| {
                let tag = format!("nav-tabs-{name}-{}-{seed}-{alone}", size.0);
                let mut p = match name {
                    "talk" => long(&tag, size, false).0,
                    "hands" => every_state(&tag, size),
                    _ => two_agents(&tag),
                };
                p.app.page_ahead = Duration::ZERO;
                if seed % 2 == 0 {
                    on_session(&mut p);
                }
                let mut s = Subject::new(p.app, size);
                let (mut frames, mut clock, mut waited) = (0, 0, 0);
                for round in 0..4 {
                    s.run(&[pressed(KeyCode::Tab)], true);
                    clock += 1_000;
                    set_clock(clock);
                    s.frame();
                    s.frame();
                    waited = waited.max(waiting(&s.app));
                    let events = some_input(&s, seed * 10 + round, 80, 150);
                    frames += s.run(&events, alone);
                }
                // A hand on its way up has arrived.
                set_clock(clock + 1_000);
                s.frame();
                (s.rest(), frames, waited)
            };
            let ((all, shared, waited), (one, each, _)) = (go(false), go(true));
            same(&all, &one, &format!("{name} {size:?}, seed {seed}"));
            assert!(waited > 0, "{name} {size:?}: something stood at the old width");
            assert!(shared < each, "{name} {size:?}: {shared} frames for {each}");
        }
    }
}

/// Off the top of a conversation the window has the heading's gap too, so
/// the second page is a row longer than the first: with no frame between as
/// with one.
#[test]
fn pages_down_from_the_top_count_the_headings_gap() {
    let go = |alone: bool, back: usize| {
        let mut p = page_at(&format!("nav-gap-{alone}-{back}"), SHORT, WIDE).0;
        p.app.page_ahead = Duration::from_secs(60);
        on_session(&mut p);
        p.app.preview.jump(0);
        p.frame();
        let mut s = Subject::new(p.app, WIDE);
        assert_eq!(s.app.preview.view.get().offset, 0);
        let first = s.app.preview.view.get().page;
        s.run(&vec![pressed(KeyCode::PageDown); 3], alone);
        assert_eq!(s.app.preview.view.get().offset, 3 * first + 2, "alone {alone}");
        s.run(&vec![pressed(KeyCode::PageUp); back], alone);
        left_on(&mut s)
    };
    for back in 0..5 {
        assert_eq!(go(false, back), go(true, back), "{back} back");
    }
}

/// A grant that lands with input already waiting takes the terminal: a key
/// coming up or the pointer moving is no road for the key behind it into a
/// board that is about to leave, and nothing read before it left is there
/// when it is back.
#[test]
fn nothing_is_read_ahead_of_a_handover() {
    type Arm = fn(&mut App);
    let arms: [(&str, Arm); 5] = [
        ("a pane", |a| a.pending_attach = Some(vec!["tmux".into()])),
        ("the shell", |a| a.pending_suspend = true),
        ("a new binary", |a| a.pending_reexec = true),
        ("a link", |a| a.pending_open = Some(vec!["open".into()])),
        ("an editor", |a| {
            a.pending_external_edit = Some(crate::external::ExternalEdit {
                text: String::new(),
                file_name: "note.md".into(),
                editor: crate::external::Resolved::plain("vi"),
            })
        }),
    ];
    let firsts = [
        let_go(KeyCode::Enter),
        pointer(MouseEventKind::Moved, (4, 9)),
        pointer(MouseEventKind::ScrollLeft, (4, 9)),
        pressed(KeyCode::Down),
        wheel(true, (4, 9)),
    ];
    for (what, arm) in arms {
        for first in &firsts {
            let mut s = surface("board", "handover");
            arm(&mut s.app);
            let mut waiting = VecDeque::from([first.clone(), pressed(KeyCode::Char('q'))]);
            s.app.tick_reading(Some(Instant::now()), |_| Ok(waiting.pop_front())).unwrap();
            assert_eq!(waiting.len(), 1, "{what}, {first:?}: `q` is left to the drain");
            assert!(!s.app.input_waiting() && !s.app.quit, "{what}, {first:?}");
        }
    }
    // Read ahead before the grant landed: gone with the rest.
    let mut s = surface("board", "drained");
    s.app.queued_event = Some(pressed(KeyCode::Char('q')));
    s.app.drain_input();
    s.app.tick_reading(Some(Instant::now()), |_| Ok(None)).unwrap();
    assert!(!s.app.quit && !s.app.input_waiting());
}

/// A click goes to `Add a crown` with its column still at the top: the first
/// step off it is the one that brings the column's end on screen.
#[test]
fn a_walk_up_from_the_crown_card_begins_at_its_columns_end() {
    let ends = |alone| {
        let mut s = surface("crown card", &format!("click-{alone}"));
        let (x, y) = (0..SMALL.1)
            .find_map(|y| {
                let hit = s.app.hits.borrow().at(4, y);
                let card = crate::mouse::Target::CrownCard;
                matches!(hit, crate::mouse::Hit::Spot(at) if at.target == card).then_some((4, y))
            })
            .unwrap();
        for kind in [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left)]
        {
            s.run(&[pointer(kind, (x, y))], true);
        }
        assert!(s.app.at_crown_card());
        s.run(&[pressed(KeyCode::Up), pressed(KeyCode::Up), pressed(KeyCode::Up)], alone);
        s.rest()
    };
    same(&ends(false), &ends(true), "three up from the card");
}

/// Full screen, `down` past the last hand of an agent with no row lets it go
/// where it stands, the cursor still on it. The next step goes by the rows
/// on screen, so it waits for them.
#[test]
fn a_walk_past_the_last_hand_turns_back_from_what_is_on_screen() {
    let ends = |alone, past: usize, back: usize| {
        let mut s = Subject::new(agent_gone(&format!("gone-{alone}-{past}-{back}")).app, WIDE);
        let hands = s.app.preview_hands().len();
        s.run(&vec![pressed(KeyCode::Down); hands + past], alone);
        assert!(s.app.hand_left.borrow().is_some(), "let go in place");
        s.run(&vec![pressed(KeyCode::Up); back], alone);
        s.rest()
    };
    for (past, back) in [(0, 0), (0, 1), (1, 0), (2, 0), (2, 2), (3, 4)] {
        same(&ends(false, past, back), &ends(true, past, back), &format!("{past} on, {back} back"));
    }
}

/// The rows a conversation can scroll to, and the reader put at one.
fn read_at(s: &mut Subject, row: usize) -> (u16, u16) {
    let at = (10, 12);
    let pager = &s.app.preview;
    assert!(pager.view.get().max > 400, "{}", pager.view.get().max);
    pager.jump(row);
    s.frame();
    assert_eq!(s.app.preview.view.get().offset, row);
    at
}

/// Every notch counts, in its order: 60 up from row 145 stop at the top, and
/// 10 down from there are at row 30. The sum of them would be row 0.
#[test]
fn a_flick_that_clamps_and_turns_back_lands_where_each_notch_takes_it() {
    let mut s = surface("conversation", "clamp");
    let top = s.app.preview.view.get().max;
    let at = read_at(&mut s, 145);
    let paired = |down, n: usize| {
        (0..n).flat_map(move |_| [pointer(MouseEventKind::Moved, at), wheel(down, at)])
    };
    let up_down: Vec<_> = paired(false, 60).chain(paired(true, 10)).collect();
    let one_pass = |s: &mut Subject, events: Vec<Event>| {
        let mut waiting: VecDeque<Event> = events.into();
        assert!(s.app.tick_reading(None, |_| Ok(waiting.pop_front())).unwrap());
        assert!(waiting.is_empty() && !s.app.input_waiting(), "140 reports, one frame");
        s.app.preview.view.get().offset
    };
    assert_eq!(one_pass(&mut s, up_down), 30);
    read_at(&mut s, top - 100);
    let down_up: Vec<_> = paired(true, 60).chain(paired(false, 10)).collect();
    assert_eq!(one_pass(&mut s, down_up), top - 30);
}

/// What does not belong ends the pass where it is: the steps before it are
/// drawn, and it is the next tick's, with a frame of its own.
#[test]
fn a_pass_ends_at_the_first_report_that_is_not_its_own() {
    let at = (10, 12);
    let chord = |c, mods| Event::Key(KeyEvent::new(KeyCode::Char(c), mods));
    let others = [
        pressed(KeyCode::Enter),
        pressed(KeyCode::Esc),
        pressed(KeyCode::Tab),
        pressed(KeyCode::Left),
        pressed(KeyCode::Char('d')),
        pressed(KeyCode::Char('}')),
        chord('n', KeyModifiers::CONTROL),
        chord('j', KeyModifiers::CONTROL),
        pointer(MouseEventKind::Down(MouseButton::Left), at),
        pointer(MouseEventKind::Up(MouseButton::Left), at),
        pointer(MouseEventKind::Drag(MouseButton::Left), at),
        Event::Paste("jjj".into()),
        Event::FocusLost,
        Event::FocusGained,
        Event::Resize(120, 30),
        // Another way of moving, or another thing moved.
        wheel(true, at),
        pressed(KeyCode::PageDown),
        pressed(KeyCode::Char('j')),
    ];
    for other in others {
        let mut s = surface("notes", "stops");
        s.app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 20 };
        s.frame();
        let down = pressed(KeyCode::Down);
        let mut waiting: VecDeque<Event> =
            [&down, &down, &down, &other, &down].into_iter().cloned().collect();
        assert!(s.app.tick_reading(None, |_| Ok(waiting.pop_front())).unwrap());
        assert_eq!(s.app.queued_event, Some(other.clone()), "kept for the next tick");
        assert_eq!(waiting.len(), 1, "{other:?}: nothing behind it is read");
        assert_eq!(s.app.screen, Screen::Ticket { ticket: ulid_n(3), rail_idx: 23 });
        assert_eq!(s.app.status, "", "{other:?} did nothing yet");
    }
    // And one that comes first takes nothing along.
    let mut s = surface("notes", "first");
    let mut waiting: VecDeque<Event> =
        [pressed(KeyCode::Char(' ')), pressed(KeyCode::Down)].into_iter().collect();
    s.app.tick_reading(None, |_| Ok(waiting.pop_front())).unwrap();
    assert_eq!((waiting.len(), s.app.queued_event.is_some()), (1, false));
}

/// A key typed where words are written is never navigation, though the wheel
/// over the page under the field is.
#[test]
fn keys_in_a_field_are_typed_one_a_tick() {
    let mut s = surface("conversation, asking", "typed");
    let mut waiting: VecDeque<Event> = "jjk".chars().map(|c| pressed(KeyCode::Char(c))).collect();
    s.app.tick_reading(None, |_| Ok(waiting.pop_front())).unwrap();
    assert_eq!(waiting.len(), 2);
    let Mode::Input { buffer, .. } = &s.app.mode else { panic!("the field is open") };
    assert_eq!(buffer.as_str(), "j");
    let at = read_at(&mut s, 200);
    assert_eq!(s.run(&vec![wheel(false, at); 40], false), 1);
    assert_eq!(s.app.preview.view.get().offset, 200 - 40 * 3);
}

/// A row is acted on only once it was drawn: Enter behind ten steps finds
/// the frame of the tenth.
#[test]
fn enter_behind_a_walk_acts_on_the_row_its_frame_shows() {
    let mut s = surface("board", "enter");
    (s.app.cursor_col, s.app.cursor_row) = (1, Some(0));
    s.frame();
    let mut waiting: VecDeque<Event> = vec![pressed(KeyCode::Down); 10].into();
    waiting.push_back(pressed(KeyCode::Char(' ')));
    let drawn_row = |s: &Subject| s.app.selected_ticket().map(|t| t.id);
    assert!(s.app.tick_reading(None, |_| Ok(waiting.pop_front())).unwrap());
    assert!(matches!(s.app.screen, Screen::Board), "not opened yet");
    assert_eq!(s.app.cursor_row, Some(10));
    let tenth = drawn_row(&s).unwrap();
    s.frame();
    s.app.tick_reading(None, |_| Ok(waiting.pop_front())).unwrap();
    assert!(matches!(s.app.screen, Screen::Ticket { ticket, .. } if ticket == tenth));
}

/// A pass has an end: input that never stops is drawn every so often, and
/// none of it is lost or reordered.
#[test]
fn input_that_keeps_coming_is_drawn_on_the_way() {
    let mut s = surface("conversation", "ends");
    let at = read_at(&mut s, 0);
    let max = s.app.preview.view.get().max;
    let notches = max / 3 - 5;
    let mut left = notches;
    let mut endless = |_| {
        left -= 1;
        Ok(Some(wheel(true, at)))
    };
    s.app.tick_reading(None, &mut endless).unwrap();
    assert_eq!(s.app.preview.view.get().offset, 256.min(notches) * 3, "so many and no more");
    assert!(s.app.input_waiting());

    // Out of time after its first, each pass takes one, and all are taken.
    let mut s = surface("conversation", "slow");
    let at = read_at(&mut s, 0);
    s.app.pass_for = Duration::ZERO;
    assert_eq!(s.run(&vec![wheel(true, at); 20], false), 20);
    assert_eq!(s.app.preview.view.get().offset, 60);
    // Unless a frame was drawn just now: they are 16 ms apart, no closer.
    s.app.frame_at = Some(Instant::now() + Duration::from_secs(60));
    assert_eq!(s.run(&vec![wheel(true, at); 20], false), 1);
    assert_eq!(s.app.preview.view.get().offset, 120);
}

/// The pointer stops where the wheel has moved the page: what it rests on is
/// what is drawn there now.
#[test]
fn the_hover_is_read_off_the_frame_the_pass_drew() {
    let mut s = surface("search", "hover");
    let at = cell_of(&s.app, s.size, |t| matches!(t, Target::Row(_)));
    let events: Vec<_> =
        (0..30).flat_map(|_| [pointer(MouseEventKind::Moved, at), wheel(true, at)]).collect();
    let mut waiting: VecDeque<Event> = events.into();
    assert!(s.app.tick_reading(None, |_| Ok(waiting.pop_front())).unwrap());
    assert!(waiting.is_empty(), "{} left, {:?}", waiting.len(), s.app.queued_event);
    let before = s.app.hover.get().map(|(t, _)| t);
    s.frame();
    assert!(s.app.tick_reading(None, |_| Ok(None)).unwrap(), "a frame for the hover");
    let Hit::Spot(there) = s.app.hits.borrow().at(at.0, at.1) else { panic!("a row is there") };
    let now = s.app.hover.get().map(|(t, _)| t);
    assert_eq!(now, Some(there.target));
    assert_ne!(now, before, "the list moved under it");
    assert!(!s.app.tick_reading(None, |_| Ok(None)).unwrap(), "once");
    // A key takes the hover down, and the frame after it does not put it back.
    let mut waiting: VecDeque<Event> =
        [pointer(MouseEventKind::Moved, at), pressed(KeyCode::Down)].into();
    s.app.tick_reading(None, |_| Ok(waiting.pop_front())).unwrap();
    s.frame();
    s.app.tick_reading(None, |_| Ok(None)).unwrap();
    assert_eq!(s.app.hover.get(), None);
}

/// Laying out what nobody sees waits for the input that is waiting, and is
/// taken up again after it.
#[test]
fn the_layout_ahead_waits_for_input() {
    let mut p = page_at("nav-ahead", SHORT, WIDE).0;
    turn_full(&mut p);
    let loose =
        |app: &App| app.page_composed.borrow().values().map(|c| c.loose_left).sum::<usize>();
    let left = loose(&p.app);
    assert!(left > 20, "{left}");
    p.app.page_ahead = Duration::from_secs(60);
    p.app.queued_event = Some(pressed(KeyCode::Char('j')));
    let (_, again) = crate::frame_clock::collect(|| p.frame());
    assert_eq!(loose(&p.app), left);
    assert!(again.is_some(), "the next frame is booked for it");
    p.app.queued_event = None;
    p.frame();
    assert!(loose(&p.app) < left);
}

/// Nothing the keymap gives these keys, on a surface whose steps share a
/// frame, does more than move.
#[test]
fn the_keys_a_pass_takes_only_move() {
    use mesimon_core::keymap::{Key, Scope, Verb};
    let keys = [Key::Up, Key::Down, Key::Char('j'), Key::Char('k'), Key::PageUp, Key::PageDown];
    let mut seen = 0;
    for scope in Scope::ALL.into_iter().filter(|s| crate::app::only_moves(*s)) {
        for b in keymap::chain(scope).into_iter().flat_map(keymap::bindings) {
            if b.keys.iter().any(|k| keys.contains(k)) {
                seen += 1;
                let moves = matches!(
                    b.verb,
                    Verb::CursorUp
                        | Verb::CursorDown
                        | Verb::CursorLeft
                        | Verb::ScrollDown
                        | Verb::ScrollUp
                        | Verb::PageDown
                        | Verb::PageUp
                        | Verb::CostWindow
                );
                assert!(moves && !b.mutates, "{scope:?}: {:?}", b.verb);
            }
        }
    }
    assert!(seen > 30, "{seen}");
    for scope in [Scope::Change, Scope::Input, Scope::Editor, Scope::Search, Scope::Remote] {
        assert!(!crate::app::only_moves(scope), "{scope:?}");
    }
}

/// Input that arrives while the board draws: `events`, one each `every`,
/// through the loop's own tick and terminal writer. `alone` is the board
/// before T-2153, one report a tick. Prints the time from the last report to
/// the last frame, and the rows the page moved between two frames.
fn time_input(p: &mut Page, what: &str, events: &[Event], every: Duration, alone: bool) {
    let size = p.size;
    let viewport = ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, size.0, size.1));
    let writer = crate::quiet::Quiet::new(std::io::sink());
    let mut terminal =
        Terminal::with_options(writer, ratatui::TerminalOptions { viewport }).unwrap();
    let mut draw = |app: &App| {
        crate::quiet::draw(&mut terminal, |f| crate::ui::draw(f, app)).unwrap();
    };
    draw(&p.app);
    let start = Instant::now();
    let arrives = |i: usize| start + every * i as u32;
    let (mut read, mut moved, mut last) = (0, Vec::new(), start);
    let mut at = p.app.preview.view.get().offset;
    let mut frames = 0;
    while read < events.len() || p.app.input_waiting() {
        let mut taken = 0;
        let dirty = p.app.tick_reading(None, |wait| {
            taken += 1;
            let due = events.get(read).map(|_| arrives(read));
            let now = Instant::now();
            if (alone && taken > 1) || due.is_none_or(|due| due > now + wait) {
                std::thread::sleep(if alone && taken > 1 { Duration::ZERO } else { wait });
                return Ok(None);
            }
            std::thread::sleep(due.unwrap().saturating_duration_since(now));
            read += 1;
            Ok(Some(events[read - 1].clone()))
        });
        if dirty.unwrap() {
            p.app.frame_at = Some(Instant::now());
            draw(&p.app);
            last = Instant::now();
            frames += 1;
            let now = p.app.preview.view.get().offset;
            if now != at {
                moved.push(now.abs_diff(at));
            }
            at = now;
        }
    }
    moved.sort();
    let pick = |part: usize| moved.get(moved.len() * part / 100).copied().unwrap_or(0);
    let after = last.saturating_duration_since(arrives(events.len() - 1));
    eprintln!(
        "{:<34} {:<6} {:>7.1} ms after the last of {:>3}, {frames:>3} frames, rows a frame: \
         median {:>3}, 90% {:>3}, most {:>3}",
        what,
        if alone { "before" } else { "after" },
        after.as_secs_f64() * 1e3,
        events.len(),
        pick(50),
        pick(90),
        moved.last().unwrap_or(&0),
    );
}

/// What a flick and a run of arrows cost on a long crown's page whose board
/// has two helpers, in the build under test:
/// `cargo test -p mesimon-tui --lib time_a_flick -- --ignored --nocapture`.
#[test]
#[ignore = "a timing harness, run by hand"]
fn time_a_flick() {
    use mesimon_core::helper::HelperDef;
    let mut p = page_at("nav-time", REAL, (200, 55)).0;
    let mut b = (*p.app.board).clone();
    b.mcp_tools = true;
    let prompt = |n: usize| -> String {
        "Read the diff against the brief, line by line.\n".repeat(n / 48 + 1).trim().into()
    };
    b.helpers = [("reviewer", 2_620), ("tester", 2_972)]
        .map(|(name, n)| HelperDef { id: name.into(), name: name.into(), text: prompt(n) })
        .to_vec();
    for n in 0..300 {
        let of = ulid_n(1 + n % 3);
        b.sessions.push(session(1_000 + n, of, SessionKind::Bash, SessionState::Sleeping));
    }
    p.refresh(b);
    p.app.page_ahead = Duration::from_millis(8);
    p.frame();
    let ticket = ulid_n(5);
    assert_eq!(p.app.helper_offers(ticket).len(), 2);
    let since = Instant::now();
    (0..1_000).for_each(|_| assert_eq!(p.app.helper_offers(ticket).len(), 2));
    eprintln!("helper_offers: {:?} a call, kept", since.elapsed() / 1_000);
    let since = Instant::now();
    (0..1_000).for_each(|_| assert_eq!(p.app.board.valid_helpers().len(), 2));
    eprintln!("helper_offers: {:?} a call, checked each time", since.elapsed() / 1_000);

    let pairs = |n: u16| -> Vec<Event> {
        let at = |i: u16| (20 + i % 60, 20);
        let two = move |i| [pointer(MouseEventKind::Moved, at(i)), wheel(false, at(i))];
        (0..n).flat_map(two).collect()
    };
    let wheels = |n: usize| vec![wheel(false, (20, 20)); n];
    let arrows = |n: usize| -> Vec<Event> {
        let code = |i| if i % 4 < 2 { KeyCode::Down } else { KeyCode::Up };
        (0..n).map(|i| pressed(code(i))).collect()
    };
    let ms = |ms: f64| Duration::from_secs_f64(ms / 1e3);
    let runs = [
        ("150 pairs, all at once", pairs(150), ms(0.0)),
        ("60 pairs, all at once", pairs(60), ms(0.0)),
        ("150 pairs in 1 s", pairs(150), ms(1_000.0 / 300.0)),
        ("150 wheel in 1 s", wheels(150), ms(1_000.0 / 150.0)),
        ("150 wheel in 0.5 s", wheels(150), ms(500.0 / 150.0)),
        ("150 wheel in 0.25 s", wheels(150), ms(250.0 / 150.0)),
        ("150 pairs in 0.5 s", pairs(150), ms(500.0 / 300.0)),
        ("60 pairs in 1 s", pairs(60), ms(1_000.0 / 120.0)),
        ("30 wheel in 1 s", wheels(30), ms(1_000.0 / 30.0)),
        ("16 arrows, all at once", arrows(16), ms(0.0)),
        ("30 arrows, all at once", arrows(30), ms(0.0)),
        ("60 arrows, all at once", arrows(60), ms(0.0)),
        ("60 arrows, 15 ms apart", arrows(60), ms(15.0)),
    ];
    for alone in [true, false] {
        let mut p = long_of(&format!("nav-time-{alone}"), (200, 55), false, 180).0;
        p.app.page_ahead = Duration::from_millis(8);
        on_session(&mut p);
        turn_full(&mut p);
        time_input(&mut p, "150 pairs right after tab", &pairs(150), ms(0.0), alone);
    }
    for (what, events, every) in runs {
        for alone in [true, false] {
            if what.contains("arrows") {
                select_hand_from_top(&mut p.app, 0);
            } else {
                on_session(&mut p);
                p.app.preview.jump(usize::MAX);
            }
            p.frame();
            time_input(&mut p, what, &events, every, alone);
        }
    }
}
