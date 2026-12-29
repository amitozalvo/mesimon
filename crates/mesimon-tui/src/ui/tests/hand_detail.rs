//! A typed ask's words on the ticket page (T-1786): the reason in the
//! needs-you ink, the `why` as Markdown folded to the room, and the whole of
//! it on the whole screen on Enter, then Tab (T-1931, T-2029), the open sheet
//! and its draft kept.
use super::hand_open::{onto_whole_screen, SPLIT};
use super::phase2_answers::*;
use super::*;
use ratatui::style::Modifier;
use serde_json::Value;

/// The page's fold is its split layout's: full screen, and so on every
/// smaller window (T-2180), a hand is whole.
const SPLITS: [(u16, u16); 2] = [SPLIT, (120, 30)];

pub(super) const UPLOADED: &str =
    "Desktop build 2.4.7 (5120) is uploaded to the store — check it in Release Desk and add your tester";

/// The owner's first picture's shape, in invented words: a two-thought
/// reason, and a `why` as an agent can send it once the board takes lines,
/// a lead paragraph, four bold-led steps and a closing line.
pub(super) const UPLOADED_WHY: &str = "The store accepted the corrected upload at 12:56 UTC. The CI job is red only because the upload tool misread a harmless log line after the receipt — **do not retry it**.

1. **Release Desk › Fernlight › Previews › Desktop:** wait for build 5120 to finish processing. If the store e-mails a problem, tell me what it says.
2. If it shows **Missing Signature:** Manage › *no unsigned plugins at all* › Save.
3. **Preview Rings › group › Add Builds › 5120 › Invite Testers** (your tester must be a Release Desk user), or the Public Preview (needs the store's own review).
4. **On a test laptop:** install over the old 2.3.0 app, single sign-on, webcam scan, open a project saved on Linux, then a brand-new blank project (predicted to time out; filed).

Not verified: the store's processing and everything on a real laptop.";

pub(super) fn uploaded() -> Value {
    hand("desk", UPLOADED, json!({"kind":"step","why":UPLOADED_WHY}), 1730973780000)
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
    row(lines, "more rows ∙") - row(lines, reason_end) - 1
}

/// R4 (E5, E8, E9): the owner's hand, selected, is its reason and as many
/// `why` rows as the room takes, four at most, the cut marked `~` and the
/// rest counted on the hint; the answer rows push the `why` up, never off
/// the screen.
#[test]
fn the_owners_hand_is_its_reason_and_the_why_the_room_takes() {
    let cases = [((120, 30), "add your tester", 4, 4), (SPLIT, "Desk and add your tester", 3, 3)];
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

/// R4 (D1, E8, E9): on the smallest split page the open sheet takes its rows
/// first and the `why` the room left, the hint and every answer row kept;
/// another hand on the rail costs it nothing.
#[test]
fn the_why_gives_way_to_the_answer_rows_never_the_hint() {
    for (hands, rows) in
        [(vec![vendor(VENDOR_UNBROKEN)], 4), (vec![paper(), vendor(VENDOR_UNBROKEN)], 4)]
    {
        let mut p = Page::new(snapshot(hands), SPLIT);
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
        let why = ink_of(&buf, "store accepted");
        assert_ne!(why.fg, attn, "{size:?}: the why is no alarm");
        assert!(ink_of(&buf, "not retry it").add_modifier.contains(Modifier::BOLD), "**…** kept");
    }
}

/// R4 (E7): a `why` that fits is whole, with no cut and no hint.
#[test]
fn a_short_why_is_whole_with_no_hint() {
    for size in SIZES {
        let p = Page::new(snapshot(vec![step()]), size);
        let text = p.text();
        assert!(text.contains("They print once it is approved."), "{text}");
        assert!(
            !text.contains("enter more")
                && !text.contains("tab more")
                && !text.contains("approved.~"),
            "{text}"
        );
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
    assert!(p.text().contains(PAPER_WHY) && !p.text().contains("store accepted"));
    select_hand_from_top(&mut p.app, 1);
    assert!(!p.text().contains(PAPER_WHY) && p.text().contains("store accepted"));
}

/// The open reader on a raised hand, and its words.
fn reader_words(p: &Page) -> String {
    let crate::app::Mode::Editor(ed) = &p.app.mode else { panic!("no reader: {:?}", p.app.mode) };
    assert!(ed.reading && matches!(ed.purpose, crate::app::EditorPurpose::Hand { .. }));
    ed.body.as_str().to_string()
}

/// The hand on the whole screen (T-1931), and the screen's words: the
/// HAND header, nothing of the page's rail.
/// A frozen-clock page taken past the whole screen's rise in or out, which
/// its clock never ends (`hand_open` walks the rise on a moving one).
pub(super) fn still(p: &Page) {
    p.frame();
    p.app.answers.open.full_motion.set(None);
}

pub(super) fn full_text(p: &Page) -> String {
    still(p);
    assert!(p.app.hand_full(), "not on the whole screen: {:?}", p.app.answers.sheet);
    let text = p.text();
    assert!(text.lines().next().is_some_and(|l| l.contains(" HAND ")), "{text}");
    assert!(!text.contains("SESSIONS") && !text.contains("NEEDS YOU"), "{text}");
    text
}

/// R5 (E11), T-1931: `tab` opens the whole hand on the whole screen from
/// every step of its open sheet, and `tab` comes back to
/// the page as it was: the sheet, its step, the cursor and the words typed.
/// Esc does too where its step would fold the hand; in a field it leaves
/// the field first, as it does in place.
#[test]
fn tab_reads_the_whole_hand_and_comes_back_to_the_sheet_as_it_was() {
    type Step = (&'static str, fn() -> Value, fn(&mut Page));
    let steps: [Step; 5] = [
        ("opened", uploaded, |p| p.enter()),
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
            onto_whole_screen(&mut p);
            let words = full_text(&p);
            let h = p.app.board.ticket(ulid_n(5)).unwrap().open_hands[0].clone();
            let lead: String = h.reason.chars().take(30).collect();
            assert!(words.contains(&lead), "{what}: {words}");
            // The whole why, or as much as the room holds with the rest a
            // scroll away under the head.
            let why = &h.ask.as_ref().unwrap().why;
            let last = why.split_whitespace().rev().take(3).collect::<Vec<_>>();
            let whole = last.iter().all(|w| words.contains(w.trim_matches(['*', '.'])));
            assert!(whole || words.contains("more rows ∙"), "{what}: the whole why: {words}");
            let lead: String = why.chars().take(20).collect();
            assert!(words.contains(&lead), "{what}: {words}");
            p.press(back);
            still(&p);
            let in_field = matches!(what, "replying" | "noting");
            if back == KeyCode::Esc && in_field {
                assert!(p.app.hand_full(), "{what}: Esc leaves the field first");
                continue;
            }
            assert!(!p.app.hand_full(), "{what}: {back:?} goes back");
            assert_eq!(format!("{:?}", p.app.answers.sheet), sheet, "{what}: the sheet as it was");
            assert_eq!(p.text(), before, "{what}: the page as it was");
            p.untouched();
        }
    }
}

/// R5 (E12), T-2131: an answered hand without a detail opens nothing on
/// Enter; `tab`, the page's full screen, reads its words.
#[test]
fn tab_reads_an_answered_hand_that_enter_leaves_shut() {
    let mut p = Page::new(snapshot(vec![uploaded(), paper()]), (120, 30));
    let mut closed = uploaded();
    closed["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
    closed["closed_ms"] = json!(1730973900000u64);
    let mut b = snapshot(vec![paper()]);
    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(b);
    assert_eq!(p.app.reading_hand(ulid_n(5)).as_deref(), Some("desk"));
    p.enter();
    assert!(p.app.answers.sheet.is_none() && !p.app.page_full(), "{}", p.text());
    p.press(KeyCode::Tab);
    still(&p);
    assert!(p.app.page_full());
    assert!(p.text().contains("Not verified: the store's processing"), "{}", p.text());
}

/// A `why` whose link and command are only in its folded tail.
pub(super) const TAIL_WHY: &str =
    "One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive: see https://example.com/hidden and run `cargo xtask export`.";

fn tail_links() -> Value {
    hand("tail", "Check the export", json!({"kind":"step","why":TAIL_WHY}), 1730973780000)
}

/// R6 (E13): a link or command folded away is not on the page's walk,
/// and is on the whole screen's (T-1931).
#[test]
fn a_folded_link_is_walked_in_the_reader_never_on_the_page() {
    for size in SPLITS {
        let mut p = Page::new(snapshot(vec![tail_links()]), size);
        assert!(!p.text().contains("example.com/hidden"));
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        assert_eq!(p.app.picked_link(), None, "{size:?}: nothing on the page to walk");
        onto_whole_screen(&mut p);
        full_text(&p);
        let walked = sheet_walk(&mut p);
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
    onto_whole_screen(&mut p);
    still(&p);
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
        onto_whole_screen(&mut p);
        still(&p);
        golden_at("folded_full", &p);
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
    for size in [WIDE, SPLIT] {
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
        onto_whole_screen(&mut p);
        let text = full_text(&p);
        assert!(text.contains("~/exports/vendor-q4.csv") && text.contains("the portal said."));
        let lines = p.lines();
        assert!(lines.iter().all(|l| l.chars().count() <= size.0 as usize));
        let at = row(&lines, "The finance seat is still");
        let end = row(&lines, "the portal said.");
        assert!(end > at + 3, "{size:?}: wrapped to the measure, one paragraph");
        golden_at("unbroken_full", &p);
        p.press(KeyCode::Esc);
        assert!(!p.app.hand_full());
    }
    // No room for the rail: the page has it whole at once.
    let p = Page::new(snapshot(vec![vendor(VENDOR_UNBROKEN)]), (80, 24));
    assert!(p.text().contains("the portal said."), "{}", p.text());
    golden_at("unbroken_step", &p);
}

/// The same hand with lines and a list, as an agent can send it now: the
/// page's first rows are the agent's first words, and the reader sets
/// each step on its own row.
#[test]
fn a_listed_step_reads_its_first_words_and_its_steps_on_their_rows() {
    for size in [WIDE, SPLIT] {
        let mut p = Page::new(snapshot(vec![vendor(VENDOR_LISTED)]), size);
        let lines = p.lines();
        assert_eq!(row(&lines, "Nothing to do yet"), row(&lines, "needs now") + 1, "{size:?}");
        row(&lines, "tab more");
        golden_at("listed_step", &p);
        onto_whole_screen(&mut p);
        still(&p);
        let lines = p.lines();
        for step in ["1. Settings › Vendors", "2. Quarterly terms", "3. Check that build"] {
            assert!(lines[row(&lines, step)].trim_start().starts_with(step), "{size:?} {step}");
        }
        golden_at("listed_full", &p);
    }
}

// ---- the cold review's inputs (T-1786) -------------------------------------

/// Every link `^n` reaches on the page, walked to its end.
fn walked(p: &mut Page) -> Vec<String> {
    let mut seen = Vec::new();
    for _ in 0..8 {
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        match p.app.picked_link() {
            Some(l) if !seen.contains(&l.text) => seen.push(l.text),
            _ => break,
        }
    }
    seen
}

/// Blocker 1: a folded link that shares its first characters with a drawn
/// one, or a folded command whose words the reason says as prose, is not
/// on the page's walk: what is drawn is decided by the occurrence the
/// renderer laid, never by matching text.
#[test]
fn a_folded_link_is_not_walked_however_like_a_drawn_one_it_reads() {
    let why =
        "One.\n\nTwo.\n\nThree.\n\nFour.\n\nThen https://example.org/private and `cargo check`.";
    for size in SPLITS {
        let h = hand(
            "twin",
            "Read https://example.org/public then run cargo check",
            json!({"kind":"step","why":why}),
            1,
        );
        let mut p = Page::new(snapshot(vec![h]), size);
        assert!(!p.text().contains("private"), "{}", p.text());
        let walked = walked(&mut p);
        assert_eq!(walked, ["https://example.org/public"], "{size:?}");
    }
}

/// Blocker 4a: the hint takes a row only where rows are cut: four one-row
/// bullets where three and a hint fit are four rows and no hint.
#[test]
fn the_hint_takes_a_row_only_where_rows_are_cut() {
    let h = hand("four", "Check the list", json!({"kind":"step","why":"- a\n- b\n- c\n- d"}), 1);
    let mut p = Page::new(snapshot(vec![paper(), vendor(VENDOR_UNBROKEN), h]), SPLIT);
    select_open_hand(&mut p.app, "four");
    p.enter();
    let text = p.text();
    for item in ["• a", "• b", "• c", "• d"] {
        assert!(text.contains(item), "{item}: {text}");
    }
    assert!(!text.contains("more row"), "{text}");
}

/// Blocker 5: the reader's link and the reader leave on Esc, one each; a
/// pick in the open sheet does not outlive a trip to the reader.
#[test]
fn the_readers_link_and_the_reader_go_on_esc_and_no_pick_survives_the_trip() {
    let mut p = Page::new(snapshot(vec![tail_links()]), (120, 30));
    onto_whole_screen(&mut p);
    still(&p);
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    let link = || p.app.answers.sheet.as_ref().and_then(|s| s.link);
    assert!(link().is_some(), "a link picked on the whole screen");
    p.press(KeyCode::Esc);
    assert_eq!(p.app.answers.sheet.as_ref().and_then(|s| s.link), None, "the first Esc lets it go");
    full_text(&p);
    p.press(KeyCode::Esc);
    assert!(!p.app.hand_full() && p.app.answers.sheet.is_some(), "the second leaves");

    // A decision of before the target was its own: two addresses, the
    // second never drawn, both walked in the sheet.
    let mut both = paper();
    both["ask"]["url"] = json!("https://example.com/quote");
    both["ask"]["context_url"] = json!("https://example.com/hidden-proof");
    let mut p = Page::new(snapshot(vec![both]), (120, 30));
    p.enter();
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert!(p.app.answers.sheet.as_ref().unwrap().link.is_some());
    onto_whole_screen(&mut p);
    still(&p);
    p.press(KeyCode::Esc);
    assert_eq!(p.app.answers.sheet.as_ref().unwrap().link, None, "no pick survives the trip");
    p.enter();
    assert!(!p.app.status.contains("hidden-proof"), "{}", p.app.status);
}

/// Blocker 6: a row lowered elsewhere that the board no longer keeps a
/// record of still reads on Enter: the reader opens on the words the row
/// holds. (`X` takes its own row away, T-1962.)
#[test]
fn a_kept_row_with_no_record_reads_its_words() {
    let mut p = Page::new(snapshot(vec![legacy()]), (120, 30));
    p.refresh(snapshot(vec![]));
    assert_eq!(p.app.reading_hand(ulid_n(5)).as_deref(), Some("paper"), "the row stays");
    p.enter();
    assert_eq!(reader_words(&p), PAPER);
}

// ---- round 3 (T-1786): the page's stops, the sheet's window, the reason ---

/// The whole screen's walk, from the page: Enter, Tab, then `^n` to its end.
fn reader_walk(p: &mut Page) -> Vec<String> {
    onto_whole_screen(p);
    full_text(p);
    sheet_walk(p)
}

/// Review round 2, 1: a link inside the `why` is never a page stop, drawn
/// or folded, so an address cut off a long fenced line is never Enter's;
/// the Reader walks it.
#[test]
fn a_why_link_is_the_readers_never_a_page_stop() {
    let fenced = format!("```text\n{} https://hidden.example/report\n```", "x".repeat(100));
    for (why, size) in
        [(fenced.as_str(), SPLIT), ("See https://shown.example/doc before you start.", (120, 30))]
    {
        let h = hand("why", "Read the report", json!({"kind":"step","why":why}), 1);
        let mut p = Page::new(snapshot(vec![h]), size);
        assert_eq!(walked(&mut p), Vec::<String>::new(), "{why}");
        let read = reader_walk(&mut p);
        assert_eq!(read.len(), 1, "the Reader walks it: {read:?}");
    }
}

/// A revision that adds a link to the `why` before the hand's link row: the
/// held pick keeps main's ordinal, which now names the `why`'s link, and a
/// `why` link is never a page stop, so the pick is let go, never moved.
#[test]
fn a_why_revision_never_moves_the_pick_onto_a_why_link() {
    let raise = |last: &str| {
        let why = format!("One.\n\nTwo.\n\nThree.\n\nFour.\n\n{last}");
        let h = hand(
            "export",
            "Check the export",
            json!({"kind":"step","why":why,"url":"https://q.example/form"}),
            1,
        );
        snapshot(vec![h])
    };
    let mut p = Page::new(raise("No address."), (120, 30));
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(p.app.picked_link().map(|l| l.text), Some("https://q.example/form".into()));
    // Main's ordinals: the new `why` link takes the form's, and it is the
    // reader's, so the pick names no page stop and Enter opens nothing.
    p.refresh(raise("Extra https://h.example/new"));
    p.frame();
    assert_eq!(p.app.picked_link(), None);
}

/// The new ticket key occupies the held ordinal. The next frame must
/// leave its ordinary ticket mark available to the pointer.
pub(super) fn assert_revised_why_ticket_opens(app: &mut App) {
    use ratatui::crossterm::event::{MouseButton, MouseEventKind};

    let (x, y) = spot_of(&render(app, 120, 30), "Depends on T-1");
    assert_eq!(app.picked_link(), None);
    let at = (x + "Depends on ".width() as u16, y);
    mouse(app, MouseEventKind::Moved, at);
    let hovered = render(app, 120, 30).join("\n");
    assert!(hovered.contains("Decay treatments") && hovered.contains("^click open"), "{hovered}");
    tip::mouse_press(app, MouseButton::Left, KeyModifiers::CONTROL, at);
    assert_eq!(app.ticket_page(), Some(ulid_n(1)));
}

#[test]
fn a_revised_why_ticket_keeps_hover_and_ctrl_click() {
    let raise = |why: &str, revision| {
        let ask = json!({"kind":"step","why":why,"url":"https://q.example/form"});
        let mut h = hand("export", "Check the export", ask, 1);
        h["revision"] = json!(revision);
        snapshot(vec![h])
    };
    let mut p = Page::new(raise("No address.", 1), (120, 30));
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(p.app.picked_link().unwrap().text, "https://q.example/form");
    p.refresh(raise("Depends on T-1", 2));
    assert_revised_why_ticket_opens(&mut p.app);
}

/// A pick on a hand's link row is let go once the hand folds to its
/// reason, never moved, and does not come back with it.
#[test]
fn a_link_row_pick_is_let_go_when_its_hand_folds() {
    let h = hand(
        "pick",
        "Check the form",
        json!({"kind":"step","why":"One.","url":"https://example.org/c"}),
        1,
    );
    let mut p = Page::new(snapshot(vec![paper(), h]), (120, 30));
    select_open_hand(&mut p.app, "pick");
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(p.app.picked_link().map(|l| l.text), Some("https://example.org/c".into()));
    select_open_hand(&mut p.app, "paper");
    p.frame();
    assert_eq!(p.app.picked_link(), None);
    select_open_hand(&mut p.app, "pick");
    p.frame();
    assert_eq!(p.app.picked_link(), None);
}

/// Review round 2, 4: in a small room every line of a wrapped choice is
/// reachable, the window the page had before T-1786.
#[test]
fn every_line_of_a_wrapped_choice_is_reachable() {
    let mut options: Vec<String> = (1..=9).map(|n| format!("Choice {n}")).collect();
    options[4] =
        (1..=7).map(|n| format!("LINE{n}{}", "x".repeat(58))).collect::<Vec<_>>().join(" ");
    let batch = hand(
        "batch",
        "Choose a batch",
        json!({"kind":"decision","why":"One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.","options":options}),
        1730973600000,
    );
    let other = |id: &str, at: u64| {
        hand(id, &format!("Other {id}?"), json!({"kind":"question","why":"Short."}), at)
    };
    let hands = vec![paper(), other("o1", 1730973610000), other("o2", 1730973620000), batch];
    let mut p = Page::new(snapshot(hands), (80, 24));
    select_open_hand(&mut p.app, "batch");
    p.enter();
    let mut seen = p.text();
    for _ in 0..10 {
        p.press(KeyCode::Down);
        seen.push_str(&p.text());
    }
    for n in 1..=7 {
        assert!(seen.contains(&format!("LINE{n}")), "LINE{n} never shown");
    }
}

/// The verifier's row 5: at 80×24 with six hands a decision's fold leaves
/// room for its link row, with no cut mark on the hint; every choice and
/// Clarify are reached with Down.
#[test]
fn a_short_room_keeps_the_link_row_and_every_choice() {
    let para = "Each mirror region serves a different set of readers and costs a different amount to keep.";
    let why = [para; 4].join("\n\n");
    let options: Vec<String> = (1..=9).map(|n| format!("Option 0{n}: region r{n}")).collect();
    let mirror = hand(
        "mirror",
        "Which region should the mirror use?",
        json!({"kind":"decision","why":why,"options":options,"url":"https://example.org/sheet"}),
        1730973700000,
    );
    let mut v2 = vendor(VENDOR_UNBROKEN);
    v2["id"] = json!("v2");
    let hands = vec![paper(), run(), question(), vendor(VENDOR_UNBROKEN), v2, mirror];
    let mut p = Page::new(snapshot(hands), SPLIT);
    select_open_hand(&mut p.app, "mirror");
    let lines = p.lines();
    let hint = &lines[row(&lines, "tab more")];
    assert!(!hint.trim_end().ends_with('~'), "{}", lines.join("\n"));
    row(&lines, "https://example.org/sheet");
    p.enter();
    let mut seen = p.text();
    for _ in 0..9 {
        p.press(KeyCode::Down);
        seen.push_str(&p.text());
    }
    for n in 1..=9 {
        assert!(seen.contains(&format!("Option 0{n}")), "choice {n}");
    }
    assert!(p.text().contains("❯ Clarify"), "Clarify after them: {}", p.text());
}

/// Review round 2, 7: the reason is drawn as main draws a hand's reason, so
/// a wrapped address and a backticked command are its stops, by main's code.
#[test]
fn a_reasons_links_are_stops() {
    let url = format!("https://site.example/{}", "z".repeat(95));
    for (reason, stop) in [
        (format!("Read {url}"), url.as_str()),
        ("Please run `cargo check`".to_string(), "cargo check"),
    ] {
        let h = hand("r", &reason, json!({"kind":"step","why":"Why."}), 1);
        let mut p = Page::new(snapshot(vec![h]), (80, 24));
        assert_eq!(walked(&mut p), [stop], "{reason}");
    }
}

/// The verifier's row 6: a reason the renderer leaves no words of is its
/// text, on the page and as the Reader's first line.
#[test]
fn a_reason_of_a_rule_is_its_text_on_the_page_and_in_the_reader() {
    let h = hand("rule", "---", json!({"kind":"step","why":"---\n\nA body under a rule."}), 1);
    let mut p = Page::new(snapshot(vec![h]), (120, 30));
    assert!(p.lines().iter().any(|l| l.contains("▎ ---")), "{}", p.text());
    onto_whole_screen(&mut p);
    full_text(&p);
    let lines = p.lines();
    let first = lines.iter().position(|l| l.contains("raised a hand")).unwrap();
    let body = lines[first + 1..].iter().find(|l| !l.trim().is_empty()).unwrap();
    assert_eq!(body.trim(), "---", "{}", lines.join("\n"));
}

/// Round 5, Astra's blocker 1: a held pick keeps the identity main gives it.
/// The form is picked while the report is the `why`'s alone; the revision
/// moves the report into the reason, and Enter still names the form.
#[test]
fn a_revision_moving_a_why_link_into_the_reason_keeps_the_pick_on_the_form() {
    let raise = |reason: &str, why: &str, revision: u64| {
        let ask = json!({"kind":"step","why":why,"url":"https://q.example/form"});
        let mut h = hand("export", reason, ask, 1);
        h["revision"] = json!(revision);
        snapshot(vec![h])
    };
    for size in [(80, 24), (120, 30)] {
        let mut p = Page::new(raise("Review the export", "https://r.example/report", 1), size);
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let form = Some("https://q.example/form".to_string());
        assert_eq!(p.app.picked_link().map(|l| l.text), form, "{size:?}");
        p.refresh(raise("Review the export https://r.example/report", "Ready.", 2));
        p.frame();
        assert_eq!(p.app.picked_link().map(|l| l.text), form, "{size:?}: Enter's target");
    }
}

/// Round 5, Astra's blocker 2: the rule reads a target as main's list spells
/// it, so a reason link the list cleaned of a trailing box-drawing cell is
/// still the reason's stop.
#[test]
fn a_reason_link_main_cleans_is_still_a_stop() {
    for size in [(80, 24), (120, 30)] {
        let reason = "Check https://example.org/report\u{2502}";
        let h = hand("check", reason, json!({"kind":"step","why":"Ready."}), 1);
        let mut p = Page::new(snapshot(vec![h]), size);
        assert_eq!(walked(&mut p), ["https://example.org/report"], "{size:?}");
    }
}

/// What `c` copies at each of the open hand's stops, `^n` to its end (T-1884).
pub(super) fn sheet_walk(p: &mut Page) -> Vec<String> {
    let mut seen = Vec::new();
    for _ in 0..8 {
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        let before = crate::clipboard::COPIED.with(|c| c.borrow().len());
        p.press(KeyCode::Char('c'));
        let copied = crate::clipboard::COPIED.with(|c| c.borrow().get(before).cloned());
        match copied {
            Some(c) if !seen.contains(&c) => seen.push(c),
            _ => break,
        }
    }
    p.untouched();
    seen
}

/// B5 (T-1931): `End` lets the page go of the cursor's hand on a long
/// conversation; the full screen and back leave the page where `End` put it. Enter
/// still brings the hand into view, as opening it in place always has
/// (T-1884).
#[test]
fn tab_and_back_keep_a_page_end_let_go_of_the_hand() {
    for size in SPLITS {
        for back in [KeyCode::Esc, KeyCode::Tab] {
            let mut p = Page::new(long_board(&format!("t1931-end-{}-{back:?}", size.0), 0), size);
            still(&p);
            p.press(KeyCode::End);
            still(&p);
            let v = p.app.preview.view.get();
            assert_eq!(v.offset, v.max, "{size:?}: End at the foot");
            assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
            let before = p.text();
            p.press(KeyCode::Tab);
            p.frame();
            assert!(p.app.page_full() && !p.app.hand_full(), "{size:?}: the conversation");
            p.press(back);
            still(&p);
            assert_eq!(p.text(), before, "{size:?} {back:?}: the page where End put it");
        }
        let mut p = Page::new(long_board(&format!("t1931-end-{}-enter", size.0), 0), size);
        still(&p);
        p.press(KeyCode::End);
        still(&p);
        assert!(!p.text().contains(PAPER_WHY), "{size:?}: End left the hand");
        p.enter();
        still(&p);
        assert!(p.text().contains(PAPER_WHY), "{size:?}: Enter brings the hand into view");
    }
}
