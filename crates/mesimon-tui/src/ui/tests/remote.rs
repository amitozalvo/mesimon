//! Remote Control's pages as they are drawn (T-2071), each against the page
//! the person approved, and the laws they are drawn under.
use super::*;
use crate::app::remote::{Ended, Next, Page, Remote, RemoteFrom, RemoteRow};
use mesimon_core::assistant::{Offer, Row, Stage, Switch, Switches};
use mesimon_core::mesophon::{Device, Info, RemoteAwake};
use mesimon_core::team::TeamDevice;

const NOW: u64 = 1_000_000_000_000;

/// The mode on `page`, for a sweep that only draws.
pub(super) fn on(page: Page) -> Mode {
    Mode::Remote(Box::new(Remote::at(page, RemoteFrom::Menu)))
}

fn claude() -> Row {
    Row {
        grant: "g1".into(),
        name: "Claude".into(),
        stage: Stage::Active,
        switches: Switches::AT_CONNECT,
        last_asked_ms: Some(NOW - 12 * 60_000),
        also: Some(vec!["mesimon".into(), "acme-api".into()]),
        ..Default::default()
    }
}

fn waiting(name: &str) -> Row {
    Row {
        grant: format!("w-{name}"),
        name: name.into(),
        stage: Stage::Waiting,
        switches: Switches::AT_CONNECT,
        until_ms: Some(NOW + 8 * 60_000),
        word_lens: vec![5, 5, 5],
        tries_left: Some(5),
        ..Default::default()
    }
}

fn offer(name: &str, boards: &[&str], asked: u64) -> Offer {
    Offer {
        connection: format!("c-{name}"),
        name: name.into(),
        boards: boards.iter().map(|b| (*b).into()).collect(),
        last_asked_ms: Some(NOW - asked),
        ..Default::default()
    }
}

/// On for this board and online, with nothing connected.
fn online() -> Info {
    Info {
        enabled: true,
        connected: true,
        origin: "https://remote.mesimon.dev".into(),
        code: Some("7K2M-QX4P-0B9D-RT6W-HN3C-5VJE-8FGA-1YSZ".into()),
        code_until_ms: Some(NOW + 9 * 60_000),
        assistant_code: Some("ASSIST-7K2M-QX4P-0B9D-RT6W-HN3C-5VJE-8FGA-1YSZ".into()),
        assistant_code_until_ms: Some(NOW + 9 * 60_000),
        assistant_offers_known: Some(true),
        shelf: Some(true),
        awake: Some(RemoteAwake::Idle),
        ..Default::default()
    }
}

fn coming_back() -> Info {
    let device =
        |grant: &str, name: &str, here| Device { grant: grant.into(), name: name.into(), here };
    Info {
        devices: vec![device("p1", "Dana's iPhone", true), device("p2", "Office browser", false)],
        assistants: vec![claude()],
        ..online()
    }
}

/// `simbly`, signed in as Sam on the hosted relay, as the approved pages
/// have it.
fn app(info: Info) -> App {
    app_in(info, Theme::new(Flavor::Graphite, Profile::TrueColor))
}

fn app_in(info: Info, theme: Theme) -> App {
    let mut app = App::for_test(fixture(false), theme);
    app.repo_root = "/repo/simbly".into();
    app.now = || NOW;
    app.opener = Some("open".into());
    app.mesophon_available = true;
    app.teams = false;
    app.team.device = Some(TeamDevice {
        relay: mesimon_core::team::HOSTED_RELAY.into(),
        display_name: "Sam".into(),
        device: "aa".repeat(16),
        registered: true,
    });
    app.seed_pref(|p| p.keep_awake_remote = true);
    app.control = info;
    app.mode = on(Page::Home);
    app
}

fn signed_out(info: Info) -> App {
    let mut app = app(info);
    app.team.device = None;
    app.team_name_draft = "Sam".into();
    app.team_relay_draft = mesimon_core::team::HOSTED_RELAY.into();
    app
}

/// `page` as it opens, the cursor on `row` where the page has one of its own.
fn at(mut app: App, page: Page, row: Option<RemoteRow>) -> App {
    app.mode = on(Page::Home);
    app.remote_open_for_test(page, row);
    app
}

fn typed(mut app: App, text: &str) -> App {
    for c in text.chars() {
        app.handle_key(KeyCode::Char(c), KeyModifiers::NONE).unwrap();
    }
    app
}

fn pressed(mut app: App) -> App {
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE).unwrap();
    app
}

fn refused(words: &str) -> App {
    let mut app = app(Info {
        assistant_offers: vec![offer("Claude", &["mesimon", "acme-api"], 0)],
        assistant_attaching: Some("c-Claude".into()),
        ..online()
    });
    let page = Page::Attach(app.control.assistant_offers[0].clone());
    app = at(app, page, None);
    // The press is out as the page is up, and then refused.
    app.control.assistant_attaching = None;
    app.control.assistant_attach_refusal = Some(words.into());
    app.control.assistant_attach_refused = Some("c-Claude".into());
    app.remote_tick();
    app
}

/// An app is large: each is built when it is drawn, not all on one stack.
type Make = Box<dyn Fn() -> App>;

/// Every page of the approved set, by name.
fn pages() -> Vec<(&'static str, Make)> {
    let offers = |all: Vec<Offer>| Info { assistant_offers: all, ..online() };
    let one = || offer("Claude", &["mesimon", "acme-api"], 0);
    let access = |fresh| Page::Access { grant: "g1".into(), fresh };
    let fresh = || Row { last_asked_ms: None, ..claude() };
    let words = |w: &str| Page::Words(format!("w-{w}"));
    let waits = || Info { assistants: vec![waiting("Claude")], ..online() };
    let off = || Info { enabled: false, ..online() };
    let sign_in = |mut a: App| {
        a.team_code_draft = "MSMN-1234-56".into();
        at(a, Page::Account(Some(Next::Phone)), None)
    };
    vec![
        ("home", Box::new(move || at(signed_out(off()), Page::Home, None))),
        ("sign_in", Box::new(move || sign_in(signed_out(off())))),
        ("home_in", Box::new(move || at(app(off()), Page::Home, None))),
        ("home_idle", Box::new(move || at(app(online()), Page::Home, None))),
        ("phone", Box::new(move || at(app(online()), Page::Phone, None))),
        ("qr", Box::new(move || at(app(online()), Page::Qr, None))),
        (
            "paired",
            Box::new(move || {
                let mut info = coming_back();
                info.assistants.clear();
                at(app(info), Page::Paired("p1".into()), None)
            }),
        ),
        ("claude", Box::new(move || at(app(online()), Page::Code(None), None))),
        (
            "chatgpt",
            Box::new(move || {
                let mut a = at(app(online()), Page::Code(None), None);
                a.handle_key(KeyCode::Right, KeyModifiers::NONE).unwrap();
                a
            }),
        ),
        ("words", Box::new(move || at(app(waits()), words("Claude"), None))),
        ("why", Box::new(move || typed(at(app(waits()), words("Claude"), None), "amberot?"))),
        (
            "on",
            Box::new(move || {
                at(app(Info { assistants: vec![fresh()], ..online() }), access(true), None)
            }),
        ),
        (
            "home_offer",
            Box::new(move || {
                at(
                    app(Info { assistants_nearby: vec!["Claude".into()], ..off() }),
                    Page::Home,
                    None,
                )
            }),
        ),
        ("attach", Box::new(move || at(app(offers(vec![one()])), Page::Attach(one()), None))),
        (
            "attaching",
            Box::new(move || {
                let info =
                    Info { assistant_attaching: Some("c-Claude".into()), ..offers(vec![one()]) };
                at(app(info), Page::Attach(one()), None)
            }),
        ),
        (
            "two",
            Box::new(move || {
                let all = vec![
                    offer("Claude", &["mesimon", "acme-api"], 12 * 60_000),
                    offer("ChatGPT", &["mesimon"], 26 * 3_600_000),
                ];
                at(app(offers(all)), Page::Offers, None)
            }),
        ),
        ("back", Box::new(move || at(app(coming_back()), Page::Home, None))),
        ("phones", Box::new(move || at(app(coming_back()), Page::Phones, None))),
        (
            "assistants",
            Box::new(move || {
                let info = Info { assistants: vec![waiting("ChatGPT"), claude()], ..coming_back() };
                at(app(info), Page::Assistants, None)
            }),
        ),
        (
            "access",
            Box::new(move || {
                let row = RemoteRow::Allow(Switch::Hands);
                at(app(coming_back()), access(false), Some(row))
            }),
        ),
        (
            "disconnect",
            Box::new(move || {
                pressed(at(app(coming_back()), access(false), Some(RemoteRow::Disconnect)))
            }),
        ),
        ("account", Box::new(move || at(app(coming_back()), Page::Account(None), None))),
        (
            "bad_key",
            Box::new(move || {
                let mut a = sign_in(signed_out(off()));
                a.team.error =
                    Some("signing in: that license key is unknown, used up or expired".into());
                a
            }),
        ),
        (
            "wrong",
            Box::new(move || {
                let mut a = at(app(waits()), words("Claude"), None);
                a.remote_say_for_test("Those aren't Claude's words for simbly. 4 tries left.");
                a
            }),
        ),
        (
            "ended",
            Box::new(move || {
                let info = Info { assistant_code_until_ms: Some(NOW + 600_000), ..online() };
                at(app(info), Page::Code(Some(Ended::OutOfTime("Claude".into()))), None)
            }),
        ),
        (
            "offline",
            Box::new(move || {
                let error = Some("relay unavailable or does not support Mesophon".into());
                at(app(Info { connected: false, error, ..coming_back() }), Page::Home, None)
            }),
        ),
        (
            "r_live",
            Box::new(move || {
                refused("Claude's connection is no longer live. Connect it again with a code.")
            }),
        ),
        (
            "r_full",
            Box::new(move || {
                refused(
                    "Claude's connection holds 8 boards, the most one can. Disconnect it from a \
                 board first.",
                )
            }),
        ),
        ("r_none", Box::new(move || refused("the relay did not answer; try again"))),
        (
            "r_shared",
            Box::new(move || {
                let hold = "This board is linked to another computer or shared with a team. An \
                        assistant connects only to a board on one Mac.";
                at(app(Info { assistant_hold: Some(hold.into()), ..off() }), Page::Home, None)
            }),
        ),
    ]
}

/// The dialog alone: what is around it is the board's own golden.
fn framed(app: &App, w: u16, h: u16) -> Vec<String> {
    let buf = cells(app, w, h);
    let frame = *app.frames.borrow().last().expect("a frame");
    (frame.top()..frame.bottom())
        .map(|y| (frame.left()..frame.right()).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

/// Every page is 76 by 22 on the smallest screen it is promised on and on a
/// wide one, cell for cell the same, with nothing cut.
#[test]
fn every_page_is_one_size_and_whole() {
    for (name, make) in pages() {
        let app = make();
        let page = framed(&app, 80, 24);
        assert_eq!((page.len(), page[0].chars().count()), (22, 76), "{name}");
        assert_eq!(page, framed(&app, 120, 30), "{name} moves with the screen");
        for line in &page {
            assert!(!line.contains('~'), "{name} cuts: {line}");
        }
        golden(&format!("remote/{name}"), &page);
    }
}

/// Four of them in place, over the board they stand on.
#[test]
fn golden_pages_over_the_board() {
    for (name, make) in pages() {
        let app = make();
        if ["home", "qr", "attach", "back"].contains(&name) {
            golden(&format!("remote/{name}_80x24"), &render(&app, 80, 24));
            golden(&format!("remote/{name}_120x30"), &render(&app, 120, 30));
        }
    }
}

/// The QR stands beside its words at both sizes, and nothing but the QR is
/// recorded as one.
#[test]
fn the_qr_is_there_at_both_sizes() {
    for (name, make) in pages() {
        let app = make();
        for (w, h) in [(80, 24), (120, 30)] {
            render(&app, w, h);
            assert_eq!(app.qr.borrow().is_some(), name == "qr", "{name} {w}x{h}");
        }
    }
    // Where it cannot stand the link and the code still do.
    let (_, make) = pages().into_iter().find(|(n, _)| *n == "qr").unwrap();
    let app = make();
    let lines = render(&app, 60, 24);
    assert!(app.qr.borrow().is_none());
    assert!(lines.iter().any(|l| l.contains("Copy the link")), "{lines:?}");
}

/// L3 on every page and flavour: the one saturated colour is the `!` of an
/// assistant that waits for the person, on the page that says so and
/// nowhere else.
#[test]
fn the_accent_is_the_waiting_assistants_mark_alone() {
    let marked = ["words", "why", "wrong", "assistants"];
    for flavor in Flavor::ALL {
        for (name, make) in pages() {
            let page = make();
            let theme = Theme::new(flavor, Profile::TrueColor);
            let attn = theme.attn;
            let mut app = app_in(page.control.clone(), theme);
            app.team = page.team.clone();
            app.mode = page.mode.clone();
            let buf = cells(&app, 80, 24);
            let frame = *app.frames.borrow().last().expect("a frame");
            let mut marks = 0;
            for y in 0..24 {
                for x in 0..80 {
                    let c = &buf[(x, y)];
                    assert_ne!(c.bg, attn, "{flavor:?} {name} at {x},{y}");
                    if c.fg == attn && c.symbol() != " " {
                        let inside = frame.contains(ratatui::layout::Position { x, y });
                        assert!(c.symbol() == "!" && inside, "{flavor:?} {name} at {x},{y}");
                        marks += 1;
                    }
                }
            }
            assert_eq!(marks, usize::from(marked.contains(&name)), "{flavor:?} {name}");
        }
    }
}

/// A license key is stars while it is typed, and its length alone is shown.
#[test]
fn a_license_key_is_never_drawn() {
    let (_, make) = pages().into_iter().find(|(n, _)| *n == "sign_in").unwrap();
    let app = typed(make(), "7Q");
    let lines = framed(&app, 80, 24);
    assert!(!lines.iter().any(|l| l.contains("MSMN") || l.contains("7Q")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains(&"*".repeat(14))), "{lines:?}");
}

/// A name or a board somebody made long is cut, and never the words around
/// it; a control character in one reaches no cell.
#[test]
fn a_long_name_leaves_the_page_whole() {
    let long = "An assistant with a very long name indeed\u{1b}[31m";
    let mut info = coming_back();
    info.assistants = vec![Row { name: long.into(), grant: "g1".into(), ..waiting("x") }];
    info.devices[0].name = long.into();
    let mut a = app(info);
    a.repo_root = "/repo/a-checkout-with-a-very-long-name-of-its-own".into();
    for page in [
        Page::Home,
        Page::Phones,
        Page::Assistants,
        Page::Words("g1".into()),
        Page::Access { grant: "g1".into(), fresh: true },
    ] {
        a.remote_open_for_test(page.clone(), None);
        let lines = framed(&a, 80, 24);
        assert_eq!(lines.len(), 22, "{page:?}");
        assert!(!lines.iter().any(|l| l.contains('\u{1b}')), "{page:?}");
        assert!(lines.iter().all(|l| l.ends_with(['│', '╮', '╯'])), "{page:?} {lines:?}");
    }
}

/// Without the glyphs the pages still read: letters for the dots, the
/// chevrons and the ellipsis.
#[test]
fn the_ascii_tier_draws_no_other_glyph() {
    for (name, make) in pages() {
        let page = make();
        if ["qr", "paired"].contains(&name) {
            continue;
        }
        let theme = Theme::new(Flavor::Graphite, Profile::Mono);
        let mut app = app_in(page.control.clone(), theme);
        app.team = page.team.clone();
        app.mode = page.mode.clone();
        for line in framed(&app, 80, 24) {
            for c in ['●', '○', '›', '…'] {
                assert!(!line.contains(c), "{name}: {line}");
            }
        }
    }
}
/// On the smallest screen mesimon draws, every sentence is whole and all
/// fifteen places are there. Only a row that Enter copies, or a switch's
/// long label, may be cut.
#[test]
fn the_smallest_screen_cuts_no_sentence() {
    for (name, make) in pages() {
        let app = make();
        let page = framed(&app, 60, 20);
        for line in &page {
            let kept = ["copy", "● on"].iter().any(|v| line.contains(v));
            assert!(!line.contains('~') || kept, "{name}: {line}");
        }
        if name == "words" {
            let places: usize = page.iter().map(|l| l.matches('_').count()).sum();
            assert_eq!(places, 15, "{page:?}");
        }
    }
}

/// A click takes the row under it, either of its lines, and the words that
/// name a key press it.
#[test]
fn a_click_chooses() {
    let page = |want: &str| pages().into_iter().find(|(n, _)| *n == want).unwrap().1();
    let mut app = page("home_idle");
    let lines = render(&app, 80, 24);
    click(&mut app, spot_of(&lines, "Ask Claude or ChatGPT"));
    let up = &app.remote().expect("Remote Control").page;
    assert!(matches!(up, Page::Joining | Page::Code(None)), "{up:?}");
    let mut app = page("claude");
    let lines = render(&app, 80, 24);
    click(&mut app, spot_of(&lines, "○ ChatGPT"));
    assert!(render(&app, 80, 24).iter().any(|l| l.contains("● ChatGPT")));
}
