//! A ticket key's tip (T-1576): walked to with `^n`, or under the pointer,
//! a key naming another ticket hangs a small framed box with that ticket's
//! title and column, its notch over the key. The frames the person
//! approved: a frame, a notch, a raised ground, a shadow, the key lit,
//! `enter open` in the edge only while walked.

use super::*;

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
    let user = |text: &str| {
        serde_json::json!({ "uuid": text, "type": "user", "message": { "role": "user", "content": text } })
            .to_string()
    };
    let said = |text: &str| {
        serde_json::json!({ "uuid": text, "type": "assistant", "message": { "role": "assistant",
            "content": [{ "type": "text", "text": text }] } })
        .to_string()
    };
    let lines = [
        user("Where did the order come from?"),
        said("The research is at https://mesimon.dev/research for the long version."),
        user("And the key?"),
        said(words),
    ];
    let jsonl: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let path = write_transcript(name, &jsonl);
    let mut b = fixture_archived();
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
    assert!(!shows_tip(&render(&app, 120, 30)) || !matches!(app.screen, Screen::Ticket { ticket, .. } if ticket == ulid_n(3)));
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
    assert!(!lines[ky as usize + 4].contains("enter open"), "a plain edge:\n{text}");
    assert!(lines[ky as usize + 4].contains("──╯"), "{text}");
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

/// The hover reads a key as the link finder does: a key inside a longer
/// word is no key, and neither is the page's own, nor one no ticket wears.
#[test]
fn a_key_inside_another_word_hangs_no_tip() {
    let words = "Seen: MESIMON_TICKET=T-1 jira:T-1 T-1's msmn/T-1-x ?id=T-1 T-3 T-999 (T-1)";
    let (mut app, path) = app_saying("tip-words", words);
    let lines = render(&app, 120, 30);
    let row = lines.iter().position(|l| l.contains("Seen:")).unwrap();
    let line = &lines[row];
    let at = |needle: &str, off: usize| (line.find(needle).unwrap() + off) as u16;
    for (needle, off) in [
        ("MESIMON_TICKET", 15),
        ("jira:", 5),
        ("T-1's", 1),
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
    let (mut app, path) = app_saying("tip-archived", "It replaced T-7, long gone.");
    let lines = render(&app, 120, 30);
    let (kx, ky) = spot(&lines, "T-7,");
    app.pointer.set(Some((kx, ky)));
    assert!(app.board.ticket_by_key("T-7").is_none(), "the snapshot holds no archive");
    assert!(!render(&app, 120, 30).join("\n").contains("Painted accent bar"));
    let mut t7 = fixture_archived().tickets.into_iter().find(|t| t.id == ulid_n(7)).unwrap();
    t7.title = "Painted accent bar".into();
    std::sync::Arc::make_mut(&mut app.board).tickets.push(t7);
    let lines = render(&app, 120, 30);
    let text = lines.join("\n");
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

/// The narrow page (one zone, the preview under the rail): the tip hangs
/// inside the preview's words and the footer stays clear.
#[test]
fn a_tip_on_the_narrow_page_stays_in_the_preview() {
    let (mut app, path) = app_saying(
        "tip-narrow",
        "The walk came from T-1, and the bottom-up order came later, as the notes say.",
    );
    // Narrow, the conversation is read under the rail while the person
    // reads an asker's words (phase 1).
    app.page_reading.set(Some(uuid_n(31)));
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

/// The transcript dialog: the tip hangs inside its frame.
#[test]
fn a_tip_in_the_transcript_dialog_hangs_inside_its_frame() {
    let (mut app, path) = app_saying("tip-transcript", "The walk came from T-1, measured since.");
    app.screen = Screen::Board;
    app.cursor_col = 1;
    app.cursor_row = Some(0);
    press(&mut app, '}');
    assert!(matches!(app.mode, Mode::Transcript { .. }), "{:?}", app.mode);
    let _ = cells(&app, 120, 30);
    next_link(&mut app);
    let lines = lines_of(&risen(&mut app, 120, 30));
    let text = lines.join("\n");
    assert!(shows_tip(&lines), "{text}");
    let (kx, ky) = spot(&lines, "T-1,");
    let row = &lines[ky as usize + 2];
    let right = row.rfind("│").unwrap_or_else(|| panic!("{text}"));
    let inner = row[..right].rfind("│").unwrap();
    assert!(inner > kx as usize, "the box's edge inside the dialog's:\n{text}");
    golden("transcript_link_tip_120x30", &lines);
    let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
}
