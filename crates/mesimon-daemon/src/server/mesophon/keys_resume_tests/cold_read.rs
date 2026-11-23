use super::*;

#[test]
fn paired_lower_reports_a_failed_ticket_save() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    seed(&mut d, t, json!([{"id":"h1","by":format!("agent:{s}"),"at_ms":1000,"reason":"When?"}]));
    let mut phone = Phone::connect(&mut d);
    let file = store::ticket_path(&d.paths, "T-1");
    // Deny this one atomic replacement. The directory at the staging name
    // leaves the real ticket readable, even under an elevated test runner.
    std::fs::create_dir(file.with_extension("tmp")).unwrap();
    let reply = phone.send(&mut d, select(t, "h1"));
    let durable = store::load(&d.paths).unwrap();
    assert_eq!(durable.board.ticket(t).unwrap().open_hands[0].id, "h1");
    assert_eq!(
        reply["result"], "rejected",
        "the phone received {reply} while h1 was still on disk"
    );
    assert_eq!(d.board.ticket(t).unwrap().open_hands[0].id, "h1");
}

#[test]
fn paired_lower_preserves_the_raise_order_of_simultaneous_rows() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    let by = format!("agent:{s}");
    seed(
        &mut d,
        t,
        json!([
            {"id":"first","by":by,"at_ms":1000,"reason":"When?"},
            {"id":"second","by":by,"at_ms":1000,"reason":"Where?"}
        ]),
    );
    let mut phone = Phone::connect(&mut d);
    assert_eq!(phone.send(&mut d, select(t, "first"))["result"], "edited");
    let snap = phone.send(&mut d, json!({"op":"snapshot"}));
    let rows = snap["tickets"][0]["agent"]["hands"].as_array().unwrap();
    assert_eq!(
        rows.iter().map(|h| h["id"].as_str().unwrap()).collect::<Vec<_>>(),
        ["first", "second"]
    );
}

#[path = "second_read.rs"]
mod second_read;
