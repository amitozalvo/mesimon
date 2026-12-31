//! A ticket key's tip (T-1576): walked to with `^n`, or under the pointer,
//! a key naming another ticket hangs a small framed box with that ticket's
//! title and column, its notch over the key. The frames the person
//! approved: a frame, a notch, a raised ground, a shadow, the key lit,
//! `enter open` in the edge while walked, `^click open` under the pointer
//! (T-1594).

use super::*;
use mesimon_core::command::{Command, Response};
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

/// The page with the agent's last words naming `words`; T-3's page, with
/// T-1 "Decay treatments" in TODO on the board.
fn app_saying(name: &str, words: &str) -> (App, std::path::PathBuf) {
    let words = format!(
        "{words}\n\nThe rest came later, in the reader.\n\nThe goldens did not move.\n\n\
         Nothing else changed in the keys."
    );
    app_said(name, &words)
}

/// As `app_saying`, the agent's words ending with `words`.
fn app_said(name: &str, words: &str) -> (App, std::path::PathBuf) {
    app_said_on(fixture_archived(), name, words)
}

/// As `app_said`, on `b`.
fn app_said_on(mut b: Board, name: &str, words: &str) -> (App, std::path::PathBuf) {
    let lines = [
        user_line("Where did the order come from?"),
        said_line("The research is at https://mesimon.dev/research for the long version."),
        user_line("And the key?"),
        said_line(words),
    ];
    let jsonl: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let path = write_transcript(name, &jsonl);
    attach_transcript(&mut b, &path);
    let mut app = app_graphite(b);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), live_shot(false)));
    assert!(app.poll_page_transcript(), "the page opens the conversation");
    app.now = || 1_000_000;
    (app, path)
}

/// Where `word` is drawn last: its row and first column (a dialog's words
/// are drawn under the board's, which may say them too).
fn spot(lines: &[String], word: &str) -> (u16, u16) {
    let y = lines.iter().rposition(|l| l.contains(word)).unwrap_or_else(|| panic!("{word}"));
    let x = lines[y][..lines[y].find(word).unwrap()].width() as u16;
    (x, y as u16)
}

/// A frame after the rise has run, so the inks are the ones that hold.
fn risen(app: &mut App, w: u16, h: u16) -> ratatui::buffer::Buffer {
    let _ = cells(app, w, h);
    app.now = || 1_000_000 + 10 * crate::theme::TIP_RISE_MS;
    cells(app, w, h)
}

fn shows_tip(lines: &[String]) -> bool {
    lines.iter().any(|l| l.contains("Decay treatments"))
}

#[test]
fn a_walked_ticket_key_hangs_its_tip() {
    let (mut app, path) = app_saying("tip-walk", "The walk came from T-1, measured since.");
    let rest = render(&app, 120, 30);
    assert!(!shows_tip(&rest), "no tip before the walk:\n{}", rest.join("\n"));
    next_link(&mut app);
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let text = lines.join("\n");
    let (kx, ky) = spot(&lines, "T-1,");
    // The box hangs under the key: its notch in the top edge over the key's
    // middle, the title and the column, the key that opens in its edge.
    assert_eq!(buf[(kx + 1, ky + 1)].symbol(), "┴", "the notch over the key:\n{text}");
    assert_eq!(buf[(kx - 2, ky + 1)].symbol(), "╭", "the frame's corner:\n{text}");
    assert!(lines[ky as usize + 2].contains("│ Decay treatments"), "{text}");
    assert!(lines[ky as usize + 3].contains("TODO"), "the column row:\n{text}");
    assert!(lines[ky as usize + 4].contains("enter open ──╯"), "the keys in its edge:\n{text}");
    // Its ground is the raised surface, its frame a step up from a dialog's.
    let (tx, ty) = spot(&lines, "Decay treatments");
    assert_eq!(buf[(tx, ty)].bg, app.theme.selected_bg.unwrap());
    assert_eq!(buf[(tx, ty)].fg, app.theme.rest.base);
    assert_eq!(buf[(kx - 2, ky + 1)].fg, app.theme.rest.dim1);
    // The shadow: the column right of the box, darker than the page.
    let right = (kx..120).find(|&x| buf[(x, ky + 2)].symbol() == "│" && x > tx).unwrap() + 1;
    assert_eq!(Some(buf[(right, ky + 2)].bg), app.theme.tip_shadow(), "the shadow:\n{text}");
    // The pick keeps its look, and the footer is the pick's.
    assert!(picked_cell(&buf[(kx, ky)], &app.theme), "the key stays picked");
    assert!(lines.last().unwrap().contains("LINK"), "{text}");
    // On to the URL above: the tip goes with the key.
    next_link(&mut app);
    assert!(!shows_tip(&render(&app, 120, 30)), "a URL hangs no tip");
    // Esc lets the pick go, and the tip with it.
    prev_link(&mut app);
    assert!(shows_tip(&render(&app, 120, 30)));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE).unwrap();
    assert!(!shows_tip(&render(&app, 120, 30)), "let go, no tip");
    golden("ticket_link_tip_120x30", &{
        next_link(&mut app);
        render(&app, 120, 30)
    });
    // Enter acts: the flash hangs none, and the page moves as before.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert!(
        !shows_tip(&render(&app, 120, 30))
            || !matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(3))
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

#[test]
fn a_pointed_ticket_key_hangs_its_tip() {
    let (mut app, path) = app_saying("tip-hover", "The walk came from T-1, measured since.");
    let lines = render(&app, 120, 30);
    let (kx, ky) = spot(&lines, "T-1,");
    app.pointer.set(Some((kx + 2, ky)));
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let text = lines.join("\n");
    assert!(shows_tip(&lines), "{text}");
    assert_eq!(buf[(kx + 1, ky + 1)].symbol(), "┴", "{text}");
    assert!(!lines[ky as usize + 4].contains("enter open"), "{text}");
    assert!(lines[ky as usize + 4].contains("^click open ──╯"), "what a click does:\n{text}");
    assert!(!lines.last().unwrap().contains("LINK"), "the footer is the page's:\n{text}");
    // The key is lit: underlined, on the hover ground.
    assert!(buf[(kx, ky)].modifier.contains(Modifier::UNDERLINED));
    assert_eq!(Some(buf[(kx, ky)].bg), app.theme.hover_bg());
    // Nothing recedes under a pointed tip.
    let rest = {
        app.pointer.set(None);
        cells(&app, 120, 30)
    };
    let (qx, qy) = spot(&lines, "Nothing else changed");
    app.pointer.set(Some((kx + 2, ky)));
    let again = cells(&app, 120, 30);
    assert_eq!(again[(qx, qy)].fg, rest[(qx, qy)].fg, "the rest stays as it was");
    // Off the key, gone.
    app.pointer.set(Some((kx + 8, ky)));
    assert!(!shows_tip(&render(&app, 120, 30)));
    golden("ticket_link_tip_hover_120x30", &{
        app.pointer.set(Some((kx + 1, ky)));
        render(&app, 120, 30)
    });
    // The mouse off: no tip.
    app.prefs.mouse = false;
    assert!(!shows_tip(&render(&app, 120, 30)));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

pub(super) fn mouse_press(app: &mut App, button: MouseButton, mods: KeyModifiers, at: (u16, u16)) {
    for kind in [MouseEventKind::Down(button), MouseEventKind::Up(button)] {
        let ev = MouseEvent { kind, column: at.0, row: at.1, modifiers: mods };
        app.on_mouse(ev).expect("mouse");
    }
}

#[test]
fn chord_guard_no_pointed_link_through_the_note_dialog() {
    for mods in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
        let mut app = app_noted_at(3);
        app.remember_note(ulid_n(91), 1, Some("See T-1, then return.".into()));
        let at = spot(&render(&app, 120, 30), "T-1,");
        app.pointer.set(Some(at));
        assert!(shows_tip(&render(&app, 120, 30)));
        press(&mut app, 'd');
        let rows = render(&app, 120, 30);
        assert!(rows.join("\n").contains("DELETE NOTE"));
        assert!(!shows_tip(&rows));
        mouse_press(&mut app, MouseButton::Left, mods, at);
        assert_eq!(app.ticket_page(), Some(ulid_n(3)));
        assert!(app.deleting_note().is_none());
        press(&mut app, 'd');
        assert!(app.deleting_note().is_some());
        assert_eq!(app.board.ticket(ulid_n(3)).unwrap().notes.len(), 2);
    }
}

#[test]
fn chord_guard_only_its_own_drawn_hint_can_confirm() {
    use MouseEventKind::{Down, Drag, Up};
    let mut app = app_noted_at(3);
    let old = spot(&render(&app, 120, 30), "d delete note");
    press(&mut app, 'd');
    click(&mut app, old);
    assert!(app.deleting_note().is_none());
    assert_eq!(app.board.ticket(ulid_n(3)).unwrap().notes.len(), 2);

    let mut app = app_graphite(fixture_archived());
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    let ticket = app.selected_ticket().unwrap().id;
    for drag in [true, false] {
        press(&mut app, 'd');
        app.status.clear();
        let hint = spot(&render(&app, 120, 30), "d delete ticket");
        mouse(&mut app, Down(MouseButton::Left), hint);
        assert!(app.doomed(ticket));
        if drag {
            mouse(&mut app, Drag(MouseButton::Left), hint);
            assert!(!app.doomed(ticket));
        }
        mouse(&mut app, Up(MouseButton::Left), hint);
        assert_eq!(app.board.ticket(ticket).is_some(), drag);
    }
}

#[test]
fn chord_guard_press_in_dialog_or_drag_cancels_before_release() {
    use MouseEventKind::{Down, Drag, Up};
    for kind in [Down(MouseButton::Left), Down(MouseButton::Right), Drag(MouseButton::Left)] {
        let mut app = app_noted_at(3);
        press(&mut app, 'd');
        let at = spot(&render(&app, 120, 30), "any other key cancels");
        mouse(&mut app, kind, at);
        assert!(app.deleting_note().is_none(), "{kind:?}");
        mouse(&mut app, Up(MouseButton::Left), at);
        press(&mut app, 'd');
        assert!(app.deleting_note().is_some());
        assert_eq!(app.board.ticket(ulid_n(3)).unwrap().notes.len(), 2);
    }
}

/// T-1594: a ctrl+click on the key under the pointer opens its ticket, as
/// Enter on a walked key does; a plain click still opens nothing (it may
/// start a selection), and a ctrl+click off the key opens nothing either.
/// macOS may turn a ctrl+click into a right one, and Alt is taken too.
#[test]
fn a_ctrl_click_on_a_pointed_key_opens_its_ticket() {
    let page = |app: &App| match app.screen {
        Screen::Ticket { ticket, .. } => Some(ticket),
        _ => None,
    };
    for (button, mods) in [
        (MouseButton::Left, KeyModifiers::CONTROL),
        (MouseButton::Right, KeyModifiers::CONTROL),
        (MouseButton::Left, KeyModifiers::ALT),
    ] {
        let (mut app, path) = app_saying("tip-click", "The walk came from T-1, measured since.");
        let lines = render(&app, 120, 30);
        let (kx, ky) = spot(&lines, "T-1,");
        // Off the key: nothing hangs, so nothing opens.
        app.pointer.set(Some((kx + 8, ky)));
        let _ = render(&app, 120, 30);
        mouse_press(&mut app, button, mods, (kx + 8, ky));
        assert_eq!(page(&app), Some(ulid_n(3)), "off the key");
        // A plain click on the key opens nothing.
        app.pointer.set(Some((kx + 1, ky)));
        assert!(shows_tip(&render(&app, 120, 30)));
        mouse_press(&mut app, MouseButton::Left, KeyModifiers::NONE, (kx + 1, ky));
        assert_eq!(page(&app), Some(ulid_n(3)), "a plain click");
        // With the modifier: T-1's page.
        let _ = render(&app, 120, 30);
        mouse_press(&mut app, button, mods, (kx + 1, ky));
        assert_eq!(page(&app), Some(ulid_n(1)), "{button:?} {mods:?}");
        assert!(app.selection.get().is_none());
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }
}

/// The page's ask field, open on T-3 and holding `words` typed into it.
fn ask_open(app: &mut App, words: &str) {
    app.mode = Mode::Input {
        purpose: InputPurpose::Prompt {
            draft_id: ulid::Ulid::new(),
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
        buffer: crate::text::EditBuffer::new(mesimon_core::command::PROMPT_MAX_BYTES),
    };
    for c in words.chars() {
        app.handle_key(KeyCode::Char(c), KeyModifiers::NONE).unwrap();
    }
    assert_eq!(asked_words(app).as_deref(), Some(words), "the field is open: {:?}", app.mode);
}

fn asked_words(app: &App) -> Option<String> {
    match &app.mode {
        Mode::Input {
            purpose: InputPurpose::Prompt { target: crate::app::AskTarget::Ticket(t), .. },
            buffer,
        } if *t == ulid_n(3) => Some(buffer.as_str().to_string()),
        _ => None,
    }
}

/// T-1655: the page's ask field open, the conversation above it is still
/// read, so the key under the pointer still hangs its tip; typing goes on
/// into the field under it, and help or a selection still takes the tip.
#[test]
fn a_pointed_key_hangs_its_tip_while_the_ask_field_is_open() {
    let (mut app, path) = app_saying("tip-ask", "The walk came from T-1, measured since.");
    ask_open(&mut app, "ok");
    let lines = render(&app, 120, 30);
    let (kx, ky) = spot(&lines, "T-1,");
    app.pointer.set(Some((kx + 2, ky)));
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let text = lines.join("\n");
    assert!(shows_tip(&lines), "{text}");
    assert!(lines[ky as usize + 4].contains("^click open"), "{text}");
    // Keys still type into the field, the tip staying.
    app.handle_key(KeyCode::Char('!'), KeyModifiers::NONE).unwrap();
    assert_eq!(asked_words(&app).as_deref(), Some("ok!"));
    let lines = render(&app, 120, 30);
    assert!(shows_tip(&lines), "{}", lines.join("\n"));
    // The field's own row hangs none.
    let (fx, fy) = spot(&lines, "ok!");
    app.pointer.set(Some((fx + 1, fy)));
    assert!(!shows_tip(&render(&app, 120, 30)));
    // Help over the page takes it.
    app.pointer.set(Some((kx + 2, ky)));
    app.help = true;
    assert!(!shows_tip(&render(&app, 120, 30)), "help");
    app.help = false;
    // So does a selection.
    app.selection.set(Some(((kx, ky), (kx + 6, ky))));
    assert!(!shows_tip(&render(&app, 120, 30)), "a selection");
    app.selection.set(None);
    assert!(shows_tip(&render(&app, 120, 30)));
    // Another input over the page (a rename) is not the page's field: none.
    app.mode = Mode::Input {
        purpose: InputPurpose::Rename { id: ulid_n(3), original: String::new() },
        buffer: crate::text::EditBuffer::new(200),
    };
    assert!(!shows_tip(&render(&app, 120, 30)), "a rename");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1655: a ctrl+click on a key above the open ask field opens its
/// ticket, and the field's words are kept for the page, as `^]` keeps them.
#[test]
fn a_ctrl_click_over_the_ask_field_keeps_its_words() {
    let (mut app, path) = app_saying("tip-ask-click", "The walk came from T-1, measured since.");
    ask_open(&mut app, "half said");
    let lines = render(&app, 120, 30);
    let (kx, ky) = spot(&lines, "T-1,");
    app.pointer.set(Some((kx + 1, ky)));
    assert!(shows_tip(&render(&app, 120, 30)));
    mouse_press(&mut app, MouseButton::Left, KeyModifiers::CONTROL, (kx + 1, ky));
    assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(1)));
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.page_draft(ulid_n(3)), Some("half said"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The hover reads a key as the link finder does: a key inside a longer
/// word is no key, and neither is the page's own, nor one no ticket wears.
#[test]
fn a_key_inside_another_word_hangs_no_tip() {
    let words = "Seen: MESIMON_TICKET=T-1 jira:T-1 T-1s msmn/T-1-x ?id=T-1 T-3 T-999 (T-1)";
    let (mut app, path) = app_saying("tip-words", words);
    let lines = render(&app, 120, 30);
    let row = lines.iter().position(|l| l.contains("Seen:")).unwrap();
    let line = &lines[row];
    let at = |needle: &str, off: usize| (line.find(needle).unwrap() + off) as u16;
    for (needle, off) in [
        ("MESIMON_TICKET", 15),
        ("jira:", 5),
        ("T-1s", 1),
        ("msmn/", 6),
        ("?id=", 4),
        ("T-3", 0),
        ("T-999", 0),
    ] {
        app.pointer.set(Some((at(needle, off), row as u16)));
        let text = render(&app, 120, 30);
        assert!(!shows_tip(&text), "{needle}: no tip\n{}", text.join("\n"));
    }
    app.pointer.set(Some((at("(T-1)", 1), row as u16)));
    assert!(shows_tip(&render(&app, 120, 30)), "a bracketed key is a key");
    // Nothing over the words hangs one: a selection, the help, a chord.
    app.selection.set(Some(((0, 0), (3, 0))));
    assert!(!shows_tip(&render(&app, 120, 30)), "a selection");
    app.selection.set(None);
    app.help = true;
    assert!(!shows_tip(&render(&app, 120, 30)), "the help");
    app.help = false;
    assert!(shows_tip(&render(&app, 120, 30)));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// A key on the conversation's last row hangs its tip above, the notch in
/// the bottom edge, and casts no shadow on the key's row.
#[test]
fn a_key_on_the_last_row_hangs_its_tip_above() {
    let (mut app, path) = app_said("tip-above", "The walk came from T-1, measured since.");
    let _ = cells(&app, 120, 30);
    next_link(&mut app);
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let text = lines.join("\n");
    let (kx, ky) = spot(&lines, "T-1,");
    assert_eq!(buf[(kx + 1, ky - 1)].symbol(), "┬", "the notch under the box:\n{text}");
    assert!(lines[ky as usize - 3].contains("│ Decay treatments"), "{text}");
    assert!(
        lines[ky as usize - 1].contains(" enter open "),
        "the keys stay with the notch:\n{text}"
    );
    let edge = &lines[ky as usize - 1];
    let (n, k) = (edge.find('┬').unwrap(), edge.find("enter open").unwrap());
    assert!(n + 3 <= k || k + 12 <= n, "the keys stand clear of the notch:\n{text}");
    for x in 0..120 {
        assert_ne!(Some(buf[(x, ky)].bg), app.theme.tip_shadow(), "no shadow on the key's row");
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// An archived ticket is off the board until the archive is held (the
/// snapshot carries none): its key is no link and hangs no tip, as `^n`
/// skips it. Where the archive is laid in, the tip says `archived` in place
/// of a column.
#[test]
fn an_archived_tickets_tip_says_archived_where_the_archive_is_held() {
    let (app, path) = app_saying("tip-archived", "It replaced T-7, long gone.");
    assert!(app.board.ticket_by_key("T-7").is_none(), "the snapshot holds no archive");
    assert!(!point(&app, "T-7,", 0).join("\n").contains("Painted accent bar"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    // The archive laid into the board before the words are laid out: the
    // key resolves, as the walk's does, and its tip says so.
    let (mut app, path) = app_saying("tip-archived-held", "It replaced T-7, long gone.");
    let t7 = fixture_archived().tickets.into_iter().find(|t| t.id == ulid_n(7)).unwrap();
    std::sync::Arc::make_mut(&mut app.board).tickets.push(t7);
    app.page_messages.borrow_mut().clear();
    app.page_composed.borrow_mut().clear();
    let lines = point(&app, "T-7,", 0);
    let text = lines.join("\n");
    let (_, ky) = spot(&lines, "T-7,");
    assert!(text.contains("│ Painted accent bar"), "{text}");
    assert!(lines[ky as usize + 3].contains("archived"), "{text}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// On mono and the profiles with no raised ground the box is carried by its
/// frame: no SGR 7 on it, no shadow; the 16-colour one keeps its ground.
#[test]
fn a_tip_on_every_profile_keeps_the_colour_laws() {
    for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Mono] {
        let (mut app, path) = app_saying(&format!("tip-{profile:?}"), "From T-1, as measured.");
        app.theme = Theme::new(Flavor::Graphite, profile);
        let lines = render(&app, 120, 30);
        let (kx, ky) = spot(&lines, "T-1,");
        app.pointer.set(Some((kx, ky)));
        let buf = risen(&mut app, 120, 30);
        let lines = lines_of(&buf);
        let text = lines.join("\n");
        assert!(shows_tip(&lines), "{profile:?}\n{text}");
        let corner = if profile == Profile::Mono { "+" } else { "╭" };
        assert_eq!(buf[(kx.saturating_sub(2), ky + 1)].symbol(), corner, "{profile:?}\n{text}");
        let (tx, ty) = spot(&lines, "Decay treatments");
        for x in kx.saturating_sub(2)..tx + 20 {
            for y in ky + 1..ky + 5 {
                let cell = &buf[(x, y)];
                assert!(!cell.modifier.contains(Modifier::REVERSED), "{profile:?} {x},{y}");
                for c in [cell.fg, cell.bg] {
                    assert!(
                        c == Color::Reset || (c != app.theme.attn && c != app.theme.err),
                        "no saturated ink in the tip ({profile:?} {x},{y})"
                    );
                }
            }
        }
        let shadowed = buf.content().iter().any(|c| Some(c.bg) == app.theme.tip_shadow());
        let has_shadow = matches!(profile, Profile::TrueColor | Profile::Ansi256);
        assert_eq!(shadowed && app.theme.tip_shadow().is_some(), has_shadow, "{profile:?}");
        assert_eq!(app.theme.tip_shadow().is_some(), has_shadow, "{profile:?}");
        let _ = ty;
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }
}

/// T-1834 review: an archived ticket the board holds (a laid-in archive,
/// a kept pane) has no card, so its tip wears no glyph, not even a woken
/// snooze's or a waiting session's needs-you `!`: its title and `archived`
/// as they were, unindented, and no cell in the saturated colour.
#[test]
fn an_archived_ticket_on_the_board_tips_no_glyph() {
    let (mut app, path) = app_saying("tip-archived-woke", "It replaced T-7, long gone.");
    let mut t7 = fixture_archived().tickets.into_iter().find(|t| t.id == ulid_n(7)).unwrap();
    t7.woke_at = Some("@100".into());
    let board = std::sync::Arc::make_mut(&mut app.board);
    board.tickets.push(t7);
    let mut waiting = session(
        72,
        ulid_n(7),
        SessionKind::Claude,
        SessionState::RequiresAction { reason: Reason::Permission },
    );
    waiting.waiting_since = Some(1);
    board.sessions.push(waiting);
    app.page_messages.borrow_mut().clear();
    app.page_composed.borrow_mut().clear();
    let lines = render(&app, 120, 30);
    let (kx, ky) = spot(&lines, "T-7,");
    app.pointer.set(Some((kx, ky)));
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let text = lines.join("\n");
    assert!(text.contains("│ Painted accent bar"), "{text}");
    assert!(text.contains("│ archived "), "unindented, no tier\n{text}");
    let (tx, ty) = spot(&lines, "Painted accent bar");
    for y in ty - 1..ty + 3 {
        for x in tx.saturating_sub(4)..tx + 30 {
            assert_ne!(buf[(x, y)].fg, app.theme.attn, "a saturated cell at {x},{y}\n{text}");
        }
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1834: the tip names the state glyph its ticket's card wears, before
/// the title in the card's own ink as the card draws it, the column row
/// standing in under the title's words, and the tier its agent runs on. A
/// ticket with no agent names neither; needs-you's `!` is the one cell in
/// the saturated colour, as on its card.
#[test]
fn a_tip_names_the_cards_glyph_and_tier() {
    use crate::glyphs::Register;
    let words = "Compare T-4, T-5, T-6 and T-1, as measured.";
    for waiting in [false, true] {
        // T-5 runs on a board tier of its own, named unlike its provider,
        // a control in its name (T-1834 review): the tip names the tier,
        // scrubbed.
        let mut b = fixture(waiting);
        b.tiers.push(mesimon_core::tier::Tier {
            id: "01OPUS".into(),
            name: "op\u{7}us".into(),
            provider: mesimon_core::board::AgentProvider::ClaudeCode,
            model: "opus".into(),
            effort: mesimon_core::tier::Effort::High,
            description: String::new(),
        });
        b.tickets.iter_mut().find(|t| t.id == ulid_n(5)).unwrap().tier = Some("01OPUS".into());
        let (mut app, path) = app_said_on(b, "tip-glyph", words);
        // The title row, the column row and the title row's first cell.
        let tip_rows = |app: &mut App, key: &str| {
            // Each tip rises from its own first frame.
            app.now = || 1_000_000;
            let lines = render(app, 120, 30);
            let (kx, ky) = spot(&lines, key);
            app.pointer.set(Some((kx, ky)));
            let buf = risen(app, 120, 30);
            let lines = lines_of(&buf);
            // The column row is the box's last row of words, over its edge,
            // whichever way the box hangs; each title here is one row.
            let y = lines
                .iter()
                .position(|l| l.contains("^click open"))
                .unwrap_or_else(|| panic!("{key}: no tip\n{}", lines.join("\n")))
                as u16
                - 1;
            let (title, column) = (lines[y as usize - 1].clone(), lines[y as usize].clone());
            let x = title[..title.find("│ ").expect("the frame")].width() as u16 + 2;
            (title, column, buf[(x, y - 1)].clone(), lines.join("\n"))
        };
        let ink = |app: &App, reg| super::super::card::register_style(&app.theme, reg).fg.unwrap();
        // Working: the card's spinner, grey, before the title; under it the
        // column and the tier, standing in by the glyph's cells.
        let (title, column, glyph, text) = tip_rows(&mut app, "T-4,");
        if waiting {
            assert_eq!(glyph.symbol(), "!", "{text}");
            assert_eq!(glyph.fg, app.theme.attn, "needs-you's own ink\n{text}");
        } else {
            assert!("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏".contains(glyph.symbol()), "{text}");
            assert_eq!(glyph.fg, ink(&app, Register::Grey), "{text}");
        }
        assert!(title.contains(&format!("│ {} Adopt drawer import", glyph.symbol())), "{title}");
        assert!(column.contains("│   IN PROGRESS") && column.contains(" ∙ claude "), "{column}");
        // Finished and seen: the thin check, grey, as its resting card.
        let (title, column, glyph, text) = tip_rows(&mut app, "T-5,");
        assert_eq!(glyph.symbol(), "✓", "{text}");
        assert_eq!(glyph.fg, ink(&app, Register::Grey), "{text}");
        assert!(title.contains("│ ✓ Grapheme truncation"), "{title}");
        assert!(column.contains("│   REVIEW") && column.contains(" ∙ opus "), "{column}");
        assert!(!column.contains("claude") && !column.contains('\u{7}'), "{column}");
        // Failed: the card's `x` in its error ink.
        let (title, _, glyph, text) = tip_rows(&mut app, "T-6 and");
        assert_eq!(glyph.symbol(), "x", "{text}");
        assert_eq!(glyph.fg, ink(&app, Register::Err), "{text}");
        assert!(title.contains("│ x Flaky e2e on runner"), "{title}");
        // No agent: the title and the column as they were, no glyph, no tier.
        let (title, column, glyph, text) = tip_rows(&mut app, "T-1,");
        assert_eq!(glyph.symbol(), "D", "the title opens the row\n{text}");
        assert!(title.contains("│ Decay treatments"), "{title}");
        assert!(column.contains("│ TODO") && !column.contains('∙'), "{column}");
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }
}

/// The rise: the first frame of a tip is the receded ink, a later one the
/// full; with motion off there is no rise and no fast frame is asked.
#[test]
fn a_tip_rises_then_holds_and_motion_off_shows_it_at_once() {
    let (mut app, path) = app_saying("tip-rise", "The walk came from T-1, measured since.");
    let lines = render(&app, 120, 30);
    let (kx, ky) = spot(&lines, "T-1,");
    app.pointer.set(Some((kx, ky)));
    let first = cells(&app, 120, 30);
    let (tx, ty) = spot(&lines_of(&first), "Decay treatments");
    assert!(app.tip_rising(), "the rise asks for frames");
    assert_ne!(first[(tx, ty)].fg, app.theme.rest.base, "it starts receded");
    let held = risen(&mut app, 120, 30);
    assert_eq!(held[(tx, ty)].fg, app.theme.rest.base, "and holds at full ink");
    assert!(!app.tip_rising());
    // Off the key and back with motion off: full at once, no frames asked.
    app.pointer.set(None);
    let _ = cells(&app, 120, 30);
    app.prefs.crown_lightning = false;
    app.pointer.set(Some((kx, ky)));
    let at_once = cells(&app, 120, 30);
    assert_eq!(at_once[(tx, ty)].fg, app.theme.rest.base);
    assert!(!app.tip_rising());
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The small page, full screen (T-2180): the tip hangs inside the
/// conversation's words and the footer stays clear.
#[test]
fn a_tip_on_a_small_page_stays_in_the_conversation() {
    let (mut app, path) = app_saying(
        "tip-narrow",
        "The walk came from T-1, and the bottom-up order came later, as the notes say.",
    );
    let _ = cells(&app, 80, 24);
    next_link(&mut app);
    let lines = lines_of(&risen(&mut app, 80, 24));
    let text = lines.join("\n");
    assert!(shows_tip(&lines), "{text}");
    let foot = lines.last().unwrap();
    assert!(foot.contains("LINK"), "{text}");
    assert!(!foot.contains('╯') && !foot.contains('│'), "the footer is never covered:\n{text}");
    golden("ticket_link_tip_80x24", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The reader with `body` as a note of T-3's, on the board (a dialog) or
/// on the ticket page (the whole screen).
fn reader_on(purpose: crate::app::EditorPurpose, body: &str, page: bool) -> App {
    let mut app = app_graphite(fixture(false));
    app.cursor_col = 1;
    if page {
        app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    }
    let mut ed = editor_on(purpose, "Fix OSC-11 detection", body);
    ed.reader = Some(crate::app::Reader::default());
    ed.reading = true;
    app.mode = Mode::Editor(ed);
    app.now = || 1_000_000;
    app
}

fn note_of(ticket: u128) -> crate::app::EditorPurpose {
    crate::app::EditorPurpose::Note { ticket: ulid_n(ticket), note: Some(ulid_n(90)) }
}

fn check_possessive_tip(app: &mut App, word: &str, w: u16, h: u16) {
    let tip = |lines: &[String]| lines.iter().any(|line| line.contains("│ Decay treatments"));
    let (x, y) = spot(&render(app, w, h), word);
    for off in 0..5 {
        app.pointer.set(Some((x + off, y)));
        assert_eq!(tip(&render(app, w, h)), off < 3, "{word}, hover cell {off}");
    }
    app.pointer.set(None);
    next_link(app);
    let buf = risen(app, w, h);
    let lines = lines_of(&buf);
    assert!(tip(&lines), "walking {word}:\n{}", lines.join("\n"));
    let (x, y) = spot(&lines, word);
    for off in 0..5 {
        assert_eq!(picked_cell(&buf[(x + off, y)], &app.theme), off < 3, "{word}, walk cell {off}");
    }
}

#[test]
fn possessive_ticket_keys_on_the_page() {
    for (w, h) in [(120, 30), (80, 24)] {
        let (mut app, path) = app_saying("possessive-page", "See T-1’s branch.");
        check_possessive_tip(&mut app, "T-1’s", w, h);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

#[test]
fn possessive_ticket_keys_in_the_note_reader() {
    for page in [false, true] {
        let mut app = reader_on(note_of(3), "See T-1’s branch.", page);
        check_possessive_tip(&mut app, "T-1’s", 120, 30);
    }
}

/// Point at the last place `word` is drawn, `off` cells in; the frame.
fn point(app: &App, word: &str, off: u16) -> Vec<String> {
    let lines = render(app, 120, 30);
    let (x, y) = spot(&lines, word);
    app.pointer.set(Some((x + off, y)));
    render(app, 120, 30)
}

/// The review's first blocker: the hover reads the link the renderer
/// resolved, never the letters. A label is its target's (`[T-1](T-2)` is
/// T-2's), a key glued to a wide letter is no key, and a long token wrapped
/// onto a row that ends in a key's letters is no key either.
#[test]
fn the_hover_reads_the_resolved_link_not_the_letters() {
    let (app, path) = app_saying("tip-label", "See [T-1](T-2) for the validator.");
    let lines = point(&app, "T-1 T-2", 1);
    let text = lines.join("\n");
    assert!(text.contains("│ Keymap validator"), "the label is T-2's:\n{text}");
    assert!(!shows_tip(&lines), "{text}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));

    let (app, path) = app_saying("tip-cjk", "Seen as 界T-1 in the log.");
    let lines = point(&app, "T-1 in", 0);
    assert!(!shows_tip(&lines), "a key glued to a wide letter:\n{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));

    let long = format!("Path {}T-1 ends here.", "a".repeat(84));
    let (app, path) = app_saying("tip-wrapped", &long);
    let lines = render(&app, 120, 30);
    // Hard-split: the token's tail opens the next row with a key's letters.
    let row = lines
        .iter()
        .position(|l| l.trim_start().starts_with("T-1 ends"))
        .unwrap_or_else(|| panic!("{}", lines.join("\n")));
    let x = lines[row].find("T-1").unwrap() as u16;
    app.pointer.set(Some((x, row as u16)));
    let lines = render(&app, 120, 30);
    assert!(!shows_tip(&lines), "a wrapped lookalike:\n{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The walk's tip hangs from one place the key is written, the first, with
/// the notch over it, not between two.
#[test]
fn a_walked_key_written_twice_hangs_from_the_first() {
    let (mut app, path) = app_saying("tip-twice", "T-1 follows T-1 here.");
    let _ = cells(&app, 120, 30);
    next_link(&mut app);
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let text = lines.join("\n");
    let y = lines.iter().position(|l| l.contains("T-1 follows T-1")).expect("the row") as u16;
    let x = lines[y as usize].find("T-1").unwrap() as u16;
    assert_eq!(buf[(x + 1, y + 1)].symbol(), "┴", "the notch over the first key:\n{text}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The review's second blocker: a one-line note's tip has the reader's
/// whole body to hang in, on the board's dialog and on the page.
#[test]
fn a_one_line_notes_key_hangs_its_tip_in_the_reader() {
    for page in [false, true] {
        let app = reader_on(note_of(3), "See T-1", page);
        let lines = point(&app, "See T-1", 4);
        assert!(shows_tip(&lines), "page {page}:\n{}", lines.join("\n"));
    }
}

/// A crown's playbook in the reader excludes its own ticket, as `^n` does.
#[test]
fn a_crown_playbook_reader_excludes_its_own_ticket() {
    let crown = |ticket: Option<ulid::Ulid>| crate::app::EditorPurpose::CrownDoc {
        ticket,
        scope: mesimon_core::command::CrownScope::Board,
        from_playbook: None,
    };
    let app = reader_on(crown(Some(ulid_n(1))), "See T-1 and T-2 next.", true);
    assert!(!shows_tip(&point(&app, "T-1 and", 0)), "its own ticket");
    let lines = point(&app, "T-2 next", 0);
    assert!(lines.join("\n").contains("│ Keymap validator"), "{}", lines.join("\n"));
}

/// The review's fifth blocker: a column name is a person's words, scrubbed
/// as the title is before it is drawn.
#[test]
fn a_tips_column_is_scrubbed() {
    let (mut app, path) = app_saying("tip-column", "The walk came from T-1, measured since.");
    let t1 = std::sync::Arc::make_mut(&mut app.board).ticket_mut(ulid_n(1)).unwrap();
    t1.column = "re\u{7}vi\u{1b}ew\u{2500}".into();
    let lines = point(&app, "T-1,", 0);
    let text = lines.join("\n");
    assert!(text.contains("│ REVIEW for"), "{text}");
    assert!(!text.contains('\u{7}') && !text.contains('\u{1b}'), "{text:?}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// The review's sixth blocker: a 256-colour light ground in the colour cube
/// (Solarized's 230) casts a shadow a step darker; 16-colour and mono none.
#[test]
fn a_256_colour_cube_ground_casts_a_shadow() {
    use ratatui::style::Color;
    for flavor in [Flavor::Solarized, Flavor::GruvboxLight, Flavor::Graphite] {
        let theme = Theme::new(flavor, Profile::Ansi256);
        let shadow = theme.tip_shadow();
        assert!(shadow.is_some(), "{flavor:?}");
        assert_ne!(shadow, theme.bg, "{flavor:?}: darker than the ground");
    }
    assert_eq!(
        Theme::new(Flavor::Solarized, Profile::Ansi256).tip_shadow(),
        Some(Color::Indexed(187))
    );
    for profile in [Profile::Ansi16, Profile::Mono] {
        for flavor in [Flavor::Solarized, Flavor::Graphite] {
            assert_eq!(Theme::new(flavor, profile).tip_shadow(), None, "{flavor:?} {profile:?}");
        }
    }
}

/// Round 2, first: the mark carries the key as the link finder spelled it.
/// `T-01` is not T-1's key (the walk does not resolve it), and a key past
/// any 16-bit number still tips.
#[test]
fn the_mark_carries_the_key_as_spelled() {
    let (app, path) = app_saying("tip-zero", "See T-01 here, then T-1 there.");
    assert!(!shows_tip(&point(&app, "T-01 here", 1)), "T-01 is not T-1");
    assert!(shows_tip(&point(&app, "T-1 there", 1)), "the control: T-1 tips");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));

    let (mut app, path) = app_saying("tip-big", "See T-65536 here.");
    std::sync::Arc::make_mut(&mut app.board).ticket_mut(ulid_n(2)).unwrap().short_key =
        "T-65536".into();
    let lines = point(&app, "T-65536 here", 2);
    assert!(lines.join("\n").contains("│ Keymap validator"), "{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 2, second: a shell fence's rows are commands; a key in one is the
/// command's argument and hangs no tip. The same row in a text fence does.
#[test]
fn a_key_in_a_command_hangs_no_tip() {
    let (app, path) = app_saying("tip-bash", "Run this:\n\n```bash\necho T-1 done\n```");
    assert!(!shows_tip(&point(&app, "T-1 done", 0)), "a command's argument");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    let (app, path) = app_saying("tip-text", "Read this:\n\n```text\nsee T-1 done\n```");
    assert!(shows_tip(&point(&app, "T-1 done", 0)), "the control: a text fence's key tips");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 2, third: both cells of a wide label letter are the link's.
#[test]
fn both_cells_of_a_wide_label_hang_the_tip() {
    let (app, path) = app_saying("tip-wide", "See [界](T-2) for it.");
    for off in [0, 1] {
        let lines = point(&app, "界", off);
        assert!(
            lines.join("\n").contains("│ Keymap validator"),
            "cell {off}:\n{}",
            lines.join("\n")
        );
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 2, fourth: two occurrences side by side stay two; the blank
/// between them is no one's, and each hangs its tip over itself.
#[test]
fn adjacent_occurrences_stay_apart() {
    let (mut app, path) = app_saying("tip-adjacent", "Then T-1 T-1 again.");
    assert!(!shows_tip(&point(&app, "T-1 T-1", 3)), "the blank between them");
    let buf = {
        let lines = render(&app, 120, 30);
        let (x, y) = spot(&lines, "T-1 T-1");
        app.pointer.set(Some((x + 5, y)));
        let buf = cells(&app, 120, 30);
        assert_eq!(
            buf[(x + 5, y + 1)].symbol(),
            "┴",
            "over the second:\n{}",
            lines_of(&buf).join("\n")
        );
        buf
    };
    let _ = buf;
    app.pointer.set(None);
    let _ = cells(&app, 120, 30);
    next_link(&mut app);
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let (x, y) = spot(&lines, "T-1 T-1");
    assert_eq!(buf[(x + 1, y + 1)].symbol(), "┴", "walked, over the first:\n{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 2, fifth: a short title's walked box hung below keeps ` enter open `
/// in its lower edge.
#[test]
fn a_short_titles_walked_tip_below_keeps_its_keys() {
    let (mut app, path) = app_saying("tip-short", "The walk came from T-1, measured since.");
    std::sync::Arc::make_mut(&mut app.board).ticket_mut(ulid_n(1)).unwrap().title = "T".into();
    let _ = cells(&app, 120, 30);
    next_link(&mut app);
    let lines = lines_of(&risen(&mut app, 120, 30));
    let (_, ky) = spot(&lines, "T-1,");
    let text = lines.join("\n");
    assert!(lines[ky as usize + 2].contains("│ T "), "the short title:\n{text}");
    assert!(lines[ky as usize + 4].contains("╰─ enter open ──╯"), "the lower edge:\n{text}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 2, sixth: a dark 256-colour ground at the ramp's second step (233:
/// Green, Rosé, Ice) steps to its floor, 232, never to the cube's white.
#[test]
fn a_dark_256_colour_ground_steps_to_the_ramps_floor() {
    use ratatui::style::Color;
    for flavor in [Flavor::Green, Flavor::Rose, Flavor::Ice] {
        let theme = Theme::new(flavor, Profile::Ansi256);
        assert_eq!(theme.bg, Some(Color::Indexed(233)), "{flavor:?}");
        assert_eq!(theme.tip_shadow(), Some(Color::Indexed(232)), "{flavor:?}");
    }
}

/// Round 3, first: nothing a render marks is held after it, so no number of
/// keys rendered before can leave a later key without its tip. Seventy
/// thousand distinct keys go through the renderer first (past any 16-bit
/// table), then a key first seen after them still tips, and a mark is the
/// same for the same spelling in every render.
#[test]
fn no_number_of_rendered_keys_exhausts_the_hover() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    for chunk in 0..7 {
        let words: Vec<String> =
            (0..10_000).map(|i| format!("T-{}", 100_000 + chunk * 10_000 + i)).collect();
        let _ = crate::rich::render_all(&words.join(" "), 120, &theme, crate::rich::Newline::Space);
    }
    // A key no other test renders, first seen after all of those: a table
    // filled by them would have no room left for it.
    let (mut app, path) = app_saying("tip-many", "Then T-987654321, after them all.");
    std::sync::Arc::make_mut(&mut app.board).ticket_mut(ulid_n(2)).unwrap().short_key =
        "T-987654321".into();
    app.page_messages.borrow_mut().clear();
    app.page_composed.borrow_mut().clear();
    let lines = point(&app, "T-987654321,", 2);
    assert!(lines.join("\n").contains("│ Keymap validator"), "{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 3, second: two links that touch are two runs, each tipping over
/// itself.
#[test]
fn touching_links_stay_two() {
    let (app, path) = app_saying("tip-flush", "Twice [T-1](T-1)[T-1](T-1) here.");
    let lines = render(&app, 120, 30);
    let (x, y) = spot(&lines, "T-1T-1");
    for (cell, notch) in [(x, x + 1), (x + 4, x + 4)] {
        app.pointer.set(Some((cell, y)));
        let buf = cells(&app, 120, 30);
        let text = lines_of(&buf).join("\n");
        assert_eq!(buf[(notch, y + 1)].symbol(), "┴", "pointer at {cell}:\n{text}");
        assert!(shows_tip(&lines_of(&buf)), "{text}");
    }
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 3, third: a label's words in two weights are one link, and the
/// blank between them is the link's.
#[test]
fn a_mixed_weight_labels_blank_is_the_links() {
    let (app, path) = app_saying("tip-mixed", "See [fix **this now**](T-2) soon.");
    let lines = point(&app, "fix this now", 3);
    assert!(lines.join("\n").contains("│ Keymap validator"), "{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 3, fourth: a code span split around its keys keeps its ground on
/// the blank between them, and the blank tips nothing.
#[test]
fn a_code_spans_blank_keeps_its_ground() {
    let (app, path) = app_saying("tip-code", "Run `T-1 T-1` twice.");
    let lines = render(&app, 120, 30);
    let (x, y) = spot(&lines, "T-1 T-1");
    let buf = cells(&app, 120, 30);
    assert_ne!(buf[(x, y)].bg, buf[(x - 2, y)].bg, "the span wears a ground");
    assert_eq!(buf[(x + 3, y)].bg, buf[(x, y)].bg, "and so does its blank");
    app.pointer.set(Some((x + 3, y)));
    assert!(!shows_tip(&render(&app, 120, 30)), "the blank tips nothing");
    app.pointer.set(Some((x + 4, y)));
    assert!(shows_tip(&render(&app, 120, 30)), "its keys do");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 4, first: a mark names its key exactly, by its place in the
/// layout's own table. `T-378` and `T-731` shared a 16-bit hash: with only
/// T-378 on the board, T-731 showed T-378's title; with both, neither
/// tipped. Each now hangs its own, and the absent one none.
#[test]
fn keys_that_shared_a_hash_each_hang_their_own() {
    let rekey = |app: &mut App, n: u128, key: &str| {
        std::sync::Arc::make_mut(&mut app.board).ticket_mut(ulid_n(n)).unwrap().short_key =
            key.into();
    };
    let (mut app, path) = app_saying("tip-hash-one", "See T-731 here and T-378 there.");
    rekey(&mut app, 2, "T-378");
    assert!(!point(&app, "T-731 here", 1).join("\n").contains("Keymap validator"), "absent");
    let lines = point(&app, "T-378 there", 1);
    assert!(lines.join("\n").contains("│ Keymap validator"), "{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));

    let (mut app, path) = app_saying("tip-hash-both", "See T-731 here and T-378 there.");
    rekey(&mut app, 1, "T-378");
    rekey(&mut app, 2, "T-731");
    let lines = point(&app, "T-731 here", 1);
    assert!(lines.join("\n").contains("│ Keymap validator"), "{}", lines.join("\n"));
    let lines = point(&app, "T-378 there", 1);
    assert!(lines.join("\n").contains("│ Decay treatments"), "{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 4, second: walked, two touching occurrences of the picked target
/// are two runs too, and the tip hangs from the first.
#[test]
fn a_walked_pair_of_touching_links_hangs_from_the_first() {
    let (mut app, path) = app_saying("tip-walk-flush", "Twice [T-1](T-1)[T-1](T-1) here.");
    let _ = cells(&app, 120, 30);
    next_link(&mut app);
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let (x, y) = spot(&lines, "T-1T-1");
    assert_eq!(buf[(x + 1, y + 1)].symbol(), "┴", "over the first:\n{}", lines.join("\n"));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 4, third: the page's words laid out before the archive arrived
/// tip its archived key the moment the board holds it, with no new layout.
#[test]
fn a_warm_page_tips_an_archived_key_once_the_archive_arrives() {
    let (mut app, path) = app_saying("tip-warm", "It replaced T-7, long gone.");
    assert!(!point(&app, "T-7,", 0).join("\n").contains("Painted accent bar"), "not yet held");
    let t7 = fixture_archived().tickets.into_iter().find(|t| t.id == ulid_n(7)).unwrap();
    std::sync::Arc::make_mut(&mut app.board).tickets.push(t7);
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
    let (_, ky) = spot(&lines, "T-7,");
    assert!(text.contains("│ Painted accent bar"), "{text}");
    assert!(lines[ky as usize + 3].contains("archived"), "{text}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// Round 5, first: the page's marks are gathered from the rows on screen,
/// so however many keys the conversation holds before them, a key in view
/// names its own. The page's reader holds a conversation's newest page and
/// fetches earlier ones later, so the document is composed here as the page
/// composes it (each message's rows and table, which table each row reads),
/// from four replies holding 160,000 occurrences of T-1 (past what one
/// page-wide table could number), then `See T-2 now.`, and drawn through
/// the page's own window.
#[test]
fn a_long_conversations_keys_on_screen_name_their_own() {
    use std::rc::Rc;
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let many = "T-1 ".repeat(40_000);
    let mut rows: Vec<ratatui::text::Line<'static>> = Vec::new();
    let mut tables: Vec<Rc<Vec<crate::rich::MarkedLink>>> = Vec::new();
    let mut row_table: Vec<u32> = Vec::new();
    for words in [many.as_str(), &many, &many, &many, "See T-2 now."] {
        let laid = crate::rich::render_all(words, 100, &theme, crate::rich::Newline::Space);
        row_table.resize(rows.len(), u32::MAX);
        rows.extend(laid);
        row_table.resize(rows.len(), tables.len() as u32);
        tables.push(Rc::new(crate::rich::take_marked()));
    }
    let held: usize = tables.iter().map(|t| t.len()).sum();
    assert!(held > 131_072, "the conversation marks {held} keys");
    let app = app_graphite(fixture(false));
    let key = 0x1576;
    *app.page_doc.borrow_mut() = Some(crate::app::PageDoc {
        key,
        links: Rc::new(Vec::new()),
        first: (0, 0),
        tables: Rc::new(tables),
        row_table: Rc::new(row_table),
    });
    let shown = super::super::ticket::window(&app, Some(key), &rows, 6, 100, true);
    let keys = super::super::ticket::page_keys(&app);
    let span = shown
        .iter()
        .flat_map(|l| l.spans.iter())
        .find(|s| s.content.as_ref() == "T-2")
        .expect("the newest words are in the window");
    let place = span.style.underline_color.and_then(crate::rich::ticket_mark_of).expect("marked");
    assert_eq!(
        keys.get(place as usize),
        Some(&crate::rich::MarkedLink::Ticket("T-2".into())),
        "{keys:?}"
    );
    let id = app.board.ticket_by_key("T-2").map(|t| t.id).unwrap();
    assert_eq!(app.ticket_tip(id).map(|(title, _)| title).as_deref(), Some("Keymap validator"));
    assert!(keys.len() < 2_000, "the table is the window's, not the conversation's");
}

/// Round 5, second: the plain-text walks (a card's summary) mark nothing,
/// so they leave no table behind for a render to clear.
#[test]
fn a_plain_walk_keeps_no_table() {
    let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
    let _ = crate::rich::render_all("See T-1.", 40, &theme, crate::rich::Newline::Space);
    assert_eq!(
        crate::rich::take_marked(),
        vec![crate::rich::MarkedLink::Ticket("T-1".into())],
        "a render marks"
    );
    assert_eq!(crate::rich::plain("See T-1 and T-2."), "See T-1 and T-2.");
    let _ = crate::rich::plain_inline("See T-3.");
    assert!(crate::rich::take_marked().is_empty(), "the plain walks marked nothing");
}

/// T-1584: `app_said`, its fake daemon's log kept, the conversation
/// T-3's page shows ending with `words`.
fn app_logged(name: &str, words: &str) -> (App, std::path::PathBuf, Sent) {
    let said = serde_json::json!({ "uuid": words, "type": "assistant", "message": {
        "role": "assistant", "content": [{ "type": "text", "text": words }] } })
    .to_string();
    let path = write_transcript(name, &format!("{said}\n"));
    let mut b = fixture_archived();
    attach_transcript(&mut b, &path);
    let theme = crate::theme::Theme::new(Flavor::Graphite, Profile::TrueColor);
    let (mut app, sent) = App::for_test_with(b, theme, |_| {});
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), live_shot(false)));
    assert!(app.poll_page_transcript(), "the page opens the conversation");
    app.now = || 1_000_000;
    (app, path, sent)
}

type Sent = std::rc::Rc<std::cell::RefCell<Vec<String>>>;

fn asked(sent: &Sent, command: &str) -> usize {
    sent.borrow().iter().filter(|c| c.starts_with(command)).count()
}

/// T-1584: an active page's archived key, which the snapshot does not
/// carry, is asked of the daemon by key once drawn; once found it walks
/// with `^n` and tips `archived`, laid out again with no visit off the
/// page, and the board itself never holds it.
#[test]
fn an_archived_key_on_an_active_page_walks_and_tips_once_resolved() {
    let (mut app, path, sent) = app_logged("tip-resolve", "It replaced T-7, long gone.");
    assert!(!point(&app, "T-7,", 0).join("\n").contains("Painted accent bar"), "not yet found");
    assert!(app.poll_key_resolve(), "the drawn key is asked and found");
    assert_eq!(asked(&sent, "ResolveTicketKeys"), 1);
    let text = point(&app, "T-7,", 0).join("\n");
    assert!(text.contains("│ Painted accent bar"), "{text}");
    assert!(text.contains("│ archived"), "{text}");
    // The walk reaches it: the page's messages were laid out again.
    app.pointer.set(None);
    next_link(&mut app);
    let picked = app.picked_link().expect("a pick");
    assert!(matches!(picked.target, crate::app::LinkTarget::Ticket(t) if t == ulid_n(7)));
    let walked = render(&app, 120, 30).join("\n");
    assert!(walked.contains("│ Painted accent bar"), "{walked}");
    // No archive was read and the board holds no archived row.
    assert_eq!(asked(&sent, "ArchivedTickets"), 0);
    assert!(app.archive.is_none());
    assert!(app.board.ticket(ulid_n(7)).is_none());
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1837: a key found lays out again only the messages that name it. The
/// rest keep their rows (the same `Rc`): on a crown's conversation of tens
/// of thousands of messages, clearing them all held the page for a second.
#[test]
fn a_found_key_lays_out_only_the_messages_naming_it() {
    let said = |id: &str, words: &str| {
        serde_json::json!({ "uuid": id, "type": "assistant", "message": {
            "role": "assistant", "content": [{ "type": "text", "text": words }] } })
        .to_string()
    };
    let text = format!(
        "{}\n{}\n",
        said("plain", "Nothing to look up here."),
        said("named", "It replaced T-7, long gone.")
    );
    let path = write_transcript("tip-resolve-kept", &text);
    let mut b = fixture_archived();
    attach_transcript(&mut b, &path);
    let theme = crate::theme::Theme::new(Flavor::Graphite, Profile::TrueColor);
    let (mut app, _sent) = App::for_test_with(b, theme, |_| {});
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    app.live = Some(crate::live::Live::fixed(uuid_n(31), live_shot(false)));
    assert!(app.poll_page_transcript(), "the page opens the conversation");
    app.now = || 1_000_000;
    let _ = render(&app, 120, 30);
    let rows_of = |app: &App, words: &str| {
        let cache = app.page_messages.borrow();
        let mut hits = cache.values().filter(|e| {
            e.laid[0].rows.iter().any(|l| l.spans.iter().any(|s| s.content.contains(words)))
        });
        let rows = std::rc::Rc::clone(&hits.next().expect("a laid-out message").laid[0].rows);
        assert!(hits.next().is_none(), "one message says {words}");
        rows
    };
    let plain = rows_of(&app, "Nothing to look up");
    let named = rows_of(&app, "long gone");
    assert_eq!(app.page_messages.borrow().len(), 2);
    assert!(app.poll_key_resolve(), "the drawn key is asked and found");
    let _ = render(&app, 120, 30);
    assert!(std::rc::Rc::ptr_eq(&plain, &rows_of(&app, "Nothing to look up")), "kept");
    assert!(
        !app.page_messages.borrow().values().any(|e| std::rc::Rc::ptr_eq(&e.laid[0].rows, &named)),
        "the message naming T-7 is laid out again"
    );
    let text = point(&app, "T-7,", 0).join("\n");
    assert!(text.contains("│ Painted accent bar"), "it links once found: {text}");
    assert!(std::rc::Rc::ptr_eq(&plain, &rows_of(&app, "Nothing to look up")), "kept");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1837 review finding 5: a key the very first snapshot change takes
/// away is compared with the board the first frame resolved against, so
/// the message naming it is laid out again and its link goes.
#[test]
fn a_key_gone_in_the_first_snapshot_change_stops_linking() {
    let (mut app, path, _) = app_logged("tip-first-gone", "It replaced T-2, long gone.");
    let _ = render(&app, 120, 30);
    app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
    assert!(app.page_cursor_link().is_some(), "T-2 is walked to while live");
    app.handle_key(KeyCode::Char('p'), KeyModifiers::CONTROL).unwrap();
    let id = ulid_n(2);
    let delete = mesimon_core::command::Command::DeleteTicket { id, discard_worktree: false };
    app.client.request(delete).unwrap();
    app.refresh().unwrap();
    assert!(app.board.ticket(id).is_none(), "the snapshot took it away");
    let _ = render(&app, 120, 30);
    app.handle_key(KeyCode::Char('n'), KeyModifiers::CONTROL).unwrap();
    assert_eq!(app.page_cursor_link(), None, "T-2 is no longer walked to");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1584, E2 and E14: the key is asked once whatever the snapshots do,
/// one landing between the ask and its answer included; a reconnect asks
/// it again.
#[test]
fn a_resolved_key_is_not_asked_again_per_snapshot() {
    let (mut app, path, sent) = app_logged("tip-resolve-snap", "It replaced T-7, long gone.");
    let _ = render(&app, 120, 30);
    for _ in 0..5 {
        app.refresh().unwrap();
        app.pump().unwrap();
        let _ = render(&app, 120, 30);
    }
    assert_eq!(asked(&sent, "ResolveTicketKeys"), 1, "{:?}", sent.borrow());
    assert_eq!(asked(&sent, "ArchivedTickets"), 0);
    assert!(app.key_ticket("T-7").is_some());
    // A daemon that went away and came back is asked afresh.
    app.daemon_down = true;
    app.refresh().unwrap();
    assert!(app.key_ticket("T-7").is_none(), "the old daemon's word is dropped");
    let _ = render(&app, 120, 30);
    app.pump().unwrap();
    assert_eq!(asked(&sent, "ResolveTicketKeys"), 2);
    assert!(app.key_ticket("T-7").is_some());
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1584, E10: the board asks nothing, however many keys its notes name.
#[test]
fn the_board_view_asks_no_keys() {
    let (mut app, path, sent) = app_logged("tip-resolve-board", "It replaced T-7, long gone.");
    app.screen = Screen::Board;
    for _ in 0..3 {
        let _ = render(&app, 120, 30);
        app.pump().unwrap();
    }
    assert_eq!(asked(&sent, "ResolveTicketKeys"), 0);
    assert_eq!(asked(&sent, "ArchivedTickets"), 0);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1584, E3: a key no ticket wears is asked once and never again.
#[test]
fn an_unknown_key_is_asked_once() {
    let (mut app, path, sent) = app_logged("tip-resolve-none", "It replaced T-404, long gone.");
    for _ in 0..3 {
        let _ = render(&app, 120, 30);
        app.pump().unwrap();
        app.refresh().unwrap();
    }
    assert_eq!(asked(&sent, "ResolveTicketKeys"), 1);
    assert!(app.key_cache.get("T-404").is_some_and(|k| k.hit.is_none()));
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1584, E5 and E12: the snapshot carrying a key takes it from the
/// cache, its word now: a restored ticket tips its column, not `archived`.
#[test]
fn the_board_wins_over_the_key_cache() {
    let (mut app, path, _) = app_logged("tip-resolve-restored", "It replaced T-7, long gone.");
    let _ = render(&app, 120, 30);
    assert!(app.poll_key_resolve());
    assert!(app.key_cache.contains_key("T-7"));
    app.client.request(mesimon_core::command::Command::UnarchiveTicket { id: ulid_n(7) }).unwrap();
    app.refresh().unwrap();
    assert!(!app.key_cache.contains_key("T-7"), "the board's to say");
    let text = point(&app, "T-7,", 0).join("\n");
    // A sleeping shell, no agent: its card's `z` before the title, and no
    // tier (T-1834).
    assert!(text.contains("│ z Painted accent bar"), "{text}");
    assert!(text.contains("│   DONE") && !text.contains("archived"), "{text}");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// T-1584: the reader's note resolves an archived key as the page does.
#[test]
fn an_archived_key_in_the_reader_tips_once_resolved() {
    let mut app = app_graphite(fixture_archived());
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    let mut ed = editor_on(note_of(3), "Fix OSC-11 detection", "It replaced T-7, long gone.");
    ed.reader = Some(crate::app::Reader::default());
    ed.reading = true;
    app.mode = Mode::Editor(ed);
    app.now = || 1_000_000;
    assert!(!point(&app, "T-7,", 0).join("\n").contains("Painted accent bar"));
    assert!(app.poll_key_resolve());
    let lines = point(&app, "T-7,", 0);
    assert!(lines.join("\n").contains("│ Painted accent bar"), "{}", lines.join("\n"));
    let Mode::Editor(ed) = &app.mode else { panic!() };
    let links = app.reader_links(ed);
    assert!(links.iter().any(|(_, l)| l.target == crate::app::LinkTarget::Ticket(ulid_n(7))));
}

/// T-1584: the page's own preview of a note, the description and a
/// `CROWN.md` hangs a key's tip as the reader does (a one-line note
/// included), the page's own key none, an archived one once found.
#[test]
fn the_pages_document_previews_hang_tips() {
    use mesimon_core::command::{CrownDocMeta, CrownScope};
    let mut b = fixture_archived();
    b.crown = Some(ulid_n(3));
    if let Some(t) = b.tickets.iter_mut().find(|t| t.id == ulid_n(3)) {
        t.notes.push(note_meta(90, "Brief", "local"));
        t.notes.push(note_meta(91, "Later", "local"));
    }
    let docs = vec![CrownDocMeta {
        read_clipped: false,
        inline_truncated: false,
        scope: CrownScope::Board,
        rev: 1,
        modified_ms: Some(1),
    }];
    let theme = crate::theme::Theme::new(Flavor::Graphite, Profile::TrueColor);
    let (mut app, _) = App::for_test_with(b, theme, |fake| {
        fake.crown_docs = docs.clone();
        fake.crown_doc_bodies.insert(CrownScope::Board, "Run T-1 first.".into());
        fake.notes.insert(ulid_n(90), "See T-1, T-3 and T-7.".into());
        fake.notes.insert(ulid_n(91), "Then T-1.".into());
    });
    app.now = || 1_000_000;
    app.open_page(ulid_n(3));
    let rail = app.rail_rows(ulid_n(3));
    let at = |want: &dyn Fn(&crate::app::RailRow) -> bool| rail.iter().position(want).unwrap();
    let desc = at(&|r| matches!(r, crate::app::RailRow::Note(n) if n.id == ulid_n(90)));
    let note = at(&|r| matches!(r, crate::app::RailRow::Note(n) if n.id == ulid_n(91)));
    let crown = at(&|r| matches!(r, crate::app::RailRow::CrownDoc(_)));
    for (idx, word) in [(desc, "T-1,"), (note, "T-1."), (crown, "T-1 first")] {
        app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: idx };
        app.poll_notes();
        app.pump().unwrap();
        let lines = point(&app, word, 0);
        assert!(shows_tip(&lines), "{word}:\n{}", lines.join("\n"));
    }
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: desc };
    app.pointer.set(None);
    assert!(!shows_tip(&point(&app, "T-3 and", 0)), "the page's own key");
    let _ = render(&app, 120, 30);
    app.poll_key_resolve();
    assert!(app.key_ticket("T-7").is_some(), "the preview's archived key is asked");
    let lines = point(&app, "T-7.", 0);
    assert!(lines.join("\n").contains("│ Painted accent bar"), "{}", lines.join("\n"));
}

fn pr_repository(path: &str) -> mesimon_core::command::PrRepository {
    mesimon_core::command::PrRepository {
        host: "gitlab.example".into(),
        path: path.into(),
        forge: Some(mesimon_core::forge::Forge::GitLab),
    }
}

fn set_pr_inventory(app: &mut App) {
    let repo = pr_repository("group/api");
    app.forge.pr_preview = true;
    app.forge.pr_inventory.complete = true;
    app.forge.pr_inventory.repositories.insert(repo.clone());
    app.forge.pr_inventory.tickets.insert(ulid_n(3), repo);
    app.take_prs(Vec::new());
}

fn tip_pr() -> mesimon_core::command::PrItem {
    mesimon_core::command::PrItem {
        ticket: ulid_n(3),
        title: "Fix retry ordering".into(),
        forge: "gitlab".into(),
        repo: "group/api".into(),
        number: 66,
        url: "https://gitlab.example/group/api/-/merge_requests/66".into(),
        state: "draft".into(),
        pipeline: "passed".into(),
        review: "approved".into(),
        deployed: vec!["staging".into()],
        ..Default::default()
    }
}

struct PreviewReply(mesimon_core::command::PrPreview);

impl crate::client::Transport for PreviewReply {
    fn poll_event(&mut self) -> bool {
        false
    }

    fn request(&mut self, command: Command) -> anyhow::Result<Response> {
        assert!(matches!(command, Command::ReadPrPreview { .. }));
        Ok(Response::PrPreview { preview: self.0.clone() })
    }
}

#[test]
fn pr_tip_frames_at_terminal_sizes() {
    use mesimon_core::command::PrPreview;
    for (width, height) in [(120, 30), (80, 24)] {
        for (kind, words, walked, need) in [
            ("resolved_walked", "See api!66", true, "Fix retry ordering"),
            ("resolved_hover", "See api!66", false, "Fix retry ordering"),
            ("loading", "See api!66", true, "loading…"),
            ("missing", "See api!66", false, "not found"),
            ("unavailable", "See api!66", true, "details unavailable"),
            ("ambiguous", "See !66", true, "ambiguous repository"),
        ] {
            let mut app = reader_on(note_of(3), words, true);
            set_pr_inventory(&mut app);
            if kind.starts_with("resolved") {
                app.take_prs(vec![tip_pr()]);
            }
            if kind == "ambiguous" {
                app.forge.pr_inventory.tickets.clear();
                app.forge.pr_inventory.repositories.insert(pr_repository("group/web"));
                app.take_prs(Vec::new());
            }
            if kind == "missing" {
                app.client = Box::new(PreviewReply(PrPreview::Gone));
            }
            if kind == "unavailable" {
                app.client = Box::new(PreviewReply(PrPreview::Unavailable));
            }
            let initial = render(&app, width, height);
            if walked {
                next_link(&mut app);
            } else {
                let (x, y) = spot(&initial, words);
                app.pointer.set(Some((x + 4, y)));
            }
            if kind == "missing" || kind == "unavailable" {
                let _ = render(&app, width, height);
                app.now = || 1_001_000;
                assert!(app.poll_pr_preview());
            }
            let frame = render(&app, width, height);
            let joined = frame.join("\n");
            assert!(joined.contains(need), "{joined}");
            let box_keys = frame.iter().any(|line| line.contains("enter open ──╯"));
            assert_eq!(box_keys, walked && kind != "ambiguous", "{joined}");
            if kind == "ambiguous" {
                assert!(!frame.last().unwrap().contains("enter open"));
            }
            golden(&format!("pr_tip_{kind}_{width}x{height}"), &frame);
        }
    }
}

#[test]
fn pr_tip_keeps_mixed_marks_exact_in_the_conversation() {
    let (mut app, path) = app_saying("pr-tip-mixed", "Fix [界](api!66)[other](T-2) next.");
    set_pr_inventory(&mut app);
    app.take_prs(vec![tip_pr()]);
    for off in [0, 1] {
        let text = point(&app, "界", off).join("\n");
        assert!(text.contains("│ Fix retry ordering"), "{text}");
        assert!(!text.contains("│ Keymap validator"), "{text}");
    }
    let text = point(&app, "other", 1).join("\n");
    assert!(text.contains("│ Keymap validator"), "{text}");
    app.pointer.set(None);
    render(&app, 120, 30);
    prev_link(&mut app);
    assert_eq!(app.picked_link().unwrap().copied().1, "https://mesimon.dev/research");
    prev_link(&mut app);
    let text = render(&app, 120, 30).join("\n");
    assert!(text.contains("│ Fix retry ordering"), "{text}");
    assert_eq!(
        app.picked_link().unwrap().copied().1,
        "https://gitlab.example/group/api/-/merge_requests/66"
    );
    app.let_go_link();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn pr_refs_open_and_copy_from_the_reader_with_or_without_metadata() {
    let mut app = reader_on(
        note_of(3),
        "See api!66, then https://gitlab.example/group/api/-/merge_requests/66?diff=split#note_2.",
        true,
    );
    set_pr_inventory(&mut app);
    app.opener = Some("open".into());
    render(&app, 120, 30);
    next_link(&mut app);
    assert!(render(&app, 120, 30).join("\n").contains("loading…"));
    assert_eq!(app.picked_link().unwrap().copied().1, tip_pr().url);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(app.status, format!("opening {}", tip_pr().url));
    assert!(app.pending_open.take().is_some());
    app.let_go_link();
    // The query and fragment are authoritative for Enter/copy even on a
    // connection to a daemon old enough to have no preview capability.
    app.forge.pr_preview = false;
    prev_link(&mut app);
    let url = format!("{}?diff=split#note_2", tip_pr().url);
    assert_eq!(app.picked_link().unwrap().copied().1, url);
    assert!(render(&app, 120, 30).join("\n").contains("details unavailable"));
    assert!(!app.poll_pr_preview());
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    assert_eq!(app.status, format!("opening {url}"));
}

#[test]
fn pr_tip_on_the_inline_note_reads_current_details_without_reloading_words() {
    let mut board = fixture(false);
    board.ticket_mut(ulid_n(3)).unwrap().notes.push(note_meta(90, "Brief", "local"));
    let (mut app, _) =
        App::for_test_with(board, Theme::new(Flavor::Graphite, Profile::TrueColor), |fake| {
            fake.notes.insert(ulid_n(90), "See !66 in this note.".into());
        });
    set_pr_inventory(&mut app);
    app.take_prs(vec![tip_pr()]);
    app.now = || 1_000_000;
    app.open_page(ulid_n(3));
    let idx = app
        .rail_rows(ulid_n(3))
        .iter()
        .position(|r| matches!(r, crate::app::RailRow::Note(n) if n.id == ulid_n(90)))
        .unwrap();
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: idx };
    app.poll_notes();
    app.pump().unwrap();
    let before = point(&app, "!66 in", 1);
    assert!(before.join("\n").contains("│ Fix retry ordering"), "{before:?}");
    let table = app.tip_area.borrow().as_ref().unwrap().keys.clone();
    let mut updated = tip_pr();
    updated.title = "Changed title".into();
    app.take_prs(vec![updated]);
    let after = point(&app, "!66 in", 1);
    let now = app.tip_area.borrow().as_ref().unwrap().keys.clone();
    assert!(std::rc::Rc::ptr_eq(&table, &now), "metadata kept the rendering table");
    assert!(after.join("\n").contains("│ Changed title"), "{after:?}");

    let web = pr_repository("group/web");
    app.forge.pr_inventory.repositories.insert(web.clone());
    app.forge.pr_inventory.tickets.insert(ulid_n(3), web);
    app.take_prs(Vec::new());
    let moved = point(&app, "!66 in", 1);
    assert!(moved.join("\n").contains("│ group/web!66"), "{moved:?}");
}

#[test]
fn a_pr_tip_with_three_rows_below_keeps_title_and_metadata_inks() {
    use ratatui::{layout::Rect, widgets::Paragraph};

    let mut app = reader_on(note_of(3), "See api!66", true);
    set_pr_inventory(&mut app);
    let title = "Fix 界 retry";
    app.take_prs(vec![mesimon_core::command::PrItem { title: title.into(), ..tip_pr() }]);
    app.prefs.crown_lightning = false;

    let words = Rect::new(2, 20, 76, 4);
    app.pointer.set(Some((7, 20)));
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal
        .draw(|frame| {
            let rows = crate::rich::render_all(
                "See api!66",
                words.width.into(),
                &app.theme,
                crate::rich::Newline::Space,
            );
            app.tip_area.replace(Some(super::super::TipArea::of(
                words,
                Some(ulid_n(3)),
                std::rc::Rc::new(crate::rich::take_marked()),
            )));
            frame.render_widget(Paragraph::new(rows), words);
            let marks = super::super::pick::paint(frame, &app);
            super::super::tip::paint(frame, &app, &marks);
        })
        .unwrap();
    let frame = terminal.backend().buffer();
    let lines = lines_of(frame);
    let (x, y) = spot(&lines, "Fix ");
    let (metadata, _) = spot(&lines, "group/api!66 ∙ draft");
    assert_eq!(y, 22, "{lines:?}");
    assert_eq!(frame[(x + 4, y)].symbol(), "界");
    assert_eq!(frame[(x + 4, y)].fg, app.theme.tip_title().fg.unwrap());
    assert_eq!(frame[(x + title.width() as u16 - 1, y)].fg, app.theme.tip_title().fg.unwrap());
    assert_eq!(frame[(x + title.width() as u16 + 1, y)].fg, app.theme.tip_meta().fg.unwrap());
    assert_eq!(frame[(metadata, y)].fg, app.theme.tip_meta().fg.unwrap());
}

#[test]
fn crown_wake_renders_concise_rows_inks_and_deleted_titles_at_120x30_and_80x24() {
    use mesimon_core::crownact::{words_key, CrownAct, WOKE_CROWN};

    let raw_wake = "T-2 \"Keymap validator\" raised its hand: \
        \"Proposal note written (read-only, no code changed) – ready for cross-family stress-test; \
        4 owner decisions listed at the bottom\"; \
        T-7 \"Painted accent bar\" has news from the forge (pipeline passed !66); \
        T-999 \"Deleted legacy worker\" has run its turn 10 min, past the 10 min it expected \
        ∙ get_ticket key=T-2, T-7, T-999 for state and notes";

    const T0: u64 = 1_730_973_600_000;
    let mut b = fixture_archived();
    b.crown = Some(ulid_n(3));
    let jsonl = format!(
        "{}\n{}\n",
        serde_json::json!({
            "uuid": "u1", "type": "user", "timestamp": "2024-11-07T10:01:00.000Z",
            "message": { "role": "user", "content": raw_wake }
        }),
        serde_json::json!({
            "uuid": "a1", "type": "assistant", "timestamp": "2024-11-07T10:01:05.000Z",
            "message": { "role": "assistant", "content": [{ "type": "text", "text": "Checking all three." }] }
        }),
    );
    let path = write_transcript("crown-wake-frames", &jsonl);
    attach_transcript(&mut b, &path);
    let act = CrownAct {
        at_ms: T0 + 60_000,
        crown: ulid_n(3),
        ticket: ulid_n(3),
        act: WOKE_CROWN.into(),
        detail: "T-2 raised its hand".into(),
        previous_title: None,
        words: Some(words_key(raw_wake)),
        cause: None,
        msg: None,
        why: String::new(),
    };

    let mut app = app_graphite(b);
    app.crown_acts.set(vec![act]);
    // T-7 is archived off the snapshot and resolved via `key_cache` (T-1584);
    // T-999 is deleted (absent from both board and `key_cache`).
    app.key_cache.insert(
        "T-7".into(),
        crate::app::CachedKey {
            hit: Some(mesimon_core::command::KeyedTicket {
                key: "T-7".into(),
                id: ulid_n(7),
                title: "Painted accent bar".into(),
                ..Default::default()
            }),
            ..Default::default()
        },
    );
    app.key_cache.insert("T-999".into(), Default::default());
    set_pr_inventory(&mut app);
    let mut pr66 = tip_pr();
    pr66.ticket = ulid_n(7);
    app.take_prs(vec![pr66]);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(app.poll_page_transcript());
    let _ = app.poll_page_transcript();
    app.now = || 1_000_000;

    let buf = cells(&app, 120, 30);
    let page_120 = lines_of(&buf);
    let page_text = page_120.join("\n");
    assert!(page_text.contains("♛ the board woke the crown"), "{page_text}");
    assert!(page_text.contains("T-2    raised its hand"), "{page_text}");
    assert!(page_text.contains("› Proposal note written"), "{page_text}");
    assert!(page_text.contains("T-7    pipeline passed !66"), "{page_text}");
    assert!(
        page_text.contains("T-999 “Deleted legacy worker”  ran 10 min ∙ past 10 min expected"),
        "deleted ticket keeps inline title while live/archived omit theirs:\n{page_text}"
    );
    assert!(!page_text.contains("Keymap validator"), "live title omitted:\n{page_text}");
    assert!(!page_text.contains("Painted accent bar"), "archived title omitted:\n{page_text}");
    assert!(!page_text.contains("get_ticket"), "machine trailer stripped:\n{page_text}");

    // Verify exact inks and zero banned SGR / attn leak on the wake rows.
    let (hx, hy) = spot(&page_120, "♛ the board woke the crown");
    assert_eq!(buf[(hx, hy)].fg, app.theme.crown_text().fg.unwrap());
    assert!(buf[(hx, hy)].modifier.contains(Modifier::BOLD));
    let (kx, ky) = spot(&page_120, "T-2    raised its hand");
    assert_eq!(buf[(kx, ky)].fg, app.theme.rest.base);
    assert!(buf[(kx, ky)].modifier.contains(Modifier::BOLD));
    assert_eq!(buf[(kx + 7, ky)].fg, app.theme.rest.base);
    assert!(!buf[(kx + 7, ky)].modifier.contains(Modifier::BOLD));
    let (qx, qy) = spot(&page_120, "› Proposal note written");
    assert_eq!(buf[(qx, qy)].fg, app.theme.rest.dim3, "quote mark in dim3");
    assert_eq!(buf[(qx + 2, qy)].fg, app.theme.rest.dim1, "quote prose in dim1");
    let (ex, ey) = spot(&page_120, "past 10 min expected");
    assert_eq!(buf[(ex, ey)].fg, app.theme.rest.dim2, "qualifier in dim2");

    let banned = Modifier::DIM
        | Modifier::ITALIC
        | Modifier::SLOW_BLINK
        | Modifier::RAPID_BLINK
        | Modifier::CROSSED_OUT;
    for cell in buf.content() {
        assert!(!cell.modifier.intersects(banned), "banned SGR on {:?}", cell);
        assert_ne!(cell.fg, app.theme.attn, "never needs-you colour on wake frame");
        assert!(
            crate::rich::ticket_mark_of(cell.underline_color).is_none()
                && !crate::rich::is_pick_mark(cell.underline_color),
            "internal link mark stripped on final frame: {:?}",
            cell
        );
    }
    golden("crown_wake_page_120x30", &page_120);

    // Narrow 80x24 ticket page reading preview wraps cleanly with no trailer leak.
    let page_80 = render(&app, 80, 24);
    assert!(!page_80.join("\n").contains("get_ticket"));

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn synthetic_transcript_rows_walk_and_hover_links_with_worker_pr_scope() {
    use mesimon_core::crownact::{words_key, Cause, CrownAct, WOKE_CROWN};

    let wake = "T-2 \"Keymap validator\" has news from the forge (pipeline passed !66) \
        ∙ get_ticket key=T-2 for state and notes";

    const T0: u64 = 1_730_973_600_000;
    let mut b = fixture_archived();
    b.crown = Some(ulid_n(3));
    // Give T-2 a title mentioning T-1 so we prove quoted title lookalikes in
    // `♛ crown moved T-2 “Fix T-1 validator” to DONE` are never linked (B2).
    b.ticket_mut(ulid_n(2)).unwrap().title = "Fix T-1 validator".into();

    let jsonl = format!(
        "{}\n{}\n",
        serde_json::json!({
            "uuid": "u1", "type": "user", "timestamp": "2024-11-07T10:00:00.000Z",
            "message": { "role": "user", "content": "start" }
        }),
        serde_json::json!({
            "uuid": "u2", "type": "user", "timestamp": "2024-11-07T10:02:00.000Z",
            "message": { "role": "user", "content": wake }
        }),
    );
    let path = write_transcript("synthetic-links", &jsonl);
    attach_transcript(&mut b, &path);
    let acts = vec![
        CrownAct {
            at_ms: T0 + 50_000,
            crown: ulid_n(3),
            ticket: ulid_n(2),
            act: "renamed".into(),
            detail: "Fix T-1 validator".into(),
            previous_title: None,
            words: None,
            cause: None,
            msg: None,
            why: String::new(),
        },
        CrownAct {
            at_ms: T0 + 60_000,
            crown: ulid_n(3),
            ticket: ulid_n(2),
            act: "moved".into(),
            detail: "DONE".into(),
            previous_title: None,
            words: None,
            cause: Some(Cause::Wake { news: "T-1 delivered".into() }),
            msg: None,
            why: String::new(),
        },
        CrownAct {
            at_ms: T0 + 119_000,
            crown: ulid_n(3),
            ticket: ulid_n(3),
            act: WOKE_CROWN.into(),
            detail: "T-2 forge news".into(),
            previous_title: None,
            words: Some(words_key(wake)),
            cause: None,
            msg: None,
            why: String::new(),
        },
    ];

    let mut app = app_graphite(b);
    app.crown_acts.set(acts);
    set_pr_inventory(&mut app);
    // Attach `!66` to worker `T-2` (NOT crown `T-3`), proving wake PR resolution
    // uses the worker event's ticket scope (B3).
    let mut pr66 = tip_pr();
    pr66.ticket = ulid_n(2);
    app.forge.pr_inventory.tickets.remove(&ulid_n(3));
    app.forge.pr_inventory.tickets.insert(ulid_n(2), pr_repository("group/api"));
    app.take_prs(vec![pr66.clone()]);
    app.screen = Screen::Ticket { ticket: ulid_n(3), rail_idx: 0 };
    assert!(app.poll_page_transcript());
    let _ = app.poll_page_transcript();
    app.now = || 1_000_000;

    // 1. Crown's ticket page:
    //    - `♛ crown moved T-2 to DONE` omits T-2's inline title, and hovering `T-2` hangs T-2's tip.
    //    - Legacy `♛ crown renamed T-2 “Fix T-1 validator”` keeps the new title, tips `T-2`, and
    //      hangs NO tip on `T-1` inside the quoted title (B2).
    //    - Hovering `!66` on `T-2  pipeline passed !66` resolves `T-2`'s MR and hangs its tip (B3).
    let page_frame = render(&app, 120, 30).join("\n");
    assert!(
        page_frame.contains("♛ crown moved T-2 to DONE"),
        "CrownAct moved header omits inline title:\n{page_frame}"
    );
    let hover_act = point(&app, "moved T-2 to DONE", 6).join("\n");
    assert!(hover_act.contains("│ Fix T-1 validator"), "CrownAct target T-2 tips:\n{hover_act}");
    let hover_title_key = point(&app, "Fix T-1", 4).join("\n");
    assert!(
        !hover_title_key.contains("│ Decay treatments"),
        "quoted title key inside legacy rename header must NOT tip:\n{hover_title_key}"
    );
    let hover_pr = point(&app, "passed !66", 7).join("\n");
    assert!(hover_pr.contains("│ Fix retry ordering"), "worker-scoped !66 tips:\n{hover_pr}");
    app.pointer.set(None);

    //    - Walking `^n` from the bottom visits `!66` (resolving to T-2's MR URL),
    //      then `T-2` on the wake row, then `T-2` on `moved`, then `T-2` on `renamed`!
    let _ = render(&app, 120, 30);
    next_link(&mut app);
    assert_eq!(app.picked_link().unwrap().copied().1, pr66.url);
    assert_eq!(app.picked_link_scope(), Some(ulid_n(2)));
    next_link(&mut app);
    assert_eq!(app.picked_link().unwrap().copied().1, "T-2");
    next_link(&mut app);
    assert_eq!(app.picked_link().unwrap().copied().1, "T-2");
    let walked_act = lines_of(&risen(&mut app, 120, 30)).join("\n");
    assert!(
        walked_act.contains("│ Fix T-1 validator"),
        "walked CrownAct header tips:\n{walked_act}"
    );
    next_link(&mut app);
    assert_eq!(app.picked_link().unwrap().copied().1, "T-2");
    app.let_go_link();

    // 3. Worker's page (`T-2`): `cause_row` (`after the board told the crown: T-1 delivered`)
    //    walks and hovers `T-1`.
    let worker_jsonl = format!(
        "{}\n",
        serde_json::json!({
            "uuid": "w1", "type": "user", "timestamp": "2024-11-07T10:00:00.000Z",
            "message": { "role": "user", "content": "work" }
        })
    );
    let worker_path = write_transcript("worker-cause-links", &worker_jsonl);
    let mut rec2 = mesimon_core::board::SessionRecord::new(
        uuid_n(22),
        mesimon_core::board::SessionKind::Claude,
        ulid_n(2),
        vec![],
        String::new(),
        mesimon_core::board::SessionState::Running,
    );
    rec2.transcript_path = Some(worker_path.to_string_lossy().into_owned());
    std::sync::Arc::make_mut(&mut app.board).sessions.push(rec2);
    app.open_page(ulid_n(2));
    app.live = Some(crate::live::Live::fixed(uuid_n(22), live_shot(false)));
    assert!(app.poll_page_transcript());
    let _ = app.poll_page_transcript();
    let hover_cause = point(&app, "crown: T-1", 7).join("\n");
    assert!(hover_cause.contains("│ Decay treatments"), "cause_row T-1 tips:\n{hover_cause}");
    app.pointer.set(None);
    let _ = render(&app, 120, 30);
    next_link(&mut app);
    assert_eq!(app.picked_link().unwrap().copied().1, "T-1");
    app.let_go_link();

    // 4. Standalone `hand_rows` (no session on T-4, open hand mentioning `# heading T-1`):
    //    keeps `peek::wrap` plain-text wrapping (literal `# heading`, B6) while `T-1` walks & tips!
    std::sync::Arc::make_mut(&mut app.board).ticket_mut(ulid_n(4)).unwrap().open_hands.push(
        mesimon_core::person_hand::OpenHand {
            details: Default::default(),
            id: "h-plain".into(),
            at_ms: T0 + 90_000,
            by: String::new(),
            reason: "# heading stays literal for T-1 check".into(),
        },
    );
    app.open_page(ulid_n(4));
    app.screen = Screen::Ticket { ticket: ulid_n(4), rail_idx: 0 }; // on Hand row
    let hand_frame = render(&app, 120, 30).join("\n");
    assert!(
        hand_frame.contains("# heading stays literal for T-1 check"),
        "hand_rows keeps plain peek::wrap without markdown heading strip:\n{hand_frame}"
    );
    let hover_hand = point(&app, "for T-1", 4).join("\n");
    assert!(
        hover_hand.contains("│ Decay treatments"),
        "standalone hand_rows T-1 tips:\n{hover_hand}"
    );
    app.pointer.set(None);
    let _ = render(&app, 120, 30);
    next_link(&mut app);
    assert_eq!(app.picked_link().unwrap().copied().1, "T-1");

    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let _ = std::fs::remove_dir_all(worker_path.parent().unwrap());
}

/// T-1655: with the page's ask field open, an uncached PR's tip under the
/// pointer is fetched as it is on the bare page (the painter and the fetch
/// share `App::tip_surface`), `loading…` giving way to its details; a
/// ctrl+click on it opens it outside, the field and its words left as they
/// were.
#[test]
fn a_pr_tip_fetches_and_opens_while_the_ask_field_is_open() {
    use mesimon_core::command::PrPreview;
    let (mut app, path) = app_saying("pr-tip-ask", "See api!66 for the retry.");
    set_pr_inventory(&mut app);
    app.client = Box::new(PreviewReply(PrPreview::Hit { pr: Box::new(tip_pr()) }));
    app.opener = Some("open".into());
    ask_open(&mut app, "half said");
    let lines = render(&app, 120, 30);
    let (x, y) = spot(&lines, "api!66");
    app.pointer.set(Some((x + 2, y)));
    let text = render(&app, 120, 30).join("\n");
    assert!(text.contains("loading…"), "{text}");
    assert!(app.pr_preview_wait().is_some(), "the fetch is due under the field");
    app.now = || 1_001_000;
    assert!(app.poll_pr_preview(), "the fetch is sent");
    let text = render(&app, 120, 30).join("\n");
    assert!(text.contains("│ Fix retry ordering"), "{text}");
    assert!(!text.contains("loading…"), "{text}");
    // A ctrl+click opens it outside; the field stays, its words with it.
    mouse_press(&mut app, MouseButton::Left, KeyModifiers::CONTROL, (x + 2, y));
    assert!(app.pending_open.take().is_some(), "opened outside: {}", app.status);
    assert_eq!(app.status, format!("opening {}", tip_pr().url));
    assert_eq!(asked_words(&app).as_deref(), Some("half said"));
    assert!(matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(3)));
    assert_eq!(app.page_draft(ulid_n(3)), None, "nothing kept: the field holds it");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}

/// An address too long for one row of any surface here.
fn long_url(head: &str) -> String {
    format!("{head}{}/end", "/segment-of-a-long-path".repeat(8))
}

/// The rows `url` is on, by the frame's own links: each row's first and last
/// cell, all of one id and all of the whole address.
fn linked_rows(app: &App, w: u16, h: u16, url: &str) -> Vec<(u16, u16, u16)> {
    let _ = render(app, w, h);
    let links = app.hyperlinks.borrow();
    let mut ids = std::collections::HashSet::new();
    let mut rows = Vec::new();
    for y in 0..h {
        let on: Vec<u16> = (0..w)
            .filter(|&x| {
                links.at(x, y).is_some_and(|(id, to)| {
                    to == url && {
                        ids.insert(id.to_string());
                        true
                    }
                })
            })
            .collect();
        if let (Some(first), Some(last)) = (on.first(), on.last()) {
            assert_eq!(on.len() as u16, last - first + 1, "a gap in row {y}");
            rows.push((y, *first, *last));
        }
    }
    assert!(ids.len() <= 1, "one occurrence, one id: {ids:?}");
    rows
}

/// T-2194: `url` wraps on `app`'s surface. The terminal is told of the whole
/// address on every row, and the pointer on any row lights them all and
/// opens it whole. Returns how many rows it has.
fn check_wrapped(app: &mut App, w: u16, h: u16, url: &str) -> usize {
    app.opener = Some("open".into());
    app.pointer.set(None);
    let rest = cells(app, w, h);
    let rows = linked_rows(app, w, h, url);
    assert!(rows.len() > 1, "it wraps: {rows:?}\n{}", lines_of(&rest).join("\n"));
    for &(y, x0, x1) in &rows {
        for at in [(x0, y), (x1, y)] {
            app.pointer.set(Some(at));
            let buf = cells(app, w, h);
            assert_eq!(app.tip_pointed.borrow().as_ref().expect("pointed").rows(), rows);
            for &(ry, a, b) in &rows {
                for x in a..=b {
                    let cell = &buf[(x, ry)];
                    assert!(cell.modifier.contains(Modifier::UNDERLINED), "{at:?} lights {x},{ry}");
                    assert_eq!(cell.symbol(), rest[(x, ry)].symbol(), "nothing hangs over it");
                }
            }
            mouse_press(app, MouseButton::Left, KeyModifiers::CONTROL, at);
            assert_eq!(app.pending_open.take(), Some(vec!["open".into(), url.to_string()]));
        }
    }
    // The cell before the link is not it.
    let (y, x0, _) = rows[1];
    app.pointer.set(Some((x0 - 1, y)));
    let _ = render(app, w, h);
    assert!(app.tip_pointed.borrow().is_none());
    app.pointer.set(None);
    rows.len()
}

#[test]
fn a_wrapped_address_is_one_link_on_every_row_and_surface() {
    let plain = long_url("https://docs.example/guide");
    let pr = format!("{}?at={}", tip_pr().url, "z".repeat(200));
    assert!(mesimon_core::forge::PrIdentity::from_url(&pr).is_some());
    for (w, h) in [(120, 30), (80, 24)] {
        for (name, url, words) in [
            ("bare", &plain, format!("See {plain}, then stop.")),
            ("label", &plain, format!("See [the **long** guide]({plain}) then stop.")),
            ("code", &plain, format!("See `{plain}` then stop.")),
            ("pr", &pr, format!("See {pr} then stop.")),
        ] {
            let (mut app, path) = app_said(&format!("wrapped-{name}-{w}"), &words);
            check_wrapped(&mut app, w, h, url);
            let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
            for page in [true, false] {
                let mut app = reader_on(note_of(3), &words, page);
                check_wrapped(&mut app, w, h, url);
            }
        }
    }
}

/// An address that holds another, or parentheses of its own, is whole on
/// every row, written bare or as a label's target.
#[test]
fn a_wrapped_address_that_holds_another_is_the_outer_one() {
    let archive = "https://web.archive.org/web/20250101000000/http://example.org/guide/a-long-document-on-the-original-site.html";
    let parens = format!("{}_(programming_language)", long_url("https://en.wikipedia.org/wiki"));
    for (name, url) in [("archive", archive), ("parens", parens.as_str())] {
        for (form, words) in [
            ("bare", format!("Read {url} then stop.")),
            ("label", format!("[Read]({url}) then stop.")),
        ] {
            let (mut app, path) = app_said(&format!("outer-{name}-{form}"), &words);
            check_wrapped(&mut app, 80, 24, url);
            let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
            check_wrapped(&mut reader_on(note_of(3), &words, true), 80, 24, url);
            check_wrapped(&mut hand_saying(&words), 80, 24, url);
        }
    }
}

/// T-4's page, a hand up on it that says `reason`.
fn hand_saying(reason: &str) -> App {
    let mut app = app_graphite(fixture(false));
    std::sync::Arc::make_mut(&mut app.board).ticket_mut(ulid_n(4)).unwrap().open_hands.push(
        mesimon_core::person_hand::OpenHand {
            details: Default::default(),
            id: "h-long".into(),
            at_ms: 1_000,
            by: String::new(),
            reason: reason.into(),
        },
    );
    app.open_page(ulid_n(4));
    app.screen = Screen::Ticket { ticket: ulid_n(4), rail_idx: 0 };
    app
}

/// A plain hand draws a Markdown link as it is written, and it is one link
/// from its `[` to its `)`, walked or pointed at.
#[test]
fn a_label_in_a_raised_hand_is_its_links() {
    let url = "https://docs.example/guide";
    let mut app = hand_saying(&format!("Read [the T-1 guide]({url}) and T-1 now"));
    let lines = render(&app, 120, 30);
    let (x, y) = spot(&lines, "[the T-1 guide]");
    let end = x + format!("[the T-1 guide]({url})").len() as u16 - 1;
    assert_eq!(linked_rows(&app, 120, 30, url), [(y, x, end)]);
    app.pointer.set(Some((x + 6, y)));
    let text = render(&app, 120, 30).join("\n");
    assert!(!text.contains("│ Decay treatments"), "the label is the address's:\n{text}");
    assert_eq!(app.tip_pointed.borrow().as_ref().unwrap().rows(), [(y, x, end)]);
    app.pointer.set(None);
    next_link(&mut app);
    if app.picked_link().unwrap().copied().1 != url {
        next_link(&mut app);
    }
    assert_eq!(app.picked_link().unwrap().copied().1, url);
    let buf = cells(&app, 120, 30);
    for cx in x - 1..=end + 1 {
        let on = (x..=end).contains(&cx);
        assert_eq!(picked_cell(&buf[(cx, y)], &app.theme), on, "cell {cx}");
    }
    app.let_go_link();
    assert!(point(&app, "T-1 now", 1).join("\n").contains("│ Decay treatments"));
}

/// A raised hand's words are wrapped as plain text: the address is found
/// before the wrap, not in each row's part of it.
#[test]
fn a_wrapped_address_in_a_raised_hand_is_whole() {
    let url = long_url("https://docs.example/hand");
    let mut app = hand_saying(&format!("Read {url} and T-1, then say go"));
    check_wrapped(&mut app, 120, 30, &url);
    let text = point(&app, "T-1, then", 1).join("\n");
    assert!(text.contains("│ Decay treatments"), "the key after it is still its own:\n{text}");
}

/// A plain address is lit and has no box; a pull request's box hangs clear
/// of all its rows.
#[test]
fn a_plain_address_hangs_no_tip_and_a_pull_requests_hangs_past_its_last_row() {
    let plain = long_url("https://docs.example/guide");
    let (app, path) = app_saying("wrapped-no-tip", &format!("See {plain} then stop."));
    let rest = render(&app, 120, 30);
    let (y, x0, _) = linked_rows(&app, 120, 30, &plain)[0];
    app.pointer.set(Some((x0, y)));
    assert_eq!(render(&app, 120, 30), rest, "ink alone changes");
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));

    let pr = format!("{}?at={}", tip_pr().url, "z".repeat(200));
    let mut app = reader_on(note_of(3), &format!("See {pr} then stop."), true);
    set_pr_inventory(&mut app);
    app.take_prs(vec![tip_pr()]);
    let rows = linked_rows(&app, 120, 30, &pr);
    app.pointer.set(Some((rows[0].1, rows[0].0)));
    let buf = risen(&mut app, 120, 30);
    let lines = lines_of(&buf);
    let end = rows.last().unwrap();
    assert!(lines[end.0 as usize + 1].contains('┴'), "{}", lines.join("\n"));
    assert!(lines[end.0 as usize + 2].contains("│ Fix retry ordering"), "{}", lines.join("\n"));
}

#[test]
fn two_mentions_of_an_address_are_two_links() {
    let app = reader_on(note_of(3), "https://a.example/x https://a.example/x", true);
    let lines = render(&app, 120, 30);
    let (x, y) = spot(&lines, "https://a.example/x");
    let links = app.hyperlinks.borrow();
    let (first, second) = (links.at(x, y).unwrap(), links.at(x + 20, y).unwrap());
    assert_eq!(first.1, second.1);
    assert_ne!(first.0, second.0);
    assert!(links.at(x + 19, y).is_none(), "the blank between is no one's");
}

/// What is over the words takes their links: the whole surface's under help,
/// a dialog, a selection or a failure, and the covered cells' under a tip.
/// The mouse setting takes none: the click is the terminal's.
#[test]
fn a_covered_address_is_no_link() {
    let url = long_url("https://docs.example/guide");
    let body = format!("T-1 is first.\n\nSee {url} then stop.");
    let page = || {
        let mut app = app_noted_at(3);
        app.remember_note(ulid_n(91), 1, Some(body.clone()));
        app
    };
    let linked = |app: &App| !linked_rows(app, 120, 30, &url).is_empty();
    let mut app = page();
    assert!(linked(&app));
    app.prefs.mouse = false;
    assert!(linked(&app), "the terminal's click, not the board's");
    app.prefs.mouse = true;
    app.help = true;
    assert!(!linked(&app), "help");
    app.help = false;
    app.selection.set(Some(((0, 0), (5, 9))));
    assert!(!linked(&app), "a selection");
    app.selection.set(None);
    assert!(linked(&app));
    press(&mut app, 'd');
    assert!(app.deleting_note().is_some());
    assert!(!linked(&app), "a dialog");

    let mut app = reader_on(note_of(3), &body, true);
    let whole = linked_rows(&app, 120, 30, &url);
    let (x, y) = spot(&render(&app, 120, 30), "T-1 is");
    app.pointer.set(Some((x, y)));
    let buf = risen(&mut app, 120, 30);
    let links = app.hyperlinks.borrow();
    let (mut kept, mut covered) = (0, 0);
    for &(ry, a, b) in &whole {
        for x in a..=b {
            let under = buf[(x, ry)].bg == app.theme.tip_ground().unwrap();
            assert_eq!(links.at(x, ry).is_none(), under, "{x},{ry}");
            *(if under { &mut covered } else { &mut kept }) += 1;
        }
    }
    assert!(kept > 0 && covered > 0, "{kept} kept, {covered} covered");
}

/// The address the keys are on wears the pick's look, not a link's mark, and
/// is still the terminal's link.
#[test]
fn a_walked_address_is_still_a_link() {
    let url = long_url("https://docs.example/guide");
    let mut app = reader_on(note_of(3), &format!("See {url} then stop."), true);
    let rest = linked_rows(&app, 120, 30, &url);
    next_link(&mut app);
    assert_eq!(app.picked_link().unwrap().copied().1, url);
    assert_eq!(linked_rows(&app, 120, 30, &url), rest);
}

/// The whole road: the board's frame through the backend, as bytes.
#[test]
fn the_board_tells_the_terminal_the_whole_address_once() {
    use crate::quiet::{draw_linked, Quiet};
    #[derive(Clone, Default)]
    struct Tty(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
    impl std::io::Write for Tty {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let url = long_url("https://docs.example/guide");
    let mut app = reader_on(note_of(3), &format!("See {url} then stop."), true);
    let tty = Tty::default();
    let options = ratatui::TerminalOptions {
        viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 120, 30)),
    };
    let mut term = Terminal::with_options(Quiet::linking(tty.clone()), options).expect("terminal");
    let mut frame = |app: &App| {
        draw_linked(&mut term, |f| {
            super::super::draw(f, app);
            app.hyperlinks.take()
        })
        .unwrap();
        String::from_utf8(std::mem::take(&mut *tty.0.borrow_mut())).unwrap()
    };
    let first = frame(&app);
    let to = format!(";{url}\x1b\\");
    assert!(first.contains(&to), "{first:?}");
    assert_eq!(first.matches("\x1b]8;id=").count(), first.matches("\x1b]8;;\x1b\\").count());
    assert_eq!(frame(&app), "", "nothing changed, nothing written");
    app.help = true;
    let helped = frame(&app);
    assert!(!helped.contains("\x1b]8;id="), "{helped:?}");
    app.help = false;
    assert!(frame(&app).contains(&to), "and back");
}
