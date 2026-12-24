//! Remote Control's pages (T-2071): what each key does, what follows by
//! itself, and what an Enter must never do.
use super::super::remote::{pasted_words, Ended, Page, Remote, RemoteFrom, RemoteRow};
use super::*;
use mesimon_core::assistant::{Offer, Row, Stage, Switch, Switches};
use mesimon_core::mesophon::{Device, Info};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

thread_local!(static CLOCK: Cell<u64> = const { Cell::new(0) });

struct Bench {
    app: App,
    sent: Rc<RefCell<Vec<String>>>,
    /// The fake daemon's own state: what the relay or a phone changes.
    daemon: Rc<RefCell<Info>>,
}

/// Online and on for this board, with nothing connected and nothing to offer.
fn online() -> Info {
    Info {
        enabled: true,
        connected: true,
        origin: "https://relay.example:8444".into(),
        shelf: Some(true),
        assistant_offers_known: Some(true),
        ..Default::default()
    }
}

fn row(grant: &str, name: &str, stage: Stage) -> Row {
    let waits = stage == Stage::Waiting;
    Row {
        grant: grant.into(),
        name: name.into(),
        stage,
        switches: Switches::AT_CONNECT,
        word_lens: if waits { vec![5, 5, 5] } else { Vec::new() },
        tries_left: waits.then_some(5),
        ..Default::default()
    }
}

fn offer(connection: &str, name: &str) -> Offer {
    Offer {
        connection: connection.into(),
        name: name.into(),
        boards: vec!["mesimon".into()],
        ..Default::default()
    }
}

impl Bench {
    /// Remote Control opened from the menu, signed in, over `info`.
    fn new(info: Info) -> Self {
        Self::with(info, true)
    }

    fn with(info: Info, signed_in: bool) -> Self {
        CLOCK.set(1_000_000_000);
        let daemon = Rc::new(RefCell::new(info.clone()));
        let (mut app, sent) = App::for_test_with(board_three_columns(), theme(), |fake| {
            fake.mesophon = Some(daemon.clone());
        });
        app.now = || CLOCK.get();
        app.mesophon_available = true;
        app.teams = false;
        if signed_in {
            app.team.device = shared_team_fixture().device;
        }
        app.dispatch(Verb::Sharing, Key::Enter, Scope::Menu, &app.ctx()).unwrap();
        assert_eq!(app.remote().expect("Remote Control").page, Page::Home);
        Self { app, sent, daemon }
    }

    /// `ms` later, the daemon's snapshot in hand.
    fn pass(&mut self, ms: u64) {
        CLOCK.set(CLOCK.get() + ms);
        let info = self.daemon.borrow().clone();
        self.app.set_control(info);
        self.app.remote_tick();
    }

    fn key(&mut self, code: KeyCode) {
        self.app.handle_key(code, KeyModifiers::NONE).unwrap();
    }

    fn enter(&mut self) {
        self.key(KeyCode::Enter);
    }

    fn typed(&mut self, text: &str) {
        for c in text.chars() {
            self.key(KeyCode::Char(c));
        }
    }

    /// The cursor walked onto `want`.
    fn onto(&mut self, want: RemoteRow) {
        for _ in 0..20 {
            self.key(KeyCode::Up);
        }
        for _ in 0..20 {
            if self.remote().cursor.as_ref() != Some(&want) {
                self.key(KeyCode::Down);
            }
        }
        assert_eq!(self.remote().cursor, Some(want));
    }

    fn remote(&self) -> &Remote {
        self.app.remote().expect("Remote Control")
    }

    fn page(&self) -> Page {
        self.remote().page.clone()
    }

    fn count(&self, what: &str) -> usize {
        self.sent.borrow().iter().filter(|s| s.contains(what)).count()
    }

    fn words(&self) -> String {
        let v = self.app.remote_view();
        format!("{:?}{:?}", v.lines, v.foot)
    }

    /// The one press made on the page that is up, and refused by the relay
    /// after its answer.
    fn refused(&mut self, connection: &str, words: &str) {
        let offers = std::mem::take(&mut self.daemon.borrow_mut().assistant_offers);
        self.enter();
        {
            let mut d = self.daemon.borrow_mut();
            d.assistant_offers = offers;
            d.assistant_attach_refusal = Some(words.into());
            d.assistant_attach_refused = Some(connection.into());
        }
        self.pass(600);
    }

    /// The page with the three words of a new assistant, by the whole road.
    fn at_the_words() -> Self {
        let mut b = Bench::new(online());
        b.onto(RemoteRow::ConnectAssistant);
        b.enter();
        b.daemon.borrow_mut().assistants.push(row("g1", "Claude", Stage::Waiting));
        b.pass(1_000);
        assert_eq!(b.page(), Page::Words("g1".into()));
        b.pass(1_000);
        b
    }
}

/// The menu row opens Remote Control at once while board sharing is held,
/// the sharing dialog's row opens it while it is not, and Esc goes back to
/// whichever it was. The Teams dialog keeps its own rows.
#[test]
fn it_opens_from_the_menu_or_the_sharing_dialog_and_esc_goes_back() {
    let mut b = Bench::new(online());
    b.key(KeyCode::Esc);
    assert_eq!(b.app.mode, Mode::Menu { idx: b.app.menu_row(Verb::Sharing) });
    b.app.teams = true;
    b.app.dispatch(Verb::Sharing, Key::Enter, Scope::Menu, &b.app.ctx()).unwrap();
    let rows = b.app.sharing_rows();
    assert!(rows.contains(&SharingRow::Publish) && rows.contains(&SharingRow::Account));
    let door = rows.iter().position(|r| *r == SharingRow::RemoteControl).unwrap();
    b.app.mode = Mode::Sharing { idx: door, editing: None, armed: false };
    b.enter();
    assert_eq!(b.page(), Page::Home);
    b.key(KeyCode::Esc);
    assert_eq!(b.app.mode, Mode::Sharing { idx: door, editing: None, armed: false });
    b.app.mesophon_available = false;
    assert!(!b.app.sharing_rows().contains(&SharingRow::RemoteControl));
}

/// Picking a choice is the consent: signed out it goes through the sign-in
/// and on by itself, and Remote Control turns on for this board then and
/// not before.
#[test]
fn a_choice_signs_in_turns_on_and_goes_on() {
    let mut b = Bench::with(Info { enabled: false, ..online() }, false);
    b.app.team_relay_draft = "relay.example".into();
    b.app.team_name_draft = String::new();
    b.enter();
    assert!(matches!(b.page(), Page::Account(Some(_))));
    assert_eq!(b.remote().cursor, Some(RemoteRow::Name), "what is missing comes first");
    b.typed("Dana");
    b.onto(RemoteRow::SignIn);
    b.enter();
    assert!(b.count("TeamSignIn") == 1 && b.count("Dana") == 1, "{:?}", b.sent.borrow());
    assert_eq!(b.count("Enable"), 0, "not before the sign-in");
    b.app.team.device = shared_team_fixture().device;
    b.pass(100);
    assert_eq!(b.count("action: Enable"), 1);
    assert_eq!(b.page(), Page::Phone);
    // The Enter still on its way does not open the next page.
    b.enter();
    assert_eq!(b.page(), Page::Phone);
    b.pass(600);
    b.enter();
    assert_eq!(b.page(), Page::Qr);
    assert_eq!(b.count("action: Pair"), 1);
    b.key(KeyCode::Esc);
    b.key(KeyCode::Esc);
    assert_eq!(b.page(), Page::Home, "the sign-in is not a page to go back to");
}

/// A key the relay refused is said in plain words over the same key, which
/// is never drawn.
#[test]
fn a_refused_license_key_is_said_under_it() {
    let mut b = Bench::with(Info { enabled: false, ..online() }, false);
    b.app.team_relay_draft = mesimon_core::team::HOSTED_RELAY.into();
    b.app.team_name_draft = "Dana".into();
    b.enter();
    assert_eq!(b.remote().cursor, Some(RemoteRow::Key));
    b.app.on_paste("MSMN-SECRET").unwrap();
    assert!(!b.words().contains("MSMN-SECRET"));
    b.enter();
    assert_eq!(b.count("MSMN-SECRET"), 1);
    b.app.team.error = Some("signing in: that license key is unknown, used up or expired".into());
    assert!(b.words().contains("That key wasn't accepted. Check it and try again."));
    assert_eq!(b.app.team_code_draft, "MSMN-SECRET", "kept to be corrected");
}

/// The phone's page follows the phone: a code at once, a new one when it
/// ran out, and the good news when a phone used it.
#[test]
fn the_qr_page_follows_the_phone() {
    let mut b = Bench::new(online());
    b.enter();
    b.enter();
    assert_eq!((b.page(), b.count("action: Pair")), (Page::Qr, 1));
    let now = CLOCK.get();
    b.daemon.borrow_mut().code_until_ms = Some(now + 60_000);
    b.pass(30_000);
    assert_eq!(b.count("action: Pair"), 1, "one code while it lives");
    b.pass(31_000);
    assert_eq!(b.count("action: Pair"), 2, "a new one when it ran out");
    let phone = Device { grant: "p1".into(), name: "Dana's iPhone".into(), here: true };
    b.daemon.borrow_mut().devices.push(phone);
    b.pass(6_000);
    assert_eq!(b.page(), Page::Paired("p1".into()));
    assert!(b.words().contains("Dana's iPhone is ready"));
    b.enter();
    assert!(matches!(b.page(), Page::Paired(_)), "an Enter already on its way");
    b.pass(600);
    b.enter();
    assert_eq!(b.page(), Page::Home);
}

/// No code is asked for before the daemon knows what this Mac has: the code
/// page never stands for a moment in front of the one press.
#[test]
fn no_code_is_made_before_the_offers_are_known() {
    let info = Info { connected: false, assistant_offers_known: Some(false), ..online() };
    let mut b = Bench::new(info);
    b.onto(RemoteRow::ConnectAssistant);
    b.enter();
    assert_eq!(b.page(), Page::Joining);
    b.daemon.borrow_mut().connected = true;
    b.pass(1_000);
    assert_eq!((b.page(), b.count("AssistantPair")), (Page::Joining, 0), "online, and unknown");
    {
        let mut d = b.daemon.borrow_mut();
        d.assistant_offers_known = Some(true);
        d.assistant_offers = vec![offer("c1", "Claude")];
    }
    b.pass(1_000);
    assert!(matches!(b.page(), Page::Attach(_)), "{:?}", b.page());
    assert_eq!(b.count("AssistantPair"), 0);
    // The quiet way past it makes one.
    b.pass(600);
    b.onto(RemoteRow::WithCode);
    b.enter();
    assert_eq!((b.page(), b.count("AssistantPair")), (Page::Code(None), 1));
}

/// One press turns it on with the switches on screen, notes on and nothing
/// else, and ends on its own page with the cursor off every switch.
#[test]
fn one_press_takes_the_switches_on_screen() {
    let mut b = Bench::new(Info { assistant_offers: vec![offer("c1", "Claude")], ..online() });
    assert_eq!(b.remote().cursor, Some(RemoteRow::ConnectAssistant), "where the one press is");
    b.enter();
    assert_eq!(b.remote().cursor, Some(RemoteRow::TurnOn));
    b.onto(RemoteRow::Draft(Switch::Offline));
    b.enter();
    b.onto(RemoteRow::TurnOn);
    b.enter();
    let ask = b.sent.borrow().iter().find(|s| s.contains("AssistantAttach")).cloned().unwrap();
    assert!(ask.contains("\"c1\""), "{ask}");
    assert!(ask.contains("notes: true") && ask.contains("offline: true"), "{ask}");
    assert!(ask.contains("starts: false") && ask.contains("hands: false"), "{ask}");
    b.pass(100);
    assert_eq!(b.page(), Page::Access { grant: "c1".into(), fresh: true });
    assert_eq!(b.remote().cursor, Some(RemoteRow::TryIt));
    b.pass(600);
    b.key(KeyCode::Esc);
    assert_eq!(b.page(), Page::Home);
}

/// Each refusal of the one press reads in its own words, right there, and
/// only a dead connection leads to a code.
#[test]
fn every_refusal_of_the_one_press_is_said_where_it_was_pressed() {
    for words in [
        "Claude's connection holds 8 boards, the most one can. Disconnect it from a board first.",
        "the relay did not answer; try again",
        "connect Remote Control to its relay first",
        "Claude's connection was only just turned on for its other board. Try again later, or \
         connect it with a code.",
        "too many tries in a minute; wait and try again",
        "This relay turns an assistant on with a code only.",
        "the relay has not taken this board yet; try again in a moment",
        "another assistant is being turned on here; try again in a moment",
        "Claude's connection is no longer live. Connect it again with a code.",
    ] {
        let mut b = Bench::new(Info { assistant_offers: vec![offer("c1", "Claude")], ..online() });
        b.enter();
        b.refused("c1", words);
        let shown = b.words();
        let first = words.split_inclusive(". ").next().unwrap().trim();
        assert!(shown.contains(&first[..first.len().min(60)]), "{words}: {shown}");
        let dead = words.contains("no longer live");
        assert_eq!(shown.contains("Nothing to redo"), !dead, "{shown}");
        assert_eq!(b.app.ctx().remote_enter, if dead { "connect" } else { "try again" });
        b.pass(600);
        b.enter();
        let (codes, presses) = (b.count("AssistantPair"), b.count("AssistantAttach"));
        assert_eq!((codes, presses), if dead { (1, 1) } else { (0, 2) }, "{words}");
    }
    // The sixth: it is here already, and its page says so.
    let mut b = Bench::new(Info {
        assistants: vec![row("g1", "Claude", Stage::Active)],
        assistant_offers: vec![offer("c1", "Claude")],
        ..online()
    });
    b.onto(RemoteRow::Assistants);
    b.enter();
    b.onto(RemoteRow::ConnectAssistant);
    b.enter();
    b.enter();
    assert_eq!(b.page(), Page::Access { grant: "g1".into(), fresh: false });
    assert!(b.words().contains("already on this board"));
}

/// A board an assistant cannot connect to says so on the row, which takes
/// no cursor.
#[test]
fn a_shared_board_holds_the_assistant_row() {
    let hold = "This board is linked to another computer or shared with a team. An assistant \
                connects only to a board on one Mac.";
    let mut b = Bench::new(Info { assistant_hold: Some(hold.into()), ..online() });
    assert!(b.words().contains("An assistant connects only to a board on one Mac."));
    b.key(KeyCode::Down);
    assert_eq!(b.remote().cursor, Some(RemoteRow::SetUpPhone));
}

/// The code a new assistant is given carries notes on and nothing else, is
/// there at once, and the words' page opens by itself.
#[test]
fn the_code_is_live_at_once_and_starts_from_notes_alone() {
    let mut b = Bench::new(online());
    b.onto(RemoteRow::ConnectAssistant);
    b.enter();
    assert_eq!(b.page(), Page::Code(None));
    let ask = b.sent.borrow().iter().find(|s| s.contains("AssistantPair")).cloned().unwrap();
    assert!(ask.contains("notes: true"), "{ask}");
    assert_eq!(ask.matches(": true").count(), 1, "{ask}");
    assert!(b.words().contains("https://relay.example:8444/mcp"), "the relay's own address");
    assert!(b.words().contains("ASSIST-AAAA-BBBB"));
    b.key(KeyCode::Right);
    assert!(b.words().contains("In ChatGPT on the web"));
    b.key(KeyCode::Left);
    assert!(b.words().contains("In Claude: Customize"));
}

/// What a saved grant from before says stands: a grant with no switches on
/// has none on, whatever a new one starts with.
#[test]
fn an_older_grant_keeps_its_notes_off() {
    let old: Row =
        serde_json::from_str(r#"{"grant":"g1","name":"Claude","stage":"active","switches":{}}"#)
            .unwrap();
    assert_eq!(old.switches, Switches::default());
    let mut b = Bench::new(Info { assistants: vec![old], ..online() });
    b.onto(RemoteRow::Assistants);
    b.enter();
    b.enter();
    b.onto(RemoteRow::Allow(Switch::Notes));
    assert_eq!(b.app.ctx().remote_enter, "turn on");
    b.enter();
    assert_eq!(b.count("AssistantSwitch"), 1);
    assert!(b.app.control.assistants[0].switches.notes);
}

/// The words are taken only whole: letters fill the places, Enter does
/// nothing before the fifteenth, and nothing sends them by itself.
#[test]
fn the_words_are_sent_only_whole() {
    let mut b = Bench::at_the_words();
    b.typed("Amber otter ced");
    b.enter();
    assert_eq!(b.count("AssistantConfirm"), 0);
    assert_eq!(b.remote().pin.as_deref(), Some("amberotterced"));
    b.typed("x");
    b.key(KeyCode::Backspace);
    b.typed("ar more");
    assert_eq!(b.remote().pin.as_deref(), Some("amberottercedar"), "no sixteenth");
    assert_eq!(b.count("AssistantConfirm"), 0, "never by itself");
    b.enter();
    assert_eq!(b.count("amber otter cedar"), 1);
    assert_eq!(b.page(), Page::Access { grant: "g1".into(), fresh: true });
}

/// Every way three words are copied fills the places, and nothing else does.
#[test]
fn a_paste_is_three_words_or_nothing() {
    for text in [
        "amber otter cedar",
        "  Amber  OTTER\tcedar \n",
        "amber-otter-cedar",
        "amber - otter - cedar",
        "amber, otter, cedar.",
        "amber\notter\r\ncedar",
        "amberottercedar",
    ] {
        assert_eq!(pasted_words(text).as_deref(), Some("amberottercedar"), "{text:?}");
    }
    for text in [
        "",
        "amber otter",
        "amber otter cedar birch",
        "the words are amber otter cedar",
        "amber otter c3dar",
        "amber/otter/cedar",
        "ámber otter cedar",
    ] {
        assert_eq!(pasted_words(text), None, "{text:?}");
    }
    let mut b = Bench::at_the_words();
    b.typed("am");
    b.app.on_paste("see: amber otter cedar").unwrap();
    assert_eq!(b.remote().pin.as_deref(), Some("am"), "what was typed stands");
    assert!(b.words().contains("Paste only the three words"));
    b.app.on_paste("amber otter cedar").unwrap();
    assert_eq!(b.remote().pin.as_deref(), Some("amberottercedar"));
    assert_eq!(b.count("AssistantConfirm"), 0, "a paste sends nothing");
}

/// Words of other lengths, or a daemon that does not say, take a plain
/// field: the fifteen places would refuse the right words.
#[test]
fn words_of_other_lengths_take_a_plain_field() {
    for lens in [vec![], vec![5, 5], vec![5, 6, 5]] {
        let mut b = Bench::new(online());
        b.onto(RemoteRow::ConnectAssistant);
        b.enter();
        let waiting = Row { word_lens: lens, ..row("g1", "Claude", Stage::Waiting) };
        b.daemon.borrow_mut().assistants.push(waiting);
        b.pass(1_000);
        b.pass(1_000);
        assert!(b.remote().pin.is_none() && b.app.text_field());
        b.enter();
        assert_eq!(b.count("AssistantConfirm"), 0, "nothing typed");
        b.typed("amber otter cedar");
        b.enter();
        assert_eq!(b.count("amber otter cedar"), 1);
        assert!(matches!(b.page(), Page::Access { fresh: true, .. }));
    }
}

/// A wrong try says how many are left, and the fifth ends in a new code
/// that says why; one that ran out says that instead.
#[test]
fn wrong_words_count_down_and_end_in_a_new_code() {
    let mut b = Bench::at_the_words();
    for left in ["4 tries", "3 tries", "2 tries", "1 try"] {
        b.typed("aaaaabbbbbccccc");
        b.enter();
        assert!(b.words().contains(&format!("{left} left.")), "{}", b.words());
        assert_eq!(b.remote().pin.as_deref(), Some(""), "empty for the next");
    }
    b.typed("aaaaabbbbbccccc");
    b.enter();
    assert_eq!(b.page(), Page::Code(Some(Ended::WrongWords("Claude".into()))));
    let mut b = Bench::at_the_words();
    b.daemon.borrow_mut().assistants.clear();
    b.pass(1_000);
    assert_eq!(b.page(), Page::Code(Some(Ended::OutOfTime("Claude".into()))));
}

/// `?` says why, and `↑` copies what to ask for the words with; both stay
/// out of the places.
#[test]
fn the_words_page_explains_and_copies() {
    let mut b = Bench::at_the_words();
    b.key(KeyCode::Char('?'));
    assert!(b.words().contains("Never type words that"));
    b.key(KeyCode::Char('?'));
    assert!(!b.words().contains("Never type words that"));
    b.key(KeyCode::Up);
    assert!(b.app.status.contains("the question"), "{}", b.app.status);
    assert_eq!(b.remote().pin.as_deref(), Some(""));
}

/// Disconnecting takes two presses on one row: any motion takes the first
/// back, and Esc keeps it and stays.
#[test]
fn a_disconnect_takes_two_presses_on_the_same_row() {
    let mut claude = row("g1", "Claude", Stage::Active);
    claude.also = Some(vec!["mesimon".into(), "acme-api".into()]);
    let mut b = Bench::new(Info { assistants: vec![claude], ..online() });
    b.onto(RemoteRow::Assistants);
    b.enter();
    b.enter();
    b.onto(RemoteRow::Disconnect);
    b.enter();
    assert!(b.words().contains("Claude stays on for mesimon and acme-api."));
    b.key(KeyCode::Esc);
    assert!(!b.remote().armed && matches!(b.page(), Page::Access { .. }));
    b.enter();
    b.key(KeyCode::Up);
    b.key(KeyCode::Down);
    b.enter();
    assert_eq!(b.count("AssistantRevoke"), 0);
    b.enter();
    assert_eq!(b.count("AssistantRevoke"), 1);
    assert_eq!(b.page(), Page::Assistants);
}

/// "Its last board" is said only when the daemon says so: a daemon that
/// cannot tell claims neither.
#[test]
fn the_last_board_is_never_guessed() {
    for (also, says) in [(Some(vec![]), true), (None, false)] {
        let claude = Row { also, ..row("g1", "Claude", Stage::Active) };
        let mut b = Bench::new(Info { assistants: vec![claude], ..online() });
        b.onto(RemoteRow::Assistants);
        b.enter();
        b.enter();
        b.onto(RemoteRow::Disconnect);
        b.enter();
        assert_eq!(b.words().contains("its last board"), says, "{}", b.words());
    }
}

/// A phone gone from under the cursor hands it to its neighbour disarmed,
/// and the Enter that was meant for the first does nothing.
#[test]
fn a_row_that_goes_away_is_not_the_next_ones_enter() {
    let phone = |g: &str| Device { grant: g.into(), name: format!("Phone {g}"), here: false };
    let mut b = Bench::new(Info { devices: vec![phone("a"), phone("b")], ..online() });
    b.onto(RemoteRow::Phones);
    b.enter();
    assert_eq!(b.remote().cursor, Some(RemoteRow::Device("a".into())));
    b.enter();
    assert!(b.remote().armed);
    b.daemon.borrow_mut().devices.remove(0);
    b.pass(100);
    assert_eq!(b.remote().cursor, Some(RemoteRow::Device("b".into())));
    assert!(!b.remote().armed);
    b.enter();
    assert!(!b.remote().armed, "the Enter was the other phone's");
    b.enter();
    b.enter();
    assert_eq!(b.count("action: Revoke"), 1);
    assert_eq!(b.count("grant: \"b\""), 1);
}

/// On with nothing connected, one key turns it off again; with something
/// connected it is a row that asks twice.
#[test]
fn turning_it_off() {
    let mut b = Bench::new(online());
    assert!(b.words().contains("nothing connected yet"));
    b.key(KeyCode::Char('x'));
    assert_eq!(b.count("action: Disable"), 1);
    assert!(!b.words().contains("nothing connected yet"));
    let phone = Device { grant: "a".into(), name: "Phone".into(), here: false };
    let mut b = Bench::new(Info { devices: vec![phone], ..online() });
    b.key(KeyCode::Char('x'));
    b.onto(RemoteRow::Disable);
    b.enter();
    assert_eq!(b.count("action: Disable"), 0);
    b.enter();
    assert_eq!(b.count("action: Disable"), 1);
    assert_eq!(b.page(), Page::Home);
}

/// The first page's switches flip where they stand; a waiting assistant
/// takes the cursor.
#[test]
fn coming_back() {
    let waiting = row("g2", "ChatGPT", Stage::Waiting);
    let info = Info { assistants: vec![row("g1", "Claude", Stage::Active), waiting], ..online() };
    let mut b = Bench::new(info);
    assert_eq!(b.remote().cursor, Some(RemoteRow::Assistants));
    b.onto(RemoteRow::Shelf);
    assert_eq!(b.app.ctx().remote_enter, "turn off");
    b.enter();
    assert_eq!(b.count("Shelf { on: false }"), 1);
    b.enter();
    assert_eq!(b.count("Shelf { on: true }"), 1);
    b.onto(RemoteRow::Assistants);
    b.enter();
    assert_eq!(b.remote().cursor, Some(RemoteRow::Grant("g2".into())), "who waits is first");
    b.enter();
    assert_eq!(b.page(), Page::Words("g2".into()));
    b.key(KeyCode::Esc);
    assert_eq!(b.page(), Page::Assistants);
}

/// Every page that opens by itself lets an Enter on its way pass, and only
/// for a moment.
#[test]
fn an_enter_on_its_way_acts_on_no_page_that_opened_by_itself() {
    let mut b = Bench::new(online());
    b.onto(RemoteRow::ConnectAssistant);
    b.enter();
    let lens = vec![5, 5, 6];
    let waiting = Row { word_lens: lens, ..row("g1", "Claude", Stage::Waiting) };
    b.daemon.borrow_mut().assistants.push(waiting);
    b.pass(100);
    b.typed("amber otter cedar");
    b.enter();
    assert_eq!(b.count("AssistantConfirm"), 0);
    b.pass(500);
    b.enter();
    assert_eq!(b.count("AssistantConfirm"), 1);
}

/// Opened from the header's chip, Esc is the board again.
#[test]
fn from_the_header_esc_is_the_board() {
    let mut b = Bench::new(online());
    b.app.open_remote(RemoteFrom::Header);
    b.key(KeyCode::Esc);
    assert_eq!(b.app.mode, Mode::Normal);
}

/// A code's minutes run down on a board where nothing else happens.
#[test]
fn the_minutes_left_are_drawn_again() {
    let mut b = Bench::new(online());
    b.enter();
    b.enter();
    let until = CLOCK.get() + 540_000;
    b.daemon.borrow_mut().code_until_ms = Some(until);
    b.pass(10);
    assert!(!b.app.remote_tick(), "nothing moved");
    CLOCK.set(until - 470_000);
    assert!(b.app.remote_tick());
    assert!(b.words().contains("8 min left"), "{}", b.words());
}

const GONE: &str = "Claude's connection is no longer live. Connect it again with a code.";

/// One assistant's refusal is not another's: the other keeps its one press,
/// with the switches it starts with and not the ones tried on the first.
#[test]
fn a_refusal_and_its_switches_stay_with_their_own_offer() {
    let offers = vec![offer("c1", "Claude"), offer("c2", "ChatGPT")];
    let mut b = Bench::new(Info { assistant_offers: offers, ..online() });
    b.enter();
    assert_eq!(b.page(), Page::Offers);
    b.onto(RemoteRow::Offer("c1".into()));
    b.enter();
    b.onto(RemoteRow::Draft(Switch::Starts));
    b.enter();
    b.onto(RemoteRow::TurnOn);
    b.refused("c1", GONE);
    assert!(b.words().contains("Connect Claude again"));
    b.key(KeyCode::Esc);
    b.onto(RemoteRow::Offer("c2".into()));
    b.enter();
    let shown = b.words();
    assert!(!shown.contains("no longer live"), "{shown}");
    assert_eq!(b.remote().cursor, Some(RemoteRow::TurnOn));
    b.enter();
    let ask = b.sent.borrow().iter().rfind(|s| s.contains("AssistantAttach")).cloned().unwrap();
    assert!(ask.contains("\"c2\"") && ask.contains("starts: false"), "{ask}");
    assert!(ask.contains("notes: true"), "{ask}");
    b.pass(100);
    assert_eq!(b.page(), Page::Access { grant: "c2".into(), fresh: true });
}

/// A connection the relay called dead is offered its one press again the
/// next time the page is opened: connected again on its first board it is
/// another connection, and the same one may be back.
#[test]
fn an_assistant_connected_again_has_its_one_press_back() {
    for back in ["c2", "c1"] {
        let mut b = Bench::new(Info { assistant_offers: vec![offer("c1", "Claude")], ..online() });
        b.enter();
        b.refused("c1", GONE);
        assert_eq!(b.remote().cursor, Some(RemoteRow::WithCode));
        b.key(KeyCode::Esc);
        b.key(KeyCode::Esc);
        b.daemon.borrow_mut().assistant_offers = vec![offer(back, "Claude")];
        b.app.open_remote(RemoteFrom::Menu);
        b.pass(100);
        b.enter();
        assert!(!b.words().contains("no longer live"), "{back}: {}", b.words());
        assert_eq!(b.remote().cursor, Some(RemoteRow::TurnOn), "{back}");
        b.enter();
        b.pass(100);
        assert_eq!(b.page(), Page::Access { grant: back.into(), fresh: true });
    }
}

/// A phone set up first, then the assistant from the phone's own good news:
/// the one press comes, and no code is made on the way.
#[test]
fn from_the_phone_to_the_one_press() {
    let mut b = Bench::new(Info { assistant_offers: vec![offer("c1", "Claude")], ..online() });
    b.onto(RemoteRow::SetUpPhone);
    b.enter();
    b.enter();
    let phone = Device { grant: "p1".into(), name: "Phone".into(), here: true };
    b.daemon.borrow_mut().devices.push(phone);
    b.pass(100);
    b.pass(600);
    b.onto(RemoteRow::ConnectAssistant);
    b.enter();
    assert!(matches!(b.page(), Page::Attach(_)), "{:?}", b.page());
    assert_eq!(b.count("AssistantPair"), 0);
}
