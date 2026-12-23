//! `x x` in `^h` (T-2055): what setting a pull request aside runs at once,
//! what taking it back leaves alone, and each reader of a ticket's set in
//! both columns of the matrix.

use mesimon_core::command::{Command, Response};
use mesimon_core::forge::{Pipeline, Pr, PrState, Review};

use super::super::arrival_tests::{column, forge_bed, pr, quiet};
use super::super::crownask::ledger_tests::Bed;
use super::super::watch_end_tests::{api, first_merged, pass, watched, web};
use PrState::{Closed, Merged, Open};

const BLOCKER: &str = "https://github.com/o/r/pull/2";

fn at(mut p: Pr) -> Pr {
    p.url = format!("https://github.com/o/r/pull/{}", p.number);
    p
}

/// #1 merged and on production, #2 open: the set the ticket waits on.
fn blocked(name: &str) -> Bed {
    let mut b = forge_bed(name, "h1");
    let set = vec![at(pr(2, Open, "h2", &[])), at(pr(1, Merged, "h1", &["production"]))];
    b.d.forge.sets.insert(b.worker, set);
    b
}

fn press(b: &mut Bed, url: &str, aside: bool) -> Response {
    b.d.set_pr_aside(b.worker, url, aside)
}

fn marks(b: &Bed) -> Vec<String> {
    b.d.board.ticket(b.worker).unwrap().prs_aside.clone()
}

/// The last PR it waited for set aside, the card goes where the rest had
/// got to, at once. Taken back, it stays there and nothing is held.
#[test]
fn setting_the_last_blocker_aside_moves_the_card_and_taking_it_back_moves_nothing() {
    let mut b = blocked("last");
    quiet(&mut b);
    assert!(matches!(press(&mut b, BLOCKER, true), Response::Ok));
    assert_eq!(column(&b), "PRODUCTION");
    assert_eq!(marks(&b), [BLOCKER]);

    b.d.board.ticket_mut(b.worker).unwrap().column = "IN PROGRESS".into();
    assert!(matches!(press(&mut b, BLOCKER, false), Response::Ok));
    assert_eq!(column(&b), "IN PROGRESS");
    assert!(marks(&b).is_empty());
    assert!(b.d.forge.deferred.is_empty());
    assert!(b.d.forge.open_pr(b.worker), "it is waited for again");
}

/// Another PR still open: nothing became true, so nothing moves.
#[test]
fn a_set_with_another_open_pr_still_waits() {
    let mut b = blocked("another");
    quiet(&mut b);
    b.d.forge.sets.get_mut(&b.worker).unwrap().push(at(pr(3, Open, "h3", &[])));
    press(&mut b, BLOCKER, true);
    assert_eq!(column(&b), "IN PROGRESS");
    assert!(b.d.forge.deferred.is_empty());
}

/// The ticket's own work holds this arrival as it holds a read's, and its
/// end lets it go; the PR taken back first, there is no arrival to let go.
#[test]
fn a_working_agent_holds_it_and_taking_it_back_drops_what_was_held() {
    for back in [false, true] {
        let mut b = blocked("works");
        press(&mut b, BLOCKER, true);
        assert_eq!(column(&b), "IN PROGRESS");
        assert_eq!(b.d.arrival_stay(b.worker), Some("agent working"));
        assert!(b.d.forge.deferred.contains_key(&b.worker));
        if back {
            press(&mut b, BLOCKER, false);
        }
        quiet(&mut b);
        b.d.release_arrivals();
        assert_eq!(column(&b), if back { "IN PROGRESS" } else { "PRODUCTION" });
        assert!(b.d.forge.deferred.is_empty());
    }
}

/// The merge is from before the press, so the card is never taken back to
/// it, held or not: a person had carried it on.
#[test]
fn it_only_moves_the_card_right() {
    for working in [false, true] {
        let mut b = blocked("right");
        if !working {
            quiet(&mut b);
        }
        let last = b.d.board.sorted_columns().last().unwrap().name.clone();
        assert_ne!(last, "PRODUCTION");
        b.d.board.ticket_mut(b.worker).unwrap().column = last.clone();
        press(&mut b, BLOCKER, true);
        assert_eq!(column(&b), last);
        assert!(b.d.forge.deferred.is_empty(), "nothing to hold on the left");
    }
}

/// A read begun before the press comes back after it, unmarked: it is read
/// with the ticket's word on both sides, so the press's arrival is not made
/// again, and the card a person took back stays.
#[test]
fn a_read_in_flight_does_not_fire_it_twice() {
    let mut b = watched("flight");
    b.d.board.merge_into = mesimon_core::board::MergeInto::PullRequests;
    pass(&mut b, &[api(Merged), web(Open)]);
    assert_eq!(column(&b), "IN PROGRESS");
    press(&mut b, &web(Open).url, true);
    assert_eq!(column(&b), "MERGED");
    b.d.board.ticket_mut(b.worker).unwrap().column = "IN PROGRESS".into();
    pass(&mut b, &[api(Merged), web(Open)]);
    assert_eq!(column(&b), "IN PROGRESS");
    assert!(b.d.forge.sets[&b.worker].iter().any(|p| p.aside), "the read's set is marked");
}

/// Its own news is nobody's: no failure, conflict or merge of it wakes the
/// crown. Taken back, the next is news as ever.
#[test]
fn a_pr_set_aside_makes_no_crown_news() {
    let failed = |mut p: Pr| {
        p.pipeline = Pipeline::Failed("t".into());
        p.conflict = true;
        p.review = Review::ChangesRequested;
        p
    };
    for aside in [false, true] {
        let mut b = watched("news");
        pass(&mut b, &[api(Open), web(Open)]);
        if aside {
            press(&mut b, &web(Open).url, true);
        }
        let said = pass(&mut b, &[api(Open), failed(web(Open))]);
        assert_eq!(said.is_empty(), aside, "{said}");
        let said = pass(&mut b, &[api(Open), web(Merged)]);
        assert_eq!(said.is_empty(), aside, "{said}");
    }
}

/// A conflict said, cleared while the PR was aside and met again after it
/// was taken back is a new one.
#[test]
fn a_conflict_after_it_is_taken_back_is_said_again() {
    let clash = |mut p: Pr| {
        p.conflict = true;
        p
    };
    let mut b = watched("clash");
    pass(&mut b, &[api(Open), web(Open)]);
    let first = pass(&mut b, &[api(Open), clash(web(Open))]);
    assert!(first.contains("#2"), "{first}");
    press(&mut b, &web(Open).url, true);
    pass(&mut b, &[api(Open), web(Open)]);
    press(&mut b, &web(Open).url, false);
    let again = pass(&mut b, &[api(Open), clash(web(Open))]);
    assert!(again.contains("#2"), "{again}");
}

/// One merged under the watch, the open one set aside: the watch waits for
/// nothing more.
#[test]
fn a_watch_ends_once_its_last_open_pr_is_set_aside() {
    let mut b = first_merged("watch");
    assert!(b.d.crown_watched.contains(&b.worker));
    press(&mut b, &web(Open).url, true);
    assert!(!b.d.crown_watched.contains(&b.worker));
}

/// The State's own readers, each with the mark and without it.
#[test]
fn each_reader_of_the_state_in_both_columns() {
    for aside in [false, true] {
        // The branch is at #2's head: open there, its work is the set's, so
        // the ticket is not ahead of it, set aside or not.
        let mut b = blocked("readers");
        quiet(&mut b);
        let leg = &mut b.d.wt_repos.get_mut(&b.worker).unwrap()[0];
        (leg.tip, leg.ahead) = ("h2".into(), 1);
        b.d.forge.at_ms.insert(b.worker, 1);
        b.d.forge.sets.get_mut(&b.worker).unwrap()[0].conflict = true;
        b.d.forge.sets.get_mut(&b.worker).unwrap()[0].aside = aside;
        let f = &b.d.forge;
        assert_eq!(b.d.arrival_stay(b.worker), None);
        // Skips it.
        assert_eq!(f.open_pr(b.worker), !aside);
        assert_eq!(f.pr_conflict(b.worker), !aside);
        assert_eq!(f.archive_settled(b.worker), aside, "an archive waits for its merge no more");
        // Reads it still.
        assert!(f.has_pr(b.worker) && f.carries_pr(b.worker));
        let set = f.sets[&b.worker].clone();
        let edge = crate::forge::edge(&set, &set, &[], true);
        // Nothing is remembered of it here, so where it counts it is an opening.
        assert_eq!(edge.opened.is_empty(), aside, "{edge:?}");
        assert_eq!(edge.conflict.is_empty(), aside, "{edge:?}");
        let item = super::super::pr_preview::item(b.worker, &set[0]);
        assert_eq!((item.set_aside, item.state.as_str()), (aside, "open"));
    }
}

/// A leg whose MR merged while set aside is landed, and one still open is
/// not: DONE goes on asking for its work.
#[test]
fn a_merged_pr_set_aside_still_lands_its_leg() {
    let head = "a".repeat(40);
    let here = ["o/r".to_string()];
    for (state, landed) in [(Merged, true), (Open, false), (Closed, false)] {
        let mut p = at(pr(2, state, &head, &[]));
        p.repo = "o/r".into();
        p.aside = true;
        let set = [p];
        assert_eq!(mesimon_core::forge::merged_at(&set, &here, &head).is_some(), landed);
    }
}

/// Only a PR of the ticket is set aside, and once. Its mark is taken off
/// after the forge stopped naming it too.
#[test]
fn an_address_off_the_ticket_is_refused_and_a_mark_left_behind_comes_off() {
    let mut b = blocked("address");
    quiet(&mut b);
    let other = "https://github.com/o/r/pull/9";
    assert!(matches!(press(&mut b, other, true), Response::Err { .. }));
    assert!(matches!(press(&mut b, "", true), Response::Err { .. }));
    assert!(marks(&b).is_empty());
    press(&mut b, BLOCKER, true);
    press(&mut b, &format!("{BLOCKER}/"), true);
    assert_eq!(marks(&b), [BLOCKER]);
    b.d.forge.sets.remove(&b.worker);
    assert!(matches!(press(&mut b, BLOCKER, false), Response::Ok));
    assert!(marks(&b).is_empty());
}

/// The mark is on the ticket's file and on the set a restart reads back; the
/// restart itself moves nothing.
#[test]
fn the_mark_outlives_a_restart() {
    let mut b = blocked("restart");
    quiet(&mut b);
    press(&mut b, BLOCKER, true);
    let ticket = b.d.board.ticket(b.worker).unwrap().clone();
    let kept: mesimon_core::board::Ticket =
        toml::from_str(&toml::to_string(&ticket).unwrap()).unwrap();
    assert_eq!(kept.prs_aside, [BLOCKER]);
    let file = serde_json::to_string(&crate::forge::ForgeFile::of(&b.d.forge)).unwrap();

    let mut next = forge_bed("restarted-aside", "h1");
    quiet(&mut next);
    next.d.board.ticket_mut(next.worker).unwrap().prs_aside = kept.prs_aside;
    next.d.restore_forge(serde_json::from_str(&file).unwrap());
    let set = &next.d.forge.sets[&next.worker];
    assert_eq!(
        set.iter().map(|p| (p.number, p.aside)).collect::<Vec<_>>(),
        [(2, true), (1, false)]
    );
    assert_eq!(column(&next), "IN PROGRESS");
}

/// The wire road: the command reaches the handler as the person's.
#[test]
fn the_command_is_the_persons() {
    let b = blocked("wire");
    let cmd = Command::SetPrAside { ticket: b.worker, url: BLOCKER.into(), aside: true };
    assert!(!mesimon_core::mcp::agent_allows(&cmd));
}
