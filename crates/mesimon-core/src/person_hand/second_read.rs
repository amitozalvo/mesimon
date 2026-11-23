use super::*;

#[test]
fn nine_openings_get_nine_ordered_banners_and_replays_or_rewords_get_none() {
    use crate::notify::Event;

    for words in [true, false] {
        let mut board = crate::board::Board::with_default_columns();
        let mut differ = Differ::default();
        let mut batch = Coalescer::default();
        let scan = |d: &mut Differ, b: &crate::board::Board| d.scan(b, true, Hush::default());
        assert!(scan(&mut differ, &board).is_empty());

        let asks: Vec<_> =
            (1..=9).map(|i| hand(&format!("id{i}"), &format!("Question {i}?"), 1000)).collect();
        board.tickets.push(ticket_with(&asks));
        let opened = scan(&mut differ, &board);
        assert_eq!(opened.len(), 9);
        for (i, event) in opened.into_iter().enumerate() {
            assert_eq!(event.hand, format!("id{}", i + 1));
            batch.offer(event.clone(), 0);
            batch.offer(event, 0);
        }
        assert!(scan(&mut differ, &board).is_empty());
        board.tickets[0].open_hands[3].reason = "New wording?".into();
        assert!(scan(&mut differ, &board).is_empty());
        let voice = Voice { board: "board", needs_you: Sound::Glass, done: Sound::Tink, words };
        for i in 1..=9 {
            let post = batch.due((i - 1) * WINDOW_MS, &voice, &|_| None).unwrap();
            let body =
                if words { format!("needs you ∙ Question {i}?") } else { "needs you".into() };
            assert_eq!((post.body, post.needs_you, post.sound), (body, true, Sound::Glass));
        }
        assert!(batch.due(9 * WINDOW_MS, &voice, &|_| None).is_none());

        let mut restarted = Differ::default();
        assert!(scan(&mut restarted, &board).is_empty());
        assert!(scan(&mut restarted, &board).is_empty());
        board.tickets[0].archived =
            Some(serde_json::from_value(json!({"at":"@2", "until":"@3"})).unwrap());
        assert!(scan(&mut restarted, &board).is_empty());
        board.tickets[0].archived = None;
        let returned: Vec<Event> = scan(&mut restarted, &board);
        assert_eq!(returned.len(), 9);
        assert_eq!((&returned[3].hand[..], &returned[3].why[..]), ("id4", "New wording?"));
    }
}

#[test]
fn a_snooze_reminder_quotes_the_current_hand_with_an_older_banner_still_queued() {
    let mut board = crate::board::Board::with_default_columns();
    let mut differ = Differ::default();
    let mut batch = Coalescer::default();
    let scan = |d: &mut Differ, q: &mut Coalescer, b: &crate::board::Board, now| {
        for event in d.scan(b, true, Hush::default()) {
            q.offer(event, now);
        }
    };
    scan(&mut differ, &mut batch, &board, 0);
    board.tickets.push(ticket_with(&[hand("a", "First?", 0), hand("b", "Original?", 0)]));
    scan(&mut differ, &mut batch, &board, 1);
    let voice = Voice { board: "board", needs_you: Sound::Glass, done: Sound::Tink, words: true };
    assert_eq!(batch.due(1, &voice, &|_| None).unwrap().body, "needs you ∙ First?");
    board.tickets[0].open_hands[1].reason = "Reworded?".into();
    scan(&mut differ, &mut batch, &board, 2);
    board.tickets[0].archived =
        Some(serde_json::from_value(json!({"at":"@2", "until":"@3"})).unwrap());
    scan(&mut differ, &mut batch, &board, 3);
    board.tickets[0].archived = None;
    scan(&mut differ, &mut batch, &board, 4);
    let mut reminders = Vec::new();
    for n in 1..=4 {
        if let Some(post) = batch.due(1 + n * WINDOW_MS, &voice, &|_| None) {
            reminders.push(post.body);
        }
    }
    assert!(reminders.iter().any(|s| s == "needs you ∙ Reworded?"), "{reminders:?}");
}
