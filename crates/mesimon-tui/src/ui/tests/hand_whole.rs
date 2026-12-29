//! A raised hand can always be read to the end (T-2164): full screen, alone
//! or in its conversation, at any size, every word its agent wrote comes on
//! screen with the keys the page names, and nothing there says `tab more`,
//! which goes back.
use super::hand_open::{mouse, *};
use super::phase2_answers::*;
use super::*;
use ratatui::crossterm::event::{MouseButton, MouseEventKind};
use std::collections::BTreeSet;

/// `n` words no other text here holds, short enough for any row.
fn marks(lead: &str, n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("{lead}{i:02}")).collect()
}

/// A decision of `n` long choices: its hand, and every word it says.
fn wordy(n: usize, detail: usize) -> (serde_json::Value, Vec<String>) {
    let (title, why) = (marks("t", 60), marks("w", 150));
    let options: Vec<Vec<String>> = (1..=n).map(|i| marks(&format!("o{i}x"), 40)).collect();
    let said = |words: &[String]| words.join(" ");
    let choices: Vec<String> = options.iter().map(|o| said(o)).collect();
    let ask = json!({"kind":"decision","why":said(&why),"options":choices});
    let mut h = hand("w", &said(&title), ask, 1730973600000);
    if detail > 0 {
        h["detail_bytes"] = json!(detail);
    }
    (h, [title, why].into_iter().chain(options).flatten().collect())
}

/// From the smallest terminal mesimon draws in.
const SIZES: [(u16, u16); 6] = [(60, 20), (80, 20), (80, 24), (100, 30), (120, 40), (200, 50)];

/// The words on screen, a word a table or a fence broke aside.
fn seen(lines: &[String], into: &mut BTreeSet<String>) {
    for l in lines {
        into.extend(l.split_whitespace().map(str::to_string));
    }
}

/// Reads the open hand as a person does: `j` down its words to their end,
/// then the arrow down its choices.
fn read(p: &mut Page) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for key in [KeyCode::Char('j'), KeyCode::Down] {
        let mut last = Vec::new();
        for _ in 0..200 {
            let lines = p.lines();
            let same = lines == last;
            seen(&lines, &mut out);
            last = lines;
            // `j` where nothing scrolls chooses, as the arrow does.
            if same {
                break;
            }
            p.press(key);
        }
    }
    out
}

#[test]
fn every_word_of_a_full_screen_hand_comes_on_screen() {
    let detail_words = marks("d", 60);
    let detail = format!("```\n{}\n```\nLASTLINE", detail_words.join(" "));
    for size in SIZES {
        for n in [2, 5, 9] {
            for detailed in [false, true] {
                for alone in [true, false] {
                    let case = format!("{size:?}, {n} choices, detail {detailed}, alone {alone}");
                    let (h, mut words) = wordy(n, if detailed { detail.len() } else { 0 });
                    let daemon = Daemon::default();
                    if detailed {
                        words.extend(detail_words.clone());
                        words.push("LASTLINE".into());
                        let text = ("w".into(), detail.clone(), String::new(), true);
                        daemon.texts.borrow_mut().push(text);
                    }
                    set_clock(0);
                    let mut p = Page::served(snapshot(vec![h]), size, Profile::TrueColor, daemon);
                    p.app.now = now;
                    p.frame();
                    if alone {
                        onto_whole_screen(&mut p);
                    } else {
                        p.press(KeyCode::Tab);
                        settle(&p, 1000);
                        p.enter();
                    }
                    let lines = settle(&p, 3000);
                    assert_eq!(p.app.hand_full(), alone, "{case}");
                    assert!(p.app.sheet_hand().is_some(), "{case}");
                    assert!(!holds(&lines, "tab more"), "{case}:\n{}", lines.join("\n"));
                    let first = lines.join("\n");
                    let got = read(&mut p);
                    let lost: Vec<_> = words.iter().filter(|w| !got.contains(*w)).collect();
                    assert!(lost.is_empty(), "{case}: {lost:?}\n{first}");
                    p.untouched();
                }
            }
        }
    }
}

/// The choice Enter sends is on screen wherever the words are scrolled to.
#[test]
fn the_chosen_row_stays_on_screen_while_the_words_scroll() {
    for size in [(80, 20), (80, 24)] {
        let (h, _) = wordy(9, 0);
        set_clock(0);
        let mut p = Page::served(snapshot(vec![h]), size, Profile::TrueColor, Daemon::default());
        p.app.now = now;
        p.frame();
        onto_whole_screen(&mut p);
        settle(&p, 1000);
        for i in 1..=9 {
            for _ in 0..3 {
                let lines = p.lines();
                assert!(holds(&lines, &format!("❯ {i}  o{i}x01")), "{size:?} {i}: {lines:#?}");
                p.press(KeyCode::Char('j'));
            }
            p.press(KeyCode::Down);
        }
    }
}

/// A two-choice decision on the whole screen, or in its conversation, its
/// detail `text`.
fn with_detail(text: &str, size: (u16, u16), alone: bool) -> Page {
    let mut h = wordy(2, text.len()).0;
    h["ask"]["why"] = json!("It is the file the printer sent.");
    h["ask"]["options"] = json!(["Send it", "Wait"]);
    h["reason"] = json!("Send this file?");
    let daemon = Daemon::default();
    daemon.texts.borrow_mut().push(("w".into(), text.into(), String::new(), true));
    set_clock(0);
    let mut p = Page::served(snapshot(vec![h]), size, Profile::TrueColor, daemon);
    p.app.now = now;
    p.frame();
    if alone {
        onto_whole_screen(&mut p);
    } else {
        p.press(KeyCode::Tab);
        settle(&p, 1000);
        p.enter();
    }
    settle(&p, 3000);
    p
}

/// What a drag from `a` to `b` leaves in the clipboard.
fn drag(p: &mut Page, a: (u16, u16), b: (u16, u16)) -> String {
    mouse(p, MouseEventKind::Down(MouseButton::Left), a);
    p.frame();
    mouse(p, MouseEventKind::Drag(MouseButton::Left), b);
    p.frame();
    mouse(p, MouseEventKind::Up(MouseButton::Left), b);
    crate::clipboard::COPIED.with(|c| c.borrow().last().cloned()).unwrap()
}

/// The rows on screen whose words `is` knows: each one's first and last cell.
fn rows_where(p: &Page, is: impl Fn(&str) -> bool) -> Vec<((u16, u16), (u16, u16))> {
    let found = p.lines().into_iter().enumerate().filter(|(_, l)| is(l.trim()));
    found
        .map(|(y, l)| {
            let from = l.chars().take_while(|c| *c == ' ').count() as u16;
            let to = l.trim_end().chars().count() as u16 - 1;
            ((from, y as u16), (to, y as u16))
        })
        .collect()
}

/// A line of code taller than its window is copied whole by a drag over its
/// rows on screen, wherever it is scrolled to; a smaller drag copies what it
/// covered.
#[test]
fn a_line_of_code_past_the_window_is_copied_whole() {
    let line = format!("{{\"data\":\"{}\",\"tail\":\"LAST\"}}", "z".repeat(700));
    assert_eq!(line.len(), 725);
    let code = |l: &str| l.starts_with("{\"data\"") || l.contains("zzz") || l.ends_with("\"}");
    for size in [(60, 20), (80, 24)] {
        for alone in [true, false] {
            let mut p = with_detail(&format!("```json\n{line}\n```"), size, alone);
            let (mut stops, mut last) = (0, Vec::new());
            while p.lines() != last {
                last = p.lines();
                let rows = rows_where(&p, code);
                if let (Some(&(a, _)), Some(&(_, b))) = (rows.first(), rows.last()) {
                    let case = format!("{size:?} alone {alone}: {last:#?}");
                    assert_eq!(drag(&mut p, a, b), line, "{case}");
                    assert_eq!(drag(&mut p, b, a), line, "upwards, {case}");
                    stops += 1;
                }
                if let [_, (a, b), _, ..] = rows[..] {
                    let part = drag(&mut p, (a.0 + 1, a.1), (b.0 - 1, b.1));
                    assert_eq!(part, "z".repeat((b.0 - a.0 - 1) as usize), "{size:?}");
                }
                p.press(KeyCode::Char('j'));
            }
            // The smallest window never holds the line; the other does.
            assert!(stops > if size.1 == 20 { 3 } else { 0 }, "{size:?}: {stops} stops");
            p.untouched();
        }
    }
}

/// A fence of several lines copies as written, each line apart, whichever
/// of them wrapped; part of it copies as that part.
#[test]
fn a_fence_of_several_lines_copies_each_apart() {
    let long = format!("let sheet = \"{}\";", "ab  cd ".repeat(12).trim_end());
    let text = format!("```\nfn main() {{\n    {long}\n    print(sheet);\n}}\n```");
    let mut p = with_detail(&text, (80, 40), true);
    let at = |p: &Page, w: &str| rows_where(p, |l| l.starts_with(w))[0];
    let (head, sheet, print) = (at(&p, "fn main"), at(&p, "let sheet"), at(&p, "print("));
    let whole = format!("fn main() {{\n    {long}\n    print(sheet);");
    assert_eq!(drag(&mut p, head.0, print.1), whole);
    // From inside the first line to inside the last.
    let some = format!("main() {{\n    {long}\n    print");
    assert_eq!(drag(&mut p, (head.0 .0 + 3, head.0 .1), (print.0 .0 + 4, print.0 .1)), some);
    // One row of the wrapped line: what is drawn on it.
    let row = p.lines()[sheet.0 .1 as usize].trim().to_string();
    assert!(long.starts_with(&row) && row.len() < long.len(), "{row}");
    assert_eq!(drag(&mut p, sheet.0, sheet.1).trim(), row);
    p.untouched();
}
