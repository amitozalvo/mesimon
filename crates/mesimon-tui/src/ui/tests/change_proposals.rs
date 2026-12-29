//! A crown's setup proposal on its hand (T-1573 S3, T-1836): one line per
//! change, one grey sentence for what the board does without the person,
//! then Approve and Reject, decided whole, each with its own note (T-1871). The frames, and the
//! keys behind them, the writes recorded at the transport.
use super::phase2_answers::{Daemon, Page};
use super::*;
use mesimon_core::command::{CrownScope, Response};
use mesimon_core::proposal::{self, Proposal};
use serde_json::Value;

const REASON: &str = "Set up a QA lane before DONE";
const WHY: &str = "Finished work reaches DONE unverified; QA holds it for a second read.";
const HAND: &str = "01QAPROPOSAL";
const VERIFIER: &str = "01VERIFIER";

pub(super) const PLAYBOOK: &str = "# Playbook
- **Review & merge preferences:**
  merge when the worker reports green
- **Workflow & conventions:**
  one ticket per branch";

const PROPOSED: &str = "# Playbook
- **Review & merge preferences:**
  a ticket leaves REVIEW once the verifier tier read it
- raise a hand before any merge that touches ci/ or a release script
- **Workflow & conventions:**
  one ticket per branch";

/// The crowned ticket's board: the template's columns, a ticket in each of
/// the first three, the crown on T-3 with its claude seat.
pub(super) fn crowned() -> Board {
    let mut b = Board::with_default_columns();
    b.tickets.push(ticket(1, "T-1", "Write the release notes", "TODO", "a"));
    b.tickets.push(ticket(3, "T-3", "Run the release queue", "IN PROGRESS", "a"));
    b.tickets.push(ticket(5, "T-5", "Tidy the tier names", "REVIEW", "a"));
    b.sessions.push(session(51, ulid_n(3), SessionKind::Claude, SessionState::Running));
    b.crown = Some(ulid_n(3));
    b
}

fn doc_of(text: &str) -> proposal::Doc<'_> {
    if text.is_empty() {
        return proposal::Doc::default();
    }
    let disk = mesimon_core::crowndoc::with_final_newline(text);
    proposal::Doc {
        rev: Some(mesimon_core::crowndoc::disk_rev(disk.as_bytes(), disk.len() as u64)),
        bytes: disk.len() as u64,
        text,
    }
}

/// The QA lane in the crown's own shapes, against `b` and `doc`.
fn qa_changes(doc: &str) -> Vec<Value> {
    let base = doc_of(doc).rev.map_or("absent".to_string(), proposal::rev_stamp);
    vec![
        json!({"column":"QA","add":{"after":"REVIEW"},
               "set":{"description":"work a second agent checks before DONE","requires_merge":true},
               "why":"Finished work gets a second read before DONE."}),
        json!({"column":"REVIEW","set":{"on_merged":"QA","free_worktree":true},
               "why":"REVIEW should land by itself once its tests pass."}),
        json!({"tier":{"name":"verifier","provider":"codex","model":"gpt-6.2-astra","effort":"high",
                       "description":"cold reads of a finished diff"},"scope":"board",
               "why":"A second family reads what the first one wrote."}),
        json!({"crown_doc":"board","text":PROPOSED,"base":base,
               "why":"The playbook should say what QA is for."}),
    ]
}

/// A proposal built as the daemon builds one, against the board as it is.
pub(super) fn built(b: &Board, doc: &str, changes: &[Value], reason: &str) -> Proposal {
    let machine = mesimon_core::tier::MachineTiers::default();
    let w = proposal::World { board: b, machine: &machine, global: doc_of(""), doc: doc_of(doc) };
    let mut mint = || VERIFIER.to_string();
    let input = proposal::Input { reason, why: WHY, changes };
    proposal::build(input, &w, &mut mint).expect("the fixture builds").proposal
}

/// The hand that carries it: a typed ask of kind `change` on the crown's
/// ticket, raised by its claude.
pub(super) fn change_hand(id: &str, reason: &str, revision: u64) -> Value {
    json!({"id":id,"by":format!("agent:{}",uuid_n(51)),"at_ms":1730973600000u64,"reason":reason,
           "ask":{"kind":"change","why":WHY},"revision":revision,"conversation":"crown-51","status":"open"})
}

pub(super) fn with_hands(mut b: Board, hands: Vec<Value>) -> Board {
    b.ticket_mut(ulid_n(3)).unwrap().open_hands = serde_json::from_value(json!(hands)).unwrap();
    b
}

/// What the fake daemon serves: `p` for the hand, the board's `CROWN.md`.
pub(super) fn serving(p: Option<&Proposal>, doc: &str) -> Daemon {
    let d = Daemon::default();
    *d.proposal.borrow_mut() = p.map(|p| Response::Proposal {
        ticket: ulid_n(3),
        hand: HAND.into(),
        revision: 1,
        proposal: p.clone(),
        new: Vec::new(),
    });
    if !doc.is_empty() {
        d.docs.borrow_mut().push((CrownScope::Board, doc.to_string()));
    }
    Daemon { open: Some((1, ulid_n(3))), ..d }
}

/// The QA lane's page at `size`, its hand selected.
fn qa_page(size: (u16, u16)) -> (Page, Proposal) {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let page = Page::served(
        with_hands(b, vec![change_hand(HAND, REASON, 1)]),
        size,
        Profile::TrueColor,
        serving(Some(&p), PLAYBOOK),
    );
    (page, p)
}

fn golden_of(name: &str, p: &Page) {
    // The shin in its first pose, however long the keys before this took.
    p.app.creature_clock.set(None);
    golden(&format!("person_hands/change_{name}_{}x{}", p.size.0, p.size.1), &p.lines());
}

/// A page for `p`, proposed against `b` and served with `doc`, at `size`.
fn page_for(b: Board, p: &Proposal, doc: &str, size: (u16, u16)) -> Page {
    Page::served(
        with_hands(b, vec![change_hand(HAND, &p.reason, 1)]),
        size,
        Profile::TrueColor,
        serving(Some(p), doc),
    )
}

/// The writes of one kind, in the order sent.
fn sent_of(p: &Page, cmd: &str) -> Vec<Value> {
    p.writes().into_iter().filter(|w| w["cmd"] == cmd).collect()
}

/// Moves the open sheet's cursor onto the row whose words hold `words`.
fn cursor_to(p: &mut Page, words: &str) {
    for _ in 0..40 {
        if p.lines().iter().any(|l| l.contains('❯') && l.contains(words)) {
            return;
        }
        p.press(KeyCode::Down);
    }
    panic!("no row holds {words:?}:\n{}", p.text());
}

/// The row holding `words`.
fn row_of(p: &Page, words: &str) -> String {
    p.lines()
        .into_iter()
        .find(|l| l.contains(words))
        .unwrap_or_else(|| panic!("{words:?}:\n{}", p.text()))
}

fn footer(p: &Page) -> String {
    p.lines().last().cloned().unwrap_or_default()
}

// ---- the frames ------------------------------------------------------------

/// Every row of the open sheet, the window's cut ones too.
fn sheet_text(p: &Page) -> String {
    crate::ui::ticket::answers::open_block_words(&p.app, p.size.0 as usize - 4).join("\n")
}

/// The open sheet's cursor row.
fn cursor_row(p: &Page) -> String {
    p.lines().into_iter().find(|l| l.contains('❯')).unwrap_or_default()
}

/// At 80×24: folded, open on the first change, a note being written beside
/// Reject, and the note attached with the cursor kept on Reject (T-1871).
#[test]
fn the_narrow_frames() {
    let (mut p, _) = qa_page((80, 24));
    golden_of("n1", &p);
    p.enter();
    golden_of("n2", &p);
    assert!(cursor_row(&p).contains("New column QA"), "opens on the first change: {}", p.text());
    let foot = footer(&p);
    for w in ["↑↓ move", "shift+enter ask agent", "esc close"] {
        assert!(foot.contains(w), "{w}: {foot}");
    }
    // A note is written beside an answer, so a change offers none.
    for w in ["∙ enter ", "space", "skip", "edit", "n note"] {
        assert!(!foot.contains(w), "{w}: {foot}");
    }
    // Enter on a change does nothing: a habitual Enter never approves.
    p.enter();
    p.untouched();
    // A note is an answer's: `n` on a change opens nothing.
    p.press(KeyCode::Char('n'));
    assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.note_edit.is_none()), "{}", p.text());
    cursor_to(&mut p, "Reject");
    assert!(cursor_row(&p).contains("n note"), "{}", p.text());
    p.press(KeyCode::Char('n'));
    p.typed("Why not merge from REVIEW?");
    golden_of("n3", &p);
    assert!(cursor_row(&p).contains("Reject"), "the field is Reject's: {}", p.text());
    p.enter();
    golden_of("n4", &p);
    let row = cursor_row(&p);
    assert!(row.contains("Reject") && row.contains("Why not merge from REVIEW?"), "{}", p.text());
    p.untouched();
    p.press(KeyCode::Down);
    assert!(cursor_row(&p).contains("Reject"), "{}", p.text());
    assert!(footer(&p).contains("enter reject"), "{}", footer(&p));
}

#[test]
fn long_answer_note_on_each_proposal_action() {
    for size in [(80, 24), (120, 40)] {
        for label in ["Approve", "Reject"] {
            let (mut p, _) = qa_page(size);
            p.enter();
            cursor_to(&mut p, label);
            p.press(KeyCode::Char('n'));
            let words = format!("{} end", "W".repeat(2044));
            p.app.on_paste(&words).unwrap();
            assert!(p.text().contains("end"), "{}", p.text());
            if label == "Reject" {
                golden_of("note_full", &p);
            }
            p.app.on_paste("x").unwrap();
            assert!(footer(&p).contains("paste trimmed"), "{}", p.text());
            p.enter();
            p.enter();
            let cmd = if label == "Approve" { "apply_proposal" } else { "reject_proposal" };
            assert_eq!(sent_of(&p, cmd)[0]["note"], words);
        }
    }
}

/// `^g` in a proposal's note and in its question back (T-2060).
#[test]
fn ctrl_g_edits_a_proposal_s_note_and_question_outside() {
    use crate::external::Outcome;
    for question in [false, true] {
        let (mut p, _) = qa_page((120, 40));
        p.app.editors = crate::external::Editors::of("nvim");
        p.enter();
        if question {
            p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        } else {
            cursor_to(&mut p, "Reject");
            p.press(KeyCode::Char('n'));
        }
        assert!(footer(&p).contains("^g nvim"), "{}", footer(&p));
        p.key(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert!(p.app.pending_external_edit.take().is_some());
        p.app.external_edit_done(Ok(Outcome::Changed("Not yet\n".into()))).unwrap();
        assert!(p.text().contains("Not yet"), "{}", p.text());
        p.untouched();
    }
}

/// Applied, the hand waits on its delivery: faded, the count down, what the
/// person did under it.
#[test]
fn the_applied_frame() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let machine = mesimon_core::tier::MachineTiers::default();
    let world =
        proposal::World { board: &b, machine: &machine, global: doc_of(""), doc: doc_of(PLAYBOOK) };
    let receipt = proposal::outcome(&p, &proposal::plan(&p, &proposal::kept(&p), &world));
    let mut hand = change_hand(HAND, REASON, 2);
    hand["status"] = json!("queued");
    hand["responses"] = json!([{"kind":"applied","revision":1,"operation":uuid_n(9),"position":0,
        "queued_ms":1730973700000u64,"text":receipt}]);
    for size in [(80, 24), (120, 30)] {
        let mut page = Page::served(
            with_hands(b.clone(), vec![hand.clone()]),
            size,
            Profile::TrueColor,
            serving(Some(&p), PLAYBOOK),
        );
        golden_of("n8", &page);
        if size.0 == 80 {
            page.press(KeyCode::Char('s'));
        }
        assert!(row_of(&page, "NEEDS YOU").contains(" 0"), "{}", page.text());
        assert!(row_of(&page, "! Set up a QA la").contains("approved"), "{}", page.text());
    }
}

/// The hand's body is another computer's. Drawn faded, counted in no
/// needs-you here, Enter opens nothing and nothing is sent (D14, E34).
#[test]
fn another_computers_proposal_is_faded_and_opens_nothing() {
    let b = crowned();
    let d = Daemon { open: Some((1, ulid_n(3))), ..Daemon::default() };
    *d.proposal.borrow_mut() = Some(Response::Err {
        message: "this proposal is on another computer: answer it there".into(),
    });
    let mut p = Page::served(
        with_hands(b, vec![change_hand(HAND, REASON, 1)]),
        (80, 24),
        Profile::TrueColor,
        d,
    );
    golden_of("n9", &p);
    let text = p.text();
    assert!(!p.lines()[0].contains("!1"), "no needs-you here: {}", p.lines()[0]);
    assert!(text.contains("Proposed on another computer ∙ answer it there."), "{text}");
    p.press(KeyCode::Char('s'));
    assert!(row_of(&p, "NEEDS YOU").contains(" 0 "), "{}", p.text());
    p.press(KeyCode::Esc);
    p.enter();
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert!(p.app.answers.sheet.is_none(), "it opens nothing");
    // Nor does `tab`, the conversation's full screen (T-2029).
    p.press(KeyCode::Tab);
    assert!(p.app.answers.sheet.is_none() && p.app.page_full(), "tab opens nothing");
    assert!(matches!(p.app.mode, crate::app::Mode::Normal), "and no reader");
    p.untouched();
}

/// At 120×30: the proposal open whole, a short `CROWN.md` diff under its
/// line, and the machine's own `CROWN.md` as the second of two hands.
#[test]
fn the_wide_frames() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    golden_of("w0", &p);
    let text = sheet_text(&p);
    for w in [
        "New column QA  between REVIEW and DONE",
        "claude's rules for this board  CROWN.md ∙ 2 lines added, 1 removed",
        "New tier verifier",
        "without asking you.",
    ] {
        assert!(text.contains(w), "{w}:\n{text}");
    }

    // A second hand, the machine's CROWN.md.
    let b = crowned();
    let global = "- **Verify quality:** confirm results match the brief\n  and hold up before closing a ticket.\n- **Keep the person hands-off:** handle routine";
    let changed = "- **Verify quality:** confirm results match the brief\n  and hold up before closing a ticket. Hold every ticket that touches ci/\n  or a release script and raise a hand for the person to read its diff.\n- **Keep the person hands-off:** handle routine";
    let machine = mesimon_core::tier::MachineTiers::default();
    let w = proposal::World {
        board: &b,
        machine: &machine,
        global: doc_of(global),
        doc: doc_of(PLAYBOOK),
    };
    let base = proposal::rev_stamp(doc_of(global).rev.unwrap());
    let changes = [json!({"crown_doc":"global","text":changed,"base":base,
        "why":"You asked twice this week to see ci/ and release changes first."})];
    let input = proposal::Input {
        reason: "Have me read risky diffs before they merge",
        why: "",
        changes: &changes,
    };
    let second = proposal::build(input, &w, &mut || String::new()).unwrap().proposal;
    let d = serving(Some(&second), PLAYBOOK);
    d.docs.borrow_mut().push((CrownScope::Global, global.to_string()));
    let mut a = change_hand(HAND, REASON, 1);
    a["at_ms"] = json!(1730973500000u64);
    let mut p = Page::served(
        with_hands(
            b,
            vec![a, change_hand("01RISKY", "Have me read risky diffs before they merge", 1)],
        ),
        (120, 30),
        Profile::TrueColor,
        d,
    );
    p.press(KeyCode::Down);
    p.enter();
    golden_of("w2", &p);
    assert!(
        p.lines().iter().any(|l| l.contains("raised a hand") && l.contains("2 of 2")),
        "{}",
        p.text()
    );
    let text = sheet_text(&p);
    assert!(text.contains("claude's rules for every board"), "{text}");
    assert!(text.contains("This changes every board on this machine."), "{text}");
}

/// A tier's fields, a new default and a removal, on this board.
#[test]
fn the_tier_frame() {
    let mut b = crowned();
    let tier = |id: &str, name: &str, model: &str, effort: mesimon_core::tier::Effort| {
        mesimon_core::tier::Tier {
            id: id.into(),
            name: name.into(),
            provider: mesimon_core::board::AgentProvider::ClaudeCode,
            model: model.into(),
            effort,
            description: String::new(),
        }
    };
    b.tiers = vec![
        tier("01CODER", "coder", "fable", mesimon_core::tier::Effort::Max),
        tier("01SCOUT", "scout", "haiku", mesimon_core::tier::Effort::Low),
    ];
    b.ticket_mut(ulid_n(1)).unwrap().tier = Some("01SCOUT".into());
    b.ticket_mut(ulid_n(5)).unwrap().tier = Some("01SCOUT".into());
    let changes = [
        json!({"tier":"01CODER","scope":"board","set":{"model":"opus","effort":"xhigh"}}),
        json!({"default_tier":"01CODER","scope":"board"}),
        json!({"tier":"01SCOUT","scope":"board","remove":true,"why":"Nothing has started on scout since October."}),
    ];
    let p = built(&b, "", &changes, "Run workers on Opus and keep Fable for the crown");
    let mut page = page_for(b, &p, "", (120, 30));
    page.enter();
    golden_of("w3", &page);
    let text = page.text();
    for w in ["Tier coder", "Default tier", "Remove tier scout"] {
        assert!(text.contains(w), "{w}:\n{text}");
    }
}

/// A new helper's row opens its whole prompt, and an edit draws what goes and
/// what comes (T-2036): what Approve writes is on the sheet.
#[test]
fn a_helpers_prompt_is_on_the_sheet() {
    let mut b = crowned();
    b.helpers = vec![mesimon_core::helper::HelperDef {
        id: "h1".into(),
        name: "reviewer".into(),
        text: "Read the diff.\nSay what is wrong.".into(),
    }];
    let changes = [
        json!({"helper":{"name":"tester","text":"Run the unit tests.\n\nThen the e2es."}}),
        json!({"helper":"reviewer","set":{"text":"Read the diff.\nBe brief."}}),
    ];
    let p = built(&b, "", &changes, "Test every branch");
    let mut page = page_for(b, &p, "", (120, 40));
    page.enter();
    let text = sheet_text(&page);
    for w in [
        "New helper tester",
        "Run the unit tests.",
        "Then the e2es.",
        "Say what is wrong.",
        "Be brief.",
    ] {
        assert!(text.contains(w), "{w}:\n{text}");
    }
}

/// A helper's prompt of one line, 3.6 KB of it, folds behind Enter at the
/// width it is drawn at, and every word of it is reached by scrolling.
#[test]
fn a_long_one_line_prompt_opens_and_scrolls_to_its_end() {
    let words: Vec<String> = (0..600).map(|n| format!("w{n:04}")).collect();
    assert!(words.join(" ").len() > 3_500);
    reads_to_its_end(&words, |w| w.clone());
}

/// The same of a prompt in wide characters, two cells each: no row of it is
/// cut short at the sheet's edge.
#[test]
fn a_long_wide_prompt_scrolls_with_nothing_clipped() {
    let words: Vec<String> = (0..180).map(|n| format!("界界界界界w{n:03}")).collect();
    reads_to_its_end(&words, |w| w.trim_start_matches('界').to_string());
}

/// `words` as a helper's prompt of one line, new and edited, at 80×24: folded,
/// opened, and scrolled until each word's `mark` was on screen.
fn reads_to_its_end(words: &[String], mark: fn(&String) -> String) {
    let prompt = words.join(" ");
    let marks: Vec<String> = words.iter().map(mark).collect();
    let mut b = crowned();
    b.helpers = vec![mesimon_core::helper::HelperDef {
        id: "h1".into(),
        name: "reviewer".into(),
        text: "Read the diff.".into(),
    }];
    for change in [
        json!({"helper":{"name":"tester","text":prompt}}),
        json!({"helper":"reviewer","set":{"text":prompt}}),
    ] {
        let p = built(&b, "", &[change], "Test every branch");
        let mut page = page_for(b.clone(), &p, "", (80, 24));
        page.enter();
        assert!(footer(&page).contains("enter show"), "{}", page.text());
        assert!(!page.text().contains(&marks[0]), "folded: {}", page.text());
        page.enter();
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..60 {
            page.frame();
            let text = page.text();
            seen.extend(marks.iter().filter(|w| text.contains(w.as_str())).cloned());
            if !page.app.answers.diff_more.get() {
                break;
            }
            page.press(KeyCode::PageDown);
        }
        let missed: Vec<_> = marks.iter().filter(|w| !seen.contains(*w)).collect();
        assert!(missed.is_empty(), "never on screen: {missed:?}");
        page.untouched();
    }
}

/// A change whose target moved since says what is there now, Approve is
/// off with one sentence, and Reject still goes.
#[test]
fn a_moved_target_blocks_approve_and_says_why() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let mut now = b.clone();
    now.columns.iter_mut().find(|c| c.name == "REVIEW").unwrap().settings.on_merged =
        Some("TODO".into());
    let mut page = page_for(now, &p, PLAYBOOK, (120, 30));
    page.enter();
    golden_of("w4", &page);
    let text = sheet_text(&page);
    assert!(text.contains("changed since claude asked"), "{text}");
    assert!(text.contains("The board changed since claude proposed this."), "{text}");
    cursor_to(&mut page, "Approve");
    assert!(!footer(&page).contains("enter approve"), "Approve is off: {}", footer(&page));
    page.enter();
    page.untouched();
    page.press(KeyCode::Down);
    page.enter();
    assert_eq!(sent_of(&page, "reject_proposal").len(), 1, "{}", page.text());
}

/// A rename and a move, and a rule in another column that names it.
#[test]
fn the_rename_frame() {
    let mut b = crowned();
    let mut qa = mesimon_core::board::Column::new("QA", "zz".to_string());
    qa.settings.on_done = None;
    let done_order = b.columns.iter().find(|c| c.name == "DONE").unwrap().order.clone();
    let review_order = b.columns.iter().find(|c| c.name == "REVIEW").unwrap().order.clone();
    qa.order = mesimon_core::fracindex::between(&review_order, &done_order);
    b.columns.push(qa);
    b.tickets.push(ticket(8, "T-8", "Read the notes diff", "QA", "a"));
    let changes = [
        json!({"column":"QA","rename":"VERIFY","before":"REVIEW","set":{"on_done":"REVIEW"}}),
        json!({"column":"IN PROGRESS","set":{"on_done":"VERIFY"}}),
    ];
    let p = built(&b, "", &changes, "Put QA before REVIEW and call it VERIFY");
    let mut page = page_for(b, &p, "", (120, 30));
    page.enter();
    golden_of("w5", &page);
}

// ---- the keys --------------------------------------------------------------

/// One Enter on Approve sends the whole proposal: the hand's revision, the
/// digest of what was drawn and every change's key.
#[test]
fn approve_sends_the_whole_proposal_at_once() {
    let (mut p, prop) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "Approve");
    p.enter();
    let w = p.writes();
    let cmds: Vec<&str> = w.iter().map(|w| w["cmd"].as_str().unwrap()).collect();
    assert_eq!(cmds, ["apply_proposal"], "{w:?}");
    assert_eq!(w[0]["revision"], json!(1));
    assert_eq!(w[0]["digest"], json!(prop.digest()));
    assert_eq!(w[0]["keep"], json!(prop.keys()));
    assert!(w[0]["note"].is_null(), "{w:?}");
    assert!(p.app.answers.sheet.is_none(), "approved, the hand folds");
}

/// A note is written beside Approve or Reject and goes with that answer
/// alone, as an ordinary decision's does (T-1633, T-1871); the cursor stays
/// on the answer, and no row takes a click while it is written.
#[test]
fn a_note_goes_with_its_own_answer() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "Reject");
    p.press(KeyCode::Char('n'));
    crate::image_paste::TEST_CLIPBOARD.set(Some(crate::image_paste::Pasted::Image(vec![1])));
    p.key(KeyCode::Char('v'), KeyModifiers::ALT);
    assert!(
        crate::image_paste::TEST_CLIPBOARD.take().is_some(),
        "a setup note never reads the clipboard"
    );
    p.typed("Not this week");
    p.frame();
    let hit = p
        .app
        .answers
        .drawn
        .borrow()
        .as_ref()
        .map(|d| d.lines.iter().filter(|l| l.row.is_some()).count());
    assert_eq!(hit, Some(0), "no row takes a click while a note is written");
    p.enter();
    let row = cursor_row(&p);
    assert!(row.contains("Reject") && row.contains("Not this week"), "{}", p.text());
    // `n` again opens it holding its words; Esc keeps them and the cursor.
    p.press(KeyCode::Char('n'));
    let s = p.app.answers.sheet.as_ref().expect("open");
    assert_eq!(s.note_edit.as_ref().map(|b| b.as_str().to_string()), Some("Not this week".into()));
    p.press(KeyCode::Esc);
    assert!(cursor_row(&p).contains("Reject"), "{}", p.text());
    // Approve, under the cursor, carries none of it.
    p.press(KeyCode::Up);
    assert!(cursor_row(&p).contains("Approve"), "{}", p.text());
    assert!(!cursor_row(&p).contains("Not this week"), "{}", p.text());
    assert!(row_of(&p, "Reject").contains("Not this week"), "{}", p.text());
    // `n` on Approve never opens Reject's note.
    p.press(KeyCode::Char('n'));
    let s = p.app.answers.sheet.as_ref().expect("open");
    assert_eq!(s.note_edit.as_ref().map(|b| b.as_str().to_string()), Some(String::new()));
    // Emptied here, Reject's note stays.
    p.enter();
    assert!(row_of(&p, "Reject").contains("Not this week"), "{}", p.text());
    p.enter();
    let a = sent_of(&p, "apply_proposal");
    assert_eq!(a.len(), 1, "{}", p.text());
    assert_eq!(a[0].get("note"), None, "Approve never carries Reject's note: {}", a[0]);

    // Written on Approve, it is Approve's, and Reject sends without it.
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "Approve");
    p.press(KeyCode::Char('n'));
    p.typed("QA first");
    p.enter();
    assert!(cursor_row(&p).contains("Approve"), "{}", p.text());
    p.press(KeyCode::Down);
    p.enter();
    let r = sent_of(&p, "reject_proposal");
    assert_eq!(r.len(), 1, "{}", p.text());
    assert_eq!(r[0].get("note"), None, "{}", r[0]);
}

/// The verifier's walk (T-1871): Reject, `n`, a note, Enter, Down, Enter
/// once drew the note above Approve, slid onto Approve and applied every
/// change with the rejection's words. The note stays Reject's and so does
/// the cursor: the same keys reject.
#[test]
fn a_reject_note_never_slides_onto_approve() {
    let (mut p, _) = qa_page((120, 40));
    p.enter();
    cursor_to(&mut p, "Reject");
    p.press(KeyCode::Char('n'));
    p.typed("Not this week: QA lane after the release.");
    p.enter();
    p.press(KeyCode::Down);
    p.enter();
    assert!(sent_of(&p, "apply_proposal").is_empty(), "nothing approves: {:?}", p.writes());
    let r = sent_of(&p, "reject_proposal");
    assert_eq!(r.len(), 1, "{:?}", p.writes());
    assert_eq!(r[0]["note"], json!("Not this week: QA lane after the release."));
}

#[test]
fn ask_from_a_proposal_without_sending_the_rejection_note() {
    for (size, mods) in [((80, 24), KeyModifiers::SHIFT), ((120, 40), KeyModifiers::ALT)] {
        let (mut p, _) = qa_page(size);
        p.enter();
        assert!(footer(&p).contains("ask agent"), "{}", p.text());
        p.key(KeyCode::Enter, mods);
        assert!(p.text().contains("Ask claude"), "{}", p.text());
        p.typed("Why QA?");
        p.press(KeyCode::Esc);
        for _ in 0..12 {
            p.press(KeyCode::Down);
        }
        p.press(KeyCode::Char('n'));
        p.typed("Not yet");
        p.key(KeyCode::Enter, mods);
        assert!(p.text().contains("Note ❯ Not yet"), "{}", p.text());
        p.enter();
        p.key(KeyCode::Enter, mods);
        assert!(p.text().contains("Why QA?"), "{}", p.text());
        p.press(KeyCode::Esc);
        assert!(p.text().contains("Reject  Note “Not yet”"), "{}", p.text());
        p.key(KeyCode::Enter, mods);
        p.enter();
        let sent = sent_of(&p, "send_hand_answers");
        assert_eq!(sent.len(), 1, "{:?}", p.writes());
        let a = &sent[0]["answers"][0];
        assert_eq!(a["kind"], "clarify");
        assert_eq!(a["text"], "Why QA?");
        assert!(a["note"].is_null());
        assert!(
            sent_of(&p, "apply_proposal").is_empty() && sent_of(&p, "reject_proposal").is_empty()
        );
    }
}

#[test]
fn waiting_proposal_is_readable_without_decision_or_repeat_question() {
    let (mut page, _) = qa_page((80, 24));
    let mut b = (*page.app.board).clone();
    b.ticket_mut(ulid_n(3)).unwrap().open_hands[0].details.status = "waiting".into();
    page.refresh(b);
    assert!(page.text().contains("waiting for claude"), "{}", page.text());
    page.enter();
    assert!(page.text().contains("New column QA"), "{}", page.text());
    for _ in 0..12 {
        page.press(KeyCode::Down);
    }
    page.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert!(!page.text().contains("Ask claude"));
    assert!(!page.text().contains("Reject"));
    assert!(!footer(&page).contains("ask agent"));
    page.enter();
    page.untouched();
}

#[test]
fn a_cleared_proposal_can_be_asked_again_and_a_lost_one_lowered() {
    for lost in [false, true] {
        let (mut page, _) = qa_page((80, 24));
        let mut b = (*page.app.board).clone();
        let mut h = change_hand(HAND, REASON, 1);
        h["status"] = json!("waiting");
        h["responses"] = json!([{"kind":"clarify","text":"Why QA?", "sent_ms":1,
            "recipient":{"session":uuid_n(51),"conversation":"crown-51"}}]);
        b.sessions[0].claude_session_id = Some(uuid_n(72));
        if lost {
            b.sessions.clear();
        }
        page.refresh(with_hands(b, vec![h]));
        if lost {
            // Lowered from its sheet's row (T-1962): `X` is a decided
            // proposal's alone, on the page and in the sheet.
            assert!(!offers_x(&page.text()), "{}", page.text());
            page.typed("X");
            assert!(sent_of(&page, "lower_hand_by_id").is_empty());
            page.enter();
            for x in ["X lower", "X dismiss"] {
                assert!(!footer(&page).contains(x), "{}", page.text());
            }
            page.typed("X");
            assert!(sent_of(&page, "lower_hand_by_id").is_empty(), "X in the sheet wrote");
            // The row stays: the cursor goes down to it and Enter lowers.
            for _ in 0..20 {
                page.press(KeyCode::Down);
            }
            assert!(page.text().contains("Lower the hand"), "{}", page.text());
            assert!(footer(&page).contains("enter lower"), "{}", page.text());
            page.enter();
            assert_eq!(sent_of(&page, "lower_hand_by_id")[0]["revision"], 1);
        } else {
            page.enter();
            assert!(!page.text().contains("Reject"), "{}", page.text());
            page.key(KeyCode::Enter, KeyModifiers::SHIFT);
            page.typed("Why here?");
            page.enter();
            let sent = sent_of(&page, "send_hand_answers");
            assert_eq!(sent[0]["answers"][0]["text"], "Why here?");
        }
    }
}

#[test]
fn nothing_skips_or_edits() {
    let (mut p, _) = qa_page((80, 24));
    p.enter();
    for _ in 0..12 {
        p.press(KeyCode::Char(' '));
        p.press(KeyCode::Char('e'));
        p.press(KeyCode::Char('1'));
        assert!(!matches!(p.app.mode, crate::app::Mode::Editor(_)), "{}", p.text());
        assert!(!p.text().contains("Ask claude ❯"), "{}", p.text());
        p.press(KeyCode::Down);
    }
    p.untouched();
}

/// A held Enter, a repeat or a digit applies nothing (E22).
#[test]
fn a_held_key_or_a_digit_applies_nothing() {
    let b = crowned();
    let plain = built(
        &b,
        "",
        &[json!({"column":"TODO","set":{"description":"what is next"}})],
        "Say what TODO is for",
    );
    let mut p = page_for(b, &plain, "", (120, 30));
    p.enter();
    for d in ['1', '2', '3'] {
        p.press(KeyCode::Char(d));
    }
    p.untouched();
    p.app.send_hold_ms = 300;
    cursor_to(&mut p, "Approve");
    p.enter();
    assert!(sent_of(&p, "apply_proposal").is_empty(), "too soon after the open");
    p.app.now = || 1_800_000_001_000;
    p.enter();
    assert_eq!(sent_of(&p, "apply_proposal").len(), 1);
}

/// Every spliced row carries the bar, blank spacers included, the open
/// head's right slot stays `i of N` (E46), and the saturated ink stays on
/// the hand's own marks.
#[test]
fn the_open_proposal_is_one_lit_run() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let mut other = change_hand("01OTHER", "Name the review column", 1);
    other["ask"] = json!({"kind":"decision","why":"Two names.","options":["REVIEW","CHECK"]});
    other["at_ms"] = json!(1730973500000u64);
    let mut page = Page::served(
        with_hands(b, vec![other, change_hand(HAND, REASON, 1)]),
        (120, 30),
        Profile::TrueColor,
        serving(Some(&p), PLAYBOOK),
    );
    page.press(KeyCode::Down);
    page.enter();
    let lines = page.lines();
    let head = lines.iter().position(|l| l.contains("raised a hand")).unwrap();
    assert!(lines[head].contains("2 of 2"), "{}", lines[head]);
    // To the window's last row, the cue that cuts it included.
    let end = lines.iter().rposition(|l| l.contains("more rows")).unwrap();
    for l in &lines[head..=end] {
        assert!(l.starts_with(" ▎"), "a row without the bar: {l:?}\n{}", page.text());
    }
    let buf = page.frame();
    let attn = page.app.theme.attn;
    for y in 0..buf.area().height {
        for x in 0..buf.area().width {
            let c = &buf[(x, y)];
            if c.fg == attn && !c.symbol().trim().is_empty() {
                let row: String = (0..buf.area().width).map(|x| buf[(x, y)].symbol()).collect();
                let word = ["▎", "!", "Set up a QA lane"].iter().any(|w| row.contains(w));
                assert!(word, "the saturated ink on a row of the proposal: {row}");
            }
        }
    }
}

/// A list item's dash reads as a bullet, and only an added or removed line
/// has a mark (E37).
#[test]
fn a_bullet_is_never_a_removal() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    let row = row_of(&p, "**Review & merge preferences:**");
    assert!(row.contains("  • **Review"), "{row}");
    assert!(!row.contains("- **Review") && !row.contains("+ ") && !row.contains("− "), "{row}");
    let added = row_of(&p, "raise a hand before any merge");
    assert!(added.contains("+ • raise a hand"), "{added}");
    let removed = row_of(&p, "merge when the worker reports green");
    assert!(removed.contains("−   merge when"), "{removed}");
}

/// The lines, the diff marks and the cursor read without colour (E33).
#[test]
fn a_mono_terminal_reads_the_proposal() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let mut page = Page::served(
        with_hands(b, vec![change_hand(HAND, REASON, 1)]),
        (120, 30),
        Profile::Mono,
        serving(Some(&p), PLAYBOOK),
    );
    page.enter();
    golden_of("mono", &page);
    let text = page.text();
    for w in ["New column QA", "+ ", "- "] {
        assert!(text.contains(w), "{w} missing:\n{text}");
    }
}

/// A renewal marks what it added.
#[test]
fn a_renewal_marks_the_new() {
    let (mut p, prop) = qa_page((120, 30));
    p.enter();
    p.press(KeyCode::Esc);
    let b = crowned();
    let mut changes = qa_changes(PLAYBOOK);
    changes.push(json!({"column":"TODO","set":{"description":"what is next"}}));
    let renewed = built(&b, PLAYBOOK, &changes, REASON);
    let new = proposal::renew(&prop, &renewed);
    *p.daemon().proposal.borrow_mut() = Some(Response::Proposal {
        ticket: ulid_n(3),
        hand: HAND.into(),
        revision: 2,
        proposal: renewed,
        new,
    });
    p.refresh(with_hands(b, vec![change_hand(HAND, REASON, 2)]));
    p.app.poll_proposals();
    p.enter();
    let text = sheet_text(&p);
    let row = text.lines().find(|l| l.contains("TODO ∙ ")).unwrap_or_default();
    assert!(row.trim_end().ends_with("new"), "{text}");
    let tier = text.lines().find(|l| l.contains("New tier verifier")).unwrap_or_default();
    assert!(!tier.trim_end().ends_with("new"), "{text}");
}

/// Another computer's proposal beside a hand that needs the person here:
/// the header, the board's card, the page's NEEDS YOU and `i of N` all
/// count one (E34, through `App::hand_needs_you`).
#[test]
fn only_this_computers_hands_are_counted() {
    let b = crowned();
    let mut ask = change_hand("01PAPER", "Which paper for the catalogue?", 1);
    ask["ask"] = json!({"kind":"decision","why":"Two papers.","options":["Matte","Silk"]});
    ask["at_ms"] = json!(1730973500000u64);
    let d = Daemon { open: Some((1, ulid_n(3))), ..Daemon::default() };
    *d.proposal.borrow_mut() = Some(Response::Err {
        message: "this proposal is on another computer: answer it there".into(),
    });
    let mut p = Page::served(
        with_hands(b, vec![ask, change_hand(HAND, REASON, 1)]),
        (120, 30),
        Profile::TrueColor,
        d,
    );
    assert!(p.lines()[0].contains("!1"), "{}", p.lines()[0]);
    assert!(row_of(&p, "NEEDS YOU").trim_end().ends_with('1'), "{}", p.text());
    assert_eq!(p.app.board.needs_you_count_by(p.app.needs_here()), 1);
    let t = p.app.board.ticket(ulid_n(3)).unwrap();
    assert_eq!(t.hand_more_by(p.app.needs_here()), 0, "the card counts no second hand");
    p.enter();
    let head = p.lines().into_iter().find(|l| l.contains("raised a hand")).unwrap();
    assert!(!head.contains("of 2"), "{head}");
}

/// A body read for an earlier revision is never shown under the hand as it
/// is now: the sheet waits for the renewal's own.
#[test]
fn a_body_of_another_revision_is_not_this_ones() {
    let (mut p, prop) = qa_page((120, 30));
    let b = crowned();
    p.refresh(with_hands(b, vec![change_hand(HAND, REASON, 2)]));
    p.app.poll_proposals();
    let at = p.app.ticket_page().unwrap();
    assert!(p.app.proposal_body(at, HAND).is_none(), "revision 1's body under revision 2");
    p.enter();
    assert!(p.text().contains("Reading the proposal…"), "{}", p.text());
    *p.daemon().proposal.borrow_mut() = Some(Response::Proposal {
        ticket: ulid_n(3),
        hand: HAND.into(),
        revision: 2,
        proposal: prop,
        new: Vec::new(),
    });
    p.app.poll_proposals();
    assert!(p.text().contains("New column QA"), "{}", p.text());
}

/// A `CROWN.md` already as proposed says so and draws no diff; Approve goes
/// at once.
#[test]
fn a_file_already_as_proposed_says_so() {
    let b = crowned();
    let base = proposal::rev_stamp(doc_of(PLAYBOOK).rev.unwrap());
    let changes = [
        json!({"crown_doc":"board","text":PROPOSED,"base":base}),
        json!({"column":"TODO","set":{"description":"what is next"}}),
    ];
    let p = built(&b, PLAYBOOK, &changes, "Settle the playbook");
    // The person wrote the same text in the meantime.
    let mut page = page_for(b, &p, PROPOSED, (80, 24));
    page.enter();
    assert!(row_of(&page, "rules for this board").contains("already so"), "{}", page.text());
    assert!(!page.text().contains("+ "), "no diff: {}", page.text());
    cursor_to(&mut page, "Approve");
    page.enter();
    assert_eq!(sent_of(&page, "apply_proposal").len(), 1, "{}", page.text());
}

/// Words from the crown or the board are drawn scrubbed: a control byte in
/// what a moved target now holds never reaches the screen.
#[test]
fn moved_words_are_scrubbed() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let mut now = b.clone();
    now.columns.iter_mut().find(|c| c.name == "REVIEW").unwrap().settings.on_merged =
        Some("TO\u{7}DO\u{202e}".into());
    let mut page = page_for(now, &p, PLAYBOOK, (120, 30));
    page.enter();
    let words = crate::ui::ticket::answers::open_block_words(&page.app, 100).join("\n");
    assert!(words.contains("changed since claude asked"), "{words}");
    assert!(!words.contains('\u{7}') && !words.contains('\u{202e}'), "{words:?}");
}

/// A `CROWN.md` diff longer than eight rows waits behind Enter; open, every
/// row is reachable by scrolling, the first Up at its end moves, and Down
/// past its end leaves it.
#[test]
fn a_long_diff_opens_on_enter_and_scrolls() {
    let b = crowned();
    let before: String = (1..=40).map(|n| format!("- rule {n}\n")).collect();
    let after: String = (1..=40).map(|n| format!("- rule {n} kept\n")).collect();
    let before = before.trim_end().to_string();
    let base = proposal::rev_stamp(doc_of(&before).rev.unwrap());
    let p = built(
        &b,
        &before,
        &[json!({"crown_doc":"board","text":after.trim_end(),"base":base})],
        "Reword every rule",
    );
    let mut page = page_for(b, &p, &before, (80, 24));
    page.enter();
    assert!(cursor_row(&page).contains("rules for this board"), "{}", page.text());
    assert!(sheet_text(&page).contains("Show"), "{}", page.text());
    assert!(!page.text().contains("rule 1 kept"), "folded: {}", page.text());
    assert!(footer(&page).contains("enter show"), "{}", footer(&page));
    page.enter();
    assert!(footer(&page).contains("enter hide"), "{}", footer(&page));
    let on_diff = |p: &Page| {
        let s = p.app.answers.sheet.as_ref().expect("open");
        App::change_item(s) == Some(crate::app::change_sheet::Item::Line(0))
    };
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..60 {
        page.frame();
        for l in page.lines() {
            if let Some(at) = l.find("rule ") {
                seen.insert(l[at..].trim_end().to_string());
            }
        }
        if !page.app.answers.diff_more.get() {
            break;
        }
        page.press(KeyCode::PageDown);
    }
    for n in 1..=40 {
        assert!(seen.contains(&format!("rule {n} kept")), "rule {n} kept was never on screen");
    }
    page.frame();
    assert!(on_diff(&page), "{}", page.text());
    let asked = page.app.answers.sheet.as_ref().unwrap().change.as_ref().unwrap().diff_scroll;
    assert!(asked >= page.app.answers.diff_at.get(), "the last page reached the end");
    let bottom = page.text();
    page.press(KeyCode::Up);
    assert!(on_diff(&page), "still on the diff: {}", page.text());
    assert_ne!(page.text(), bottom, "the first Up after an overshoot moves");
    for _ in 0..80 {
        if !on_diff(&page) {
            break;
        }
        // Each key is drawn before the next, as on a terminal.
        page.frame();
        page.press(KeyCode::Down);
    }
    let item = App::change_item(page.app.answers.sheet.as_ref().unwrap());
    assert!(cursor_row(&page).contains("Approve"), "{item:?} {}", page.text());
    page.untouched();
}

/// A `CROWN.md` the board could not read is never diffed against nothing:
/// its line says why, and Approve sends nothing.
#[test]
fn an_unread_file_is_never_diffed() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let d = serving(Some(&p), PLAYBOOK);
    *d.doc_error.borrow_mut() = Some("could not read board CROWN.md; check its permissions".into());
    let mut page = Page::served(
        with_hands(b, vec![change_hand(HAND, REASON, 1)]),
        (120, 30),
        Profile::TrueColor,
        d,
    );
    page.enter();
    let text = page.text();
    assert!(!text.contains("+ • raise"), "no diff against nothing: {text}");
    assert!(text.contains("could not read board CROWN.md"), "{text}");
    cursor_to(&mut page, "Approve");
    page.enter();
    assert!(sent_of(&page, "apply_proposal").is_empty());
    assert!(page.text().matches("could not read board CROWN.md").count() >= 1, "{}", page.text());
}

/// A global file that could not be read says so on its own line; the
/// board's file, read fine, diffs as ever.
#[test]
fn a_files_error_is_its_own() {
    let b = crowned();
    let machine = mesimon_core::tier::MachineTiers::default();
    let w =
        proposal::World { board: &b, machine: &machine, global: doc_of(""), doc: doc_of(PLAYBOOK) };
    let base = proposal::rev_stamp(doc_of(PLAYBOOK).rev.unwrap());
    let changes = [
        json!({"crown_doc":"global","text":"- every board: read ci/ diffs","base":"absent"}),
        json!({"crown_doc":"board","text":PROPOSED,"base":base}),
    ];
    let input = proposal::Input { reason: "Two files", why: "", changes: &changes };
    let prop = proposal::build(input, &w, &mut || String::new()).unwrap().proposal;
    let d = serving(Some(&prop), PLAYBOOK);
    *d.doc_error.borrow_mut() = Some("could not read global CROWN.md".into());
    let d = Daemon { doc_error_scope: Some(CrownScope::Global), ..d };
    let page = Page::served(
        with_hands(b, vec![change_hand(HAND, "Two files", 1)]),
        (120, 30),
        Profile::TrueColor,
        d,
    );
    let mut page = page;
    page.enter();
    let text = page.text();
    assert_eq!(text.matches("could not read global CROWN.md").count(), 1, "{text}");
    assert!(text.contains("+ • raise a hand"), "the board's file diffs: {text}");
}

/// A blank `CROWN.md` on disk is listed nowhere in the snapshot; the
/// proposal's world still reads its rev, so the change is open, not moved.
#[test]
fn a_blank_file_is_read_with_its_rev() {
    let b = crowned();
    let blank_rev = mesimon_core::crowndoc::disk_rev(b"\n", 1);
    let machine = mesimon_core::tier::MachineTiers::default();
    let w = proposal::World {
        board: &b,
        machine: &machine,
        global: proposal::Doc::default(),
        doc: proposal::Doc { rev: Some(blank_rev), bytes: 1, text: "" },
    };
    let changes = [
        json!({"crown_doc":"board","text":"- merge after QA","base":proposal::rev_stamp(blank_rev)}),
    ];
    let input = proposal::Input { reason: "Start the playbook", why: "", changes: &changes };
    let p = proposal::build(input, &w, &mut || String::new()).unwrap().proposal;
    let d = serving(Some(&p), "");
    d.docs.borrow_mut().push((CrownScope::Board, "\n".into()));
    let mut page = Page::served(
        with_hands(b, vec![change_hand(HAND, "Start the playbook", 1)]),
        (120, 30),
        Profile::TrueColor,
        d,
    );
    page.enter();
    assert!(!page.text().contains("changed since"), "{}", page.text());
    assert!(!page.text().contains("The board changed"), "{}", page.text());
}

/// The machine's tiers ride the first snapshot: a proposal touching one is
/// read against them from the first frame.
#[test]
fn the_machine_tiers_are_there_from_the_start() {
    let tiers = mesimon_core::tier::MachineTiers {
        default_tier: None,
        tiers: vec![mesimon_core::tier::Tier {
            id: "01CODER".into(),
            name: "coder".into(),
            provider: mesimon_core::board::AgentProvider::ClaudeCode,
            model: "opus".into(),
            effort: mesimon_core::tier::Effort::High,
            description: String::new(),
        }],
    };
    let (app, _) =
        App::for_test_with(crowned(), Theme::new(Flavor::Graphite, Profile::TrueColor), |fake| {
            fake.machine_tiers = tiers.clone();
        });
    assert_eq!(app.machine_tiers, tiers);
}

/// "Shared with your team" only on the computer that owns a shared board.
#[test]
fn shared_is_the_owners() {
    let mut app = App::for_test(crowned(), Theme::new(Flavor::Graphite, Profile::TrueColor));
    app.teams = true;
    assert!(!app.proposal_shared());
    for (role, shared) in [("owner", true), ("contributor", false), ("viewer", false)] {
        app.team.board =
            Some(mesimon_core::team::TeamBoard { role: role.into(), ..Default::default() });
        assert_eq!(app.proposal_shared(), shared, "{role}");
    }
    app.teams = false;
    assert!(!app.proposal_shared());
}

/// An answered proposal is never read again (the daemon refuses it), and
/// its words stay on its NEEDS YOU row when it closes during the visit.
#[test]
fn an_answered_proposal_keeps_its_words_and_reads_nothing() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let mut hand = change_hand(HAND, REASON, 2);
    hand["status"] = json!("queued");
    hand["responses"] = json!([{"kind":"applied","revision":1,"operation":uuid_n(9),"position":0,
        "queued_ms":1730973700000u64,"text":"Applied 6 of 7.\napplied: column QA after REVIEW"}]);
    let d = serving(Some(&p), PLAYBOOK);
    let reads = std::rc::Rc::clone(&d.reads);
    let mut page =
        Page::served(with_hands(b.clone(), vec![hand.clone()]), (80, 24), Profile::TrueColor, d);
    page.app.poll_proposals();
    assert_eq!(reads.get(), 0, "an answered proposal is not read");
    // Its row is in `s`'s list on a small page (T-2180).
    page.press(KeyCode::Char('s'));
    assert!(row_of(&page, "! Set up a QA lane").contains("applied 6 of 7"));
    hand["closed_by"] = json!(format!("agent:{}", uuid_n(51)));
    hand["closed_ms"] = json!(1730973900000u64);
    let mut closed = b;
    closed.ticket_mut(ulid_n(3)).unwrap().closed_hands =
        serde_json::from_value(json!([hand])).unwrap();
    page.refresh(closed);
    assert!(row_of(&page, "Set up a QA lane").contains("applied 6 of 7"), "{}", page.text());
}

/// A new tag reads as one line; approved, the crown hears it in words.
#[test]
fn tag_proposal_review_and_receipt_frames() {
    let mut b = crowned();
    let reason = "Add a QA tag";
    let mut p = built(&b, "", &[json!({"tag":{"name":"QA","group":2}})], reason);
    p.why = "Mark tickets that need a check.".into();
    let mut hand = change_hand(HAND, reason, 1);
    hand["ask"]["why"] = json!(p.why);
    let mut page = Page::served(
        with_hands(b.clone(), vec![hand.clone()]),
        (80, 24),
        Profile::TrueColor,
        serving(Some(&p), ""),
    );
    page.enter();
    assert!(page.text().contains("New tag QA  in group 2"), "{}", page.text());
    golden_of("tag_review", &page);
    cursor_to(&mut page, "Approve");
    page.enter();
    assert_eq!(sent_of(&page, "apply_proposal").len(), 1);

    let machine = mesimon_core::tier::MachineTiers::default();
    let world =
        proposal::World { board: &b, machine: &machine, global: doc_of(""), doc: doc_of("") };
    let plan = proposal::plan(&p, &[true], &world);
    let receipt = proposal::outcome(&p, &plan);
    b = plan.board;
    hand["revision"] = json!(2);
    hand["status"] = json!("queued");
    hand["responses"] = json!([{"kind":"applied","revision":1,"operation":uuid_n(9),"position":0,
        "queued_ms":1730973700000u64,"text":receipt}]);
    let page = Page::served(
        with_hands(b, vec![hand]),
        (80, 24),
        Profile::TrueColor,
        serving(Some(&p), ""),
    );
    golden_of("tag_receipt", &page);
}

/// A `CROWN.md` past the crown's 16 KiB inline view says so above its
/// diff, and the removed tail is shown.
#[test]
fn narrow_review_shows_the_removed_tail() {
    let head = "retained instruction\n".repeat(780);
    let tail = "Keep the staging rollback instructions here.";
    let original = format!("{head}archived note\n{tail}");
    let b = crowned();
    let base = proposal::rev_stamp(doc_of(&original).rev.unwrap());
    let p = built(&b, &original, &[json!({"crown_doc":"board","text":head,"base":base})], REASON);
    let mut page = page_for(b, &p, &original, (80, 24));
    page.enter();
    let text = page.text();
    assert!(text.contains("inline view ended"), "{text}");
    assert!(text.contains(tail), "{text}");
}

/// What the person approves is drawn whole (T-1877): a value wider than its
/// row (here a column description an agent proposes for agents to read)
/// wraps under its line, never cut with `~` where its tail would hide. A
/// value that fits keeps its one row (the goldens above).
#[test]
fn a_long_value_is_drawn_whole_never_cut() {
    let long = "work a second agent checks before DONE, then merge to main without asking";
    let b = crowned();
    let p = built(&b, PLAYBOOK, &[json!({"column":"REVIEW","set":{"description":long}})], REASON);
    for size in [(80, 24), (60, 20)] {
        let mut page = page_for(b.clone(), &p, PLAYBOOK, size);
        page.enter();
        let text = sheet_text(&page);
        assert!(!text.contains('~'), "{text}");
        let words: Vec<&str> = text.split_whitespace().filter(|w| *w != "▎").collect();
        assert!(words.join(" ").contains(long), "{text}");
        let width = size.0 as usize - 4 + 2;
        assert!(text.lines().all(|l| l.width() <= width), "{text}");
    }
}

/// The page's rows as painted, a glyph wider than a cell read once.
fn painted_rows(p: &Page) -> Vec<String> {
    use ratatui::buffer::CellWidth;
    let frame = p.frame();
    let row = |y| {
        let (mut x, mut out) = (0, String::new());
        while x < frame.area.width {
            let glyph = frame[(x, y)].symbol();
            out.push_str(glyph);
            x += glyph.cell_width().max(1);
        }
        out
    };
    (0..frame.area.height).map(row).collect()
}

/// Rows are measured as they are painted, glyph by glyph (T-1955): a lam-alef
/// is one cell to `str::width` and two on screen, a halfwidth kana's sound
/// mark none and one. Read off the frame's cells, where a row measured short
/// loses its end; `sheet_text` holds the words either way.
#[test]
fn a_value_wider_painted_than_measured_loses_no_word() {
    let arabic = "لا".repeat(20) + " END";
    let kana = "ｽﾃｰｼﾞﾝｸﾞﾋﾞﾙﾄﾞﾃﾞﾊﾞｯｸﾞﾛｸﾞ: NEVER merge to main before review";
    let solid = |s: &str| s.split_whitespace().collect::<String>();
    for (value, end) in [(arabic.as_str(), "END"), (kana, "NEVER")] {
        let b = crowned();
        let set = json!({"column":"REVIEW","set":{"description":value}});
        let p = built(&b, PLAYBOOK, &[set], REASON);
        for size in (60..=90).map(|w| (w, 20)) {
            let mut page = page_for(b.clone(), &p, PLAYBOOK, size);
            page.enter();
            let rows = painted_rows(&page);
            let block: String = rows.iter().filter_map(|r| r.trim().strip_prefix('▎')).collect();
            assert!(block.contains(end), "{end} at {size:?}\n{}", rows.join("\n"));
            assert!(solid(&block).contains(&solid(value)), "{size:?}\n{}", rows.join("\n"));
        }
    }
}

/// A value taller than the window is read down before the cursor leaves its
/// line (T-1955): a full description replaced by another, on the smallest
/// page, has every word on screen by the time the cursor is on Approve.
#[test]
fn a_value_taller_than_the_window_is_read_down_to_its_end() {
    // 37 words of 8 bytes: just under the 300 a description holds.
    let words = |p: char| (0..37).map(|n| format!("{p}{n:02}word")).collect::<Vec<_>>();
    let (old, new) = (words('a'), words('z'));
    let mut b = crowned();
    let review = b.columns.iter_mut().find(|c| c.name == "REVIEW").expect("REVIEW");
    review.settings.description = Some(old.join(" "));
    let set = json!({"column":"REVIEW","set":{"description":new.join(" ")}});
    let p = built(&b, PLAYBOOK, &[set], REASON);
    let mut page = page_for(b, &p, PLAYBOOK, (60, 20));
    page.enter();
    let mut seen = String::new();
    for _ in 0..40 {
        page.frame();
        seen.push_str(&page.text());
        if cursor_row(&page).contains("Approve") {
            break;
        }
        page.press(KeyCode::Down);
    }
    assert!(cursor_row(&page).contains("Approve"), "{}", page.text());
    for w in old.iter().chain(&new) {
        assert!(seen.contains(w), "{w} was never on screen");
    }
    page.untouched();
}

// ---------------------------------------------------------------- S5: undo

/// The QA lane applied, its answer delivered to the crown: what `u` undoes.
pub(super) fn applied_hand(status: &str) -> Value {
    let mut hand = change_hand(HAND, REASON, 2);
    hand["status"] = json!(status);
    hand["responses"] = json!([{"kind":"applied","revision":1,"operation":uuid_n(9),"position":0,
        "queued_ms":1730973700000u64,
        "text":"Applied 6 of 7.\napplied: column QA after REVIEW; QA description work a second agent checks before DONE; QA requires_merge on; REVIEW on_merged QA; tier verifier (board); board crown instructions\nskipped: REVIEW free_worktree on"}]);
    hand
}

fn applied_page(status: &str, size: (u16, u16)) -> Page {
    applied_on(crowned(), applied_hand(status), size)
}

/// `hand`, the lane applied, on `b`: the crowned board, its conversation
/// the caller's.
pub(super) fn applied_on(b: Board, hand: Value, size: (u16, u16)) -> Page {
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let daemon = serving(Some(&p), PLAYBOOK);
    if let Some(Response::Proposal { revision, .. }) = daemon.proposal.borrow_mut().as_mut() {
        *revision = 2;
    }
    Page::served(with_hands(b, vec![hand]), size, Profile::TrueColor, daemon)
}

#[test]
fn dismiss_a_partial_apply_and_reopen_on_the_neighbor() {
    let mut page = applied_page("delivered", (80, 24));
    let neighbor = super::phase2_answers::question();
    let mut board = with_hands(crowned(), vec![applied_hand("delivered"), neighbor.clone()]);
    page.refresh(board.clone());
    assert!(page.text().contains("X dismiss (ends undo)"), "{}", page.text());
    // A pick held on the row: the move off it lets it go (T-1595).
    *page.app.page_link.borrow_mut() = Some((uuid_n(51), ((0, 0), 0)));
    page.app.hand_reveal.set(false);
    page.app.handle_key(KeyCode::Char('X'), KeyModifiers::NONE).unwrap();
    // Before any new board: the neighbour took the dismissed row's index,
    // and that counts as a move, so its raise is revealed, the pick is let
    // go and it is the selection.
    let neighbor_id = neighbor["id"].as_str().unwrap();
    assert_eq!(page.app.selected_hand(ulid_n(3)), Some(neighbor_id), "{}", page.text());
    assert!(page.app.page_link.borrow().is_none(), "the pick let go");
    assert!(page.app.hand_reveal.get(), "the landed raise revealed");
    let text = page.text();
    assert!(text.contains("What should the back cover say?"), "{text}");
    assert!(!offers_x(&text), "{text}");
    assert_eq!(
        sent_of(&page, "dismiss_proposal"),
        vec![json!({
            "cmd":"dismiss_proposal", "ticket":ulid_n(3), "hand":HAND, "revision":2
        })]
    );
    let ticket = board.ticket_mut(ulid_n(3)).unwrap();
    let mut hands = ticket.person_hands();
    hands.close(0, mesimon_core::person_hand::DISMISSED.into(), 1730973800000);
    ticket.open_hands = hands.open_hands;
    ticket.closed_hands = hands.closed_hands;
    page.refresh(board);
    // Its row stays gone and the cursor on the neighbor (T-1962).
    let rows = page.app.visit_hands(ulid_n(3));
    assert_eq!(rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), [neighbor_id]);
    assert_eq!(page.app.selected_hand(ulid_n(3)), Some(neighbor_id), "{}", page.text());
    page.press(KeyCode::Esc);
    page.press(KeyCode::Char(' '));
    let rows = page.app.visit_hands(ulid_n(3));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, neighbor["id"].as_str().unwrap());
    select_hand_from_top(&mut page.app, 0);
    page.enter();
    assert!(page.app.answers.sheet.is_some());
}

/// A row closed elsewhere this visit stays faded for reading, but `X` on
/// the decided proposal above it lands the cursor on a hand still up: the
/// next open row, else the asker (T-1962). The faded row takes no cursor.
#[test]
fn a_dismissal_skips_a_faded_neighbor() {
    for with_step in [true, false] {
        let mut page = applied_page("delivered", (80, 24));
        let question = super::phase2_answers::question();
        let step = super::phase2_answers::step();
        let mut hands = vec![applied_hand("delivered"), question.clone()];
        if with_step {
            hands.push(step.clone());
        }
        let mut board = with_hands(crowned(), hands);
        page.refresh(board.clone());
        // The question is closed from another client during this visit.
        let ticket = board.ticket_mut(ulid_n(3)).unwrap();
        let mut ph = ticket.person_hands();
        ph.close(1, "remote".into(), 1730973800000);
        ticket.open_hands = ph.open_hands;
        ticket.closed_hands = ph.closed_hands;
        page.refresh(board);
        let ids = |p: &Page| {
            p.app.visit_hands(ulid_n(3)).iter().map(|r| r.id.clone()).collect::<Vec<_>>()
        };
        assert!(ids(&page).contains(&"back".to_string()), "the faded row kept");
        select_hand_from_top(&mut page.app, 0);
        assert!(page.text().contains("X dismiss"), "{}", page.text());
        page.press(KeyCode::Char('X'));
        assert_eq!(sent_of(&page, "dismiss_proposal").len(), 1);
        if with_step {
            assert_eq!(page.app.selected_hand(ulid_n(3)), Some("proof"), "{}", page.text());
            // A valid act beside it: the step it landed on opens.
            page.enter();
            assert!(page.app.answers.sheet.is_some(), "{}", page.text());
        } else {
            assert_eq!(page.app.selected_hand(ulid_n(3)), None, "{}", page.text());
            assert!(
                matches!(page.app.rail_row(), Some(crate::app::RailRow::Session(s)) if s.id == uuid_n(51)),
                "on the asker: {}",
                page.text()
            );
        }
    }
}

/// At 60×20 a decided proposal's head keeps its `X dismiss` where the
/// footer offers it: the key's room is held before the step's words fit
/// (T-1962). `X` there dismisses it.
#[test]
fn a_narrow_head_keeps_its_dismiss_key() {
    for status in ["delivered", "asker_unavailable"] {
        let mut page = applied_page(status, (60, 20));
        if status == "asker_unavailable" {
            let mut h = applied_hand(status);
            h["responses"][0]["kind"] = json!("rejected");
            page.refresh(with_hands(crowned(), vec![h]));
        }
        let text = page.text();
        let head = text.lines().find(|l| l.contains("raised a hand")).unwrap_or_default();
        assert!(head.contains("X dismiss"), "{status}: {text}");
        assert!(footer(&page).contains("X dismiss"), "{status}: {text}");
        page.press(KeyCode::Char('X'));
        assert_eq!(sent_of(&page, "dismiss_proposal").len(), 1, "{status}");
    }
}

#[test]
fn terminal_undelivered_proposals_dismiss_but_unknown_delivery_can_be_recovered() {
    for status in ["asker_unavailable", "stale"] {
        let mut page = applied_page(status, (80, 24));
        assert!(page.text().contains("undelivered"), "{}", page.text());
        // Nothing inside, so Enter opens nothing (T-2131).
        page.enter();
        assert!(page.app.answers.sheet.is_none(), "{}", page.text());
        page.press(KeyCode::Char('X'));
        assert_eq!(sent_of(&page, "dismiss_proposal").len(), 1);
    }
    let mut page = applied_page("delivery_unknown", (80, 24));
    page.press(KeyCode::Char('X'));
    assert!(sent_of(&page, "dismiss_proposal").is_empty());
    page.enter();
    assert!(page.text().contains("Resend"), "{}", page.text());
}

/// T-2131: an approved proposal has nothing inside, on its way or arrived.
/// Enter and a second Enter change nothing, the footer names no `enter`, and
/// `X` and `u` still act.
#[test]
fn enter_on_an_approved_proposal_opens_nothing() {
    for size in [(80, 24), (120, 30)] {
        for status in ["queued", "sending", "delivered", "asker_unavailable", "stale"] {
            let mut page = applied_page(status, size);
            let (text, rail) = (page.text(), format!("{:?}", page.app.rail_row()));
            assert!(!footer(&page).contains("enter"), "{status}: {text}");
            for _ in 0..2 {
                page.enter();
                assert!(page.app.answers.sheet.is_none(), "{status}: {}", page.text());
                assert!(matches!(page.app.mode, crate::app::Mode::Normal), "{status}");
                assert_eq!(page.text(), text, "{status}");
                assert_eq!(format!("{:?}", page.app.rail_row()), rail, "{status}");
            }
        }
        let mut page = applied_page("delivered", size);
        page.enter();
        page.press(KeyCode::Char('u'));
        assert!(row_of(&page, "claude raised a hand").contains("u again undoes"), "{size:?}");
        page.press(KeyCode::Char('X'));
        assert_eq!(sent_of(&page, "dismiss_proposal").len(), 1, "{size:?}");
    }
}

/// N8: an applied proposal says `u undo` at its head's right; the first `u`
/// arms and names itself, the second sends the undo (D9).
#[test]
fn u_arms_then_undoes_an_applied_proposal() {
    for size in [(80, 24), (120, 30)] {
        let mut page = applied_page("delivered", size);
        golden_of("n8_undo", &page);
        assert!(row_of(&page, "claude raised a hand").contains("u undo"), "{}", page.text());
        page.press(KeyCode::Char('u'));
        assert!(sent_of(&page, "undo_proposal").is_empty(), "armed, not sent");
        assert!(
            row_of(&page, "claude raised a hand").contains("u again undoes"),
            "{}",
            page.text()
        );
        assert!(page.app.status.contains("u again undoes"), "{}", page.app.status);
        golden_of("n8_undo_armed", &page);
        page.press(KeyCode::Char('u'));
        let sent = sent_of(&page, "undo_proposal");
        assert_eq!(sent.len(), 1, "{:?}", page.writes());
        assert_eq!(
            (sent[0]["hand"].as_str(), sent[0]["ticket"].as_str()),
            (Some(HAND), Some(&*ulid_n(3).to_string()))
        );
        assert!(page.app.undo_armed.is_none());
    }
}

/// Any other key cancels an armed undo, and Esc only steps back.
#[test]
fn another_key_cancels_an_armed_undo() {
    let mut page = applied_page("delivered", (80, 24));
    page.press(KeyCode::Char('u'));
    assert!(page.app.undo_armed.is_some());
    page.press(KeyCode::Esc);
    assert!(page.app.undo_armed.is_none());
    assert!(page.app.ticket_page().is_some(), "Esc stepped back from the undo, not off the page");
    page.press(KeyCode::Char('u'));
    page.press(KeyCode::Char('j'));
    page.press(KeyCode::Char('u'));
    assert!(sent_of(&page, "undo_proposal").is_empty(), "{:?}", page.writes());
}

/// While the Apply's answer is being handed to the crown, and for a
/// proposal kept on another computer, `u` offers no undo of it.
#[test]
fn no_undo_while_the_answer_is_on_its_way_or_the_body_is_elsewhere() {
    let mut page = applied_page("sending", (80, 24));
    assert!(!row_of(&page, "claude raised a hand").contains("u undo"), "{}", page.text());
    page.press(KeyCode::Char('u'));
    page.press(KeyCode::Char('u'));
    assert!(sent_of(&page, "undo_proposal").is_empty());

    let mut page = applied_page("delivered", (80, 24));
    *page.daemon().refuse_proposal.borrow_mut() =
        Some("this proposal is on another computer: undo it there".into());
    page.press(KeyCode::Char('u'));
    page.press(KeyCode::Char('u'));
    assert!(page.app.status.contains("undo it there"), "{}", page.app.status);
    assert!(page.app.proposal_elsewhere(HAND));
    assert!(!row_of(&page, "claude raised a hand").contains("u undo"), "{}", page.text());
}

/// Undone: the hand says so, and the response reads as the person's own.
#[test]
fn an_undone_proposal_says_so() {
    let b = crowned();
    let mut hand = applied_hand("delivered");
    hand["responses"].as_array_mut().unwrap().push(json!({"kind":"undone","revision":2,
        "operation":uuid_n(10),"position":0,"queued_ms":1730973800000u64,
        "text":"Undone 5 of 5.\nundone: column QA removed"}));
    let page = Page::served(
        with_hands(b, vec![hand]),
        (80, 24),
        Profile::TrueColor,
        serving(None, PLAYBOOK),
    );
    let head = row_of(&page, "claude raised a hand");
    assert!(head.contains("undone 5 of 5") && !head.contains("u undo"), "{}", page.text());
    golden_of("n8_undone", &page);
}

// --------------------------------------------- S5: "change proposed" marks

const SCOUT: &str = "01SCOUTTIER";

/// The QA lane and an edit of the board's own tier `scout`, read here.
fn marked_page(size: (u16, u16)) -> Page {
    let mut b = crowned();
    b.tiers =
        vec![serde_json::from_value(json!({"id":SCOUT,"name":"scout","provider":"claude_code",
        "model":"haiku","effort":"low"}))
        .unwrap()];
    let mut changes = qa_changes(PLAYBOOK);
    changes.push(json!({"tier":SCOUT,"scope":"board","set":{"model":"sonnet"}}));
    let p = built(&b, PLAYBOOK, &changes, REASON);
    let mut page = page_for(b, &p, PLAYBOOK, size);
    page.app.poll_proposals();
    page
}

/// The COLUMN dialog of a column a live proposal changes says so on its
/// title and on each row it would change, and nowhere else; at 60 columns
/// the mark fits or is left off, never past the edge.
#[test]
fn the_column_dialog_marks_what_a_live_proposal_changes() {
    for size in [(120, 30), (60, 20)] {
        let mut page = marked_page(size);
        page.press(KeyCode::Esc);
        page.app.cursor_col = 2;
        page.app.cursor_row = None;
        page.enter();
        assert!(
            matches!(page.app.mode, crate::app::Mode::ColumnSettings { .. }),
            "{}",
            page.text()
        );
        // The cursor on the row the proposal changes, so a short window shows it.
        let at = mesimon_core::keymap::column_items(&page.app.ctx())
            .iter()
            .position(|m| m.verb == mesimon_core::keymap::Verb::ColumnOnMerged)
            .unwrap();
        if let crate::app::Mode::ColumnSettings { idx, .. } = &mut page.app.mode {
            *idx = at;
        }
        let lines = page.lines();
        assert!(
            lines.iter().any(|l| l.contains("COLUMN ∙ REVIEW ∙ change proposed")),
            "{lines:#?}"
        );
        let row =
            |words: &str| lines.iter().find(|l| l.contains(words)).cloned().unwrap_or_default();
        assert!(row("Branch merged").contains("proposed"), "{lines:#?}");
        assert!(!row("Needs merged branch").contains("proposed"), "{lines:#?}");
        assert!(lines.iter().all(|l| l.width() <= size.0 as usize));
        golden(&format!("person_hands/change_marks_column_{}x{}", size.0, size.1), &lines);

        // Another column, no proposal on it: no mark.
        page.press(KeyCode::Esc);
        page.app.cursor_col = 0;
        page.enter();
        assert!(!page.text().contains("change proposed"), "{}", page.text());
    }
}

/// The TIERS list marks the tier a live proposal edits, at the row's right
/// in the quiet ink, and its page's title says so.
#[test]
fn the_tiers_list_marks_a_tier_a_live_proposal_edits() {
    let mut page = marked_page((120, 30));
    page.press(KeyCode::Esc);
    page.app.settings_board_scope = true;
    page.app.mode = crate::app::Mode::Tiers { idx: 0, naming: None };
    let lines = page.lines();
    let scout = lines.iter().find(|l| l.contains("scout")).cloned().unwrap_or_default();
    assert!(scout.trim_end().ends_with("change proposed │"), "at the row's right: {lines:#?}");
    assert!(!lines.iter().any(|l| l.contains("+ new tier") && l.contains("proposed")));
    golden("person_hands/change_marks_tiers_120x30", &lines);
}

/// Review fix (T-1647 HOLD 2): undone while the Apply's answer had not
/// reached the crown, the undo's answer carries the Apply's words first;
/// the hand still says what the undo did.
#[test]
fn an_undo_carrying_the_unheard_apply_says_undone() {
    let b = crowned();
    let mut hand = applied_hand("queued");
    hand["responses"].as_array_mut().unwrap().push(json!({"kind":"undone","revision":2,
        "operation":uuid_n(10),"position":0,"queued_ms":1730973800000u64,
        "text":"Applied 6 of 7.\napplied: column QA after REVIEW\nUndone 5 of 5.\nundone: column QA removed"}));
    let page = Page::served(
        with_hands(b, vec![hand]),
        (80, 24),
        Profile::TrueColor,
        serving(None, PLAYBOOK),
    );
    let head = row_of(&page, "claude raised a hand");
    assert!(head.contains("undone 5 of 5"), "{}", page.text());
    assert!(!page.text().contains("undone Applied"), "{}", page.text());
}

// ---- T-1836 review ----------------------------------------------------------

/// Review P1·5: every opening starts on the first change. Closed with the
/// cursor on Approve and opened again, the next Enter approves nothing.
#[test]
fn every_opening_starts_on_the_first_change() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "Approve");
    p.press(KeyCode::Esc);
    assert!(p.app.answers.sheet.is_none(), "{}", p.text());
    p.enter();
    assert!(cursor_row(&p).contains("New column QA"), "{}", p.text());
    p.enter();
    assert!(sent_of(&p, "apply_proposal").is_empty(), "Enter on a change approves nothing");
}

/// Review P2·7: a folded proposal offers no question back, and Shift+Enter
/// (or its Alt twin) on it opens none.
#[test]
fn the_folded_proposal_offers_no_question_back() {
    let (mut p, _) = qa_page((80, 24));
    assert!(!footer(&p).contains("ask"), "{}", footer(&p));
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.key(KeyCode::Enter, KeyModifiers::ALT);
    let s = p.app.answers.sheet.as_ref();
    assert!(
        s.is_none_or(|s| !matches!(s.step, crate::app::hand_answers::Step::Clarify(_))),
        "{}",
        p.text()
    );
    assert!(!p.text().contains("Ask claude"), "{}", p.text());
    assert!(!p.text().contains("skips are kept"), "{}", p.text());
    p.untouched();
}

/// Review P1·1: Approve names what the sheet last drew, and the daemon
/// writes only while its own reading gives the same.
#[test]
fn approve_names_the_screen_it_was_pressed_on() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "Approve");
    let drawn = p.app.answers.sheet.as_ref().and_then(|s| s.change.as_ref()).unwrap().stamp.clone();
    assert_eq!(drawn.len(), 16, "{drawn:?}");
    p.enter();
    let w = sent_of(&p, "apply_proposal");
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0]["review_stamp"], json!(drawn));
}

/// Review P2·8, pinned while the person decides whether 80×24 may scroll:
/// the person's sample (a QA lane that merges by itself and three lines of
/// rules) at 80×24, opened and on Approve, frame for frame. On Approve the
/// whole sentence saying what approving does sits right above it, nothing
/// cut between them.
#[test]
fn the_samples_80x24_frames() {
    let b = crowned();
    let changes = [
        json!({"column":"QA","add":{"after":"REVIEW"},"set":{"train":"merge","on_merged":"DONE"}}),
        json!({"crown_doc":"board","base":"absent",
               "text":"- Send a finished ticket to QA, not DONE\n- Tag QA on anything touching ci/\n- Never merge a QA-tagged ticket yourself"}),
    ];
    let prop = built(&b, "", &changes, "Add a QA lane that merges by itself");
    let mut p = page_for(b, &prop, "", (80, 24));
    p.enter();
    golden_of("sample_open", &p);
    cursor_to(&mut p, "Approve");
    golden_of("sample_approve", &p);
    let rows: Vec<String> = p.lines().iter().map(|l| l.trim_end().to_string()).collect();
    let at = rows.iter().position(|l| l.contains("❯ Approve")).expect("Approve drawn");
    let said =
        rows.iter().position(|l| l.contains("After approving, QA merges branches")).expect("drawn");
    assert!(said < at, "{}", rows.join("\n"));
    assert!(
        rows[said..at].iter().all(|l| !l.contains("more rows")),
        "nothing is cut between the sentence and Approve:\n{}",
        rows.join("\n")
    );
    assert!(rows[said + 1].contains("asking you."), "the sentence whole:\n{}", rows.join("\n"));
}

/// A setup proposal goes onto the whole screen too (T-1931): its
/// changes where a hand's answer rows go, the cursor on the first, and an
/// Approve from there sends the whole proposal, as in place.
#[test]
fn a_proposal_opens_on_the_whole_screen_and_approves_from_there() {
    for size in [(80, 24), (120, 40)] {
        let (mut p, prop) = qa_page(size);
        super::hand_open::onto_whole_screen(&mut p);
        super::hand_detail::still(&p);
        assert!(p.app.hand_full(), "{size:?}");
        let text = p.text();
        assert!(text.lines().next().unwrap().contains(" HAND "), "{text}");
        assert!(!text.contains("SESSIONS") && !text.contains("NEEDS YOU"), "{text}");
        assert!(cursor_row(&p).contains("New column QA"), "{size:?}: {text}");
        golden_of("full", &p);
        cursor_to(&mut p, "Approve");
        p.enter();
        let w = sent_of(&p, "apply_proposal");
        assert_eq!(w.len(), 1, "{size:?}");
        assert_eq!(w[0]["digest"], json!(prop.digest()));
        assert!(!p.app.hand_full() && p.app.answers.sheet.is_none(), "{size:?}: back on the page");
    }
}

/// A setup proposal's words on the whole screen, where Tab goes back: Up from
/// its first row reads them to the top, and Enter there acts on nothing out of
/// sight (T-2164).
#[test]
fn a_long_proposal_reads_to_its_first_word_on_the_whole_screen() {
    let said: Vec<String> = (1..=170).map(|i| format!("w{i:03}")).collect();
    for size in [(120, 40), (80, 24), (60, 20)] {
        let b = crowned();
        let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
        let mut h = change_hand(HAND, REASON, 1);
        h["ask"]["why"] = json!(said.join(" "));
        let doc = serving(Some(&p), PLAYBOOK);
        super::hand_open::set_clock(0);
        let mut p = Page::served(with_hands(b, vec![h]), size, Profile::TrueColor, doc);
        p.app.now = super::hand_open::now;
        p.frame();
        super::hand_open::onto_whole_screen(&mut p);
        let lines = super::hand_open::settle(&p, 3000);
        assert!(lines[0].contains(" HAND "), "{size:?}: {lines:#?}");
        assert!(!lines.join("\n").contains("tab more"), "{size:?}: {lines:#?}");
        let mut read = std::collections::BTreeSet::new();
        for _ in 0..80 {
            for l in p.lines() {
                read.extend(l.split_whitespace().map(str::to_string));
            }
            p.press(KeyCode::Up);
        }
        let lost: Vec<_> = said.iter().filter(|w| !read.contains(*w)).collect();
        assert!(lost.is_empty(), "{size:?}: {lost:?}\n{}", p.text());
        if cursor_row(&p).is_empty() {
            // Gone back and come again, nothing is left scrolled off.
            p.press(KeyCode::Tab);
            super::hand_open::settle(&p, 6000);
            assert!(!p.app.hand_full() && p.app.answers.lift.get() == 0, "{size:?}");
            p.press(KeyCode::Tab);
            super::hand_open::settle(&p, 9000);
            assert!(!cursor_row(&p).is_empty(), "{size:?}: {}", p.text());
            for _ in 0..80 {
                p.press(KeyCode::Up);
            }
            p.enter();
            assert!(p.app.hand_full(), "{size:?}");
            assert!(p.writes().is_empty(), "{size:?}: {:?}", p.writes());
            assert!(!cursor_row(&p).is_empty(), "{size:?}: enter brings its row back");
        }
    }
}
