//! Rendering tests (06 §12 subset): golden layout snapshots over TestBackend,
//! the attn-provenance law, the SGR bans, and no-drawn-structure. Goldens live
//! in `testdata/golden/`; regenerate with `MESIMON_UPDATE_GOLDEN=1`.

use mesimon_core::board::{
    Board, Column, ColumnWidth, ExitReason, FailReason, Reason, SessionKind, SessionRecord,
    SessionState, StopReason, Ticket,
};
use mesimon_core::keymap::HeaderChip;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;
use unicode_width::UnicodeWidthStr;

use crate::app::{App, InputPurpose, Mode, Screen, SharingRow};
use crate::theme::{Flavor, Profile, Theme};

#[path = "tests/arrive.rs"]
mod arrive;
mod phase1_contract;
#[path = "tests/rail_shin.rs"]
mod rail_shin;
mod screen_ground;
#[path = "tests/stacked.rs"]
mod stacked;
#[path = "tests/terminal_comparison.rs"]
mod terminal_comparison;
#[path = "tests/tip.rs"]
mod tip;
#[path = "tests/wake.rs"]
mod wake;

fn ulid_n(n: u128) -> ulid::Ulid {
    ulid::Ulid(n)
}

fn uuid_n(n: u128) -> uuid::Uuid {
    uuid::Uuid::from_u128(n)
}

fn session(n: u128, ticket: ulid::Ulid, kind: SessionKind, state: SessionState) -> SessionRecord {
    let mut s = session_record(n, ticket, kind, state);
    // Deterministic age slot: epoch-adjacent timestamps always render `>1y`.
    s.state_changed_at = Some(1);
    s
}

fn session_record(
    n: u128,
    ticket: ulid::Ulid,
    kind: SessionKind,
    state: SessionState,
) -> SessionRecord {
    SessionRecord::new(uuid_n(n), kind, ticket, vec!["claude".into()], "/repo".into(), state)
}

fn ticket(n: u128, key: &str, title: &str, column: &str, order: &str) -> Ticket {
    Ticket {
        id: ulid_n(n),
        short_key: key.into(),
        title: title.into(),
        column: column.into(),
        order: order.into(),
        // Epoch-adjacent so the identity line's age renders a stable `>1y`.
        created_at: "1970-01-01T00:00:00Z".into(),
        created_by: String::new(),
        created_from: None,
        entered_at: None,
        previous_column: None,
        picked: None,
        woke_at: None,
        manual_merge: false,
        execution_policy: Default::default(),
        workspace_defaulted: false,
        asks_sent: 0,
        ask_baseline: 0,
        first_ask_ms: None,
        ask_landing_id: Some(String::new()),
        tier: None,
        import_origin: None,
        envelope: None,
        raised: None,
        open_hands: Vec::new(),
        closed_hands: Vec::new(),
        workspace: None,
        tags: Vec::new(),
        notes: Vec::new(),
        archived: None,
    }
}

/// The default 4-column board (D33i) with one card per interesting state.
fn fixture(waiting: bool) -> Board {
    let mut b = Board::default();
    for (i, name) in ["todo", "in progress", "review", "done"].iter().enumerate() {
        b.columns.push(Column::new(*name, format!("{i}")));
    }
    b.tickets.push(ticket(1, "T-1", "Decay treatments", "todo", "a"));
    b.tickets.push(ticket(2, "T-2", "Keymap validator", "todo", "b"));
    b.tickets.push(ticket(3, "T-3", "Fix OSC-11 detection", "in progress", "a"));
    b.tickets.push(ticket(4, "T-4", "Adopt drawer import", "in progress", "b"));
    b.tickets.push(ticket(5, "T-5", "Grapheme truncation", "review", "a"));
    b.tickets.push(ticket(6, "T-6", "Flaky e2e on runner", "review", "b"));
    b.tickets.push(ticket(7, "T-7", "Painted accent bar", "done", "a"));

    let t3 = ulid_n(3);
    b.sessions.push(session(31, t3, SessionKind::Claude, SessionState::Running));
    // A shell as the daemon actually records one: `Running` for the whole
    // life of its pane, because pane death is the only shell event there is.
    b.sessions.push(session(32, t3, SessionKind::Bash, SessionState::Running));
    if waiting {
        let mut s = session(
            41,
            ulid_n(4),
            SessionKind::Claude,
            SessionState::RequiresAction { reason: Reason::Permission },
        );
        s.waiting_since = Some(1);
        s.detail = Some("Bash(rm -rf node_modules)".into());
        b.sessions.push(s);
    } else {
        b.sessions.push(session(41, ulid_n(4), SessionKind::Claude, SessionState::Running));
    }
    b.sessions.push(session(
        51,
        ulid_n(5),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::EndTurn },
    ));
    b.sessions.push(session(
        61,
        ulid_n(6),
        SessionKind::Claude,
        SessionState::Failed { reason: FailReason::Server },
    ));
    b.sessions.push(session(71, ulid_n(7), SessionKind::Bash, SessionState::Sleeping));
    b
}

fn press(app: &mut App, c: char) {
    app.handle_key(KeyCode::Char(c), KeyModifiers::NONE).expect("key");
}

/// The link walk on every surface that picks (T-1192): `^n` forward, `^p`
/// back. On the page and in the transcript forward is bottom up, where the
/// newest words are (T-1231); the reader walks a note top down.
fn next_link(app: &mut App) {
    app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).expect("^n");
}

fn prev_link(app: &mut App) {
    app.handle_key(KeyCode::Char('p'), KeyModifiers::CONTROL).expect("^p");
}

/// A cell the pick pass painted as the live pick (T-1192): the words
/// inverted — in the page's ground on a lit one where the profile mixes
/// colour, SGR 7 where it cannot.
fn picked_cell(cell: &ratatui::buffer::Cell, theme: &crate::theme::Theme) -> bool {
    cell.modifier.contains(Modifier::REVERSED)
        || (theme.bg.is_some() && Some(cell.fg) == theme.bg && cell.bg != Color::Reset)
}

fn render(app: &App, w: u16, h: u16) -> Vec<String> {
    lines_of(&cells(app, w, h))
}

/// `{ }` on the ticket page, LANDED: a page turn is a glide, so the frame
/// after the press still shows the old rows. This dates the glide a full
/// `GLIDE` into the past, the way the composer's grow test pins its frames,
/// so a test reads the page the press asked for.
fn page(app: &mut App, c: char) {
    press(app, c);
    settle_preview(app);
}

fn settle_preview(app: &mut App) {
    if let Some(g) = app.preview.glide.get() {
        app.preview.glide.set(Some(crate::app::Glide {
            at: std::time::Instant::now() - crate::app::GLIDE,
            ..g
        }));
    }
}

fn lines_of(buffer: &ratatui::buffer::Buffer) -> Vec<String> {
    let area = buffer.area();
    let mut lines = Vec::new();
    for y in 0..area.height {
        let mut line = String::new();
        for x in 0..area.width {
            line.push_str(buffer[(x, y)].symbol());
        }
        lines.push(line.trim_end().to_string());
    }
    lines
}

fn cells(app: &App, w: u16, h: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("test terminal");
    terminal.draw(|f| super::draw(f, app)).expect("draw");
    terminal.backend().buffer().clone()
}

/// Check the rendered selection at each creation boundary and return its
/// position so the app test can compare successive frames.
pub(crate) fn assert_creation_frame(app: &App) -> (u16, u16) {
    let frame = cells(app, 120, 30);
    let lines = lines_of(&frame);
    // The last two rows are the footer, which also names a real selected ticket.
    let body = &lines[..lines.len() - 2];
    let title_cell = |title: &str| {
        let mut found = body.iter().enumerate().filter_map(|(y, line)| {
            let x = line.find(title)?;
            Some((line[..x].width() as u16, y as u16))
        });
        let at = found.next().expect("visible title");
        assert!(found.next().is_none(), "{title} appears twice:\n{}", lines.join("\n"));
        at
    };
    let pending = title_cell("New ticket title");
    let above = title_cell("Card above");
    assert!(pending.1 > above.1, "the new card stands at the column tail");
    assert_eq!(frame[pending].bg, app.theme.selected_bg.unwrap());
    assert_ne!(frame[above].bg, frame[pending].bg);
    pending
}

pub(crate) fn golden_pending_creation(app: &App) {
    golden("board_saving_ticket_120x30", &render(app, 120, 30));
}

/// A dialog row without its frame's left edge and the pad after it — what
/// the row itself begins with.
fn unframed(line: &str) -> &str {
    line.trim_start_matches([' ', '│', '|'])
}

fn golden(name: &str, lines: &[String]) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/golden");
    let path = dir.join(format!("{name}.txt"));
    let rendered = lines.join("\n") + "\n";
    if std::env::var_os("MESIMON_UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(&dir).expect("golden dir");
        std::fs::write(&path, &rendered).expect("write golden");
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing golden {name}; run with MESIMON_UPDATE_GOLDEN=1"));
    assert_eq!(rendered, want, "golden {name} drifted; review + MESIMON_UPDATE_GOLDEN=1");
}

/// The row of the agent's closed box (T-1156): its rule, a long run of
/// hyphens and nothing at its right end (T-1175).
fn box_rule(lines: &[String]) -> Option<usize> {
    lines.iter().position(|l| l.contains(&"-".repeat(40)))
}

fn app_graphite(board: Board) -> App {
    App::for_test(board, Theme::new(Flavor::Graphite, Profile::TrueColor))
}

/// The fixture with T-7 (done, sleeping bash) archived — off the board, in
/// the dialog, badge on its ticket page. Stable stamp so ages render `>1y`.
fn fixture_archived() -> Board {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(7)) {
        t.archived = Some(mesimon_core::board::Archived {
            at: "@100".into(),
            by: "local".into(),
            until: None,
            needs_you: false,
        });
    }
    b
}

/// The archived fixture with T-7's archive carrying a deadline (T-74): a
/// snooze, waking in the year 2100 so the row reads a stable `wakes in >1y`.
fn fixture_snoozed() -> Board {
    let mut b = fixture_archived();
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(7)) {
        t.archived = Some(mesimon_core::board::Archived {
            at: "@100".into(),
            by: "local".into(),
            until: Some("@4102444800".into()),
            needs_you: true,
        });
    }
    b
}

/// The calm fixture with T-4 back from a snooze that asked to be lit — no
/// session on it at all, so whatever attn appears is the ticket's own.
fn fixture_woke() -> Board {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(4)) {
        t.woke_at = Some("@100".into());
    }
    b
}

/// The calm fixture with T-5's agent asking for a person (T-107): its turn
/// is over (`Idle{EndTurn}`, so the card would wear the done mark) and the
/// hand is up, which is exactly the pair the tool exists to tell apart.
fn fixture_raised() -> Board {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(5)) {
        t.raised = Some(mesimon_core::board::Raised {
            for_crown: false,
            at: "@100".into(),
            by: "agent:00000000-0000-0000-0000-000000000000".into(),
            reason: "Auth0 or cookie?".into(),
        });
    }
    b
}

/// Install a deterministic diff view on ticket 3 and enter `Screen::Diff`.
/// Seeded directly: FakeTransport's snapshot carries no worktrees, so the
/// TICKET target's `v` entry path dead-ends in tests. (The checkout target's
/// does not — see `board_v_opens_the_checkout_diff`.)
fn install_diff(app: &mut App) {
    use mesimon_core::diff::{FileDiff, FileEntry, Hunk, HunkLine, Render, Sign};
    let entry = |path: &str, status: &str, adds: Option<u32>, dels: Option<u32>| FileEntry {
        path: path.into(),
        old_path: None,
        status: status.into(),
        old_mode: "100644".into(),
        new_mode: "100644".into(),
        old_blob: "a".repeat(40),
        new_blob: "b".repeat(40),
        adds,
        dels,
        dirty: false,
        untracked: false,
    };
    let mut files = vec![
        entry("src/auth/callback.ts", "M", Some(3), Some(1)),
        entry("img/logo.bin", "M", None, None),
        entry("tool.sh", "M", Some(0), Some(0)),
        entry(".env.local", "", None, None),
    ];
    files[0].dirty = true;
    files[3].untracked = true;
    let text_hunks = vec![
        Hunk {
            old_start: 18,
            old_len: 3,
            new_start: 18,
            new_len: 4,
            header: "export async function handleCallback(".into(),
            lines: vec![
                HunkLine { sign: Sign::Ctx, old_ln: Some(18), new_ln: Some(18), text: "  const code = url.searchParams.get('code')".into() },
                HunkLine { sign: Sign::Del, old_ln: Some(19), new_ln: None, text: "  const t = await exchange(code)".into() },
                HunkLine { sign: Sign::Add, old_ln: None, new_ln: Some(19), text: "  const verifier = sessionStore.take(state) // a deliberately long line that soft-wraps at every pane width so the continuation gutter earns its keep".into() },
                HunkLine { sign: Sign::Add, old_ln: None, new_ln: Some(20), text: "  const t = await exchange(code, verifier)\r".into() },
                HunkLine { sign: Sign::Ctx, old_ln: Some(20), new_ln: Some(21), text: "  return persist(t)".into() },
            ],
        },
        Hunk {
            old_start: 41,
            old_len: 2,
            new_start: 43,
            new_len: 3,
            header: "function persist(token: Token) {".into(),
            lines: vec![
                HunkLine { sign: Sign::Ctx, old_ln: Some(41), new_ln: Some(43), text: "  const enc = seal(token)".into() },
                HunkLine { sign: Sign::Add, old_ln: None, new_ln: Some(44), text: "  metrics.increment('auth.callback.ok')".into() },
            ],
        },
    ];
    let fd = |path: &str, render: Render, hunks: Vec<Hunk>| FileDiff {
        path: path.into(),
        old_path: None,
        render,
        hunks,
    };
    let mut cache = std::collections::HashMap::new();
    cache.insert(
        "src/auth/callback.ts".to_string(),
        fd("src/auth/callback.ts", Render::Text, text_hunks),
    );
    cache.insert("img/logo.bin".to_string(), fd("img/logo.bin", Render::Binary, vec![]));
    cache.insert(
        "tool.sh".to_string(),
        fd(
            "tool.sh",
            Render::ModeOnly { old_mode: "100644".into(), new_mode: "100755".into() },
            vec![],
        ),
    );
    app.worktrees = vec![mesimon_core::command::WorktreeItem {
        ticket: ulid_n(3),
        branch: "msmn/T-3-fix-osc-11-detection".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-3-fix-osc-11-detection".into()),
        repos: vec![],
    }];
    app.diff = Some(crate::app::DiffState {
        commits: false,
        target: mesimon_core::command::DiffTarget::Ticket { id: ulid_n(3) },
        rail_idx: 0,
        branch: "msmn/T-3-fix-osc-11-detection".into(),
        base_oid: "a1b2c3d4".repeat(5),
        branch_oid: "b".repeat(40),
        files,
        file_idx: 0,
        pager: crate::app::Pager::default(),
        marquee: std::cell::Cell::new(None),
        density: 3,
        cache: cache.into_iter().map(|(k, v)| (k, std::rc::Rc::new(v))).collect(),
        body: std::cell::RefCell::new(None),
        z_armed: false,
        swap: false,
        worktree_present: true,
        commit_idx: 0,
        from_list: None,
    });
    app.screen = Screen::Diff;
}

/// The same screen on the board's own checkout (T-221): no ticket, no
/// worktree, and an untracked row that opens like any other add.
fn install_checkout_diff(app: &mut App) {
    use mesimon_core::diff::{FileDiff, FileEntry, Hunk, HunkLine, Render, Sign};
    let entry = |path: &str, status: &str, adds: u32, dels: u32, untracked: bool| FileEntry {
        path: path.into(),
        old_path: None,
        status: status.into(),
        old_mode: if untracked { "000000".into() } else { "100644".into() },
        new_mode: "100644".into(),
        old_blob: if untracked { String::new() } else { "a".repeat(40) },
        new_blob: "0".repeat(40),
        adds: Some(adds),
        dels: Some(dels),
        // Everything in a checkout diff is uncommitted; only `untracked` says
        // anything the row does not already say.
        dirty: true,
        untracked,
    };
    let files = vec![
        entry("crates/mesimon-tui/src/ui/diff.rs", "M", 12, 3, false),
        entry("AGENTS.md", "A", 2, 0, true),
    ];
    let line =
        |sign, old_ln, new_ln, text: &str| HunkLine { sign, old_ln, new_ln, text: text.into() };
    let mut cache = std::collections::HashMap::new();
    cache.insert(
        "crates/mesimon-tui/src/ui/diff.rs".to_string(),
        FileDiff {
            path: "crates/mesimon-tui/src/ui/diff.rs".into(),
            old_path: None,
            render: Render::Text,
            hunks: vec![Hunk {
                old_start: 70,
                old_len: 3,
                new_start: 70,
                new_len: 4,
                header: " fn draw".into(),
                lines: vec![
                    line(Sign::Ctx, Some(70), Some(70), "    let n = d.files.len();"),
                    line(Sign::Del, Some(71), None, "    let base8 = d.base_oid;"),
                    line(Sign::Add, None, Some(71), "    let against = \"uncommitted\";"),
                ],
            }],
        },
    );
    cache.insert(
        "AGENTS.md".to_string(),
        FileDiff {
            path: "AGENTS.md".into(),
            old_path: None,
            render: Render::Text,
            hunks: vec![Hunk {
                old_start: 0,
                old_len: 0,
                new_start: 1,
                new_len: 2,
                header: String::new(),
                lines: vec![
                    line(Sign::Add, None, Some(1), "# Agents"),
                    line(Sign::Add, None, Some(2), "This repo is driven by mesimon."),
                ],
            }],
        },
    );
    app.diff = Some(crate::app::DiffState {
        commits: false,
        target: mesimon_core::command::DiffTarget::Checkout,
        rail_idx: 0,
        branch: "main".into(),
        base_oid: "c1d2e3f4".repeat(5),
        branch_oid: String::new(),
        files,
        file_idx: 0,
        pager: crate::app::Pager::default(),
        marquee: std::cell::Cell::new(None),
        density: 3,
        cache: cache.into_iter().map(|(k, v)| (k, std::rc::Rc::new(v))).collect(),
        body: std::cell::RefCell::new(None),
        z_armed: false,
        swap: false,
        worktree_present: true,
        commit_idx: 0,
        from_list: None,
    });
    app.screen = Screen::Diff;
}

/// Three deterministic releases on the RELEASES screen, `v0.9.0-alpha.3`
/// being "this build". Seeded directly rather than parsed from the real
/// `CHANGELOG.md`, which changes every release and would drift every golden
/// with it; `test_real_changelog_reads_lawfully` walks the real one.
fn install_releases(app: &mut App) {
    use mesimon_core::relnotes::Release;
    let rel = |tag: &str, date: &str, body: &str| Release {
        tag: tag.into(),
        date: date.into(),
        body: body.into(),
    };
    let releases = vec![
        rel(
            "v0.9.0-alpha.3",
            "2026-09-04",
            "- **The board reads its own release notes.** The Esc menu's `Release notes` row \
             opens the changelog the binary was built with, newest first, one band per \
             release, with `this build` on the entry you are running.\n\n- **A card's age \
             is time in column.** It was the newest session state change, which reset on \
             every hook — so a ticket that had sat in review for a week read `2m` after a \
             single prompt.\n\n- **Smaller.** `n N` step between releases; `{ }` page; a \
             long entry keeps its band pinned while its notes scroll under it.",
        ),
        rel(
            "v0.9.0-alpha.2",
            "2026-09-02",
            "- **Shift+Enter asks the agent from the board.** On a ticket with a live claude \
             pane it opens a one-line field under the card; Enter sends and stays.\n\n\
             - **Paths in a shell pane keep their shape:**\n\n  ```\n  mesimon exec --env \
             <file> -- claude --settings <hooks>\n  ```\n\n  and the pid stays the agent's.",
        ),
        rel(
            "v0.9.0-alpha.1",
            "2026-09-01",
            "- **First alpha.** A board, a daemon, a private tmux. Alphas can and will change \
             state-file formats; when they do, the old file is preserved, never overwritten.",
        ),
    ];
    app.releases = Some(crate::app::ReleasesState::new(releases, "v0.9.0-alpha.3"));
    app.screen = Screen::Releases;
}

// ---- goldens ---------------------------------------------------------------

#[test]
fn only_visible_card_clocks_wake_the_board() {
    let mut b = fixture(false);
    b.sessions.clear();
    for i in 8..48 {
        b.tickets.push(ticket(i, "T-extra", "Short", "todo", &format!("z{i:02}")));
    }
    b.sessions.push(session(100, ulid_n(47), SessionKind::Claude, SessionState::Running));
    let mut app = app_graphite(b);
    let next = |app: &App| crate::frame_clock::collect(|| render(app, 120, 30)).1;
    for view in [crate::prefs::BoardView::Columns, crate::prefs::BoardView::Table] {
        app.prefs.board_view = view;
        assert_eq!(next(&app), None, "a spinner below the viewport stays asleep");
        app.board_mut().sessions[0].ticket = ulid_n(1);
        assert!(next(&app).is_some_and(|d| d <= std::time::Duration::from_millis(100)));
        app.board_mut().sessions[0].ticket = ulid_n(47);
    }
    assert!(app.on_event(ratatui::crossterm::event::Event::Resize(100, 28)).unwrap());
}

#[test]
fn an_unfocused_board_turns_its_spinner_slower_and_never_stops_it() {
    use ratatui::crossterm::event::Event;
    let mut b = fixture(false);
    b.sessions.clear();
    b.sessions.push(session(100, ulid_n(1), SessionKind::Claude, SessionState::Running));
    let mut app = app_graphite(b);
    let next = |app: &App| crate::frame_clock::collect(|| render(app, 120, 30)).1;
    let ms = std::time::Duration::from_millis;
    assert_eq!(next(&app), Some(ms(crate::glyphs::SPIN_STEP_MS)));
    app.on_event(Event::FocusLost).unwrap();
    assert_eq!(next(&app), Some(ms(crate::app::UNFOCUSED_STEP_MS)), "slower, still asked");
    app.on_event(Event::FocusGained).unwrap();
    assert_eq!(next(&app), Some(ms(crate::glyphs::SPIN_STEP_MS)), "full pace on return");
}

#[test]
fn golden_repeated_asks_on_a_closed_work_card() {
    let mut b = fixture(false);
    b.columns[1].settings.on_done = Some("review".into());
    b.columns[2].settings.on_working = Some("in progress".into());
    let ticket = b.ticket_mut(ulid_n(3)).unwrap();
    ticket.asks_sent = 3;
    ticket.first_ask_ms = Some(mesimon_core::clock::now_ms() - 92 * 60_000);
    let mut app = app_graphite(b);
    app.costs.push(mesimon_core::cost::TicketCost {
        ticket: ulid_n(3),
        usd: 26.37,
        ..Default::default()
    });
    let lines = render(&app, 80, 24);
    assert!(lines.iter().any(|line| line.contains("3 asks · 1h · ~$26")));
    golden("board_repeated_asks_80x24", &lines);
}

#[test]
fn repeated_asks_yields_to_the_hand_fresh_reply_and_remote_holder() {
    let id = ulid_n(5);
    let mut b = fixture_raised();
    b.columns[1].settings.on_done = Some("review".into());
    b.columns[2].settings.on_working = Some("in progress".into());
    let t = b.ticket_mut(id).unwrap();
    t.asks_sent = 3;
    t.first_ask_ms = Some(mesimon_core::clock::now_ms() - 92 * 60_000);
    let mut app = app_graphite(b);
    let frame = |app: &App| render(app, 120, 30).join("\n");
    let check = |app: &App, priority: &str| {
        let text = frame(app);
        assert!(text.contains(priority), "{text}");
        assert!(!text.contains("3 asks"), "{text}");
    };
    check(&app, "Auth0 or cookie?");
    app.board_mut().ticket_mut(id).unwrap().raised = None;
    assert!(frame(&app).contains("3 asks"));
    app.seed_pref(|p| p.new_replies = true);
    app.board_mut().crown = Some(ulid_n(3));
    app.crown_said.insert(
        id,
        mesimon_core::command::CrownSaid {
            ticket: id,
            words: "Reading the verdict".into(),
            at_ms: 1,
        },
    );
    check(&app, "Reading the verdict");
    app.crown_said.clear();
    app.team = app_seat_runs().team;
    check(&app, "Desk · asleep");
}

#[test]
fn golden_calm_board_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    golden("board_calm_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_waiting_board_120() {
    let mut app = app_graphite(fixture(true));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    golden("board_waiting_120x30", &render(&app, 120, 30));
}

/// A Hebrew key on the board (T-458): the footer's hints give way to the
/// pause's sentence, whole at 80 columns, and nothing else on the board
/// moves.
#[test]
fn golden_layout_pause_board_80() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    press(&mut app, 'ח');
    let lines = render(&app, 80, 24);
    let footer = lines.last().expect("a footer row");
    assert!(
        footer.trim_end().ends_with("keys paused ∙ esc dismisses"),
        "the sentence fits whole: {footer}"
    );
    golden("board_layout_pause_80x24", &lines);
}

/// Every no from the layout pause flashes the footer in the pending
/// delete's treatment — lit, dark, lit — and then the sentence rests bold
/// on the ordinary band (T-458). A dropped key starts it over.
#[test]
fn test_layout_pause_flashes_the_footer() {
    let mut app = app_graphite(fixture(false));
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let lit_bg = theme.delete_row().bg.expect("truecolor tints the delete row");
    let footer_bg = |app: &App| cells(app, 80, 24)[(1, 23)].bg;
    let seed = |app: &mut App, ms: u64| {
        app.layout_flash = Some(std::time::Instant::now() - std::time::Duration::from_millis(ms));
    };
    press(&mut app, 'ח');
    assert_eq!(footer_bg(&app), lit_bg, "the first no is lit at once");
    assert!(app.animating(), "a flash asks for fast frames");
    seed(&mut app, 500);
    let rest_bg = footer_bg(&app);
    assert_ne!(rest_bg, lit_bg, "then dark");
    seed(&mut app, 900);
    assert_eq!(footer_bg(&app), lit_bg, "then lit again");
    seed(&mut app, 1300);
    assert_eq!(footer_bg(&app), rest_bg, "then it rests");
    assert!(!app.animating(), "a settled flash no longer asks for fast frames");
    let cell = &cells(&app, 80, 24)[(1, 23)];
    assert!(cell.modifier.contains(Modifier::BOLD), "resting, still bold");
    press(&mut app, '/');
    assert_eq!(footer_bg(&app), lit_bg, "a dropped key is a new no");
    seed(&mut app, 1300);
    press(&mut app, 'j');
    assert!(app.keys_paused().is_none());
    assert!(!app.layout_flash_lit(), "an English letter ends it, flash and all");
}

/// The first `d` on a column's header flashes the header row the way it
/// flashes a doomed card (T-775): the diff's deleted-line ground under an
/// `err` name, until the second `d` or a stray key.
#[test]
fn test_armed_column_delete_flashes_the_header() {
    let mut app = app_graphite(fixture(false));
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    const HEAD: u16 = 2; // under the title bar and its blank row
    let lit_bg = theme.delete_row().bg.expect("truecolor tints the delete row");
    let lit = |app: &App| {
        let buf = cells(app, 120, 30);
        (0..120).filter(|&x| buf[(x, HEAD)].bg == lit_bg).count()
    };
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    press(&mut app, 'k');
    assert!(app.on_column_header());
    assert_eq!(lit(&app), 0, "a header at rest is not tinted");
    press(&mut app, 'd');
    assert!(lit(&app) > 0, "the armed header is lit at once");
    let buf = cells(&app, 120, 30);
    let name = (0..120).find(|&x| buf[(x, HEAD)].symbol() != " " && buf[(x, HEAD)].bg == lit_bg);
    let name = name.expect("the header's name is on the tint");
    assert_eq!(buf[(name, HEAD)].fg, theme.err_text().fg.expect("err has a colour"), "in err");
    press(&mut app, 'x');
    assert_eq!(lit(&app), 0, "a stray key cancels the flash");
}

/// A raised hand (T-107): the mark replaces the done mark on the card, and
/// the cursor card carries the agent's own sentence in the context row the
/// snooze preset and the owed row share.
#[test]
fn golden_raised_board_120() {
    let mut app = app_graphite(fixture_raised());
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains("!1"), "the header counts it: {}", lines[0]);
    assert!(
        lines.iter().any(|l| l.contains("Auth0 or cookie?")),
        "the cursor card says why: {lines:?}"
    );
    golden("board_raised_120x30", &lines);
}

/// The cursor card's hand, whole, above the row that names the card
/// (T-888): a card cuts the sentence to its column, the hand row wraps it
/// to the frame, in the needs-you colour while the hand is up.
#[test]
fn the_cursor_cards_hand_is_read_whole_above_its_name() {
    let long = "Two ways to keep the session: an Auth0 tenant with its hosted login, or \
                a signed cookie the daemon mints. The tenant costs a monthly plan and a \
                redirect on every phone pairing; the cookie costs a key rotation we would \
                own and a migration for the boards already paired. Both pass the current \
                tests. Which one should the board use, and should the old pairings be \
                kept or asked to pair again?";
    assert!(long.len() <= mesimon_core::board::RAISE_REASON_MAX_BYTES, "{}", long.len());
    assert!(long.len() > 360, "the test is about a reason near the cap");
    let mut b = fixture_raised();
    b.tickets.iter_mut().find(|t| t.id == ulid_n(5)).unwrap().raised.as_mut().unwrap().reason =
        long.into();
    for flavor in Flavor::ALL {
        let theme = Theme::new(flavor, Profile::TrueColor);
        let attn = theme.attn;
        let mut app = App::for_test(b.clone(), theme);
        app.cursor_col = 2;
        app.cursor_row = Some(0);
        let lines = render(&app, 80, 30);
        let name = lines.iter().position(|l| l.contains("T-5 Grapheme")).expect("the hover row");
        let first = lines.iter().position(|l| l.starts_with(" ! Two ways")).expect("the hand row");
        assert!(first < name, "{flavor:?}: the hand sits above the card's name");
        let said: Vec<&str> = lines[first..name].iter().map(|l| l[3..].trim_end()).collect();
        assert_eq!(said.join(" "), long, "{flavor:?}: every word, wrapped");
        let buf = cells(&app, 80, 30);
        assert_eq!(buf[(3, first as u16)].fg, attn, "{flavor:?}: the words wear attn");
    }
    // Off the card, no row: the board keeps its rows.
    let mut app = app_graphite(b);
    app.cursor_col = 0;
    let lines = render(&app, 80, 30);
    assert!(!lines.iter().any(|l| l.starts_with(" ! ")), "{lines:?}");
}

/// A lowered hand keeps its words on the hand row for a few minutes
/// (T-888), behind `¡` and in the needs-you colour faded: the pane that lowered it was
/// where the person went to answer, not where they read it.
#[test]
fn a_lowered_hand_stays_quiet_on_the_hand_row() {
    let mut lowered = fixture_raised();
    for t in &mut lowered.tickets {
        t.raised = None;
    }
    for flavor in Flavor::ALL {
        let theme = Theme::new(flavor, Profile::TrueColor);
        let attn = theme.attn;
        let mut app = App::for_test(lowered.clone(), theme);
        app.cursor_col = 2;
        app.cursor_row = Some(0);
        app.lowered.insert(
            ulid_n(5),
            crate::app::LoweredHand {
                reason: "Auth0 or cookie?".into(),
                at_ms: mesimon_core::clock::now_ms(),
            },
        );
        let lines = render(&app, 120, 30);
        let row = lines.iter().position(|l| l.starts_with(" ¡ Auth0 or cookie?")).expect("kept");
        let buf = cells(&app, 120, 30);
        for x in 0..120u16 {
            assert_ne!(buf[(x, row as u16)].fg, attn, "{flavor:?}: a lowered hand is calm");
        }
        let faded = app.theme.attn_faded().fg.expect("a colour");
        assert_eq!(buf[(3, row as u16)].fg, faded, "{flavor:?}: in needs-you, faded");
        assert!(!lines[0].contains("!1"), "{flavor:?}: and is not counted");
        app.lowered.get_mut(&ulid_n(5)).unwrap().at_ms -= crate::app::LOWERED_HAND_MS;
        let lines = render(&app, 120, 30);
        assert!(!lines.iter().any(|l| l.contains("Auth0")), "{flavor:?}: until it is old");
    }
}

#[test]
fn a_failed_codex_resume_is_visible_on_the_card_until_dismissed() {
    let mut board = fixture(false);
    let mut failed = session(
        11,
        ulid_n(1),
        SessionKind::Codex,
        SessionState::Exited { reason: ExitReason::Crashed },
    );
    failed.detail = Some(mesimon_core::board::CODEX_RESUME_FAILED.into());
    board.sessions.push(failed);
    let mut app = app_graphite(board);
    let visible = |app: &App| {
        render(app, 240, 30).join("\n").contains(mesimon_core::board::CODEX_RESUME_FAILED)
    };
    assert!(visible(&app), "{}", render(&app, 240, 30).join("\n"));
    app.board_mut()
        .sessions
        .iter_mut()
        .find(|s| s.ticket == ulid_n(1))
        .unwrap()
        .set_state(SessionState::Exited { reason: ExitReason::Dismissed });
    assert!(!visible(&app));
}

/// The sentence is every raised card's (T-865), not the cursor card's
/// alone: a resting card says why under its title, in the needs-you
/// colour, for as long as the hand is up — and nothing once it is down.
#[test]
fn a_resting_raised_card_says_why_in_the_needs_you_colour() {
    for flavor in Flavor::ALL {
        let theme = Theme::new(flavor, Profile::TrueColor);
        let attn = theme.attn;
        let mut app = App::for_test(fixture_raised(), theme);
        app.cursor_col = 0; // the cursor is not on the raised card
        let lines = render(&app, 120, 30);
        let title = lines.iter().position(|l| l.contains("Grapheme truncation")).unwrap();
        let x = lines[title + 1].find("Auth0 or cookie?").expect("the reason under the title");
        let x = lines[title + 1][..x].chars().count() as u16;
        let buf = cells(&app, 120, 30);
        assert_eq!(buf[(x, title as u16 + 1)].fg, attn, "{flavor:?}: the reason wears attn");
    }
    let mut app = app_graphite(fixture_raised());
    app.cursor_col = 0;
    golden("board_raised_resting_120x30", &render(&app, 120, 30));
    let mut lowered = fixture_raised();
    for t in &mut lowered.tickets {
        t.raised = None;
    }
    let mut app = app_graphite(lowered);
    app.cursor_col = 0;
    let lines = render(&app, 120, 30);
    assert!(!lines.iter().any(|l| l.contains("Auth0")), "a lowered hand takes its words");
}

/// The same hand from the ticket page: the state row says who asked, when,
/// and what they asked. The page is where it is answered, and the mark is
/// lowered on the way OUT, so the row is still here while it is being read.
#[test]
fn golden_ticket_raised_120() {
    let mut app = app_graphite(fixture_raised());
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    // Phase 1: the hand is a conversation row, not the state row's.
    let head = lines
        .iter()
        .position(|l| l.contains("! claude raised a hand"))
        .unwrap_or_else(|| panic!("{lines:#?}"));
    assert!(lines[head + 1].contains("Auth0 or cookie?"), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("agent asked")), "{lines:?}");
    golden("ticket_raised_120x30", &lines);
}

/// An Esc-interrupted agent on an otherwise sessionless card: the card
/// carries `⊘` where it used to carry nothing (2026-09-04).
#[test]
fn golden_interrupted_board_120() {
    let mut b = fixture(false);
    b.sessions.push(session(
        21,
        ulid_n(2),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::Interrupted },
    ));
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    golden("board_interrupted_120x30", &render(&app, 120, 30));
}

/// An agent idle at its composer with background tasks running (T-599):
/// the cursor card says how many and since when — `idle ∙ 3 tasks ∙ >1y`
/// at the fixture's epoch-adjacent stamp. The glyph is unchanged: the
/// tasks are running, and the board decides nothing about them.
#[test]
fn golden_tasks_running_board_120() {
    let mut b = fixture(false);
    let mut s = session(
        21,
        ulid_n(2),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::Background },
    );
    s.tasks_running = Some(3);
    b.sessions.push(s);
    let mut app = app_graphite(b);
    app.cursor_col = 0;
    app.cursor_row = Some(1);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("idle ∙ 3 tasks ∙ >1y")), "{lines:?}");
    golden("board_tasks_running_120x30", &lines);
}

/// A background command's park, demoted to `Idle{Monitoring}` at ten
/// minutes (T-944): the card still counts the task, and its age runs from
/// the stretch's start (`tasks_since`), not from the demote's restamp.
#[test]
fn a_demoted_park_keeps_its_task_count_and_its_age() {
    let mut b = fixture(false);
    let mut s = session(
        21,
        ulid_n(2),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::Monitoring },
    );
    s.tasks_running = Some(1);
    s.state_changed_at = Some(1_000_000 - 3 * 60_000);
    s.tasks_since = Some(1_000_000 - 13 * 60_000);
    b.sessions.push(s);
    let mut app = app_graphite(b);
    app.now = || 1_000_000;
    assert_eq!(app.tasks_row(ulid_n(2)).as_deref(), Some("idle ∙ 1 task ∙ 13m"));
}

/// A seat compacting its conversation (T-894): the card wears the slow
/// press in place of the done mark, and its activity row says what the
/// seat is doing. The state under it is the finished turn, which stayed.
#[test]
fn golden_compacting_board_120() {
    let mut b = fixture(false);
    let mut s = session(
        21,
        ulid_n(2),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::EndTurn },
    );
    s.compacting = true;
    b.sessions.push(s);
    let mut app = app_graphite(b);
    app.cursor_col = 0;
    app.cursor_row = Some(1);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("● compacting context")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains('⠿')), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("✓ Keymap")), "the done mark gives way: {lines:?}");
    golden("board_compacting_120x30", &lines);
}

/// The same seat on its ticket page: the preview's row says it, and the
/// rail's glyph is the press.
#[test]
fn golden_ticket_compacting_120() {
    let mut b = fixture(false);
    let mut s = session(
        21,
        ulid_n(2),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::EndTurn },
    );
    s.compacting = true;
    b.sessions.push(s);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(2), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("● compacting context")), "{lines:?}");
    golden("ticket_compacting_120x30", &lines);
}

/// A `!` command at an idle seat's prompt (T-1106): the transcript holds
/// nothing of it until it ends, so the step row reads it off the pane's
/// process as the person typed it, and the card spins (T-707). A command
/// wider than the card is cut, and only its first line is drawn.
#[test]
fn golden_bash_mode_command_board_120() {
    let mut b = fixture(false);
    let mut s = session(
        21,
        ulid_n(2),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::EndTurn },
    );
    s.foreground = Some("sleep 30".into());
    b.sessions.push(s);
    let mut app = app_graphite(b);
    app.cursor_col = 0;
    app.cursor_row = Some(1);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("● ! sleep 30")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("✓ Keymap")), "the done mark gives way: {lines:?}");
    golden("board_bash_mode_120x30", &lines);

    let long = "cargo test --workspace --all-targets -- --nocapture 2>&1 | tee /tmp/out\nexit";
    app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(21)).unwrap().foreground =
        Some(long.into());
    let lines = render(&app, 120, 30);
    let row = lines.iter().find(|l| l.contains("● ! cargo test")).expect("the step row");
    assert!(!row.contains("tee") && !row.contains("exit"), "cut to the card, one line: {row}");
}

#[test]
fn golden_move_ghost_120() {
    let mut app = app_graphite(fixture(false));
    app.mode = Mode::Move { ticket: ulid_n(3), col: 2, idx: 0, grab: '>', home: (1, 0) };
    golden("board_move_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_empty_board_120() {
    let mut b = Board::default();
    for (i, name) in ["todo", "in progress", "review", "done"].iter().enumerate() {
        b.columns.push(Column::new(*name, format!("{i}")));
    }
    let app = app_graphite(b);
    golden("board_empty_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_spine_100() {
    let mut app = app_graphite(fixture(true));
    app.cursor_col = 0;
    golden("board_spine_100x24", &render(&app, 100, 24));
}

#[test]
fn golden_archived_board_120() {
    // T-7 gone from done, header counts 6, the archive offer in the header.
    let mut app = app_graphite(fixture_archived());
    app.resources.archive_tickets = 1;
    golden("board_archived_120x30", &render(&app, 120, 30));
}

/// The `?` overlay, the surface the audit found missing. It is rendered from
/// the keymap, so this golden is also a picture of what the board can do.
#[test]
fn golden_help_overlay_120() {
    let mut app = app_graphite(fixture(true));
    app.cursor_col = 1;
    app.help = true;
    golden("help_board_120x30", &render(&app, 120, 30));
}

/// The same overlay on the ticket screen lists a different set — the proof
/// that it answers "here", not "in general".
#[test]
fn golden_help_ticket_120() {
    let mut app = app_graphite(fixture(true));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.help = true;
    golden("help_ticket_120x30", &render(&app, 120, 30));
}

/// T-535: the overlay lays its groups side by side whenever the width allows,
/// not only once one column runs out of rows. On an 80x24 ticket page one
/// column was 24 rows and lost its last group under a `~`; side by side, every
/// group shows and nothing is cut.
#[test]
fn help_groups_sit_side_by_side_when_they_fit() {
    let mut app = app_graphite(fixture(true));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.help = true;
    let lines = render(&app, 80, 24);
    let titles = ["MOVE AROUND", "TICKETS", "SESSIONS", "APP"];
    for title in titles {
        assert!(
            lines.iter().any(|l| l.contains(title)),
            "{title:?} is missing:\n{}",
            lines.join("\n")
        );
    }
    assert!(
        lines.iter().any(|l| titles.iter().filter(|t| l.contains(*t)).count() >= 2),
        "two groups share a row:\n{}",
        lines.join("\n")
    );
    assert!(!lines.iter().any(|l| l.contains("│   ~")), "nothing is cut:\n{}", lines.join("\n"));
}

/// The armed archive chord: the footer becomes the chord's own scope and
/// names the key still to press. The resting hint said only `a`.
#[test]
fn golden_archive_armed_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE).unwrap();
    let lines = render(&app, 120, 30);
    // Armed, and saying so — not silently waiting.
    assert!(
        lines.last().is_some_and(|l| l.contains("archives")),
        "the armed state must say what the next press does: {:?}",
        lines.last()
    );
    golden("board_archive_armed_120x30", &lines);
}

/// The armed snooze chord (T-74): the footer is the chord's scope naming
/// the ring and the pick, and the card opens with the preset on a row of
/// its own. A second `z` walks the ring — the row and the footer move
/// together.
#[test]
fn golden_snooze_armed_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE).unwrap();
    let lines = render(&app, 120, 30);
    assert!(
        lines.last().is_some_and(|l| l.contains("enter snooze 1h")),
        "the armed state must name the pick: {:?}",
        lines.last()
    );
    assert!(
        lines.iter().any(|l| l.contains("snooze 1h")),
        "the card must carry the preset while armed"
    );
    golden("board_snooze_armed_120x30", &lines);
    app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE).unwrap();
    let lines = render(&app, 120, 30);
    assert!(lines.last().is_some_and(|l| l.contains("enter snooze 4h")), "{:?}", lines.last());
    assert!(lines.iter().any(|l| l.contains("snooze 4h")));
}

/// The archived dialog with a snoozed row: it says when the ticket comes
/// back where a plain archive says how long it has been gone.
#[test]
fn golden_archived_snoozed_120() {
    let mut app = app_graphite(fixture_snoozed());
    app.mode = Mode::Archived { idx: 0 };
    // The archived tickets come on their own ask, as the loop makes it (T-842).
    app.poll_archive();
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("wakes in >1y")),
        "the snoozed row must say when it wakes"
    );
    golden("archived_snoozed_120x30", &lines);
    // And the ticket page says the same beside its archived badge.
    app.mode = Mode::Normal;
    app.screen = Screen::Ticket { ticket: ulid_n(7), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("archived ∙ wakes in >1y")), "{lines:#?}");
}

/// The Esc menu: the board-wide actions, which deliberately have no keys.
#[test]
fn golden_menu_120() {
    let mut app = app_graphite(fixture_archived());
    app.mode = Mode::Menu { idx: 0 };
    golden("menu_120x30", &render(&app, 120, 30));
}

/// The Settings dialog as it opens (T-717): the sections down the left,
/// Theme lit, and its page beside them — the slots, the flavors with the
/// worn one marked, the preview of it, and what the slots hold at the foot.
/// On a narrow terminal the list stands alone.
#[test]
fn golden_settings_120() {
    let mut app = app_graphite(fixture_archived());
    app.mode = Mode::Sections;
    let rows = render(&app, 120, 30);
    for section in mesimon_core::keymap::SettingsSection::ALL {
        assert!(rows.iter().any(|r| r.contains(section.name())), "{section:?}: {rows:#?}");
    }
    assert!(rows.iter().any(|r| r.contains("dark and light")), "the slots: {rows:#?}");
    golden("settings_120x30", &rows);
    // The list stands on its own painted ground, the page on the dialog's.
    let buf = cells(&app, 120, 30);
    let (x, y) = spot_of(&rows, "Crown");
    let panel = app.theme.hover_bg().expect("truecolor has a halfway");
    assert_eq!(buf[(x, y)].bg, panel, "the list's ground");
    assert_eq!(buf[(x + 30, y)].bg, app.theme.bg.expect("painted"), "the page's");
    let narrow = render(&app, 60, 20);
    assert!(!narrow.iter().any(|r| r.contains("dark and light")), "the list alone: {narrow:#?}");
    golden("settings_60x20", &narrow);
}

/// `,` on the ticket page opens Settings over the page, not under it
/// (T-1265): a mode that takes the keys is drawn where they are pressed, and
/// Esc leaves the page as it was.
#[test]
fn settings_draws_over_the_ticket_page() {
    let mut app = app_graphite(fixture_archived());
    app.screen = Screen::Ticket { ticket: ulid_n(7), rail_idx: 0 };
    press(&mut app, ',');
    assert_eq!(app.mode, Mode::Sections);
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("SETTINGS")), "the dialog's title: {rows:#?}");
    for section in mesimon_core::keymap::SettingsSection::ALL {
        assert!(rows.iter().any(|r| r.contains(section.name())), "{section:?}: {rows:#?}");
    }
    // One level down is drawn too: Usage's dialog from its section.
    app.settings_section = mesimon_core::keymap::SettingsSection::Usage;
    app.mode = Mode::Usage { idx: 0 };
    let usage = render(&app, 120, 30);
    app.mode = Mode::Normal;
    let page = render(&app, 120, 30);
    assert!(!page.iter().any(|r| r.contains("SETTINGS")), "{page:#?}");
    assert_ne!(usage, page, "the usage dialog is drawn over the page");
    assert_ne!(usage, rows, "and replaces the sections");
}

#[test]
fn golden_codex_provider_and_existing_claude() {
    let mut board = fixture(false);
    board.agent_provider = mesimon_core::board::AgentProvider::Codex;
    let mut app = app_graphite(board);
    app.settings_section = mesimon_core::keymap::SettingsSection::Agents;
    app.mode = Mode::Settings { idx: 0 };
    golden("settings_codex_60x20", &render(&app, 60, 20));
    app.mode = Mode::Normal;
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("+ agent session")));
    assert!(rows.iter().any(|r| r.contains("start agent")));
    golden("ticket_new_codex_120x30", &rows);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("claude")));
    assert!(!rows.iter().any(|r| r.contains("+ agent session")));
}

/// Every section's page, on a short terminal and a wide one: every row is
/// drawn, either from the top or with the cursor on the last, where a page
/// taller than the dialog scrolls (T-717).
#[test]
fn golden_settings_groups_fit_short_and_wide_terminals() {
    use mesimon_core::keymap::SettingsSection;
    for section in SettingsSection::ALL.into_iter().skip(1) {
        let name = section.name().to_lowercase();
        let mut app = app_graphite(fixture_archived());
        app.settings_section = section;
        let count = mesimon_core::keymap::settings_items(&app.ctx()).len();
        for (w, h) in [(60, 20), (120, 30)] {
            app.mode = Mode::Settings { idx: 0 };
            // About's version, masked in its own width, or every release
            // bump drifts it.
            let version = format!("v{}", env!("CARGO_PKG_VERSION"));
            let mask = format!("{:<1$}", "vX.Y.Z", version.len());
            let rows: Vec<String> =
                render(&app, w, h).into_iter().map(|r| r.replace(&version, &mask)).collect();
            assert!(!rows.iter().any(|r| r.contains("agent replies")));
            app.mode = Mode::Settings { idx: count - 1 };
            let end = render(&app, w, h);
            let ctx = app.ctx();
            let shown = |rows: &[String], label: &str| rows.iter().any(|r| r.contains(label));
            let scrolls = mesimon_core::keymap::settings_items(&ctx)
                .iter()
                .any(|item| !shown(&rows, &(item.label)(&ctx)));
            for item in mesimon_core::keymap::settings_items(&ctx) {
                let label = (item.label)(&ctx);
                assert!(shown(&rows, &label) || shown(&end, &label), "{label}: {rows:?} {end:?}");
            }
            // About says which channel this build is on and follows it
            // (T-946), so an unstable build has goldens of its own there.
            let channel = match (section, mesimon_core::channel::Channel::running()) {
                (SettingsSection::About, mesimon_core::channel::Channel::Unstable) => "_unstable",
                _ => "",
            };
            golden(&format!("settings_{name}_{w}x{h}{channel}"), &rows);
            if scrolls {
                golden(&format!("settings_{name}_{w}x{h}{channel}_end"), &end);
            }
        }
    }
}

#[test]
fn golden_settings_crown_page() {
    let mut app = app_graphite(fixture_archived());
    app.settings_section = mesimon_core::keymap::SettingsSection::Crown;
    app.mode = Mode::Settings { idx: 0 };
    golden("settings_crown_120x30", &render(&app, 120, 30));
}

/// The Appearance preview's crown (T-717): the crowned card's ♛ and the
/// crown's tint show only while `Crown's actions` is the row under the
/// cursor; turning it to lightning strikes the bolt between the two cards
/// once, and nothing moves otherwise.
#[test]
fn the_appearance_preview_strikes_once_when_the_row_turns_lightning_on() {
    fn at_turn() -> u64 {
        10_000
    }
    fn mid_strike() -> u64 {
        10_400
    }
    fn after() -> u64 {
        13_000
    }
    let braille = |app: &App| {
        let buf = cells(app, 120, 30);
        (0..30u16).any(|y| {
            (0..120u16).any(|x| {
                buf[(x, y)]
                    .symbol()
                    .chars()
                    .next()
                    .is_some_and(|c| ('\u{2801}'..='\u{28FF}').contains(&c))
            })
        })
    };
    let crowned = |app: &App| render(app, 120, 30).iter().any(|r| r.contains("♛"));
    let mut app = app_graphite(fixture_archived());
    app.settings_section = mesimon_core::keymap::SettingsSection::Appearance;
    app.mode = Mode::Settings { idx: 0 };
    app.now = at_turn;
    assert!(!crowned(&app), "another row: plain cards");
    let row = app.settings_row(mesimon_core::keymap::Verb::CrownLightning);
    app.mode = Mode::Settings { idx: row };
    assert!(crowned(&app), "its row: the crown and its tint");
    assert!(!braille(&app) && !app.animating(), "and nothing moves on its own");
    // Off, then on again: the turn to lightning strikes, once.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(!app.prefs.crown_lightning && !app.animating(), "turned off, no strike");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(app.prefs.crown_lightning);
    app.now = mid_strike;
    assert!(app.animating(), "the strike wants fast frames");
    assert!(braille(&app), "the bolt is on its way");
    app.now = after;
    assert!(!app.animating() && !braille(&app), "and it ran its course");
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("♛ moved")), "the word stands: {rows:#?}");
}

/// The Terminal list (T-492) with the title on, so its two gated rows
/// draw too, and every row still fits a 60x20 terminal.
#[test]
fn golden_settings_terminal_on_fits_short_and_wide_terminals() {
    let mut app = app_graphite(fixture_archived());
    app.seed_pref(|p| {
        p.tab_title = crate::prefs::TabTitle::Mesimon;
        p.tab_progress = true;
    });
    app.settings_section = mesimon_core::keymap::SettingsSection::Terminal;
    app.mode = Mode::Settings { idx: 0 };
    for (w, h) in [(60, 20), (120, 30)] {
        let rows = render(&app, w, h);
        let items = mesimon_core::keymap::settings_items(&app.ctx());
        assert_eq!(items.len(), 8);
        for item in items {
            assert!(rows.iter().any(|r| r.contains(&(item.label)(&app.ctx()))), "{rows:?}");
        }
        golden(&format!("settings_terminal_on_{w}x{h}"), &rows);
    }
}

/// The Notifications section (T-282, a section since T-717), turned ON so
/// every row draws under its heading: the master switch, who posts, the
/// moments, what a banner may SAY (T-292), and the two sounds — and the
/// banner itself above them.
#[test]
fn golden_notifications_120() {
    let mut app = app_graphite(fixture_archived());
    app.seed_pref(|p| p.notify = true);
    app.settings_section = mesimon_core::keymap::SettingsSection::Notifications;
    app.mode = Mode::Settings { idx: 0 };
    let rows = render(&app, 120, 30);
    for heading in ["WHEN", "BANNER", "SOUND"] {
        assert!(rows.iter().any(|r| r.contains(heading)), "{heading}: {rows:#?}");
    }
    assert!(rows.iter().any(|r| r.contains("“Keep the old parser")), "the banner: {rows:#?}");
    golden("settings_notifications_on_120x30", &rows);
}

/// The Settings dialog in board scope (T-361): `THIS BOARD` in the title,
/// the auto-merge row set for this board with the machine's value quoted
/// in its detail, the keep-awake row inherited, and `b machine` in the
/// tail.
#[test]
fn golden_settings_behaviour_board_120() {
    let mut app = app_graphite(fixture_archived());
    app.settings_section = mesimon_core::keymap::SettingsSection::Behaviour;
    app.settings_board_scope = true;
    app.board_prefs.set_bool(mesimon_core::prefs::PrefKey::MergeTrain, true);
    app.resolve_prefs();
    app.mode = Mode::Settings { idx: app.settings_row(mesimon_core::keymap::Verb::MergeTrain) };
    golden("settings_behaviour_board_120x30", &render(&app, 120, 30));
}

/// Settings › Behaviour › Import (T-1532): the open boards, a board every
/// ticket keeps its column on, and one a ticket would lose its column to.
#[test]
fn golden_settings_import() {
    let mut app = app_graphite(fixture_archived());
    app.import_sources = Some(crate::boards::sample_sources());
    app.mode = Mode::Import { idx: 1, from: None };
    golden("settings_import_120x30", &render(&app, 120, 30));
    app.mode = Mode::Import { idx: 4, from: Some(0) };
    golden("settings_import_stranded_120x30", &render(&app, 120, 30));
    // With no ticket in a column mesimon lacks, its columns come along.
    std::sync::Arc::make_mut(&mut app.board).tickets.retain(|t| t.column == "TODO");
    app.mode = Mode::Import { idx: 4, from: Some(1) };
    golden("settings_import_from_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_settings_integration_branch() {
    let mut app = app_graphite(fixture_archived());
    app.settings_section = mesimon_core::keymap::SettingsSection::Behaviour;
    std::sync::Arc::make_mut(&mut app.board).merge_into =
        mesimon_core::board::MergeInto::Branch("staging".into());
    app.mode = Mode::Settings { idx: app.settings_row(mesimon_core::keymap::Verb::PromoteMain) };
    for (w, h) in [(60, 20), (120, 30)] {
        golden(&format!("settings_integration_{w}x{h}"), &render(&app, w, h));
    }
}

#[test]
fn rebase_dialog_names_the_selected_integration_target() {
    let mut app = app_graphite(fixture_archived());
    std::sync::Arc::make_mut(&mut app.board).merge_into =
        mesimon_core::board::MergeInto::Branch("staging".into());
    app.merge_dialog = Some(crate::app::MergeDialog {
        ticket: ulid_n(1),
        stage: crate::app::MergeStage::Rebase,
        branch: "msmn/T-1-work".into(),
        ahead: 1,
        outstanding: false,
        running: None,
        outcome: String::new(),
    });
    for (w, h) in [(60, 20), (120, 30)] {
        let rows = render(&app, w, h).join("\n");
        assert!(rows.contains("staging moved under msmn/T-1-work"), "{rows}");
        assert!(!rows.contains("main moved"));
    }
    app.merge_dialog.as_mut().unwrap().outcome = "api/staging needs a rebase".into();
    assert_eq!(app.merge_dialog_rows()[0], "api/staging needs a rebase");
}

#[test]
fn integration_branch_entry_draws_text_and_cursor_and_cancel_returns_to_settings() {
    use mesimon_core::keymap::{SettingsSection, Verb};

    for (w, h) in [(60, 20), (120, 30)] {
        let mut app = app_graphite(fixture_archived());
        app.settings_section = SettingsSection::Behaviour;
        let row = app.settings_row(Verb::SetMergeBranch);
        app.mode = Mode::Settings { idx: row };
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
        for ch in "staging".chars() {
            press(&mut app, ch);
        }
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| super::draw(f, &app)).unwrap();
        let lines = lines_of(terminal.backend().buffer());
        let y = lines.iter().position(|l| l.contains("Branch: staging")).expect("visible field");
        let x = lines[y].find("staging").unwrap();
        let x = lines[y][..x].width() + "staging".len();
        assert_eq!(terminal.get_cursor_position().unwrap(), (x as u16, y as u16).into());
        golden(&format!("settings_integration_entry_{w}x{h}"), &lines);
        app.handle_key(KeyCode::Left, KeyModifiers::NONE).unwrap();
        terminal.draw(|f| super::draw(f, &app)).unwrap();
        assert_eq!(terminal.get_cursor_position().unwrap(), (x as u16 - 1, y as u16).into());
        app.handle_key(KeyCode::Right, KeyModifiers::NONE).unwrap();
        // The existing field renderer must scroll long names and follow edits.
        for ch in format!("{}/batch", "x".repeat(80)).chars() {
            press(&mut app, ch);
        }
        terminal.draw(|f| super::draw(f, &app)).unwrap();
        let lines = lines_of(terminal.backend().buffer());
        assert!(lines[y].contains("/batch"), "long branch tail remains visible: {lines:?}");
        let end = terminal.get_cursor_position().unwrap();
        assert!(end.x < w - 2 && end.y == y as u16, "cursor stays inside the field");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
        assert_eq!(app.mode, Mode::Settings { idx: row });
        assert_eq!(app.board.merge_into, mesimon_core::board::MergeInto::Main);
    }
}

/// Board scope under Appearance, on the status line row: a machine-only
/// key says `machine` at its right edge.
#[test]
fn golden_settings_appearance_board_60() {
    let mut app = app_graphite(fixture_archived());
    app.settings_section = mesimon_core::keymap::SettingsSection::Appearance;
    app.settings_board_scope = true;
    app.mode = Mode::Settings { idx: app.settings_row(mesimon_core::keymap::Verb::StatusLine) };
    golden("settings_appearance_board_60x20", &render(&app, 60, 20));
}

/// The notifications list in board scope: the master switch set for this
/// board over a machine that has them off.
#[test]
fn golden_notifications_board_120() {
    let mut app = app_graphite(fixture_archived());
    app.settings_board_scope = true;
    app.board_prefs.set_bool(mesimon_core::prefs::PrefKey::Notify, true);
    app.resolve_prefs();
    app.settings_section = mesimon_core::keymap::SettingsSection::Notifications;
    app.mode = Mode::Settings { idx: 0 };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("set here")), "{rows:#?}");
    assert!(rows.iter().any(|r| r.contains("inherited")), "{rows:#?}");
    golden("settings_notifications_board_120x30", &rows);
}

/// The agent-prompt list (T-353), one level under Settings > Agents: the
/// four sentences mesimon types into an agent's box, each row saying whose
/// words stand there and the selected one's detail saying when it is sent
/// and what it says. `AGENT PROMPTS` in the frame's top edge.
#[test]
fn golden_agent_prompts_120() {
    let mut app = app_graphite(fixture_archived());
    app.mode = Mode::Prompts { idx: 0, editing: None };
    golden("agent_prompts_120x30", &render(&app, 120, 30));
}

/// The same list with the rebase template open as a field: the row's own
/// name leads it, the cursor sits in the text, and the detail teaches the
/// placeholders and the way back to mesimon's words.
#[test]
fn golden_agent_prompt_editing_120() {
    let mut app = app_graphite(fixture_archived());
    app.mode = Mode::Prompts { idx: 0, editing: None };
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("enter");
    assert!(matches!(app.mode, Mode::Prompts { editing: Some(_), .. }), "{:?}", app.mode);
    golden("agent_prompt_editing_120x30", &render(&app, 120, 30));
}

/// The sharing dialog signed out (T-334, one dialog since T-335): the YOU
/// section alone — the relay prefilled with the hosted address (T-514), the
/// name unset and `Sign in` saying what it needs — with `SHARING` in the
/// frame's top edge.
#[test]
fn golden_sharing_signed_out_120() {
    let mut app = app_graphite(fixture_archived());
    app.mode = Mode::Sharing { idx: 1, editing: None, armed: false };
    golden("sharing_signed_out_120x30", &render(&app, 120, 30));
}

/// The same with the relay row open as a field on the hosted address: the
/// row's name leads the field, the cursor sits at its end, and the detail
/// says what a self-hoster types over it.
#[test]
fn golden_sharing_editing_120() {
    let mut app = app_graphite(fixture_archived());
    app.team_name_draft = "Dana".into();
    app.mode = Mode::Sharing { idx: 1, editing: None, armed: false };
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("enter");
    assert!(matches!(app.mode, Mode::Sharing { editing: Some(_), .. }), "{:?}", app.mode);
    golden("sharing_editing_120x30", &render(&app, 120, 30));
}

/// `Sign in` on the hosted relay (T-647): the license key dialog, the
/// cursor already in its empty field, the placeholder dimmed after it,
/// and the checkout under it.
#[test]
fn golden_license_key_signing_in_120() {
    let mut app = app_graphite(fixture_archived());
    app.team_name_draft = "Dana".into();
    let sign_in = app.sharing_rows().iter().position(|r| *r == SharingRow::SignIn).expect("row");
    app.mode = Mode::Sharing { idx: sign_in, editing: None, armed: false };
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("enter");
    assert!(app.key_dialog);
    golden("license_key_signing_in_120x30", &render(&app, 120, 30));
}

/// Signed in on the hosted relay, `Signed in as …` opened (T-647): the new
/// key, the checkout and the sign-out, armed, saying what it costs.
#[test]
fn golden_license_key_signed_in_120() {
    let mut app = app_graphite(fixture_archived());
    let mut device = crate::app::shared_team_fixture().device.expect("device");
    device.relay = mesimon_core::team::HOSTED_RELAY.into();
    app.team.device = Some(device);
    app.mode = Mode::Sharing { idx: 1, editing: None, armed: false };
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("open");
    assert!(app.key_dialog);
    app.mode = Mode::Sharing { idx: 2, editing: None, armed: false };
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("arm");
    assert!(matches!(app.mode, Mode::Sharing { armed: true, .. }), "{:?}", app.mode);
    golden("license_key_signed_in_120x30", &render(&app, 120, 30));
}

/// Signed in, the board not yet published: the identity as one row, then
/// THIS BOARD with the publish row counting what goes out, notes and all,
/// then OTHER BOARDS with the way onto one. The cursor is on the publish
/// row, where the dialog opens.
#[test]
fn golden_sharing_publish_120() {
    let mut app = app_graphite(fixture_archived());
    app.team.device = crate::app::shared_team_fixture().device;
    app.seed_team_drafts_for_test();
    let publish = app.sharing_rows().iter().position(|r| *r == SharingRow::Publish).expect("row");
    app.mode = Mode::Sharing { idx: publish, editing: None, armed: false };
    golden("sharing_publish_120x30", &render(&app, 120, 30));
}

/// Once shared, as the owner: the two invite rows, the code that is out,
/// four members in four states — the owner, a contributor, one waiting
/// for a key, one removed — and the way to stop; the sync word and the
/// drafts waiting in the frame's title. The cursor is on the contributor,
/// whose detail says what Enter does to them.
#[test]
fn golden_sharing_members_120() {
    let mut app = app_graphite(fixture_archived());
    app.team = crate::app::shared_team_fixture();
    app.seed_team_drafts_for_test();
    let dana = app
        .sharing_rows()
        .iter()
        .position(|r| matches!(r, SharingRow::Member(d) if d.starts_with("dd")))
        .expect("dana");
    app.mode = Mode::Sharing { idx: dana, editing: None, armed: false };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("SHARING ∙ OFFLINE ∙ 2 DRAFTS")), "{rows:?}");
    golden("sharing_members_120x30", &rows);
}

// ---- another of the person's computers holds a ticket (T-1612 D2) ---------

/// The shared board with T-1 held by the studio, awake, and T-5 by the
/// desk, asleep.
fn app_seat_runs() -> App {
    let mut app = app_graphite(fixture(false));
    let mut team = crate::app::shared_team_fixture();
    let run = |n: u128, host: &str, awake: bool| mesimon_core::team::TeamRemoteRun {
        ticket: ulid_n(n).to_string(),
        device: "5a".repeat(16),
        host: host.into(),
        awake,
    };
    team.board.as_mut().unwrap().remote_runs = vec![run(1, "Studio", true), run(5, "Desk", false)];
    app.team = team;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app
}

/// A card another computer holds says which and whether it is awake, in
/// the quiet ink: no saturated colour, which is needs-you's alone.
#[test]
fn a_ticket_another_computer_holds_wears_its_host_badge() {
    let app = app_seat_runs();
    assert_eq!(app.remote_host(ulid_n(1)).as_deref(), Some("Studio · running"));
    assert_eq!(app.remote_host(ulid_n(5)).as_deref(), Some("Desk · asleep"));
    assert_eq!(app.remote_host(ulid_n(2)), None);
    let buffer = cells(&app, 120, 30);
    let lines = lines_of(&buffer);
    for badge in ["Studio · running", "Desk · asleep"] {
        let y =
            lines.iter().position(|l| l.contains(badge)).unwrap_or_else(|| panic!("{lines:#?}"));
        let x = lines[y][..lines[y].find(badge).unwrap()].width() as u16;
        let quiet = app.theme.dim2().fg;
        for dx in 0..badge.width() as u16 {
            let cell = &buffer[(x + dx, y as u16)];
            if cell.symbol() != " " {
                assert_eq!(Some(cell.fg), quiet, "{badge} at {dx}: {:?}", cell.fg);
            }
        }
    }
    golden("board_seat_runs_120x30", &lines);
}

#[test]
fn a_remote_held_ticket_has_no_start_and_ask_binding() {
    use mesimon_core::keymap::{hint_for, resolve, Key, Scope, Verb};

    let mut app = app_seat_runs();
    app.rich_keys = true;
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    assert_eq!(app.selected_ticket().unwrap().id, ulid_n(1));
    assert_eq!(resolve(Scope::Board, Key::ShiftEnter, &app.ctx()), None);
    assert_eq!(hint_for(Scope::Board, Verb::Prompt, &app.ctx()), None);
    app.open_page(ulid_n(1));
    assert_eq!(resolve(Scope::Ticket, Key::ShiftEnter, &app.ctx()), None);
    assert_eq!(hint_for(Scope::Ticket, Verb::Prompt, &app.ctx()), None);

    app.board_mut().sessions.push(session(90, ulid_n(1), SessionKind::Bash, SessionState::Running));
    app.open_page(ulid_n(1));
    assert_eq!(
        hint_for(Scope::Ticket, Verb::Prompt, &app.ctx()),
        Some(("shift+enter", "capture output"))
    );
}

/// No empty-seat invitation under the remote badge. The daemon's refusal
/// remains readable through its last word at the width of the live report.
#[test]
fn a_remote_seat_shows_where_to_open_it_and_wraps_the_start_refusal() {
    let ticket = ulid_n(1);
    for (awake, state) in [(true, "running"), (false, "asleep")] {
        for noted in [false, true] {
            let mut app = app_seat_runs();
            app.team.board.as_mut().unwrap().remote_runs[0].awake = awake;
            if noted {
                app.board_mut()
                    .ticket_mut(ticket)
                    .unwrap()
                    .notes
                    .push(note_meta(90, "Brief", "local"));
                app.remember_note(
                    ulid_n(90),
                    1,
                    Some(crate::peek::sanitize("A note on the ticket.")),
                );
            }
            app.open_page(ticket);
            assert!(app.status.is_empty());
            let lines = render(&app, 120, 30);
            let page = lines.join("\n");
            let (_, preview) = page.split_once("PREVIEW").expect("remote ticket preview");
            assert!(preview.contains(&format!("Studio · {state}")), "{page}");
            assert!(preview.contains("Open it there or via Remote Control."), "{page}");
            for absent in ["+ agent session", "enter start agent", "^r tier", "no agent yet"] {
                assert!(!page.contains(absent), "{absent} on the fresh page:\n{page}");
            }

            assert!(app.mascot.borrow().is_none(), "unexpected egg on the rail:\n{page}");
            if noted {
                press(&mut app, 'j');
                let note = render(&app, 120, 30).join("\n");
                assert!(
                    note.contains("DESCRIPTION") && note.contains("A note on the ticket."),
                    "{note}"
                );
                press(&mut app, 'k');
            }

            app.status = format!("T-1 is held on Studio ({state}): its session or worktree is on that computer, and a start here would run a second agent for it. It starts or wakes on Studio.");
            let lines = render(&app, 120, 30);
            let footer = lines[28..].iter().map(|s| s.trim()).collect::<Vec<_>>().join(" ");
            assert_eq!(footer, app.status);
        }
    }
}

/// A run named for a ticket this board does not have draws nothing: the
/// board reads exactly as the same board with no runs at all.
#[test]
fn a_board_without_a_held_ticket_draws_no_badge() {
    let mut app = app_seat_runs();
    let unlisted = mesimon_core::team::TeamRemoteRun {
        ticket: ulid_n(999).to_string(),
        host: "Studio".into(),
        awake: true,
        ..Default::default()
    };
    app.team.board.as_mut().unwrap().remote_runs = vec![unlisted];
    let with_stray = render(&app, 120, 30);
    app.team.board.as_mut().unwrap().remote_runs.clear();
    assert_eq!(with_stray, render(&app, 120, 30));
    assert!(!with_stray.iter().any(|l| l.contains(" · running") || l.contains(" · asleep")));
}

/// The ticket page names the computer on the row that says where the
/// code lives.
#[test]
fn golden_ticket_held_on_another_computer_120() {
    let mut app = app_seat_runs();
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("Desk · asleep")), "{lines:#?}");
    golden("ticket_seat_run_120x30", &lines);
}

/// A joined board as a contributor (T-335): the members and `Leave this
/// board`, then the other boards — one Dana can open, one she owns from a
/// checkout elsewhere; this one is the section above (T-513). The cursor
/// is on the board Enter would open.
#[test]
fn golden_sharing_joined_120() {
    let mut app = app_graphite(fixture_archived());
    app.team = crate::app::joined_team_fixture();
    app.seed_team_drafts_for_test();
    let rows = app.sharing_rows();
    let join = rows.iter().position(|r| *r == SharingRow::Join).expect("join");
    app.mode = Mode::Sharing { idx: join + 1, editing: None, armed: false };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|r| r.contains("Sam's board ∙ viewer")), "{lines:?}");
    golden("sharing_joined_120x30", &lines);
}

/// The join row open as a field, a code half pasted: `Code: ` leads the
/// field and the edge reads the text field's keys.
#[test]
fn golden_sharing_joining_120() {
    let mut app = app_graphite(fixture_archived());
    app.team = crate::app::joined_team_fixture();
    app.seed_team_drafts_for_test();
    let join = app.sharing_rows().iter().position(|r| *r == SharingRow::Join).expect("join");
    app.mode = Mode::Sharing { idx: join, editing: None, armed: false };
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("enter");
    for c in "7A3K-M9Q2-XB4D".chars() {
        app.handle_key(KeyCode::Char(c), KeyModifiers::NONE).expect("type");
    }
    assert!(matches!(app.mode, Mode::Sharing { editing: Some(_), .. }), "{:?}", app.mode);
    golden("sharing_joining_120x30", &render(&app, 120, 30));
}

/// Off, the page is a SINGLE row: settings for a thing that is not
/// happening are rows saying nothing.
#[test]
fn the_notifications_list_is_one_row_while_it_is_off() {
    let mut app = app_graphite(fixture_archived());
    app.seed_pref(|p| p.notify = false);
    app.settings_section = mesimon_core::keymap::SettingsSection::Notifications;
    app.mode = Mode::Settings { idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("Notifications") && l.contains("○ off")),
        "the master switch is always there: {lines:#?}"
    );
    for absent in ["Needs you", "A turn finishes", "While the board is in front", "SOUND"] {
        assert!(
            !lines.iter().any(|l| l.contains(absent)),
            "{absent} is offered for a thing that is off: {lines:#?}"
        );
    }
}

/// The selected row's detail sits at the page's foot, one line, and a
/// detail wider than the page reveals itself the way an overlong card
/// title does. A preference's detail is where it says what it will do, so
/// the half past the `~` is the half worth reading. Another row selected,
/// that sentence is gone: only the cursor's row speaks (T-717).
#[test]
fn the_settings_subtitle_marquees() {
    let mut app = app_graphite(fixture_archived());
    // The merge train's row: the longest detail on the page while the train
    // is off, the sentence that explains the standing consent.
    app.seed_pref(|p| p.merge_train = false);
    app.settings_section = mesimon_core::keymap::SettingsSection::Behaviour;
    let train = app.settings_row(mesimon_core::keymap::Verb::MergeTrain);
    app.mode = Mode::Settings { idx: train };
    let row = |lines: &[String]| -> String {
        lines
            .iter()
            .find(|l| l.contains("idle agents"))
            .unwrap_or_else(|| panic!("the merge train's detail: {lines:#?}"))
            .clone()
    };
    let resting = row(&render(&app, 60, 20));
    assert!(resting.contains("merges quiet REVIEW"), "the pass starts at the start: {resting}");
    assert!(resting.contains('~'), "and it is cut, which is what the walk repairs: {resting}");
    // Past the opening hold: the draw armed the clock, so date it into the
    // past rather than sleeping through six steps of it.
    let (key, _) = app.menu_marquee.get().expect("an overflowing detail arms the clock");
    app.menu_marquee
        .set(Some((key, std::time::Instant::now() - std::time::Duration::from_millis(2000))));
    let walked = row(&render(&app, 60, 20));
    assert!(!walked.contains("merges quiet"), "the words have moved: {walked}");
    assert!(!walked.contains('~'), "a walking marquee hard-clips: {walked}");
    // Another row: the train's sentence is not on the page at all.
    app.mode = Mode::Settings { idx: 0 };
    let quiet = render(&app, 60, 20);
    assert!(!quiet.iter().any(|l| l.contains("merges quiet")), "{quiet:#?}");
}

/// The Theme page with the keys (T-717): the slot Tab is on, every flavor
/// with its ground at the right edge, the saved pick marked, and the
/// preview of the one under the cursor — blue here, while the board around
/// it keeps graphite.
#[test]
fn golden_theme_picker_120() {
    let mut app = app_graphite(fixture_archived());
    app.theme_machine = true;
    app.mode = Mode::Theme { idx: 2, slot: crate::theme::Slot::One(crate::theme::Ground::Dark) };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("navy and gold")), "the blurb: {rows:#?}");
    assert_eq!(app.theme.flavor, crate::theme::Flavor::Graphite);
    golden("theme_picker_120x30", &rows);
}

/// The picker in board scope (T-361), where it opens (T-746): the inherit
/// row first, naming the machine's pick, then the six flavors.
#[test]
fn golden_theme_picker_board_120() {
    let mut app = app_graphite(fixture_archived());
    app.mode = Mode::Theme { idx: 0, slot: crate::theme::Slot::One(crate::theme::Ground::Dark) };
    golden("theme_picker_board_120x30", &render(&app, 120, 30));
}

/// The picker in the machine's scope on a board with a theme of its own
/// (T-746): the title names the scope, and the line under the slots says
/// which theme this board keeps whatever is picked here.
#[test]
fn theme_picker_says_what_the_board_keeps() {
    let mut app = app_graphite(fixture_archived());
    app.board_prefs.set_flavor(crate::theme::Ground::Dark, crate::theme::Flavor::Amber);
    app.resolve_prefs();
    app.theme_machine = true;
    app.mode = Mode::Theme { idx: 0, slot: crate::theme::Slot::Both };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("SETTINGS ∙ MACHINE")), "{rows:#?}");
    assert!(
        rows.iter().any(|r| r.contains("this board keeps amber for dark ∙ b sets this board's")),
        "{rows:#?}"
    );
    app.theme_machine = false;
    let rows = render(&app, 120, 30);
    assert!(!rows.iter().any(|r| r.contains("this board keeps")), "{rows:#?}");
}

/// The agent-brief dialog: the reach named, the text verbatim on the elevated
/// surface, and the four answers in the bottom edge. This golden is the
/// promise the feature makes — what is on the screen is what every claude
/// mesimon starts will be told.
#[test]
fn golden_brief_120() {
    let mut app = app_graphite(fixture_archived());
    offer_brief(&mut app);
    app.mode = Mode::Brief { from_settings: false };
    golden("brief_120x30", &render(&app, 120, 30));
}

/// A board whose CLAUDE.md does not carry the line, so the offer stands.
fn offer_brief(app: &mut App) {
    app.claude_md = mesimon_core::command::ClaudeMdStatus {
        path: "/repo/kanban-tui/CLAUDE.md".into(),
        sampled: true,
        present: false,
        offer: true,
    };
}

/// The text reaches the screen unwrapped and unabridged, under a line that
/// says who gets it and that nothing is written. A dialog that reflowed the
/// text would be showing something other than what Enter sends, which is the
/// one thing this surface may not do.
#[test]
fn the_dialog_shows_the_brief_verbatim() {
    let mut app = app_graphite(fixture_archived());
    offer_brief(&mut app);
    app.mode = Mode::Brief { from_settings: false };
    let lines = render(&app, 120, 30);
    for want in mesimon_core::brief::TEXT.lines().filter(|l| !l.trim().is_empty()) {
        assert!(
            lines.iter().any(|l| l.contains(want)),
            "the brief line `{want}` is not on screen whole:\n{}",
            lines.join("\n")
        );
    }
    // The consent sentence: where it goes, and that it goes nowhere else.
    assert!(lines.iter().any(|l| l.contains("system prompt") && l.contains("mesimon starts")));
    assert!(lines.iter().any(|l| l.contains("nothing written to disk ∙ Settings turns it off")));
}

/// Every answer is taught in the frame's own edge, so the dialog says what it
/// can do without the footer repeating it.
#[test]
fn the_dialog_teaches_its_three_answers() {
    let mut app = app_graphite(fixture_archived());
    offer_brief(&mut app);
    app.mode = Mode::Brief { from_settings: false };
    let lines = render(&app, 120, 30);
    let edge = lines
        .iter()
        .find(|l| l.contains("turn on"))
        .unwrap_or_else(|| panic!("the bottom edge: {lines:#?}"));
    for key in ["enter turn on", "c copy", "esc not now"] {
        assert!(edge.contains(key), "`{key}` missing from the edge: {edge}");
    }
}

/// The three standing offers, in priority order, right-aligned in the header —
/// and the same three at the top of the menu wearing the same `›`. This golden
/// is the whole suggestion language in one picture.
#[test]
fn golden_suggestions_120() {
    let mut app = suggesting_app();
    golden("board_suggestions_120x30", &render(&app, 120, 30));
    app.mode = Mode::Menu { idx: 0 };
    golden("menu_suggestions_120x30", &render(&app, 120, 30));
}

/// The auto-merge offer (T-1126): a board that merges into main with auto
/// merge off, and a finished REVIEW branch the train would merge, puts the
/// offer in the header and its row at the top of the menu. Enter on that
/// row is this board's auto merge on, and the offer is gone with it.
#[test]
fn golden_train_offer_120() {
    let mut app = train_offering_app();
    let head = &render(&app, 120, 30)[0];
    assert!(head.ends_with("◦ auto merge 1 ticket (esc)"), "{head:?}");
    golden("board_train_offer_120x30", &render(&app, 120, 30));
    app.mode = Mode::Menu { idx: 0 };
    golden("menu_train_offer_120x30", &render(&app, 120, 30));
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.board_prefs.bool(mesimon_core::prefs::PrefKey::MergeTrain), Some(true));
    assert!(app.prefs.merge_train);
    let head = &render(&app, 120, 30)[0];
    assert!(!head.contains("auto merge"), "taken, so no longer offered: {head:?}");
}

/// The fixture with the review column's reach at merge, auto merge off for
/// the machine, and T-5 (review, idle claude) two commits ahead on an
/// attached worktree: exactly one branch the train would merge.
fn train_offering_app() -> App {
    let mut board = fixture_archived();
    board.column_mut("review").unwrap().settings.train = mesimon_core::board::TrainReach::Merge;
    for s in board.sessions.iter_mut().filter(|s| s.ticket == ulid_n(5)) {
        s.confidence = mesimon_core::board::Confidence::High;
    }
    let mut app = app_graphite(board);
    app.seed_pref(|p| p.merge_train = false);
    app.worktrees.push(mesimon_core::command::WorktreeItem {
        ticket: ulid_n(5),
        branch: "msmn/T-5-grapheme-truncation".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: None,
        repos: vec![],
    });
    app
}

/// A board with all three offers standing.
fn suggesting_app() -> App {
    let mut app = app_graphite(fixture_archived());
    app.force_update_ready();
    app.resources.reclaim_sessions = 3;
    app.resources.reclaim_bytes = 3 << 30;
    app.resources.archive_tickets = 2;
    app
}

/// The brief is never offered (T-816): it is on by default, so a board the
/// daemon would once have offered it to shows no chip and no menu row.
#[test]
fn the_brief_is_never_offered() {
    let mut app = app_graphite(fixture_archived());
    offer_brief(&mut app);
    let header = render(&app, 120, 30).join("\n");
    assert!(!header.contains("read the ticket"), "{header}");
    app.mode = Mode::Menu { idx: 0 };
    let menu = render(&app, 120, 30).join("\n");
    assert!(!menu.contains("read the ticket"), "{menu}");
}

/// The release offer: a newer tag than this build is published, and the
/// version is in both places the offer lives — the header chip and the menu
/// row it points at. `update_ready` is deliberately NOT forced here; this is
/// the half of the pair where nothing is on disk yet.
#[test]
fn golden_release_offer_120() {
    let mut app = app_graphite(fixture_archived());
    app.force_release_available("v0.1.0-alpha.5");
    let head = &render(&app, 120, 30)[0];
    assert!(
        head.ends_with("◦ v0.1.0-alpha.5 available (esc)"),
        "the offer names the version and routes through the menu: {head:?}"
    );
    app.mode = Mode::Menu { idx: 0 };
    golden("menu_release_offer_120x30", &render(&app, 120, 30));
}

/// A binary already waiting on disk outranks a download. Both halves can be
/// true at once — `install.sh` run in another terminal is exactly that — and
/// when they are, the board offers the restart and stops offering the fetch:
/// one update, one row, no second copy of the same bytes.
#[test]
fn test_a_landed_binary_outranks_a_download() {
    let mut app = app_graphite(fixture(false));
    app.force_release_available("v0.1.0-alpha.5");
    app.force_update_ready();
    let head = &render(&app, 120, 30)[0];
    assert!(head.ends_with("◦ update ready (U ∙ esc)"), "{head:?}");
    assert!(!head.contains("available"), "one offer, not both: {head:?}");
    app.mode = Mode::Menu { idx: 0 };
    let menu = render(&app, 120, 30).join("\n");
    assert!(menu.contains("Restart on the new build"), "{menu}");
    assert!(!menu.contains("Install v0.1.0-alpha.5"), "the download row stands down too: {menu}");
}

/// One offer at a time, right-aligned: the highest priority, in words, with the
/// key that takes it. No count of what is queued behind it — the menu is where
/// the rest are read.
#[test]
fn test_header_offers_one_suggestion_at_a_time() {
    let app = suggesting_app();
    let head = &render(&app, 120, 30)[0];
    assert!(
        head.ends_with("◦ update ready (U ∙ esc)"),
        "the top offer sits at the right edge, alone: {head:?}"
    );
    assert!(!head.contains("sleep"), "only one offer is spelled out: {head:?}");
    assert!(!head.contains('+'), "no queue depth in the header: {head:?}");
    assert!(
        head.find('◦').expect("mark") > head.find("tickets").expect("count"),
        "the offer sits right of the state"
    );
    // A lone offer names itself the same way — the chip has no other shape.
    let mut app = app_graphite(fixture(false));
    app.force_update_ready();
    let head = &render(&app, 120, 30)[0];
    assert!(head.ends_with("◦ update ready (U ∙ esc)"), "{head:?}");
    // Nothing standing, nothing said.
    let quiet = &render(&app_graphite(fixture(false)), 120, 30)[0];
    assert!(!quiet.contains('◦'), "a quiet board offers nothing: {quiet:?}");
}

/// A shell startup file that moved is an offer like any other: one chip, the
/// esc route, and a menu row that says what taking it will and will not touch.
#[test]
fn test_shell_env_change_is_offered_and_says_what_it_reaches() {
    let mut app = app_graphite(fixture(false));
    app.shell_env = mesimon_core::command::ShellEnvStatus { stale: true, ..Default::default() };
    let head = &render(&app, 120, 30)[0];
    assert!(head.ends_with("◦ shell env changed (esc)"), "{head:?}");

    // The row a person lands on must name the boundary: a running process's
    // environment cannot be changed, so a live pane keeps the one it has.
    app.mode = Mode::Menu { idx: 0 };
    let menu = render(&app, 120, 30).join("\n");
    assert!(menu.contains("Reload the shell environment"), "{menu}");
    assert!(
        menu.contains("live panes keep theirs"),
        "the row must name what it cannot reach:\n{menu}"
    );

    // A reload already running is not still an offer — the press must visibly
    // land even while the user's rc files are being read.
    app.shell_env.reloading = true;
    let head = &render(&app, 120, 30)[0];
    assert!(!head.contains("shell env"), "a reload in flight is not an offer: {head:?}");

    // A capture that FAILED is the same act but not the same news: panes are
    // running on a fallback, and the chip is the only place that gets said.
    app.shell_env.reloading = false;
    app.shell_env = mesimon_core::command::ShellEnvStatus { failed: true, ..Default::default() };
    let head = &render(&app, 120, 30)[0];
    assert!(head.ends_with("◦ shell env unreadable (esc)"), "{head:?}");
    app.mode = Mode::Menu { idx: 0 };
    let menu = render(&app, 120, 30).join("\n");
    assert!(menu.contains("Try the shell environment again"), "{menu}");
    assert!(menu.contains("panes are on a fallback"), "{menu}");

    // And an update outranks it: one chip, highest priority, as ever.
    app.mode = Mode::Normal;
    app.shell_env.stale = true;
    app.force_update_ready();
    let head = &render(&app, 120, 30)[0];
    assert!(head.ends_with("◦ update ready (U ∙ esc)"), "{head:?}");
}

/// Priority decides which one is spoken, not which one is loudest: with no
/// update on disk the sleep offer takes the chip, and archive waits in the menu.
#[test]
fn test_suggestion_priority_picks_the_chip() {
    let mut app = app_graphite(fixture_archived());
    app.resources.reclaim_sessions = 3;
    app.resources.reclaim_bytes = 3 << 30;
    app.resources.archive_tickets = 2;
    let head = &render(&app, 120, 30)[0];
    assert!(head.ends_with("◦ sleep 3 agents (X ∙ esc)"), "{head:?}");
    // A chip that cannot fit says nothing rather than shearing the line — the
    // menu is still one Esc away. Scarcity outranks an offer for the room.
    app.resources.pty_total = 511;
    app.resources.pty_used = 409;
    let narrow = &render(&app, 80, 30)[0];
    assert!(narrow.contains("close to the limit"), "the warning keeps its words: {narrow:?}");
    assert!(!narrow.contains('◦'), "no room, no chip: {narrow:?}");
}

/// The header and the menu can never disagree about what is on offer.
///
/// They did, and it shipped (author 2026-08-31: "the suggestion hint showed
/// archive even though sleep was in the menu as well"): the header gated its
/// sleep clause on a 0.1 GiB payoff while the menu row gated on session count,
/// so a small sleep offer was a menu row with no chip and archive took the
/// header alone. The payoff floor now lives on the words in the row's detail,
/// never on whether the offer exists.
#[test]
fn test_a_sub_floor_sleep_offer_still_outranks_archive() {
    let mut app = app_graphite(fixture_archived());
    app.resources.reclaim_sessions = 2;
    app.resources.reclaim_bytes = 4 << 20; // well under the old 0.1 GiB floor
    app.resources.archive_tickets = 3;
    let head = &render(&app, 120, 30)[0];
    assert!(
        head.ends_with("◦ sleep 2 agents (X ∙ esc)"),
        "sleep outranks archive at any size: {head:?}"
    );
    // And the row it points at says so in words rather than claiming ~0.0GiB.
    app.mode = Mode::Menu { idx: 0 };
    let lines = render(&app, 120, 30);
    let top = lines.iter().find(|l| l.contains("Sleep 2 agents")).expect("the sleep row leads");
    // From the dialog's left edge: the board is still drawn beside the frame.
    let row = top.split_once('│').map(|(_, r)| r).unwrap_or(top);
    assert!(unframed(row).starts_with('◦'), "the chip's row is marked: {top:?}");
    let detail = lines.iter().find(|l| l.contains("wake where they left off")).expect("detail");
    assert!(!detail.contains("GiB"), "a payoff that rounds to nothing is spelled: {detail:?}");
}

/// The chip names one offer; the menu holds them all, marked, in the same
/// order — so Esc then Enter takes the one the header named and the rest are
/// right there under it. One glyph, two places.
#[test]
fn test_suggested_rows_lead_the_menu_and_wear_the_mark() {
    let mut app = suggesting_app();
    app.mode = Mode::Menu { idx: 0 };
    let lines = render(&app, 120, 30);
    // Past the header (whose chip wears the same mark): a 12-row menu starts
    // on row 1 of a 30-row frame, beside the board's own text, so the mark
    // is looked for anywhere on the line rather than at its start.
    let marked: Vec<&String> = lines.iter().skip(1).filter(|l| l.contains('◦')).collect();
    assert_eq!(marked.len(), 3, "one marked row per chip: {marked:?}");
    assert!(marked[0].contains("Restart on the new build"), "{marked:?}");
    assert!(marked[1].contains("Sleep 3 agents on finished tickets"), "{marked:?}");
    assert!(marked[2].contains("Archive 2 finished tickets"), "{marked:?}");
    // The chip named the first of them and nothing else.
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("◦ update ready"), "{head:?}");
    assert!(!head.contains("Sleep"), "the menu spells out what the chip does not");
    // Marked rows come before the unmarked ones.
    let first_plain =
        lines.iter().position(|l| l.contains("External sessions")).expect("the plain rows follow");
    let last_marked =
        lines.iter().rposition(|l| unframed(l).starts_with('◦')).expect("marked rows");
    assert!(last_marked < first_plain, "offers must lead the menu");
    // And the mark is the header's mark, nowhere else on the screen.
    let board = render(&app_graphite(fixture(false)), 120, 30);
    assert!(!board.iter().any(|l| l.contains('◦')), "the mark is not board furniture");
}

/// Nothing selected: the footer offers only what an empty column can do, and
/// the overlay agrees with it. This is the user's rule made visible.
#[test]
fn golden_help_empty_column_120() {
    let mut board = fixture(false);
    board.tickets.retain(|t| t.column != "done"); // leave one column empty
    let mut app = app_graphite(board);
    app.cursor_col = 3;
    app.help = true;
    let lines = render(&app, 120, 30);
    // The user's rule, asserted and not merely pictured: with no card under
    // the cursor, nothing that needs one is offered — in the footer or the
    // overlay, because both read the same predicate. An empty column IS its
    // header (T-117), so the column's own verbs are what is offered instead.
    for absent in ["move card", "archive", "start agent", "delete ticket", "ticket page"] {
        assert!(
            !lines.iter().any(|l| l.contains(absent)),
            "{absent:?} offered with an empty column selected"
        );
    }
    assert!(lines.iter().any(|l| l.contains("new ticket")), "creating must always be offered");
    for present in ["rename column", "move column", "column settings", "delete column"] {
        assert!(lines.iter().any(|l| l.contains(present)), "{present:?} is the header's");
    }
    golden("help_empty_column_120x30", &lines);
}

/// The cursor on a column header (T-117): the header wears the cursor bar,
/// no card is selected, and the footer offers the column's verbs.
#[test]
fn golden_board_header_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = None;
    let lines = render(&app, 120, 30);
    let foot = lines.last().unwrap();
    for present in ["column settings", "rename column", "move column"] {
        assert!(foot.contains(present), "{present:?} missing from {foot:?}");
    }
    assert!(!foot.contains("describe"), "{foot:?}");
    golden("board_header_120x30", &lines);
}

/// `r` on a header: the name edited in place in the header row, the badges
/// standing down, the mode chip saying RENAME.
#[test]
fn golden_board_header_rename_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = None;
    press(&mut app, 'r');
    assert!(matches!(
        &app.mode,
        Mode::Input { purpose: InputPurpose::RenameColumn { name }, .. } if name == "in progress"
    ));
    for c in " now".chars() {
        press(&mut app, c);
    }
    let lines = render(&app, 120, 30);
    assert!(lines[2].contains("in progress now"), "{:?}", lines[2]);
    golden("board_header_rename_120x30", &lines);
}

/// A column that does something wears the one mark after its count.
#[test]
fn golden_board_header_automated_120() {
    let mut board = fixture(false);
    board.columns[0].settings.on_working = Some("in progress".into());
    board.columns[1].settings.on_done = Some("review".into());
    let app = app_graphite(board);
    let lines = render(&app, 120, 30);
    assert!(lines[2].contains('→'), "{:?}", lines[2]);
    golden("board_header_automated_120x30", &lines);
}

/// The column settings dialog over the board (T-117): every row, the
/// selected row's detail under them, `esc back` in its edge. 34 lines tall
/// with workspace choices belonging only to the column (T-1053) and the
/// Width row (T-1135), which stands once column widths are on.
#[test]
fn golden_column_settings_120() {
    let mut app = app_graphite(fixture(false));
    app.seed_pref(|p| p.column_widths = true);
    app.cursor_col = 1;
    app.cursor_row = None;
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let lines = render(&app, 120, 34);
    assert!(lines.iter().any(|l| l.contains("COLUMN ∙ IN PROGRESS")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("Agent behaviour")), "{lines:?}");
    golden("column_settings_120x34", &lines);
}

/// The new opt-in row, selected so its scope and retained branch are visible.
#[test]
fn golden_column_free_worktree_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = None;
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let row = mesimon_core::keymap::column_items(&app.ctx())
        .iter()
        .position(|m| m.verb == mesimon_core::keymap::Verb::ColumnFreeWorktree)
        .unwrap();
    if let Mode::ColumnSettings { idx, .. } = &mut app.mode {
        *idx = row;
    }
    let lines = render(&app, 120, 34);
    assert!(lines.iter().any(|l| l.contains("Free worktree")));
    assert!(lines.iter().any(|l| l.contains("keeps card and branch")));
    golden("column_free_worktree_120x34", &lines);
}

/// T-806: on a short screen the column dialog is a window over its rows
/// that keeps the cursor's in view, as the Settings page is: at the foot,
/// the door and the sections above it, the top rows scrolled away.
#[test]
fn golden_column_settings_60_scrolls_to_the_cursor() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = None;
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let door = mesimon_core::keymap::column_items(&app.ctx()).len() - 1;
    if let Mode::ColumnSettings { idx, .. } = &mut app.mode {
        *idx = door;
    }
    let lines = render(&app, 60, 20);
    assert!(lines.iter().any(|l| l.contains("Agent behaviour")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("mode, tools and sleep")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("Description")), "{lines:?}");
    golden("column_settings_60x20_end", &lines);
}

/// Agent options live one level below the column's own settings.
#[test]
fn golden_column_agent_behaviour_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = None;
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let row = mesimon_core::keymap::column_items(&app.ctx())
        .iter()
        .position(|m| m.verb == mesimon_core::keymap::Verb::ColumnAgentBehaviour)
        .unwrap();
    if let Mode::ColumnSettings { idx, .. } = &mut app.mode {
        *idx = row;
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains(" Mode ") && l.contains("inherit (auto)")),
        "{lines:?}"
    );
    golden("column_agent_behaviour_120x30", &lines);
}

#[test]
fn golden_codex_column_agent_behaviour() {
    let mut board = fixture(false);
    board.agent_provider = mesimon_core::board::AgentProvider::Codex;
    board.columns[1].settings.codex_sandbox = mesimon_core::board::CodexSandbox::WorkspaceWrite;
    board.columns[1].settings.codex_approval = mesimon_core::board::CodexApproval::OnRequest;
    let mut app = app_graphite(board);
    app.cursor_col = 1;
    app.cursor_row = None;
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let row = mesimon_core::keymap::column_items(&app.ctx())
        .iter()
        .position(|m| m.verb == mesimon_core::keymap::Verb::ColumnAgentBehaviour)
        .unwrap();
    if let Mode::ColumnSettings { idx, .. } = &mut app.mode {
        *idx = row;
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    for (width, height, name) in
        [(120, 30, "column_codex_agent_120x30"), (60, 20, "column_codex_agent_60x20")]
    {
        let lines = render(&app, width, height);
        let row =
            |name: &str, value: &str| lines.iter().any(|l| l.contains(name) && l.contains(value));
        assert!(row("Codex sandbox", "workspace write"), "{lines:?}");
        assert!(row("Codex approvals", "on request"), "{lines:?}");
        assert!(!row(" Mode ", "inherit"), "{lines:?}");
        golden(name, &lines);
    }
}

/// `O`: the dialog on a column that does not exist yet — the Name row alone.
#[test]
fn golden_column_add_120() {
    let mut app = app_graphite(fixture(false));
    press(&mut app, 'O');
    for c in "qa".chars() {
        press(&mut app, c);
    }
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("NEW COLUMN")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("Name: qa")), "{lines:?}");
    golden("column_add_120x30", &lines);
}

/// The `?` overlay on a column header: the column's verbs and none of a
/// ticket's.
#[test]
fn golden_help_header_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = None;
    app.help = true;
    let lines = render(&app, 120, 30);
    for present in
        ["column settings", "rename column", "move column", "delete column", "new column"]
    {
        assert!(lines.iter().any(|l| l.contains(present)), "{present:?}");
    }
    for absent in ["describe", "start agent", "archive", "snooze"] {
        assert!(!lines.iter().any(|l| l.contains(absent)), "{absent:?}");
    }
    golden("help_header_120x30", &lines);
}

/// The `?` overlay on the board's own top row (T-305): the three keys the
/// row has and nothing the column or a card owns.
#[test]
fn golden_help_header_bar_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.git = git_state("main", 2, 1, 3);
    press(&mut app, 'k');
    press(&mut app, 'k');
    app.help = true;
    let lines = render(&app, 120, 30);
    for present in ["back to the board", "diff", "back"] {
        assert!(lines.iter().any(|l| l.contains(present)), "{present:?}");
    }
    for absent in ["column settings", "rename column", "new ticket", "menu"] {
        assert!(!lines.iter().any(|l| l.contains(absent)), "{absent:?}");
    }
    golden("help_header_bar_120x30", &lines);
}

/// The composer on a column with a workspace default names the pick alone,
/// with no `(default)` tail (T-766).
#[test]
fn golden_composer_column_default_120() {
    let mut board = fixture(false);
    board.columns[0].settings.workspace = Some(mesimon_core::board::WorkspaceStrategy::Worktree);
    let mut app = app_graphite(board);
    press(&mut app, 'o');
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("⎇ worktree")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("(default)")), "{lines:?}");
    golden("composer_column_default_120x30", &lines);
}

/// A column pinned collapsed is a spine at 120 columns, where every column
/// would otherwise expand; the cursor entering it expands it.
#[test]
fn golden_board_pinned_120() {
    let mut board = fixture(false);
    board.columns[3].settings.collapsed = true;
    let mut app = app_graphite(board);
    let lines = render(&app, 120, 30);
    assert!(!lines[2].contains("DONE"), "pinned: {:?}", lines[2]);
    golden("board_pinned_120x30", &lines);
    app.cursor_col = 3;
    let lines = render(&app, 120, 30);
    assert!(lines[2].contains("DONE"), "the cursor expands it: {:?}", lines[2]);
}

/// A column's Width (T-1135, user: "some columns are more important than
/// others, and their tickets should be readable through the board"): at
/// 120 columns the slack above the floors goes to IN PROGRESS at XL, DONE
/// at S keeps the floor, and no column folds that would not have.
#[test]
fn golden_board_widths_120() {
    let mut board = fixture(false);
    board.columns[1].settings.width = ColumnWidth::Xl;
    board.columns[3].settings.width = ColumnWidth::S;
    let mut app = app_graphite(board);
    // Off the switch, a Width is kept and not drawn: the equal split.
    let equal = render(&app, 120, 30);
    assert_eq!(equal[2], render(&app_graphite(fixture(false)), 120, 30)[2]);
    app.seed_pref(|p| p.column_widths = true);
    let lines = render(&app, 120, 30);
    assert!(lines[2].contains("DONE"), "nothing folds: {:?}", lines[2]);
    golden("board_widths_120x30", &lines);
}

/// The cursor's column grows (T-1135, user: "grow on movement (hjkl)"):
/// with the switch on it takes XL's share, and a step to its neighbour
/// moves the one edge between them — the columns either side keep their x.
#[test]
fn golden_board_cursor_grow_120() {
    let mut app = app_graphite(fixture(false));
    app.seed_pref(|p| {
        p.column_widths = true;
        p.cursor_grow = true;
    });
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    golden("board_cursor_grow_120x30", &lines);
    let heads = |lines: &[String]| {
        ["TODO", "IN PROGRESS", "REVIEW", "DONE"].map(|h| lines[2].find(h).expect(h))
    };
    let before = heads(&lines);
    app.cursor_col = 2;
    let after = heads(&render(&app, 120, 30));
    assert_eq!(before[0], after[0], "TODO keeps its place");
    assert_eq!(before[3], after[3], "DONE keeps its place");
    assert!(after[2] < before[2], "REVIEW's edge moves left as it grows");
}

/// A pending move opens the column its ghost stands in (T-1133, user: "open
/// collapsed column when a ticket is pending move into there"): pinned, or
/// squeezed out of the window at 100 columns. The column it left stays open,
/// and the drop or the cancel folds the target again.
#[test]
fn golden_move_opens_a_folded_column() {
    let header = |lines: &[String]| lines[2].clone();
    let mut board = fixture(false);
    board.columns[3].settings.collapsed = true;
    let mut app = app_graphite(board);
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    assert!(!header(&render(&app, 120, 30)).contains("DONE"));
    press(&mut app, '>');
    assert!(matches!(app.mode, Mode::Move { col: 3, .. }), "{:?}", app.mode);
    let lines = render(&app, 120, 30);
    assert!(header(&lines).contains("DONE") && header(&lines).contains("REVIEW"), "{lines:?}");
    press(&mut app, 'x');
    assert!(!header(&render(&app, 120, 30)).contains("DONE"), "the cancel folds it again");

    // Squeezed: at 100 the window holds three columns and DONE is the spine.
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    assert!(!header(&render(&app, 100, 24)).contains("DONE"));
    press(&mut app, '>');
    let lines = render(&app, 100, 24);
    assert!(header(&lines).contains("DONE") && header(&lines).contains("REVIEW"), "{lines:?}");
    golden("board_move_into_spine_100x24", &lines);
}

#[test]
fn golden_archived_dialog_120() {
    let mut app = app_graphite(fixture_archived());
    app.mode = Mode::Archived { idx: 0 };
    app.poll_archive();
    golden("board_archived_dialog_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_ticket_archived_120() {
    // The identity line carries the archived badge; A restores from here.
    let mut app = app_graphite(fixture_archived());
    app.screen = Screen::Ticket { ticket: ulid_n(7), rail_idx: 0 };
    // The ticket (T-842) and its records (T-804) come on their own asks, as
    // the loop's pump makes them.
    app.poll_archive();
    app.poll_held();
    golden("ticket_archived_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_ticket_screen_120() {
    let mut app = app_graphite(fixture(true));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    golden("ticket_120x30", &render(&app, 120, 30));
}

/// The ticket's `!` terminal on the rail (T-366): a ghost row under the
/// sessions, its pane in the preview zone, and the adoption's two presses.
#[test]
fn golden_ticket_terminal_120() {
    let mut app = app_graphite(fixture(true));
    let t3 = ulid_n(3);
    app.terminals.push(mesimon_core::command::TerminalItem { ticket: Some(t3), foreground: None });
    // Sessions first: the ghost is the third row, after the claude and the shell.
    app.screen = Screen::Ticket { ticket: t3, rail_idx: 2 };
    assert!(matches!(app.rail_row(), Some(crate::app::RailRow::Terminal(_))));
    let tail: Vec<String> = vec!["$ git status".into(), "On branch main".into(), "$ ".into()];
    app.shell_tail = Some(crate::app::ShellTail::new(crate::app::TailKey::Terminal(t3), tail));
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("$ terminal")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("enter adopts")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("On branch main")), "the pane is previewed");
    golden("ticket_terminal_120x30", &lines);

    // Armed: the row says what the next Enter does, and a busy terminal
    // names its command in place of the word.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    app.terminals[0].foreground = Some("cargo".into());
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("$ cargo")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("enter again adopts")), "{lines:#?}");
    golden("ticket_terminal_armed_120x30", &lines);

    // Before the first capture lands the zone says so rather than standing empty.
    app.shell_tail = None;
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("reading its pane")), "{lines:#?}");
}

/// A shell running a command (T-366): the rail row wears the spinner and the
/// command's name, and the card on the board spins — a shell at its prompt
/// still does neither (`a_shell_never_spins`).
#[test]
fn golden_ticket_shell_busy_120() {
    let mut app = app_graphite(fixture(true));
    let t3 = ulid_n(3);
    app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(32)).unwrap().foreground =
        Some("cargo".into());
    app.screen = Screen::Ticket { ticket: t3, rail_idx: 1 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("$ cargo")), "{lines:#?}");
    golden("ticket_shell_busy_120x30", &lines);
}

#[test]
fn golden_ticket_shared_shell() {
    let mut app = app_graphite(fixture(true));
    let ticket = ulid_n(3);
    app.rich_keys = true;
    let shell = app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(32)).unwrap();
    shell.shell_shared = true;
    app.screen = Screen::Ticket { ticket, rail_idx: 1 };
    golden("ticket_shell_shared_120x30", &render(&app, 120, 30));
    app.board_mut().crown = Some(ticket);
    let shell = app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(32)).unwrap();
    shell.shell_close_request = Some(mesimon_core::board::ShellCloseRequest {
        id: uuid_n(90),
        crown: ticket,
        pane: "1:%1".into(),
        expires_ms: u64::MAX,
    });
    golden("ticket_shell_close_requested_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_ticket_previous_column() {
    let mut app = app_graphite(fixture(true));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let t = app.board_mut().ticket_mut(ulid_n(3)).unwrap();
    t.column = "REVIEW".into();
    t.previous_column =
        Some(mesimon_core::board::ColumnStay { column: "IN PROGRESS".into(), seconds: 3661 });
    let lines = render(&app, 120, 30);
    assert!(lines[3].contains("REVIEW for >1y ∙ previously IN PROGRESS for 1h 1m ∙ created"));
    golden("ticket_previous_column_120x30", &lines);
    golden("ticket_previous_column_100x24", &render(&app, 100, 24));
    for seconds in [0, 60, 61, 99, 3600, 86400, 90000] {
        app.board_mut().ticket_mut(ulid_n(3)).unwrap().previous_column.as_mut().unwrap().seconds =
            seconds;
        let line = render(&app, 120, 30)[3].clone();
        if seconds <= 60 {
            assert!(!line.contains("previously"), "{line}");
        } else {
            let duration = match seconds {
                61 | 99 => "1m",
                3600 => "1h",
                86400 => "1d",
                _ => "1d 1h",
            };
            assert!(line.contains(&format!("previously IN PROGRESS for {duration} ∙")), "{line}");
        }
    }
}

/// T-253: a ticket an agent filed says so on the state row, beside its
/// created age; a person's ticket (and a pre-field one) says nothing by it.
#[test]
fn ticket_page_names_an_agent_creator() {
    let mut app = app_graphite(fixture(true));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let before = render(&app, 120, 30).join("\n");
    assert!(before.contains("created >1y ago"), "{before}");
    assert!(!before.contains(" by claude"), "{before}");

    let t = app.board_mut().tickets.iter_mut().find(|t| t.id == ulid_n(3)).unwrap();
    t.created_by = "agent:00000000-0000-0000-0000-000000000003".into();
    let after = render(&app, 120, 30).join("\n");
    assert!(after.contains("created >1y ago by agent"), "{after}");
    assert!(!after.contains(" on T-"), "{after}");

    // The parent ticket stands for the author while it is on the board (T-475)…
    let parent_key = app.board.ticket(ulid_n(4)).unwrap().short_key.clone();
    let t = app.board_mut().tickets.iter_mut().find(|t| t.id == ulid_n(3)).unwrap();
    t.created_from = Some(ulid_n(4));
    let with_parent = render(&app, 120, 30).join("\n");
    assert!(with_parent.contains(&format!("created >1y ago by {parent_key}")), "{with_parent}");
    assert!(!with_parent.contains("by agent"), "{with_parent}");

    // …and a deleted parent takes its key with it, leaving the author.
    app.board_mut().tickets.retain(|t| t.id != ulid_n(4));
    let orphaned = render(&app, 120, 30).join("\n");
    assert!(orphaned.contains("created >1y ago by agent"), "{orphaned}");
    assert!(!orphaned.contains(" on T-"), "{orphaned}");

    let session = app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
    session.kind = SessionKind::Codex;
    let t = app.board_mut().tickets.iter_mut().find(|t| t.id == ulid_n(3)).unwrap();
    t.created_by = format!("agent:{}", uuid_n(31));
    let codex = render(&app, 120, 30).join("\n");
    assert!(codex.contains("created >1y ago by agent"), "{codex}");
    assert!(codex.contains("> codex"), "{codex}");
    assert!(!codex.contains("+ agent session"), "Codex holds the agent seat: {codex}");
}

#[test]
fn golden_ticket_screen_100() {
    let mut app = app_graphite(fixture(true));
    app.screen = Screen::Ticket { ticket: ulid_n(4), rail_idx: 0 };
    golden("ticket_100x24", &render(&app, 100, 24));
}

#[test]
fn golden_ticket_corpse_120() {
    // The rail's one resumable corpse: dim row, "enter resumes" hint.
    let mut b = fixture(false);
    b.sessions.push(session(
        39,
        ulid_n(3),
        SessionKind::Claude,
        SessionState::Exited { reason: ExitReason::UserQuit },
    ));
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    golden("ticket_corpse_120x30", &render(&app, 120, 30));
}

/// ...and with the cursor ON it, which is the only place the corpse's own
/// affordances are legible. `x` there is `dismiss`, not `sleep` — a corpse
/// cannot be slept, and the press used to come back "only idle sessions
/// sleep" — and `enter` is `resume`.
#[test]
fn golden_ticket_corpse_selected_120() {
    let mut b = fixture(false);
    b.sessions.push(session(
        39,
        ulid_n(3),
        SessionKind::Claude,
        SessionState::Exited { reason: ExitReason::UserQuit },
    ));
    let mut app = app_graphite(b);
    let idx = app
        .rail_sessions(ulid_n(3))
        .iter()
        .position(|s| s.id == uuid_n(39))
        .expect("the corpse is on the rail");
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: idx };
    golden("ticket_corpse_selected_120x30", &render(&app, 120, 30));
}

/// A transcript file holding one assistant reply (plus whatever else the
/// caller appends), written where a peek can read it.
fn write_transcript(name: &str, jsonl: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("msmn-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("peek dir");
    let path = dir.join("t.jsonl");
    std::fs::write(&path, jsonl).expect("peek transcript");
    path
}

/// The agent's last words as the record the peek actually parses (serialized,
/// so a reply full of newlines and backticks escapes itself).
fn reply_record(text: &str) -> String {
    let v = serde_json::json!({
        "uuid": "u1",
        "type": "assistant",
        "message": { "content": [{ "type": "text", "text": text }] },
    });
    format!("{v}\n")
}

fn attach_transcript(b: &mut Board, path: &std::path::Path) {
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("session 31").transcript_path =
        Some(path.to_string_lossy().into_owned());
}

/// The markdown an agent reply is actually made of — one of each thing the
/// zone knows how to draw.
const RICH_REPLY: &str = "## What changed\n\nThe OSC-11 query now runs **once**, before raw \
     mode, and the answer is cached for the session.\n\n- `detect.rs` asks the terminal, \
     then hands the flavor to `Theme::new`\n- the goldens moved with it\n\n```sh\ncargo test \
     -p mesimon-tui\n```\n\nStill open: the `--color=never` path is ~~untested~~ covered now.";

#[test]
fn golden_ticket_peek_120() {
    // The left zone previews the selected rail session's latest assistant
    // reply under the PREVIEW heading — always on, no toggle, and the whole
    // zone (a DOCUMENTS placeholder stood above it until 2026-09-01). A
    // running session's indicator names the step underway, not just that
    // one is.
    let path = write_transcript(
        "tpeek-golden",
        &format!(
            "{}{}",
            reply_record(
                "Fixed the OSC-11 race: the query now runs once before raw mode; goldens \
                 updated and clippy is clean."
            ),
            "{\"uuid\":\"u2\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\
             \"input\":{\"command\":\"cargo test -p mesimon-tui\",\"description\":\"Run the golden tests\"}}]}}\n"
        ),
    );
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    golden("ticket_peek_120x30", &render(&app, 120, 30));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

#[test]
fn golden_ticket_richtext_120() {
    // An agent reply IS markdown, so the zone draws it as such (rich.rs):
    // the heading takes weight and a breathing row, the list gets bullets and
    // a hanging indent, the fence becomes a painted slab with no border, and
    // the asterisks and backticks stop reaching the screen. Nothing here is
    // colour: value, weight, paint and space carry all of it.
    let path = write_transcript("trich-golden", &reply_record(RICH_REPLY));
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    golden("ticket_richtext_120x30", &render(&app, 120, 30));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// `{ }` on the ticket page turns the preview a quarter page at a time, the way the
/// diff's hunk pane does. The keys are hinted only while there is a further
/// page, the window clamps at the last full one, and a reply that changes
/// under the reader starts over at its top.
#[test]
fn test_preview_pages_a_long_reply() {
    let long: String = (1..=60).map(|i| format!("row {i:02} of the reply\n\n")).collect();
    let path = write_transcript("preview-pages", &reply_record(&long));
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let shows = |app: &App, row: &str| render(app, 120, 30).iter().any(|l| l.contains(row));
    // The page keys sit on the PREVIEW heading, beside the zone they page
    // (T-158), and the footer does not repeat them.
    let heading = |app: &App| {
        render(app, 120, 30).iter().find(|l| l.contains("PREVIEW")).cloned().unwrap_or_default()
    };
    let footer = |app: &App| render(app, 120, 30).last().cloned().unwrap_or_default();

    assert!(shows(&app, "row 01"), "a fresh page starts at the top");
    assert!(!shows(&app, "row 60"));
    assert!(heading(&app).contains("{ } page"), "an overflowing preview offers the page keys");
    assert!(!footer(&app).contains("{ }"), "and the footer does not repeat them");
    let v = app.preview.view.get();
    assert!(v.max > 0 && v.page > 1 && !v.follows_tail, "{v:?}");

    // A press is a GLIDE: the record moves to the next page at once, the
    // rows follow it over `GLIDE`. Frame zero (the glide dated into the
    // future, so `elapsed` saturates at zero on a loaded box) still shows
    // the first row; halfway through, the window is between the two pages;
    // landed, the first row is gone.
    press(&mut app, '}');
    let first = app.preview.view.get().offset;
    assert_eq!(first, v.page / 4, "the record is already a quarter page down");
    let g = app.preview.glide.get().expect("the press arms a glide");
    assert_eq!((g.key, g.from), (v.key.expect("a document"), 0));
    assert!(app.animating(), "the frame after the press is in motion");
    let future = std::time::Instant::now() + std::time::Duration::from_secs(1);
    app.preview.glide.set(Some(crate::app::Glide { at: future, ..g }));
    assert!(shows(&app, "row 01"), "frame zero: the old page is still on screen");
    assert_eq!(app.preview.view.get().offset, first, "the record does not move with the frame");
    let half = std::time::Instant::now() - crate::app::GLIDE / 2;
    app.preview.glide.set(Some(crate::app::Glide { at: half, ..g }));
    let mid = render(&app, 120, 30);
    let top_row = mid
        .iter()
        .find_map(|l| l.find("row ").map(|i| l[i + 4..i + 6].parse::<usize>().unwrap_or(0)))
        .expect("a reply row on screen");
    assert!(top_row > 1 && top_row <= first, "midway, between the pages: {top_row}");
    settle_preview(&mut app);
    assert!(!app.animating(), "landed");
    assert!(!shows(&app, "row 01"), "one page down and the first row is gone");
    assert!(app.preview.glide.get().is_none(), "the draw retires a landed glide");
    // Past the end: the last window is a FULL one, marked nowhere.
    for _ in 0..60 {
        page(&mut app, '}');
    }
    assert!(shows(&app, "row 60"));
    assert_eq!(app.preview.view.get().offset, v.max);
    assert!(
        !render(&app, 120, 30).iter().any(|l| l.contains("row 60 of the reply~")),
        "the last row is not a cut"
    );
    page(&mut app, '{');
    assert!(!shows(&app, "row 60"));
    for _ in 0..60 {
        page(&mut app, '{');
    }
    assert!(shows(&app, "row 01"));
    assert_eq!(app.preview.view.get().offset, 0);

    // A second press mid-glide starts from where the eye IS, not from where
    // the first press started: one continuous scroll, no restart.
    press(&mut app, '}');
    let g = app.preview.glide.get().expect("glide");
    let g = crate::app::Glide { at: std::time::Instant::now() - crate::app::GLIDE / 2, ..g };
    app.preview.glide.set(Some(g));
    let eye = g.offset(first);
    assert!(eye > 0 && eye < first, "{eye}");
    press(&mut app, '}');
    let g2 = app.preview.glide.get().expect("glide");
    assert_eq!(g2.from, eye, "the second turn begins where the first had got to");
    assert_eq!(app.preview.view.get().offset, 2 * (v.page / 4));
    for _ in 0..60 {
        page(&mut app, '{');
    }

    // Scrolled halfway, then the reply changes: the new one opens at its top.
    page(&mut app, '}');
    assert!(!shows(&app, "row 01"));
    std::fs::write(&path, reply_record(&long.replace("of the reply", "of the next reply")))
        .expect("rewrite");
    let meta = std::fs::metadata(&path).expect("meta");
    // The peek cache keys on (len, mtime) once its stat window has passed
    // (T-255); the length differs, which is enough.
    assert_ne!(meta.len(), 0);
    app.peek_cache.expire();
    assert!(shows(&app, "row 01 of the next reply"), "a new reply starts at its top");
    assert!(app.preview.glide.get().is_none(), "and a glide on the old one is dropped");

    // A reply that fits offers nothing to turn: keys inert, hint gone.
    std::fs::write(&path, reply_record("short")).expect("rewrite");
    app.peek_cache.expire();
    assert!(shows(&app, "short"));
    assert!(!footer(&app).contains("{ }"));
    press(&mut app, '}');
    assert_eq!(app.preview.view.get().offset, 0);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The same keys on a shell's pane: it opens at its bottom (the newest line
/// is what a tail is for), `{` walks up, and `}` back down releases it to
/// follow the pane again rather than pinning it to today's last row.
#[test]
fn test_preview_pages_a_shell_tail() {
    let mut app = app_graphite(fixture(false));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 1 };
    let tail: Vec<String> = (1..=60).map(|i| format!("line {i:02}")).collect();
    app.shell_tail =
        Some(crate::app::ShellTail::new(crate::app::TailKey::Session(uuid_n(32)), tail.clone()));
    let shows = |app: &App, row: &str| render(app, 120, 30).iter().any(|l| l.contains(row));

    assert!(shows(&app, "line 60") && !shows(&app, "line 01"), "a tail opens at its bottom");
    let v = app.preview.view.get();
    assert!(v.follows_tail && v.offset == v.max && v.max > 0, "{v:?}");
    assert!(app.preview.request.get().is_none(), "following is the absence of a request");

    page(&mut app, '{');
    assert!(!shows(&app, "line 60"));
    assert!(shows(&app, "line 60~") || render(&app, 120, 30).iter().any(|l| l.ends_with('~')));
    // New output while scrolled up: the reader's window holds still.
    let before = app.preview.view.get().offset;
    let mut more = tail.clone();
    more.push("line 61".into());
    app.shell_tail =
        Some(crate::app::ShellTail::new(crate::app::TailKey::Session(uuid_n(32)), more));
    let _ = render(&app, 120, 30);
    assert_eq!(app.preview.view.get().offset, before);
    assert!(!shows(&app, "line 61"));

    // One page back down lands where the bottom WAS: the pane grew a row
    // meanwhile, so the window stops one short, says so, and stays pinned
    // (a page is a page, as in the diff). The next press reaches the end
    // and releases it — the new line arrives with it.
    page(&mut app, '}');
    assert!(shows(&app, "line 60~") && !shows(&app, "line 61"));
    assert!(app.preview.request.get().is_some());
    page(&mut app, '}');
    assert!(shows(&app, "line 61"), "back at the bottom, and the new line is there");
    assert!(app.preview.request.get().is_none(), "at the bottom the tail is released");
}

#[test]
fn golden_diff_screen_120() {
    let mut app = app_graphite(fixture(false));
    install_diff(&mut app);
    golden("diff_120x30", &render(&app, 120, 30));
}

fn install_long_diff(app: &mut App) {
    install_diff(app);
    let d = app.diff.as_mut().unwrap();
    let file = std::rc::Rc::get_mut(d.cache.get_mut(&d.files[0].path).unwrap()).unwrap();
    file.hunks.truncate(1);
    file.hunks[0].lines = (1..=100)
        .map(|n| mesimon_core::diff::HunkLine {
            sign: mesimon_core::diff::Sign::Ctx,
            old_ln: Some(n),
            new_ln: Some(n),
            text: format!("diff row {n:03}"),
        })
        .collect();
}

#[test]
fn diff_hints_live_beside_their_panes_and_pages_use_the_viewport() {
    for (width, height) in [(60, 20), (90, 24), (100, 24), (120, 30), (160, 40)] {
        let mut app = app_graphite(fixture(false));
        install_long_diff(&mut app);
        if width < 100 {
            let files = render(&app, width, height);
            assert!(files[5].contains("n N file"), "{}", files[5]);
            press(&mut app, '}');
            assert_eq!(
                app.diff.as_ref().unwrap().pager.view.get().offset,
                0,
                "hidden diff does not page"
            );
            app.diff.as_mut().unwrap().swap = true;
        }
        let rows = render(&app, width, height);
        assert!(rows[5].contains("n N file"), "{}", rows[5]);
        assert!(rows[5].contains("{ } page"), "{}", rows[5]);
        if width == 60 || width == 120 {
            golden(&format!("diff_paging_{width}x{height}"), &rows);
        }
        for hint in ["n N", "{ }", "jk scroll"] {
            assert!(!rows.last().unwrap().contains(hint), "{rows:?}");
        }
        let v = app.diff.as_ref().unwrap().pager.view.get();
        assert_eq!(v.page, height as usize - 9);
        press(&mut app, '}');
        assert_eq!(app.diff.as_ref().unwrap().pager.view.get().offset, v.page / 4);
        for _ in 0..60 {
            press(&mut app, '}');
        }
        assert_eq!(app.diff.as_ref().unwrap().pager.view.get().offset, v.max);
        for _ in 0..60 {
            press(&mut app, '{');
        }
        assert_eq!(app.diff.as_ref().unwrap().pager.view.get().offset, 0);
    }
}

/// T-444: the hunk pane is laid out once per fetched file and width, not
/// once per frame — and a file fetched again (`R`, the density cycle) is a
/// new layout, never the old one's rows.
#[test]
fn test_diff_pane_lays_out_once() {
    let mut app = app_graphite(fixture(false));
    install_long_diff(&mut app);
    let body = |app: &App| app.diff.as_ref().and_then(|d| d.body.borrow().clone()).expect("drawn");
    let _ = render(&app, 120, 30);
    let first = body(&app);
    press(&mut app, 'j');
    let _ = render(&app, 120, 30);
    press(&mut app, '}');
    let _ = render(&app, 120, 30);
    assert!(std::rc::Rc::ptr_eq(&first, &body(&app)), "a scroll reuses the rows");
    let _ = render(&app, 160, 30);
    assert!(!std::rc::Rc::ptr_eq(&first, &body(&app)), "a resize lays them out again");

    // The same path fetched again with new content, as `R` does.
    let d = app.diff.as_mut().expect("diff");
    let path = d.files[0].path.clone();
    let mut again = (*d.cache[&path]).clone();
    again.hunks[0].lines[0].text = "fetched again".into();
    d.cache.insert(path, std::rc::Rc::new(again));
    d.pager.reset();
    let rows = render(&app, 160, 30);
    assert!(rows.iter().any(|r| r.contains("fetched again")), "{rows:#?}");
}

#[test]
fn quarter_page_jumps_round_small_views_and_preserve_full_page_keys() {
    use crate::app::View;

    for screen in
        [Screen::Diff, Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 }, Screen::Releases]
    {
        for (page, half) in [(1, 1), (2, 1), (3, 1), (11, 2), (20, 5)] {
            let mut app = app_graphite(fixture(false));
            install_long_diff(&mut app);
            install_releases(&mut app);
            app.screen = screen.clone();
            let view = View { key: Some(1), page, max: 97, ..Default::default() };
            app.pager().expect("a reading screen").view.set(view);
            let offset = |app: &App| app.pager().expect("a reading screen").view.get().offset;
            for (key, expected) in [
                (KeyCode::Char('}'), half),
                (KeyCode::Char('}'), 2 * half),
                (KeyCode::Char('{'), half),
                (KeyCode::PageDown, half + page),
                (KeyCode::PageUp, half),
                (KeyCode::Char('{'), 0),
            ] {
                app.handle_key(key, KeyModifiers::NONE).unwrap();
                assert_eq!(offset(&app), expected, "{screen:?}, page {page}, {key:?}");
            }
            for (key, expected) in [('}', 97), ('{', 0)] {
                for _ in 0..100 {
                    press(&mut app, key);
                }
                assert_eq!(offset(&app), expected, "{screen:?}, page {page}, {key}");
            }
        }
    }
}

#[test]
fn diff_pages_glide_and_file_changes_cancel_the_motion() {
    use crate::app::{Glide, GLIDE};
    use std::time::{Duration, Instant};
    let mut app = app_graphite(fixture(false));
    install_long_diff(&mut app);
    let before = render(&app, 120, 30);
    let page = app.diff.as_ref().unwrap().pager.view.get().page / 4;
    press(&mut app, '}');
    let g = app.diff.as_ref().unwrap().pager.glide.get().unwrap();
    assert_eq!(g.from, 0);
    assert!(app.animating());
    app.diff
        .as_ref()
        .unwrap()
        .pager
        .glide
        .set(Some(Glide { at: Instant::now() + Duration::from_secs(1), ..g }));
    assert_eq!(render(&app, 120, 30), before, "frame zero retains the old page");
    let top_row = |rows: &[String]| {
        rows.iter()
            .find_map(|row| {
                row.find("diff row ").and_then(|i| row[i + 9..i + 12].parse::<usize>().ok())
            })
            .unwrap()
    };
    app.diff.as_ref().unwrap().pager.glide.set(Some(Glide { at: Instant::now() - GLIDE / 2, ..g }));
    let mid = top_row(&render(&app, 120, 30));
    assert!(mid > 1 && mid < page, "{mid} between 1 and {page}");
    press(&mut app, '}');
    let next = app.diff.as_ref().unwrap().pager.glide.get().unwrap();
    assert!(next.from >= mid && next.from < page, "continues from the visible row");
    assert_eq!(app.diff.as_ref().unwrap().pager.view.get().offset, 2 * page);
    app.diff.as_ref().unwrap().pager.glide.set(Some(Glide { at: Instant::now() - GLIDE, ..next }));
    let landed = render(&app, 120, 30);
    assert_eq!(top_row(&landed), 2 * page);
    assert!(!app.animating());
    press(&mut app, '{');
    assert!(app.animating(), "paging up also glides");
    press(&mut app, 'n');
    assert!(!app.animating());
    assert_eq!(app.diff.as_ref().unwrap().pager.view.get().offset, 0);
    assert!(!render(&app, 120, 30)[5].contains("{ } page"), "binary fits");

    // File navigation stays visible even on a display-only untracked entry.
    app.diff.as_mut().unwrap().file_idx = 3;
    app.diff.as_mut().unwrap().swap = true;
    assert!(render(&app, 90, 24)[5].contains("n N file"));
}

#[test]
fn column_header_footer_teaches_new_column() {
    let mut app = app_graphite(fixture(false));
    assert!(!render(&app, 120, 30).last().unwrap().contains("O new column"));
    app.cursor_row = None;
    assert!(render(&app, 120, 30).last().unwrap().contains("O new column"));
}

#[test]
fn golden_checkout_diff_120() {
    let mut app = app_graphite(fixture(false));
    install_checkout_diff(&mut app);
    // Sampled and out of sync, which is the shape the title has to carry
    // (T-347): the arrows on the branch and `tab` beside them.
    app.git = git_state("main", 2, 1, 2);
    golden("diff_checkout_120x30", &render(&app, 120, 30));
}

/// T-347: the push/pull state is on the identity row, and the key that goes
/// to it sits beside it rather than in the footer. Before this the row said
/// nothing at all and the footer's `tab` read the same whether or not
/// anything was pending.
#[test]
fn checkout_diff_title_carries_push_pull_and_its_key() {
    let mut app = app_graphite(fixture(false));
    install_checkout_diff(&mut app);
    let row = |app: &App| render(app, 120, 30)[2].clone();
    let footer = |app: &App| render(app, 120, 30)[29].clone();

    // Unsampled says nothing — an unknown must not read as "in sync" — but
    // the key is still offered, because the view exists either way.
    let r = row(&app);
    assert!(r.contains("⎇ main ∙ uncommitted"), "{r}");
    assert!(r.contains("tab push / pull"), "{r}");

    app.git = git_state("main", 2, 1, 2);
    let r = row(&app);
    assert!(r.contains("⎇ main ↑2 ↓1 ∙ uncommitted"), "{r}");
    assert!(r.contains("tab push / pull"), "{r}");
    // One home for the hint: off the footer since it is drawn on the row.
    let f = footer(&app);
    assert!(!f.contains("tab"), "{f}");
    assert!(f.contains("q back"), "{f}");

    // One direction at a time, and level says nothing.
    app.git = git_state("main", 3, 0, 0);
    assert!(row(&app).contains("⎇ main ↑3 ∙"), "{}", row(&app));
    app.git = git_state("main", 0, 4, 0);
    assert!(row(&app).contains("⎇ main ↓4 ∙"), "{}", row(&app));
    app.git = git_state("main", 0, 0, 0);
    let r = row(&app);
    assert!(r.contains("⎇ main ∙ uncommitted"), "{r}");
    assert!(!r.contains('↑') && !r.contains('↓'), "{r}");

    // The other side of the toggle carries the same arrows and the way back.
    app.git = git_state("main", 2, 1, 2);
    app.diff.as_mut().unwrap().commits = true;
    let r = row(&app);
    assert!(r.contains("⎇ main ↑2 ↓1 ∙ push / pull ∙ origin/main"), "{r}");
    assert!(r.contains("tab uncommitted"), "{r}");

    // A ticket's branch diff is measured against its base, not against the
    // checkout's upstream — no arrows there, and no key either.
    let mut app = app_graphite(fixture(false));
    install_diff(&mut app);
    app.git = git_state("main", 2, 1, 2);
    let r = row(&app);
    assert!(!r.contains('↑') && !r.contains('↓'), "{r}");
    assert!(!r.contains("tab"), "{r}");
}

#[test]
fn checkout_commits_show_both_directions_and_empty_states() {
    use mesimon_core::command::GitCommit;
    let mut app = app_graphite(fixture(false));
    install_checkout_diff(&mut app);
    app.diff.as_mut().unwrap().commits = true;
    app.git = git_state("main", 2, 1, 0);
    let commit =
        |oid: &str, subject: &str| GitCommit { oid: oid.repeat(40), subject: subject.into() };
    app.git.to_push = Some(vec![commit("a", "Add commit lists"), commit("b", "Prepare Git view")]);
    app.git.to_pull = Some(vec![commit("c", "Fix upstream regression")]);
    for width in [60, 120] {
        let rows = render(&app, width, 30);
        let text = rows.join("\n");
        assert!(text.contains("TO PUSH (2)"));
        assert!(text.contains("aaaaaaa  Add commit lists"));
        assert!(text.contains("TO PULL (1)"));
        assert!(text.contains("ccccccc  Fix upstream regression"));
        assert!(text.contains("tab uncommitted"), "{text}");
        golden(&format!("git_commits_{width}x30"), &rows);
    }
    app.git.to_push = None;
    assert!(render(&app, 120, 30).join("\n").contains("Commit list unavailable"));
    app.git.ahead = 0;
    app.git.behind = 0;
    let text = render(&app, 120, 30).join("\n");
    assert_eq!(text.matches("Nothing pending").count(), 2);
    assert!(text.contains("in sync"));
    app.git.upstream = None;
    assert!(render(&app, 120, 30).join("\n").contains("No upstream configured"));
    app.git.detached = true;
    assert!(render(&app, 120, 30).join("\n").contains("Detached HEAD"));
    app.git.sampled = false;
    assert!(render(&app, 120, 30).join("\n").contains("Git status unavailable"));
}

/// The push / pull row under the cursor wears the file list's selection,
/// and Enter opens that commit on the same screen, named on the identity
/// row by the oid and subject its list row showed.
#[test]
fn a_commit_row_is_picked_and_opens_to_its_own_diff() {
    use mesimon_core::command::GitCommit;
    let mut app = app_graphite(fixture(false));
    install_checkout_diff(&mut app);
    app.diff.as_mut().unwrap().commits = true;
    app.git = git_state("main", 2, 1, 0);
    let commit =
        |oid: &str, subject: &str| GitCommit { oid: oid.repeat(40), subject: subject.into() };
    app.git.to_push = Some(vec![commit("a", "Add commit lists"), commit("b", "Prepare Git view")]);
    app.git.to_pull = Some(vec![commit("c", "Fix upstream regression")]);
    press(&mut app, 'j');

    let buf = cells(&app, 120, 30);
    let rows = render(&app, 120, 30);
    let at = |needle: &str| {
        let y = rows.iter().position(|r| r.contains(needle)).expect(needle);
        let x = rows[y][..rows[y].find(needle).expect(needle)].chars().count() as u16;
        (buf[(x, y as u16)].clone(), buf[(118, y as u16)].bg)
    };
    let band = app.theme.selected_bg.expect("graphite paints a selection");
    let (cell, tail) = at("Prepare Git view");
    assert!(cell.modifier.contains(Modifier::BOLD), "the picked row is bold");
    assert_eq!((cell.bg, tail), (band, band), "and banded to the pane's edge");
    let (cell, _) = at("Add commit lists");
    assert!(!cell.modifier.contains(Modifier::BOLD) && cell.bg != band, "one row is picked");

    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("key");
    let rows = render(&app, 120, 30);
    assert!(
        rows[2].contains(" bbbbbbb Prepare Git view ∙ to push ∙ 1 file ∙ +2 -0"),
        "{}",
        rows[2]
    );
    assert!(!rows[2].contains('↑'), "the arrows are the checkout's, not the commit's");
    assert!(!rows[2].contains("tab"), "{}", rows[2]);
    golden("diff_commit_120x30", &rows);
    // An empty commit says so, not "nothing uncommitted".
    app.diff.as_mut().unwrap().files.clear();
    let rows = render(&app, 120, 30);
    assert!(rows[2].contains("∙ to push ∙ no changes"), "{}", rows[2]);
    assert!(rows.iter().any(|r| r.contains("an empty commit")), "{}", rows.join("\n"));
}

/// A folder of repos with no branch of its own (T-455): one row per repo,
/// the ones with something to push or pull first with their commits under
/// them, then the ones in sync, then the ones with nothing to compare. The
/// cursor walks every repo's commits, and Enter opens one in its own repo.
#[test]
fn a_workspace_lists_each_repo_and_opens_a_commit_in_it() {
    use mesimon_core::command::{DiffTarget, GitCommit, RepoGit, RepoSync};
    let commit =
        |oid: &str, subject: &str| GitCommit { oid: oid.repeat(40), subject: subject.into() };
    let repo = |name: &str| RepoSync {
        name: name.into(),
        branch: "main".into(),
        upstream: Some(format!("gitlab/{name}")),
        ..RepoSync::default()
    };
    let mut app = app_graphite(fixture(false));
    install_checkout_diff(&mut app);
    app.diff.as_mut().unwrap().commits = true;
    app.git = RepoGit {
        sampled: true,
        repos: ["api", "docs", "forms", "tools", "web"].map(String::from).to_vec(),
        nested: vec![
            RepoSync {
                ahead: 1,
                behind: 1,
                to_push: Some(vec![commit("a", "Add the endpoint")]),
                to_pull: Some(vec![commit("c", "Fix the schema")]),
                ..repo("api")
            },
            RepoSync { upstream: None, ..repo("docs") },
            RepoSync { branch: "master".into(), ..repo("forms") },
            RepoSync { detached: true, branch: "1a2b3c4".into(), upstream: None, ..repo("tools") },
            RepoSync {
                upstream: Some("gitlab/main".into()),
                by_name: true,
                ahead: 2,
                to_push: Some(vec![commit("b", "Web newer"), commit("d", "Web older")]),
                to_pull: Some(Vec::new()),
                ..repo("web")
            },
        ],
        ..RepoGit::default()
    };
    let rows = render(&app, 120, 30);
    let text = rows.join("\n");
    assert!(rows[2].contains(" ⎇ 5 repos ↑3 ↓1 ∙ push / pull"), "{}", rows[2]);
    let row = |needle: &str| rows.iter().position(|r| r.contains(needle)).expect(needle);
    assert!(text.contains(" api     ⎇ main      ↑1 ↓1"), "{text}");
    assert!(text.contains("    ↑ aaaaaaa  Add the endpoint"), "{text}");
    assert!(text.contains("    ↓ ccccccc  Fix the schema"), "{text}");
    assert!(text.contains(" web     ⎇ main      ↑2"), "{text}");
    assert!(text.contains(" forms   ⎇ master    ✓ in sync"), "{text}");
    assert!(text.contains(" docs    ⎇ main      no upstream"), "{text}");
    assert!(text.contains(" tools   ⎇ 1a2b3c4   detached"), "{text}");
    // Pending first, then in sync, then nothing to compare against.
    let order = ["Fix the schema", " web ", " forms ", " docs ", " tools "].map(row);
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{text}");
    assert!(!text.contains("upstream set") && !text.contains("last fetch"), "{text}");
    golden("git_commits_workspace_120x30", &rows);

    // In sync is the calm register — reassurance, not the needs-you accent.
    let buf = cells(&app, 120, 30);
    let y = row(" forms ") as u16;
    let x = rows[y as usize].find('✓').map(|b| rows[y as usize][..b].chars().count()).unwrap();
    assert_eq!(buf[(x as u16, y)].fg, app.theme.calm);

    // Each compared repo says how fresh its answer is.
    let hours_ago = mesimon_core::clock::now_ms() - 3 * 3_600_000 - 60_000;
    app.git.nested[2].fetched_at_ms = hours_ago;
    app.git.nested[1].fetched_at_ms = hours_ago;
    let rows = render(&app, 120, 30);
    let forms = &rows[row(" forms ")];
    assert!(forms.contains("✓ in sync") && forms.ends_with("fetched 3h ago"), "{forms}");
    assert!(!rows[row(" docs ")].contains("fetched"), "nothing compared, no age");

    // One cursor over every repo's commits, in the order drawn: api's push,
    // api's pull, then web's two.
    assert_eq!(app.commit_rows().len(), 4);
    for _ in 0..3 {
        press(&mut app, 'j');
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("key");
    let d = app.diff.as_ref().unwrap();
    let want = DiffTarget::Commit { oid: "d".repeat(40), repo: Some("web".into()) };
    assert_eq!(d.target, want);
    let rows = render(&app, 120, 30);
    assert!(rows[2].contains(" web ∙ ddddddd Web older ∙ to push ∙ 1 file"), "{}", rows[2]);

    // A meta repo's own branch is a row too, named by the board, and the
    // repos' sum rides a clause of its own on the checkout's title.
    app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE).expect("key");
    app.git.branch = "master".into();
    app.git.upstream = Some("origin/master".into());
    app.git.ahead = 1;
    app.git.to_push = Some(vec![commit("e", "Meta change")]);
    let rows = render(&app, 120, 30);
    let text = rows.join("\n");
    let board = app.board_name();
    let meta = rows.iter().position(|r| r.starts_with(&format!("  {board} "))).expect(&text);
    assert!(rows[meta].contains("⎇ master") && rows[meta].contains("↑1"), "{}", rows[meta]);
    assert!(meta < rows.iter().position(|r| r.starts_with("  api ")).unwrap(), "{text}");
    assert!(rows[2].contains(" ⎇ master ↑1 ∙ 5 repos ↑3 ↓1 ∙ push / pull"), "{}", rows[2]);
    assert_eq!(app.commit_rows()[0].repo, None);
}

/// `f` on the push / pull lists fetches (T-455): hinted above the lists
/// where there is a remote to reach, and each repo's row answers for itself
/// — `fetching…` while it runs, git's own words in the error colour when it
/// failed. Nothing to fetch, or a fetch already running: no hint, no key.
#[test]
fn a_workspace_fetches_from_its_lists_and_each_row_answers() {
    use mesimon_core::command::{RepoGit, RepoSync};
    let repo = |name: &str| RepoSync {
        name: name.into(),
        branch: "main".into(),
        upstream: Some(format!("gitlab/{name}")),
        ..RepoSync::default()
    };
    let seed = |app: &mut App| {
        app.git = RepoGit {
            sampled: true,
            repos: vec!["api".into(), "web".into()],
            nested: vec![repo("api"), repo("web")],
            ..RepoGit::default()
        };
    };
    let (mut app, sent) = App::for_test_logged(
        fixture(false),
        Theme::new(Flavor::Graphite, Profile::TrueColor),
        false,
    );
    install_checkout_diff(&mut app);
    app.diff.as_mut().unwrap().commits = true;
    seed(&mut app);
    let rows = render(&app, 120, 30);
    assert!(rows[5].contains("f fetch"), "{}", rows[5]);
    press(&mut app, 'f');
    assert!(sent.borrow().iter().any(|c| c == "GitFetch"), "{:?}", sent.borrow());

    seed(&mut app);
    app.git.nested[0].fetching = true;
    app.git.nested[1].fetch_error = Some("fatal: Authentication failed".into());
    let rows = render(&app, 120, 30);
    let row = |needle: &str| rows.iter().position(|r| r.contains(needle)).expect(needle);
    assert!(rows[row("  api ")].ends_with("✓ in sync   fetching…"), "{}", rows[row("  api ")]);
    let web = &rows[row("  web ")];
    assert!(web.ends_with("fetch failed: fatal: Authentication failed"), "{web}");
    let buf = cells(&app, 120, 30);
    let y = row("  web ");
    let x = web.find("fetch failed").map(|b| web[..b].chars().count()).unwrap();
    assert_eq!(buf[(x as u16, y as u16)].fg, app.theme.err);
    assert!(!rows[5].contains("f fetch"), "a fetch is running: {}", rows[5]);
    sent.borrow_mut().clear();
    press(&mut app, 'f');
    assert!(!sent.borrow().iter().any(|c| c == "GitFetch"), "the key stands down too");

    // Nothing compared with a remote: nowhere to fetch from.
    seed(&mut app);
    for s in &mut app.git.nested {
        s.upstream = None;
    }
    assert!(!render(&app, 120, 30)[5].contains("f fetch"));
    press(&mut app, 'f');
    assert!(!sent.borrow().iter().any(|c| c == "GitFetch"));
}

#[test]
fn checkout_commits_scroll_to_incoming_and_clamp_after_snapshot_shrinks() {
    let mut app = app_graphite(fixture(false));
    install_checkout_diff(&mut app);
    app.diff.as_mut().unwrap().commits = true;
    app.git = git_state("main", 105, 1, 0);
    app.git.to_push = Some(
        (0..100)
            .map(|i| mesimon_core::command::GitCommit {
                oid: "a".repeat(40),
                subject: format!("outgoing {i} {}", "統一碼".repeat(60)),
            })
            .collect(),
    );
    app.git.to_pull = Some(vec![mesimon_core::command::GitCommit {
        oid: "b".repeat(40),
        subject: "incoming commit".into(),
    }]);
    let text = render(&app, 60, 20).join("\n");
    assert!(text.contains("outgoing 0"));
    assert!(!text.contains("incoming commit"));
    // The window follows the cursor: onto the one incoming commit, the
    // 101st row of the lists, and the truncation note above it.
    app.diff.as_mut().unwrap().commit_idx = 100;
    let text = render(&app, 60, 20).join("\n");
    assert!(text.contains("5 more commits"));
    assert!(text.contains("incoming commit"));
    assert!(text.contains("TO PULL (1)"), "a list's first commit keeps its heading");
    assert!(!text.contains("outgoing 0"));
    assert!(app.diff.as_ref().unwrap().pager.view.get().max > 0);
    // And back up to the top, heading and all.
    app.diff.as_mut().unwrap().commit_idx = 0;
    let text = render(&app, 60, 20).join("\n");
    assert!(text.contains("TO PUSH (105)") && text.contains("outgoing 0"), "{text}");
    app.git.ahead = 0;
    app.git.behind = 0;
    let _ = render(&app, 60, 20);
    assert_eq!(app.diff.as_ref().unwrap().pager.view.get().offset, 0);
}

#[test]
fn empty_diffs_say_no_changes_and_titles_omit_density() {
    for checkout in [false, true] {
        let mut app = app_graphite(fixture(false));
        if checkout {
            install_checkout_diff(&mut app);
        } else {
            install_diff(&mut app);
        }
        for density in [1, 3, 8] {
            app.diff.as_mut().unwrap().density = density;
            let rows = render(&app, 120, 30);
            assert!(!rows[2].contains(super::diff::density_word(density)), "{}", rows[2]);
        }
        app.diff.as_mut().unwrap().files.clear();
        let rows = render(&app, 120, 30);
        assert!(rows[2].contains("∙ no changes"), "{}", rows[2]);
        assert!(!rows[2].contains("0 files"), "{}", rows[2]);
        assert!(!rows[2].contains("uncommitted"), "{}", rows[2]);
        assert!(!rows[2].contains("+0 -0"), "{}", rows[2]);
    }
}

#[test]
fn focusing_git_preserves_header_text_and_geometry() {
    for width in [60, 80, 100, 120, 160] {
        for branch in ["main", "msmn/T-124-git-status-pull-push-indication"] {
            let mut app = app_graphite(fixture(false));
            app.git = git_state(branch, 2, 1, 3);
            app.force_update_ready();
            let before = render(&app, width, 30)[0].clone();
            app.header_focus = true;
            assert_eq!(render(&app, width, 30)[0], before, "width {width}, branch {branch}");
        }
    }
}

/// The checkout diff is the same screen answering a different question, and
/// the three places it has to say so (T-221).
#[test]
fn checkout_diff_says_uncommitted_and_offers_the_checkout_terminal() {
    let mut app = app_graphite(fixture(false));
    install_checkout_diff(&mut app);
    let rows = lines_of(&cells(&app, 120, 30));

    // The header's leaf is the ticket a diff belongs to; this one belongs to
    // the repository, which the breadcrumb already names.
    assert!(rows[0].starts_with(" DIFF   mesimon › kanban-tui"), "{}", rows[0]);
    assert!(!rows[0].contains('>') || rows[0].matches('>').count() == 1, "no leaf: {}", rows[0]);
    // Measured against itself, in a word rather than an oid.
    assert!(rows[2].contains("⎇ main ∙ uncommitted ∙ 2 files"), "{}", rows[2]);
    assert!(!rows[2].contains(" vs "), "{}", rows[2]);
    assert!(!rows[2].contains("worktree evicted"), "{}", rows[2]);

    // `!` is the project's terminal on the diff's own target (T-273): here
    // the checkout, so the overlay's word says nothing of a worktree. The
    // footer no longer hints it at all (T-277: `?` is where a standing key
    // is listed). (Before T-273 it was a foreground shell in the worktree
    // and inert on this diff.)
    let footer = rows.last().unwrap();
    assert!(!footer.contains("terminal"), "{footer}");
    assert!(footer.contains("q back"), "{footer}");
    let help = mesimon_core::keymap::overlay(mesimon_core::keymap::Scope::Diff, &app.ctx());
    let (_, hint) = help
        .iter()
        .flat_map(|(_, rows)| rows.iter())
        .find(|(key, _)| *key == "!")
        .expect("the overlay lists the terminal");
    assert_eq!(*hint, "terminal");
    assert_eq!(
        mesimon_core::keymap::resolve(
            mesimon_core::keymap::Scope::Diff,
            mesimon_core::keymap::Key::Char('!'),
            &app.ctx()
        ),
        Some(mesimon_core::keymap::Verb::Terminal)
    );

    // Every row is uncommitted here, so `D` would be a letter on every line
    // saying nothing; `U` still earns its cell.
    let listed: String = rows.iter().filter(|r| r.contains("AGENTS.md")).cloned().collect();
    assert!(listed.contains("AU AGENTS.md"), "the untracked row is an add, and says it: {listed}");
    assert!(!rows.iter().any(|r| r.contains("MD ")), "no dirty letter on a checkout diff");

    // And `q` lands on the board, not on some ticket page.
    press(&mut app, 'q');
    assert!(matches!(app.screen, Screen::Board));
    assert!(app.diff.is_none());
}

/// `v` on the board opens it for real, through dispatch and the wire.
#[test]
fn board_v_opens_the_checkout_diff() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    assert!(app.ctx().git_repo, "a sampled checkout is what the key needs");
    press(&mut app, 'v');
    assert!(matches!(app.screen, Screen::Diff));
    let d = app.diff.as_ref().unwrap();
    assert!(!d.is_branch(), "the board's v is the checkout's, whatever the cursor is over");
    assert_eq!(d.branch, "main");
    assert_eq!(app.diff_ticket(), None, "no ticket is the subject here");

    // Without a repository under it the key does nothing at all.
    let mut bare = app_graphite(fixture(false));
    press(&mut bare, 'v');
    assert!(matches!(bare.screen, Screen::Board));
    assert!(bare.diff.is_none());
}

/// The board's own top row as a cursor position (T-305): `k` off a column
/// header paints the git clause on the elevated surface — surrounding gaps
/// stay on the page, the greys on the `sel` ramp — takes the cursor bar off the column
/// header while leaving it its band, and hands the footer to `Scope::Header`,
/// where Enter is the checkout diff.
#[test]
fn golden_board_header_bar_120() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.git = git_state("main", 2, 1, 3);
    press(&mut app, 'k');
    assert!(app.on_column_header(), "one press onto the column header");
    press(&mut app, 'k');
    assert!(app.header_focus, "the second lands on the row above it");

    let buf = cells(&app, 120, 30);
    let band = Color::Rgb(0x27, 0x2B, 0x31);
    // ` ⎇ main ↑2 ↓1 ∙ 3 changed ` starts after `mesimon › kanban-tui`.
    // A CELL index, never a byte offset into the row: the breadcrumb ahead of
    // the clause is not ASCII (`›` is three bytes), so `str::find` would land
    // two cells late.
    let at = (0..120u16).find(|&x| buf[(x, 0)].symbol() == "⎇").expect("the clause is drawn");
    for x in [at, at + 12, at + 23] {
        assert_eq!(buf[(x, 0)].bg, band, "the focused clause is painted at {x}");
    }
    assert_ne!(buf[(at - 1, 0)].bg, band, "the repository gap stays on the page");
    assert_ne!(buf[(at + 24, 0)].bg, band, "the following gap stays on the page");
    // The column keeps its band — that is what says where `j` goes back to —
    // and gives the cursor bar up.
    assert_eq!(buf[(40, 2)].bg, band, "the cursor column is still the cursor column");
    assert_eq!(buf[(31, 2)].symbol(), " ", "no cursor bar on the column header");

    let lines = render(&app, 120, 30);
    let foot = lines.last().unwrap();
    assert!(foot.contains("HEADER"), "{foot:?}");
    assert!(foot.contains("enter diff"), "{foot:?}");
    assert!(foot.contains("j back to the board"), "{foot:?}");
    assert!(!foot.contains("esc menu"), "esc pops off the row up here: {foot:?}");
    golden("board_header_bar_120x30", &lines);
}

/// Enter on the focused clause is the board's `v`, through dispatch and the
/// wire; `q` comes back to the board with the row still holding the cursor.
#[test]
fn enter_on_the_header_bar_opens_the_checkout_diff() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    press(&mut app, 'k');
    press(&mut app, 'k');
    assert_eq!(app.scope(), mesimon_core::keymap::Scope::Header);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("enter");
    assert!(matches!(app.screen, Screen::Diff));
    let d = app.diff.as_ref().unwrap();
    assert!(!d.is_branch(), "the top row is the repository's, like the board under it");
    assert_eq!(app.diff_ticket(), None);
    press(&mut app, 'q');
    assert!(matches!(app.screen, Screen::Board));
    assert!(app.header_focus, "and the cursor is where it was left");
}

/// The board's `v` no longer teaches itself in the header (T-305): the git
/// clause is a place the cursor can stand, so the key that reads it is the
/// footer's to name once the cursor is there. It stays off the board's own
/// footer — that one is the selection's — and `?` still lists it.
#[test]
fn the_header_no_longer_spells_the_diff_key() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("∙ 3 changed   7 tickets"), "{head:?}");
    assert!(!head.contains("v diff"), "the count no longer carries the key: {head:?}");

    let ctx = app.ctx();
    let (left, _) = mesimon_core::keymap::footer_split(mesimon_core::keymap::Scope::Board, &ctx);
    assert!(!left.iter().any(|b| b.show == "v"), "and stays off the footer");
    // Overlay-only means the overlay still has it — that is the whole bargain.
    let overlay = mesimon_core::keymap::overlay(mesimon_core::keymap::Scope::Board, &ctx);
    assert!(
        overlay.iter().any(|(_, items)| items.iter().any(|(show, _)| *show == "v")),
        "`?` is where a prio-0 key is always listed"
    );
    assert_eq!(
        mesimon_core::keymap::resolve(
            mesimon_core::keymap::Scope::Board,
            mesimon_core::keymap::Key::Char('v'),
            &ctx
        ),
        Some(mesimon_core::keymap::Verb::OpenDiff)
    );
}

#[test]
fn golden_diff_screen_140() {
    // ≥140: the file list widens to the 08 §10.2 outline width (36).
    let mut app = app_graphite(fixture(false));
    install_diff(&mut app);
    golden("diff_140x40", &render(&app, 140, 40));
}

#[test]
fn golden_diff_screen_100() {
    // 100 is the two-pane floor (08 §10.2 minus the rail): soft-wrap is
    // doing real work in the 68-column hunk pane here.
    let mut app = app_graphite(fixture(false));
    install_diff(&mut app);
    golden("diff_100x24", &render(&app, 100, 24));
}

#[test]
fn golden_releases_120() {
    let mut app = app_graphite(fixture(false));
    install_releases(&mut app);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("this build")), "the build's entry is marked");
    golden("releases_120x30", &lines);
}

#[test]
fn golden_releases_scrolled_120() {
    // Fourteen rows in: the top entry's band is off the window, so it is
    // pinned to the first row while its notes scroll under it.
    let mut app = app_graphite(fixture(false));
    install_releases(&mut app);
    app.releases
        .as_ref()
        .expect("state")
        .pager
        .request
        .set(Some((crate::ui::releases::DOC_KEY, 14)));
    let lines = render(&app, 120, 30);
    assert!(lines[4].contains("v0.9.0-alpha.3"), "band pinned: {:?}", lines[4]);
    golden("releases_scrolled_120x30", &lines);
}

#[test]
fn golden_releases_160() {
    // Wider than the measure: the column stays a hundred cells and centres.
    let mut app = app_graphite(fixture(false));
    install_releases(&mut app);
    golden("releases_160x30", &render(&app, 160, 30));
}

/// The menu row opens the real changelog on this build's entry; the diff's
/// reading keys page it, `n`/`N` step by release, `q` returns to the board.
#[test]
fn test_release_notes_from_the_menu() {
    use mesimon_core::keymap::{self, Verb};
    let mut app = app_graphite(fixture(false));
    let ctx = app.ctx();
    let idx = keymap::menu_items(&ctx)
        .iter()
        .position(|m| m.verb == Verb::ReleaseNotes)
        .expect("the release notes row");
    app.mode = Mode::Menu { idx };
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("enter");
    assert!(matches!(app.screen, Screen::Releases));
    let build = concat!("v", env!("CARGO_PKG_VERSION"));
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains("RELEASES"), "chip: {:?}", lines[0]);
    assert!(lines[2].contains(&format!("this is {build}")), "ident: {:?}", lines[2]);
    assert!(lines[4].contains(build) && lines[4].contains("this build"), "band: {:?}", lines[4]);
    assert!(lines.last().expect("footer").contains("next / previous release"));

    // `}` pages — a glide, as on the preview and the diff (T-246: one
    // pager, one motion); `{` back to the top.
    press(&mut app, '}');
    assert!(app.animating(), "a page turn on the notes glides");
    let page = app.releases.as_ref().expect("state").pager.view.get().page;
    assert!(page > 1);
    assert_eq!(app.releases.as_ref().expect("state").pager.view.get().offset, page / 4);
    press(&mut app, '{');
    assert_eq!(app.releases.as_ref().expect("state").pager.view.get().offset, 0);
    // `n` lands the second release's band on the first row; `N` comes back.
    press(&mut app, 'n');
    let _ = render(&app, 120, 30);
    let lines = render(&app, 120, 30);
    let second = &app.releases.as_ref().expect("state").releases[1].tag;
    assert!(lines[4].contains(second.as_str()), "n: {:?}", lines[4]);
    press(&mut app, 'N');
    assert_eq!(app.releases.as_ref().expect("state").pager.view.get().offset, 0);
    // `j` scrolls one row and never past the end.
    press(&mut app, 'j');
    assert_eq!(app.releases.as_ref().expect("state").pager.view.get().offset, 1);
    press(&mut app, 'G');
    press(&mut app, 'k');
    assert_eq!(app.releases.as_ref().expect("state").pager.view.get().offset, 0);
    press(&mut app, 'q');
    assert!(matches!(app.screen, Screen::Board));
    assert!(app.releases.is_none());
}

/// The real `CHANGELOG.md`, every page of it, at three widths: no rule or
/// box glyph reaches a cell (L1 — markdown is full of them), and every
/// release's band is reachable by `n`.
#[test]
fn test_real_changelog_reads_lawfully() {
    use mesimon_core::relnotes;
    let releases = relnotes::parse(relnotes::SOURCE);
    for (w, h) in [(120u16, 30u16), (100, 24), (200, 50)] {
        let mut app = app_graphite(fixture(false));
        app.releases = Some(crate::app::ReleasesState::new(
            releases.clone(),
            concat!("v", env!("CARGO_PKG_VERSION")),
        ));
        app.screen = Screen::Releases;
        let _ = render(&app, w, h);
        let st = app.releases.as_ref().expect("state");
        let (max, page) = (st.pager.view.get().max, st.pager.view.get().page);
        assert_eq!(st.doc.borrow().as_ref().expect("drawn").starts.len(), releases.len());
        let mut top = 0;
        loop {
            st.pager.jump(top);
            for line in render(&app, w, h) {
                for c in line.chars() {
                    let u = c as u32;
                    assert!(
                        !(0x2500..=0x257F).contains(&u),
                        "{w}x{h} top {top}: drawn structure {c:?} in {line:?}"
                    );
                }
            }
            if top >= max {
                break;
            }
            top += page;
        }
    }
}

/// T-444: the notes are laid out once per width and flavor, not once per
/// frame — a glide draws sixty frames a second and a held `j` one per key,
/// and each used to parse and wrap the whole changelog to show a window.
#[test]
fn test_release_notes_render_once() {
    let mut app = app_graphite(fixture(false));
    install_releases(&mut app);
    let doc =
        |app: &App| app.releases.as_ref().and_then(|r| r.doc.borrow().clone()).expect("drawn");
    let _ = render(&app, 120, 30);
    let first = doc(&app);
    press(&mut app, 'j');
    let _ = render(&app, 120, 30);
    press(&mut app, '}');
    let _ = render(&app, 120, 30);
    assert!(std::rc::Rc::ptr_eq(&first, &doc(&app)), "a scroll reuses the document");
    let _ = render(&app, 160, 30);
    assert!(!std::rc::Rc::ptr_eq(&first, &doc(&app)), "a resize lays it out again");
}

#[test]
fn golden_diff_screen_narrow_90() {
    // Below the breakpoint: single pane (file list first, z p swaps).
    let mut app = app_graphite(fixture(false));
    install_diff(&mut app);
    golden("diff_90x24", &render(&app, 90, 24));
    if let Some(d) = app.diff.as_mut() {
        d.swap = true;
    }
    golden("diff_90x24_swap", &render(&app, 90, 24));
}

#[test]
fn golden_card_branch_line_120() {
    // The board card's worktree mark + merge-available state (M4a surface,
    // golden owed since; spec §G item 7).
    let mut app = app_graphite(fixture(false));
    app.worktrees = vec![mesimon_core::command::WorktreeItem {
        ticket: ulid_n(3),
        branch: "msmn/T-3-fix-osc-11-detection".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-3-fix-osc-11-detection".into()),
        repos: vec![],
    }];
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    golden("board_worktree_120x30", &render(&app, 120, 30));
}

#[test]
fn a_worktree_refusal_is_readable_on_a_card_without_sessions() {
    let mut app = app_graphite(fixture(false));
    let wt = mesimon_core::command::WorktreeItem {
        ticket: ulid_n(1),
        detail: Some("worktree kept: branch is not merged".into()),
        ..tagged_worktree()
    };
    let id = wt.ticket;
    app.board_mut().sessions.retain(|s| s.ticket != id);
    app.worktrees = vec![wt];
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|line| line.contains("worktree kept:")), "{lines:?}");
}

/// T-309: a ticket set to a worktree of its own before anyone has started on
/// it. Provisioning is lazy — the tree is cut at the first spawn — so between
/// the pick and that spawn the card drew NOTHING at all, and shift+tab on the
/// board (which is what put the pick on this screen) had no answer to show
/// for itself. One dot, in the dormant register: less than `queued`'s three.
#[test]
fn a_worktree_asked_for_but_not_cut_wears_a_dormant_mark() {
    let mut app = app_graphite(fixture(false));
    let mark = crate::glyphs::branch_mark(crate::glyphs::Tier::Unicode);
    let planned = format!("{mark}\u{b7}");
    let marked = |app: &App| {
        render(app, 120, 30).iter().filter(|l| l.contains(mark)).cloned().collect::<Vec<_>>()
    };
    assert!(marked(&app).is_empty(), "the shared checkout says nothing");
    for t in app.board_mut().tickets.iter_mut().filter(|t| t.id == ulid_n(1)) {
        t.workspace = Some(mesimon_core::board::WorkspaceStrategy::Worktree);
    }
    app.cursor_row = Some(0);
    let rows = marked(&app);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains(&planned), "{rows:?}");
    // The mark is right-aligned against the age slot, so its width IS the
    // glyph's column — see `the_worktree_glyph_holds_one_column`.
    assert_eq!(unicode_width::UnicodeWidthStr::width(planned.as_str()), 2);
    golden("board_worktree_planned_120x30", &render(&app, 120, 30));
    // A binding, once there is one, takes the mark back: the dot is the gap
    // between the choice and the tree, not a second way to say worktree.
    app.worktrees = vec![mesimon_core::command::WorktreeItem {
        ticket: ulid_n(1),
        branch: "msmn/T-1-decay-treatments".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 0,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-1".into()),
        repos: vec![],
    }];
    let rows = marked(&app);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(!rows[0].contains(&planned), "{rows:?}");
}

#[test]
fn a_rebase_worktree_mark_is_colored_only_with_unmerged_commits() {
    let mut app = app_graphite(fixture(false));
    app.cursor_row = None;
    let tier = crate::glyphs::Tier::Unicode;
    let mark = format!("{}{}", crate::glyphs::branch_mark(tier), crate::glyphs::behind_mark(tier));
    for (ahead, color) in [(0, app.theme.rest.dim2), (2, app.theme.calm)] {
        app.worktrees = vec![mesimon_core::command::WorktreeItem {
            ahead,
            needs_rebase: true,
            ..tagged_worktree()
        }];
        let buf = cells(&app, 120, 30);
        let lines = lines_of(&buf);
        let (y, row) = lines
            .iter()
            .enumerate()
            .find(|(_, row)| row.contains(&mark))
            .expect("the rebase mark keeps its down glyph");
        let x = row[..row.find(&mark).unwrap()].width() as u16;
        for dx in 0..2 {
            assert_eq!(buf[(x + dx, y as u16)].fg, color, "ahead={ahead}");
        }
    }
}

/// The worktree mark is right-aligned against the fixed age slot, so its
/// WIDTH is its glyph's column: a state char beside the branch glyph pulls
/// the glyph one cell left, and a clean attached worktree — the one arm with
/// nothing to report — used to render one cell narrower and sit a column
/// right of every other card's, with the freed cell handed back to the
/// title. The board reads down a column, so the anchor is the glyph.
#[test]
fn the_worktree_glyph_holds_one_column() {
    use unicode_width::UnicodeWidthStr;
    let wt = |id: u128, ahead: u32, merged: bool| mesimon_core::command::WorktreeItem {
        merged_in: String::new(),
        merged_oid: String::new(),
        ticket: ulid_n(id),
        branch: format!("msmn/T-{id}"),
        status: "attached".into(),
        merged,
        conflict: false,
        ahead,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/x".into()),
        repos: vec![],
    };
    let mut app = app_graphite(fixture(false));
    // T-3 and T-4 share IN PROGRESS, so the two cards sit one above the other.
    app.worktrees = vec![wt(3, 2, false), wt(4, 0, false)];
    let mark = crate::glyphs::branch_mark(crate::glyphs::Tier::Unicode);
    let col = |l: &str| l.find(mark).map(|b| l[..b].width());
    let cols: Vec<usize> = render(&app, 120, 30).iter().filter_map(|l| col(l)).collect();
    assert_eq!(cols.len(), 2, "expected both worktree cards to draw a mark");
    assert_eq!(cols[0], cols[1], "the ahead and the clean mark sit in different columns");
    // And the state char never widens the slot past its neighbour's.
    app.worktrees = vec![wt(3, 0, true), wt(4, 0, false)];
    let cols: Vec<usize> = render(&app, 120, 30).iter().filter_map(|l| col(l)).collect();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0], cols[1], "the merged and the clean mark sit in different columns");
    // The crown's residue on one card (T-807) sits before the mark, never
    // between it and the age, so the mark keeps its neighbour's column.
    app.crown_residue.insert(ulid_n(3));
    let rows = render(&app, 120, 30);
    let crown = crate::glyphs::crown(crate::glyphs::Tier::Unicode);
    assert!(rows.iter().any(|l| l.contains(crown)), "the residue is drawn");
    let cols: Vec<usize> = rows.iter().filter_map(|l| col(l)).collect();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0], cols[1], "the residue pushed its card's mark out of column");
}

/// Shift+Enter on a worktree ticket parks the spawn while the worktree is
/// cut, so there is no session record to hang the launch mark on — and that
/// is exactly the longest wait on the board. The binding's own status stands
/// in for the record: provisioning is lazy, so a queued binding IS a parked
/// spawn (author 2026-09-01).
#[test]
fn a_provisioning_ticket_launches_too() {
    let mut app = app_graphite(fixture(false));
    let wt = |status: &str| mesimon_core::command::WorktreeItem {
        ticket: ulid_n(1),
        branch: "msmn/T-1-decay-treatments".into(),
        status: status.into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 0,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: None,
        repos: vec![],
    };
    // T-1 has no sessions at all, so whatever mark sits in front of its
    // title is the launch one. The board row spans every column — hence the
    // title in the needle, or T-3's real spinner answers for it.
    let mark = crate::glyphs::launching(crate::glyphs::Tier::Unicode, 0);
    let want = format!("{mark} Decay treatments");
    let launching = |app: &App| render(app, 120, 30).iter().any(|l| l.contains(&want));
    assert!(!launching(&app), "an unprovisioned card already had the mark");
    for status in ["queued", "provisioning"] {
        app.worktrees = vec![wt(status)];
        assert!(launching(&app), "{status} card says nothing");
    }
    // Attached is the end of the wait — the mark goes with it.
    app.worktrees = vec![wt("attached")];
    assert!(!launching(&app), "attached card still launching");
}

/// A registered tag's colour as the theme paints it.
fn tag_tint(app: &App, group: u8, name: &str) -> Color {
    let tag = app.board.tag_def(group, name).expect("registered");
    app.theme.pip(tag.tint().expect("a colour") as usize)
}

/// The tags fixture keeps its own tickets so the thirteen board goldens above
/// stay byte-identical: an untagged card must render exactly as it did before
/// tags existed, which is what the zero-width tag zone buys.
fn fixture_tagged() -> Board {
    let mut b = fixture(false);
    let tag = |b: &mut Board, id: u128, pairs: &[(u8, &str)]| {
        for (g, name) in pairs {
            let _ = b.register_tag(*g, name);
        }
        if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(id)) {
            for (g, name) in pairs {
                t.set_tag(*g, Some((*name).to_string()));
            }
        }
    };
    tag(&mut b, 3, &[(1, "BUG"), (2, "STAGING")]);
    // T-7's only session is asleep: the fixture's card for the third level.
    tag(&mut b, 7, &[(1, "FTR")]);
    tag(&mut b, 1, &[(1, "FTR")]);
    // Four tags on one card: the run caps at three and collapses to `+1`.
    tag(&mut b, 5, &[(1, "REGR"), (2, "PRODUCTION"), (3, "auth"), (4, "p1")]);
    b
}

/// Goldens capture `.symbol()` only, and the mark is paint with no symbol at
/// all — so nothing above would notice if it vanished. This is the test that
/// actually looks at the colour.
#[test]
fn test_the_bar_carries_the_tags_in_their_own_tints() {
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 0;
    let buf = cells(&app, 120, 30);
    let lines = render(&app, 120, 30);
    // Column 0's cards start at the board's one-cell left margin, and the
    // bar IS the mark — the card spends no cell of its own on tags.
    let bar_x = 1u16;

    // T-1 "Decay treatments" wears exactly one tag (FTR): the bar is painted
    // in its tint and asks for no stroke.
    let y = lines.iter().position(|l| l.contains("Decay treatments")).expect("card") as u16;
    // "Decay treatments" is the first card of the cursor column, so it is the
    // cursor card and wears its tag at full strength.
    let tint = tag_tint(&app, 1, "FTR");
    let cell = &buf[(bar_x, y)];
    assert_eq!(cell.symbol(), " ", "the bar drew a glyph");
    assert_eq!(cell.bg, tint, "the bar is not painted in the tag's tint");
    assert!(!cell.modifier.contains(Modifier::UNDERLINED), "one tag, but a stroke appeared");

    // An untagged card keeps the neutral bar the state ladder gave it.
    let uy = lines.iter().position(|l| l.contains("Keymap validator")).expect("card") as u16;
    let plain = &buf[(bar_x, uy)];
    assert_ne!(plain.bg, tint, "an untagged card wore a tag colour");
    assert!(!plain.modifier.contains(Modifier::UNDERLINED));
}

/// The first tag runs the card's stripe, one cell wide, open or closed; its
/// last row leaves a space on the row's own surface, and the second tag is a
/// half block in the row under it (T-1159).
#[test]
fn test_the_second_tag_hangs_under_the_stripe() {
    let path = write_transcript("tags-split", &reply_record("Rebased and green."));
    for flavor in crate::theme::Flavor::ALL {
        for selected in [false, true] {
            for peek in [false, true] {
                let mut b = fixture_tagged();
                attach_transcript(&mut b, &path);
                let mut app = app_graphite(b);
                app.theme = crate::theme::Theme::new(flavor, crate::theme::Profile::TrueColor);
                app.cursor_col = if selected { 1 } else { 0 };
                app.cursor_row = Some(0);
                app.peek = peek;
                let at = |group, name| tag_tint(&app, group, name);
                let (first, second) = (at(1, "BUG"), at(2, "STAGING"));
                let lines = render(&app, 120, 30);
                let top = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card") as u16;
                let buf = cells(&app, 120, 30);
                let x = (30..60).find(|x| buf[(*x, top)].bg == first).expect("tag bar");
                assert_ne!(buf[(x + 1, top)].bg, first, "the bar is one cell");
                let surface = if selected { app.theme.selected_bg } else { app.theme.bg }.unwrap();
                let mut y = top;
                while buf[(x, y)].symbol() == " " && buf[(x, y)].bg == first {
                    y += 1;
                }
                let rows = y - top + 1;
                assert_eq!(buf[(x, y)].symbol(), "▁", "the stripe's last row at {x},{y}");
                assert_eq!(buf[(x, y)].bg, first);
                assert_eq!(buf[(x, y)].fg, surface, "the space is the row's own surface");
                assert_eq!(buf[(x, y + 1)].symbol(), "▀", "the second tag under it");
                assert_eq!(buf[(x, y + 1)].fg, second);
                assert!(rows >= if selected && peek { 3 } else { 1 }, "{rows} rows");
            }
        }
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A tag with no colour takes no block (T-1184): with BUG colorless, the
/// stripe is STAGING's and nothing hangs under the card; the open card still
/// names BUG, on the grey chip; the picker shows its swatch as `░░`.
#[test]
fn test_a_colorless_tag_takes_no_block_and_keeps_its_name() {
    let path = write_transcript("tags-colorless", &reply_record("Rebased and green."));
    let mut b = fixture_tagged();
    attach_transcript(&mut b, &path);
    b.set_tag_color(1, "BUG", mesimon_core::board::NO_TINT).expect("no colour");
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.peek = true;
    let staging = tag_tint(&app, 2, "STAGING");
    let grey = app.theme.colorless_tag();
    let lines = render(&app, 120, 30);
    let buf = cells(&app, 120, 30);
    let top = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card") as u16;
    let x = (30..60).find(|x| buf[(*x, top)].bg == staging).expect("STAGING runs the stripe");
    let mut y = top;
    while buf[(x, y)].bg == staging {
        assert_ne!(buf[(x, y)].symbol(), "▁", "one block has no end, at {x},{y}");
        y += 1;
    }
    assert_ne!(buf[(x, y)].symbol(), "▀", "nothing hangs under the card");
    let chip = (top..top + 8).find_map(|y| {
        (0..118u16)
            .find(|x| {
                ["B", "U", "G"]
                    .iter()
                    .enumerate()
                    .all(|(i, c)| buf[(x + i as u16, y)].symbol() == *c)
            })
            .map(|x| &buf[(x, y)])
    });
    assert_eq!(chip.expect("the open card names BUG").bg, grey, "on the grey chip");

    app.tag_armed = Some(crate::app::TagArm {
        ticket: Some(ulid_n(3)),
        row: 0,
        col: 1,
        naming: None,
        forget_armed: false,
    });
    let lines = render(&app, 120, 30);
    let buf = cells(&app, 120, 30);
    let y = lines.iter().position(|l| l.contains("░░BUG") || l.contains("░░•BUG"));
    let y = y.expect("BUG's swatch is a light shade") as u16;
    let x = (0..120u16).find(|x| buf[(*x, y)].symbol() == "░").expect("swatch");
    assert_eq!(buf[(x, y)].fg, grey);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Selection and sleep do not dim tag identity.
#[test]
fn test_tags_keep_full_strength_off_the_cursor() {
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 0;
    let tint = tag_tint(&app, 1, "FTR");
    for row in [0, 1] {
        app.cursor_row = Some(row);
        let buf = cells(&app, 120, 30);
        let lines = lines_of(&buf);
        for (name, x) in [("Decay treatments", 1), ("Painted accent", 91)] {
            let y = lines.iter().position(|l| l.contains(name)).expect("card") as u16;
            assert_eq!(buf[(x, y)].bg, tint);
            assert_eq!(buf[(x, y)].symbol(), " ");
        }
    }
}

/// The two loudnesses are the CARD's, not the palette's: an untagged board
/// steps too. This is the one that shipped broken twice — the levels only
/// reached tag tints, so an untagged card off the cursor looked exactly like
/// the cursor card. And a parked ticket is NOT a third step: it sits at rest
/// with every other card off the cursor (the quieter level was cut
/// 2026-09-02 as too muted; the glyph is what says asleep).
#[test]
fn test_an_untagged_block_ladders_too() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    app.cursor_row = Some(0); // "Decay treatments": no sessions, and the cursor card
    let buf = cells(&app, 120, 30);
    let lines = render(&app, 120, 30);
    let bar = |needle: &str, lines: &[String], buf: &ratatui::buffer::Buffer, x: u16| {
        let y = lines.iter().position(|l| l.contains(needle)).expect("card") as u16;
        buf[(x, y)].bg
    };
    let selected = bar("Decay treatments", &lines, &buf, 1);
    let resting = bar("Keymap validator", &lines, &buf, 1);
    // T-7's only session is asleep; its column starts near the right edge.
    let sleeping = bar("Painted accent bar", &lines, &buf, 91);
    assert_ne!(selected, resting, "selection did not brighten the block");
    assert_eq!(resting, sleeping, "a sleeping ticket must wear the ordinary resting block");

    // And they are ordered: further from the page ground means louder.
    let lum = |c: ratatui::style::Color| match c {
        ratatui::style::Color::Rgb(r, g, b) => r as u32 + g as u32 + b as u32,
        other => panic!("the block is not painted: {other:?}"),
    };
    assert!(lum(selected) > lum(resting), "the cursor card must be the loudest");
}

/// A tagged card that is waiting wears BOTH: the tag on the bar, the alarm
/// on the inverted title row and the glyph. The bar carries tags only, so
/// needs-you had to survive without it — and it does, on the loudest surface
/// the board has.
#[test]
fn test_a_waiting_card_still_shouts() {
    for flavor in crate::theme::Flavor::ALL {
        for selected in [false, true] {
            let mut b = fixture_tagged();
            let mut session = session(
                42,
                ulid_n(3),
                SessionKind::Claude,
                SessionState::RequiresAction { reason: Reason::Permission },
            );
            session.waiting_since = Some(1);
            b.sessions.push(session);
            let mut app = app_graphite(b);
            app.theme = crate::theme::Theme::new(flavor, crate::theme::Profile::TrueColor);
            app.cursor_col = if selected { 1 } else { 0 };
            let buf = cells(&app, 120, 30);
            let lines = lines_of(&buf);
            let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card") as u16;
            let surface = if selected { app.theme.selected_bg } else { app.theme.bg }.unwrap();
            let tint = |group, name| tag_tint(&app, group, name);
            let x = (30..60).find(|x| buf[(*x, y)].bg == tint(1, "BUG")).expect("tags");
            assert_eq!(buf[(x + 1, y)].bg, app.theme.attn, "the title keeps its alarm band");
            // The stripe's last row: the space keeps the card's surface.
            let y = (y..30).find(|y| buf[(x, *y)].symbol() == "▁").expect("the stripe's end");
            assert_eq!(buf[(x, y)].bg, tint(1, "BUG"));
            assert_eq!(buf[(x, y)].fg, surface, "keep the space off the attention ground");
            assert_eq!(buf[(x, y + 1)].fg, tint(2, "STAGING"));
        }
    }
}

/// Tags now spend ink on the underline channel, so the one-saturated-colour
/// law is checked there too: no tag may wear the attention accent.
#[test]
fn test_tag_underlines_never_spend_the_accent() {
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 0;
    for peek in [false, true] {
        app.peek = peek;
        let buf = cells(&app, 120, 30);
        for y in 0..30u16 {
            for x in 0..120u16 {
                let c = &buf[(x, y)];
                assert_ne!(c.bg, ATTN_GRAPHITE, "attn bg at {x},{y} peek={peek}");
                if c.modifier.contains(Modifier::UNDERLINED) {
                    assert_ne!(c.underline_color, ATTN_GRAPHITE, "attn underline at {x},{y}");
                }
            }
        }
    }
}

/// All cards reserve the same one cell: adding a second tag only changes
/// the stripe's end and the named chips, never title position, available
/// width or the board's height (T-1159).
#[test]
fn test_the_second_tag_costs_no_width() {
    let plain = |lines: Vec<String>| -> Vec<String> {
        lines.iter().map(|l| l.replace(['▁', '▀'], " ").trim_end().to_string()).collect()
    };
    for peek in [false, true] {
        let mut two = app_graphite(fixture_tagged());
        two.cursor_col = 1;
        two.cursor_row = Some(0);
        two.peek = peek;
        let mut one = app_graphite(fixture_tagged());
        one.cursor_col = 1;
        one.cursor_row = Some(0);
        one.peek = peek;
        one.board_mut().ticket_mut(ulid_n(3)).expect("ticket").set_tag(2, None);
        // The peek row names the tags, so it legitimately differs; every
        // other row must be identical.
        let (a, b) = (plain(render(&two, 120, 30)), plain(render(&one, 120, 30)));
        assert_eq!(a.len(), b.len(), "peek {peek}: the board changed height");
        for (x, y) in a.iter().zip(&b) {
            if x.contains("STAGING") {
                continue;
            }
            assert_eq!(x, y, "peek {peek}: the second tag moved something");
        }
    }
}

/// The editor's hardware cursor uses the same fixed inset as its title,
/// including in narrow columns and the ASCII fallback profiles.
#[test]
fn test_tag_count_keeps_the_title_editor_aligned() {
    use super::card;
    use crate::theme::{Flavor, Profile};
    let buffer = crate::text::EditBuffer::from_text("hello".into(), 100);
    for profile in
        [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
    {
        let theme = crate::theme::Theme::new(Flavor::Graphite, profile);
        for width in [12, 29, 48] {
            let bar = crate::tags::BAR;
            let ctx = card::CardCtx {
                theme: &theme,
                width,
                now_ms: 0,
                spin: 0,
                names_key: true,
                row: false,
                elsewhere: &Default::default(),
            };
            let mut previous = None;
            for n in 0..=2 {
                let worn: Vec<_> = (0..n)
                    .map(|n| crate::tags::Painted { name: "tag".into(), tint: Some(n) })
                    .collect();
                let (line, cursor) = card::render_edit(&ctx, &buffer, &worn);
                let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
                let title_x = text.replace('▉', " ").find("hello").expect("title");
                assert_eq!(title_x, bar + 1);
                assert!(line.width() <= width as usize);
                assert!(cursor < width);
                if let Some(prev) = previous {
                    assert_eq!(cursor, prev);
                }
                previous = Some(cursor);
            }
        }
    }
}

/// The peek names the tags: colour says how many, words say which. The row
/// sits at the card's foot, under the reply (T-829).
#[test]
fn test_the_peek_names_the_tags() {
    let path = write_transcript("tags-peek", &reply_record("Rebased and green."));
    let mut b = fixture_tagged();
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.cursor_col = 1; // T-3 "Fix OSC-11 detection": BUG + STAGING
    app.cursor_row = Some(0);
    app.peek = true;
    let lines = render(&app, 120, 30);
    let title = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card");
    let at = meta_row(&lines, title, "BUG");
    let names = &lines[at];
    assert!(names.contains("STAGING"), "tag row missing: {names:?}");
    let reply = lines.iter().position(|l| l.contains("Rebased and green")).expect("reply");
    assert!(reply < at, "the tags sit under the reply");
    // Painted in their own tints, the same ones the mark under the card uses.
    let buf = cells(&app, 120, 30);
    let tint = tag_tint(&app, 1, "BUG");
    let y = at as u16;
    assert!((30..58u16).any(|x| buf[(x, y)].bg == tint), "the chips are not wearing the tag tint");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The card a quick-tag digit actually lands on usually has no session at
/// all — a backlog ticket — and the row that names its tags used to be gated
/// on the AGENT having a transcript to peek, so the commonest tagged card on
/// the board could never show it. The digit opens the card, the card names
/// the tag, and the reveal expires on its own.
#[test]
fn test_a_quick_tag_names_the_tag_on_a_session_less_card() {
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 0;
    app.cursor_row = Some(0); // T-1 "Decay treatments": wears FTR, has no session.
    let card = |a: &App| {
        let lines = render(a, 120, 30);
        let title = lines.iter().position(|l| l.contains("Decay treatments")).expect("card");
        lines[title + 1].clone()
    };
    // At rest — the reply row off (T-1132) — the card is one line: the
    // stripe says "tagged", never which.
    app.peek = false;
    assert!(!card(&app).contains("FTR"), "no tag row before the press");

    app.tag_flash = Some((ulid_n(1), std::time::Instant::now()));
    assert!(card(&app).contains("FTR"), "the flash names the tag: {:?}", card(&app));
    // In the tag's own tint — the same one the stripe under it is wearing.
    let lines = render(&app, 120, 30);
    let y = lines.iter().position(|l| l.contains("Decay treatments")).expect("card") as u16 + 1;
    let buf = cells(&app, 120, 30);
    let tint = tag_tint(&app, 1, "FTR");
    assert!((1..40u16).any(|x| buf[(x, y)].bg == tint), "the chip is not wearing the tint");

    // A moment, not a mode — and it belongs to the card it tagged, so the
    // neighbour the cursor is not on stays shut.
    app.tag_flash = Some((ulid_n(2), std::time::Instant::now()));
    assert!(!card(&app).contains("FTR"), "another ticket's flash must not open this card");
}

/// A peeked card with a long vocabulary still names every tag: the names
/// share the row instead of the first one eating it.
#[test]
fn test_a_crowded_peek_row_names_them_all() {
    let path = write_transcript("tags-peek-crowd", &reply_record("Done."));
    let mut b = fixture_tagged();
    attach_transcript(&mut b, &path);
    // Session 31 is on T-3; move the crowded ticket's tags onto it.
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.set_tag(3, Some("auth".into()));
        t.set_tag(4, Some("p1".into()));
    }
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.peek = true;
    let lines = render(&app, 120, 30);
    let title = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card");
    let names = &lines[meta_row(&lines, title, "BUG")];
    // Four tags on a 28-cell card, with the key holding the row's last
    // cells (T-410): the long one gives up cells, the short ones keep
    // theirs, and the one that will not go drops from the tail — the mark
    // under the card still carries the count. The key is never cut.
    for tag in ["BUG", "ST", "auth"] {
        assert!(names.contains(tag), "{tag} went unnamed in {names:?}");
    }
    assert!(names.trim_end().ends_with("T-3"), "the key closes the row: {names:?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The peek names the ticket too (T-410). A session says "T-3" and a resting
/// card never did, so the id was one focus away on every card. With `p` on,
/// the cursor card's meta row closes with its short key, right-aligned under
/// the age slot — tags or no tags — and under `P` every card's key lands in
/// that one column, the way the ages do, so a reader holding an id scans a
/// column rather than every row.
#[test]
fn test_the_peek_names_the_ticket() {
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    // Off (Settings' `off` rung since T-1132): no card names the key. The
    // hover row does (T-471), under the columns, which is not the card's row.
    app.peek = false;
    let lines = render(&app, 120, 30);
    let (columns, below) = lines.split_at(lines.len() - 2);
    assert!(!columns.iter().any(|l| l.contains("T-3")), "no key before `p`");
    assert!(below[0].contains("T-3"), "the hover row names it: {:?}", below[0]);
    app.peek = true;
    let lines = render(&app, 120, 30);
    let title = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card");
    let row = &lines[meta_row(&lines, title, "BUG")];
    assert!(row.find("T-3") > row.find("STAGING"), "key after the chips: {row:?}");
    // Cells, not bytes: the glyph before the title is one cell of three bytes.
    let cells_to = |l: &str, end: usize| UnicodeWidthStr::width(&l[..end]);
    let at = lines[title].find("Fix OSC-11").expect("title");
    let age_end = cells_to(&lines[title], at + lines[title][at..].find(">1y").expect("age") + 3);
    let key_end = cells_to(row, row.rfind("T-3").expect("key") + 3);
    assert_eq!(key_end, age_end, "the key sits under the age slot");
    // `P`: a card with no tags still names itself, and the keys line up.
    app.peek_all = true;
    let lines = render(&app, 120, 30);
    let t2 = lines.iter().position(|l| l.contains("Keymap validator")).expect("untagged card");
    let row2 = &lines[meta_row(&lines, t2, "T-2")];
    let t1 = lines.iter().position(|l| l.contains("Decay treatments")).expect("card 1");
    let k1 = lines[meta_row(&lines, t1, "T-1")].find("T-1").expect("key 1");
    let k2 = row2.find("T-2").expect("key 2");
    assert_eq!(k1, k2, "keys in one column under P");
}

/// The hover row (T-471): the cursor card, named in full on the row above
/// the footer — its key, its whole title and the ticket page's created
/// clause — in the grey ramp. The title gives way first and the clause goes
/// whole at the title's floor. A notice outranks it, and with the cursor off
/// a card the row does not name one.
#[test]
fn test_the_hover_row_names_the_cursor_card() {
    let mut b = fixture(false);
    for t in &mut b.tickets {
        match t.short_key.as_str() {
            "T-2" => {
                t.short_key = "T-1024".into();
                t.created_by = format!("agent:{}", uuid_n(31));
                t.created_from = Some(ulid_n(3));
            }
            "T-3" => t.short_key = "T-2048".into(),
            _ => {}
        }
    }
    let mut app = app_graphite(b);
    (app.cursor_col, app.cursor_row) = (0, Some(1));
    let hover = |app: &App, w: u16| render(app, w, 30)[28].trim_end().to_string();
    assert_eq!(hover(&app, 120), " T-1024 Keymap validator ∙ created >1y ago by T-2048");
    // Grey, and the title a step above its key and clause.
    let buf = cells(&app, 120, 30);
    assert_eq!(buf[(1, 28)].fg, app.theme.rest.dim2, "the key");
    assert_eq!(buf[(8, 28)].fg, app.theme.rest.dim1, "the title");
    // The board's 60-cell floor keeps the whole clause since T-475 shortened
    // it; on a narrower row it would leave the title under its floor: it goes.
    assert_eq!(hover(&app, 60), " T-1024 Keymap validator ∙ created >1y ago by T-2048");
    let row = |w| super::chrome::hover_line(&app, w).map(|l| l.to_string()).unwrap_or_default();
    assert_eq!(row(50), " T-1024 Keymap validator");
    // A person's ticket names no author, as on the page.
    app.cursor_row = Some(0);
    assert_eq!(hover(&app, 120), " T-1 Decay treatments ∙ created >1y ago");
    // A title the card cuts reads whole here, and one too long for the row
    // is cut before the clause is.
    app.board_mut().tickets[0].title = "Decay treatments for every ramp of every flavor".into();
    assert_eq!(
        hover(&app, 120),
        " T-1 Decay treatments for every ramp of every flavor ∙ created >1y ago"
    );
    let narrow = hover(&app, 64);
    assert!(narrow.ends_with("~ ∙ created >1y ago"), "{narrow:?}");
    assert!(narrow.width() <= 63, "a cell of padding: {narrow:?}");
    // Off a card: the column header, the header's git clause, a dialog.
    app.cursor_row = None;
    assert_eq!(hover(&app, 120), "");
    app.cursor_row = Some(0);
    app.header_focus = true;
    assert_eq!(hover(&app, 120), "");
    app.header_focus = false;
    app.mode = Mode::Menu { idx: 0 };
    assert!(!hover(&app, 120).contains("T-1"));
    // A notice is about something that happened; it keeps the row.
    app.mode = Mode::Normal;
    app.notices =
        vec![mesimon_core::command::Notice::new("shell_env", "could not read the login shell")];
    assert_eq!(hover(&app, 120), " could not read the login shell");
    // The row starts where the footer does (T-473), and a notice cut to fit
    // keeps its count: the tail is inside the budget, not pushed off.
    assert_eq!(render(&app, 120, 30)[29].find(|c: char| c != ' '), Some(1), "the footer's inset");
    app.notices[0].text = "could not read the login shell: zsh exited 1 after 2s".into();
    app.notices.push(mesimon_core::command::Notice::new("other", "a second one"));
    let narrow = hover(&app, 60);
    assert!(narrow.ends_with("~ ∙ +1 more"), "{narrow:?}");
    assert!(narrow.width() <= 59, "a cell of padding: {narrow:?}");
}

#[test]
fn golden_board_tags_120() {
    // At rest a tag is one lowercase letter in its own tint — the minimal
    // indication (D18/D31b). T-5 wears four, so its run caps at `+1`.
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 0;
    golden("board_tags_120x30", &render(&app, 120, 30));
}

/// The bar is one cell whatever the board wears (T-1159): a second tag on
/// one ticket moves no other card's title and no column's header, and its
/// own title stays where one tag puts it.
#[test]
fn a_second_tag_on_any_ticket_moves_no_title() {
    use mesimon_core::board::TagRef;
    let starts = |app: &App, needle: &str| {
        let lines = render(app, 120, 30);
        lines.iter().find_map(|l| l.find(needle)).expect(needle)
    };
    let mut board = fixture(false);
    board.tickets[0].tags = vec![TagRef { name: "BUG".into(), group: 1 }];
    let app = app_graphite(board.clone());
    let title = board.tickets[0].title.clone();
    let at =
        |app: &App| (starts(app, &title), starts(app, "Keymap validator"), starts(app, "TODO"));
    let one = at(&app);
    board.tickets[0].tags.push(TagRef { name: "QUESTION".into(), group: 2 });
    assert_eq!(at(&app_graphite(board)), one);
}

/// The peeked card with its tags named: the row under the title, then the
/// reply. This is the picture the colour alone could not give.
#[test]
fn golden_board_tags_peek_120() {
    let path = write_transcript(
        "tags-peek-golden",
        &reply_record("Rebased onto main, tests green, ready to merge."),
    );
    let mut b = fixture_tagged();
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.peek = true;
    golden("board_tags_peek_120x30", &render(&app, 120, 30));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// `P` opens every card (T-237): the cursor is on the first column, and the
/// reply still shows under the card in the second — on the resting ramp, no
/// surface, the chips row under it (T-829) — while the cursor card keeps its
/// own accordion. The session list stays the cursor card's.
#[test]
fn golden_board_peek_all_120() {
    let path = write_transcript(
        "peek-all-golden",
        &reply_record("Rebased onto main, tests green, ready to merge."),
    );
    let mut b = fixture_tagged();
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    app.peek = true;
    app.peek_all = true;
    let lines = render(&app, 120, 30);
    let y = lines.iter().position(|l| l.contains("Rebased onto main")).expect("a reply row");
    let cell = |line: &str, word: &str| line[..line.find(word).expect(word)].width();
    assert!(
        cell(&lines[y], "Rebased") >= cell(&lines[y - 1], "Fix OSC-11"),
        "the reply hangs under its own card, not the cursor card"
    );
    let buf = cells(&app, 120, 30);
    let x = lines[y].find("Rebased").expect("reply") as u16;
    assert_ne!(
        Some(buf[(x, y as u16)].bg),
        app.theme.selected_bg,
        "a resting card's reply wears no cursor surface"
    );
    golden("board_peek_all_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A session-less card's chips sit FLUSH under its title: there is no glyph
/// column on that card, so the title starts at the bar and the row follows it
/// (author 2026-09-01: "non session tickets tags line shouldn't be indent").
#[test]
fn golden_board_tags_peek_sessionless_120() {
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    app.peek = true;
    let lines = render(&app, 120, 30);
    let y = lines.iter().position(|l| l.contains("Decay treatments")).expect("card");
    let title_x = lines[y].find("Decay").expect("title");
    // A chip is " name " — its paint edge is one cell left of the name.
    let chip_x = lines[y + 1].find("FTR").expect("chip row") - 1;
    assert_eq!(chip_x, title_x, "chips start under the title's first character");
    golden("board_tags_peek_sessionless_120x30", &lines);
}

#[test]
fn golden_tag_chord_120() {
    // The `^t` tail: the advisory row names every axis that holds something,
    // because mesimon seeds no vocabulary and a bare digit would mean nothing.
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.tag_armed = Some(crate::app::TagArm {
        ticket: Some(ulid_n(3)),
        row: 0,
        col: 1,
        naming: None,
        forget_armed: false,
    });
    golden("board_tag_chord_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_tag_forget_armed_120() {
    // Retiring reaches every ticket wearing the tag, so it takes two presses
    // and the first one names the blast radius before asking for the second.
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.tag_armed = Some(crate::app::TagArm {
        ticket: Some(ulid_n(3)),
        row: 0,
        col: 0,
        naming: None,
        forget_armed: true,
    });
    golden("board_tag_forget_armed_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_tag_naming_120() {
    // Naming a new tag: the tail falls silent and the row becomes a field.
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let mut buffer = crate::text::EditBuffer::new(mesimon_core::board::TITLE_MAX_BYTES);
    for c in "HOTFIX".chars() {
        buffer.insert(c);
    }
    app.tag_armed = Some(crate::app::TagArm {
        ticket: Some(ulid_n(3)),
        row: 0,
        col: 0,
        naming: Some((crate::app::Naming::New, buffer)),
        forget_armed: false,
    });
    golden("board_tag_naming_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_compose_tags_120() {
    // `^t` reaches the composer, and the picks ride on the half-typed ticket
    // until it has an id. This is the case a bare `t` could never serve.
    let mut app = app_graphite(fixture_tagged());
    app.rich_keys = true;
    let mut buffer = crate::text::EditBuffer::new(mesimon_core::board::TITLE_MAX_BYTES);
    for c in "Fix the merge race".chars() {
        buffer.insert(c);
    }
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Create {
            workspace: None,
            tags: vec![mesimon_core::board::TagRef { name: "BUG".into(), group: 1 }],
            description: None,
            images: Vec::new(),
            plan: false,
            tier: None,
        },
        buffer,
    };
    app.tag_armed = Some(crate::app::TagArm {
        ticket: None,
        row: 0,
        col: 0,
        naming: None,
        forget_armed: false,
    });
    // The picked tag bands the phantom card, and the picker marks it worn —
    // the two surfaces have to agree before the ticket even exists.
    app.peek = true;
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("BUG")),
        "the composer must show what it is about to tag:\n{}",
        lines.join("\n")
    );
    app.peek = false;
    golden("board_compose_tags_120x30", &render(&app, 120, 30));
}

/// The board's prompt field: the card stays WHOLE — glyph, title, sessions —
/// and the field hangs under it. That is the whole design argument in one
/// picture: a prompt has a destination, and the card is the only thing on
/// this screen that names it.
#[test]
fn golden_prompt_field_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    // T-3, in progress, with a live claude on it.
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    ask_field_on(&mut app, ulid_n(3), "rebase onto main", false, false);
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("Fix OSC-11")),
        "the card must survive the field — you are typing AT it:\n{}",
        lines.join("\n")
    );
    assert!(
        lines.iter().any(|l| l.contains("rebase onto main")),
        "the prompt is on screen:\n{}",
        lines.join("\n")
    );
    // The mode word names what the text will do, and every other field here
    // saves to the board.
    assert!(lines.last().is_some_and(|l| l.contains("ASK")), "{:?}", lines.last());
    golden("board_prompt_120x30", &render(&app, 120, 30));
}

/// The same field with its delivery at `queued` (2026-09-04): the row under
/// it says so, and Enter's word is `queue`.
#[test]
fn golden_prompt_field_queued_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    ask_field_on(&mut app, ulid_n(3), "commit what you have", true, false);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("queued  shift+tab")), "{}", lines.join("\n"));
    assert!(lines.last().is_some_and(|l| l.contains("enter queue")), "{:?}", lines.last());
    golden("board_prompt_queued_120x30", &render(&app, 120, 30));
}

/// T-378: the same field on a COLUMN HEADER. The header stays whole and the
/// field hangs under it — the header is what names where the words go —
/// with the delivery row at `queued` under that, and every card below,
/// untouched: they are who is being asked.
#[test]
fn golden_column_prompt_field_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    // "in progress": T-3 and T-4 both carry a running claude.
    app.cursor_col = 1;
    app.cursor_row = None;
    assert_eq!(app.column_reach("in progress"), 2);
    let mut buffer = crate::text::EditBuffer::new(mesimon_core::command::PROMPT_MAX_BYTES);
    for c in "commit what you have".chars() {
        buffer.insert(c);
    }
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Prompt {
            review: None,
            images: Vec::new(),
            target: crate::app::AskTarget::Column("in progress".into(), Default::default()),
            walk: None,
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        buffer,
    };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("commit what you have")), "{}", lines.join("\n"));
    assert!(lines.iter().any(|l| l.contains("queued  shift+tab")), "{}", lines.join("\n"));
    for card in ["Fix OSC-11", "Adopt drawer"] {
        assert!(
            lines.iter().any(|l| l.contains(card)),
            "every card survives the field — they are who is asked:\n{}",
            lines.join("\n")
        );
    }
    let field = lines.iter().position(|l| l.contains("commit what you have")).unwrap();
    let first_card = lines.iter().position(|l| l.contains("Fix OSC-11")).unwrap();
    assert!(field < first_card, "the field hangs under the header, above the cards");
    assert!(lines.last().is_some_and(|l| l.contains("ASK")), "{:?}", lines.last());
    assert!(lines.last().is_some_and(|l| l.contains("enter queue")), "{:?}", lines.last());
    golden("board_column_prompt_120x30", &render(&app, 120, 30));
}

/// The same field empty and at `now`: the placeholder says what the key is
/// for in the key's own words, and the hardware cursor sits on it.
#[test]
fn golden_column_prompt_field_now_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.cursor_col = 1;
    app.cursor_row = None;
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Prompt {
            review: None,
            images: Vec::new(),
            target: crate::app::AskTarget::Column("in progress".into(), Default::default()),
            walk: None,
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        buffer: crate::text::EditBuffer::new(mesimon_core::command::PROMPT_MAX_BYTES),
    };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("ask every agent")), "{}", lines.join("\n"));
    assert!(lines.iter().any(|l| l.contains("now  shift+tab")), "{}", lines.join("\n"));
    assert!(lines.last().is_some_and(|l| l.contains("enter send")), "{:?}", lines.last());
    golden("board_column_prompt_now_120x30", &render(&app, 120, 30));
}

/// T-405: the same field on a column whose seats are EMPTY. The key is bound
/// there now — the press starts them — and the placeholder says what a blank
/// Enter does, the plural of the card's `start on the title`.
#[test]
fn golden_column_prompt_field_start_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    // "todo": T-1 and T-2, neither with a session.
    app.cursor_col = 0;
    app.cursor_row = None;
    assert!(app.column_starts("todo"));
    assert_eq!(
        mesimon_core::keymap::hint_for(
            mesimon_core::keymap::Scope::Board,
            mesimon_core::keymap::Verb::Prompt,
            &app.ctx()
        ),
        Some(("shift+enter", "ask every agent")),
        "a column of empty seats offers the key"
    );
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Prompt {
            review: None,
            images: Vec::new(),
            target: crate::app::AskTarget::Column("todo".into(), Default::default()),
            walk: None,
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        buffer: crate::text::EditBuffer::new(mesimon_core::command::PROMPT_MAX_BYTES),
    };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("start on the titles")), "{}", lines.join("\n"));
    assert!(lines.iter().any(|l| l.contains("queued  shift+tab")), "{}", lines.join("\n"));
    golden("board_column_prompt_start_120x30", &render(&app, 120, 30));
}

/// T-294: the same field on a ticket with NO claude, which is where the press
/// would otherwise have spawned one without asking. It opens at `queued`, and
/// the empty field says what a blank Enter does — the title is the prompt.
#[test]
fn golden_prompt_field_start_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    // T-1, no session on it at all.
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Prompt {
            review: None,
            images: Vec::new(),
            target: crate::app::AskTarget::Ticket(ulid_n(1)),
            walk: None,
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        buffer: crate::text::EditBuffer::new(mesimon_core::command::PROMPT_MAX_BYTES),
    };
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("start on the title")),
        "the blank Enter names itself:\n{}",
        lines.join("\n")
    );
    assert!(lines.iter().any(|l| l.contains("queued  shift+tab")), "{}", lines.join("\n"));
    assert!(lines.last().is_some_and(|l| l.contains("enter queue")), "{:?}", lines.last());
    golden("board_prompt_start_120x30", &render(&app, 120, 30));
}

/// T-603: a claude that never took a prompt — a plain start at its composer,
/// or the wake of one — takes the ticket's brief on a blank Enter, and the
/// empty field says so where it said `ask agent`.
#[test]
fn the_prompt_field_offers_the_brief_to_a_seat_that_never_took_a_prompt() {
    let mut board = fixture(false);
    let mut fresh = session(
        91,
        ulid_n(1),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::Unknown },
    );
    fresh.unprompted = true;
    board.sessions.push(fresh);
    let mut app = app_graphite(board);
    app.rich_keys = true;
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Prompt {
            review: None,
            images: Vec::new(),
            target: crate::app::AskTarget::Ticket(ulid_n(1)),
            walk: None,
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        buffer: crate::text::EditBuffer::new(mesimon_core::command::PROMPT_MAX_BYTES),
    };
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("send the brief")),
        "the blank Enter names itself:\n{}",
        lines.join("\n")
    );
    // Once it has conversed, a blank Enter has nothing to send.
    app.board_mut().sessions.last_mut().expect("pushed").unprompted = false;
    let lines = render(&app, 120, 30);
    assert!(!lines.iter().any(|l| l.contains("send the brief")), "{}", lines.join("\n"));
    assert!(lines.iter().any(|l| l.contains("ask agent")), "{}", lines.join("\n"));
}

/// And the card says a SESSION is coming, not that words are waiting: a start
/// is louder than a paste, and it is what the queue is holding back.
#[test]
fn golden_queued_start_open_120() {
    let mut app = app_graphite(fixture(false));
    app.pending = vec![mesimon_core::command::Pending {
        ticket: ulid_n(1),
        action: mesimon_core::command::PendingAction::Start,
        waits_on: vec!["T-3".into()],
        asking: Vec::new(),
        text: None,
        in_flight: false,
        by: None,
        sends: false,
        accept_plan: false,
        plan: false,
        held: None,
        deliver: mesimon_core::command::Deliver::Idle,
        person: None,
        from_board: None,
        news_from: Vec::new(),
    }];
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("starts ∙ after T-3")), "{}", lines.join("\n"));
    golden("board_queued_start_120x30", &render(&app, 120, 30));
}

fn pending_ask(ticket: u128, waits_on: &[&str]) -> mesimon_core::command::Pending {
    mesimon_core::command::Pending {
        ticket: ulid_n(ticket),
        action: mesimon_core::command::PendingAction::Ask,
        waits_on: waits_on.iter().map(|s| s.to_string()).collect(),
        asking: Vec::new(),
        text: Some("commit what you have".into()),
        in_flight: false,
        by: None,
        sends: false,
        accept_plan: false,
        plan: false,
        held: None,
        deliver: mesimon_core::command::Deliver::Idle,
        person: None,
        from_board: None,
        news_from: Vec::new(),
    }
}

/// A ticket with an ask waiting wears the owed mark on its resting card —
/// over the still done-check, in the grey register, at the slow cadence.
#[test]
fn golden_queued_mark_120() {
    let mut app = app_graphite(fixture(false));
    app.pending = vec![pending_ask(5, &["T-3"])];
    let lines = render(&app, 120, 30);
    let mark = crate::glyphs::queued(crate::glyphs::Tier::Unicode, 0);
    assert!(
        lines.iter().any(|l| l.contains(mark) && l.contains("Grapheme truncation")),
        "T-5 wears the owed mark:\n{}",
        lines.join("\n")
    );
    golden("board_queued_120x30", &render(&app, 120, 30));
}

/// The cursor card opens on the owed row: what mesimon will do next to it,
/// and what it waits on.
#[test]
fn golden_queued_open_120() {
    let mut app = app_graphite(fixture(false));
    app.pending = vec![pending_ask(5, &["T-3"])];
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("queued ∙ after T-3")), "{}", lines.join("\n"));
    golden("board_queued_open_120x30", &render(&app, 120, 30));
}

/// The ticket page carries the same words, on the row under the state one
/// (T-346) — where there is no branch to join, the owed row opens it.
#[test]
fn golden_ticket_queued_120() {
    let mut app = app_graphite(fixture(false));
    app.pending = vec![pending_ask(5, &["T-3"])];
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    let state = lines.iter().position(|l| l.contains("REVIEW")).expect("state row");
    assert_eq!(
        lines[state + 1].trim_end(),
        " queued ∙ after T-3 ∙ ^y send now ∙ ^u drop",
        "{}",
        lines.join("\n")
    );
    golden("ticket_queued_120x30", &render(&app, 120, 30));
}

/// A HELD ask (T-551, user on T-544: "it's not obvious that user needs to
/// press ^y to accept or that the message is pending on user decision.
/// should be next to the queued message"): the cursor card's row says whose
/// words they are, and the send key closes the same row (T-829), in the
/// keymap's words — which say the send is yours. The footer agrees.
#[test]
fn golden_held_open_120() {
    let mut app = app_graphite(fixture(false));
    app.pending = vec![mesimon_core::command::Pending {
        by: Some("T-544".into()),
        ..pending_ask(5, &["T-3"])
    }];
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    let at = lines
        .iter()
        .position(|l| l.contains("T-544 asks"))
        .unwrap_or_else(|| panic!("the row says whose words they are:\n{}", lines.join("\n")));
    assert!(
        lines[at].contains("^y send") && !lines[at].contains("you send"),
        "the key beside the words, not only in the footer:\n{}",
        lines.join("\n")
    );
    assert!(lines.last().is_some_and(|l| l.contains("^y send ∙ ^u drop")), "{:?}", lines.last());
    golden("board_held_open_120x30", &lines);
}

/// The crown answered this card's question (T-569): the open card says what
/// it chose, `answered by T-411: Okta`, in the quiet register under the
/// title, while the claude works on the answer. A resting card stays one
/// line, and a stop's own words are not drawn as an answer.
#[test]
fn golden_crown_answered_open_120() {
    let mut board = fixture(false);
    let rec = board.sessions.iter_mut().find(|s| s.ticket == ulid_n(4)).unwrap();
    rec.detail = Some("answered by T-411: Okta".into());
    let mut app = app_graphite(board);
    app.cursor_col = 1;
    app.cursor_row = Some(1);
    let lines = render(&app, 120, 30);
    let at = lines.iter().position(|l| l.contains("Adopt drawer import")).expect("the card");
    assert!(
        lines[at + 1].contains("answered by T-411: Okta"),
        "the line sits under the title:\n{}",
        lines.join("\n")
    );
    golden("board_crown_answered_open_120x30", &lines);
    app.cursor_row = Some(0);
    let resting = render(&app, 120, 30);
    assert!(!resting.iter().any(|l| l.contains("answered by")), "{}", resting.join("\n"));
    // A stop's detail is its question, which the needs-you mark says, and
    // a restart's `Unknown` may still hold it: neither is an answer.
    let mut app = app_graphite(fixture(true));
    app.cursor_col = 1;
    app.cursor_row = Some(1);
    let stopped = render(&app, 120, 30);
    assert!(!stopped.iter().any(|l| l.contains("rm -rf")), "{}", stopped.join("\n"));
    let mut board = fixture(true);
    let rec = board.sessions.iter_mut().find(|s| s.ticket == ulid_n(4)).unwrap();
    rec.state = SessionState::unknown();
    let mut app = app_graphite(board);
    app.cursor_col = 1;
    app.cursor_row = Some(1);
    let restarted = render(&app, 120, 30);
    assert!(!restarted.iter().any(|l| l.contains("rm -rf")), "{}", restarted.join("\n"));
}

/// The keys row is the held ask's, and only while the keys act on this card:
/// a person's own queued ask goes by itself and keeps its words alone, a
/// resting card never opens its row, and a field open over the cursor card
/// owns `^u` — so the row stands down with the key (T-551).
#[test]
fn the_held_keys_row_is_gated_as_the_keys_are() {
    let keys = "^y send ∙ ^u drop";
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.pending = vec![pending_ask(5, &["T-3"])];
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    let at = lines.iter().position(|l| l.contains("queued ∙ after T-3")).expect("queued row");
    assert!(
        !lines[at + 1].contains("^u drop"),
        "the footer's, not the card's:\n{}",
        lines.join("\n")
    );
    assert!(lines.last().is_some_and(|l| l.contains("^y send now")), "{:?}", lines.last());

    app.pending[0].held = Some("agent asked".into());
    let lines = render(&app, 120, 30);
    let at = lines.iter().position(|l| l.contains("agent asked")).expect("held row");
    assert!(lines[at].contains("^y send"), "{}", lines.join("\n"));

    // The cursor elsewhere: the card wears the owed mark and no row.
    app.cursor_col = 0;
    let lines = render(&app, 120, 30);
    assert!(
        !lines.iter().any(|l| l.contains("agent asked") || l.contains(keys)),
        "{}",
        lines.join("\n")
    );

    // A field open over the held card: `^u` is the field's, so no keys row.
    app.cursor_col = 2;
    ask_field_on(&mut app, ulid_n(5), "", true, false);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("agent asked ∙ you send")), "{}", lines.join("\n"));
    assert!(!lines.iter().any(|l| l.contains(keys)), "{}", lines.join("\n"));
}

/// The ticket page says the same: the held row, then the two keys beside it
/// in the keymap's words — `^y send`, because nothing else will.
#[test]
fn golden_ticket_held_120() {
    let mut app = app_graphite(fixture(false));
    app.pending = vec![mesimon_core::command::Pending {
        by: Some("T-544".into()),
        ..pending_ask(5, &["T-3"])
    }];
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    let state = lines.iter().position(|l| l.contains("REVIEW")).expect("state row");
    assert_eq!(
        lines[state + 1].trim_end(),
        " T-544 asks ∙ you send ∙ ^y send ∙ ^u drop",
        "{}",
        lines.join("\n")
    );
    golden("ticket_held_120x30", &lines);
}

/// A seat whose first prompt never went (T-570): T-1's claude sits at an
/// empty prompt. The card wears the needs-you mark, the cursor card's row
/// says what never went, and the resend key sits under it in the keymap's
/// words. The `!N` chip counts it.
fn unsent_app() -> App {
    let mut b = fixture(false);
    let mut rec = session_record(
        11,
        ulid_n(1),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: mesimon_core::board::StopReason::Unknown },
    );
    rec.unsent = Some(mesimon_core::board::Unsent { text: String::new(), brief: true });
    b.sessions.push(rec);
    let mut app = app_graphite(b);
    app.rich_keys = true;
    app
}

#[test]
fn golden_unsent_open_120() {
    let mut app = unsent_app();
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    let at = lines
        .iter()
        .position(|l| l.contains("brief not sent"))
        .unwrap_or_else(|| panic!("the row says the brief never went:\n{}", lines.join("\n")));
    assert!(
        lines[at + 1].contains("shift+enter resend"),
        "the resend key under the words:\n{}",
        lines.join("\n")
    );
    assert_eq!(app.board.needs_you_count(mesimon_core::clock::now_ms()), 1, "the header counts it");
    golden("board_unsent_open_120x30", &lines);
}

/// The ticket page says the same on its owed row, the key beside it.
#[test]
fn golden_ticket_unsent_120() {
    let mut app = unsent_app();
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("brief not sent ∙ shift+enter resend")),
        "{}",
        lines.join("\n")
    );
    golden("ticket_unsent_120x30", &lines);
}

/// A seat on its folder trust dialog (T-844): T-1's claude asks before it
/// works in the folder, before any hook. The card wears the needs-you mark
/// and its row asks the dialog's question with the accept key beside it,
/// in the keymap's words — the author, on `w trust workspace` in the footer
/// alone: "it should say it directly on the card itself".
fn trust_app() -> App {
    let mut b = fixture(false);
    let mut rec = session_record(
        11,
        ulid_n(1),
        SessionKind::Claude,
        SessionState::RequiresAction { reason: mesimon_core::board::Reason::Trust },
    );
    rec.detail = Some("Claude Code asks to trust this folder".into());
    b.sessions.push(rec);
    app_graphite(b)
}

#[test]
fn golden_agy_sign_in_120() {
    let mut app = trust_app();
    let rec = app.board_mut().sessions.iter_mut().find(|s| s.on_trust_dialog()).unwrap();
    rec.kind = SessionKind::Agy;
    rec.state = SessionState::RequiresAction { reason: mesimon_core::board::Reason::Auth };
    rec.detail = Some(mesimon_core::board::AGY_SIGN_IN.into());
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|line| line.contains("agy asks you to sign in")));
    assert!(!lines.iter().any(|line| line.contains("w confirm")));
    golden("board_agy_sign_in_120x30", &lines);
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let page = render(&app, 120, 30).join("\n");
    assert!(page.contains("agy asks you to sign in") && !page.contains("w confirm"), "{page}");
}

#[test]
fn golden_agy_quota_reset_120() {
    let mut app = trust_app();
    let rec = app.board_mut().sessions.iter_mut().find(|s| s.on_trust_dialog()).unwrap();
    rec.kind = SessionKind::Agy;
    rec.state = SessionState::RequiresAction { reason: mesimon_core::board::Reason::QuotaResume };
    rec.detail = Some(
        "generating and executing: transport error (ResourceExhausted, HTTP 429): Individual \
         quota reached. Please upgrade your subscription to increase your limits. Resets in \
         7m33s.: RESOURCE_EXHAUSTED (code 429)"
            .into(),
    );
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|line| line.contains("quota ∙ Resets in 7m33s")),
        "{}",
        lines.join("\n")
    );
    golden("board_agy_quota_reset_120x30", &lines);
}

#[test]
fn golden_agy_worktree_trust_open_120() {
    let mut app = trust_app();
    let rec = app.board_mut().sessions.iter_mut().find(|s| s.on_trust_dialog()).unwrap();
    rec.kind = SessionKind::Agy;
    rec.detail = Some("agy asks to trust this folder ∙ Trusting /project/main once in agy covers this board's worktrees".into());
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|line| line.contains("w confirm")));
    assert!(lines.iter().any(|line| line.contains("/project/main")));
    golden("board_agy_worktree_trust_120x30", &lines);
}

#[test]
fn golden_trust_open_120() {
    let mut app = trust_app();
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    let row = lines
        .iter()
        .find(|l| l.contains("trust folder?"))
        .unwrap_or_else(|| panic!("the row asks the dialog's question:\n{}", lines.join("\n")));
    assert!(row.contains("w confirm"), "the accept key beside the words:\n{}", lines.join("\n"));
    assert!(
        !lines.last().is_some_and(|l| l.contains("w confirm")),
        "off the footer:\n{}",
        lines.join("\n")
    );
    assert_eq!(app.board.needs_you_count(mesimon_core::clock::now_ms()), 1, "the header counts it");
    golden("board_trust_open_120x30", &lines);
}

/// The ticket page says the same on its owed row, the key beside it, and
/// the zone says why nothing can be read.
#[test]
fn golden_ticket_trust_120() {
    let mut app = trust_app();
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("trust folder? ∙ w confirm")), "{}", lines.join("\n"));
    assert!(
        lines.iter().any(|l| l.contains("it cannot start until the folder is trusted")),
        "{}",
        lines.join("\n")
    );
    golden("ticket_trust_120x30", &lines);
}

/// The merge train armed (2026-09-04): a REVIEW card it will merge wears
/// the owed mark and, open, says so and names what it waits on; a card it
/// will ask to rebase says that. The HEADER says nothing — the train only
/// reaches attached worktree tickets, so it has no board-wide word.
#[test]
fn golden_train_120() {
    let mut app = app_graphite(fixture(false));
    app.automation.merge_train = true;
    app.pending = vec![
        mesimon_core::command::Pending {
            ticket: ulid_n(5),
            action: mesimon_core::command::PendingAction::Merge,
            waits_on: vec!["T-3".into(), "T-4".into()],
            asking: Vec::new(),
            text: None,
            in_flight: false,
            by: None,
            sends: false,
            accept_plan: false,
            plan: false,
            held: None,
            deliver: mesimon_core::command::Deliver::Idle,
            person: None,
            from_board: None,
            news_from: Vec::new(),
        },
        mesimon_core::command::Pending {
            ticket: ulid_n(6),
            action: mesimon_core::command::PendingAction::Rebase,
            waits_on: vec!["T-3".into(), "T-4".into()],
            asking: Vec::new(),
            text: None,
            in_flight: false,
            by: None,
            sends: false,
            accept_plan: false,
            plan: false,
            held: None,
            deliver: mesimon_core::command::Deliver::Idle,
            person: None,
            from_board: None,
            news_from: Vec::new(),
        },
    ];
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    // An armed train on a main board is the header's workflow mark (T-811),
    // which reversed the 2026-09-04 silence.
    assert!(
        lines[0].contains(" ∙ merge train") && !lines[0].contains("auto-merge"),
        "an armed train names itself on the header:\n{}",
        lines[0]
    );
    // The card is 22 cells: the count is what the row gives up first
    // (`auto-merge ∙ after T-3 ~`); the ticket page below carries it whole.
    assert!(lines.iter().any(|l| l.contains("auto-merge ∙ after T-3")), "{}", lines.join("\n"));
    let mark = crate::glyphs::queued(crate::glyphs::Tier::Unicode, 0);
    // T-6's claude FAILED: the error mark outranks the owed one, so the card
    // keeps its `x` and only the open row would say what the train owes.
    assert!(
        lines.iter().any(|l| l.contains("x Flaky e2e on runner") && !l.contains(mark)),
        "the error mark wins over the owed mark:\n{}",
        lines.join("\n")
    );
    golden("train_120x30", &render(&app, 120, 30));
}

/// The checkout refused the merge (T-289): the card that was promising one
/// says the door is shut instead, and the reason — a sentence, which no card
/// row can hold — is the advisory row's, in the same voice the flap fuse
/// uses. Before this the row read `auto-merge ∙ next` for as long as the
/// tree stayed dirty and nothing anywhere said why.
#[test]
fn golden_train_blocked_120() {
    let mut app = app_graphite(fixture(false));
    app.automation.merge_train = true;
    app.notices = vec![mesimon_core::command::Notice::new(
        "merge_train_blocked",
        "merge train held for T-5 — uncommitted changes in the main \
         checkout — commit or stash them first",
    )];
    app.pending = vec![mesimon_core::command::Pending {
        ticket: ulid_n(5),
        action: mesimon_core::command::PendingAction::Merge,
        waits_on: vec!["T-3".into()],
        asking: Vec::new(),
        text: Some("uncommitted changes in the main checkout — commit or stash them first".into()),
        in_flight: false,
        by: None,
        sends: false,
        accept_plan: false,
        plan: false,
        held: None,
        deliver: mesimon_core::command::Deliver::Idle,
        person: None,
        from_board: None,
        news_from: Vec::new(),
    }];
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("auto-merge ∙ blocked")), "{}", lines.join("\n"));
    assert!(
        !lines.iter().any(|l| l.contains("after T-3")),
        "a blocked merge is not waiting on the board:\n{}",
        lines.join("\n")
    );
    assert!(
        lines.iter().any(|l| l.contains("commit or stash them first")),
        "the advisory row says why:\n{}",
        lines.join("\n")
    );
    golden("train_blocked_120x30", &render(&app, 120, 30));
}

/// T-5 on a worktree with four pull requests (T-739): a failing one under
/// review, a running one, a merged MR in another repository that reached
/// staging, and an old merged one.
fn app_prs() -> App {
    use mesimon_core::command::PrItem;
    let mut app = app_graphite(fixture(false));
    app.worktrees = vec![mesimon_core::command::WorktreeItem {
        ticket: ulid_n(5),
        branch: "msmn/T-5-grapheme-truncation".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-5-grapheme-truncation".into()),
        repos: vec![],
    }];
    let pr = |number: u64, state: &str, pipeline: &str, job: Option<&str>| PrItem {
        ticket: ulid_n(5),
        forge: "github".into(),
        repo: "o/r".into(),
        number,
        url: format!("https://github.com/o/r/pull/{number}"),
        state: state.into(),
        pipeline: pipeline.into(),
        job: job.map(str::to_string),
        conflict: false,
        review: if number == 43 { "changes_requested".into() } else { "none".into() },
        merged_oid: String::new(),
        deployed: Vec::new(),
        ..Default::default()
    };
    let mut api = pr(7, "merged", "passed", None);
    api.forge = "gitlab".into();
    api.repo = "g/api".into();
    api.url = "https://gitlab.com/g/api/-/merge_requests/7".into();
    api.deployed = vec!["staging".into()];
    app.prs = vec![
        pr(43, "open", "failed", Some("test-linux")),
        pr(42, "open", "running", None),
        api,
        pr(40, "merged", "none", None),
    ];
    app
}

/// A ticket's pull requests on its page (T-739): one row each under the
/// branch row, newest first, in the card's glyphs — the failing pipeline
/// named, the review's word, a repository named only when it is not this
/// one — and each URL in the `^k` list, labelled as the forge spells it.
#[test]
fn golden_ticket_prs_120() {
    let mut app = app_prs();
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(
        text.contains("✗ PR #43 open ∙ pipeline failed: test-linux ∙ changes requested"),
        "{text}"
    );
    assert!(text.contains("◴ PR #42 open ∙ pipeline running"), "{text}");
    assert!(text.contains("◆ MR !7 merged ∙ g/api ∙ pipeline passed ∙ in staging"), "{text}");
    assert!(text.contains("∙ +1 more"), "the fourth folds into a count:\n{text}");
    golden("ticket_prs_120x30", &lines);
    let links = app.ticket_links(ulid_n(5));
    let labels: Vec<&str> = links.iter().filter_map(|l| l.label.as_deref()).collect();
    assert_eq!(labels, ["PR #43 open", "PR #42 open", "MR !7 merged", "PR #40 merged"]);
    assert!(app.ticket_linkable(ulid_n(5)));
}

/// A refused automove on the ticket page (T-749): one grey row under the
/// pull requests, the refusal in the gate's own words and how long ago,
/// with a terminal escape in a forge's job name drawn as nothing it can do.
#[test]
fn golden_ticket_held_move_120() {
    let mut app = app_prs();
    app.prs.truncate(2);
    app.automation.held = vec![mesimon_core::command::HeldMove {
        ticket: ulid_n(5),
        words: "pipeline running — before REVIEW".into(),
        at_ms: mesimon_core::clock::now_ms().saturating_sub(150_000),
    }];
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    let row = lines.iter().position(|l| l.contains("held: pipeline running")).expect(&text);
    assert!(lines[row].contains("— before REVIEW ∙ 2m ago"), "{text}");
    assert!(lines[row - 1].contains("PR #42"), "under the pull requests:\n{text}");
    golden("ticket_held_move_120x30", &lines);
    app.automation.held[0].words = "pipeline failed: \u{1b}]52;c;eA==\u{7}x — before REVIEW".into();
    let text = render(&app, 120, 30).join("\n");
    assert!(text.contains("held: pipeline failed:"), "{text}");
    assert!(!text.contains('\u{1b}') && !text.contains('\u{7}'), "{text}");
    // Another ticket's held move is not this page's.
    app.automation.held[0].ticket = ulid_n(6);
    assert!(!render(&app, 120, 30).iter().any(|l| l.contains("held:")));
}

/// `^h` on the ticket page (T-759): every pull request, the one the page
/// folds into `+1 more` included; Enter hands the cursor row's URL to the
/// opener and leaves the dialog up, `^h` closes it.
///
/// T-805: a table, one column per fact under its heading, as wide as its
/// rows: the full repository, the title, the merge commit, a conflict, the
/// review a PR still needs and the age, each whole with no marquee, and the
/// cursor's link on the row above the footer.
#[test]
fn golden_ticket_prs_dialog_120() {
    let mut app = app_prs_titled();
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let page = render(&app, 120, 30).join("\n");
    assert!(!page.contains("#40"), "the page folds the fourth:\n{page}");
    app.handle_key(KeyCode::Char('h'), KeyModifiers::CONTROL).unwrap();
    assert!(matches!(app.mode, Mode::PullRequests { ticket, idx: 0 } if ticket == ulid_n(5)));
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(text.contains("PULL REQUESTS ∙ T-5 ∙ 4 ─"), "{text}");
    let head = lines.iter().find(|l| l.contains("TITLE")).expect(&text);
    for col in ["PR", "REPO", "TITLE", "STATE", "PIPELINE", "REVIEW", "REACHED", "UPDATED"] {
        assert!(head.contains(col), "{col} heads a column: {head}");
    }
    // At 120 columns every column of words wraps inside itself: a row grows
    // a line rather than lose a word.
    for row in [
        "✗ #43  amitozalvo/mesimon  The board reads the pager's     open,      failed:",
        "colour once, before raw mode    conflicts  test-linux  requested",
        "◴ #42  amitozalvo/mesimon  Cards wrap Hebrew titles at     open       running:",
        "(macos-14)",
        "◆ !7   infra/deploy-api    Deploy the api behind the new   merged     passed",
        "gateway                         3f9c2a1",
        "staging,",
        "production",
        "● #40  amitozalvo/mesimon  Grapheme truncation for card    merged",
        "2m ago",
    ] {
        assert!(text.contains(row), "{row:?} is drawn whole:\n{text}");
    }
    let dialog: Vec<&String> = lines.iter().filter(|l| l.contains('│')).collect();
    assert!(dialog.iter().all(|l| !l.contains('~')), "nothing is cut:\n{text}");
    assert_eq!(lines[28], " https://github.com/amitozalvo/mesimon/pull/43", "the cursor's link");
    golden("ticket_prs_dialog_120x30", &lines);

    app.opener = Some("open".into());
    app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE).unwrap();
    assert_eq!(render(&app, 120, 30)[28], " https://github.com/amitozalvo/mesimon/pull/42");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(
        app.pending_open,
        Some(vec!["open".to_string(), "https://github.com/amitozalvo/mesimon/pull/42".to_string()])
    );
    assert!(matches!(app.mode, Mode::PullRequests { idx: 1, .. }), "the dialog stays");
    app.handle_key(KeyCode::Char('h'), KeyModifiers::CONTROL).unwrap();
    assert!(matches!(app.mode, Mode::Normal));

    // The forge's last read rides the title, as a quota's does.
    app.forge.sampled_at_ms = mesimon_core::clock::now_ms().saturating_sub(180_000);
    app.mode = Mode::PullRequests { ticket: ulid_n(5), idx: 0 };
    let text = render(&app, 120, 30).join("\n");
    assert!(text.contains("PULL REQUESTS ∙ T-5 ∙ 4 ∙ read 3m ago"), "{text}");
}

/// `app_prs` as a forge that reads titles and ages says it (T-805): the
/// repositories by their full paths, a conflict, a merge commit and a
/// second environment.
fn app_prs_titled() -> App {
    let mut app = app_prs();
    let now = mesimon_core::clock::now_ms();
    let titles = [
        "The board reads the pager's colour once, before raw mode",
        "Cards wrap Hebrew titles at the grapheme",
        "Deploy the api behind the new gateway",
        "Grapheme truncation for card titles",
    ];
    for (i, p) in app.prs.iter_mut().enumerate() {
        p.title = titles[i].into();
        p.updated_ms = now.saturating_sub(150_000 + i as u64 * 3_600_000);
        if p.repo == "o/r" {
            p.repo = "amitozalvo/mesimon".into();
            p.url = format!("https://github.com/amitozalvo/mesimon/pull/{}", p.number);
        } else {
            p.repo = "infra/deploy-api".into();
        }
    }
    app.prs[0].conflict = true;
    app.prs[1].job = Some("build (macos-14)".into());
    app.prs[2].merged_oid = "3f9c2a1d5e".into();
    app.prs[2].deployed.push("production".into());
    app
}

/// T-805: where the table's fixed columns and a title's narrowest column do
/// not fit, each PR is a head line, its title wrapped under the number,
/// and its facts labelled and wrapped under that, at the usual dialog
/// width: still nothing cut, and still the cursor's link above the footer.
#[test]
fn golden_ticket_prs_dialog_80() {
    let mut app = app_prs_titled();
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    app.mode = Mode::PullRequests { ticket: ulid_n(5), idx: 0 };
    let lines = render(&app, 80, 30);
    let text = lines.join("\n");
    assert!(!text.contains("TITLE"), "no table heading:\n{text}");
    for row in [
        "✗ #43  The board reads the pager's colour once, before raw",
        "amitozalvo/mesimon ∙ open, conflicts ∙ pipeline failed:",
        "test-linux ∙ review changes requested ∙ updated 2m ago",
        "in staging, production ∙ updated 2h ago",
    ] {
        assert!(text.contains(row), "{row:?}:\n{text}");
    }
    let dialog: Vec<&String> = lines.iter().filter(|l| l.contains('│')).collect();
    assert!(dialog.iter().all(|l| !l.contains('~')), "nothing is cut:\n{text}");
    assert_eq!(lines[28], " https://github.com/amitozalvo/mesimon/pull/43");
    golden("ticket_prs_dialog_80x30", &lines);
}

/// T-805: a title wider than its column wraps inside it, the row as tall as
/// its title and every other cell on its first line; with every PR in one
/// repository the REPO column goes and the title edge names it; and a
/// daemon that says no titles or ages draws no column for them.
#[test]
fn a_long_title_wraps_in_its_column_and_blank_columns_go() {
    let mut app = app_prs_titled();
    app.prs.retain(|p| p.repo == "amitozalvo/mesimon");
    app.prs[0].title = "Read the pager's background colour once before raw mode, so a late OSC 11 reply is never typed into the board as keys".into();
    app.mode = Mode::PullRequests { ticket: ulid_n(5), idx: 1 };
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(text.contains("PULL REQUESTS ∙ T-5 ∙ 3 ∙ amitozalvo/mesimon"), "{text}");
    let head = lines.iter().find(|l| l.contains("TITLE")).expect(&text);
    assert!(!head.contains("REPO"), "one repository, no column: {head}");
    // Cells, not bytes: the frame's `│` is three bytes.
    let cells = |l: &str| l.chars().collect::<Vec<char>>();
    let at = cells(head).windows(5).position(|w| w.iter().collect::<String>() == "TITLE");
    let at = at.expect("TITLE");
    let word_at = |l: &str| cells(l)[at..at + 4].iter().collect::<String>();
    let y = lines.iter().position(|l| l.contains("✗ #43")).expect(&text);
    assert!(lines[y].contains("open, conflicts"), "the other cells sit on the first line");
    assert_eq!(word_at(&lines[y]), "Read", "{text}");
    assert_eq!(word_at(&lines[y + 1]), "colo", "the title wraps under itself:\n{text}");
    assert_eq!(word_at(&lines[y + 3]), "into", "{text}");
    assert!(lines[y + 3].contains("as keys"), "every word of it:\n{text}");
    assert!(lines.iter().filter(|l| l.contains('│')).all(|l| !l.contains('~')), "{text}");

    for p in &mut app.prs {
        p.title.clear();
        p.updated_ms = 0;
    }
    let text = render(&app, 120, 30).join("\n");
    assert!(text.contains("STATE"), "{text}");
    assert!(!text.contains("TITLE") && !text.contains("UPDATED"), "{text}");
}

/// T-805 over T-797: in the dialog a PR closed unmerged is `closed` and
/// nothing past it, its pipeline's word and its review gone with it, and
/// a cancelled pipeline is named with its job.
#[test]
fn the_dialog_says_closed_alone_and_names_a_cancelled_pipeline() {
    let mut app = app_prs_titled();
    app.prs[0].state = "closed".into();
    app.prs[1].pipeline = "cancelled".into();
    app.prs[1].job = Some("deploy".into());
    app.mode = Mode::PullRequests { ticket: ulid_n(5), idx: 3 };
    let lines = render(&app, 160, 30);
    let text = lines.join("\n");
    let row = lines.iter().find(|l| l.contains("✗ #43") || l.contains(" #43  ")).expect(&text);
    assert!(row.contains("closed"), "{text}");
    for gone in ["failed", "test-linux", "changes requested", "conflicts"] {
        assert!(!row.contains(gone), "{gone:?} is not said of a closed PR: {row}");
    }
    assert!(text.contains("cancelled: deploy"), "{text}");
}

/// With no pull requests `^h` is inert, and a dialog whose PRs went while it
/// was open says so rather than drawing nothing.
#[test]
fn ctrl_h_is_inert_without_prs_and_the_empty_dialog_says_why() {
    let mut app = app_graphite(fixture(false));
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    app.handle_key(KeyCode::Char('h'), KeyModifiers::CONTROL).unwrap();
    assert!(matches!(app.mode, Mode::Normal));
    app.mode = Mode::PullRequests { ticket: ulid_n(5), idx: 2 };
    let text = render(&app, 120, 30).join("\n");
    assert!(text.contains("no pull requests ∙ the forge binds one"), "{text}");
    assert!(text.contains("this ticket's worktree"), "{text}");
}

/// A click on a card's pull-request brief is that card's `^h` (T-759): the
/// cursor walks to the card and the dialog opens over the board.
#[test]
fn a_click_on_a_cards_prs_opens_the_dialog() {
    let mut app = app_prs();
    let lines = render(&app, 120, 30);
    let at = spot_of(&lines, "#43");
    assert_ne!(app.selected_ticket().map(|t| t.id), Some(ulid_n(5)));
    click(&mut app, at);
    assert_eq!(app.selected_ticket().map(|t| t.id), Some(ulid_n(5)));
    assert!(matches!(app.mode, Mode::PullRequests { ticket, .. } if ticket == ulid_n(5)));
    // …and on the page, a click on its PR rows.
    app.mode = Mode::Normal;
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let at = spot_of(&render(&app, 120, 30), "PR #42 open");
    click(&mut app, at);
    assert!(matches!(app.mode, Mode::PullRequests { ticket, .. } if ticket == ulid_n(5)));
}

/// A pull request merged somewhere else (T-267): the branch is not an
/// ancestor of anything, and the ticket page still says the work landed —
/// naming the ref, because the user did not merge it here, and the commit
/// that carries it, because a squash is one commit and it can be looked at.
/// The card says only `⎇✓`: the mark already means this, and line 1 has no
/// room for a second word.
#[test]
fn golden_merged_upstream_120() {
    let mut app = app_graphite(fixture(false));
    app.worktrees = vec![mesimon_core::command::WorktreeItem {
        ticket: ulid_n(5),
        branch: "msmn/T-5-grapheme-truncation".into(),
        status: "attached".into(),
        merged: true,
        merged_in: "origin/main".into(),
        merged_oid: "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".into(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-5-grapheme-truncation".into()),
        repos: vec![],
    }];
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let board = render(&app, 120, 30);
    let check = crate::glyphs::branch_mark(crate::glyphs::Tier::Unicode);
    assert!(
        board.iter().any(|l| l.contains(&format!("{check}✓"))),
        "the card wears the merged mark:\n{}",
        board.join("\n")
    );
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("merged into origin/main as 1a2b3c4")),
        "the page names where it landed:\n{}",
        lines.join("\n")
    );
    golden("ticket_merged_upstream_120x30", &lines);

    // A merge made here is still the bare word: `main` is the ref the whole
    // page is already about, and there is no one commit to name.
    app.worktrees[0].merged_in.clear();
    app.worktrees[0].merged_oid.clear();
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("∙ merged") && !l.contains("merged into")),
        "{}",
        lines.join("\n")
    );
}

/// The merge dialog (T-431) asks in a frame, and the confirmed merge says it
/// is merging there while it runs (T-352): the request rides a detached
/// connection, so the loop keeps drawing the spinner, and nothing on the
/// page still offers `m` for the merge — the row under the dialog drops its
/// offer while the dialog holds it.
#[test]
fn a_confirmed_merge_says_it_is_merging() {
    let mut app = app_graphite(fixture(false));
    app.worktrees = vec![mesimon_core::command::WorktreeItem {
        ticket: ulid_n(5),
        branch: "msmn/T-5-grapheme-truncation".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-5-grapheme-truncation".into()),
        repos: vec![],
    }];
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    press(&mut app, 'm');
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(text.contains("MERGE ∙ T-5"), "the first press opens the dialog:\n{text}");
    assert!(text.contains("merge 2 commits of msmn/T-5-grapheme-truncation?"), "{text}");
    assert!(text.contains("m merge"), "the frame's edge names the key:\n{text}");
    assert!(text.contains("esc cancel"), "{text}");
    assert!(!text.contains("m confirms"), "{text}");
    press(&mut app, 'm');
    assert!(app.merge_in_flight(), "the key sends the merge detached and holds");
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(text.contains("merging 2 commits of msmn/T-5-grapheme-truncation…"), "{text}");
    assert!(text.contains("stay on this page: when it lands, m tells the agent"), "{text}");
    assert!(
        !text.contains("m merge") && !text.contains("esc cancel"),
        "no key is offered while git works:\n{text}"
    );
}

/// The board's `m` (T-697) is the ticket page's: `?` offers it (the board's
/// footer leaves it there since T-1132), the first press opens the same
/// dialog over the board, and a refusal speaks in the status line, which
/// is where the board talks.
#[test]
fn the_board_merges_the_selected_card_in_the_same_dialog() {
    let mut app = app_graphite(fixture(false));
    app.worktrees = vec![mesimon_core::command::WorktreeItem {
        ticket: ulid_n(5),
        branch: "msmn/T-5-grapheme-truncation".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-5-grapheme-truncation".into()),
        repos: vec![],
    }];
    let cols = app.board.columns.len();
    'find: for col in 0..cols {
        for row in 0..16 {
            app.cursor_col = col;
            app.cursor_row = Some(row);
            if app.selected_ticket().is_some_and(|t| t.id == ulid_n(5)) {
                break 'find;
            }
        }
    }
    assert_eq!(app.selected_ticket().map(|t| t.id), Some(ulid_n(5)));
    let footer = crate::ui::footer_text(&app, 200);
    assert!(!footer.contains("m merge"), "left to `?`:\n{footer}");
    assert_eq!(
        mesimon_core::keymap::hint_for(
            mesimon_core::keymap::Scope::Board,
            mesimon_core::keymap::Verb::Merge,
            &app.ctx()
        ),
        Some(("m", "merge"))
    );
    press(&mut app, 'm');
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(text.contains("MERGE ∙ T-5"), "the first press opens the dialog:\n{text}");
    assert!(text.contains("merge 2 commits of msmn/T-5-grapheme-truncation?"), "{text}");
    assert!(text.contains("esc cancel"), "{text}");
    press(&mut app, 'q');
    assert!(app.merge_dialog.is_none());
    assert_eq!(app.status, "merge cancelled");
    // A card with no branch answers in the status line, never a dialog.
    app.worktrees.clear();
    press(&mut app, 'm');
    assert!(app.merge_dialog.is_none());
    assert_eq!(app.status, "no worktree on this ticket");
    assert!(app.merge_note.is_empty(), "the identity line is the ticket page's");
}

/// A worktree ticket the train can reach offers `t merge by hand` in the
/// footer (T-227); taken off the train it wears no owed mark, its row reads
/// `auto-merge ∙ off`, the hint flips to `t auto-merge`, and the ticket page
/// says the same beside the branch — with the row's full words, which the
/// card cannot fit.
#[test]
fn golden_train_manual_120() {
    let mut app = app_graphite(fixture(false));
    app.automation.merge_train = true;
    app.worktrees = vec![mesimon_core::command::WorktreeItem {
        ticket: ulid_n(5),
        branch: "msmn/T-5-grapheme-truncation".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-5-grapheme-truncation".into()),
        repos: vec![],
    }];
    let candidate = mesimon_core::command::Pending {
        ticket: ulid_n(5),
        action: mesimon_core::command::PendingAction::Merge,
        waits_on: vec!["T-3".into(), "T-4".into()],
        asking: Vec::new(),
        text: None,
        in_flight: false,
        by: None,
        sends: false,
        accept_plan: false,
        plan: false,
        held: None,
        deliver: mesimon_core::command::Deliver::Idle,
        person: None,
        from_board: None,
        news_from: Vec::new(),
    };
    app.pending = vec![candidate.clone()];
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let lines = render(&app, 120, 30);
    // The board's footer leaves `t` to `?` (T-1132); the key still works.
    assert!(!lines.last().is_some_and(|l| l.contains("t merge by hand")), "{:?}", lines.last());
    assert_eq!(
        mesimon_core::keymap::hint_for(
            mesimon_core::keymap::Scope::Board,
            mesimon_core::keymap::Verb::ManualMerge,
            &app.ctx()
        ),
        Some(("t", "merge by hand"))
    );
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("∙ auto-merge ∙ after T-3 +1")),
        "{}",
        lines.join("\n")
    );
    assert!(lines.last().is_some_and(|l| l.contains("t merge by hand")), "{:?}", lines.last());

    // Off the train: the daemon lists nothing for it and the ticket says so.
    app.screen = crate::app::Screen::Board;
    app.pending.clear();
    app.board_mut().ticket_mut(ulid_n(5)).unwrap().manual_merge = true;
    let lines = render(&app, 120, 30);
    let mark = crate::glyphs::queued(crate::glyphs::Tier::Unicode, 0);
    assert!(
        lines.iter().any(|l| l.contains("Grapheme trunca") && !l.contains(mark)),
        "nothing owed, no owed mark:\n{}",
        lines.join("\n")
    );
    assert!(lines.iter().any(|l| l.contains("auto-merge ∙ off")), "{}", lines.join("\n"));
    // The card's row says it; the board's footer leaves `t` to `?` (T-1132).
    assert_eq!(
        mesimon_core::keymap::hint_for(
            mesimon_core::keymap::Scope::Board,
            mesimon_core::keymap::Verb::ManualMerge,
            &app.ctx()
        ),
        Some(("t", "auto-merge"))
    );
    golden("train_manual_120x30", &lines);
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("∙ auto-merge ∙ off")), "{}", lines.join("\n"));
    golden("ticket_train_manual_120x30", &lines);
    // The train switched off altogether: the mark stays (it is the
    // ticket's), and so does the key that clears it.
    app.automation.merge_train = false;
    app.seed_pref(|p| p.merge_train = false);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("∙ auto-merge ∙ off")), "{}", lines.join("\n"));
    assert!(lines.last().is_some_and(|l| l.contains("t auto-merge")), "{:?}", lines.last());
    // Merged (T-956): the branch is in, so nothing is owed to the train. Still
    // held (T-1577), the row names what the hold is for now, the commits to
    // come, and `t` hands them back.
    app.worktrees[0].merged = true;
    app.worktrees[0].merged_in = "origin/main".into();
    app.screen = crate::app::Screen::Board;
    let lines = render(&app, 120, 30);
    assert!(!lines.iter().any(|l| l.contains("auto-merge ∙ off")), "{}", lines.join("\n"));
    assert!(lines.iter().any(|l| l.contains("next commits ∙ held")), "{}", lines.join("\n"));
    let hint = |app: &crate::app::App, scope| {
        mesimon_core::keymap::hint_for(scope, mesimon_core::keymap::Verb::ManualMerge, &app.ctx())
    };
    use mesimon_core::keymap::Scope;
    assert_eq!(hint(&app, Scope::Board), Some(("t", "auto-merge")));
    golden("merged_held_row_120x30", &lines);
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("∙ next commits ∙ held")), "{}", lines.join("\n"));
    assert!(lines.last().is_some_and(|l| l.contains("t auto-merge")), "{:?}", lines.last());
    // A pull-request board reads the same train words: the forge lands the
    // commits to come, and the hold promises nothing about that.
    app.board_mut().merge_into = mesimon_core::board::MergeInto::PullRequests;
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("∙ next commits ∙ held")), "{}", lines.join("\n"));
    app.board_mut().merge_into = mesimon_core::board::MergeInto::Main;
    // Not held: no row at all (T-956), and with the train off, no `t`.
    app.board_mut().ticket_mut(ulid_n(5)).unwrap().manual_merge = false;
    app.screen = crate::app::Screen::Board;
    let lines = render(&app, 120, 30);
    assert!(
        !lines.iter().any(|l| l.contains("auto-merge ∙ off") || l.contains("next commits")),
        "{}",
        lines.join("\n")
    );
    assert_eq!(hint(&app, Scope::Board), None);
    golden("merged_no_train_row_120x30", &lines);
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(!lines.iter().any(|l| l.contains("next commits")), "{}", lines.join("\n"));
    // The train on again: `t` holds a merged branch's next commits.
    app.automation.merge_train = true;
    assert_eq!(hint(&app, Scope::Ticket), Some(("t", "merge by hand")));
}

/// An empty field says what it is for, in the same words the key was hinted
/// with — otherwise the state is a blank row under a card.
#[test]
fn test_an_empty_prompt_field_names_itself() {
    use mesimon_core::board::AgentProvider;

    for (kind, placeholder) in
        [(SessionKind::Claude, "› ask agent"), (SessionKind::Codex, "› ask agent")]
    {
        for provider in [AgentProvider::ClaudeCode, AgentProvider::Codex] {
            for state in [SessionState::Running, SessionState::Sleeping] {
                let mut board = fixture(false);
                board.agent_provider = provider;
                let agent = board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
                agent.kind = kind;
                agent.state = state.clone();
                let mut app = app_graphite(board);
                app.rich_keys = true;
                app.cursor_col = 1;
                app.cursor_row = Some(0);
                app.handle_key(KeyCode::Enter, KeyModifiers::SHIFT).expect("open ask field");
                for width in [120, crate::layout::MIN_W] {
                    let lines = render(&app, width, 30);
                    assert!(
                        lines.iter().any(|l| l.contains(placeholder)),
                        "the prompt must name {kind:?} ({state:?}), with board default \
                         {provider:?} at {width}:\n{}",
                        lines.join("\n")
                    );
                    assert!(
                        lines.last().is_some_and(|l| {
                            l.contains("enter send") || l.contains("enter queue")
                        }),
                        "the field must not offer `save`: {:?}",
                        lines.last()
                    );
                    if kind == SessionKind::Codex
                        && provider == AgentProvider::ClaudeCode
                        && state == SessionState::Running
                        && width == 120
                    {
                        golden("prompt_field_codex_empty_120x30", &lines);
                    }
                }
            }
        }
    }
}

/// A field reopened on a WAITING ask and emptied says what a blank Enter
/// does (T-241): the delivery row used to carry ` ∙ blank enter drops` and a
/// narrow column cut it to `dr`. The word lives in the placeholder now, and
/// the delivery row is two words at any width.
#[test]
fn test_an_emptied_queued_ask_says_enter_drops() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.pending = vec![mesimon_core::command::Pending {
        ticket: ulid_n(3),
        action: mesimon_core::command::PendingAction::Ask,
        waits_on: vec!["T-1".into()],
        asking: Vec::new(),
        text: Some("commit it".into()),
        in_flight: false,
        by: None,
        sends: false,
        accept_plan: false,
        plan: false,
        held: None,
        deliver: mesimon_core::command::Deliver::Idle,
        person: None,
        from_board: None,
        news_from: Vec::new(),
    }];
    ask_field_on(&mut app, ulid_n(3), "", true, false);
    // The narrowest board there is: every column at MIN_COL.
    for w in [120u16, crate::layout::MIN_W] {
        let lines = render(&app, w, 30);
        assert!(
            lines.iter().any(|l| l.contains("› enter drops")),
            "an emptied queued ask must say how it is dropped at {w}:\n{}",
            lines.join("\n")
        );
        assert!(
            !lines.iter().any(|l| l.contains("blank enter")),
            "the delivery row no longer carries the clause at {w}:\n{}",
            lines.join("\n")
        );
    }
}

/// The prompt row costs the card no width. It hangs under the frame rather
/// than inside it, so nothing above it moves by a cell.
#[test]
fn test_the_prompt_field_moves_no_text() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let before = render(&app, 120, 30);
    ask_field_on(&mut app, ulid_n(3), "", false, false);
    let after = render(&app, 120, 30);
    let card = before
        .iter()
        .position(|l| l.contains("Fix OSC-11"))
        .expect("the card renders without the field");
    assert_eq!(
        before[card], after[card],
        "the card's own rows must be identical with the field open"
    );
}

#[test]
fn golden_ticket_tags_120() {
    // The ticket page spells tags out on the identity line — you came here to
    // read, so there is nothing to decode.
    let mut app = app_graphite(fixture_tagged());
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    golden("ticket_tags_120x30", &render(&app, 120, 30));
}

/// The holder's page wears the crown's mark before its title (T-597), and
/// says nothing else about the crown: no state-row clause, no footer hint.
#[test]
fn golden_ticket_crowned_120() {
    let mut b = fixture(false);
    b.crown = Some(ulid_n(1));
    let mut app = app_graphite(b);
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    let mark = crate::glyphs::crown(app.theme.glyph_tier());
    assert!(lines[2].starts_with(&format!(" {mark} Decay treatments")), "{:?}", lines[2]);
    assert!(lines.iter().all(|l| !l.contains("crown")), "a crown word on the page");
    golden("ticket_crowned_120x30", &lines);
}

/// The chips LEAD the state row (T-346) and the ` ∙` separator belongs to
/// them: it went in before any chip was tried, so T-163's page read
/// `created 19m ago ∙ ∙ ⎇ msmn/…` (dogfood 2026-09-03). A bullet appears
/// only with a chip behind it, the rest of the row is what the chips give
/// way to, and the branch is no longer on this row at all.
#[test]
fn the_state_row_never_shows_an_empty_tag_bullet() {
    let mut app = app_graphite(fixture_tagged());
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.worktrees = vec![tagged_worktree()];
    for width in [120u16, 100, 80, 60] {
        let lines = render(&app, width, 30);
        let row = lines.iter().find(|l| l.contains("IN PROGRESS")).expect("state row");
        assert!(!row.contains("∙ ∙"), "{width}: empty bullet in {row:?}");
        assert!(!row.contains("∙  ∙"), "{width}: empty bullet in {row:?}");
        assert!(!row.contains('⎇'), "{width}: the branch is a row of its own: {row:?}");
        assert!(row.trim_end().width() < width as usize, "{width}: off the edge: {row:?}");
        // A chip only ever sits in front of the column it is about.
        if let Some(bug) = row.find(" BUG ") {
            let column = row.find("IN PROGRESS").unwrap_or(0);
            assert!(bug < column, "{width}: column before tags in {row:?}");
        }
    }
    // At 120 every chip fits, ahead of everything else the row says.
    let row = render(&app, 120, 30).into_iter().find(|l| l.contains("IN PROGRESS")).unwrap();
    assert!(row.starts_with("  BUG   STAGING  ∙ IN PROGRESS"), "{row:?}");
}

/// A worktree whose init script failed says so on the page's branch row
/// (T-614): the daemon's detail word beside the branch, in the detail's
/// register, and a run that went well leaves the row as it was.
#[test]
fn the_workspace_row_says_when_the_init_script_failed() {
    let mut app = app_graphite(fixture_tagged());
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let row_of = |app: &App| {
        let lines = render(app, 120, 30);
        let state = lines.iter().position(|l| l.contains("IN PROGRESS")).expect("state row");
        lines[state + 1].clone()
    };
    app.worktrees = vec![tagged_worktree()];
    let quiet = row_of(&app);
    assert!(!quiet.contains("init"), "{quiet:?}");
    let mut failed = tagged_worktree();
    failed.detail = Some("init failed ∙ exit 2".into());
    app.worktrees = vec![failed];
    let row = row_of(&app);
    assert!(row.contains("∙ 2 to merge ∙ init failed ∙ exit 2"), "{row:?}");
    let mut late = tagged_worktree();
    late.detail = Some("init timed out".into());
    app.worktrees = vec![late];
    assert!(row_of(&app).contains("∙ init timed out"), "{:?}", row_of(&app));
}

/// On a forge board whose local base is behind its upstream the counts are
/// the upstream's (T-786), and the row names it: `1 ahead of origin/main`,
/// `origin/main moved`. With no upstream named the row reads as before.
#[test]
fn the_workspace_row_names_the_upstream_it_counts_against() {
    let mut app = app_graphite(fixture_tagged());
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let row_of = |app: &App| {
        let lines = render(app, 120, 30);
        let state = lines.iter().position(|l| l.contains("IN PROGRESS")).expect("state row");
        lines[state + 1].clone()
    };
    let mut ahead = tagged_worktree();
    ahead.ahead = 1;
    ahead.counted = "origin/main".into();
    app.worktrees = vec![ahead.clone()];
    let row = row_of(&app);
    assert!(row.contains("∙ 1 ahead of origin/main"), "{row:?}");
    assert!(!row.contains("to merge"), "{row:?}");
    let mut behind = ahead.clone();
    behind.needs_rebase = true;
    app.worktrees = vec![behind];
    assert!(row_of(&app).contains("∙ origin/main moved"), "{:?}", row_of(&app));
    ahead.counted = String::new();
    app.worktrees = vec![ahead];
    assert!(row_of(&app).contains("∙ 1 to merge"), "{:?}", row_of(&app));
}

/// The workspace row is the branch's own (T-346), so the name gives way to
/// nothing but the merge state beside it — cut with the `~` marker, never
/// below its floor and never off the right edge.
#[test]
fn the_workspace_row_keeps_the_branch_name() {
    let mut app = app_graphite(fixture_tagged());
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.worktrees = vec![tagged_worktree()];
    for width in [120u16, 100, 80, 60] {
        let lines = render(&app, width, 30);
        let state = lines.iter().position(|l| l.contains("IN PROGRESS")).expect("state row");
        let row = &lines[state + 1];
        assert!(row.starts_with(" ⎇ msmn/T-3"), "{width}: the row opens with the branch: {row:?}");
        assert!(row.contains("∙ 2 to merge"), "{width}: the merge state is never cut: {row:?}");
        assert!(row.trim_end().width() < width as usize, "{width}: off the edge: {row:?}");
        // Wide enough for the floor and the merge state: the name is cut with
        // the marker rather than clipped.
        if width < 100 {
            assert!(row.contains("~ ∙ 2 to merge"), "{width}: not cut with the marker: {row:?}");
        }
    }
    // At 120 the whole slug fits, and the description-unread nudge and the
    // ages are still on the row above it.
    let lines = render(&app, 120, 30);
    let state = lines.iter().position(|l| l.contains("IN PROGRESS")).unwrap();
    assert!(lines[state + 1].contains("composer-drop-ta ∙ 2 to merge"), "{:?}", lines[state + 1]);
}

/// A long branch on a tagged ticket: the two facts that used to share the
/// state row.
fn tagged_worktree() -> mesimon_core::command::WorktreeItem {
    mesimon_core::command::WorktreeItem {
        ticket: ulid_n(3),
        branch: "msmn/T-3-tab-to-open-description-editing-like-ticket-composer-drop-ta".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 2,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-3".into()),
        repos: vec![],
    }
}

/// A workspace binding on the ticket page (T-368, T-1589): the branch and
/// the aggregate state only — the legs are `v`'s, and eleven of them were
/// noise on the header.
#[test]
fn golden_ticket_workspace_wt() {
    let mut app = app_graphite(fixture(false));
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    app.worktrees = vec![workspace_worktree()];
    for (w, h) in [(120u16, 30u16), (80, 24)] {
        let lines = render(&app, w, h);
        let state = lines.iter().position(|l| l.contains("REVIEW")).expect("state row");
        let row = &lines[state + 1];
        assert!(row.starts_with(" ⎇ msmn/T-5-grapheme-truncation ∙ 4 to merge"), "{w}: {row:?}");
        assert!(!row.contains("root") && !row.contains("api"), "{w}: no legs: {row:?}");
        golden(&format!("ticket_workspace_wt_{w}x{h}"), &lines);
    }
}

/// No leg is named on the branch row (T-1589), whatever it has to say, on
/// either glyph tier: a conflict in any of them is the aggregate's.
#[test]
fn the_workspace_row_names_no_leg_and_keeps_their_aggregate() {
    use mesimon_core::command::WorktreeRepoItem;
    let mut app = app_graphite(fixture(false));
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let mut w = workspace_worktree();
    w.repos = vec![
        WorktreeRepoItem {
            name: "api".into(),
            base: "main".into(),
            conflict: true,
            ..Default::default()
        },
        WorktreeRepoItem {
            name: "web".into(),
            base: "main".into(),
            merged: true,
            ..Default::default()
        },
        WorktreeRepoItem {
            name: "infra".into(),
            base: "main".into(),
            needs_rebase: true,
            ..Default::default()
        },
        WorktreeRepoItem {
            name: "ops".into(),
            base: "main".into(),
            needs_rebase: true,
            ahead: 2,
            ..Default::default()
        },
        WorktreeRepoItem { name: "docs".into(), base: "main".into(), ..Default::default() },
    ];
    w.conflict = true;
    app.worktrees = vec![w];
    let row_of = |app: &App| {
        let lines = render(app, 120, 30);
        let state = lines.iter().position(|l| l.contains("REVIEW")).expect("state row");
        lines[state + 1].clone()
    };
    let legs = ["api", "web", "infra", "ops", "docs"];
    let row = row_of(&app);
    assert!(row.contains("⎇ msmn/T-5-grapheme-truncation ∙ branch shared!"), "{row:?}");
    assert!(!legs.iter().any(|l| row.contains(l)), "{row:?}");
    app.theme = Theme::new(Flavor::Graphite, Profile::Mono);
    let row = row_of(&app);
    assert!(row.contains("branch shared!"), "{row:?}");
    assert!(!legs.iter().any(|l| row.contains(l)), "{row:?}");
}

/// Many legs never reach the branch row (T-1589): at every width the name
/// leads, the merge state is whole, and the row stays on the screen.
#[test]
fn the_workspace_row_keeps_the_branch_and_its_state_at_every_width() {
    use mesimon_core::command::WorktreeRepoItem;
    let mut app = app_graphite(fixture_tagged());
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let mut w = tagged_worktree();
    w.repos = (0..6)
        .map(|i| WorktreeRepoItem {
            name: format!("service-{i}"),
            base: "main".into(),
            ahead: 1,
            ..Default::default()
        })
        .collect();
    w.ahead = 6;
    app.worktrees = vec![w];
    for width in [120u16, 100, 80, 60] {
        let lines = render(&app, width, 30);
        let state = lines.iter().position(|l| l.contains("IN PROGRESS")).expect("state row");
        let row = &lines[state + 1];
        assert!(row.starts_with(" ⎇ msmn/T-3"), "{width}: {row:?}");
        assert!(row.contains("∙ 6 to merge"), "{width}: the merge state is never cut: {row:?}");
        assert!(row.trim_end().width() < width as usize, "{width}: off the edge: {row:?}");
        assert!(!row.contains("service-"), "{width}: no leg: {row:?}");
    }
}

/// T-5's workspace binding: the meta and two children, work in two of them.
fn workspace_worktree() -> mesimon_core::command::WorktreeItem {
    use mesimon_core::command::WorktreeRepoItem;
    mesimon_core::command::WorktreeItem {
        ticket: ulid_n(5),
        branch: "msmn/T-5-grapheme-truncation".into(),
        status: "attached".into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 4,
        needs_rebase: false,
        counted: String::new(),
        detail: None,
        path: Some("/wt/T-5-grapheme-truncation".into()),
        repos: vec![
            WorktreeRepoItem {
                name: String::new(),
                base: "master".into(),
                ahead: 1,
                ..Default::default()
            },
            WorktreeRepoItem {
                name: "api".into(),
                base: "main".into(),
                ahead: 3,
                ..Default::default()
            },
            WorktreeRepoItem { name: "web".into(), base: "main".into(), ..Default::default() },
        ],
    }
}

/// `^t` is bound on the ticket screen, and the screen's early return in
/// `ui::draw` used to skip the panel entirely: the footer flipped to the
/// chord's hints over a grid nobody drew. The keys were live and invisible.
#[test]
fn test_the_picker_reaches_the_ticket_screen() {
    let mut app = app_graphite(fixture_tagged());
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.tag_armed = Some(crate::app::TagArm {
        ticket: Some(ulid_n(3)),
        row: 0,
        col: 1,
        naming: None,
        forget_armed: false,
    });
    let lines = render(&app, 120, 30);
    let joined = lines.join("\n");
    assert!(joined.contains(" TAGS "), "the picker panel never drew:\n{joined}");
    assert!(joined.contains("STAGING"), "the grid drew no vocabulary:\n{joined}");
    // The panel is anchored to the bottom and covers the footer row, so the
    // footer is redrawn over it — the chord's mode word has to stay, and the
    // chord's keys are in the panel's own bottom edge (T-158).
    assert!(
        lines.last().is_some_and(|l| l.contains("TAG")),
        "the footer lost the chord's word:\n{joined}"
    );
    assert!(joined.contains("hjkl move"), "the panel lost the chord's hints:\n{joined}");
}

/// A FULL axis is wider than an 80-column row — ten tags at eleven cells
/// each — so the picker windows it around the cursor rather than letting the
/// panel clip the tail. Before the cap went to ten the row always fit, and
/// clipping was invisible; now the last tags of a full group have to be
/// reachable, which means the cell under the cursor is always drawn and a `~`
/// says which side is holding the rest.
#[test]
fn test_the_picker_windows_a_full_axis() {
    let mut board = fixture(false);
    for i in 0..mesimon_core::board::MAX_TAGS_PER_GROUP {
        board.register_tag(1, &format!("AXIS{i}")).expect("registered");
    }
    let arm = |col: usize| crate::app::TagArm {
        ticket: Some(ulid_n(3)),
        row: 0,
        col,
        naming: None,
        forget_armed: false,
    };
    let mut app = app_graphite(board);

    // Cursor at the head: the row is anchored at its start and the tail is
    // the side that gets the marker.
    app.tag_armed = Some(arm(0));
    let lines = render(&app, 80, 30);
    let row = lines.iter().find(|l| l.contains("AXIS0")).expect("group 1 row").clone();
    assert!(!row.contains("AXIS9"), "eighty columns cannot hold ten tags: {row:?}");
    assert!(row.contains('~'), "a windowed row must say there is more: {row:?}");

    // Cursor at the tail: the window follows it there, and the head is what
    // scrolls off instead.
    app.tag_armed = Some(arm(mesimon_core::board::MAX_TAGS_PER_GROUP - 1));
    let lines = render(&app, 80, 30);
    let row = lines
        .iter()
        .find(|l| l.contains("AXIS9"))
        .expect("the cursor cell must be drawn, wherever it sits on the axis")
        .clone();
    assert!(row.contains("[   AXIS9]"), "the cursor cell keeps its brackets: {row:?}");
    assert!(!row.contains("AXIS0"), "the head is what scrolls off: {row:?}");
    assert!(row.contains('~'), "a windowed row must say there is more: {row:?}");

    // Given the room, the whole axis is drawn and nothing is marked.
    let lines = render(&app, 120, 30);
    let row = lines.iter().find(|l| l.contains("AXIS0")).expect("group 1 row").clone();
    assert!(row.contains("AXIS9"), "120 columns hold the whole axis: {row:?}");
    assert!(!row.contains('~'), "a row that fits spends no marker: {row:?}");
}

#[test]
fn golden_ticket_tag_chord_120() {
    let mut app = app_graphite(fixture_tagged());
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.tag_armed = Some(crate::app::TagArm {
        ticket: Some(ulid_n(3)),
        row: 0,
        col: 1,
        naming: None,
        forget_armed: false,
    });
    golden("ticket_tag_chord_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_composer_selector_120() {
    // The quick-add composer's Shift+Tab workspace selector (M4a surface) and
    // its Shift+Enter save+start. `rich_keys` is what puts the second one in
    // the footer at all — on the legacy floor the row is one hint shorter,
    // which `shift_enter_is_inert_without_rich_keys` pins from the keymap side.
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    let mut buffer = crate::text::EditBuffer::new(mesimon_core::board::TITLE_MAX_BYTES);
    for c in "Ship the diff viewer".chars() {
        buffer.insert(c);
    }
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Create {
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
            tags: Vec::new(),
            description: None,
            images: Vec::new(),
            plan: false,
            tier: None,
        },
        buffer,
    };
    golden("board_compose_worktree_120x30", &render(&app, 120, 30));
}

/// Adds ride the calm register, deletes the err register (author 2026-08-30
/// colour amendment) — and context stays grey, so the registers stay earned.
#[test]
fn test_diff_add_del_registers() {
    for flavor in Flavor::ALL {
        diff_registers_hold(flavor);
    }
}

fn diff_registers_hold(flavor: Flavor) {
    let theme = Theme::new(flavor, Profile::TrueColor);
    let mut app = App::for_test(fixture(false), Theme::new(flavor, Profile::TrueColor));
    install_diff(&mut app);
    let buf = cells(&app, 120, 30);
    let lines = render(&app, 120, 30);
    let fg_at = |needle: &str| {
        for (y, l) in lines.iter().enumerate() {
            if let Some(ix) = l.find(needle) {
                let x = l[..ix].chars().count() as u16;
                return Some(buf[(x, y as u16)].fg);
            }
        }
        None
    };
    assert_eq!(fg_at("metrics.increment").expect("add line"), theme.calm, "{flavor:?} adds = calm");
    assert_eq!(
        fg_at("const t = await exchange(code)").expect("del line"),
        theme.err,
        "{flavor:?} dels = err"
    );
    assert_eq!(
        fg_at("return persist").expect("ctx line"),
        theme.rest.dim2,
        "{flavor:?} ctx = grey"
    );

    // Full-line grounds (M4b dogfood): the tint spans the WHOLE row — the
    // text cells and the trailing empty cells alike — and context rows stay
    // on the page ground.
    let bg_row = |needle: &str| {
        for (y, l) in lines.iter().enumerate() {
            if let Some(ix) = l.find(needle) {
                let x = l[..ix].chars().count() as u16;
                return Some((buf[(x, y as u16)].bg, buf[(118, y as u16)].bg));
            }
        }
        None
    };
    let page = theme.bg.expect("truecolor paints the page");
    match (theme.diff_add_bg(), theme.diff_del_bg()) {
        (Some(add_bg), Some(del_bg)) => {
            let (text, tail) = bg_row("metrics.increment").expect("add line");
            assert_eq!((text, tail), (add_bg, add_bg), "{flavor:?} add tint spans the row");
            let (text, tail) = bg_row("const t = await exchange(code)").expect("del line");
            assert_eq!((text, tail), (del_bg, del_bg), "{flavor:?} del tint spans the row");
            let (text, _) = bg_row("return persist").expect("ctx line");
            assert_ne!(text, add_bg, "{flavor:?} ctx stays on the page ground");
            assert_ne!(text, del_bg, "{flavor:?} ctx stays on the page ground");
        }
        // A palette declaring no `diff` keeps every row on the ground. No
        // shipped flavor does since the phosphors took a red `err`
        // (2026-09-03), but the seam is real and the arm says what it means.
        (None, None) => {
            for needle in ["metrics.increment", "const t = await exchange(code)"] {
                let (text, tail) = bg_row(needle).expect(needle);
                assert_eq!((text, tail), (page, page), "{flavor:?} untinted row keeps the ground");
            }
        }
        other => panic!("{flavor:?}: half a diff tint {other:?}"),
    }

    // The top band (row 3) actually paints — the empty-Line idiom regressed
    // silently once already (invisible since M3.5).
    let band_bg = theme.selected_bg.expect("truecolor paints selected");
    assert_eq!(buf[(5u16, 3u16)].bg, band_bg, "{flavor:?} top band paints");
    assert_eq!(buf[(118u16, 3u16)].bg, band_bg, "{flavor:?} top band spans the width");
}

/// T-454: a paired line marks its changed words — bold on the line's
/// ground a step stronger in truecolor, bold alone on the indexed cube —
/// and its other words drop to regular weight; an unpaired line changed
/// whole and has no strong cell anywhere.
#[test]
fn test_diff_marks_the_changed_words() {
    use mesimon_core::diff::{FileDiff, Hunk, HunkLine, Render, Sign};
    let line =
        |sign, text: &str| HunkLine { sign, old_ln: Some(1), new_ln: Some(1), text: text.into() };
    let fd = FileDiff {
        path: "src/auth/callback.ts".into(),
        old_path: None,
        render: Render::Text,
        hunks: vec![Hunk {
            old_start: 1,
            old_len: 5,
            new_start: 1,
            new_len: 5,
            header: String::new(),
            lines: vec![
                line(Sign::Ctx, "fn persist(token: Token) {"),
                line(Sign::Del, "    let enc = seal(token);"),
                line(Sign::Add, "    let enc = seal_v2(token, &key);"),
                line(Sign::Add, "    metrics.increment('persist');"),
                line(Sign::Ctx, "    store(enc);"),
                line(Sign::Del, "    audit(token);"),
                line(Sign::Ctx, "}"),
            ],
        }],
    };
    let bold = |c: &ratatui::buffer::Cell| c.modifier.contains(Modifier::BOLD);
    for flavor in Flavor::ALL {
        for profile in [Profile::TrueColor, Profile::Ansi256] {
            let theme = Theme::new(flavor, profile);
            let mut app = App::for_test(fixture(false), Theme::new(flavor, profile));
            install_diff(&mut app);
            let d = app.diff.as_mut().expect("installed");
            d.cache.insert(fd.path.clone(), std::rc::Rc::new(fd.clone()));
            let buf = cells(&app, 120, 30);
            let lines = render(&app, 120, 30);
            let row =
                |needle: &str| lines.iter().position(|l| l.contains(needle)).expect(needle) as u16;
            let at = |y: u16, needle: &str| {
                let l = &lines[y as usize];
                let ix = l.find(needle).expect(needle);
                &buf[(l[..ix].chars().count() as u16, y)]
            };
            let (del, add) = (row("seal(token)"), row("seal_v2"));
            let tag = format!("{flavor:?}/{profile:?}");
            for (y, changed, same, hi, ground) in [
                (del, "seal(", "enc", theme.diff_del_hi(), theme.diff_del_bg()),
                (add, "seal_v2", "enc", theme.diff_add_hi(), theme.diff_add_bg()),
            ] {
                let (c, s) = (at(y, changed), at(y, same));
                assert!(bold(c), "{tag}: the changed word {changed:?} is bold");
                assert!(!bold(s), "{tag}: the unchanged word {same:?} drops to regular");
                if let (Some(hi), Some(ground)) = (hi, ground) {
                    assert_eq!(c.bg, hi, "{tag}: {changed:?} sits on the strong ground");
                    assert_eq!(s.bg, ground, "{tag}: {same:?} keeps the line's ground");
                }
            }
            assert!(bold(at(add, ", &key")), "{tag}: an inserted clause is marked too");
            // The unpaired lines are drawn as before: the add is bold end to
            // end, the del regular, and neither holds a strong ground.
            let (metrics, audit) = (row("metrics.increment"), row("audit(token)"));
            assert!(bold(at(metrics, "metrics")) && bold(at(metrics, "persist'")), "{tag}");
            assert!(!bold(at(audit, "audit")), "{tag}: an unpaired del stays regular");
            for y in [metrics, audit, row("store(enc)")] {
                for x in 0..120u16 {
                    let bg = Some(buf[(x, y)].bg);
                    assert!(
                        bg != theme.diff_add_hi() && bg != theme.diff_del_hi(),
                        "{tag}: row {y} col {x} holds a strong ground off a pair"
                    );
                }
            }
        }
    }
}

/// The diff footer mirrors the ticket rule: a status outranks the hints.
#[test]
fn test_diff_footer_shows_status() {
    let mut app = app_graphite(fixture(false));
    install_diff(&mut app);
    app.status = "context -U8".into();
    let lines = render(&app, 120, 30);
    let footer = lines.last().expect("footer row");
    assert!(footer.contains("context -U8"), "status missing from diff footer: {footer:?}");
    assert!(!footer.contains("jk scroll"), "hints should yield to status");
}

/// A shell keeps no transcript, so the ticket page previews its pane instead:
/// the latest command and what it printed, under the same PREVIEW heading an
/// agent's reply gets. One name, because both are the last of a record and
/// neither is the record — the rail row says which session it belongs to.
#[test]
fn test_shell_zone_previews_the_pane() {
    let mut app = app_graphite(fixture(false));
    // Rail row 1 of T-3 is the shell; row 0 is the agent.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 1 };
    app.shell_tail = Some(crate::app::ShellTail::new(
        crate::app::TailKey::Session(uuid_n(32)),
        vec!["$ cargo test -p mesimon-tui".into(), "test result: ok. 212 passed; 0 failed".into()],
    ));
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("PREVIEW")), "the zone keeps its heading");
    assert!(
        lines.iter().any(|l| l.contains("$ cargo test -p mesimon-tui")),
        "the command must be on screen"
    );
    assert!(
        lines.iter().any(|l| l.contains("test result: ok. 212 passed")),
        "and so must what it printed"
    );

    // A capture belongs to the session it was taken from: select the agent
    // and no shell output is left standing under the heading.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(
        !lines.iter().any(|l| l.contains("cargo test -p mesimon-tui")),
        "another session's pane must not follow the cursor"
    );
}

/// A daemon refusal set into `app.status` must reach the ticket footer —
/// it outranks the key hints there just as it does on the board.
#[test]
fn test_ticket_footer_shows_status() {
    let mut app = app_graphite(fixture(true));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.status = "pinned awake".into();
    let lines = render(&app, 120, 30);
    let footer = lines.last().expect("footer row");
    assert!(footer.contains("pinned awake"), "status missing from ticket footer: {footer:?}");
    assert!(!footer.contains("jk select"), "hints should yield to status");
}

#[test]
fn thinking_replaces_the_state_word_when_the_prompt_is_newer() {
    // A running agent whose transcript holds nothing since the user's
    // message: the reply below it answers an older question, so the zone
    // shows the question instead and says what the agent is doing about it.
    let dir = std::env::temp_dir().join(format!("msmn-think-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("peek dir");
    let path = dir.join("t.jsonl");
    std::fs::write(
        &path,
        "{\"uuid\":\"u1\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\
         \"text\":\"Fixed the OSC-11 race.\"}]}}\n\
         {\"uuid\":\"u2\",\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"now do the other thing\"}}\n",
    )
    .expect("peek transcript");
    let mut b = fixture(false);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("session 31").transcript_path =
        Some(path.to_string_lossy().into_owned());
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(
        // The peek marks the user's own words with `>`; the zone reads that
        // as the quote it is and draws 06 §5.1's mark instead (rich.rs).
        lines.iter().any(|l| l.contains("\u{203A} now do the other thing")),
        "the zone shows the question the agent is on, not the stale answer"
    );
    assert!(
        !lines.iter().any(|l| l.contains("Fixed the OSC-11 race")),
        "the stale reply must not sit under a live spinner"
    );
    assert!(
        lines.iter().any(|l| l.contains("● thinking")),
        "and `thinking` replaces `working`: it has the prompt and nothing to show yet"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The board as a table (T-1240): each column a group under its header,
/// each card a row as wide as the screen with its tags, agent and boxes
/// named, and the cursor's row opening its one line, the agent's reply.
fn table_board(tag: &str) -> App {
    // A directory per test: the goldens run side by side.
    let path = write_transcript(
        &format!("table-{tag}"),
        &reply_record(
            "Fixed the OSC-11 race: the query now runs once before raw mode; goldens updated \
             and clippy is clean.",
        ),
    );
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app
}

#[test]
fn golden_table_board_120() {
    let app = table_board("golden_table_board_120");
    golden("board_table_120x30", &render(&app, 120, 30));
}

/// Narrow, the row keeps its agent and boxes and gives up the tag names.
#[test]
fn golden_table_board_80() {
    let app = table_board("golden_table_board_80");
    golden("board_table_80x24", &render(&app, 80, 24));
}

/// `P` opens every row's line, never more than one.
#[test]
fn table_rows_open_one_line_at_most() {
    let mut app = table_board("table_rows_open_one_line_at_most");
    app.peek_all = true;
    let lines = render(&app, 120, 30);
    let at = lines.iter().position(|l| l.contains("Fix OSC-11 detection")).expect("the row");
    assert!(lines[at + 1].contains("Fixed the OSC-11 race"), "{}", lines[at + 1]);
    assert!(!lines[at + 2].contains("goldens updated"), "one line, never a wrap");
}

/// A table row's tags are two stripes side by side, the first a five-eighths
/// block in the bar's cell and the second a thinner one beside it, and no stripe
/// end: rows stand with
/// no blank row under them for the board's hang (T-1240).
#[test]
fn table_rows_wear_both_tags_as_thin_stripes() {
    for selected in [false, true] {
        let mut app = app_graphite(fixture_tagged());
        app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
        app.cursor_col = if selected { 1 } else { 0 };
        app.cursor_row = Some(0);
        let at = |group, name| tag_tint(&app, group, name);
        let (first, second) = (at(1, "BUG"), at(2, "STAGING"));
        let lines = render(&app, 120, 30);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("the row") as u16;
        let buf = cells(&app, 120, 30);
        assert_eq!((buf[(0, y)].symbol(), buf[(0, y)].fg), ("▋", first), "the main tag");
        assert_eq!((buf[(1, y)].symbol(), buf[(1, y)].fg), ("▎", second), "the second beside it");
        for row in y..y + 3 {
            for x in 0..2 {
                let cell = buf[(x, row)].symbol();
                assert!(cell != "▁" && cell != "▀", "no stripe end at ({x}, {row}): {cell}");
            }
        }
    }
}

/// An untagged row's bar is the main tag's shape in its grey, never the
/// full cell (T-1240, the author: "ticket with no tag rendered as bulky grey
/// tag instead of the normal sized tag").
#[test]
fn an_untagged_row_wears_the_main_tags_shape() {
    for selected in [false, true] {
        let mut app = app_graphite(fixture(false));
        app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
        app.cursor_col = if selected { 1 } else { 0 };
        app.cursor_row = Some(0);
        let lines = render(&app, 120, 30);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("the row") as u16;
        let buf = cells(&app, 120, 30);
        let bar = &buf[(0, y)];
        let row = &buf[(5, y)];
        assert!(
            bar.symbol() == "▋" || (bar.symbol() == " " && bar.bg == row.bg),
            "a thin bar or none, never a painted cell: {:?} on {:?}",
            bar.symbol(),
            bar.bg
        );
    }
}

/// A group header under the cursor wears the cursor's bar in the main
/// tag's shape too (T-1240, the author: "the column block should be the
/// smaller version … match the tickets tag main block size").
#[test]
fn a_table_header_under_the_cursor_wears_the_thin_bar() {
    let mut app = app_graphite(fixture(false));
    app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
    app.cursor_col = 1;
    app.cursor_row = None;
    assert!(app.on_column_header());
    let lines = render(&app, 120, 30);
    let y = lines.iter().position(|l| l.contains("IN PROGRESS")).expect("the header") as u16;
    let buf = cells(&app, 120, 30);
    assert_eq!(buf[(0, y)].symbol(), "▋", "{:?}", lines[y as usize]);
}

/// The new ticket's row and a rename in place wear the table's bar shape
/// too, untagged or with its tags (T-1240, the author: "still when ticket
/// is in it's creating state the tag block is big").
#[test]
fn a_table_row_being_typed_wears_the_thin_bar() {
    for tagged in [false, true] {
        let mut app = app_graphite(if tagged { fixture_tagged() } else { fixture(false) });
        app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
        app.cursor_col = 1;
        app.cursor_row = Some(0);
        press(&mut app, 'r');
        let lines = render(&app, 120, 30);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("the rename") as u16;
        let buf = cells(&app, 120, 30);
        assert_eq!(buf[(0, y)].symbol(), "▋", "rename, tagged {tagged}: {}", lines[y as usize]);
        if tagged {
            assert_eq!(buf[(1, y)].symbol(), "▎", "the second tag beside it");
        }
    }
    let mut app = app_graphite(fixture(false));
    app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    press(&mut app, 'o');
    for c in "New one".chars() {
        press(&mut app, c);
    }
    let lines = render(&app, 120, 30);
    let y = lines.iter().position(|l| l.contains("New one")).expect("the new row") as u16;
    let buf = cells(&app, 120, 30);
    assert_eq!(buf[(0, y)].symbol(), "▋", "the new ticket: {}", lines[y as usize]);
}

/// A table row names the tier its ticket runs on, the default's name too,
/// never the provider (T-1240, the author: "instead of claude show the
/// actual tier of the ticket").
#[test]
fn table_rows_name_their_tier() {
    let mut app = tier_app();
    app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
    let lines = render(&app, 120, 30);
    let row = |title: &str| lines.iter().find(|l| l.contains(title)).expect(title).clone();
    assert!(row("Decay treatments").contains(" coder "), "{}", row("Decay treatments"));
    assert!(row("Fix OSC-11 detection").contains(" coder "), "{}", row("Fix OSC-11 detection"));
    assert!(row("Keymap validator").contains(" quick "), "the default by its name");
    assert!(!row("Adopt drawer import").contains("claude"), "{}", row("Adopt drawer import"));
}

/// The switch, part way (T-1240): the columns' cards on their way to their
/// rows, nothing else under the board's top row while they travel.
#[test]
fn golden_table_switch_mid_flight() {
    let mut app = table_board("golden_table_switch_mid_flight");
    app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Columns);
    app.now = || 1_000_000;
    let _ = render(&app, 120, 30);
    press(&mut app, 'b');
    assert!(app.table_view());
    let shift = app.view_shift.borrow().clone().expect("the switch plays");
    *app.view_shift.borrow_mut() =
        Some(crate::viewshift::ViewShift { at: 1_000_000 - 180, ..shift });
    golden("board_table_switch_120x30", &render(&app, 120, 30));
}

#[test]
fn golden_peek_board_120() {
    // `p`: the cursor card grows wrapped transcript-peek rows under its
    // session rows, read straight from the transcript file at draw time,
    // closing with the step the agent is on right now.
    let dir = std::env::temp_dir().join(format!("msmn-peek-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("peek dir");
    let path = dir.join("t.jsonl");
    std::fs::write(
        &path,
        "{\"uuid\":\"u1\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\
         \"text\":\"Fixed the OSC-11 race: the query now runs once before raw mode; goldens updated and clippy is clean.\"}]}}\n\
         {\"uuid\":\"u2\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\
         \"input\":{\"command\":\"cargo test -p mesimon-tui\",\"description\":\"Run the golden tests\"}}]}}\n",
    )
    .expect("peek transcript");
    let mut b = fixture(false);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("session 31").transcript_path =
        Some(path.to_string_lossy().into_owned());
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.peek = true;
    golden("board_peek_120x30", &render(&app, 120, 30));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn golden_mono_board_120() {
    let mut app = App::for_test(fixture(true), Theme::new(Flavor::Graphite, Profile::Mono));
    app.cursor_col = 1;
    golden("board_mono_120x30", &render(&app, 120, 30));
}

/// A single-session cursor card lists no session row — line 1's aggregate
/// glyph + age ARE that session, so the accordion row would be a duplicate.
#[test]
fn test_single_session_card_hides_session_row() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1; // "in progress"
    app.cursor_row = Some(1); // T-4: exactly one (claude) session
                              // The columns only — the footer legitimately names `c claude` now that
                              // hints come from the keymap, and that is not an accordion row.
    let body = |app: &App| -> Vec<String> {
        let lines = render(app, 120, 30);
        lines[..lines.len() - 1].to_vec()
    };
    assert!(
        !body(&app).iter().any(|l| l.contains("claude")),
        "single-session accordion must not repeat the session as a row"
    );
    // Two sessions still list both rows (cursor_row 0 is T-3: claude + bash).
    app.cursor_row = Some(0);
    let lines = body(&app);
    assert!(lines.iter().any(|l| l.contains("claude")) && lines.iter().any(|l| l.contains("bash")));
}

// ---- laws ------------------------------------------------------------------

/// Drawing never panics across the size matrix (layout arithmetic holds).
#[test]
fn test_layout_arithmetic() {
    for w in [60u16, 80, 100, 110, 120, 140, 200] {
        for h in [20u16, 24, 40] {
            for cursor in 0..4 {
                let mut app = app_graphite(fixture(true));
                app.cursor_col = cursor;
                let _ = render(&app, w, h);
            }
            // The diff screen across the same matrix, both single-pane swaps
            // and both targets — the checkout's has no header leaf, which is
            // the one width the branch's never exercises.
            for swap in [false, true] {
                for checkout in [false, true] {
                    let mut app = app_graphite(fixture(true));
                    if checkout {
                        install_checkout_diff(&mut app);
                    } else {
                        install_diff(&mut app);
                    }
                    if let Some(d) = app.diff.as_mut() {
                        d.swap = swap;
                    }
                    let _ = render(&app, w, h);
                }
            }
        }
    }
}

/// Graphite's accent, for the tests that render graphite alone. The two
/// provenance laws sweep every flavor's own `attn` instead.
const ATTN_GRAPHITE: Color = Color::Rgb(0xF0, 0xA9, 0x3A);

/// L3: on a calm board not one cell renders the saturated colour — on any
/// flavor. On a phosphor the ground, the bar and `calm` share the accent's
/// hue, so this and `attn_is_its_own_colour` are what keep "the one bright
/// thing" true there.
#[test]
fn test_attn_provenance_calm() {
    for flavor in Flavor::ALL {
        let theme = Theme::new(flavor, Profile::TrueColor);
        let attn = theme.attn;
        let mut app = App::for_test(fixture(false), theme);
        app.cursor_col = 1;
        // The checkout's arrows are calm, never attn (T-124).
        app.git = git_state("main", 2, 1, 3);
        let mut arch = App::for_test(fixture_archived(), Theme::new(flavor, Profile::TrueColor));
        arch.mode = Mode::Archived { idx: 0 };
        for buf in [cells(&app, 120, 30), cells(&arch, 120, 30)] {
            for y in 0..30 {
                for x in 0..120 {
                    let c = &buf[(x, y)];
                    assert_ne!(c.fg, attn, "{flavor:?} attn fg at {x},{y} on a calm board");
                    assert_ne!(c.bg, attn, "{flavor:?} attn bg at {x},{y} on a calm board");
                }
            }
        }
    }
}

/// L3: on a waiting board every attn cell sits on the header row or on the
/// waiting card's own rows.
#[test]
fn test_attn_provenance_waiting() {
    for flavor in Flavor::ALL {
        attn_stays_on_the_waiting_card(flavor, fixture(true));
    }
}

/// L3 for the one ticket-level producer (T-74): a card back from a snooze
/// that asked to be lit wears attn on its own rows and lights the header
/// count, with no session behind it — and nowhere else. Same law, same
/// sweep, a different reason for the colour.
#[test]
fn test_attn_provenance_woke() {
    for flavor in Flavor::ALL {
        attn_stays_on_the_waiting_card(flavor, fixture_woke());
    }
    // The header counts it: one ticket, `!1`.
    let app = app_graphite(fixture_woke());
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains("!1"), "the header must count the woke ticket: {}", lines[0]);
    // And its spine, collapsed, carries the mark too — the woke card is in
    // the column a narrow board folds.
    let mut narrow = app_graphite(fixture_woke());
    narrow.cursor_col = 0;
    let lines = render(&narrow, 60, 30);
    assert!(lines.iter().any(|l| l.contains('!')), "the folded column must show the mark");
}

/// L3 for the other ticket-level producer (T-107): a raised hand lights the
/// card and the header count with no attention SESSION behind it — T-5's
/// claude is idle after an end of turn — and the saturated colour appears
/// nowhere else. The same sweep the snooze's wake gets.
#[test]
fn test_attn_provenance_raised() {
    for flavor in Flavor::ALL {
        attn_stays_on_the_card(flavor, fixture_raised(), "Grapheme truncation");
    }
    let app = app_graphite(fixture_raised());
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains("!1"), "the header must count the raised hand: {}", lines[0]);
}

/// T-271: the spine's `!` is the needs-you row's own inverted treatment —
/// the cell is PAINTED `attn` with `attn_ink` on it, not a coloured stroke
/// on the ground. One cell is the smallest mark the board makes, and a
/// folded column is standing in for every card inside it.
#[test]
fn the_folded_column_paints_its_needs_you_mark() {
    for flavor in Flavor::ALL {
        let theme = Theme::new(flavor, Profile::TrueColor);
        let (attn, ink) = (theme.attn, theme.attn_ink);
        let mut app = App::for_test(fixture_woke(), theme);
        app.cursor_col = 0; // fold the column the woke ticket is in
        let buf = cells(&app, 60, 30);
        let mut found = false;
        for x in 0..60u16 {
            let c = &buf[(x, 0u16)];
            if c.symbol() != "!" {
                continue;
            }
            found = true;
            assert_eq!(c.bg, attn, "{flavor:?}: the spine's ! sits on the beam");
            assert_eq!(c.fg, ink, "{flavor:?}: the spine's ! is written in the ink");
            assert!(
                c.modifier.contains(Modifier::BOLD),
                "{flavor:?}: the spine's ! is bold, like the header's !N chip"
            );
        }
        assert!(found, "{flavor:?}: the folded column must show the mark");
    }
}

/// T-302: a folded column's count reads at the TOP, on the very row every
/// expanded column writes its own count on — at the foot it was twenty rows
/// away from every other number on the board (user: "bottom too far"). The
/// `!` keeps that cell when the column is waiting, and the count takes the
/// row under it: the mark is what the folded column is standing in for.
#[test]
fn the_folded_column_reads_its_count_at_the_top() {
    // Row 2 is the column-header row: the expanded columns' counts sit on
    // it, and now so does the spine's.
    let mut calm = app_graphite(fixture(false));
    calm.cursor_col = 0;
    let lines = render(&calm, 100, 24);
    let row: Vec<char> = lines[2].chars().collect();
    let x = row.iter().rposition(|c| *c != ' ').expect("a count");
    assert_eq!(row[x], '1', "the folded DONE column's count: {}", lines[2]);
    assert!(
        lines[3..].iter().all(|l| !l.chars().nth(x).is_some_and(|c| c.is_ascii_digit())),
        "nothing is left at the foot: {lines:?}"
    );
    // And the name still runs down from under it, a letter a row.
    let letters: String = lines[4..8].iter().filter_map(|l| l.chars().nth(x)).collect();
    assert_eq!(letters, "DONE", "the name under the count: {letters}");

    // Waiting: the `!` holds row 0 and the count is the row beneath it.
    let mut waiting = app_graphite(fixture_woke());
    waiting.cursor_col = 0; // fold the column the woke ticket is in
    let lines = render(&waiting, 60, 30);
    let x = lines[2].find('!').expect("the folded column's mark");
    assert_eq!(lines[3].chars().nth(x), Some('2'), "the count under the mark: {}", lines[3]);
    let letters: String = lines[5..9].iter().filter_map(|l| l.chars().nth(x)).collect();
    assert_eq!(letters, "INPR", "the name under both: {letters}");
}

/// T-359: a folded column of ten or more reads `9` over `⁺`, one cell each,
/// where twelve used to stack `1` over `2` and push the name a row down.
#[test]
fn the_folded_column_caps_its_count_at_nine_plus() {
    let mut board = fixture(false);
    for n in 20..32u128 {
        board.tickets.push(ticket(n, &format!("T-{n}"), "Filler", "done", &format!("z{n}")));
    }
    let mut app = app_graphite(board);
    app.cursor_col = 0;
    let lines = render(&app, 100, 24);
    let row: Vec<char> = lines[2].chars().collect();
    let x = row.iter().rposition(|c| *c != ' ').expect("a count");
    assert_eq!(row[x], '9', "thirteen reads as 9: {}", lines[2]);
    assert_eq!(lines[3].chars().nth(x), Some('⁺'), "with the plus beneath: {}", lines[3]);
    // The name starts on the same row it does for a one-digit count.
    let letters: String = lines[4..8].iter().filter_map(|l| l.chars().nth(x)).collect();
    assert_eq!(letters, "DONE", "the name under the count: {letters}");
}

fn attn_stays_on_the_waiting_card(flavor: Flavor, board: Board) {
    attn_stays_on_the_card(flavor, board, "Adopt drawer import");
}

/// The L3 law, over whichever card earned the colour: the saturated register
/// appears on the header's count and on that card's own rows, and nowhere
/// else on the board. The producer is the caller's — an attention session, a
/// snooze's wake (T-74), a raised hand (T-107) — and the law is one law.
fn attn_stays_on_the_card(flavor: Flavor, board: Board, title: &str) {
    let theme = Theme::new(flavor, Profile::TrueColor);
    let attn = theme.attn;
    let mut app = App::for_test(board, theme);
    app.cursor_col = 0; // cursor away from the lit card
    let buf = cells(&app, 120, 30);
    // Rows that legally carry attn: the header (0) and the lit card's own.
    let lines = render(&app, 120, 30);
    let card_rows: Vec<usize> =
        lines.iter().enumerate().filter(|(_, l)| l.contains(title)).map(|(y, _)| y).collect();
    assert!(!card_rows.is_empty());
    let legal: Vec<usize> = card_rows.iter().flat_map(|y| [*y, *y + 1]).chain([0usize]).collect();
    let mut seen_attn = false;
    for y in 0..30usize {
        for x in 0..120u16 {
            let c = &buf[(x, y as u16)];
            if c.fg == attn || c.bg == attn {
                seen_attn = true;
                assert!(
                    legal.contains(&y),
                    "{flavor:?} attn cell at {x},{y} outside the earned rows"
                );
            }
        }
    }
    assert!(seen_attn, "{flavor:?}: the waiting board must show attn somewhere");
}

/// What a shell pane actually holds: a command that drew a tree, a progress
/// bar, an SGR escape that survived `capture-pane`, and an invisible width
/// hazard. The preview zone renders pane bytes, so the two laws below have
/// to see them or they do not cover the zone at all.
/// T-3 with two notes: the description (a rich markdown reply's worth) and
/// a short second one — the bodies seeded into the app's cache the way a
/// fetch would land them.
fn note_meta(n: u128, name: &str, by: &str) -> mesimon_core::board::NoteMeta {
    mesimon_core::board::NoteMeta {
        id: ulid_n(n),
        name: name.into(),
        rev: 1,
        created_at: "@100".into(),
        created_by: by.into(),
        edited_at: "@100".into(),
        edited_by: by.into(),
        artifact: None,
    }
}

const SECOND_NOTE: &str = "Repro steps\n\n1. open the board\n2. press `p`\n3. watch the peek";

fn app_noted() -> App {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "What changed", "local"));
        t.notes.push(note_meta(91, "Repro steps", "agent:00000000-0000-0000-0000-000000000000"));
    }
    let mut app = app_graphite(b);
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(RICH_REPLY)));
    app.remember_note(ulid_n(91), 1, Some(crate::peek::sanitize(SECOND_NOTE)));
    app
}

/// The links dialog over T-3 (T-256): three kinds of row, the cursor on the
/// second. The list rides the mode, so no fetch and no disk.
fn app_links() -> App {
    use crate::app::{LinkTarget, TicketLink};
    let mut app = app_noted();
    app.mode = Mode::Links {
        ticket: ulid_n(3),
        links: vec![
            TicketLink {
                label: Some("the Jira ticket".into()),
                text: "https://jira.example.com/browse/ABC-123".into(),
                target: LinkTarget::Url("https://jira.example.com/browse/ABC-123".into()),
            },
            TicketLink { label: None, text: "T-1".into(), target: LinkTarget::Ticket(ulid_n(1)) },
            TicketLink {
                label: None,
                text: "crates/mesimon-core/src/board.rs:42".into(),
                target: LinkTarget::File {
                    path: "/repo/crates/mesimon-core/src/board.rs".into(),
                    line: Some(42),
                },
            },
        ],
        idx: 1,
    };
    app
}

const SUMMARY_NOTE: &str = "# Fix OSC-11\n\nThe query raced the attach.\n\n## Summary\n\
    query fixed; e2e next\n- [x] run the query once\n- [x] unit test for the parser\n\
    - [ ] add the e2e for the attach\n- [ ] write the STALE-MAP block\n- [ ] release note\n\n\
    ## Notes\n\nOne line of notes.\n\nAnother.\n\nAnother.\n\nAnother.\n\nAnother.\n\nAnother.\n\n\
    Another.\n\nAnother.\n\nAnother.\n\nAnother.\n\nAnother.\n\nAnother.\n\nAnother.\n\nThe end.\n";

/// The row under `title` that holds `needle`: an open card's meta row,
/// which closes the card (T-829), within the few rows a card is.
fn meta_row(lines: &[String], title: usize, needle: &str) -> usize {
    (title + 1..lines.len().min(title + 12))
        .find(|&y| lines[y].contains(needle))
        .unwrap_or_else(|| panic!("no {needle} row under line {title}:\n{}", lines.join("\n")))
}

/// T-3 with a summary in its description (T-696): two of five boxes ticked,
/// and one plain line, which is the note's alone (T-829). The cursor is on it.
fn app_summary() -> App {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        // Ten cells, so the card shows it whole and the underline test can
        // count: two of five done is a four-cell run and a six-cell track.
        t.title = "Fix OSC-11".into();
        t.notes.push(note_meta(90, "Fix OSC-11", "local"));
    }
    let mut app = app_graphite(b);
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(SUMMARY_NOTE)));
    // At rest: the first read's reveal has played, and the reply row is
    // off (Settings' `off` rung, T-1132) — the underline is the card closed.
    app.summary_pulses.clear();
    app.peek = false;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app
}

/// The open cursor card lists two open boxes and a fold row with the other
/// three behind it and the key that lists all — and no plain line (T-829).
#[test]
fn golden_board_summary_120() {
    let mut app = app_summary();
    app.peek = true;
    golden("board_summary_120x30", &render(&app, 120, 30));
}

/// The dialog over T-3, the cursor on the first open box.
#[test]
fn golden_summary_dialog_120() {
    let mut app = app_summary();
    app.mode = Mode::Summary { ticket: ulid_n(3), idx: 2 };
    golden("summary_dialog_120x30", &render(&app, 120, 30));
}

/// A board whose T-3 agent has a conversation on disk (T-921): the
/// person's ask, a progress note and its steps, and a reply longer than
/// the dialog's window.
fn app_transcript(name: &str) -> (App, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("msmn-transcript-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("transcript dir");
    let path = dir.join("t.jsonl");
    let user = |text: &str| {
        serde_json::json!({ "uuid": text, "type": "user", "message": { "role": "user", "content": text } })
            .to_string()
    };
    let said = |text: &str| {
        serde_json::json!({ "uuid": text, "type": "assistant", "message": { "role": "assistant",
            "content": [{ "type": "text", "text": text }] } })
        .to_string()
    };
    let tool = |name: &str, command: &str| {
        serde_json::json!({ "uuid": command, "type": "assistant", "message": { "role": "assistant",
            "content": [{ "type": "tool_use", "id": command, "name": name,
                "input": { "command": command, "file_path": command } }] } })
        .to_string()
    };
    let reply = "Fixed the OSC-11 race: the query now runs once, before raw mode, and its \
                 reply is read with a 150 ms deadline.\n\n## What changed\n\
                 - `detect_ground` moved ahead of `enable_raw_mode`.\n\
                 - The deadline is 150 ms, up from 50 ms.\n\
                 - A reply after the deadline is swallowed, never typed into the board.\n\
                 - The ground watch is untouched.\n\n## Tests\n\
                 - `ground_reply_after_first_frame` replays a reply 90 ms late.\n\
                 - `ground_reply_never_comes` checks the fallback after 150 ms.\n\n\
                 ```\n$ cargo test -p mesimon-tui ground\ntest result: ok. 2 passed\n```\n\n\
                 Running the golden tests next.";
    let lines = [
        user("Fix OSC-11 detection. The board starts in the light theme on a dark terminal."),
        said("Reading how the board asks the terminal for its background."),
        tool("Read", "src/theme.rs"),
        tool("Grep", "detect_ground"),
        tool("Read", "src/lib.rs"),
        user("Go ahead. Don't touch the ground watch."),
        said(reply),
    ];
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(&path, body).expect("transcript");
    let mut b = fixture(false);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("session 31").transcript_path =
        Some(path.to_string_lossy().into_owned());
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    (app, dir)
}

/// `}` on the card opens the dialog under it on the newest message; the
/// rest of the board recedes and the footer wears the dialog's keys.
#[test]
fn golden_transcript_dialog_120() {
    let (mut app, dir) = app_transcript("golden");
    press(&mut app, '}');
    assert!(matches!(app.mode, Mode::Transcript { .. }), "{:?}", app.mode);
    // The first frame measures the message; the keys follow it.
    let _ = render(&app, 120, 30);
    golden("transcript_dialog_120x30", &render(&app, 120, 30));
    let _ = std::fs::remove_dir_all(&dir);
}

/// T-3's hand raised by its agent (T-1155), whose conversation is on disk.
fn raise_t3(app: &mut App, reason: &str) {
    let b = std::sync::Arc::make_mut(&mut app.board);
    b.tickets.iter_mut().find(|t| t.id == ulid_n(3)).expect("T-3").raised =
        Some(mesimon_core::board::Raised {
            for_crown: false,
            at: "@100".into(),
            by: format!("agent:{}", uuid_n(31)),
            reason: reason.into(),
        });
}

/// Only the agent that raised a hand has it in its conversation.
#[test]
fn a_hand_is_its_raisers_own() {
    let (mut app, dir) = app_transcript("hand-own");
    assert_eq!(crate::transcript::hand_of(&app.board, ulid_n(3), uuid_n(31)), None);
    raise_t3(&mut app, "Auth0 or cookie?");
    let hand = crate::transcript::hand_of(&app.board, ulid_n(3), uuid_n(31)).expect("its own");
    assert_eq!((hand.ms, hand.reason.as_str()), (100_000, "Auth0 or cookie?"));
    assert_eq!(crate::transcript::hand_of(&app.board, ulid_n(3), uuid_n(32)), None, "another's");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A raised hand is the conversation's newest message (T-1155): the
/// dialog opens on it, its head says what it is and its words wear the
/// needs-you colour, as the card's hand does; lowered, it is gone.
#[test]
fn golden_transcript_dialog_hand_120() {
    let (mut app, dir) = app_transcript("dialog-hand");
    // A board-only hand for the person (phase 1): no call in the file.
    let raised = mesimon_core::person_hand::OpenHand {
        details: Default::default(),
        id: "h1".into(),
        by: format!("agent:{}", uuid_n(31)),
        at_ms: 100_000,
        reason: "Two ways to keep the session: an Auth0 tenant or a signed cookie. Which one?"
            .into(),
    };
    std::sync::Arc::make_mut(&mut app.board)
        .tickets
        .iter_mut()
        .find(|t| t.id == ulid_n(3))
        .expect("T-3")
        .open_hands = vec![raised.clone()];
    press(&mut app, '}');
    let _ = render(&app, 120, 30);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("✻ TRANSCRIPT ∙ 5 of 5")), "{lines:#?}");
    // Inside the dialog: the open card above it shows the same words.
    let top = lines.iter().position(|l| l.contains("TRANSCRIPT ∙")).expect("the dialog");
    let (hx, head) = spot_of(&lines[top..], "! claude raised a hand");
    let (x, words) = spot_of(&lines[top..], "Two ways to keep");
    let (head, words) = (head + top as u16, words + top as u16);
    let buf = cells(&app, 120, 30);
    assert_eq!(buf[(x, words)].fg, app.theme.attn, "the words wear attn");
    assert_eq!(buf[(hx, head)].fg, app.theme.attn, "the head wears attn");
    golden("transcript_dialog_hand_120x30", &lines);
    // Lowered, the board-only row stays, quiet, saying who and when.
    std::sync::Arc::make_mut(&mut app.board).tickets.iter_mut().for_each(|t| {
        t.open_hands.clear();
        t.closed_hands = vec![mesimon_core::person_hand::ClosedHand {
            hand: raised.clone(),
            closed_by: "local".into(),
            closed_ms: 160_000,
        }];
    });
    assert!(app.poll_transcript(), "the lowered hand moves the dialog");
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("claude raised a hand") && l.contains("lowered by you")),
        "{lines:#?}"
    );
    assert!(lines.iter().any(|l| l.contains("✻ TRANSCRIPT ∙ 5 of 5")), "{lines:#?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A hand stays in the conversation once it comes down (T-1155): the
/// `raise_hand` call's reason is a message for good, behind `¡` and in the
/// needs-you colour faded, as the board's hand row keeps a lowered one;
/// while the board's hand is up with its words, the same message is up.
#[test]
fn golden_transcript_dialog_lowered_hand_120() {
    let (mut app, dir) = app_transcript("dialog-lowered");
    let reason = "Two ways to keep the session: an Auth0 tenant or a signed cookie. Which one?";
    let call = serde_json::json!({ "uuid": "h1", "type": "assistant", "message": {
        "role": "assistant", "content": [{ "type": "tool_use", "id": "h1",
            "name": "mcp__mesimon__raise_hand", "input": { "reason": reason } }] } });
    let path = dir.join("t.jsonl");
    let mut f = std::fs::OpenOptions::new().append(true).open(&path).expect("transcript");
    std::io::Write::write_all(&mut f, format!("{call}\n").as_bytes()).expect("append");
    press(&mut app, '}');
    let _ = render(&app, 120, 30);
    let lines = render(&app, 120, 30);
    let lowered = crate::glyphs::lowered_mark(app.theme.glyph_tier());
    let head = lines
        .iter()
        .position(|l| l.contains(&format!("{lowered} claude raised a hand")))
        .unwrap_or_else(|| panic!("the lowered hand's head: {lines:#?}"));
    let words = head + 2;
    assert!(lines[words].contains("Two ways to keep"), "the words under it: {lines:#?}");
    assert!(lines.iter().any(|l| l.contains("✻ TRANSCRIPT ∙ 5 of 5")), "{lines:#?}");
    let buf = cells(&app, 120, 30);
    let col = |y: usize, needle: &str| spot_of(&lines[y..], needle).0;
    let faded = app.theme.attn_faded().fg;
    assert_ne!(faded, Some(app.theme.attn), "faded is not the needs-you colour itself");
    let x = col(words, "Two ways");
    assert_eq!(Some(buf[(x, words as u16)].fg), faded, "words faded");
    golden("transcript_dialog_lowered_hand_120x30", &lines);
    // The board's hand up with those words: the same message, up, once.
    raise_t3(&mut app, reason);
    assert!(app.poll_transcript(), "the raised hand moves the dialog");
    let lines = render(&app, 120, 30);
    let head = lines.iter().position(|l| l.contains("! claude raised a hand")).expect("up");
    assert!(lines.iter().any(|l| l.contains("✻ TRANSCRIPT ∙ 5 of 5")), "one hand: {lines:#?}");
    let buf = cells(&app, 120, 30);
    let words = head + 2;
    let x = spot_of(&lines[words..], "Two ways").0;
    assert_eq!(buf[(x, words as u16)].fg, app.theme.attn, "words in attn");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The card the dialog hangs from stays open under it, as under the note
/// reader (T-1145): its rows above the dialog are the rows it had before.
#[test]
fn test_transcript_dialog_keeps_its_card_open() {
    let (mut app, dir) = app_transcript("peek");
    app.peek = true;
    let before = render(&app, 120, 30);
    press(&mut app, '}');
    let _ = render(&app, 120, 30);
    let after = render(&app, 120, 30);
    let top = after.iter().position(|l| l.contains("TRANSCRIPT ∙")).expect("dialog");
    // Under the header, which names the dialog (T-1152).
    let card: Vec<&String> = before.iter().take(top).skip(1).collect();
    let kept: Vec<&String> = after.iter().take(top).skip(1).collect();
    assert!(
        card.iter().any(|l| l.contains("Fixed the OSC-11")),
        "the open card shows its reply above the dialog:\n{}",
        after.join("\n")
    );
    assert_eq!(card, kept, "the card above the dialog is unchanged:\n{}", after.join("\n"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `{ }` step the messages and land where each was left; `jk` scrolls the
/// one on show; Esc closes. A person's words wear the prompt mark.
#[test]
fn test_transcript_dialog_steps_messages_and_scrolls_the_one_on_show() {
    let (mut app, dir) = app_transcript("keys");
    press(&mut app, '{');
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(text.contains("✻ TRANSCRIPT ∙ 4 of 4"), "{text}");
    assert!(text.contains("claude"), "{text}");
    assert!(text.contains("Fixed the OSC-11 race"), "{text}");
    assert!(text.contains("jk scroll"), "a long reply scrolls, offered on its first frame");
    let lines = render(&app, 120, 30);
    assert!(lines.last().is_some_and(|l| l.contains("esc close")), "esc is the footer's");
    press(&mut app, 'j');
    press(&mut app, 'j');
    // The dialog's rows alone: the open card above it keeps the reply's
    // start (T-1145).
    let dialog = |app: &App| {
        let lines = render(app, 120, 30);
        let top = lines.iter().position(|l| l.contains("TRANSCRIPT ∙")).expect("dialog");
        lines[top..].join("\n")
    };
    let after = dialog(&app);
    assert!(!after.contains("Fixed the OSC-11 race"), "two rows down:\n{after}");
    press(&mut app, '{');
    let prompt = render(&app, 120, 30).join("\n");
    assert!(prompt.contains("✻ TRANSCRIPT ∙ 3 of 4"), "{prompt}");
    assert!(prompt.contains("❯ Go ahead"), "a person's words behind the prompt mark:\n{prompt}");
    assert!(prompt.contains("you"), "{prompt}");
    press(&mut app, '{');
    let first = render(&app, 120, 30).join("\n");
    assert!(first.contains("✻ TRANSCRIPT ∙ 2 of 4"), "{first}");
    assert!(first.contains("3 steps ∙ Read, Grep"), "the steps that followed:\n{first}");
    press(&mut app, '}');
    press(&mut app, '}');
    let back = dialog(&app);
    assert!(!back.contains("Fixed the OSC-11 race"), "landed where it was left:\n{back}");
    // A small terminal still frames it, under the card or over it.
    for (w, h) in [(80, 24), (60, 20), (120, 20)] {
        let small = render(&app, w, h).join("\n");
        assert!(small.contains("TRANSCRIPT ∙"), "{w}x{h}:\n{small}");
    }
    press(&mut app, 'c');
    assert!(app.status.contains("message"), "{}", app.status);
    {
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE).expect("esc");
    }
    assert!(matches!(app.mode, Mode::Normal), "{:?}", app.mode);
    assert!(
        app.transcript.is_none() || render(&app, 120, 30).iter().all(|l| !l.contains("TRANSCRIPT"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Where `words` start in a 120x30 frame: the column, counted in cells
/// drawn, and the row.
fn find_words(buf: &ratatui::buffer::Buffer, words: &str) -> Option<(u16, u16)> {
    (0..30u16).find_map(|y| {
        let row: String = (0..120u16).map(|x| buf[(x, y)].symbol()).collect();
        row.find(words).map(|ix| (row[..ix].chars().count() as u16, y))
    })
}

/// The cell column `needle` starts at on `line`.
fn col_of(line: &str, needle: &str) -> u16 {
    let byte = line.find(needle).unwrap_or_else(|| panic!("{needle} on {line}"));
    line[..byte].width() as u16
}

/// A dialog's edges: its top row, and its frame's left and right columns.
fn dialog_edges(lines: &[String], title: &str) -> (usize, u16, u16) {
    let top = lines.iter().position(|l| l.contains(title)).unwrap_or_else(|| panic!("{title}"));
    (top, col_of(&lines[top], "╭"), col_of(&lines[top], "╮"))
}

/// The transcript and the note reader hang in the same place under their
/// card (T-1152, the author: "transcript and notes quick view is too
/// similar"): the reader stands on the card's surface, the editor's, and
/// the transcript on the board's ground; the header names which is open.
#[test]
fn the_note_reader_and_the_transcript_stand_on_different_grounds() {
    let (mut app, dir) = app_transcript("grounds");
    let raised = app.theme.selected_bg.expect("graphite paints a card surface");
    press(&mut app, '}');
    let _ = render(&app, 120, 30);
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    assert!(lines[0].starts_with(" TRANSCRIPT "), "the header names it: {lines:?}");
    let (top, left, _) = dialog_edges(&lines, "✻ TRANSCRIPT ∙");
    let y = top as u16 + 3;
    assert!(lines[y as usize].contains("Fixed the OSC-11"), "{lines:?}");
    assert_ne!(buf[(left + 1, y)].bg, raised, "the transcript is on the board's ground");
    let _ = std::fs::remove_dir_all(&dir);

    let mut b = fixture_tagged();
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "What changed", "local"));
    }
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    let mut ed = editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: Some(ulid_n(90)) },
        "Fix OSC-11 detection",
        READER_NOTE,
    );
    ed.reader = Some(crate::app::Reader::default());
    ed.reading = true;
    app.mode = Mode::Editor(ed);
    let _ = render(&app, 120, 30);
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    assert!(lines[0].starts_with(" NOTE "), "{lines:?}");
    let (top, left, right) = dialog_edges(&lines, "DESCRIPTION");
    let row = top as u16 + 3;
    for x in [left, left + 1, right - 1, right] {
        assert_eq!(buf[(x, row)].bg, raised, "the reader is on the card's surface at {x}");
    }
    let (x, y) = spot_of(&lines, "What changed");
    assert_eq!(buf[(x, y)].fg, app.theme.sel.base, "in the surface's own ink");
}

/// A person's message in the transcript reads as the ticket page draws it
/// (T-1152): `you` as bold as the agent's name, the words on the raised
/// ground from frame to frame behind the prompt mark.
#[test]
fn a_persons_message_in_the_transcript_reads_as_on_the_ticket_page() {
    let (mut app, dir) = app_transcript("prompt-look");
    let raised = app.theme.selected_bg.expect("graphite paints a card surface");
    press(&mut app, '{');
    press(&mut app, '{');
    let _ = render(&app, 120, 30);
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let (top, left, right) = dialog_edges(&lines, "✻ TRANSCRIPT ∙ 3 of 4");
    let head = top + 1;
    let you = col_of(&lines[head], "you");
    assert!(buf[(you, head as u16)].modifier.contains(Modifier::BOLD), "{lines:?}");
    assert_eq!(buf[(you, head as u16)].fg, app.theme.rest.base, "in the agent name's ink");
    let y = lines.iter().position(|l| l.contains("❯ Go ahead")).expect("the prompt mark") as u16;
    assert_eq!(col_of(&lines[y as usize], "❯"), left + 1, "the mark sits in the pad");
    for x in [left + 1, left + 3, right - 1] {
        assert_eq!(buf[(x, y)].bg, raised, "the raised ground at {x}");
    }
    assert_ne!(buf[(right, y)].bg, raised, "the frame stays the board's");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A transcript held by the fake daemon, so refresh exercises the same
/// archive lifetime as a real snapshot (which omits archived tickets).
fn linked_transcript(name: &str, messages: &[&str], archived: bool) -> (App, std::path::PathBuf) {
    let (app, dir) = app_transcript(name);
    let path = dir.join("linked.jsonl");
    let body: String = messages
        .iter()
        .enumerate()
        .map(|(i, text)| {
            format!(
                "{}\n",
                serde_json::json!({"uuid": format!("linked-{i}"), "type": "assistant", "message": {
            "role": "assistant", "content": [{"type":"text", "text":text}] }})
            )
        })
        .collect();
    std::fs::write(&path, body).unwrap();
    let mut board = (*app.board).clone();
    board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().transcript_path =
        Some(path.to_string_lossy().into_owned());
    if archived {
        board.tickets.iter_mut().find(|t| t.id == ulid_n(2)).unwrap().archived =
            Some(mesimon_core::board::Archived {
                at: "@100".into(),
                by: "local".into(),
                until: None,
                needs_you: false,
            });
    }
    let mut app = app_graphite(board);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    (app, dir)
}

fn transcript_enter(app: &mut App) {
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
}

/// The marker on the terminal, not merely an internal cursor index.
fn transcript_mark(
    theme: &Theme,
    buffer: &ratatui::buffer::Buffer,
    row_word: &str,
    needle: &str,
    marked: bool,
) {
    let lines = lines_of(buffer);
    // Inside the dialog: the open card above it can show the same words.
    let top = lines.iter().position(|line| line.contains("TRANSCRIPT ∙")).unwrap_or(0);
    let y = top + lines[top..].iter().position(|line| line.contains(row_word)).expect(row_word);
    let line = &lines[y];
    let byte = line.find(needle).expect(needle);
    let x = line[..byte].width() as u16;
    for col in x..x + needle.width() as u16 {
        assert_eq!(
            picked_cell(&buffer[(col, y as u16)], theme),
            marked,
            "{row_word}: {needle} at {col}, {y}"
        );
    }
}

#[test]
fn transcript_links_mark_the_enter_target_despite_repeated_labels_and_prose() {
    let (mut app, dir) = linked_transcript(
        "link-labels",
        &["prose same\n\nfirst [same](https://a.test)\n\nsecond [same](https://b.test)"],
        false,
    );
    app.opener = Some("open".into());
    press(&mut app, '}');
    transcript_enter(&mut app);
    assert!(app.pending_open.is_none(), "opening the dialog selects nothing");
    // `^n` starts at the bottom (T-1231): the second link first.
    next_link(&mut app);
    let buf = cells(&app, 120, 30);
    transcript_mark(&app.theme, &buf, "prose same", "same", false);
    transcript_mark(&app.theme, &buf, "first same", "same", false);
    transcript_mark(&app.theme, &buf, "second same", "same", true);
    transcript_mark(&app.theme, &buf, "second same", "second", false);
    let cached = app.rich_cache.borrow().as_ref().unwrap().rows.clone();
    let candidates = app.open_transcript_view().unwrap().links();
    let _ = cells(&app, 120, 30);
    assert!(std::rc::Rc::ptr_eq(&cached, &app.rich_cache.borrow().as_ref().unwrap().rows));
    assert!(std::rc::Rc::ptr_eq(&candidates, &app.open_transcript_view().unwrap().links()));
    transcript_enter(&mut app);
    assert_eq!(app.pending_open, Some(vec!["open".into(), "https://b.test".into()]));
    assert!(matches!(app.mode, Mode::Transcript { .. }), "the dialog stays under the flash");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_transcript_path_changes_without_a_key_or_snapshot() {
    let path = std::env::temp_dir().join(format!("mesimon-link-{}.txt", uuid::Uuid::new_v4()));
    let (mut app, dir) =
        linked_transcript("path-wake", &[&format!("[note]({})", path.display())], false);
    press(&mut app, '}');
    let empty = app.transcript_links();
    assert!(empty.is_empty());
    let _ = render(&app, 120, 30);
    assert!(std::rc::Rc::ptr_eq(&empty, &app.transcript_links()));
    std::fs::write(&path, "note").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while app.transcript_links().is_empty() {
        assert!(std::time::Instant::now() < deadline, "the file became a link");
        app.poll_transcript();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn transcript_links_reveal_and_mark_wrapped_labels_and_bare_urls() {
    let label = "label".repeat(20);
    let url = format!("https://b.test/{}", "path".repeat(20));
    for (name, target, link) in [
        ("wrapped-label", "https://b.test".to_string(), format!("[{label}](https://b.test)")),
        ("wrapped-url", url.clone(), url.clone()),
    ] {
        let text = format!("https://a.test\n\n{}before {link} after", "filler\n\n".repeat(20));
        let (mut app, dir) = linked_transcript(name, &[&text], false);
        app.opener = Some("open".into());
        press(&mut app, '}');
        let _ = cells(&app, 120, 30);
        prev_link(&mut app);
        let _ = cells(&app, 120, 30);
        prev_link(&mut app);
        let buf = cells(&app, 120, 30);
        assert!(app.open_transcript_view().unwrap().pager.view.get().offset > 0);
        let lines = lines_of(&buf);
        let start =
            lines.iter().position(|line| line.contains("before ")).expect("selected link revealed");
        let end = (start..lines.len())
            .find(|&y| lines[y].contains(" after"))
            .expect("whole wrapped link");
        assert!(end > start, "link wraps");
        let marked: String = (start..=end)
            .flat_map(|y| (0..120).map(move |x| (x, y)))
            .filter_map(|(x, y)| {
                let cell = &buf[(x, y as u16)];
                picked_cell(cell, &app.theme).then(|| cell.symbol().to_string())
            })
            .collect();
        let compact = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let expected =
            if name == "wrapped-label" { format!("{label}{target}") } else { target.clone() };
        assert_eq!(compact(&marked), expected, "only the selected link's cells are marked");
        transcript_mark(&app.theme, &buf, "before ", "before", false);
        transcript_mark(&app.theme, &buf, " after", "after", false);
        transcript_enter(&mut app);
        assert_eq!(app.pending_open, Some(vec!["open".into(), target]));
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn transcript_links_reveal_clipped_literal_targets_without_reflowing() {
    let target = format!("https://example.test/{}", "path".repeat(30));
    for fenced in [true, false] {
        for hidden in [false, true] {
            let prefix = if hidden { "before ".repeat(20) } else { "before ".into() };
            let literal = if fenced {
                format!("```text\n{prefix}{target}\n```")
            } else {
                format!("| {prefix}{target} |")
            };
            let text = format!("https://a.test\n\n{}{literal}\n\nend", "filler\n\n".repeat(20));
            let name = format!("clipped-{fenced}-{hidden}");
            let (mut app, dir) = linked_transcript(&name, &[&text], false);
            app.opener = Some("open".into());
            press(&mut app, '}');
            let _ = cells(&app, 120, 30);
            let baseline = app.rich_cache.borrow().as_ref().unwrap().rows.clone();
            prev_link(&mut app);
            prev_link(&mut app);
            let buf = cells(&app, 120, 30);
            assert!(
                app.open_transcript_view().unwrap().pager.view.get().offset > 0,
                "the literal target's row is revealed: {name}"
            );
            let rendered = app.rich_cache.borrow().as_ref().unwrap().rows.clone();
            let words = |rows: &[ratatui::text::Line<'static>]| -> Vec<String> {
                rows.iter()
                    .map(|row| row.spans.iter().map(|s| s.content.as_ref()).collect())
                    .collect()
            };
            assert_eq!(
                words(&baseline),
                words(&rendered),
                "selection cannot reflow code or raw text"
            );
            transcript_mark(&app.theme, &buf, "before ", "before", false);
            transcript_mark(&app.theme, &buf, "before ", "~", true);
            if !hidden {
                transcript_mark(&app.theme, &buf, "before ", "https://example.test/", true);
            }
            transcript_enter(&mut app);
            assert_eq!(app.pending_open, Some(vec!["open".into(), target.clone()]));
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// T-1141: a shell fence's command is a link of its own. Tab lands on it,
/// its rows are marked past the prompt (a continuation row too, and no
/// other row of the fence), `c` copies it as written, and Enter opens
/// nothing. With nothing selected `c` copies the message, as before.
#[test]
fn transcript_commands_are_selected_marked_and_copied() {
    let copied = || crate::clipboard::COPIED.with(|c| c.borrow().last().cloned());
    let text = "Run:\n\n```bash\n$ cargo test -p x \\\n    --test hook_e2e\nls src/lib.rs\n```";
    let (mut app, dir) = linked_transcript("commands", &[text], false);
    app.opener = Some("open".into());
    press(&mut app, '}');
    press(&mut app, 'c');
    assert_eq!(copied().as_deref(), Some(text), "nothing selected: the message");
    prev_link(&mut app);
    let buf = cells(&app, 120, 30);
    transcript_mark(&app.theme, &buf, "cargo test", "cargo test -p x \\", true);
    transcript_mark(&app.theme, &buf, "cargo test", "$", false);
    transcript_mark(&app.theme, &buf, "--test hook_e2e", "--test hook_e2e", true);
    transcript_mark(&app.theme, &buf, "ls src/lib.rs", "ls src/lib.rs", false);
    assert!(app.ctx().link_command);
    press(&mut app, 'c');
    assert_eq!(copied().as_deref(), Some("cargo test -p x \\\n--test hook_e2e"));
    assert!(app.status.starts_with("command"), "{}", app.status);
    assert!(matches!(app.mode, Mode::Transcript { .. }), "copying keeps the dialog");
    assert!(!app.ctx().link_picked, "an acted pick flashes, then is let go (T-1192)");
    // The fence's words are commands, not paths: two links in all. The
    // key after the copy meets the dialog with nothing picked, so `^n`
    // starts at the bottom (T-1231).
    next_link(&mut app);
    assert_eq!(app.transcript_cursor_link().unwrap().text, "ls src/lib.rs");
    assert_eq!(app.transcript_links().len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_agents_bang_line_and_a_code_span_are_commands_too() {
    // The shape that was missed: `! ` in an untagged fence, then a command
    // in a code span beside an email in another.
    let copied = || crate::clipboard::COPIED.with(|c| c.borrow().last().cloned());
    let text = "Run:\n\n```\n! bash /tmp/s/reset.sh\n```\n\nThen `cat ~/.cache/s/owner.pw`, type it in as `a@b.test`.";
    let (mut app, dir) = linked_transcript("loose-commands", &[text], false);
    press(&mut app, '}');
    prev_link(&mut app);
    let buf = cells(&app, 120, 30);
    transcript_mark(&app.theme, &buf, "reset.sh", "bash /tmp/s/reset.sh", true);
    transcript_mark(&app.theme, &buf, "reset.sh", "!", false);
    transcript_mark(&app.theme, &buf, "owner.pw", "cat ~/.cache/s/owner.pw", false);
    press(&mut app, 'c');
    assert_eq!(copied().as_deref(), Some("bash /tmp/s/reset.sh"));
    // The copy lets the pick go (T-1192): the walk starts over, and `^n`
    // starts at the bottom (T-1231).
    next_link(&mut app);
    let buf = cells(&app, 120, 30);
    transcript_mark(&app.theme, &buf, "owner.pw", "cat ~/.cache/s/owner.pw", true);
    transcript_mark(&app.theme, &buf, "reset.sh", "bash /tmp/s/reset.sh", false);
    press(&mut app, 'c');
    assert_eq!(copied().as_deref(), Some("cat ~/.cache/s/owner.pw"));
    assert_eq!(app.transcript_links().len(), 2, "the email is no link");
    let _ = std::fs::remove_dir_all(dir);
}

/// T-1192: a ticket link picked in the transcript keeps the card it names
/// lit on the board (T-820's blink), though the pick recedes everything
/// else: the card is how the board says which ticket the link is.
#[test]
fn a_picked_ticket_link_keeps_its_card_lit_on_the_board() {
    let (mut app, dir) = linked_transcript("named-card", &["newer T-2"], false);
    let rest = cells(&app, 120, 30);
    press(&mut app, '}');
    next_link(&mut app);
    assert_eq!(app.link_hovered(), Some(ulid_n(2)));
    // The blink's lit phase: frame 0 of the spinner clock.
    app.spin_epoch.set(Some(std::time::Instant::now()));
    let buf = cells(&app, 120, 30);
    let card = *app.spots.borrow().card(ulid_n(2)).expect("T-2's card is on the board");
    let lit: Vec<(u16, u16)> = (card.y..card.y + card.rows)
        .flat_map(|y| (card.x..card.x + card.width).map(move |x| (x, y)))
        .filter(|&(x, y)| rest[(x, y)].symbol().trim() != "")
        .collect();
    assert!(!lit.is_empty(), "the card has words");
    for (x, y) in lit {
        assert_eq!(buf[(x, y)].fg, rest[(x, y)].fg, "the named card at {x},{y} is not receded");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn transcript_links_clear_when_messages_change_and_enter_waits_for_selection() {
    let (mut app, dir) = linked_transcript("unselect", &["older T-1", "newer T-2"], false);
    press(&mut app, '}');
    next_link(&mut app);
    assert_eq!(app.link_hovered(), Some(ulid_n(2)));
    let _ = cells(&app, 120, 30);
    press(&mut app, '{');
    assert!(app.transcript_cursor_link().is_none());
    assert!(app.link_hovered().is_none());
    let buf = cells(&app, 120, 30);
    transcript_mark(&app.theme, &buf, "older T-1", "T-1", false);
    assert!(!app.ctx().link_picked);
    transcript_enter(&mut app);
    assert!(matches!(app.mode, Mode::Transcript { .. }));
    assert_eq!(app.selected_ticket().unwrap().id, ulid_n(3));
    prev_link(&mut app); // backward from unselected chooses the last link
    assert_eq!(app.link_hovered(), Some(ulid_n(1)));
    press(&mut app, '}');
    assert!(app.transcript_cursor_link().is_none());
    transcript_enter(&mut app);
    assert!(matches!(app.mode, Mode::Transcript { .. }));
    next_link(&mut app);
    transcript_enter(&mut app);
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.selected_ticket().unwrap().id, ulid_n(2));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn transcript_links_load_archived_ids_and_keep_them_across_snapshots() {
    let (mut app, dir) = linked_transcript("archived-links", &["archived T-2"], true);
    assert!(app.board.ticket(ulid_n(2)).is_none(), "the normal snapshot omits it");
    press(&mut app, '}');
    assert_eq!(app.transcript_links().len(), 1);
    next_link(&mut app);
    app.refresh().unwrap();
    app.poll_archive();
    assert_eq!(app.transcript_cursor_link().unwrap().text, "T-2");
    transcript_mark(&app.theme, &cells(&app, 120, 30), "archived T-2", "T-2", true);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::Transcript { .. }), "esc lets the pick go first");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    app.refresh().unwrap();
    assert!(app.board.ticket(ulid_n(2)).is_none(), "leaving the dialog releases the archive");
    press(&mut app, '}');
    next_link(&mut app);
    transcript_enter(&mut app);
    assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(2)));
    app.refresh().unwrap();
    assert!(app.board.ticket(ulid_n(2)).unwrap().is_archived(), "the page now holds it");
    let _ = std::fs::remove_dir_all(dir);
}

/// A card with no agent conversation offers no `{ }`, and the key is inert.
#[test]
fn test_transcript_needs_a_conversation() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    let footer = render(&app, 120, 30).join("\n");
    assert!(!footer.contains("{ } transcript"), "{footer}");
    press(&mut app, '}');
    assert!(matches!(app.mode, Mode::Normal), "{:?}", app.mode);
}

/// At rest the title wears the boxes as an underline (T-696): the done
/// share of its cells in the ramp's `dim1`, the rest in `dim3` — the
/// cursor card's ramp here — never the accent, and the ladder tiers draw
/// none. Goldens capture symbols only, so this is the test that looks.
#[test]
fn test_summary_underline_runs_the_done_share_of_the_title() {
    let app = app_summary();
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card");
    let at = lines[y].find("Fix OSC-11").expect("title");
    let x0 = lines[y][..at].width() as u16;
    let y = y as u16;
    let under = |want: Color| {
        (0..120u16)
            .filter(|x| {
                let c = &buf[(*x, y)];
                c.modifier.contains(Modifier::UNDERLINED) && c.underline_color == want
            })
            .count()
    };
    // The run starts at the glyph, one cell after the bar's pad: the pad
    // is bare, the glyph cell is not. The row runs to the age, which is
    // on the track, and stops before the trailing pad.
    let from = x0 - 2;
    assert!(!buf[(from - 1, y)].modifier.contains(Modifier::UNDERLINED), "the pad");
    assert!(buf[(from, y)].modifier.contains(Modifier::UNDERLINED), "the glyph");
    let row = &lines[y as usize];
    let age = row[..at + row[at..].find(">1y").expect("age")].width() as u16;
    assert!(buf[(age + 2, y)].modifier.contains(Modifier::UNDERLINED), "the age");
    assert!(!buf[(age + 3, y)].modifier.contains(Modifier::UNDERLINED), "past the age");
    // Two of five done over the whole span: the run is the rounded share,
    // in the calm ink; the rest is the track on the cursor ramp.
    let span = (age + 3 - from) as usize;
    let run = under(app.theme.calm);
    assert_eq!(run, (2 * span + 2) / 5, "span {span}");
    assert_eq!(under(app.theme.sel.dim3), span - run);
    assert_eq!(under(app.theme.attn), 0);
    // Open with the peek on, the rows say it and the title is bare.
    let mut open = app_summary();
    open.peek = true;
    let buf = cells(&open, 120, 30);
    assert!(!buf[(x0, y)].modifier.contains(Modifier::UNDERLINED));
    // Mono draws nothing on the title.
    let mut mono = app_summary();
    mono.theme = Theme::new(Flavor::Graphite, Profile::Mono);
    let buf = cells(&mono, 120, 30);
    assert!((0..120u16).all(|x| !buf[(x, y)].modifier.contains(Modifier::UNDERLINED)));
}

/// A box's label draws its words, not its markdown (T-893): on the open
/// card and in the `^j` list, a code span loses its backticks and the box
/// keeps its own mark.
#[test]
fn test_summary_rows_draw_a_code_span_as_words() {
    let note = SUMMARY_NOTE.replace("add the e2e for the attach", "Ship it: `cd ~/x && ship`");
    let mut app = app_summary();
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(&note)));
    app.summary_pulses.clear();
    app.peek = true;
    let board = render(&app, 120, 30).join("\n");
    assert!(board.contains("[ ] Ship it: cd ~/x"), "{board}");
    assert!(!board.contains('`'), "{board}");
    app.mode = Mode::Summary { ticket: ulid_n(3), idx: 0 };
    let list = render(&app, 120, 30).join("\n");
    assert!(list.contains("[ ] Ship it: cd ~/x && ship"), "{list}");
    assert!(!list.contains('`'), "{list}");
}

/// Every box ticked and the agent parked, the title is bare (T-860); a
/// working agent keeps the full run, and a live shell keeps nothing.
#[test]
fn test_summary_underline_leaves_a_finished_parked_card() {
    let underlined = |app: &App| {
        let buf = cells(app, 120, 30);
        let lines = lines_of(&buf);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card") as u16;
        (0..120u16).any(|x| buf[(x, y)].modifier.contains(Modifier::UNDERLINED))
    };
    let mut app = app_summary();
    let done = SUMMARY_NOTE.replace("- [ ]", "- [x]");
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(&done)));
    app.summary_pulses.clear();
    assert!(underlined(&app), "all done, the agent working: the run");
    let mut b = (*app.board).clone();
    for s in b.sessions.iter_mut().filter(|s| s.ticket == ulid_n(3)) {
        if s.kind == SessionKind::Claude {
            s.state = SessionState::Sleeping;
        }
    }
    let mut parked = app_graphite(b.clone());
    parked.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(&done)));
    parked.summary_pulses.clear();
    parked.peek = false;
    parked.cursor_col = 1;
    parked.cursor_row = Some(0);
    assert!(!underlined(&parked), "all done, the agent parked: bare");
    // One box open again, the parked card wears it.
    let mut open = app_graphite(b);
    open.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(SUMMARY_NOTE)));
    open.summary_pulses.clear();
    open.peek = false;
    open.cursor_col = 1;
    open.cursor_row = Some(0);
    assert!(underlined(&open), "boxes left, the agent parked: the run");
}

/// Settings › Appearance gates what the card shows of its summary (T-696):
/// `full` is the underline and the rows, `hover` the rows under the
/// selected card's reply alone, `none` nothing — and `^j` still lists it.
#[test]
fn test_summary_show_gates_the_card() {
    use crate::prefs::SummaryShow;
    let underlined = |app: &App| {
        let buf = cells(app, 120, 30);
        let lines = lines_of(&buf);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card") as u16;
        (0..120u16).any(|x| buf[(x, y)].modifier.contains(Modifier::UNDERLINED))
    };
    let lists = |app: &App| render(app, 120, 30).iter().any(|l| l.contains("3 more"));
    let mut app = app_summary();
    assert!(underlined(&app) && !lists(&app), "full at rest: the underline");
    app.peek = true;
    assert!(!underlined(&app) && lists(&app), "full with the peek: the rows");
    // The seed resolves, which sets the reply row from the default rung.
    app.seed_pref(|p| p.summary = SummaryShow::Hover);
    app.peek = false;
    assert!(!underlined(&app) && !lists(&app), "hover at rest: nothing");
    app.peek = true;
    assert!(!underlined(&app) && lists(&app), "hover with the peek: the rows");
    app.seed_pref(|p| p.summary = SummaryShow::None);
    assert!(!underlined(&app) && !lists(&app), "none with the peek: nothing");
    app.peek = false;
    assert!(!underlined(&app) && !lists(&app), "none at rest: nothing");
    assert!(app.ctx().ticket_summarised, "^j still lists it");
}

/// A change to the boxes plays as a wave across the row (T-696): mid-sweep
/// the head wears the ramp's brightest ink, the cells behind it the new
/// run, the cells ahead the old one; the board keeps its frames coming
/// while it plays; played out, the row is the plain new state. A tick
/// that finishes the list crosses a second time over the whole run.
#[test]
fn test_summary_change_sweeps_the_row() {
    use crate::app::SummaryPulse;
    use crate::theme::SUMMARY_SWEEP_MS;
    use mesimon_core::summary::Count;
    let row_of = |app: &App| {
        let buf = cells(app, 120, 30);
        let lines = lines_of(&buf);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card") as u16;
        (buf, y)
    };
    let heads = |app: &App| {
        let (buf, y) = row_of(app);
        (0..120u16)
            .filter(|x| {
                let c = &buf[(*x, y)];
                c.modifier.contains(Modifier::UNDERLINED) && c.underline_color == app.theme.sel.base
            })
            .count()
    };
    let runs = |app: &App| {
        let (buf, y) = row_of(app);
        (0..120u16).filter(|x| buf[(*x, y)].underline_color == app.theme.calm).count()
    };
    // Two of five, one of them just ticked: mid-sweep.
    let mut app = app_summary();
    let settled = runs(&app);
    let from = Some(Count { done: 1, total: 5 });
    app.summary_pulses.insert(ulid_n(3), SummaryPulse { at_ms: 0, from });
    app.now = || 0;
    let old = runs(&app);
    app.now = || SUMMARY_SWEEP_MS / 2;
    assert!(app.animating(), "the board keeps its frames coming");
    // It plays on the open card too, over the rows.
    app.peek = true;
    assert!(heads(&app) >= 1, "the wave crosses the open card's title");
    app.peek = false;
    assert!((1..=2).contains(&heads(&app)), "the head, one cell and its brightest glow");
    let mid = runs(&app);
    assert!(old < mid && mid <= settled, "old {old} < mid {mid} <= settled {settled}");
    // Played out: the plain new state, and nothing animates.
    app.now = || SUMMARY_SWEEP_MS;
    assert_eq!(heads(&app), 0);
    assert_eq!(runs(&app), settled);
    assert!(!app.animating());
    // Every box ticked: the second pass glints across the finished run.
    let mut done = app_summary();
    done.remember_note(
        ulid_n(90),
        2,
        Some("## Summary\n- [x] a\n- [x] b\n- [x] c\n- [x] d\n- [x] e\n".into()),
    );
    done.board_mut().tickets.iter_mut().find(|t| t.id == ulid_n(3)).expect("T-3").notes[0].rev = 2;
    let from = Some(Count { done: 4, total: 5 });
    done.summary_pulses.insert(ulid_n(3), SummaryPulse { at_ms: 0, from });
    done.now = || SUMMARY_SWEEP_MS * 3 / 2;
    assert!(done.animating());
    assert!((1..=2).contains(&heads(&done)), "the second pass's head");
    done.now = || SUMMARY_SWEEP_MS * 2;
    assert!(!done.animating());
    // The board's first read fades in from bare, slowly and with no head:
    // ahead of the front nothing, behind it the resting underline eased
    // in from the ground's colour, once, whatever it reveals.
    use crate::theme::SUMMARY_REVEAL_MS;
    let mut fresh = app_summary();
    fresh.summary_pulses.insert(ulid_n(3), SummaryPulse { at_ms: 0, from: None });
    fresh.now = || SUMMARY_REVEAL_MS / 2;
    let count_under = |app: &App| {
        let (buf, y) = row_of(app);
        (0..120u16).filter(|x| buf[(*x, y)].modifier.contains(Modifier::UNDERLINED)).count()
    };
    let whole = count_under(&app_summary());
    let underlined = count_under(&fresh);
    assert!(underlined > 0 && underlined < whole, "part way: {underlined} of {whole}");
    assert_eq!(heads(&fresh), 0, "no head: the fade is soft");
    assert!(fresh.animating());
    fresh.now = || SUMMARY_REVEAL_MS;
    assert!(!fresh.animating(), "one pass");
    assert_eq!(count_under(&fresh), whole);
}

/// Enter in the dialog opens the note scrolled to the row's line (T-696):
/// the item heads the zone under the DESCRIPTION heading.
#[test]
fn test_summary_enter_scrolls_the_note_to_the_line() {
    let mut app = app_summary();
    // The rail: T-3's two sessions, then the note.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 2 };
    let line = mesimon_core::summary::extract(SUMMARY_NOTE)
        .into_iter()
        .find(|r| r.text.starts_with("add the e2e"))
        .expect("the row")
        .line;
    app.summary_jump.set(Some((ulid_n(90), line)));
    let lines = render(&app, 120, 30);
    let head = lines.iter().position(|l| l.contains("DESCRIPTION")).expect("heading");
    assert!(
        lines[head + 2].contains("add the e2e for the attach"),
        "the asked line heads the zone:\n{}",
        lines.join("\n")
    );
    assert_eq!(app.summary_jump.get(), None, "asked once");
}

#[test]
fn golden_links_120() {
    golden("links_120x30", &render(&app_links(), 120, 30));
}

/// A links row naming a ticket flashes that ticket's card under the
/// dialog (T-820): lit out of the recess, then receded with the rest, on
/// the MOVE ghost's cadence. The pointer's row wins over the cursor's.
#[test]
fn a_ticket_links_row_flashes_its_card_on_the_board() {
    // The title row's first inked cell of ticket 1's card, as drawn.
    let ink = |app: &App| {
        let buf = cells(app, 120, 30);
        let spot = *app.spots.borrow().card(ulid_n(1)).expect("T-1's card is on screen");
        (spot.x..spot.x + spot.width)
            .map(|x| &buf[(x, spot.y)])
            .find(|c| c.symbol() != " ")
            .map(|c| c.fg)
            .expect("the title row holds ink")
    };
    let mut app = app_links();
    assert_eq!(app.link_hovered(), Some(ulid_n(1)), "the cursor's row names T-1");
    app.spin_epoch.set(Some(std::time::Instant::now()));
    let lit = ink(&app);
    assert!(!app.animating(), "the blink rides the 100 ms frames, and asks no faster ones");
    app.spin_epoch.set(Some(std::time::Instant::now() - std::time::Duration::from_millis(410)));
    let dark = ink(&app);
    assert_ne!(lit, dark, "the lit phase skips the recess, the dark one takes it");
    // The url row names no ticket: the card recedes as the dark phase did.
    let Mode::Links { idx, .. } = &mut app.mode else { unreachable!() };
    *idx = 0;
    app.spin_epoch.set(Some(std::time::Instant::now()));
    assert_eq!(app.link_hovered(), None);
    assert_eq!(ink(&app), dark);
    // The pointer resting on T-1's row names it, wherever the cursor is.
    app.hover.set(Some((crate::mouse::Target::Row(1), std::time::Instant::now())));
    assert_eq!(app.link_hovered(), Some(ulid_n(1)));
    // The ticket page has no board under its dialog.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert_eq!(app.link_hovered(), None);
}

/// The cursor's links row reveals what its cut hides, the way the cursor
/// card's title does (T-702): held at the start, then walked to the end.
#[test]
fn the_cursors_links_row_scrolls_its_cut_into_view() {
    let mut app = app_links();
    let Mode::Links { idx, links, .. } = &mut app.mode else { unreachable!() };
    *idx = 0;
    let url = "https://jira.example.com/browse/ABC-123?focusedCommentId=4";
    links[0].text = url.into();
    let row = |app: &App| {
        render(app, 120, 30).into_iter().find(|l| l.contains("jira.example.com")).unwrap()
    };
    assert!(row(&app).contains("~│"), "held at the start: {}", row(&app));
    let head = format!("url  the Jira ticket ∙ {url}");
    // Six steps' hold, then a cell a step: inside the hold at the end.
    let landed = std::time::Instant::now() - std::time::Duration::from_millis(5000);
    app.menu_marquee.set(Some((crate::text::hash64(&head), landed)));
    assert!(row(&app).contains("CommentId=4│"), "walked to the end: {}", row(&app));
}

/// The cursor's row reads whole on the row above the footer (T-741), over
/// the board and over the ticket page: one the dialog cut, and one that
/// fits, as the board's row names the cursor card either way.
#[test]
fn the_cursors_row_reads_whole_above_the_footer() {
    let head = "url  the Jira ticket ∙ https://jira.example.com/browse/ABC-123";
    for page in [false, true] {
        let mut app = app_links();
        if page {
            app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
        }
        let Mode::Links { idx, .. } = &mut app.mode else { unreachable!() };
        *idx = 0;
        let rows = render(&app, 120, 30);
        assert_eq!(rows[28].trim(), head, "page {page}: {}", rows[28]);
        let Mode::Links { idx, .. } = &mut app.mode else { unreachable!() };
        *idx = 1;
        let rows = render(&app, 120, 30);
        assert_eq!(rows[28].trim(), "T-1  Decay treatments", "page {page}: {}", rows[28]);
    }
}

/// The ticket page does NOT name `^k` on its state row (T-312) — not with a
/// link fetched, not without one. `?` is the key's one home, the way `!`'s
/// is (T-277); the state row says what the ticket is.
#[test]
fn the_ticket_page_never_names_the_links_key_on_its_state_row() {
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let state_row = |app: &App| render(app, 120, 30)[3].clone();
    assert!(!state_row(&app).contains("^k"), "{}", state_row(&app));
    app.remember_note(ulid_n(91), 1, Some("see https://a.test/x".into()));
    assert!(!app.ticket_links(ulid_n(3)).is_empty(), "the fixture holds a link");
    assert!(!state_row(&app).contains("^k"), "{}", state_row(&app));
    // The key is still bound and still listed by `?`.
    assert!(mesimon_core::keymap::overlay(mesimon_core::keymap::Scope::Ticket, &app.ctx())
        .iter()
        .any(|(_, rows)| rows.contains(&("^k", "links"))));
}

fn editor_on(purpose: crate::app::EditorPurpose, title: &str, body: &str) -> crate::app::Editor {
    crate::app::Editor::new(
        purpose,
        crate::text::EditBuffer::from_text(title.to_string(), mesimon_core::board::TITLE_MAX_BYTES),
        crate::text::TextArea::from_text(body, mesimon_core::board::NOTE_MAX_BYTES),
        crate::app::Field::Body,
    )
}

const COMPOSE_BODY: &str = "## Why\n\nThe diff viewer is read-only and the `v` key is free.\n\n- one pane under 107 cols\n- `z` cycles the density";

#[test]
fn golden_editor_compose_120() {
    let mut app = app_graphite(fixture_tagged());
    app.rich_keys = true;
    let mut ed = editor_on(
        crate::app::EditorPurpose::Compose {
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
            tags: vec![mesimon_core::board::TagRef { name: "BUG".into(), group: 1 }],
            plan: false,
            tier: None,
        },
        "Ship the diff viewer",
        COMPOSE_BODY,
    );
    ed.body.page(2);
    ed.body.end();
    app.mode = Mode::Editor(ed);
    golden("editor_compose_120x30", &render(&app, 120, 30));
}

/// T-1151 (author: "the big block on the left side, remove it"): the big
/// composer and the description dialog draw no stripe at all — between the
/// frame's left edge and the words, only the dialog's own surface. The
/// picked tags stay on the context row's chips.
#[test]
fn the_dialogs_draw_no_block_on_the_left() {
    let check = |app: &App, title: &str| {
        let lines = render(app, 120, 30);
        // The dialog's frame first: the card beside it can hold the title too.
        let (top, edge) = lines
            .iter()
            .enumerate()
            .find_map(|(y, l)| l.chars().position(|c| c == '╭').map(|x| (y, x)))
            .expect("frame");
        let (y, x) = (top..lines.len())
            .find_map(|y| {
                let inside: String = lines[y].chars().skip(edge).collect();
                inside.find(title).map(|i| (y, edge + inside[..i].chars().count()))
            })
            .expect("title");
        let (edge, x) = (edge as u16, x as u16);
        let buf = cells(app, 120, 30);
        let surface = buf[(x, y as u16)].bg;
        for r in y as u16..y as u16 + 6 {
            for c in edge + 1..x {
                let cell = &buf[(c, r)];
                assert!(
                    cell.symbol() == " " && cell.bg == surface,
                    "{title}: cell ({c},{r}) is {:?} on {:?}, not the surface",
                    cell.symbol(),
                    cell.bg
                );
            }
        }
        lines
    };
    let mut app = app_graphite(fixture_tagged());
    let bug = mesimon_core::board::TagRef { name: "BUG".into(), group: 1 };
    app.mode = Mode::Editor(editor_on(
        crate::app::EditorPurpose::Compose {
            workspace: None,
            tags: vec![bug],
            plan: false,
            tier: None,
        },
        "Ship the diff viewer",
        COMPOSE_BODY,
    ));
    let lines = check(&app, "Ship the diff viewer");
    assert!(lines.iter().any(|l| l.contains(" BUG ")), "the chips stay: {lines:?}");

    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 1; // T-3 wears BUG + STAGING
    app.mode = Mode::Editor(editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: None },
        "Fix OSC-11 detection",
        COMPOSE_BODY,
    ));
    check(&app, "Fix OSC-11 detection");
}

#[test]
fn the_composer_dialog_grows_out_of_its_card() {
    // The one-line composer, in the first column: the board records where
    // its phantom card landed.
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    let mut buffer = crate::text::EditBuffer::new(mesimon_core::board::TITLE_MAX_BYTES);
    for c in "Ship the diff viewer".chars() {
        buffer.insert(c);
    }
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Create {
            workspace: None,
            tags: Vec::new(),
            description: None,
            images: Vec::new(),
            plan: false,
            tier: None,
        },
        buffer,
    };
    let before = render(&app, 120, 30);
    let card_row = before
        .iter()
        .position(|l| l.contains("Ship the diff viewer"))
        .expect("the phantom card is on the board");
    let card = app.cursor_card.get().expect("the draw records the phantom card");
    assert_eq!(card.y as usize, card_row);
    assert_eq!(card.x, crate::layout::LPAD, "the first column's bar cell");
    assert_eq!(card.height, 3, "title row + workspace selector + tier selector");
    assert!(card.width < 60, "one column, not the board: {card:?}");

    // Tab grows it: the editor carries the card's rectangle as its origin.
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).expect("tab");
    let Mode::Editor(ed) = &app.mode else { panic!("tab opens the editor") };
    assert_eq!(ed.grow.map(|(r, _)| r), Some(card));
    assert!(app.animating(), "the frame after Tab is in motion");
    // Pin frame zero: date the grow a second into the future, so `elapsed`
    // saturates at zero however long a loaded machine takes to get to the
    // render below. Without this the test raced the 180 ms animation and
    // lost under a parallel `cargo test` (another session's build stalling
    // this process for tens of ms was enough for the dialog to have grown
    // past the card and put its frame on).
    if let Mode::Editor(ed) = &mut app.mode {
        ed.grow = Some((card, std::time::Instant::now() + std::time::Duration::from_secs(1)));
    }

    // Frame zero: the dialog IS the card's rectangle — the title sits in the
    // card's cells, the meta row under it where the card's was, and the rest
    // of the board is still on screen around it.
    let first = render(&app, 120, 30);
    // The left pad, the board's one-cell bar (no ticket wears two tags) and
    // the bar's pad.
    assert!(first[card_row].starts_with("   Ship the diff viewer"), "{:?}", first[card_row]);
    assert!(first[card_row + 1].starts_with("   NEW TICKET"), "{:?}", first[card_row + 1]);
    assert!(
        first.iter().any(|l| l.contains("Fix OSC-11")),
        "the other columns show through while the dialog is small"
    );
    assert!(!first.iter().any(|l| l.contains("describe it")), "no body at the card's size");

    // Settled: the dialog covers the two middle columns whole, two rows
    // under the column headers — the title on its first row, the column
    // named on its second, the body hint under them — and the outer columns
    // show their cards complete on both sides of it.
    if let Mode::Editor(ed) = &mut app.mode {
        ed.grow = Some((card, std::time::Instant::now() - crate::app::GROW));
    }
    assert!(!app.animating());
    let after = render(&app, 120, 30);
    assert!(after[2].contains("TODO") && after[2].contains("IN PROGRESS"), "{:?}", after[2]);
    let title_at =
        after[4].find("Ship the diff viewer").expect("the title on the dialog's first row");
    let dialog_x = after[4][..title_at].chars().count() - crate::tags::BAR - 1;
    assert_eq!(dialog_x, 31, "the stripe, a pad, then the title: {:?}", after[4]);
    // The frame's top edge names the dialog on the breathing row over the
    // cards; the context row under the title starts at the column.
    assert!(after[3].contains("NEW TICKET"), "{:?}", after[3]);
    assert!(after[5].contains("TODO ∙ ⎇"), "{:?}", after[5]);
    assert!(after[7].contains("describe it"), "{:?}", after[7]);
    for covered in ["Fix OSC-11 detection", "Grapheme truncation"] {
        assert!(!after.iter().any(|l| l.contains(covered)), "{covered} is under the dialog");
    }
    assert!(
        after[4].starts_with("   Decay treatments       >1y")
            && after[4].contains("z Painted accent bar  >1y"),
        "whole cards on both sides, never a sliver: {:?}",
        after[4]
    );
    // The dialog's keys are in its own bottom edge; the footer under it
    // says only which mode is on (`?` is text in the editor, so no tail).
    assert!(after.iter().any(|l| l.contains("esc close")), "the frame names the editor's keys");
    assert_eq!(after[29].trim(), "NEW", "the footer under a dialog is its chip: {:?}", after[29]);
}

/// T-420: the ask room grown from a field at `accept plan` says so in its
/// empty body, not `ask agent` — the send there accepts the plan first.
#[test]
fn the_ask_room_at_accept_plan_says_what_the_send_does() {
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    let room = |accept_plan: bool| {
        editor_on(
            crate::app::EditorPurpose::Ask {
                review: None,
                target: crate::app::AskTarget::Ticket(ulid_n(3)),
                queued: true,
                immediately: false,
                accept_plan,
                plan: false,
                tier: None,
            },
            "Fix OSC-11 detection",
            "",
        )
    };
    app.mode = Mode::Editor(room(true));
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("accept the plan")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("ask agent")), "{lines:?}");
    app.mode = Mode::Editor(room(false));
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("ask agent")), "{lines:?}");
}

#[test]
fn golden_editor_compose_tags_120() {
    let mut app = app_graphite(fixture_tagged());
    let ed = editor_on(
        crate::app::EditorPurpose::Compose {
            workspace: None,
            tags: Vec::new(),
            plan: false,
            tier: None,
        },
        "Ship the diff viewer",
        "why",
    );
    app.mode = Mode::Editor(ed);
    app.tag_armed = Some(crate::app::TagArm {
        ticket: None,
        row: 0,
        col: 0,
        naming: None,
        forget_armed: false,
    });
    golden("editor_compose_tags_120x30", &render(&app, 120, 30));
}

/// The note editor from the TICKET PAGE takes the screen; over the board
/// it is the dialog (`golden_editor_describe_120`).
#[test]
fn golden_editor_note_120() {
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let body: String =
        (1..=30).map(|i| format!("line {i} of the note")).collect::<Vec<_>>().join("\n");
    let mut ed = editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: Some(ulid_n(90)) },
        "Fix OSC-11 detection",
        &body,
    );
    ed.body.page(12);
    app.mode = Mode::Editor(ed);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("line 13 of the note")), "{lines:?}");
    golden("editor_note_120x30", &lines);
}

#[test]
fn golden_editor_note_100() {
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let long = "a line long enough to wrap within the editor while keeping the cursor visible, which is what the narrow golden is for, and then some more";
    let body = format!("{long}\nshort\n{long}");
    let mut ed = editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: None },
        "Fix OSC-11 detection",
        &body,
    );
    ed.body.end();
    app.mode = Mode::Editor(ed);
    golden("editor_note_100x24", &render(&app, 100, 24));
}

#[test]
fn golden_editor_wrapped_description_and_visual_navigation() {
    use crate::app::{EditorPurpose, Field};
    let mut app = app_graphite(fixture_tagged());
    app.cursor_col = 1;
    let body = "A description can be a long paragraph with several sentences. The editor wraps these words within the dialog and keeps the cursor on the same text when the terminal changes size.\n\n    Indentation and explicit line breaks stay in the saved note.\n你好 cafe\u{301} — Unicode text stays whole.";
    app.mode = Mode::Editor(editor_on(
        EditorPurpose::Compose { workspace: None, tags: Vec::new(), plan: false, tier: None },
        "Wrap description text",
        body,
    ));
    golden("editor_wrapped_compose_120x30", &render(&app, 120, 30));
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    let first = terminal.get_cursor_position().unwrap();
    app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    let second = terminal.get_cursor_position().unwrap();
    assert_eq!(second.x, first.x);
    assert_eq!(second.y, first.y + 1);
    // Up from a continuation stays in the body; only Up from its first
    // visual row returns a composer to its title.
    app.handle_key(KeyCode::Up, KeyModifiers::NONE).unwrap();
    let Mode::Editor(ed) = &app.mode else { panic!("editor") };
    assert_eq!(ed.focus, Field::Body);
    assert_eq!(ed.body.cursor(), 0);
    assert_eq!(ed.body.as_str(), body);
    app.handle_key(KeyCode::Up, KeyModifiers::NONE).unwrap();
    let Mode::Editor(ed) = &app.mode else { panic!("editor") };
    assert_eq!(ed.focus, Field::Title);

    app.mode = Mode::Editor(editor_on(
        EditorPurpose::Note { ticket: ulid_n(3), note: None },
        "Wrap description text",
        body,
    ));
    golden("editor_wrapped_description_120x30", &render(&app, 120, 30));

    app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.mode = Mode::Editor(editor_on(
        EditorPurpose::Note { ticket: ulid_n(3), note: None },
        "Wrap description text",
        body,
    ));
    golden("editor_wrapped_note_100x24", &render(&app, 100, 24));
    app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    let Mode::Editor(ed) = &app.mode else { panic!("editor") };
    assert!(ed.body.cursor() > 0);
    assert_eq!(ed.body.cursor_line(), 0);
    assert_eq!(ed.body.as_str(), body);
}

/// A note edited this moment reads `edited by you just now`: the context
/// row goes through `age_ago`, never the slot's `now` with "ago" after it
/// (`edited by you now ago`, T-684; T-327 fixed the same reading on the
/// ticket page).
#[test]
fn editor_note_just_edited_reads_just_now() {
    let mut b = fixture(false);
    let mut meta = note_meta(90, "What changed", "local");
    meta.edited_at = format!("@{}", mesimon_core::clock::now_ms() / 1000);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(meta);
    }
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.mode = Mode::Editor(editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: Some(ulid_n(90)) },
        "Fix OSC-11 detection",
        COMPOSE_BODY,
    ));
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("edited by you just now")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("now ago")), "{lines:?}");
}

/// `Tab` on a card: the description in the composer's dialog over the
/// board, the stripe plain (T-1151: the card beside it wears the tags), the context row naming
/// the note and the ticket's workspace.
#[test]
fn golden_editor_describe_120() {
    let mut b = fixture_tagged();
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "What changed", "local"));
        t.workspace = Some(mesimon_core::board::WorkspaceStrategy::Worktree);
    }
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    let mut ed = editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: Some(ulid_n(90)) },
        "Fix OSC-11 detection",
        COMPOSE_BODY,
    );
    ed.body.end();
    app.mode = Mode::Editor(ed);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("DESCRIPTION")), "the frame names it: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("⎇ worktree ∙ edited by")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("Decay treatments")), "the board shows through");
    golden("editor_describe_120x30", &lines);
}

/// T-440: on a ticket with three notes the dialog counts where it stands
/// — `NOTE ∙ 2 of 3` in the frame's top edge. Since T-1139 the editor walks no
/// notes (the reader does), so its bottom edge offers no `tab`. Dirty, the
/// context row says ` ∙ unsaved` in the dim register.
#[test]
fn golden_editor_note_ring_120() {
    let mut b = fixture_tagged();
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "What changed", "local"));
        t.notes.push(note_meta(91, "Repro steps", "local"));
        t.notes.push(note_meta(92, "Follow-up", "local"));
    }
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    let ed = editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: Some(ulid_n(91)) },
        "Fix OSC-11 detection",
        SECOND_NOTE,
    );
    app.mode = Mode::Editor(ed.clone());
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("NOTE ∙ 2 of 3")), "the frame counts: {lines:?}");
    assert!(!lines.iter().any(|l| l.contains("next note")), "the editor walks none: {lines:?}");
    assert!(!lines.iter().any(|l| l.contains("unsaved")), "clean says nothing: {lines:?}");
    golden("editor_note_ring_120x30", &lines);

    let ink = match app.theme.selected_bg {
        Some(_) => app.theme.sel,
        None => app.theme.rest,
    };
    let mut dirty = ed;
    dirty.body.insert('x');
    app.mode = Mode::Editor(dirty);
    let lines = render(&app, 120, 30);
    let (x, y) = spot_of(&lines, "∙ unsaved");
    assert_eq!(cells(&app, 120, 30)[(x + 2, y)].fg, ink.dim2, "the word is quiet");
}

/// The note reader (T-1139): `tab` on a card with a description draws the
/// note as markdown in the editor's dialog — no cursor, no markers — and
/// the edge offers Enter. Unwrapped (`w`), a long line runs past the
/// window and `hl` scroll it; a note longer than the window ends in `~`.
#[test]
fn golden_editor_reader_120() {
    let mut b = fixture_tagged();
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "What changed", "local"));
        t.notes.push(note_meta(91, "Repro steps", "local"));
    }
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    let mut ed = editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: Some(ulid_n(90)) },
        "Fix OSC-11 detection",
        READER_NOTE,
    );
    ed.reader = Some(crate::app::Reader::default());
    ed.reading = true;
    app.mode = Mode::Editor(ed.clone());
    // The note is measured before the edge is drawn: the first frame
    // offers the scroll it has.
    let (lines, next) = crate::frame_clock::collect(|| render(&app, 120, 30));
    assert_eq!(next, Some(std::time::Duration::ZERO), "settle the board footer");
    assert!(app.ctx().reader_scrolls, "the note is longer than the window");
    assert!(!app.ctx().reader_sideways, "wrapped, nothing runs past it");
    assert!(lines.iter().any(|l| l.contains("jk scroll")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("⎇")), "the card wears the workspace: {lines:?}");
    assert!(
        lines.iter().take(8).any(|l| l.contains("Fix OSC-11")),
        "the card stays in sight above it: {lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains('┴')), "the notch points at the card: {lines:?}");
    // The footer was drawn before the note was measured; it says the
    // same keys from the next frame on.
    let (lines, next) = crate::frame_clock::collect(|| render(&app, 120, 30));
    assert_ne!(next, Some(std::time::Duration::ZERO), "the scroll hints have settled");
    assert!(lines.iter().any(|l| l.contains("DESCRIPTION ∙ 1 of 2")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("enter edit")), "the edge offers it: {lines:?}");
    assert!(!lines.iter().any(|l| l.contains("## What")), "markdown is drawn: {lines:?}");
    assert!(!lines.iter().any(|l| l.contains("**once**")), "{lines:?}");
    golden("editor_reader_120x30", &lines);

    // Unwrapped and scrolled two steps sideways, then down past the top.
    app.reader_unwrapped = true;
    let _ = render(&app, 120, 30);
    if let Mode::Editor(ed) = &app.mode {
        let r = ed.reader.as_ref().expect("a reader");
        assert!(r.max_x.get() > 0, "a line runs past the window");
        assert!(app.ctx().reader_sideways);
        r.sideways(1);
        r.sideways(1);
        r.pager.scroll(2);
    }
    let lines = render(&app, 120, 30);
    golden("editor_reader_unwrapped_120x30", &lines);

    // Wrapped again, the link picked by `^n`: drawn inverted, the rest
    // receded, and the footer is the pick's.
    app.reader_unwrapped = false;
    if let Mode::Editor(ed) = &mut app.mode {
        let r = ed.reader.as_mut().expect("a reader");
        r.link = Some(0);
        r.reveal.set(true);
    }
    let lines = render(&app, 120, 30);
    assert!(app.ctx().link_picked);
    let foot = lines.last().expect("a footer");
    assert!(foot.contains("LINK") && foot.contains("enter open"), "{lines:?}");
    golden("editor_reader_link_120x30", &lines);
}

const READER_NOTE: &str = "## What changed\n\nThe OSC-11 query now runs **once**, before raw \
mode, and the answer is cached for the session; a terminal that never answers costs one timeout, \
never one per frame. The run: https://ci.test/run/42\n\n- `detect.rs` asks the terminal, then hands the flavor to `Theme::new`\n\
- the goldens moved with it\n\n```\ncargo test -p mesimon-tui\n```\n\n> Still open: the \
`--color=never` path is untested.\n\n1. one\n2. two\n3. three\n4. four\n5. five\n6. six\n\
7. seven\n8. eight\n9. nine";

/// T-1211. Words that begin with `!` are a shell line the agent's box runs,
/// and the ask field draws them as its shell prompt: the `!` takes the
/// caret's place in the `err` red, bold, the words after it, the delivery
/// row says `shell command`, the footer `SHELL` and `enter run`. On the
/// board's card, on the ticket page over the pane's own mark, and in the
/// grown editor; words without one draw as before.
#[test]
fn golden_shell_line_in_the_ask_field_120() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let find = find_words;
    let bold = |c: &ratatui::buffer::Cell| c.modifier.contains(ratatui::style::Modifier::BOLD);

    // The board: the field under T-3's card.
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    ask_field(&mut app, "!git status", false);
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let (x, y) = find(&buf, "! git status").unwrap_or_else(|| panic!("{lines:#?}"));
    assert_eq!(buf[(x, y)].fg, theme.err, "the `!` in red");
    assert!(bold(&buf[(x, y)]), "and bold");
    assert_ne!(buf[(x + 2, y)].fg, theme.err, "the words in their own ink");
    assert!(!lines[y as usize].contains('›'), "no caret beside it: {:?}", lines[y as usize]);
    // A card is narrow: the words whole, the key let go.
    assert_eq!(lines[y as usize + 1].trim(), "now ∙ shell command", "{lines:#?}");
    let foot = lines.last().expect("footer");
    assert!(foot.contains("SHELL") && foot.contains("enter run"), "{foot:?}");
    golden("board_ask_shell_120x30", &lines);
    // A lone `!`: what goes after it, the cursor past the `!`.
    ask_field(&mut app, "!", false);
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    let (x, y) = find(terminal.backend().buffer(), "! shell command").expect("the placeholder");
    assert_eq!(terminal.backend().cursor_position(), (x + 2, y).into(), "on the placeholder");
    // The cursor before the `!` stands on it.
    if let Mode::Input { buffer, .. } = &mut app.mode {
        buffer.home();
    }
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    assert_eq!(terminal.backend().cursor_position(), (x, y).into(), "on the `!`");
    // Words without one: the caret, `ASK`, `enter send`.
    ask_field(&mut app, "git status!", false);
    let plain = render(&app, 120, 30);
    assert!(plain.iter().any(|l| l.contains("› git status!")), "{plain:#?}");
    assert!(!plain.iter().any(|l| l.contains("shell")), "{plain:#?}");
    let foot = plain.last().expect("footer");
    assert!(foot.contains("ASK") && foot.contains("enter send"), "{foot:?}");

    // The ticket page: the `!` over the pane's own mark.
    let (mut page, path) = app_live("tlive-shell", false);
    ask_field(&mut page, "!git status", false);
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| super::draw(f, &page)).unwrap();
    let buf = terminal.backend().buffer();
    let rows = lines_of(buf);
    let y = rows.iter().position(|l| l.starts_with(" !  git status")).expect("over the mark");
    let y16 = y as u16;
    assert_eq!(buf[(1, y16)].fg, theme.err, "the `!` in red");
    assert!(bold(&buf[(1, y16)]), "and bold");
    assert_eq!(terminal.backend().cursor_position(), (14u16, y16).into(), "after the words");
    assert!(rows[y + 1].starts_with(" ── now ∙ shell command  shift+tab ───"), "{rows:#?}");
    let foot = rows.last().expect("footer");
    assert!(foot.contains("SHELL") && foot.contains("enter run"), "{foot:?}");
    golden("ticket_live_ask_shell_120x30", &rows);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));

    // The grown editor (Tab): its heading and footer say so.
    let ed = editor_on(
        crate::app::EditorPurpose::Ask {
            review: None,
            target: crate::app::AskTarget::Ticket(ulid_n(3)),
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        "Fix OSC-11 detection",
        "!git status",
    );
    app.mode = Mode::Editor(ed);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("SHELL COMMAND")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("T-3 ∙ now ∙ shell command")), "{lines:#?}");
    let foot = lines.last().expect("footer");
    assert!(foot.contains("SHELL") && foot.contains("^s run"), "{foot:?}");
}

/// The ask room (T-380): the one-line field's prompt in the composer's
/// dialog. The frame names who the words reach, the title row is the
/// ticket (read-only), the context row is the field's delivery row, and the
/// footer is the field's — `ASK`, `^s send`.
#[test]
fn golden_editor_ask_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let mut ed = editor_on(
        crate::app::EditorPurpose::Ask {
            review: None,
            target: crate::app::AskTarget::Ticket(ulid_n(3)),
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        "Fix OSC-11 detection",
        "rebase onto main\n\nthen run the suite and report the first failure, nothing else",
    );
    ed.body.page(4);
    ed.body.end();
    app.mode = Mode::Editor(ed);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("ASK AGENT")), "the frame names it: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("Fix OSC-11 detection")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("T-3 ∙ now")), "the delivery row: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("rebase onto main")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("report the first failure")), "{lines:?}");
    assert!(lines.last().is_some_and(|l| l.contains("ASK")), "{:?}", lines.last());
    assert!(lines.last().is_some_and(|l| l.contains("^s send")), "{:?}", lines.last());
    assert!(!lines.last().is_some_and(|l| l.contains("^S")), "no second send: {:?}", lines.last());
    golden("editor_ask_120x30", &lines);
}

/// A column's ask in the room: the header's name is the title, the context
/// row counts the seats the words reach, and `queued` is the toggle's
/// setting — `^s queue`.
#[test]
fn golden_editor_ask_column_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.cursor_col = 1;
    app.cursor_row = None;
    let mut ed = editor_on(
        crate::app::EditorPurpose::Ask {
            review: None,
            target: crate::app::AskTarget::Column("in progress".into(), Default::default()),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        "IN PROGRESS",
        "commit what you have",
    );
    ed.body.end();
    app.mode = Mode::Editor(ed);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("ASK EVERY AGENT")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("2 agents ∙ queued  shift+tab")), "{lines:?}");
    assert!(lines.last().is_some_and(|l| l.contains("^s queue")), "{:?}", lines.last());
    golden("editor_ask_column_120x30", &lines);
}

/// `Tab` on a card grows the ticket's description out of that card, the
/// composer's own motion on a ticket that exists; a card with no
/// description gets the fresh note that becomes it.
#[test]
fn the_description_dialog_grows_out_of_the_card() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    let before = render(&app, 120, 30);
    let card_row =
        before.iter().position(|l| l.contains("Decay treatments")).expect("T-1 is on the board");
    let card = app.cursor_card.get().expect("the draw records the cursor card");
    assert_eq!(card.y as usize, card_row);
    assert_eq!(card.x, crate::layout::LPAD, "the first column's bar cell");
    assert!(card.width < 60, "one column, not the board: {card:?}");

    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).expect("tab");
    let Mode::Editor(ed) = &app.mode else { panic!("tab opens the editor: {:?}", app.mode) };
    assert!(matches!(ed.purpose, crate::app::EditorPurpose::Note { note: None, .. }));
    assert_eq!(ed.grow.map(|(r, _)| r), Some(card));
    assert!(app.animating());
    // Pin frame zero (see `the_composer_dialog_grows_out_of_its_card`).
    if let Mode::Editor(ed) = &mut app.mode {
        ed.grow = Some((card, std::time::Instant::now() + std::time::Duration::from_secs(1)));
    }

    // Frame zero is the card: the title in the card's cells, and with no
    // frame edge to carry it the context row says what the text is.
    let first = render(&app, 120, 30);
    assert!(first[card_row].starts_with("   Decay treatments"), "{:?}", first[card_row]);
    assert!(first.iter().any(|l| l.contains("Fix OSC-11")), "the board shows through");

    // Settled: the dialog over the middle columns, its frame's top edge
    // naming the note, the ticket's workspace on the context row, and the
    // body asking to be written.
    if let Mode::Editor(ed) = &mut app.mode {
        ed.grow = Some((card, std::time::Instant::now() - crate::app::GROW));
    }
    let after = render(&app, 120, 30);
    assert!(after[2].contains("TODO") && after[2].contains("IN PROGRESS"), "{:?}", after[2]);
    assert!(after[3].contains("NEW DESCRIPTION"), "{:?}", after[3]);
    assert!(after[4].contains("Decay treatments"), "{:?}", after[4]);
    assert!(after[5].contains("⎇ shared"), "{:?}", after[5]);
    assert!(after[7].contains("describe it"), "{:?}", after[7]);
    assert!(after.iter().any(|l| l.contains("Keymap validator")), "the first column is whole");
    assert!(!after.iter().any(|l| l.contains("tab needs you")), "the attention walk is gone");
}

/// The rail of a ticket with no session of its own (T-300): one row, the
/// offer, with the cursor on it — ahead of the note, which is the point. The
/// two spawn hints that used to sit under an empty rail (`c start claude ∙
/// s shell`) are gone: the row is the offer and `enter` is the press.
#[test]
fn golden_ticket_new_claude_120() {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(1)) {
        t.notes.push(note_meta(90, "What changed", "local"));
    }
    let mut app = app_graphite(b);
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(RICH_REPLY)));
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("+ agent session")), "the offer: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("enter start agent")), "and the press: {lines:?}");
    assert!(!lines.iter().any(|l| l.contains("s shell")), "the gated key is silent: {lines:?}");
    golden("ticket_new_claude_120x30", &lines);
    // The zone the row sits beside is no longer blank (T-308): the press in
    // the keymap's own words beside what becomes of the box's words (T-1156),
    // what the session would be, and the box at the zone's foot, closed:
    // its top rule alone over the rows it opens into, no title in it
    // (T-1176), as an agent's closed box has none.
    assert!(lines.iter().any(|l| l.contains("no agent yet")), "the seat: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("starts in the checkout")), "where: {lines:?}");
    assert!(
        lines.iter().any(|l| l.contains("enter start agent  ∙ the title waits in its box, unsent")),
        "the contract this road keeps: {lines:?}"
    );
    assert!(lines[26].trim_start().starts_with("---"), "the box's rule: {lines:?}");
    assert!(
        lines[27..29].iter().all(|l| l.chars().take(80).all(|c| c == ' ')),
        "nothing under: {lines:?}"
    );
    assert_eq!(lines.iter().filter(|l| l.contains("Decay treatments")).count(), 1, "{lines:?}");
}

/// The same zone on a ticket whose column narrows what its claude gets
/// (T-117 x T-308): the clauses are read off the column live, so what the
/// board grants is what the preview says. A column that changes nothing says
/// nothing — the plain case is `golden_ticket_new_claude_120`.
#[test]
fn golden_ticket_new_claude_worktree_120() {
    let mut b = fixture(false);
    if let Some(c) = b.columns.iter_mut().find(|c| c.name == "todo") {
        c.settings.claude_mode = mesimon_core::board::ClaudeMode::Plan;
        c.settings.agent_tools = mesimon_core::board::AgentTools::Read;
    }
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(2)) {
        t.workspace = Some(mesimon_core::board::WorkspaceStrategy::Worktree);
    }
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(2), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("starts in a worktree of its own ∙ plan mode ∙ read tools")),
        "the column's own grant: {lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.contains("already writing")),
        "a worktree ticket shares no checkout: {lines:?}"
    );
    golden("ticket_new_claude_worktree_120x30", &lines);
}

/// The other blank the zone had (T-308): a session selected with nothing to
/// read. A claude that has not been prompted yet wears the seat's own mark —
/// the conversation has not started, which is the same thing the offer row
/// said one press ago — and the words say what is in its box and whose Enter
/// it waits on.
#[test]
fn golden_ticket_starting_120() {
    let mut b = fixture(false);
    b.sessions.retain(|s| s.ticket != ulid_n(1));
    let mut s = session(
        11,
        ulid_n(1),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: mesimon_core::board::StopReason::Unknown },
    );
    // The launching window: the daemon has typed the title and still owes the
    // Enter (`pending_submit`, T-224's retry clock).
    s.pending_submit = true;
    b.sessions.push(s);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(app.mascot.borrow().is_some(), "the shin: {lines:?}");
    // The launch list (T-1156): the agent starting, and the words mesimon
    // still owes it.
    assert!(lines.iter().any(|l| l.contains("starting the agent")), "the launch: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("starting claude")), "its step: {lines:?}");
    assert!(
        lines.iter().any(|l| l.contains("your words go when it is ready")),
        "whose Enter it waits on: {lines:?}"
    );
    golden("ticket_starting_120x30", &lines);
}

/// Why there is nothing to read, per state — read as words, without a frame.
/// The rail's own vocabulary is reused wherever nothing better is true: this
/// zone may not invent a second name for a state the card already names.
#[test]
fn the_quiet_zone_says_why_there_are_no_words() {
    use mesimon_core::board::{ExitReason, Reason, StopReason};
    let claude = |state| session_record(11, ulid_n(1), SessionKind::Claude, state);
    let words = |s: &SessionRecord| super::ticket::quiet_words(s);

    // Before the first turn: the box, and whose Enter it waits on.
    let mut fresh = claude(SessionState::Idle { stop_reason: StopReason::Unknown });
    assert_eq!(words(&fresh).0, "waiting for you");
    assert_eq!(words(&fresh).1, vec!["the ticket title is in its box, unsent".to_string()]);
    fresh.pending_submit = true;
    assert_eq!(words(&fresh).0, "starting up");
    assert!(words(&fresh).1[0].contains("mesimon presses enter"));

    // A finished turn with no readable words is NOT a fresh box: it keeps the
    // rail's word and says what is missing instead.
    let done = claude(SessionState::Idle { stop_reason: StopReason::EndTurn });
    assert_eq!(words(&done).0, "done");
    assert_eq!(words(&done).1, vec!["it left no transcript".to_string()]);

    // A turn in flight gives the row to the pulse.
    assert_eq!(words(&claude(SessionState::Running)).0, "");
    assert!(words(&claude(SessionState::Running)).1[0].starts_with("nothing said yet"));

    // Needs-you: the question itself, which the 26-cell rail row cannot hold.
    let mut asked = claude(SessionState::RequiresAction { reason: Reason::Permission });
    asked.detail = Some("Bash(rm -rf node_modules)".into());
    assert_eq!(words(&asked).0, "Bash(rm -rf node_modules)");

    // A sleeper with no conversation: waking it starts a fresh one, which is
    // worth knowing BEFORE the press.
    let asleep = claude(SessionState::Sleeping);
    assert!(words(&asleep).1[0].contains("waking it starts a fresh one"));
    let mut slept = claude(SessionState::Sleeping);
    slept.transcript_path = Some("/t.jsonl".into());
    assert_eq!(words(&slept).1, vec!["nothing to read in its transcript".to_string()]);

    // A shell keeps no transcript, so "nothing to read" is never news about
    // one: what it means is the pane has not been captured yet.
    let shell = |state| session_record(12, ulid_n(1), SessionKind::Bash, state);
    assert_eq!(words(&shell(SessionState::Running)).0, "reading its pane");
    assert!(words(&shell(SessionState::Sleeping)).1[0].contains("the pane was the record"));

    // And the corpse the rail already offers to resume.
    let dead = claude(SessionState::Exited { reason: ExitReason::UserQuit });
    assert_eq!(words(&dead).0, "exited");
}

/// The empty seat's creature is the rail's egg (T-1156, T-1252), never the
/// zone's: the zone keeps its words at any height, and the egg stands at
/// the rail's foot while the page has the rows for it.
#[test]
fn the_empty_seat_keeps_its_words_and_the_rail_its_egg() {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(1)) {
        t.notes.push(note_meta(90, "What changed", "local"));
    }
    let mut app = app_graphite(b);
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(RICH_REPLY)));
    // A ticket with no description leaves the rail its foot.
    app.screen = Screen::Ticket { ticket: ulid_n(2), rail_idx: 0 };
    let tall = render(&app, 120, 30);
    let drawn = app.mascot.borrow().clone().expect("the egg fits at 30");
    assert!(drawn.rect.x > 120 - super::ticket::RAIL_W, "on the rail: {:?}", drawn.rect);
    assert!(tall.iter().any(|l| l.contains("no agent yet")), "the zone's words: {tall:?}");
    // The description's rows come off the page's height; the rail keeps
    // every row it lists and drops the egg before one of them.
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    // A description takes the rows off the top of the zone, which is the
    // ordinary way it runs out.
    let short = render(&app, 120, 20);
    assert!(short.iter().any(|l| l.contains("enter start agent")), "the press stays: {short:?}");
    assert!(
        short.iter().any(|l| l.contains("starts in the checkout")),
        "and so do the words: {short:?}"
    );
}

/// The shin (T-451): drawn exactly where the draw records it, moving on its
/// own clock, standing over every agent state and no shell, beside a reply
/// on a wide zone only, and never on the board.
#[test]
fn the_shin_acts_out_every_agent_state() {
    let mut app = app_graphite(fixture(false));
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let buf = cells(&app, 120, 30);
    let drawn = app.mascot.borrow().clone().expect("the empty seat has the rail's egg");
    let mut blocks = 0;
    for y in drawn.rect.y..drawn.rect.bottom() {
        for x in drawn.rect.x..drawn.rect.right() {
            let want = drawn.glyph(x, y).expect("inside the stage");
            if matches!(want, '▀' | '▄' | '█') {
                assert_eq!(buf[(x, y)].symbol(), want.to_string(), "at {x},{y}");
                blocks += 1;
            }
        }
    }
    assert!(blocks > 20, "the egg is a picture, {blocks} cells");
    // Frame 0 is what a first draw shows; its own clock moves it on.
    assert_eq!(buf, cells(&app, 120, 30), "a redraw inside a frame is the same frame");
    let at = |ms: u64| {
        let (key, _) = app.creature_clock.get().expect("the shin keeps its clock");
        app.creature_clock
            .set(Some((key, std::time::Instant::now() - std::time::Duration::from_millis(ms))));
        cells(&app, 120, 30)
    };
    // The egg waits, still (T-1252): the press is what hatches it.
    assert_eq!(buf, at(2850), "the egg stands still");

    app.theme = Theme::new(Flavor::Graphite, Profile::Mono);
    let lines = render(&app, 120, 30);
    assert!(app.mascot.borrow().is_none());
    assert!(!lines.iter().any(|row| row.contains('█') || row.contains('▄')));
    assert!(lines.iter().any(|l| l.contains("no agent yet")), "mono keeps the words");

    app.theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let states = [
        SessionState::Spawning,
        SessionState::Idle { stop_reason: StopReason::Unknown },
        SessionState::Running,
        SessionState::RequiresAction { reason: Reason::Permission },
        SessionState::Idle { stop_reason: StopReason::EndTurn },
        SessionState::Sleeping,
        SessionState::Throttled,
        SessionState::Exited { reason: ExitReason::Crashed },
        SessionState::Exited { reason: ExitReason::Killed },
        SessionState::Unknown { reason: mesimon_core::board::UnknownReason::NoSignal },
    ];
    for state in states {
        app.board_mut().sessions.retain(|s| s.ticket != ulid_n(1));
        app.board_mut().sessions.push(session(11, ulid_n(1), SessionKind::Claude, state.clone()));
        let _ = cells(&app, 120, 30);
        assert!(app.mascot.borrow().is_some(), "{state:?}");
    }
    app.board_mut().sessions.retain(|s| s.ticket != ulid_n(1));
    app.board_mut().sessions.push(session(11, ulid_n(1), SessionKind::Bash, SessionState::Running));
    let _ = cells(&app, 120, 30);
    // A shell has no agent to be: the ticket still has none, so the rail's
    // egg waits for one (T-1252), never a shin acting the shell out.
    let drawn = app.mascot.borrow().clone().expect("the ticket's egg");
    assert!(drawn.rect.height <= 6, "the egg, not a shin at work: {:?}", drawn.rect);

    app.screen = Screen::Board;
    let _ = cells(&app, 120, 30);
    assert!(app.mascot.borrow().is_none(), "a previous preview never exempts the board");
}

/// Beside a reply the shin is the small companion in the zone's top-right
/// corner, and the reply wraps short of it; a narrow zone keeps its width.
#[test]
fn the_companion_stands_beside_a_reply_on_a_wide_zone() {
    let path = write_transcript("companion", &reply_record(RICH_REPLY));
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let buf = cells(&app, 120, 30);
    let drawn = app.mascot.borrow().clone().expect("a reply on a wide zone has its companion");
    // The small shin, its laptop beside it: a working session's companion.
    assert!(drawn.rect.height <= 7 && drawn.rect.width <= 26, "the small shin: {:?}", drawn.rect);
    for y in drawn.rect.y..drawn.rect.bottom() {
        for x in drawn.rect.x..drawn.rect.right() {
            let cell = buf[(x, y)].symbol().to_string();
            if drawn.glyph(x, y) == Some(' ') {
                assert_eq!(cell, " ", "the reply never runs under the companion at {x},{y}");
            }
        }
    }
    let _ = cells(&app, 80, 24);
    assert!(app.mascot.borrow().is_none(), "an 80-column page keeps the reply's width");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// EXACTLY one rail row wears the cursor surface, wherever `rail_idx` sits.
/// A phantom row makes that easy to break and the goldens cannot see it —
/// they are colourless — which is how T-300 shipped painting the offer and
/// the first note together, and then nothing at all one press down: the note
/// rows were offsetting by the SESSION count while `rail_rows` (and so
/// `rail_idx`) counted the offer between them. Walked over both shapes: a
/// ticket with no session, and one with two.
#[test]
fn exactly_one_rail_row_wears_the_cursor() {
    let sel_bg = {
        let t = Theme::new(Flavor::Graphite, Profile::TrueColor);
        t.selected_bg.expect("truecolor paints the cursor row")
    };
    // The rail's own cells, sampled at its right edge, which every selected
    // row pads out to. The left zone can elevate a code block on the same
    // ground, so the sample never leaves the rail; the ticket's own band
    // above the zones and the footer band below them are on that surface
    // too, so the window is the rail's list and nothing else.
    let lit = |app: &App| -> Vec<u16> {
        let buf = cells(app, 120, 30);
        let head = (0..30u16)
            .find(|y| {
                (0..120u16).map(|x| buf[(x, *y)].symbol()).collect::<String>().contains("SESSIONS")
            })
            .expect("the rail's heading");
        (head + 1..29u16).filter(|y| buf[(117u16, *y)].bg == sel_bg).collect()
    };
    let one_row = |app: &App, idx: usize, what: &str| {
        let rows = lit(app);
        assert_eq!(rows.len(), 1, "{what} at rail_idx {idx}: rows {rows:?}");
    };
    // No session: the offer is row 0 and the note is row 1.
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(1)) {
        t.notes.push(note_meta(90, "What changed", "local"));
        t.notes.push(note_meta(91, "Repro steps", "local"));
    }
    let mut app = app_graphite(b);
    for idx in 0..3 {
        app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: idx };
        one_row(&app, idx, "offer, then two notes");
    }
    // And the offer sits between the sessions and the notes, so a ticket
    // with sessions offsets by both.
    let mut b = fixture(false);
    b.sessions.retain(|s| s.ticket != ulid_n(3) || s.kind == SessionKind::Bash);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "What changed", "local"));
    }
    let mut app = app_graphite(b);
    assert!(app.new_agent_row(ulid_n(3)), "a shell does not fill the agent seat");
    for idx in 0..3 {
        app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: idx };
        one_row(&app, idx, "one shell, the offer, one note");
    }
}

#[test]
fn golden_ticket_description_120() {
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("What changed")), "the description block: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("NOTES")), "the rail's notes: {lines:?}");
    golden("ticket_description_120x30", &lines);
}

/// `tab` on the ticket page folds the description to its first row and
/// opens it again (T-1302), one choice for every ticket, its hint at the
/// end of the title row. The rows the band gives up go to the zones; on a
/// note row the band gives its rows up anyway (T-344), so the key and the
/// hint stand down there and the rail stays where it was. The hint ends
/// the description's first row, folded or whole.
#[test]
fn golden_ticket_description_folded_120() {
    let row_of = |lines: &[String], what: &str| {
        lines.iter().position(|l| l.contains(what)).unwrap_or_else(|| panic!("{what}: {lines:?}"))
    };
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let open = render(&app, 120, 30);
    let title = row_of(&open, "Fix OSC-11 detection");
    let first = row_of(&open, "What changed");
    assert!(!open[title].contains("tab"), "the title row holds no hint: {:?}", open[title]);
    assert!(open[first].ends_with("What changed ∙ tab hide"), "{:?}", open[first]);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).expect("tab");
    assert!(!app.prefs.page_description, "tab folds it");
    app.status.clear();
    let folded = render(&app, 120, 30);
    assert!(folded[first].ends_with("What changed~ ∙ tab show"), "{:?}", folded[first]);
    assert!(!folded.iter().any(|l| l.contains("OSC-11 query now runs")), "{folded:?}");
    assert!(row_of(&folded, "SESSIONS") < row_of(&open, "SESSIONS"), "the zones take the rows");
    golden("ticket_description_folded_120x30", &folded);
    // Another ticket's page opens folded too: the choice is the machine's.
    let mut other = app_noted();
    other.seed_pref(|p| p.page_description = false);
    other.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert_eq!(render(&other, 120, 30), folded);
    // On the description's own rail row the zone holds it whole: no hint,
    // no fold, and the rail does not move as the cursor walks in.
    let sessions = row_of(&folded, "SESSIONS");
    let note_row = (0..6)
        .find(|&i| {
            app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: i };
            render(&app, 120, 30).iter().any(|l| l.contains("DESCRIPTION"))
        })
        .expect("a rail row reads the description");
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: note_row };
    let reading = render(&app, 120, 30);
    assert_eq!(row_of(&reading, "SESSIONS"), sessions, "{reading:?}");
    assert!(!reading.iter().any(|l| l.contains("tab show")), "{reading:?}");
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).expect("tab");
    assert!(!app.prefs.page_description, "tab is inert where nothing folds");
    // Back on a session row it opens again.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    render(&app, 120, 30);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).expect("tab");
    assert!(app.prefs.page_description, "tab opens it");
    app.status.clear();
    assert_eq!(render(&app, 120, 30), open);
}

/// A first row too long to leave the hint room is cut to the `~`, and the
/// hint still ends it inside the band (T-1302).
#[test]
fn a_full_first_row_is_cut_for_the_hint() {
    let mut app = app_noted();
    let long = format!("{}\n\nsecond paragraph", "word ".repeat(60));
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(&long)));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    let first = lines.iter().find(|l| l.contains("tab hide")).expect("the hint");
    assert!(first.ends_with("~ ∙ tab hide"), "{first:?}");
    assert!(first.width() <= 120, "{first:?}");
}

/// A description of one row has nothing to fold (T-1302): no hint, and
/// `tab` changes nothing.
#[test]
fn a_one_row_description_neither_folds_nor_hints() {
    let mut app = app_noted();
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize("One line is the whole brief.")));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("One line is the whole brief.")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("tab hide")), "{lines:?}");
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).expect("tab");
    assert!(app.prefs.page_description, "nothing to fold");
}

/// A description that is a table (T-487): set in columns on the band — its
/// pipes and delimiter row gone, the header in weight, a cell's code on the
/// page ground — and, read whole in the narrower zone, its widest column
/// wrapping with air between the rows.
const TABLE_NOTE: &str = "Tables render in columns now.\n\n\
    | file | lines | why |\n|:--|--:|:--|\n\
    | `rich.rs` | **212** | a delimiter row under a pipe row makes a table, and each cell reads inline |\n\
    | `ticket.rs` | 0 | the band already calls `render_on` |\n\
    | `tests.rs` | 31 | this one |";

fn app_tabled(rail_idx: usize) -> App {
    let mut app = app_noted();
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(TABLE_NOTE)));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx };
    app
}

#[test]
fn golden_ticket_description_table_120() {
    let lines = render(&app_tabled(0), 120, 30);
    assert!(lines.iter().any(|l| l.contains("file")), "the table's header: {lines:?}");
    assert!(!lines.iter().any(|l| l.contains("|:--")), "the delimiter row is markup: {lines:?}");
    golden("ticket_description_table_120x30", &lines);
    let lines = render(&app_tabled(2), 120, 30);
    assert!(lines.iter().any(|l| l.contains("DESCRIPTION")), "the zone reads it whole: {lines:?}");
    golden("ticket_description_table_selected_120x30", &lines);
}

/// The state row says `description unread` exactly while there is something
/// to have read, a claude that has had a turn, and no record of it reading
/// (T-224). Reading it — `get_ticket`, or the composed spawn's paste — takes
/// the clause off; a claude still launching has not skipped anything yet; a
/// ticket with no description has nothing to skip.
#[test]
fn test_description_unread_follows_the_record() {
    let row = |app: &App| {
        render(app, 120, 30)
            .into_iter()
            .find(|l| l.contains("IN PROGRESS for"))
            .expect("the state row")
    };
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(row(&app).contains("description unread"), "{}", row(&app));

    // The record says it read the ticket.
    let mut read = app_noted();
    read.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    for s in read.board_mut().sessions.iter_mut().filter(|s| s.ticket == ulid_n(3)) {
        s.ticket_read = true;
    }
    assert!(!row(&read).contains("unread"), "{}", row(&read));

    // Not yet prompted: nothing has been skipped.
    let mut launching = app_noted();
    launching.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    for s in launching.board_mut().sessions.iter_mut().filter(|s| s.ticket == ulid_n(3)) {
        s.state = SessionState::Spawning;
    }
    assert!(!row(&launching).contains("unread"), "{}", row(&launching));

    // No description: nothing to read.
    let mut bare = app_graphite(fixture(false));
    bare.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(!row(&bare).contains("unread"), "{}", row(&bare));
}

#[test]
fn golden_ticket_note_selected_120() {
    let mut app = app_noted();
    // Sessions 31 and 32 first, then the two notes: the second note.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 3 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("open the board")), "the note in the zone: {lines:?}");
    golden("ticket_note_selected_120x30", &lines);
}

/// The ask field for T-3 with `text` typed, as the board's prompt golden
/// opens it: the page's ticket is the target whatever rail row is under
/// the cursor.
fn ticket_prompting(rail_idx: usize, text: &str) -> App {
    let mut app = app_noted();
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx };
    ask_field(&mut app, text, false);
    app
}

/// The board's ask field on the ticket page (T-476): the same rows the card
/// draws — the prompt row and its delivery row — hanging under the content
/// the zone is reading, here the second note, whole. The rail does not
/// move, and the footer says ASK as it does on the board.
#[test]
fn golden_ticket_prompt_field_120() {
    let app = ticket_prompting(3, "rebase onto main");
    let lines = render(&app, 120, 30);
    let last = lines.iter().position(|l| l.contains("3. watch the peek")).expect("the note");
    assert!(
        lines[last + 1].contains("› rebase onto main"),
        "the field hangs right under the note's last row:\n{}",
        lines.join("\n")
    );
    assert!(lines[last + 2].contains("now  shift+tab"), "the delivery row, as on the card");
    assert!(lines.last().is_some_and(|l| l.contains("ASK")), "{:?}", lines.last());
    let rail_y = lines.iter().position(|l| l.contains("SESSIONS")).expect("rail");
    let resting = render(&app_noted_at(3), 120, 30);
    let resting_rail = resting.iter().position(|l| l.contains("SESSIONS")).expect("rail");
    assert_eq!(rail_y, resting_rail, "the rail keeps its place while the field is open");
    golden("ticket_prompt_120x30", &lines);
}

#[test]
fn golden_ticket_prompt_with_file() {
    let app = ticket_prompting(3, "Compare [sales.csv] with last month.");
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|line| line.contains("[sales.csv]")));
    golden("ticket_prompt_with_file_120x30", &lines);
}

/// The note at rail row 3 with no field open — the resting page the field
/// golden is measured against.
fn app_noted_at(rail_idx: usize) -> App {
    let mut app = app_noted();
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx };
    app
}

/// A zone the content overflows (the description at a short terminal): the
/// field is sticky at the zone's foot — the content gives the rows up and
/// is cut at the field, so the field never scrolls away under a long reply
/// or note, and the footer under it is untouched.
#[test]
fn ticket_prompt_field_sticks_to_the_zone_foot() {
    let app = ticket_prompting(2, "rebase onto main");
    // The layout floor is 20 rows; the description runs ~11 rows and the
    // zone has 13, so the field's two rows push it over.
    let h = 20u16;
    let lines = render(&app, 120, h);
    let field_y = lines
        .iter()
        .position(|l| l.contains("› rebase onto main"))
        .unwrap_or_else(|| panic!("field:\n{}", lines.join("\n")));
    assert_eq!(
        field_y,
        h as usize - 3,
        "the prompt row is over the delivery row:\n{}",
        lines.join("\n")
    );
    assert!(
        lines[h as usize - 2].contains("now  shift+tab"),
        "the delivery row is the zone's last"
    );
    assert!(lines[h as usize - 1].contains("ASK"), "the footer keeps its row");
    // The content over the field is the description, cut at the field: the
    // zone's own cut mark closes the row over it, in the left zone.
    assert!(lines.iter().any(|l| l.contains("DESCRIPTION")), "the zone reads the description");
    // The left zone alone: the rail beside it draws its own rows on this
    // line (since T-975 its `NOTES` heading, a row lower than before).
    let cut: String = lines[field_y - 1].chars().take(120 - 30).collect();
    assert!(cut.trim_end().ends_with('~'), "the row over the field is the cut row: {cut:?}");
    // The board's field keeps the card whole; here the heading and the top
    // of the content stay, and only the tail gives way.
    assert!(lines.iter().any(|l| l.contains("What changed")), "the content's top stays");
}

/// Below the two-zone width the rail is the screen and there is no content
/// to hang under: the field takes the last rows over the footer, and the
/// rail loses exactly those rows.
#[test]
fn ticket_prompt_field_sits_over_the_footer_on_a_narrow_page() {
    let app = ticket_prompting(3, "rebase onto main");
    let h = 24u16;
    let lines = render(&app, 100, h);
    assert!(lines[h as usize - 3].contains("› rebase onto main"), "{}", lines.join("\n"));
    assert!(lines[h as usize - 2].contains("now  shift+tab"));
    assert!(lines[h as usize - 1].contains("ASK"));
    assert!(lines.iter().any(|l| l.contains("SESSIONS")), "the rail is still the screen");
}

/// T-3 with three sessions and 165 notes (T-975): the description, then
/// `run log 1` … `run log 164`. Bodies land as a fetch would, for the rows
/// a test reads (`seed_run_log`).
fn app_long_rail() -> App {
    let mut b = fixture(false);
    b.sessions.push(session(33, ulid_n(3), SessionKind::Bash, SessionState::Running));
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(300, "Long rail", "local"));
        for k in 1..165u128 {
            t.notes.push(note_meta(300 + k, &format!("run log {k}"), "agent:0000"));
        }
    }
    let mut app = app_graphite(b);
    app.rich_keys = true;
    app.remember_note(
        ulid_n(300),
        1,
        Some("The rail cuts a long notes list at its height.\n\nOne note per run.".into()),
    );
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app
}

fn seed_run_log(app: &mut App, k: u128) {
    app.remember_note(ulid_n(300 + k), 1, Some(format!("run log {k}\n\n3 passed, 1 failed")));
}

/// `key` pressed `n` times on the rail, with a frame between presses as the
/// loop draws one: the step reads the window's size off the last frame.
fn walk_rail(app: &mut App, key: char, n: usize, w: u16, h: u16) {
    for _ in 0..n {
        render(app, w, h);
        press(app, key);
    }
}

/// The rail's columns alone, at 120 wide (the rail is the last 30).
fn rail_cols(lines: &[String]) -> Vec<String> {
    lines.iter().map(|l| l.chars().skip(90).collect()).collect()
}

/// The ask field for T-3 open with `text` typed.
fn ask_field(app: &mut App, text: &str, queued: bool) {
    ask_field_at(app, text, queued, false);
}

/// `ask_field` with the ring's third stop (T-601) picked or not.
fn ask_field_at(app: &mut App, text: &str, queued: bool, immediately: bool) {
    ask_field_on(app, ulid_n(3), text, queued, immediately);
}

/// T-1188. On T-3, whose claude is mid-turn, the field at `immediately`
/// says it interrupts the agent and flashes the armed delete's red: the
/// lit phase on the delete's ground in `err` bold, the dark phase the row's
/// own look, the footer's Enter saying what happens. `now`, and an agent
/// between turns, draw the row as before. On the board's card and on the
/// ticket page's composer.
#[test]
fn golden_immediately_over_a_running_turn_flashes_120() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let del_bg = theme.diff_del_bg().expect("graphite tints");
    let find = find_words;
    let at = |app: &App, ago_ms: u64| {
        app.spin_epoch
            .set(Some(std::time::Instant::now() - std::time::Duration::from_millis(ago_ms)));
        cells(app, 120, 30)
    };

    // The board: the field under T-3's card.
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    ask_field_at(&mut app, "stop and rebase", false, true);
    let lit = at(&app, 0);
    // A card is narrow: the short form, whole, the key let go.
    let card = "immediately ∙ interrupts";
    let (x, y) = find(&lit, card)
        .unwrap_or_else(|| panic!("the row says it interrupts: {:#?}", lines_of(&lit)));
    assert_eq!((lit[(x, y)].fg, lit[(x, y)].bg), (theme.err, del_bg), "lit: the delete's red");
    assert!(lit[(x, y)].modifier.contains(ratatui::style::Modifier::BOLD));
    let lines = lines_of(&lit);
    assert!(lines[y as usize].trim_end().ends_with(card), "cut nowhere: {lines:#?}");
    let foot = lines.last().expect("footer");
    assert!(foot.contains("enter sends into the turn"), "{foot:?}");
    golden("board_prompt_interrupts_120x30", &lines);
    let dark = at(&app, 410);
    assert_ne!(dark[(x, y)].bg, del_bg, "dark: the row's own ground");
    assert_eq!(dark[(x, y)].fg, theme.sel.dim1, "dark: the row's own ink");
    // `now` never flashes.
    ask_field_at(&mut app, "stop and rebase", false, false);
    assert!(find(&at(&app, 0), card).is_none(), "now says nothing");
    // Between turns `immediately` is a plain send.
    app.board_mut().sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
    ask_field_at(&mut app, "stop and rebase", false, true);
    let idle = render(&app, 120, 30);
    assert!(!idle.iter().any(|l| l.contains("interrupts")), "{idle:#?}");
    assert!(idle.last().is_some_and(|l| l.contains("enter send ")), "{:?}", idle.last());

    // The ticket page: the delivery row is the composer's bottom rule.
    let (mut page, path) = app_live("tlive-interrupts", false);
    ask_field_at(&mut page, "stop and rebase", false, true);
    let lit = at(&page, 0);
    let (x, y) =
        find(&lit, "immediately ∙ interrupts the agent").expect("the page has room for it whole");
    assert_eq!((lit[(x, y)].fg, lit[(x, y)].bg), (theme.err, del_bg), "lit on the page");
    assert_eq!(lit[(1, y)].bg, del_bg, "the whole row takes the ground");
    let rows = lines_of(&lit);
    assert!(rows[y as usize].starts_with(" ── immediately ∙ interrupts the agent"), "{rows:#?}");
    let dark = at(&page, 410);
    assert_ne!(dark[(x, y)].bg, del_bg, "dark on the page");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

fn ask_field_on(app: &mut App, on: ulid::Ulid, text: &str, queued: bool, immediately: bool) {
    let mut buffer = crate::text::EditBuffer::new(mesimon_core::board::TITLE_MAX_BYTES);
    for c in text.chars() {
        buffer.insert(c);
    }
    app.mode = Mode::Input {
        purpose: InputPurpose::Prompt {
            review: None,
            images: Vec::new(),
            target: crate::app::AskTarget::Ticket(on),
            walk: None,
            queued,
            immediately,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        buffer,
    };
}

/// T-1410: the notes the board keeps for artifacts wear what they open on
/// the rail, a page's `↗` and an agy file's `▤`, and the footer's Enter
/// says it opens while `n` still edits.
#[test]
fn golden_ticket_rail_artifact_notes_120() {
    use mesimon_core::board::{NoteArtifact, NoteOpens};
    let mut b = fixture(false);
    let mark =
        |opens| Some(NoteArtifact { rev: 1, digest: "d".into(), seq: None, intent: None, opens });
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(300, "Artifact integration", "local"));
        let mut page = note_meta(301, "Proposal page", "agent:0000");
        page.artifact = mark(NoteOpens::Page {
            url: "https://claude.ai/artifact/RWfPVrDvhvgACrULc67Qk5".into(),
        });
        t.notes.push(page);
        let mut file = note_meta(302, "Walkthrough", "agent:0000");
        file.artifact = mark(NoteOpens::AgyFile {
            lead: "e491708f-fd93-4aec-9a23-1ad87af7c910".into(),
            name: "walkthrough.md".into(),
        });
        t.notes.push(file);
        let mut forged = note_meta(303, "Summary", "agent:0000");
        forged.artifact = mark(NoteOpens::Page { url: "javascript:alert(1)".into() });
        t.notes.push(forged);
    }
    let mut app = app_graphite(b);
    app.rich_keys = true;
    app.remember_note(ulid_n(300), 1, Some("Published pages open from their notes.".into()));
    app.remember_note(
        ulid_n(301),
        1,
        Some(
            "# Proposal page\n\nhttps://claude.ai/artifact/RWfPVrDvhvgACrULc67Qk5\n\nVersion 3\n"
                .into(),
        ),
    );
    let at = app
        .rail_rows(ulid_n(3))
        .iter()
        .position(|r| matches!(r, crate::app::RailRow::Note(n) if n.id == ulid_n(301)))
        .expect("the page's note is on the rail");
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: at };
    let lines = render(&app, 120, 30);
    let rail = rail_cols(&lines);
    assert!(rail.iter().any(|l| l.contains("↗ Proposal page")), "{rail:#?}");
    assert!(rail.iter().any(|l| l.contains("▤ Walkthrough")), "{rail:#?}");
    // The shin keeps its rows under the notes (T-1605): the last note is
    // below the window until the cursor walks to it.
    assert!(rail.iter().any(|l| l.contains("↓ 1 below")), "{rail:#?}");
    assert!(app.mascot.borrow().is_some(), "the shin under the notes: {rail:#?}");
    let foot = lines.last().unwrap();
    assert!(foot.contains("enter open page") && foot.contains("n edit note"), "{foot}");
    golden("ticket_rail_artifact_notes_120x30", &lines);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: at + 2 };
    let rail = rail_cols(&render(&app, 120, 30));
    assert!(rail.iter().any(|l| l.contains("≡ Summary")), "a forged mark is a plain note");
}

/// The rail as a list (T-975): the sessions and the `NOTES` heading stay,
/// the notes scroll in a window that moves only when the cursor leaves it,
/// and the board column's cues say what is above and below.
#[test]
fn golden_ticket_rail_scrolls_as_a_list_120() {
    use ratatui::crossterm::event::MouseEventKind;
    let mut app = app_long_rail();
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("↓ ") && l.contains(" below")), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains(" above")), "{lines:#?}");
    golden("ticket_rail_session_120x30", &lines);

    // Onto the description: the rail does not move, the zone reads it.
    walk_rail(&mut app, 'j', 3, 120, 30);
    let first = render(&app, 120, 30);
    assert_eq!(app.screen, Screen::Ticket { ticket: ulid_n(3), rail_idx: 3 });
    golden("ticket_rail_first_note_120x30", &first);

    // Down to run log 80: it sits on the window's last note row.
    for k in [79, 80, 81, 82, 83] {
        seed_run_log(&mut app, k);
    }
    walk_rail(&mut app, 'j', 80, 120, 30);
    let mid = render(&app, 120, 30);
    let at = mid.iter().position(|l| l.contains("run log 80 ")).expect("the cursor's row shows");
    assert!(mid[at + 1].contains("↓ ") && mid[at + 1].contains(" below"), "{mid:#?}");
    assert!(mid.iter().any(|l| l.contains("↑ ") && l.contains(" above")), "{mid:#?}");
    assert!(mid.iter().any(|l| l.contains(" SESSIONS")), "the sessions stay");
    golden("ticket_rail_mid_120x30", &mid);

    // Up one, inside the window: every row stays where it is.
    walk_rail(&mut app, 'k', 1, 120, 30);
    assert_eq!(rail_cols(&render(&app, 120, 30)), rail_cols(&mid), "only the highlight moved");
    walk_rail(&mut app, 'j', 1, 120, 30);

    // A click on a shown note lands on the note it shows.
    let lines = render(&app, 120, 30);
    click(&mut app, spot_of(&lines, "run log 77 "));
    assert_eq!(app.screen, Screen::Ticket { ticket: ulid_n(3), rail_idx: 3 + 77 });
    walk_rail(&mut app, 'j', 3, 120, 30);

    // Three notches of the wheel over the rail: three rows down.
    for _ in 0..3 {
        let lines = render(&app, 120, 30);
        mouse(&mut app, MouseEventKind::ScrollDown, spot_of(&lines, "run log 78 "));
    }
    let wheel = render(&app, 120, 30);
    assert_eq!(app.screen, Screen::Ticket { ticket: ulid_n(3), rail_idx: 3 + 83 });
    golden("ticket_rail_wheel_120x30", &wheel);

    // The last note: the trailer comes in, nothing is below.
    seed_run_log(&mut app, 164);
    walk_rail(&mut app, 'j', 164 - 83, 120, 30);
    let last = render(&app, 120, 30);
    assert!(last.iter().any(|l| l.contains("run log 164 ")), "{last:#?}");
    assert!(last.iter().any(|l| l.contains("N new note")), "{last:#?}");
    assert!(!last.iter().any(|l| l.contains(" below")), "{last:#?}");
    golden("ticket_rail_last_note_120x30", &last);
}

/// The same list on the narrow page with the prompt field open (T-975):
/// the rail is the screen and the field takes its last rows, so the window
/// is short, and the cursor's row stays in it.
#[test]
fn golden_ticket_rail_scrolls_as_a_list_100_prompting() {
    use ratatui::crossterm::event::MouseEventKind;
    let (w, h) = (100, 24);
    let mut app = app_long_rail();
    let shot = |app: &mut App, name: &str| {
        ask_field(app, "rebase onto main", false);
        let lines = render(app, w, h);
        app.mode = Mode::Normal;
        assert!(lines[h as usize - 3].contains("› rebase onto main"), "{}", lines.join("\n"));
        assert!(lines.iter().any(|l| l.contains(" SESSIONS")), "the sessions stay");
        golden(name, &lines);
        lines
    };
    shot(&mut app, "ticket_rail_session_100x24");
    walk_rail(&mut app, 'j', 3, w, h);
    shot(&mut app, "ticket_rail_first_note_100x24");
    walk_rail(&mut app, 'j', 80, w, h);
    let mid = shot(&mut app, "ticket_rail_mid_100x24");
    assert!(mid.iter().any(|l| l.contains("run log 80 ")), "{}", mid.join("\n"));
    for _ in 0..3 {
        let lines = render(&app, w, h);
        mouse(&mut app, MouseEventKind::ScrollDown, spot_of(&lines, "run log 80 "));
    }
    let wheel = shot(&mut app, "ticket_rail_wheel_100x24");
    assert!(wheel.iter().any(|l| l.contains("run log 83 ")), "{}", wheel.join("\n"));
    walk_rail(&mut app, 'j', 164 - 83, w, h);
    let last = shot(&mut app, "ticket_rail_last_note_100x24");
    assert!(last.iter().any(|l| l.contains("run log 164 ")), "{}", last.join("\n"));
}

/// The cursor on the DESCRIPTION row: the band's excerpt has gone, the zone
/// reads the whole thing under its own heading, and the rail has not moved
/// (T-344).
#[test]
fn golden_ticket_description_selected_120() {
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 2 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("DESCRIPTION")), "the zone's heading: {lines:?}");
    golden("ticket_description_selected_120x30", &lines);
}

/// The description is on the page ONCE. The band's excerpt is CONTEXT for
/// whatever the zone is reading; the moment the zone is reading the notes —
/// and the first of them IS the description — the band would be holding a
/// truncated copy of the words the zone has whole, which is what T-344
/// filed. It gives its rows to the zone there, and only its rows: the rail
/// keeps its `y`, so the row under the cursor does not move as the cursor
/// walks into the notes.
#[test]
fn the_description_leaves_the_band_while_a_note_is_read() {
    let sentence = "The OSC-11 query now runs once";
    let bar = " \u{258e} ";
    let mut app = app_noted();
    let shot = |app: &mut App, idx: usize, w: u16, h: u16| -> Vec<String> {
        app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: idx };
        render(app, w, h)
    };
    let says = |lines: &[String], needle: &str| lines.iter().filter(|l| l.contains(needle)).count();
    let at = |lines: &[String], needle: &str| {
        lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("{needle} is nowhere: {lines:?}"))
    };
    // The zone's heading opens its own row (the zone starts one cell in),
    // which is what tells it from the rail's `NOTES` further along the line.
    let head_at = |lines: &[String], word: &str| {
        let head = format!("  {word}");
        lines
            .iter()
            .position(|l| l.starts_with(&head))
            .unwrap_or_else(|| panic!("no {word} heading: {lines:?}"))
    };

    // A session row: the excerpt is the band's, under the state line, and
    // the zone beside it is the session's.
    let session = shot(&mut app, 0, 120, 30);
    assert_eq!(says(&session, sentence), 1, "the excerpt, once: {session:?}");
    assert!(session.iter().any(|l| l.starts_with(bar)), "the block's bar: {session:?}");
    assert_eq!(head_at(&session, "PREVIEW"), 13, "{session:?}");

    // The description row: the same words, once, in the zone — headed by
    // the role the band used to carry, with no bar row left above.
    let desc = shot(&mut app, 2, 120, 30);
    assert_eq!(says(&desc, sentence), 1, "the description, once: {desc:?}");
    assert!(!desc.iter().any(|l| l.starts_with(bar)), "the block is gone: {desc:?}");
    assert_eq!(head_at(&desc, "DESCRIPTION"), 6, "the zone took the band's rows: {desc:?}");

    // Any other note reads the same way — one shape for the whole list —
    // and the description is nowhere on the page while it does.
    let note = shot(&mut app, 3, 120, 30);
    assert_eq!(says(&note, sentence), 0, "no excerpt over another note: {note:?}");
    assert_eq!(head_at(&note, "NOTE"), 6, "{note:?}");

    // The rail stays where the eye left it, and the rows the band gave up
    // come back to the zone on the left.
    for (idx, lines) in [(2usize, &desc), (3, &note)] {
        assert_eq!(
            at(lines, "SESSIONS"),
            at(&session, "SESSIONS"),
            "the rail moved at rail_idx {idx}: {lines:?}"
        );
    }

    // The rail names the first note by its ROLE — its own name is its
    // body's first line, which is what the band and the zone both show —
    // and every other note by its name.
    assert!(desc.iter().any(|l| l.contains("\u{2261} description")), "{desc:?}");
    assert!(desc.iter().any(|l| l.contains("\u{2261} Repro steps")), "{desc:?}");

    // Narrow: there is no zone to read a note in, so the band keeps the
    // excerpt whatever the rail's cursor is on.
    let narrow = shot(&mut app, 2, 100, 24);
    assert_eq!(says(&narrow, sentence), 1, "the excerpt stays in one zone: {narrow:?}");
    assert!(narrow.iter().any(|l| l.starts_with(bar)), "{narrow:?}");

    // And a ticket whose description has not been fetched keeps the
    // geometry it always had: an empty block gives nothing up.
    app.notes.clear();
    let bare = shot(&mut app, 2, 120, 30);
    assert_eq!(
        at(&bare, "SESSIONS"),
        head_at(&bare, "DESCRIPTION"),
        "nothing to give up: {bare:?}"
    );
}

/// The ticket page's header section — title, state line, description — is
/// ONE band on the elevated surface (author 2026-09-03): the chip row above
/// it and the zones below it stay on the page ground, and the description
/// inside it is the card's body, with the neutral bar down its left edge.
#[test]
fn test_ticket_header_section_is_a_band() {
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let elevated = app.theme.selected_bg.expect("graphite paints an elevation");
    let title_y = lines.iter().position(|l| l.contains("Fix OSC-11 detection")).expect("title");
    assert_eq!(title_y, 2, "the title is the band's first written row");
    let sessions_y = lines.iter().position(|l| l.contains("SESSIONS")).expect("zones");
    // One band, from the pad under the header to the pad under the
    // description, painted edge to edge.
    for y in 1..sessions_y - 1 {
        for x in [0u16, 3, 119] {
            assert_eq!(buf[(x, y as u16)].bg, elevated, "band row {y} cell {x} unpainted");
        }
    }
    // The breadcrumb row, the breathing row and the zones are on the ground.
    for y in [0, sessions_y - 1, sessions_y] {
        assert_ne!(buf[(40, y as u16)].bg, elevated, "row {y} is on the ground");
    }
    // The description is the card's body inside the band: one blank row
    // under the state line, then rows carrying the NEUTRAL cursor-weight bar
    // in column 1 — a quarter-cell glyph in the bar's colour on the band, not
    // a painted cell (author 2026-09-03: "reduce thickness") — and their text
    // from column 3.
    let first = lines.iter().position(|l| l.contains("What changed")).expect("description");
    let last = lines.iter().position(|l| l.contains("the goldens moved")).expect("last row");
    assert_eq!(first, 5, "one blank row between the state line and the body");
    let (bar_ch, bar_style) = app.theme.desc_bar();
    assert_eq!(bar_ch, '▎', "the thin bar is the quarter block");
    for y in first..=last {
        assert_eq!(buf[(1, y as u16)].symbol(), bar_ch.to_string(), "row {y} has the bar");
        assert_eq!(Some(buf[(1, y as u16)].fg), bar_style.fg, "row {y}'s bar is the neutral bar");
        assert_eq!(buf[(1, y as u16)].bg, elevated, "row {y}'s bar sits on the band");
    }
    assert_eq!(buf[(1, 4)].symbol(), " ", "the blank row over the body carries no bar");
    assert!(lines[first].starts_with(" ▎ What changed"), "{:?}", lines[first]);
    // A code span sinks to the page ground rather than vanishing into the band.
    let code_y = lines.iter().position(|l| l.contains("detect.rs")).expect("a code row");
    let code_x = lines[code_y].find("detect").map(|b| lines[code_y][..b].chars().count()).unwrap();
    assert_eq!(Some(buf[(code_x as u16, code_y as u16)].bg), app.theme.bg);
}

/// A background-painted description bar is continuous even when the terminal
/// adds leading around font glyphs. The rest of the ticket keeps its geometry.
#[test]
fn terminal_app_description_bar_fills_every_row_without_moving_the_text() {
    for flavor in Flavor::ALL {
        for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16] {
            let mut app = app_noted();
            app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
            app.theme = Theme::new(flavor, profile);
            // The shin animates on `creature_clock`, which starts at the first
            // draw; hold it an hour ahead (elapsed of a future instant is zero)
            // so two renders cannot straddle a frame under load (T-994).
            let _ = cells(&app, 120, 30);
            if let Some((key, _)) = app.creature_clock.get() {
                let held = std::time::Instant::now() + std::time::Duration::from_secs(3600);
                app.creature_clock.set(Some((key, held)));
            }
            let before = cells(&app, 120, 30);
            let lines = lines_of(&before);
            let first = lines.iter().position(|l| l.contains("What changed")).unwrap() as u16;
            let last = lines.iter().position(|l| l.contains("the goldens moved")).unwrap() as u16;
            app.theme = app.theme.for_terminal(Some("Apple_Terminal"));
            let after = cells(&app, 120, 30);
            for y in 0..30 {
                for x in 0..120 {
                    if x == 1 && (first..=last).contains(&y) {
                        assert_eq!(after[(x, y)].symbol(), " ");
                        assert_eq!(after[(x, y)].bg, before[(x, y)].fg);
                    } else if before[(x, y)].symbol() == "▀" && after[(x, y)].symbol() == "▄" {
                        // The font-gap fallback may invert a facial half block;
                        // its two logical pixel colors and position stay the same.
                        assert_eq!(before[(x, y)].fg, after[(x, y)].bg);
                        assert_eq!(before[(x, y)].bg, after[(x, y)].fg);
                    } else {
                        assert_eq!(after[(x, y)], before[(x, y)], "{flavor:?}/{profile:?}/{x},{y}");
                    }
                }
            }
        }
    }
    for profile in [Profile::Ansi8, Profile::Mono] {
        let theme = Theme::new(Flavor::Graphite, profile).for_terminal(Some("Apple_Terminal"));
        assert_eq!(theme.desc_bar(), ('|', ratatui::style::Style::default()));
    }
}

/// A description block eats rows from the zones below, never from the
/// footer, and a ticket with no description keeps its old geometry.
#[test]
fn test_description_block_yields_to_the_zones() {
    let mut noted = app_noted();
    let mut plain = app_graphite(fixture(false));
    noted.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    plain.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let with = render(&noted, 120, 30);
    let without = render(&plain, 120, 30);
    let sessions_at = |lines: &[String]| lines.iter().position(|l| l.contains("SESSIONS")).unwrap();
    assert!(sessions_at(&with) > sessions_at(&without), "the block pushes the zones down");
    assert!(with[29].contains("? keys"), "the footer stays put: {}", with[29]);
    assert!(with[29].contains("n describe"), "{}", with[29]);
}

fn dirty_tail() -> Vec<String> {
    vec![
        "$ tree -L 1 crates".to_string(),
        "\u{251c}\u{2500}\u{2500} mesimon-core  \u{2588}\u{2588}\u{2594} 60%".to_string(),
        "\u{1b}[1m\u{1b}[3mdone\u{1b}[0m in 2.4s\u{200b}\u{fe0f}".to_string(),
    ]
}

/// 06 §5.1: banned SGR never reaches a cell; REVERSED only in Mono/Ansi8.
#[test]
fn test_no_banned_sgr() {
    let path = write_transcript("sgr-law", &reply_record(RICH_REPLY));
    let pairs = Flavor::ALL
        .map(|f| (f, Profile::TrueColor))
        .into_iter()
        .chain([(Flavor::Graphite, Profile::Ansi256), (Flavor::Blue, Profile::Ansi256)]);
    for (flavor, profile) in pairs {
        let mut app = App::for_test(fixture(true), Theme::new(flavor, profile));
        // Rich transcript text is the one surface that renders arbitrary
        // markdown, so it is where a banned attribute would sneak in.
        attach_transcript(app.board_mut(), &path);
        app.cursor_col = 1;
        // A card with an unread reply: the heavy done mark, calm.
        seed_spoke(&mut app, ulid_n(5));
        let mut arch = App::for_test(fixture_archived(), Theme::new(flavor, profile));
        arch.mode = Mode::Archived { idx: 0 };
        let mut picker = App::for_test(fixture(false), Theme::new(flavor, profile));
        picker.mode =
            Mode::Theme { idx: 2, slot: crate::theme::Slot::One(crate::theme::Ground::Dark) };
        // The snooze chord armed on a woke board: the open card's preset row
        // and the ticket-level attn mark, both new paint (T-74).
        let mut armed = App::for_test(fixture_woke(), Theme::new(flavor, profile));
        armed.cursor_col = 0;
        armed.handle_key(KeyCode::Char('z'), KeyModifiers::NONE).unwrap();
        // The ticket page renders markdown on two surfaces, and since T-344
        // they are never on screen together: the band's description block
        // while the zone reads something that is not a note, and the note
        // itself in the zone, which is where the band's rows went.
        let mut n = App::for_test(fixture(false), Theme::new(flavor, profile));
        if let Some(t) = n.board_mut().tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
            t.notes.push(note_meta(90, "What changed", "local"));
            t.notes.push(note_meta(91, "tree", "local"));
        }
        n.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(RICH_REPLY)));
        n.remember_note(ulid_n(91), 1, Some(crate::peek::sanitize(&dirty_tail().join("\n"))));
        n.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
        assert!(
            render(&n, 120, 30).iter().any(|l| l.contains("What changed")),
            "description on screen"
        );
        let desc_band = cells(&n, 120, 30);
        n.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 3 };
        assert!(render(&n, 120, 30).iter().any(|l| l.contains("in 2.4s")), "note on screen");
        let note_zone = cells(&n, 120, 30);
        for buf in [
            {
                assert!(
                    render(&app, 120, 30).iter().any(|l| l.contains(DONE_UNREAD)),
                    "the unread done mark must be ON SCREEN, or this law does not bite"
                );
                cells(&app, 120, 30)
            },
            cells(&arch, 120, 30),
            cells(&picker, 120, 30),
            {
                assert!(
                    render(&armed, 120, 30).iter().any(|l| l.contains("snooze 1h")),
                    "the armed snooze must be ON SCREEN, or this law does not bite"
                );
                cells(&armed, 120, 30)
            },
            {
                app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
                assert!(
                    render(&app, 120, 30).iter().any(|l| l.contains("What changed")),
                    "the rich transcript must be ON SCREEN, or this law does not bite"
                );
                cells(&app, 120, 30)
            },
            {
                // The shell's preview zone: raw pane bytes on the same page.
                app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 1 };
                app.shell_tail = Some(crate::app::ShellTail::new(
                    crate::app::TailKey::Session(uuid_n(32)),
                    dirty_tail(),
                ));
                assert!(
                    render(&app, 120, 30).iter().any(|l| l.contains("in 2.4s")),
                    "the whole shell tail must be ON SCREEN, or this law does not bite"
                );
                cells(&app, 120, 30)
            },
            {
                // The empty seat's own preview (T-308): the mark and the
                // sentences that stand where the zone used to be blank.
                let mut seat = App::for_test(fixture(false), Theme::new(flavor, profile));
                seat.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
                let lines = render(&seat, 120, 30);
                assert!(
                    if profile == Profile::Mono {
                        lines.iter().any(|l| l.contains("mesimon"))
                    } else {
                        seat.mascot.borrow().is_some()
                    },
                    "the empty seat's mark must be ON SCREEN, or this law does not bite"
                );
                cells(&seat, 120, 30)
            },
            {
                // The quiet zone's other half (T-308): a needs-you session
                // whose whole headline is the agent's own question, in the
                // one register this zone is allowed to reach for.
                let mut asked = App::for_test(fixture(true), Theme::new(flavor, profile));
                asked.screen = Screen::Ticket { ticket: ulid_n(4), rail_idx: 0 };
                assert!(
                    render(&asked, 120, 30).iter().any(|l| l.contains("rm -rf node_modules")),
                    "the question must be ON SCREEN, or this law does not bite"
                );
                cells(&asked, 120, 30)
            },
            {
                install_diff(&mut app);
                assert!(
                    render(&app, 120, 30).iter().any(|l| l.contains("vs a1b2c3d4")),
                    "the branch diff must be ON SCREEN, or this law does not bite"
                );
                cells(&app, 120, 30)
            },
            {
                install_checkout_diff(&mut app);
                assert!(
                    render(&app, 120, 30).iter().any(|l| l.contains("uncommitted")),
                    "the checkout diff must be ON SCREEN, or this law does not bite"
                );
                cells(&app, 120, 30)
            },
            {
                // The release notes: rendered markdown on painted bands, and
                // the one bold allowed there is the tag.
                install_releases(&mut app);
                assert!(
                    render(&app, 120, 30).iter().any(|l| l.contains("this build")),
                    "the notes must be ON SCREEN, or this law does not bite"
                );
                cells(&app, 120, 30)
            },
            {
                // The board's prompt field, on its card. New vocabulary is
                // exactly what these sweeps exist to catch.
                let mut p = App::for_test(fixture(false), Theme::new(flavor, profile));
                p.rich_keys = true;
                p.cursor_col = 1;
                p.mode = Mode::Input {
                    purpose: crate::app::InputPurpose::Prompt {
                        review: None,
                        images: Vec::new(),
                        target: crate::app::AskTarget::Ticket(ulid_n(3)),
                        walk: None,
                        queued: false,
                        immediately: false,
                        accept_plan: false,
                        plan: false,
                        tier: None,
                    },
                    buffer: crate::text::EditBuffer::new(mesimon_core::board::TITLE_MAX_BYTES),
                };
                cells(&p, 120, 30)
            },
            {
                // The search picker (T-349): new vocabulary on a new surface
                // — a prompt, painted highlight runs, and a whole card
                // rendered inside a second frame.
                let sp =
                    searching(App::for_test(fixture_archived(), Theme::new(flavor, profile)), "en");
                assert!(
                    render(&sp, 120, 30).iter().any(|l| l.contains("SEARCH ∙ 2/7")),
                    "the picker must be ON SCREEN, or this law does not bite"
                );
                cells(&sp, 120, 30)
            },
            {
                // The note editor, holding pane-grade dirt pasted in.
                let mut e = App::for_test(fixture(false), Theme::new(flavor, profile));
                let mut ed = editor_on(
                    crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: None },
                    "Fix OSC-11 detection",
                    "",
                );
                ed.body.paste(&dirty_tail().join("\n"));
                e.mode = Mode::Editor(ed);
                assert!(
                    render(&e, 120, 30).iter().any(|l| l.contains("in 2.4s")),
                    "the note body must be ON SCREEN, or this law does not bite"
                );
                cells(&e, 120, 30)
            },
            desc_band,
            note_zone,
        ] {
            for y in 0..30 {
                for x in 0..120 {
                    let m = buf[(x, y)].modifier;
                    assert!(!m.contains(Modifier::DIM), "DIM at {x},{y}");
                    assert!(!m.contains(Modifier::ITALIC), "ITALIC at {x},{y}");
                    assert!(!m.contains(Modifier::SLOW_BLINK), "BLINK at {x},{y}");
                    assert!(!m.contains(Modifier::CROSSED_OUT), "STRIKE at {x},{y}");
                    assert!(!m.contains(Modifier::REVERSED), "REVERSED at {x},{y} in {profile:?}");
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// L1: no drawn structure outside the explicit tag/description, dialog
/// perimeter and exact mascot-cell exceptions (the accent bar is painted).
#[test]
fn test_no_drawn_structure() {
    // Every screen swept is kept as its cell grid AND the dialog frames its
    // draw recorded: a box glyph is legal on a frame's perimeter and nowhere
    // else (T-158, the one allowlisted role), and the perimeter is a fact of
    // the frame the draw itself reported — the test transcribes nothing.
    type DrawnFrame = (
        ratatui::buffer::Buffer,
        Vec<ratatui::layout::Rect>,
        Option<crate::creature::Drawn>,
        Option<ratatui::layout::Rect>,
    );
    let swept: std::cell::RefCell<Vec<DrawnFrame>> = std::cell::RefCell::new(Vec::new());
    let sweep = |app: &App| -> Vec<String> {
        let buf = cells(app, 120, 30);
        swept.borrow_mut().push((
            buf.clone(),
            app.frames.borrow().clone(),
            app.mascot.borrow().clone(),
            *app.qr.borrow(),
        ));
        lines_of(&buf)
    };
    let path = write_transcript("drawn-law", &reply_record(RICH_REPLY));
    let mut app = app_graphite(fixture(true));
    // Markdown is full of rules and boxes; none of them may reach a cell.
    attach_transcript(app.board_mut(), &path);
    app.cursor_col = 1;
    // A card with an unread reply: the heavy done mark, calm.
    seed_spoke(&mut app, ulid_n(5));
    let mut arch = app_graphite(fixture_archived());
    arch.mode = Mode::Archived { idx: 0 };
    let mut picker = app_graphite(fixture(false));
    picker.mode = Mode::Theme { idx: 2, slot: crate::theme::Slot::One(crate::theme::Ground::Dark) };
    // The cursor on a column header (T-117): its bar is a painted cell, and
    // the automation mark is outside the banned range.
    let mut header = app_graphite(fixture(false));
    header.board_mut().columns[1].settings.on_done = Some("review".into());
    header.cursor_col = 1;
    header.cursor_row = None;
    let mut coldlg = app_graphite(fixture(false));
    coldlg.cursor_col = 1;
    coldlg.cursor_row = None;
    coldlg.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let mut armed = app_graphite(fixture_woke());
    armed.cursor_col = 0;
    armed.handle_key(KeyCode::Char('z'), KeyModifiers::NONE).unwrap();
    // The Remote Control dialog with a live pairing code: its QR is the
    // one picture a dialog draws (T-497).
    let mut pairing = app_graphite(fixture(false));
    pairing.mesophon_available = true;
    pairing.mesophon_dialog = true;
    pairing.control = mesimon_core::mesophon::Info {
        enabled: true,
        connected: true,
        pairing_hold: None,
        origin: "https://remote.mesimon.dev".into(),
        code: Some("7K2M-QX4P-0B9D-RT6W-HN3C-5VJE-8FGA-1YSZ".into()),
        error: None,
        devices: Vec::new(),
        shelf: Some(true),
        awake: None,
    };
    pairing.mode = Mode::Sharing { idx: 0, editing: None, armed: false };
    let screens: Vec<Vec<String>> = vec![
        {
            let lines = sweep(&app);
            assert!(
                lines.iter().any(|l| l.contains(DONE_UNREAD)),
                "the unread done mark must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            let lines = sweep(&pairing);
            assert!(pairing.qr.borrow().is_some(), "the QR must be ON SCREEN");
            lines
        },
        sweep(&arch),
        {
            let mut offer = app_graphite(fixture(false));
            offer.mode =
                Mode::CrownOffer { idx: 0, scope: mesimon_core::command::CrownScope::Global };
            let lines = sweep(&offer);
            assert!(
                lines.iter().any(|l| l.contains("CROWN")),
                "the CROWN offer frame must be ON SCREEN, or L1 does not bite"
            );
            lines
        },
        {
            let mut playbook = app_graphite(fixture(false));
            playbook.mode = Mode::CrownPlaybook {
                scope: mesimon_core::command::CrownScope::Global,
                scroll: 0,
                from_settings: false,
            };
            let lines = sweep(&playbook);
            assert!(
                lines.iter().any(|l| l.contains("CROWN PLAYBOOK")),
                "the CROWN PLAYBOOK frame must be ON SCREEN, or L1 does not bite"
            );
            lines
        },
        sweep(&picker),
        {
            // A dialog hung from its card wears a notch in its edge (T-817):
            // a frame cell, on the recorded perimeter.
            let lines = sweep(&app_links());
            assert!(
                lines.iter().any(|l| l.contains('┴')),
                "the notch must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            // The tour (T-763), its practice board holding a dialog of its
            // own: that board's frames are frames on this one.
            let mut tour = touring(0);
            let columns = crate::tour::LESSONS
                .iter()
                .position(|l| l.title == "Columns")
                .expect("the columns lesson");
            for _ in 0..columns {
                press(&mut tour, 'j');
            }
            tour.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
            press(&mut tour, 'O');
            let lines = sweep(&tour);
            assert!(
                lines.iter().any(|l| l.contains("NEW COLUMN")),
                "the practice board's dialog must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            let lines = sweep(&header);
            assert!(
                lines.iter().any(|l| l.contains("column settings")),
                "the header cursor must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            let lines = sweep(&coldlg);
            assert!(
                lines.iter().any(|l| l.contains("COLUMN ∙ IN PROGRESS")),
                "the column dialog must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            let lines = sweep(&app_links());
            assert!(
                lines.iter().any(|l| l.contains("LINKS ∙ T-3")),
                "the links dialog must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            let lines = sweep(&armed);
            assert!(
                lines.iter().any(|l| l.contains("snooze 1h")),
                "the armed snooze must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
            let lines = sweep(&app);
            assert!(
                lines.iter().any(|l| l.contains("What changed")),
                "the rich transcript must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            // A `tree` in a shell pane is a boxful of the banned range, and
            // the preview zone draws pane bytes: it has to be swept too.
            app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 1 };
            app.shell_tail = Some(crate::app::ShellTail::new(
                crate::app::TailKey::Session(uuid_n(32)),
                dirty_tail(),
            ));
            let lines = sweep(&app);
            assert!(
                lines.iter().any(|l| l.contains("in 2.4s")),
                "the whole shell tail must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            // The shin's block glyphs are legal only at its recorded cells.
            // All other preview content still crosses the scrub boundary.
            let mut seat = app_graphite(fixture(false));
            seat.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
            let lines = sweep(&seat);
            assert!(
                seat.mascot.borrow().is_some(),
                "the empty seat's mark must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            // And the quiet zone drawing an agent's own question, which is
            // text from a hook payload like any other.
            let mut asked = app_graphite(fixture(true));
            asked.screen = Screen::Ticket { ticket: ulid_n(4), rail_idx: 0 };
            let lines = sweep(&asked);
            assert!(
                lines.iter().any(|l| l.contains("rm -rf node_modules")),
                "the question must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            install_diff(&mut app);
            let lines = sweep(&app);
            assert!(
                lines.iter().any(|l| l.contains("vs a1b2c3d4")),
                "the branch diff must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            install_checkout_diff(&mut app);
            let lines = sweep(&app);
            assert!(
                lines.iter().any(|l| l.contains("uncommitted")),
                "the checkout diff must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            install_releases(&mut app);
            let lines = sweep(&app);
            assert!(
                lines.iter().any(|l| l.contains("this build")),
                "the notes must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            // The picker draws TWO frames — the list and the preview beside
            // it — and every box glyph on either must be a recorded
            // perimeter, which is the whole reason it uses `dialog::frame`
            // rather than a rule of its own.
            let sp = searching(app_graphite(fixture_archived()), "en");
            let lines = sweep(&sp);
            assert!(
                lines.iter().any(|l| l.contains("SEARCH ∙ 2/7")),
                "the picker must be ON SCREEN, or this law does not bite"
            );
            assert_eq!(sp.frames.borrow().len(), 2, "both panes are recorded frames");
            lines
        },
        // The tag picker, open and mid-rename. It was NOT covered here, and
        // that is exactly how a U+2588 cursor got shipped into it.
        {
            let mut t = app_graphite(fixture_tagged());
            t.tag_armed = Some(crate::app::TagArm {
                ticket: Some(ulid_n(3)),
                row: 0,
                col: 0,
                naming: None,
                forget_armed: false,
            });
            sweep(&t)
        },
        {
            let mut t = app_graphite(fixture_tagged());
            let mut buf = crate::text::EditBuffer::new(mesimon_core::board::TITLE_MAX_BYTES);
            for c in "HOTFIX".chars() {
                buf.insert(c);
            }
            t.tag_armed = Some(crate::app::TagArm {
                ticket: Some(ulid_n(3)),
                row: 0,
                col: 0,
                naming: Some((crate::app::Naming::Rename, buf)),
                forget_armed: false,
            });
            sweep(&t)
        },
        {
            // The prompt field: a caret glyph the board did not have before,
            // and a row that has to survive the same law as every other.
            let mut p = app_graphite(fixture(false));
            p.rich_keys = true;
            p.cursor_col = 1;
            let mut buf = crate::text::EditBuffer::new(mesimon_core::board::TITLE_MAX_BYTES);
            for c in "rebase onto main".chars() {
                buf.insert(c);
            }
            p.mode = Mode::Input {
                purpose: crate::app::InputPurpose::Prompt {
                    review: None,
                    images: Vec::new(),
                    target: crate::app::AskTarget::Ticket(ulid_n(3)),
                    walk: None,
                    queued: false,
                    immediately: false,
                    accept_plan: false,
                    plan: false,
                    tier: None,
                },
                buffer: buf,
            };
            let lines = sweep(&p);
            assert!(
                lines.iter().any(|l| l.contains("rebase onto main")),
                "the field must be ON SCREEN, or this law does not bite"
            );
            lines
        },
        {
            // The note editor: a body pasted from a pane, through the scrub
            // path, and the composer's picker open over it.
            let mut e = app_graphite(fixture_tagged());
            let mut ed = editor_on(
                crate::app::EditorPurpose::Compose {
                    workspace: None,
                    tags: Vec::new(),
                    plan: false,
                    tier: None,
                },
                "Ship it",
                "",
            );
            ed.body.paste(&dirty_tail().join("\n"));
            e.mode = Mode::Editor(ed);
            let lines = sweep(&e);
            assert!(
                lines.iter().any(|l| l.contains("in 2.4s")),
                "the note body must be ON SCREEN, or this law does not bite"
            );
            e.tag_armed = Some(crate::app::TagArm {
                ticket: None,
                row: 0,
                col: 0,
                naming: None,
                forget_armed: false,
            });
            lines.into_iter().chain(sweep(&e)).collect()
        },
        {
            // The page's two markdown surfaces, which since T-344 are never
            // on screen together: the band's description block while the
            // zone reads a session, and a note in the zone, which is where
            // the band's rows went.
            let mut n = app_noted();
            if let Some(t) = n.board_mut().tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
                t.notes.push(note_meta(92, "tree", "local"));
            }
            n.remember_note(ulid_n(92), 1, Some(crate::peek::sanitize(&dirty_tail().join("\n"))));
            n.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
            let lines = sweep(&n);
            assert!(lines.iter().any(|l| l.contains("What changed")), "description on screen");
            n.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 4 };
            let note = sweep(&n);
            assert!(note.iter().any(|l| l.contains("in 2.4s")), "note on screen");
            lines.into_iter().chain(note).collect()
        },
        {
            // The table (T-1240): a row with two tags and a summary wears the
            // main tag's `▋` and the second's `▎`; its summary's bar is a
            // ground, no glyph.
            let mut b = fixture_tagged();
            if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
                t.notes.push(note_meta(90, "Fix OSC-11", "local"));
            }
            let mut table = app_graphite(b);
            table.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(SUMMARY_NOTE)));
            table.summary_pulses.clear();
            table.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
            let lines = sweep(&table);
            let row = lines.iter().find(|l| l.contains("Fix OSC-11")).expect("the row");
            assert!(row.starts_with("▋▎"), "both stripes ON SCREEN: {row}");
            assert!(row.contains(" 2/5 "), "the bar ON SCREEN: {row}");
            lines
        },
    ];
    // Two entries sweep a screen of their own besides the one they return:
    // the note editor over the board, and the ticket page's second markdown
    // surface.
    assert_eq!(swept.borrow().len(), screens.len() + 2, "one grid per swept screen");
    let on_perimeter = |frames: &[ratatui::layout::Rect], x: u16, y: u16| {
        frames.iter().any(|r| {
            let inside = x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
            let edge = x == r.x || x == r.x + r.width - 1 || y == r.y || y == r.y + r.height - 1;
            inside && edge
        })
    };
    let mut framed = 0usize;
    for (buf, frames, mascot, qr) in swept.borrow().iter() {
        framed += frames.len();
        let area = buf.area();
        for y in 0..area.height {
            for x in 0..area.width {
                for ch in buf[(x, y)].symbol().chars() {
                    let cp = ch as u32;
                    if !(0x2500..=0x259F).contains(&cp) {
                        continue;
                    }
                    // The tag stripe ends on `▁` and hangs its second tag as
                    // `▀` (T-1159); the theme picker's tint ring is `▉▉`. `▎`
                    // belongs to description bars and a table row's second
                    // tag, and `▋` its main tag (T-1240); `░` is the tag picker's
                    // swatch for a tag with no colour (T-1184); frames,
                    // the mascot and the pairing QR keep their own
                    // position-scoped exceptions.
                    assert!(
                        ch == '▁'
                            || ch == '▀'
                            || ch == '▉'
                            || ch == '▎'
                            || ch == '▋'
                            || ch == '░'
                            || on_perimeter(frames, x, y)
                            || mascot.as_ref().is_some_and(|d| d.glyph(x, y) == Some(ch))
                            || qr.is_some_and(|r| {
                                ch == '▀' && r.contains(ratatui::layout::Position { x, y })
                            }),
                        "drawn-structure codepoint {ch:?} at {x},{y} off any dialog frame"
                    );
                }
            }
        }
    }
    assert!(framed >= 5, "the sweep must cover framed dialogs, or this law does not bite");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// An alarm card never demotes: with the cursor elsewhere, the failed card
/// keeps its err bar (bg paint), never dormant grey.
#[test]
fn test_alarm_never_dimmed() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    let buf = cells(&app, 120, 30);
    let lines = render(&app, 120, 30);
    let err = Color::Rgb(0xD5, 0x80, 0x9A);
    let y =
        lines.iter().position(|l| l.contains("Flaky e2e on runner")).expect("failed card rendered");
    // The bar became the tag channel (2026-09-01), so the err register lives
    // on the card's glyph — at full value, never dimmed, cursor elsewhere.
    let found = (0..120u16).any(|x| buf[(x, y as u16)].fg == err);
    assert!(found, "failed card lost its err register");
    assert!(
        (0..120u16).all(|x| buf[(x, y as u16)].bg != err),
        "the bar is the tag channel now; err must not paint it"
    );
}

/// A parked card's mark recedes with its bar. The sleeping `z` rides
/// `Register::Dormant` = `dim3`, one step under the grey the idle ring and
/// the spinner ride: on `dim2` it sat as loud as a live mark beside a bar
/// that had already faded to its Sleeping level (author 2026-09-02, "z is
/// low effort" — the colour was, not the letter). The goldens are text-only,
/// so this reads the cell.
#[test]
fn test_sleeping_mark_is_dormant() {
    let mut app = app_graphite(fixture(true));
    app.cursor_col = 0;
    let (dim2, dim3) = (app.theme.rest.dim2, app.theme.rest.dim3);
    let buf = cells(&app, 120, 30);
    let lines = render(&app, 120, 30);
    let y =
        lines.iter().position(|l| l.contains("Painted accent bar")).expect("T-7 rendered") as u16;
    let x = (0..120u16).find(|&x| buf[(x, y)].symbol() == "z").expect("sleeping card wears z");
    assert_eq!(buf[(x, y)].fg, dim3, "the sleeping mark rides the de-emphasis floor");
    assert_ne!(dim3, dim2, "or the floor is no step at all");
    // The rail says the same thing of the session itself.
    app.screen = Screen::Ticket { ticket: ulid_n(7), rail_idx: 0 };
    let buf = cells(&app, 120, 30);
    let lines = render(&app, 120, 30);
    let y = lines.iter().position(|l| l.contains("$ bash")).expect("rail row") as u16;
    let x = (0..120u16).find(|&x| buf[(x, y)].symbol() == "z").expect("rail wears z");
    assert_eq!(buf[(x, y)].fg, dim3, "the rail's sleeping mark is dormant too");
}

/// T-546: an agent woken and not yet asked anything sits at `Idle{Unknown}`,
/// and its card was a bare title — the same card as T-1, which has never had
/// an agent. It wears the idle ring on the grey ramp, where the `z` was.
#[test]
fn test_woken_agent_wears_the_idle_ring() {
    let mut board = fixture(false);
    board.sessions.push(session(
        21,
        ulid_n(2),
        SessionKind::Claude,
        SessionState::Idle { stop_reason: StopReason::Unknown },
    ));
    let mut app = app_graphite(board);
    app.cursor_col = 3;
    let lines = render(&app, 120, 30);
    let buf = cells(&app, 120, 30);
    let row = |title: &str| lines.iter().position(|l| l.contains(title)).expect(title);
    let y = row("Keymap validator");
    assert!(lines[y].contains("◦ Keymap validator"), "the woken card wears the ring: {}", lines[y]);
    let x = lines[y].find("◦").map(|b| lines[y][..b].chars().count()).expect("ring") as u16;
    assert_eq!(buf[(x, y as u16)].fg, app.theme.rest.dim2, "on the grey ramp, never the accent");
    let never = &lines[row("Decay treatments")];
    assert!(!never.contains("◦ Decay"), "a ticket with no agent still says nothing: {never}");
}

/// The done mark as a card row spells it, read and unread.
const DONE: &str = "✓";
const DONE_UNREAD: &str = "✔";

/// Mark `ticket` as having spoken since the cursor was on it — the entry the
/// scan would hold after a reply landed on a card the cursor was not on.
fn seed_spoke(app: &mut App, ticket: ulid::Ulid) {
    app.spoke.insert(
        ticket,
        crate::app::Spoke {
            session: uuid_n(0),
            kind: SessionKind::Claude,
            path: String::new(),
            key: 1,
            seen: 0,
            since_ms: 0,
            agy_reply: None,
        },
    );
}

/// T-739: a card's pull requests on its second line — one glyph and the
/// forge's own number per PR, newest first, right-aligned under the age —
/// sharing the line with a new reply, which is cut against it; past half
/// the width the oldest fold into a count. `news` shows it until the cursor
/// rests on the card; `off` leaves the branch mark alone.
#[test]
fn golden_board_prs_120() {
    use mesimon_core::command::PrItem;
    let path = write_transcript(
        "prs-reply",
        &reply_record("Fixed the OSC-11 race:\nthe query now runs once before raw mode."),
    );
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.scan_spoke();
    app.spoke.get_mut(&ulid_n(3)).expect("T-3 spoke").since_ms = 0;
    let pr = |ticket: u128, number: u64, forge: &str, state: &str, pipeline: &str| PrItem {
        ticket: ulid_n(ticket),
        forge: forge.into(),
        repo: "o/r".into(),
        number,
        url: format!("https://x/o/r/pull/{number}"),
        state: state.into(),
        pipeline: pipeline.into(),
        job: None,
        conflict: false,
        review: "none".into(),
        merged_oid: String::new(),
        deployed: Vec::new(),
        ..Default::default()
    };
    app.prs = vec![
        pr(3, 42, "github", "open", "failed"),
        pr(3, 7, "gitlab", "merged", "passed"),
        pr(5, 44, "github", "open", "running"),
        pr(5, 43, "github", "open", "passed"),
        pr(5, 41, "github", "merged", "none"),
        pr(5, 40, "github", "merged", "none"),
        pr(5, 39, "github", "merged", "none"),
        pr(3, 6, "gitlab", "open", "waiting"),
    ];
    // The sweep's first frame (T-747): `for_test` holds the clock there.
    let lines = render(&app, 120, 30);
    golden("board_prs_120x30", &lines);
    let under = |lines: &[String], title: &str| {
        let y = lines.iter().position(|l| l.contains(title)).expect(title);
        lines[y + 1].clone()
    };
    let t3 = under(&lines, "Fix OSC-11");
    assert!(t3.contains("Fixed the ~ ✗#42 ●!7 ◎!6"), "the reply is cut against the brief: {t3}");
    let t5 = under(&lines, "Grapheme truncation");
    assert!(t5.contains("◴#44 ◉#43 +3"), "the oldest fold into a count: {t5}");
    // `news`: the line stays until the cursor rests on the card, then goes;
    // a change brings it back.
    app.seed_pref(|p| p.card_prs = crate::prefs::CardPrs::News);
    assert!(under(&render(&app, 120, 30), "Grapheme truncation").contains("◴#44"));
    assert!(app.ack_prs(ulid_n(5)));
    assert!(!under(&render(&app, 120, 30), "Grapheme truncation").contains("#44"), "seen");
    app.prs[2].pipeline = "failed".into();
    assert!(
        under(&render(&app, 120, 30), "Grapheme truncation").contains("✗#44"),
        "changed: news again"
    );
    // `off`: nothing on the card.
    app.seed_pref(|p| p.card_prs = crate::prefs::CardPrs::Off);
    assert!(!render(&app, 120, 30).iter().any(|l| l.contains("#44")));
    std::fs::remove_file(&path).ok();
}

/// T-797: a closed PR stays off a card whose other PR carries the work, and
/// is the card's line on a ticket whose PRs are all closed, struck and
/// worded `closed`; the ticket page lists it with no pipeline's words.
#[test]
fn a_closed_pr_is_on_the_card_only_where_every_pr_is_closed() {
    use mesimon_core::command::PrItem;
    let mut app = app_prs();
    let pr = |ticket: u128, number: u64, state: &str, pipeline: &str| PrItem {
        ticket: ulid_n(ticket),
        forge: "github".into(),
        repo: "o/r".into(),
        number,
        url: format!("https://github.com/o/r/pull/{number}"),
        state: state.into(),
        pipeline: pipeline.into(),
        job: None,
        conflict: false,
        review: "none".into(),
        merged_oid: String::new(),
        deployed: Vec::new(),
        ..Default::default()
    };
    app.prs = vec![
        pr(5, 44, "closed", "failed"),
        pr(5, 43, "merged", "passed"),
        pr(3, 42, "closed", "none"),
    ];
    let lines = render(&app, 120, 30);
    let under = |title: &str| {
        let y = lines.iter().position(|l| l.contains(title)).expect(title);
        lines[y + 1].clone()
    };
    let t5 = under("Grapheme trunca");
    assert!(t5.contains("●#43") && !t5.contains("#44"), "the merged one alone: {t5}");
    let t3 = under("Fix OSC-11");
    assert!(t3.contains("closed") && t3.contains("⊘#42"), "every PR closed: {t3}");
    app.screen = crate::app::Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let page = render(&app, 120, 30).join("\n");
    assert!(page.contains("⊘ PR #44 closed"), "{page}");
    assert!(!page.contains("pipeline failed"), "a closed PR's pipeline is not said: {page}");
    assert!(page.contains("● PR #43 merged"), "{page}");
}

/// T-788: the cursor card's pull-request line wears the card's band, the
/// same surface as the title row above it, edge to edge.
#[test]
fn the_cursor_cards_pr_line_wears_the_cards_band() {
    let mut app = app_graphite(fixture(false));
    let ticket = app.selected_ticket().expect("a cursor card").clone();
    app.prs = vec![pr_on(ticket.id)];
    let buf = cells(&app, 120, 30);
    let rows = render(&app, 120, 30);
    let y = rows.iter().position(|r| r.contains("!7")).expect("the PR line");
    let band = app.theme.selected_bg.expect("graphite paints a selection");
    let x = rows[y][..rows[y].find("!7").expect("!7")].chars().count() as u16;
    assert_eq!(buf[(x, y as u16)].bg, band, "the number sits on the band");
    assert_eq!(buf[(x - 4, y as u16)].bg, band, "and so does the room before it");
}

/// One open pull request on `ticket`, as the forge reported it.
fn pr_on(ticket: ulid::Ulid) -> mesimon_core::command::PrItem {
    mesimon_core::command::PrItem {
        ticket,
        forge: "gitlab".into(),
        repo: "o/r".into(),
        number: 7,
        url: "https://x/o/r/-/merge_requests/7".into(),
        state: "open".into(),
        pipeline: "passed".into(),
        job: None,
        conflict: false,
        review: "none".into(),
        merged_oid: String::new(),
        deployed: Vec::new(),
        ..Default::default()
    }
}

/// T-794: where no reply holds it, the pull-request line says what the
/// newest open PR is at in the room left of its marks — a running
/// pipeline's job by name, a failure's, a conflict, a review — and the
/// words are the dialog's click too. A new reply keeps the line; an open
/// card, whose reply is drawn whole, gives it back.
#[test]
fn a_cards_pr_line_says_what_the_newest_pr_is_at() {
    let under = |app: &App, title: &str| {
        let lines = render(app, 120, 30);
        let y = lines.iter().position(|l| l.contains(title)).expect(title);
        lines[y + 1].clone()
    };
    let mut app = app_graphite(fixture(false));
    let mut pr = pr_on(ulid_n(5));
    pr.pipeline = "running".into();
    pr.job = Some("build-linux".into());
    let mut merged = pr_on(ulid_n(5));
    (merged.number, merged.state, merged.pipeline) = (6, "merged".into(), "failed".into());
    app.prs = vec![merged, pr.clone()];
    let line = under(&app, "Grapheme truncation");
    assert!(line.contains("build-linux      ✗!6 ◴!7"), "the open PR's running job: {line}");
    // Each other word the PR can be at, cut against the marks.
    let wide = |app: &App| {
        let lines = render(app, 300, 30);
        let y = lines.iter().position(|l| l.contains("Grapheme truncation")).expect("T-5");
        lines[y + 1].clone()
    };
    assert!(wide(&app).contains("build-linux "), "{}", wide(&app));
    app.prs[1].pipeline = "running".into();
    app.prs[1].job = None;
    assert!(wide(&app).contains("running "), "{}", wide(&app));
    (app.prs[1].pipeline, app.prs[1].job) = ("failed".into(), Some("test-linux".into()));
    app.prs[1].review = "changes_requested".into();
    assert!(wide(&app).contains("failed: test-linux ∙ chan~  ✗!6 ✗!7"), "{}", wide(&app));
    (app.prs[1].pipeline, app.prs[1].job, app.prs[1].conflict) = ("passed".into(), None, true);
    (app.prs[1].state, app.prs[1].review) = ("draft".into(), "none".into());
    assert!(wide(&app).contains("conflicts ∙ draft  "), "{}", wide(&app));
    // A cancelled run is its own quiet word, under the hollow ring (T-800).
    (app.prs[1].pipeline, app.prs[1].job, app.prs[1].conflict) =
        ("cancelled".into(), Some("deploy".into()), false);
    app.prs[1].state = "open".into();
    let line = wide(&app);
    assert!(line.contains("cancelled: deploy ") && line.contains("✗!6 ◯!7"), "{line}");
    // No open PR: the newest, merged — its mark says so — says where it
    // went.
    app.prs.retain(|p| p.number == 6);
    (app.prs[0].pipeline, app.prs[0].deployed) = ("passed".into(), vec!["staging".into()]);
    assert!(wide(&app).contains("in staging  "), "{}", wide(&app));
    // The words open the dialog, as the marks do.
    app.prs = vec![pr];
    let lines = render(&app, 120, 30);
    let at = spot_of(&lines, "build-linux");
    click(&mut app, at);
    assert!(matches!(app.mode, Mode::PullRequests { ticket, .. } if ticket == ulid_n(5)));

    // A new reply holds the line: the marks alone beside it.
    let path = write_transcript("pr-words", &reply_record("Rebased onto main, tests green."));
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.scan_spoke();
    app.spoke.get_mut(&ulid_n(3)).expect("T-3 spoke").since_ms = 0;
    let mut pr = pr_on(ulid_n(3));
    (pr.pipeline, pr.job) = ("running".into(), Some("build-linux".into()));
    app.prs = vec![pr];
    let line = under(&app, "Fix OSC-11");
    assert!(line.contains("Rebased") && !line.contains("build"), "the reply's: {line}");
    // Open, the reply is drawn whole and the line is the PR's again.
    (app.cursor_col, app.cursor_row, app.peek) = (1, Some(0), true);
    let lines = render(&app, 120, 30);
    assert!(
        lines.iter().any(|l| l.contains("build-li") && l.contains("!7")),
        "the open card's last line: {lines:#?}"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-803: a passed pipeline is news for a few seconds after the board saw
/// it turn, then only its mark says it; one already passed when the board
/// first saw it never says it; a failure stays. The card names the last
/// environment the merge reached, the page every one.
#[test]
fn a_cards_passed_is_news_for_a_beat_and_deployed_reads_in_env() {
    let under = |app: &App| {
        let lines = render(app, 300, 30);
        let y = lines.iter().position(|l| l.contains("Grapheme truncation")).expect("T-5");
        lines[y + 1].clone()
    };
    let mut app = app_graphite(fixture(false));
    app.now = || 1_000_000;
    // First sight, already passed: nothing changed in front of the person.
    app.take_prs(vec![pr_on(ulid_n(5))]);
    assert!(under(&app).contains("◉!7") && !under(&app).contains("passed"), "{}", under(&app));
    // It runs, then passes: `passed` for a beat.
    let mut running = pr_on(ulid_n(5));
    running.pipeline = "running".into();
    app.take_prs(vec![running.clone()]);
    app.take_prs(vec![pr_on(ulid_n(5))]);
    assert!(
        {
            let l = under(&app);
            l.contains("passed") && l.contains("◉!7")
        },
        "{}",
        under(&app)
    );
    app.now = || 1_004_900;
    assert!(
        {
            let l = under(&app);
            l.contains("passed") && l.contains("◉!7")
        },
        "still news: {}",
        under(&app)
    );
    app.now = || 1_005_000;
    assert!(!under(&app).contains("passed"), "gone: {}", under(&app));
    assert!(under(&app).contains("◉!7"), "the mark stays: {}", under(&app));
    // A later snapshot drops the spent entry.
    app.take_prs(vec![pr_on(ulid_n(5))]);
    assert!(app.pr_passed.is_empty());
    // A failure stays for as long as it holds.
    let mut failed = pr_on(ulid_n(5));
    failed.pipeline = "failed".into();
    app.take_prs(vec![failed.clone()]);
    app.now = || 9_000_000;
    app.take_prs(vec![failed]);
    assert!(
        {
            let l = under(&app);
            l.contains("failed") && l.contains("✗!7")
        },
        "{}",
        under(&app)
    );
    // Merged into two environments: the card says the last, the page both.
    let mut merged = pr_on(ulid_n(5));
    merged.state = "merged".into();
    merged.deployed = vec!["staging".into(), "production".into()];
    app.take_prs(vec![merged]);
    assert!(under(&app).contains("in production  "), "{}", under(&app));
    assert!(!under(&app).contains("staging"), "{}", under(&app));
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let page = render(&app, 160, 40).join("\n");
    assert!(page.contains("pipeline passed ∙ in staging, production"), "{page}");
}

/// T-829: an open card with everything to say reads in the order a person
/// asks of it, one place per kind: what the agent said, how far along it
/// is, what it is doing now and beside whom, where the work goes — the
/// merge train's ask before the pull request's words, its marks under the
/// age — and last what the ticket is, its tags and key.
#[test]
fn golden_open_card_reads_in_order_120() {
    let dir = std::env::temp_dir().join(format!("msmn-order-golden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("transcript dir");
    let path = dir.join("t.jsonl");
    std::fs::write(
        &path,
        "{\"uuid\":\"u1\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\
         \"text\":\"Fixed the OSC-11 race: the query now runs once before raw mode.\"}]}}\n\
         {\"uuid\":\"u2\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\
         \"input\":{\"command\":\"cargo test -p mesimon-tui\",\"description\":\"Run the golden tests\"}}]}}\n",
    )
    .expect("transcript");
    let mut b = fixture_tagged();
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("session 31").transcript_path =
        Some(path.to_string_lossy().into_owned());
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "Fix OSC-11", "local"));
    }
    let mut app = app_graphite(b);
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(SUMMARY_NOTE)));
    app.summary_pulses.clear();
    app.prs = vec![pr_on(ulid_n(3))];
    app.pending = vec![mesimon_core::command::Pending {
        action: mesimon_core::command::PendingAction::Rebase,
        ..pending_ask(3, &["T-4"])
    }];
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.peek = true;
    let lines = render(&app, 120, 30);
    let title = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("T-3");
    let order: Vec<usize> =
        ["Fixed the OSC-11", "[ ] add the e2e", "Run the golden tests", "$ bash", "!7", "BUG"]
            .iter()
            .map(|n| meta_row(&lines, title, n))
            .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}:\n{}", lines.join("\n"));
    let ship = &lines[order[4]];
    assert!(ship.contains("rebase ask ∙"), "the train's ask leads the PR row: {ship:?}");
    assert!(!lines[title + 1..order[0]].iter().any(|l| l.contains("rebase")), "not at the top");
    golden("board_open_card_order_120x30", &lines);
    let _ = std::fs::remove_dir_all(&dir);
}

/// T-789, T-829: an open card draws its pull-request line under the reply,
/// the boxes and the sessions and over the ticket's key, without taking a
/// row from any of them; and it still opens the dialog on a click there.
#[test]
fn an_open_cards_pr_line_sits_over_the_key() {
    let card_rows = |app: &App| {
        let lines = render(app, 120, 30);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("T-3");
        // T-3 is the first card of IN PROGRESS: its rows run to the blank.
        let col = |l: &String| l.chars().skip(30).take(30).collect::<String>();
        let rows: Vec<String> =
            lines[y..].iter().map(col).take_while(|r| !r.trim().is_empty()).collect();
        (y, rows)
    };
    // The reply: two rows, the line or not.
    let path = write_transcript(
        "pr-last",
        &reply_record("one one one one one\ntwo two two two two\nthree three three\nfour four four\nfive five"),
    );
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    (app.cursor_col, app.cursor_row, app.peek) = (1, Some(0), true);
    let words = |rows: &[String]| {
        rows.iter()
            .filter(|r| ["one", "two", "three", "four", "five"].iter().any(|w| r.contains(w)))
            .count()
    };
    assert_eq!(words(&card_rows(&app).1), 2, "two reply rows: {:?}", card_rows(&app).1);
    app.prs = vec![pr_on(ulid_n(3))];
    let (y, rows) = card_rows(&app);
    assert_eq!(words(&rows), 2, "the reply keeps its rows: {rows:?}");
    assert!(!rows[1].contains("!7"), "not on line 2 while open: {rows:?}");
    let n = rows.len();
    assert!(rows[n - 2].contains("!7"), "the line, then the key: {rows:?}");
    assert!(rows[n - 1].trim_end().ends_with("T-3"), "the key is last: {rows:?}");
    // Its click is the dialog's, on the row it moved to.
    let at = spot_of(&render(&app, 120, 30)[y..], "!7");
    click(&mut app, (at.0, at.1 + y as u16));
    assert!(matches!(app.mode, Mode::PullRequests { .. }), "the click opened {:?}", app.mode);
    // Closed, it is line 2 again.
    (app.mode, app.peek) = (Mode::Normal, false);
    let (_, rows) = card_rows(&app);
    assert!(rows[1].contains("!7"), "line 2 at rest: {rows:?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));

    // The summary: two boxes and the fold, the line or not.
    let mut app = app_summary();
    app.peek = true;
    let boxes = |rows: &[String]| rows.iter().filter(|r| r.contains("[ ]")).count();
    assert_eq!(boxes(&card_rows(&app).1), 2);
    app.prs = vec![pr_on(ulid_n(3))];
    let (_, rows) = card_rows(&app);
    assert_eq!(boxes(&rows), 2, "the summary keeps its rows: {rows:?}");
    let fold = rows.iter().position(|r| r.contains("more")).expect("the fold");
    let line = rows.iter().position(|r| r.contains("!7")).expect("the line");
    assert!(fold < line, "the fold, then the line: {rows:?}");
}

/// T-720: a resting card whose agent said something the person has not
/// been on the card for shows those words, one line under its title, in the
/// quiet ink. Seen, opened, under the cursor or switched off, it is gone.
#[test]
fn a_resting_card_shows_its_agents_new_reply_under_its_title() {
    let path = write_transcript(
        "fresh-reply",
        &reply_record("Fixed the OSC-11 race:\nthe query now runs once before raw mode."),
    );
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.scan_spoke();
    // Past the reveal: the row stands whole.
    app.spoke.get_mut(&ulid_n(3)).expect("T-3 spoke").since_ms = 0;
    let row = |app: &App| {
        let lines = render(app, 120, 30);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("T-3");
        (y, lines[y + 1].clone())
    };
    golden("board_new_reply_120x30", &render(&app, 120, 30));
    let (y, under) = row(&app);
    // From T-3's column on: the cursor card beside it is open (T-1132).
    let words = &under[under.find("Fixed").unwrap_or(0)..];
    assert!(
        words.starts_with("Fixed the OSC-11 race:") && under.ends_with('~'),
        "one line, cut to the card: {under:?}"
    );
    let buf = cells(&app, 120, 30);
    let line = &render(&app, 120, 30)[y + 1];
    let x = line[..line.find("Fixed").expect("words")].chars().count() as u16;
    assert_eq!(buf[(x, (y + 1) as u16)].fg, app.theme.rest.dim2, "the quiet ink, never louder");
    assert!(!app.animating(), "a settled row asks for no frames");

    // Seen: the cursor was on the card.
    let e = app.spoke.get_mut(&ulid_n(3)).expect("T-3 spoke");
    e.seen = e.key;
    assert!(!row(&app).1.contains("Fixed the OSC"), "a seen reply leaves the card");
    let e = app.spoke.get_mut(&ulid_n(3)).expect("T-3 spoke");
    e.seen = 0;
    assert!(row(&app).1.contains("Fixed the OSC"));

    // The switch off: every resting card keeps to its one line.
    app.seed_pref(|p| p.new_replies = false);
    assert!(!row(&app).1.contains("Fixed the OSC"), "off is off");
    app.seed_pref(|p| p.new_replies = true);

    // An open card draws the reply whole, never twice.
    app.peek_all = true;
    let lines = render(&app, 120, 30);
    assert_eq!(lines.iter().filter(|l| l.contains("Fixed the OSC-11 race")).count(), 1);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-783: what went between the crown and an agent rides the receiving
/// card's line under its title, as a new reply does: the crown's ask on the
/// worker's card behind the crown's mark, the wake's news on the crown's.
/// The header counts the boards this one reaches (T-733, T-878), quietly
/// after the workflow word, and while words have just gone between the
/// crowns the count gives way to what happened, in the crown's tint; a
/// refusal in the plain ink. The word's cell is every board's bolt end.
#[test]
fn the_header_counts_linked_boards_and_lights_what_words_did() {
    use crate::app::boards::LinkLit;
    use mesimon_core::command::LinkView;
    let mut b = fixture(false);
    b.crown = Some(ulid_n(3));
    let mut app = app_graphite(b);
    app.links = vec![
        LinkView { name: "relay".into(), path: "/code/relay".into() },
        LinkView { name: "site".into(), path: "/code/site".into() },
    ];
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains(" ∙ 2 boards"), "{:?}", lines[0]);
    assert!(!lines[0].contains("relay") && !lines[0].contains("site"), "{:?}", lines[0]);
    golden("board_links_120x30", &lines);
    let spots = app.spots.borrow().links.clone();
    assert_eq!(
        spots.iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>(),
        ["relay", "site"],
        "every board's bolt end"
    );
    let (_, x, y) = spots[0].clone();
    assert_eq!(y, 0, "on the header row");
    assert_eq!(lines[0].chars().nth(x as usize), Some('2'), "{:?}", lines[0]);
    assert_eq!(spots[1].1, x, "one word, one end");

    // One board is one board.
    app.links.truncate(1);
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains(" ∙ 1 board") && !lines[0].contains("boards"), "{:?}", lines[0]);
    app.links.push(LinkView { name: "site".into(), path: "/code/site".into() });

    // Lit: the count becomes the words, in the crown's tint.
    app.link_lit = Some(LinkLit {
        board: "relay".into(),
        words: "sent ask to relay".into(),
        refused: false,
        seen: (app.now)(),
    });
    let lines = render(&app, 120, 30);
    let bolt = crate::glyphs::bolt(app.theme.glyph_tier());
    assert!(lines[0].contains(&format!(" ∙ {bolt} sent ask to relay")), "{:?}", lines[0]);
    assert!(!lines[0].contains("boards") && !lines[0].contains("site"), "{:?}", lines[0]);
    let buf = cells(&app, 120, 30);
    let x = lines[0].find("sent ask").unwrap();
    let x = lines[0][..x].chars().count() as u16;
    assert_eq!(buf[(x, 0)].fg, app.theme.crown_text().fg.expect("tint"), "the crown's tint");
    // A refusal lights in the plain ink.
    app.link_lit = Some(LinkLit {
        board: "relay".into(),
        words: "relay is not open".into(),
        refused: true,
        seen: (app.now)(),
    });
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains(&format!("{bolt} relay is not open")), "{:?}", lines[0]);
    let buf = cells(&app, 120, 30);
    let x = lines[0].find("relay is").unwrap();
    let x = lines[0][..x].chars().count() as u16;
    assert_eq!(buf[(x, 0)].fg, app.theme.base().fg.expect("base"));
    // A row too tight for the word drops it whole and keeps the rest.
    let lines = render(&app, 60, 30);
    assert!(!lines[0].contains("relay"), "{:?}", lines[0]);
    assert!(lines[0].contains("BOARD"), "{:?}", lines[0]);
}

#[test]
fn a_resting_card_shows_what_went_between_it_and_the_crown() {
    use mesimon_core::command::CrownSaid;
    let mut b = fixture(false);
    b.crown = Some(ulid_n(3));
    let mut app = app_graphite(b);
    (app.cursor_col, app.cursor_row) = (3, Some(0));
    let said = |ticket, words: &str| (ticket, CrownSaid { ticket, words: words.into(), at_ms: 1 });
    app.crown_said = [
        said(ulid_n(5), "Rebase onto main and rerun cargo ut."),
        said(ulid_n(3), "T-5 finished its turn (merge_state clean, merge: crown)"),
    ]
    .into();
    let under = |app: &App, title: &str| {
        let lines = render(app, 120, 30);
        let y = lines.iter().position(|l| l.contains(title)).expect(title);
        lines[y + 1].clone()
    };
    golden("board_crown_said_120x30", &render(&app, 120, 30));
    let mark = crate::glyphs::crown(app.theme.glyph_tier());
    // T-3 and T-5 head neighbouring columns, so one screen row holds both.
    let row = under(&app, "Grapheme truncation");
    assert!(
        row.contains(&format!("{mark} Rebase onto main")),
        "the words, behind its mark: {row:?}"
    );
    assert!(row.contains("  T-5 finished its turn"), "the crown's news, bare: {row:?}");
    // In the crown's tint, quieter than a title wears it.
    let y = render(&app, 120, 30).iter().position(|l| l.contains("Rebase onto")).expect("row");
    let buf = cells(&app, 120, 30);
    let ink = |word: &str| {
        let x = row[..row.find(word).expect(word)].chars().count() as u16;
        buf[(x, y as u16)].fg
    };
    let quiet = app.theme.crown_quiet();
    assert_eq!((ink("Rebase"), ink("T-5 finished")), (quiet, quiet), "both in the crown's ink");
    assert_ne!(quiet, app.theme.crown_text().fg.expect("tint"), "under a title's weight");
    assert_ne!(quiet, app.theme.rest.dim2, "and never a reply's grey");
    assert!(!app.animating(), "a settled row asks for no frames");

    // Seen: the cursor rested on the card.
    app.crown_said_seen.insert(ulid_n(5), 1);
    assert!(!under(&app, "Grapheme truncation").contains("Rebase"));
    // The cursor card shows it open or not at all.
    (app.cursor_col, app.cursor_row) = (1, Some(0));
    assert!(!render(&app, 120, 30).iter().any(|l| l.contains("T-5 finished")));
}

/// T-720: the new reply fades in left to right as it arrives — nothing
/// written on its first frame, its head before its tail midway — and the
/// board asks for frames while it does.
#[test]
fn a_new_reply_fades_in_left_to_right() {
    let path = write_transcript("fresh-reveal", &reply_record("Rebased onto main, tests green."));
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.scan_spoke();
    let under = |app: &App| {
        let lines = render(app, 120, 30);
        let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("T-3");
        lines[y + 1].clone()
    };
    let now = mesimon_core::clock::now_ms();
    app.spoke.get_mut(&ulid_n(3)).expect("T-3 spoke").since_ms = now;
    assert!(app.animating(), "the reveal wants frames");
    assert!(!under(&app).contains("Rebased"), "nothing written on the first frame");
    app.spoke.get_mut(&ulid_n(3)).expect("T-3 spoke").since_ms =
        now - crate::theme::REPLY_REVEAL_MS / 2;
    let mid = under(&app);
    assert!(mid.contains("Reb") && !mid.contains("green."), "head first: {mid:?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The done mark on T-5's row (the finished agent in `review`): its glyph
/// and its colour.
fn done_mark(app: &App) -> (String, ratatui::style::Color) {
    let buf = cells(app, 120, 30);
    let lines = render(app, 120, 30);
    let y = lines.iter().position(|l| l.contains("Grapheme")).expect("T-5") as u16;
    let x0 = lines[y as usize].find("Grapheme").expect("title") as u16;
    // The glyph is two cells left of the title, in T-5's own column.
    let x = (0..x0)
        .rev()
        .find(|&x| matches!(buf[(x, y)].symbol(), DONE | DONE_UNREAD))
        .expect("T-5 wears a done mark");
    (buf[(x, y)].symbol().to_string(), buf[(x, y)].fg)
}

/// T-173: the done mark decays once seen. While the reply it stands for is
/// one the cursor has not been on the card for it is the heavy `✔` in the
/// calm register; once it has, the thin `✓` on the grey ramp — shape and
/// loudness both step, no cell spent. The cursor card is always seen.
#[test]
fn test_done_mark_decays_once_seen() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    let calm = app.theme.calm;
    let grey = app.theme.rest.dim2;
    assert_ne!(calm, grey, "or the decay is no step at all");
    assert_eq!(done_mark(&app), (DONE.into(), grey), "nothing unread: thin, on the grey ramp");
    seed_spoke(&mut app, ulid_n(5));
    assert_eq!(done_mark(&app), (DONE_UNREAD.into(), calm), "unread: heavy, calm");
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    assert_eq!(done_mark(&app).0, DONE, "the cursor card is seen as it is drawn");
    // Every flavor keeps the colour step: the two are different tokens by law.
    for flavor in Flavor::ALL {
        let mut app = App::for_test(fixture(false), Theme::new(flavor, Profile::TrueColor));
        app.cursor_col = 1;
        let before = done_mark(&app).1;
        seed_spoke(&mut app, ulid_n(5));
        assert_ne!(done_mark(&app).1, before, "{flavor:?}: unread must look different");
    }
    // Mono has no colour and no heavier `+`: the mark reads `+` either way.
    let mut mono = App::for_test(fixture(false), Theme::new(Flavor::Graphite, Profile::Mono));
    mono.cursor_col = 1;
    seed_spoke(&mut mono, ulid_n(5));
    let row = render(&mono, 120, 30).into_iter().find(|l| l.contains("Grapheme")).expect("T-5");
    assert!(row.contains("+ Grapheme"), "{row:?}");
}

/// A sampled checkout for the header (T-124), tracking `origin/main`.
fn git_state(
    branch: &str,
    ahead: u32,
    behind: u32,
    changed: u32,
) -> mesimon_core::command::RepoGit {
    mesimon_core::command::RepoGit {
        sampled: true,
        branch: branch.into(),
        upstream: Some("origin/main".into()),
        ahead,
        behind,
        changed,
        ..Default::default()
    }
}

/// The board's own checkout on the header (T-124): the branch, the arrows and
/// the change count after the breadcrumb, with the offer still at the right
/// edge. Fetch is no longer a menu row.
#[test]
fn golden_git_120() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    app.force_update_ready();
    golden("board_git_120x30", &render(&app, 120, 30));
    app.mode = Mode::Menu { idx: 0 };
    let menu = render(&app, 120, 30);
    for removed in ["Fetch origin", "All keys on this screen", "Add a column"] {
        assert!(!menu.iter().any(|l| l.contains(removed)), "{removed}: {menu:?}");
    }
}

/// Nothing until a sample lands; then only what is out of sync is said —
/// a clean branch in sync is the branch name and nothing more.
#[test]
fn test_git_clause_is_silent_until_sampled_and_quiet_in_sync() {
    let app = app_graphite(fixture(false));
    let head = &render(&app, 120, 30)[0];
    assert!(!head.contains('⎇'), "unsampled draws nothing: {head:?}");
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 0, 0, 0);
    let head = &render(&app, 120, 30)[0];
    // The clause is facts and nothing else: no key rides it since T-305, and
    // the terminal's `!` never did — it was there for a day (T-273) and `?`
    // is its one home (T-277).
    assert!(head.contains("kanban-tui ⎇ main   7 tickets"), "{head:?}");
    assert!(!head.contains("terminal"), "{head:?}");
    app.git = git_state("main", 0, 3, 0);
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ main ↓3   7 tickets"), "{head:?}");
    app.git = git_state("main", 1, 0, 2);
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ main ↑1 ∙ 2 changed   7 tickets"), "{head:?}");
    // Detached: the short oid stands in for the name, no arrows without an upstream.
    app.git = mesimon_core::command::RepoGit {
        detached: true,
        upstream: None,
        ..git_state("a1b2c3d", 0, 0, 1)
    };
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ a1b2c3d ∙ 1 changed   7 tickets"), "{head:?}");
}

/// The offer has first claim on the row. The clause gives its parts up in
/// order — the name down to its floor, then the count — and the arrows are
/// never cut; when even the floor will not fit it stands aside whole.
#[test]
fn test_git_clause_gives_way_to_the_offer() {
    let long = "msmn/T-124-git-status-pull-push-indication";
    assert_eq!(long.width(), 42);
    let mut app = app_graphite(fixture(false));
    app.git = git_state(long, 1, 0, 3);
    app.force_release_available("v0.1.0-alpha.5");
    let head = &render(&app, 160, 30)[0];
    assert!(head.contains(&format!("⎇ {long} ↑1 ∙ 3 changed   7 tickets")), "{head:?}");
    assert!(head.ends_with("◦ v0.1.0-alpha.5 available (esc)"), "{head:?}");
    // The name is what gives first, and the count rides its truncation down.
    let head = &render(&app, 110, 30)[0];
    assert!(head.contains("~ ↑1 ∙ 3 changed   7 tickets"), "the count outlives it: {head:?}");
    let head = &render(&app, 100, 30)[0];
    assert!(head.ends_with("◦ v0.1.0-alpha.5 available (esc)"), "the offer stays: {head:?}");
    assert!(head.contains("⎇ msmn/T-124"), "the name is kept to its floor: {head:?}");
    assert!(head.contains("~ ↑1   7 tickets"), "the arrow rides the cut name: {head:?}");
    assert!(!head.contains("changed"), "the count goes next: {head:?}");
    let head = &render(&app, 90, 30)[0];
    assert!(head.ends_with("◦ v0.1.0-alpha.5 available (esc)"), "the offer stays: {head:?}");
    assert!(!head.contains('⎇'), "below the floor the clause stands aside whole: {head:?}");
    // With no offer the clause has the row: the name gives a little and the
    // count stays, because the name is still above its floor.
    let mut app = app_graphite(fixture(false));
    app.git = git_state(long, 1, 0, 3);
    let head = &render(&app, 100, 30)[0];
    assert!(
        head.contains("⎇ msmn/T-124-git-status-pull-push-indicat~ ↑1 ∙ 3 changed   7 tickets"),
        "{head:?}"
    );
}

/// The ASCII tier spells the clause with the card's own fallbacks.
#[test]
fn test_git_clause_has_an_ascii_spelling() {
    let mut app = App::for_test(fixture(false), Theme::new(Flavor::Graphite, Profile::Mono));
    app.git = git_state("main", 2, 1, 3);
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("& main ^2 v1 ∙ 3 changed"), "{head:?}");
}

#[test]
fn golden_awake_120() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    app.seed_pref(|p| p.keep_awake = true);
    app.caffeinated = true;
    golden("board_awake_120x30", &render(&app, 120, 30));
    app.caffeinated = false;
    golden("board_awake_idle_120x30", &render(&app, 120, 30));
    app.cursor_row = None;
    app.header_focus = true;
    app.header_chip = HeaderChip::Awake;
    golden("board_awake_focused_120x30", &render(&app, 120, 30));
}

#[test]
fn wake_indicator_visibility_follows_preference_on_every_screen() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    for screen in [Screen::Board, Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 }] {
        app.screen = screen;
        for held in [true, false] {
            app.caffeinated = held;
            app.seed_pref(|p| p.keep_awake = false);
            let off = render(&app, 120, 30)[0].clone();
            assert!(!off.contains('☕') && !off.contains('☾'), "disabled: {off}");
            app.seed_pref(|p| p.keep_awake = true);
            let mark = if held { "☕️" } else { "☾" };
            let on = render(&app, 120, 30)[0].clone();
            let label =
                if matches!(app.screen, Screen::Board) { "7 tickets" } else { "kanban-tui" };
            assert!(on.contains(&format!("{label} {mark}")), "enabled: {on}");
        }
    }
}

#[test]
fn wake_activity_and_focus_never_move_the_header() {
    for profile in [Profile::TrueColor, Profile::Mono] {
        let mut app = App::for_test(fixture(false), Theme::new(Flavor::Graphite, profile));
        app.seed_pref(|p| p.keep_awake = true);
        app.git = git_state("main", 2, 1, 3);
        app.force_update_ready();
        app.resources.rss_measured = 1;
        app.resources.rss_bytes = 400 * 1024 * 1024;
        for w in [60, 80, 90, 100, 110, 120, 160] {
            app.caffeinated = false;
            app.header_focus = false;
            let idle = render(&app, w, 30)[0].clone();
            let idle_label = crate::glyphs::awake_label(app.theme.glyph_tier(), false);
            let active_label = crate::glyphs::awake_label(app.theme.glyph_tier(), true);
            let needle = format!("7 tickets {idle_label}");
            assert!(idle.contains(&needle), "missing idle glyph at {w}: {idle}");
            // A wide emoji contributes a blank continuation cell to the buffer dump.
            let continuation = if profile == Profile::Mono { "" } else { " " };
            let expected = idle
                .replacen(&needle, &format!("7 tickets {active_label}{continuation}"), 1)
                .trim_end()
                .to_string();
            app.caffeinated = true;
            assert_eq!(render(&app, w, 30)[0], expected, "activity shifted header at {w}");
            app.header_focus = true;
            app.header_chip = HeaderChip::Awake;
            assert_eq!(render(&app, w, 30)[0], expected, "focus shifted header at {w}");
        }
    }
}

#[test]
fn wake_indicator_has_ascii_states() {
    let mut app = App::for_test(fixture(false), Theme::new(Flavor::Graphite, Profile::Mono));
    app.seed_pref(|p| p.keep_awake = true);
    for (held, label) in [(true, "@"), (false, "z")] {
        app.caffeinated = held;
        let head = render(&app, 120, 30)[0].clone();
        assert!(head.contains(&format!("7 tickets {label}")), "{head:?}");
    }
}

#[test]
fn wake_indicator_is_quiet_and_focus_is_visible() {
    for flavor in Flavor::ALL {
        for held in [false, true] {
            let theme = Theme::new(flavor, Profile::TrueColor);
            let mut app = App::for_test(fixture(false), theme);
            app.seed_pref(|p| p.keep_awake = true);
            app.caffeinated = held;
            app.git = git_state("main", 2, 1, 3);
            let plain = cells(&app, 120, 30);
            let mark = if held { "☕️" } else { "☾" };
            let x = (0..120u16).find(|x| plain[(*x, 0)].symbol() == mark).unwrap();
            assert_eq!(
                plain[(x, 0)].fg,
                if held { app.theme.rest.base } else { app.theme.rest.dim3 }
            );
            app.header_focus = true;
            app.header_chip = HeaderChip::Awake;
            let focused = cells(&app, 120, 30);
            assert_ne!(
                plain[(x, 0)].style(),
                focused[(x, 0)].style(),
                "{flavor:?} cursor is invisible"
            );
            let selected_ink =
                if app.theme.selected_bg.is_some() { &app.theme.sel } else { &app.theme.rest };
            let expected = if held { selected_ink.base } else { selected_ink.dim3 };
            assert_eq!(focused[(x, 0)].fg, expected, "{flavor:?}, held={held}");
            if !held {
                assert_eq!(plain[(x + 1, 0)].symbol(), " ");
                assert_eq!(plain[(x + 1, 0)].fg, app.theme.rest.dim3);
                assert_eq!(focused[(x + 1, 0)].fg, expected);
            }
            for buf in [&plain, &focused] {
                assert_ne!(buf[(x, 0)].fg, app.theme.attn);
                assert_ne!(buf[(x, 0)].bg, app.theme.attn);
            }
            assert!(render(&app, 120, 30).last().unwrap().contains("enter keep awake settings"));
        }
    }
}

/// Remote Control's mark (T-641): nothing while off, `remote` while the
/// relay carries the board to paired browsers, `remote offline` while it is
/// on and unreachable — on the board after the ticket count and the awake
/// mark, and beside the breadcrumb on every other screen.
#[test]
fn remote_control_mark_follows_its_state_on_every_screen() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    for screen in [Screen::Board, Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 }] {
        app.screen = screen;
        let label = if matches!(app.screen, Screen::Board) { "7 tickets" } else { "kanban-tui" };
        app.control.enabled = false;
        app.control.connected = true;
        let off = render(&app, 120, 30)[0].clone();
        assert!(!off.contains("remote"), "off: {off}");
        app.control.enabled = true;
        let on = render(&app, 120, 30)[0].clone();
        assert!(on.contains(&format!("{label} ∙ remote")), "on: {on}");
        assert!(!on.contains("offline"), "on: {on}");
        app.control.connected = false;
        let away = render(&app, 120, 30)[0].clone();
        assert!(away.contains(&format!("{label} ∙ remote offline")), "offline: {away}");
        app.seed_pref(|p| p.keep_awake = true);
        app.caffeinated = false;
        let both = render(&app, 120, 30)[0].clone();
        assert!(both.contains(&format!("{label} ☾  ∙ remote offline")), "after awake: {both}");
        app.seed_pref(|p| p.keep_awake = false);
    }
}

/// Grey ramp only: reachable reads `base`, unreachable `dim3`, and neither
/// is ever the attention hue, in any flavor.
#[test]
fn remote_control_mark_is_never_attn() {
    for flavor in Flavor::ALL {
        let mut app = App::for_test(fixture(false), Theme::new(flavor, Profile::TrueColor));
        app.control.enabled = true;
        for connected in [true, false] {
            app.control.connected = connected;
            let buf = cells(&app, 120, 30);
            let x = (0..120u16)
                .find(|x| {
                    buf[(*x, 0)].symbol() == "r"
                        && (1..6).all(|i| {
                            buf[(*x + i, 0)].symbol() == &"remote"[i as usize..=i as usize]
                        })
                })
                .unwrap();
            let want = if connected { app.theme.rest.base } else { app.theme.rest.dim3 };
            assert_eq!(buf[(x, 0)].fg, want, "{flavor:?}, connected={connected}");
            assert_ne!(buf[(x, 0)].fg, app.theme.attn);
            assert_ne!(buf[(x, 0)].bg, app.theme.attn);
        }
    }
}

#[test]
fn golden_remote_control_120() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    app.control.enabled = true;
    app.control.connected = true;
    golden("board_remote_control_120x30", &render(&app, 120, 30));
    app.control.connected = false;
    golden("board_remote_control_offline_120x30", &render(&app, 120, 30));
}

/// The mark is a header chip (T-666): under the cursor it takes the awake
/// chip's selection, on its own ramp step, and the footer offers its door.
#[test]
fn golden_remote_control_focused_120() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    app.seed_pref(|p| p.keep_awake = true);
    app.control.enabled = true;
    app.control.connected = true;
    app.cursor_row = None;
    app.header_focus = true;
    app.header_chip = HeaderChip::Remote;
    let screen = render(&app, 120, 30);
    assert!(screen.last().unwrap().contains("enter remote control"), "{screen:?}");
    golden("board_remote_control_focused_120x30", &screen);
}

#[test]
fn remote_control_chip_focus_is_visible_and_never_attn() {
    for flavor in Flavor::ALL {
        for connected in [true, false] {
            let mut app = App::for_test(fixture(false), Theme::new(flavor, Profile::TrueColor));
            app.control.enabled = true;
            app.control.connected = connected;
            let plain = cells(&app, 120, 30);
            let x = (0..120u16)
                .find(|x| {
                    plain[(*x, 0)].symbol() == "r"
                        && (1..6).all(|i| {
                            plain[(*x + i, 0)].symbol() == &"remote"[i as usize..=i as usize]
                        })
                })
                .unwrap();
            app.header_focus = true;
            app.header_chip = HeaderChip::Remote;
            let focused = cells(&app, 120, 30);
            assert_ne!(plain[(x, 0)].style(), focused[(x, 0)].style(), "{flavor:?} invisible");
            let ink =
                if app.theme.selected_bg.is_some() { &app.theme.sel } else { &app.theme.rest };
            let want = if connected { ink.base } else { ink.dim3 };
            assert_eq!(focused[(x, 0)].fg, want, "{flavor:?}, connected={connected}");
            assert_ne!(focused[(x, 0)].fg, app.theme.attn);
            assert_ne!(focused[(x, 0)].bg, app.theme.attn);
            // The separator before it is not part of the chip.
            assert_eq!(plain[(x - 2, 0)].style(), focused[(x - 2, 0)].style());
        }
    }
}

/// The board's merge workflow (T-811): ` ∙ merge train` while the train is armed
/// on a main board, nothing with it off, ` ∙ pull requests` on a board that
/// merges through them and ` ∙ pull requests offline` while the forge is
/// not read. On the board alone.
#[test]
fn golden_workflow_mark_120() {
    use mesimon_core::board::MergeInto;
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    assert!(!render(&app, 120, 30)[0].contains(" ∙ merge train"), "main, train off: nothing");
    app.automation.merge_train = true;
    let train = render(&app, 120, 30);
    assert!(train[0].contains("tickets ∙ merge train"), "{}", train[0]);
    golden("board_workflow_train_120x30", &train);
    app.board_mut().merge_into = MergeInto::PullRequests;
    let prs = render(&app, 120, 30);
    assert!(prs[0].contains("tickets ∙ pull requests") && !prs[0].contains("train"), "{}", prs[0]);
    golden("board_workflow_pull_requests_120x30", &prs);
    app.automation.merge_train = false;
    assert_eq!(render(&app, 120, 30)[0], prs[0], "the train's arming is not the PR board's word");
    app.forge.trouble = Some("github.com: gh is not signed in".into());
    let offline = render(&app, 120, 30);
    assert!(offline[0].contains("∙ pull requests offline"), "{}", offline[0]);
    golden("board_workflow_offline_120x30", &offline);
}

/// A row too tight for the whole word says `PRs`, and the board's other
/// facts stay on it.
#[test]
fn workflow_mark_shortens_on_a_tight_row() {
    use mesimon_core::board::MergeInto;
    let mut app = app_graphite(fixture(false));
    app.board_mut().merge_into = MergeInto::PullRequests;
    app.forge.trouble = Some("github.com: gh is not signed in".into());
    let wide = render(&app, 120, 30);
    assert!(wide[0].contains("∙ pull requests offline"), "{}", wide[0]);
    let narrow = render(&app, 60, 20);
    assert!(narrow[0].contains("tickets ∙ PRs offline"), "{}", narrow[0]);
    assert!(!narrow[0].contains("pull requests"), "{}", narrow[0]);
}

/// The linked boards' count is a chip (T-905): a click steps onto it, it
/// draws selected there, and a second click opens the Reaches boards list.
#[test]
fn links_count_is_a_chip_a_click_opens() {
    use mesimon_core::command::LinkView;
    let mut app = app_graphite(fixture(false));
    app.links = vec![LinkView { name: "relay".into(), path: "/code/relay".into() }];
    let lines = render(&app, 120, 30);
    let at = spot_of(&lines, "1 board");
    click(&mut app, at);
    assert!(app.header_focus);
    assert_eq!(app.header_chip, mesimon_core::keymap::HeaderChip::Links);
    let lit = cells(&app, 120, 30);
    assert!(lit[at].modifier.contains(Modifier::BOLD), "drawn selected");
    click(&mut app, at);
    assert_eq!(app.mode, Mode::Boards { idx: 0, typing: None, armed: false });
}

/// The mark lights for a beat after its workflow acts, on the injected
/// clock, then settles: `base` lit, `dim2` at rest, `dim3` offline, never
/// `attn`, and the board asks no faster frames for it.
#[test]
fn workflow_mark_lights_after_an_act_and_settles() {
    use mesimon_core::board::MergeInto;
    fn x_of(app: &App, word: &str) -> u16 {
        let line = &render(app, 120, 30)[0];
        let at = line.find(word).unwrap();
        line[..at].chars().count() as u16
    }
    for flavor in Flavor::ALL {
        let mut app = App::for_test(fixture(false), Theme::new(flavor, Profile::TrueColor));
        app.now = || 1_000_000;
        app.automation.merge_train = true;
        let x = x_of(&app, "∙ merge train") + 2;
        let rest = app.theme.rest;
        assert_eq!(cells(&app, 120, 30)[(x, 0)].fg, rest.dim2, "{flavor:?}: at rest");
        // The train merged a second ago: lit.
        app.automation.acted_at_ms = 999_000;
        assert!(app.workflow_lit() && !app.animating(), "lit on the 100 ms frames");
        let lit = cells(&app, 120, 30);
        assert_eq!(lit[(x, 0)].fg, rest.base, "{flavor:?}: lit");
        assert_ne!(lit[(x, 0)].fg, app.theme.attn);
        assert_ne!(lit[(x, 0)].bg, app.theme.attn);
        // And settled once the beat is over.
        app.now = || 1_000_000 + crate::theme::WORKFLOW_LIT_MS;
        assert!(!app.workflow_lit());
        assert_eq!(cells(&app, 120, 30)[(x, 0)].fg, rest.dim2, "{flavor:?}: settled");
        // A forge edge lights a pull-request board, never a main one.
        app.now = || 2_000_000;
        app.forge.acted_at_ms = 1_999_500;
        assert!(!app.workflow_lit(), "main reads no forge");
        app.board_mut().merge_into = MergeInto::PullRequests;
        assert!(app.workflow_lit());
        let x = x_of(&app, "∙ pull requests") + 2;
        assert_eq!(cells(&app, 120, 30)[(x, 0)].fg, rest.base, "{flavor:?}: PR edge");
        app.forge.acted_at_ms = 0;
        app.forge.trouble = Some("github.com: gh is not signed in".into());
        assert_eq!(cells(&app, 120, 30)[(x, 0)].fg, rest.dim3, "{flavor:?}: offline");
    }
}

/// Under the header's cursor the workflow mark takes the chips' selection,
/// the footer offers its door, and the separator stays out of the chip.
#[test]
fn golden_workflow_mark_focused_120() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("main", 2, 1, 3);
    app.automation.merge_train = true;
    let plain = cells(&app, 120, 30);
    let line = &render(&app, 120, 30)[0];
    let x = line[..line.find("∙ merge train").unwrap()].chars().count() as u16;
    app.cursor_row = None;
    app.header_focus = true;
    app.header_chip = HeaderChip::Workflow;
    let focused = cells(&app, 120, 30);
    assert_ne!(plain[(x + 2, 0)].style(), focused[(x + 2, 0)].style(), "the word is the chip");
    assert_eq!(plain[(x, 0)].style(), focused[(x, 0)].style(), "the separator is not");
    let screen = render(&app, 120, 30);
    assert!(screen.last().unwrap().contains("enter merge into settings"), "{screen:?}");
    golden("board_workflow_focused_120x30", &screen);
}

/// PTY headroom stays hidden until 80% of the OS cap, then warns.
#[test]
fn test_pty_warning_threshold() {
    let mut app = app_graphite(fixture(false));
    app.resources.pty_total = 511;
    app.resources.pty_used = 83;
    let lines = render(&app, 120, 30);
    assert!(!lines[0].contains("ptys"), "quiet headroom must stay hidden");
    app.resources.pty_used = 409; // 80% of 511, rounded up
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains("ptys 409/511 ∙ close to the limit"));
}

/// The cursor-column treatment: the cursor column's header row is a
/// full-width `selected`-surface band (its name at sel.base bold); a
/// non-cursor header is unpainted dim1.
#[test]
fn test_cursor_column_header() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    let buf = cells(&app, 120, 30);
    let band = Color::Rgb(0x27, 0x2B, 0x31);
    // Column headers sit at y=2 (header, breathing row, then columns);
    // column 1 starts at x = 1 + 29 + 1 = 31 (layout: [29,29,29,28], GUT 1).
    for x in [31u16, 40, 59] {
        assert_eq!(buf[(x, 2)].bg, band, "cursor column header band missing at {x}");
    }
    assert_ne!(buf[(1, 2)].bg, band, "non-cursor column must not carry the band");
}

#[test]
fn test_rail_corpse_rules() {
    // The rail keeps exactly one resumable corpse: the latest exited claude
    // that was not dismissed. A deliberate kill stays resumable (the
    // conversation survives the process); only `Dismissed` — `x` on a corpse
    // — hides. Bash corpses and older ones stay off.
    let mut b = fixture(false);
    let t3 = ulid_n(3);
    let mut old =
        session(33, t3, SessionKind::Claude, SessionState::Exited { reason: ExitReason::UserQuit });
    old.state_changed_at = Some(10);
    let mut killed =
        session(34, t3, SessionKind::Claude, SessionState::Exited { reason: ExitReason::Killed });
    killed.state_changed_at = Some(20);
    let mut dismissed = session(
        35,
        t3,
        SessionKind::Claude,
        SessionState::Exited { reason: ExitReason::Dismissed },
    );
    dismissed.state_changed_at = Some(30);
    let mut bash =
        session(36, t3, SessionKind::Bash, SessionState::Exited { reason: ExitReason::UserQuit });
    bash.state_changed_at = Some(40);
    b.sessions.extend([old, killed, dismissed, bash]);
    let app = app_graphite(b);
    let ids: Vec<uuid::Uuid> = app.rail_sessions(t3).iter().map(|s| s.id).collect();
    assert!(ids.contains(&uuid_n(31)), "live claude stays");
    assert!(ids.contains(&uuid_n(32)), "live bash stays");
    assert!(
        ids.contains(&uuid_n(34)),
        "latest non-dismissed corpse rides the rail — killed included"
    );
    assert!(!ids.contains(&uuid_n(33)), "only the latest corpse shows");
    assert!(!ids.contains(&uuid_n(35)), "dismissed corpse stays hidden");
    assert!(!ids.contains(&uuid_n(36)), "bash corpses are not resumable");
    // Fixed creation order (06 §7 R4): the corpse sits where it was spawned.
    assert_eq!(ids, vec![uuid_n(31), uuid_n(32), uuid_n(34)]);
}

/// The MOVE ghost blinks in place (STALE-MAP 2026-08-30): the held card's
/// title cell paints `sel.base` in the bright phase and `sel.dim3` in the
/// dark one, while an ordinary card's title holds still across frames.
#[test]
fn test_move_ghost_blinks() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let title_fg = |buf: &ratatui::buffer::Buffer, needle: &str| {
        for y in 0..30u16 {
            let row: String = (0..120u16).map(|x| buf[(x, y)].symbol()).collect::<String>();
            if let Some(ix) = row.find(needle) {
                let x = row[..ix].chars().count() as u16;
                return Some(buf[(x, y)].fg);
            }
        }
        None
    };
    let mut app = app_graphite(fixture(false));
    // Grab ticket 1 ("Decay treatments") in place.
    app.mode = Mode::Move { ticket: ulid_n(1), col: 0, idx: 0, grab: '<', home: (1, 0) };
    app.spin_epoch.set(Some(std::time::Instant::now()));
    let bright = title_fg(&cells(&app, 120, 30), "Decay").expect("held title, frame 0");
    assert_eq!(bright, theme.sel.base, "bright phase rides sel.base");
    let calm0 = title_fg(&cells(&app, 120, 30), "Grapheme").expect("bystander title");
    // 410 ms back → frame 4 (or 5 under scheduler slop) — both the dark phase.
    app.spin_epoch.set(Some(std::time::Instant::now() - std::time::Duration::from_millis(410)));
    let dark = title_fg(&cells(&app, 120, 30), "Decay").expect("held title, frame 4");
    assert_eq!(dark, theme.sel.dim3, "dark phase rides sel.dim3");
    // The blink belongs to the held card alone.
    let calm4 = title_fg(&cells(&app, 120, 30), "Grapheme").expect("bystander title");
    assert_eq!(calm0, calm4, "bystander cards hold still");
}

/// The first `d` arms a delete, and the card says so until the second `d`
/// or the cancel (author 2026-09-03): it flashes as a deletion — the diff's
/// del tint under an `err` title — on the MOVE ghost's cadence, and a cancel
/// puts the ordinary cursor surface back. Swept over every flavor, because
/// the first amber had no red to flash ("red flash before delete not
/// visible there"): the del tint must be a red the flavor's `err` is not.
#[test]
fn test_delete_armed_flashes_the_card() {
    for flavor in Flavor::ALL {
        delete_flash_holds(flavor);
    }
}

fn delete_flash_holds(flavor: Flavor) {
    let theme = Theme::new(flavor, Profile::TrueColor);
    let cell_at = |buf: &ratatui::buffer::Buffer, needle: &str| {
        for y in 0..30u16 {
            let row: String = (0..120u16).map(|x| buf[(x, y)].symbol()).collect::<String>();
            if let Some(ix) = row.find(needle) {
                let x = row[..ix].chars().count() as u16;
                let c = &buf[(x, y)];
                return Some((c.fg, c.bg));
            }
        }
        None
    };
    let del_bg = theme.diff_del_bg().expect("every flavor tints");
    let sel_bg = theme.selected_bg.expect("truecolor paints selected");
    assert_ne!(del_bg, sel_bg, "{flavor:?}: the lit ground is not the cursor surface");
    assert_ne!(theme.err, theme.sel.base, "{flavor:?}: the lit title is not the cursor title");
    let mut app = App::for_test(fixture(false), Theme::new(flavor, Profile::TrueColor));
    app.cursor_col = 0;
    let (_, resting_bg) = cell_at(&cells(&app, 120, 30), "Decay").expect("cursor title");
    assert_eq!(resting_bg, sel_bg, "{flavor:?}: the cursor card rests on the cursor surface");
    press(&mut app, 'd');
    app.spin_epoch.set(Some(std::time::Instant::now()));
    let (fg, bg) = cell_at(&cells(&app, 120, 30), "Decay").expect("armed title, frame 0");
    assert_eq!((fg, bg), (theme.err, del_bg), "{flavor:?}: lit phase draws the card as a deletion");
    let bystander0 = cell_at(&cells(&app, 120, 30), "Grapheme").expect("bystander title");
    // 410 ms back → frame 4 (or 5 under scheduler slop) — both the dark phase.
    app.spin_epoch.set(Some(std::time::Instant::now() - std::time::Duration::from_millis(410)));
    let (fg, bg) = cell_at(&cells(&app, 120, 30), "Decay").expect("armed title, frame 4");
    assert_eq!((fg, bg), (theme.sel.base, sel_bg), "dark phase is the cursor surface");
    let bystander4 = cell_at(&cells(&app, 120, 30), "Grapheme").expect("bystander title");
    assert_eq!(bystander0, bystander4, "bystander cards hold still");
    // A stray key cancels, and the flash goes with the arming.
    app.spin_epoch.set(Some(std::time::Instant::now()));
    press(&mut app, 'x');
    assert_eq!(app.status, "delete cancelled");
    let (fg, bg) = cell_at(&cells(&app, 120, 30), "Decay").expect("title after cancel");
    assert_eq!((fg, bg), (theme.sel.base, sel_bg), "cancel puts the cursor surface back");
}

/// The armed snooze blinks the card (user 2026-09-04: "flash while in snooze
/// not confirmed yet") — the move ghost's blink, not the delete's red: from
/// the `z` to the Enter or the cancel the title square-waves between the
/// cursor title and dim3, bystanders hold still, and the cancel puts the
/// cursor title back.
#[test]
fn test_snooze_armed_blinks_the_card() {
    for flavor in Flavor::ALL {
        let theme = Theme::new(flavor, Profile::TrueColor);
        let title_fg = |buf: &ratatui::buffer::Buffer, needle: &str| {
            for y in 0..30u16 {
                let row: String = (0..120u16).map(|x| buf[(x, y)].symbol()).collect::<String>();
                if let Some(ix) = row.find(needle) {
                    return Some(buf[(row[..ix].chars().count() as u16, y)].fg);
                }
            }
            None
        };
        let mut app = App::for_test(fixture(false), Theme::new(flavor, Profile::TrueColor));
        app.cursor_col = 0;
        press(&mut app, 'z');
        app.spin_epoch.set(Some(std::time::Instant::now()));
        let lit = cells(&app, 120, 30);
        assert_eq!(title_fg(&lit, "Decay"), Some(theme.sel.base), "{flavor:?}: bright phase");
        let bystander0 = title_fg(&lit, "Grapheme");
        app.spin_epoch.set(Some(std::time::Instant::now() - std::time::Duration::from_millis(410)));
        let dark = cells(&app, 120, 30);
        assert_eq!(title_fg(&dark, "Decay"), Some(theme.sel.dim3), "{flavor:?}: dark phase");
        assert_eq!(title_fg(&dark, "Grapheme"), bystander0, "bystander cards hold still");
        press(&mut app, 'x');
        assert_eq!(app.status, "snooze cancelled");
        let after = cells(&app, 120, 30);
        assert_eq!(title_fg(&after, "Decay"), Some(theme.sel.base), "cancel puts the title back");
    }
}

/// And the ticket page's title row, that page's card, blinks the same way.
#[test]
fn test_snooze_armed_blinks_the_ticket_title() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    press(&mut app, 'z');
    let fg_at = |app: &App| {
        let buf = cells(app, 120, 30);
        let row: String = (0..120u16).map(|x| buf[(x, 2u16)].symbol()).collect();
        let x = row.find("Decay").expect("title row") as u16;
        buf[(x, 2u16)].fg
    };
    app.spin_epoch.set(Some(std::time::Instant::now()));
    assert_eq!(fg_at(&app), theme.sel.base);
    app.spin_epoch.set(Some(std::time::Instant::now() - std::time::Duration::from_millis(410)));
    assert_eq!(fg_at(&app), theme.sel.dim3);
}

/// A refused archive shakes the card (T-423, user: "show indication when
/// archive impossible on the ticket itself"): `a` on a ticket whose sessions
/// are awake is refused in the status line as before, and the card itself
/// says no — drawn one cell right, then left, three times, bar and all, on
/// the `SHAKE_STEP` clock, and back in its place after the last step.
/// Bystanders hold still. Colourless, so it is neither the delete's red nor
/// the move blink, and the golden pins the first step.
#[test]
fn test_archive_refused_shakes_the_card() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1; // in progress: T-3 holds a running claude and a shell
    app.cursor_row = Some(0);
    let at = |app: &App, needle: &str| -> (u16, u16) {
        let buf = cells(app, 120, 30);
        for y in 0..30u16 {
            let row: String = (0..120u16).map(|x| buf[(x, y)].symbol()).collect();
            if let Some(ix) = row.find(needle) {
                return (row[..ix].chars().count() as u16, y);
            }
        }
        panic!("{needle} not on screen");
    };
    let (rest, y) = at(&app, "Fix OSC-11");
    let bystander = at(&app, "Adopt drawer");
    // bar + pad + glyph + pad precede the title of a card with sessions.
    // The bar is a painted cell: its ground is what moves.
    let bar_x = rest - (crate::tags::BAR as u16 + 3);
    let bar = cells(&app, 120, 30)[(bar_x, y)].bg;
    assert_ne!(bar, ratatui::style::Color::Reset, "the cursor card wears its bar");
    press(&mut app, 'a');
    assert_eq!(app.status, "its sessions are awake — sleep them first (x)");
    let (_, start) = app.refused.expect("the refused press started a shake");
    app.frame_instant = Some(start + std::time::Duration::from_millis(30)); // step 0: one cell right
    assert_eq!(at(&app, "Fix OSC-11"), (rest + 1, y), "first step is one cell right");
    let buf = cells(&app, 120, 30);
    assert_ne!(buf[(bar_x, y)].bg, bar, "the bar moved with the card");
    assert_eq!(buf[(bar_x + 1, y)].bg, bar, "and stands one cell right");
    assert_eq!(at(&app, "Adopt drawer"), bystander, "bystanders hold still");
    golden("board_archive_refused_120x30", &render(&app, 120, 30));
    app.frame_instant = Some(start + std::time::Duration::from_millis(90)); // step 1: one cell left, into the gutter
    assert_eq!(at(&app, "Fix OSC-11"), (rest - 1, y), "second step is one cell left");
    assert_eq!(at(&app, "Adopt drawer"), bystander, "bystanders hold still");
    app.frame_instant = Some(start + std::time::Duration::from_millis(400)); // past the last step: settled
    assert_eq!(at(&app, "Fix OSC-11"), (rest, y), "settled back in place");
    assert!(!app.animating(), "a settled shake no longer asks for fast frames");
}

/// And the ticket page's title row, that page's card, shakes within its band.
#[test]
fn test_archive_refused_shakes_the_ticket_title() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let x_at = |app: &App| -> u16 {
        let buf = cells(app, 120, 30);
        let row: String = (0..120u16).map(|x| buf[(x, 2u16)].symbol()).collect();
        row.find("Fix OSC-11").expect("title row") as u16
    };
    let rest = x_at(&app);
    press(&mut app, 'a');
    assert_eq!(app.status, "its sessions are awake — sleep them first (x)");
    let (_, start) = app.refused.expect("the refused press started a shake");
    app.frame_instant = Some(start + std::time::Duration::from_millis(30));
    assert_eq!(x_at(&app), rest + 1);
    app.frame_instant = Some(start + std::time::Duration::from_millis(90));
    assert_eq!(x_at(&app), rest - 1);
    app.frame_instant = Some(start + std::time::Duration::from_millis(400));
    assert_eq!(x_at(&app), rest);
}

/// The ticket page's title row is that page's card: `d` there flashes it the
/// same way.
#[test]
fn test_delete_armed_flashes_the_ticket_title() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let del_bg = theme.diff_del_bg().expect("graphite tints");
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    press(&mut app, 'd');
    app.spin_epoch.set(Some(std::time::Instant::now()));
    let buf = cells(&app, 120, 30);
    let row: String = (0..120u16).map(|x| buf[(x, 2u16)].symbol()).collect();
    let x = row.find("Decay").expect("title row") as u16;
    assert_eq!((buf[(x, 2u16)].fg, buf[(x, 2u16)].bg), (theme.err, del_bg));
    assert_eq!(buf[(118u16, 2u16)].bg, del_bg, "the tint spans the row");
    assert_ne!(buf[(118u16, 3u16)].bg, del_bg, "the state row keeps the band");
}

/// The first `a` arms an archive, and the card says so until the second `a`
/// or the cancel (T-545, "like delete, but different. maybe flashing
/// semi-transparent?"): it fades to the move trail's look — the ghost bar
/// and dim3 ink on the page's ground, the cursor surface given up — and back
/// to the cursor card, on the delete's cadence. Never the delete's tint;
/// bystanders hold still; a cancel puts the cursor card back.
#[test]
fn test_archive_armed_fades_the_card() {
    for flavor in Flavor::ALL {
        let theme = Theme::new(flavor, Profile::TrueColor);
        let at = |buf: &ratatui::buffer::Buffer, needle: &str| {
            for y in 0..30u16 {
                let row: String = (0..120u16).map(|x| buf[(x, y)].symbol()).collect::<String>();
                if let Some(ix) = row.find(needle) {
                    return Some((row[..ix].chars().count() as u16, y));
                }
            }
            None
        };
        let sel_bg = theme.selected_bg.expect("truecolor paints selected");
        let ghost = theme.bar(crate::theme::BarWeight::Ghost).1.bg;
        let mut app = App::for_test(fixture(false), Theme::new(flavor, Profile::TrueColor));
        app.cursor_col = 0;
        let rest = cells(&app, 120, 30);
        let (bx, by) = at(&rest, "Grapheme").expect("bystander title");
        let ground = rest[(bx, by)].bg;
        press(&mut app, 'a');
        assert_eq!(app.status, "a again archives");
        app.spin_epoch.set(Some(std::time::Instant::now()));
        let faded = cells(&app, 120, 30);
        let (x, y) = at(&faded, "Decay").expect("armed title, frame 0");
        let c = &faded[(x, y)];
        assert_eq!((c.fg, c.bg), (theme.rest.dim3, ground), "{flavor:?}: faded phase is a trail");
        assert_ne!(Some(c.bg), theme.diff_del_bg(), "{flavor:?}: never the deletion's tint");
        assert!(
            (0..x).any(|bar_x| Some(faded[(bar_x, y)].bg) == ghost),
            "{flavor:?}: the bar goes ghost with the card"
        );
        let bystander0 = (faded[(bx, by)].fg, faded[(bx, by)].bg);
        // 410 ms back → frame 4 (or 5 under scheduler slop) — the cursor phase.
        app.spin_epoch.set(Some(std::time::Instant::now() - std::time::Duration::from_millis(410)));
        let lit = cells(&app, 120, 30);
        let c = &lit[(x, y)];
        assert_eq!((c.fg, c.bg), (theme.sel.base, sel_bg), "{flavor:?}: then the cursor card");
        assert_eq!((lit[(bx, by)].fg, lit[(bx, by)].bg), bystander0, "bystanders hold still");
        app.spin_epoch.set(Some(std::time::Instant::now()));
        press(&mut app, 'x');
        assert_eq!(app.status, "archive cancelled");
        let after = cells(&app, 120, 30);
        let c = &after[(x, y)];
        assert_eq!((c.fg, c.bg), (theme.sel.base, sel_bg), "cancel puts the cursor card back");
    }
}

/// The ticket page's title row is that page's card: `a` there fades it off
/// the band and back.
#[test]
fn test_archive_armed_fades_the_ticket_title() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let band = theme.selected_bg.expect("graphite paints the band");
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    press(&mut app, 'a');
    let title_at = |app: &App| {
        let buf = cells(app, 120, 30);
        let row: String = (0..120u16).map(|x| buf[(x, 2u16)].symbol()).collect();
        let x = row.find("Decay").expect("title row") as u16;
        ((buf[(x, 2u16)].fg, buf[(x, 2u16)].bg), buf[(118u16, 2u16)].bg, buf[(118u16, 3u16)].bg)
    };
    app.spin_epoch.set(Some(std::time::Instant::now()));
    let ((fg, bg), edge, state) = title_at(&app);
    assert_eq!(fg, theme.rest.dim3, "faded: the trail's ink");
    assert_ne!(bg, band, "faded: off the band");
    assert_eq!(edge, bg, "the whole row leaves the band");
    assert_eq!(state, band, "the state row keeps the band");
    app.spin_epoch.set(Some(std::time::Instant::now() - std::time::Duration::from_millis(410)));
    let ((fg, bg), _, _) = title_at(&app);
    assert_eq!((fg, bg), (theme.sel.base, band), "then the title as it rests");
}

/// Requirement 2 of the pending-move gesture: while the ghost blinks in its
/// target column, the ORIGINAL card stays visible semi-transparent (dim3
/// title, ghost bar) — and the same title therefore appears twice on the row.
#[test]
fn test_move_trail_is_semi_transparent() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let mut app = app_graphite(fixture(false));
    // Ticket 1 lives in todo (col 0); its ghost is pending in col 1.
    app.mode = Mode::Move { ticket: ulid_n(1), col: 1, idx: 0, grab: '>', home: (0, 0) };
    app.spin_epoch.set(Some(std::time::Instant::now()));
    let buf = cells(&app, 120, 30);
    let mut fgs = Vec::new();
    for y in 0..30u16 {
        let row: String = (0..120u16).map(|x| buf[(x, y)].symbol()).collect();
        let mut from = 0;
        while let Some(ix) = row[from..].find("Decay") {
            let x = row[..from + ix].chars().count() as u16;
            fgs.push(buf[(x, y)].fg);
            from += ix + 5;
        }
    }
    assert_eq!(fgs.len(), 2, "trail + ghost both render");
    // Column order: the trail (todo) sits left of the ghost (in progress).
    assert_eq!(fgs[0], theme.rest.dim3, "original is semi-transparent");
    assert_eq!(fgs[1], theme.sel.base, "ghost blinks at full value (bright phase)");
}

fn fixture_overflow() -> Board {
    let mut b = Board::default();
    b.columns.push(Column::new("todo", "0"));
    b.columns.push(Column::new("done", "1"));
    b.register_tag(1, "BUG").unwrap();
    b.register_tag(2, "UI").unwrap();
    for i in 0..12u128 {
        let mut t =
            ticket(i + 1, &format!("T-{i}"), &format!("Load {i:02}"), "todo", &format!("{i:02}"));
        t.set_tag(1, Some("BUG".into()));
        if i % 2 == 1 {
            t.set_tag(2, Some("UI".into()));
        }
        b.tickets.push(t);
    }
    b.tickets.push(ticket(99, "T-99", "Elsewhere", "done", "00"));
    b
}

/// Overflow is a counted cue, never a restyled copy of a card. All visible
/// cards retain their full-width tag bars, and counts include the boundary
/// cards displaced by a cue. Walk both directions to exercise scroll state.
#[test]
fn test_clipped_columns_keep_whole_cards_and_count_hidden_tickets() {
    for flavor in Flavor::ALL {
        let mut app = app_graphite(fixture_overflow());
        app.theme = Theme::new(flavor, Profile::TrueColor);
        app.peek = false;
        app.cursor_col = 0;
        for expanded in [false, true] {
            app.peek_all = expanded;
            app.scroll_row.set(0);
            for cursor in (0..12).chain((0..12).rev()) {
                app.cursor_row = Some(cursor);
                let buf = cells(&app, 120, 20);
                let lines = lines_of(&buf);
                let mut visible = Vec::new();
                // The columns' rows: the hover row (T-471) and the footer
                // under them name the cursor card too, and are not the column.
                for y in 0..18u16 {
                    let row: String = (0..40).map(|x| buf[(x, y)].symbol()).collect();
                    if let Some(byte_x) = row.find("Load ") {
                        let x = row[..byte_x].chars().count() as u16;
                        let index: usize = row[byte_x + 5..byte_x + 7].parse().unwrap();
                        visible.push(index);
                        if expanded {
                            assert!(
                                lines[y as usize + 1].contains("BUG"),
                                "the edge must keep the whole card"
                            );
                        }
                        assert_eq!(x, 3, "title inset at the edge");
                        assert_eq!(
                            buf[(x, y)].fg,
                            if index == cursor { app.theme.sel.base } else { app.theme.rest.base }
                        );
                        let tint = |group, name| tag_tint(&app, group, name);
                        // One cell, the first tag; a second ends the stripe
                        // and hangs under it, at the edge too (T-1159).
                        assert_eq!(buf[(1, y)].bg, tint(1, "BUG"));
                        assert_ne!(buf[(2, y)].bg, tint(1, "BUG"));
                        let mut end = y;
                        while buf[(1, end)].symbol() == " " && buf[(1, end)].bg == tint(1, "BUG") {
                            end += 1;
                        }
                        if index % 2 == 1 {
                            assert_eq!(buf[(1, end)].symbol(), "▁");
                            assert_eq!(buf[(1, end + 1)].symbol(), "▀");
                            assert_eq!(buf[(1, end + 1)].fg, tint(2, "UI"));
                        } else {
                            assert_ne!(buf[(1, end)].symbol(), "▁");
                            assert_ne!(buf[(1, end)].symbol(), "▀");
                        }
                    }
                }
                assert!(visible.contains(&cursor), "cursor {cursor} lost: {visible:?}");
                assert!(visible.windows(2).all(|w| w[1] == w[0] + 1));
                let above = visible[0];
                let below = 11 - visible.last().unwrap();
                if above > 0 {
                    assert!(lines.iter().any(|l| l.contains(&format!("↑ {above} above"))));
                } else {
                    assert!(!lines.iter().any(|l| l.contains("above")));
                }
                if below > 0 {
                    assert!(lines.iter().any(|l| l.contains(&format!("↓ {below} below"))));
                } else {
                    assert!(!lines.iter().any(|l| l.contains("below")));
                }
                for line in &lines[16..18] {
                    assert!(line.trim().is_empty(), "footer clearance: {line:?}");
                }
                let card = app.cursor_card.get().expect("whole cursor card");
                assert!(card.bottom() <= 16);
            }
        }
        app.peek_all = false;
        app.cursor_col = 1;
        let lines = render(&app, 120, 40);
        assert_eq!(lines.iter().filter(|l| l.contains("Load ")).count(), 12);
        assert!(!lines.iter().any(|l| l.contains("above") || l.contains("below")));
    }
}

#[test]
fn golden_column_overflow_cues() {
    let mut app = app_graphite(fixture_overflow());
    app.peek = false;
    app.cursor_col = 1;
    golden("board_overflow_below_120x20", &render(&app, 120, 20));
    app.cursor_col = 0;
    app.cursor_row = Some(6);
    golden("board_overflow_both_120x20", &render(&app, 120, 20));
    app.cursor_row = Some(11);
    golden("board_overflow_above_120x20", &render(&app, 120, 20));
    app.theme = Theme::new(Flavor::Graphite, Profile::Mono);
    let lines = render(&app, 120, 20);
    assert!(lines.iter().any(|l| l.contains("^ ") && l.contains("above")));
    assert!(!lines.iter().any(|l| l.contains('↑') || l.contains('↓')));
}

#[test]
fn test_overflow_keeps_hidden_attention_in_the_header() {
    let mut app = app_graphite(fixture_overflow());
    app.peek = false;
    app.cursor_col = 1;
    for id in [8, 12] {
        app.board_mut().sessions.push(session(
            id,
            ulid_n(id),
            SessionKind::Claude,
            SessionState::RequiresAction { reason: Reason::Permission },
        ));
    }
    let lines = render(&app, 120, 20);
    assert!(lines[2].contains("!2"), "hidden attention: {:?}", lines[2]);
    app.cursor_col = 0;
    app.cursor_row = Some(11);
    let lines = render(&app, 120, 20);
    assert!(!lines[2].contains("!2"), "visible attention must not be counted twice");
}

#[test]
fn test_overflow_keeps_a_tall_cards_prompt_visible() {
    let path = write_transcript(
        "overflow-tall",
        &reply_record(&"Detailed context about the task and its next steps. ".repeat(12)),
    );
    let mut board = fixture_overflow();
    for id in [31, 32, 33] {
        let mut s = session(id, ulid_n(7), SessionKind::Claude, SessionState::Running);
        s.transcript_path = Some(path.to_string_lossy().into_owned());
        board.sessions.push(s);
    }
    let mut app = app_graphite(board);
    app.cursor_col = 0;
    app.cursor_row = Some(6);
    app.peek = true;
    app.mode = Mode::Input {
        purpose: InputPurpose::Prompt {
            review: None,
            images: Vec::new(),
            target: crate::app::AskTarget::Ticket(ulid_n(7)),
            walk: None,
            queued: false,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
        },
        buffer: crate::text::EditBuffer::from_text("continue here".into(), 100),
    };
    for width in [60, 120] {
        let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
        terminal.draw(|f| super::draw(f, &app)).unwrap();
        let lines = lines_of(terminal.backend().buffer());
        assert!(lines.iter().any(|l| l.contains("Load 06")), "title: {lines:?}");
        let prompt =
            lines.iter().position(|l| l.contains("continue here")).expect("visible prompt");
        assert!(prompt < 16, "field leaves room below: {lines:?}");
        assert_eq!(terminal.get_cursor_position().unwrap().y as usize, prompt);
        assert!(app.cursor_card.get().is_some(), "the whole group fits before footer clearance");
        assert!(lines.iter().any(|l| l.contains('↑')), "above cue survives a tall card");
        assert!(lines.iter().any(|l| l.contains('↓')), "below cue survives a tall card");
    }
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// A workspace (T-225): the root's own branch and arrows lead, the count of
/// repos nested under it is a clause, and the change count is summed across
/// every repo. A folder of several has no branch and is named by the count.
#[test]
fn test_git_clause_names_a_workspace_by_its_count() {
    let mut app = app_graphite(fixture(false));
    app.git = mesimon_core::command::RepoGit {
        repos: vec!["api".into(), "infra".into(), "web".into()],
        ..git_state("master", 2, 1, 7)
    };
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ master ↑2 ↓1 ∙ 3 repos ∙ 7 changed"), "{head:?}");
    // A folder of repos has no branch of its own and still speaks.
    app.git.branch.clear();
    app.git.upstream = None;
    app.git.ahead = 0;
    app.git.behind = 0;
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ 3 repos ∙ 7 changed"), "{head:?}");
    // Clean: the count goes quiet, the workspace stays named.
    app.git.changed = 0;
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ 3 repos   "), "{head:?}");
    golden("board_workspace_120x30", &render(&app, 120, 30));

    // The repos' own arrows, summed (T-455): on the count where the count is
    // the name, after the count's clause where the root's branch leads.
    let sync = |name: &str, ahead, behind| mesimon_core::command::RepoSync {
        name: name.into(),
        branch: "main".into(),
        upstream: Some("origin/main".into()),
        ahead,
        behind,
        ..Default::default()
    };
    app.git.nested = vec![sync("api", 2, 0), sync("infra", 0, 0), sync("web", 1, 1)];
    app.git.changed = 7;
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ 3 repos ↑3 ↓1 ∙ 7 changed"), "{head:?}");
    app.git.branch = "master".into();
    app.git.ahead = 2;
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ master ↑2 ∙ 3 repos ↑3 ↓1 ∙ 7 changed"), "{head:?}");
}

/// One nested repo never reads `1 repo`: a root that is a repository keeps
/// its own branch (the mesimon checkout's `mt/` scratch repo on `orphan`
/// must not become the board's branch), and a folder of one carries that
/// one's branch in the sample already (author 2026-09-05).
#[test]
fn test_git_clause_never_says_one_repo() {
    let mut app = app_graphite(fixture(false));
    app.git =
        mesimon_core::command::RepoGit { repos: vec!["mt".into()], ..git_state("main", 2, 0, 3) };
    let head = &render(&app, 120, 30)[0];
    assert!(head.contains("⎇ main ↑2 ∙ 3 changed"), "{head:?}");
    assert!(!head.contains("repo"), "{head:?}");
}

// ---- the search picker (T-349) ------------------------------------------

use ratatui::crossterm::event as key;

/// Open the picker and type `q` into it.
fn searching(mut app: App, query: &str) -> App {
    app.handle_key(key::KeyCode::Char('/'), key::KeyModifiers::NONE).expect("open");
    for c in query.chars() {
        app.handle_key(key::KeyCode::Char(c), key::KeyModifiers::NONE).expect("type");
    }
    app
}

/// The picker over a board: the query, the ranked rows with the matched
/// characters lifted onto the value ramp, and the cursor row's own card in
/// the frame beside it. T-7 is archived, so the list also shows the tier —
/// a live card first, the archived one under it with the word that says so.
/// `en` is in "treatments" and "accent" and nowhere else (T-882: a word is
/// a substring, so `ac` no longer reaches "Grapheme truncation").
#[test]
fn golden_search_120() {
    let app = searching(app_graphite(fixture_archived()), "en");
    golden("search_120x30", &render(&app, 120, 30));
}

#[test]
fn pending_search_keeps_the_drawn_rows_and_enter_opens_the_new_top_hit() {
    use std::time::{Duration, Instant};
    let mut board = fixture_archived();
    board.tickets[0].title = "prefix".into();
    board.tickets.iter_mut().find(|t| t.id == ulid_n(7)).unwrap().title = "prefixes".into();
    board.tickets.extend((10..80).map(|i| ticket(i, &format!("T-{i}"), "other", "todo", "z")));
    let mut app = searching(app_graphite(board), "prefix");
    let deadline = Instant::now() + Duration::from_secs(5);
    while matches!(&app.mode, Mode::Search(s) if s.pending.is_some()) {
        app.pump().unwrap();
        assert!(Instant::now() < deadline, "first list never landed");
        std::thread::yield_now();
    }
    let list = |app: &App| {
        render(app, 80, 24)
            .into_iter()
            .filter(|l| l.contains("prefix") && (l.contains(" T-1 ") || l.contains(" T-7 ")))
            .collect::<Vec<_>>()
    };
    let prior = list(&app);
    assert_eq!(prior.len(), 2);
    assert!(prior[0].contains(" T-1 "), "the live ticket leads the old list");

    press(&mut app, 'e');
    assert!(matches!(&app.mode, Mode::Search(s) if s.pending.is_some()));
    assert_eq!(list(&app), prior, "both prior rows stay drawn while the query narrows");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::Search(_)), "Enter waits for the new list");
    while matches!(app.mode, Mode::Search(_)) {
        app.pump().unwrap();
        assert!(Instant::now() < deadline, "deferred Enter never landed");
        std::thread::yield_now();
    }
    assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(7)));
}

/// The same picker with nothing typed: the whole board, live cards in board
/// order and the archived one last, which is what `/` opens on.
#[test]
fn golden_search_open_120() {
    let app = searching(app_graphite(fixture_archived()), "");
    golden("search_open_120x30", &render(&app, 120, 30));
}

/// Narrow: the preview goes rather than being squeezed, and the frame's
/// bottom edge drops keys from the end the way every other footer does.
#[test]
fn golden_search_narrow_80() {
    let app = searching(app_graphite(fixture_archived()), "en");
    golden("search_80x24", &render(&app, 80, 24));
}

/// A hit found in a note (T-882): T-3's row does not say `peek`, its second
/// note does, so the row is unlit and the note line sits under it with the
/// word lit, and the preview bolds that note among T-3's rows. The archived
/// T-7 matches on a note too and keeps its tier under the live card; T-1
/// matches on its title and comes before both.
#[test]
fn golden_search_note_120() {
    let mut b = fixture_archived();
    for (id, n) in [(3u128, 90u128), (7, 91)] {
        if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(id)) {
            t.notes.push(note_meta(n, "Repro steps", "local"));
        }
    }
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(1)) {
        t.title = "Peek decay treatments".into();
    }
    let mut app = app_graphite(b);
    app.remember_body(ulid_n(90), 1, SECOND_NOTE);
    app.remember_body(
        ulid_n(91),
        1,
        "A long first line that runs well past the width of the list before it says the word, \
         which is where the peek is, so the row opens near it.",
    );
    let app = searching(app, "peek");
    let lines = render(&app, 120, 30);
    let keys: Vec<&str> = match &app.mode {
        Mode::Search(s) => s.hits.iter().map(|h| h.key.text.as_str()).collect(),
        _ => unreachable!(),
    };
    assert_eq!(keys, ["T-1", "T-3", "T-7"]);
    assert!(lines.iter().any(|l| l.contains("3. watch the peek")), "the note line is drawn");
    assert!(lines.iter().any(|l| l.contains("…")), "the long line opens near its match");
    golden("search_note_120x30", &lines);
}

/// A query nothing matches says so in a sentence, and names the half of the
/// board it did not look in when that is the reason.
#[test]
fn golden_search_empty_120() {
    let mut app = searching(app_graphite(fixture_archived()), "zzzz");
    assert!(render(&app, 120, 30).iter().any(|l| l.contains("no matches on this board")));
    app.handle_key(key::KeyCode::Tab, key::KeyModifiers::NONE).expect("tab");
    golden("search_no_matches_120x30", &render(&app, 120, 30));
}

/// Open ticket `n`'s page and come back to the board. The visit is recorded
/// after a keypress on the page — any key; `Null` is one the page ignores.
fn visit(app: &mut App, n: u128) {
    app.screen = Screen::Ticket { ticket: ulid_n(n), rail_idx: 0 };
    app.handle_key(key::KeyCode::Null, key::KeyModifiers::NONE).expect("a no-op press");
    app.screen = Screen::Board;
}

/// With pages opened this run, `/` opens on THEM, newest first, under a
/// subtitle that says so (T-355) — not on the whole board.
#[test]
fn golden_search_recent_120() {
    let mut app = app_graphite(fixture_archived());
    visit(&mut app, 3);
    visit(&mut app, 7);
    visit(&mut app, 1);
    visit(&mut app, 3);
    let app = searching(app, "");
    let rows: Vec<String> = app.search_rows();
    assert_eq!(rows, ["T-3", "T-1", "T-7"], "newest first, one copy of each");
    golden("search_recent_120x30", &render(&app, 120, 30));
}

/// The first keystroke is the board again; deleting it back to nothing is
/// the recent list again. And `tab` hides an archived page like any other
/// archived row.
#[test]
fn search_recent_yields_to_a_query_and_to_the_archive_toggle() {
    let mut app = app_graphite(fixture_archived());
    visit(&mut app, 7);
    visit(&mut app, 2);
    let mut app = searching(app, "a");
    let lines = render(&app, 120, 30);
    assert!(!lines.iter().any(|l| l.contains("viewed recently")), "a query is the board");
    assert!(app.search_rows().len() > 2, "the whole board, ranked");
    app.handle_key(key::KeyCode::Backspace, key::KeyModifiers::NONE).expect("clear");
    assert_eq!(app.search_rows(), ["T-2", "T-7"]);
    assert!(render(&app, 120, 30).iter().any(|l| l.contains("viewed recently")));
    app.handle_key(key::KeyCode::Tab, key::KeyModifiers::NONE).expect("live only");
    assert_eq!(app.search_rows(), ["T-2"], "the archived page is hidden with the archive");
    // Nothing visited yet: the picker is the board, as before.
    let fresh = searching(app_graphite(fixture_archived()), "");
    assert_eq!(fresh.search_rows().len(), 7);
    assert!(!render(&fresh, 120, 30).iter().any(|l| l.contains("viewed recently")));
}

/// The highlight is the value ramp and nothing else: the matched characters
/// come up to `base` and go bold, their neighbours sit at `dim1`, and the
/// saturated colour never appears — it is needs-you's and nothing else's.
#[test]
fn search_highlights_on_the_value_ramp_and_never_on_the_attn_colour() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let app = searching(App::for_test(fixture_archived(), theme), "decay");
    let buf = cells(&app, 120, 30);
    let theme = &app.theme;
    // The LIST row, not the preview's copy of the same title: the frame the
    // draw recorded says where the list pane is, so the sweep cannot wander
    // into the pane beside it.
    let pane = app.frames.borrow()[0];
    let row = lines_of(&buf)
        .iter()
        .position(|l| l.contains("T-1") && l.contains("Decay treatments"))
        .expect("the hit is on screen") as u16;
    let mut lit = 0usize;
    let mut rest = 0usize;
    for x in pane.x + 1..pane.x + pane.width - 1 {
        let cell = &buf[(x, row)];
        assert_ne!(cell.fg, theme.attn, "the saturated colour is needs-you's alone");
        if cell.symbol().trim().is_empty() {
            continue;
        }
        if cell.modifier.contains(Modifier::BOLD) {
            assert_eq!(cell.fg, theme.sel.base, "a matched cell is the ramp's top");
            lit += 1;
        } else if cell.fg == theme.sel.dim1 {
            rest += 1;
        }
    }
    // `decay` lands on five characters of the title and nothing else; the
    // rest of the title is the step below.
    assert_eq!(lit, 5, "exactly the matched characters are lifted");
    assert!(rest > 0, "and the rest of the row is a step down from them");
}

/// A list longer than the pane: the window follows the cursor rather than the
/// other way round, so `^n` at the bottom edge scrolls by exactly one and the
/// selected row is never off screen. The off-by-one here is the whole reason
/// this is a render test and not a state one — `top` is written by the draw,
/// because only the draw knows how tall the pane is.
#[test]
fn the_search_list_scrolls_by_one_to_keep_the_cursor_on_screen() {
    const N: usize = 40;
    let mut board = fixture(false);
    for n in 0..N {
        let key = 20 + n as u128;
        board.tickets.push(ticket(key, &format!("T-{key}"), &format!("Zebra {key}"), "todo", "z"));
    }
    // A query no fixture ticket answers, so the list is exactly these rows.
    let mut app = searching(app_graphite(board), "zebra");
    // The LIST's rows: the preview draws the cursor row's title too, and only
    // a list row carries the ticket's key beside it.
    fn rows(app: &App) -> Vec<String> {
        render(app, 120, 30)
            .into_iter()
            .filter(|l| l.contains("Zebra ") && l.contains("T-"))
            .collect()
    }
    let down = |app: &mut App| {
        app.handle_key(key::KeyCode::Char('n'), key::KeyModifiers::CONTROL).expect("down");
    };
    let visible = rows(&app).len();
    assert!(visible < N, "the fixture must be taller than the pane, or this proves nothing");
    assert!(rows(&app)[0].contains("Zebra 20"), "{:?}", rows(&app));

    // Walk to the last visible row: nothing has scrolled yet.
    for _ in 0..visible - 1 {
        down(&mut app);
    }
    assert!(rows(&app)[0].contains("Zebra 20"), "{:?}", rows(&app));
    // One more, and the window steps by exactly one.
    down(&mut app);
    let shown = rows(&app);
    assert!(shown[0].contains("Zebra 21"), "{shown:?}");
    assert_eq!(shown.len(), visible, "the pane did not change size");

    // On to the last hit, then one more, which wraps the ring and the window
    // with it.
    for _ in 0..N - 1 - visible {
        down(&mut app);
    }
    assert!(rows(&app).last().expect("a row").contains(&format!("Zebra {}", 19 + N)));
    down(&mut app);
    assert!(rows(&app)[0].contains("Zebra 20"), "{:?}", rows(&app));
}

/// With board sharing held (T-653) the menu's row is Remote Control's and
/// opens its dialog at once (T-637): signed out, the sign-in rows under
/// `REMOTE CONTROL ∙ NOT SIGNED IN`; signed in, the identity above this
/// board's rows, the footer's word Remote Control's too.
#[test]
fn golden_remote_control_from_the_menu() {
    let mut app = app_graphite(fixture_archived());
    app.mesophon_available = true;
    app.teams = false;
    app.seed_team_drafts_for_test();
    // The state the menu row leaves (`remote_control_is_the_menu_row_when_
    // sharing_is_held` walks the row itself): Remote Control's dialog, on
    // the relay row signed out and on Enable signed in.
    app.mesophon_dialog = true;
    app.mode = Mode::Sharing { idx: 1, editing: None, armed: false };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("REMOTE CONTROL ∙ NOT SIGNED IN")), "{lines:?}");
    golden("remote_control_signed_out_120x30", &lines);
    app.team.device = crate::app::shared_team_fixture().device;
    let enable = app.sharing_rows().iter().position(|r| *r == SharingRow::ControlEnable);
    app.mode = Mode::Sharing { idx: enable.expect("enable"), editing: None, armed: false };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("REMOTE CONTROL ∙ OFF")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("Signed in as")), "{lines:?}");
    golden("remote_control_signed_in_120x30", &lines);
}

#[test]
fn golden_mesophon_pair_and_revoke() {
    let mut app = app_graphite(fixture_archived());
    app.mesophon_available = true;
    app.team.device = crate::app::shared_team_fixture().device;
    app.seed_team_drafts_for_test();
    // Signed in, Remote Control is this board's first row (T-513).
    let door = app.sharing_rows().iter().position(|r| *r == SharingRow::RemoteControl);
    app.mode = Mode::Sharing { idx: door.expect("the door"), editing: None, armed: false };
    golden("sharing_remote_control_120x30", &render(&app, 120, 30));
    app.mesophon_dialog = true;
    app.control = mesimon_core::mesophon::Info {
        enabled: true,
        connected: true,
        pairing_hold: None,
        origin: "https://relay.example:8444".into(),
        // A real code's shape: 32 Crockford symbols in dashed fours.
        code: Some("7K2M-QX4P-0B9D-RT6W-HN3C-5VJE-8FGA-1YSZ".into()),
        error: None,
        devices: vec![mesimon_core::mesophon::Device {
            grant: "phone".into(),
            name: "My phone".into(),
        }],
        shelf: Some(true),
        awake: None,
    };
    let rows = app.sharing_rows();
    assert!(!rows.contains(&SharingRow::Publish));
    assert!(!rows.contains(&SharingRow::Join));
    let idx = rows.iter().position(|r| matches!(r, SharingRow::Code(_))).unwrap();
    app.mode = Mode::Sharing { idx, editing: None, armed: false };
    // The code beside the rows as a QR (T-497), where the screen is wide.
    golden("mesophon_pair_120x30", &render(&app, 120, 30));
    assert!(app.qr.borrow().is_some(), "the QR stood beside the rows");
    // Narrow but tall, it stands under them; small, it is left out.
    golden("mesophon_pair_80x40", &render(&app, 80, 40));
    assert!(app.qr.borrow().is_some(), "the QR stood under the rows");
    let idx = rows.iter().position(|r| matches!(r, SharingRow::ControlDevice(_))).unwrap();
    app.mode = Mode::Sharing { idx, editing: None, armed: true };
    golden("mesophon_revoke_80x24", &render(&app, 80, 24));
    assert!(app.qr.borrow().is_none(), "no room: the code row alone");
    // The relay's copy (T-698): its row says what it holds, or what a
    // browser goes without.
    let idx = rows.iter().position(|r| *r == SharingRow::ControlShelf).unwrap();
    app.mode = Mode::Sharing { idx, editing: None, armed: false };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("Keep a copy at the relay: on")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("sealed ∙ kept 7 days")), "{lines:?}");
    app.control.shelf = Some(false);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("Keep a copy at the relay: off")), "{lines:?}");
    app.control.shelf = None;
    assert!(!app.sharing_rows().contains(&SharingRow::ControlShelf), "a daemon from before");
    app.control.shelf = Some(true);
    // The state is the title's (T-513); the pair row says why it is inert.
    app.control.connected = false;
    app.control.code = None;
    let idx = app.sharing_rows().iter().position(|r| *r == SharingRow::ControlPair).unwrap();
    app.mode = Mode::Sharing { idx, editing: None, armed: false };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("REMOTE CONTROL ∙ DISCONNECTED")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("waits for the relay connection")), "{lines:?}");
    app.control.connected = true;
    app.control.pairing_hold = Some("Waiting for linked computers to sync.".into());
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("REMOTE CONTROL ∙ WAITING")));
    assert!(lines.iter().any(|l| l.contains("Waiting for linked computers to sync.")));
    assert_eq!(app.sharing_words(&SharingRow::ControlPair, false).2, "");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("held pair row is inert");
    app.control.enabled = false;
    assert!(render(&app, 120, 30).iter().any(|l| l.contains("REMOTE CONTROL ∙ OFF")));
}

#[test]
fn golden_editor_picture_120() {
    let mut app = app_noted();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let body = format!(
        "The failure appears here:\n[Image #1]({})\nExpected: the whole screenshot is visible.",
        mesimon_core::attachment::target(ulid_n(91))
    );
    app.mode = Mode::Editor(editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: Some(ulid_n(90)) },
        "Fix OSC-11 detection",
        &body,
    ));
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("[Image #1]")));
    assert!(!lines.iter().any(|l| l.contains("mesimon-attachment")));
    golden("editor_picture_120x30", &lines);
}

#[test]
fn golden_unavailable_picture_link_120() {
    let mut app = app_noted();
    app.mode = Mode::Links {
        ticket: ulid_n(3),
        idx: 0,
        links: vec![crate::app::TicketLink {
            label: Some("Image #1".into()),
            text: mesimon_core::attachment::target(ulid_n(91)),
            target: crate::app::LinkTarget::Attachment {
                ticket: ulid_n(3),
                attachment: ulid_n(91),
            },
        }],
    };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("image unavailable on this machine")));
    assert!(!lines.iter().any(|l| l.contains("mesimon-attachment")));
    golden("picture_link_unavailable_120x30", &lines);
}

/// One synthetic drawer row, named so a test can find it on screen.
fn external_item(n: usize) -> mesimon_core::command::ExternalItem {
    mesimon_core::command::ExternalItem {
        id: uuid::Uuid::from_u128(0x5000 + n as u128),
        provider: mesimon_core::board::AgentProvider::ClaudeCode,
        conversation_id: format!("conv-{n}"),
        cwd: "/repo".into(),
        transcript_path: format!("/t/{n}.jsonl"),
        mtime_ms: 1_700_000_000_000,
        preview: Some(format!("preview of session {n}")),
        name: Some(format!("session-{n:03}")),
        running_elsewhere: false,
    }
}

/// The External drawer over a census still walking (T-437): it opens on
/// nothing and says so, spins over a stale answer, and only a *finished*
/// empty census closes it with the word.
#[test]
fn external_drawer_waits_for_the_census_and_closes_only_on_a_finished_empty_one() {
    let mut app = app_graphite(fixture(false));
    app.external_scanning = true;
    app.mode = Mode::External { idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("EXTERNAL")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("scanning for sessions started outside mesimon")));
    // Still walking, still empty: the drawer stays.
    app.settle_drawer();
    assert!(matches!(app.mode, Mode::External { .. }));
    // A stale answer under a new walk: the rows show and the title spins.
    app.external = vec![external_item(1)];
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("session-001")), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("EXTERNAL ∙ 1")), "spinning, not counted");
    // The walk lands with nothing: closed, with the word.
    app.external.clear();
    app.external_scanning = false;
    app.settle_drawer();
    assert!(matches!(app.mode, Mode::Normal));
    assert_eq!(app.status, "no external sessions found for this repo");
    // Landed with rows: the plain counted title.
    app.external = vec![external_item(1), external_item(2)];
    app.mode = Mode::External { idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("EXTERNAL ∙ 2")), "{lines:#?}");
}

/// A list dialog taller than the screen scrolls to its cursor (T-437): the
/// selected row is always drawn, the title carries the position, and every
/// index from the first to the last is reachable.
#[test]
fn list_dialog_scrolls_to_keep_the_cursor_on_screen() {
    let mut app = app_graphite(fixture(false));
    app.external = (0..60).map(external_item).collect();
    for idx in [0, 7, 8, 30, 59] {
        app.mode = Mode::External { idx };
        let lines = render(&app, 120, 20);
        let want = format!("session-{idx:03}");
        assert!(lines.iter().any(|l| l.contains(&want)), "row {idx} off screen:\n{lines:#?}");
        let title = format!("EXTERNAL ∙ {}/60", idx + 1);
        assert!(lines.iter().any(|l| l.contains(&title)), "{title} missing:\n{lines:#?}");
    }
    // The window moves with the cursor: the last page shows the tail.
    app.mode = Mode::External { idx: 59 };
    let lines = render(&app, 120, 20);
    assert!(lines.iter().any(|l| l.contains("session-058")));
    assert!(!lines.iter().any(|l| l.contains("session-000")));
    // And a list that fits is counted, not positioned.
    app.external.truncate(3);
    app.mode = Mode::External { idx: 2 };
    let lines = render(&app, 120, 20);
    assert!(lines.iter().any(|l| l.contains("EXTERNAL ∙ 3")), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("3/3")));
}

/// The crowning sweeps the holder's title (T-442): on the cursor card, where
/// `^o` leaves it and where T-411's flash was hidden under the cursor's own
/// title ink, and on the ticket page's title row. Mid-sweep one cell wears
/// the crown's tint as its ground, the letters it has passed wear it as ink
/// and the letters ahead are still the plain white; once it is over the
/// whole title stays in the tint ("don't return it to white once animation
/// finishes") — and never `attn`.
#[test]
fn the_crowning_sweeps_the_title_on_the_card_and_the_page() {
    let t1 = ulid_n(1);
    let title = "Decay treatments";
    let crowned = |ago: u64, screen: Screen| {
        let mut b = fixture(false);
        b.crown = Some(t1);
        let mut app = app_graphite(b);
        (app.cursor_col, app.cursor_row) = (0, Some(0));
        app.crowned_at = Some((t1, mesimon_core::clock::now_ms() - ago));
        app.screen = screen;
        app
    };
    // The title's own cells, on every row that shows it — above the board's
    // hover row (T-471), which names the card in the grey ramp. On the page,
    // its header: the closed box at the zone's foot (T-1156) holds the title
    // as the words a start would type, in the box's ink.
    let title_cells = |app: &App| {
        let buf = cells(app, 120, 30);
        let rows = if matches!(app.screen, Screen::Ticket { .. }) { 6 } else { 28 };
        let mut out = Vec::new();
        for (y, line) in lines_of(&buf).iter().enumerate().take(rows) {
            let Some(at) = line.find(title) else { continue };
            let x0 = line[..at].width() as u16;
            for x in x0..x0 + title.width() as u16 {
                out.push(buf[(x, y as u16)].clone());
            }
        }
        assert!(!out.is_empty(), "the title is on screen");
        out
    };
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let tint = theme.pip(5);
    for screen in [Screen::Board, Screen::Ticket { ticket: t1, rail_idx: 0 }] {
        let app = crowned(600, screen.clone());
        assert!(app.animating(), "{screen:?}: the loop runs fast while it sweeps");
        let mid = title_cells(&app);
        assert!(mid.iter().any(|c| c.bg == tint), "{screen:?}: no lit head mid-sweep");
        assert!(mid.iter().any(|c| c.fg == tint && c.bg != tint), "{screen:?}: nothing filled");
        // Not blue before the wave gets there: the letters ahead are white.
        assert!(mid.last().is_some_and(|c| c.fg == theme.sel.base), "{screen:?}: tinted ahead");
        assert!(mid.iter().all(|c| c.fg != theme.attn && c.bg != theme.attn));
        let app = crowned(3_000, screen.clone());
        assert!(!app.animating());
        let after = title_cells(&app);
        assert!(after.iter().all(|c| c.bg != tint), "{screen:?}: still lit after the crowning");
        // And it stays in the tint, cursor or not, card or page.
        assert!(after.iter().all(|c| c.fg == tint), "{screen:?}: the title went back to white");
    }
}

// ---- the crown's lightning (T-544) -----------------------------------------

/// The fixture crowned on T-3 (IN PROGRESS), on which `from`'s agent just
/// did `action` to `target`, `ago` ms before the frame — the strike as the
/// board absorbed it, and the touch the snapshot carried. The cursor rests
/// on DONE's card, off all of them.
fn struck(board: Board, from: ulid::Ulid, target: ulid::Ulid, action: &str, ago: u64) -> App {
    let mut b = board;
    b.crown = Some(ulid_n(3));
    // An archived card burns on the copy the board kept (T-842).
    let burnt = (action == "archived").then(|| b.ticket(target).cloned()).flatten();
    let mut app = app_graphite(b);
    app.burnt.extend(burnt);
    (app.cursor_col, app.cursor_row) = (3, Some(0));
    app.now = || 1_000_000;
    let at = (app.now)() - ago;
    app.crown_touches.push(mesimon_core::command::CrownTouch {
        ticket: target,
        action: action.into(),
        at_ms: at,
        from: Some(from),
    });
    app.strikes.push(crate::strike::Strike {
        target,
        from: Some(from),
        action: action.into(),
        at_ms: at,
        seen: at,
        was: None,
    });
    app
}

/// The cells a frame drew in braille that the same board without its
/// strikes does not: the bolt's (the working spinner is braille too).
fn bolt_cells(app: &mut App, buf: &ratatui::buffer::Buffer) -> Vec<(u16, u16)> {
    let strikes = std::mem::take(&mut app.strikes);
    let still = cells(app, buf.area().width, buf.area().height);
    app.strikes = strikes;
    let braille =
        |s: &str| s.chars().next().is_some_and(|c| (0x2800..=0x28FF).contains(&(c as u32)));
    let area = buf.area();
    let mut out = Vec::new();
    for y in 0..area.height {
        for x in 0..area.width {
            if braille(buf[(x, y)].symbol()) && buf[(x, y)].symbol() != still[(x, y)].symbol() {
                out.push((x, y));
            }
        }
    }
    out
}

/// The first `cells` of `line` with any bolt dot blanked: a bolt's shape is
/// its touch's, and it may cross a header's blanks.
fn unbolted(line: &str, cells: usize) -> String {
    line.chars()
        .take(cells)
        .map(|c| if (0x2800..=0x28FF).contains(&(c as u32)) { ' ' } else { c })
        .collect()
}

/// `text`'s cells on the board (above the hover row), or none.
fn text_cells(buf: &ratatui::buffer::Buffer, text: &str) -> Vec<ratatui::buffer::Cell> {
    let mut out = Vec::new();
    for (y, line) in lines_of(buf).iter().enumerate().take(28) {
        let Some(at) = line.find(text) else { continue };
        let x0 = line[..at].width() as u16;
        for x in x0..x0 + text.width() as u16 {
            out.push(buf[(x, y as u16)].clone());
        }
    }
    out
}

/// A start, a move — any touch that lights: the bolt leaves the crown's
/// mark while the card is still as it was, lands with the word, the title
/// lights from its first letter and holds the crown's tint, and then the
/// card is itself again. The struck title's row and the crown's mark are
/// never drawn over, and nothing of it is ever `attn`.
#[test]
fn the_crown_strikes_the_card_it_touched() {
    use crate::strike::LEADER_MS;
    use crate::theme::CROWN_LIT_MS;
    let (t1, t3) = (ulid_n(1), ulid_n(3));
    // The word takes the age's slot and more, so the title is cut there.
    let title = "Decay treat";
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let tint = theme.pip(5);
    let frame = |ago: u64| {
        let app = struck(fixture(false), t3, t1, "started", ago);
        let buf = cells(&app, 120, 30);
        (app, buf)
    };
    let title_cells = |buf: &ratatui::buffer::Buffer| {
        let out = text_cells(buf, title);
        assert!(!out.is_empty(), "the title is on screen: {:#?}", lines_of(buf));
        out
    };

    // On its way: the leader, and the card as it was.
    let (mut app, buf) = frame(LEADER_MS / 2);
    assert!(app.animating(), "the loop runs fast while it strikes");
    assert!(!bolt_cells(&mut app, &buf).is_empty(), "the leader is on its way");
    let lines = lines_of(&buf);
    assert!(!lines.iter().any(|l| l.contains("♛ started")), "the word arrives with the bolt");
    assert!(title_cells(&buf).iter().all(|c| c.fg == theme.rest.base));

    // Landed: the whole channel, the word, and the crown flaring.
    let (mut app, buf) = frame(LEADER_MS + 20);
    let bolt = bolt_cells(&mut app, &buf);
    let spots = app.spots.borrow();
    let to = *spots.cards.iter().find(|c| c.id == t1).expect("the struck card's spot");
    let crown = *spots.cards.iter().find(|c| c.id == t3).expect("the crown's spot");
    let mark = crown.mark.expect("the holder's mark is found on its card");
    assert!(bolt.len() > 10, "the channel: {bolt:?}");
    assert!(
        bolt.iter().all(|&(x, y)| !(y == to.y && x >= to.x && x < to.x + to.width)),
        "the struck title's row is never drawn over"
    );
    assert_eq!(buf[(mark, crown.y)].symbol(), "♛", "the crown's mark is not drawn over");
    assert_eq!(Some(buf[(mark, crown.y)].fg), theme.bolt_ink(2.0, None), "the crown flares");
    assert!(lines_of(&buf)[to.y as usize].contains("♛ started"));
    for &(x, y) in &bolt {
        let c = &buf[(x, y)];
        assert!(c.fg != theme.attn && c.bg != theme.attn, "attn at {x},{y}");
    }
    drop(spots);

    // The landing's front, lit, crossing the title: the letters behind it
    // in the tint, the last still plain.
    let (_, buf) = frame(LEADER_MS + 200);
    let mid = title_cells(&buf);
    assert!(mid.iter().any(|c| c.bg == tint), "no lit front on the title");
    assert!(mid.last().is_some_and(|c| c.fg == theme.rest.base), "lit ahead of the front");

    // Held in the tint, the bolt gone, the loop back to its clock.
    let (mut app, buf) = frame(1_500);
    assert!(bolt_cells(&mut app, &buf).is_empty(), "the bolt has cooled away");
    assert!(!app.animating());
    assert!(title_cells(&buf).iter().all(|c| c.fg == tint && c.bg != tint));

    // Over: the card is itself again.
    let (_, buf) = frame(LEADER_MS + CROWN_LIT_MS + 50);
    assert!(!lines_of(&buf).iter().any(|l| l.contains("♛ started")));
    assert!(title_cells(&buf).iter().all(|c| c.fg == theme.rest.base));
}

/// Turned off, or in mono, the board holds still: no bolt, no landing,
/// and the card says what was done the moment the touch arrives.
#[test]
fn the_lightning_holds_still_when_turned_off_and_in_mono() {
    let (t1, t3) = (ulid_n(1), ulid_n(3));
    let mut off = struck(fixture(false), t3, t1, "moved", 100);
    off.seed_pref(|p| p.crown_lightning = false);
    let mut mono = struck(fixture(false), t3, t1, "moved", 100);
    mono.theme = Theme::new(Flavor::Graphite, Profile::Mono);
    for mut app in [off, mono] {
        let buf = cells(&app, 120, 30);
        assert!(bolt_cells(&mut app, &buf).is_empty(), "no bolt");
        assert!(!app.animating());
        let lines = lines_of(&buf);
        let word = format!("{} moved", crate::glyphs::crown(app.theme.glyph_tier()));
        assert!(lines.iter().any(|l| l.contains("Decay treat") && l.contains(&word)), "{lines:#?}");
    }
}

/// The crown moved a card to another column: for the bolt's life it is
/// still drawn where it was, in the move trail's look and not counted, and
/// the bolt runs through that place on its way to the card; then the column
/// it left closes up.
#[test]
fn a_move_leaves_a_trail_where_the_card_was() {
    use crate::strike::{BOLT_MS, LEADER_MS};
    let (t1, t3) = (ulid_n(1), ulid_n(3));
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == t1) {
        (t.column, t.order) = ("review".into(), "c".into());
    }
    let frame = |ago: u64| {
        let mut app = struck(b.clone(), t3, t1, "moved", ago);
        app.strikes[0].was = Some(("todo".into(), "a".into()));
        let buf = cells(&app, 120, 30);
        (app, buf)
    };
    let (mut app, buf) = frame(LEADER_MS + 20);
    let lines = lines_of(&buf);
    let todo = app.spots.borrow().head("todo").map(|h| h.0);
    let trail = *app.spots.borrow().trails.first().expect("the trail is drawn");
    assert_eq!(trail.id, t1);
    assert_eq!(Some(trail.x + crate::tags::BAR as u16 + 1), todo, "in the column it left");
    // The trail's own row, in the column it left.
    let row = unbolted(&lines[trail.y as usize], (trail.x + trail.width) as usize);
    assert!(row.contains("Decay treatments"), "the trail is the card: {row}");
    assert!(!row.contains('♛'), "the trail carries no crown mark: {row}");
    let header = unbolted(&lines[2], 32);
    assert!(header.trim_end().ends_with('1'), "the trail is not counted: {header}");
    let x0 = row.find("Decay").map(|at| row[..at].width() as u16).expect("the title");
    let ghost: Vec<_> = (x0..x0 + 16).map(|x| buf[(x, trail.y)].fg).collect();
    assert!(ghost.iter().all(|c| *c == app.theme.rest.dim3), "in the move trail's look");
    let bolt = bolt_cells(&mut app, &buf);
    assert!(!bolt.is_empty(), "the bolt runs");
    let on_trail = |&(x, y): &(u16, u16)| y == trail.y && x >= trail.x && x < trail.x + trail.width;
    assert!(!bolt.iter().any(on_trail), "the trail's row is not drawn on");

    let (app, buf) = frame(BOLT_MS + 50);
    assert!(app.spots.borrow().trails.is_empty(), "the trail is gone with the bolt");
    let lines = lines_of(&buf);
    let todo = lines.iter().take(28).map(|l| unbolted(l, 32)).collect::<Vec<_>>();
    assert!(!todo.iter().any(|l| l.contains("Decay")), "the column it left closed up: {todo:#?}");
    assert!(lines.iter().take(28).any(|l| l.contains("Decay treat") && l.contains("♛ moved")));
}

/// A move through two folded columns strikes both vertical names. Only
/// the destination gets the word, on the existing landing clock.
#[test]
fn a_crown_move_strikes_both_folded_columns() {
    use crate::strike::LEADER_MS;
    let t1 = ulid_n(1);
    let mut b = fixture(false);
    b.ticket_mut(t1).unwrap().column = "review".into();
    for i in [0, 2] {
        b.columns[i].settings.collapsed = true;
    }
    let mut app = struck(b, ulid_n(3), t1, "moved", LEADER_MS + 20);
    app.strikes[0].was = Some(("todo".into(), "a".into()));
    let buf = cells(&app, 120, 30);
    let bolt = bolt_cells(&mut app, &buf);
    let spots = app.spots.borrow();
    let (tx, ty) = spots.head("todo").unwrap();
    let (rx, ry) = spots.head("review").unwrap();
    assert_eq!(buf[(tx, ty)].symbol(), "T");
    assert_eq!(buf[(rx, ry)].symbol(), "R");
    for (x, y) in [(tx, ty), (rx, ry)] {
        assert!(bolt.iter().any(|&(bx, by)| bx.abs_diff(x) <= 2 && by.abs_diff(y) <= 1));
    }
    let vertical = |x, y, n| (y..y + n).map(|row| buf[(x, row)].symbol()).collect::<String>();
    assert_eq!(vertical(rx, ry, 12), "REVIEW moved");
    assert_eq!(vertical(tx, ty + 5, 5), "     ");
    assert_eq!(app.cursor_col, 3);
    drop(spots);
    // Snapshot the held word after the braille channel has cooled.
    app.now = || 1_001_000;
    golden("crown_move_folded_120x30", &render(&app, 120, 30));
}

/// Two tickets in one folded column share a contact: the letter lands
/// even without a channel, and a short column never clips the verb.
#[test]
fn a_crown_touch_pulses_a_single_folded_column() {
    use crate::strike::LEADER_MS;
    use crate::theme::CROWN_LIT_MS;
    let mut b = fixture(true);
    b.columns[1].settings.collapsed = true;
    let frame = |age, height, motion| {
        let mut app = struck(b.clone(), ulid_n(3), ulid_n(4), "started", age);
        app.seed_pref(|p| p.crown_lightning = motion);
        let buf = cells(&app, 120, height);
        let (x, y) = app.spots.borrow().head("in progress").unwrap();
        assert_eq!(buf[(x, 2)].symbol(), "!");
        assert_eq!(buf[(x, 2)].bg, app.theme.attn);
        assert_eq!(buf[(x, y)].symbol(), "I");
        let verb: String = (y + 11..height - 2).map(|row| buf[(x, row)].symbol()).collect();
        assert!(bolt_cells(&mut app, &buf).is_empty(), "same contact");
        (buf[(x, y)].fg, verb)
    };
    let plain = frame(LEADER_MS - 1, 30, true);
    let (lit, verb) = frame(LEADER_MS + 20, 30, true);
    assert_ne!(lit, plain.0);
    assert_eq!(verb.trim_end(), "started");
    let (short_ink, short_word) = frame(LEADER_MS + 20, 20, true);
    assert_eq!(short_ink, lit);
    assert!(short_word.trim().is_empty());
    assert!(plain.1.trim().is_empty());
    assert_eq!(frame(LEADER_MS + CROWN_LIT_MS, 30, true), plain);
    assert_eq!(frame(LEADER_MS + 20, 30, false), plain);
}

#[test]
fn an_archive_strikes_a_column_folded_by_the_terminal_width() {
    let target = ulid_n(7);
    let mut app = struck(fixture(false), ulid_n(3), target, "archived", 1_000);
    app.cursor_col = 0;
    // The new snapshot has dropped the archived card; only the copy the
    // board retained for this strike knows where the landing belongs.
    std::sync::Arc::make_mut(&mut app.board).tickets.retain(|t| t.id != target);
    let buf = cells(&app, 100, 24);
    let (x, y) = app.spots.borrow().head("done").unwrap();
    let word: String = (y..y + 13).map(|row| buf[(x, row)].symbol()).collect();
    assert_eq!(word, "DONE archived");
}

/// The crown archived a card: it burns in its place — not counted, not the
/// cursor's — from its first letter, and only then leaves its column.
#[test]
fn an_archive_burns_the_card_away() {
    use crate::strike::LEADER_MS;
    use crate::theme::LAND_SWEEP_MS;
    let (t1, t2, t3) = (ulid_n(1), ulid_n(2), ulid_n(3));
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == t2) {
        t.archived = Some(mesimon_core::board::Archived {
            at: "@100".into(),
            by: "agent".into(),
            until: None,
            needs_you: false,
        });
    }
    let frame = |ago: u64| {
        let mut app = struck(b.clone(), t3, t2, "archived", ago);
        (app.cursor_col, app.cursor_row) = (0, Some(0));
        let buf = cells(&app, 120, 30);
        (app, buf)
    };
    let (app, buf) = frame(LEADER_MS / 2);
    let lines = lines_of(&buf);
    assert!(lines.iter().take(28).any(|l| l.contains("Keymap validator")), "{lines:#?}");
    let header = unbolted(&lines[2], 32);
    assert!(header.trim_end().ends_with('1'), "a burning card is not counted: {header}");
    assert_eq!(app.selected_ticket().map(|t| t.id), Some(t1), "nor the cursor's");
    // The cursor's own bold ink: the bolt's glow may tint the ground it
    // crosses, never a letter's ink.
    let cursor = text_cells(&buf, "Decay treatments");
    assert!(!cursor.is_empty());
    assert!(cursor
        .iter()
        .all(|c| c.fg == app.theme.sel.base && c.modifier.contains(Modifier::BOLD)));

    // The word takes the age's slot and more: the title reads `Keymap valida~`.
    let (_, buf) = frame(LEADER_MS + 300);
    let lines = lines_of(&buf);
    assert!(lines.iter().take(28).any(|l| l.contains("valida")), "{lines:#?}");
    assert!(!lines.iter().take(28).any(|l| l.contains("Keymap")), "burnt from its first letter");

    let (_, buf) = frame(LEADER_MS + LAND_SWEEP_MS + 200);
    assert!(!lines_of(&buf).iter().take(28).any(|l| l.contains("valida")), "gone");
}

/// The crown filed a card: it is not there until the bolt lands, and the
/// landing writes its title in from the first letter.
#[test]
fn a_created_card_is_written_in() {
    use crate::strike::LEADER_MS;
    let (t2, t3) = (ulid_n(2), ulid_n(3));
    let rows = |ago: u64| {
        let buf = cells(&struck(fixture(false), t3, t2, "created", ago), 120, 30);
        lines_of(&buf).into_iter().take(28).collect::<Vec<_>>()
    };
    let lines = rows(LEADER_MS / 2);
    assert!(!lines.iter().any(|l| l.contains("Keym")), "written before the bolt: {lines:#?}");
    let lines = rows(LEADER_MS + 200);
    assert!(lines.iter().any(|l| l.contains("Keymap") && l.contains("♛ created")), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("validator")), "written ahead of the front");
    let lines = rows(LEADER_MS + 700);
    assert!(lines.iter().any(|l| l.contains("Keymap valida")), "{lines:#?}");
}

/// The crown parked a card's agent: the landing leaves its title dim for
/// the beat. A worker's news strikes the crown, whose title sweeps again.
#[test]
fn a_park_dims_the_title_and_news_sweeps_the_crown() {
    use crate::strike::LEADER_MS;
    let (t1, t3, t5) = (ulid_n(1), ulid_n(3), ulid_n(5));
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let buf = cells(&struck(fixture(false), t3, t1, "parked", 1_000), 120, 30);
    assert!(lines_of(&buf).iter().any(|l| l.contains("♛ parked")));
    assert!(text_cells(&buf, "Decay treatments").iter().all(|c| c.fg == theme.rest.dim2));

    let mut app = struck(fixture(false), t5, t3, "woke", LEADER_MS + 300);
    let buf = cells(&app, 120, 30);
    assert!(!bolt_cells(&mut app, &buf).is_empty(), "the worker's bolt reaches the crown");
    assert!(matches!(
        app.crown_mark(t3),
        crate::ui::CrownMark::Holder { sweep: Some(ms), .. } if (250..400).contains(&ms)
    ));
    assert!(app.animating());
}

// ---- agent tiers (T-443) ---------------------------------------------------

fn tier(
    id: &str,
    name: &str,
    provider: mesimon_core::board::AgentProvider,
    model: &str,
    effort: mesimon_core::tier::Effort,
) -> mesimon_core::tier::Tier {
    mesimon_core::tier::Tier {
        id: id.into(),
        name: name.into(),
        provider,
        model: model.into(),
        effort,
        description: String::new(),
    }
}

/// A machine with two tiers (`quick`, its default, and `coder`); a board
/// with its own version of `coder` and a tier of its own (`reviewer`). T-1
/// picked `coder` and has no agent; T-3 picked it too, and its claude still
/// runs on `claude`, owed the switch. Each layer's `coder` carries its own
/// words on when to use it (T-584); `reviewer` carries none.
fn tier_app() -> App {
    use mesimon_core::board::AgentProvider::{ClaudeCode, Codex};
    use mesimon_core::tier::Effort;
    let words = |t: mesimon_core::tier::Tier, d: &str| mesimon_core::tier::Tier {
        description: d.into(),
        ..t
    };
    let mut board = fixture(false);
    board.tiers = vec![
        words(
            tier("01CODER", "coder", ClaudeCode, "opus", Effort::Max),
            "this repo: anything touching the daemon's writer",
        ),
        tier("01REVIEW", "reviewer", Codex, "gpt-6-astra", Effort::High),
    ];
    for t in &mut board.tickets {
        if t.id == ulid_n(1) || t.id == ulid_n(3) {
            t.tier = Some("01CODER".into());
        }
    }
    if let Some(s) =
        board.sessions.iter_mut().find(|s| s.ticket == ulid_n(3) && s.kind == SessionKind::Claude)
    {
        s.tier = "claude".into();
        s.tier_owed = true;
    }
    let mut app = app_graphite(board);
    app.machine_tiers = mesimon_core::tier::MachineTiers {
        default_tier: Some("01QUICK".into()),
        tiers: vec![
            words(
                tier("01QUICK", "quick", ClaudeCode, "sonnet", Effort::High),
                "docs, renames, one-file fixes",
            ),
            words(
                tier("01CODER", "coder", ClaudeCode, "opus", Effort::Xhigh),
                "cross-crate refactors",
            ),
        ],
    };
    // The two lists as this machine's CLIs keep them (T-951, measured
    // 2026-10-25): Claude Code's picker's main section, Codex's listed slugs.
    let choice = |model: &str, name: &str, about: &str| mesimon_core::tier::ModelChoice {
        model: model.into(),
        name: name.into(),
        about: about.into(),
        levels: Vec::new(),
    };
    app.tier_models = mesimon_core::tier::ModelLists {
        claude: Some(vec![
            choice("opus", "Opus 5.5", "For complex work and everyday tasks"),
            choice("fable", "Fable 5.1", "For your toughest challenges"),
            choice("sonnet", "Sonnet 5.5", "Most efficient for simpler tasks"),
            choice("haiku", "Haiku 5.5", "Fastest for quick answers"),
        ]),
        codex: Some(vec![
            choice(
                "gpt-6.1-sol",
                "GPT-6.1-Sol",
                "Latest workhorse model for coding and everyday work.",
            ),
            choice(
                "gpt-6-astra",
                "GPT-6-Astra",
                "Frontier intelligence for the most demanding work.",
            ),
        ]),
        agy: None,
    };
    app
}

/// T-1011: an archive just made does not put `u undo archive` on a tier page:
/// the Model row's frame is the one with no archive to undo, `i type a name`
/// in the dialog's edge at 120x30.
#[test]
fn tier_model_row_keeps_its_i_hint_with_an_archive_to_undo() {
    use mesimon_core::board::AgentProvider::ClaudeCode;
    use mesimon_core::tier::Effort;
    let mut app = tier_app();
    app.machine_tiers.tiers.push(tier("01BARE", "bare", ClaudeCode, "", Effort::High));
    app.seed_archive_undo(ulid::Ulid(9999));
    app.mode = Mode::TierEdit { id: "01BARE".into(), idx: 2, field: None, armed: false };
    assert!(app.ctx().tier_on_model && !app.ctx().can_undo);
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("enter next ∙ i type a name ∙ esc back")), "{rows:?}");
    assert!(!rows.iter().any(|r| r.contains("undo")), "{rows:?}");
}

/// T-951: a tier page's Model row steps over its provider's list, `default`
/// first; a name the list lacks (typed with `i`) is its own `(saved)` stop;
/// a provider that left no list offers `default` alone.
#[test]
fn golden_tier_model_ring() {
    use mesimon_core::board::AgentProvider::{ClaudeCode, Codex};
    use mesimon_core::tier::Effort;
    let mut app = tier_app();
    app.machine_tiers.tiers.push(tier("01OLD", "old", ClaudeCode, "claude-opus-4-8", Effort::High));
    app.machine_tiers.tiers.push(tier("01BARE", "bare", ClaudeCode, "", Effort::High));
    app.machine_tiers.tiers.push(tier("01CDX", "cdx", Codex, "gpt-6-astra", Effort::High));
    let page = |app: &mut App, id: &str| {
        app.mode = Mode::TierEdit { id: id.into(), idx: 2, field: None, armed: false };
        render(app, 120, 30)
    };
    let has = |rows: &[String], words: &str| {
        assert!(rows.iter().any(|r| r.contains(words)), "{words:?}: {rows:?}");
    };
    let rows = page(&mut app, "01BARE");
    has(&rows, "Model: default");
    has(&rows, "Claude Code picks its own ∙ 4 models on its list");
    has(&rows, "h l step ∙ enter next ∙ i type a name");
    golden("tier_edit_model_default_120x30", &rows);
    let rows = page(&mut app, "01CODER");
    has(&rows, "Model: opus ");
    has(&rows, "Opus 5.5 ∙ For complex work and everyday tasks");
    golden("tier_edit_model_ring_120x30", &rows);
    let rows = page(&mut app, "01OLD");
    has(&rows, "Model: claude-opus-4-8 (saved)");
    has(&rows, "not on Claude Code's list ∙ kept until another is picked");
    golden("tier_edit_model_saved_120x30", &rows);
    let rows = page(&mut app, "01CDX");
    has(&rows, "Model: gpt-6-astra");
    has(&rows, "GPT-6-Astra ∙ Frontier intelligence");
    golden("tier_edit_model_codex_120x30", &rows);
    app.tier_models.codex = None;
    let rows = page(&mut app, "01CDX");
    has(&rows, "Model: gpt-6-astra (saved)");
    app.machine_tiers.tiers.last_mut().unwrap().model.clear();
    let rows = page(&mut app, "01CDX");
    has(&rows, "no model list from codex ∙ default");
    assert!(!rows.iter().any(|r| r.contains("enter next")), "a ring of one: {rows:?}");
    has(&rows, "i type a name");
    golden("tier_edit_model_codex_none_120x30", &rows);
}

/// T-1012: the tier page's Model row wears `i type a name` with an archive
/// to undo, at the person's 187×53. The archive once put `u undo archive`
/// into this frame ahead of `i` (T-1011 took it out of settings dialogs;
/// `keymap::frame_keys` keeps a dialog's own keys first wherever it is not).
#[test]
fn golden_tier_model_row_keeps_its_i_hint_at_the_persons_size() {
    let mut app = tier_app();
    app.seed_archive_undo(ulid_n(99));
    assert!(app.ctx().can_undo, "an archive to undo on the board");
    app.mode = Mode::TierEdit { id: "01CODER".into(), idx: 2, field: None, armed: false };
    let rows = render(&app, 187, 53);
    let edge = rows.iter().find(|r| r.contains("╰─")).expect("the frame's bottom edge");
    assert!(edge.contains("enter next ∙ i type a name ∙ esc back"), "{edge}");
    golden("tier_edit_model_undo_187x53", &rows);
}

/// The tiers list in both scopes — the machine's own, then this board's
/// view with where each comes from — and a tier's page: the board's version
/// of a machine tier offers the way back, and `i` opens the model row as a
/// field in place (T-951).
#[test]
fn golden_tiers_list_both_scopes_and_a_page() {
    let mut app = tier_app();
    app.mode = Mode::Tiers { idx: 0, naming: None };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("quick") && r.contains("default")), "{rows:?}");
    assert!(!rows.iter().any(|r| r.contains("reviewer")), "the machine's list is the machine's");
    assert!(rows.iter().any(|r| r.contains("+ new tier")));
    // T-584: each tier's words, under its name.
    let under = |rows: &[String], name: &str, words: &str| {
        let at = rows.iter().position(|r| r.contains(&format!("   {name} "))).unwrap();
        assert!(rows[at + 1].contains(words), "{words:?} under {name}: {rows:?}");
    };
    under(&rows, "quick", "docs, renames, one-file fixes");
    under(&rows, "coder", "cross-crate refactors");
    golden("tiers_machine_120x30", &rows);
    // Too short for every description: one row a tier, as before.
    let mut many = tier_app();
    many.mode = Mode::Tiers { idx: 0, naming: None };
    for n in 0..6 {
        many.machine_tiers.tiers.push(mesimon_core::tier::Tier {
            description: format!("words for tier {n}"),
            ..tier(
                &format!("01MORE{n}"),
                &format!("more{n}"),
                mesimon_core::board::AgentProvider::ClaudeCode,
                "",
                mesimon_core::tier::Effort::Default,
            )
        });
    }
    let short = render(&many, 120, 20);
    assert!(short.iter().any(|r| r.contains("+ new tier")), "{short:?}");
    assert!(!short.iter().any(|r| r.contains("words for tier")), "{short:?}");
    let tall = render(&many, 120, 30);
    assert!(tall.iter().any(|r| r.contains("words for tier 5")), "{tall:?}");
    app.settings_board_scope = true;
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("reviewer")), "{rows:?}");
    assert!(rows.iter().any(|r| r.contains("TIERS ∙ THIS BOARD")), "{rows:?}");
    under(&rows, "coder", "anything touching the daemon's writer");
    assert!(!rows.iter().any(|r| r.contains("cross-crate")), "the board's version, its words");
    golden("tiers_board_120x30", &rows);
    app.mode = Mode::TierEdit { id: "01CODER".into(), idx: 5, field: None, armed: false };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("Use the machine's")), "{rows:?}");
    assert!(rows.iter().any(|r| r.contains("Effort: max")), "the board's version: {rows:?}");
    assert!(
        rows.iter().any(|r| r.contains("Description: this repo: anything touching")),
        "{rows:?}"
    );
    golden("tier_edit_board_120x30", &rows);
    // The description row opens as a field in place, the Model row's way.
    app.mode = Mode::TierEdit {
        id: "01CODER".into(),
        idx: 4,
        field: Some(crate::text::EditBuffer::from_text(
            "this repo: anything touching the daemon's writer".into(),
            mesimon_core::tier::DESCRIPTION_MAX,
        )),
        armed: false,
    };
    let rows = render(&app, 120, 30);
    assert!(
        rows.iter().any(|r| r.contains("Description: ") && r.contains("the daemon's writer")),
        "{rows:?}"
    );
    assert!(rows.iter().any(|r| r.contains("the crown picks by it")), "{rows:?}");
    golden("tier_edit_description_120x30", &rows);
    app.settings_board_scope = false;
    app.mode = Mode::TierEdit {
        id: "01QUICK".into(),
        idx: 2,
        field: Some(crate::text::EditBuffer::from_text("sonnet".into(), 64)),
        armed: false,
    };
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("Model: sonnet")), "{rows:?}");
    assert!(rows.iter().any(|r| r.contains("any model claude --model takes")), "{rows:?}");
    golden("tier_edit_model_name_120x30", &rows);
}

/// The tier is the SESSIONS rail's (T-1589): an unstarted ticket's offer
/// names the tier a start takes with `^r` right under it, and its empty
/// seat's preview starts on it; a seated ticket owed a switch says so on its
/// session's row with no `^r` (T-1269, T-1535), and the state row names no
/// tier at all. On the board the open card wears the tier and the switch.
#[test]
fn golden_the_ticket_and_the_card_wear_the_tier() {
    let mut app = tier_app();
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let rows = render(&app, 120, 30);
    let state = rows.iter().find(|r| r.contains("created")).expect("state row");
    assert!(!state.contains("coder") && !state.contains("^r"), "{state:?}");
    let offer = rows.iter().position(|r| r.contains("+ agent session")).expect("offer");
    assert!(rows[offer].trim_end().ends_with("on coder"), "{:?}", rows[offer]);
    assert!(rows[offer + 1].contains("^r tier"), "^r right under the offer: {rows:?}");
    assert!(rows.iter().any(|r| r.contains("starts on coder")), "{rows:?}");
    golden("ticket_tier_120x30", &rows);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let rows = render(&app, 120, 30);
    let seat = rows.iter().position(|r| r.contains("✻ claude")).expect("the seat's row");
    assert!(!rows[seat].contains("∙"), "a built-in tier is the provider's word: {rows:?}");
    assert!(rows[seat + 1].contains("at idle → coder"), "{rows:?}");
    assert!(!rows.iter().any(|r| r.contains("on claude")), "{rows:?}");
    assert!(!rows.iter().any(|r| r.contains("^r")), "seated page hides ^r: {rows:?}");
    app.screen = Screen::Board;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("switches to coder")), "{rows:?}");
    assert!(rows.iter().any(|r| r.contains("coder")), "{rows:?}");
    golden("board_tier_owed_120x30", &rows);
    // A card on the default says nothing at rest, open or not; `^n` landing
    // there opens it and names the tier for a moment (T-562, user: "show
    // default for a second after clicking ^n, so it won't be verbose when not
    // needed").
    app.cursor_col = 0;
    app.cursor_row = Some(1);
    let open = app.selected_ticket().map(|t| t.id).expect("a card in TODO");
    assert_eq!(app.board.ticket(open).and_then(|t| t.tier.clone()), None, "on the default");
    app.peek_all = true;
    let rows = render(&app, 120, 30);
    assert!(!rows.iter().any(|r| r.contains("quick")), "quiet at rest: {rows:?}");
    app.peek_all = false;
    app.tier_flash = Some((open, std::time::Instant::now()));
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|r| r.contains("quick")), "named during the flash: {rows:?}");
    app.tier_flash = Some((open, std::time::Instant::now() - crate::app::TIER_FLASH));
    let rows = render(&app, 120, 30);
    assert!(!rows.iter().any(|r| r.contains("quick")), "and lets go: {rows:?}");
}

/// T-1535: pending creation (`o` phantom card and `Tab` compose modal) always
/// shows the active tier + `^r` alongside `⎇ <workspace>  shift+tab` whenever
/// tiers can cycle (even on the default tier), and an unstarted ticket's note
/// editor shows the same on its context row while a seated ticket's hides it.
#[test]
fn compose_and_unstarted_note_context_rows_show_tier_and_ctrl_r() {
    let mut app = tier_app();
    app.rich_keys = true;
    press(&mut app, 'o');
    // Wide terminal (160 cols, 4 columns at width 38): workspace + shift+tab and tier + ^r sit side by side.
    let wide = render(&app, 160, 30);
    assert!(
        wide.iter().any(|r| r.contains("⎇ shared  shift+tab ∙ quick  ^r")),
        "inline on wide column: {wide:#?}"
    );
    // Narrow 4-column board at 120 cols (width 29): wraps tier onto a second dim selector line under workspace.
    let narrow = render(&app, 120, 30);
    assert!(
        narrow.iter().any(|r| r.contains("⎇ shared  shift+tab")),
        "workspace + shift+tab preserved: {narrow:#?}"
    );
    assert!(
        narrow.iter().any(|r| r.contains("quick  ^r")),
        "default tier + ^r shown unclipped on second selector line: {narrow:#?}"
    );

    // 29-cell column with worktree + plan mode + 16-char tier name displays all three unclipped.
    app.machine_tiers.tiers.push(tier(
        "01SIXTEEN",
        "sixteen-chr-tier",
        mesimon_core::board::AgentProvider::ClaudeCode,
        "opus",
        mesimon_core::tier::Effort::High,
    ));
    app.cursor_col = 1; // IN PROGRESS (tests compose dialog width budget too)
    app.mode = Mode::Input {
        purpose: InputPurpose::Create {
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
            tags: Vec::new(),
            description: None,
            images: Vec::new(),
            plan: true,
            tier: Some("01SIXTEEN".into()),
        },
        buffer: crate::text::EditBuffer::from_text("Ship it".into(), 80),
    };
    let loaded = render(&app, 120, 30);
    assert!(loaded.iter().any(|r| r.contains("⎇ worktree  shift+tab")), "{loaded:#?}");
    assert!(loaded.iter().any(|r| r.contains("plan mode")), "{loaded:#?}");
    assert!(
        loaded.iter().any(|r| r.contains("sixteen-chr-tier  ^r")),
        "16-char tier + ^r unclipped on 29-cell phantom card: {loaded:#?}"
    );
    // Expanded compose modal (`Tab`) on IN PROGRESS at 120x30 (55-cell inner width):
    // drops `shift+tab` before clipping `sixteen-chr-tier`.
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
    if let Mode::Editor(ed) = &mut app.mode {
        ed.grow = None;
    }
    let loaded_modal = render(&app, 120, 30);
    assert!(
        loaded_modal
            .iter()
            .any(|r| r.contains("IN PROGRESS ∙ ⎇ worktree ∙ plan mode ∙ sixteen-chr-tier")),
        "16-char tier unclipped in compose modal: {loaded_modal:#?}"
    );
    app.mode = Mode::Normal;
    app.cursor_col = 0;
    press(&mut app, 'o');

    // Expanded compose modal (`Tab`): shows default tier + `^r`, then updates on `^r`.
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).unwrap();
    if let Mode::Editor(ed) = &mut app.mode {
        ed.grow = None;
    }
    let modal = render(&app, 120, 30);
    assert!(modal.iter().any(|r| r.contains("⎇ shared  shift+tab ∙ quick  ^r")), "{modal:#?}");
    app.handle_key(KeyCode::Char('r'), KeyModifiers::CONTROL).unwrap();
    let modal = render(&app, 120, 30);
    assert!(modal.iter().any(|r| r.contains("⎇ shared  shift+tab ∙ coder  ^r")), "{modal:#?}");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();

    // Unstarted ticket's note editor shows workspace + shift+tab and tier + ^r; archived hides ^r.
    app.cursor_col = 0;
    app.cursor_row = Some(0);
    press(&mut app, 'n');
    if let Mode::Editor(ed) = &mut app.mode {
        ed.grow = None;
    }
    let note_rows = render(&app, 120, 30);
    assert!(
        note_rows.iter().any(|r| r.contains("⎇ shared  shift+tab ∙ coder  ^r")),
        "{note_rows:#?}"
    );
    std::sync::Arc::make_mut(&mut app.board).ticket_mut(ulid_n(1)).unwrap().archived =
        Some(mesimon_core::board::Archived {
            at: "@1".into(),
            by: "local".into(),
            until: None,
            needs_you: false,
        });
    let archived_note = render(&app, 120, 30);
    assert!(
        !archived_note.iter().any(|r| r.contains("^r")),
        "archived note hides ^r: {archived_note:#?}"
    );
}

/// The author's own reading on 2026-10-01 (T-327), drawn against its own
/// moment so no golden reads the wall clock: the week and Fable calm, the
/// five-hour window at `five` with the server's `sev`. Codex's sign-in is
/// expired, as it was.
const USAGE_NOW: u64 = 1_790_870_640_000; // 2026-10-01T16:04:00Z

fn usage_fixture(five: f64, sev: mesimon_core::usage::Severity) -> mesimon_core::usage::Usage {
    use mesimon_core::usage::{Problem, Reading, Severity, Usage, Wants, Window, WindowKind};
    let window = |kind: WindowKind, label: &str, long: &str, percent: f64, resets: u64| Window {
        kind,
        label: label.into(),
        long: long.into(),
        percent,
        resets_at_ms: Some(resets),
        severity: Severity::Normal,
        headline: false,
        length_mins: Some(if kind == WindowKind::Session { 300 } else { 10_080 }),
    };
    let mut session = window(WindowKind::Session, "5h", "5-hour", five, 1_790_877_000_000);
    session.severity = sev;
    session.headline = sev != Severity::Normal;
    let week = window(WindowKind::Weekly, "week", "week, all models", 63.0, 1_791_014_400_000);
    let mut fable = window(WindowKind::Model, "Fable", "week, Fable", 64.0, 1_791_014_400_000);
    fable.headline = sev == Severity::Normal;
    let mut u = Usage::default();
    u.claude.read(Reading {
        read_at_ms: USAGE_NOW - 120_000,
        plan: Some("max".into()),
        windows: vec![session, week, fable],
    });
    u.codex.failed(Problem::SignedOut, USAGE_NOW - 60_000);
    u.wants = Wants { claude: true, codex: true };
    u
}

fn usage_app(five: f64, sev: mesimon_core::usage::Severity) -> App {
    let mut app = app_graphite(fixture(false));
    app.usage = usage_fixture(five, sev);
    app.now = || USAGE_NOW;
    app
}

fn advisory(app: &App, w: u16) -> String {
    render(app, w, 30)[28].clone()
}

/// Near a limit, the default (T-327): silent while every window is calm,
/// and when the server warns the window steps forward with its reset — on
/// the right of the row the cursor card's name holds on the left.
#[test]
fn golden_usage_line_speaks_near_a_limit() {
    use mesimon_core::usage::Severity;
    let calm = usage_app(14.0, Severity::Normal);
    assert!(!advisory(&calm, 120).contains("claude"), "{:?}", advisory(&calm, 120));
    let app = usage_app(86.0, Severity::Warning);
    let row = advisory(&app, 120);
    assert!(row.ends_with("claude 5h 86% resets 17:50"), "{row:?}");
    assert!(row.starts_with(" T-"), "the hover row keeps its place: {row:?}");
    golden("board_usage_near_120x30", &render(&app, 120, 30));
}

/// Every window, then the room running out: the calm windows go first,
/// then the headline stands alone, then the line stands aside.
#[test]
fn usage_line_gives_up_its_parts_in_order() {
    use mesimon_core::usage::Severity;
    let mut app = usage_app(14.0, Severity::Normal);
    app.seed_pref(|p| p.usage_line = crate::prefs::UsageLine::Every);
    app.cursor_row = None;
    assert!(advisory(&app, 120).ends_with("claude 5h 14% ∙ week 63% ∙ Fable 64%"));
    app.seed_pref(|p| p.usage_resets = crate::prefs::UsageResets::Always);
    let always = advisory(&app, 120);
    assert!(always.contains("5h 14% resets 17:50 ∙ week 63% resets Sat 08:00"), "{always:?}");
    // A notice keeps the row; the line takes what is left.
    app.notices = vec![mesimon_core::command::Notice::new(
        "shell_env",
        "could not read the login shell: zsh exited 1 after 2s, panes are on a fallback",
    )];
    let tight = advisory(&app, 100);
    assert!(tight.ends_with("claude Fable 64%"), "the headline alone: {tight:?}");
    let gone = advisory(&app, 80);
    assert!(!gone.contains("claude"), "no room, no line: {gone:?}");
    // The settings name the windows: a window that is off never shows.
    app.notices.clear();
    app.seed_pref(|p| {
        p.usage_model = false;
        p.usage_resets = crate::prefs::UsageResets::Near;
    });
    assert!(advisory(&app, 120).ends_with("claude 5h 14% ∙ week 63%"));
    app.seed_pref(|p| p.usage_claude = false);
    assert!(!advisory(&app, 120).contains("claude"));
    golden("board_usage_every_80x24", &{
        let mut app = usage_app(91.0, Severity::Critical);
        app.seed_pref(|p| p.usage_line = crate::prefs::UsageLine::Every);
        render(&app, 80, 24)
    });
}

#[test]
fn usage_line_names_a_shared_weekly_reset_once() {
    use mesimon_core::usage::{Provider, Severity, WindowKind};
    let mut app = usage_app(81.0, Severity::Warning);
    app.seed_pref(|p| {
        p.usage_line = crate::prefs::UsageLine::Every;
        p.usage_resets = crate::prefs::UsageResets::Near;
    });
    let reading = app.usage.get_mut(Provider::Claude).reading.as_mut().unwrap();
    let week = reading.windows.iter_mut().find(|w| w.kind == WindowKind::Weekly).unwrap();
    week.label = "week".into();
    week.percent = 81.0;
    week.severity = Severity::Warning;
    week.resets_at_ms = Some(1_791_014_400_000);
    let model = reading.windows.iter_mut().find(|w| w.kind == WindowKind::Model).unwrap();
    model.percent = 88.0;
    model.severity = Severity::Warning;
    model.resets_at_ms = Some(1_791_014_400_000);

    let row = advisory(&app, 120);
    assert!(row.contains("week 81% resets Sat 08:00"), "{row:?}");
    assert!(row.contains("Fable 88%"), "{row:?}");
    assert_eq!(row.matches("resets Sat 08:00").count(), 1, "{row:?}");

    let model = app
        .usage
        .get_mut(Provider::Claude)
        .reading
        .as_mut()
        .unwrap()
        .windows
        .iter_mut()
        .find(|w| w.kind == WindowKind::Model)
        .unwrap();
    model.resets_at_ms = Some(1_791_108_000_000); // Sunday 10:00.
    let row = advisory(&app, 120);
    assert!(row.contains("resets Sat 08:00"), "{row:?}");
    assert!(row.contains("resets Sun 10:00"), "{row:?}");
}

/// A window whose reset has passed since it was read is about a window that
/// is gone: it leaves the line until the next read.
#[test]
fn usage_line_drops_a_window_that_rolled_over() {
    use mesimon_core::usage::Severity;
    let mut app = usage_app(97.0, Severity::Critical);
    assert!(advisory(&app, 120).contains("claude 5h 97% resets 17:50"));
    app.now = || 1_790_877_000_001;
    assert!(!advisory(&app, 120).contains("claude"), "{:?}", advisory(&app, 120));
}

/// Three tickets' accounts (T-327): T-3 the costliest, T-5 a Codex
/// ticket counted in tokens with no price, T-1 under a dollar.
fn cost_fixture() -> Vec<mesimon_core::cost::TicketCost> {
    use mesimon_core::cost::TicketCost;
    let c = |n: u128, usd: f64, tokens: u64, unpriced: u64, day: f64| TicketCost {
        ticket: ulid_n(n),
        usd,
        tokens,
        unpriced,
        day,
        week: usd,
        month: usd,
        context_pct: None,
    };
    vec![
        c(1, 0.42, 48_000, 0, 0.0),
        c(3, 12.1, 5_200_000, 0, 3.4),
        c(5, 0.0, 300_000, 300_000, 0.0),
    ]
}

/// `$` (T-327): every card's corner says what its ticket cost, at API
/// prices, and back; the status line names the estimate as one.
#[test]
fn golden_cards_show_their_cost() {
    let mut app = app_graphite(fixture(false));
    app.costs = cost_fixture();
    press(&mut app, '$');
    assert_eq!(app.prefs.card_corner, crate::prefs::CardCorner::Cost);
    assert!(app.status.contains("an estimate at API prices"), "{}", app.status);
    let rows = render(&app, 120, 30);
    let all = rows.join("\n");
    assert!(all.contains("Fix OSC-11 detection $12"), "{all}");
    assert!(all.contains("Decay treatments       <$1"), "{all}");
    assert_eq!(app.card_corner(ulid_n(5)).as_deref(), Some("?"));
    assert!(all.contains("Grapheme truncation"), "{all}");
    assert!(!all.contains("unpriced"), "{all}");
    assert!(!rows[4].contains(">1y"), "no card wears its age: {:?}", rows[4]);
    golden("board_cost_corner_120x30", &rows);
    press(&mut app, '$');
    assert_eq!(app.prefs.card_corner, crate::prefs::CardCorner::Age);
    assert!(render(&app, 120, 30).join("\n").contains(">1y"));
}

#[test]
fn codex_costs_reach_the_dollar_corner_and_ticket_page() {
    use mesimon_core::cost::{TicketCost, Tokens};
    let mut board = fixture(false);
    let ticket = ulid_n(5);
    board.sessions.iter_mut().filter(|session| session.ticket == ticket).for_each(|session| {
        session.kind = mesimon_core::board::SessionKind::Codex;
    });
    let mut app = app_graphite(board);
    let mut cost = TicketCost { ticket, ..TicketCost::default() };
    cost.fold("gpt-6-astra", &Tokens { output: 100_000, ..Tokens::default() }, 0, 0);
    app.costs = vec![cost];
    assert_eq!(app.card_corner(ticket), None);
    press(&mut app, '$');
    assert_eq!(app.card_corner(ticket).as_deref(), Some("$5"));
    assert_eq!(app.card_corner(ulid_n(2)).as_deref(), Some(""));
    assert!(render(&app, 120, 30).join("\n").contains("$5"));
    app.screen = Screen::Ticket { ticket, rail_idx: 0 };
    assert!(render(&app, 120, 30)[3].contains("∙ $5.00"));
    app.screen = Screen::Board;
    press(&mut app, '$');
    assert_eq!(app.card_corner(ticket), None);
}

/// The ticket page says what its agents cost while the cards wear their
/// cost (T-572), and nothing while they wear their age; a Codex ticket's
/// tokens are counted with no price.
#[test]
fn golden_ticket_page_says_what_it_cost() {
    let mut app = app_graphite(fixture(false));
    app.costs = cost_fixture();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert_eq!(app.prefs.card_corner, crate::prefs::CardCorner::Age);
    let rows = render(&app, 120, 30);
    assert!(!rows[3].contains("$12.10"), "the age corner hides it: {:?}", rows[3]);
    app.seed_pref(|p| p.card_corner = crate::prefs::CardCorner::Cost);
    let rows = render(&app, 120, 30);
    assert!(rows[3].ends_with("∙ $12.10"), "{:?}", rows[3]);
    assert!(!rows[3].contains("API prices"), "{:?}", rows[3]);
    golden("ticket_cost_120x30", &rows);
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    assert!(render(&app, 120, 30)[3].contains("∙ 300k tokens"));
}

/// The Usage dialog: the provider's numbers with their age and resets, the
/// experimental pace row said to be one, and why codex has none.
#[test]
fn golden_usage_dialog() {
    use mesimon_core::usage::Severity;
    let mut app = usage_app(14.0, Severity::Normal);
    app.costs = cost_fixture();
    app.mode = Mode::Usage { idx: 0 };
    let rows = render(&app, 120, 30);
    let all = rows.join("\n");
    assert!(all.contains("claude ∙ max"), "{all}");
    assert!(all.contains("official ∙ read 2m ago"), "{all}");
    assert!(all.contains("week, Fable        64%   resets Sat 08:00"), "{all}");
    assert!(all.contains("experimental"), "{all}");
    assert!(all.contains("sign-in expired ∙ run codex login in a shell, then r"), "{all}");
    assert!(all.contains("r read now ∙ esc back"), "{all}");
    assert!(all.contains("24 hours $3.40 ∙ 7 days $12.52 ∙ 30 days $12.52"), "{all}");
    assert!(all.contains("unpriced   300k tokens"), "{all}");
    golden("usage_dialog_120x30", &rows);
    // The rows are the costliest first, and Enter opens the one under the
    // cursor.
    let order: Vec<_> = app.costly_tickets().iter().map(|c| c.ticket).collect();
    assert_eq!(order, [ulid_n(3), ulid_n(1), ulid_n(5)]);
    press(&mut app, 'j');
    assert!(matches!(app.mode, Mode::Usage { idx: 1 }));
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(1)));
}

#[test]
fn usage_shows_the_board_estimate_when_every_costed_ticket_is_archived() {
    let mut app = usage_app(14.0, mesimon_core::usage::Severity::Normal);
    app.board_cost = mesimon_core::cost::BoardCost::from_rows(&cost_fixture());
    assert!(app.costs.is_empty());
    app.settings_section = mesimon_core::keymap::SettingsSection::Usage;
    app.mode = Mode::Settings { idx: 0 };
    let expected = "24 hours $3.40 ∙ 7 days $12.52 ∙ 30 days $12.52";
    assert!(render(&app, 120, 30).join("\n").contains(expected));
    app.mode = Mode::Usage { idx: 0 };
    assert!(render(&app, 120, 30).join("\n").contains(expected));
}

/// A reading a few seconds old is read `just now`, never `now ago` — the
/// age slot's `now` is a slot word, not a duration (T-327).
#[test]
fn a_fresh_reading_is_read_just_now() {
    use mesimon_core::usage::Severity;
    let mut app = usage_app(14.0, Severity::Normal);
    if let Some(r) = app.usage.claude.reading.as_mut() {
        r.read_at_ms = USAGE_NOW - 3_000;
    }
    app.mode = Mode::Usage { idx: 0 };
    let all = render(&app, 120, 30).join("\n");
    assert!(all.contains("official ∙ read just now"), "{all}");
    assert!(!all.contains("now ago"), "{all}");
    assert_eq!(crate::text::age_ago(USAGE_NOW, USAGE_NOW - 120_000), "2m ago");
}

/// Settings › Usage (T-717, where the menu's Usage row went): each
/// provider's windows or why it has none, this board's estimate, then the
/// door to the detail dialog and the line's rows. The dialog's Esc comes
/// Settings › About (T-850): the version, and the row to the project.
/// Its golden is `golden_settings_groups_fit_short_and_wide_terminals`'.
#[test]
fn settings_about_shows_the_version_and_the_project() {
    let mut app = app_graphite(fixture(false));
    app.settings_section = mesimon_core::keymap::SettingsSection::About;
    app.mode = Mode::Settings { idx: 0 };
    let rows = render(&app, 120, 30);
    let all = rows.join("\n");
    assert!(all.contains("github.com/amitozalvo/mesimon"), "{all}");
    assert!(all.contains(&format!("mesimon v{}", env!("CARGO_PKG_VERSION"))), "{all}");
}

/// back to its row.
#[test]
fn golden_usage_settings() {
    use mesimon_core::usage::Severity;
    let mut app = usage_app(14.0, Severity::Normal);
    app.costs = cost_fixture();
    app.settings_section = mesimon_core::keymap::SettingsSection::Usage;
    app.mode = Mode::Settings { idx: 0 };
    let rows = render(&app, 120, 30);
    let all = rows.join("\n");
    assert!(all.contains("5h 14% ∙ week 63% ∙ Fable 64%"), "{all}");
    assert!(all.contains("24 hours $3.40 ∙ 7 days $12.52 ∙ 30 days $12.52"), "{all}");
    assert!(rows.iter().any(|r| r.contains("Show") && r.contains("near a limit")), "{all}");
    assert!(all.contains("r read now"), "{all}");
    golden("usage_settings_120x30", &rows);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::Usage { idx: 0 }), "{:?}", app.mode);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert_eq!(app.mode, Mode::Settings { idx: 0 }, "back on the door");
}

/// The top row's `h`/`l` off either end step down onto the column drawn
/// under the chip they leave (T-681), so the chips' recorded cells must be
/// the cells that spell them.
#[test]
fn header_chips_record_their_cells_and_the_ends_step_down_under_them() {
    let mut app = app_graphite(fixture(false));
    app.git = git_state("msmn/T-124-git-status-pull-push-indication", 2, 1, 3);
    app.seed_pref(|p| p.keep_awake = true);
    app.control.enabled = true;
    let buf = cells(&app, 160, 30);
    let spots = app.spots.borrow();
    let spell = |x: u16, w: u16| (x..x + w).map(|x| buf[(x, 0)].symbol()).collect::<String>();
    let chips: Vec<_> = spots.chips.iter().map(|&(c, x, w)| (c, spell(x, w))).collect();
    drop(spots);
    assert_eq!(chips.len(), 3, "{chips:?}");
    assert!(chips[0].1.contains("⎇ msmn/T-124") && chips[0].1.ends_with("3 changed"), "{chips:?}");
    assert_eq!(chips[1].1.trim(), "☾", "{chips:?}");
    assert_eq!(chips[2].1, " ∙ remote offline", "{chips:?}");

    // Four 40-cell columns. The git clause sits mostly over the second; the
    // two marks over the third.
    press(&mut app, 'k');
    press(&mut app, 'k');
    assert_eq!(
        (app.scope(), app.header_chip),
        (mesimon_core::keymap::Scope::Header, HeaderChip::Git)
    );
    press(&mut app, 'h');
    assert!(!app.header_focus, "off the left end: down onto the board");
    assert_eq!(
        (app.cursor_col, app.cursor_row),
        (1, None),
        "the column under the clause, at its header"
    );

    press(&mut app, 'k');
    press(&mut app, 'l');
    press(&mut app, 'l');
    assert_eq!((app.header_focus, app.header_chip), (true, HeaderChip::Remote));
    press(&mut app, 'l');
    assert!(!app.header_focus, "off the right end: down onto the board");
    assert_eq!((app.cursor_col, app.cursor_row), (2, None));
}

/// The person's flow (T-696): a tick through the dialog starts the card's
/// pulse from the count before it, the board keeps its frames coming, and
/// the row wears the underline the moment the dialog closes. Through the
/// fake daemon, so the tick reads and writes the note as the real one does.
#[test]
fn test_a_dialog_tick_starts_the_cards_pulse() {
    use mesimon_core::summary::Count;
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.title = "Fix OSC-11".into();
        t.notes.push(note_meta(90, "Fix OSC-11", "local"));
    }
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let mut app = App::for_test_noted(b, theme, &[(ulid_n(90), SUMMARY_NOTE)]);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.poll_summaries();
    app.handle_key(KeyCode::Char('j'), KeyModifiers::CONTROL).unwrap();
    for _ in 0..3 {
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE).unwrap();
    }
    app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE).unwrap();
    assert_eq!(app.status, "ticked");
    let pulse = app.summary_pulses.get(&ulid_n(3)).expect("the pulse");
    assert_eq!(pulse.from, Some(Count { done: 2, total: 5 }));
    assert!(app.animating());
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let y = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("card") as u16;
    assert!((0..120u16).any(|x| buf[(x, y)].modifier.contains(Modifier::UNDERLINED)));
}

// ---- the mouse (T-716) --------------------------------------------------

/// Where `needle` first appears on a rendered frame, in cells.
fn spot_of(lines: &[String], needle: &str) -> (u16, u16) {
    for (y, line) in lines.iter().enumerate() {
        if let Some(i) = line.find(needle) {
            return (line[..i].width() as u16, y as u16);
        }
    }
    panic!("{needle:?} is not on screen: {lines:#?}");
}

fn mouse(app: &mut App, kind: ratatui::crossterm::event::MouseEventKind, at: (u16, u16)) {
    let ev = ratatui::crossterm::event::MouseEvent {
        kind,
        column: at.0,
        row: at.1,
        modifiers: KeyModifiers::NONE,
    };
    app.on_mouse(ev).expect("mouse");
}

fn click(app: &mut App, at: (u16, u16)) {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind};
    mouse(app, MouseEventKind::Down(MouseButton::Left), at);
    mouse(app, MouseEventKind::Up(MouseButton::Left), at);
}

/// A pointer sweep is one frame (T-841): the moves already queued are
/// taken whole, at their last spot, while a click inside the sweep still
/// lands where it came, on a tick and a frame of its own.
#[test]
fn a_pointer_sweep_draws_one_frame_and_a_click_inside_it_lands_in_place() {
    use ratatui::crossterm::event::{Event, MouseButton, MouseEvent, MouseEventKind};
    use std::collections::VecDeque;
    let ev = |kind, at: (u16, u16)| {
        Event::Mouse(MouseEvent { kind, column: at.0, row: at.1, modifiers: KeyModifiers::NONE })
    };
    // The loop's shape: a frame, then a tick takes one event.
    let run = |app: &mut App, events: Vec<Event>| -> usize {
        let mut queue = VecDeque::from(events);
        let mut frames = 0;
        loop {
            let read = |_| Ok(queue.pop_front());
            let Some(ev) = app.next_event(std::time::Duration::ZERO, read).expect("read") else {
                return frames;
            };
            app.on_event(ev).expect("event");
            render(app, 120, 30);
            frames += 1;
        }
    };
    let mut app = app_graphite(fixture(false));
    let at = spot_of(&render(&app, 120, 30), "Grapheme truncation");
    let sweep: Vec<Event> = (0..40).map(|x| ev(MouseEventKind::Moved, (x, 3))).collect();
    assert_eq!(run(&mut app, sweep.clone()), 1, "forty moves, one frame");
    assert_eq!(app.pointer.get(), Some((39, 3)), "at the sweep's last spot");

    assert_ne!(app.selected_ticket().map(|t| t.id), Some(ulid_n(5)));
    let mut events = sweep.clone();
    events.push(ev(MouseEventKind::Down(MouseButton::Left), at));
    events.push(ev(MouseEventKind::Up(MouseButton::Left), at));
    events.extend(sweep);
    assert_eq!(run(&mut app, events), 4, "the sweep, the press, the release, the sweep");
    assert_eq!(app.selected_ticket().map(|t| t.id), Some(ulid_n(5)), "the click landed");
    assert_eq!(app.pointer.get(), Some((39, 3)));
}

/// A click lands the cursor on a card; a click on the cursor's card opens
/// its page — so a double-click opens it.
#[test]
fn a_click_selects_a_card_and_a_second_opens_its_page() {
    let mut app = app_graphite(fixture(false));
    let at = spot_of(&render(&app, 120, 30), "Grapheme truncation");
    click(&mut app, at);
    assert_eq!(app.selected_ticket().map(|t| t.id), Some(ulid_n(5)));
    assert!(matches!(app.screen, Screen::Board), "the first click only selects");
    render(&app, 120, 30);
    click(&mut app, at);
    assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(5)));
}

/// The workflow mark is a chip the mouse picks (T-811): one click steps
/// onto it, a second is its Enter, which opens Settings at Merge into.
#[test]
fn a_click_on_the_workflow_mark_opens_merge_into() {
    let mut app = app_graphite(fixture(false));
    app.automation.merge_train = true;
    let at = spot_of(&render(&app, 120, 30), "∙ merge train");
    let at = (at.0 + 2, at.1);
    click(&mut app, at);
    assert_eq!((app.header_focus, app.header_chip), (true, HeaderChip::Workflow));
    render(&app, 120, 30);
    click(&mut app, at);
    let idx = app.settings_row(mesimon_core::keymap::Verb::MergeInto);
    assert!(matches!(app.mode, Mode::Settings { idx: i } if i == idx), "{:?}", app.mode);
    assert_eq!(app.settings_section, mesimon_core::keymap::SettingsSection::Behaviour);
    // The train disarmed: no chip, so Enter on it is inert.
    app.automation.merge_train = false;
    assert!(!app.ctx().workflow_mark);
}

/// A key hint that is drawn is a key that clicks: `? keys` in the footer
/// opens the overlay, and any click closes it, as any key does.
#[test]
fn a_click_on_a_drawn_hint_presses_its_key() {
    let mut app = app_graphite(fixture(false));
    let at = spot_of(&render(&app, 120, 30), "? keys");
    click(&mut app, (at.0 + 3, at.1));
    assert!(app.help, "the hint's word clicks as well as its key");
    render(&app, 120, 30);
    click(&mut app, (0, 0));
    assert!(!app.help);
}

/// The summary fold spells its key after the count, a bullet between, in
/// the count's ink (T-819), and it still clicks: `^j` opens the summary.
#[test]
fn the_summary_folds_key_alone_clicks() {
    let mut app = app_summary();
    app.peek = true;
    let rows = render(&app, 120, 30);
    let text = rows.join("\n");
    let fold = rows.iter().find(|r| r.contains("3 more")).map(|r| r.trim_end());
    assert!(fold.is_some_and(|r| r.ends_with("3 more ∙ ^j")), "the key after the count:\n{text}");
    // The card's key has no word of its own; the footer's quiet `^j
    // summary` (T-1132) is the board's, a row below.
    let (footer, card) = rows.split_last().expect("footer");
    assert!(footer.contains("^j summary"), "the footer names it:\n{text}");
    assert!(!card.join("\n").contains("^j summary"), "no word of its own:\n{text}");
    let at = spot_of(&rows, "more ∙ ^j");
    click(&mut app, (at.0 + 7, at.1));
    assert!(matches!(app.mode, Mode::Summary { .. }), "{:?}", app.mode);
}

/// A click off a dialog is its Esc; inside it, a click on a row is that
/// row's Enter, as in any menu.
#[test]
fn a_click_off_a_dialog_closes_it_and_a_row_click_is_its_enter() {
    let mut app = app_graphite(fixture(false));
    app.mode = Mode::Menu { idx: 0 };
    render(&app, 120, 30);
    click(&mut app, (0, 10));
    assert!(matches!(app.mode, Mode::Normal), "off the menu closes it");

    app.settings_section = mesimon_core::keymap::SettingsSection::Behaviour;
    app.mode = Mode::Settings { idx: 0 };
    let at = spot_of(&render(&app, 120, 30), "Mouse");
    click(&mut app, at);
    let row = app.settings_row(mesimon_core::keymap::Verb::Mouse);
    assert!(matches!(app.mode, Mode::Settings { idx } if idx == row), "walked to the row");
    assert!(!app.prefs.mouse, "and toggled it in one click: {}", app.status);
    // And off, the board no longer reads the mouse at all.
    render(&app, 120, 30);
    click(&mut app, (0, 10));
    assert!(matches!(app.mode, Mode::Settings { .. }));
}

/// The Settings dialog's two halves both take the pointer (T-717): a
/// section click shows its page and a second opens it; a row click from
/// the section list steps into the page and is the row's Enter; and a
/// click on a flavor keeps it, the board repainting in it.
#[test]
fn a_click_picks_a_section_a_row_and_a_theme() {
    use mesimon_core::keymap::SettingsSection;
    let mut app = app_graphite(fixture(false));
    app.mode = Mode::Sections;
    let at = spot_of(&render(&app, 120, 30), "Behaviour");
    click(&mut app, at);
    assert_eq!(app.settings_section, SettingsSection::Behaviour);
    assert_eq!(app.mode, Mode::Sections, "a first click shows the page");
    let at = spot_of(&render(&app, 120, 30), "Behaviour");
    click(&mut app, at);
    assert_eq!(app.mode, Mode::Settings { idx: 0 }, "a second opens it");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    let at = spot_of(&render(&app, 120, 30), "Mouse");
    click(&mut app, at);
    let row = app.settings_row(mesimon_core::keymap::Verb::Mouse);
    assert_eq!(app.mode, Mode::Settings { idx: row });
    assert!(!app.prefs.mouse, "the row click is its Enter");
    app.seed_pref(|p| p.mouse = true);
    // From a page, a section click goes back to the list first.
    let at = spot_of(&render(&app, 120, 30), "Theme");
    click(&mut app, at);
    assert_eq!((app.mode.clone(), app.settings_section), (Mode::Sections, SettingsSection::Theme));
    let at = spot_of(&render(&app, 120, 30), "nord");
    click(&mut app, at);
    assert!(matches!(app.mode, Mode::Theme { .. }), "{:?}", app.mode);
    assert_eq!(app.theme.flavor, crate::theme::Flavor::Nord, "kept, and worn");
}

/// Workspace is a column choice, reachable by mouse only where filing is allowed.
#[test]
fn a_click_changes_the_column_workspace_where_tickets_can_be_filed() {
    use mesimon_core::board::WorkspaceStrategy;
    let mut app = app_graphite(fixture(false));
    app.cursor_row = None;
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let at = spot_of(&render(&app, 120, 33), "Workspace");
    click(&mut app, at);
    assert_eq!(app.board.columns[0].settings.workspace, Some(WorkspaceStrategy::Worktree));
    let at = spot_of(&render(&app, 120, 33), "Workspace");
    click(&mut app, at);
    assert_eq!(app.board.columns[0].settings.workspace, Some(WorkspaceStrategy::SharedCheckout));
    let lines = render(&app, 120, 33);
    assert!(lines.iter().any(|l| l.contains("Workspace") && l.contains("● shared checkout")));
    assert!(!lines.iter().any(|l| l.contains("Board default")));
    click(&mut app, spot_of(&lines, "Filed here"));
    let lines = render(&app, 120, 33);
    assert!(!lines.iter().any(|l| l.contains("Workspace")));
    click(&mut app, spot_of(&lines, "Filed here"));
    let lines = render(&app, 120, 33);
    assert!(lines.iter().any(|l| l.contains("Workspace") && l.contains("● shared checkout")));
    assert_eq!(app.board.workspace, None);
}

/// The External drawer is the one list a click only walks: its Enter takes
/// over a session started elsewhere, which takes a second click.
#[test]
fn a_click_in_the_drawer_only_walks() {
    let mut app = app_graphite(fixture(false));
    app.external = vec![external_item(1), external_item(2)];
    app.mode = Mode::External { idx: 0 };
    let lines = render(&app, 120, 30);
    let second = app.external[1].name.clone().expect("named");
    click(&mut app, spot_of(&lines, &second));
    assert!(matches!(app.mode, Mode::External { idx: 1 }), "walked, nothing adopted");
}

/// The wheel moves three cards in the column under the pointer, and clamps
/// at the top rather than climbing onto the header.
#[test]
fn the_wheel_walks_the_column_under_it() {
    use ratatui::crossterm::event::MouseEventKind;
    let mut board = fixture(false);
    for n in 8..=10 {
        board.tickets.push(ticket(
            n,
            &format!("T-{n}"),
            &format!("Extra card {n}"),
            "in progress",
            "a",
        ));
    }
    let mut app = app_graphite(board);
    let lines = render(&app, 120, 30);
    let at = spot_of(&lines, "Extra card 10");
    mouse(&mut app, MouseEventKind::ScrollDown, at);
    assert_eq!(app.cursor_row, Some(3), "one event advances exactly three rows");
    assert_eq!(app.selected_ticket().map(|t| t.id), Some(ulid_n(10)));
    render(&app, 120, 30);
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    assert_eq!(
        app.selected_ticket().map(|t| t.id),
        Some(ulid_n(3)),
        "one event returns exactly three rows"
    );
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    assert_eq!(app.cursor_row, Some(0), "the wheel stops at the top card");
}

/// The hover lights what the pointer is over and nothing else: a hint's
/// word one step up the ramp (the footer is already on the raised
/// surface, so its ground stays), a card on the ground between the page
/// and the cursor's surface — and a card under a dialog not at all.
#[test]
fn the_hover_lights_the_spot_under_the_pointer() {
    let mut app = app_graphite(fixture(false));
    let lines = render(&app, 120, 30);
    let hint = spot_of(&lines, "? keys");
    let card = spot_of(&lines, "Keymap validator");
    let hover = app.theme.hover_bg().expect("true colour has a hover ground");
    let rest = cells(&app, 120, 30);
    assert!(rest.content().iter().all(|c| c.bg != hover), "no pointer, no hover");

    app.pointer.set(Some((hint.0 + 2, hint.1)));
    let lit = cells(&app, 120, 30);
    assert!(lit[(hint.0 + 3, hint.1)].fg != rest[(hint.0 + 3, hint.1)].fg, "the word lifts");
    let changed: Vec<u16> = (0..120).filter(|x| lit[(*x, hint.1)] != rest[(*x, hint.1)]).collect();
    assert!(
        !changed.is_empty() && changed.iter().all(|x| (hint.0..hint.0 + 6).contains(x)),
        "exactly the hint: {changed:?}"
    );

    app.pointer.set(Some(card));
    let lit = cells(&app, 120, 30);
    assert_eq!(lit[card].bg, hover, "a card off the cursor takes the hover ground");
    assert!(lit[(card.0, card.1 + 3)].bg != hover, "and the row under it stays");

    app.mode = Mode::Menu { idx: 0 };
    let under = cells(&app, 120, 30);
    assert!(under.content().iter().all(|c| c.bg != hover), "a dialog covers the board");
}

/// A folded column's title is its header (T-1142, user: "collapsed column
/// mouse hover indicate only when hovering title, not all column"): the
/// hover lights its count and letters and a click there opens it; the
/// strip under the title neither lights nor opens.
#[test]
fn a_folded_column_lights_and_opens_on_its_title_only() {
    let mut app = app_graphite(fixture(true));
    app.cursor_col = 0;
    let lines = render(&app, 100, 24);
    let x = 97;
    assert_eq!(lines[2].chars().nth(x as usize), Some('1'), "the spine's count: {lines:#?}");
    assert_eq!(lines[7].chars().nth(x as usize), Some('E'), "its last letter: {lines:#?}");
    let hover = app.theme.hover_bg().expect("true colour has a hover ground");
    let rest = cells(&app, 100, 24);

    app.pointer.set(Some((x, 4)));
    let lit = cells(&app, 100, 24);
    for y in 2..=7 {
        assert_eq!(lit[(x, y)].bg, hover, "row {y} of the title lights");
    }
    let changed: Vec<u16> = (0..24).filter(|y| lit[(x, *y)] != rest[(x, *y)]).collect();
    assert_eq!(changed, (2..=7).collect::<Vec<_>>(), "the title and nothing under it");

    app.pointer.set(Some((x, 12)));
    let under = cells(&app, 100, 24);
    assert!(under.content().iter().all(|c| c.bg != hover), "under the title, no hover");

    click(&mut app, (x, 12));
    assert_eq!(app.cursor_col, 0, "a click under the title opens nothing");
    render(&app, 100, 24);
    click(&mut app, (x, 4));
    assert_eq!(app.cursor_col, 3, "a click on the title opens the column");
}

/// A tag picker cell is a click away: the first puts the picker's cursor
/// on it, the second is its Enter — the tag goes to the daemon.
#[test]
fn a_click_picks_a_tag_then_wears_it() {
    let (mut app, sent) = App::for_test_logged(
        fixture_tagged(),
        Theme::new(Flavor::Graphite, Profile::TrueColor),
        false,
    );
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.tag_armed = Some(crate::app::TagArm::new(Some(ulid_n(3))));
    let at = spot_of(&render(&app, 120, 30), "REGR");
    click(&mut app, at);
    let arm = app.tag_armed.as_ref().expect("still open");
    assert_eq!((arm.row, arm.col), (0, 2));
    assert!(sent.borrow().iter().all(|c| !c.contains("Tag")), "{:?}", sent.borrow());
    render(&app, 120, 30);
    click(&mut app, at);
    assert!(sent.borrow().iter().any(|c| c.contains("Tag")), "{:?}", sent.borrow());
}

/// The ticket page's rail: a click lands on a row, the wheel walks it, and
/// anywhere else the wheel scrolls nothing it should not.
#[test]
fn a_click_and_the_wheel_walk_the_rail() {
    use ratatui::crossterm::event::MouseEventKind;
    let mut app = app_graphite(fixture(false));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    let (x, y) = spot_of(&lines, "SESSIONS");
    // The second session row: one line each, under the heading and a blank.
    click(&mut app, (x + 2, y + 3));
    assert!(matches!(app.screen, Screen::Ticket { rail_idx: 1, .. }), "{:?}", app.screen);
    render(&app, 120, 30);
    mouse(&mut app, MouseEventKind::ScrollUp, (x + 2, y + 3));
    assert!(matches!(app.screen, Screen::Ticket { rail_idx: 0, .. }), "{:?}", app.screen);
}

/// The ask field open on the ticket page (T-1260): the wheel over the
/// preview still scrolls it, the field keeps its text and stays open, and
/// over the rail the wheel walks nothing.
#[test]
fn the_wheel_scrolls_the_preview_while_asking() {
    use ratatui::crossterm::event::MouseEventKind;
    let long: String = (1..=60).map(|i| format!("row {i:02} of the reply\n\n")).collect();
    let path = write_transcript("wheel-while-asking", &reply_record(&long));
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    ask_field(&mut app, "keep going", false);
    let lines = render(&app, 120, 30);
    assert_eq!(app.preview.view.get().offset, 0, "a fresh page starts at the top");
    let at = spot_of(&lines, "row 01 of the reply");
    mouse(&mut app, MouseEventKind::ScrollDown, at);
    let lines = render(&app, 120, 30);
    assert_eq!(app.preview.view.get().offset, 3, "one notch is three rows");
    assert!(matches!(app.mode, Mode::Input { .. }), "the field stays open");
    assert!(lines.iter().any(|l| l.contains("keep going")), "{}", lines.join("\n"));
    mouse(&mut app, MouseEventKind::ScrollUp, at);
    render(&app, 120, 30);
    assert_eq!(app.preview.view.get().offset, 0);

    let (x, y) = spot_of(&lines, "SESSIONS");
    mouse(&mut app, MouseEventKind::ScrollDown, (x + 2, y + 3));
    assert!(matches!(app.screen, Screen::Ticket { rail_idx: 0, .. }), "{:?}", app.screen);
    assert!(matches!(app.mode, Mode::Input { .. }), "the field stays open");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A diff's file list: a click opens the file in the pane.
#[test]
fn a_click_opens_a_diff_file() {
    let mut app = app_graphite(fixture(false));
    install_diff(&mut app);
    let at = spot_of(&render(&app, 120, 30), "tool.sh");
    click(&mut app, at);
    assert_eq!(app.diff.as_ref().map(|d| d.file_idx), Some(2));
}

/// The search picker: its preview is part of it — a click there is inside,
/// not a click away — and a click on a row is the row's Enter.
#[test]
fn the_search_picker_takes_clicks_on_both_halves() {
    let mut app = app_graphite(fixture(false));
    app.mode = Mode::Search(crate::app::Search::new());
    if let Mode::Search(s) = &mut app.mode {
        s.hits = mesimon_core::search::Searcher::new().rank(&app.board, "", true, &());
    }
    let lines = render(&app, 120, 30);
    let (second, id) = match &app.mode {
        Mode::Search(s) => (s.hits[1].key.text.clone(), s.hits[1].id),
        _ => unreachable!(),
    };
    let frames = app.frames.borrow().clone();
    assert_eq!(frames.len(), 2, "a list and a preview");
    let preview = frames[1];
    click(&mut app, (preview.x + 2, preview.y + 2));
    assert!(matches!(&app.mode, Mode::Search(_)), "the preview is inside the picker");
    render(&app, 120, 30);
    let at = spot_of(&lines, &format!(" {second} "));
    click(&mut app, (at.0 + 1, at.1));
    assert!(!matches!(&app.mode, Mode::Search(_)), "picked and closed in one click");
    assert_eq!(app.selected_ticket().map(|t| t.id), Some(id));
}

/// A click off a dialog whose row is being typed into keeps the words: Esc
/// would drop them unasked, and a stray click is not a decision.
#[test]
fn a_click_off_a_dialog_spares_a_field_being_typed() {
    let mut app = app_graphite(fixture(false));
    app.mode = Mode::Tiers { idx: 0, naming: Some(crate::text::EditBuffer::new(64)) };
    render(&app, 120, 30);
    assert_eq!(app.hits.borrow().at(0, 10), crate::mouse::Hit::Outside, "the click is off it");
    click(&mut app, (0, 10));
    assert!(matches!(app.mode, Mode::Tiers { naming: Some(_), .. }), "the field stays");
}

/// The hover peek: a card the pointer rests on opens in place, as `p`
/// opens the cursor's — the cards below it move down and stay readable —
/// and stays open until the pointer rests on something else, so leaving it
/// moves nothing under the pointer. A key puts the board back.
#[test]
fn a_card_the_pointer_rests_on_opens_its_reply() {
    use ratatui::crossterm::event::MouseEventKind;
    let path = write_transcript("hover-peek", &reply_record("Rebased and green."));
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    let lines = render(&app, 120, 30);
    let at = spot_of(&lines, "Fix OSC");
    let below = spot_of(&lines, "Adopt drawer");
    mouse(&mut app, MouseEventKind::Moved, at);
    let swept = render(&app, 120, 30);
    assert!(!swept.iter().any(|l| l.contains("Rebased and green")), "not while sweeping");

    let rest = |app: &App| {
        let past = std::time::Instant::now() - std::time::Duration::from_secs(1);
        app.hover.set(app.hover.get().map(|(t, _)| (t, past)));
    };
    rest(&app);
    let opened = render(&app, 120, 30);
    assert_eq!(spot_of(&opened, "Fix OSC"), at, "the card stays where it was");
    let reply = spot_of(&opened, "Rebased and green");
    assert!(reply.1 > at.1, "the reply under the card: {opened:#?}");
    let moved = spot_of(&opened, "Adopt drawer");
    assert!(moved.1 > reply.1 && moved.0 == below.0, "the card below moves down, whole");

    // Onto the card below: the open one stays until the pointer settles.
    mouse(&mut app, MouseEventKind::Moved, moved);
    assert!(render(&app, 120, 30).iter().any(|l| l.contains("Rebased and green")), "still open");
    rest(&app);
    assert_ne!(app.hover_peek(), Some(ulid_n(3)), "settled on another card: the first closes");

    mouse(&mut app, MouseEventKind::Moved, at);
    rest(&app);
    assert_eq!(app.hover_peek(), Some(ulid_n(3)));
    app.on_key(KeyCode::Char('j'), KeyModifiers::NONE).expect("key");
    assert!(app.hover_peek().is_none(), "a key gives the board back");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A drag selects text and the release copies it — the terminal's own
/// selection is what reading the mouse takes, so the board gives it back.
/// The press that starts a drag presses nothing.
#[test]
fn a_drag_selects_text_and_the_release_copies_it() {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind};
    let mut app = app_graphite(fixture(false));
    let lines = render(&app, 120, 30);
    let at = spot_of(&lines, "Grapheme truncation");
    let before = app.selected_ticket().map(|t| t.id);
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), (at.0 + 8, at.1));
    let buf = cells(&app, 120, 30);
    assert_eq!(buf[(at.0 + 4, at.1)].bg, app.theme.rest.base, "lit: the ink is its ground");
    assert_eq!(buf[(at.0 + 4, at.1)].fg, app.theme.bg.expect("painted"), "the page its letters");
    assert_eq!(app.selected_text.borrow().as_str(), "Grapheme");
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), (at.0 + 8, at.1));
    let copied = crate::clipboard::COPIED.with(|c| c.borrow().last().cloned());
    assert_eq!(copied.as_deref(), Some("Grapheme"));
    assert_eq!(app.status, "selection copied");
    assert_eq!(app.selected_ticket().map(|t| t.id), before, "a drag is not a click");
    assert!(app.selection.get().is_none());
}

/// A double-click on text selects the word under it and the release
/// copies it (T-1209), so a key or a path needs no careful drag; held, it
/// drags by whole words. On a
/// card the second click still opens it (T-716), and a second press past
/// the double-click window is a click of its own.
#[test]
fn a_double_click_selects_a_word_and_the_release_copies_it() {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind};
    let mut app = app_graphite(fixture(false));
    let lines = render(&app, 120, 30);
    // The cursor card's line over the footer: plain text, no spot.
    let line = spot_of(&lines, "Decay treatments ∙");
    let first = (line.0 + "Decay ".len() as u16, line.1);
    let at = (first.0 + 3, first.1);
    click(&mut app, at);
    render(&app, 120, 30);
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
    let buf = cells(&app, 120, 30);
    assert_eq!(app.selected_text.borrow().as_str(), "treatments");
    assert_eq!(buf[first].fg, app.theme.bg.expect("painted"), "lit from the word's first cell");
    assert_ne!(buf[(first.0 - 1, first.1)].fg, app.theme.bg.expect("painted"), "not the blank");
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), at);
    let copied = crate::clipboard::COPIED.with(|c| c.borrow().last().cloned());
    assert_eq!(copied.as_deref(), Some("treatments"));
    assert_eq!(app.status, "selection copied");
    assert!(app.selection.get().is_none());

    // Held after the second press, a drag grows by whole words: back onto
    // the word before, then forward past where it began.
    let decay = (line.0 + 1, line.1);
    let created = spot_of(&lines, "created >1y");
    for (to, words) in
        [(decay, "Decay treatments"), ((created.0 + 2, created.1), "treatments ∙ created")]
    {
        click(&mut app, at);
        render(&app, 120, 30);
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
        render(&app, 120, 30);
        mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), to);
        render(&app, 120, 30);
        assert_eq!(app.selected_text.borrow().as_str(), words);
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), to);
        let copied = crate::clipboard::COPIED.with(|c| c.borrow().last().cloned());
        assert_eq!(copied.as_deref(), Some(words));
    }
    // Dragged back onto its own word, it is that word again.
    click(&mut app, at);
    render(&app, 120, 30);
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), decay);
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), first);
    render(&app, 120, 30);
    assert_eq!(app.selected_text.borrow().as_str(), "treatments");
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), first);

    // Slow: the second press is a click again, and selects nothing.
    app.status.clear();
    click(&mut app, at);
    app.last_click.set(app.last_click.get().map(|(at, when)| {
        (at, when - crate::app::DOUBLE_CLICK - std::time::Duration::from_millis(1))
    }));
    render(&app, 120, 30);
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
    render(&app, 120, 30);
    assert!(app.selected_text.borrow().is_empty(), "past the window");
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), at);
    assert!(app.status.is_empty());

    // A card: the first click selects it, the second opens its page.
    let card = spot_of(&lines, "Grapheme truncation");
    click(&mut app, card);
    render(&app, 120, 30);
    click(&mut app, card);
    assert!(matches!(app.screen, crate::app::Screen::Ticket { .. }), "the card opened");
    assert!(app.status.is_empty(), "nothing copied");
}

/// A click in text being typed puts the cursor there (T-716): in the
/// composer's one-line title on its card, then — grown into the dialog —
/// in its title and in the body, which takes the keys from the title.
#[test]
fn a_click_places_the_cursor_in_text_being_typed() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 0;
    let buffer = crate::text::EditBuffer::from_text(
        "Ship the diff viewer".into(),
        mesimon_core::board::TITLE_MAX_BYTES,
    );
    app.mode = Mode::Input {
        purpose: crate::app::InputPurpose::Create {
            workspace: None,
            tags: Vec::new(),
            description: None,
            images: Vec::new(),
            plan: false,
            tier: None,
        },
        buffer,
    };
    let lines = render(&app, 120, 30);
    let at = spot_of(&lines, "diff viewer");
    click(&mut app, at);
    let Mode::Input { buffer, .. } = &app.mode else { panic!("still typing") };
    assert_eq!(buffer.width_before_cursor(), "Ship the ".len(), "before the word clicked");

    app.handle_key(KeyCode::Tab, KeyModifiers::NONE).expect("tab");
    if let Mode::Editor(ed) = &mut app.mode {
        ed.grow =
            Some((ratatui::layout::Rect::default(), std::time::Instant::now() - crate::app::GROW));
        ed.body.paste("first line\nsecond line");
    }
    let lines = render(&app, 120, 30);
    click(&mut app, spot_of(&lines, "second line"));
    let Mode::Editor(ed) = &app.mode else { panic!("the dialog") };
    assert_eq!(ed.focus, crate::app::Field::Body);
    assert_eq!(ed.body.cursor(), "first line\n".len());

    let lines = render(&app, 120, 30);
    let title = spot_of(&lines, "diff viewer");
    click(&mut app, (title.0 + 5, title.1));
    let Mode::Editor(ed) = &app.mode else { panic!("the dialog") };
    assert_eq!(ed.focus, crate::app::Field::Title, "the title takes the keys back");
    assert_eq!(ed.title.width_before_cursor(), "Ship the diff ".len());
}

/// A field typed in place in a dialog row takes the click too.
#[test]
fn a_click_places_the_cursor_in_a_dialog_field() {
    let mut app = app_graphite(fixture(false));
    app.mode = Mode::Tiers {
        idx: 0,
        naming: Some(crate::text::EditBuffer::from_text("fast and cheap".into(), 64)),
    };
    let lines = render(&app, 120, 30);
    click(&mut app, spot_of(&lines, "cheap"));
    let Mode::Tiers { naming: Some(buf), .. } = &app.mode else { panic!("still naming") };
    assert_eq!(buf.width_before_cursor(), "fast and ".len());
}

/// A selection reads on every surface (T-716): on the footer band and the
/// cursor card — both on the cursor's surface, which the selection first
/// wore and vanished into — its cells differ from that surface, and their
/// letters from their ground, in every flavor and profile.
#[test]
fn a_selection_reads_on_every_surface() {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind};
    for flavor in Flavor::ALL {
        for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Mono] {
            let mut app = App::for_test(fixture(false), Theme::new(flavor, profile));
            render(&app, 120, 30);
            // Corner to corner: the header, the cursor card, the footer.
            mouse(&mut app, MouseEventKind::Down(MouseButton::Left), (0, 0));
            mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), (119, 29));
            let buf = cells(&app, 120, 30);
            for c in buf.content() {
                if profile == Profile::Mono {
                    assert!(c.modifier.contains(Modifier::REVERSED), "{flavor:?}");
                    continue;
                }
                assert_ne!(c.fg, c.bg, "{flavor:?} {profile:?}: letters on their own ground");
                assert!(c.bg != Color::Reset && c.fg != Color::Reset, "{flavor:?} {profile:?}");
                assert!(
                    Some(c.bg) != app.theme.selected_bg,
                    "{flavor:?} {profile:?}: the cursor's surface"
                );
            }
        }
    }
}

// ---- setup (T-816) ---------------------------------------------------------

/// A board that was just made, Setup open over it on its first page, then
/// `keys` pressed.
fn setting_up(keys: &str) -> App {
    let mut board = fixture(false);
    board.setup_pending = true;
    let mut app = app_graphite(board);
    assert!(matches!(app.mode, Mode::Normal), "Setup waits to be armed");
    app.setup_armed = true;
    app.open_setup();
    assert!(matches!(app.mode, Mode::Setup), "a board that waits for Setup opens it");
    for c in keys.chars() {
        let code = match c {
            '\n' => KeyCode::Enter,
            '<' => KeyCode::Esc,
            c => KeyCode::Char(c),
        };
        app.handle_key(code, KeyModifiers::NONE).expect("key");
    }
    app
}

/// A click under Setup reaches nothing of the board's (T-816): only its own
/// key hints press, as keys through its keymap.
#[test]
fn a_click_under_setup_reaches_only_its_keys() {
    let card = spot_of(&render(&app_graphite(fixture(false)), 120, 30), "Decay treatments");
    let mut app = setting_up("");
    let frame = render(&app, 120, 30);
    click(&mut app, card);
    assert!(matches!(app.mode, Mode::Setup), "{:?}", app.mode);
    let next = spot_of(&frame, "enter next");
    click(&mut app, (next.0 + 1, next.1));
    assert!(matches!(app.mode, Mode::Setup));
    assert_eq!(app.setup.as_ref().map(|s| s.at), Some(1), "the hint pressed its key");
    let quit = spot_of(&render(&app, 120, 30), "q quit setup");
    click(&mut app, (quit.0, quit.1));
    assert!(matches!(app.mode, Mode::Normal), "q left Setup");
}

#[test]
fn golden_setup_first_page() {
    golden("setup_work_120x30", &render(&setting_up(""), 120, 30));
}

/// With pull requests, the next page is the last (T-1123): the rest is
/// the recommended setting, said in one line under the question.
#[test]
fn golden_setup_pull_requests() {
    golden("setup_ready_prs_120x30", &render(&setting_up("j\n"), 120, 30));
}

/// Like another board (T-1532), with two boards open: the answer under
/// the cursor, the board list, the three switches, and the ready page.
#[test]
fn golden_setup_like_another_board() {
    for (keys, name) in [
        ("jjj", "setup_like_120x30"),
        ("jjj\nj", "setup_like_which_120x30"),
        ("jjj\nj\n", "setup_like_parts_120x30"),
        ("jjj\nj\n ", "setup_like_parts_off_120x30"),
        ("jjj\nj\n\n", "setup_like_ready_120x30"),
    ] {
        let mut board = fixture(false);
        board.setup_pending = true;
        let mut app = app_graphite(board);
        app.setup_armed = true;
        app.open_setup();
        let s = app.setup.as_mut().expect("setup");
        s.sources = Some(crate::boards::sample_sources());
        for c in keys.chars() {
            let code = if c == '\n' { KeyCode::Enter } else { KeyCode::Char(c) };
            app.handle_key(code, KeyModifiers::NONE).expect("key");
        }
        golden(name, &render(&app, 120, 30));
    }
}

#[test]
fn golden_setup_ready_narrow() {
    golden("setup_ready_80x24", &render(&setting_up("s"), 80, 24));
}

// ---- the guided tour (T-763) ----------------------------------------------

/// The board with the tour open from the menu, on lesson `n`, its playback
/// stepped `beats` keys in.
fn touring(n: usize) -> App {
    let mut app = app_graphite(fixture(false));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).expect("menu");
    let row = mesimon_core::keymap::menu_items(&app.ctx())
        .iter()
        .position(|m| m.verb == mesimon_core::keymap::Verb::Tour)
        .expect("the menu offers the tour");
    for _ in 0..row {
        press(&mut app, 'j');
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("open");
    assert!(matches!(app.mode, Mode::Tour), "the row opens the tour");
    for _ in 0..n {
        press(&mut app, 'j');
    }
    app
}

#[test]
fn golden_tour_140() {
    golden("tour_140x40", &render(&touring(0), 140, 40));
}

/// Narrower than the list and a board beside it: the lesson alone, its
/// place in the frame's tail.
#[test]
fn golden_tour_narrow_90() {
    golden("tour_narrow_90x30", &render(&touring(3), 90, 30));
}

#[test]
fn the_tour_closes_on_esc_and_q_back_to_the_board() {
    for key in [KeyCode::Esc, KeyCode::Char('q')] {
        let mut app = touring(1);
        app.handle_key(key, KeyModifiers::NONE).expect("key");
        assert!(matches!(app.mode, Mode::Normal), "{key:?}");
        assert!(app.tour.is_none(), "{key:?}: the practice board went with it");
    }
}

#[test]
fn trying_hands_the_practice_board_the_keys_and_the_real_board_keeps_its_own() {
    let mut app = touring(0);
    let before = app.board.tickets.len();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("try");
    assert!(app.tour.as_ref().is_some_and(|t| t.trying));
    press(&mut app, 'o');
    for c in "Practice".chars() {
        press(&mut app, c);
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("file");
    let tour = app.tour.as_ref().expect("tour");
    assert!(tour.is_done(0), "filing a ticket on the practice board is the lesson done");
    assert_eq!(app.board.tickets.len(), before, "the real board got nothing");
    assert!(render(&app, 140, 40).iter().any(|l| l.contains("✓ done")));
    // q on the practice board gives the keys back, and the tour stays.
    press(&mut app, 'q');
    assert!(matches!(app.mode, Mode::Tour));
    assert!(!app.tour.as_ref().expect("tour").trying);
    assert!(!app.quit, "q on the practice board quits nothing");
}

#[test]
fn tour_dump() {
    if std::env::var_os("MESIMON_TOUR_SHOW").is_none() {
        return;
    }
    let app = touring(0);
    for l in render(&app, 140, 40) {
        println!("{l}");
    }
}

/// T-817: the board mid-move — Adopt drawer import taken from IN PROGRESS
/// to the top of REVIEW by another mover — `ms` into its glide.
fn app_gliding(ms: u64) -> App {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(4)) {
        t.column = "review".into();
        t.order = "0".into();
    }
    let mut app = app_graphite(b);
    app.glides.push(crate::glide::Glide {
        ticket: ulid_n(4),
        was: ("in progress".into(), "b".into()),
        start: mesimon_core::clock::now_ms() - ms,
        right: true,
        was_cursor: false,
    });
    app
}

fn braille(buf: &ratatui::buffer::Buffer, x: u16, y: u16) -> bool {
    buf[(x, y)].symbol().chars().any(|c| ('\u{2801}'..='\u{28FF}').contains(&c))
}

/// T-817: while the trail runs, the card is a ghost where it was and not
/// yet where it went, and the trail is in the gutter between the two
/// columns, never on a card. As it fades in, the near end comes first.
#[test]
fn a_moved_card_leaves_a_ghost_and_a_trail_in_the_gutter() {
    use crate::glide::{IN_MS, OUT_MS, TRAIL_MS};
    let app = app_gliding(OUT_MS + TRAIL_MS / 3);
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let ghost = lines.iter().position(|l| l.contains("Adopt drawer import")).expect("the ghost");
    let at = lines[ghost].find("Adopt").expect("x");
    assert!(at < 60, "in the column it left: {}", lines[ghost]);
    assert_eq!(lines.iter().filter(|l| l.contains("Adopt drawer")).count(), 1, "not landed yet");
    // The gutter between IN PROGRESS and REVIEW is x = 60.
    let gutter: Vec<u16> = (0..30).filter(|&y| braille(&buf, 60, y)).collect();
    assert!(!gutter.is_empty(), "the trail runs down the gutter:\n{}", lines.join("\n"));
    // Inside REVIEW, past the cell it enters by, only a card's own spinner
    // glyph (x = 63) is braille.
    for y in 0..30u16 {
        for x in 62..90u16 {
            assert!(!braille(&buf, x, y) || x == 63, "a trail dot on a REVIEW card at {x},{y}");
        }
    }

    let app = app_gliding(OUT_MS + TRAIL_MS + IN_MS / 2);
    let lines = render(&app, 120, 30);
    let review: Vec<&str> = lines.iter().filter_map(|l| l.get(61..)).collect();
    assert!(review.iter().any(|l| l.contains("Adopt")), "the near end is in");
    assert!(!review.iter().any(|l| l.contains("Adopt drawer import")), "the far end is not yet");
    assert!(
        lines.iter().any(|l| l.get(..60).is_some_and(|h| h.contains("Adopt drawer import"))),
        "the ghost stands until it lands"
    );

    let app = app_gliding(crate::glide::GLIDE_MS + 10);
    let lines = render(&app, 120, 30);
    let found: Vec<&String> = lines.iter().filter(|l| l.contains("Adopt drawer import")).collect();
    assert_eq!(found.len(), 1, "landed, and the ghost gone");
    assert!(found[0].find("Adopt").expect("x") > 60, "in REVIEW: {}", found[0]);
}

/// T-817: a moved card the cursor has not rested on wears a bold glyph,
/// and holds still — two frames apart are the same cells; a card with no
/// glyph wears a bold title instead. Seen, neither is bold.
#[test]
fn an_unseen_moved_card_wears_a_bold_glyph() {
    use ratatui::style::Modifier;
    let mut app = app_gliding(crate::glide::GLIDE_MS + 2_500);
    app.cursor_col = 3;
    app.cursor_row = Some(0);
    let still = cells(&app, 120, 30);
    let now = mesimon_core::clock::now_ms();
    app.unseen_moves.insert(ulid_n(4), now - 10);
    app.unseen_moves.insert(ulid_n(1), now - 10);
    let marked = cells(&app, 120, 30);
    let at = |buf: &ratatui::buffer::Buffer, needle: &str| {
        let lines = lines_of(buf);
        let y = lines.iter().position(|l| l.contains(needle)).expect(needle);
        let x = lines[y].find(needle).expect(needle);
        (lines[y][..x].chars().count() as u16, y as u16)
    };
    let (x, y) = at(&marked, "Adopt drawer import");
    let glyph = (x - 2, y);
    assert!(marked[glyph].modifier.contains(Modifier::BOLD), "the glyph is bold");
    assert!(!still[glyph].modifier.contains(Modifier::BOLD), "and was not before");
    assert!(!marked[(x + 1, y)].modifier.contains(Modifier::BOLD), "the title is not");
    let (x, y) = at(&marked, "Decay treatments");
    assert!(marked[(x, y)].modifier.contains(Modifier::BOLD), "no glyph: the title carries it");
    assert!(!still[(x, y)].modifier.contains(Modifier::BOLD));
    let again = cells(&app, 120, 30);
    let (x, y) = at(&again, "Decay treatments");
    assert_eq!(again[(x + 3, y)], marked[(x + 3, y)], "it holds still");
}

/// T-817: a card on the move is its title row alone where it went, until
/// it has landed, and then it opens a row at a time.
#[test]
fn a_moving_card_is_one_row_and_opens_once_landed() {
    use crate::glide::{GLIDE_MS, IN_MS, OUT_MS, ROW_MS, TRAIL_MS};
    let agent_rows = |ms: u64| {
        let mut app = app_gliding(ms);
        // A shell beside its agent: the cursor's card then lists both.
        app.board_mut().sessions.push(session(
            42,
            ulid_n(4),
            SessionKind::Bash,
            SessionState::Running,
        ));
        app.cursor_col = 2;
        app.cursor_row = Some(0);
        let lines = render(&app, 120, 30);
        lines.iter().filter(|l| l.get(61..).is_some_and(|r| r.contains("claude"))).count()
    };
    assert_eq!(agent_rows(GLIDE_MS + 2_500), 1, "landed and opened: the card shows its agent");
    assert_eq!(agent_rows(OUT_MS + TRAIL_MS / 2), 0, "one row while the trail runs");
    assert_eq!(agent_rows(OUT_MS + TRAIL_MS + IN_MS / 2), 0, "and while it fades in");
    assert_eq!(agent_rows(GLIDE_MS + 10), 0, "the title first");
    assert_eq!(agent_rows(GLIDE_MS + ROW_MS + 10), 1, "then the next row");
}

/// T-817: a moving card's ghost is drawn as the card looked — open, with
/// every `P` card — and gives up its rows one at a time, down to its title
/// row.
#[test]
fn a_moving_cards_ghost_shrinks_a_row_at_a_time() {
    use crate::glide::ROW_MS;
    // The rows under the ghost's title in IN PROGRESS, by cells.
    let ghost_rows = |ms: u64| {
        let mut app = app_gliding(ms);
        app.peek_all = true;
        let lines = render(&app, 120, 30);
        let column: Vec<String> =
            lines.iter().map(|l| l.chars().skip(31).take(29).collect()).collect();
        let title = column.iter().position(|l| l.contains("Adopt drawer")).expect("the ghost");
        column[title + 1..].iter().take_while(|l| !l.trim().is_empty()).count()
    };
    let whole = ghost_rows(1);
    assert!(whole >= 1, "the ghost starts as the open card it was");
    assert_eq!(ghost_rows(ROW_MS + 10), whole - 1, "one row given up");
    assert_eq!(ghost_rows(ROW_MS * (whole as u64 + 1)), 0, "down to its title row");
}

/// T-817: the card the cursor rode away leaves a ghost that is the card
/// as the cursor showed it — its queued ask, its agent and its shell
/// listed — without the cursor's band, and it gives those rows up one at a
/// time.
#[test]
fn the_cursors_card_leaves_an_open_ghost_that_shrinks() {
    use crate::glide::ROW_MS;
    let ghost = |ms: u64| {
        let mut app = app_gliding(ms);
        app.board_mut().sessions.push(session(
            42,
            ulid_n(4),
            SessionKind::Bash,
            SessionState::Running,
        ));
        app.glides[0].was_cursor = true;
        app.pending = vec![pending_ask(4, &[])];
        app.cursor_col = 2;
        app.cursor_row = Some(0);
        let buf = cells(&app, 120, 30);
        let lines = lines_of(&buf);
        let column: Vec<String> =
            lines.iter().map(|l| l.chars().skip(31).take(29).collect()).collect();
        let title = column.iter().position(|l| l.contains("Adopt drawer")).expect("the ghost");
        let rows = column[title + 1..].iter().take_while(|l| !l.trim().is_empty()).count();
        (rows, buf[(36, title as u16)].bg, buf[(36, 0)].bg)
    };
    let (whole, band, ground) = ghost(1);
    assert!(whole >= 2, "its ask and its sessions are listed: {whole} rows");
    assert_eq!(band, ground, "without the cursor's band");
    assert_eq!(ghost(ROW_MS + 10).0, whole - 1, "one row given up");
    assert_eq!(ghost(ROW_MS * (whole as u64 + 1)).0, 0, "down to its title row");
}

/// T-817: under a card's dialog the rest of the board recedes and the
/// card stays as it was, lit.
#[test]
fn the_board_recedes_behind_a_cards_dialog() {
    let mut plain = app_graphite(fixture(false));
    plain.cursor_col = 1;
    plain.cursor_row = Some(0);
    let before = cells(&plain, 120, 30);
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    app.mode = Mode::Summary { ticket: ulid_n(3), idx: 0 };
    let after = cells(&app, 120, 30);
    let row = |buf: &ratatui::buffer::Buffer, needle: &str| {
        lines_of(buf).iter().position(|l| l.contains(needle)).expect(needle) as u16
    };
    let (decay, fix) = (row(&after, "Decay treatments"), row(&after, "Fix OSC-11"));
    assert_ne!(after[(6, decay)].fg, before[(6, decay)].fg, "another card recedes");
    assert_eq!(after[(36, fix)].fg, before[(36, fix)].fg, "the card the dialog is about stays");
    assert_eq!(after[(36, fix)].bg, before[(36, fix)].bg, "lit, as the cursor's card");
}

/// T-1144: the editor on a ticket's note stands beside the card it came
/// from — the card whole and lit, the rest of the board receded — and the
/// new ticket's dialog recedes the board as well.
#[test]
fn the_editor_dialog_leaves_its_card_lit_and_recedes_the_board() {
    let at = |app: &mut App| {
        app.cursor_col = 1;
        app.cursor_row = Some(0);
    };
    let mut plain = app_graphite(fixture(false));
    at(&mut plain);
    let before = cells(&plain, 120, 30);
    let row = |buf: &ratatui::buffer::Buffer, needle: &str| {
        lines_of(buf).iter().position(|l| l.contains(needle)).expect(needle) as u16
    };
    let mut app = app_graphite(fixture(false));
    at(&mut app);
    app.mode = Mode::Editor(editor_on(
        crate::app::EditorPurpose::Note { ticket: ulid_n(3), note: None },
        "Fix OSC-11 detection",
        "",
    ));
    let after = cells(&app, 120, 30);
    let lines = lines_of(&after);
    let fix = row(&before, "Fix OSC-11");
    assert!(lines[fix as usize].contains("Fix OSC-11 detection >1y"), "the card: {lines:?}");
    assert_eq!(after[(36, fix)].fg, before[(36, fix)].fg, "the card stays");
    assert_eq!(after[(36, fix)].bg, before[(36, fix)].bg, "lit, as the cursor's card");
    let decay = row(&after, "Decay treatments");
    assert_ne!(after[(6, decay)].fg, before[(6, decay)].fg, "another card recedes");

    let mut compose = app_graphite(fixture(false));
    at(&mut compose);
    compose.mode = Mode::Editor(editor_on(
        crate::app::EditorPurpose::Compose {
            workspace: None,
            tags: Vec::new(),
            plan: false,
            tier: None,
        },
        "Ship the diff viewer",
        "",
    ));
    let composing = cells(&compose, 120, 30);
    assert_ne!(composing[(6, decay)].fg, before[(6, decay)].fg, "the composer recedes it too");
}

// T-823: the snake shares the board, not a frozen picture of it. T-870: it
// comes out on its own; a test seats it the way `App::drive_arcade` does.
fn open_arcade(app: &mut App) {
    *app.arcade.borrow_mut() = Some(crate::arcade::Arcade::new(
        app.board.needs_you_tickets(mesimon_core::clock::now_ms()),
    ));
}

fn ctrl_g(app: &mut App) {
    app.handle_key(KeyCode::Char('g'), KeyModifiers::CONTROL).unwrap();
}

#[test]
fn golden_arcade_snake() {
    let mut app = app_graphite(fixture(true));
    open_arcade(&mut app);
    app.arcade.borrow_mut().as_mut().unwrap().seed_for_test(42);
    golden("arcade_snake_120x30", &render(&app, 120, 30));
    golden("arcade_snake_80x24", &render(&app, 80, 24));
}

#[test]
fn arcade_preserves_every_card_cell_and_the_header_in_every_profile() {
    for flavor in Flavor::ALL {
        for profile in
            [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
        {
            for (w, h) in [(80, 24), (120, 30)] {
                let mut app = App::for_test(fixture(true), Theme::new(flavor, profile));
                // Hold the working spinner still while comparing layers;
                // real-time spinner progress is deliberately independent.
                app.spin_epoch
                    .set(Some(std::time::Instant::now() + std::time::Duration::from_secs(60)));
                let before = cells(&app, w, h);
                let cards = app.spots.borrow().cards.clone();
                open_arcade(&mut app);
                let after = cells(&app, w, h);
                for card in &cards {
                    for y in card.y..card.y + card.rows {
                        for x in card.x..card.x + card.width {
                            assert_eq!(
                                before[(x, y)],
                                after[(x, y)],
                                "{flavor:?} {profile:?} card at {x},{y}"
                            );
                        }
                    }
                }
                for x in 0..w {
                    assert_eq!(before[(x, 0)], after[(x, 0)]);
                }
                for y in 2..h - 2 {
                    for x in 0..w {
                        if before[(x, y)].symbol() != " " {
                            assert_eq!(before[(x, y)], after[(x, y)], "existing ink at {x},{y}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn arcade_input_cannot_mutate_tickets_or_start_agents_and_escape_restores_navigation() {
    use mesimon_core::keymap::Scope;
    let (mut app, sent) = App::for_test_logged(
        fixture(false),
        Theme::new(Flavor::Graphite, Profile::TrueColor),
        false,
    );
    open_arcade(&mut app);
    render(&app, 120, 30);
    let cursor = (app.cursor_col, app.cursor_row);
    sent.borrow_mut().clear();
    ctrl_g(&mut app);
    assert!(app.ctx().game_human);
    for c in [' ', 'h', 'j', 'k', 'l', 'r', 'c', 'x', 'd', '>', '<', 'm', 'a', 'n', '1', '2'] {
        press(&mut app, c);
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(app.scope(), Scope::Arcade);
    assert_eq!((app.cursor_col, app.cursor_row), cursor);
    assert!(sent.borrow().is_empty(), "the snake sent requests: {:?}", sent.borrow());
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert_eq!(app.scope(), Scope::Board);
    press(&mut app, 'l');
    assert_ne!(app.cursor_col, cursor.0);
}

#[test]
fn arcade_shows_live_board_changes_without_interrupting_play() {
    let mut app = app_graphite(fixture(false));
    open_arcade(&mut app);
    render(&app, 120, 30);
    app.drive_arcade(std::time::Instant::now());
    assert!(app.arcade.borrow().as_ref().unwrap().playing());
    app.board_mut().tickets[0].title = "A fresh title while playing".into();
    let live = render(&app, 120, 30).join("\n");
    assert!(live.contains("A fresh title while playing"));
    app.board_mut().tickets.push(ticket(99, "T-99", "New live ticket", "done", "z"));
    let live = render(&app, 120, 30).join("\n");
    assert!(live.contains("New live ticket"));
    assert!(app.arcade.borrow().as_ref().unwrap().playing());
    assert!(!live.contains("space to continue"));
}

#[test]
fn arcade_keeps_playing_through_every_phase_of_a_card_move() {
    let mut app = app_gliding(0);
    open_arcade(&mut app);
    render(&app, 120, 30);
    app.drive_arcade(std::time::Instant::now());
    for ms in (0..=crate::glide::GLIDE_MS + 500).step_by(50) {
        app.glides[0].start = mesimon_core::clock::now_ms() - ms;
        render(&app, 120, 30);
        assert!(app.arcade.borrow().as_ref().unwrap().playing(), "at {ms}ms");
    }
}

#[test]
fn arcade_help_and_mouse_exit_use_the_same_keys() {
    use mesimon_core::keymap::Scope;
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let mut app = app_graphite(fixture(false));
    open_arcade(&mut app);
    render(&app, 120, 30);
    app.drive_arcade(std::time::Instant::now());
    assert!(app.arcade.borrow().as_ref().unwrap().playing());
    press(&mut app, '?');
    assert!(app.help);
    app.drive_arcade(std::time::Instant::now());
    assert!(!app.arcade.borrow().as_ref().unwrap().playing());
    press(&mut app, '?');
    app.drive_arcade(std::time::Instant::now());
    assert!(app.arcade.borrow().as_ref().unwrap().playing(), "help closed, the cpu plays on");
    let lines = render(&app, 120, 30);
    assert!(lines[29].contains("^g you play"), "{}", lines[29]);
    let x = lines[29].find("esc stop").expect("exit hint") as u16;
    app.prefs.mouse = true;
    for kind in [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left)] {
        app.on_mouse(MouseEvent { kind, column: x, row: 29, modifiers: KeyModifiers::NONE })
            .unwrap();
    }
    assert_eq!(app.scope(), Scope::Board);
}

/// T-870: the snake comes out after the idle hour on a calm board, and
/// only there; a key resets the clock without stopping a snake that is
/// out; `esc` stops it; the Settings switch holds it off. T-884: the
/// switch is off until the person turns it on, so out of the box the
/// board starts no game however long it sits.
#[test]
fn the_snake_comes_out_idle_on_a_calm_board_and_nowhere_else() {
    use mesimon_core::keymap::{Key, Scope, Verb};
    use ratatui::crossterm::event::Event as TermEvent;
    use std::time::{Duration, Instant};
    let mut app = app_graphite(fixture(false));
    let now = Instant::now();
    assert_eq!(app.idle_after, Duration::from_secs(3600));
    app.idle_after = Duration::ZERO;
    app.drive_arcade(now);
    assert!(!app.prefs.idle_snake);
    assert!(app.arcade.borrow().is_none(), "nobody turned it on");
    app.seed_pref(|p| p.idle_snake = true);
    app.idle_after = Duration::from_secs(3600);
    app.drive_arcade(now);
    assert!(app.arcade.borrow().is_none(), "an hour has not passed");
    app.idle_after = Duration::ZERO;
    // Not on a dialog, not unfocused, not while a ticket needs you.
    app.mode = Mode::Menu { idx: 0 };
    app.drive_arcade(now);
    assert!(app.arcade.borrow().is_none(), "the menu is open");
    app.mode = Mode::Normal;
    app.focused = false;
    app.drive_arcade(now);
    assert!(app.arcade.borrow().is_none(), "nobody is looking");
    app.focused = true;
    app.daemon_down = true;
    app.drive_arcade(now);
    assert!(app.arcade.borrow().is_none(), "the board is cut off");
    app.daemon_down = false;
    let mut lit = app_graphite(fixture(true));
    lit.seed_pref(|p| p.idle_snake = true);
    lit.idle_after = Duration::ZERO;
    lit.drive_arcade(now);
    assert!(lit.arcade.borrow().is_none(), "a ticket needs you");
    // A calm board: out it comes, the cpu's, and the board's keys are off.
    app.drive_arcade(now);
    assert!(app.arcade.borrow().is_some());
    assert_eq!(app.scope(), Scope::Arcade);
    assert!(app.arcade.borrow().as_ref().unwrap().cpu());
    render(&app, 120, 30);
    app.drive_arcade(now);
    assert!(app.arcade.borrow().as_ref().unwrap().playing());
    // A ticket needing you stops the cpu's snake outright.
    app.board_mut().sessions[2].state = SessionState::RequiresAction { reason: Reason::Permission };
    app.drive_arcade(now);
    assert!(app.arcade.borrow().is_none(), "a ticket needs you: the board is the board again");
    app.drive_arcade(now);
    assert!(app.arcade.borrow().is_none(), "and it stays off while the ticket does");
    app.board_mut().sessions[2].state = SessionState::Running;
    // Looking away holds it; looking back lifts the hold.
    app.drive_arcade(now);
    assert!(app.arcade.borrow().is_some());
    render(&app, 120, 30);
    app.on_event(TermEvent::FocusLost).unwrap();
    app.drive_arcade(now);
    assert!(!app.arcade.borrow().as_ref().unwrap().playing());
    app.on_event(TermEvent::FocusGained).unwrap();
    app.drive_arcade(now);
    assert!(app.arcade.borrow().as_ref().unwrap().playing());
    // A key is the person: the clock restarts, the snake stays out.
    app.idle_after = Duration::from_secs(3600);
    app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE).unwrap();
    app.handle_key(KeyCode::Char('?'), KeyModifiers::NONE).unwrap();
    assert!(app.arcade.borrow().is_some());
    assert!(now.saturating_duration_since(app.last_input) < Duration::from_secs(1));
    // `esc` stops it, and the clock is the keypress's.
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert!(app.arcade.borrow().is_none());
    assert_eq!(app.scope(), Scope::Board);
    app.drive_arcade(Instant::now());
    assert!(app.arcade.borrow().is_none(), "the esc was a key");
    // The Settings switch: off holds it off, and stops one that is out.
    app.idle_after = Duration::ZERO;
    app.drive_arcade(Instant::now());
    assert!(app.arcade.borrow().is_some());
    let ctx = app.ctx();
    app.dispatch(Verb::IdleSnake, Key::Enter, Scope::Menu, &ctx).unwrap();
    assert!(!app.prefs.idle_snake);
    assert!(app.arcade.borrow().is_none());
    assert!(app.status.contains("holds still"), "{}", app.status);
    app.drive_arcade(Instant::now());
    assert!(app.arcade.borrow().is_none());
    let ctx = app.ctx();
    app.dispatch(Verb::IdleSnake, Key::Enter, Scope::Menu, &ctx).unwrap();
    assert!(app.prefs.idle_snake);
    app.drive_arcade(Instant::now());
    assert!(app.arcade.borrow().is_some());
}

/// The crown's wake held for a client in its pane (T-945) keeps its subject,
/// its release and its bound (or the unknown reading) on the card as drawn:
/// one row on the widest card (a 40-cell column), and `crown wakes` over the
/// reason on an ordinary one (29 cells, the four-column 120-cell board) and
/// on the 26-cell floor.
#[test]
fn the_crown_wake_row_keeps_its_release_and_bound_on_every_card() {
    for reason in ["leave or 10m idle", "idle unknown ∙ leave"] {
        let mut app = app_graphite(fixture(false));
        let mut p = pending_ask(1, &[]);
        p.action = mesimon_core::command::PendingAction::CrownWake;
        p.held = Some(reason.into());
        app.pending = vec![p];
        app.cursor_col = 0;
        app.cursor_row = Some(0);
        // The row that names the crown, and the row under it.
        let rows = |w: u16| -> (String, String) {
            let lines = render(&app, w, 30);
            let at = lines.iter().position(|l| l.contains("crown wakes")).expect("the owed row");
            (lines[at].clone(), lines.get(at + 1).cloned().unwrap_or_default())
        };
        let (wide, _) = rows(200);
        assert!(wide.contains(&format!("crown wakes ∙ {reason}")), "40 cells: {wide}");
        // 120 cells: 115 to share, the cursor's column 29. 109: 104, every
        // column at the 26 floor.
        for w in [120, 109] {
            let (lead, under) = rows(w);
            assert!(lead.trim_end().ends_with("crown wakes"), "{w}: {lead}");
            assert!(under.contains(reason), "{w}: the reason whole under it: {under}");
        }
    }
}

/// A queued ask a person at its pane holds (T-966) keeps its subject and its
/// reason on the card as drawn, on the three cards T-945's wake row is drawn
/// on: one row on a 40-cell column, `queued` over the reason on the
/// ordinary 29-cell column and on the 26-cell floor.
#[test]
fn the_queued_ask_row_keeps_its_release_and_bound_on_every_card() {
    for reason in
        ["leave or 10m idle", "idle unknown ∙ leave", "after your draft", "box unknown ∙ leave"]
    {
        let mut app = app_graphite(fixture(false));
        let mut p = pending_ask(1, &[]);
        p.person = Some(reason.into());
        app.pending = vec![p];
        app.cursor_col = 0;
        app.cursor_row = Some(0);
        let rows = |w: u16| -> (String, String) {
            let lines = render(&app, w, 30);
            let at = lines
                .iter()
                .position(|l| l.contains("queued"))
                .unwrap_or_else(|| panic!("the owed row at {w}: {lines:#?}"));
            (lines[at].clone(), lines.get(at + 1).cloned().unwrap_or_default())
        };
        let (wide, _) = rows(200);
        assert!(wide.contains(&format!("queued ∙ {reason}")), "40 cells: {wide}");
        for w in [120, 109] {
            let (lead, under) = rows(w);
            assert!(lead.trim_end().ends_with("queued"), "{w}: {lead}");
            assert!(under.contains(reason), "{w}: the reason whole under it: {under}");
        }
    }
}

/// A held Stop reuses the background park, including its existing page words.
#[test]
fn golden_hook_wait_uses_the_existing_background_park() {
    use crate::glyphs::{self, Tier};
    let mut b = fixture(false);
    let mut s = session(21, ulid_n(2), SessionKind::Claude, SessionState::Running);
    s.hook_wait = Some(mesimon_core::board::HookWait { count: 1, since_ms: 1 });
    s.tasks_running = Some(1);
    s.tasks_since = Some(1);
    let mut parked = s.clone();
    parked.hook_wait = None;
    parked.state = SessionState::Idle { stop_reason: StopReason::Monitoring };
    assert_eq!(super::ticket::quiet_words(&s), super::ticket::quiet_words(&parked));
    assert_eq!(glyphs::record_word(&s), glyphs::record_word(&parked));
    for spin in 0..8 {
        assert_eq!(
            glyphs::session_glyph(&s, Tier::Unicode, spin),
            glyphs::session_glyph(&parked, Tier::Unicode, spin)
        );
    }
    assert!(!glyphs::is_working(&s));
    b.sessions.push(s);
    let mut app = app_graphite(b);
    app.cursor_col = 0;
    app.cursor_row = Some(1);
    golden("board_hook_wait_120x30", &render(&app, 120, 30));
    app.screen = Screen::Ticket { ticket: ulid_n(2), rail_idx: 0 };
    golden("ticket_hook_wait_120x30", &render(&app, 120, 30));
}

/// A ticket whose notes lead somewhere (T-1132): `↗` before the key on the
/// open card's row, `^k ↗ links` in the board's footer in every hint's own
/// look — the key bold, the word quiet — and the same mark on the dialog it
/// opens. A note with no link, a path that is not a file and
/// a key naming the ticket itself leave all of it off.
#[test]
fn golden_board_ticket_links_120() {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "Plan", "local"));
    }
    let mut app = app_graphite(b);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let marked = |app: &App| {
        let lines = render(app, 120, 30);
        let columns = &lines[..lines.len() - 2];
        (
            columns.iter().any(|l| l.contains("↗  T-3")),
            lines.last().is_some_and(|l| l.contains("^k ↗ links")),
        )
    };
    // A path outside the checkout is never looked up unasked (`/bin/sh`
    // exists, and is read as a path): `^k` still finds it when pressed.
    assert!(mesimon_core::links::extract("run /bin/sh")
        .iter()
        .any(|l| matches!(l.target, mesimon_core::links::Found::Path { .. })));
    for nothing in [
        "plain words",
        "see ./no/such/file.rs",
        "a note about T-3 itself",
        "run /bin/sh",
        "see ../../../../../../bin/sh",
    ] {
        app.remember_note(ulid_n(90), 1, Some(nothing.into()));
        assert_eq!(marked(&app), (false, false), "{nothing:?}");
        assert!(!app.ctx().ticket_note_links, "{nothing:?}");
    }
    for something in ["the run: https://ci.test/9", "after T-1 lands"] {
        app.remember_note(ulid_n(90), 1, Some(something.into()));
        assert_eq!(marked(&app), (true, true), "{something:?}");
    }
    app.remember_note(ulid_n(90), 1, Some("the run: https://ci.test/9".into()));
    let rows = render(&app, 120, 30);
    golden("board_ticket_links_120x30", &rows);
    let buf = cells(&app, 120, 30);
    // The card's mark is a step quieter than the key beside it, so it never
    // reads as part of a tier word there (`claude ∙ T-3`).
    let row = rows.iter().position(|l| l.contains("↗  T-3")).expect("the key row");
    let line = &rows[row];
    let mark_x = line[..line.find('↗').expect("mark")].width() as u16;
    let key_x = line[..line.find("T-3").expect("key")].width() as u16;
    let (mark, key) = (&buf[(mark_x, row as u16)], &buf[(key_x, row as u16)]);
    assert_eq!(mark.fg, app.theme.sel.dim3, "the faint ink");
    assert_ne!(mark.fg, key.fg, "quieter than the key");
    let y = 29u16;
    let footer = &rows[29];
    // One look for the whole row (author: "the hint line needs uniform
    // styling"): `^k` and its word wear what `enter` and its word do.
    let at = |words: &str| footer[..footer.find(words).expect(words)].width() as u16;
    let (k, enter) = (at("^k"), at("enter"));
    for (a, b) in [(k, enter), (at("↗ links") + 2, at("ticket"))] {
        assert_eq!(
            (buf[(a, y)].fg, buf[(a, y)].modifier),
            (buf[(b, y)].fg, buf[(b, y)].modifier),
            "{footer}"
        );
    }
    assert!(buf[(k, y)].modifier.contains(Modifier::BOLD), "the key is bold");
    app.handle_key(KeyCode::Char('k'), KeyModifiers::CONTROL).unwrap();
    assert!(matches!(app.mode, Mode::Links { .. }), "{:?}", app.mode);
    assert!(render(&app, 120, 30).iter().any(|l| l.contains("↗ LINKS ∙ T-3")));
}

/// The board's footer (T-1132): `o`, `r` and `t` leave a card's footer for
/// `?`, the row stops at the first key that does not fit, and `u` rides the
/// row above, at its right end, beside the card it would bring back.
#[test]
fn the_board_footer_keeps_the_cards_keys_and_u_moves_up() {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let rows = render(&app, 120, 30);
    let footer = rows.last().expect("footer");
    for gone in ["o new ticket", "r rename", "merge by hand", "describe ∙"] {
        assert!(!footer.contains(gone), "{gone}: {footer}");
    }
    assert!(footer.starts_with(" enter ticket ∙ space ticket ∙"), "{footer}");
    assert!(footer.contains("tab description"), "{footer}");
    app.seed_pref(|p| p.enter_ticket_page = false);
    let rows = render(&app, 120, 30);
    assert!(rows[29].starts_with(" enter agent ∙ space ticket ∙"), "{}", rows[29]);
    app.seed_pref(|p| p.enter_ticket_page = true);
    app.seed_archive_undo(ulid_n(99));
    assert!(app.ctx().can_undo);
    let rows = render(&app, 120, 30);
    assert!(!rows[29].contains("undo"), "{}", rows[29]);
    assert!(rows[28].trim_end().ends_with("u undo archive"), "{}", rows[28]);
    assert!(rows[28].starts_with(" T-3 Fix OSC-11"), "{}", rows[28]);
    // A column header keeps `r` (`keymap::board_drops`).
    app.cursor_row = None;
    let rows = render(&app, 120, 30);
    assert!(rows[29].contains("r rename column"), "{}", rows[29]);
    // Off the board's own scope `u` stays in its footer, and only there.
    app.cursor_row = Some(0);
    app.header_focus = true;
    let rows = render(&app, 120, 30);
    assert!(rows[29].contains("u undo archive"), "{}", rows[29]);
    assert!(!rows[28].contains("undo"), "{}", rows[28]);
}

// ---------------------------------------------------------------------------
// The live window (T-1143)
// ---------------------------------------------------------------------------

/// A Claude Code 2.1.319 screen as tmux captures it with `-e` (measured
/// 2026-11-06): 80 by 24 on the alternate screen, its foot the footer, the
/// composer between two rules and the spinner over it — or, with `dialog`,
/// a permission prompt in a box where the composer was.
fn live_shot(dialog: bool) -> crate::live::Shot {
    let rule = format!("\x1b[38;5;244m{}\x1b[39m", "─".repeat(78));
    let mut rows: Vec<String> = vec![
        "\x1b[38;5;231m⏺\x1b[39m Still reading the code: pane capture in the tmux backend, the ticket"
            .into(),
        "  page's layout, the theme's colour profiles, and the tick rate.".into(),
        String::new(),
        "\x1b[38;5;246m⏺ Checking Codex's composer detection, Mesophon's pane screen, and the L1 law"
            .into(),
        "  tests\x1b[38;5;246m · 7s\x1b[39m".into(),
        "\x1b[38;5;246m  ⎿  $ ls crates/mesimon-daemon/src/agents/ \x1b[39m".into(),
        String::new(),
    ];
    if dialog {
        rows.extend(
            [
                "\x1b[38;5;231m⏺ \x1b[1mBash\x1b[22m\x1b[38;5;246m(cargo test -p mesimon-tui ticket)\x1b[39m",
                "",
                "╭──────────────────────────────────────────────────────────────────────────────╮",
                "│ \x1b[1mDo you want to run this command?\x1b[22m                                             │",
                "│   Run the ticket page tests                                                  │",
                "│                                                                              │",
                "│ \x1b[38;5;110m❯ 1. Yes\x1b[39m                                                                   │",
                "│   2. Yes, and don't ask again for cargo test in this session                 │",
                "│   3. No, and tell Claude what to do differently \x1b[2m(esc)\x1b[22m                        │",
                "╰──────────────────────────────────────────────────────────────────────────────╯",
            ]
            .map(String::from),
        );
    } else {
        rows.extend([
            "\x1b[38;5;174m·\x1b[39m \x1b[38;5;180mVibing…\x1b[39m \x1b[38;5;246m(5m 55s · ↓ 22.2k tokens)\x1b[39m".to_string(),
            rule.clone(),
            "\x1b[38;5;246m❯ \x1b[39m".to_string(),
            rule,
        ]);
    }
    rows.extend([
        "  \x1b[2m\x1b[34m~/…/T-1143-ticket-page-rehaul\x1b[0m\x1b[38;5;246m | \x1b[2m\x1b[32m⎇ msmn/T-1143-ticket-page-rehaul\x1b[0m\x1b[38;5;246m | \x1b[2m\x1b[36mFable 5.1\x1b[0m".to_string(),
        "  \x1b[38;5;220m⏵⏵ auto mode on\x1b[38;5;246m (shift+tab to cycle)\x1b[39m".to_string(),
    ]);
    while rows.len() < 24 {
        rows.insert(0, String::new());
    }
    let cursor = rows.iter().position(|r| r.starts_with("\x1b[38;5;246m❯")).map(|y| (2, y as u16));
    crate::live::Shot { rows: crate::live::parse(&rows.join("\n")), cols: 80, cursor }
}

/// A conversation for the live window's zone (T-1143): two turns, a link
/// in each reply — the first one's far enough up the document to be off a
/// 30-row screen, the last one's on it.
fn live_conversation() -> String {
    let user = |text: &str| {
        serde_json::json!({ "uuid": text, "type": "user", "message": { "role": "user", "content": text } })
            .to_string()
    };
    let said = |text: &str| {
        serde_json::json!({ "uuid": text, "type": "assistant", "message": { "role": "assistant",
            "content": [{ "type": "text", "text": text }] } })
        .to_string()
    };
    let first = format!(
        "Starting from the research note at https://mesimon.dev/research and the layout.\n\n{}",
        (1..=12).map(|i| format!("- step {i} of the plan")).collect::<Vec<_>>().join("\n")
    );
    let lines = [
        user("Research the hybrid view and write it up."),
        said(&first),
        user("Go on; measure the pane sizes too."),
        said(
            "Research is mostly done, the write-up is at https://mesimon.dev/proposal. \
              Measured facts so far: every agent pane is on tmux's alternate screen, an \
              unattached pane sits at 80×24 while an attached one is 187×52.",
        ),
    ];
    lines.iter().map(|l| format!("{l}\n")).collect()
}

fn app_live(name: &str, dialog: bool) -> (App, std::path::PathBuf) {
    let path = write_transcript(name, &live_conversation());
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), live_shot(dialog)));
    assert!(app.poll_page_transcript(), "the page opens the conversation");
    (app, path)
}

/// The zone with the pane at its foot: the composer, its rules and the
/// footer as the pane holds them, the spinner row kept over the rule, the
/// pane's rows above going out, and the conversation over those, at its
/// newest. The frame has no cursor until the field opens; the shin stands
/// on the rail's foot, beside the composer.
#[test]
fn golden_ticket_live_120() {
    let (app, path) = app_live("tlive-calm", false);
    let lines = render(&app, 120, 30);
    // The person's status line stays under the box, the agent's key hint
    // out (T-1156), and the box is closed.
    assert!(lines.iter().any(|l| l.contains("auto mode on")), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("shift+tab to cycle")), "{lines:#?}");
    // The box is its rule alone (the key is not live in this fixture, so
    // no cap): no field to be typed in, and no state, which the agent's
    // own footer shows (T-1175).
    let rule = box_rule(&lines).expect("the closed box's rule");
    assert!(!lines[rule].contains("is working"), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains('❯') && !l.contains("Go on")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("Vibing…")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("Research is mostly done")), "{lines:#?}");
    assert!(lines.iter().any(|l| l.contains("❯ Go on; measure")), "the person's turn: {lines:#?}");
    let rect = app.live_rect.get().expect("the window is on screen");
    assert_eq!(rect.bottom(), 29, "the window ends over the footer: {rect:?}");
    let shin = app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin stands on the rail");
    assert!(shin.x >= 120 - 30, "on the rail, not the zone: {shin:?}");
    assert_eq!(
        shin.bottom(),
        28,
        "its feet a row over the zone's foot, level with the input: {shin:?}"
    );
    golden("ticket_live_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

fn app_live_trust(name: &str) -> (App, std::path::PathBuf) {
    let (mut app, path) = app_live(name, false);
    let yellow = |s: &str| format!("\x1b[38;5;220m{s}\x1b[39m");
    let mut rows: Vec<String> = vec![
        String::new(),
        yellow(&"─".repeat(78)),
        format!(" {}", yellow("\x1b[1mAccessing workspace:\x1b[22m")),
        String::new(),
        " \x1b[1m/Users/x/.local/state/mesimon/ac41/worktrees/T-3-trust\x1b[22m".into(),
        String::new(),
        " Quick safety check: Is this a project you created or one you trust?".into(),
        String::new(),
        " Claude Code'll be able to read, edit, and execute files here.".into(),
        String::new(),
        " \x1b[38;5;246mSecurity guide\x1b[39m".into(),
        String::new(),
        " \x1b[38;5;153m❯ No, exit\x1b[39m".into(),
        "   Yes, I trust this folder".into(),
        String::new(),
        " \x1b[38;5;246mEnter to confirm · Esc to cancel\x1b[39m".into(),
    ];
    rows.resize(24, String::new());
    let shot =
        crate::live::Shot { rows: crate::live::parse(&rows.join("\n")), cols: 80, cursor: None };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    let rec = app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("the seat");
    rec.state = SessionState::RequiresAction { reason: mesimon_core::board::Reason::Trust };
    rec.detail = Some("Claude Code asks to trust this folder".into());
    (app, path)
}

/// The folder trust dialog in the live window (T-1167): Claude Code's
/// question and folder as it draws them, the pointer off `No, exit` and the
/// dialog's `Enter to confirm · Esc to cancel` replaced by the page's row —
/// the key that trusts the folder, and what Enter does here. The author:
/// "the user might be confused and think they can actually interact with
/// the prompt even though we have a way to approve from inside".
#[test]
fn golden_ticket_live_trust_120() {
    let (app, path) = app_live_trust("tlive-trust");
    let lines = render(&app, 120, 30);
    let all = lines.join("\n");
    assert!(all.contains("Accessing workspace:"), "the dialog is drawn: {all}");
    assert!(all.contains("No, exit") && !all.contains("❯ No, exit"), "no pointer: {all}");
    assert!(!all.contains("Enter to confirm"), "the dialog's keys are not the page's: {all}");
    let row = lines.iter().find(|l| l.contains("trust this folder ∙")).expect("the page's row");
    assert!(row.contains(" w  trust this folder ∙ enter answers it in its pane"), "{all}");
    golden("ticket_live_trust_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Codex 0.166's folder trust uses the same page key as the board (T-1169).
#[test]
fn golden_ticket_live_codex_trust_120() {
    let (mut app, path) = app_live("tlive-codex-trust", false);
    let mut rows: Vec<String> = [
        "",
        "  Folder access",
        "  /repo/worktree",
        "",
        "  Trust this folder? Codex can read, edit, and run files here.",
        "",
        "› 1. Trust and continue",
        "  2. Back to Agent Command Center",
        "",
        "  enter continue · esc back",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    rows.resize(24, String::new());
    let shot = crate::live::Shot {
        rows: crate::live::parse(&rows.join("\n")),
        cols: 80,
        cursor: Some((1, 23)),
    };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    let rec = app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("the seat");
    rec.kind = SessionKind::Codex;
    rec.state = SessionState::RequiresAction { reason: mesimon_core::board::Reason::Trust };
    rec.detail = Some("Codex asks to trust this folder".into());
    let lines = render(&app, 120, 30);
    let all = lines.join("\n");
    assert!(all.contains("Folder access") && all.contains("/repo/worktree"), "{all}");
    assert!(all.contains("Back to Agent Command Center"), "{all}");
    assert!(all.contains("1. Trust and continue") && !all.contains("› 1."), "{all}");
    assert!(!all.contains("enter continue · esc back"), "{all}");
    assert!(all.contains(" w  trust this folder ∙ enter answers it in its pane"), "{all}");
    golden("ticket_live_codex_trust_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The ticket page's conversation reads a raised hand as its newest
/// message (T-1155), in the needs-you colour; the page follows the hand
/// down.
#[test]
fn golden_ticket_live_hand_120() {
    let (mut app, path) = app_live("tlive-hand", false);
    // A hand for the person (phase 1), by the conversation's own agent.
    let words = "The proposal is up. Ship the hybrid view, or measure more first?";
    let raised = mesimon_core::person_hand::OpenHand {
        details: Default::default(),
        id: "h1".into(),
        by: format!("agent:{}", uuid_n(31)),
        at_ms: 100_000,
        reason: words.into(),
    };
    std::sync::Arc::make_mut(&mut app.board)
        .tickets
        .iter_mut()
        .find(|t| t.id == ulid_n(3))
        .expect("T-3")
        .open_hands = vec![raised.clone()];
    // This fixture changes the local board directly, bypassing the normal
    // snapshot that preserves the selected session by ID.
    let ticket = ulid_n(3);
    let rail_idx = app
        .rail_rows(ticket)
        .iter()
        .position(|r| matches!(r, crate::app::RailRow::Session(s) if s.id == uuid_n(31)))
        .unwrap();
    app.screen = Screen::Ticket { ticket, rail_idx };
    assert!(app.poll_page_transcript(), "the raised hand moves the page");
    let lines = render(&app, 120, 30);
    let head = lines.iter().position(|l| l.contains("! claude raised a hand")).expect("the head");
    let words = head + 1;
    assert!(lines[words].contains("The proposal is up"), "its words under it: {lines:#?}");
    let reply = lines.iter().position(|l| l.contains("Research is mostly done")).expect("reply");
    assert!(reply < head, "the newest message: {lines:#?}");
    let buf = cells(&app, 120, 30);
    let col = |y: usize, needle: &str| spot_of(&lines[y..], needle).0;
    let attn = app.theme.attn;
    assert_eq!(buf[(col(words, "The proposal"), words as u16)].fg, attn, "words in attn");
    assert_eq!(buf[(col(head, "!"), head as u16)].fg, attn, "head in attn");
    golden("ticket_live_hand_120x30", &lines);
    assert!(!lines.iter().any(|l| l.contains("agent asked")), "off the state row: {lines:#?}");
    // Lowered, its row stays where it was, quiet, saying who and when.
    std::sync::Arc::make_mut(&mut app.board).tickets.iter_mut().for_each(|t| {
        t.open_hands.clear();
        t.closed_hands = vec![mesimon_core::person_hand::ClosedHand {
            hand: raised.clone(),
            closed_by: "local".into(),
            closed_ms: 160_000,
        }];
    });
    assert!(app.poll_page_transcript(), "the lowered hand moves the page");
    let lines = render(&app, 120, 30);
    let head = lines
        .iter()
        .position(|l| l.contains("claude raised a hand") && l.contains("lowered by you"))
        .unwrap_or_else(|| panic!("{lines:#?}"));
    assert!(lines[head + 1].contains("The proposal is up"), "{lines:#?}");
    let buf = cells(&app, 120, 30);
    let x = spot_of(&lines[head + 1..], "The proposal").0;
    assert_eq!(buf[(x, head as u16 + 1)].fg, app.theme.attn_faded().fg.unwrap(), "faded");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A worker's conversation with the crown in it (T-1162): the person's ask,
/// the crown's move between the agent's words, and the crown's ask, which
/// the transcript holds as a prompt.
const CROWN_ASK: &str = "Token v2 ships Monday. Does the fix still hold with the new format?";
fn app_crowned_worker(name: &str) -> (App, std::path::PathBuf) {
    const T0: u64 = 1_730_973_600_000; // 2024-11-07T10:00:00Z: heads read `>1y`
    let stamp = |s: u64| format!("2024-11-07T10:{:02}:{:02}.000Z", s / 60, s % 60);
    let user = |text: &str, s: u64| {
        serde_json::json!({ "uuid": text, "type": "user", "timestamp": stamp(s),
            "message": { "role": "user", "content": text } })
        .to_string()
    };
    let said = |text: &str, s: u64| {
        serde_json::json!({ "uuid": text, "type": "assistant", "timestamp": stamp(s),
            "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] } })
        .to_string()
    };
    let lines = [
        user("Fix the login redirect loop.", 0),
        said("Found it: the refresh sets the cookie path to /api. Fixed, with a test.", 60),
        user(CROWN_ASK, 300),
        said("It holds: the format changes, the cookie does not.", 330),
    ];
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let path = write_transcript(name, &body);
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    b.crown = Some(ulid_n(1));
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    use mesimon_core::crownact::{words_key, Cause, CrownAct};
    let act = |at: u64, word: &str, detail: &str, words, cause| CrownAct {
        at_ms: T0 + at * 1000,
        crown: ulid_n(1),
        ticket: ulid_n(3),
        act: word.into(),
        detail: detail.into(),
        previous_title: None,
        words,
        cause,
    };
    app.crown_acts.set(vec![
        act(120, "moved", "REVIEW", None, Some(Cause::Person)),
        CrownAct {
            previous_title: Some("Fix login".into()),
            ..act(180, "renamed", "Fix login redirect", None, Some(Cause::Person))
        },
        act(
            298,
            "asked",
            "",
            Some(words_key(CROWN_ASK)),
            Some(Cause::Board { board: "relay".into(), reply: false }),
        ),
    ]);
    assert!(app.poll_page_transcript(), "the page opens the conversation");
    let _ = app.poll_page_transcript();
    (app, path)
}

/// The crown's acts read in a worker's conversation (T-1162): its move a
/// row of its own, placed by its time, saying why; its ask the prompt it
/// was, headed as the crown's, not the person's, off the person's raised
/// ground; both in the crown's tint.
#[test]
fn golden_ticket_crown_acts_120() {
    let (app, path) = app_crowned_worker("tcrown-acts");
    let lines = render(&app, 120, 30);
    let row = |needle: &str| {
        lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("{needle}: {lines:#?}"))
    };
    let found = row("Found it");
    let moved = row("♛ crown moved this ticket to REVIEW");
    let asked = row("♛ crown asked");
    let words = row("Token v2 ships Monday");
    let holds = row("It holds");
    assert!(found < moved && moved < asked && asked < holds, "by time: {lines:#?}");
    assert_eq!(words, asked + 1, "the words under the head: {lines:#?}");
    assert_eq!(row("after you asked the crown"), moved + 1, "the move's cause: {lines:#?}");
    let cause = row("after the relay board's crown asked");
    assert!(words < cause && cause < holds, "the ask's cause under its words: {lines:#?}");
    assert!(!lines[asked].contains("you "), "not the person's: {}", lines[asked]);
    let buf = cells(&app, 120, 30);
    let at = |y: usize, needle: &str| (spot_of(&lines[y..], needle).0, y as u16);
    let tint = app.theme.crown_text().fg;
    assert_eq!(Some(buf[at(moved, "crown moved")].fg), tint, "the move in the crown's tint");
    assert_eq!(Some(buf[at(asked, "crown asked")].fg), tint, "the head in the crown's tint");
    let person = row("Fix the login redirect loop");
    let raised = app.theme.selected_bg;
    assert_eq!(Some(buf[at(person, "Fix the")].bg), raised, "the person's on the raised ground");
    assert_ne!(Some(buf[at(words, "Token v2")].bg), raised, "the crown's ask is not theirs");
    let renamed = row("♛ crown renamed this ticket");
    assert!(moved < renamed && renamed < asked);
    assert_eq!(row("Before  Fix login"), renamed + 1);
    assert_eq!(row("After   Fix login redirect"), renamed + 2);
    assert!(lines[renamed + 3].contains("after you asked the crown"));
    golden("ticket_crown_acts_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

#[test]
fn narrow_transcripts_wrap_both_rename_titles_literally() {
    let (mut app, path) = app_crowned_worker("rename-wrap");
    let mut acts = app.crown_acts.all().as_ref().clone();
    let rename = acts.iter_mut().find(|a| a.act == "renamed").unwrap();
    let prefix = "login redirect ".repeat(5);
    rename.previous_title = Some(format!("{prefix}**old**"));
    rename.detail = format!("{prefix}`new`");
    app.crown_acts.set(acts);
    app.poll_page_transcript();
    let check = |lines: &[String], body_offset| {
        let row = |part: &str| {
            lines
                .iter()
                .position(|s| s.contains(part))
                .unwrap_or_else(|| panic!("{part}: {lines:#?}"))
        };
        let head = row("crown renamed this ticket");
        assert!(lines[head].contains(">1y"));
        assert_eq!(row("Before  login"), head + body_offset);
        let end_before = row("**old**");
        assert!(end_before > head + body_offset);
        assert_eq!(row("After   login"), end_before + 1);
        let end_after = row("`new`");
        assert!(end_after > end_before + 1);
        assert!(lines[end_after + 1].contains("after you asked the crown"));
    };
    // The preview first appears beside Sessions at 107 columns.
    check(&render(&app, 107, 48), 1);
    app.screen = Screen::Board;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    press(&mut app, '}');
    app.poll_transcript();
    // From the newest reply, step back past the crown's ask to the rename.
    press(&mut app, '{');
    press(&mut app, '{');
    let lines = render(&app, 80, 48);
    let dialog = lines.iter().position(|l| l.contains("TRANSCRIPT ∙")).expect("dialog");
    check(&lines[dialog..], 2);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The crown's bolt on a worker's page (T-1162): its touch lights the
/// header's word, which crown did what, and the bolt runs from that word
/// down to the worker's shin, which takes the jolt (T-1575).
#[test]
fn the_crown_s_bolt_runs_from_the_header_to_the_worker_s_shin() {
    let (mut app, path) = app_crowned_worker("tcrown-bolt");
    app.now = || 1_000_000;
    let at = (app.now)() - 300;
    app.strikes.push(crate::strike::Strike {
        target: ulid_n(3),
        from: Some(ulid_n(1)),
        action: "moved".into(),
        at_ms: at,
        seen: at,
        was: None,
    });
    let lines = render(&app, 120, 30);
    assert!(lines[0].trim_end().ends_with("♛ T-1 moved"), "the header's word: {}", lines[0]);
    let buf = cells(&app, 120, 30);
    let tint = app.theme.crown_text().fg;
    let x = lines[0].chars().count() as u16 - "♛ T-1 moved".chars().count() as u16;
    assert_eq!(Some(buf[(x + 2, 0)].fg), tint, "in the crown's tint");
    let bolt = bolt_cells(&mut app, &buf);
    let shin = app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin");
    assert!(!bolt.is_empty(), "a bolt: {lines:#?}");
    assert!(bolt.iter().any(|&(_, y)| y <= 2), "from the header: {bolt:?}");
    assert!(bolt.iter().any(|&(_, y)| y + 2 >= shin.y), "down to the shin: {bolt:?} {shin:?}");
    assert!(bolt.iter().all(|&(x, _)| x >= 60), "not into the conversation: {bolt:?}");
    assert!(
        matches!(app.shin_crown(ulid_n(3)), crate::creature::Crown::Hit(_)),
        "the worker's shin takes the jolt"
    );
    // Its beat over, the word goes and nothing is drawn.
    app.strikes.clear();
    let lines = render(&app, 120, 30);
    assert!(!lines[0].contains("T-1 moved"), "{}", lines[0]);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The crown's words still queued at a worker (T-1486): the worker's page
/// counts them in the header's corner, in the crown's tint, and nothing
/// strikes until they go in; then the bolt leaves from that corner.
#[test]
fn the_crown_s_queued_words_wait_in_the_header_and_strike_as_they_go_in() {
    let (mut app, path) = app_crowned_worker("tcrown-waiting");
    app.now = || 1_000_000;
    app.pending = vec![mesimon_core::command::Pending {
        by: Some("T-1".into()),
        sends: true,
        ..pending_ask(3, &["T-3"])
    }];
    let lines = render(&app, 120, 30);
    assert!(lines[0].trim_end().ends_with("♛ T-1 +1"), "the corner counts: {}", lines[0]);
    let buf = cells(&app, 120, 30);
    let x = lines[0].chars().count() as u16 - "♛ T-1 +1".chars().count() as u16;
    assert_eq!(Some(buf[(x + 2, 0)].fg), app.theme.crown_text().fg, "in the crown's tint");
    assert!(bolt_cells(&mut app, &buf).is_empty(), "queued words strike nothing");
    // Words the person queued are theirs, and words of another ticket's
    // are not this page's.
    app.pending = vec![
        pending_ask(3, &["T-3"]),
        mesimon_core::command::Pending { by: Some("T-1".into()), ..pending_ask(2, &[]) },
    ];
    let lines = render(&app, 120, 30);
    assert!(!lines[0].contains('+'), "nothing of the crown's waits here: {}", lines[0]);
    // They went in: the queue's row is gone and the touch strikes.
    app.pending.clear();
    let at = (app.now)() - 300;
    app.strikes.push(crate::strike::Strike {
        target: ulid_n(3),
        from: Some(ulid_n(1)),
        action: "sent".into(),
        at_ms: at,
        seen: at,
        was: None,
    });
    let lines = render(&app, 120, 30);
    assert!(lines[0].trim_end().ends_with("♛ T-1 sent"), "{}", lines[0]);
    let buf = cells(&app, 120, 30);
    let bolt = bolt_cells(&mut app, &buf);
    assert!(bolt.iter().any(|&(_, y)| y <= 2), "from the corner: {bolt:?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// What waits to wake this board's crown (T-1486): a linked board's words
/// and the news its wake will carry, counted on its page; words its own
/// agent sent elsewhere, which have left it, are counted only where they
/// wait.
#[test]
fn the_crown_s_page_counts_what_is_still_to_arrive() {
    let (mut app, path) = app_crowned_worker("tcrown-arrivals");
    app.board_mut().crown = Some(ulid_n(3));
    let from = |board: &str| mesimon_core::command::Pending {
        from_board: Some(board.into()),
        sends: true,
        ..pending_ask(3, &["T-3"])
    };
    let outgoing = mesimon_core::command::Pending { by: Some("T-3".into()), ..pending_ask(1, &[]) };
    app.pending = vec![from("relay"), from("relay"), outgoing.clone()];
    let lines = render(&app, 120, 30);
    assert!(lines[0].trim_end().ends_with("↯ relay +2"), "{}", lines[0]);
    app.pending = vec![from("relay"), from("site")];
    let lines = render(&app, 120, 30);
    assert!(lines[0].trim_end().ends_with("↯ +2"), "two boards, no one name: {}", lines[0]);
    // The news its wake will carry counts by ticket: a worker's turn, a
    // pull request's forge news, beside the boards' words.
    let news = |keys: &[&str]| mesimon_core::command::Pending {
        action: mesimon_core::command::PendingAction::CrownWake,
        news_from: keys.iter().map(|k| k.to_string()).collect(),
        ..pending_ask(3, &[])
    };
    app.pending = vec![news(&["T-12"])];
    let lines = render(&app, 120, 30);
    assert!(lines[0].trim_end().ends_with("↯ T-12 +1"), "{}", lines[0]);
    app.pending = vec![from("relay"), news(&["T-12", "T-14"])];
    let lines = render(&app, 120, 30);
    assert!(lines[0].trim_end().ends_with("↯ +3"), "every arrival, no one name: {}", lines[0]);
    app.pending = vec![outgoing];
    let lines = render(&app, 120, 30);
    assert!(!lines[0].contains('+'), "outgoing words are not this page's: {}", lines[0]);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// On the crown's own page the bolt leaves the shin (T-1162): an act on
/// another ticket strikes from it to the act's row, which names that
/// ticket.
#[test]
fn the_crown_s_own_bolt_leaves_the_shin() {
    let (mut app, path) = app_crowned_worker("tcrown-own");
    app.board_mut().crown = Some(ulid_n(3));
    let mut acts = app.crown_acts.all().as_ref().clone();
    for a in &mut acts {
        (a.crown, a.ticket) = (ulid_n(3), ulid_n(1));
    }
    acts.truncate(1);
    app.crown_acts.set(acts);
    let _ = app.poll_page_transcript();
    let at = mesimon_core::clock::now_ms() - 300 - crate::creature::CHARGE_MS;
    // The shin winds up first (T-1575): the bolt leaves it after the charge.
    app.strikes.push(crate::strike::Strike {
        target: ulid_n(1),
        from: Some(ulid_n(3)),
        action: "moved".into(),
        at_ms: at,
        seen: at,
        was: None,
    });
    let lines = render(&app, 120, 30);
    let row = lines
        .iter()
        .position(|l| l.contains("♛ crown moved T-1 to REVIEW"))
        .unwrap_or_else(|| panic!("the act names the ticket without inline title: {lines:#?}"));
    assert!(!lines[row].contains("Decay treatments"), "live ticket title stays in tip, not inline");
    assert!(!lines[row + 1].contains("after you asked"), "no cause on its own page");
    assert!(!lines[0].contains("♛"), "no word in its header: {}", lines[0]);
    let buf = cells(&app, 120, 30);
    let shin = app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin");
    let bolt = bolt_cells(&mut app, &buf);
    assert!(!bolt.is_empty(), "a bolt: {lines:#?}");
    assert!(bolt.iter().any(|&(x, _)| x >= shin.x), "from the shin: {bolt:?} {shin:?}");
    assert!(bolt.iter().any(|&(x, _)| x < 40), "to the conversation: {bolt:?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A long title shortens inside the act's row (T-1263): the column it went
/// to and the time stay on the row, the title keeps its start.
#[test]
fn a_long_title_shortens_inside_the_crown_s_row() {
    let (mut app, path) = app_crowned_worker("tcrown-long");
    app.board_mut().crown = Some(ulid_n(3));
    let title = "Click the order / delivery cell in a table to open that order's / \
                 delivery's side panel (v1 habit staff miss) — design the UX, MR when ready";
    let t1 = app.board_mut().tickets.iter_mut().find(|t| t.id == ulid_n(1)).expect("T-1");
    t1.title = title.into();
    let mut acts = app.crown_acts.all().as_ref().clone();
    for a in &mut acts {
        (a.crown, a.ticket) = (ulid_n(3), ulid_n(1));
    }
    acts.truncate(1);
    // Ordinary `CrownAct` rows (`moved`) omit live inline titles completely;
    // a legacy `renamed` act (`previous_title: None`) carries the new title
    // inline and shortens it via `fit_title`.
    acts.push(mesimon_core::crownact::CrownAct {
        at_ms: acts[0].at_ms + 1_000,
        crown: ulid_n(3),
        ticket: ulid_n(1),
        act: "renamed".into(),
        detail: title.into(),
        previous_title: None,
        words: None,
        cause: None,
    });
    app.crown_acts.set(acts);
    let _ = app.poll_page_transcript();
    let lines = render(&app, 120, 30);
    let moved_row = lines
        .iter()
        .find(|l| l.contains("♛ crown moved T-1 to REVIEW"))
        .unwrap_or_else(|| panic!("moved row omits inline title: {lines:#?}"));
    assert!(!moved_row.contains("Click the order"), "moved omits title: {moved_row}");
    let row = lines
        .iter()
        .find(|l| l.contains("♛ crown renamed T-1 “Click the order"))
        .unwrap_or_else(|| panic!("legacy rename row shortens new title: {lines:#?}"));
    assert!(row.contains("”  >1y"), "closing quote and time stay: {row}");
    assert!(!row.contains("MR when ready"), "the title is what shortened: {row}");
    // The fit alone: a title met twice shortens in both places, and one
    // too long for any room is cut at the end like any row.
    let fit = super::ticket::fit_title;
    assert_eq!(fit("crown moved T-1 “abc” to DONE", "abc", 40), "crown moved T-1 “abc” to DONE");
    let twice = fit("renamed “a long long title” “a long long title”", "a long long title", 40);
    assert!(twice.width() <= 40 && !twice.contains("title"), "{twice}");
    assert_eq!(twice.matches("“a long long").count(), 2, "both shortened: {twice}");
    assert_eq!(
        fit("crown moved T-1 “abcdefghijklmnop” to DONE", "abcdefghijklmnop", 10).width(),
        10
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Words across boards on the crown's own page (T-1162): the header says
/// what they did, and the bolt runs between that word and the shin — up
/// from the shin for words that left.
#[test]
fn the_crown_s_words_across_boards_strike_between_the_shin_and_the_header() {
    let (mut app, path) = app_crowned_worker("tcrown-road");
    app.board_mut().crown = Some(ulid_n(3));
    let now = mesimon_core::clock::now_ms();
    app.link_lit = Some(crate::app::boards::LinkLit {
        board: "relay".into(),
        words: "sent ask to relay".into(),
        refused: false,
        seen: now,
    });
    app.link_strikes.push(crate::strike::LinkStrike {
        board: "relay".into(),
        up: true,
        crown: Some(ulid_n(3)),
        at_ms: now - 300 - crate::creature::CHARGE_MS,
        seen: now - 300 - crate::creature::CHARGE_MS,
    });
    let lines = render(&app, 120, 30);
    assert!(lines[0].trim_end().ends_with("↯ sent ask to relay"), "{}", lines[0]);
    let buf = cells(&app, 120, 30);
    let shin = app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin");
    let strikes = std::mem::take(&mut app.link_strikes);
    let still = cells(&app, 120, 30);
    app.link_strikes = strikes;
    let braille =
        |s: &str| s.chars().next().is_some_and(|c| (0x2800..=0x28FF).contains(&(c as u32)));
    let bolt: Vec<(u16, u16)> = (0..30u16)
        .flat_map(|y| (0..120u16).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            braille(buf[(x, y)].symbol()) && buf[(x, y)].symbol() != still[(x, y)].symbol()
        })
        .collect();
    assert!(!bolt.is_empty(), "a bolt: {lines:#?}");
    assert!(bolt.iter().all(|&(x, _)| x >= 60), "between the shin and the word: {bolt:?}");
    assert!(bolt.iter().any(|&(_, y)| y < shin.y / 2), "up to the header: {bolt:?} {shin:?}");
    // A worker's page wears no word for another board's words.
    app.board_mut().crown = Some(ulid_n(1));
    let lines = render(&app, 120, 30);
    assert!(!lines[0].contains("relay"), "{}", lines[0]);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A wake on the crown's own page (T-1575): a worker's news (the forge's
/// rides the same wake) strikes the crown's shin, from the header's word
/// down to it, and the shin takes the jolt. The crown's row in the
/// conversation is not where it lands.
#[test]
fn a_wake_strikes_the_crown_s_shin_from_the_header() {
    use crate::creature::Crown;
    let (mut app, path) = app_crowned_worker("tcrown-wake");
    let (t1, t3) = (ulid_n(1), ulid_n(3));
    app.board_mut().crown = Some(t3);
    let at = mesimon_core::clock::now_ms() - 300;
    app.strikes.push(crate::strike::Strike {
        target: t3,
        from: Some(t1),
        action: "woke".into(),
        at_ms: at,
        seen: at,
        was: None,
    });
    assert!(matches!(app.shin_crown(t3), Crown::Struck(_)), "the wake strikes the shin");
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains("♛ T-1 woke"), "the header names it: {}", lines[0]);
    let buf = cells(&app, 120, 30);
    let shin = app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin");
    let bolt = bolt_cells(&mut app, &buf);
    assert!(!bolt.is_empty(), "a bolt: {lines:#?}");
    assert!(bolt.iter().all(|&(x, _)| x >= 60), "between the word and the shin: {bolt:?}");
    assert!(bolt.iter().any(|&(_, y)| y < shin.y / 2), "from the header: {bolt:?}");
    assert!(bolt.iter().any(|&(_, y)| y + 2 >= shin.y), "down to the shin: {bolt:?} {shin:?}");
    // The crown's touch on a worker jolts the worker's shin, uncrowned.
    app.strikes[0].target = t1;
    app.strikes[0].from = Some(t3);
    assert!(matches!(app.shin_crown(t1), Crown::Hit(_)), "the worker takes it");
    assert!(matches!(app.shin_crown(t3), Crown::Acting(_)), "as the crown's shin throws it");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A dialog where the composer was: the seam rises to the blank row over
/// the box. The shin does not move: it stands where it stood.
#[test]
fn golden_ticket_live_dialog_120() {
    let (app, path) = app_live("tlive-dialog", true);
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("Do you want to run this command?")), "{lines:#?}");
    // The page cannot move the pointer (T-1198): the option, unmarked.
    assert!(lines.iter().any(|l| l.contains("│   1. Yes")), "{lines:#?}");
    let rect = app.live_rect.get().expect("the window is on screen");
    let shin = app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin");
    let (calm, calm_path) = app_live("tlive-dialog-calm", false);
    render(&calm, 120, 30);
    let _ = std::fs::remove_dir_all(calm_path.parent().expect("dir"));
    let calm_rect = calm.live_rect.get().expect("the window is on screen");
    let calm_shin = calm.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin");
    assert!(rect.y < calm_rect.y, "the seam rises for a dialog: {rect:?} vs {calm_rect:?}");
    assert_eq!((shin.x, shin.bottom()), (calm_shin.x, calm_shin.bottom()), "the shin stays put");
    golden("ticket_live_dialog_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A question where the composer was (T-1198): the dialog without what the
/// page cannot do — its key row (`Enter to select · Tab/Arrow keys to
/// navigate · Esc to cancel` names four keys the page answers differently),
/// its pointer, its tab row's arrows and lit tab — and the footer under it
/// says what Enter does here. Its words in an ink the page's ground
/// swallows (Claude Code's light theme writes them in black) are drawn in
/// the page's own.
#[test]
fn golden_ticket_live_question_120() {
    let (mut app, path) = app_live("tlive-question", true);
    let rule = format!("\x1b[38;5;244m{}\x1b[39m", "─".repeat(78));
    let mut rows: Vec<String> = vec![
        "\x1b[38;5;231m⏺\x1b[39m The suite's timings are in; one decision is the person's.".into(),
        String::new(),
        rule.clone(),
        "← \x1b[7m ☐ Full suite \x1b[27m  ☐ Clean rebase  \x1b[38;5;246m✔ Submit\x1b[39m  →".into(),
        String::new(),
        "\x1b[38;2;0;0;0m\x1b[1mThe full suite takes 11 minutes. Where should it run instead?\x1b[0m"
            .into(),
        String::new(),
        "\x1b[38;5;110m❯ 1. After the merge (Recommended)\x1b[39m".into(),
        "\x1b[38;5;246m     The ticket merges on its own tests; the suite runs once after.\x1b[39m"
            .into(),
        "  2. Release gate only".into(),
        "\x1b[38;5;246m     The complete suite runs only at a release.\x1b[39m".into(),
        "  3. Type something.".into(),
        rule,
        "  4. Chat about this".into(),
        String::new(),
        "\x1b[38;5;246mEnter to select · Tab/Arrow keys to navigate · Esc to cancel\x1b[39m".into(),
    ];
    while rows.len() < 24 {
        rows.insert(0, String::new());
    }
    let cursor = rows.iter().position(|r| r.contains("❯ 1.")).map(|y| (0, y as u16));
    let shot = crate::live::Shot { rows: crate::live::parse(&rows.join("\n")), cols: 80, cursor };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(text.contains("   1. After the merge"), "{text}");
    assert!(!text.contains("❯ 1."), "the pointer is not the page's to move:\n{text}");
    assert!(text.contains("   ☐ Full suite   ☐ Clean rebase"), "no arrows:\n{text}");
    assert!(text.contains("4. Chat about this"), "{text}");
    for keys in ["Enter to select", "to navigate", "Esc to cancel"] {
        assert!(!text.contains(keys), "the agent's keys are not the page's: {keys}\n{text}");
    }
    assert!(lines.last().is_some_and(|l| l.contains("enter focus")), "{lines:#?}");
    let chat = lines.iter().position(|l| l.contains("4. Chat about this")).expect("the row");
    assert_eq!(chat, lines.len() - 2, "the dialog ends over the footer:\n{text}");
    // The question's black is under the page's floor against its ground.
    let buf = cells(&app, 120, 30);
    let row = lines.iter().position(|l| l.contains("The full suite takes")).expect("the row");
    let col = lines[row].find("The full").expect("the words") as u16;
    assert!(matches!(app.theme.bg, Some(ratatui::style::Color::Rgb(..))), "a painted ground");
    assert_eq!(buf[(col, row as u16)].fg, app.theme.rest.base, "readable on the page's ground");
    for x in 0..40u16 {
        let cell = &buf[(x, row as u16 - 2)];
        assert!(!cell.modifier.contains(Modifier::REVERSED), "no lit tab: column {x}");
    }
    golden("ticket_live_question_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The zone reads the whole conversation, newest at its foot, and `tab`
/// walks the links on the rows it shows — only those: the first reply's
/// link is above the window and is not a stop until `{` brings it in.
/// Past the last link the walk lets go, so Enter is the row's again.
#[test]
fn the_zone_reads_the_whole_conversation_and_tab_walks_the_links_on_screen() {
    let (mut app, path) = app_live("tlive-links", false);
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    assert!(lines.iter().any(|l| l.trim() == "you"), "the person's turns are headed:\n{text}");
    assert!(text.contains("mesimon.dev/proposal"), "{text}");
    assert!(!text.contains("mesimon.dev/research"), "the first reply is above the window:\n{text}");
    assert!(lines.last().is_some_and(|l| l.contains("^n link")), "the walk is offered:\n{text}");
    next_link(&mut app);
    let link = app.page_cursor_link().expect("the visible link is selected");
    assert_eq!(link.text, "https://mesimon.dev/proposal");
    let lines = render(&app, 120, 30);
    assert!(lines.last().is_some_and(|l| l.contains("enter open")), "{lines:#?}");
    next_link(&mut app);
    assert!(app.page_cursor_link().is_none(), "past the last link the walk lets go");
    let lines = render(&app, 120, 30);
    assert!(lines.last().is_some_and(|l| l.contains("enter focus")), "{lines:#?}");
    // A page up brings the first reply's link onto the screen, and the
    // walk starts from it.
    let mut lines = render(&app, 120, 30);
    for _ in 0..app.preview.view.get().max {
        if lines.iter().any(|l| l.contains("mesimon.dev/research")) {
            break;
        }
        page(&mut app, '{');
        lines = render(&app, 120, 30);
    }
    assert!(lines.iter().any(|l| l.contains("mesimon.dev/research")), "{lines:#?}");
    next_link(&mut app);
    let link = app.page_cursor_link().expect("the link that came into view");
    assert_eq!(link.text, "https://mesimon.dev/research");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1192: a picked link on the page is a state of its own. The footer
/// names it (`LINK` and the pick's keys), the link wears the inverted
/// shimmer and every other cell above the footer recedes. Esc lets it go
/// and the page stays; Enter acts, the link flashes and is let go, and the
/// key after it is the page's again — the reported bug was a pick that kept
/// taking Enter until an Esc, which then also left the page.
#[test]
fn a_picked_link_on_the_page_is_named_acted_on_and_let_go() {
    let (mut app, path) = app_live("tlive-pick", false);
    app.opener = Some("open".into());
    app.now = || 1_000_000;
    let rest = cells(&app, 120, 30);
    next_link(&mut app);
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let foot = lines.last().expect("a footer");
    for words in ["LINK", "enter open", "c copy", "^n ^p link", "esc let go"] {
        assert!(foot.contains(words), "{words}: {foot}");
    }
    let y = lines.iter().position(|l| l.contains("mesimon.dev/proposal")).expect("the link");
    let x = lines[y][..lines[y].find("https://").unwrap()].width() as u16;
    let url = "https://mesimon.dev/proposal".len() as u16;
    for col in x..x + url {
        assert!(picked_cell(&buf[(col, y as u16)], &app.theme), "the pick at {col},{y}");
    }
    assert!(!picked_cell(&buf[(x - 2, y as u16)], &app.theme), "only the link");
    let title = lines.iter().position(|l| l.contains("Fix OSC-11 detection")).expect("title");
    let (tx, ty) = (lines[title].find("Fix").unwrap() as u16, title as u16);
    assert_ne!(buf[(tx, ty)].fg, rest[(tx, ty)].fg, "the rest of the page recedes");
    assert!(!buf[(tx, ty)].modifier.contains(Modifier::BOLD), "and drops its weight");

    // Esc lets the pick go; the page stays, as it was.
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.screen, Screen::Ticket { .. }), "esc on a pick stays on the page");
    assert!(app.page_cursor_link().is_none());
    let back = cells(&app, 120, 30);
    assert_eq!(back[(tx, ty)].fg, rest[(tx, ty)].fg, "and the page comes back");

    // Enter opens the link and flashes it; the keys are the page's at once.
    next_link(&mut app);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(
        app.pending_open,
        Some(vec!["open".to_string(), "https://mesimon.dev/proposal".to_string()])
    );
    assert!(!app.ctx().link_picked, "acted on, it holds no key");
    assert_eq!(app.pick_drawn(), Some(Some(0)), "but it flashes");
    let flash = cells(&app, 120, 30);
    assert!(!lines_of(&flash).last().unwrap().contains("LINK"), "the footer is the page's");
    // The flash runs its course on the clock and lets the link go.
    app.now = || 1_000_000 + crate::theme::LINK_ACK_MS;
    assert!(app.settle_link_ack());
    assert!(app.page_cursor_link().is_none());
    assert_eq!(app.pick_drawn(), None);
    // Mid-flash, the next key lets it go first and is the page's own: here
    // `^n` starts the walk over rather than stepping past the acted link.
    app.now = || 2_000_000;
    next_link(&mut app);
    press(&mut app, 'c');
    app.now = || 2_000_050;
    next_link(&mut app);
    let link = app.page_cursor_link().expect("picked again");
    assert_eq!(link.text, "https://mesimon.dev/proposal");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The pane's own glyphs and attributes — box drawing, dim — reach cells
/// inside the window and nowhere else (L1, by position, as the shin's
/// cells are), on every profile.
#[test]
fn the_live_window_is_the_one_place_the_panes_glyphs_reach() {
    use ratatui::layout::Position;
    for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Mono] {
        let (mut app, path) = app_live(&format!("tlive-law-{profile:?}"), true);
        app.theme = Theme::new(Flavor::Graphite, profile);
        let buf = cells(&app, 120, 30);
        let rect = app.live_rect.get().expect("the window is on screen");
        let mascot = app.mascot.borrow().clone();
        let mut boxed = 0;
        for y in 0..30 {
            for x in 0..120 {
                let inside = rect.contains(Position { x, y });
                let cell = &buf[(x, y)];
                for ch in cell.symbol().chars() {
                    if !(0x2500..=0x259F).contains(&(ch as u32)) {
                        continue;
                    }
                    if inside {
                        boxed += 1;
                    } else {
                        assert!(
                            ch == '▁'
                                || ch == '▀'
                                || ch == '▉'
                                || ch == '▎'
                                || mascot.as_ref().is_some_and(|d| d.glyph(x, y) == Some(ch)),
                            "{ch:?} at {x},{y} outside the window ({profile:?})"
                        );
                    }
                }
                // Mono's own structure is reverse video (06 §2.8); the
                // attribute law is the coloured profiles'.
                if !inside && profile != Profile::Mono {
                    let m = cell.modifier;
                    assert!(
                        !m.intersects(
                            Modifier::DIM
                                | Modifier::ITALIC
                                | Modifier::SLOW_BLINK
                                | Modifier::CROSSED_OUT
                                | Modifier::REVERSED
                        ),
                        "banned attribute at {x},{y} outside the window ({profile:?})"
                    );
                }
            }
        }
        assert!(boxed > 40, "the dialog's box must be ON SCREEN, or this law does not bite");
        if profile == Profile::Mono {
            assert!(
                buf.content().iter().all(|c| c.fg == app.theme.rest.base || c.fg == Color::Reset),
                "mono draws the pane in the page's ink"
            );
        }
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }
}

/// The window leaves with the cursor (T-1143): a note row reads the note,
/// as before. The ask field is typed over the composer's own prompt row,
/// between the pane's rules.
#[test]
fn the_live_window_follows_the_rail_cursor_and_leaves_room_for_the_field() {
    let (mut app, path) = app_live("tlive-field", false);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 3 };
    let lines = render(&app, 120, 30);
    assert!(app.live_rect.get().is_none(), "a note row shows no pane: {lines:#?}");
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    // Closed, the person's status line stays under the box (T-1156, the
    // author: "that wasn't my intention"); the agent's key hint beside it
    // is out.
    let closed = render(&app, 120, 30);
    assert!(closed.iter().any(|l| l.contains("auto mode on")), "{closed:#?}");
    assert!(!closed.iter().any(|l| l.contains("shift+tab to cycle")), "{closed:#?}");
    let rule = box_rule(&closed).expect("the rule");
    ask_field(&mut app, "rebase onto main", false);
    let lines = render(&app, 120, 30);
    let field = lines.iter().position(|l| l.contains("rebase onto main")).expect("the field");
    let rect = app.live_rect.get().expect("the window is on screen");
    assert!((field as u16) >= rect.y, "the field is in the window: {lines:#?}");
    assert!(lines[field - 1].contains("────"), "under the box's top rule: {lines:#?}");
    assert!(lines[field + 1].contains("now  shift+tab"), "the delivery row under: {lines:#?}");
    let pane = &lines[rect.y as usize..];
    assert!(!pane.iter().any(|l| l.contains("❯ ") && !l.contains("rebase")), "one prompt row");
    // Open, the status line stays under the field (the author: "don't hide
    // the lines below it"); the box's two more rows move the rows over it
    // up by two.
    assert_eq!(field, rule - 1, "the field over the rule's row: {lines:#?}");
    assert!(lines.iter().any(|l| l.contains("auto mode on")), "{lines:#?}");
    let zone = closed.iter().position(|l| l.contains("PREVIEW")).expect("the heading") + 1;
    // The zone's columns: the rail shares the rows and does not move. The
    // conversation's top row is the window's own (a blank over a paged
    // conversation): the rows under it are compared.
    let cols = |l: &String| l.chars().take(88).collect::<String>().trim_end().to_string();
    assert_eq!(
        lines[zone + 1..rule - 2].iter().map(cols).collect::<Vec<_>>(),
        closed[zone + 3..rule].iter().map(cols).collect::<Vec<_>>(),
        "the zone's rows moved by two"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// An ask of lines (T-1191) grows the box on the pane's composer as the
/// agent's own does: a row per line under the top rule, the cursor on its
/// line's row, the delivery row and the status line under the last, and
/// the zone's rows over the box moved up by the lines past the first.
#[test]
fn an_ask_of_lines_grows_the_box_and_moves_the_zone_up() {
    let (mut app, path) = app_live("tlive-lines", false);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    ask_field(&mut app, "rebase onto main", false);
    let one = render(&app, 120, 30);
    let first = one.iter().position(|l| l.contains("rebase onto main")).expect("the field");
    ask_field(&mut app, "rebase onto main\nthen run the tests\nand push", false);
    let lines = render(&app, 120, 30);
    let at = lines.iter().position(|l| l.contains("rebase onto main")).expect("the field");
    assert_eq!(at, first - 2, "two rows up for two more lines: {lines:#?}");
    assert!(lines[at - 1].contains("────"), "under the box's top rule: {lines:#?}");
    assert!(lines[at + 1].contains("then run the tests"), "{lines:#?}");
    assert!(lines[at + 2].contains("and push"), "{lines:#?}");
    assert!(lines[at + 3].contains("now  shift+tab"), "the delivery row under: {lines:#?}");
    assert_eq!(lines[at + 4..], one[first + 2..], "the status line as it was: {lines:#?}");
    // The expanded composer and the margin under it share the pane ground.
    let buf = cells(&app, 120, 30);
    let ground = Color::Rgb(6, 6, 7);
    for y in [at, at + 1, at + 2, at + 4] {
        for x in [0u16, 4, 60] {
            assert_eq!(buf[(x, y as u16)].bg, ground, "({x}, {y}) on the pane ground");
        }
    }
    let zone = one.iter().position(|l| l.contains("PREVIEW")).expect("the heading") + 1;
    let cols = |l: &String| l.chars().take(88).collect::<String>().trim_end().to_string();
    assert_eq!(
        lines[zone + 1..at - 1].iter().map(cols).collect::<Vec<_>>(),
        one[zone + 3..first - 1].iter().map(cols).collect::<Vec<_>>(),
        "the zone's rows moved by two"
    );
    // Removing the extra input lines returns their rows to the same preview.
    ask_field(&mut app, "rebase onto main", false);
    let shrunk = render(&app, 120, 30);
    assert_eq!(shrunk.iter().position(|l| l.contains("rebase onto main")), Some(first));
    assert_eq!(shrunk[first + 1..], one[first + 1..]);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// An idle Claude Code pane over the conversation, its last reply drawn
/// in the pane as well (`fresh` adds a sentence the transcript has not
/// caught up with), then the turn's spinner line and the composer.
fn pane_after_reply(fresh: Option<&str>) -> crate::live::Shot {
    let rule = "─".repeat(78);
    let mut rows: Vec<String> = vec![
        "⏺ Research is mostly done, the write-up is at https://mesimon.dev/proposal. Measured facts so far:".into(),
        "  every agent pane is on tmux's alternate screen, an unattached pane sits at 80×24 while an attached".into(),
        "  one is 187×52.".into(),
        String::new(),
    ];
    if let Some(fresh) = fresh {
        rows.extend([format!("⏺ {fresh}"), String::new()]);
    }
    rows.extend([
        "✻ Churned for 28s · done 6:03 PM".to_string(),
        String::new(),
        rule.clone(),
        "❯ ".to_string(),
        rule,
        "  ~/…/T-1143-ticket-page-rehaul | ⎇ msmn/T-1143-ticket-page-rehaul".to_string(),
        "  ⏵⏵ auto mode on (shift+tab to cycle)".to_string(),
    ]);
    while rows.len() < 24 {
        rows.insert(0, String::new());
    }
    let prompt = rows.iter().position(|r| r.starts_with("❯")).expect("the composer") as u16;
    crate::live::Shot {
        rows: crate::live::parse(&rows.join("\n")),
        cols: 80,
        cursor: Some((2, prompt)),
    }
}

/// The conversation is opened and laid out once per ticket page (the
/// author: "at least while on the ticket page it should be cached"): the
/// cursor going to a note and back reopens nothing and lays nothing out
/// again, the board in between keeps it, another ticket's page drops it.
#[test]
fn the_conversation_is_kept_for_the_ticket_page() {
    let (mut app, path) = app_live("tlive-kept", false);
    let _ = render(&app, 120, 30);
    let held = |app: &App| app.page_transcripts.get(&uuid_n(31)).map(|t| t as *const _);
    let laid = |app: &App| {
        app.page_composed.borrow().get(&uuid_n(31)).map(|c| std::rc::Rc::as_ptr(&c.rows))
    };
    let (t0, rows0) = (held(&app).expect("opened"), laid(&app).expect("laid out"));
    // To another row (the shell here; a note is the same road): the
    // conversation stays.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 1 };
    let _ = app.poll_page_transcript();
    let away = render(&app, 120, 30);
    assert!(!away.iter().any(|l| l.contains("Research is mostly done")), "{away:#?}");
    assert_eq!(held(&app), Some(t0), "not dropped for another row");
    // And back: the same transcript, the same rows.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(!app.poll_page_transcript(), "nothing to open again");
    let _ = render(&app, 120, 30);
    assert_eq!(held(&app), Some(t0));
    assert_eq!(laid(&app), Some(rows0), "not laid out again");
    // The board in between keeps it; another ticket's page drops it.
    app.screen = Screen::Board;
    let _ = app.poll_page_transcript();
    assert_eq!(held(&app), Some(t0));
    app.screen = Screen::Ticket { ticket: ulid_n(4), rail_idx: 0 };
    let _ = app.poll_page_transcript();
    assert!(held(&app).is_none() && laid(&app).is_none(), "another ticket's page");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A parked agent's conversation that fills the zone keeps a blank row
/// over the hints (T-1153): its last line never sits on the footer.
#[test]
fn a_parked_conversation_keeps_a_row_over_the_hints() {
    let path = write_transcript("tparked-margin", &live_conversation());
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    b.sessions.iter_mut().find(|s| s.id == uuid_n(31)).expect("session 31").state =
        SessionState::Sleeping;
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(app.poll_page_transcript(), "the page opens the conversation");
    let lines = render(&app, 120, 30);
    let zone = |l: &String| l.chars().take(80).collect::<String>().trim().to_string();
    assert!(lines.iter().any(|l| l.contains("Research is mostly done")), "{lines:#?}");
    assert!(lines[29].contains("keys"), "the hints row: {lines:#?}");
    assert_eq!(zone(&lines[28]), "", "a blank row over the hints: {lines:#?}");
    assert_ne!(zone(&lines[27]), "", "the conversation fills the zone to it: {lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Scrolled up from the conversation's foot, the zone wears Claude Code's
/// jump pill (T-1174) on its last conversation row, centred: `Jump to
/// bottom` while nothing new has landed, the agent's new messages counted
/// once there are — a run of its words is one, the person's words between
/// part two — and how to go there, a click with the mouse on, else `end`.
/// `end` goes, and at the foot the pill and its mark are gone; a click on
/// the pill is that key.
#[test]
fn the_conversation_wears_a_jump_pill_above_its_foot() {
    let (mut app, path) = app_live("tlive-pill", false);
    let has = |lines: &[String], words: &str| lines.iter().any(|l| l.contains(words));
    let lines = render(&app, 120, 30);
    assert!(!has(&lines, "Jump to bottom"), "at the foot: {lines:#?}");
    assert!(app.page_unseen.get().is_none());
    let key = app.page_doc.borrow().as_ref().map(|d| d.key).expect("the conversation");
    app.preview.request.set(Some((key, 0)));
    let lines = render(&app, 120, 30);
    let row = lines.iter().position(|l| l.contains("Jump to bottom (click) ↓")).expect("the pill");
    // Centred on the zone, over the conversation's last row, above the pane.
    let x = lines[row].find("Jump").map(|b| lines[row][..b].chars().count()).expect("x");
    let live = app.live_rect.get().expect("the window");
    let pill_w = " Jump to bottom (click) ↓ ".chars().count();
    let centred = live.x as usize + (live.width as usize - pill_w) / 2;
    assert_eq!(x - 1, centred, "{:?}", lines[row]);
    assert!(row < live.y as usize, "over the pane: {lines:#?}");
    // The mark is the newest message when the reader left.
    let t = app.page_transcripts.get(&uuid_n(31)).expect("held");
    let keys: Vec<_> = t.messages().iter().map(|m| m.key).collect();
    assert_eq!(app.page_unseen.get(), Some((key, *keys.last().expect("messages"))));
    // Left before the second prompt: one reply since; before the first
    // reply's prompt: two, the person's words between parting them.
    app.page_unseen.set(Some((key, keys[2])));
    assert!(has(&render(&app, 120, 30), "1 new message (click) ↓"));
    app.page_unseen.set(Some((key, keys[0])));
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "2 new messages (click) ↓"), "{lines:#?}");
    // A click on it is `end`.
    let y = lines.iter().position(|l| l.contains("2 new messages")).expect("pill") as u16;
    let x = lines[y as usize].find("2 new").map(|b| lines[y as usize][..b].chars().count());
    match app.hits.borrow().at(x.expect("x") as u16, y) {
        crate::mouse::Hit::Spot(s) => {
            assert_eq!(s.target, crate::mouse::Target::Key(mesimon_core::keymap::Key::End))
        }
        hit => panic!("the pill is the end key: {hit:?}"),
    }
    // Under the pointer its ground lightens, Claude Code's hover: the
    // person's raised ground a step lighter, the words unmoved.
    let px = x.expect("x") as u16;
    let ground = |app: &App| cells(app, 120, 30)[(px, y)].bg;
    let rest = ground(&app);
    assert_eq!(Some(rest), app.theme.selected_bg, "the person's raised ground");
    app.pointer.set(Some((px, y)));
    let lit = ground(&app);
    assert_eq!(lit, app.theme.pill(true).bg.expect("a hover ground"));
    assert_ne!(lit, rest, "lit under the pointer");
    match (rest, lit) {
        (Color::Rgb(a, ..), Color::Rgb(b, ..)) => assert!(b > a, "lighter: {rest:?} {lit:?}"),
        other => panic!("true colour: {other:?}"),
    }
    assert!(has(&render(&app, 120, 30), "2 new messages (click) ↓"), "the words stay");
    app.pointer.set(Some((px, y - 1)));
    assert_eq!(ground(&app), rest, "off it, at rest");
    // Mouse off, the key is said instead, and nothing lights.
    app.pointer.set(Some((px, y)));
    app.seed_pref(|p| p.mouse = false);
    assert_eq!(ground(&app), rest, "no pointer to light it");
    assert!(has(&render(&app, 120, 30), "2 new messages (end) ↓"));
    // `end`: at the foot, and the mark goes with the pill.
    app.handle_key(KeyCode::End, KeyModifiers::NONE).expect("end");
    let lines = render(&app, 120, 30);
    assert!(!has(&lines, "new message") && !has(&lines, "Jump to bottom"), "{lines:#?}");
    assert!(app.preview.request.get().is_none(), "released to follow the foot");
    assert!(app.page_unseen.get().is_none());
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The paging keys stand on the heading on the frame that first overflows
/// (T-1143: read from the last frame's measurement, `{ }` came a frame
/// late each time the zone changed shape).
#[test]
fn the_paging_keys_show_on_the_first_frame() {
    let (app, path) = app_live("tlive-firstkeys", false);
    let lines = render(&app, 120, 30);
    let head = lines.iter().find(|l| l.contains("PREVIEW")).expect("the heading");
    assert!(head.contains("{ } page preview"), "on the first frame: {head:?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The window's last picture and the zone's size outlive it (T-1143): back
/// from the pane, the next window starts from them, never from a blank
/// zone or the attached terminal's size.
#[test]
fn a_parked_window_keeps_its_picture_and_size() {
    let (mut app, path) = app_live("tlive-park", false);
    let _ = render(&app, 120, 30);
    let size = app.live_size.get().expect("the draw asked a size");
    app.park_live();
    assert!(app.live.is_none());
    let shot = app.live_last.get(&uuid_n(31)).cloned().expect("the picture kept");
    assert!(shot.rows.iter().any(|r| r.text.contains("auto mode on")));
    assert_eq!(app.live_size.get(), Some(size), "the zone's size kept");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Entering the page, the zone holds until the pane's first capture lands
/// (T-1156, the author: "the jump … is subtle but very annoying"): the
/// conversation is never drawn where the pane will move it. A window whose
/// capture is overdue draws the conversation without the pane, as before.
#[test]
fn the_zone_holds_for_the_panes_first_capture() {
    let (mut app, path) = app_live("tlive-hold", false);
    let now = std::time::Instant::now();
    app.live = Some(crate::live::Live::waiting(uuid_n(31), now));
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("PREVIEW")), "the heading: {lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("Research is mostly done")), "held: {lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("Go on; measure")), "held: {lines:#?}");
    app.live = Some(crate::live::Live::waiting(uuid_n(31), now - crate::live::GRACE * 2));
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("Research is mostly done")), "overdue: {lines:#?}");
    // No window and no socket to start one: nothing to wait for.
    app.live = None;
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("Research is mostly done")), "{lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Earlier messages landing above the first one held move a paged-back
/// window down by the rows they add, so the reader keeps their place; the
/// pager's key is the session's, so the landing restarts nothing. Driven
/// through the page's own poll, which lands the earlier page.
#[test]
fn earlier_messages_landing_keep_a_paged_back_place() {
    let (mut app, path) = app_live("tlive-prepend", false);
    // Only the second message on is held: the first message's rows are
    // the page the earlier pages' reader has yet to send.
    let t = app.page_transcripts.get_mut(&uuid_n(31)).expect("held");
    let earlier = t.hold_back(1);
    let _ = render(&app, 120, 30);
    let key = app.page_doc.borrow().as_ref().map(|d| d.key).expect("the conversation");
    // The reader paged back to row 1; the first message's head, prompt and
    // blank row land above it.
    app.preview.request.set(Some((key, 1)));
    app.page_transcripts.get_mut(&uuid_n(31)).expect("held").land_earlier(earlier);
    assert!(app.poll_page_transcript(), "the earlier page lands");
    let _ = render(&app, 120, 30);
    let (k, at) = app.preview.request.get().expect("still asked");
    assert_eq!(k, key, "the same document");
    assert_eq!(at, 1 + 3, "moved down by the first message's three rows");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The same link cited in two messages is two links on the page: `^n`
/// walks past the second to the ones above it, never back to the first.
/// `^n` walks bottom up, where the newest words are, and `^p` top down
/// (T-1231).
#[test]
fn a_link_cited_twice_is_walked_twice() {
    let said = |text: &str| {
        serde_json::json!({ "uuid": text, "type": "assistant", "message": { "role": "assistant",
            "content": [{ "type": "text", "text": text }] } })
        .to_string()
    };
    let user = |text: &str| {
        serde_json::json!({ "uuid": text, "type": "user", "message": { "role": "user", "content": text } })
            .to_string()
    };
    let jsonl: String = [
        user("Write it up."),
        said("See https://mesimon.dev/a and https://mesimon.dev/b first."),
        user("And then?"),
        said("Back to https://mesimon.dev/a, then https://mesimon.dev/c."),
    ]
    .iter()
    .map(|l| format!("{l}\n"))
    .collect();
    let path = write_transcript("tlive-twice", &jsonl);
    let mut b = fixture(false);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), live_shot(false)));
    assert!(app.poll_page_transcript(), "the page opens the conversation");
    let _ = render(&app, 120, 30);
    let mut walked = Vec::new();
    for _ in 0..4 {
        next_link(&mut app);
        let _ = render(&app, 120, 30);
        walked.push(app.page_cursor_link().map(|l| l.text).unwrap_or_default());
    }
    assert_eq!(
        walked,
        [
            "https://mesimon.dev/c",
            "https://mesimon.dev/a",
            "https://mesimon.dev/b",
            "https://mesimon.dev/a"
        ],
        "every link on screen, bottom up"
    );
    next_link(&mut app);
    assert_eq!(app.page_cursor_link(), None, "past the top, none");
    prev_link(&mut app);
    let _ = render(&app, 120, 30);
    assert_eq!(
        app.page_cursor_link().map(|l| l.text).as_deref(),
        Some("https://mesimon.dev/a"),
        "^p starts at the top"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Before the window's first capture, the page already asks the pane to be
/// the size the live rows will have, so the window's reader fits the pane
/// before it reads it.
#[test]
fn the_zone_asks_its_size_before_the_first_capture() {
    let (app, path) = app_live("tlive-size", false);
    let _ = render(&app, 120, 30);
    let wished = app.live_size.get().expect("the live window asks a size");
    let (mut cold, cold_path) = app_live("tlive-size-cold", false);
    cold.live = None;
    assert_eq!(cold.live_size.get(), None);
    let _ = render(&cold, 120, 30);
    assert_eq!(cold.live_size.get(), Some(wished), "the same size, before any capture");
    let _ = std::fs::remove_dir_all(cold_path.parent().expect("dir"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A person's words read as Claude Code draws them (the author,
/// 2026-11-06): the `❯` in the gutter the pane's marks stand in, the row on
/// the page's raised surface, the head's `you` as bold as `claude`.
#[test]
fn a_persons_words_read_as_claude_code_draws_them() {
    let (app, path) = app_live("tlive-prompt", false);
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let y = lines.iter().position(|l| l.contains("Go on; measure")).expect("the prompt") as u16;
    let x = lines[y as usize].find('❯').map(|b| lines[y as usize][..b].chars().count());
    assert_eq!(x, Some(1), "the mark in the pane's marks' column: {lines:#?}");
    let bg = app.theme.selected_bg.expect("graphite paints a raised surface");
    for cx in [1u16, 5, 60, 85] {
        assert_eq!(buf[(cx, y)].bg, bg, "the raised surface at {cx},{y}");
    }
    assert!(!lines[y as usize].contains('▎'), "no quote bar");
    let head = lines.iter().position(|l| l.trim() == "you").expect("the head") as u16;
    let at = lines[head as usize].find("you").expect("you") as u16;
    assert!(buf[(at, head)].modifier.contains(Modifier::BOLD), "`you` is bold");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The pane's copy of the last reply is not drawn under the conversation's
/// (T-1143, the author: "last sentence is duplicated"): the fade stops at
/// the first row the conversation already says. What the transcript has
/// not caught up with still goes out into the page — the spinner line, a
/// sentence still being written.
#[test]
fn the_fade_never_repeats_the_conversation() {
    let (mut app, path) = app_live("tlive-repeat", false);
    app.live = Some(crate::live::Live::fixed(uuid_n(31), pane_after_reply(None)));
    let lines = render(&app, 120, 30);
    let says = |lines: &[String], words: &str| lines.iter().filter(|l| l.contains(words)).count();
    assert_eq!(says(&lines, "187×52"), 1, "the reply's last words, once: {lines:#?}");
    assert_eq!(says(&lines, "Research is mostly done"), 1, "{lines:#?}");
    let spin = lines.iter().position(|l| l.contains("Churned for 28s")).expect("the spinner line");
    let zone = |l: &String| l.chars().take(88).collect::<String>();
    assert!(zone(&lines[spin - 1]).trim().is_empty(), "a blank parts it from the conversation");
    assert!(zone(&lines[spin - 2]).trim().is_empty(), "the seam above the fade");
    assert!(lines[spin - 3].contains("187×52"), "the conversation rests over it: {lines:#?}");

    app.live = Some(crate::live::Live::fixed(
        uuid_n(31),
        pane_after_reply(Some("Now running the golden tests.")),
    ));
    let lines = render(&app, 120, 30);
    assert_eq!(says(&lines, "Now running the golden tests"), 1, "fresh words stay: {lines:#?}");
    assert_eq!(says(&lines, "187×52"), 1, "{lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A selected link paged off the screen is let go: Enter is the row's
/// again, and `tab` starts from the first link the window shows (seen on
/// the throwaway board, 2026-11-06: it let go and selected nothing). A
/// page too narrow for the zone selects nothing either.
#[test]
fn a_link_paged_away_is_let_go_and_tab_starts_on_screen() {
    let (mut app, path) = app_live("tlive-pagelink", false);
    let _ = render(&app, 120, 30);
    next_link(&mut app);
    assert!(app.page_cursor_link().is_some(), "the visible link");
    let mut lines = render(&app, 120, 30);
    for _ in 0..app.preview.view.get().max {
        // The foot pill can cover part of a link on the last visible row.
        if !lines.iter().any(|l| l.contains("Research is mostly done")) {
            break;
        }
        page(&mut app, '{');
        lines = render(&app, 120, 30);
    }
    assert!(!lines.iter().any(|l| l.contains("mesimon.dev/proposal")), "{lines:#?}");
    assert!(app.page_cursor_link().is_none(), "off the screen, the selection is let go");
    assert!(lines.last().is_some_and(|l| l.contains("enter focus")), "{lines:#?}");
    for _ in 0..app.preview.view.get().max {
        if lines.iter().any(|l| l.contains("mesimon.dev/research")) {
            break;
        }
        page(&mut app, '{');
        lines = render(&app, 120, 30);
    }
    assert!(lines.iter().any(|l| l.contains("mesimon.dev/research")), "{lines:#?}");
    next_link(&mut app);
    let link = app.page_cursor_link().expect("the first link on screen");
    assert_eq!(link.text, "https://mesimon.dev/research");
    // Too narrow for the zone: nothing is on screen to select.
    let _ = render(&app, 100, 30);
    assert!(app.page_cursor_link().is_none());
    assert!(!app.page_zone.get(), "the page drew one zone");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Codex's composer has no rules (0.166.0, 2026-11-06): the field is typed
/// on its `›` row, where the pane's cursor is, and the conversation rests
/// on the pane's last words, the blank rows between them not drawn.
#[test]
fn on_a_codex_pane_the_field_is_typed_on_its_prompt_row() {
    let (mut app, path) = app_live("tlive-codex", false);
    let mut rows: Vec<String> = vec![
        "\x1b[1m•\x1b[0m Hi! 👋".into(),
        String::new(),
        "\x1b[2m  Worked for 8s • 17:33\x1b[0m".into(),
        String::new(),
        "\x1b[1m›\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m".into(),
        String::new(),
        "  \x1b[38;2;72;154;54mT-6-codex-say-hi\x1b[39m · GPT-6-Astra high · Context 2% used"
            .into(),
        "  \x1b[1m←\x1b[0m for agents · \x1b[1m?\x1b[0m for shortcuts".into(),
    ];
    for _ in 0..16 {
        rows.insert(1, String::new());
    }
    let prompt = rows.iter().position(|r| r.contains("Ask Codex")).expect("the composer") as u16;
    let shot = crate::live::Shot {
        rows: crate::live::parse(&rows.join("\n")),
        cols: 80,
        cursor: Some((2, prompt)),
    };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), shot));
    let lines = render(&app, 120, 30);
    // Closed, the box is one rule in its place (T-1156), without the
    // state (T-1175). Its status row stays, its hints row goes.
    assert!(!lines.iter().any(|l| l.contains("for shortcuts")), "its hints row: {lines:#?}");
    assert!(lines.iter().any(|l| l.contains("Context 2% used")), "its status row: {lines:#?}");
    let at = box_rule(&lines).unwrap_or_else(|| panic!("the closed box: {lines:#?}"));
    assert!(!lines[at].contains("is working"), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("Ask Codex")), "its placeholder: {lines:#?}");
    // The blank run between the pane's words and its box is one row.
    assert!(lines[at - 1].contains("Worked for 8s"), "{lines:#?}");
    assert!(lines[at - 3].contains("Hi! 👋"), "the pane's words over its box: {lines:#?}");
    assert!(lines[at - 4].chars().take(88).all(char::is_whitespace), "the seam");
    assert!(lines[at - 5].contains("187×52"), "the conversation rests on the pane: {lines:#?}");
    ask_field(&mut app, "summarise the ticket", false);
    let open = render(&app, 120, 30);
    // Open, the field is on the `›` row between the page's rules, the
    // status row under them as the pane has it: the box grows by two rows
    // over the rule's place.
    let at = at - 1;
    assert!(open[at].contains("summarise the ticket"), "on the `›` row: {open:#?}");
    assert!(!open.iter().any(|l| l.contains("Ask Codex")), "the field covers the prompt row");
    // Columns, not bytes: the pane's `›` is three of them.
    let column = |l: &str, w: &str| l.find(w).map(|b| l[..b].chars().count());
    assert_eq!(column(&open[at], "summarise"), Some(4), "a space after the mark: {:?}", open[at]);
    assert!(open[at].starts_with(" ›"), "the pane's mark stays: {:?}", open[at]);
    assert!(open[at - 1].contains("----"), "under the page's rule: {open:#?}");
    assert!(open[at - 2].contains("Worked for 8s"), "the pane's words over it: {open:#?}");
    assert!(open[at + 2].contains("Context 2% used"), "its status row stays: {open:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The ask field over a pane is the pane's composer row (T-1143): the
/// words a space after the pane's own mark, in its ink, nothing painted,
/// and under them the delivery row with its key, across the pane on the
/// selected ground. Over a dialog, which has no composer, the seam row
/// takes the words after a mark of the page's own.
#[test]
fn golden_ticket_live_ask_120() {
    let (mut app, path) = app_live("tlive-ask", false);
    ask_field(&mut app, "later then", true);
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    let buf = terminal.backend().buffer();
    let lines = lines_of(buf);
    let y =
        lines.iter().position(|l| l.starts_with(" ❯  later then")).expect("a space, then typed");
    let y16 = y as u16;
    assert_eq!(terminal.backend().cursor_position(), (14u16, y16).into(), "after the words");
    assert_eq!(buf[(4, y16)].bg, buf[(0, y16)].bg, "the words sit on the page ground");
    assert!(lines[y - 1].contains(&"─".repeat(78)), "the top rule is whole: {:?}", lines[y - 1]);
    // The delivery row is the box's bottom rule with the words set into it,
    // level with the typed ones (T-1156): nothing painted.
    assert!(lines[y + 1].starts_with(" ── queued  shift+tab ───"), "{:?}", lines[y + 1]);
    assert!(lines[y + 1].contains(&"─".repeat(50)), "the rule goes on: {:?}", lines[y + 1]);
    assert_eq!(buf[(4, y16 + 1)].bg, buf[(0, y16 + 1)].bg, "on the page ground");
    golden("ticket_live_ask_120x30", &lines);
    // Over a dialog: the seam row, with a mark of the page's own.
    let (mut dialog, dialog_path) = app_live("tlive-ask-dialog", true);
    ask_field(&mut dialog, "", false);
    let lines = render(&dialog, 120, 30);
    let seam = lines.iter().position(|l| l.starts_with(" ❯  ask agent")).expect("the seam row");
    let box_top = lines.iter().position(|l| l.contains("Do you want to run")).expect("the dialog");
    assert!(lines[seam + 1].contains("now  shift+tab"), "the delivery row under: {lines:#?}");
    assert!(lines[seam + 2].starts_with(" ╭─"), "both over the box's top: {lines:#?}");
    assert_eq!(seam + 3, box_top, "which stays whole: {lines:#?}");
    let _ = std::fs::remove_dir_all(dialog_path.parent().expect("dir"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The terminal's cursor blinks, and a blinking cursor says "type here".
/// The live window shows the pane's composer with no cursor on it, so
/// the page reads as a picture; `shift+enter` opens the field and the
/// cursor appears on that row, the one place on the page that takes words.
#[test]
fn the_cursor_blinks_only_once_the_field_is_open() {
    let (mut app, path) = app_live("tlive-cursor", false);
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    let lines = lines_of(terminal.backend().buffer());
    let composer = box_rule(&lines).expect("the closed box's rule");
    assert!(!terminal.backend().cursor_visible(), "a picture has no cursor: {lines:#?}");
    ask_field(&mut app, "", false);
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    assert!(terminal.backend().cursor_visible(), "the field has the cursor");
    assert_eq!(
        terminal.backend().cursor_position().y as usize,
        composer - 1,
        "on the composer's row: {:#?}",
        lines_of(terminal.backend().buffer())
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The pointer resting on a session row moves the cursor there, as a card's
/// reply floats after the same rest.
#[test]
fn a_pointer_resting_on_a_rail_row_moves_the_cursor_there() {
    use crate::app::RailRow;
    use std::time::{Duration, Instant};
    let mut app = app_graphite(fixture(false));
    let ticket = ulid_n(3);
    app.open_page(ticket);
    assert!(
        matches!(app.rail_rows(ticket).get(1), Some(RailRow::Session(s)) if s.kind == SessionKind::Bash)
    );
    let target = crate::mouse::Target::Rail(1);
    app.hover.set(Some((target, Instant::now())));
    assert!(!app.hover_rail(), "a pointer passing through moves nothing");
    assert_eq!(app.screen, Screen::Ticket { ticket, rail_idx: 0 });
    app.hover.set(Some((target, Instant::now() - Duration::from_millis(500))));
    assert!(app.hover_rail());
    assert_eq!(app.screen, Screen::Ticket { ticket, rail_idx: 1 });
    assert!(!app.hover_rail(), "resting on the cursor's own row is quiet");
}

#[test]
fn notes_rail_rows_light_on_hover_and_take_focus_on_click() {
    use crate::{
        app::RailRow,
        mouse::{Hit, Target},
    };
    use mesimon_core::command::CrownScope;
    use ratatui::crossterm::event::MouseEventKind;
    use std::time::{Duration, Instant};

    let (mut app, _) = crown_ghost_app(&[(CrownScope::Global, "# Global")], &[], graphite());
    let ticket = ulid_n(1);
    app.board_mut().sessions.push(session(11, ticket, SessionKind::Claude, SessionState::Running));
    app.board_mut().tickets[0].notes.push(note_meta(90, "A note", "local"));
    assert!(matches!(
        app.rail_rows(ticket).as_slice(),
        [RailRow::Session(_), RailRow::CrownDoc(_), RailRow::CrownGhost(_), RailRow::Note(_)]
    ));

    for (label, rail_idx) in [
        (CrownScope::Global.rail_label(), 1),
        (CrownScope::Board.rail_label(), 2),
        ("description", 3),
    ] {
        app.open_page(ticket);
        let (w, h) = (120, 30);
        cells(&app, w, h);
        let target = Target::Rail(rail_idx);
        let at = {
            let hits = app.hits.borrow();
            (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .find(|&(x, y)| matches!(hits.at(x, y), Hit::Spot(s) if s.target == target))
                .unwrap_or_else(|| panic!("no rail hit for {label}"))
        };
        mouse(&mut app, MouseEventKind::Moved, at);
        assert_eq!(app.hover.get().map(|(hit, _)| hit), Some(target));
        app.hover.set(Some((target, Instant::now() - Duration::from_millis(500))));
        assert!(!app.hover_rail(), "dwelling on {label} should leave the session focused");
        assert_eq!(app.screen, Screen::Ticket { ticket, rail_idx: 0 });
        assert_eq!(Some(cells(&app, w, h)[at].bg), app.theme.hover_bg(), "{label}");

        click(&mut app, at);
        assert_eq!(app.screen, Screen::Ticket { ticket, rail_idx }, "click on {label}");
    }
}

/// The launch list (T-1156): from the press to the agent's box, the page
/// says what the board is doing, step by step, off the binding and the
/// record alone — and the spent press is not offered again meanwhile.
#[test]
fn the_launch_list_follows_the_binding_and_the_record() {
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(2)) {
        t.workspace = Some(mesimon_core::board::WorkspaceStrategy::Worktree);
    }
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(2), rail_idx: 0 };
    let wt = |status: &str, detail: Option<&str>| mesimon_core::command::WorktreeItem {
        ticket: ulid_n(2),
        branch: "msmn/T-2-keymap-validator".into(),
        status: status.into(),
        merged: false,
        merged_in: String::new(),
        merged_oid: String::new(),
        conflict: false,
        ahead: 0,
        needs_rebase: false,
        counted: String::new(),
        detail: detail.map(Into::into),
        path: None,
        repos: vec![],
    };
    let has = |lines: &[String], s: &str| lines.iter().any(|l| l.contains(s));

    // Seen with no agent first: the launch that follows hatches the egg.
    let seat = render(&app, 120, 30);
    assert!(has(&seat, "no agent yet"), "{seat:?}");

    app.worktrees = vec![wt("queued", None)];
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "starting the agent"), "{lines:?}");
    assert!(has(&lines, "making the worktree"), "{lines:?}");
    assert!(has(&lines, "msmn/T-2-keymap-validator"), "the branch: {lines:?}");
    assert!(has(&lines, "claude starts"), "the step to come: {lines:?}");
    assert!(!has(&lines, "no agent yet"), "the invitation is spent: {lines:?}");
    let ctx = app.ctx();
    assert!(ctx.ticket_launching && !ctx.sel_new_agent, "enter is not offered twice");
    assert!(!lines.last().is_some_and(|l| l.contains("start agent")), "nor in the footer");

    app.worktrees = vec![wt("provisioning", Some(crate::app::launch::INIT_RUNNING))];
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "worktree made"), "{lines:?}");
    assert!(has(&lines, "running the init script"), "{lines:?}");
    golden("ticket_init_running_120x30", &lines);

    // The tree attached with its script failed, the agent starting anyway.
    app.worktrees = vec![wt("attached", Some("init failed ∙ exit 2"))];
    app.board_mut().sessions.push(session(
        21,
        ulid_n(2),
        SessionKind::Claude,
        SessionState::Spawning,
    ));
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "init failed ∙ exit 2"), "{lines:?}");
    assert!(has(&lines, "the agent starts anyway"), "{lines:?}");
    assert!(has(&lines, "starting claude"), "{lines:?}");
    assert!(has(&lines, "title typed, unsent"), "the enter road's words: {lines:?}");
    golden("ticket_init_failed_120x30", &lines);
    assert!(!app.ctx().ticket_launching, "an agent exists: its own keys apply");

    // The step names the seat's own CLI (T-1251): an agy seat is not claude.
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.ticket == ulid_n(2)) {
        s.kind = SessionKind::Agy;
    }
    let lines = render(&app, 120, 30);
    assert!(has(&lines, "starting agy"), "{lines:?}");
    assert!(!has(&lines, "starting claude"), "{lines:?}");
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.ticket == ulid_n(2)) {
        s.kind = SessionKind::Claude;
    }

    // At its box, the list gives way.
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.ticket == ulid_n(2)) {
        s.state = SessionState::Idle { stop_reason: StopReason::Unknown };
    }
    let lines = render(&app, 120, 30);
    assert!(!has(&lines, "starting the agent"), "{lines:?}");
}

/// The rail's egg (T-1252): still on a seat, rocking while the worktree
/// is made, and hatching the shin as the agent starts, on the shin's own
/// stage throughout so nothing beside it moves.
#[test]
fn the_egg_rocks_and_hatches_the_shin() {
    use crate::creature::{stage_for, Anim, Crown, Size};
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let lines = |anim: Anim, ms: u64| {
        let st = stage_for(Size::Small, anim, ms, false, Crown::Off, &theme)
            .expect("truecolor draws it");
        (0..st.rows).map(|r| format!("{}", st.line(r, 0))).collect::<Vec<_>>()
    };
    let size = |anim: Anim, ms: u64| {
        let st = stage_for(Size::Small, anim, ms, false, Crown::Off, &theme).expect("drawn");
        (st.cols, st.rows, st.body)
    };
    let egg = lines(Anim::Egg, 0);
    assert_eq!(egg, lines(Anim::Egg, 9_000), "the seat's egg is still");
    assert!((0..5_000).step_by(100).any(|ms| lines(Anim::Rocking, ms) != egg), "it rocks");
    assert_eq!(lines(Anim::Waking, 0), egg, "the hatch opens on the egg");
    assert_ne!(lines(Anim::Waking, 400), egg, "the crack runs");
    let shell = |l: &[String]| l.iter().any(|r| r.contains('▀') || r.contains('▄'));
    assert!(shell(&lines(Anim::Waking, 1_500)), "the shin sits in the bottom half");
    assert_ne!(lines(Anim::Waking, 2_600), egg, "and comes out");
    for ms in (0..4_000).step_by(100) {
        for anim in [Anim::Egg, Anim::Rocking, Anim::Waking] {
            assert_eq!(size(anim, ms), size(Anim::Idle, 0), "{anim:?} at {ms}: the shin's stage");
        }
    }
    // The shell is its own greys on every flavor: no ink of the body's, so
    // a shard over the hatched shin stands apart from it.
    for flavor in Flavor::ALL {
        let ink = Theme::new(flavor, Profile::TrueColor).creature_ink(false).expect("ink");
        let shell = [ink.shell.lit, ink.shell.face, ink.shell.shade];
        for (i, c) in shell.iter().enumerate() {
            assert!(!shell[..i].contains(c), "{flavor:?}: the shell's three inks are three");
            assert!(![ink.body, ink.shade, ink.deep].contains(c), "{flavor:?}: not the body's");
        }
    }
    assert!(stage_for(
        Size::Small,
        Anim::Egg,
        0,
        false,
        Crown::Off,
        &Theme::new(Flavor::Graphite, Profile::Mono)
    )
    .is_none());
}

/// A click on the ticket page's shin blinks it (T-1177): its eyes shut and
/// nothing else on the page changes, its own clock runs on untouched, and
/// past the blink it draws as it did. A hover lights none of it.
#[test]
fn a_click_on_the_shin_blinks_it_and_its_clock_runs_on() {
    use std::time::{Duration, Instant};
    let (mut app, path) = app_live("tshin-blink", false);
    // Each frame at the shin's first pose, wherever the test's clock is.
    let frame = |app: &App| {
        app.creature_clock.set(None);
        let buf = cells(app, 120, 30);
        let shin = app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin on the rail");
        (buf, shin)
    };
    let (open, shin) = frame(&app);
    let at = (shin.x + 2, shin.bottom() - 2);
    mouse(&mut app, ratatui::crossterm::event::MouseEventKind::Moved, at);
    let (hovered, _) = frame(&app);
    assert_eq!(hovered, open, "a hover lights none of the shin");
    let clock = app.creature_clock.get();
    click(&mut app, at);
    assert!(app.shin_blinking(), "the click blinks it");
    assert_eq!(app.creature_clock.get(), clock, "and leaves the shin's own clock");
    let (blinked, _) = frame(&app);
    let changed: Vec<(u16, u16)> = (0..30)
        .flat_map(|y| (0..120).map(move |x| (x, y)))
        .filter(|&(x, y)| open[(x, y)] != blinked[(x, y)])
        .collect();
    assert!(!changed.is_empty(), "the eyes shut");
    for &(x, y) in &changed {
        assert!(shin.contains(ratatui::layout::Position { x, y }), "{x},{y} off the shin");
    }
    app.shin_blink = Some(Instant::now() - Duration::from_millis(250));
    assert!(!app.shin_blinking());
    assert_eq!(frame(&app).0, open, "and open again past the blink");
    std::fs::remove_file(&path).ok();
}

/// The crowned ticket's shin wears the crown (T-1186): on the holder's
/// page its stems' top is in the crown's tint and the rest of the shin is
/// as it was; it fills in through the crowning, flashes as the crown's
/// lightning leaves for another ticket, and drains off the ticket it left.
/// No other page's shin wears it.
#[test]
fn the_crowned_ticket_s_shin_wears_the_crown() {
    use crate::creature::{Crown, CROWN_ACT_MS, CROWN_OFF_MS};
    let (mut app, path) = app_live("tshin-crown", false);
    let (t3, t1) = (ulid_n(3), ulid_n(1));
    let shin = |app: &App| {
        app.creature_clock.set(None);
        let buf = cells(app, 120, 30);
        let rect = app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin on the rail");
        let px: Vec<_> = (rect.y..rect.bottom())
            .flat_map(|y| (rect.x..rect.right()).map(move |x| (x, y)))
            .map(|(x, y)| (buf[(x, y)].fg, buf[(x, y)].bg))
            .collect();
        (rect, px)
    };
    let (rect, bare) = shin(&app);
    assert_eq!(app.shin_crown(t3), Crown::Off);
    app.board_mut().crown = Some(t3);
    assert_eq!(app.shin_crown(t3), Crown::On, "worn by the holder");
    assert_eq!(app.shin_crown(t1), Crown::Off, "and by no other ticket's shin");
    let (worn_rect, worn) = shin(&app);
    assert_eq!(worn_rect, rect, "the shin stands where it stood");
    let ink = app.theme.creature_ink(false).and_then(|i| i.crown).expect("tinted");
    let (lit, tint, shade) = (ink.lit, ink.tint, ink.shade);
    let tinted = |(fg, bg): (Color, Color)| [fg, bg].iter().any(|c| [lit, tint, shade].contains(c));
    let changed: Vec<usize> = (0..bare.len()).filter(|&i| bare[i] != worn[i]).collect();
    assert!(!changed.is_empty(), "the crown is drawn");
    // Only the stems' top: the shin's rows over the body (its props row,
    // then the two crowned pixel rows in one cell row).
    for &i in &changed {
        let row = i as u16 / rect.width;
        assert!(row <= 1, "cell {i} on row {row} changed, below the stems' top");
    }
    assert!(changed.iter().any(|&i| tinted(worn[i])), "in the crown's inks");

    let now = mesimon_core::clock::now_ms();
    app.crowned_at = Some((t3, now));
    assert!(matches!(app.shin_crown(t3), Crown::Coming(_)), "the crowning fills it");
    app.crowned_at = Some((t3, now - 5_000));
    assert_eq!(app.shin_crown(t3), Crown::On);
    let touch = mesimon_core::command::CrownTouch {
        ticket: t1,
        action: "moved".into(),
        at_ms: now,
        from: Some(t3),
    };
    app.strikes.push(crate::strike::Strike::new(&touch, now, None));
    assert!(matches!(app.shin_crown(t3), Crown::Acting(_)), "its lightning flashes it");
    app.strikes[0].seen = now - CROWN_ACT_MS;
    assert_eq!(app.shin_crown(t3), Crown::On, "then it is worn again");
    app.strikes.clear(); // its bolt from the shin is the lightning's, not the crown's

    app.board_mut().crown = None;
    app.uncrowned_at = Some((t3, now));
    assert!(matches!(app.shin_crown(t3), Crown::Going(_)), "it drains off the ticket it left");
    assert!(app.animating(), "on the fast frames");
    app.uncrowned_at = Some((t3, now - CROWN_OFF_MS));
    assert_eq!(app.shin_crown(t3), Crown::Off);
    assert_eq!(shin(&app).1, bare, "and the shin is as it was");
    std::fs::remove_file(&path).ok();
}

/// The crown's lightning on the crowned page's shin (T-1575): a bolt that
/// leaves it (an act on another ticket, an ask to another board) plays the
/// throw, a reply from another board the jolt, the newest of them winning,
/// on the fast frames and with the shin standing where it stood; then the
/// crown is simply worn.
#[test]
fn the_shin_throws_the_bolt_and_takes_a_reply_s_jolt() {
    use crate::creature::{Crown, CROWN_ACT_MS, CROWN_STRUCK_MS};
    let (mut app, path) = app_live("tshin-jolt", false);
    let t3 = ulid_n(3);
    app.board_mut().crown = Some(t3);
    let rect = |app: &App| {
        app.creature_clock.set(None);
        let _ = cells(app, 120, 30);
        app.mascot.borrow().as_ref().map(|d| d.rect).expect("the shin on the rail")
    };
    let worn = rect(&app);
    let now = mesimon_core::clock::now_ms();
    let link = |up: bool, ago: u64| crate::strike::LinkStrike {
        board: "relay".into(),
        up,
        crown: Some(t3),
        at_ms: now - ago,
        seen: now - ago,
    };
    app.link_strikes = vec![link(true, 0)];
    assert!(matches!(app.shin_crown(t3), Crown::Acting(_)), "an ask that leaves throws");
    assert!(app.animating(), "on the fast frames");
    for ago in (0..CROWN_STRUCK_MS).step_by(100) {
        app.link_strikes = vec![link(false, ago)];
        assert!(matches!(app.shin_crown(t3), Crown::Struck(_)), "a reply strikes it at {ago}");
        assert_eq!(rect(&app), worn, "the shin stands where it stood at {ago}");
    }
    app.link_strikes = vec![link(false, 500), link(true, 100)];
    assert!(matches!(app.shin_crown(t3), Crown::Acting(ms) if ms < 500), "the newest wins");
    app.link_strikes = vec![link(false, CROWN_STRUCK_MS), link(true, CROWN_ACT_MS)];
    assert_eq!(app.shin_crown(t3), Crown::On, "then the crown is worn");
    std::fs::remove_file(&path).ok();
}

/// A wide page (T-1575): from 150 columns the rail widens and its shin is
/// the larger one; where the rail's rows leave the larger no room the small
/// one stands there; the zone never draws one of its own.
#[test]
fn a_wide_page_widens_the_rail_and_its_shin_grows() {
    use super::ticket::{RAIL_W, WIDE_PAGE_MIN_W, WIDE_RAIL_W};
    let (app, path) = app_live("tshin-wide", false);
    let shin = |w: u16, h: u16| {
        app.creature_clock.set(None);
        let _ = cells(&app, w, h);
        app.mascot.borrow().as_ref().map(|d| d.rect)
    };
    let narrow = shin(WIDE_PAGE_MIN_W - 1, 40).expect("a shin");
    assert_eq!(narrow.height, 6, "the small one under {WIDE_PAGE_MIN_W} columns");
    assert!(narrow.x >= WIDE_PAGE_MIN_W - 1 - RAIL_W, "on the rail: {narrow:?}");
    let wide = shin(WIDE_PAGE_MIN_W, 40).expect("a shin");
    assert_eq!(wide.height, 9, "the larger one from {WIDE_PAGE_MIN_W}");
    assert!(
        (WIDE_PAGE_MIN_W - WIDE_RAIL_W..WIDE_PAGE_MIN_W - RAIL_W).contains(&wide.x),
        "on the wider rail: {wide:?}"
    );
    let heights: Vec<Option<u16>> =
        (14..=40).map(|h| shin(WIDE_PAGE_MIN_W, h).map(|r| r.height)).collect();
    assert!(heights.contains(&Some(6)), "a short page keeps the small one: {heights:?}");
    let first = heights.iter().position(|h| *h == Some(9)).expect("the larger one");
    assert!(
        heights[first..].iter().all(|h| *h == Some(9)),
        "and taller pages the larger: {heights:?}"
    );
    for h in 14..=40 {
        if let Some(r) = shin(WIDE_PAGE_MIN_W, h) {
            assert!(r.x >= WIDE_PAGE_MIN_W - WIDE_RAIL_W, "never in the zone at {h}: {r:?}");
        }
    }
    std::fs::remove_file(&path).ok();
}

/// The Mascot setting (T-1575): low-res keeps the small shin and the
/// narrow rail on a wide page; high-res, the default, gives the larger one.
#[test]
fn the_mascot_setting_keeps_the_small_shin_on_a_wide_page() {
    use super::ticket::{RAIL_W, WIDE_PAGE_MIN_W};
    let (mut app, path) = app_live("tshin-detail", false);
    let shin = |app: &App| {
        app.creature_clock.set(None);
        let _ = cells(app, WIDE_PAGE_MIN_W + 20, 40);
        app.mascot.borrow().as_ref().map(|d| d.rect).expect("a shin")
    };
    assert!(app.prefs.shin_detail, "high-res by default");
    assert_eq!(shin(&app).height, 9, "the larger one");
    app.seed_pref(|p| p.shin_detail = false);
    let small = shin(&app);
    assert_eq!(small.height, 6, "the small one");
    assert!(small.x >= WIDE_PAGE_MIN_W + 20 - RAIL_W, "on the narrow rail: {small:?}");
    std::fs::remove_file(&path).ok();
}

/// The agent's box on the page (T-1156): closed, a picture of it — hyphen
/// rules gone out toward the page ground, the key that opens it as a key
/// cap on its top rule, no prompt mark, what the session runs on along its
/// bottom rule; opened by the key, the field types in the column its words
/// stood in, on the same row, and no row of the page moves.
#[test]
fn the_box_opens_over_its_rule_and_the_status_line_stays() {
    let (mut app, path) = app_live("tlive-closed", false);
    app.rich_keys = true;
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.id == uuid_n(31)) {
        s.argv.extend(["--model".to_string(), "opus".to_string()]);
        s.argv.extend(["--effort".to_string(), "high".to_string()]);
        s.mode = Some("plan".into());
    }
    app.costs = vec![mesimon_core::cost::TicketCost {
        ticket: ulid_n(3),
        tokens: 1,
        context_pct: Some(21),
        ..Default::default()
    }];
    let closed = render(&app, 120, 30);
    // One rule: the key, and nothing at its right end (T-1175) — no state,
    // no model, effort, context or mode, which the agent's own footer
    // shows under it.
    let at = closed.iter().position(|l| l.contains(" shift+enter ")).expect("the closed box");
    for gone in ["is working", "opus", "high", "context 21%", "plan mode", "∙"] {
        assert!(!closed[at].contains(gone), "{gone:?} on the rule: {closed:#?}");
    }
    // The cap's box starts at the transcript text's column, right after
    // the rule's two dashes.
    assert!(closed[at].starts_with(" -- shift+enter  ask agent --"), "{:?}", closed[at]);
    assert!(
        !closed.iter().any(|l| l.contains('❯') && !l.contains("Go on")),
        "no prompt mark: {closed:#?}"
    );
    assert!(closed[at + 1].contains("Fable 5.1"), "the status line under it: {closed:#?}");
    golden("ticket_live_closed_120x30", &closed);
    let rect = app.live_rect.get().expect("the window");

    ask_field_on(&mut app, ulid_n(3), "measure it", false, false);
    let open = render(&app, 120, 30);
    // The field opens between the pane's own rules, the status line still
    // under them; the box's two more rows move what is over it up by two.
    assert!(open[at - 1].contains("measure it"), "typed over the rule's row: {open:#?}");
    assert!(open[at - 2].contains("────"), "the pane's own rule frames it, open");
    assert!(open[at].contains("shift+tab"), "the delivery row on its bottom rule");
    assert!(open[at + 1].contains("Fable 5.1"), "the status line stays: {open:#?}");
    let grown = app.live_rect.get().expect("the window");
    assert_eq!((grown.y + 2, grown.height), (rect.y, rect.height + 2), "two rows taller");
    let zone = closed.iter().position(|l| l.contains("PREVIEW")).expect("the heading") + 1;
    // The zone's columns: the rail shares the rows and does not move; the
    // conversation's top row is the window's own.
    let cols = |l: &String| l.chars().take(88).collect::<String>().trim_end().to_string();
    for y in zone + 1..at - 2 {
        assert_eq!(cols(&open[y]), cols(&closed[y + 2]), "row {y} moved");
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

#[test]
fn agy_spinner_and_six_checklist_steps_stay_live_above_the_ask_field() {
    let mut board = fixture(false);
    let session = board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
    session.kind = SessionKind::Agy;
    let mut app = app_graphite(board);
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let rule = "─".repeat(78);
    let checklist = [
        "⠋ 1/6 steps · State transition tests confirm the fix 20s",
        "  ⎿  ✓ Read the ticket",
        "     ● Run state transition tests",
        "     ○ Review the live pane",
        "     ○ Check the goldens",
        "     ○ Record the decision",
        "     ○ Commit the fix",
    ];
    let show = |app: &mut App, steps: &str| {
        let pane = format!("Earlier output\n{steps}\n{rule}\n>\n{rule}\nauto · Gemini 4 Carbon");
        app.live = Some(crate::live::Live::fixed(
            uuid_n(31),
            crate::live::Shot { rows: crate::live::parse(&pane), cols: 78, cursor: None },
        ));
    };
    // Fade rows lose bold even if their text is still visible.
    let styled = checklist.map(|text| format!("\x1b[1m{text}\x1b[0m")).join("\n");
    show(&mut app, &styled);

    let is_ask = |line: &String| line.trim_start().starts_with("-- shift+enter  ask agent --");
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let ask = lines.iter().position(is_ask).expect("the closed ask field");
    let first = ask.checked_sub(checklist.len()).expect("room above the ask field");
    for (y, row) in (first..ask).zip(checklist) {
        assert!(lines[y].starts_with(&format!(" {row}")), "{lines:#?}");
        let x = 1 + row.len() - row.trim_start().len();
        assert!(buf[(x as u16, y as u16)].modifier.contains(Modifier::BOLD), "faded: {row}");
    }
    golden("ticket_live_agy_checklist_120x30", &lines);

    let longer = format!("{styled}{}", "\n     ○ Follow up".repeat(6));
    show(&mut app, &longer);
    let short = render(&app, 120, crate::layout::MIN_H);
    let ask = short.iter().position(is_ask).expect("the closed ask field still fits");
    assert!(short[ask - 1].contains("○ Follow up"), "{short:#?}");
    assert!(!short.iter().any(|line| line.contains("1/6 steps")), "{short:#?}");
}

#[test]
fn an_unselected_working_agy_card_reveals_live_and_transcript_thoughts() {
    use mesimon_core::board::Said;
    use std::io::Write;

    let path = write_transcript("agy-board-thought", "");
    let mut board = fixture(false);
    attach_transcript(&mut board, &path);
    let seat = board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
    seat.kind = SessionKind::Agy;
    let step_start = "2024-11-27T17:08:31Z";
    let step_ms = mesimon_core::adopt::iso_ms(step_start).unwrap();
    seat.state_changed_at = Some(step_ms + 480);
    seat.agy_thought = Some(Said { text: "Checking the panes".into(), at_ms: step_ms + 3_250 });
    let mut app = app_graphite(board);
    app.seed_pref(|p| p.new_replies = true);
    (app.cursor_col, app.cursor_row) = (0, Some(0));
    let ticket = ulid_n(3);
    assert_eq!(app.screen, Screen::Board);
    assert_ne!(app.selected_ticket().map(|t| t.id), Some(ticket));
    let under = |app: &App| {
        let lines = render(app, 120, 30);
        let title = lines.iter().position(|l| l.contains("Fix OSC-11")).expect("agy card");
        lines[title + 1].clone()
    };
    assert!(app.poll_board_replies(), "new live prose owes a redraw");
    assert!(app.animating(), "the working thought uses the existing reply reveal");
    app.agy_card_turns.get_mut(&ticket).unwrap().thought.as_mut().unwrap().at_ms = 0;
    assert!(!app.poll_board_replies(), "unchanged prose keeps its reveal clock");
    let lines = render(&app, 120, 30);
    assert!(under(&app).contains("Checking the panes"));
    golden("board_agy_thought_120x30", &lines);
    let thought_cells = text_cells(&cells(&app, 120, 30), "Checking the panes");
    assert_eq!(thought_cells.first().map(|cell| cell.fg), Some(app.theme.rest.dim2));
    assert!(thought_cells.iter().all(|cell| cell.fg == app.theme.rest.dim2));
    assert!(!app.scan_spoke());
    assert!(!app.spoke_unseen(ticket));

    let thought = serde_json::json!({
        "step_index": 6, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": step_start, "thinking": "Checking the panes\n\nChecking the transcript"
    });
    let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, "{thought}").unwrap();
    app.scan_spoke();
    assert!(
        app.poll_board_replies(),
        "the flushed thought replaces the live sample even though the step began earlier"
    );
    assert!(app.animating());
    app.agy_card_turns.get_mut(&ticket).unwrap().thought.as_mut().unwrap().at_ms = 0;
    assert!(under(&app).contains("Checking the transcript"));
    assert!(!app.spoke_unseen(ticket));

    let set_state = |app: &mut App, state| {
        std::sync::Arc::make_mut(&mut app.board)
            .sessions
            .iter_mut()
            .find(|s| s.id == uuid_n(31))
            .unwrap()
            .set_state(state);
    };
    let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
    set_state(&mut app, idle.clone());
    app.scan_spoke();
    assert!(app.poll_board_replies());
    assert!(!under(&app).contains("Checking the"));
    assert!(!app.spoke_unseen(ticket), "no false unread mark when the turn ends");

    set_state(&mut app, SessionState::Running);
    app.seed_pref(|p| p.new_replies = false);
    assert!(!app.poll_board_replies());
    assert!(!under(&app).contains("Checking the"));
    app.seed_pref(|p| p.new_replies = true);
    assert!(app.poll_board_replies());

    let reply = serde_json::json!({
        "step_index": 7, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2024-11-27T17:08:48Z", "content": "Verification complete."
    });
    writeln!(file, "{reply}").unwrap();
    assert!(app.scan_spoke());
    assert!(app.poll_board_replies());
    app.spoke.get_mut(&ticket).unwrap().since_ms = 0;
    assert!(
        under(&app).contains("Verification complete."),
        "a real reply wins while still working"
    );
    set_state(&mut app, idle);
    assert!(under(&app).contains("Verification complete."));
    assert!(app.spoke_unseen(ticket), "the real reply owns the unread mark");
    let mut later_thought = thought;
    later_thought["step_index"] = 8.into();
    later_thought["created_at"] = "2024-11-27T17:09:00Z".into();
    writeln!(file, "{later_thought}").unwrap();
    app.scan_spoke();
    assert!(!app.poll_board_replies());
    assert!(under(&app).contains("Verification complete."));
    assert!(!under(&app).contains("Checking the"));
    assert!(app.spoke_unseen(ticket), "an idle thought leaves the unread reply intact");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn an_agy_thought_keeps_its_first_reveal_when_the_spinner_text_flushes() {
    use mesimon_core::board::Said;
    use std::io::Write;

    let capped = "x".repeat(200);
    let long = format!("{capped} then check the preview");
    for (live, flushed, words) in [
        ("Checking   the panes", "**Checking** the panes", "Checking the panes"),
        ("Checking the panes...", "Checking the panes.", "Checking the panes."),
        ("Checking the pa…", "Checking the panes", "Checking the panes"),
        (
            "Checking the \u{200b}pa…",
            "Next step\nChecking the panes",
            "Next step Checking the panes",
        ),
        (&capped, &long, &long),
    ] {
        let path = write_transcript("agy-thought-reveal-once", "");
        let mut board = fixture(false);
        attach_transcript(&mut board, &path);
        let ticket = ulid_n(3);
        let seat = board.sessions.iter_mut().find(|s| s.ticket == ticket).unwrap();
        seat.kind = SessionKind::Agy;
        let sample = Said { text: live.into(), at_ms: 10_000 };
        seat.agy_thought = Some(sample.clone());
        let mut app = app_graphite(board);
        app.seed_pref(|p| p.new_replies = true);
        (app.cursor_col, app.cursor_row) = (0, Some(0));
        let assert_clock = |app: &App, at| {
            let thought = app.agy_card_turns[&ticket].thought.as_ref().expect("card thought");
            assert_eq!(thought.at_ms, at, "reveal for {:?}, from {live:?}", thought.text);
        };
        let set_sample = |app: &mut App, thought| {
            let seat = app.board_mut().sessions.iter_mut().find(|s| s.ticket == ticket).unwrap();
            seat.agy_thought = thought;
        };
        app.scan_spoke();
        assert!(app.poll_board_replies_at(10_000));
        assert_clock(&app, 10_000);

        // A new snapshot of the same prose arrives a second later.
        set_sample(&mut app, Some(Said { at_ms: 11_000, ..sample }));
        assert!(!app.poll_board_replies_at(11_000));
        assert_clock(&app, 10_000);

        // The transcript read can also lag a distinct intervening spinner label.
        if live.ends_with('…') {
            set_sample(&mut app, Some(Said { text: "Tracing replies".into(), at_ms: 11_000 }));
            assert!(app.poll_board_replies_at(11_000));
            assert_clock(&app, 11_000);
        }

        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        let planner = |step_index, field: &str, text: &str| {
            serde_json::json!({
                "step_index": step_index, "source": "MODEL", "type": "PLANNER_RESPONSE",
                "status": "DONE", "created_at": "2024-11-27T17:08:31Z", field: text
            })
        };
        writeln!(file, "{}", planner(1, "thinking", flushed)).unwrap();
        app.scan_spoke();
        app.poll_board_replies_at(11_001);
        assert_eq!(app.card_news(ticket).unwrap().0, words);
        assert_clock(&app, 10_000);
        assert!(!app.spoke_unseen(ticket));

        // A delayed spinner snapshot can win the arrival-time comparison again.
        set_sample(&mut app, Some(Said { text: live.into(), at_ms: u64::MAX }));
        app.poll_board_replies_at(12_000);
        assert_eq!(app.card_news(ticket).unwrap().0, words);
        assert_clock(&app, 10_000);
        set_sample(&mut app, None);

        app.seed_pref(|p| p.new_replies = false);
        assert!(app.poll_board_replies_at(12_001));
        app.seed_pref(|p| p.new_replies = true);
        assert!(app.poll_board_replies_at(12_002));
        assert_clock(&app, 10_000);

        let next = format!("{words} and verify the reply");
        writeln!(file, "{}", planner(2, "thinking", &next)).unwrap();
        app.scan_spoke();
        assert!(app.poll_board_replies_at(13_000));
        assert_eq!(app.card_news(ticket).unwrap().0, next);
        assert_clock(&app, 13_000);

        writeln!(file, "{}", planner(3, "content", "The panes agree.")).unwrap();
        assert!(app.scan_spoke());
        assert!(app.poll_board_replies());
        assert!(app.agy_card_turns[&ticket].thought.is_none());
        let (reply, age) = app.fresh_reply(ticket).unwrap();
        assert_eq!(reply, "The panes agree.");
        assert!(age < crate::theme::REPLY_REVEAL_MS);
        assert!(app.spoke_unseen(ticket));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn an_agy_spinner_cannot_claim_the_previous_thoughts_flush() {
    use std::io::Write;

    let ticket = ulid_n(3);
    let planner = |step_index, thinking| {
        serde_json::json!({
            "step_index": step_index, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "status": "DONE", "created_at": "2024-11-27T17:08:31Z", "thinking": thinking
        })
    };
    for flush_first in [false, true] {
        let path = write_transcript("agy-claimed-thought", "");
        let mut app = app_with_agy_thought_card(&path);
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        if !flush_first {
            set_agy_thought_sample(&mut app, "Tracing replies", 10_000);
            assert!(app.poll_board_replies_at(10_000));
        }
        writeln!(file, "{}", planner(1, "Tracing replies")).unwrap();
        app.scan_spoke();
        app.poll_board_replies_at(11_000);
        if flush_first {
            // The first delayed sample can still match an unclaimed flush.
            set_agy_thought_sample(&mut app, "Tracing repl…", u64::MAX);
            assert!(!app.poll_board_replies_at(12_000));
            assert_agy_thought(&app, "Tracing replies", 11_000);
        } else {
            assert_agy_thought(&app, "Tracing replies", 10_000);
        }

        // The spinner for the next step is newer than the claimed transcript.
        set_agy_thought_sample(&mut app, "Tracing…", u64::MAX);
        assert!(app.poll_board_replies_at(15_000));
        assert_agy_thought(&app, "Tracing…", 15_000);

        writeln!(file, "{}", planner(2, "Tracing card renders")).unwrap();
        app.scan_spoke();
        assert!(app.poll_board_replies_at(16_000));
        assert_agy_thought(&app, "Tracing card renders", 15_000);
        assert!(!app.spoke_unseen(ticket));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[test]
fn an_agy_spinner_uses_the_same_reveal_when_a_wider_timer_shortens_its_text() {
    use std::io::Write;

    let path = write_transcript("agy-reclipped-thought", "");
    let mut app = app_with_agy_thought_card(&path);
    set_agy_thought_sample(&mut app, "Checking the panes…", 10_000);
    assert!(app.poll_board_replies_at(10_000));
    assert_agy_thought(&app, "Checking the panes…", 10_000);

    set_agy_thought_sample(&mut app, "Checking the pane…", 11_000);
    assert!(app.poll_board_replies_at(11_000));
    assert_agy_thought(&app, "Checking the pane…", 10_000);

    let thought = serde_json::json!({
        "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2024-11-27T17:08:31Z", "thinking": "Checking the panes and the reply."
    });
    let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, "{thought}").unwrap();
    app.scan_spoke();
    assert!(app.poll_board_replies_at(11_500));
    assert_agy_thought(&app, "Checking the panes and the reply.", 10_000);
    set_agy_thought_sample(&mut app, "Checking the panes…", u64::MAX);
    assert!(!app.poll_board_replies_at(11_750));
    assert_agy_thought(&app, "Checking the panes and the reply.", 10_000);

    // A one-word prefix alone does not identify a re-clipped thought.
    set_agy_thought_sample(&mut app, "Investigating replies…", u64::MAX);
    assert!(app.poll_board_replies_at(12_000));
    assert_agy_thought(&app, "Investigating replies…", 12_000);
    set_agy_thought_sample(&mut app, "Investigating…", u64::MAX);
    assert!(app.poll_board_replies_at(13_000));
    assert_agy_thought(&app, "Investigating…", 13_000);

    let ticket = ulid_n(3);

    // A new working spell starts a fresh clock even with the exact same label.
    app.board_mut()
        .sessions
        .iter_mut()
        .find(|s| s.ticket == ticket)
        .unwrap()
        .set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
    assert!(app.poll_board_replies_at(14_000));
    assert!(app.card_news(ticket).is_none());
    let seat = app.board_mut().sessions.iter_mut().find(|s| s.ticket == ticket).unwrap();
    seat.set_state(SessionState::Running);
    seat.state_changed_at = Some(15_000);
    set_agy_thought_sample(&mut app, "Investigating…", u64::MAX);
    assert!(app.poll_board_replies_at(15_000));
    assert_agy_thought(&app, "Investigating…", 15_000);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

fn app_with_agy_thought_card(path: &std::path::Path) -> App {
    let mut board = fixture(false);
    attach_transcript(&mut board, path);
    board.sessions.iter_mut().find(|s| s.ticket == ulid_n(3)).unwrap().kind = SessionKind::Agy;
    let mut app = app_graphite(board);
    app.seed_pref(|p| p.new_replies = true);
    (app.cursor_col, app.cursor_row) = (0, Some(0));
    app
}

fn set_agy_thought_sample(app: &mut App, text: &str, at_ms: u64) {
    let seat = app.board_mut().sessions.iter_mut().find(|s| s.ticket == ulid_n(3)).unwrap();
    seat.agy_thought = Some(mesimon_core::board::Said { text: text.into(), at_ms });
}

fn assert_agy_thought(app: &App, words: &str, at_ms: u64) {
    let ticket = ulid_n(3);
    assert_eq!(app.card_news(ticket).unwrap().0, words);
    assert_eq!(app.agy_card_turns[&ticket].thought.as_ref().unwrap().at_ms, at_ms, "{words}");
}

#[test]
fn a_same_second_agy_reply_takes_the_resting_row_from_a_live_thought() {
    use mesimon_core::board::Said;
    use std::io::Write;

    let prior = serde_json::json!({
        "step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2024-11-27T17:07:30Z", "content": "Prior turn done."
    });
    let started = "2024-11-27T17:08:31Z";
    let turn_ms = mesimon_core::adopt::iso_ms(started).unwrap();
    let prompt = serde_json::json!({
        "step_index": 3, "source": "USER_EXPLICIT", "type": "USER_INPUT",
        "created_at": started, "content": "Check the panes"
    });
    let reply = serde_json::json!({
        "step_index": 4, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": started, "content": "The panes agree.",
        "tool_calls": [{"name": "read_file", "args": {"Path": "checks.txt"}}]
    });
    let ticket = ulid_n(3);
    for (prompt_seen, snapshot_late) in [(false, false), (true, false), (false, true)] {
        let path = write_transcript("agy-same-second-reply", &format!("{prior}\n"));
        let mut board = fixture(false);
        attach_transcript(&mut board, &path);
        let seat = board.sessions.iter_mut().find(|s| s.ticket == ticket).unwrap();
        seat.kind = SessionKind::Agy;
        seat.set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
        let mut app = app_graphite(board);
        app.seed_pref(|p| p.new_replies = true);
        (app.cursor_col, app.cursor_row) = (0, Some(0));
        assert!(app.scan_spoke(), "learn the previous turn's reply while idle");
        app.spoke.get_mut(&ticket).unwrap().since_ms = turn_ms - 1_000;
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        if snapshot_late {
            writeln!(file, "{prompt}\n{reply}").unwrap();
            app.scan_spoke();
            app.spoke.get_mut(&ticket).unwrap().since_ms = turn_ms + 950;
        }

        let seat = app.board_mut().sessions.iter_mut().find(|s| s.ticket == ticket).unwrap();
        seat.set_state(SessionState::Running);
        seat.state_changed_at = Some(turn_ms + 480);
        seat.agy_thought = Some(Said { text: "Checking the panes".into(), at_ms: turn_ms + 800 });
        let changed = app.poll_board_replies();
        let under = |app: &App| {
            let lines = render(app, 120, 30);
            let title = lines.iter().position(|l| l.contains("Fix OSC-11")).unwrap();
            lines[title + 1].clone()
        };
        if !snapshot_late {
            assert!(changed);
            let turn = app.agy_card_turns.get_mut(&ticket).unwrap();
            turn.thought.as_mut().expect("the inherited reply yields while working").at_ms = 0;
            assert!(under(&app).contains("Checking the panes"));

            writeln!(file, "{prompt}").unwrap();
            if prompt_seen {
                app.scan_spoke();
                app.poll_board_replies();
                assert!(under(&app).contains("Checking the panes"));
            }
            writeln!(file, "{reply}").unwrap();
            app.scan_spoke();
            assert!(app.poll_board_replies());
        }
        app.spoke.get_mut(&ticket).unwrap().since_ms = 0;
        assert!(
            under(&app).contains("The panes agree."),
            "prompt seen: {prompt_seen}, snapshot late: {snapshot_late}"
        );
        assert!(app.spoke_unseen(ticket));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

/// An agy page over its pane, working on `thinking`, and the pane with a
/// spinner reading `spinner` over its box.
fn agy_thinking_page(name: &str, thinking: &str) -> (App, std::path::PathBuf) {
    let steps = [
        serde_json::json!({
            "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
            "created_at": "2024-11-27T11:05:00Z",
            "content": "<USER_REQUEST>\nfix the duplicated thinking line\n</USER_REQUEST>"
        }),
        serde_json::json!({
            "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2024-11-27T11:06:00Z",
            "thinking": thinking,
            "tool_calls": [{"name": "run_command", "args": {"CommandLine": "cargo test"}}]
        }),
    ];
    let body = steps.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n") + "\n";
    let path = write_transcript(name, &body);
    let mut board = fixture(false);
    attach_transcript(&mut board, &path);
    let session = board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
    session.kind = SessionKind::Agy;
    let mut app = app_graphite(board);
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(app.poll_page_transcript(), "opens agy conversation");
    (app, path)
}

fn agy_spinner_pane(spinner: &str) -> crate::live::Live {
    agy_spinner_pane_over(spinner, 0)
}

/// `agy_spinner_pane` with `steps` rows of agy's step tray under the
/// spinner, live rows all.
fn agy_spinner_pane_over(spinner: &str, steps: usize) -> crate::live::Live {
    let rule = "─".repeat(78);
    let tray: String = (0..steps)
        .map(|i| {
            if i == 0 {
                "  ⎿  ● Step 0\n".to_string()
            } else {
                format!("     ○ Step {i}\n")
            }
        })
        .collect();
    let pane = format!(
        "Earlier output\n{spinner}\n└ Tip: Press ctrl+r to review pending artifacts.\n{tray}{rule}\n>\n{rule}\nauto · Gemini 4 Carbon"
    );
    let rows = crate::live::parse(&pane);
    let cursor = Some((2, (rows.len() - 3) as u16));
    crate::live::Live::fixed(uuid_n(31), crate::live::Shot { rows, cols: 78, cursor })
}

/// The row over the closed ask field, in the pane's columns (out of the
/// shin's), and the screen.
fn agy_spinner_row(app: &App, w: u16, h: u16) -> (String, Vec<String>) {
    agy_spinner_row_at(app, w, h).expect("closed ask field")
}

fn agy_spinner_row_at(app: &App, w: u16, h: u16) -> Option<(String, Vec<String>)> {
    let lines = lines_of(&cells(app, w, h));
    let ask =
        lines.iter().position(|l| l.trim_start().starts_with("-- shift+enter  ask agent --"))?;
    let row: String = lines[ask.checked_sub(1)?].chars().take(80).collect();
    Some((row.trim().to_string(), lines))
}

/// agy's spinner shows the thought the page's thinking block already says
/// (T-1638): the words are read once, in the block, and the spinner under
/// the seam keeps its frame and its clock.
#[test]
fn agy_spinner_saying_the_thinking_block_s_thought_keeps_only_its_clock() {
    // A paragraph of two lines (single `\n`): the block draws them as one
    // row, agy's spinner the last line.
    let (mut app, path) = agy_thinking_page(
        "tagy-spinner-said",
        "Earlier paragraph.\n\nThe first line of the thought.\nComparing the **spinner** with the newest thought to read it once.",
    );

    // Clipped to fit, asterisks out, its seconds after it: the block's words.
    app.live = Some(agy_spinner_pane(
        "\x1b[1m⣿ Comparing the spinner with the newest thought to... 4s\x1b[0m",
    ));
    let (spinner, lines) = agy_spinner_row(&app, 120, 30);
    assert_eq!(spinner, "⣿ 4s", "{lines:#?}");
    assert_eq!(lines.iter().filter(|l| l.contains("Comparing the")).count(), 1, "{lines:#?}");
    let th = lines.iter().position(|l| l.contains("agy · thinking")).expect("the block");
    assert!(lines[th + 1].contains("The first line of the thought. Comparing the"), "{lines:#?}");

    // Wrapped over two rows at the pane's width: one row, still its clock.
    let words =
        "Comparing the spinner with the newest thought from the transcript to read it once.";
    let thought = format!("The first line of the thought.\n{words} And then some more.");
    let (mut app, path2) = agy_thinking_page("tagy-spinner-wrap", &thought);
    let (a, b) = words.split_at(76);
    app.live = Some(agy_spinner_pane(&format!("⣿ {a}\n{b} 1m 2s")));
    let (spinner, lines) = agy_spinner_row(&app, 160, 30);
    assert_eq!(spinner, "⣿ 1m 2s", "{lines:#?}");
    assert_eq!(lines.iter().filter(|l| l.contains("Comparing the")).count(), 1, "{lines:#?}");
    // The block cut short of the spinner's words: they are read in neither,
    // so the spinner keeps them.
    let (spinner, lines) = agy_spinner_row(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("agy · thinking")), "{lines:#?}");
    assert!(spinner.starts_with("once. 1m 2s"), "{lines:#?}");
    assert!(lines.iter().any(|l| l.starts_with(" ⣿ Comparing the spinner")), "{lines:#?}");

    // Words of their own stay: a tool's label, even one the thought opens
    // with, and a newer thought.
    let (mut app, path3) =
        agy_thinking_page("tagy-spinner-chrome", "Running command cargo test to see the seam.");
    for live in ["Running command... 4s", "Tracing the next step through page_view 4s"] {
        app.live = Some(agy_spinner_pane(&format!("⣿ {live}")));
        let (spinner, lines) = agy_spinner_row(&app, 120, 30);
        assert_eq!(spinner, format!("⣿ {live}"), "{lines:#?}");
    }
    for p in [path, path2, path3] {
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}

/// No block on the screen, no words taken from the spinner (T-1638): a
/// zone too short for the conversation's two rows draws the pane alone.
#[test]
fn agy_spinner_keeps_its_words_when_the_thinking_block_is_not_drawn() {
    let (mut app, path) = agy_thinking_page(
        "tagy-spinner-short",
        "Comparing the spinner with the newest thought to read it once.",
    );
    let mut short = 0;
    // The step tray takes the zone's rows from the conversation, the
    // spinner still drawn over it.
    for steps in 0..=12 {
        app.live = Some(agy_spinner_pane_over(
            "⣿ Comparing the spinner with the newest thought to read it once. 4s",
            steps,
        ));
        let lines = lines_of(&cells(&app, 120, 20));
        let Some(spinner) = lines.iter().find(|l| l.trim_start().starts_with('⣿')) else {
            continue;
        };
        let spinner: String = spinner.chars().take(80).collect();
        if lines.iter().any(|l| l.contains("agy · thinking")) {
            assert_eq!(spinner.trim(), "⣿ 4s", "{steps}: {lines:#?}");
        } else {
            short += 1;
            assert!(spinner.trim().starts_with("⣿ Comparing the spinner"), "{steps}: {lines:#?}");
        }
    }
    assert!(short > 0, "some height leaves the conversation no room");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

/// A conversation too narrow to lay out draws no block, so the page reads
/// none from an earlier, wider frame (T-1638).
#[test]
fn a_conversation_too_narrow_to_lay_out_leaves_no_block_drawn() {
    let (app, path) = agy_thinking_page("tagy-spinner-narrow", "Comparing the spinner once.");
    let rec = app.board.sessions.iter().find(|s| s.id == uuid_n(31)).unwrap().clone();
    assert!(super::ticket::conversation(&app, &rec, 100).is_some());
    assert!(app.page_arrive.borrow().drawn_block.is_some(), "the block is laid out");
    assert!(super::ticket::conversation(&app, &rec, 4).is_none());
    assert_eq!(app.page_arrive.borrow().drawn_block, None);
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn agy_intermediate_thoughts_and_live_spinner_show_while_working_and_collapse_on_reply() {
    let steps = [
        serde_json::json!({
            "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
            "created_at": "2024-11-27T11:05:00Z",
            "content": "<USER_REQUEST>\nagy show intermediate agent messages in ticket preview\n</USER_REQUEST>"
        }),
        serde_json::json!({
            "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2024-11-27T11:06:00Z",
            "thinking": "Earlier paragraph.\n\nChecking ticket attachment and transcript schema.\n\n",
            "tool_calls": [
                {"name": "call_mcp_tool", "args": {"ServerName": "mesimon", "ToolName": "get_ticket"}},
                {"name": "read_file", "args": {"Path": "/repo/crates/mesimon-tui/src/live.rs"}}
            ]
        }),
        serde_json::json!({
            "step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2024-11-27T11:08:00Z",
            "thinking": "Binary inspection confirms Tip lines start with U+2514 rather than U+23BF.",
            "tool_calls": [
                {"name": "run_command", "args": {"CommandLine": "cargo test"}}
            ]
        }),
    ];
    let body = steps.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n") + "\n";
    let path = write_transcript("tagy-thoughts", &body);

    let mut board = fixture(false);
    attach_transcript(&mut board, &path);
    let session = board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
    session.kind = SessionKind::Agy;
    let mut app = app_graphite(board);
    app.rich_keys = true;

    // 1. Board card preview while working: shows newest thought in quiet ink, no spoke mark.
    app.scan_spoke();
    assert!(!app.spoke_unseen(ulid_n(3)), "intermediate thoughts never light the spoke mark");
    let peek =
        app.peek_cache.peek_for(SessionKind::Agy, &path.to_string_lossy()).expect("agy preview");
    assert!(peek.thought && peek.reply_key.is_none());
    assert!(peek.card.as_deref().unwrap().contains("U+2514"));

    // 2. Ticket page while working: quiet `agy · thinking` rows + live spinner with `└ Tip:` stripped.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(app.poll_page_transcript(), "opens agy conversation");
    let rule = "─".repeat(78);
    let pane = format!(
        "Earlier output\n\x1b[1m⣿ Tracing blank-row collapse in page_view to keep the spinner flush 4s\x1b[0m\n└ Tip: Press ctrl+r to review pending artifacts.\n{rule}\n>\n{rule}\nauto · Gemini 4 Carbon"
    );
    app.live = Some(crate::live::Live::fixed(
        uuid_n(31),
        crate::live::Shot { rows: crate::live::parse(&pane), cols: 78, cursor: Some((2, 4)) },
    ));

    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    assert!(!lines.iter().any(|l| l.contains("Tip:")), "agy tip stripped: {lines:#?}");
    let ask = lines
        .iter()
        .position(|l| l.trim_start().starts_with("-- shift+enter  ask agent --"))
        .expect("closed ask field");
    assert!(
        lines[ask - 1].contains("⣿ Tracing blank-row collapse"),
        "spinner sits flush above the ask rule with no blank gap: {lines:#?}"
    );
    assert!(
        buf[(3, (ask - 1) as u16)].modifier.contains(Modifier::BOLD),
        "spinner stays live, not faded"
    );
    // One thinking block (T-1601): the newest thought alone, under the
    // conversation, its steps on the prompt's head; the earlier thought is
    // no row of its own.
    assert_eq!(lines.iter().filter(|l| l.contains("agy · thinking")).count(), 1, "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("Checking ticket attachment")), "{lines:#?}");
    let th_head = lines
        .iter()
        .rposition(|l| l.contains("agy · thinking"))
        .expect("the thinking block on the ticket page");
    assert!(lines[th_head + 1].contains("Binary inspection confirms"), "{lines:#?}");
    let you = lines.iter().position(|l| l.contains("  you  ")).expect("prompt head");
    assert!(
        lines[you].contains("3 steps ∙ get_ticket, read_file, run_command"),
        "{:?}",
        lines[you]
    );
    let head_x = lines[th_head].find("agy · thinking").unwrap() as u16;
    assert_eq!(buf[(head_x, th_head as u16)].fg, app.theme.rest.dim2);
    assert!(!buf[(head_x, th_head as u16)].modifier.contains(Modifier::BOLD));
    golden("ticket_live_agy_thoughts_120x30", &lines);

    // 3. Real reply lands: the block goes, the steps stay on `you`, and `agy` renders in base bold.
    let reply = serde_json::json!({
        "step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2024-11-27T11:09:00Z",
        "content": "Fixed the spinner seam in `live.rs`.",
        "thinking": "Ready to answer."
    });
    std::fs::write(&path, format!("{body}{reply}\n")).unwrap();
    let rec = app.board.sessions.iter().find(|s| s.id == uuid_n(31)).unwrap();
    app.page_transcripts
        .insert(uuid_n(31), crate::transcript::Transcript::open(rec, None).expect("reopened"));
    app.page_composed.borrow_mut().clear();
    let idle_pane = format!("{rule}\n>\n{rule}\nauto · Gemini 4 Carbon");
    app.live = Some(crate::live::Live::fixed(
        uuid_n(31),
        crate::live::Shot { rows: crate::live::parse(&idle_pane), cols: 78, cursor: Some((2, 1)) },
    ));
    // The reply comes in line by line (T-1601); a press has it all there.
    let _ = cells(&app, 120, 30);
    app.land_arrivals();
    let after_buf = cells(&app, 120, 30);
    let after = lines_of(&after_buf);
    assert!(!after.iter().any(|l| l.contains("agy · thinking")), "the block went: {after:#?}");
    let you = after.iter().position(|l| l.contains("  you  ")).expect("prompt head");
    assert!(
        after[you].contains("3 steps ∙ get_ticket, read_file, run_command"),
        "steps rolled onto prompt: {:?}",
        after[you]
    );
    let agy_head = after.iter().position(|l| l.contains("  agy  ")).expect("reply head");
    let agy_x = after[agy_head].find("agy").unwrap() as u16;
    assert_eq!(after_buf[(agy_x, agy_head as u16)].fg, app.theme.rest.base);
    assert!(after_buf[(agy_x, agy_head as u16)].modifier.contains(Modifier::BOLD));
    assert!(after.iter().any(|l| l.contains("Fixed the spinner seam in live.rs.")), "{after:#?}");

    // 4. Scrolling up on a long conversation while the agent thinks keeps
    // "Jump to bottom" across further thoughts, and counts "1 new message"
    // once a real reply lands.
    let mut long_steps = vec![serde_json::json!({
        "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT",
        "created_at": "2024-11-27T11:00:00Z",
        "content": format!("<USER_REQUEST>\n{}\n</USER_REQUEST>", (0..30).map(|i| format!("Line {i} of prompt.")).collect::<Vec<_>>().join("\n"))
    })];
    long_steps.push(serde_json::json!({
        "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2024-11-27T11:01:00Z",
        "thinking": "First thought while scrolled up.",
        "tool_calls": [{"name": "read_file", "args": {"Path": "/repo/a.rs"}}]
    }));
    let write_steps = |app: &mut App, list: &[serde_json::Value]| {
        let raw = list.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n") + "\n";
        std::fs::write(&path, raw).unwrap();
        let rec = app.board.sessions.iter().find(|s| s.id == uuid_n(31)).unwrap();
        app.page_transcripts
            .insert(uuid_n(31), crate::transcript::Transcript::open(rec, None).expect("reopened"));
        app.page_composed.borrow_mut().clear();
    };
    app.page_unseen.set(None);
    write_steps(&mut app, &long_steps);
    let _ = render(&app, 120, 30);
    let key = app.page_doc.borrow().as_ref().map(|d| d.key).expect("conversation key");
    // Scroll to the top while the agent thinks (the mark, the newest message, is the prompt).
    let thought_key = app.page_transcripts[&uuid_n(31)].messages().last().unwrap().key;
    app.preview.request.set(Some((key, 0)));
    let scrolled = render(&app, 120, 30);
    assert!(scrolled.iter().any(|l| l.contains("Jump to bottom")), "{scrolled:#?}");

    // Another thought arrives while scrolled up: still "Jump to bottom", never "1 new message".
    long_steps.push(serde_json::json!({
        "step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2024-11-27T11:02:00Z",
        "thinking": "Second thought while scrolled up.",
        "tool_calls": [{"name": "read_file", "args": {"Path": "/repo/b.rs"}}]
    }));
    write_steps(&mut app, &long_steps);
    let scrolled2 = render(&app, 120, 30);
    assert!(scrolled2.iter().any(|l| l.contains("Jump to bottom")), "{scrolled2:#?}");

    // From that mark a real reply counts as "1 new message".
    app.page_unseen.set(Some((key, thought_key)));
    long_steps.push(serde_json::json!({
        "step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2024-11-27T11:03:00Z",
        "content": "Real reply after thoughts collapsed."
    }));
    write_steps(&mut app, &long_steps);
    let after_scroll = render(&app, 120, 30);
    assert!(
        after_scroll.iter().any(|l| l.contains("1 new message")),
        "thoughts never cost the new-reply count: {after_scroll:#?}"
    );

    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// agy draws a ruled list of active subagents immediately under its input.
/// On the page the whole list belongs above the ask control in every state.
#[test]
fn agy_subagents_stay_outside_the_ask_field() {
    use crate::creature::{stage_for, Anim, Crown, Size};

    let mut board = fixture(false);
    let session = board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
    session.kind = SessionKind::Agy;
    let path = write_transcript(
        "agy-subagents",
        concat!(
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","tool_calls":[{"name":"invoke_subagent"}]}"#,
            "\n",
        ),
    );
    attach_transcript(&mut board, &path);
    let mut app = app_graphite(board);
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let rule = "─".repeat(78);
    let pane = format!(
        "{rule}\n>\n{rule}\n  ● Agent(research: core) · Reading file\n  ● Agent(research: UI) · Running command\n{rule}\nauto · Gemini 4 Carbon · high · 2 subagent(s)"
    );
    app.live = Some(crate::live::Live::fixed(
        uuid_n(31),
        crate::live::Shot { rows: crate::live::parse(&pane), cols: 78, cursor: Some((2, 1)) },
    ));
    let check = |lines: Vec<String>, control: &str, words: Option<&str>| {
        let last = lines.iter().position(|l| l.contains("Agent(research: UI)")).unwrap();
        assert!(lines[last - 1].contains("Agent(research: core)"), "{lines:#?}");
        assert!(lines[last + 1].contains(control), "{lines:#?}");
        let footer = if let Some(words) = words {
            let prompt = lines[last + 2].trim_start().strip_prefix('>').expect("agy prompt");
            assert!(prompt.trim_start().starts_with(words), "{lines:#?}");
            assert!(lines[last + 3].contains("queued"), "{lines:#?}");
            last + 4
        } else {
            last + 2
        };
        assert!(lines[footer].contains("2 subagent(s)"), "{lines:#?}");
    };
    let shin = |app: &App, anim| {
        let drawn = app.mascot.borrow().clone().expect("the subagent animation fits on the rail");
        let stage = stage_for(Size::Small, anim, 0, false, Crown::Off, &app.theme).unwrap();
        assert_eq!(drawn, stage.drawn(drawn.rect.x, drawn.rect.y));
        drawn.rect
    };
    let closed = render(&app, 120, 30);
    let delegating = shin(&app, Anim::Delegating);
    golden("ticket_live_agy_subagents_120x30", &closed);
    check(closed, "shift+enter", None);

    let session = app.board_mut().sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
    session.state = SessionState::Idle { stop_reason: StopReason::Background };
    check(render(&app, 120, 30), "shift+enter", None);
    assert_eq!(shin(&app, Anim::Helpers), delegating, "the shin stays in place");

    app.pending = vec![queued_words(3, &["T-3"], "review the findings")];
    check(render(&app, 120, 30), "shift+enter", Some("review the findings"));
    ask_field_on(&mut app, ulid_n(3), "review the findings", true, false);
    check(render(&app, 120, 30), "────", Some("review the findings"));
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn agy_timers_keep_the_ask_field_live_and_open_menus_hold_it() {
    let mut board = fixture(false);
    let session = board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap();
    session.kind = SessionKind::Agy;
    let mut app = app_graphite(board);
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let rule = "─".repeat(78);

    // 1. Running timer (including focused active item with hidden cursor over placeholder):
    // hoisted above `shift+enter`, box not held.
    let timer_pane = format!(
        "{rule}\n> Auto mode: edits & safe commands auto-approved (shift+tab…\n{rule}\n\
         > ● [15:22:54] 1h 37m timer running\n{rule}\n\
         ? for shortcuts             auto · Gemini 4 Carbon · high · 1 task(s)"
    );
    app.live = Some(crate::live::Live::fixed(
        uuid_n(31),
        crate::live::Shot { rows: crate::live::parse(&timer_pane), cols: 78, cursor: None },
    ));
    let lines = render(&app, 120, 30);
    assert!(!app.ctx().ticket_box_held, "timer + placeholder is not a draft");
    let timer_row = lines.iter().position(|l| l.contains("1h 37m timer running")).unwrap();
    assert!(lines[timer_row + 1].contains("shift+enter"), "{lines:#?}");

    // 2. Inline `/artifact` menu open below `─── > ───`: holds `shift+enter` with menu reason.
    let artifact_menu = format!(
        "{rule}\n> Auto mode: edits & safe commands auto-approved (shift+tab…\n{rule}\n\
         Artifacts\n› proposal.md   open\n\
         Keyboard: ↑/↓ Navigate  enter Open  esc Done\n\
         auto · Gemini 4 Carbon · high"
    );
    app.live = Some(crate::live::Live::fixed(
        uuid_n(31),
        crate::live::Shot { rows: crate::live::parse(&artifact_menu), cols: 78, cursor: None },
    ));
    let menu_lines = render(&app, 120, 30);
    assert!(app.ctx().ticket_box_held, "inline artifact menu holds input");
    assert!(
        menu_lines.iter().any(|l| l.contains("held ∙ menu open in its pane")),
        "{menu_lines:#?}"
    );
    app.handle_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
    assert_eq!(app.mode, Mode::Normal, "no ask field over an open agy menu");
    assert!(app.box_refused.is_some());

    // 3. Full-screen `ArtifactDetailModel` (`esc Back`): holds `shift+enter` and explains why.
    let detail_pane = "proposal.md\n\n# Proposal\n\n↑/↓ Scroll · esc Back";
    app.live = Some(crate::live::Live::fixed(
        uuid_n(31),
        crate::live::Shot { rows: crate::live::parse(detail_pane), cols: 78, cursor: None },
    ));
    let _ = render(&app, 120, 30);
    assert!(app.ctx().ticket_box_held, "full-screen artifact preview holds input");
    app.handle_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.status.contains("menu open in its pane"), "{}", app.status);
}

/// Words in the agent's box that mesimon did not type hold Shift+Enter
/// (T-1156): the page can neither read them back whole nor empty the box
/// safely, so the key is shown out, with why, on the box's top rule, and
/// the footer stops naming it. The title a start typed is mesimon's own.
#[test]
fn a_draft_in_the_box_holds_shift_enter_and_the_title_does_not() {
    let (mut app, path) = app_live("tlive-held", false);
    app.rich_keys = true;
    let rule = "─".repeat(78);
    let pane = |words: &str, cursor: u16| {
        let mut rows: Vec<String> = vec!["⏺ Done.".into(), String::new()];
        rows.extend([rule.clone(), format!("❯ {words}"), rule.clone()]);
        rows.extend(["  ? for shortcuts".to_string()]);
        while rows.len() < 24 {
            rows.insert(0, String::new());
        }
        let prompt = rows.iter().position(|r| r.starts_with('❯')).expect("the box") as u16;
        crate::live::Shot {
            rows: crate::live::parse(&rows.join("\n")),
            cols: 80,
            cursor: Some((cursor, prompt)),
        }
    };
    let draft = "half a thought about the retry";
    app.live = Some(crate::live::Live::fixed(uuid_n(31), pane(draft, 2 + draft.len() as u16)));
    let lines = render(&app, 120, 30);
    assert!(app.ctx().ticket_box_held, "a person's draft");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("held ∙ words in its box ∙ enter finishes them in the pane")),
        "why, where the key would be: {lines:#?}"
    );
    assert!(!lines.iter().any(|l| l.contains(draft)), "no field, no draft shown: {lines:#?}");
    assert!(!lines.last().is_some_and(|l| l.contains("shift+enter")), "not offered: {lines:#?}");
    golden("ticket_live_held_120x30", &lines);

    // The press is refused, not dropped (T-1258): no field opens, and the
    // rule's key cap shakes off its place, then settles back.
    let cap_col =
        |lines: &[String]| lines.iter().find_map(|l| l.find(" shift+enter ")).expect("the cap");
    let settled = cap_col(&lines);
    app.handle_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
    assert_eq!(app.mode, Mode::Normal, "no field over a held box");
    assert!(app.box_refused.is_some(), "the press shakes");
    app.box_refused = Some(std::time::Instant::now());
    assert_ne!(cap_col(&render(&app, 120, 30)), settled, "the cap is off its place");
    app.box_refused = None;
    assert_eq!(cap_col(&render(&app, 120, 30)), settled, "and back");

    // The title mesimon typed is its own: the key stays.
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.id == uuid_n(31)) {
        s.typed_title = Some(draft.into());
    }
    let _ = render(&app, 120, 30);
    assert!(!app.ctx().ticket_box_held, "the start's title");
    // A launch's own words, waiting on the Enter mesimon owes them.
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.id == uuid_n(31)) {
        s.state = SessionState::Idle { stop_reason: StopReason::Unknown };
        s.pending_submit = true;
    }
    let _ = render(&app, 120, 30);
    assert!(!app.ctx().ticket_box_held, "a start's ask is mesimon's");
    // A placeholder is nothing typed.
    for s in app.board_mut().sessions.iter_mut().filter(|s| s.id == uuid_n(31)) {
        s.state = SessionState::Running;
        s.pending_submit = false;
        s.typed_title = None;
    }
    app.live = Some(crate::live::Live::fixed(uuid_n(31), pane("build it, use recommended", 2)));
    let _ = render(&app, 120, 30);
    assert!(!app.ctx().ticket_box_held, "the agent's suggestion");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The empty seat's box (T-1156) opens in place: Shift+Enter turns the
/// closed picture into the field on the same rows, the words typed where
/// the title stood, the cursor on them, and nothing above moves.
#[test]
fn the_seats_box_opens_in_place() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(2), rail_idx: 0 };
    let closed = render(&app, 120, 30);
    // Closed, the box is its top rule alone (T-1176): the key and what it
    // does on it, and no title under it, as an agent's closed box.
    let at = 1 + closed
        .iter()
        .position(|l| l.contains(" shift+enter ") && l.trim_start().starts_with("--"))
        .expect("the closed box's rule");
    assert!(closed[at - 1].contains("start + ask agent"), "and what it does: {closed:#?}");
    assert!(closed[at].chars().take(80).all(|c| c == ' '), "no words under the rule: {closed:#?}");
    assert!(closed[at + 1].chars().take(80).all(|c| c == ' '), "nor a bottom rule: {closed:#?}");
    ask_field_on(&mut app, ulid_n(2), "measure it", false, false);
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    let open = lines_of(terminal.backend().buffer());
    assert!(terminal.backend().cursor_visible(), "the cursor is in the field");
    let column = |l: &str, w: &str| l.find(w).map(|b| l[..b].chars().count());
    assert_eq!(column(&open[at], "measure it"), Some(5), "typed under the rule: {open:#?}");
    assert!(open[at + 1].contains("now  shift+tab"), "the delivery row under: {open:#?}");
    for y in 0..at - 1 {
        assert_eq!(open[y], closed[y], "row {y} moved");
    }

    // A zone too short for the box (a description takes the rows): the
    // field hangs under the words, which give its rows up, never over them.
    let mut b = fixture(false);
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(1)) {
        t.notes.push(note_meta(90, "What changed", "local"));
    }
    let mut app = app_graphite(b);
    app.rich_keys = true;
    app.remember_note(ulid_n(90), 1, Some(crate::peek::sanitize(RICH_REPLY)));
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let closed = render(&app, 120, 20);
    assert!(!closed.iter().any(|l| l.contains("--  shift+enter")), "no box fits: {closed:#?}");
    ask_field_on(&mut app, ulid_n(1), "x", false, false);
    let open = render(&app, 120, 20);
    let field = open
        .iter()
        .position(|l| l.contains("now  shift+tab"))
        .unwrap_or_else(|| panic!("the delivery row: {open:#?}"))
        - 1;
    let zone = |l: &String| l.chars().take(88).collect::<String>();
    assert!(
        zone(&closed[field]).trim().is_empty(),
        "the words gave the field its row: {closed:#?}"
    );
    assert!(zone(&closed[field + 1]).trim().is_empty(), "and the delivery row's: {closed:#?}");
}

/// A person's queued ask on `ticket`, waiting on `waits_on`, with `words`.
fn queued_words(ticket: u128, waits_on: &[&str], words: &str) -> mesimon_core::command::Pending {
    mesimon_core::command::Pending { text: Some(words.into()), ..pending_ask(ticket, waits_on) }
}

/// A queued ask in the live window's closed box (T-1189, the author: "the
/// queued message in mesimon should be visible and indicated on the input in
/// ticket page"): the rule, the words in the quiet ink where the open field
/// types them, and under them when they go with the keys that send or take
/// them back — said there, so not on the page's branch row as well. Opened,
/// the field stands on the same rows: nothing above the box moves.
#[test]
fn golden_ticket_live_queued_120() {
    let (mut app, path) = app_live("tlive-queued", false);
    app.rich_keys = true;
    app.pending = vec![queued_words(3, &["T-3"], "commit it and push the branch")];
    let closed = render(&app, 120, 30);
    let y = closed
        .iter()
        .position(|l| l.starts_with(" ❯  commit it and push the branch"))
        .unwrap_or_else(|| panic!("the words in the box: {closed:#?}"));
    assert!(
        closed[y - 1].starts_with(" -- shift+enter "),
        "the closed rule over them: {closed:#?}"
    );
    assert!(
        closed[y + 1].starts_with(" -- queued ∙ after its turn ∙ ^y send now ∙ ^u drop --"),
        "when they go, and the keys: {closed:#?}"
    );
    assert!(closed[y + 2].contains("Fable 5.1"), "the agent's footer under the box: {closed:#?}");
    assert_eq!(
        closed.iter().filter(|l| l.contains("queued ∙")).count(),
        1,
        "said once, in the box: {closed:#?}"
    );
    golden("ticket_live_queued_120x30", &closed);
    // Shift+Enter's field, on the words: the same rows.
    ask_field_on(&mut app, ulid_n(3), "commit it and push the branch", true, false);
    let open = render(&app, 120, 30);
    assert!(open[y].starts_with(" ❯  commit it and push the branch"), "same row: {open:#?}");
    let zone = |l: &String| l.chars().take(84).collect::<String>();
    let above: Vec<String> = closed[..y - 1].iter().map(zone).collect();
    let above_open: Vec<String> = open[..y - 1].iter().map(zone).collect();
    assert_eq!(above, above_open, "nothing over the box moved");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

fn agy_page() -> App {
    let mut board = fixture(false);
    board.sessions.iter_mut().find(|s| s.id == uuid_n(31)).unwrap().kind = SessionKind::Agy;
    let mut app = app_graphite(board);
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), crate::live::Shot::default()));
    app
}

fn queued_agy_page() -> App {
    let mut app = agy_page();
    app.pending = vec![queued_words(3, &["T-2"], "next CSV step")];
    app
}

// Replace just the capture, as the same live reader does between frames.
fn agy_capture(app: &mut App, pane: &str, cursor: Option<(u16, u16)>) {
    app.live.as_mut().unwrap().update_shot(crate::live::Shot {
        rows: crate::live::parse(pane),
        cols: 125,
        cursor,
    });
}

#[test]
fn editing_an_agy_ask_keeps_the_pane_fit_and_cursor_through_newlines_and_redraws() {
    let mut app = agy_page();
    let rule = "─".repeat(125);
    let status = "? for shortcuts                         auto · Gemini 4 Hydrogen · medium";
    let composer = format!(
        "{rule}\n> Auto mode: edits & safe commands auto-approved (shift+tab to cycle)\n{rule}\n{status}"
    );
    agy_capture(&mut app, &composer, Some((2, 1)));

    let frame = |app: &App, size: (u16, u16), expected: Option<&str>| {
        let (width, height) = size;
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| super::draw(f, app)).unwrap();
        let pane_size = Some((width - super::ticket::rail_w(width, true) - 3, height - 10));
        assert_eq!(app.live_size.get(), pane_size);
        assert_eq!(app.live.as_ref().unwrap().wished(), pane_size);
        let backend = terminal.backend();
        assert_eq!(backend.cursor_visible(), expected.is_some());
        let Some(expected) = expected else {
            assert_eq!(app.mode, Mode::Normal);
            return;
        };
        let Mode::Input { buffer, .. } = &app.mode else { panic!("the ask field closed") };
        assert_eq!(buffer.as_str(), expected);
        let lines = lines_of(backend.buffer());
        let last = height as usize - 4;
        let first = last + 1 - expected.split('\n').count();
        assert!(lines[first - 1].starts_with(" ────"), "{lines:#?}");
        assert!(lines[first].starts_with(" >  "), "{lines:#?}");
        for (i, words) in expected.split('\n').enumerate() {
            let shown: String = lines[first + i].chars().skip(4).take(20).collect();
            if expected.is_empty() {
                assert!(shown.starts_with("ask "), "{lines:#?}");
            } else {
                assert_eq!(shown.trim_end(), words, "{lines:#?}");
            }
        }
        assert!(lines[last + 1].starts_with(" ── now"), "{lines:#?}");
        assert!(lines[last + 2].trim_start().starts_with("auto · Gemini 4 Hydrogen · medium"));
        let col = 4 + expected.rsplit('\n').next().unwrap().len() as u16;
        assert_eq!(backend.cursor_position(), (col, last as u16).into());
    };
    let size = (162, 37);
    frame(&app, size, None);
    app.handle_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
    frame(&app, size, Some(""));
    press(&mut app, 'a');
    let mut expected = String::from("a");
    frame(&app, size, Some(&expected));
    for c in ['b', 'c', 'd'] {
        app.handle_key(KeyCode::Enter, KeyModifiers::SHIFT).unwrap();
        expected.push('\n');
        frame(&app, size, Some(&expected));
        press(&mut app, c);
        expected.push(c);
        frame(&app, size, Some(&expected));
    }
    // agy can paint only its footer, or clear the pane, before repainting
    // the box. Both captures must keep the editing geometry and cursor.
    agy_capture(&mut app, status, None);
    frame(&app, size, Some(&expected));
    agy_capture(&mut app, "", None);
    frame(&app, size, Some(&expected));
    // If a real dialog follows the partial capture, show it immediately.
    let dialog = "Permission required\n\n❯ 1. Allow\n  2. Deny";
    agy_capture(&mut app, dialog, Some((0, 2)));
    let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
    terminal.draw(|f| super::draw(f, &app)).unwrap();
    assert!(terminal.backend().cursor_visible());
    let lines = lines_of(terminal.backend().buffer());
    assert!(lines.iter().any(|line| line.contains("Permission required")));
    agy_capture(&mut app, &composer, Some((2, 1)));
    frame(&app, size, Some(&expected));

    for _ in 0..6 {
        app.handle_key(KeyCode::Backspace, KeyModifiers::NONE).unwrap();
        expected.pop();
        frame(&app, size, Some(&expected));
    }
    let resized = (160, 39);
    frame(&app, resized, Some("a"));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    frame(&app, resized, None);
}

/// agy briefly paints just its status on a resize. Moving the same queued ask
/// into the header used to resize the pane again, producing another redraw.
#[test]
fn a_queued_ask_keeps_the_preview_fit_through_agy_redraws() {
    let rule = "─".repeat(125);
    let status = "? for shortcuts                         auto · Gemini 4 Hydrogen · medium";
    let composer = format!("{rule}\n>\n{rule}\n{status}");
    for has_workspace in [false, true] {
        let mut app = queued_agy_page();
        if has_workspace {
            app.worktrees.push(mesimon_core::command::WorktreeItem {
                ticket: ulid_n(3),
                ..workspace_worktree()
            });
        }
        let mut geometry = Vec::new();
        for (boxed, height) in [(true, 37), (false, 37), (true, 37), (false, 37), (true, 39)] {
            let pane = if boxed { composer.as_str() } else { status };
            agy_capture(&mut app, pane, boxed.then_some((2, 1)));
            let lines = render(&app, 162, height);
            let preview = lines.iter().position(|l| l.contains("PREVIEW")).unwrap();
            let indicators: Vec<_> =
                lines.iter().enumerate().filter(|(_, l)| l.contains("queued ∙")).collect();
            assert_eq!(indicators.len(), 1);
            assert_eq!(indicators[0].0 > preview, boxed);
            assert_eq!(lines.iter().any(|l| l.contains("next CSV step")), boxed);
            if has_workspace && !boxed {
                assert!(indicators[0].1.contains("msmn/T-5-grapheme-truncation"));
            }
            geometry.push((preview, app.live.as_ref().unwrap().wished().unwrap()));
        }
        let (top, (width, height)) = geometry[0];
        assert_eq!(geometry[..4], [geometry[0]; 4], "workspace row: {has_workspace}");
        assert_eq!(geometry[4], (top, (width, height + 2)), "a real resize");
        app.pending.clear();
        let lines = render(&app, 162, 39);
        assert!(!lines.iter().any(|l| l.contains("queued ∙") || l.contains("next CSV step")));
    }
}

/// A stable header must not pin the contents of the provider's input section.
#[test]
fn a_queued_ask_tracks_agys_changing_roster_and_multiline_composer() {
    let mut app = queued_agy_page();
    let rule = "─".repeat(125);
    let agents =
        ["  ● Agent(research: core) · Reading file", "  ● Agent(research: UI) · Running command"];
    let status = "auto · Gemini 4 Hydrogen · medium";
    for count in [0, 1, 2, 1, 0] {
        let mut pane = vec![rule.as_str(), ">", &rule];
        pane.extend_from_slice(&agents[..count]);
        let mut footer = status.to_owned();
        if count > 0 {
            pane.push(&rule);
            footer.push_str(&format!(" · {count} subagent(s)"));
        }
        pane.push(&footer);
        agy_capture(&mut app, &pane.join("\n"), Some((2, 1)));
        let lines = render(&app, 162, 37);
        let words = lines.iter().position(|l| l.contains("next CSV step")).unwrap();
        assert_eq!(lines.iter().filter(|l| l.contains("Agent(research:")).count(), count);
        for (i, agent) in agents[..count].iter().enumerate() {
            assert!(lines[words - 1 - count + i].contains(agent.trim()), "{lines:#?}");
        }
        assert!(lines[words - 1].contains("shift+enter"));
        assert!(lines[words + 1].contains("queued ∙ after T-2"));
        let status_row: String = lines[words + 2].chars().take(126).collect();
        assert_eq!(status_row.trim(), footer);
        assert_eq!(app.live_size.get(), Some((125, 27)));
    }

    // A real pane draft takes the box back, including an indented continuation
    // under the prompt. Its bottom rule, the status and the focus guard track
    // each capture. Clearing it reveals the still-pending ask again.
    for words in ["draft", "draft\n  continued", "draft", ""] {
        let pane = format!("{rule}\n> {words}\n{rule}\n{status}");
        let last = words.lines().last().unwrap_or("");
        let cursor_y = words.lines().count().max(1) as u16;
        agy_capture(&mut app, &pane, Some(((2 + last.trim_start().len()) as u16, cursor_y)));
        let lines = render(&app, 162, 37);
        let held = !words.is_empty();
        assert_eq!(app.frame_ctx().ticket_box_held, held);
        assert_eq!(lines.iter().any(|l| l.contains("next CSV step")), !held);
        assert_eq!(lines.iter().filter(|l| l.contains("queued ∙ after T-2")).count(), 1);
        assert!(lines.iter().any(|l| l.contains(status)));
        let shot = app.live_shot(uuid_n(31)).unwrap();
        assert_eq!(app.live_page(&shot, false).0.page_box(), Some((0, 1, cursor_y as usize + 1)));
    }
}

/// A long queued ask (T-1189, the author's pick: "up to 3 lines"): three
/// rows of words at the field's column, the cut marker past them, and the
/// conversation over the box gives the rows up.
#[test]
fn a_long_queued_ask_shows_three_rows_and_the_cut() {
    let (mut app, path) = app_live("tlive-queued-long", false);
    let words = "commit it, then rebase onto main and run cargo ut and the hook e2e; \
                 if any of them fails, say which and stop there, and do not push anything \
                 until I have read the failure and said what to do next with the branch";
    app.pending = vec![queued_words(3, &["T-3"], &format!("{words} {words}"))];
    let one = {
        let (mut a, short) = app_live("tlive-queued-short", false);
        a.pending = vec![queued_words(3, &["T-3"], "commit it")];
        let lines = render(&a, 120, 30);
        let _ = std::fs::remove_dir_all(short.parent().expect("dir"));
        lines
    };
    let lines = render(&app, 120, 30);
    let y = lines.iter().position(|l| l.starts_with(" ❯  commit it, then")).expect("the words");
    for r in 1..3 {
        assert!(lines[y + r].starts_with("    ") && lines[y + r].len() > 40, "row {r}: {lines:#?}");
    }
    let zone: String = lines[y + 2].chars().take(84).collect();
    assert!(zone.trim_end().ends_with('~'), "cut: {zone:?}");
    assert!(lines[y + 3].starts_with(" -- queued ∙ after its turn"), "{lines:#?}");
    let short_y = one.iter().position(|l| l.starts_with(" ❯  commit it")).expect("one row");
    assert_eq!(short_y, y + 2, "two rows more than one row of words: {lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A draft kept by `^]` (T-1262, the author: "don't show expanded input if
/// user didn't focus the input in ticket page, indicate there's a draft
/// there while collapsed instead"): the closed box stays its rule, in the
/// live window and on the seat's box, and the rule's key says `edit draft`.
/// The words show only once Shift+Enter opens the field on them.
#[test]
fn a_kept_draft_is_named_on_the_closed_rule() {
    let draft =
        |text: &str| crate::app::PageDraft { review: None, text: text.into(), images: Vec::new() };
    let (mut app, path) = app_live("tlive-draft", false);
    app.rich_keys = true;
    let plain = render(&app, 120, 30);
    app.page_drafts.insert(ulid_n(3), draft("look at the diff first"));
    let lines = render(&app, 120, 30);
    assert!(!lines.iter().any(|l| l.contains("look at the diff")), "collapsed: {lines:#?}");
    let y = lines
        .iter()
        .position(|l| l.starts_with(" -- shift+enter  edit draft "))
        .unwrap_or_else(|| panic!("the rule says so: {lines:#?}"));
    assert!(plain[y].starts_with(" -- shift+enter "), "the same row: {plain:#?}");
    assert!(lines[29].contains("shift+enter edit draft"), "and the footer: {lines:#?}");
    for (r, (a, b)) in plain.iter().zip(&lines).enumerate().take(29) {
        if r != y {
            let zone = |l: &String| l.chars().take(84).collect::<String>();
            assert_eq!(zone(a), zone(b), "row {r} moved");
        }
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));

    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let plain = render(&app, 120, 30);
    app.page_drafts.insert(ulid_n(1), draft("write the tests first"));
    let lines = render(&app, 120, 30);
    let rule = box_rule(&plain).expect("the seat's box");
    assert!(lines[rule].contains("shift+enter  edit draft"), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("write the tests")), "{lines:#?}");
    // The open field's footer offers the key that kept it.
    ask_field_on(&mut app, ulid_n(1), "write the tests first", false, false);
    let open = render(&app, 120, 30);
    assert!(open[29].contains("^] keep draft"), "{:?}", open[29]);
}

/// What does not go in the box (T-1189): a held ask — the crown's words,
/// sent only by a person — keeps the page's row, and the box its rule.
#[test]
fn a_held_ask_keeps_its_row_and_the_box_its_rule() {
    let (mut app, path) = app_live("tlive-queued-held", false);
    app.pending = vec![mesimon_core::command::Pending {
        by: Some("T-9".into()),
        ..queued_words(3, &["T-3"], "commit it and push the branch")
    }];
    let lines = render(&app, 120, 30);
    assert!(lines.iter().any(|l| l.contains("T-9 asks ∙ you send")), "the row: {lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("commit it and push")), "not in the box: {lines:#?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The seat's closed box (T-1189): a queued start shows its words on the
/// box's middle row, where the field types them, and when it goes on the
/// row under, in the box's three rows.
#[test]
fn golden_ticket_seat_queued_120() {
    let mut app = app_graphite(fixture(false));
    app.rich_keys = true;
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let plain = render(&app, 120, 30);
    app.pending = vec![mesimon_core::command::Pending {
        action: mesimon_core::command::PendingAction::Start,
        ..queued_words(1, &["T-3"], "write the tests first")
    }];
    let lines = render(&app, 120, 30);
    let rule = box_rule(&plain).expect("the seat's box");
    assert!(lines[rule].contains("shift+enter"), "the rule stays: {lines:#?}");
    assert!(lines[rule + 1].starts_with("   › write the tests first"), "{lines:#?}");
    assert!(lines[rule + 2].starts_with("   -- starts ∙ after T-3"), "{lines:#?}");
    assert_eq!(lines.iter().filter(|l| l.contains("starts ∙")).count(), 1, "{lines:#?}");
    golden("ticket_seat_queued_120x30", &lines);
    // Opened on the words: typed on the same row.
    ask_field_on(&mut app, ulid_n(1), "write the tests first", true, false);
    let open = render(&app, 120, 30);
    let at = open.iter().position(|l| l.contains("write the tests first")).expect("typed");
    assert_eq!(at, rule + 1, "{open:#?}");
    let col = |l: &str| l.find("write").map(|b| l[..b].chars().count());
    assert_eq!(col(&open[at]), col(&lines[rule + 1]), "same column: {open:#?}");
}

/// T-1515: user-authored global and board `CROWN.md` appear at the very top of
/// `NOTES` on the crowned ticket page in `CrownInk`, preview with their path
/// subtitle, open in `Scope::Editor` on `Enter`/`n` (`^s` saves, double-`^s` on
/// blank deletes), walk in `Scope::Reader` without shifting regular note counts,
/// and disappear cleanly on uncrown.
#[test]
fn crowned_ticket_notes_show_crown_docs_in_crown_tint_and_edit_cleanly() {
    use mesimon_core::command::{CrownDocMeta, CrownScope};
    use ratatui::style::Modifier;

    let mut b = fixture_tagged();
    b.crown = Some(ulid_n(3));
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "Initial brief", "local"));
        t.notes.push(note_meta(91, "Follow-up", "local"));
    }
    let docs = vec![
        CrownDocMeta { scope: CrownScope::Global, rev: 1, modified_ms: Some(1_000_000) },
        CrownDocMeta { scope: CrownScope::Board, rev: 1, modified_ms: Some(1_000_000) },
    ];
    let (mut app, sent) =
        App::for_test_with(b.clone(), Theme::new(Flavor::Graphite, Profile::TrueColor), |fake| {
            fake.crown_docs = docs.clone();
            fake.crown_doc_bodies
                .insert(CrownScope::Global, "# Global\nPrefer small diffs.".into());
            fake.crown_doc_bodies.insert(CrownScope::Board, "# Board\nRun cargo ut.".into());
            fake.notes.insert(ulid_n(90), "Initial brief\n\nBody text.".into());
            fake.notes.insert(ulid_n(91), "Follow-up\n\nSecond note.".into());
        });
    app.rich_keys = true;

    // Uncrowned ticket on the same board never shows CROWN.md rows.
    app.open_page(ulid_n(1));
    let uncrowned_lines = render(&app, 120, 30);
    assert!(
        !uncrowned_lines.iter().any(|l| l.contains("CROWN.md")),
        "uncrowned ticket must not list CROWN.md: {uncrowned_lines:#?}"
    );

    // Crowned ticket lists global then board CROWN.md above description, while
    // NOTES count stays 2 (regular notes only).
    app.open_page(ulid_n(3));
    let rail = app.rail_rows(ulid_n(3));
    let global_idx = rail
        .iter()
        .position(
            |r| matches!(r, crate::app::RailRow::CrownDoc(c) if c.scope == CrownScope::Global),
        )
        .expect("global CROWN.md on rail");
    let board_idx = rail
        .iter()
        .position(|r| matches!(r, crate::app::RailRow::CrownDoc(c) if c.scope == CrownScope::Board))
        .expect("board CROWN.md on rail");
    let desc_idx = rail
        .iter()
        .position(|r| matches!(r, crate::app::RailRow::Note(n) if n.id == ulid_n(90)))
        .expect("description after CROWN.md");
    assert_eq!(board_idx, global_idx + 1);
    assert_eq!(desc_idx, board_idx + 1);

    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: global_idx };
    app.poll_notes();
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    let notes_hdr = lines.iter().position(|l| l.contains("NOTES")).expect("NOTES heading");
    assert!(
        lines[notes_hdr].trim_end().ends_with(" 2"),
        "NOTES header counts regular notes only: {:?}",
        lines[notes_hdr]
    );
    let g_row = lines.iter().position(|l| l.contains("♛ global CROWN.md")).expect("global row");
    let b_row = lines.iter().position(|l| l.contains("♛ board CROWN.md")).expect("board row");
    let d_row = lines.iter().position(|l| l.contains("≡ description")).expect("description row");
    assert!(g_row < b_row && b_row < d_row, "{lines:#?}");
    assert!(
        lines.iter().any(|l| l.contains("GLOBAL CROWN.MD ∙ ~/.local/state/mesimon/CROWN.md")),
        "preview heading + path: {lines:#?}"
    );
    assert!(lines.iter().any(|l| l.contains("Prefer small diffs.")), "{lines:#?}");
    assert!(lines.last().unwrap().contains("enter edit"), "footer offers edit: {:?}", lines.last());

    // CrownInk tint + L3 / SGR laws across flavors & profiles.
    let gx = lines[g_row].find('♛').map(|off| lines[g_row][..off].chars().count()).unwrap() as u16;
    assert_eq!(buf[(gx, g_row as u16)].fg, app.theme.pip(5), "CrownInk tint on TrueColor");
    let pairs = Flavor::ALL
        .map(|f| (f, Profile::TrueColor))
        .into_iter()
        .chain([(Flavor::Graphite, Profile::Ansi256), (Flavor::Graphite, Profile::Mono)]);
    for (flavor, profile) in pairs {
        let theme = Theme::new(flavor, profile);
        let attn = theme.attn;
        let (mut a, _) = App::for_test_with(b.clone(), theme, |fake| {
            fake.crown_docs = docs.clone();
            fake.crown_doc_bodies.insert(CrownScope::Global, "# Global".into());
            fake.crown_doc_bodies.insert(CrownScope::Board, "# Board".into());
        });
        a.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: global_idx };
        a.poll_notes();
        let c = cells(&a, 120, 30);
        for y in 0..30 {
            for x in 0..120 {
                let cell = &c[(x, y)];
                let banned = Modifier::ITALIC
                    | Modifier::SLOW_BLINK
                    | Modifier::RAPID_BLINK
                    | Modifier::CROSSED_OUT;
                assert!(
                    !cell.modifier.intersects(banned),
                    "banned SGR at ({x},{y}) on {flavor:?}/{profile:?}"
                );
                if profile == Profile::TrueColor {
                    assert_ne!(cell.fg, attn, "calm crowned page must not spend attn at ({x},{y})");
                }
            }
        }
    }

    // Crowned ticket with zero regular notes still renders NOTES 0 + CROWN.md rows.
    let mut empty_notes_board = fixture_tagged();
    empty_notes_board.crown = Some(ulid_n(1));
    let (mut empty_app, _) = App::for_test_with(
        empty_notes_board,
        Theme::new(Flavor::Graphite, Profile::TrueColor),
        |fake| {
            fake.crown_docs = vec![docs[0].clone()];
            fake.crown_doc_bodies.insert(CrownScope::Global, "Global only".into());
        },
    );
    empty_app.open_page(ulid_n(1));
    let empty_lines = render(&empty_app, 120, 30);
    let hdr = empty_lines
        .iter()
        .position(|l| l.contains("NOTES"))
        .expect("NOTES shown with 0 regular notes");
    assert!(empty_lines[hdr].trim_end().ends_with(" 0"), "{:?}", empty_lines[hdr]);
    assert!(empty_lines.iter().any(|l| l.contains("♛ global CROWN.md")), "{empty_lines:#?}");

    // Reader `{ }` (`NextNote`) walks across CROWN.md rows and regular notes while
    // keeping regular note numbering (`1/2`, `2/2` full-screen; `1 of 2` in dialog).
    app.open_crown_doc_editor(ulid_n(3), CrownScope::Global, true).unwrap();
    let r0 = render(&app, 120, 30);
    assert!(r0.iter().any(|l| l.contains("GLOBAL CROWN.MD")), "{r0:#?}");
    assert!(
        !r0.iter().any(|l| l.contains("/4") || l.contains("/2")),
        "no X/Y on CrownDoc: {r0:#?}"
    );
    app.handle_key(KeyCode::Char('}'), KeyModifiers::NONE).unwrap();
    let r1 = render(&app, 120, 30);
    assert!(r1.iter().any(|l| l.contains("BOARD CROWN.MD")), "{r1:#?}");
    app.handle_key(KeyCode::Char('}'), KeyModifiers::NONE).unwrap();
    let r2 = render(&app, 120, 30);
    assert!(r2.iter().any(|l| l.contains("DESCRIPTION 1/2")), "{r2:#?}");
    app.handle_key(KeyCode::Char('}'), KeyModifiers::NONE).unwrap();
    let r3 = render(&app, 120, 30);
    assert!(r3.iter().any(|l| l.contains("NOTE 2/2")), "{r3:#?}");
    app.handle_key(KeyCode::Char('}'), KeyModifiers::NONE).unwrap();
    let r4 = render(&app, 120, 30);
    assert!(
        r4.iter().any(|l| l.contains("GLOBAL CROWN.MD")),
        "wraps back to global CROWN.md: {r4:#?}"
    );
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();

    // Enter on `♛ board CROWN.md` opens Scope::Editor; `^s` saves; blank + double-`^s` deletes.
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: board_idx };
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let ed_lines = render(&app, 120, 30);
    assert!(ed_lines.iter().any(|l| l.contains(".mesimon/CROWN.md")), "{ed_lines:#?}");
    assert!(
        !ed_lines.last().unwrap().contains("^S"),
        "no save+ask on CrownDoc: {:?}",
        ed_lines.last()
    );
    app.handle_key(KeyCode::Char('!'), KeyModifiers::NONE).unwrap();
    app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.status, "saved");
    assert!(sent.borrow().iter().any(|c| c.contains("WriteCrownDoc") && c.contains("Board")));

    // Reopen, clear body, double-`^s` deletes board CROWN.md.
    app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE).unwrap();
    if let Mode::Editor(ed) = &mut app.mode {
        ed.body = crate::text::TextArea::new(mesimon_core::board::NOTE_MAX_BYTES);
    }
    app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.status, "empty ∙ ^s again deletes board CROWN.md");
    assert!(matches!(app.mode, Mode::Editor(_)));
    app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.status, "board CROWN.md deleted");
    assert_eq!(app.ticket_crown_docs(ulid_n(3)).len(), 1);

    // Uncrowning hides remaining CROWN.md rows cleanly.
    app.status.clear();
    app.board_mut().crown = None;
    let after_uncrown = render(&app, 120, 30);
    assert!(!after_uncrown.iter().any(|l| l.contains("CROWN.md")), "{after_uncrown:#?}");

    // Review guards: >32 KiB refuses in-app overwrite, stale `expected_rev` refuses
    // save without closing, and uncrowning while open refuses saving / closes cleanly.
    let mut guard_board = b.clone();
    guard_board.crown = Some(ulid_n(3));
    let (mut g_app, _) =
        App::for_test_with(guard_board, Theme::new(Flavor::Graphite, Profile::TrueColor), |fake| {
            fake.crown_docs = docs.clone();
            fake.crown_doc_bodies
                .insert(CrownScope::Global, "x".repeat(mesimon_core::board::NOTE_MAX_BYTES + 64));
            fake.crown_doc_bodies.insert(CrownScope::Board, "Initial board doc".into());
        });
    g_app.open_page(ulid_n(3));
    g_app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: global_idx };
    g_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(g_app.mode, Mode::Normal, ">32 KiB CROWN.md must not open for truncating overwrite");
    assert!(g_app.status.contains("exceeds 32 KiB"), "{:?}", g_app.status);

    // Stale revision conflict keeps editor open with conflict message.
    g_app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: board_idx };
    g_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    if let Mode::Editor(ed) = &mut g_app.mode {
        ed.opened_rev = Some(999);
    }
    g_app.handle_key(KeyCode::Char('!'), KeyModifiers::NONE).unwrap();
    g_app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert!(matches!(g_app.mode, Mode::Editor(_)), "stale save keeps editor open");
    assert!(g_app.status.contains("changed on disk"), "{:?}", g_app.status);

    // Uncrowning while the CROWN.md editor is open refuses saving and closes cleanly.
    g_app.board_mut().crown = None;
    g_app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(g_app.mode, Mode::Normal);
    assert!(g_app.status.contains("no longer crowned"), "{:?}", g_app.status);
}

/// T-1554: crowning a ticket when neither global nor board `CROWN.md` exists
/// crowns immediately and opens the 2-step `♛ CROWN` / `♛ CROWN PLAYBOOK`
/// flow: Step 1 fits `60×20` with zero scroll, Step 2 wraps losslessly with
/// top/bottom `code_bg` breathing rows and explicit scroll indicators, `Edit →
/// Esc` returns to Step 2 preserving scope, `Don't ask again` clears board
/// overrides and surfaces real save failures, external active edits trigger a
/// fresh `ReadCrownDoc` instead of showing the starter, Settings `Playbook`
/// stays ticket-independent, and guided-tour practice boards hide both rows.
#[test]
fn crowning_without_crown_md_offers_starter_and_respects_scopes_and_decline() {
    use mesimon_core::command::{CrownDocMeta, CrownScope};
    use mesimon_core::crowndoc::{BOARD_STUB_TEXT, STARTER_TEXT};
    use mesimon_core::prefs::PrefKey;
    use ratatui::style::Modifier;

    let b = fixture_tagged();
    let (mut app, _sent) =
        App::for_test_with(b.clone(), Theme::new(Flavor::Graphite, Profile::TrueColor), |_| {});
    app.rich_keys = true;
    app.open_page(ulid_n(3));

    // `^o` crowns immediately and opens Step 1 (`♛ CROWN`) on row 0 (`Global`).
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.board.crown, Some(ulid_n(3)), "ticket is crowned immediately on ^o");
    assert_eq!(app.mode, Mode::CrownOffer { idx: 0, scope: CrownScope::Global });

    // Step 1 goldens: `120×30` and `60×20` (zero scroll and zero `~` clip on `60×20`).
    let step1_wide = render(&app, 120, 30);
    assert!(step1_wide.iter().any(|l| l.contains("♛ CROWN ")), "{step1_wide:#?}");
    assert!(
        step1_wide
            .iter()
            .any(|l| l.contains("Add default CROWN.md (recommended)") && l.contains("all boards")),
        "{step1_wide:#?}"
    );
    assert!(
        step1_wide.iter().any(|l| l.contains("~/.local/state/mesimon/CROWN.md ∙ b this board")),
        "{step1_wide:#?}"
    );
    assert!(
        step1_wide.iter().any(|l| l.contains("↑↓ choose ∙ enter select ∙ esc skip")),
        "{step1_wide:#?}"
    );
    assert!(
        !step1_wide.iter().any(|l| l.to_lowercase().contains("vanilla")),
        "dropped 'vanilla crown' copy: {step1_wide:#?}"
    );
    golden("crown_offer_120x30", &step1_wide);

    let step1_narrow = render(&app, 60, 20);
    for row_label in [
        "Add default CROWN.md (recommended)",
        "View or edit playbook…",
        "Skip for now",
        "Don't ask again",
        "~/.local/state/mesimon/CROWN.md ∙ b this board",
    ] {
        assert!(
            step1_narrow.iter().any(|l| l.contains(row_label)),
            "Step 1 fits 60x20 with zero scroll and zero hint clip ({row_label}): {step1_narrow:#?}"
        );
    }
    golden("crown_offer_60x20", &step1_narrow);

    // `b` in Step 1 toggles scope between Global (`all boards`) and Board (`this board`).
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE).unwrap();
    assert_eq!(app.mode, Mode::CrownOffer { idx: 0, scope: CrownScope::Board });
    let step1_board = render(&app, 120, 30);
    assert!(
        step1_board.iter().any(|l| l.contains(".mesimon/CROWN.md ∙ b all boards")),
        "{step1_board:#?}"
    );
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE).unwrap();
    assert_eq!(app.mode, Mode::CrownOffer { idx: 0, scope: CrownScope::Global });

    // Contextual footer updates across rows 2, 3, and 4 — and all 4 fit `60×20`
    // (`inner_w = 54`) with zero `~` truncation.
    app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    let row1_narrow = render(&app, 60, 20);
    assert!(
        row1_narrow
            .iter()
            .any(|l| l.contains("Read the starter playbook or edit it before saving")),
        "{row1_narrow:#?}"
    );
    app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    let row2_narrow = render(&app, 60, 20);
    assert!(
        row2_narrow
            .iter()
            .any(|l| l.contains("Without a playbook, crown only gets basic board rules")),
        "{row2_narrow:#?}"
    );
    app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    let row3_narrow = render(&app, 60, 20);
    assert!(
        row3_narrow
            .iter()
            .any(|l| l.contains("Won't offer again ∙ Settings › Crown adds one anytime")),
        "{row3_narrow:#?}"
    );

    // Navigate back to Row 2 (`View or edit playbook…`) and press `Enter` -> Step 2 (`♛ CROWN PLAYBOOK`).
    app.handle_key(KeyCode::Up, KeyModifiers::NONE).unwrap();
    app.handle_key(KeyCode::Up, KeyModifiers::NONE).unwrap();
    assert_eq!(app.mode, Mode::CrownOffer { idx: 1, scope: CrownScope::Global });
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(
        app.mode,
        Mode::CrownPlaybook { scope: CrownScope::Global, scroll: 0, from_settings: false }
    );

    // Step 2 `120×30` golden: top & bottom `code_bg` breathing rows, explicit scroll
    // indicator for the remaining 4 lines, and scrolling reveals every verbatim line.
    let step2_wide = render(&app, 120, 30);
    assert!(step2_wide.iter().any(|l| l.contains("♛ CROWN PLAYBOOK")), "{step2_wide:#?}");
    assert!(
        step2_wide
            .iter()
            .any(|l| l.contains("Saves to ~/.local/state/mesimon/CROWN.md ∙ all boards")),
        "{step2_wide:#?}"
    );
    assert!(
        step2_wide.iter().any(|l| l.contains("enter save ∙ e edit ∙ b board ∙ esc back")),
        "{step2_wide:#?}"
    );
    golden("crown_playbook_120x30", &step2_wide);
    let mut wide_scrolled = step2_wide.join("\n");
    for _ in 0..8 {
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE).unwrap();
        wide_scrolled.push('\n');
        wide_scrolled.push_str(&render(&app, 120, 30).join("\n"));
    }
    for starter_line in STARTER_TEXT.lines().filter(|l| !l.is_empty()) {
        assert!(
            wide_scrolled.contains(starter_line),
            "starter line missing from 120x30 preview ({starter_line:?}): {wide_scrolled}"
        );
    }
    app.mode = Mode::CrownPlaybook { scope: CrownScope::Global, scroll: 0, from_settings: false };

    // Step 2 `60×20` golden: wraps losslessly (zero `~` truncation on playbook lines!),
    // shows `↓ N more lines ∙ jk scroll`, and scrolling reveals every word of `STARTER_TEXT`.
    let step2_narrow = render(&app, 60, 20);
    assert!(
        step2_narrow.iter().any(|l| l.contains("more lines ∙ jk scroll")),
        "explicit scroll indicator on 60x20: {step2_narrow:#?}"
    );
    golden("crown_playbook_60x20", &step2_narrow);

    let mut seen_scrolled = step2_narrow.join("\n");
    for _ in 0..34 {
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE).unwrap();
        let frame = render(&app, 60, 20);
        // No playbook line inside the `code_bg` box may end with `~` clipping.
        for row in &frame {
            if row.contains("**") || row.contains("raise_hand") || row.contains("list_board") {
                assert!(!row.contains('~'), "playbook row horizontally clipped: {row:?}");
            }
        }
        seen_scrolled.push('\n');
        seen_scrolled.push_str(&frame.join("\n"));
    }
    assert!(
        seen_scrolled.contains("lines above ∙ jk scroll"),
        "bottom scroll indicator shown: {seen_scrolled}"
    );
    for word in STARTER_TEXT.split_whitespace() {
        assert!(
            seen_scrolled.contains(word),
            "word {word:?} unreachable when scrolling 60x20 wrapped preview"
        );
    }

    // Over-width wrapping preserves literal multiple spaces (`"release  candidate"`)
    // inside both fenced code blocks and prose bullets.
    let spaced_doc = "```sh\necho release  candidate --verify-tag-format-with-long-flag-to-force-wrap\n```\n\n- Check `release  candidate` notes before closing a long ticket card on narrow viewports.";
    let wrapped_spaced = super::crown_offer::wrap_playbook_lines(spaced_doc, 40);
    let joined_spaced = wrapped_spaced.join("\n");
    assert_eq!(
        joined_spaced.matches("release  candidate").count(),
        2,
        "wrap_playbook_lines must preserve literal multi-space runs: {wrapped_spaced:#?}"
    );

    // L3 + SGR + ASCII-tier sweep across both Step 1 and Step 2.
    let pairs = Flavor::ALL
        .map(|f| (f, Profile::TrueColor))
        .into_iter()
        .chain([(Flavor::Graphite, Profile::Ansi256), (Flavor::Graphite, Profile::Mono)]);
    for (flavor, profile) in pairs {
        for step2 in [false, true] {
            let theme = Theme::new(flavor, profile);
            let attn = theme.attn;
            let pip5 = theme.pip(5);
            let (mut a, _) = App::for_test_with(b.clone(), theme, |_| {});
            a.mode = if step2 {
                Mode::CrownPlaybook { scope: CrownScope::Global, scroll: 0, from_settings: false }
            } else {
                Mode::CrownOffer { idx: 0, scope: CrownScope::Global }
            };
            let c = cells(&a, 120, 30);
            let mut saw_crown = false;
            for y in 0..30 {
                for x in 0..120 {
                    let cell = &c[(x, y)];
                    let banned = Modifier::DIM
                        | Modifier::ITALIC
                        | Modifier::SLOW_BLINK
                        | Modifier::RAPID_BLINK
                        | Modifier::CROSSED_OUT;
                    assert!(
                        !cell.modifier.intersects(banned),
                        "banned SGR at ({x},{y}) on {flavor:?}/{profile:?}"
                    );
                    if profile == Profile::TrueColor {
                        assert_ne!(cell.fg, attn, "calm dialog must never spend attn at ({x},{y})");
                        if cell.symbol() == "♛" {
                            assert_eq!(cell.fg, pip5, "♛ uses CrownInk on {flavor:?}");
                            saw_crown = true;
                        }
                    }
                }
            }
            if profile == Profile::TrueColor {
                assert!(saw_crown, "♛ rendered on TrueColor {flavor:?}");
            }
        }
    }

    // `Edit → Esc` navigation fix: toggle `b` to Board in Step 2, press `e` -> opens
    // `Scope::Editor`, then `Esc` (both clean and dirty-discard) returns to Step 2
    // preserving `CrownScope::Board`, and `Esc` in Step 2 returns to Step 1!
    let _ = render(&app, 120, 30);
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE).unwrap();
    assert_eq!(
        app.mode,
        Mode::CrownPlaybook { scope: CrownScope::Board, scroll: 0, from_settings: false }
    );
    app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::Editor(_)));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert_eq!(
        app.mode,
        Mode::CrownPlaybook { scope: CrownScope::Board, scroll: 0, from_settings: false },
        "clean Edit -> Esc returns to Step 2 preserving Board scope"
    );
    app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE).unwrap();
    app.handle_key(KeyCode::Char('!'), KeyModifiers::NONE).unwrap();
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::Editor(_)), "first Esc on dirty draft warns");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert_eq!(
        app.mode,
        Mode::CrownPlaybook { scope: CrownScope::Board, scroll: 0, from_settings: false },
        "discarded Edit -> Esc also returns to Step 2 preserving Board scope"
    );
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert_eq!(
        app.mode,
        Mode::CrownOffer { idx: 1, scope: CrownScope::Board },
        "Esc in Step 2 returns to Step 1 preserving Board scope"
    );

    // Row 3 (`Skip for now`) skips for this session with exact non-vanilla copy.
    app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    assert_eq!(app.mode, Mode::CrownOffer { idx: 2, scope: CrownScope::Board });
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.board.crown, Some(ulid_n(3)));
    assert_eq!(app.status, "T-3 wears the crown without a playbook ∙ Settings › Crown adds one");
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.mode, Mode::Normal, "session skip prevents repeat modal nag");

    // Step 1 Row 1 (`Add default CROWN.md (recommended)`) sends `Command::CreateCrownDoc`.
    let (mut accept_app, accept_sent) =
        App::for_test_with(b.clone(), Theme::new(Flavor::Graphite, Profile::TrueColor), |_| {});
    accept_app.open_page(ulid_n(3));
    accept_app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    accept_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(accept_app.mode, Mode::Normal);
    assert_eq!(
        accept_app.status,
        "T-3 wears the crown ∙ global CROWN.md saved ∙ edit on its ticket page"
    );
    assert_eq!(
        accept_app.crown_docs,
        // The fake reports the daemon's revision of the staged bytes (T-1557).
        vec![CrownDocMeta {
            scope: CrownScope::Global,
            rev: mesimon_core::crowndoc::written_rev(STARTER_TEXT),
            modified_ms: Some(1_000_000)
        }]
    );
    assert!(
        accept_sent.borrow().iter().any(|c| c.contains("CreateCrownDoc") && c.contains("Global")),
        "{:?}",
        accept_sent.borrow()
    );

    // Blocker 3: `Settings › Crown › Playbook` editor is ticket-independent (`ticket: None`),
    // so uncrowning the crowned ticket does NOT close or discard a dirty Settings draft.
    let playbook_row = accept_app.settings_row(mesimon_core::keymap::Verb::CrownPlaybook);
    accept_app.mode = Mode::Settings { idx: playbook_row };
    accept_app.settings_section = mesimon_core::keymap::SettingsSection::Crown;
    accept_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(
        accept_app.mode,
        Mode::CrownPlaybook { scope: CrownScope::Global, scroll: 0, from_settings: true }
    );
    let active_lines = render(&accept_app, 120, 30);
    assert!(
        active_lines.iter().any(|l| l.contains("e edit ∙ b board ∙ esc back"))
            && !active_lines.iter().any(|l| l.contains("enter save")),
        "existing active file hides `enter save`: {active_lines:#?}"
    );
    // Toggle `b` to missing Board -> shows `BOARD_STUB_TEXT` (not duplicating global starter).
    accept_app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE).unwrap();
    let stub_lines = render(&accept_app, 120, 30);
    assert!(
        stub_lines.iter().any(|l| l.contains(BOARD_STUB_TEXT.lines().next().unwrap())),
        "{stub_lines:#?}"
    );
    accept_app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE).unwrap();
    accept_app.handle_key(KeyCode::Char('!'), KeyModifiers::NONE).unwrap();
    // Simulate external uncrown arriving on snapshot while Settings editor is open & dirty.
    accept_app.client.request(mesimon_core::command::Command::Uncrown).unwrap();
    accept_app.refresh_soon().unwrap();
    assert_eq!(accept_app.board.crown, None);
    assert!(
        matches!(accept_app.mode, Mode::Editor(_)),
        "uncrowning ticket must not close Settings Playbook editor"
    );
    accept_app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(accept_app.mode, Mode::Settings { idx: playbook_row });
    assert_eq!(accept_app.status, "board CROWN.md saved");

    // Blocker 4: external revision bump while Step 2 is open shows loading state (never
    // `STARTER_TEXT`) until `poll_notes()` fetches the updated `ReadCrownDoc`.
    let (mut stale_app, _) =
        App::for_test_with(b.clone(), Theme::new(Flavor::Graphite, Profile::TrueColor), |fake| {
            fake.crown_docs =
                vec![CrownDocMeta { scope: CrownScope::Global, rev: 1, modified_ms: Some(1_000) }];
            fake.crown_doc_bodies.insert(CrownScope::Global, "# Old v1".into());
        });
    stale_app.settings_section = mesimon_core::keymap::SettingsSection::Crown;
    stale_app.mode = Mode::Settings { idx: playbook_row };
    stale_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(render(&stale_app, 120, 30).iter().any(|l| l.contains("# Old v1")));
    stale_app
        .client
        .request(mesimon_core::command::Command::WriteCrownDoc {
            scope: CrownScope::Global,
            text: "# Updated v2\nFresh rule.".into(),
            expected_rev: Some(1),
            ticket: None,
        })
        .unwrap();
    stale_app.crown_docs =
        vec![CrownDocMeta { scope: CrownScope::Global, rev: 2, modified_ms: Some(2_000) }];
    let loading_lines = render(&stale_app, 120, 30);
    assert!(
        loading_lines.iter().any(|l| l.contains("loading CROWN.md")),
        "stale cached rev renders loading state: {loading_lines:#?}"
    );
    assert!(
        !loading_lines.iter().any(|l| l.contains("Own the outcome")),
        "stale active file must never render built-in starter: {loading_lines:#?}"
    );
    assert!(stale_app.poll_notes(), "poll_notes fetches updated active CROWN.md on Board screen");
    let refreshed_lines = render(&stale_app, 120, 30);
    assert!(refreshed_lines.iter().any(|l| l.contains("Fresh rule.")), "{refreshed_lines:#?}");

    // Round 2 cleanup: pre-existing empty regular `CROWN.md` on disk is never
    // overwritten by `CreateCrownDoc`, while `Playbook` reads and edits it via
    // `WriteCrownDoc` with its real `rev` (and refuses oversize >32 KiB empty files).
    let (mut empty_app, empty_sent) =
        App::for_test_with(b.clone(), Theme::new(Flavor::Graphite, Profile::TrueColor), |fake| {
            fake.crown_doc_bodies.insert(CrownScope::Global, "   \n".into());
            fake.crown_doc_bodies
                .insert(CrownScope::Board, " ".repeat(mesimon_core::board::NOTE_MAX_BYTES + 64));
        });
    empty_app.settings_section = mesimon_core::keymap::SettingsSection::Crown;
    empty_app.mode = Mode::Settings { idx: playbook_row };
    empty_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let empty_preview = render(&empty_app, 120, 30);
    assert!(
        empty_preview.iter().any(|l| l.contains("(empty CROWN.md"))
            && !empty_preview.iter().any(|l| l.contains("enter save")),
        "empty regular CROWN.md shows empty state and `e edit`: {empty_preview:#?}"
    );
    // Toggle `b` to >32 KiB whitespace Board file -> protected with clear message.
    empty_app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE).unwrap();
    assert!(
        render(&empty_app, 120, 30).iter().any(|l| l.contains("exceeds 32 KiB")),
        "oversize whitespace file is protected"
    );
    empty_app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE).unwrap();
    assert!(
        matches!(empty_app.mode, Mode::CrownPlaybook { scope: CrownScope::Board, .. }),
        "oversize whitespace file must not open in truncating editor"
    );
    // Toggle `b` back to empty Global file -> `e` seeds starter with real `rev`,
    // and pressing `^s` WITHOUT editing saves via `WriteCrownDoc` + real `rev`.
    empty_app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE).unwrap();
    empty_app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE).unwrap();
    assert!(matches!(empty_app.mode, Mode::Editor(_)));
    empty_app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(empty_app.mode, Mode::Settings { idx: playbook_row });
    assert_eq!(empty_app.status, "global CROWN.md saved");
    assert!(
        empty_sent
            .borrow()
            .iter()
            .any(|c| c.contains("WriteCrownDoc") && c.contains("expected_rev: Some(")),
        "untouched starter on empty regular file saves via WriteCrownDoc with real rev: {:?}",
        empty_sent.borrow()
    );

    // Absent scope -> open Step 2 -> `e` -> `^s` WITHOUT editing creates the file
    // (both Global starter and Board stub).
    let (mut untouched_app, untouched_sent) =
        App::for_test_with(b.clone(), Theme::new(Flavor::Graphite, Profile::TrueColor), |_| {});
    untouched_app.open_page(ulid_n(3));
    untouched_app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    untouched_app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    untouched_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(
        untouched_app.mode,
        Mode::CrownPlaybook { scope: CrownScope::Global, scroll: 0, from_settings: false }
    );
    untouched_app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE).unwrap();
    assert!(matches!(untouched_app.mode, Mode::Editor(_)));
    untouched_app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(untouched_app.mode, Mode::Normal);
    assert_eq!(
        untouched_app.status,
        "T-3 wears the crown ∙ global CROWN.md saved ∙ edit on its ticket page"
    );
    assert!(
        untouched_sent
            .borrow()
            .iter()
            .any(|c| c.contains("CreateCrownDoc") && c.contains("Global")),
        "untouched Global starter must create file on ^s: {:?}",
        untouched_sent.borrow()
    );
    // Now open Settings › Crown › Playbook -> toggle `b` to absent Board -> `e` -> `^s` untouched -> creates Board stub.
    untouched_app.settings_section = mesimon_core::keymap::SettingsSection::Crown;
    untouched_app.mode = Mode::Settings { idx: playbook_row };
    untouched_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    untouched_app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE).unwrap();
    assert_eq!(
        untouched_app.mode,
        Mode::CrownPlaybook { scope: CrownScope::Board, scroll: 0, from_settings: true }
    );
    untouched_app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE).unwrap();
    assert!(matches!(untouched_app.mode, Mode::Editor(_)));
    untouched_app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(untouched_app.mode, Mode::Settings { idx: playbook_row });
    assert_eq!(untouched_app.status, "board CROWN.md saved");
    assert!(
        untouched_sent.borrow().iter().any(|c| c.contains("CreateCrownDoc")
            && c.contains("Board")
            && c.contains("Workflow & conventions")),
        "untouched Board stub must create file on ^s: {:?}",
        untouched_sent.borrow()
    );

    // Blocker 6: Row 4 (`Don't ask again`) clears any board-level `crown_offer = true`
    // override, persists both files when writable, and surfaces real save failures.
    let tmp = std::env::temp_dir().join(format!("msmn-never-offer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let machine_file = tmp.join("prefs.json");
    let board_file = tmp.join("board-prefs.json");
    let (mut never_app, _) =
        App::for_test_with(b.clone(), Theme::new(Flavor::Graphite, Profile::TrueColor), |_| {});
    never_app.prefs_path = Some(machine_file.clone());
    never_app.board_prefs_path = Some(board_file.clone());
    never_app.board_prefs.set_bool(PrefKey::CrownOffer, true);
    crate::prefs::save_board(&board_file, &never_app.board_prefs).unwrap();
    never_app.resolve_prefs();
    assert!(never_app.prefs.crown_offer);
    never_app.open_page(ulid_n(3));
    never_app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    for _ in 0..3 {
        never_app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    }
    assert_eq!(never_app.mode, Mode::CrownOffer { idx: 3, scope: CrownScope::Global });
    never_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(never_app.mode, Mode::Normal);
    assert!(!never_app.prefs.crown_offer, "effective crown_offer is false");
    assert!(!never_app.board_prefs.is_set(PrefKey::CrownOffer), "board override cleared");
    assert_eq!(
        never_app.status,
        "T-3 wears the crown without a playbook ∙ starter offer off ∙ saved"
    );
    let reloaded_m = crate::prefs::load(&machine_file).prefs;
    let reloaded_b = crate::prefs::load_board(&board_file).prefs;
    assert!(!reloaded_m.overlay(&reloaded_b).crown_offer, "stays off across restart");

    let (mut barred_app, _) =
        App::for_test_with(b, Theme::new(Flavor::Graphite, Profile::TrueColor), |_| {});
    barred_app.prefs_path = Some(machine_file);
    barred_app.prefs_write_barred = true;
    barred_app.open_page(ulid_n(3));
    barred_app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    for _ in 0..3 {
        barred_app.handle_key(KeyCode::Down, KeyModifiers::NONE).unwrap();
    }
    barred_app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(
        barred_app.status.contains("newer mesimon") && !barred_app.status.ends_with("∙ saved"),
        "save failure must not claim saved: {:?}",
        barred_app.status
    );
    let _ = std::fs::remove_dir_all(&tmp);

    // Blocker 8: Guided-tour practice board hides `Playbook` and `Starter offer`.
    let practice_ctx = mesimon_core::keymap::Ctx {
        practice: true,
        settings_section: mesimon_core::keymap::SettingsSection::Crown,
        ..Default::default()
    };
    let practice_verbs: Vec<_> =
        mesimon_core::keymap::settings_items(&practice_ctx).into_iter().map(|m| m.verb).collect();
    assert!(!practice_verbs.contains(&mesimon_core::keymap::Verb::CrownPlaybook));
    assert!(!practice_verbs.contains(&mesimon_core::keymap::Verb::CrownOfferPref));
}

// ---- ghost CROWN.md rows on the crowned ticket's page (T-1557) ---------

/// A crowned `ulid_n(1)` and a fake daemon holding `docs` (scope, body).
fn crown_ghost_app(
    docs: &[(mesimon_core::command::CrownScope, &str)],
    unlisted: &[(mesimon_core::command::CrownScope, &str)],
    theme: Theme,
) -> (App, std::rc::Rc<std::cell::RefCell<Vec<String>>>) {
    use mesimon_core::command::CrownDocMeta;
    let mut b = fixture_tagged();
    b.crown = Some(ulid_n(1));
    let docs: Vec<_> = docs.iter().map(|(s, t)| (*s, t.to_string())).collect();
    let unlisted: Vec<_> = unlisted.iter().map(|(s, t)| (*s, t.to_string())).collect();
    let (mut app, sent) = App::for_test_with(b, theme, move |fake| {
        for (scope, text) in docs {
            fake.crown_docs.push(CrownDocMeta { scope, rev: 1, modified_ms: Some(1_000_000) });
            fake.crown_doc_bodies.insert(scope, text);
        }
        for (scope, text) in unlisted {
            fake.crown_doc_bodies.insert(scope, text);
        }
    });
    app.rich_keys = true;
    app.open_page(ulid_n(1));
    (app, sent)
}

fn graphite() -> Theme {
    Theme::new(Flavor::Graphite, Profile::TrueColor)
}

/// The cursor onto the scope's `♛` row (ghost or file).
fn on_crown_row(app: &mut App, scope: mesimon_core::command::CrownScope) -> usize {
    let at = app
        .rail_rows(ulid_n(1))
        .iter()
        .position(|r| match r {
            crate::app::RailRow::CrownGhost(s) => *s == scope,
            crate::app::RailRow::CrownDoc(c) => c.scope == scope,
            _ => false,
        })
        .expect("a crown row for the scope");
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: at };
    at
}

fn count(sent: &std::rc::Rc<std::cell::RefCell<Vec<String>>>, what: &str) -> usize {
    sent.borrow().iter().filter(|c| c.starts_with(what)).count()
}

#[test]
fn crown_ghost_rows_stand_for_missing_files_only_where_a_write_is_offered() {
    use crate::app::RailRow;
    use mesimon_core::command::CrownScope;
    // Neither file: two ghosts, global first, before the notes.
    let (app, _) = crown_ghost_app(&[], &[], graphite());
    let kinds: Vec<_> = app
        .rail_rows(ulid_n(1))
        .into_iter()
        .filter_map(|r| match r {
            RailRow::CrownGhost(s) => Some((false, s)),
            RailRow::CrownDoc(c) => Some((true, c.scope)),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, vec![(false, CrownScope::Global), (false, CrownScope::Board)]);
    // Board only: the global ghost stays above the real board row.
    let (app, _) = crown_ghost_app(&[(CrownScope::Board, "# Board")], &[], graphite());
    let kinds: Vec<_> = app
        .rail_rows(ulid_n(1))
        .into_iter()
        .filter_map(|r| match r {
            RailRow::CrownGhost(s) => Some((false, s)),
            RailRow::CrownDoc(c) => Some((true, c.scope)),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, vec![(false, CrownScope::Global), (true, CrownScope::Board)]);
    // An uncrowned ticket on the same board: nothing.
    assert!(!app
        .rail_rows(ulid_n(2))
        .iter()
        .any(|r| matches!(r, RailRow::CrownGhost(_) | RailRow::CrownDoc(_))));
    // The practice board: no ghost.
    let (mut app, _) = crown_ghost_app(&[], &[], graphite());
    app.set_practice(true);
    assert!(!app.rail_rows(ulid_n(1)).iter().any(|r| matches!(r, RailRow::CrownGhost(_))));
    // A viewer: the real global row stays readable, the board ghost is not drawn.
    let (mut app, sent) =
        crown_ghost_app(&[(CrownScope::Global, "# Global\nShared rules.")], &[], graphite());
    app.team = crate::app::joined_team_fixture();
    if let Some(b) = app.team.board.as_mut() {
        b.role = "viewer".into();
    }
    let rows = app.rail_rows(ulid_n(1));
    assert!(rows
        .iter()
        .any(|r| matches!(r, RailRow::CrownDoc(c) if c.scope == CrownScope::Global)));
    assert!(!rows.iter().any(|r| matches!(r, RailRow::CrownGhost(_))));
    drop(rows);
    on_crown_row(&mut app, CrownScope::Global);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    match &app.mode {
        Mode::Editor(ed) => assert!(ed.reading, "a viewer reads CROWN.md"),
        other => panic!("viewer's enter should read: {other:?}"),
    }
    assert_eq!(count(&sent, "CreateCrownDoc"), 0);
}

#[test]
fn crown_ghost_enter_adds_the_shown_starter_only_when_the_disk_says_absent() {
    use mesimon_core::command::CrownScope;
    use mesimon_core::crowndoc::{BOARD_STUB_TEXT, STARTER_TEXT};
    // Wide: the first key reads the disk, then creates the starter as shown.
    let (mut app, sent) = crown_ghost_app(&[], &[], graphite());
    on_crown_row(&mut app, CrownScope::Global);
    let wide = render(&app, 120, 30);
    assert!(wide.iter().any(|l| l.contains("GLOBAL CROWN.MD")), "{wide:#?}");
    assert!(wide.iter().any(|l| l.contains("No global playbook yet.")), "{wide:#?}");
    assert!(wide.last().unwrap().contains("enter add starter"), "{:?}", wide.last());
    assert_eq!(
        mesimon_core::keymap::hint_for(
            mesimon_core::keymap::Scope::Ticket,
            mesimon_core::keymap::Verb::NoteEdit,
            &app.ctx()
        ),
        Some(("n", "edit first"))
    );
    let at = sent.borrow().len();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let after: Vec<String> = sent.borrow()[at..].to_vec();
    let read = after.iter().position(|c| c.starts_with("ReadCrownDoc")).expect("read first");
    let create = after.iter().position(|c| c.starts_with("CreateCrownDoc")).expect("created");
    assert!(read < create, "{after:#?}");
    assert!(after[create].contains("Global"), "{}", after[create]);
    assert!(after[create].contains(&format!("{:?}", STARTER_TEXT)), "{}", after[create]);
    assert_eq!(app.status, "global CROWN.md added");
    assert_eq!(app.mode, Mode::Normal);
    // The row turned real in place: the cursor is on the global file.
    app.refresh().unwrap();
    assert!(
        matches!(app.rail_row(), Some(crate::app::RailRow::CrownDoc(c)) if c.scope == CrownScope::Global)
    );

    // Global present, board ghost: the stub, not the starter again.
    let (mut app, sent) = crown_ghost_app(&[(CrownScope::Global, "# Global")], &[], graphite());
    on_crown_row(&mut app, CrownScope::Board);
    let wide = render(&app, 120, 30);
    assert!(wide.iter().any(|l| l.contains("BOARD STUB")), "{wide:#?}");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    let create = sent.borrow().iter().find(|c| c.starts_with("CreateCrownDoc")).cloned();
    let create = create.expect("board stub created");
    assert!(create.contains(&format!("{:?}", BOARD_STUB_TEXT)), "{create}");
    assert!(!create.contains("Own the outcome"), "{create}");

    // Created since the last snapshot: the read sees it, and nothing is written.
    let (mut app, sent) = crown_ghost_app(&[(CrownScope::Global, "# Mine")], &[], graphite());
    app.crown_docs.clear();
    on_crown_row(&mut app, CrownScope::Global);
    render(&app, 120, 30);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 0);
    assert_eq!(count(&sent, "WriteCrownDoc"), 0);
    assert_eq!(app.status, "global CROWN.md already exists ∙ enter edits it");
}

#[test]
fn crown_ghost_edits_first_where_no_preview_and_esc_writes_nothing() {
    use mesimon_core::command::CrownScope;
    use mesimon_core::crowndoc::STARTER_TEXT;
    for (w, h, key) in [(80, 24, KeyCode::Enter), (120, 30, KeyCode::Char('n'))] {
        let (mut app, sent) = crown_ghost_app(&[], &[], graphite());
        let at = on_crown_row(&mut app, CrownScope::Global);
        let frame = render(&app, w, h);
        if w < 107 {
            assert!(frame.last().unwrap().contains("enter edit starter"), "{:?}", frame.last());
        }
        app.handle_key(key, KeyModifiers::NONE).unwrap();
        match &app.mode {
            Mode::Editor(ed) => {
                assert!(matches!(
                    ed.purpose,
                    crate::app::EditorPurpose::CrownDoc {
                        ticket: Some(t),
                        scope: CrownScope::Global,
                        from_playbook: None
                    } if t == ulid_n(1)
                ));
                assert!(ed.seeded);
                assert_eq!(ed.opened_rev, None);
                assert_eq!(ed.body.as_str(), STARTER_TEXT);
            }
            other => panic!("{w}x{h}: seeded editor expected, got {other:?}"),
        }
        // Esc on the clean seed: back to the page, cursor kept, nothing written.
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
        assert_eq!(app.mode, Mode::Normal, "{w}x{h}");
        assert_eq!(app.screen, Screen::Ticket { ticket: ulid_n(1), rail_idx: at });
        assert_eq!(count(&sent, "CreateCrownDoc") + count(&sent, "WriteCrownDoc"), 0);
        // Again, and `^s` creates it.
        app.handle_key(key, KeyModifiers::NONE).unwrap();
        app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
        assert_eq!(count(&sent, "CreateCrownDoc"), 1, "{w}x{h}: {:#?}", sent.borrow());
        assert_eq!(app.mode, Mode::Normal);
    }
    // Uncrowned while the seeded editor is open: `^s` writes nothing.
    let (mut app, sent) = crown_ghost_app(&[], &[], graphite());
    on_crown_row(&mut app, CrownScope::Board);
    render(&app, 120, 30);
    app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::Editor(_)));
    app.board_mut().crown = None;
    app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.status, "ticket is no longer crowned");
    assert_eq!(count(&sent, "CreateCrownDoc") + count(&sent, "WriteCrownDoc"), 0);
}

#[test]
fn crown_ghost_acts_on_an_empty_or_unreadable_file_as_the_disk_says() {
    use mesimon_core::command::CrownScope;
    for (w, h) in [(120, 30), (80, 24)] {
        // An empty regular file: no starter is drawn over it, so `enter`
        // opens the editor too, seeded with the file's real rev.
        let (mut app, sent) = crown_ghost_app(&[], &[(CrownScope::Global, "  \n")], graphite());
        on_crown_row(&mut app, CrownScope::Global);
        render(&app, w, h);
        if w >= 107 {
            app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
            assert!(matches!(app.mode, Mode::Editor(_)), "{:?}", app.mode);
            app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
            let wide = render(&app, w, h);
            assert!(wide.iter().any(|l| l.contains("An empty global CROWN.md is on disk")));
            assert!(wide.last().unwrap().contains("enter edit starter"), "{:?}", wide.last());
            assert_eq!(count(&sent, "CreateCrownDoc") + count(&sent, "WriteCrownDoc"), 0);
        }
        app.handle_key(KeyCode::Char('n'), KeyModifiers::NONE).unwrap();
        match &app.mode {
            Mode::Editor(ed) => {
                assert!(ed.opened_rev.is_some(), "{w}x{h}: the empty file's rev");
                assert!(ed.seeded);
            }
            other => panic!("{w}x{h}: {other:?}"),
        }
        app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
        assert_eq!(count(&sent, "CreateCrownDoc"), 0, "{w}x{h}");
        let write = sent.borrow().iter().find(|c| c.starts_with("WriteCrownDoc")).cloned();
        assert!(write.is_some_and(|c| c.contains("ticket: Some")), "{w}x{h}");

        // A path the daemon refuses to read: the reason, and never an editor.
        let big = "x".repeat(mesimon_core::board::NOTE_MAX_BYTES + 64);
        let (mut app, sent) = crown_ghost_app(&[], &[(CrownScope::Board, &big)], graphite());
        on_crown_row(&mut app, CrownScope::Board);
        render(&app, w, h);
        for key in [KeyCode::Enter, KeyCode::Char('n')] {
            app.handle_key(key, KeyModifiers::NONE).unwrap();
            assert!(app.status.ends_with("∙ enter retries"), "{w}x{h}: {}", app.status);
            assert_eq!(app.mode, Mode::Normal, "{w}x{h} {key:?}");
        }
        assert_eq!(count(&sent, "CreateCrownDoc") + count(&sent, "WriteCrownDoc"), 0);
    }
}

#[test]
fn crown_ghost_reads_its_path_once_per_visit() {
    use mesimon_core::command::CrownScope;
    let (mut app, sent) = crown_ghost_app(&[], &[], graphite());
    on_crown_row(&mut app, CrownScope::Global);
    for _ in 0..5 {
        app.poll_notes();
    }
    assert_eq!(count(&sent, "ReadCrownDoc"), 1, "{:#?}", sent.borrow());
    // Off the row and back: a new visit reads again.
    on_crown_row(&mut app, CrownScope::Board);
    app.poll_notes();
    on_crown_row(&mut app, CrownScope::Global);
    app.poll_notes();
    app.poll_notes();
    assert_eq!(count(&sent, "ReadCrownDoc"), 3, "{:#?}", sent.borrow());
    // Leaving the page ends the visit too.
    app.screen = Screen::Board;
    app.poll_notes();
    app.open_page(ulid_n(1));
    on_crown_row(&mut app, CrownScope::Global);
    app.poll_notes();
    assert_eq!(count(&sent, "ReadCrownDoc"), 4);
}

#[test]
fn crown_ghosts_scroll_with_the_notes_and_keep_the_cursor_drawn() {
    let mut b = fixture_tagged();
    b.crown = Some(ulid_n(1));
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(1)) {
        for i in 0..10u128 {
            t.notes.push(note_meta(500 + i, &format!("note number {i}"), "local"));
        }
    }
    let (mut app, _) = App::for_test_with(b, graphite(), |fake| {
        for i in 0..10u128 {
            fake.notes.insert(ulid_n(500 + i), format!("note number {i}\n\nbody"));
        }
    });
    app.open_page(ulid_n(1));
    let rows = app.rail_rows(ulid_n(1)).len();
    let first = on_crown_row(&mut app, mesimon_core::command::CrownScope::Global);
    let label = |app: &App| -> String {
        match app.rail_row() {
            Some(crate::app::RailRow::CrownGhost(s)) => s.rail_label().to_string(),
            Some(crate::app::RailRow::Note(n)) if n.id == ulid_n(500) => "description".into(),
            Some(crate::app::RailRow::Note(n)) => n.name.clone(),
            other => panic!("{other:?}"),
        }
    };
    // A short page: the rail has room for a few note rows only.
    let (w, h) = (120, 22);
    let frame = render(&app, w, h);
    let hdr = frame.iter().find(|l| l.contains("NOTES")).expect("NOTES");
    assert!(hdr.trim_end().ends_with("10"), "the count is regular notes only: {hdr}");
    for idx in first..rows {
        app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: idx };
        let frame = render(&app, w, h);
        let want = label(&app);
        assert!(
            frame.iter().any(|l| l.contains(&want)),
            "row {idx} `{want}` offscreen: {frame:#?}"
        );
    }
    for idx in (first..rows).rev() {
        app.handle_key(KeyCode::Char('k'), KeyModifiers::NONE).unwrap();
        let _ = idx;
        let frame = render(&app, w, h);
        if let Screen::Ticket { rail_idx, .. } = app.screen {
            if rail_idx < first {
                break;
            }
        }
        let want = label(&app);
        assert!(
            frame.iter().any(|l| l.contains(&want)),
            "`{want}` offscreen walking up: {frame:#?}"
        );
    }
}

#[test]
fn crown_ghost_rows_stay_quiet_on_every_profile() {
    use mesimon_core::command::CrownScope;
    let profiles = [
        (Flavor::Graphite, Profile::TrueColor),
        (Flavor::Graphite, Profile::Mono),
        (Flavor::Graphite, Profile::Ansi8),
        (Flavor::Chalk, Profile::Ansi256),
    ];
    for (flavor, profile) in profiles {
        let theme = Theme::new(flavor, profile);
        let (mut app, _) = crown_ghost_app(&[], &[], theme);
        on_crown_row(&mut app, CrownScope::Global);
        let buf = cells(&app, 120, 30);
        let lines = lines_of(&buf);
        let row_of = |label: &str| lines.iter().position(|l| l.contains(label)).expect(label);
        let (sel_y, rest_y) = (row_of("global CROWN.md"), row_of("board CROWN.md"));
        let x_of = |y: usize, label: &str| {
            let at = lines[y].find(label).unwrap();
            lines[y][..at].width() as u16
        };
        // Where attn collapses to the terminal default (mono), every quiet
        // cell shares it; the check bites wherever attn is a colour.
        let attn = app.theme.attn;
        if attn != Color::Reset {
            for y in [sel_y, rest_y] {
                for x in 0..120u16 {
                    let fg = buf[(x, y as u16)].fg;
                    assert_ne!(fg, attn, "{flavor:?}/{profile:?} attn at {x},{y}");
                }
            }
        }
        let sel = &buf[(x_of(sel_y, "global"), sel_y as u16)];
        let rest = &buf[(x_of(rest_y, "board"), rest_y as u16)];
        assert!(!rest.modifier.contains(Modifier::BOLD), "{flavor:?}/{profile:?}");
        assert!(sel.modifier.contains(Modifier::BOLD), "{flavor:?}/{profile:?}: weight cue");
        match profile {
            Profile::TrueColor => {
                assert_eq!(sel.bg, app.theme.selected_bg.unwrap());
                let tint = app.theme.crown_text().fg.unwrap();
                assert_ne!(rest.fg, tint, "a ghost never wears the crown's tint");
            }
            Profile::Mono | Profile::Ansi8 => {
                assert!(sel.modifier.contains(Modifier::REVERSED), "{profile:?}");
            }
            _ => {
                assert!(app.theme.selected_bg.is_none(), "light-256 paints no surface");
                assert!(!sel.modifier.contains(Modifier::REVERSED));
            }
        }
    }
}

#[test]
fn golden_ticket_crown_ghosts() {
    use mesimon_core::command::CrownScope;
    let (mut app, _) = crown_ghost_app(&[], &[], graphite());
    on_crown_row(&mut app, CrownScope::Global);
    golden("ticket_crown_ghost_120x30", &render(&app, 120, 30));
    golden("ticket_crown_ghost_80x24", &render(&app, 80, 24));
    let (mut app, _) = crown_ghost_app(&[(CrownScope::Global, "# Global")], &[], graphite());
    on_crown_row(&mut app, CrownScope::Board);
    golden("ticket_crown_ghost_board_120x30", &render(&app, 120, 30));
}

#[test]
fn crown_ghost_retry_shows_the_starter_before_any_add() {
    use mesimon_core::command::CrownScope;
    // The preview showed a refusal; the path is gone by the press.
    let (mut app, sent) = crown_ghost_app(&[], &[], graphite());
    on_crown_row(&mut app, CrownScope::Global);
    app.crown_doc_disk_probe.insert(
        CrownScope::Global,
        crate::app::CrownDiskProbe::Blocked("global CROWN.md is not a regular file".into()),
    );
    let frame = render(&app, 120, 30);
    assert!(frame.last().unwrap().contains("enter retry"), "{:?}", frame.last());
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 0, "a retry never writes on the same press");
    assert_eq!(app.status, "global CROWN.md is absent now ∙ enter adds the starter shown");
    // The next frame shows the starter, and only then does `enter` add it.
    app.status.clear();
    let frame = render(&app, 120, 30);
    assert!(frame.iter().any(|l| l.contains("STARTER")), "{frame:#?}");
    assert!(frame.last().unwrap().contains("enter add starter"), "{:?}", frame.last());
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
}

#[test]
fn crown_ghost_without_room_for_the_starter_opens_the_editor() {
    use mesimon_core::command::CrownScope;
    let (mut app, sent) = crown_ghost_app(&[], &[], graphite());
    on_crown_row(&mut app, CrownScope::Global);
    // Wide enough for the zone, too short for the starter's first rows.
    let frame = render(&app, 120, 20);
    assert!(frame.iter().any(|l| l.contains("No global playbook yet.")), "{frame:#?}");
    assert!(
        matches!(app.ghost_drawn.get(), Some(crate::app::GhostDrawn::Bare(CrownScope::Global))),
        "{:?}\n{frame:#?}",
        app.ghost_drawn.get()
    );
    assert!(frame.last().unwrap().contains("enter edit starter"), "{:?}", frame.last());
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::Editor(_)), "{:?}", app.mode);
    assert_eq!(count(&sent, "CreateCrownDoc"), 0);
}

#[test]
fn crown_ghost_survives_a_lost_create_reply_and_a_failed_read() {
    use mesimon_core::command::CrownScope;
    // The create lands and its reply is lost: the page stays, the path is
    // read again, and the status says the file is there.
    let mut b = fixture_tagged();
    b.crown = Some(ulid_n(1));
    let (mut app, sent) = App::for_test_with(b.clone(), graphite(), |fake| {
        fake.lose_create_reply = true;
    });
    app.open_page(ulid_n(1));
    let at = on_crown_row(&mut app, CrownScope::Global);
    render(&app, 120, 30);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("a lost reply stays in the board");
    let log = sent.borrow().clone();
    let create = log.iter().position(|c| c.starts_with("CreateCrownDoc")).expect("sent");
    assert!(log[create..].iter().any(|c| c.starts_with("ReadCrownDoc")), "{log:#?}");
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    // The reread found the file: the create landed.
    assert_eq!(app.status, "global CROWN.md added");
    assert_eq!(app.crown_create_uncertain, None);
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.screen, Screen::Ticket { ticket: ulid_n(1), rail_idx: at });
    // A second press reads first and finds the file: no second create.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);

    // The read before any create fails on the wire: no create, a retry.
    let (mut app, sent) = App::for_test_with(b, graphite(), |fake| {
        fake.fail_crown_reads = 1;
    });
    app.open_page(ulid_n(1));
    on_crown_row(&mut app, CrownScope::Global);
    render(&app, 120, 30);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("a failed read stays in the board");
    assert_eq!(count(&sent, "CreateCrownDoc"), 0);
    assert_eq!(app.status, "could not read global CROWN.md ∙ enter retries");
    assert_eq!(app.mode, Mode::Normal);
    // Reconnected, the file absent: the preview offers a retry, not an add.
    app.status.clear();
    let frame = render(&app, 120, 30);
    assert!(frame.last().unwrap().contains("enter retry"), "{:?}", frame.last());
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 0, "the retry only reads");
    assert_eq!(app.status, "global CROWN.md is absent now ∙ enter adds the starter shown");
    // The successful read drawn: a separate press adds it, once.
    app.status.clear();
    let frame = render(&app, 120, 30);
    assert!(frame.last().unwrap().contains("enter add starter"), "{:?}", frame.last());
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
}

#[test]
fn the_crown_offer_survives_a_lost_create_reply_without_a_second_create() {
    use mesimon_core::command::CrownScope;
    // `^o`, Add default: the create lands, its reply is lost, and the
    // reread right after it is still dialing.
    let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
        fake.lose_create_reply = true;
        fake.fail_crown_reads = 1;
    });
    app.rich_keys = true;
    app.open_page(ulid_n(3));
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.mode, Mode::CrownOffer { idx: 0, scope: CrownScope::Global });
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).expect("a lost reply stays in the board");
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    assert_eq!(app.crown_create_uncertain.as_ref().map(|u| u.scope), Some(CrownScope::Global));
    assert!(matches!(app.mode, Mode::CrownOffer { .. }), "{:?}", app.mode);
    assert_eq!(app.status, "the reply to global CROWN.md's create was lost ∙ press again to check");
    // Reconnected: the second Enter reads, finds the file, and retires the
    // offer, with no second create.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1, "{:#?}", sent.borrow());
    assert_eq!(app.crown_create_uncertain, None);
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.status.contains("global CROWN.md saved"), "{}", app.status);

    // Or the snapshot shows the file first: the offer retires on its own.
    let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
        fake.lose_create_reply = true;
        fake.fail_crown_reads = 1;
    });
    app.open_page(ulid_n(3));
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::CrownOffer { .. }));
    app.refresh().unwrap();
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.crown_create_uncertain, None);
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
}

/// `^o` with a lost Global create: `b` to Board, a snapshot that knows the
/// Global file (its reread still failing), `b` back: Add never sends again.
#[test]
fn the_crown_offer_add_stands_down_for_a_scope_the_snapshot_knows() {
    use mesimon_core::command::CrownScope;
    let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
        fake.lose_create_reply = true;
        fake.fail_crown_reads = 3;
    });
    app.open_page(ulid_n(3));
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    // Board's Add is its own file's; Global's is what stands down.
    press(&mut app, 'b');
    assert_eq!(app.mode, Mode::CrownOffer { idx: 0, scope: CrownScope::Board });
    app.refresh().unwrap();
    assert!(app.crown_doc_exists(CrownScope::Global), "the snapshot knows the file");
    assert!(matches!(app.mode, Mode::CrownOffer { scope: CrownScope::Board, .. }));
    press(&mut app, 'b');
    assert_eq!(app.mode, Mode::CrownOffer { idx: 0, scope: CrownScope::Global });
    // Still dialing: Enter reads, and sends nothing.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1, "{:#?}", sent.borrow());
    assert_eq!(app.status, "the reply to global CROWN.md's create was lost ∙ press again to check");
    // Reconnected: the read finds the body sent, and the offer is saved.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1, "{:#?}", sent.borrow());
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.status.contains("global CROWN.md saved"), "{}", app.status);

    // Settled as another's file while Board was selected: Global's Add,
    // back on it, stands down for good.
    let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
        fake.compete_on_create = Some("# Theirs".into());
        fake.lose_create_reply = true;
        fake.fail_crown_reads = 1;
    });
    app.open_page(ulid_n(3));
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    press(&mut app, 'b');
    app.refresh().unwrap();
    assert!(matches!(app.mode, Mode::CrownOffer { scope: CrownScope::Board, .. }));
    press(&mut app, 'b');
    for _ in 0..2 {
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
        assert_eq!(count(&sent, "CreateCrownDoc"), 1, "{:#?}", sent.borrow());
    }
    assert_eq!(app.status, "global CROWN.md already exists ∙ View or edit playbook… opens it");
}

/// Another client's file lands first and our create's refusal is lost:
/// the offer never calls it saved, and their text is what stays.
#[test]
fn a_lost_create_over_another_clients_file_is_never_called_saved() {
    use mesimon_core::command::CrownScope;
    const THEIRS: &str = "# Theirs\nKeep me.";
    // The reread right after the lost reply finds their text.
    let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
        fake.compete_on_create = Some(THEIRS.into());
        fake.lose_create_reply = true;
    });
    app.open_page(ulid_n(3));
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(
        app.status,
        "global CROWN.md already exists with other text ∙ nothing was overwritten"
    );
    assert!(matches!(app.mode, Mode::CrownOffer { .. }), "not finished as saved: {:?}", app.mode);
    assert_eq!(app.crown_create_uncertain, None);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    assert_eq!(count(&sent, "WriteCrownDoc"), 0);
    app.refresh().unwrap();
    let kept = app.crown_doc_bodies.get(&CrownScope::Global).and_then(|n| n.text.clone());
    assert_eq!(kept.as_deref(), Some(THEIRS), "their text survives");

    // The snapshot sees the file first, its body unconfirmed until the reread.
    let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
        fake.compete_on_create = Some(THEIRS.into());
        fake.lose_create_reply = true;
        fake.fail_crown_reads = 1;
    });
    app.open_page(ulid_n(3));
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    app.refresh().unwrap();
    assert!(!app.status.contains("saved"), "{}", app.status);
    assert_eq!(
        app.status,
        "global CROWN.md already exists with other text ∙ nothing was overwritten"
    );
    assert!(matches!(app.mode, Mode::CrownOffer { .. }), "{:?}", app.mode);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
}

/// The editor's first `^s` creates; its reply is lost and the reread is
/// still dialing. The draft stays, and the next `^s` reconciles on one
/// create: saved, or written over on the recovered revision when the draft
/// moved on, or refused when the file is another's.
#[test]
fn an_editor_create_whose_reply_is_lost_saves_on_one_create() {
    use mesimon_core::command::CrownScope;
    use mesimon_core::crowndoc::STARTER_TEXT;
    let crowned = || {
        let mut b = fixture_tagged();
        b.crown = Some(ulid_n(1));
        b
    };
    let open = |app: &mut App| {
        app.open_page(ulid_n(1));
        app.open_crown_doc_editor_full(
            Some(ulid_n(1)),
            CrownScope::Global,
            false,
            Some(STARTER_TEXT.into()),
            None,
        )
        .unwrap();
        assert!(matches!(app.mode, Mode::Editor(_)));
    };
    let ctrl_s = |app: &mut App| app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    let draft = |app: &App| match &app.mode {
        Mode::Editor(ed) => Some(ed.body.as_str().to_string()),
        _ => None,
    };
    let lost = |fake: &mut crate::app::test_support::FakeTransport| {
        fake.lose_create_reply = true;
        fake.fail_crown_reads = 1;
    };

    // Two saves, one create: the second reads and finds the body sent.
    let (mut app, sent) = App::for_test_with(crowned(), graphite(), lost);
    open(&mut app);
    ctrl_s(&mut app);
    assert_eq!(draft(&app).as_deref(), Some(STARTER_TEXT), "the draft stays open");
    assert_eq!(app.status, "the reply to global CROWN.md's create was lost ∙ press again to check");
    ctrl_s(&mut app);
    assert_eq!(app.mode, Mode::Normal, "{}", app.status);
    assert_eq!(app.status, "saved");
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    assert_eq!(count(&sent, "WriteCrownDoc"), 0);

    // The draft moved on after the lost save: one create, then one write on
    // the recovered revision.
    let (mut app, sent) = App::for_test_with(crowned(), graphite(), lost);
    open(&mut app);
    ctrl_s(&mut app);
    for c in "ZQ".chars() {
        press(&mut app, c);
    }
    ctrl_s(&mut app);
    assert_eq!(app.status, "saved");
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    let write = sent.borrow().iter().find(|c| c.starts_with("WriteCrownDoc")).cloned();
    let write = write.expect("the moved-on draft is written");
    let rev = mesimon_core::crowndoc::written_rev(STARTER_TEXT);
    assert!(
        write.contains("ZQ") && write.contains(&format!("expected_rev: Some({rev})")),
        "{write}"
    );

    // The reconnect's snapshot settles it first: the editor learns the
    // revision, and the next `^s` has nothing to send.
    let (mut app, sent) = App::for_test_with(crowned(), graphite(), lost);
    open(&mut app);
    ctrl_s(&mut app);
    app.refresh().unwrap();
    match &app.mode {
        Mode::Editor(ed) => {
            assert_eq!(ed.opened_rev, Some(mesimon_core::crowndoc::written_rev(STARTER_TEXT)))
        }
        other => panic!("{other:?}"),
    }
    ctrl_s(&mut app);
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    assert_eq!(count(&sent, "WriteCrownDoc"), 0);

    // Another's file: refused, the draft kept, nothing overwritten.
    let (mut app, sent) = App::for_test_with(crowned(), graphite(), |fake| {
        fake.compete_on_create = Some("# Theirs".into());
        fake.lose_create_reply = true;
    });
    open(&mut app);
    ctrl_s(&mut app);
    assert_eq!(
        app.status,
        "global CROWN.md already exists with other text ∙ nothing was overwritten"
    );
    assert_eq!(draft(&app).as_deref(), Some(STARTER_TEXT));
    ctrl_s(&mut app);
    assert_eq!(draft(&app).as_deref(), Some(STARTER_TEXT));
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    assert_eq!(count(&sent, "WriteCrownDoc"), 0);
}

/// The daemon's own final-newline rule decides what "the body sent" is
/// (`crowndocs::stage`, T-1557): trailing spaces and extra blank lines are
/// the file's, never trimmed into a match.
#[test]
fn a_crown_body_matches_by_the_daemons_final_newline_rule() {
    use crate::app::{rev_is_crown_body, same_crown_body};
    use mesimon_core::command::CrownScope;
    use mesimon_core::crowndoc::{disk_rev, STARTER_TEXT};
    // A reread is the body sent only when its revision is the daemon's
    // revision of the exact bytes that body stages.
    let file = |bytes: &str| disk_rev(bytes.as_bytes(), bytes.len() as u64);
    assert!(rev_is_crown_body(file("body\n"), "body"));
    assert!(rev_is_crown_body(file("body\n"), "body\n"), "one final newline is the rule's");
    // Trailing spaces.
    assert!(rev_is_crown_body(file("body  \n"), "body  "));
    assert!(!rev_is_crown_body(file("body\n"), "body  "));
    assert!(!rev_is_crown_body(file("body  \n"), "body"));
    // Extra blank lines are the file's.
    assert!(rev_is_crown_body(file("body\n\n"), "body\n\n"));
    assert!(!rev_is_crown_body(file("body\n\n"), "body"));
    assert!(!rev_is_crown_body(file("body\n"), "body\n\n"));
    // At the 32 KiB cap the readbacks match; the revisions do not.
    let long = "x".repeat(mesimon_core::board::NOTE_MAX_BYTES - 1);
    assert!(rev_is_crown_body(file(&format!("{long}\n")), &long));
    assert!(!rev_is_crown_body(file(&format!("{long}\n\n")), &long));
    assert!(same_crown_body("a", "a\n"));
    assert!(!same_crown_body("a ", "a"));
    assert!(!same_crown_body("a\n\n", "a"));

    // Another's file that differs from the starter only at its end is
    // theirs, never saved as ours.
    for theirs in [format!("{STARTER_TEXT}  "), format!("{STARTER_TEXT}\n\n")] {
        let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
            fake.compete_on_create = Some(theirs.clone());
            fake.lose_create_reply = true;
        });
        app.open_page(ulid_n(3));
        app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
        assert_eq!(
            app.status, "global CROWN.md already exists with other text ∙ nothing was overwritten",
            "{theirs:?}"
        );
        assert!(matches!(app.mode, Mode::CrownOffer { .. }));
        assert_eq!(count(&sent, "CreateCrownDoc"), 1);
        // Their file is what stays: its readback, less one final newline.
        let kept = app.crown_doc_bodies.get(&CrownScope::Global).and_then(|n| n.text.clone());
        let view = theirs.strip_suffix('\n').unwrap_or(&theirs);
        assert_eq!(kept.as_deref(), Some(view));
    }
}

/// Only a read failed, no create ever sent: Playbook's read gets no answer,
/// `esc` back to the offer, the reconnect's snapshot has no Global file. Add
/// reads again and adds; it never says the file exists.
#[test]
fn an_unanswered_read_is_never_taken_for_an_existing_file() {
    use mesimon_core::command::CrownScope;
    let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
        fake.fail_crown_reads = 1;
    });
    app.open_page(ulid_n(3));
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    press(&mut app, 'j');
    assert_eq!(app.mode, Mode::CrownOffer { idx: 1, scope: CrownScope::Global });
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::CrownPlaybook { .. }), "{:?}", app.mode);
    let reads = count(&sent, "ReadCrownDoc");
    assert!(reads >= 1, "the playbook's read was sent");
    assert!(!app.crown_doc_on_disk(CrownScope::Global), "an unanswered read is not a file");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert_eq!(app.mode, Mode::CrownOffer { idx: 1, scope: CrownScope::Global });
    app.refresh().unwrap();
    assert!(!app.crown_doc_exists(CrownScope::Global));
    press(&mut app, 'k');
    assert_eq!(app.mode, Mode::CrownOffer { idx: 0, scope: CrownScope::Global });
    assert_eq!(count(&sent, "CreateCrownDoc"), 0);
    app.status.clear();
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(!app.status.contains("already exists"), "{}", app.status);
    let log = sent.borrow().clone();
    let create = log.iter().position(|c| c.starts_with("CreateCrownDoc")).expect("Add adds");
    assert!(
        log[..create].iter().filter(|c| c.starts_with("ReadCrownDoc")).count() > reads,
        "Add read again before it created: {log:#?}"
    );
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.status.contains("global CROWN.md saved"), "{}", app.status);
}

/// Step 2 (`View or edit playbook…`) on a read with no answer: `enter`
/// reads again and draws the starter it can now show; only the next press
/// saves it (T-1557).
#[test]
fn the_playbooks_enter_on_an_unread_frame_only_reads() {
    use mesimon_core::command::CrownScope;
    let (mut app, sent) = App::for_test_with(fixture_tagged(), graphite(), |fake| {
        fake.fail_crown_reads = 1;
    });
    app.open_page(ulid_n(3));
    app.handle_key(KeyCode::Char('o'), KeyModifiers::CONTROL).unwrap();
    press(&mut app, 'j');
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(matches!(app.mode, Mode::CrownPlaybook { scope: CrownScope::Global, .. }));
    assert!(app.ctx().crown_playbook_unread);
    app.status.clear();
    let frame = render(&app, 120, 30);
    assert!(frame.iter().any(|l| l.contains("could not read global CROWN.md")), "{frame:#?}");
    assert!(frame.iter().any(|l| l.contains("enter retry")), "{frame:#?}");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 0, "the retry only reads");
    assert!(matches!(app.mode, Mode::CrownPlaybook { .. }), "{:?}", app.mode);
    assert_eq!(app.status, "global CROWN.md is absent ∙ enter saves the starter shown");
    app.status.clear();
    let frame = render(&app, 120, 30);
    assert!(
        frame.iter().any(|l| l.contains("Own the outcome")),
        "the starter is drawn: {frame:#?}"
    );
    assert!(frame.iter().any(|l| l.contains("enter save")), "{frame:#?}");
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    assert_eq!(app.mode, Mode::Normal);
}

/// At the 32 KiB cap, another's file reads back as the very text sent; the
/// revision, not the text, keeps it from being called saved (T-1557).
#[test]
fn a_capped_competing_file_is_never_called_saved() {
    use mesimon_core::command::CrownScope;
    let long = "x".repeat(mesimon_core::board::NOTE_MAX_BYTES - 1);
    let mut b = fixture_tagged();
    b.crown = Some(ulid_n(1));
    let theirs = format!("{long}\n\n");
    let (mut app, sent) = App::for_test_with(b, graphite(), |fake| {
        fake.compete_on_create = Some(theirs.clone());
        fake.lose_create_reply = true;
        fake.cap_readback = true;
    });
    app.open_page(ulid_n(1));
    app.open_crown_doc_editor_full(
        Some(ulid_n(1)),
        CrownScope::Global,
        false,
        Some(long.clone()),
        None,
    )
    .unwrap();
    app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL).unwrap();
    let read = app.crown_doc_bodies.get(&CrownScope::Global).and_then(|n| n.text.clone());
    assert_eq!(read.as_deref(), Some(long.as_str()), "the capped readback is the text sent");
    assert_eq!(
        app.status,
        "global CROWN.md already exists with other text ∙ nothing was overwritten"
    );
    assert!(matches!(app.mode, Mode::Editor(_)), "the draft stays: {:?}", app.mode);
    assert_eq!(count(&sent, "CreateCrownDoc"), 1);
    assert_eq!(count(&sent, "WriteCrownDoc"), 0);
}

/// The cell where `text` starts, cell by cell (a wide glyph's tail is a
/// cell of its own, so a line's char index is not its x).
fn find_cell(buf: &ratatui::buffer::Buffer, text: &str) -> Option<(u16, u16)> {
    let area = buf.area();
    let want: Vec<String> = text.chars().map(String::from).collect();
    for y in 0..area.height {
        for x in 0..area.width {
            let fits = want.iter().enumerate().all(|(i, c)| {
                let cx = x + i as u16;
                cx < area.width && buf[(cx, y)].symbol() == c
            });
            if fits {
                return Some((x, y));
            }
        }
    }
    None
}

/// The board with T-1 and T-3 collected (T-1579), the cursor on T-5 and
/// T-4 needing the person: `C` pressed on each, the receipt gone.
fn collected_board(theme: Theme) -> App {
    collected_on(fixture(true), &[(0, 0), (1, 0)], theme)
}

/// `board` with the cards at `picks` (column, row) collected by `C`, the
/// cursor then on T-5 and the receipt gone.
fn collected_on(board: Board, picks: &[(usize, usize)], theme: Theme) -> App {
    let mut app = App::for_test(board, theme);
    for &(col, row) in picks {
        app.cursor_col = col;
        app.cursor_row = Some(row);
        press(&mut app, 'C');
    }
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    app.status.clear();
    app
}

/// The collection's look (T-1579, the author's design): a collected card
/// grows a `✓ collected` row; every other card recedes to the move trail's
/// grey, except the card that needs the person and the cursor's; the hover
/// row names the list and the key that clears it, and the footer's Esc
/// says how many.
#[test]
fn golden_collected_board_120() {
    let app = collected_board(Theme::new(Flavor::Graphite, Profile::TrueColor));
    app.spin_epoch.set(Some(std::time::Instant::now()));
    let buf = cells(&app, 120, 30);
    let lines = lines_of(&buf);
    assert_eq!(lines.iter().filter(|l| l.contains("✓ collected")).count(), 1, "{lines:#?}");
    let row = lines.iter().position(|l| l.contains("Decay treatments")).unwrap();
    assert!(lines[row + 1].matches("✓ collected").count() == 2, "both, under their titles");
    assert!(lines.iter().any(|l| l.contains("✓ 2 collected: T-1, T-3 ∙ esc clears")), "{lines:#?}");
    assert!(lines.last().unwrap().ends_with("esc clear 2 ∙ ? keys"), "{lines:#?}");

    let theme = &app.theme;
    let fg = |text: &str| {
        let (x, y) = find_cell(&buf, text).unwrap_or_else(|| panic!("{text}: {lines:#?}"));
        buf[(x, y)].fg
    };
    assert_eq!(fg("Keymap validator"), theme.rest.dim3, "left out: receded");
    assert_eq!(fg("Painted accent bar"), theme.rest.dim3);
    assert_ne!(fg("Decay treatments"), theme.rest.dim3, "collected: as it was");
    assert_ne!(fg("Grapheme truncation"), theme.rest.dim3, "the cursor's card reads");
    let (x, y) = find_cell(&buf, "Adopt drawer import").unwrap();
    assert_eq!(buf[(x, y)].bg, theme.attn, "needs-you never recedes");
    let (x, y) = find_cell(&buf, "✓ collected").unwrap();
    assert_eq!(buf[(x, y)].fg, theme.rest.base, "the lit half");
    assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
    golden("board_collected_120x30", &lines);

    // The unlit half dims the row without taking it away.
    app.spin_epoch.set(Some(std::time::Instant::now() - std::time::Duration::from_millis(1050)));
    let buf = cells(&app, 120, 30);
    let (x, y) = find_cell(&buf, "✓ collected").expect("the row stays");
    assert_eq!(buf[(x, y)].fg, theme.rest.dim3);
}

/// The table view's row takes the collected row as its one line (T-1240),
/// its second tag's thin stripe down it too; a receded two-tag row fades
/// both stripes into the ground, never to grey, and never one of the two.
#[test]
fn golden_collected_table_80() {
    let mut app =
        collected_on(fixture_tagged(), &[(0, 0)], Theme::new(Flavor::Graphite, Profile::TrueColor));
    app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
    let buf = cells(&app, 80, 24);
    let lines = lines_of(&buf);
    let row = lines.iter().position(|l| l.contains("Decay treatments")).unwrap();
    assert!(lines[row + 1].contains("✓ collected"), "{lines:#?}");
    let (first, second) = (tag_tint(&app, 1, "BUG"), tag_tint(&app, 2, "STAGING"));
    let theme = &app.theme;
    let (_, y) = find_cell(&buf, "Fix OSC-11 detection").expect("the two-tag row");
    assert_eq!(buf[(0, y)].fg, theme.muted_tag_bar(first), "the first stripe, faded");
    assert_eq!(buf[(1, y)].fg, theme.muted_tag_bar(second), "the second, faded alike");
    assert_ne!(theme.muted_tag_bar(first), first);
    assert_ne!(theme.muted_tag_bar(second), theme.rest.dim3, "a tint, not the grey");
    golden("board_collected_table_80x24", &lines);
}

/// A receded two-tag card's stripe end (T-1159, T-1579): the first tag's
/// foot and the second's hang fade into the ground alike, and the foot's
/// eighth-cell gap stays the row's own surface.
#[test]
fn a_receded_two_tag_card_fades_its_stripe_end_and_keeps_the_gap() {
    let app =
        collected_on(fixture_tagged(), &[(0, 0)], Theme::new(Flavor::Graphite, Profile::TrueColor));
    let theme = &app.theme;
    let (first, second) = (tag_tint(&app, 1, "BUG"), tag_tint(&app, 2, "STAGING"));
    let (faded, faded2) = (theme.muted_tag_bar(first), theme.muted_tag_bar(second));
    let buf = cells(&app, 120, 30);
    let (tx, top) = find_cell(&buf, "Fix OSC-11").expect("the two-tag card");
    let x = (tx.saturating_sub(6)..tx).find(|x| buf[(*x, top)].bg == faded).expect("faded bar");
    let mut y = top;
    while buf[(x, y)].symbol() == " " && buf[(x, y)].bg == faded {
        y += 1;
    }
    assert_eq!(buf[(x, y)].symbol(), "▁", "the foot at {x},{y}");
    assert_eq!(buf[(x, y)].bg, faded);
    assert_eq!(buf[(x, y)].fg, theme.bg.unwrap(), "the gap is the surface still");
    assert_eq!(buf[(x, y + 1)].symbol(), "▀", "the hang under it");
    assert_eq!(buf[(x, y + 1)].fg, faded2);
}

/// Mono has no grey to step down: the left-out cards take the terminal's
/// dim, and the collected row holds steady.
#[test]
fn collected_board_in_mono_dims_by_attribute() {
    let app = collected_board(Theme::new(Flavor::Graphite, Profile::Mono));
    let buf = cells(&app, 120, 30);
    let (x, y) = find_cell(&buf, "Keymap validator").unwrap();
    assert!(buf[(x, y)].modifier.contains(Modifier::DIM));
    let (x, y) = find_cell(&buf, "Decay treatments").unwrap();
    assert!(!buf[(x, y)].modifier.contains(Modifier::DIM));
    // The ASCII tier's mark, as everywhere in mono.
    let lines = lines_of(&buf);
    assert!(lines.iter().any(|l| l.contains("  v collected")), "{lines:#?}");
}

/// A collected ticket's page names its place in the list beside the chip,
/// for as long as it is collected (T-1579).
#[test]
fn a_collected_ticket_page_says_so_in_its_header() {
    let mut app = collected_board(Theme::new(Flavor::Graphite, Profile::TrueColor));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(lines[0].contains("TICKET (T-3)   ✓ collected 2 of 2   mesimon"), "{:?}", lines[0]);
    app.screen = Screen::Ticket { ticket: ulid_n(2), rail_idx: 0 };
    let lines = render(&app, 120, 30);
    assert!(!lines[0].contains("collected"), "{:?}", lines[0]);
}

// ---- the wake mark (T-1589) ---------------------------------------------

/// A crowned board with two wakes waiting: the crown's own (T-3, held for a
/// person at its pane, carrying T-5's news), and the crown's words queued
/// for T-5's agent, sent by the queue. T-3's and T-6's notes lead somewhere.
fn wake_board(mut b: Board) -> App {
    use mesimon_core::command::{Pending, PendingAction};
    b.crown = Some(ulid_n(3));
    for (id, note) in [(3, 90), (6, 91)] {
        if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(id)) {
            t.notes.push(note_meta(note, "Plan", "local"));
        }
    }
    let mut app = app_graphite(b);
    for note in [90, 91] {
        app.remember_note(ulid_n(note), 1, Some("the run: https://ci.test/9".into()));
    }
    app.pending = vec![
        Pending { by: Some("T-3".into()), sends: true, ..pending_ask(5, &["T-3"]) },
        Pending {
            action: PendingAction::CrownWake,
            text: None,
            held: Some("leave or 10m idle".into()),
            news_from: vec!["T-5".into()],
            ..pending_ask(3, &[])
        },
    ];
    app
}

/// The open card says a wake waits with `↯` beside `↗` (T-1589), in the
/// owed mark's grey — a step louder than `↗`, never the crown's tint — and
/// the words the mark stands for leave its rows: the crown's held wake's
/// two rows, the worker's `queued ∙ after T-3`. A card without links wears
/// `↯` alone; the ASCII tier spells it `~`.
#[test]
fn golden_board_wake_open() {
    let mut app = wake_board(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let rows = render(&app, 120, 30);
    let columns = &rows[..rows.len() - 2];
    assert!(columns.iter().any(|l| l.contains("↯ ↗  T-3")), "{rows:#?}");
    assert!(
        !columns.iter().any(|l| l.contains("crown wakes") || l.contains("10m idle")),
        "{rows:#?}"
    );
    let at = columns.iter().position(|l| l.contains("↯ ↗  T-3")).unwrap();
    let line = &rows[at];
    let x = |s: &str| line[..line.find(s).unwrap()].width() as u16;
    let buf = cells(&app, 120, 30);
    let (bolt, link) = (&buf[(x("↯"), at as u16)], &buf[(x("↗"), at as u16)]);
    assert_eq!(bolt.fg, app.theme.sel.dim2, "the owed mark's grey on the cursor card");
    assert_eq!(link.fg, app.theme.sel.dim3, "`↗` keeps its faint ink");
    assert!(!bolt.modifier.contains(Modifier::BOLD));
    assert_ne!(Some(bolt.fg), app.theme.crown_text().fg, "never the crown's tint");
    golden("board_wake_open_120x30", &rows);
    golden("board_wake_open_80x24", &render(&app, 80, 24));
    // With `p` off the cursor card draws no key row, so no `↯`: the words
    // stay (the wake is never said nowhere).
    app.peek = false;
    let rows = render(&app, 120, 30);
    assert!(!rows[..rows.len() - 2].iter().any(|l| l.contains('↯')), "{rows:#?}");
    assert!(rows.iter().any(|l| l.contains("crown wakes")), "{rows:#?}");
    app.peek = true;
    // The worker: its crown's words are counted, not said.
    app.cursor_col = 2;
    app.cursor_row = Some(0);
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|l| l.trim_end().ends_with("↯  T-5")), "{rows:#?}");
    assert!(!rows[..rows.len() - 2].iter().any(|l| l.contains("queued")), "{rows:#?}");
    // ASCII: one cell each, `~` and `@`.
    app.cursor_col = 1;
    app.theme = Theme::new(Flavor::Graphite, Profile::Mono);
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|l| l.contains("~ @  T-3")), "{rows:#?}");
}

#[test]
fn golden_board_held_crown_wake() {
    use mesimon_core::board::CrownWakeNotice::{Plan, Turn};
    let mut app = wake_board(fixture(false));
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let crown = ulid_n(3);
    std::sync::Arc::make_mut(&mut app.board).crown_wake_notice = Some(Turn);
    let rows = render(&app, 80, 24);
    assert!(rows[0].contains("!1"));
    let (y, row) = rows.iter().enumerate().find(|(_, r)| r.contains(Turn.words())).unwrap();
    let x = row[..row.find(Turn.words()).unwrap()].width();
    assert_eq!(Some(cells(&app, 80, 24)[(x as u16, y as u16)].fg), app.theme.attn_text().fg);
    golden("board_held_crown_wake_80x24", &rows);
    let narrow = render(&app, 63, 24);
    assert_eq!(narrow.iter().filter(|row| row.contains("Wake held · turn in ~")).count(), 1);
    app.cursor_col = 0;
    assert!(render(&app, 80, 24).iter().any(|r| r.contains(Turn.words())));
    for table in [false, true] {
        if table {
            app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
        }
        std::sync::Arc::make_mut(&mut app.board)
            .sessions
            .iter_mut()
            .find(|s| s.ticket == crown)
            .unwrap()
            .state = SessionState::RequiresAction { reason: Reason::Plan };
        std::sync::Arc::make_mut(&mut app.board).crown_wake_notice = Some(Plan);
        let rows = render(&app, 120, 30);
        assert!(rows[0].contains("!1"));
        assert!(rows.iter().any(|r| r.contains(Plan.words())), "{rows:#?}");
        std::sync::Arc::make_mut(&mut app.board).ticket_mut(crown).unwrap().raised =
            fixture_raised().ticket_mut(ulid_n(5)).unwrap().raised.take();
        let rows = render(&app, 120, 30);
        assert!(rows[0].contains("!1"));
        assert!(rows.iter().any(|r| r.contains("Auth0 or cookie?")));
        assert!(!rows.iter().any(|r| r.contains("Wake held")));
        std::sync::Arc::make_mut(&mut app.board).ticket_mut(crown).unwrap().raised = None;
        assert!(render(&app, 120, 30).iter().any(|r| r.contains(Plan.words())));
        std::sync::Arc::make_mut(&mut app.board).crown_wake_notice = None;
        let rows = render(&app, 120, 30);
        assert!(rows[0].contains("!1"));
        assert!(!rows.iter().any(|r| r.contains("Wake held")));
    }
}

/// A table row carries the marks in a slot before its tier (T-1589): the
/// tier, bar and age columns stand where they did on every row, lit or not,
/// tagged or not, and the cursor row's second line falls to the peek. Under
/// 63 columns the row has no fields and so no slot: its second line keeps
/// the wake's words, since nothing else says them.
#[test]
fn golden_board_wake_table() {
    let mut app = wake_board(fixture_tagged());
    app.seed_pref(|p| p.board_view = crate::prefs::BoardView::Table);
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    for (w, h) in [(120u16, 30u16), (80, 24)] {
        let rows = render(&app, w, h);
        let tier_x: Vec<usize> = rows
            .iter()
            .filter(|l| l.starts_with('▋') && l.trim_end().ends_with(">1y"))
            .map(|l| l.find("claude").map(|b| l[..b].width()).expect(l))
            .collect();
        assert!(tier_x.len() >= 6 && tier_x.windows(2).all(|p| p[0] == p[1]), "{w}: {rows:#?}");
        let crown = rows.iter().find(|l| l.contains("Fix OSC-11")).unwrap();
        assert!(crown.contains("↯ ↗ claude"), "{w}: {crown:?}");
        let worker = rows.iter().find(|l| l.contains("Grapheme")).unwrap();
        assert!(worker.contains("↯   claude"), "{w}: {worker:?}");
        let links = rows.iter().find(|l| l.contains("Flaky")).unwrap();
        assert!(links.contains("  ↗ claude"), "{w}: {links:?}");
        assert!(!rows.iter().any(|l| l.contains("crown wakes")), "{w}: {rows:#?}");
        golden(&format!("board_wake_table_{w}x{h}"), &rows);
    }
    let rows = render(&app, 60, 24);
    assert!(!rows.iter().any(|l| l.contains('↯')), "{rows:#?}");
    assert!(rows.iter().any(|l| l.contains("crown wakes")), "no slot, the words stay: {rows:#?}");
}

/// The search preview names no key, so an untagged card on the default
/// tier drew no key row at all: its `↯` opens one (T-1589).
#[test]
fn golden_search_wake_120() {
    let app = searching(wake_board(fixture(false)), "grapheme");
    let rows = render(&app, 120, 30);
    assert!(rows.iter().any(|l| l.trim_end().ends_with("↯ │")), "{rows:#?}");
    golden("search_wake_120x30", &rows);
}

/// The crown's page (T-1589): its wake carrying T-5's news is the top-right
/// corner's `↯ T-5 +1`, and the row under the title no longer says it. The
/// worker's page counts the crown's words there (`♛ T-3 +1`) and does not
/// say them either; `^y send now` stays in the footer, the keys' place.
#[test]
fn golden_ticket_crown_wake() {
    let mut app = wake_board(fixture(false));
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    for (w, h) in [(120u16, 30u16), (80, 24)] {
        let rows = render(&app, w, h);
        assert!(rows[0].trim_end().ends_with("↯ T-5 +1"), "{w}: {:?}", rows[0]);
        assert!(!rows.iter().any(|l| l.contains("crown wakes")), "{w}: {rows:#?}");
        golden(&format!("ticket_crown_wake_{w}x{h}"), &rows);
    }
    app.screen = Screen::Ticket { ticket: ulid_n(5), rail_idx: 0 };
    let rows = render(&app, 120, 30);
    assert!(rows[0].trim_end().ends_with("♛ T-3 +1"), "{:?}", rows[0]);
    assert!(!rows[..rows.len() - 1].iter().any(|l| l.contains("queued")), "{rows:#?}");
    assert!(rows.last().is_some_and(|l| l.contains("^y send now")), "{:?}", rows.last());
    // Behind the wake, the train's row is still said, without ask keys.
    app.pending.push(mesimon_core::command::Pending {
        action: mesimon_core::command::PendingAction::Merge,
        text: None,
        ..pending_ask(3, &["T-4"])
    });
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let rows = render(&app, 120, 30);
    let state = rows.iter().position(|l| l.contains("IN PROGRESS")).expect("state row");
    assert_eq!(rows[state + 1].trim_end(), " auto-merge ∙ after T-4", "{rows:#?}");
}

/// Each session row names its provider and the tier it launched on, never
/// the title the agent set (T-1589): a deleted tier by the name it launched
/// under, never its id; a built-in by the provider's word alone; a shell by
/// `bash` or its command, scrubbed. A pick the ticket moved to since is the
/// row's second line, parked or not, and a 16-character tier is cut while
/// the provider never is.
#[test]
fn golden_ticket_rail_tier() {
    use mesimon_core::tier::ActiveTier;
    let mut app = tier_app();
    let board = std::sync::Arc::make_mut(&mut app.board);
    if let Some(t) = board.tickets.iter_mut().find(|t| t.id == ulid_n(6)) {
        t.tier = Some("01CODER".into());
    }
    board.sessions.retain(|s| s.ticket != ulid_n(6));
    let idle = SessionState::Idle { stop_reason: mesimon_core::board::StopReason::EndTurn };
    let mut claude = session(61, ulid_n(6), SessionKind::Claude, idle.clone());
    claude.tier = "01QUICK".into();
    claude.title = Some("Fix the flaky runner once and for all".into());
    let mut codex = session(62, ulid_n(6), SessionKind::Codex, SessionState::Sleeping);
    codex.tier = "01GONE7Z9X4Q0RMWK3VJ8T2BNC".into();
    codex.active_tier = Some(ActiveTier {
        name: "review-deep-dive".into(),
        model: None,
        effort: Default::default(),
    });
    codex.title = Some("Codex's own summary".into());
    let mut agy = session(63, ulid_n(6), SessionKind::Agy, SessionState::Running);
    agy.title = Some("agy's own summary".into());
    let mut shell = session(64, ulid_n(6), SessionKind::Bash, idle);
    shell.title = Some("me@host: ~/code".into());
    let mut build = session(65, ulid_n(6), SessionKind::Bash, SessionState::Running);
    build.foreground = Some("car\u{1b}[2Jgo".into());
    board.sessions.extend([claude, codex, agy, shell, build]);
    app.screen = Screen::Ticket { ticket: ulid_n(6), rail_idx: 0 };
    for (w, h) in [(120u16, 30u16), (80, 24)] {
        let rows = render(&app, w, h);
        let all = rows.join("\n");
        for title in ["flaky runner", "own summary", "me@host"] {
            assert!(!all.contains(title), "{w}: {title} drawn:\n{all}");
        }
        assert!(!all.contains("01GONE") && !all.contains('\u{1b}'), "{w}:\n{all}");
        let row = |s: &str| {
            rows.iter().position(|l| l.contains(s)).unwrap_or_else(|| panic!("{s}:\n{all}"))
        };
        assert!(rows[row("✻ claude ∙ quick") + 1].contains("next launch → coder"), "{all}");
        let codex = row("> codex ∙ review-deep");
        assert!(rows[codex + 1].contains("next launch → codex"), "{w}: parked too:\n{all}");
        assert!(
            rows[row("ᐱ agy") + 1].trim().is_empty() || !rows[row("ᐱ agy")].contains('∙'),
            "{all}"
        );
        assert!(all.contains("$ bash") && all.contains("$ car"), "{all}");
        if w == 120 {
            assert!(
                rows[codex].contains("> codex ∙ review-deep~"),
                "cut, the provider whole:\n{all}"
            );
        }
        golden(&format!("ticket_rail_tier_{w}x{h}"), &rows);
    }
}

/// The empty seat's offer names the tier a start takes (T-1589), cut to the
/// room the 30-cell rail leaves, `^r tier` right under it.
#[test]
fn the_offer_names_a_long_tier_inside_the_rail() {
    let mut app = tier_app();
    std::sync::Arc::make_mut(&mut app.board).tiers[0].name = "review-deep-dive".into();
    app.screen = Screen::Ticket { ticket: ulid_n(1), rail_idx: 0 };
    let rows = render(&app, 120, 30);
    let offer = rows.iter().position(|r| r.contains("+ agent session")).expect("offer");
    assert!(rows[offer].trim_end().ends_with("+ agent session  on review~"), "{:?}", rows[offer]);
    assert!(rows[offer].width() <= 118, "inside the rail and its pad: {:?}", rows[offer]);
    assert!(rows[offer + 1].trim() == "^r tier", "{:?}", rows[offer + 1]);
}

/// agy's pane after a thought, running tools (T-1651): the thought's row
/// clipped at `cut` characters with `clip`, a blank, two tool rows and the
/// running spinner over the box.
fn agy_tools_pane(thought: &str, cut: usize, clip: &str) -> crate::live::Live {
    let rule = "─".repeat(78);
    let clipped: String = thought.chars().take(cut).collect();
    let pane = format!(
        "Earlier output\n{clipped}{clip}\n\n• Read(~/code/mesimon/crates/mesimon-tui/src/transcript.rs)\n• Bash(cargo test)\n⣿ Running command... 2s\n{rule}\n>\n{rule}\nauto · Gemini 4 Carbon"
    );
    let rows = crate::live::parse(&pane);
    let cursor = Some((2, (rows.len() - 3) as u16));
    crate::live::Live::fixed(uuid_n(31), crate::live::Shot { rows, cols: 78, cursor })
}

/// agy's row of the thought over its running tools is the thinking block's
/// thought (T-1651): clipped with dots short of the block's own cut or past
/// it, it is read once, in the block, and the fade keeps its blank row ahead
/// of the tools under the seam.
#[test]
fn agy_thought_row_clipped_over_running_tools_is_read_once() {
    let thought = "Initial assumption assumed hand-state synchronization was resolved in previous patches. User report contradicts this, indicating stale raised **hands** remain on the cards after the agent lowers them.";
    let (mut app, path) = agy_thinking_page("tagy-fade-said", thought);
    let plain = thought.replace('*', "");
    // Shorter than the block's row, then past it (the pane's row is wider
    // than the zone's); agy's three dots, and an ellipsis.
    for (cut, clip) in [(60, "..."), (150, "..."), (60, "…"), (150, "…")] {
        app.live = Some(agy_tools_pane(&plain, cut, clip));
        let lines = lines_of(&cells(&app, 120, 30));
        let said = lines.iter().filter(|l| l.contains("Initial assumption")).count();
        assert_eq!(said, 1, "{cut}{clip}: {lines:#?}");
        let th = lines.iter().position(|l| l.contains("agy · thinking")).expect("the block");
        assert!(lines[th + 1].contains("Initial assumption"), "{lines:#?}");
        // The pane's columns (the shin's are to their right).
        let blank = lines[th + 2].chars().take(80).all(char::is_whitespace);
        assert!(blank, "the seam parts them: {lines:#?}");
        assert!(lines[th + 3].chars().take(80).all(char::is_whitespace), "the blank fade row");
        assert!(lines[th + 4].trim_start().starts_with("• Read("), "{lines:#?}");
        assert!(lines.iter().any(|l| l.trim_start().starts_with("• Bash(")), "{lines:#?}");
        assert!(lines.iter().any(|l| l.contains("⣿ Running command... 2s")), "{lines:#?}");
    }
    // A row the thought does not say still goes out into the page.
    app.live = Some(agy_tools_pane("Tracing where the hand is lowered on the daemon", 200, "..."));
    let lines = lines_of(&cells(&app, 120, 30));
    assert!(lines.iter().any(|l| l.contains("Tracing where the hand")), "{lines:#?}");
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}
