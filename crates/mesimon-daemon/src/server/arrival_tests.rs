//! A finished forge arrival waits for the ticket's own work (T-1275): a
//! merge or a deployment reached while the ticket's agent works, or while
//! a leg's branch is past what the set carries, moves no card until that
//! stops, then moves it on the edge it came with; an open PR of the set
//! holds it by the edge itself.

use mesimon_core::board::{Arrival, Column, SessionState, StopReason};
use mesimon_core::forge::{Forge, Pipeline, Pr, PrState, Remote};

use crate::server::crownask::ledger_tests::{bed, Bed};
use crate::worktree::RepoFlags;

pub(super) fn pr(number: u64, state: PrState, head: &str, deployed: &[&str]) -> Pr {
    Pr {
        forge: Forge::GitHub,
        repo: "o/r".into(),
        number,
        title: String::new(),
        url: format!("https://github.com/o/r/pull/{number}"),
        state,
        head_oid: head.into(),
        head_ref: "b".into(),
        target_ref: "main".into(),
        merge_oid: if state == PrState::Merged { format!("m{number}") } else { String::new() },
        conflict: false,
        review: Default::default(),
        pipeline: Pipeline::Passed,
        pipeline_run: 0,
        failed_runs: Vec::new(),
        updated_ms: number,
        merged_ms: number,
        deployed: deployed.iter().map(|e| e.to_string()).collect(),
        landed_tips: Vec::new(),
        lacks: Vec::new(),
        reviewed: false,
        aside: false,
    }
}

/// The bed's board as a forge board: IN PROGRESS, REVIEW, MERGED on a
/// merge, PRODUCTION on a deploy there, DONE; the worker in IN PROGRESS,
/// its agent working (the bed's), its one leg the root, a checkout of
/// `o/r` at `tip`.
pub(super) fn forge_bed(name: &str, tip: &str) -> Bed {
    let mut b = bed(&format!("arrival-{name}"));
    let col = |name: &str, order: &str, on: Arrival, env: Option<&str>| {
        let mut c = Column::new(name, order);
        c.settings.arrives_on = on;
        c.settings.arrives_env = env.map(str::to_string);
        c
    };
    b.d.board.columns = vec![
        col("TODO", "a", Arrival::Nothing, None),
        col("IN PROGRESS", "b", Arrival::Nothing, None),
        col("REVIEW", "c", Arrival::Nothing, None),
        col("MERGED", "d", Arrival::Merged, None),
        col("PRODUCTION", "e", Arrival::Deployed, Some("production")),
        col("DONE", "f", Arrival::Nothing, None),
    ];
    let w = b.worker;
    b.d.board.ticket_mut(w).unwrap().column = "IN PROGRESS".into();
    let root = b.d.paths.repo_root.clone();
    b.d.forge.remotes.insert(root, Some(Remote { host: "github.com".into(), path: "o/r".into() }));
    let leg = RepoFlags {
        base_oid: "base".into(),
        tip: tip.into(),
        base: "main".into(),
        ..Default::default()
    };
    b.d.wt_repos.insert(w, vec![leg]);
    b
}

#[test]
fn a_pull_request_workspace_names_the_legs_that_need_a_local_merge() {
    use crate::worktree::{Binding, BindingStatus, RepoBinding};
    use mesimon_core::board::{MergeInto, WorkspaceStrategy};

    let mut bed = bed("merge-without-remote");
    let id = bed.worker;
    let d = &mut bed.d;
    d.board.merge_into = MergeInto::PullRequests;
    d.board.ticket_mut(id).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
    let root = d.paths.repo_root.clone();
    let api = root.join("api");
    std::fs::create_dir(&api).unwrap();
    for dir in [&root, &api] {
        assert!(crate::git::git(dir)
            .args(["init", "-q", "-b", "main"])
            .status()
            .unwrap()
            .success());
    }
    assert!(crate::git::git(&api)
        .args(["remote", "add", "origin", "https://github.com/example/api.git"])
        .status()
        .unwrap()
        .success());
    let mut binding = Binding::new(
        root.join("worker"),
        "msmn/worker".into(),
        "base".into(),
        "base".into(),
        BindingStatus::Attached,
    );
    for name in ["", "api"] {
        binding.repos.push(RepoBinding {
            recut: None,
            name: name.into(),
            base: "main".into(),
            default_base: "main".into(),
            base_oid: "base".into(),
            branch_oid: "base".into(),
        });
    }
    d.worktrees.insert(id, binding);
    let leg = |name: &str, tip: &str| RepoFlags {
        name: name.into(),
        tip: tip.into(),
        base_oid: "base".into(),
        ..Default::default()
    };
    d.wt_repos.insert(id, vec![leg("", "commit"), leg("api", "base")]);
    d.forge.remember_remote(api.clone(), crate::forge::remotes_of(&api, "main"));
    assert_eq!(d.merge_by(id).by, "forge", "the root has not been probed");
    d.forge.remember_remote(root.clone(), crate::forge::remotes_of(&root, "main"));
    let merge = d.merge_by(id);
    assert_eq!(merge.by, "person");
    assert_eq!(merge.why, "root: local merge by the person, no remote");

    d.forge.sets.insert(id, vec![pr(42, PrState::Merged, "past", &[])]);
    assert_eq!(d.merge_by(id), merge, "a landed PR leaves only local work");
    d.forge.sets.insert(id, vec![pr(42, PrState::Open, "open", &[])]);
    assert_eq!(d.merge_by(id).by, "person and forge", "an open PR still holds");
    d.forge.sets.clear();
    d.wt_repos.get_mut(&id).unwrap()[1].tip = "api-commit".into();
    let merge = d.merge_by(id);
    assert_eq!(merge.by, "person and forge");
    assert!(merge.why.contains("root: local merge by the person, no remote"));
    assert!(merge.why.contains("api: pull request"));
    d.wt_repos.get_mut(&id).unwrap()[0].merged = true;
    assert_eq!(d.merge_by(id).by, "forge");
    d.wt_repos.insert(id, vec![leg("", "base"), leg("api", "api-commit")]);
    assert_eq!(d.merge_by(id).why, "this board merges through pull requests");
}

/// An archive keeps the last settled PRs for its card. An unfinished
/// sibling still gets the full read, as does the ticket after restoration.
#[test]
fn the_forge_skips_only_settled_archives() {
    use crate::forge::{Cli, HostProbe};
    use crate::worktree::{Binding, BindingStatus};
    use mesimon_core::board::Archived;
    let mut b = forge_bed("archive-query", "head");
    let w = b.worker;
    let dir = b.d.paths.repo_root.join("worktree");
    b.d.worktrees.insert(
        w,
        Binding::new(
            dir.clone(),
            "msmn/T-2".into(),
            "base".into(),
            "head".into(),
            BindingStatus::Attached,
        ),
    );
    b.d.forge.probes.insert(
        "github.com".into(),
        HostProbe {
            cli: Some(Cli { forge: Forge::GitHub, bin: "gh".into() }),
            at: std::time::Instant::now(),
            viewer: None,
            lost: None,
        },
    );
    b.d.board.ticket_mut(w).unwrap().archived =
        Some(Archived { at: "@0".into(), by: "local".into(), until: None, needs_you: false });
    assert!(b.d.forge_query(None).is_some(), "unread archive");
    let merged = pr(1, PrState::Merged, "h1", &[]);
    b.d.forge.sets.insert(w, vec![merged.clone(), pr(2, PrState::Open, "h2", &[])]);
    b.d.forge.at_ms.insert(w, 1);
    assert!(b.d.forge_query(None).is_some(), "one PR is still open");
    b.d.forge.sets.insert(w, vec![merged.clone()]);
    assert!(b.d.forge_query(None).is_none());
    assert!(!b.d.forge.reflogs.contains_key(&dir));
    assert_eq!(b.d.forge.sets[&w], [merged], "the archive still shows its PR");
    b.d.forge.owed.insert(w, 2);
    assert!(b.d.forge_query(None).is_some(), "an explicit read is still owed");
    b.d.forge.owed.clear();
    b.d.board.ticket_mut(w).unwrap().archived = None;
    assert!(b.d.forge_query(None).is_some(), "restored ticket");
}

#[test]
fn blocked_burst_and_busy_reads_do_not_spawn_prepare_again() {
    use super::ForgeRead;
    use crate::forge::{self, Cli, HostProbe};
    use crate::worktree::{Binding, BindingStatus};
    use mesimon_core::board::MergeInto;
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    for (name, floor, owed_only, failed, lost) in [
        ("busy", forge::busy_every(), false, false, false),
        ("burst", Duration::from_millis(forge::burst_ms()), true, false, false),
        ("backoff", Duration::from_millis(forge::burst_ms()), true, true, false),
        ("lost-host", Duration::from_millis(forge::burst_ms()), true, false, true),
    ] {
        let mut b = forge_bed(name, "head");
        let d = &mut b.d;
        let ticket = b.worker;
        d.board.merge_into = MergeInto::PullRequests;
        d.worktrees.insert(
            ticket,
            Binding::new(
                d.paths.repo_root.join("worktree"),
                "msmn/worker".into(),
                "base".into(),
                "head".into(),
                BindingStatus::Attached,
            ),
        );
        d.forge.probes.insert(
            "github.com".into(),
            HostProbe {
                cli: Some(Cli { forge: Forge::GitHub, bin: "gh".into() }),
                at: Instant::now(),
                viewer: None,
                lost: lost.then(|| "offline".into()),
            },
        );
        if failed {
            d.forge.errors.push(("github.com/o/r".into(), "timeout".into()));
        }
        d.forge.asked.insert("github.com/o/r".into(), Instant::now());
        if owed_only {
            d.forge.owed.insert(ticket, 1);
        }
        d.forge.warm(ticket, super::now_ms());
        let query = d.forge_query(Some(&HashSet::from([ticket]))).unwrap();
        d.on_forge_prepared(
            ForgeRead::Burst { epoch: d.forge.epoch, floor, owed_only },
            forge::prepare(query, 1),
        );
        assert!(!d.forge.burst_inflight, "{name}: the first preparation hit the hold");

        let tick = |d: &mut super::Daemon| {
            if owed_only {
                d.queue_forge_burst()
            } else {
                d.queue_forge_busy()
            }
        };
        for _ in 0..3 {
            tick(d);
            assert!(!d.forge.burst_inflight, "{name}: repeated ticks did not start a worker");
        }
        d.forge.asked.insert("github.com/o/r".into(), Instant::now() - floor - forge::backoff());
        if failed || lost {
            tick(d);
            assert!(!d.forge.burst_inflight, "{name}: the minute still owns recovery");
            d.forge.errors.clear();
            d.forge.probes.get_mut("github.com").unwrap().lost = None;
        }
        tick(d);
        assert!(d.forge.burst_inflight, "{name}: recovery opened the read");
    }
}

#[test]
fn an_unanswered_first_forge_pass_leaves_the_baseline_and_sample_clock_unset() {
    use crate::forge::{RepoReport, Sample};
    use mesimon_core::board::MergeInto;
    use std::collections::HashMap;

    let mut b = forge_bed("baseline", "head");
    quiet(&mut b);
    b.d.board.merge_into = MergeInto::PullRequests;
    let w = b.worker;
    let remote = Remote { host: "github.com".into(), path: "o/r".into() };
    let report = |error| RepoReport { key: remote.key(), path: remote.path.clone(), error };
    let sample = |at_ms, set, repos| Sample {
        at_ms,
        repos,
        sets: HashMap::from([(w, set)]),
        repos_of: HashMap::from([(w, vec![remote.clone()])]),
        ..Default::default()
    };
    for (at, reports) in [(1, vec![]), (2, vec![report(Some("timeout".into()))])] {
        b.d.absorb_forge(sample(at, vec![], reports));
        assert!(!b.d.forge.sets.contains_key(&w));
        assert!(!b.d.forge.at_ms.contains_key(&w));
        assert_eq!(b.d.forge.last_ms, 0);
    }

    let historic = pr(17, PrState::Merged, "older", &[]);
    b.d.absorb_forge(sample(3, vec![historic.clone()], vec![report(None)]));
    assert_eq!(b.d.forge.sets[&w], [historic]);
    assert_eq!(b.d.forge.at_ms[&w], 3);
    assert_eq!(b.d.forge.last_ms, 3);
    assert_eq!(column(&b), "IN PROGRESS");
    assert_eq!(b.d.forge_acted_ms, 0, "the historical merge is the first baseline");

    b.d.absorb_forge(sample(4, vec![], vec![report(Some("timeout".into()))]));
    assert_eq!(b.d.forge.last_ms, 3, "an outage preserves the last successful read");
    b.d.forge.remotes.insert(b.d.paths.repo_root.clone(), None);
    b.d.absorb_forge(Sample { at_ms: 5, ..Default::default() });
    assert_eq!(b.d.forge.last_ms, 5, "a board without a forge is settled");
}

#[test]
fn idle_legs_keep_trusted_hosts_and_discover_remote_only_pull_requests() {
    use super::{queued_person_push_tests, ForgeRead, Msg};
    use crate::forge::{self, Cli, HostProbe};
    use crate::testrepo::{init, read, run};
    use crate::worktree::{Binding, BindingStatus, RepoBinding};
    use mesimon_core::board::MergeInto;
    use mesimon_core::Principal;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = queued_person_push_tests::daemon(dir.path());
    let id = d.board.sessions[0].ticket;
    d.board.tickets.push(queued_person_push_tests::worker_ticket(id, "TODO", "A"));
    d.board.merge_into = MergeInto::PullRequests;
    let branch = "msmn/worker";
    let checkout = d.paths.repo_root.clone();
    d.forge.remotes.insert(checkout.clone(), None);
    let path = dir.path().join("worker");
    std::fs::create_dir(&path).unwrap();
    let mut binding =
        Binding::new(path.clone(), branch.into(), "".into(), "".into(), BindingStatus::Attached);
    let gh = dir.path().join("gh");
    std::fs::write(
        &gh,
        r#"#!/bin/sh
echo '[{"number":17,"state":"MERGED","headRefName":"msmn/worker","headRefOid":"only-remotely","url":"https://forge.example/o/spare/pull/17"}]'
"#,
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (name, host, bin) in
        [("api", "github.com", "/bin/false".into()), ("spare", "forge.example", gh)]
    {
        let repo = checkout.join(name);
        init(&repo, "base", "base");
        let base = read(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
        run(&repo, &["worktree", "add", "-qb", branch, path.join(name).to_str().unwrap()]);
        binding.repos.push(RepoBinding {
            recut: None,
            name: name.into(),
            base: "main".into(),
            default_base: "main".into(),
            base_oid: base.clone(),
            branch_oid: base,
        });
        d.forge.remotes.insert(repo, Some(Remote { host: host.into(), path: format!("o/{name}") }));
        d.forge.probes.insert(
            host.into(),
            HostProbe {
                cli: Some(Cli { forge: Forge::GitHub, bin }),
                at: Instant::now(),
                viewer: None,
                lost: None,
            },
        );
    }
    d.worktrees.insert(id, binding);
    let minute = |d: &mut super::Daemon, at_ms| {
        let query = d.forge_query(None).unwrap();
        d.on_forge_prepared(ForgeRead::Minute(d.forge.gen), forge::prepare(query, at_ms));
        loop {
            if let Msg::ForgeSampled(_, sample) = rx.recv_timeout(Duration::from_secs(3)).unwrap() {
                return sample;
            }
        }
    };

    assert!(d.forge_hosts().0.contains("forge.example"));
    let sample = minute(&mut d, 2);
    assert_eq!(sample.discovery.len(), 2);
    assert_eq!(sample.sets[&id][0].number, 17, "the branch exists only on the forge");
    assert!(sample.repos.iter().any(|r| r.error.is_some()));
    let query = d.forge_query(None).unwrap();
    d.absorb_forge(forge::sample(forge::prepare(query, 3), 3));
    assert!(!d.forge.sets.contains_key(&id), "local facts alone do not set the baseline");
    assert!(!d.forge.at_ms.contains_key(&id), "the earlier discovery can still land");
    assert_eq!(d.forge.last_ms, 0);
    d.on_forge_sampled(d.forge.gen, sample);
    assert_eq!(d.forge.sets[&id][0].number, 17);
    assert_eq!(d.forge.trouble(), None, "the failed idle discovery is advisory");
    assert_eq!(d.forge_acted_ms, 0, "the startup discovery is the first baseline");
    assert_eq!(d.forge.last_ms, 2);
    let sample = minute(&mut d, 4);
    assert!(sample.discovery.is_empty());
    assert_eq!(sample.repos.len(), 1, "the regular minute reads only the held PR");

    d.forge.burst_inflight = true;
    assert!(matches!(
        d.write_note(
            id,
            None,
            "## Summary\nhttps://forge.example/elsewhere/known/pull/18\n\nhttps://untrusted.example/o/r/pull/19\n".into(),
            None,
            &Principal::Local,
        ),
        mesimon_core::command::Response::NoteWritten { .. }
    ));
    let query = d.forge_query(None).unwrap();
    let repositories: Vec<_> = query.tickets[0].repos.iter().map(Remote::key).collect();
    assert_eq!(repositories, ["forge.example/elsewhere/known", "forge.example/o/spare"]);
}

pub(super) fn column(b: &Bed) -> String {
    b.d.board.ticket(b.worker).unwrap().column.clone()
}

pub(super) fn quiet(b: &mut Bed) {
    b.d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
}

/// The pass's edge for `set`, read as the board would against `old`.
fn arrive(b: &mut Bed, old: &[Pr], set: Vec<Pr>) -> bool {
    let w = b.worker;
    let edge = crate::forge::edge(old, &set, &[], true);
    b.d.forge.sets.insert(w, set);
    b.d.forge_arrivals(vec![(w, edge)])
}

#[test]
fn only_the_selected_merge_destination_checks_its_blocking_tags() {
    use mesimon_core::board::TagRef;
    for local in [false, true] {
        for blocked in [false, true] {
            let mut b = forge_bed("tagged-merge", "h1");
            quiet(&mut b);
            let tag = TagRef { group: 1, name: "Verify".into() };
            b.d.board.ticket_mut(b.worker).unwrap().tags.push(tag.clone());
            b.d.board.column_mut("IN PROGRESS").unwrap().settings.on_merged = Some("DONE".into());
            let (destination, other) = if local { ("DONE", "MERGED") } else { ("MERGED", "DONE") };
            let gated = if blocked { destination } else { other };
            b.d.board.column_mut(gated).unwrap().settings.blocked_tags.push(tag);
            if local {
                // The local merge completion path is shared by the train and the person.
                b.d.move_on_merged(b.worker);
                assert_eq!(b.d.merged_out_of.contains_key(&b.worker), !blocked);
            } else {
                let open = vec![pr(1, PrState::Open, "h1", &[])];
                let merged = vec![pr(1, PrState::Merged, "h1", &[])];
                assert_eq!(arrive(&mut b, &open, merged), !blocked);
                assert_eq!(b.d.forge.sets[&b.worker][0].state, PrState::Merged);
            }
            assert_eq!(column(&b), if blocked { "IN PROGRESS" } else { destination });
        }
    }
}

/// The simbly board's T-467: the first MR reached production while the
/// worker's second turn ran. The card stays; the turn's end releases the
/// held deployment on the next pass, with no second deployment edge.
#[test]
fn a_deploy_reached_while_the_agent_works_moves_the_card_once_its_turn_ends() {
    let mut b = forge_bed("working", "h1");
    let merged = vec![pr(1, PrState::Merged, "h1", &[])];
    b.d.forge.sets.insert(b.worker, merged.clone());
    let deployed = vec![pr(1, PrState::Merged, "h1", &["production"])];
    assert!(!arrive(&mut b, &merged, deployed));
    assert_eq!(column(&b), "IN PROGRESS");
    assert_eq!(b.d.arrival_stay(b.worker), Some("agent working"));
    let held = b.d.forge.deferred.get(&b.worker).cloned().unwrap_or_default();
    assert_eq!(held.deployed, ["production"], "{held:?}");
    // Still working: a pass releases nothing.
    assert!(!b.d.release_arrivals());
    assert_eq!(column(&b), "IN PROGRESS");
    // The turn ended and the board put the card in REVIEW.
    quiet(&mut b);
    b.d.board.ticket_mut(b.worker).unwrap().column = "REVIEW".into();
    assert!(b.d.release_arrivals());
    assert_eq!(column(&b), "PRODUCTION");
    assert!(b.d.forge.deferred.is_empty());
    // The hold survives a restart: it is in `forge.json`.
    let mut again = forge_bed("working-file", "h1");
    again.d.forge.sets.insert(again.worker, vec![pr(1, PrState::Merged, "h1", &["production"])]);
    again.d.forge.deferred.insert(again.worker, held);
    let file = crate::forge::ForgeFile::of(&again.d.forge);
    let text = serde_json::to_string(&file).unwrap();
    let back: crate::forge::ForgeFile = serde_json::from_str(&text).unwrap();
    let mut state = crate::forge::State::default();
    state.restore(back, |_| true);
    assert_eq!(
        state.deferred.get(&again.worker).map(|d| d.deployed.clone()),
        Some(vec!["production".to_string()])
    );
}

/// A later PR opened while the deployment was held: the set no longer
/// stands on it, so the turn's end drops it and the card stays; that PR's
/// own merge and deployment are edges of their own and move the card.
#[test]
fn a_held_deploy_the_set_moved_past_is_dropped_and_the_later_prs_own_deploy_moves_the_card() {
    let mut b = forge_bed("dropped", "h1");
    let merged = vec![pr(1, PrState::Merged, "h1", &[])];
    let deployed = vec![pr(1, PrState::Merged, "h1", &["production"])];
    assert!(!arrive(&mut b, &merged, deployed.clone()));
    // !2 opened from the branch's new tip, then the turn ended.
    let mut opened = deployed.clone();
    opened.insert(0, pr(2, PrState::Open, "h2", &[]));
    b.d.wt_repos.get_mut(&b.worker).unwrap()[0].tip = "h2".into();
    assert!(!arrive(&mut b, &deployed, opened.clone()));
    quiet(&mut b);
    assert!(b.d.release_arrivals(), "the hold went");
    assert_eq!(column(&b), "IN PROGRESS");
    assert!(b.d.forge.deferred.is_empty());
    // !2 merged and deployed: its own edges take the card.
    let mut done = opened.clone();
    done[0] = pr(2, PrState::Merged, "h2", &["production"]);
    assert!(arrive(&mut b, &opened, done));
    assert_eq!(column(&b), "PRODUCTION");
}

/// A leg's branch past the set — committed work no PR carries — holds a
/// merge and a deployment though no agent works; the branch caught up (the
/// work went into a PR that merged at its tip), the hold goes.
#[test]
fn a_branch_ahead_of_the_set_holds_the_arrival_until_its_work_lands() {
    let mut b = forge_bed("ahead", "h2");
    quiet(&mut b);
    let open = vec![pr(1, PrState::Open, "h1", &[])];
    let deployed = vec![pr(1, PrState::Merged, "h1", &["production"])];
    assert!(!arrive(&mut b, &open, deployed.clone()));
    assert_eq!(column(&b), "IN PROGRESS");
    assert_eq!(b.d.arrival_stay(b.worker), Some("branch ahead"));
    let held = b.d.forge.deferred.get(&b.worker).cloned().unwrap_or_default();
    assert!(held.merged && held.deployed == ["production"], "{held:?}");
    assert!(!b.d.release_arrivals());
    // At the merged head, the set carries the branch: the arrival is its.
    b.d.wt_repos.get_mut(&b.worker).unwrap()[0].tip = "h1".into();
    assert_eq!(b.d.arrival_stay(b.worker), None);
    assert!(b.d.release_arrivals());
    assert_eq!(column(&b), "PRODUCTION");
    // A ticket whose branch is at the merged head moves at once.
    let mut c = forge_bed("caught-up", "h1");
    quiet(&mut c);
    assert!(arrive(&mut c, &open, deployed));
    assert_eq!(column(&c), "PRODUCTION");
}

/// A leg whose PR was closed unmerged at its tip is work given up on the
/// forge (T-1301): it holds no arrival (T-2052), as it holds no DONE. A
/// commit past the closed head is work no PR names, and holds.
#[test]
fn a_leg_closed_at_its_tip_holds_no_arrival_and_a_commit_past_it_does() {
    let (closed_head, past) = ("a".repeat(40), "b".repeat(40));
    for (tip, stays) in [(&closed_head, false), (&past, true)] {
        let mut b = forge_bed("closed-leg", tip);
        quiet(&mut b);
        let closed = pr(2, PrState::Closed, &closed_head, &[]);
        let before = vec![closed.clone(), pr(1, PrState::Merged, "h1", &[])];
        let after = vec![closed, pr(1, PrState::Merged, "h1", &["production"])];
        assert_eq!(arrive(&mut b, &before, after), !stays, "at {tip}");
        assert_eq!(b.d.arrival_stay(b.worker), stays.then_some("branch ahead"));
        assert_eq!(column(&b), if stays { "IN PROGRESS" } else { "PRODUCTION" });
    }
}

/// The feed line of an arrival names each repository it did not wait for
/// (T-2052), on the environment's own column, held for the agent's turn or
/// not; a merge's names none.
#[test]
fn an_arrival_names_the_repository_it_did_not_wait_for() {
    for working in [false, true] {
        let mut b = forge_bed("lacking", "h1");
        if !working {
            quiet(&mut b);
        }
        let mut app = pr(2, PrState::Merged, "h2", &[]);
        app.repo = "acme/app".into();
        let open = vec![pr(1, PrState::Open, "h1", &[]), app.clone()];
        let merged = vec![pr(1, PrState::Merged, "h1", &[]), app.clone()];
        app.lacks = vec!["production".into(), "staging".into()];
        let deployed = vec![pr(1, PrState::Merged, "h1", &["production"]), app];
        arrive(&mut b, &open, merged.clone());
        arrive(&mut b, &merged, deployed);
        quiet(&mut b);
        b.d.release_arrivals();
        assert_eq!(column(&b), "PRODUCTION");
        b.d.feed.flush().unwrap();
        let feed = std::fs::read_to_string(b.d.paths.state_dir.join("activity.jsonl")).unwrap();
        let said: Vec<&str> = feed.lines().filter(|l| l.contains("has no")).collect();
        assert_eq!(said.len(), 1, "{feed}");
        assert!(
            said[0].contains("moved, acme/app has no production\"")
                && said[0].contains("\"destination\":\"PRODUCTION\""),
            "{said:?}"
        );
    }
}

/// An open PR of the set is a hold already (T-768): the set is not merged
/// and reached nowhere, so the first PR's deployment is no edge at all.
#[test]
fn an_open_sibling_pr_holds_the_deploy_by_the_edge_itself() {
    let mut b = forge_bed("sibling", "h1");
    quiet(&mut b);
    let before = vec![pr(2, PrState::Open, "h2", &[]), pr(1, PrState::Merged, "h1", &[])];
    let after =
        vec![pr(2, PrState::Open, "h2", &[]), pr(1, PrState::Merged, "h1", &["production"])];
    let edge = crate::forge::edge(&before, &after, &[], true);
    assert!(!edge.merged && edge.deployed.is_empty(), "{edge:?}");
    assert!(!arrive(&mut b, &before, after));
    assert_eq!(column(&b), "IN PROGRESS");
    assert!(b.d.forge.deferred.is_empty(), "nothing to hold");
}

/// A held merge released after the card went on past its column never
/// takes the card back, and an opening still moves a card whose finished
/// arrival is held.
#[test]
fn a_released_arrival_only_moves_the_card_right() {
    let mut b = forge_bed("right", "h1");
    let open = vec![pr(1, PrState::Open, "h1", &[])];
    let merged = vec![pr(1, PrState::Merged, "h1", &[])];
    assert!(!arrive(&mut b, &open, merged));
    let held = b.d.forge.deferred.get(&b.worker).cloned().unwrap_or_default();
    assert!(held.merged, "{held:?}");
    quiet(&mut b);
    b.d.board.ticket_mut(b.worker).unwrap().column = "DONE".into();
    assert!(b.d.release_arrivals(), "the hold went");
    assert_eq!(column(&b), "DONE");
}

/// The simbly board's crown (T-1779): a merge and a deployment on a PR the
/// crown ran `glab mr` on take an ordinary ticket on, never the crown out
/// of its standing column, and nothing is held for it either.
#[test]
fn the_crown_is_never_pulled_or_held_by_a_forge_arrival() {
    for crowned in [false, true] {
        let mut b = forge_bed("crown", "h1");
        b.d.board.ticket_mut(b.worker).unwrap().column = "REVIEW".into();
        quiet(&mut b);
        if crowned {
            b.d.board.crown = Some(b.worker);
        }
        let open = vec![pr(1, PrState::Open, "h1", &[])];
        let merged = vec![pr(1, PrState::Merged, "h1", &[])];
        assert_eq!(arrive(&mut b, &open, merged.clone()), !crowned);
        let deployed = vec![pr(1, PrState::Merged, "h1", &["production"])];
        assert_eq!(arrive(&mut b, &merged, deployed), !crowned);
        assert_eq!(column(&b), if crowned { "REVIEW" } else { "PRODUCTION" });
        assert!(b.d.forge.deferred.is_empty());
    }
}

/// What the crown ran a forge command on is a worker's, not its own; what
/// its `Summary` names stays its own (T-1779).
#[test]
fn the_crowns_acts_on_workers_prs_are_not_named_on_it() {
    let mut b = forge_bed("crown-named", "h1");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.jsonl");
    let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_7","name":"Bash","input":{"command":"gh pr review 43 --approve"}}]}}"#;
    let result = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_7","content":""}]}}"#;
    std::fs::write(&path, format!("{call}\n{result}\n")).unwrap();
    let w = b.worker;
    b.d.costs.learn(w, &path.display().to_string(), crate::cost::Reader::Claude, false);
    b.d.costs.apply(crate::cost::scan(b.d.costs.jobs(), 1));
    assert!(!b.d.costs.acted_entries(w).is_empty(), "the act was read");
    assert!(!b.d.named_prs(w).theirs.is_empty(), "an ordinary ticket names it");
    // Whether a forge read is owed it: the gate's other half of the same fact.
    use crate::forge::{Cli, HostProbe};
    use crate::server::Reading;
    b.d.forge.probes.insert(
        "github.com".into(),
        HostProbe {
            cli: Some(Cli { forge: Forge::GitHub, bin: "/bin/false".into() }),
            at: std::time::Instant::now(),
            viewer: None,
            lost: None,
        },
    );
    assert_eq!(b.d.opened_unread(w, false, Reading::Cached), Some(true));
    b.d.board.crown = Some(w);
    assert!(b.d.named_prs(w).theirs.is_empty(), "the crown's acts are the workers'");
    assert_eq!(
        b.d.opened_unread(w, false, Reading::Cached),
        Some(false),
        "an act of the crown owes no read, so no gate waits on it for good"
    );
    // A `Summary` link is still the crown's own.
    let summary = "https://github.com/o/r/pull/99";
    assert!(matches!(
        b.d.write_note(
            w,
            None,
            format!("## Summary\n{summary}\n"),
            None,
            &mesimon_core::Principal::Local
        ),
        mesimon_core::command::Response::NoteWritten { .. }
    ));
    let theirs = b.d.named_prs(w).theirs;
    assert!(theirs.iter().any(|u| u == summary), "{theirs:?}");
    assert!(!theirs.iter().any(|u| u.contains("43")), "{theirs:?}");
}

/// T-2021: the crowned ticket is pinned to whatever column it sits in —
/// column `on_working`, `on_done` and `on_merged` rules never move it,
/// `get_ticket` reports no active automove rules for it, crowning clears any
/// standing automove hold or deferred forge arrival, and uncrowning restores
/// the column's rules.
#[test]
fn the_crown_is_pinned_to_its_column_ignoring_automove_and_on_merged() {
    use mesimon_core::board::{Confidence, Reason, SessionState, StopReason};
    use mesimon_core::command::{AgentAutomoveView, Response};
    use mesimon_core::Principal;

    let mut b = bed("crown-pinned");
    let w = b.worker;
    let sid = b.d.board.sessions[0].id;
    assert_eq!(
        b.d.board.column("TODO").unwrap().settings.on_working.as_deref(),
        Some("IN PROGRESS")
    );
    assert_eq!(
        b.d.board.column("IN PROGRESS").unwrap().settings.on_done.as_deref(),
        Some("REVIEW")
    );
    let auto = Principal::Automation { rule: "automove".into() };
    b.d.held.refused(w, "REVIEW", "blocked", &auto, false, 1);
    b.d.forge.deferred.entry(w).or_default().merged = true;
    assert!(!b.d.held_items().is_empty());

    // Put the ticket in TODO (on_working = IN PROGRESS), then crown it.
    b.d.place_ticket(w, "TODO", crate::server::Position::Top, &Principal::Local, None, "test")
        .unwrap();
    assert!(matches!(b.d.crown_ticket(w), Response::Ok));
    assert!(b.d.held_items().is_empty(), "crowning clears any standing automove hold");
    assert!(!b.d.forge.deferred.contains_key(&w), "crowning clears deferred forge arrivals");

    let view = b.d.agent_ticket_view(w).unwrap();
    assert_eq!(view.automove, Some(AgentAutomoveView::default()));

    // Running in TODO does not pull the crown into IN PROGRESS.
    b.d.auto_move(w, sid, &SessionState::Running, Confidence::High);
    assert_eq!(column(&b), "TODO");

    // Moving by hand to IN PROGRESS (on_done = REVIEW, on_merged = DONE):
    // neither EndTurn, Plan, nor move_on_merged moves the crown.
    b.d.board.column_mut("IN PROGRESS").unwrap().settings.on_merged = Some("DONE".into());
    b.d.place_ticket(
        w,
        "IN PROGRESS",
        crate::server::Position::Top,
        &Principal::Local,
        None,
        "test",
    )
    .unwrap();
    b.d.auto_move(
        w,
        sid,
        &SessionState::Idle { stop_reason: StopReason::EndTurn },
        Confidence::High,
    );
    b.d.auto_move(w, sid, &SessionState::RequiresAction { reason: Reason::Plan }, Confidence::High);
    b.d.move_on_merged(w);
    assert_eq!(column(&b), "IN PROGRESS");
    assert!(!b.d.merged_out_of.contains_key(&w));

    // Uncrowning restores the column's rules.
    assert!(matches!(b.d.uncrown(), Response::Ok));
    let uncrowned_view = b.d.agent_ticket_view(w).unwrap();
    assert_eq!(uncrowned_view.automove.as_ref().and_then(|a| a.on_done.as_deref()), Some("REVIEW"));
    assert_eq!(uncrowned_view.automove.as_ref().and_then(|a| a.on_merged.as_deref()), Some("DONE"));
    b.d.auto_move(
        w,
        sid,
        &SessionState::Idle { stop_reason: StopReason::EndTurn },
        Confidence::High,
    );
    assert_eq!(column(&b), "REVIEW");
    b.d.board.column_mut("REVIEW").unwrap().settings.on_merged = Some("DONE".into());
    b.d.move_on_merged(w);
    assert_eq!(column(&b), "DONE");
}

/// `get_ticket`'s `automove.held` for the bed's worker.
fn held(b: &Bed) -> Option<String> {
    b.d.agent_ticket_view(b.worker).unwrap().automove.and_then(|a| a.held)
}

fn waiting_on(why: crate::forge::waits::Why) -> Vec<crate::forge::waits::Wait> {
    let (host, repo) = ("github.com".to_string(), "acme/app".into());
    let (pr_host, env) = (Some(host.clone()), "production".into());
    vec![crate::forge::waits::Wait { host, pr_host, repo, number: 2, env, why }]
}

/// Two merged PRs, the first in production, the second, of another
/// repository, not.
fn one_of_two(b: &mut Bed) -> Vec<Pr> {
    let mut app = pr(2, PrState::Merged, "h2", &[]);
    app.repo = "acme/app".into();
    let set = vec![pr(1, PrState::Merged, "h1", &["production"]), app];
    b.d.forge.sets.insert(b.worker, set.clone());
    set
}

/// T-2053: `held` says why the next deploy arrival waits, only once a PR of
/// the ticket is there; a refused move's own words go first; and the
/// snapshot, which every card pays for, is the same to the byte.
#[test]
fn a_waiting_deploy_arrival_says_why_on_held_and_never_on_the_snapshot() {
    use crate::forge::waits::Why;
    use mesimon_core::Principal;

    let mut b = forge_bed("waits", "h1");
    quiet(&mut b);
    let w = b.worker;
    let bytes = |b: &Bed| serde_json::to_string(&b.d.snapshot()).unwrap();
    one_of_two(&mut b);
    assert_eq!(held(&b), None, "merely not deployed there yet");
    let before = bytes(&b);
    b.d.forge.waits.insert(w, waiting_on(Why::Running));
    let words = "app #2 pipeline running — before PRODUCTION";
    assert_eq!(held(&b).as_deref(), Some(words));
    assert!(b.d.held_items().is_empty());
    assert_eq!(bytes(&b), before, "not a byte on the snapshot");

    // A refused move's line goes first.
    let auto = Principal::Automation { rule: "automove".into() };
    b.d.held.refused(w, "REVIEW", "no", &auto, false, 1);
    assert_eq!(held(&b).as_deref(), Some("no"));
    b.d.held.moved(w);

    // Neither PR there: the card is parked, and quiet.
    b.d.forge.sets.get_mut(&w).unwrap()[0].deployed.clear();
    assert_eq!(held(&b), None);
    // Nobody has it.
    for p in b.d.forge.sets.get_mut(&w).unwrap() {
        p.lacks = vec!["production".into()];
    }
    assert_eq!(held(&b).as_deref(), Some("no repository has production — before PRODUCTION"));

    // In the column already, or past it, there is no next arrival.
    one_of_two(&mut b);
    for (column, says) in [("MERGED", true), ("PRODUCTION", false), ("DONE", false)] {
        b.d.board.ticket_mut(w).unwrap().column = column.into();
        assert_eq!(held(&b).is_some(), says, "{column}");
    }
    b.d.board.ticket_mut(w).unwrap().column = "MERGED".into();
    b.d.board.crown = Some(w);
    assert_eq!(b.d.arrival_wait(w), None, "nothing pulls the crown");
}

/// A card in STAGING whose PRs are all there says nothing of PRODUCTION
/// until one of them reaches it.
#[test]
fn a_card_parked_in_staging_is_quiet() {
    use crate::forge::waits::Why;
    let mut b = forge_bed("parked", "h1");
    quiet(&mut b);
    let w = b.worker;
    let settings = &mut b.d.board.column_mut("MERGED").unwrap().settings;
    (settings.arrives_on, settings.arrives_env) = (Arrival::Deployed, Some("staging".into()));
    b.d.board.ticket_mut(w).unwrap().column = "MERGED".into();
    let mut set = one_of_two(&mut b);
    for p in &mut set {
        p.deployed = vec!["staging".into()];
    }
    b.d.forge.waits.insert(w, waiting_on(Why::Missing("abcdef0123".into())));
    b.d.forge.sets.insert(w, set.clone());
    assert_eq!(held(&b), None);
    set[0].deployed.push("production".into());
    b.d.forge.sets.insert(w, set);
    let words =
        "app deployed commit abcdef0 is not in the checkout (fetch is off) — before PRODUCTION";
    b.d.git_fetch_every = std::time::Duration::ZERO;
    assert_eq!(held(&b).as_deref(), Some(words));
}

/// A merge held for the ticket's own work is as quiet as a deployment on its
/// way: it says why only once a PR of the ticket is in an environment ahead,
/// or no repository has the next. A refused move is said whatever the set.
#[test]
fn a_held_merge_is_quiet_until_a_pr_is_in_an_environment_or_none_has_one() {
    use mesimon_core::Principal;
    let mut b = forge_bed("merge-stays", "h3");
    let w = b.worker;
    let open = vec![pr(1, PrState::Open, "h1", &[])];
    assert!(!arrive(&mut b, &open, vec![pr(1, PrState::Merged, "h1", &[])]));
    assert!(b.d.forge.deferred.contains_key(&w), "held all the same");
    assert_eq!(held(&b), None, "the agent works, nothing deployed");
    quiet(&mut b);
    assert_eq!(b.d.arrival_stay(w), Some("branch ahead"));
    assert_eq!(held(&b), None, "the branch is ahead, nothing deployed");
    let auto = Principal::Automation { rule: "automove".into() };
    b.d.held.refused(w, "REVIEW", "no", &auto, false, 1);
    assert_eq!(held(&b).as_deref(), Some("no"));
    b.d.held.moved(w);

    let ahead = Some("branch ahead — before MERGED");
    one_of_two(&mut b);
    assert_eq!(held(&b).as_deref(), ahead, "one is in production");
    for p in b.d.forge.sets.get_mut(&w).unwrap() {
        p.deployed.clear();
        p.lacks = vec!["production".into()];
    }
    assert_eq!(held(&b).as_deref(), ahead, "no repository has it");
}

/// An arrival held for the ticket's own work (T-1275) says which: its agent
/// working, or the branch ahead, with the repository where there are
/// several. A merged leg reports no `ahead`: its count is only a local base
/// nobody pulled.
#[test]
fn a_held_arrival_names_the_agent_or_the_repository_ahead() {
    use crate::worktree::{Binding, BindingStatus, RepoBinding};
    let mut b = forge_bed("stays", "h2");
    let w = b.worker;
    let open = vec![pr(1, PrState::Open, "h1", &[])];
    let merged = vec![pr(1, PrState::Merged, "h1", &[])];
    assert!(!arrive(&mut b, &open, merged.clone()));
    assert!(!arrive(&mut b, &merged, vec![pr(1, PrState::Merged, "h1", &["production"])]));
    assert_eq!(held(&b).as_deref(), Some("agent working — before PRODUCTION"));
    quiet(&mut b);
    assert_eq!(held(&b).as_deref(), Some("branch ahead — before PRODUCTION"));

    let root = b.d.paths.repo_root.clone();
    let mut binding = Binding::new(
        root.join("worker"),
        "msmn/worker".into(),
        "base".into(),
        "base".into(),
        BindingStatus::Attached,
    );
    for name in ["", "api"] {
        binding.repos.push(RepoBinding {
            recut: None,
            name: name.into(),
            base: "main".into(),
            default_base: "main".into(),
            base_oid: "base".into(),
            branch_oid: "base".into(),
        });
    }
    b.d.worktrees.insert(w, binding);
    let legs = b.d.wt_repos.get_mut(&w).unwrap();
    legs[0].tip = "h1".into();
    legs[0].merged = true;
    legs[0].ahead = 3;
    let mut api = legs[0].clone();
    (api.name, api.tip, api.merged, api.ahead) = ("api".into(), "a1".into(), false, 2);
    legs.push(api);
    assert_eq!(held(&b).as_deref(), Some("branch ahead in api — before PRODUCTION"));

    let repos = b.d.agent_ticket_view(w).unwrap().repos;
    let row =
        |name: &str| serde_json::to_value(repos.iter().find(|r| r.name == name).unwrap()).unwrap();
    assert_eq!(row("root")["merge_state"], "merged");
    assert!(row("root").get("ahead").is_none(), "{}", row("root"));
    assert_eq!(row("api")["ahead"], 2);
}
