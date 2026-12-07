//! A typed ask's words on the ticket page (T-1786): the reason in the
//! needs-you ink, the `why` as Markdown folded to the room, and the whole of
//! it in the reader on Tab, the open sheet and its draft kept.
use super::phase2_answers::*;
use super::*;
use ratatui::style::Modifier;
use serde_json::Value;

pub(super) const UPLOADED: &str =
    "iPhone build 1.0.13 (3332) is uploaded to Apple — check it in App Store Connect and add your tester";

/// The owner's hand from the ticket's picture, its `why` as an agent can
/// send it once the board takes lines.
pub(super) const UPLOADED_WHY: &str = "Apple accepted the corrected upload at 12:56 IST. The GitLab job is red only because the upload tool misread a harmless log line after Apple's receipt — **do not retry it**.

1. **App Store Connect › Harbor › TestFlight › iOS:** wait for build 3332 to finish processing. If Apple e-mails a problem, tell me what it says.
2. If it shows **Missing Compliance:** Manage › *no non-exempt encryption* › Save.
3. **Internal Testing › group › Add Builds › 3332 › Invite Testers** (your tester must be an App Store Connect user), or External Testing (needs Apple's beta review).
4. **On an iPhone:** install over the old 1.0.0 app, Google sign-in, camera scan, read an NFC tag written from Android, then a brand-new blank tag (predicted to time out; filed as T-12).

Not verified: Apple's processing and everything on a real iPhone.";

pub(super) fn uploaded() -> Value {
    hand("ios", UPLOADED, json!({"kind":"step","why":UPLOADED_WHY}), 1730973780000)
}

/// The owner's second example's shape (2026-12-07), in invented words: a
/// `step` whose reason holds two thoughts, and whose `why` is one paragraph
/// with its steps run inline, its link and path past the first rows.
pub(super) const VENDOR: &str =
    "Submit the signed vendor form in the supplier portal — the finance seat is preparing the export it needs now";

pub(super) const VENDOR_UNBROKEN: &str = "The finance seat is still building the quarterly vendor export, and it has to finish before anything else can happen, so there is nothing for you to do yet. I will say \"export ready\" on this ticket the moment it lands. Then: 1) open Settings > Vendors > Forms in the supplier portal and choose New submission; 2) pick Quarterly terms > Upload and attach the export, together with the note \"Q4 terms\" from the contracts ticket; 3) check that build 4471 appears under Submissions > Pending. The portal is at https://portal.example.com/vendors/forms and the file will be at ~/exports/vendor-q4.csv. Reply done once it shows as pending, or tell me what the portal said.";

/// The same hand as an agent can write it once the board takes lines.
pub(super) const VENDOR_LISTED: &str = "Nothing to do yet: the finance seat is still building the quarterly vendor export. I will say **export ready** on this ticket when it lands.

Then, in the supplier portal:

1. **Settings › Vendors › Forms** › New submission.
2. **Quarterly terms › Upload**: attach `~/exports/vendor-q4.csv` and the note *Q4 terms* from the contracts ticket.
3. Check that build 4471 shows under **Submissions › Pending**.

The portal: https://portal.example.com/vendors/forms

Reply **done** once it is pending, or tell me what the portal said.";

pub(super) fn vendor(why: &str) -> Value {
    hand("vendor", VENDOR, json!({"kind":"step","why":why}), 1730973780000)
}

pub(super) const WIDE: (u16, u16) = (150, 40);

/// The row of `lines` holding `needle`, the first from `from`.
pub(super) fn row(lines: &[String], needle: &str) -> usize {
    lines
        .iter()
        .position(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no row holds {needle:?}:\n{}", lines.join("\n")))
}

/// The ink of the first cell of `needle` on the screen.
pub(super) fn ink_of(buf: &ratatui::buffer::Buffer, needle: &str) -> ratatui::style::Style {
    let area = buf.area;
    let want: Vec<String> = needle.chars().map(String::from).collect();
    for y in 0..area.height {
        let row: Vec<&str> = (0..area.width).map(|x| buf[(x, y)].symbol()).collect();
        if let Some(x) = row.windows(want.len()).position(|w| w == want.as_slice()) {
            return buf[(x as u16, y)].style();
        }
    }
    panic!("{needle:?} is not on the screen");
}

/// The selected hand's `why` rows: between its reason's last row and the
/// hint under them.
fn why_rows(lines: &[String], reason_end: &str) -> usize {
    row(lines, "tab more") - row(lines, reason_end) - 1
}

/// R4 (E5, E8, E9): the owner's hand, selected, is its reason and as many
/// `why` rows as the room takes, four at most, the cut marked `~` and the
/// rest counted on the hint; the answer rows push the `why` up to three at
/// 80×24, never off the screen.
#[test]
fn the_owners_hand_is_its_reason_and_the_why_the_room_takes() {
    let cases =
        [((120, 30), "add your tester", 4, 4), ((80, 24), "Connect and add your tester", 3, 3)];
    for (size, reason_end, closed, open) in cases {
        let mut p = Page::new(snapshot(vec![uploaded()]), size);
        let lines = p.lines();
        assert_eq!(why_rows(&lines, reason_end), closed, "{size:?}\n{}", lines.join("\n"));
        assert!(
            lines.iter().any(|l| l.trim_end().ends_with('~')),
            "cut marked:\n{}",
            lines.join("\n")
        );
        assert!(!p.text().contains("Not verified"), "the tail folded away");
        p.enter();
        let lines = p.lines();
        assert_eq!(why_rows(&lines, reason_end), open, "{size:?}\n{}", lines.join("\n"));
        let hint = &lines[row(&lines, "tab more")];
        assert!(hint.contains(" more rows ∙ tab more"), "counted: {hint}");
        for kept in ["I’ve done it", "Clarify…"] {
            row(&lines, kept);
        }
    }
}

/// R4 (D1, E8, E9): at 80×24 the open sheet takes its rows first and the
/// `why` the room left, the hint and every answer row kept; one more hand
/// on the rail is one row less of `why`.
#[test]
fn the_why_gives_way_to_the_answer_rows_never_the_hint() {
    for (hands, rows) in
        [(vec![vendor(VENDOR_UNBROKEN)], 4), (vec![paper(), vendor(VENDOR_UNBROKEN)], 3)]
    {
        let mut p = Page::new(snapshot(hands), (80, 24));
        select_open_hand(&mut p.app, "vendor");
        p.enter();
        let lines = p.lines();
        assert_eq!(why_rows(&lines, "needs now"), rows, "{}", lines.join("\n"));
        for kept in ["I’ve done it", "Reply…", "Clarify…"] {
            row(&lines, kept);
        }
    }
}

/// R4 (D2): the head and the reason wear the needs-you ink, bold; the
/// `why` is the page's own text, its emphasis kept.
#[test]
fn only_the_reason_wears_the_needs_you_ink() {
    for size in SIZES {
        let p = Page::new(snapshot(vec![uploaded()]), size);
        let buf = p.frame();
        let attn = p.app.theme.attn_text().fg;
        // The rail cuts its copy of the reason before these words.
        let reason = ink_of(&buf, "add your tester");
        assert_eq!(reason.fg, attn, "{size:?}");
        assert!(reason.add_modifier.contains(Modifier::BOLD), "{reason:?}");
        let why = ink_of(&buf, "Apple accepted");
        assert_ne!(why.fg, attn, "{size:?}: the why is no alarm");
        assert!(
            ink_of(&buf, "do not retry it").add_modifier.contains(Modifier::BOLD),
            "**…** kept"
        );
    }
}

/// R4 (E7): a `why` that fits is whole, with no cut and no hint.
#[test]
fn a_short_why_is_whole_with_no_hint() {
    for size in SIZES {
        let p = Page::new(snapshot(vec![step()]), size);
        let text = p.text();
        assert!(text.contains("They print once it is approved."), "{text}");
        assert!(!text.contains("tab more") && !text.contains("approved.~"), "{text}");
    }
}

/// R4 (D3, E10): an unselected hand is its reason alone; of nine open,
/// only the selected one shows its `why`.
#[test]
fn unselected_hands_are_their_reason_alone() {
    let nine: Vec<Value> = (0..9)
        .map(|i| {
            hand(
                &format!("h{i}"),
                &format!("Question {i}?"),
                json!({"kind":"question","why":format!("Because of reason number {i}.")}),
                1730973600000 + i,
            )
        })
        .collect();
    let mut p = Page::new(snapshot(nine), (120, 30));
    for at in [0, 4] {
        select_hand_from_top(&mut p.app, at);
        let text = p.text();
        for i in 0..9 {
            assert_eq!(text.contains(&format!("reason number {i}.")), i == at, "{i}:\n{text}");
        }
    }
    let mut p = Page::new(snapshot(vec![paper(), uploaded()]), (120, 30));
    assert!(p.text().contains(PAPER_WHY) && !p.text().contains("Apple accepted"));
    select_hand_from_top(&mut p.app, 1);
    assert!(!p.text().contains(PAPER_WHY) && p.text().contains("Apple accepted"));
}

/// The open reader on a raised hand, and its words.
fn reader_words(p: &Page) -> String {
    let crate::app::Mode::Editor(ed) = &p.app.mode else { panic!("no reader: {:?}", p.app.mode) };
    assert!(ed.reading && matches!(ed.purpose, crate::app::EditorPurpose::Hand { .. }));
    ed.body.as_str().to_string()
}

/// R5 (E11): `tab` reads the whole hand from the page and from every step
/// of its open sheet, and Esc or `tab` comes back to the page as it was:
/// the sheet, its step, the cursor and the words typed.
#[test]
fn tab_reads_the_whole_hand_and_comes_back_to_the_sheet_as_it_was() {
    type Setup = fn(&mut Page);
    let steps: [(&str, fn() -> Value, Setup); 5] = [
        ("page", uploaded, |_| {}),
        ("choosing", uploaded, |p| {
            p.enter();
            p.press(KeyCode::Down);
        }),
        ("replying", uploaded, |p| {
            p.enter();
            p.press(KeyCode::Down);
            p.enter();
            p.typed("Processing done");
        }),
        ("noting", paper, |p| {
            p.enter();
            p.press(KeyCode::Char('n'));
            p.typed("heavier");
        }),
        ("a question", question, |p| {
            p.enter();
            p.typed("Winter sale");
        }),
    ];
    for (what, raised, setup) in steps {
        for back in [KeyCode::Esc, KeyCode::Tab] {
            let mut p = Page::new(snapshot(vec![raised()]), (80, 24));
            setup(&mut p);
            let before = p.text();
            let sheet = format!("{:?}", p.app.answers.sheet);
            p.press(KeyCode::Tab);
            let words = reader_words(&p);
            let h = p.app.board.ticket(ulid_n(5)).unwrap().open_hands[0].clone();
            assert!(words.starts_with(&h.reason), "{what}: {words}");
            assert!(words.contains(&h.ask.as_ref().unwrap().why), "{what}: the whole why: {words}");
            p.press(back);
            assert!(matches!(p.app.mode, crate::app::Mode::Normal), "{what}: {back:?} closes");
            assert_eq!(format!("{:?}", p.app.answers.sheet), sheet, "{what}: the sheet as it was");
            assert_eq!(p.text(), before, "{what}: the page as it was");
            p.untouched();
        }
    }
}

/// R5 (E12): an answered hand reads its words on `tab` too.
#[test]
fn tab_reads_an_answered_hand() {
    let mut p = Page::new(snapshot(vec![uploaded(), paper()]), (120, 30));
    let mut closed = uploaded();
    closed["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
    closed["closed_ms"] = json!(1730973900000u64);
    let mut b = snapshot(vec![paper()]);
    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(b);
    assert_eq!(p.app.reading_hand(ulid_n(5)).as_deref(), Some("ios"));
    p.press(KeyCode::Tab);
    assert!(reader_words(&p).contains("Not verified: Apple's processing"));
}

/// A `why` whose link and command are only in its folded tail.
pub(super) const TAIL_WHY: &str =
    "One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive: see https://example.com/hidden and run `cargo xtask export`.";

fn tail_links() -> Value {
    hand("tail", "Check the export", json!({"kind":"step","why":TAIL_WHY}), 1730973780000)
}

/// R6 (E13): a link or command folded away is not on the page's walk,
/// and is on the reader's.
#[test]
fn a_folded_link_is_walked_in_the_reader_never_on_the_page() {
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![tail_links()]), size);
        assert!(!p.text().contains("example.com/hidden"));
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(p.app.picked_link(), None, "{size:?}: nothing on the page to walk");
        p.press(KeyCode::Tab);
        let crate::app::Mode::Editor(ed) = &p.app.mode else { panic!("reader") };
        let walked: Vec<String> =
            p.app.reader_links(ed).iter().map(|(_, l)| l.text.clone()).collect();
        assert!(walked.iter().any(|t| t.contains("example.com/hidden")), "{walked:?}");
        assert!(walked.iter().any(|t| t.contains("cargo xtask export")), "{walked:?}");
    }
}

/// R6 (E14): a link picked on the page is let go when the reader opens,
/// so nothing points at a row that moved.
#[test]
fn opening_the_reader_lets_the_picked_link_go() {
    let mut p = Page::new(snapshot(vec![step()]), (120, 30));
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert!(p.app.picked_link().is_some_and(|l| l.text.contains("example.com/proofs")));
    p.press(KeyCode::Tab);
    p.press(KeyCode::Esc);
    assert_eq!(p.app.picked_link(), None);
}

fn golden_at(name: &str, p: &Page) {
    golden(&format!("person_hands/{name}_{}x{}", p.size.0, p.size.1), &p.lines());
}

/// The owner's hand's frames: selected, answering, and its reader.
#[test]
fn owners_hand_frames() {
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![paper(), uploaded()]), size);
        select_hand_from_top(&mut p.app, 1);
        golden_at("folded_selected", &p);
        p.enter();
        golden_at("folded_answer", &p);
        p.press(KeyCode::Tab);
        golden_at("folded_reader", &p);
    }
}

/// The owner's second example (2026-12-07): a step whose reason holds two
/// thoughts and whose `why` is one unbroken paragraph with its steps run
/// inline. The page keeps the reason alone in the needs-you ink and four
/// rows of the paragraph, the hint in view; the link and the path past
/// them are not walked there; the reader wraps the whole of it. The board
/// does not guess at inline numbering: it stays one paragraph.
#[test]
fn an_unbroken_step_folds_and_the_reader_wraps_it_whole() {
    for size in [WIDE, (80, 24)] {
        let mut p = Page::new(snapshot(vec![vendor(VENDOR_UNBROKEN)]), size);
        let lines = p.lines();
        let head = row(&lines, "raised a hand");
        let reason_end = row(&lines, "needs now");
        assert!(reason_end - head <= 2, "{size:?}: the reason in two rows at most");
        assert!(
            why_rows(&lines, "needs now") <= crate::ui::ticket::hand_words::WHY_ROWS,
            "{size:?}"
        );
        let buf = p.frame();
        let attn = p.app.theme.attn_text().fg;
        assert_eq!(ink_of(&buf, "needs now").fg, attn, "{size:?}");
        assert_ne!(ink_of(&buf, "The finance seat is still").fg, attn, "{size:?}");
        let text = p.text();
        assert!(!text.contains("portal.example.com") && !text.contains("~/exports"), "{text}");
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(p.app.picked_link(), None, "{size:?}: the hidden link is not walked");
        golden_at("unbroken_step", &p);
        p.press(KeyCode::Tab);
        assert_eq!(reader_words(&p), format!("{VENDOR}\n\n{VENDOR_UNBROKEN}"));
        let lines = p.lines();
        assert!(lines.iter().all(|l| l.chars().count() <= size.0 as usize));
        let at = row(&lines, "The finance seat is still");
        let end = row(&lines, "the portal said.");
        assert!(end > at + 3, "{size:?}: wrapped to the measure, one paragraph");
        golden_at("unbroken_reader", &p);
        p.press(KeyCode::Esc);
        assert!(matches!(p.app.mode, crate::app::Mode::Normal));
    }
}

/// The same hand with lines and a list, as an agent can send it now: the
/// page's first rows are the agent's first words, and the reader sets
/// each step on its own row.
#[test]
fn a_listed_step_reads_its_first_words_and_its_steps_on_their_rows() {
    for size in [WIDE, (80, 24)] {
        let mut p = Page::new(snapshot(vec![vendor(VENDOR_LISTED)]), size);
        let lines = p.lines();
        assert_eq!(row(&lines, "Nothing to do yet"), row(&lines, "needs now") + 1, "{size:?}");
        row(&lines, "tab more");
        golden_at("listed_step", &p);
        p.press(KeyCode::Tab);
        let lines = p.lines();
        for step in ["1. Settings › Vendors", "2. Quarterly terms", "3. Check that build"] {
            assert!(lines[row(&lines, step)].trim_start().starts_with(step), "{size:?} {step}");
        }
        golden_at("listed_reader", &p);
    }
}
