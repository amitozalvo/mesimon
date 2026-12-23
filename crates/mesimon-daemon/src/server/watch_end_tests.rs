//! When a crown's watch ends on a ticket with several pull requests
//! (T-2054): at the merge or the closing that leaves none of them open, once
//! one merged under it, and never before the line that says so.

use std::collections::HashMap;

use mesimon_core::board::MergeInto;
use mesimon_core::command::{Command, Response};
use mesimon_core::forge::{JobRun, Pipeline, Pr, PrState, Remote};

use super::arrival_tests::{forge_bed, pr, quiet};
use super::crownask::ledger_tests::Bed;
use crate::forge::{Cli, Query, RepoQuery, RepoReport, Sample, TicketQuery};
use crate::worktree::{Binding, BindingStatus, RepoFlags};
use PrState::{Closed, Merged, Open};

/// A person's ticket the crown watches, a leg of `o/api` at `h1` and one of
/// `o/web` at `h2`, both read ahead.
pub(super) fn watched(name: &str) -> Bed {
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
pub(super) fn first_merged(name: &str) -> Bed {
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
    bind(&mut next);
    next
}

/// The worker's branch, so that a sample is owed of it.
fn bind(b: &mut Bed) {
    let root = b.d.paths.repo_root.clone();
    let status = BindingStatus::Attached;
    let bound = Binding::new(root, "msmn/worker".into(), "base".into(), "h1".into(), status);
    b.d.worktrees.insert(b.worker, bound);
}

/// The branch as a sample reads it: `o/api`'s one leg at `tip`.
fn sampled(b: &mut Bed, tip: &str, merged: bool) {
    let mut legs = b.d.wt_repos.get(&b.worker).cloned().unwrap_or_default();
    legs.truncate(1);
    legs.resize_with(1, || RepoFlags { base_oid: "base".into(), ..Default::default() });
    legs[0].name = "api".into();
    legs[0].base = "main".into();
    (legs[0].tip, legs[0].merged) = (tip.into(), merged);
    legs[0].ahead = u32::from(!merged);
    b.d.set_ticket_agg(b.worker, &legs);
    b.d.wt_repos.insert(b.worker, legs);
}

/// The crown's own `watch_ticket`.
fn watch(b: &mut Bed) {
    watches(b, false);
}

/// Its `unwatch`.
fn unwatch(b: &mut Bed) {
    watches(b, true);
}

fn watches(b: &mut Bed, unwatch: bool) {
    let mut crown = b.d.board.sessions[0].clone();
    (crown.ticket, crown.id) = (b.crown, uuid::Uuid::from_u128(2054));
    let sid = crown.id;
    b.d.board.sessions.push(crown);
    let seen = Some(b.d.seen_token(b.worker));
    let cmd = Command::AgentWatchTicket { key: "T-2".into(), unwatch, seen };
    let reply = b.d.handle_agent(sid, cmd);
    assert!(matches!(reply, Response::AgentTicketUpdated { .. }), "{reply:?}");
}

/// `o/api`'s PR 1 at `h1`, and `o/web`'s PR 2 at `h2`.
pub(super) fn api(state: PrState) -> Pr {
    of("api", pr(1, state, "h1", &[]))
}

pub(super) fn web(state: PrState) -> Pr {
    of("web", pr(2, state, "h2", &[]))
}

fn of(repo: &str, mut p: Pr) -> Pr {
    p.repo = format!("o/{repo}");
    p.url = format!("https://github.com/o/{repo}/pull/{}", p.number);
    p.pipeline = mesimon_core::forge::Pipeline::None;
    p
}

/// A forge pass that read `set`, and the crown's line for it, taken.
pub(super) fn pass(b: &mut Bed, set: &[Pr]) -> String {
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
    b.d.crown_recheck.insert(mesimon_core::seat::SeatKey::primary(b.worker), Default::default());
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "still to be heard");
    b.d.crown_recheck.remove(mesimon_core::seat::SeatKey::primary(b.worker));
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
    bind(&mut b);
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
    assert!(b.d.crown_recheck.contains_key(mesimon_core::seat::SeatKey::primary(b.worker)));
    tick(&mut b);
    assert!(stands(&b), "the restart's look is owed");
    b.d.crown_recheck.remove(mesimon_core::seat::SeatKey::primary(b.worker));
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

/// A pass's own read of `o/api` and `o/web` through a stub `gh`, whose list of
/// `o/web` holds `listed` PRs of nobody's ticket. `theirs` is what the
/// Summary names.
fn read_by_gh(b: &mut Bed, listed: usize, theirs: &[&str]) -> String {
    use std::os::unix::fs::PermissionsExt;
    let dir = b.d.paths.state_dir.join(format!("gh-{listed}-{}", theirs.len()));
    std::fs::create_dir_all(&dir).unwrap();
    let row = |n: usize, repo: &str, state: &str| {
        format!(
            r#"{{"number":{n},"title":"t","url":"https://github.com/o/{repo}/pull/{n}","state":"{state}","headRefName":"b{n}","headRefOid":"x{n}","baseRefName":"main","updatedAt":"2026-12-23T10:00:00Z"}}"#
        )
    };
    let rows: Vec<String> = (900..900 + listed).map(|n| row(n, "web", "OPEN")).collect();
    std::fs::write(dir.join("list"), format!("[{}]", rows.join(","))).unwrap();
    std::fs::write(dir.join("two"), row(2, "web", "OPEN")).unwrap();
    let bin = dir.join("gh");
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n  'pr list'*o/web*) cat '{0}/list' ;;\n  'pr view 2'*) cat \
         '{0}/two' ;;\n  'pr list'*) echo '[]' ;;\n  *) exit 1 ;;\nesac\n",
        dir.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let repos: Vec<Remote> =
        ["web"].map(|r| Remote { host: "github.com".into(), path: format!("o/{r}") }).into();
    let query = Query {
        repos: repos
            .iter()
            .map(|remote| RepoQuery {
                remote: remote.clone(),
                cli: Cli { forge: mesimon_core::forge::Forge::GitHub, bin: bin.clone() },
                viewer: None,
                dir: dir.clone(),
            })
            .collect(),
        tickets: vec![TicketQuery {
            ticket: b.worker,
            branch: String::new(),
            multi_repo: true,
            legs: Vec::new(),
            created: Vec::new(),
            theirs: theirs.iter().map(|u| u.to_string()).collect(),
            repos,
            held: b.d.forge.sets[&b.worker].clone(),
            aside: Vec::new(),
        }],
        others: true,
        ..Default::default()
    };
    let at = b.d.forge.at_ms[&b.worker] + 1;
    let mut sample = crate::forge::sample(crate::forge::prepare(query, at), at);
    // `o/api`'s part, its PR merged, is another repository's read.
    let set = sample.sets.get_mut(&b.worker).unwrap();
    set.push(api(Merged));
    b.d.absorb_forge(sample);
    news(b)
}

/// A PR the Summary alone named leaves the ticket with its line, though its
/// repository's list came back full and so cut it off. Named, it stays.
#[test]
fn a_full_list_keeps_no_pr_the_summary_dropped() {
    let url = "https://github.com/o/web/pull/2";
    for listed in [99, 100] {
        let mut b = watched("full-list");
        let theirs = |state| Pr { reviewed: true, ..web(state) };
        pass(&mut b, &[api(Open), theirs(Open)]);
        assert!(pass(&mut b, &[api(Merged), theirs(Open)]).contains("merged #1"));

        assert_eq!(read_by_gh(&mut b, listed, &[url]), "", "{listed}: still named");
        let held = &b.d.forge.sets[&b.worker];
        assert!(held.iter().any(|p| p.number == 2 && p.reviewed), "{listed}: {held:?}");
        assert!(stands(&b));

        let said = read_by_gh(&mut b, listed, &[]);
        assert!(said.contains("#2 off the ticket, the rest merged"), "{listed}: {said}");
        assert!(!stands(&b), "{listed}");
    }
}

/// A branch that landed by hand, with no PR, was said as its base's merge. A
/// PR of that tip into another branch is a merge of its own, whether the
/// landing came before the watch or under it.
#[test]
fn a_pr_merged_from_a_tip_that_landed_by_hand_is_said() {
    let release = |state| Pr { target_ref: "release".into(), ..api(state) };
    for under in [false, true] {
        let mut b = watched("by-hand");
        legs(&mut b, &[("api", "h1")]);
        if !under {
            b.d.crown_watched.clear();
        }
        // Under the watch, another PR open keeps it past the landing.
        pass(&mut b, &[web(Open)]);
        sampled(&mut b, "h1", true);
        assert_eq!(tick(&mut b).contains("merged"), under);
        if !under {
            watch(&mut b);
        }
        assert_eq!(pass(&mut b, &[release(Open), web(Open)]), "");
        let said = pass(&mut b, &[release(Merged), web(Open)]);
        assert!(said.contains("merged #1"), "{under}: {said}");
        assert!(stands(&b), "#2 is open");
        assert!(pass(&mut b, &[release(Merged), web(Merged)]).contains("merged #2"));
        assert!(!stands(&b));
    }

    // Into the base itself, it ends a watch begun after the landing too.
    let mut b = watched("by-hand-base");
    legs(&mut b, &[("api", "h1")]);
    b.d.crown_watched.clear();
    pass(&mut b, &[api(Open)]);
    sampled(&mut b, "h1", true);
    tick(&mut b);
    watch(&mut b);
    assert!(pass(&mut b, &[api(Merged)]).contains("merged #1"));
    assert!(!stands(&b));
}

/// A landing already queued when `watch_ticket` came is told, and is no merge
/// under the watch: PRs that then close unmerged leave it, whether the tick
/// or the closings come first, and across a restart. One that merges ends it.
#[test]
fn a_landing_queued_before_the_watch_is_none_of_its_merges() {
    let side = |n, state| of("api", pr(n, state, "side", &[]));
    let queued_with = |sides: &[Pr]| {
        let with = |state| [&[api(state)], sides].concat();
        let mut b = watched("queued-before");
        b.d.crown_watched.clear();
        legs(&mut b, &[("api", "h1")]);
        pass(&mut b, &with(Open));
        assert_eq!(pass(&mut b, &with(Merged)), "");
        assert_eq!(b.d.crown_landed, [b.worker]);
        watch(&mut b);
        b
    };
    let queued = || queued_with(&[side(3, Open), side(4, Open)]);

    let mut b = queued();
    assert!(tick(&mut b).contains("merged"), "told all the same");
    pass(&mut b, &[api(Merged), side(3, Closed), side(4, Open)]);
    assert_eq!(pass(&mut b, &[api(Merged), side(3, Closed), side(4, Closed)]), "");
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "none merged under it");
    pass(&mut b, &[api(Merged), side(5, Open)]);
    assert!(pass(&mut b, &[api(Merged), side(5, Merged)]).contains("merged #5"));
    assert!(!stands(&b));

    let mut b = queued();
    let said = pass(&mut b, &[api(Merged), side(3, Closed), side(4, Closed)]);
    assert!(!said.contains("closed"), "{said}");
    assert!(tick(&mut b).contains("merged"));
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "none merged under it");

    // The crown's own read takes it off the queue, and credits it no more.
    let mut b = queued_with(&[]);
    bind(&mut b);
    let mut view = b.d.agent_ticket_view(b.worker).unwrap();
    b.d.crown_reads(&mut view, b.worker, false);
    assert!(b.d.crown_landed.is_empty(), "the read said it");
    pass(&mut b, &[api(Merged), side(3, Open), side(4, Open)]);
    pass(&mut b, &[api(Merged), side(3, Closed), side(4, Closed)]);
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b));

    // A PR merged under the watch before the tick is the watch's.
    let mut b = queued();
    pass(&mut b, &[api(Merged), side(3, Merged), side(4, Closed)]);
    tick(&mut b);
    assert!(!stands(&b), "#3 merged under it");

    for stray in [false, true] {
        let b = queued();
        let (crown, forge) = saved(&b);
        let mut b = restarted(&b, &crown, &forge);
        assert_eq!(tick(&mut b), "");
        sampled(&mut b, if stray { "h9" } else { "h1" }, !stray);
        assert_eq!(tick(&mut b).contains("merged"), !stray);
        pass(&mut b, &[api(Merged), side(3, Closed), side(4, Closed)]);
        assert_eq!(tick(&mut b), "");
        assert!(stands(&b), "none merged under it");
    }
}

/// The last PR merged and the branch took a commit before the merge was told:
/// no landing is read any more, in this daemon or the one after a restart,
/// and the merge is said from the forge's read of it, once.
#[test]
fn a_merge_is_said_though_the_branch_moved_on_before_it_was() {
    for (two, restart) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("two {two}, restart {restart}");
        let mut b = if two { first_merged("moved-on") } else { watched("moved-on") };
        let last = if two {
            pass(&mut b, &[api(Merged), web(Merged)])
        } else {
            legs(&mut b, &[("api", "h1")]);
            pass(&mut b, &[api(Open)]);
            pass(&mut b, &[api(Merged)])
        };
        assert_eq!(last, "", "{case}: the flags' to say");
        assert_eq!(b.d.crown_landed, [b.worker], "{case}");
        if restart {
            let (crown, forge) = saved(&b);
            b = restarted(&b, &crown, &forge);
            assert_eq!(tick(&mut b), "", "{case}: the branch is unread");
            assert!(stands(&b), "{case}");
        }
        sampled(&mut b, "h9", false);
        if b.d.crown_recheck.contains_key(mesimon_core::seat::SeatKey::primary(b.worker)) {
            assert_eq!(tick(&mut b), "", "{case}: the restart's look is owed");
            assert!(stands(&b), "{case}");
            b.d.crown_recheck.remove(mesimon_core::seat::SeatKey::primary(b.worker));
        }
        let said = tick(&mut b);
        assert!(said.contains(if two { "merged #2" } else { "merged #1" }), "{case}: {said}");
        assert!(!stands(&b), "{case}");
        let set = if two { vec![api(Merged), web(Merged)] } else { vec![api(Merged)] };
        assert_eq!(pass(&mut b, &set), "", "{case}: said once");
        assert_eq!(tick(&mut b), "", "{case}");
    }
}

/// The same with a PR still open: the merge is said, and the watch goes on to
/// that PR's own end. A landing git alone saw is said without a PR's number.
#[test]
fn a_merge_said_late_keeps_the_watch_for_an_open_pr() {
    let mut b = watched("late-open");
    legs(&mut b, &[("api", "h1")]);
    pass(&mut b, &[api(Open), web(Open)]);
    assert_eq!(pass(&mut b, &[api(Merged), web(Open)]), "");
    let (crown, forge) = saved(&b);
    let mut b = restarted(&b, &crown, &forge);
    sampled(&mut b, "h9", false);
    assert!(tick(&mut b).contains("merged #1"));
    assert!(stands(&b), "#2 is open");
    let said = pass(&mut b, &[api(Merged), web(Closed)]);
    assert!(said.contains("closed #2, the rest merged"), "{said}");
    assert!(!stands(&b));

    let mut b = watched("late-git");
    legs(&mut b, &[("api", "h1")]);
    sampled(&mut b, "h1", true);
    assert_eq!(b.d.crown_landed, [b.worker]);
    let (crown, forge) = saved(&b);
    let mut b = restarted(&b, &crown, &forge);
    sampled(&mut b, "h9", false);
    let said = tick(&mut b);
    assert!(said.contains("its branch merged"), "{said}");
    assert!(!stands(&b));
}

/// A daemon that died between `crown.json` and `forge.json` reads the merge's
/// edge again, and says it once, whether that read or the tick comes first.
#[test]
fn a_merge_whose_edge_is_read_again_is_said_once() {
    for tick_first in [false, true] {
        let mut b = watched("edge-again");
        legs(&mut b, &[("api", "h1")]);
        pass(&mut b, &[api(Open)]);
        let (_, forge) = saved(&b);
        pass(&mut b, &[api(Merged)]);
        let (crown, _) = saved(&b);
        let mut b = restarted(&b, &crown, &forge);
        if tick_first {
            sampled(&mut b, "h9", false);
            assert_eq!(tick(&mut b), "", "the read to come says it");
            assert!(stands(&b));
        }
        let said = pass(&mut b, &[api(Merged)]);
        assert!(said.contains("merged #1"), "tick first {tick_first}: {said}");
        sampled(&mut b, "h9", false);
        assert_eq!(tick(&mut b), "", "tick first {tick_first}");
        assert!(!stands(&b), "tick first {tick_first}");
    }
}

/// A line that said the landing before the tick could leaves nothing to say
/// when the branch then moves on: `the rest merged`, the branch having moved
/// before that read or after it, or any other news beside the landing.
#[test]
fn a_landing_said_in_another_line_is_not_said_again() {
    for moved_first in [false, true] {
        let mut b = watched("rest-merged");
        legs(&mut b, &[("api", "h1")]);
        pass(&mut b, &[api(Open), web(Open)]);
        if moved_first {
            assert_eq!(pass(&mut b, &[api(Merged), web(Open)]), "");
            sampled(&mut b, "h9", false);
        }
        let said = pass(&mut b, &[api(Merged), web(Closed)]);
        assert!(said.contains("closed #2, the rest merged"), "{moved_first}: {said}");
        sampled(&mut b, "h9", false);
        assert_eq!(tick(&mut b), "", "moved first {moved_first}");
        assert!(!stands(&b), "moved first {moved_first}");
    }

    let approved = Pr { review: mesimon_core::forge::Review::Approved, ..web(Open) };
    let mut b = watched("beside-news");
    legs(&mut b, &[("api", "h1")]);
    pass(&mut b, &[api(Open), web(Open)]);
    let said = pass(&mut b, &[api(Merged), approved.clone()]);
    assert!(said.contains("merge_state merged") && said.contains("approved #2"), "{said}");
    sampled(&mut b, "h9", false);
    assert_eq!(tick(&mut b), "");
    assert!(stands(&b), "#2 is open");
    let said = pass(&mut b, &[api(Merged), Pr { state: Closed, ..approved }]);
    assert!(said.contains("closed #2, the rest merged"), "{said}");
    assert!(!stands(&b));
}

/// `api` or `web`, deployed to `staging`.
fn deployed(mut p: Pr) -> Pr {
    p.deployed = vec!["staging".into()];
    p
}

/// `api` merged, its pipeline's `test` failed at `ended_ms`.
fn broken(ended_ms: u64) -> Pr {
    let mut p = api(Merged);
    p.pipeline = Pipeline::Failed("test".into());
    p.failed_runs = vec![JobRun { job: "test".into(), ended_ms }];
    p
}

/// A watch over at its last merge, both said.
fn over(name: &str) -> Bed {
    let mut b = first_merged(name);
    pass(&mut b, &[api(Merged), web(Merged)]);
    tick(&mut b);
    assert!(!stands(&b));
    b
}

/// T-1995: the watch ends at the last merge, and what the forge says of its
/// merges after that still wakes the crown, once each and across a restart:
/// a deployment, a failed pipeline, and its retry's (T-1960).
#[test]
fn news_of_a_watchs_merges_is_heard_after_its_end() {
    let mut b = over("after");
    let said = pass(&mut b, &[api(Merged), deployed(web(Merged))]);
    assert!(said.contains("deployed to staging #2") && !said.contains("merged #"), "{said}");
    assert_eq!(pass(&mut b, &[api(Merged), deployed(web(Merged))]), "");
    let said = pass(&mut b, &[broken(1_000), deployed(web(Merged))]);
    assert!(said.contains("pipeline failed #1: test"), "{said}");
    assert_eq!(pass(&mut b, &[broken(1_000), deployed(web(Merged))]), "");
    let (crown, forge) = saved(&b);
    let mut b = restarted(&b, &crown, &forge);
    assert!(!stands(&b));
    assert_eq!(pass(&mut b, &[broken(1_000), deployed(web(Merged))]), "");
    let said = pass(&mut b, &[broken(2_000), deployed(web(Merged))]);
    assert!(said.contains("pipeline failed again #1: test"), "{said}");
    assert_eq!(pass(&mut b, &[broken(2_000), deployed(web(Merged))]), "");
}

/// The rest of the ticket is the person's after the end: a later PR's news
/// and its merge, on the same branch and in the read that finds the watch's
/// own merge deployed, are none of the crown's.
#[test]
fn a_later_pr_is_none_of_an_ended_watchs_news() {
    let mut b = over("later-news");
    let later = |state, tip| of("api", pr(3, state, tip, &[]));
    sampled(&mut b, "h3", false);
    let mut conflicted = later(Open, "h3");
    conflicted.conflict = true;
    assert_eq!(pass(&mut b, &[api(Merged), web(Merged), conflicted]), "");
    let said = pass(&mut b, &[api(Merged), deployed(web(Merged)), deployed(later(Merged, "h3"))]);
    assert!(said.contains("deployed to staging #2"), "{said}");
    assert!(!said.contains("#3") && !said.contains("merged"), "{said}");
    assert_eq!(tick(&mut b), "");
}

/// `unwatch` is the crown's own end: before the merge nothing follows it,
/// after it the merges' news stops. A watch begun again takes the place of
/// what the last one left, and each of the person's stops ends both.
#[test]
fn unwatch_and_the_persons_stops_end_the_news_too() {
    let news = |b: &mut Bed| pass(b, &[api(Merged), deployed(web(Merged))]);
    let mut b = first_merged("unwatched-before");
    unwatch(&mut b);
    pass(&mut b, &[api(Merged), web(Merged)]);
    tick(&mut b);
    assert_eq!(news(&mut b), "");

    let mut b = over("unwatched-after");
    unwatch(&mut b);
    assert_eq!(news(&mut b), "");

    let mut b = over("watched-again");
    watch(&mut b);
    assert!(b.d.crown_followed.is_empty() && stands(&b));
    assert!(news(&mut b).contains("deployed to staging #2"));

    let mut b = over("switched-off");
    b.d.set_crown_watches(false);
    assert_eq!(news(&mut b), "");

    let mut b = over("uncrowned");
    b.d.drop_crown_wakes();
    assert!(b.d.crown_followed.is_empty());

    let mut b = over("archived");
    let worker = b.worker;
    b.d.drop_crown_if(worker);
    assert_eq!(news(&mut b), "");
}

/// Git saw the merge before any read found the PR, so the watch ended with
/// none in the set: the PR first read merged at that tip is the watch's.
#[test]
fn a_pr_first_read_after_the_end_is_the_watchs_where_its_tip_landed() {
    let mut b = watched("unread");
    legs(&mut b, &[("api", "h1")]);
    pass(&mut b, &[]);
    let mut landed = b.d.wt_repos[&b.worker].clone();
    landed[0].merged = true;
    b.d.set_ticket_agg(b.worker, &landed);
    b.d.wt_repos.insert(b.worker, landed);
    assert!(tick(&mut b).contains("merged"));
    assert!(!stands(&b));
    assert_eq!(pass(&mut b, &[api(Merged)]), "", "its merge was told");
    let said = pass(&mut b, &[deployed(api(Merged))]);
    assert!(said.contains("deployed to staging #1"), "{said}");
}

/// `o/api`'s PR 3 from the tip that landed, into `target`, its pipeline
/// failed and itself deployed: the person's, after the watch.
fn same_tip(target: &str) -> Pr {
    let mut p = Pr { target_ref: target.into(), ..deployed(broken(9_000)) };
    (p.number, p.merged_ms) = (3, 30);
    (p.url, p.merge_oid) = ("https://github.com/o/api/pull/3".into(), "m3".into());
    p
}

/// The tip a watch saw land is its PR's. Another one the person merges from
/// that tip later, into a release branch or the same one, is not the
/// watch's, in one read with that PR's own news or alone.
#[test]
fn a_later_pr_from_the_landed_tip_is_none_of_the_watchs_news() {
    for target in ["release", "main"] {
        let mut b = over("same-tip");
        assert_eq!(pass(&mut b, &[api(Merged), web(Merged), same_tip(target)]), "", "{target}");
        let said = pass(&mut b, &[deployed(api(Merged)), web(Merged), same_tip(target)]);
        assert!(said.contains("deployed to staging #1") && !said.contains("#3"), "{said}");
    }
}

/// A landing no read had found a PR for waits for one of its repository into
/// its branch, across a restart, and for one alone.
#[test]
fn an_unread_landing_takes_one_pr_of_its_repository_and_branch() {
    let mut b = watched("one-landing");
    legs(&mut b, &[("api", "h1")]);
    pass(&mut b, &[]);
    let mut landed = b.d.wt_repos[&b.worker].clone();
    landed[0].merged = true;
    b.d.set_ticket_agg(b.worker, &landed);
    b.d.wt_repos.insert(b.worker, landed);
    tick(&mut b);
    assert!(!stands(&b));
    let (crown, forge) = saved(&b);
    let mut b = restarted(&b, &crown, &forge);
    legs(&mut b, &[("api", "h1")]);

    let release = same_tip("release");
    let mut elsewhere = of("web", pr(4, Merged, "h1", &[]));
    assert_eq!(pass(&mut b, &[release.clone(), elsewhere.clone()]), "");
    elsewhere = deployed(elsewhere);
    assert_eq!(pass(&mut b, &[release.clone(), elsewhere.clone()]), "");

    pass(&mut b, &[release.clone(), elsewhere.clone(), api(Merged)]);
    let said = pass(&mut b, &[release.clone(), elsewhere.clone(), deployed(api(Merged))]);
    assert!(said.contains("deployed to staging #1"), "{said}");
    assert!(!said.contains("#3") && !said.contains("#4"), "{said}");
    let mut later = same_tip("main");
    (later.number, later.url) = (5, "https://github.com/o/api/pull/5".into());
    assert_eq!(pass(&mut b, &[release, elsewhere, deployed(api(Merged)), later]), "");
}

/// A ticket the crown started hears all of it as before, no watch about.
#[test]
fn a_crown_started_tickets_deploy_wakes_as_before() {
    let mut b = watched("started");
    b.d.crown_watched.clear();
    b.d.board.sessions[0].started_by = Some(b.crown);
    pass(&mut b, &[api(Open), web(Open)]);
    pass(&mut b, &[api(Merged), web(Merged)]);
    tick(&mut b);
    let said = pass(&mut b, &[api(Merged), deployed(web(Merged))]);
    assert!(said.contains("deployed to staging #2"), "{said}");
    assert!(b.d.crown_followed.is_empty());
}
