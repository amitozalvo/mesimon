//! T-1884: a paired phone sees that a hand has detail on the board answer,
//! which never carries the body, and reads the words by `hand_text`.
use super::*;

fn detailed(by: &str, i: usize) -> Value {
    let detail = format!("{i}:{}", "d".repeat(4000));
    let bytes = detail.len() + "make trial".len();
    json!({"id":format!("h{i}"),"by":by,"at_ms":1000 + i,"reason":format!("Step {i}?"),
           "revision":1,"conversation":by,"status":"open",
           "ask":{"kind":"step","why":"Run it and say."},
           "detail":detail,"command":"make trial","detail_bytes":bytes})
}

#[test]
fn nine_detailed_hands_keep_the_board_answer_under_its_cap_and_carry_no_body() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    let by = format!("agent:{s}");
    seed(&mut d, t, json!((1..=9).map(|i| detailed(&by, i)).collect::<Vec<_>>()));
    let mut phone = Phone::connect(&mut d);
    assert!(phone.features.as_array().unwrap().contains(&json!("hand_text_v1")));
    let snapshot = phone
        .send(&mut d, json!({"op":"snapshot","hand_answers_v2":true,"proposal_decisions_v1":true}));
    let bytes = serde_json::to_string(&snapshot).unwrap().len();
    assert!(bytes <= 48 * 1024, "the board answer: {bytes} bytes");
    assert!(!snapshot.to_string().contains("dddd"), "no body on the board");
    assert!(!snapshot.to_string().contains("make trial"), "no command on the board");
    let rows = snapshot["tickets"][0]["person_hands"].as_array().unwrap();
    assert_eq!(rows.len(), 9, "{snapshot}");
    assert!(rows.iter().all(|r| r["has_detail"] == true), "{rows:?}");
    // Opened: the words, scrubbed, with the step's command.
    let read = phone.send(&mut d, json!({"op":"hand_text","ticket":t,"hand":"h3","revision":1}));
    assert_eq!(read["result"], "hand_text", "{read}");
    assert_eq!(read["detail"], format!("3:{}", "d".repeat(4000)));
    assert_eq!((read["command"].clone(), read["kept"].clone()), (json!("make trial"), json!(true)));
    for (hand, revision, refusal) in [("h3", 2, "Hand changed"), ("gone", 1, "Hand unavailable")] {
        let r = phone
            .send(&mut d, json!({"op":"hand_text","ticket":t,"hand":hand,"revision":revision}));
        assert_eq!(
            (r["result"].clone(), r["message"].clone()),
            (json!("rejected"), json!(refusal))
        );
    }
}

#[test]
fn an_older_phone_reads_a_detailed_hand_as_any_other() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    seed(&mut d, t, json!([detailed(&format!("agent:{s}"), 1)]));
    let mut phone = Phone::connect(&mut d);
    // A phone that never asks `hand_text` gets the hand's row and its
    // detail screen as before (a typed hand points at the terminal); the
    // body is on neither.
    let snapshot = phone.send(&mut d, json!({"op":"snapshot"}));
    let row = &snapshot["tickets"][0]["person_hands"][0];
    assert_eq!(row["id"], "h1", "{snapshot}");
    assert!(!snapshot.to_string().contains("dddd"), "{snapshot}");
    let detail = phone.send(&mut d, json!({"op":"hand_detail","ticket":t,"hand":"h1"}));
    assert!(!detail.to_string().contains("dddd"), "{detail}");
    assert!(!detail.to_string().contains("make trial"), "{detail}");
}

/// A read's words are no receipt (T-1884): what a status ask on the read's
/// command, or the same command sent again, answers from holds no body, so
/// a hand replaced without its detail never brings the old one back. A read
/// is asked again instead.
#[test]
fn a_hand_text_read_keeps_no_receipt() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    seed(&mut d, t, json!([detailed(&format!("agent:{s}"), 1)]));
    let mut phone = Phone::connect(&mut d);
    let read = phone.send(&mut d, json!({"op":"hand_text","ticket":t,"hand":"h1","revision":1}));
    assert_eq!(read["command"], "make trial", "{read}");
    let detail = phone.send(&mut d, json!({"op":"hand_detail","ticket":t,"hand":"h1"}));
    assert_eq!(detail["result"], "hand_state", "{detail}");
    let receipts = format!("{:?}", d.control.receipts);
    assert!(receipts.contains("Step 1?"), "other reads are kept as before: {receipts}");
    assert!(!receipts.contains("dddd") && !receipts.contains("make trial"), "{receipts}");
}
