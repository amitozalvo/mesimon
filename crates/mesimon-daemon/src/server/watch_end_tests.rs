//! When a crown's watch ends on a ticket with several pull requests
//! (T-2054): at the merge or the closing that leaves none of them open, once
//! one merged under it, and never before the line that says so.

use std::collections::HashMap;

use mesimon_core::board::MergeInto;
use mesimon_core::forge::{Pr, PrState, Remote};

use super::arrival_tests::{forge_bed, pr, quiet};
use super::crownask::ledger_tests::Bed;
use crate::forge::{RepoReport, Sample};
use crate::worktree::{Binding, BindingStatus, RepoFlags};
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

/// `watched`, with `o/api`'s PR merged under the watch and told.
fn first_merged(name: &str) -> Bed {
    let mut b = watched(name);
    pass(&mut b, &[api(Open), web(Open)]);
    assert!(pass(&mut b, &[api(Merged), web(Open)]).contains("merged #1"));
    b
}

/// `crown.json` and `forge.json` as they would be written now.
fn saved(b: &Bed) -> (String, String) {
    let forge = crate::forge::ForgeFile::of(&b.d.forge);
    (serde_json::to_string(&b.d.ledger()).unwrap(), serde_json::to_string(&forge).unwrap())
}

/// A daemon started on those two files, its branches unread.
fn restarted(b: &Bed, crown: &str, forge: &str) -> Bed {
    let mut next = forge_bed("restarted", "h1");
    quiet(&mut next);
    next.d.board.merge_into = MergeInto::PullRequests;
    next.d.board.sessions = b.d.board.sessions.clone();
    next.d.wt_answered.clear();
    next.d.wt_agg.clear();
    next.d.wt_repos.clear();
    next.d.restore_crown(serde_json::from_str(crown).unwrap());
    next.d.restore_forge(serde_json::from_str(forge).unwrap());
    next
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
    let mut b = first_merged("looking");
    pass(&mut b, &[api(Merged), web(Merged)]);
    b.d.crown_recheck.insert(b.worker, Default::default());
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "still to be heard");
    b.d.crown_recheck.remove(b.worker);
    assert!(tick(&mut b).contains("merged"));
    assert!(!stands(&b));

    // A PR opened meanwhile is one more to wait for.
    let mut b = first_merged("opened");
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
    let mut b = first_merged("closed");
    let said = pass(&mut b, &[api(Merged), web(Closed)]);
    assert!(said.contains("closed #2, the rest merged"), "{said}");
    assert!(!stands(&b));
    assert_eq!(pass(&mut b, &[api(Merged), web(Closed)]), "");
    assert_eq!(tick(&mut b), "");

    let mut b = first_merged("closed-two");
    let old = of("web", pr(3, Closed, "h3", &[]));
    pass(&mut b, &[api(Merged), web(Open), old.clone()]);
    let said = pass(&mut b, &[api(Merged), web(Closed), old]);
    assert!(said.contains("closed #3 #2, the rest merged"), "{said}");

    // On a ticket nobody watches it is no news, as before.
    let mut b = first_merged("closed-unwatched");
    b.d.board.sessions[0].started_by = Some(b.crown);
    b.d.crown_watched.clear();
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

/// Only an open PR keeps a watch: a commit nobody opened one from does not.
#[test]
fn a_stray_commit_keeps_no_watch() {
    let mut b = watched("stray");
    pass(&mut b, &[api(Open)]);
    let said = pass(&mut b, &[api(Merged)]);
    assert!(said.contains("merged #1"), "{said}");
    assert!(!b.d.wt_agg[&b.worker].merged, "web's commit is unmerged");
    assert!(!stands(&b));
}

/// A PR the agent reviewed, or its Summary names, is the watch's as it is the
/// wake's: its merge counts, and it keeps the watch while open, whichever of
/// the two goes first.
#[test]
fn a_reviewed_pr_counts_for_the_watch_as_it_does_for_the_wake() {
    let theirs = |state| Pr { reviewed: true, ..web(state) };

    let mut b = watched("theirs-first");
    pass(&mut b, &[api(Open), theirs(Open)]);
    let said = pass(&mut b, &[api(Open), theirs(Merged)]);
    assert!(said.contains("merged #2"), "{said}");
    assert!(stands(&b), "#1 is open");
    let said = pass(&mut b, &[api(Closed), theirs(Merged)]);
    assert!(said.contains("closed #1, the rest merged"), "{said}");
    assert!(!stands(&b));

    for (state, line) in [(Merged, "merged #2"), (Closed, "closed #2, the rest merged")] {
        let mut b = watched("theirs-last");
        pass(&mut b, &[api(Open), theirs(Open)]);
        let said = pass(&mut b, &[api(Merged), theirs(Open)]);
        assert!(said.contains("merged #1"), "{said}");
        tick(&mut b);
        assert!(stands(&b), "#2 is open");
        let said = pass(&mut b, &[api(Merged), theirs(state)]);
        assert!(said.contains(line), "{said}");
        assert!(!stands(&b));
    }

    // Its line taken off the Summary, it is no PR of the ticket to wait for.
    let mut b = watched("theirs-gone");
    pass(&mut b, &[api(Open), theirs(Open)]);
    pass(&mut b, &[api(Merged), theirs(Open)]);
    let said = pass(&mut b, &[api(Merged)]);
    assert!(said.contains("#2 off the ticket, the rest merged"), "{said}");
    assert!(!stands(&b));
}

/// A branch that landed before the watch is no merge under it: PRs opened
/// since and all closed leave the watch, and one that merges ends it.
#[test]
fn a_landing_from_before_the_watch_ends_none() {
    let side = |n, state| of("api", pr(n, state, "side", &[]));
    let mut b = watched("landed-before");
    b.d.crown_watched.clear();
    legs(&mut b, &[("api", "h1")]);
    pass(&mut b, &[api(Open)]);
    pass(&mut b, &[api(Merged)]);
    tick(&mut b);
    assert!(b.d.wt_agg[&b.worker].merged);
    b.d.crown_watched.insert(b.worker);

    assert_eq!(pass(&mut b, &[api(Merged), side(3, Open), side(4, Open)]), "");
    assert_eq!(pass(&mut b, &[api(Merged), side(3, Closed), side(4, Open)]), "");
    assert_eq!(pass(&mut b, &[api(Merged), side(3, Closed), side(4, Closed)]), "");
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "none merged under it");

    pass(&mut b, &[api(Merged), side(5, Open)]);
    let said = pass(&mut b, &[api(Merged), side(5, Merged)]);
    assert!(said.contains("merged #5"), "{said}");
    assert!(!stands(&b));
}

/// Two repositories' PRs with one number are two PRs: the read that finds
/// `web#1` merged, after git said its landing, does not say `api#1`'s again.
#[test]
fn one_number_in_two_repositories_is_two_prs() {
    let web1 = |state| of("web", pr(1, state, "h2", &[]));
    let mut b = watched("same-number");
    pass(&mut b, &[api(Open), web1(Open)]);
    let said = pass(&mut b, &[api(Merged), web1(Open)]);
    assert!(said.contains("merged #1"), "{said}");
    let mut landed = b.d.wt_repos[&b.worker].clone();
    landed.iter_mut().for_each(|l| l.merged = true);
    b.d.set_ticket_agg(b.worker, &landed);
    b.d.wt_repos.insert(b.worker, landed);
    assert!(tick(&mut b).contains("merged"));
    assert!(stands(&b), "web#1 read open last");
    assert_eq!(pass(&mut b, &[api(Merged), web1(Merged)]), "", "said once");
    assert_eq!(tick(&mut b), "");
    assert!(!stands(&b));
}

/// The crown's own read of the ticket takes the last landing off the queue,
/// and ends the watch there and then.
#[test]
fn a_read_that_takes_the_last_landing_ends_the_watch() {
    let mut b = first_merged("read");
    pass(&mut b, &[api(Merged), web(Merged)]);
    assert!(stands(&b) && b.d.crown_landed == [b.worker]);
    let root = b.d.paths.repo_root.clone();
    let status = BindingStatus::Attached;
    let bound = Binding::new(root, "msmn/worker".into(), "base".into(), "h1".into(), status);
    b.d.worktrees.insert(b.worker, bound);
    let mut view = b.d.agent_ticket_view(b.worker).unwrap();
    b.d.crown_reads(&mut view, b.worker, false);
    assert!(!stands(&b));
    assert_eq!(tick(&mut b), "", "the read said it");
}

/// The daemon that queued the last landing goes before its tick: the next
/// one says it, and ends the watch.
#[test]
fn a_landing_queued_across_a_restart_is_said_and_ends_the_watch() {
    let mut b = watched("restart-queued");
    legs(&mut b, &[("api", "h1")]);
    pass(&mut b, &[api(Open)]);
    assert_eq!(pass(&mut b, &[api(Merged)]), "");
    assert_eq!(b.d.crown_landed, [b.worker]);

    let (crown, forge) = saved(&b);
    let mut landed = b.d.wt_repos[&b.worker].clone();
    landed[0].merged = true;
    let mut b = restarted(&b, &crown, &forge);
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "the branch is unread");
    // The first read of the branch finds it merged: no edge to say it by.
    b.d.set_ticket_agg(b.worker, &landed);
    b.d.wt_repos.insert(b.worker, landed);
    assert!(tick(&mut b).contains("merged"));
    assert!(!stands(&b));
}

/// The last PR closed as the daemon went: the next one finds the watch over
/// from what both files say, once the restart's look is in.
#[test]
fn a_watch_over_at_a_restart_ends_after_it() {
    let mut b = first_merged("restart-over");
    let (crown, _) = saved(&b);
    pass(&mut b, &[api(Merged), web(Closed)]);
    let (_, forge) = saved(&b);

    let mut b = restarted(&b, &crown, &forge);
    legs(&mut b, &[("api", "h1"), ("web", "h2")]);
    assert!(b.d.crown_recheck.contains_key(b.worker));
    tick(&mut b);
    assert!(stands(&b), "the restart's look is owed");
    b.d.crown_recheck.remove(b.worker);
    tick(&mut b);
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
