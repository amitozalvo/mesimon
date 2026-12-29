//! The board's standing warnings (T-2177): one table from a notice's kind
//! and reason to the words a person reads and the one thing they can do
//! about it. The board's chip, the Warnings dialog and the daemon's
//! re-check all read a row from here, so a new warning is a `Notice` where
//! it is raised and a row below, and nothing is drawn for it by hand.
//!
//! A row's words are for a person who has never opened a terminal on the
//! problem: what stopped, what it costs, what to do. The words a tool or a
//! parser gave stay in `Notice.detail`, shown under them.

use crate::command::Notice;
use crate::keymap::{self, Ctx, Verb};

/// How long a message waits behind text in an agent's box before the board
/// says so. A person mid-sentence is not a warning; a draft left for a
/// minute with words queued behind it is.
pub const BOX_HELD_AFTER_MS: u64 = 60_000;

/// How long the dialog shows `checking` for one press before it says no
/// answer came. A forge sign-in and its account lookup can each take the
/// CLI's own 20 s, so the read may land later and still be believed: this
/// bounds what a person watches, never the read.
pub const CHECK_SHOWN_MS: u64 = 25_000;

pub const FORGE_UNREACHABLE: &str = "forge_unreachable";
pub const BOX_HELD: &str = "box_held";
pub const PTYS_LOW: &str = "ptys_low";
pub const SHELL_ENV: &str = "shell_env";
/// A state file left where it is and not written to, as opposed to one set
/// aside and replaced by a default: saves of that kind are refused until
/// it opens, which is never "already handled".
pub const WRITE_BARRED: &str = "write_barred";

/// The one thing a person can do about a warning from its dialog row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Mesimon can resolve it: an Esc-menu verb, offered only while that
    /// row is (`fix_live`). `wait` is the shared `Fixing` box's sentence
    /// while the warning is waited out; `None` for a verb with a screen of
    /// its own (a reload, an install).
    Fix {
        verb: Verb,
        wait: Option<&'static str>,
        failed: &'static str,
    },
    /// The cause is outside mesimon: the daemon tests it again now
    /// (`Command::RecheckWarning`).
    Check,
    /// As `Check`, by a verb that already reads it again and reports how
    /// that stands on the snapshot (the shell environment's).
    CheckBy(Verb),
    /// The step is on a ticket: Enter opens the first one named.
    Open,
    None,
}

pub struct Row {
    pub kind: &'static str,
    /// `""` is every reason of the kind without a row of its own.
    pub reason: &'static str,
    /// The dialog's list line.
    pub title: fn(&Notice) -> String,
    /// The chip's words, a clause: no capital, no full stop.
    pub short: fn(&Notice) -> String,
    /// What stopped and what it costs.
    pub body: fn(&Notice) -> Vec<String>,
    /// How to resolve it, a step a line. Empty where there is nothing to do.
    pub steps: fn(&Notice) -> Vec<String>,
    pub act: Act,
    /// `x` may hide it until it changes: only what needs nothing from
    /// anyone and holds nothing back.
    pub hides: bool,
}

fn target(n: &Notice) -> String {
    n.target.clone().unwrap_or_else(|| "the forge".into())
}

fn keys(n: &Notice) -> String {
    match n.tickets.as_slice() {
        [] => "a ticket".into(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

fn text(n: &Notice) -> Vec<String> {
    vec![sentence(&n.text)]
}

/// A notice's headline as a sentence: one stop, and its first letter
/// raised unless it opens on a file's name (`queue.json could not…`).
fn sentence(s: &str) -> String {
    let s = s.trim().trim_end_matches('.');
    let named = s.split(' ').next().is_some_and(|w| w.contains(['.', '/']));
    let mut chars = s.chars();
    match chars.next() {
        Some(first) if !named => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        Some(_) => format!("{s}."),
        None => String::new(),
    }
}

fn none(_: &Notice) -> Vec<String> {
    Vec::new()
}

/// A list line is one row of a 64-cell dialog beside its action's words:
/// forty cells or so, the subject first.
fn prs_title(n: &Notice) -> String {
    // A repository is named without its host here, which the words under
    // the list give whole: `owner/name` fits where `host/owner/name` is cut.
    let whole = target(n);
    let named = match whole.split_once('/') {
        Some((host, path)) if host.contains('.') && path.contains('/') => path,
        _ => &whole,
    };
    format!("{named}: pull requests not read")
}

fn sign_in_steps(n: &Notice) -> Vec<String> {
    // The command itself is the dialog's own line under the steps, whole,
    // where `c` copies it.
    let mut steps = Vec::new();
    if n.command.is_some() {
        steps.push("In any terminal, run the line below (c copies it).".into());
    }
    steps.push("Come back here and press r. Mesimon checks right away.".into());
    steps
}

/// What to do about a message held behind text in a box. Clearing the box
/// is the one way that keeps the message: a prompt a person sends takes an
/// ordinary waiting ask's place (the daemon drops it as talked past), so no
/// step promises delivery after a send.
fn box_steps(n: &Notice, sent: &str) -> Vec<String> {
    vec![
        format!("Press enter to open {} and read what is in the box.", keys(n)),
        "Clear the box and the waiting message goes through once the agent is free.".into(),
        format!("{sent}, a waiting message may be dropped, not sent after it."),
    ]
}

fn minutes(since_ms: u64, now_ms: u64) -> u64 {
    now_ms.saturating_sub(since_ms) / 60_000
}

/// `for 41 minutes`, from the notice's own clock; nothing where it has none.
pub fn waited(n: &Notice, now_ms: u64) -> String {
    match (n.since_ms, minutes(n.since_ms, now_ms)) {
        (0, _) => String::new(),
        (_, 0 | 1) => " for a minute".into(),
        (_, m) => format!(" for {m} minutes"),
    }
}

static ROWS: &[Row] = &[
    Row {
        kind: FORGE_UNREACHABLE,
        reason: "sign_in",
        title: prs_title,
        short: |n| format!("{} sign-in lost", target(n)),
        body: |n| {
            vec![format!(
                "Mesimon can't sign in to {}, so the pull requests shown on your cards stop \
                 updating. Nothing is lost.",
                target(n)
            )]
        },
        steps: sign_in_steps,
        act: Act::Check,
        hides: false,
    },
    Row {
        kind: FORGE_UNREACHABLE,
        reason: "no_cli",
        title: prs_title,
        short: |n| format!("{} has no reader", target(n)),
        body: |n| {
            vec![format!(
                "Nothing on this computer can read {}, so its pull requests never reach your \
                 cards.",
                target(n)
            )]
        },
        steps: |n| {
            let mut steps = vec!["Install GitHub's gh or GitLab's glab.".to_string()];
            steps.extend(sign_in_steps(n));
            steps
        },
        act: Act::Check,
        hides: false,
    },
    Row {
        kind: FORGE_UNREACHABLE,
        reason: "account",
        title: prs_title,
        short: |n| format!("{} account unknown", target(n)),
        body: |n| {
            vec![format!(
                "{} is signed in but did not say which account, so Mesimon can't list your \
                 merge requests there. This is usually the network.",
                target(n)
            )]
        },
        steps: |_| vec!["Press r to ask again now. It also asks by itself every minute.".into()],
        act: Act::Check,
        hides: false,
    },
    Row {
        kind: FORGE_UNREACHABLE,
        reason: "rate_limited",
        title: prs_title,
        short: |n| format!("{} rate limited", target(n)),
        body: |n| {
            vec![format!(
                "The forge is limiting how often {} can be read. Mesimon reads it again by \
                 itself, and asking sooner would only extend the limit.",
                target(n)
            )]
        },
        steps: none,
        act: Act::None,
        hides: false,
    },
    Row {
        kind: FORGE_UNREACHABLE,
        reason: "",
        title: prs_title,
        short: |n| format!("{} not read", target(n)),
        body: |n| {
            vec![format!(
                "{} did not answer, so its pull requests are as old as the last read that \
                 worked. Mesimon waits a few minutes before asking again by itself.",
                target(n)
            )]
        },
        steps: |_| vec!["Press r to ask again now.".into()],
        act: Act::Check,
        hides: false,
    },
    Row {
        kind: SHELL_ENV,
        reason: "",
        title: |_| "Your shell settings could not be read".into(),
        short: |_| "shell settings not read".into(),
        body: |_| {
            vec!["Mesimon reads your shell's startup files so agents get your PATH and \
                  variables. The last read failed, so agents keep what the read before found."
                .into()]
        },
        steps: |_| {
            vec![
                "Fix the error in your shell's startup file (it is quoted below).".into(),
                "Press r to read it again.".into(),
            ]
        },
        act: Act::CheckBy(Verb::ReloadShellEnv),
        hides: false,
    },
    Row {
        kind: crate::command::SERVER_CUT_OFF,
        reason: "",
        title: |_| "New agents can't read this folder".into(),
        short: |_| "agents can't read this folder".into(),
        // The fix's cost and its refusal are said before the key: the
        // daemon answers OK before the restart is over, and refuses the
        // whole of it while one agent cannot park.
        body: |_| {
            vec![
                "macOS has stopped Mesimon's agents from reading this folder, so a new agent \
                 closes the moment it starts."
                    .into(),
                "The fix restarts the part of Mesimon that runs your agents: every agent is \
                 put to sleep and wakes where it left off, and open ! terminals close. It is \
                 refused while an agent is mid-turn or can't be put to sleep yet, and nothing \
                 restarts then."
                    .into(),
            ]
        },
        steps: |_| vec!["Press enter to restart it now.".into()],
        act: Act::Fix {
            verb: Verb::RestartServer,
            wait: Some("Restarting your agents…"),
            failed: "Couldn’t restart your agents.",
        },
        hides: false,
    },
    Row {
        kind: "protocol_mismatch",
        reason: "",
        title: older_title,
        short: older_short,
        body: older_body,
        steps: older_steps,
        act: OLDER_ACT,
        hides: false,
    },
    Row {
        kind: "build_skew",
        reason: "",
        title: older_title,
        short: older_short,
        body: older_body,
        steps: older_steps,
        act: OLDER_ACT,
        hides: false,
    },
    Row {
        kind: "daemon_down",
        reason: "",
        title: |_| "The background process is not answering".into(),
        short: |_| "background process not answering".into(),
        body: |_| {
            vec!["This window can't reach the part of Mesimon that runs your agents. It tries \
                  again every 2 seconds by itself."
                .into()]
        },
        steps: |_| vec!["If this stays, run  mesimon doctor  in a terminal: it says why.".into()],
        act: Act::None,
        hides: false,
    },
    Row {
        kind: "merge_train_blocked",
        reason: "",
        title: |n| format!("Merging is on hold for {}", keys(n)),
        short: |n| format!("merge on hold: {}", keys(n)),
        body: |n| {
            vec![format!(
                "Mesimon was about to merge {} and your checkout would not take it. It tries \
                 again by itself once the checkout allows it.",
                keys(n)
            )]
        },
        steps: |_| vec!["Press enter to open the ticket and see what stands in the way.".into()],
        act: Act::Open,
        hides: false,
    },
    Row {
        kind: "merge_train_suspended",
        reason: "",
        title: |n| format!("Auto merge stopped for {}", keys(n)),
        short: |n| format!("auto merge stopped: {}", keys(n)),
        body: |n| {
            vec![format!(
                "Mesimon asked {} to rebase too many times in a row, so it stopped asking.",
                keys(n)
            )]
        },
        steps: |_| {
            vec!["Press enter to open the ticket. Merge it yourself with m, or move it to \
                  another column: either one starts auto merge for it again."
                .into()]
        },
        act: Act::Open,
        hides: false,
    },
    Row {
        kind: "automation_suspended",
        reason: "",
        title: |n| format!("{} stopped moving by itself", keys(n)),
        short: |n| format!("{} stopped moving", keys(n)),
        body: |n| {
            vec![format!(
                "{} moved between columns too often, too fast, so Mesimon stopped moving it.",
                keys(n)
            )]
        },
        steps: |_| {
            vec!["Move it to a column yourself, or leave it: moving starts again after a quiet \
                  spell."
                .into()]
        },
        act: Act::Open,
        hides: false,
    },
    Row {
        kind: BOX_HELD,
        reason: "text",
        title: |n| format!("{}'s agent has text in its box", keys(n)),
        short: |n| format!("{}: text in the box", keys(n)),
        body: |n| {
            vec![format!(
                "There is unsent text in the box of {}'s agent, and a message for that agent \
                 is waiting behind it. Mesimon can't tell whose text it is, so it leaves it \
                 alone.",
                keys(n)
            )]
        },
        steps: |n| box_steps(n, "If the text is sent instead"),
        act: Act::Open,
        hides: false,
    },
    Row {
        kind: BOX_HELD,
        reason: "",
        title: |n| format!("{} is waiting behind your unsent text", keys(n)),
        short: |n| format!("{} waits behind your draft", keys(n)),
        body: |n| {
            vec![format!(
                "You started typing to {}'s agent and didn't send it. Mesimon never types over \
                 your words, so a message for that agent is waiting behind them.",
                keys(n)
            )]
        },
        steps: |n| box_steps(n, "If you send your text instead"),
        act: Act::Open,
        hides: false,
    },
    Row {
        kind: "quarantined",
        reason: WRITE_BARRED,
        title: |_| "Changes to a file are not being saved".into(),
        short: |_| "a file can't be saved".into(),
        body: |n| {
            vec![
                sentence(&n.text),
                "Mesimon left the file as it is. Until it opens, changes of that kind are kept \
                 in memory only and are lost when Mesimon restarts."
                    .into(),
            ]
        },
        steps: |_| {
            vec!["Check that the file can be read and written (its path is below), then \
                  restart Mesimon."
                .into()]
        },
        act: Act::None,
        hides: false,
    },
    Row {
        kind: "quarantined",
        reason: "",
        title: |_| "A damaged file was set aside".into(),
        short: |_| "damaged file set aside".into(),
        body: text,
        steps: |_| {
            vec!["Nothing to do. The damaged copy is kept beside the new one in case you want \
                  to look."
                .into()]
        },
        act: Act::None,
        hides: true,
    },
    Row {
        kind: "future_version",
        reason: "",
        title: |_| "A file was written by a newer Mesimon".into(),
        short: |_| "file from a newer Mesimon".into(),
        body: text,
        steps: |_| vec!["Update Mesimon. Until then the file is left exactly as it is.".into()],
        act: Act::Fix {
            verb: Verb::InstallUpdate,
            wait: None,
            failed: "Couldn’t install the update.",
        },
        hides: false,
    },
    Row {
        kind: "worktrees_barred",
        reason: "",
        title: |_| "Worktree records could not be read".into(),
        short: |_| "worktree records not read".into(),
        body: text,
        steps: |_| vec!["Restart Mesimon to read them again.".into()],
        act: Act::None,
        hides: false,
    },
    Row {
        kind: "columns_barred",
        reason: "",
        title: |_| "The board's upgrade could not be saved".into(),
        short: |_| "board upgrade not saved".into(),
        body: |_| {
            vec!["Mesimon upgraded this board's settings and could not write them to disk. \
                  Changes to columns are not saved until it can."
                .into()]
        },
        steps: |_| {
            vec!["Check that the board's folder can be written, then restart Mesimon.".into()]
        },
        act: Act::None,
        hides: false,
    },
    Row {
        kind: "ticket_rekey",
        reason: "",
        title: |_| "A renamed ticket was left aside".into(),
        short: |_| "a renamed ticket was left aside".into(),
        body: text,
        steps: none,
        act: Act::None,
        hides: true,
    },
    Row {
        kind: "duplicate_recovery",
        reason: "",
        title: |_| "A duplicated ticket could not be finished".into(),
        short: |_| "a duplicate was not finished".into(),
        body: text,
        steps: |_| vec!["Restart Mesimon to try again.".into()],
        act: Act::None,
        hides: true,
    },
    Row {
        kind: "import_recovery",
        reason: "",
        title: |_| "An imported ticket could not be finished".into(),
        short: |_| "an import was not finished".into(),
        body: text,
        steps: |_| vec!["Restart Mesimon to try again.".into()],
        act: Act::None,
        hides: true,
    },
    Row {
        kind: PTYS_LOW,
        reason: "",
        title: |_| "Close to the limit of open terminals".into(),
        short: |_| "terminals almost full".into(),
        body: |n| {
            vec![format!(
                "{} terminal slots on this computer are in use. At the limit no new agent or \
                 terminal can start.",
                n.target.as_deref().unwrap_or("Nearly all")
            )]
        },
        steps: |_| {
            vec!["Put finished agents to sleep (enter, where there are some) or close \
                  terminals you no longer need."
                .into()]
        },
        act: Act::Fix {
            verb: Verb::SleepAllDone,
            wait: None,
            failed: "Couldn’t put the finished agents to sleep.",
        },
        hides: true,
    },
];

const OLDER_ACT: Act =
    Act::Fix { verb: Verb::Reload, wait: None, failed: "Couldn’t restart Mesimon." };

fn older_title(_: &Notice) -> String {
    "The background process is an older version".into()
}

fn older_short(_: &Notice) -> String {
    "background process is older".into()
}

fn older_body(_: &Notice) -> Vec<String> {
    vec!["This window is newer than the part of Mesimon that runs in the background, so some \
          of what it asks is not understood."
        .into()]
}

fn older_steps(_: &Notice) -> Vec<String> {
    vec!["Press enter (or U) to restart it on this version. Your agents keep running.".into()]
}

/// A kind this build has no words for: a newer daemon's, or one whose own
/// sentence is all there is to say. Its text, and nothing to press.
static OTHER: Row = Row {
    kind: "",
    reason: "",
    title: |n| sentence(&n.text).trim_end_matches('.').to_string(),
    short: |n| n.text.clone(),
    body: text,
    steps: none,
    act: Act::None,
    hides: true,
};

/// The row for a notice: its kind and reason, else its kind's own, else
/// [`OTHER`].
pub fn row(n: &Notice) -> &'static Row {
    ROWS.iter()
        .find(|r| r.kind == n.kind && r.reason == n.reason)
        .or_else(|| ROWS.iter().find(|r| r.kind == n.kind && r.reason.is_empty()))
        .unwrap_or(&OTHER)
}

/// What the row offers right now: a fix whose menu row is not live (no
/// update to install, no finished agent to sleep) is nothing to do.
pub fn act(n: &Notice, ctx: &Ctx) -> Act {
    match row(n).act {
        Act::Fix { verb, .. } if !keymap::menu_live(verb, ctx) => Act::None,
        Act::Open if n.tickets.is_empty() => Act::None,
        act => act,
    }
}

/// The dialog's word for what a row offers, at its right end.
pub fn act_word(n: &Notice, ctx: &Ctx) -> String {
    match act(n, ctx) {
        Act::Fix { .. } => "enter fix".into(),
        Act::Check | Act::CheckBy(_) => "r check again".into(),
        Act::Open => format!("enter open {}", n.tickets[0]),
        Act::None => "nothing to do".into(),
    }
}

/// Whether the daemon tests this warning on a person's ask
/// (`Command::RecheckWarning`): the rows whose action is `Check`.
pub fn rechecks(n: &Notice) -> bool {
    row(n).act == Act::Check
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list row is 45 cells or so beside its action: a repository's
    /// host is left to the words under the list, a host is named whole.
    #[test]
    fn a_forge_row_names_a_repository_without_its_host() {
        let title = |target: &str, reason: &str| {
            let n = Notice::new(FORGE_UNREACHABLE, "x").with_target(target).with_reason(reason);
            (row(&n).title)(&n)
        };
        assert_eq!(title("github.com/demo/walk", ""), "demo/walk: pull requests not read");
        assert_eq!(title("o/r", ""), "o/r: pull requests not read");
        assert_eq!(title("gitlab.com", "sign_in"), "gitlab.com: pull requests not read");
        assert!(title("gitlab.example.com/acme/board-tools", "").chars().count() <= 45);
    }

    fn forge(reason: &str) -> Notice {
        Notice::new(FORGE_UNREACHABLE, "x")
            .with_reason(reason)
            .with_target("gitlab.com")
            .with_command(Some("glab auth login --hostname gitlab.com".into()))
    }

    /// One kind, an action per reason: a lost sign-in is checked again and
    /// a rate limit is not, which a table keyed by kind alone cannot say.
    #[test]
    fn a_reason_picks_its_own_row_and_action() {
        assert_eq!(row(&forge("sign_in")).act, Act::Check);
        assert!(rechecks(&forge("sign_in")));
        assert_eq!(row(&forge("rate_limited")).act, Act::None);
        assert!(!rechecks(&forge("rate_limited")));
        // A reason this build does not know takes the kind's own row.
        assert_eq!(row(&forge("tomorrow")).reason, "");
        assert!(rechecks(&forge("tomorrow")));
        let steps = (row(&forge("sign_in")).steps)(&forge("sign_in"));
        assert_eq!(steps.len(), 2, "run the line, then check: {steps:?}");
        let bare = Notice::new(FORGE_UNREACHABLE, "x").with_reason("sign_in");
        assert_eq!((row(&bare).steps)(&bare).len(), 1, "no line to run, none promised");
    }

    /// A newer daemon's kind draws as its own sentence with nothing to
    /// press, and never fails the list.
    #[test]
    fn an_unknown_kind_reads_as_its_own_text() {
        let n = Notice::new("from_tomorrow", "the moon is offline");
        let r = row(&n);
        assert_eq!((r.title)(&n), "The moon is offline");
        assert_eq!((r.body)(&n), ["The moon is offline."]);
        let file = Notice::new("quarantined", "queue.json could not be read");
        assert_eq!((row(&file).body)(&file), ["queue.json could not be read."]);
        assert_eq!(act(&n, &Ctx::default()), Act::None);
        assert!(!rechecks(&n));
    }

    /// A state file left unreadable bars its writes: never "set aside",
    /// never hidden.
    #[test]
    fn a_write_bar_is_never_hidden_as_already_handled() {
        let barred = Notice::new("quarantined", "columns.toml could not be opened")
            .with_reason(WRITE_BARRED);
        let aside = Notice::new("quarantined", "queue.json could not be read");
        assert!(!row(&barred).hides);
        assert!((row(&barred).body)(&barred).join(" ").contains("lost when Mesimon restarts"));
        assert!(row(&aside).hides);
        for kind in ["worktrees_barred", "columns_barred", "future_version", "daemon_down"] {
            assert!(!row(&Notice::new(kind, "x")).hides, "{kind}");
        }
    }

    /// A fix is offered only while its Esc-menu row is, and a ticket's step
    /// only with a ticket to open.
    #[test]
    fn a_fix_is_its_menu_rows_and_gone_with_it() {
        let cut = Notice::new(crate::command::SERVER_CUT_OFF, "x");
        assert_eq!(act(&cut, &Ctx::default()), Act::None);
        let ctx = Ctx { server_cut_off: true, ..Ctx::default() };
        assert!(matches!(act(&cut, &ctx), Act::Fix { verb: Verb::RestartServer, .. }));
        assert_eq!(act_word(&cut, &ctx), "enter fix");
        let held = Notice::new(BOX_HELD, "x");
        assert_eq!(act(&held, &ctx), Act::None);
        let held = held.with_tickets(vec!["T-12".into()]);
        assert_eq!(act_word(&held, &ctx), "enter open T-12");
        assert_eq!((row(&held).short)(&held), "T-12 waits behind your draft");
    }

    /// A prompt a person sends takes an ordinary waiting ask's place (the
    /// daemon drops it as talked past), so neither held-draft row tells
    /// them to send and expect the message after it. Clearing the box is
    /// the step that keeps it, and each row says both.
    #[test]
    fn a_held_draft_row_never_promises_delivery_after_a_send() {
        for (reason, sent) in
            [("", "If you send your text instead"), ("text", "If the text is sent")]
        {
            let n = Notice::new(BOX_HELD, "x").with_reason(reason).with_tickets(vec!["T-7".into()]);
            let steps = (row(&n).steps)(&n);
            assert_eq!(steps.len(), 3, "{steps:?}");
            assert_eq!(steps[0], "Press enter to open T-7 and read what is in the box.");
            assert!(steps[1].starts_with("Clear the box and the waiting message goes through"));
            assert!(steps[2].starts_with(sent), "{steps:?}");
            assert!(steps[2].contains("may be dropped, not sent after it"), "{steps:?}");
            let all = steps.join(" ");
            for promise in ["send your text or", "sends the waiting message once the box"] {
                assert!(!all.contains(promise), "{reason}: {all}");
            }
            assert_eq!(act(&n, &Ctx::default()), Act::Open, "the ticket is the only action");
        }
    }

    /// Every row is plain words: no code names, and a clause for the chip.
    #[test]
    fn every_row_reads_as_plain_words() {
        for r in ROWS {
            let n = Notice::new(r.kind, "a file could not be read")
                .with_reason(r.reason)
                .with_target("gitlab.com")
                .with_tickets(vec!["T-1".into()]);
            let short = (r.short)(&n);
            assert!(!short.ends_with('.') && !short.is_empty(), "{}: {short:?}", r.kind);
            let all = [(r.title)(&n), (r.body)(&n).join(" "), (r.steps)(&n).join(" ")].join(" ");
            for jargon in ["daemon", "tmux", "notice", "probe", "PATH)", "schema", "quarantin"] {
                assert!(!all.contains(jargon), "{}/{}: {jargon:?} in {all:?}", r.kind, r.reason);
            }
        }
    }

    #[test]
    fn a_wait_is_said_in_minutes() {
        let n = Notice::new(BOX_HELD, "x").since(1_000);
        assert_eq!(waited(&n, 1_000 + 41 * 60_000), " for 41 minutes");
        assert_eq!(waited(&n, 1_000 + 61_000), " for a minute");
        assert_eq!(waited(&Notice::new(BOX_HELD, "x"), 99), "");
    }
}
