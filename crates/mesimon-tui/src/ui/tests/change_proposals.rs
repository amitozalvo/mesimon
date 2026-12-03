//! A crown's setup proposal on its hand (T-1573 S3, R10): the frames of
//! T-1573's Revision 2 (N1–N9 at 80×24, W0–W6 at 120×30) on T-1633's
//! in-place sheet, and the keys, ticks, read-first rule and two-step Apply
//! behind them, the writes recorded at the transport.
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

/// N1–N7 at 80×24: the proposal lit, open, a group's settings with one
/// skipped, the `CROWN.md` diff Apply opens first, a new tier, Apply
/// armed, and the question back.
#[test]
fn the_narrow_frames() {
    let (mut p, _) = qa_page((80, 24));
    golden_of("n1", &p);
    p.enter();
    golden_of("n2", &p);
    assert!(row_of(&p, "Board CROWN.md").contains("unread"), "a diff not yet on screen");
    // N3: REVIEW's two settings, the second skipped.
    cursor_to(&mut p, "2  REVIEW");
    p.enter();
    cursor_to(&mut p, "Free worktree");
    p.press(KeyCode::Char(' '));
    golden_of("n3", &p);
    p.press(KeyCode::Up);
    p.press(KeyCode::Up);
    p.enter();
    // N5: the new tier's fields.
    cursor_to(&mut p, "New tier verifier");
    p.enter();
    golden_of("n5", &p);
    p.enter();
    // N4: Enter on Apply opens the unread diff first.
    cursor_to(&mut p, "Apply");
    p.enter();
    assert!(sent_of(&p, "apply_proposal").is_empty(), "nothing applied before it is read");
    // The frame that drew the diff's last row counted it read; the next
    // one says so.
    p.frame();
    golden_of("n4", &p);
    // N6: read, so Apply arms and names every impact.
    cursor_to(&mut p, "Apply");
    assert!(!row_of(&p, "Apply").contains("opens CROWN.md first"), "{}", p.text());
    p.enter();
    golden_of("n6", &p);
    assert!(
        footer(&p).contains("enter apply") && footer(&p).contains("esc back"),
        "{}",
        footer(&p)
    );
    assert!(sent_of(&p, "apply_proposal").is_empty(), "armed, not applied");
    p.press(KeyCode::Esc);
    // N7: the question back.
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("Can QA pull from REVIEW instead of REVIEW pushing?");
    golden_of("n7", &p);
}

/// N8: applied, the hand waits on its delivery: faded, the count down,
/// what the person did under it, apart from the ask.
#[test]
fn the_applied_frame() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let mut hand = change_hand(HAND, REASON, 2);
    hand["status"] = json!("queued");
    hand["responses"] = json!([{"kind":"applied","revision":1,"operation":uuid_n(9),"position":0,
        "queued_ms":1730973700000u64,
        "text":"Applied 6 of 7.\napplied: column QA after REVIEW; QA description work a second agent checks before DONE; QA requires_merge on; REVIEW on_merged QA; tier verifier (board); board crown instructions\nskipped: REVIEW free_worktree on"}]);
    for size in [(80, 24), (120, 30)] {
        let page = Page::served(
            with_hands(b.clone(), vec![hand.clone()]),
            size,
            Profile::TrueColor,
            serving(Some(&p), PLAYBOOK),
        );
        golden_of("n8", &page);
        assert!(row_of(&page, "NEEDS YOU").trim_end().ends_with('0'), "{}", page.text());
        let words = if size.0 < 100 { "applied 6 of 7" } else { "applied" };
        assert!(row_of(&page, "! Set up a QA la").contains(words), "{}", page.text());
    }
}

/// N9: the hand's body is another computer's. Drawn faded, counted in no
/// needs-you here, Enter opens nothing and nothing is sent (D14, E34).
#[test]
fn another_computers_proposal_is_faded_and_opens_nothing() {
    let b = crowned();
    let d = Daemon { open: Some((1, ulid_n(3))), ..Daemon::default() };
    *d.proposal.borrow_mut() = Some(Response::Err {
        message: "this proposal is on another computer: apply it there".into(),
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
    assert!(row_of(&p, "NEEDS YOU").trim_end().ends_with('0'), "{text}");
    assert!(text.contains("Proposed on another computer ∙ apply it there."), "{text}");
    p.enter();
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert!(p.app.answers.sheet.is_none(), "it opens nothing");
    p.untouched();
}

/// W0–W2 at 120×30: the proposal opens with its `CROWN.md` diff unfolded,
/// a new column's place and starting settings, and the machine's own
/// `CROWN.md` as the second of two hands.
#[test]
fn the_wide_frames() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    // Drawn whole, the diff counts as read on the next frame.
    p.frame();
    golden_of("w0", &p);
    assert!(!row_of(&p, "Board CROWN.md").contains("unread"), "unfolded, so read: {}", p.text());
    p.enter();
    cursor_to(&mut p, "Needs merged branch");
    golden_of("w1", &p);

    // W2: a second hand, the machine's CROWN.md.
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
    let first = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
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
    let _ = first;
    p.press(KeyCode::Down);
    p.enter();
    golden_of("w2", &p);
    assert!(
        p.lines().iter().any(|l| l.contains("raised a hand") && l.contains("2 of 2")),
        "{}",
        p.text()
    );
    p.enter();
    cursor_to(&mut p, "Apply");
    p.enter();
    assert!(
        p.text().contains("every crown on this machine reads it from its next turn"),
        "{}",
        p.text()
    );
}

/// W3: a tier's fields, a new default and a removal, on this board.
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
    for g in ["Tier coder", "Default tier", "Remove tier scout"] {
        cursor_to(&mut page, g);
        page.enter();
    }
    golden_of("w3", &page);
    assert!(
        page.text().contains("T-1 and T-5 picked scout and go back to the default"),
        "{}",
        page.text()
    );
}

/// W4: a change whose target moved since is held: drawn with what it is
/// now, never tickable, never sent; the rest still apply.
#[test]
fn a_held_change_is_shown_and_never_sent() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let mut now = b.clone();
    now.columns.iter_mut().find(|c| c.name == "REVIEW").unwrap().settings.on_merged =
        Some("TODO".into());
    let mut page = page_for(now, &p, PLAYBOOK, (120, 30));
    page.enter();
    cursor_to(&mut page, "2  REVIEW");
    page.enter();
    golden_of("w4", &page);
    cursor_to(&mut page, "Branch merged");
    page.press(KeyCode::Char(' '));
    assert!(
        sent_of(&page, "set_proposal_skips").is_empty(),
        "a held change has no tick of the person's"
    );
    cursor_to(&mut page, "Apply");
    assert!(row_of(&page, "Apply").contains("1 held"), "{}", page.text());
    page.enter();
    page.enter();
    let apply = sent_of(&page, "apply_proposal");
    assert_eq!(apply.len(), 1, "{}", page.text());
    let held = p.key(3);
    assert!(!apply[0]["keep"].as_array().unwrap().iter().any(|k| *k == json!(held)), "{apply:?}");
}

/// W5: a rename and a move, and a rule in another column that names it.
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
    page.enter();
    golden_of("w5", &page);
}

/// W6: the new column skipped; what leans on it reads `needs change 1`,
/// untickable, at once (E16, E43).
#[test]
fn a_skipped_parent_takes_what_leans_on_it() {
    let (mut p, prop) = qa_page((120, 30));
    p.enter();
    p.press(KeyCode::Char(' '));
    let skips = sent_of(&p, "set_proposal_skips");
    assert_eq!(skips.len(), 1);
    assert_eq!(skips[0]["skipped"], json!([prop.key(0), prop.key(1), prop.key(2)]), "{skips:?}");
    cursor_to(&mut p, "2  REVIEW");
    p.enter();
    golden_of("w6", &p);
    assert!(row_of(&p, "Branch merged").contains("needs change 1"), "{}", p.text());
    cursor_to(&mut p, "Branch merged");
    p.press(KeyCode::Char(' '));
    assert_eq!(sent_of(&p, "set_proposal_skips").len(), 1, "no tick leans on a skipped change");
    cursor_to(&mut p, "Apply");
    assert!(row_of(&p, "Apply").contains("4 skipped"), "{}", p.text());
}

// ---- the keys --------------------------------------------------------------

/// Skips are written before an Apply, and the Apply sends the hand's
/// revision, the digest of what was drawn and the kept changes.
#[test]
fn apply_sends_what_was_kept_after_the_skips() {
    let (mut p, prop) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "New tier verifier");
    p.press(KeyCode::Char(' '));
    cursor_to(&mut p, "Apply");
    p.enter();
    p.enter();
    let w = p.writes();
    let cmds: Vec<&str> = w.iter().map(|w| w["cmd"].as_str().unwrap()).collect();
    assert_eq!(cmds, ["set_proposal_skips", "apply_proposal"], "{w:?}");
    let a = &w[1];
    assert_eq!(a["revision"], json!(1));
    assert_eq!(a["digest"], json!(prop.digest()));
    let mut kept = prop.keys();
    kept.remove(5);
    assert_eq!(a["keep"], json!(kept));
    assert!(p.app.answers.sheet.is_none(), "applied, the hand folds");
}

/// A refused skip puts the tick back and says why.
#[test]
fn a_refused_skip_is_put_back() {
    let (mut p, _) = qa_page((120, 30));
    *p.daemon().refuse_proposal.borrow_mut() =
        Some("a question about this proposal is on its way to the crown".into());
    p.enter();
    p.press(KeyCode::Char(' '));
    assert!(row_of(&p, "New column QA").contains("[x]"), "{}", p.text());
    assert!(p.text().contains("on its way to the crown"), "{}", p.text());
}

/// A proposal with no impact word applies on the first Enter; a one-line
/// `CROWN.md` addition arms it (D5, E38).
#[test]
fn only_a_wordless_proposal_applies_at_once() {
    let b = crowned();
    let plain = built(
        &b,
        "",
        &[json!({"column":"TODO","set":{"description":"what is next"}})],
        "Say what TODO is for",
    );
    let mut p = page_for(b.clone(), &plain, "", (120, 30));
    p.enter();
    cursor_to(&mut p, "Apply");
    p.enter();
    assert_eq!(sent_of(&p, "apply_proposal").len(), 1, "no word, one Enter");

    let base = proposal::rev_stamp(doc_of(PLAYBOOK).rev.unwrap());
    let one = format!("{PLAYBOOK}\n- read every diff under ci/");
    let doc = built(
        &b,
        PLAYBOOK,
        &[json!({"crown_doc":"board","text":one,"base":base})],
        "One more rule",
    );
    let mut p = page_for(b, &doc, PLAYBOOK, (120, 30));
    p.enter();
    cursor_to(&mut p, "Apply");
    p.enter();
    assert!(sent_of(&p, "apply_proposal").is_empty(), "crown rules arm it");
    assert!(
        p.text().contains("crown rules") && row_of(&p, "Apply").contains("enter again applies")
    );
    p.enter();
    assert_eq!(sent_of(&p, "apply_proposal").len(), 1);
}

/// A diff taller than the window is read by scrolling it to its end:
/// until then Apply opens it, every line is reachable, and only its last
/// row on screen counts it read (E36).
#[test]
fn a_tall_diff_is_read_to_its_end() {
    let b = crowned();
    let before: String = (1..=40).map(|n| format!("- rule {n}\n")).collect::<String>();
    let before = before.trim_end().to_string();
    let after: String = (1..=40).map(|n| format!("- rule {n} kept\n")).collect::<String>();
    let base = proposal::rev_stamp(doc_of(&before).rev.unwrap());
    let p = built(
        &b,
        &before,
        &[json!({"crown_doc":"board","text":after.trim_end(),"base":base})],
        "Reword every rule",
    );
    let mut page = page_for(b, &p, &before, (80, 24));
    page.enter();
    cursor_to(&mut page, "Apply");
    page.enter();
    assert!(
        page.lines().iter().any(|l| l.contains('❯') && l.contains("Board CROWN.md")),
        "the cursor is on the diff"
    );
    assert!(
        page.text().contains("- rule 1\n")
            || page.lines().iter().any(|l| l.trim_end().ends_with("- rule 1")),
        "it opens at its top: {}",
        page.text()
    );
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..200 {
        for l in page.lines() {
            if let Some(at) = l.find("rule ") {
                seen.insert(l[at..].trim_end().to_string());
            }
        }
        if !page.app.answers.diff_more.get() {
            break;
        }
        assert!(row_of_maybe(&page, "Apply").is_none_or(|r| r.contains("opens CROWN.md first")));
        page.press(KeyCode::Down);
    }
    for n in 1..=40 {
        assert!(seen.contains(&format!("rule {n}")), "rule {n} was never on screen");
        assert!(seen.contains(&format!("rule {n} kept")), "rule {n} kept was never on screen");
    }
    page.frame();
    cursor_to(&mut page, "Apply");
    assert!(!row_of(&page, "Apply").contains("opens CROWN.md first"), "{}", page.text());
}

fn row_of_maybe(p: &Page, words: &str) -> Option<String> {
    p.lines().into_iter().find(|l| l.contains(words))
}

/// A `CROWN.md` the board could not read is never diffed against nothing:
/// no diff, no read, and Apply keeps opening it.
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
    cursor_to(&mut page, "Apply");
    page.enter();
    let text = page.text();
    assert!(!text.contains("+    3") && !text.contains("@@"), "no diff against nothing: {text}");
    assert!(text.contains("could not read board CROWN.md"), "{text}");
    cursor_to(&mut page, "Apply");
    assert!(row_of(&page, "Apply").contains("opens CROWN.md first"), "{}", page.text());
    page.enter();
    assert!(page.app.answers.read.borrow().is_empty(), "never read");
    assert!(sent_of(&page, "apply_proposal").is_empty());
}

/// A blank `CROWN.md` on disk is listed nowhere in the snapshot; the
/// proposal's world still reads its rev, so the change is open, not held.
#[test]
fn a_blank_file_is_read_with_its_rev() {
    let b = crowned();
    // The daemon's view of a blank file: a rev, no words.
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
    assert!(!row_of(&page, "Board CROWN.md").contains("changed since"), "{}", page.text());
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

/// Impact word `shared` only on the computer that owns a shared board.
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
    assert!(row_of(&page, "! Set up a QA lane").contains("applied 6 of 7"));
    hand["closed_by"] = json!(format!("agent:{}", uuid_n(51)));
    hand["closed_ms"] = json!(1730973900000u64);
    let mut closed = b;
    closed.ticket_mut(ulid_n(3)).unwrap().closed_hands =
        serde_json::from_value(json!([hand])).unwrap();
    page.refresh(closed);
    assert!(row_of(&page, "Set up a QA lane").contains("applied 6 of 7"), "{}", page.text());
}

/// Reject sends with its own note; Apply's note goes with Apply alone.
#[test]
fn a_note_goes_with_its_row() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "Apply");
    p.press(KeyCode::Char('n'));
    crate::image_paste::TEST_CLIPBOARD.set(Some(crate::image_paste::Pasted::Image(vec![1])));
    p.key(KeyCode::Char('v'), KeyModifiers::ALT);
    assert!(
        crate::image_paste::TEST_CLIPBOARD.take().is_some(),
        "a setup note never reads the clipboard"
    );
    p.typed("QA first, then the rest");
    p.enter();
    cursor_to(&mut p, "Reject");
    p.press(KeyCode::Char('n'));
    p.typed("Not this week");
    p.enter();
    // A click on a row while a note is written acts on nothing.
    p.press(KeyCode::Char('n'));
    p.frame();
    let hit = p
        .app
        .answers
        .drawn
        .borrow()
        .as_ref()
        .map(|d| d.lines.iter().filter(|l| l.row.is_some()).count());
    assert_eq!(hit, Some(0), "no row takes a click while a note is written");
    p.press(KeyCode::Esc);
    p.enter();
    let r = sent_of(&p, "reject_proposal");
    assert_eq!(r.len(), 1, "{}", p.text());
    assert_eq!(r[0]["note"], json!("Not this week"));
}

/// Shift+Enter asks the crown first: the question goes as a clarify, and
/// nothing is applied.
#[test]
fn the_question_back_applies_nothing() {
    let (mut p, _) = qa_page((80, 24));
    p.enter();
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("Can QA pull from REVIEW?");
    p.enter();
    let w = p.writes();
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0]["cmd"], "send_hand_answers");
    assert_eq!(w[0]["answers"][0]["kind"], "clarify");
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
    cursor_to(&mut p, "Apply");
    p.enter();
    assert!(sent_of(&p, "apply_proposal").is_empty(), "too soon after the open");
    p.app.now = || 1_800_000_001_000;
    p.enter();
    assert_eq!(sent_of(&p, "apply_proposal").len(), 1);
}

/// Every spliced row carries the bar, blank spacers included, and the open
/// head's right slot stays `i of N` (E46).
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
    let end = lines.iter().position(|l| l.contains("Clarify…")).unwrap();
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
                let word = ["▎", "!", "crown rules", "acts by itself", "Set up a QA lane"]
                    .iter()
                    .any(|w| row.contains(w));
                assert!(word, "the saturated ink on a row with no impact word: {row}");
            }
        }
    }
}

/// A context line that is a bullet keeps its dash in the text column, and
/// the gutter holds the mark alone (E37).
#[test]
fn a_bullet_is_never_a_removal() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    let row = row_of(&p, "**Review & merge preferences:**");
    let at = row.find("2  - **Review").expect("number, gap, then the text");
    assert!(
        row[..at].trim_end().ends_with('▎')
            || row[..at].trim().is_empty()
            || !row[..at].contains('-'),
        "{row}"
    );
    assert!(
        !row[..at].contains('-') && !row[..at].contains('+'),
        "the gutter holds no mark: {row}"
    );
}

/// Ticks, impact words and diff marks read without colour (E33).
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
    page.press(KeyCode::Char(' '));
    golden_of("mono", &page);
    let text = page.text();
    for w in ["[ ] 1", "[~] 2", "crown rules", "acts by itself", "+    3", "-    3"] {
        assert!(text.contains(w), "{w} missing:\n{text}");
    }
}

/// A renewal keeps the person's skips and marks what it added.
#[test]
fn a_renewal_keeps_skips_and_marks_the_new() {
    let (mut p, prop) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "New tier verifier");
    p.press(KeyCode::Char(' '));
    p.press(KeyCode::Esc);
    let b = crowned();
    let mut changes = qa_changes(PLAYBOOK);
    changes.push(json!({"column":"TODO","set":{"description":"what is next"}}));
    let mut renewed = built(&b, PLAYBOOK, &changes, REASON);
    proposal::renew(&prop, &mut renewed);
    let mut stored = renewed.clone();
    stored.set_skipped(5, true);
    *p.daemon().proposal.borrow_mut() = Some(Response::Proposal {
        ticket: ulid_n(3),
        hand: HAND.into(),
        revision: 2,
        proposal: stored,
        new: vec![7],
    });
    p.refresh(with_hands(b, vec![change_hand(HAND, REASON, 2)]));
    p.app.poll_proposals();
    p.enter();
    assert!(
        row_of(&p, "New tier verifier").contains("[ ]"),
        "the skip outlived the renewal: {}",
        p.text()
    );
    assert!(row_of(&p, "TODO ∙ 1 setting").contains("new"), "{}", p.text());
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
        message: "this proposal is on another computer: apply it there".into(),
    });
    let mut p = Page::served(
        with_hands(b, vec![ask, change_hand(HAND, REASON, 1)]),
        (120, 30),
        Profile::TrueColor,
        d,
    );
    assert!(p.lines()[0].contains("!1"), "{}", p.lines()[0]);
    assert!(row_of(&p, "NEEDS YOU").trim_end().ends_with('1'), "{}", p.text());
    let now = mesimon_core::clock::now_ms();
    assert_eq!(p.app.board.needs_you_count_by(now, p.app.needs_here()), 1);
    let t = p.app.board.ticket(ulid_n(3)).unwrap();
    assert_eq!(t.hand_more_by(p.app.needs_here()), 0, "the card counts no second hand");
    p.enter();
    let head = p.lines().into_iter().find(|l| l.contains("raised a hand")).unwrap();
    assert!(!head.contains("of 2"), "{head}");
}

// ---- the cold review of a1ade1bf -----------------------------------------

/// A skip outlives a fold and a reopen at the same revision: the body held
/// here keeps it, and Apply leaves it out.
#[test]
fn a_skip_outlives_esc_and_a_reopen() {
    let (mut p, prop) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "New tier verifier");
    p.press(KeyCode::Char(' '));
    p.press(KeyCode::Esc);
    assert!(p.app.answers.sheet.is_none(), "folded");
    p.enter();
    assert!(row_of(&p, "New tier verifier").contains("[ ]"), "{}", p.text());
    cursor_to(&mut p, "Apply");
    p.enter();
    p.enter();
    let apply = sent_of(&p, "apply_proposal");
    assert_eq!(apply.len(), 1, "{}", p.text());
    assert!(!apply[0]["keep"].as_array().unwrap().contains(&json!(prop.key(5))), "{apply:?}");
}

/// Space twice on a new column's group keeps it whole again: its settings
/// come back with the column they lean on.
#[test]
fn a_group_skipped_and_kept_again_is_whole() {
    let (mut p, prop) = qa_page((120, 30));
    p.enter();
    p.press(KeyCode::Char(' '));
    assert!(row_of(&p, "New column QA").contains("[ ]"), "{}", p.text());
    p.press(KeyCode::Char(' '));
    assert!(row_of(&p, "New column QA").contains("[x]"), "{}", p.text());
    let skips = sent_of(&p, "set_proposal_skips");
    assert_eq!(skips.len(), 2);
    assert_eq!(skips[1]["skipped"], json!([]), "{skips:?}");
    p.enter();
    for words in ["[x] QA", "[x] Description", "[x] Needs merged branch"] {
        assert!(p.text().contains(words), "{words}: {}", p.text());
    }
    let _ = prop;
}

/// A body read for an earlier revision is never shown under the hand as it
/// is now: the sheet waits for the renewal's own.
#[test]
fn a_body_of_another_revision_is_not_this_ones() {
    let (mut p, prop) = qa_page((120, 30));
    let b = crowned();
    // The daemon's answer still names revision 1 when the hand is at 2.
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

/// A `CROWN.md` already as proposed has no line to read: it says so, is
/// never `unread`, and Apply goes on (it arms, as every CROWN.md change).
#[test]
fn a_file_already_as_proposed_never_holds_apply() {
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
    assert!(!row_of(&page, "Board CROWN.md").contains("unread"), "{}", page.text());
    // Apply at once, the group never opened: nothing to read first.
    cursor_to(&mut page, "Apply");
    assert!(!row_of(&page, "Apply").contains("opens CROWN.md first"), "{}", page.text());
    page.enter();
    assert!(row_of(&page, "Apply").contains("enter again applies"), "{}", page.text());
    page.enter();
    assert_eq!(sent_of(&page, "apply_proposal").len(), 1, "{}", page.text());
    // Opened, it says why there is no diff.
    let mut page = page_for(crowned(), &p, PROPOSED, (120, 30));
    page.enter();
    assert!(page.text().contains("already matches the file"), "{}", page.text());
}

/// A click on `Clarify…` while a note is written does nothing: the note
/// is kept and no question opens.
#[test]
fn a_click_on_clarify_keeps_the_note_being_written() {
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "Apply");
    p.press(KeyCode::Char('n'));
    p.typed("QA first");
    let lines = p.lines();
    let at = spot_of(&lines, "Clarify…");
    click(&mut p.app, at);
    let s = p.app.answers.sheet.as_ref().expect("still open");
    assert!(s.note_edit.as_ref().is_some_and(|b| b.as_str() == "QA first"), "{}", p.text());
    assert!(!p.text().contains("Ask claude ❯"), "{}", p.text());
    p.untouched();
}

/// Words from the crown or the board are drawn scrubbed: a control byte
/// in a held change's reason never reaches the screen.
#[test]
fn held_words_are_scrubbed() {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let mut now = b.clone();
    now.columns.iter_mut().find(|c| c.name == "REVIEW").unwrap().settings.on_merged =
        Some("TO\u{7}DO\u{202e}".into());
    let mut page = page_for(now, &p, PLAYBOOK, (120, 30));
    page.enter();
    cursor_to(&mut page, "2  REVIEW");
    page.enter();
    // The buffer drops a control byte itself; the spans must not carry one.
    let words = crate::ui::ticket::answers::open_block_words(&page.app, 100).join("\n");
    assert!(words.contains("now TODO"), "{words}");
    assert!(!words.contains('\u{7}') && !words.contains('\u{202e}'), "{words:?}");
}

/// A scroll asked past the diff's end is taken back to where the window
/// went: the next Up moves at once.
#[test]
fn a_scroll_past_the_end_is_taken_back() {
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
    cursor_to(&mut page, "Apply");
    page.enter();
    // Page down to the diff's end: the last page asks past it.
    let on_diff = |p: &Page| {
        let s = p.app.answers.sheet.as_ref().expect("open");
        App::change_item(s) == Some(crate::app::change_sheet::Item::Group(0))
    };
    for _ in 0..30 {
        page.frame();
        if !page.app.answers.diff_more.get() {
            break;
        }
        page.press(KeyCode::PageDown);
    }
    page.frame();
    assert!(!page.app.answers.diff_more.get() && on_diff(&page), "{}", page.text());
    let asked = page.app.answers.sheet.as_ref().unwrap().change.as_ref().unwrap().diff_scroll;
    assert!(asked > page.app.answers.diff_at.get(), "the last page asked past the end");
    let bottom = page.text();
    page.press(KeyCode::Up);
    assert!(on_diff(&page), "still on the diff: {}", page.text());
    assert_ne!(page.text(), bottom, "the first Up after an overshoot moves");
}

/// A global file that could not be read says so on its own group; the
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
    let mut page = Page::served(
        with_hands(b, vec![change_hand(HAND, "Two files", 1)]),
        (120, 30),
        Profile::TrueColor,
        d,
    );
    page.enter();
    cursor_to(&mut page, "Global CROWN.md");
    if !page.text().contains("could not read global CROWN.md") {
        page.enter();
    }
    let text = page.text();
    assert_eq!(text.matches("could not read global CROWN.md").count(), 1, "{text}");
    assert!(text.contains("@@"), "the board's file diffs: {text}");
}

// ---------------------------------------------------------------- S5: undo

/// The QA lane applied, its answer delivered to the crown: what `u` undoes.
fn applied_hand(status: &str) -> Value {
    let mut hand = change_hand(HAND, REASON, 2);
    hand["status"] = json!(status);
    hand["responses"] = json!([{"kind":"applied","revision":1,"operation":uuid_n(9),"position":0,
        "queued_ms":1730973700000u64,
        "text":"Applied 6 of 7.\napplied: column QA after REVIEW; QA description work a second agent checks before DONE; QA requires_merge on; REVIEW on_merged QA; tier verifier (board); board crown instructions\nskipped: REVIEW free_worktree on"}]);
    hand
}

fn applied_page(status: &str, size: (u16, u16)) -> Page {
    let b = crowned();
    let p = built(&b, PLAYBOOK, &qa_changes(PLAYBOOK), REASON);
    let daemon = serving(Some(&p), PLAYBOOK);
    if let Some(Response::Proposal { revision, .. }) = daemon.proposal.borrow_mut().as_mut() {
        *revision = 2;
    }
    Page::served(with_hands(b, vec![applied_hand(status)]), size, Profile::TrueColor, daemon)
}

#[test]
fn dismiss_a_partial_apply_and_reopen_on_the_neighbor() {
    let mut page = applied_page("delivered", (80, 24));
    let neighbor = super::phase2_answers::question();
    let mut board = with_hands(crowned(), vec![applied_hand("delivered"), neighbor.clone()]);
    page.refresh(board.clone());
    assert!(page.text().contains("X dismiss (ends undo)"), "{}", page.text());
    page.press(KeyCode::Char('X'));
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
    let text = page.text();
    assert!(text.contains("dismissed by you") && text.contains("Applied 6 of 7."), "{text}");
    page.press(KeyCode::Esc);
    page.press(KeyCode::Char(' '));
    let rows = page.app.visit_hands(ulid_n(3));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, neighbor["id"].as_str().unwrap());
    select_hand_from_top(&mut page.app, 0);
    page.enter();
    assert!(page.app.answers.sheet.is_some());
}

#[test]
fn terminal_undelivered_proposals_dismiss_but_unknown_delivery_can_be_recovered() {
    for status in ["asker_unavailable", "stale"] {
        let mut page = applied_page(status, (80, 24));
        assert!(page.text().contains("undelivered"), "{}", page.text());
        page.enter();
        assert!(page.app.answers.sheet.is_none());
        page.press(KeyCode::Char('X'));
        assert_eq!(sent_of(&page, "dismiss_proposal").len(), 1);
    }
    let mut page = applied_page("delivery_unknown", (80, 24));
    page.press(KeyCode::Char('X'));
    assert!(sent_of(&page, "dismiss_proposal").is_empty());
    page.enter();
    assert!(page.text().contains("Resend"), "{}", page.text());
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

// ------------------------------------------------- S5: edit it yourself

/// The QA lane's page with its board `CROWN.md` group under the cursor.
fn on_the_doc() -> (Page, Proposal) {
    let (mut p, prop) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "Board CROWN.md");
    (p, prop)
}

fn editor_of(p: &Page) -> &crate::app::Editor {
    match &p.app.mode {
        crate::app::Mode::Editor(ed) => ed,
        other => panic!("no editor: {other:?}"),
    }
}

fn the_doc_key(prop: &Proposal) -> String {
    let i = prop
        .changes
        .iter()
        .position(|c| matches!(c.op, proposal::Op::CrownDoc { .. }))
        .expect("a CROWN.md change");
    prop.key(i)
}

/// D12: `e` on a proposed `CROWN.md` opens the file's own editor holding
/// the crown's text, bound to the file's rev; only that row offers it.
#[test]
fn e_opens_the_crowns_text_in_the_files_own_editor() {
    let (mut p, prop) = on_the_doc();
    assert!(footer(&p).contains("e edit it yourself"), "{}", footer(&p));
    p.press(KeyCode::Char('e'));
    let ed = editor_of(&p);
    assert_eq!(ed.body.as_str(), PROPOSED);
    assert_eq!(ed.opened_rev, doc_of(PLAYBOOK).rev, "the file's rev, not none");
    assert!(ed.seeded);
    assert_eq!(ed.from_proposal.as_ref().map(|f| f.key.clone()), Some(the_doc_key(&prop)));
    assert!(p.writes().iter().all(|w| w["cmd"] != "write_crown_doc"), "nothing saved yet");

    // Elsewhere on the sheet `e` does nothing.
    let (mut p, _) = qa_page((120, 30));
    p.enter();
    cursor_to(&mut p, "New tier verifier");
    assert!(!footer(&p).contains("edit it yourself"), "{}", footer(&p));
    p.press(KeyCode::Char('e'));
    assert!(!matches!(p.app.mode, crate::app::Mode::Editor(_)));
}

/// Saved as the crown wrote it: the change reads already so, no skip.
/// Saved with the person's own words: the change is skipped, so the rest
/// can still be applied.
#[test]
fn a_save_as_proposed_is_already_so_and_a_save_of_your_own_skips_it() {
    let (mut p, prop) = on_the_doc();
    p.press(KeyCode::Char('e'));
    p.key(KeyCode::Char('s'), KeyModifiers::CONTROL);
    let w = sent_of(&p, "write_crown_doc");
    assert_eq!(w.len(), 1, "{:?}", p.writes());
    assert_eq!(w[0]["expected_rev"], json!(doc_of(PLAYBOOK).rev.unwrap()));
    assert!(sent_of(&p, "set_proposal_skips").is_empty(), "already so: nothing to skip");

    let (mut p, prop2) = on_the_doc();
    assert_eq!(prop, prop2);
    p.press(KeyCode::Char('e'));
    p.typed(" mine");
    p.key(KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert_eq!(sent_of(&p, "write_crown_doc").len(), 1);
    let skips = sent_of(&p, "set_proposal_skips");
    assert_eq!(skips.len(), 1, "{:?}", p.writes());
    assert_eq!(skips[0]["skipped"], json!([the_doc_key(&prop)]));
    assert!(p.app.status.contains("skipped"), "{}", p.app.status);
}

/// Emptied and deleted (`^s ^s`) is the person's own text too.
#[test]
fn a_deleted_crown_md_from_e_skips_the_change() {
    let (mut p, prop) = on_the_doc();
    p.press(KeyCode::Char('e'));
    if let crate::app::Mode::Editor(ed) = &mut p.app.mode {
        ed.body = crate::text::TextArea::from_text("", mesimon_core::board::NOTE_MAX_BYTES);
    }
    p.key(KeyCode::Char('s'), KeyModifiers::CONTROL);
    p.key(KeyCode::Char('s'), KeyModifiers::CONTROL);
    let w = sent_of(&p, "write_crown_doc");
    assert_eq!(w.len(), 1, "{:?}", p.writes());
    assert_eq!(w[0]["text"], json!(""));
    assert_eq!(sent_of(&p, "set_proposal_skips")[0]["skipped"], json!([the_doc_key(&prop)]));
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
    // Skipped, the change marks nothing.
    let i = page
        .app
        .proposal_body(ulid_n(3), HAND)
        .map(|(p, _)| p.changes.len() - 1)
        .expect("the body is read");
    let mut entry = page.app.proposal_body(ulid_n(3), HAND).unwrap().0.clone();
    entry.set_skipped(i, true);
    page.app.remember_skips(ulid_n(3), HAND, &entry.skipped);
    assert!(!page.lines().iter().any(|l| l.contains("scout") && l.contains("proposed")));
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
    cursor_to(&mut page, "New tag QA");
    page.enter();
    assert!(page.text().contains("absent → QA"), "{}", page.text());
    golden_of("tag_review", &page);
    cursor_to(&mut page, "Apply");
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

#[test]
fn narrow_review_shows_removed_tail_and_edit_opens_the_current_file() {
    let head = "retained instruction\n".repeat(780);
    let tail = "Keep the staging rollback instructions here.";
    let original = format!("{head}archived note\n{tail}");
    let b = crowned();
    let base = proposal::rev_stamp(doc_of(&original).rev.unwrap());
    let p = built(&b, &original, &[json!({"crown_doc":"board","text":head,"base":base})], REASON);
    let mut page = page_for(b, &p, &original, (80, 24));
    page.enter();
    cursor_to(&mut page, "Board CROWN.md");
    if !page.text().contains("inline view ended") {
        page.enter();
    }
    assert!(page.text().contains("inline view ended"), "{}", page.text());
    assert!(footer(&page).contains("e edit current file"), "{}", footer(&page));
    assert!(page.text().contains(tail), "{}", page.text());
    page.press(KeyCode::Char('e'));
    assert_eq!(editor_of(&page).body.as_str(), original);
    assert!(page.text().contains("first 16 KiB inline"), "{}", page.text());
    if let crate::app::Mode::Editor(ed) = &mut page.app.mode {
        ed.body = crate::text::TextArea::from_text(
            &original.replace(tail, "Updated rollback."),
            mesimon_core::board::NOTE_MAX_BYTES,
        );
    }
    page.key(KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert_eq!(
        sent_of(&page, "write_crown_doc")[0]["text"],
        original.replace(tail, "Updated rollback.")
    );
}

#[test]
fn edit_rereads_and_refuses_a_playbook_that_outgrew_the_editor() {
    let original = "rule\n".repeat(3600);
    let b = crowned();
    let prop = built(&b, &original, &qa_changes(&original), REASON);
    let daemon = serving(Some(&prop), &original);
    let docs = daemon.docs.clone();
    let mut p = Page::served(
        with_hands(b, vec![change_hand(HAND, REASON, 1)]),
        (80, 24),
        Profile::TrueColor,
        daemon,
    );
    p.enter();
    cursor_to(&mut p, "Board CROWN.md");
    docs.borrow_mut()[0].1 = "rule\n".repeat(8200);
    p.press(KeyCode::Char('e'));
    assert!(!matches!(p.app.mode, crate::app::Mode::Editor(_)));
    assert!(p.app.status.contains("exceeds 32 KiB"), "{}", p.app.status);
    assert!(sent_of(&p, "write_crown_doc").is_empty());
}
