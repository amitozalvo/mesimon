//! A raised hand can always be read to the end (T-2164): full screen, alone
//! or in its conversation, at any size, every word its agent wrote comes on
//! screen with the keys the page names, and nothing there says `tab more`,
//! which goes back.
use super::hand_open::*;
use super::phase2_answers::*;
use super::*;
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
