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

/// Whole passes over a stand-in CLI: `rules` are what a call holds and what
/// it answers, first match first, and any other call fails. The query is the
/// daemon's own, so what it tells the worker is what a pass works from.
#[cfg(unix)]
fn whole_pass(
    b: &mut Bed,
    forge: mesimon_core::forge::Forge,
    paths: &[&str],
    rules: &[(&str, &str)],
) {
    let query = b.d.forge_query(None).unwrap();
    pass_of(b, query, forge, paths, rules);
}

#[cfg(unix)]
fn pass_of(
    b: &mut Bed,
    mut query: crate::forge::Query,
    forge: mesimon_core::forge::Forge,
    paths: &[&str],
    rules: &[(&str, &str)],
) {
    use crate::forge::{Cli, RepoQuery};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut script = "#!/bin/sh\ncase \"$*\" in\n".to_string();
    for (n, (words, answer)) in rules.iter().enumerate() {
        let body = dir.path().join(format!("body{n}"));
        std::fs::write(&body, answer).unwrap();
        script.push_str(&format!("  *'{words}'*) cat '{}' ;;\n", body.display()));
    }
    script.push_str("  *) exit 1 ;;\nesac\n");
    let bin = dir.path().join("cli");
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let host = match forge {
        mesimon_core::forge::Forge::GitHub => "github.com",
        mesimon_core::forge::Forge::GitLab => "gitlab.com",
    };
    query.repos = paths
        .iter()
        .map(|path| RepoQuery {
            remote: mesimon_core::forge::Remote { host: host.into(), path: path.to_string() },
            cli: Cli { forge, bin: bin.clone() },
            viewer: Some("me".into()),
            dir: dir.path().to_path_buf(),
        })
        .collect();
    let at = b.d.forge.at_ms.get(&b.worker).map_or(PASS_MS, |at| at + 60_000);
    let sample = crate::forge::sample(crate::forge::prepare(query, at), at);
    b.d.absorb_forge(sample);
}

/// 2027-01-15, weeks after the merges below.
#[cfg(unix)]
const PASS_MS: u64 = 1_800_000_000_000;

/// Two merged PRs of one GitHub repository, both green at their heads: the
/// newer one's merge commit passed, the older one's failed.
#[cfg(unix)]
fn two_merged() -> (Vec<Pr>, Vec<(&'static str, &'static str)>) {
    const LIST: &str = r#"[
        {"number":2,"url":"https://github.com/o/r/pull/2","state":"MERGED","headRefOid":"h2",
         "headRefName":"b","baseRefName":"main","mergeCommit":{"oid":"m2"},
         "updatedAt":"2026-12-02T10:00:00Z","mergedAt":"2026-12-02T10:00:00Z",
         "statusCheckRollup":[{"name":"t","status":"COMPLETED","conclusion":"SUCCESS"}]},
        {"number":1,"url":"https://github.com/o/r/pull/1","state":"MERGED","headRefOid":"h1",
         "headRefName":"b","baseRefName":"main","mergeCommit":{"oid":"m1"},
         "updatedAt":"2026-12-01T10:00:00Z","mergedAt":"2026-12-01T10:00:00Z",
         "statusCheckRollup":[{"name":"t","status":"COMPLETED","conclusion":"SUCCESS"}]}]"#;
    let rules = vec![
        ("pr list", LIST),
        (
            "commits/m1/check-runs",
            r#"{"check_runs":[{"name":"deploy","status":"completed","conclusion":"failure"}]}"#,
        ),
        (
            "commits/m2/check-runs",
            r#"{"check_runs":[{"name":"deploy","status":"completed","conclusion":"success"}]}"#,
        ),
        ("/status", r#"{"state":"pending","statuses":[]}"#),
    ];
    (mesimon_core::forge::parse_gh("o/r", LIST), rules)
}

#[cfg(unix)]
fn gate(b: &Bed) -> Option<String> {
    mesimon_core::forge::entry_refusal(Some(&b.d.forge.sets[&b.worker]), Some(false))
}

/// The newer of two merges set aside, the older one's merge commit is the
/// one the gate judges, days old and never read: a pass reads it, and its
/// head's green is not taken for it, before that pass or after.
#[cfg(unix)]
#[test]
fn the_newest_merge_that_counts_is_read_and_its_heads_green_passes_no_gate() {
    let github = mesimon_core::forge::Forge::GitHub;
    for cold in [true, false] {
        let mut b = forge_bed("older-merge", "h1");
        quiet(&mut b);
        let (set, rules) = two_merged();
        b.d.forge.sets.insert(b.worker, set);
        if !cold {
            whole_pass(&mut b, github, &["o/r"], &rules);
            assert_eq!(gate(&b), None, "#2 is the repository's newest, and passed");
        }
        press(&mut b, BLOCKER, true);
        if !cold {
            assert_eq!(gate(&b).as_deref(), Some("pipeline not read"), "#1's is not known yet");
        }
        whole_pass(&mut b, github, &["o/r"], &rules);
        assert_eq!(gate(&b).as_deref(), Some("pipeline failed: deploy"), "cold {cold}");
    }
}

/// The gate judges the ticket's own merges alone, so a newer one it only
/// reviewed hides no reading of its own either: failed, it says so, and
/// passed, it is let in.
#[cfg(unix)]
#[test]
fn a_newer_reviewed_merge_hides_no_reading_of_the_tickets_own() {
    let github = mesimon_core::forge::Forge::GitHub;
    for (word, refused) in [("failure", Some("pipeline failed: deploy")), ("success", None)] {
        let mut b = forge_bed("reviewed-merge", "h1");
        quiet(&mut b);
        let (mut set, mut rules) = two_merged();
        set[0].reviewed = true;
        let own = format!(
            r#"{{"check_runs":[{{"name":"deploy","status":"completed","conclusion":"{word}"}}]}}"#
        );
        rules[1].1 = &own;
        // The account's list holds no reviewed PR: it stands as last read.
        let listed = serde_json::from_str::<serde_json::Value>(rules[0].1).unwrap();
        let listed = serde_json::json!([listed[1]]).to_string();
        rules[0].1 = &listed;
        rules.push(("pr view 2", "[]"));
        b.d.forge.sets.insert(b.worker, set.clone());
        let summary = "https://github.com/o/r/pull/2";
        let mut query = b.d.forge_query(None).unwrap();
        query.others = true;
        query.tickets[0].theirs = vec![summary.into()];
        pass_of(&mut b, query, github, &["o/r"], &rules);
        assert_eq!(b.d.forge.sets[&b.worker].len(), 2, "both are the ticket's");
        assert_eq!(gate(&b).as_deref(), refused, "{word}");
    }
}

/// A merge no pass read is cached as nothing, and a `forge.json` of a build
/// that cached its head's word there is not believed.
#[cfg(unix)]
#[test]
fn a_heads_result_is_never_kept_as_its_merges() {
    let github = mesimon_core::forge::Forge::GitHub;
    let key = |oid: &str| ("o/r".to_string(), oid.to_string());
    let mut b = forge_bed("head-cache", "h1");
    quiet(&mut b);
    let (set, rules) = two_merged();
    b.d.forge.sets.insert(b.worker, set);
    whole_pass(&mut b, github, &["o/r"], &rules);
    let kept = &b.d.forge.commit_pipelines;
    assert_eq!(kept.get(&key("m2")).map(|(p, _)| p), Some(&Pipeline::Passed));
    assert_eq!(kept.get(&key("m1")), None, "superseded and never read");

    // As `336201a2` and before wrote it: `m1` at its head's word.
    let mut file = serde_json::to_value(crate::forge::ForgeFile::of(&b.d.forge)).unwrap();
    file["commits"] = serde_json::json!([
        {"repo": "o/r", "oid": "m1", "pipeline": "passed"},
        {"repo": "o/r", "oid": "m2", "pipeline": "passed"},
    ]);
    let mut next = forge_bed("head-cache-restart", "h1");
    quiet(&mut next);
    next.d.restore_forge(serde_json::from_value(file).unwrap());
    press(&mut next, BLOCKER, true);
    whole_pass(&mut next, github, &["o/r"], &rules);
    assert_eq!(gate(&next).as_deref(), Some("pipeline failed: deploy"));

    // This build's own file is: a pass read on the merge commit stands.
    let file = serde_json::to_string(&crate::forge::ForgeFile::of(&b.d.forge)).unwrap();
    let mut again = forge_bed("head-cache-again", "h1");
    again.d.restore_forge(serde_json::from_str(&file).unwrap());
    let kept = &again.d.forge.commit_pipelines;
    assert_eq!(kept.get(&key("m2")).map(|(p, _)| p), Some(&Pipeline::Passed));
}

/// `web` on production, and two merges of `app`, which has no environment:
/// the newer, set aside, still runs. The older one settled long ago, so the
/// proof is its to make and the ticket arrives. Where the proof cannot be
/// made, the page says why. The one aside is excused of nothing meanwhile,
/// so taken back it is waited for again.
#[cfg(unix)]
#[test]
fn a_settled_merge_is_proven_beside_a_newer_running_one_set_aside() {
    use mesimon_core::forge::Forge::GitLab;
    let mr = |repo: &str, number: u64, oid: &str, merged: &str| {
        format!(
            r#"{{"iid":{number},"state":"merged","sha":"h{oid}","merge_commit_sha":"{oid}",
                "source_branch":"b","target_branch":"main","merged_at":"{merged}",
                "updated_at":"{merged}",
                "web_url":"https://gitlab.com/o/{repo}/-/merge_requests/{number}"}}"#
        )
    };
    let web = mr("web", 3, "w3", "2026-12-01T09:00:00Z");
    let one = mr("app", 1, "a1", "2026-12-01T10:00:00Z");
    let two = mr("app", 2, "a2", "2026-12-02T10:00:00Z");
    let list = format!("[{two},{one},{web}]");
    let aside = "https://gitlab.com/o/app/-/merge_requests/2";
    for listed in [true, false] {
        let mut b = forge_bed("app-proof", "h1");
        quiet(&mut b);
        // No worktree of its own: nothing but the forge holds it.
        b.d.wt_repos.clear();
        let mut set = mesimon_core::forge::parse_glab("o/app", &format!("[{two},{one}]"));
        set.extend(mesimon_core::forge::parse_glab("o/web", &format!("[{web}]")));
        b.d.forge.sets.insert(b.worker, set);
        let mut rules = vec![
            ("merge_requests?", list.as_str()),
            ("sha=a2", r#"[{"id":9,"status":"running","ref":"main"}]"#),
            ("/pipelines?", r#"[{"id":8,"status":"success","ref":"main"}]"#),
            ("o%2Fweb/deployments?", r#"[{"status":"success","sha":"w3"}]"#),
            ("o%2Fapp/deployments?", "[]"),
        ];
        if listed {
            rules.push(("/environments?", "[]"));
        }
        whole_pass(&mut b, GitLab, &["o/app", "o/web"], &rules);
        assert_eq!(column(&b), "IN PROGRESS");
        let said = b.d.arrival_wait(b.worker).unwrap_or_default();
        assert!(said.contains("app !2 pipeline running"), "{said}");

        press(&mut b, aside, true);
        whole_pass(&mut b, GitLab, &["o/app", "o/web"], &rules);
        let lacks = |b: &Bed, n: u64| {
            let set = &b.d.forge.sets[&b.worker];
            set.iter().find(|p| p.number == n).unwrap().lacks.clone()
        };
        if !listed {
            assert_eq!(column(&b), "IN PROGRESS");
            let said = b.d.arrival_wait(b.worker).unwrap_or_default();
            assert!(said.contains("app environments could not be read"), "{said:?}");
            continue;
        }
        assert_eq!(column(&b), "PRODUCTION");
        assert_eq!(lacks(&b, 1), ["production"]);
        assert!(lacks(&b, 2).is_empty(), "its own pipeline may make the environment yet");

        // Taken back, !2 is the newest again: nothing of `app` is proven.
        press(&mut b, aside, false);
        whole_pass(&mut b, GitLab, &["o/app", "o/web"], &rules);
        assert!(lacks(&b, 1).is_empty() && lacks(&b, 2).is_empty());
        assert_eq!(column(&b), "PRODUCTION", "and nothing moves");
    }
}

/// The forge may spell a repository another way from one read to the next.
/// The PR stays set aside through it, and the first spelling's return is no
/// second arrival. One press takes it back, whichever spelling it is in.
#[test]
fn a_repository_spelled_another_way_is_the_same_pull_request() {
    let respelled = |mut p: Pr| {
        p.url = p.url.replace("github.com/o/", "GitHub.com/O/").replace("/web/", "/Web/");
        p
    };
    let mut b = watched("spelling");
    pass(&mut b, &[api(Merged), web(Open)]);
    press(&mut b, &web(Open).url, true);
    assert_eq!(column(&b), "MERGED");
    b.d.board.ticket_mut(b.worker).unwrap().column = "IN PROGRESS".into();
    let aside = |b: &Bed| b.d.forge.sets[&b.worker].iter().any(|p| p.number == 2 && p.aside);

    let after = [respelled(web(Open)), web(Open)].map(|spelled| {
        pass(&mut b, &[api(Merged), spelled]);
        (aside(&b), column(&b))
    });
    let still = (true, "IN PROGRESS".to_string());
    assert_eq!(after, [still.clone(), still], "the hold stays off, and one press is one arrival");

    press(&mut b, &format!("{}/", respelled(web(Open)).url), false);
    assert!(marks(&b).is_empty() && !aside(&b));
}

/// `web !3` merged, on production or not yet, and two merges of `app`, which
/// has no environment: `!2` passed, the older `!1` still runs. As a pass left
/// it with both counted: `app` is excused on `!2`'s word.
#[cfg(unix)]
fn excused_by_the_newer(b: &mut Bed, web_deployed: bool) -> Vec<(&'static str, &'static str)> {
    const LIST: &str = r#"[{"iid":2,"state":"merged","sha":"ha2","merge_commit_sha":"a2",
        "source_branch":"b","target_branch":"main","merged_at":"2026-12-02T10:00:00Z",
        "updated_at":"2026-12-02T10:00:00Z",
        "web_url":"https://gitlab.com/o/app/-/merge_requests/2"},
        {"iid":1,"state":"merged","sha":"ha1","merge_commit_sha":"a1",
        "source_branch":"b","target_branch":"main","merged_at":"2026-12-01T10:00:00Z",
        "updated_at":"2026-12-01T10:00:00Z",
        "web_url":"https://gitlab.com/o/app/-/merge_requests/1"},
        {"iid":3,"state":"merged","sha":"hw3","merge_commit_sha":"w3",
        "source_branch":"b","target_branch":"main","merged_at":"2026-12-01T09:00:00Z",
        "updated_at":"2026-12-01T09:00:00Z",
        "web_url":"https://gitlab.com/o/web/-/merge_requests/3"}]"#;
    b.d.wt_repos.clear();
    let paths = ["o/app".to_string(), "o/web".to_string()];
    let (set, _) = mesimon_core::forge::parse_glab_host(&paths, LIST);
    assert_eq!(set.len(), 3);
    b.d.forge.sets.insert(b.worker, set);
    let deployed = if web_deployed { r#"[{"status":"success","sha":"w3"}]"# } else { "[]" };
    vec![
        ("merge_requests?", LIST),
        ("sha=a1", r#"[{"id":9,"status":"running","ref":"main"}]"#),
        ("/pipelines?", r#"[{"id":8,"status":"success","ref":"main"}]"#),
        ("o%2Fweb/deployments?", deployed),
        ("o%2Fweb/environments?", r#"[{"name":"production"}]"#),
        ("o%2Fapp/deployments?", "[]"),
        ("o%2Fapp/environments?", "[]"),
    ]
}

#[cfg(unix)]
const APPS: [&str; 2] = ["o/app", "o/web"];
#[cfg(unix)]
const NEWER: &str = "https://gitlab.com/o/app/-/merge_requests/2";

#[cfg(unix)]
fn excused(b: &Bed, repo: &str, number: u64) -> Vec<String> {
    let set = &b.d.forge.sets[&b.worker];
    set.iter().find(|p| p.repo == repo && p.number == number).unwrap().lacks.clone()
}

/// The next whole pass holds the ticket in `!1`'s name, and the one that
/// finds its pipeline finished lets it go: the arrival is late, never lost.
#[cfg(unix)]
fn holds_until_the_older_settles(b: &mut Bed, rules: &mut [(&str, &str)]) {
    use mesimon_core::forge::Forge::GitLab;
    let from = column(b);
    whole_pass(b, GitLab, &APPS, rules);
    assert_eq!(column(b), from);
    let said = b.d.arrival_wait(b.worker).unwrap_or_default();
    assert!(said.contains("app !1 pipeline running"), "{said:?}");
    rules[1].1 = r#"[{"id":9,"status":"success","ref":"main"}]"#;
    whole_pass(b, GitLab, &APPS, rules);
    assert_eq!(column(b), "PRODUCTION");
}

/// The newer merge set aside while a read is out that finds `web` deployed:
/// that read excused `app` on the newer merge's word, which speaks for the
/// older one no more.
#[cfg(unix)]
#[test]
fn a_read_in_flight_excuses_nothing_on_the_word_of_the_one_set_aside() {
    use mesimon_core::forge::Forge::GitLab;
    let mut b = forge_bed("stale-flight", "h1");
    quiet(&mut b);
    let mut rules = excused_by_the_newer(&mut b, false);
    whole_pass(&mut b, GitLab, &APPS, &rules);
    assert_eq!(column(&b), "IN PROGRESS", "web is not there yet");
    assert_eq!(excused(&b, "o/app", 1), ["production"]);

    let out = b.d.forge_query(None).unwrap();
    press(&mut b, NEWER, true);
    rules[3].1 = r#"[{"status":"success","sha":"w3"}]"#;
    pass_of(&mut b, out, GitLab, &APPS, &rules);
    assert_eq!(column(&b), "IN PROGRESS");
    assert!(excused(&b, "o/app", 1).is_empty());
    holds_until_the_older_settles(&mut b, &mut rules);
}

/// The same proof under an arrival held for a working agent: the agent's
/// end does not let it go on that.
#[cfg(unix)]
#[test]
fn a_released_arrival_does_not_go_on_the_word_of_the_one_set_aside() {
    use mesimon_core::forge::Forge::GitLab;
    let mut b = forge_bed("stale-release", "h1");
    let mut rules = excused_by_the_newer(&mut b, false);
    whole_pass(&mut b, GitLab, &APPS, &rules);
    rules[3].1 = r#"[{"status":"success","sha":"w3"}]"#;
    whole_pass(&mut b, GitLab, &APPS, &rules);
    assert!(b.d.forge.deferred.contains_key(&b.worker), "it arrived under a working agent");
    press(&mut b, NEWER, true);
    quiet(&mut b);
    b.d.release_arrivals();
    assert_eq!(column(&b), "IN PROGRESS");
    holds_until_the_older_settles(&mut b, &mut rules);
}

/// The same proof with an open MR of `web` beside it, the last one set
/// aside: that press arrives at the merge, and at no deployment.
#[cfg(unix)]
#[test]
fn the_last_press_does_not_go_on_the_word_of_the_one_set_aside_before_it() {
    use mesimon_core::forge::Forge::GitLab;
    let mut b = forge_bed("stale-press", "h1");
    quiet(&mut b);
    let mut rules = excused_by_the_newer(&mut b, true);
    let four = r#"{"iid":4,"state":"opened","sha":"hw4","source_branch":"b",
        "target_branch":"main","updated_at":"2026-12-03T10:00:00Z",
        "web_url":"https://gitlab.com/o/web/-/merge_requests/4"}"#;
    let list = format!("[{four},{}", rules[0].1.trim_start_matches('['));
    rules[0].1 = &list;
    rules.insert(0, ("merge_requests/4", four));
    let open = mesimon_core::forge::parse_glab("o/web", &format!("[{four}]"));
    b.d.forge.sets.get_mut(&b.worker).unwrap().extend(open);
    whole_pass(&mut b, GitLab, &APPS, &rules);
    assert_eq!(excused(&b, "o/app", 1), ["production"]);
    press(&mut b, NEWER, true);
    press(&mut b, "https://gitlab.com/o/web/-/merge_requests/4", true);
    assert_eq!(column(&b), "MERGED", "all that counts merged, and no more");
    holds_until_the_older_settles(&mut b, &mut rules[1..]);
}

/// A ticket that has arrived is not un-arrived by a press on one of its
/// merges: the same deployment read again would be a second arrival, and
/// would pull a card the person took back.
#[cfg(unix)]
#[test]
fn a_press_after_the_arrival_makes_no_second_one() {
    use mesimon_core::forge::Forge::GitLab;
    let mut b = forge_bed("stale-arrived", "h1");
    quiet(&mut b);
    let mut rules = excused_by_the_newer(&mut b, true);
    rules[1].1 = r#"[{"id":9,"status":"success","ref":"main"}]"#;
    whole_pass(&mut b, GitLab, &APPS, &rules);
    assert_eq!(column(&b), "PRODUCTION");
    b.d.board.ticket_mut(b.worker).unwrap().column = "IN PROGRESS".into();
    let out = b.d.forge_query(None).unwrap();
    press(&mut b, NEWER, true);
    pass_of(&mut b, out, GitLab, &APPS, &rules);
    whole_pass(&mut b, GitLab, &APPS, &rules);
    assert_eq!(excused(&b, "o/app", 1), ["production"]);
    assert_eq!(column(&b), "IN PROGRESS");
}

/// An arrival had is had, though what excused `app` lapsed since: the newer
/// merge set aside, a read that cannot say how the older one's pipeline
/// stands proves nothing, and the one that can finds the same deployment. A
/// restart between the two is no news either.
#[cfg(unix)]
#[test]
fn a_proof_lost_and_made_again_is_no_second_arrival() {
    use mesimon_core::forge::Forge::GitLab;
    for restart in [false, true] {
        let mut b = forge_bed("lapsed-proof", "h1");
        quiet(&mut b);
        let mut rules = excused_by_the_newer(&mut b, true);
        whole_pass(&mut b, GitLab, &APPS, &rules);
        assert_eq!(column(&b), "PRODUCTION");
        b.d.board.ticket_mut(b.worker).unwrap().column = "IN PROGRESS".into();
        press(&mut b, NEWER, true);
        rules[1].1 = "no answer";
        whole_pass(&mut b, GitLab, &APPS, &rules);
        assert!(excused(&b, "o/app", 1).is_empty(), "its pipeline is not known");
        if restart {
            let file = serde_json::to_string(&crate::forge::ForgeFile::of(&b.d.forge)).unwrap();
            let marks = marks(&b);
            b = forge_bed("lapsed-proof-restart", "h1");
            quiet(&mut b);
            b.d.wt_repos.clear();
            b.d.board.ticket_mut(b.worker).unwrap().prs_aside = marks;
            b.d.restore_forge(serde_json::from_str(&file).unwrap());
        }
        rules[1].1 = r#"[{"id":9,"status":"success","ref":"main"}]"#;
        whole_pass(&mut b, GitLab, &APPS, &rules);
        assert_eq!(excused(&b, "o/app", 1), ["production"]);
        assert_eq!(column(&b), "IN PROGRESS", "restart {restart}: web was there all along");
    }
}

/// What makes an arrival whose proof lapsed a new one: a PR it waits for open
/// again, one merged since, a deployment lost or gained. The same merges in
/// the same place are not, and one still held back was never had.
#[test]
fn only_a_change_on_the_forge_makes_a_had_arrival_news() {
    let there = |n: u64, lacks: bool| {
        let mut p = at(pr(n, Merged, "h", if lacks { &[] } else { &["production"] }));
        if lacks {
            p.lacks = vec!["production".into()];
        }
        p
    };
    let nowhere = |n: u64| at(pr(n, Merged, "h", &[]));
    let arrived = vec![there(3, false), there(1, true)];
    let lapsed = vec![there(3, false), nowhere(1)];
    // The passes after the arrival, and whether the last is an arrival.
    let cases: [(&str, Vec<Vec<Pr>>, bool); 6] = [
        ("proven again", vec![lapsed.clone(), arrived.clone()], false),
        ("lapsed twice", vec![lapsed.clone(), lapsed.clone(), arrived.clone()], false),
        ("rolled back", vec![vec![nowhere(3), nowhere(1)], arrived.clone()], true),
        ("app deployed", vec![lapsed.clone(), vec![there(3, false), there(1, false)]], true),
        (
            "merged since",
            vec![lapsed.clone(), vec![there(3, false), there(1, true), there(5, true)]],
            true,
        ),
        (
            "open between",
            vec![vec![there(3, false), nowhere(1), at(pr(4, Open, "h", &[]))], arrived.clone()],
            true,
        ),
    ];
    for held in [false, true] {
        for (name, passes, news) in &cases {
            let mut state = crate::forge::State::default();
            let t = ulid::Ulid::new();
            if held {
                let kept = crate::forge::Deferred {
                    deployed: vec!["production".into()],
                    ..Default::default()
                };
                state.deferred.insert(t, kept);
            }
            let mut old = arrived.clone();
            let mut came = false;
            for new in passes {
                let mut edge = crate::forge::edge(&old, new, &[], true);
                state.had_already(t, &old, new, &mut edge);
                came = !edge.deployed.is_empty();
                old = new.clone();
            }
            assert_eq!(came, *news || held, "{name}, held {held}");
            assert!(state.had.is_empty(), "{name}: proven, it is read off the set");
        }
    }
}

/// A repository spelled another way while its proof is lapsed is the same
/// one: its rows are not kept beside the new ones, a PR a full list cut off
/// is still asked for, and the deployment that was there is no arrival, in
/// that spelling or back in the first.
#[test]
fn a_repository_spelled_another_way_keeps_the_arrival_had() {
    use std::collections::HashSet;
    let row = |repo: &str, n: u64, deployed: &[&str], lacks: bool| {
        let mut p = pr(n, Merged, "h", deployed);
        p.repo = repo.into();
        p.url = format!("https://github.com/{repo}/pull/{n}");
        p.lacks = lacks.then(|| "production".to_string()).into_iter().collect();
        p
    };
    let set = |web: &str, proven: bool| {
        vec![row(web, 3, &["production"], false), row("o/app", 1, &[], proven)]
    };
    let mut state = crate::forge::State::default();
    let t = ulid::Ulid::new();
    let mut old = set("o/web", true);
    for (web, proven) in [("o/Web", false), ("o/Web", true), ("o/web", false), ("o/web", true)] {
        let answered = HashSet::from([web, "o/app"]);
        let new = crate::forge::carry(Some(&old), set(web, proven), &answered);
        let mut edge = crate::forge::edge(&old, &new, &[], true);
        state.had_already(t, &old, &new, &mut edge);
        assert_eq!((new.len(), edge.deployed), (2, vec![]), "{web}, proven {proven}");
        old = new;
    }
    let full = HashSet::from(["o/Web".to_string()]);
    let cut = |listed: &[Pr]| crate::forge::unlisted(&old, listed, &full).len();
    assert_eq!((cut(&[]), cut(&set("o/Web", true))), (1, 0));
}

/// An open MR taken back is waited for again, so setting it aside once more
/// is an arrival of its own, on what is proven by then: the merge alone,
/// while the older `app` runs and the newer one is aside.
#[cfg(unix)]
#[test]
fn a_second_press_goes_on_no_proof_kept_from_the_first_arrival() {
    use mesimon_core::forge::Forge::GitLab;
    const FOUR: &str = "https://gitlab.com/o/web/-/merge_requests/4";
    let mut b = forge_bed("second-press", "h1");
    quiet(&mut b);
    let mut rules = excused_by_the_newer(&mut b, true);
    let four = r#"{"iid":4,"state":"opened","sha":"hw4","source_branch":"b",
        "target_branch":"main","updated_at":"2026-12-03T10:00:00Z",
        "web_url":"https://gitlab.com/o/web/-/merge_requests/4"}"#;
    let list = format!("[{four},{}", rules[0].1.trim_start_matches('['));
    rules[0].1 = &list;
    rules.insert(0, ("merge_requests/4", four));
    let open = mesimon_core::forge::parse_glab("o/web", &format!("[{four}]"));
    b.d.forge.sets.get_mut(&b.worker).unwrap().extend(open);
    whole_pass(&mut b, GitLab, &APPS, &rules);
    assert_eq!(column(&b), "IN PROGRESS");
    press(&mut b, FOUR, true);
    assert_eq!(column(&b), "PRODUCTION");

    b.d.board.ticket_mut(b.worker).unwrap().column = "IN PROGRESS".into();
    press(&mut b, NEWER, true);
    press(&mut b, FOUR, false);
    press(&mut b, FOUR, true);
    assert_eq!(column(&b), "MERGED");
    holds_until_the_older_settles(&mut b, &mut rules[1..]);
}

/// An older build's file where a ticket since deleted alone held #1: its
/// head's green is let go of all the same, before a live ticket binds it.
#[cfg(unix)]
#[test]
fn a_deleted_tickets_head_result_is_let_go_at_the_restore() {
    let github = mesimon_core::forge::Forge::GitHub;
    let mut b = forge_bed("legacy-deleted", "h1");
    quiet(&mut b);
    let (set, rules) = two_merged();
    b.d.forge.sets.insert(b.worker, set.clone());
    let mut file = serde_json::to_value(crate::forge::ForgeFile::of(&b.d.forge)).unwrap();
    let sets = file["sets"].as_object_mut().unwrap();
    let gone = sets.remove(&b.worker.to_string()).unwrap();
    sets.insert(ulid::Ulid::new().to_string(), gone);
    file["commits"] = serde_json::json!([{"repo": "o/r", "oid": "m1", "pipeline": "passed"}]);

    let mut next = forge_bed("legacy-deleted-restart", "h1");
    quiet(&mut next);
    next.d.restore_forge(serde_json::from_value(file).unwrap());
    assert!(next.d.forge.sets.is_empty(), "its ticket is gone");
    next.d.forge.sets.insert(next.worker, set);
    press(&mut next, BLOCKER, true);
    for _ in 0..2 {
        whole_pass(&mut next, github, &["o/r"], &rules);
        assert_eq!(gate(&next).as_deref(), Some("pipeline failed: deploy"));
    }
}

/// GitHub names no merge commit for #1: its head's green is not the merge's,
/// and nothing can read the merge's.
#[cfg(unix)]
#[test]
fn a_merge_with_no_commit_named_passes_no_gate_on_its_heads_green() {
    let github = mesimon_core::forge::Forge::GitHub;
    let mut b = forge_bed("no-merge-commit", "h1");
    quiet(&mut b);
    let (_, mut rules) = two_merged();
    let list = rules[0].1.replace(r#""mergeCommit":{"oid":"m1"}"#, r#""mergeCommit":null"#);
    rules[0].1 = &list;
    let set = mesimon_core::forge::parse_gh("o/r", &list);
    assert!(set[1].merge_oid.is_empty() && set[1].number == 1);
    b.d.forge.sets.insert(b.worker, set);
    press(&mut b, BLOCKER, true);
    for _ in 0..2 {
        whole_pass(&mut b, github, &["o/r"], &rules);
        assert_eq!(gate(&b).as_deref(), Some("pipeline not read"));
    }
}

/// Nothing but the last read binds #2, open and set aside: the repository
/// spelled another way is no other pull request, so it stays on the ticket,
/// where the person can take it back.
#[cfg(unix)]
#[test]
fn a_pr_the_last_read_alone_binds_stays_through_another_spelling() {
    let github = mesimon_core::forge::Forge::GitHub;
    let list = |path: &str, number: u64| {
        format!(
            r#"[{{"number":{number},"url":"https://github.com/{path}/pull/{number}","state":"OPEN",
                "headRefOid":"h2","headRefName":"theirs","baseRefName":"main",
                "updatedAt":"2026-12-02T10:00:00Z","statusCheckRollup":[]}}]"#
        )
    };
    let mut b = forge_bed("held-spelling", "h1");
    quiet(&mut b);
    b.d.forge.sets.insert(b.worker, mesimon_core::forge::parse_gh("o/r", &list("o/r", 2)));
    press(&mut b, BLOCKER, true);
    let bound = |b: &Bed| -> Vec<(u64, bool)> {
        b.d.forge.sets[&b.worker].iter().map(|p| (p.number, p.aside)).collect()
    };
    for path in ["o/r", "o/R", "o/r"] {
        whole_pass(&mut b, github, &["o/r"], &[("pr list", &list(path, 2))]);
        assert_eq!(bound(&b), [(2, true)], "{path}");
    }
    press(&mut b, BLOCKER, false);
    assert_eq!(bound(&b), [(2, false)]);
    // Another number is another pull request, and binds to nothing.
    whole_pass(&mut b, github, &["o/r"], &[("pr list", &list("o/R", 3))]);
    assert!(bound(&b).is_empty());
}
