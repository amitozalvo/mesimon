//! The selected ask's heading and controls.
use super::*;

fn assert_ask_controls(lowered: bool) {
    for (w, h) in SIZES {
        let mut app = proof_reader("h3");
        let mut frame = cells(&app, w, h);
        // Lowered elsewhere, its row kept (`X` takes it away, T-1962).
        if lowered {
            app.lower_elsewhere(ulid_n(5), "h3");
            frame = cells(&app, w, h);
        }
        assert_eq!(marked_rail_reason(&frame).as_deref(), Some(REASONS[2]));
        assert_eq!(app.open_hand_ids(ulid_n(5)).contains(&"h3"), !lowered);
        let seen = jump_control(&app, &frame);

        // Repaint with unread native replies as well. Use the document key
        // of the measured preview; ask rows need not maintain an unread mark.
        let doc = app.preview.view.get().key.unwrap();
        let first = app.page_transcripts[&uuid_n(51)].messages()[0].key;
        app.page_unseen.set(Some((doc, first)));
        let unseen = cells(&app, w, h);
        let unread = jump_control(&app, &unseen);
        assert_no_ask_markers(&unseen);
        assert_eq!([seen, unread], [(None, None), (None, None)], "jump label and End target");
    }
}

#[test]
fn an_open_ask_has_no_jump_to_bottom_target() {
    assert_ask_controls(false);
}

#[test]
fn a_retained_lowered_ask_has_no_jump_to_bottom_target() {
    assert_ask_controls(true);
}

/// A plain hand's heading offers no `X` at either size, and the page's `X`
/// lowers nothing (T-1962): `X` is a decided proposal's alone, the hand is
/// lowered from its sheet.
#[test]
fn a_plain_hands_heading_offers_no_x_at_both_sizes() {
    for (w, h) in SIZES {
        let mut app = review::csv_ticket();
        app.seed_pref(|p| p.mouse = false);
        if w == 80 {
            key(&mut app, KeyCode::Tab);
        }
        select_open_hand(&mut app, "h2");
        let frame = render(&app, w, h);
        let lines = preview(&cells(&app, w, h));
        spot_of(&lines, "› ! agy raised a hand");
        assert!(!lines.join("\n").contains("X dismiss"), "{lines:#?}");
        assert!(frame.last().unwrap().contains("enter answer"), "{frame:#?}");
        key(&mut app, KeyCode::Char('X'));
        assert_eq!(app.open_hand_ids(ulid_n(5)), ["h1", "h2", "h3"]);
    }
}
