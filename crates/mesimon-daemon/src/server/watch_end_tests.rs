//! When a crown's watch ends on a ticket with several pull requests
//! (T-2054): at the merge or the closing that leaves none of its own open,
//! once one merged, and never before the line that says so.

use std::collections::HashMap;

use mesimon_core::board::MergeInto;
use mesimon_core::forge::{Pr, PrState, Remote};

use super::arrival_tests::{forge_bed, pr, quiet};
use super::crownask::ledger_tests::Bed;
use crate::forge::{RepoReport, Sample};
use crate::worktree::RepoFlags;
use PrState::{Closed, Merged, Open};

/// A person's ticket the crown watches, a leg of `o/api` at `h1` and one of
/// `o/web` at `h2`, both read ahead.
fn watched(name: &str) -> Bed {
    let mut b = forge_bed(name, "h1");
    quiet(&mut b);
    b.d.board.merge_into = MergeInto::PullRequests;
    b.d.board.sessions[0].started_by = None;
    legs(&mut b, &[("api", "h1"), ("web", "h2")]);
    b.d.crown_watched.insert(b.worker);
    b
}

fn legs(b: &mut Bed, legs: &[(&str, &str)]) {
    let leg = |(name, tip): &(&str, &str)| RepoFlags {
        name: name.to_string(),
        base_oid: "base".into(),
        tip: tip.to_string(),
        base: "main".into(),
        ahead: 1,
        ..Default::default()
    };
    for (name, _) in legs {
        let remote = Remote { host: "github.com".into(), path: format!("o/{name}") };
        b.d.forge.remotes.insert(b.d.paths.repo_root.join(name), Some(remote));
    }
    let legs: Vec<RepoFlags> = legs.iter().map(leg).collect();
    b.d.set_ticket_agg(b.worker, &legs);
    b.d.wt_repos.insert(b.worker, legs);
}

/// `o/api`'s PR 1 at `h1`, and `o/web`'s PR 2 at `h2`.
fn api(state: PrState) -> Pr {
    of("api", pr(1, state, "h1", &[]))
}

fn web(state: PrState) -> Pr {
    of("web", pr(2, state, "h2", &[]))
}

fn of(repo: &str, mut p: Pr) -> Pr {
    p.repo = format!("o/{repo}");
    p.url = format!("https://github.com/o/{repo}/pull/{}", p.number);
    p.pipeline = mesimon_core::forge::Pipeline::None;
    p
}

/// A forge pass that read `set`, and the crown's line for it, taken.
fn pass(b: &mut Bed, set: &[Pr]) -> String {
    let remotes: Vec<Remote> =
        ["api", "web"].map(|r| Remote { host: "github.com".into(), path: format!("o/{r}") }).into();
    let repos = remotes
        .iter()
        .map(|r| RepoReport { key: r.key(), path: r.path.clone(), error: None })
        .collect();
    let at_ms = b.d.forge.at_ms.get(&b.worker).copied().unwrap_or(0) + 1;
    b.d.absorb_forge(Sample {
        at_ms,
        repos,
        sets: HashMap::from([(b.worker, set.to_vec())]),
        repos_of: HashMap::from([(b.worker, remotes)]),
        ..Default::default()
    });
    news(b)
}

/// The tick's part, and its line.
fn tick(b: &mut Bed) -> String {
    b.d.hear_merges();
    b.d.end_settled_watches();
    news(b)
}

fn news(b: &mut Bed) -> String {
    let said = b.d.crown_wake_news();
    b.d.crown_wakes.clear();
    said
}

fn stands(b: &Bed) -> bool {
    b.d.crown_watched.contains(&b.worker)
}

/// The first of two merges wakes the crown and the watch goes on. The last
/// is the flags' to say, on the tick: the read that found it leaves the
/// watch to that line, or it would wake nobody.
#[test]
fn a_watch_goes_on_from_the_first_merge_to_the_last() {
    let mut b = watched("two");
    assert_eq!(pass(&mut b, &[api(Open), web(Open)]), "");
    let said = pass(&mut b, &[api(Merged), web(Open)]);
    assert!(said.contains("merged #1"), "{said}");
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "#2 is open");

    assert_eq!(pass(&mut b, &[api(Merged), web(Merged)]), "", "the flags' to say");
    assert_eq!(b.d.crown_landed, [b.worker]);
    assert!(stands(&b), "the landing is queued");
    let said = tick(&mut b);
    assert!(said.contains("merge_state") && said.contains("merged"), "{said}");
    assert!(!stands(&b), "none is open");
    assert_eq!(tick(&mut b), "", "said once");
}

/// A landing the restart's look keeps back holds the watch as long.
#[test]
fn the_end_waits_as_long_as_the_landing_does() {
    let mut b = watched("looking");
    pass(&mut b, &[api(Merged), web(Open)]);
    pass(&mut b, &[api(Merged), web(Merged)]);
    b.d.crown_recheck.insert(b.worker, Default::default());
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "still to be heard");
    b.d.crown_recheck.remove(b.worker);
    assert!(tick(&mut b).contains("merged"));
    assert!(!stands(&b));

    // A PR opened meanwhile is one more to wait for.
    let mut b = watched("opened");
    pass(&mut b, &[api(Merged), web(Open)]);
    pass(&mut b, &[api(Merged), web(Merged)]);
    let third = of("web", pr(3, Open, "h3", &[]));
    pass(&mut b, &[api(Merged), web(Merged), third]);
    tick(&mut b);
    assert!(stands(&b));
}

/// The last open PR closed after another merged: one line, then the end.
/// Every closed PR is named, or the rest did not all merge.
#[test]
fn closing_the_last_open_pr_ends_the_watch_and_is_said_once() {
    let mut b = watched("closed");
    pass(&mut b, &[api(Merged), web(Open)]);
    let said = pass(&mut b, &[api(Merged), web(Closed)]);
    assert!(said.contains("closed #2, the rest merged"), "{said}");
    assert!(!stands(&b));
    assert_eq!(pass(&mut b, &[api(Merged), web(Closed)]), "");
    assert_eq!(tick(&mut b), "");

    let mut b = watched("closed-two");
    let old = of("web", pr(3, Closed, "h3", &[]));
    pass(&mut b, &[api(Merged), web(Open), old.clone()]);
    let said = pass(&mut b, &[api(Merged), web(Closed), old]);
    assert!(said.contains("closed #3 #2, the rest merged"), "{said}");

    // On a ticket nobody watches it is no news, as before.
    let mut b = watched("closed-unwatched");
    b.d.board.sessions[0].started_by = Some(b.crown);
    b.d.crown_watched.clear();
    pass(&mut b, &[api(Merged), web(Open)]);
    assert_eq!(pass(&mut b, &[api(Merged), web(Closed)]), "");
}

/// One read finds the branch's PR merged and the other closed: the landing
/// it queued and the closing are one line.
#[test]
fn a_merge_and_a_closing_in_one_read_are_one_line() {
    let mut b = watched("both");
    legs(&mut b, &[("api", "h1")]);
    pass(&mut b, &[api(Open), web(Open)]);
    let said = pass(&mut b, &[api(Merged), web(Closed)]);
    assert!(said.contains("merge_state") && said.contains("closed #2, the rest merged"), "{said}");
    assert_eq!(tick(&mut b), "", "the landing was in it");
    assert!(!stands(&b));
}

/// None merged: every PR closed leaves the watch, and says nothing.
#[test]
fn closing_every_pr_keeps_the_watch() {
    let mut b = watched("none-merged");
    pass(&mut b, &[api(Open), web(Open)]);
    assert_eq!(pass(&mut b, &[api(Closed), web(Open)]), "");
    assert_eq!(pass(&mut b, &[api(Closed), web(Closed)]), "");
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b));
}

/// Only an open PR of the ticket's own keeps a watch: a commit nobody opened
/// one from does not, nor does one the agent reviewed.
#[test]
fn a_stray_commit_and_a_reviewed_pr_keep_no_watch() {
    let mut b = watched("stray");
    pass(&mut b, &[api(Open)]);
    let said = pass(&mut b, &[api(Merged)]);
    assert!(said.contains("merged #1"), "{said}");
    assert!(!b.d.wt_agg[&b.worker].merged, "web's commit is unmerged");
    assert!(!stands(&b));

    let mut b = watched("reviewed");
    let theirs = Pr { reviewed: true, ..web(Open) };
    pass(&mut b, &[api(Open), theirs.clone()]);
    pass(&mut b, &[api(Merged), theirs]);
    assert!(!stands(&b));
}

/// A PR opened after the watch ended is the person's again.
#[test]
fn a_pr_opened_after_the_end_is_not_watched() {
    let mut b = watched("later");
    pass(&mut b, &[api(Open)]);
    pass(&mut b, &[api(Merged)]);
    assert!(!stands(&b));
    assert_eq!(pass(&mut b, &[api(Merged), web(Open)]), "");
    assert_eq!(pass(&mut b, &[api(Merged), web(Merged)]), "");
    assert_eq!(tick(&mut b), "");
}

/// Git can see a merge before the forge is read: its line wakes the crown
/// while the last read still says open, and the read that finds the PR
/// merged ends the watch with nothing said twice. A PR closed by hand after
/// its branch was merged locally ends it too, and no other PR merged.
#[test]
fn a_merge_git_saw_first_ends_the_watch_at_the_next_read() {
    for state in [Merged, Closed] {
        let mut b = watched("git-first");
        legs(&mut b, &[("api", "h1")]);
        pass(&mut b, &[api(Open)]);
        let mut landed = b.d.wt_repos[&b.worker].clone();
        landed[0].merged = true;
        b.d.set_ticket_agg(b.worker, &landed);
        b.d.wt_repos.insert(b.worker, landed);
        assert!(tick(&mut b).contains("merged"));
        assert!(stands(&b), "#1 read open last");
        let said = pass(&mut b, &[api(state)]);
        assert!(
            if state == Merged { said.is_empty() } else { said.contains("(closed #1)") },
            "{said}"
        );
        assert!(!stands(&b));
    }
}

/// One branch merged into two targets: the flags say the first merge and do
/// not flip again, so the second is the forge's to say, and ends the watch.
#[test]
fn a_second_merge_at_the_same_tip_is_said() {
    let mut b = watched("same-tip");
    legs(&mut b, &[("api", "h1")]);
    let release = |state| of("api", pr(3, state, "h1", &[]));
    pass(&mut b, &[api(Open), release(Open)]);
    assert_eq!(pass(&mut b, &[api(Merged), release(Open)]), "");
    assert!(tick(&mut b).contains("merged"));
    assert!(stands(&b));
    let said = pass(&mut b, &[api(Merged), release(Merged)]);
    assert!(said.contains("merged #3") && !said.contains("#1"), "{said}");
    assert!(!stands(&b));
}
