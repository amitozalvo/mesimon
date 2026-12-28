//! `mesimon clean` and `mesimon uninstall` (T-2133): what a person reads and
//! answers around `mesimon_daemon::clean`, which does the work. The plan is
//! always printed before anything changes, and the answer defaults to no.

use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;
use mesimon_core::text::scrub_text;
use mesimon_daemon::clean::{self, count, Board, Done, Found, Plan, Tickets, Work};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Clean,
    Uninstall,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    repo: Option<PathBuf>,
    all: bool,
    delete_tickets: bool,
    dry_run: bool,
    yes: bool,
    help: bool,
}

const CLEAN_USAGE: &str = "\
usage: mesimon clean [--repo <path>] [--delete-tickets] [--dry-run] [--yes]
Take mesimon off one project (default: the current directory). It shows what goes and
what stays, and asks before it changes anything. Unfinished work always stays.

  --delete-tickets  delete the board's tickets, notes and settings too, to start from scratch
  --dry-run         show the plan and change nothing
  --yes             do not ask; for scripts

To remove mesimon from this computer: mesimon uninstall --all";

const UNINSTALL_USAGE: &str = "\
usage: mesimon uninstall --all [--delete-tickets] [--dry-run] [--yes]
       mesimon uninstall [--repo <path>] [--delete-tickets] [--dry-run] [--yes]
With --all, take mesimon off this computer: every project, then its own files. Without it,
off one project (default: the current directory), as mesimon clean does. It shows what goes
and what stays, and asks before it changes anything. Unfinished work always stays.

  --delete-tickets  delete the tickets, notes, board settings and crown instructions too
  --dry-run         show the plan and change nothing
  --yes             do not ask; for scripts";

/// Accept only the documented forms: a mistyped flag must never read as a go.
fn parse(verb: Verb, args: &[String]) -> Option<Args> {
    let mut out = Args::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--repo" if out.repo.is_none() => {
                out.repo = Some(rest.next().filter(|p| !p.starts_with('-'))?.into());
            }
            "--all" if verb == Verb::Uninstall => out.all = true,
            "--delete-tickets" => out.delete_tickets = true,
            "--dry-run" => out.dry_run = true,
            "--yes" => out.yes = true,
            "--help" | "-h" => out.help = true,
            _ => return None,
        }
    }
    (!(out.all && out.repo.is_some())).then_some(out)
}

/// The exit status: 0 done, or nothing to do, or declined; 1 refused or
/// failed; 2 not understood.
pub fn run(verb: Verb, args: &[String]) -> i32 {
    let usage = if verb == Verb::Clean { CLEAN_USAGE } else { UNINSTALL_USAGE };
    let Some(args) = parse(verb, args) else {
        eprintln!("{usage}");
        return 2;
    };
    if args.help {
        println!("{usage}");
        return 0;
    }
    let ran = if args.all { whole_computer(&args) } else { one_project(verb, &args) };
    ran.unwrap_or_else(|e| {
        eprintln!("mesimon: {}", scrub_text(&format!("{e:#}")));
        1
    })
}

// ---- one project ------------------------------------------------------------

fn one_project(verb: Verb, args: &Args) -> Result<i32> {
    let repo = args.repo.clone().map_or_else(std::env::current_dir, Ok)?;
    let board = Board::at(&repo)?;
    let reading = Reading::start();
    let plan = clean::look(&board)?;
    drop(reading);
    let root = &board.paths.repo_root;
    let deletes = args.delete_tickets && plan.tickets.is_some();

    if plan.is_clean() && !deletes {
        println!("{}", nothing_to_clean(&plan, root));
        return Ok(0);
    }
    if deletes {
        tickets_are_ours(&plan)?;
    }
    let title = match verb {
        Verb::Clean => "Clean mesimon off this project",
        Verb::Uninstall => "Remove mesimon from this project",
    };
    println!("{title}\n{}  {}\n", scrub_text(&board.name()), shown(root));
    print!("{}", project_plan(&plan, deletes));
    if !deletes && plan.tickets.is_some() {
        println!("To delete the tickets too and start from scratch, add --delete-tickets.\n");
    }
    if args.dry_run {
        println!("Dry run: nothing changed.");
        return Ok(0);
    }
    if let Some(why) = refusal(std::slice::from_ref(&plan)) {
        println!("{why}");
        return Ok(1);
    }
    print!("{}", unsure(std::slice::from_ref(&plan)));
    let question = format!("{title}?");
    if let Some(code) = declined(args, &question, deletes) {
        return Ok(code);
    }

    let done = clean::clean(&plan, args.delete_tickets)?;
    println!();
    print!("{}", outcome(&[(&plan, &done)]));
    let name = scrub_text(&board.name());
    if done.tickets_deleted {
        println!("Done. {name} has no board now. Run mesimon there to start from scratch.");
    } else {
        println!("Done. Mesimon is off {name}. Run mesimon there to open the board again.");
    }
    if verb == Verb::Uninstall {
        println!("To remove it from the whole computer: mesimon uninstall --all");
    }
    Ok(0)
}

/// Tickets somebody keeps in a git repository of their own are not deleted.
fn tickets_are_ours(plan: &Plan) -> Result<()> {
    let Some(dir) = plan.tickets_in_git() else { return Ok(()) };
    anyhow::bail!(
        "{} is a git checkout of its own, so its tickets are yours to delete. Run this again \
         without --delete-tickets. Nothing changed.",
        shown(&dir)
    )
}

fn nothing_to_clean(plan: &Plan, root: &Path) -> String {
    let mut out = String::new();
    let kept: Vec<&Work> = plan.kept().collect();
    if plan.tickets.is_none() && kept.is_empty() {
        out += &format!("There is no mesimon board in {}. Nothing changed.", shown(root));
        let above = root.ancestors().skip(1).find(|a| a.join(".mesimon/board").is_dir());
        if let Some(above) = above {
            out += &format!("\nThe board above it: mesimon clean --repo {}", quoted(above));
        }
        return out;
    }
    out += &format!("Already clean: mesimon runs nothing in {}.\n\nStill here\n", shown(root));
    out += &kept_work(&[plan]);
    out += &untouched(strangers(&[plan], false));
    out += &tickets_line(plan);
    out += "\nNothing changed.";
    if plan.tickets.is_some() {
        out += " To delete the tickets too, add --delete-tickets.";
    }
    out
}

fn project_plan(plan: &Plan, deletes: bool) -> String {
    let mut out = String::new();
    section(&mut out, "Will stop", &stops(std::slice::from_ref(plan)));
    let mut goes = finished_work(&[plan]);
    if plan.state {
        goes += "  this board's sessions, logs and settings on this computer\n";
    }
    if deletes {
        goes += &tickets_line(plan);
    }
    section(&mut out, "Will remove", &goes);
    let mut stays = kept_work(&[plan]);
    stays += &untouched(strangers(&[plan], deletes));
    if !deletes {
        stays += &tickets_line(plan);
    }
    stays += YOURS;
    section(&mut out, "Will keep", &stays);
    section(&mut out, "Remote Control", &remote_control(std::slice::from_ref(plan)));
    out
}

const YOURS: &str = "  your code, and your agents' conversations in Claude Code, Codex and agy\n";

fn tickets_line(plan: &Plan) -> String {
    let dir = shown(&plan.board.paths.board_dir);
    plan.tickets.as_ref().map_or(String::new(), |t| format!("  {}, in {dir}\n", contents(t)))
}

/// What a `.mesimon` folder holds, everything a person wrote named.
fn contents(tickets: &Tickets) -> String {
    let mut out = match tickets.count() {
        0 => "the board, which has no tickets".to_string(),
        n => format!("{}, with notes and columns", count(n, "ticket")),
    };
    if tickets.attachments() > 0 {
        out += &format!(", {}", count(tickets.attachments(), "attachment"));
    }
    if tickets.crown() {
        out += ", its crown instructions (CROWN.md)";
    }
    out
}

// ---- the whole computer -----------------------------------------------------

/// One line on a terminal while git is asked about every worktree, gone when
/// the answer is there.
struct Reading;

impl Reading {
    fn start() -> Option<Self> {
        let shows = std::io::stderr().is_terminal();
        shows.then(|| eprint!("Looking at what is here... nothing changes yet"));
        shows.then_some(Self)
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        eprint!("\r\x1b[K");
    }
}

fn whole_computer(args: &Args) -> Result<i32> {
    let reading = Reading::start();
    let found = clean::discover()?;
    let mut plans = Vec::new();
    let mut unread = Vec::new();
    for board in &found.boards {
        match clean::look(board) {
            Ok(plan) => plans.push(plan),
            Err(e) => unread.push((board, format!("{e:#}"))),
        }
    }
    drop(reading);
    if args.delete_tickets {
        plans.iter().try_for_each(tickets_are_ours)?;
    }
    println!("Uninstall mesimon from this computer\n");
    print!("{}", computer_plan(&plans, &found, args.delete_tickets));
    if !unread.is_empty() {
        println!("Cannot be read, so nothing of them is touched");
        for (board, why) in &unread {
            println!("  {}  {}", scrub_text(&board.name()), scrub_text(why));
        }
        println!();
    }
    println!(
        "Last step, yours\n  the program itself, once the rest is gone:\n    {}\n",
        remove_program()
    );
    if !args.delete_tickets && plans.iter().any(|p| p.tickets.is_some()) {
        println!("To delete the tickets too, add --delete-tickets.\n");
    }
    if args.dry_run {
        println!("Dry run: nothing changed.");
        return Ok(i32::from(!unread.is_empty()));
    }
    if let Some(why) = refusal(&plans) {
        println!("{why}");
        return Ok(1);
    }
    print!("{}", unsure(&plans));
    let deletes =
        args.delete_tickets && (plans.iter().any(|p| p.tickets.is_some()) || found.crown.is_some());
    if let Some(code) = declined(args, "Uninstall mesimon from this computer?", deletes) {
        return Ok(code);
    }

    found.hold(&plans)?;
    println!();
    let mut done = Vec::new();
    let mut failed = !unread.is_empty();
    for plan in &plans {
        match clean::clean(plan, args.delete_tickets) {
            Ok(d) => done.push((plan, d)),
            Err(e) => {
                failed = true;
                let name = scrub_text(&plan.board.name());
                println!("{name} was not finished: {}", scrub_text(&format!("{e:#}")));
            }
        }
    }
    let pairs: Vec<(&Plan, &Done)> = done.iter().map(|(p, d)| (*p, d)).collect();
    print!("{}", outcome(&pairs));
    if failed {
        println!(
            "Not finished: mesimon's own files stay until every project is done. Run \
             mesimon uninstall --all again."
        );
        return Ok(1);
    }
    let left = clean::clean_machine(&found, args.delete_tickets)?;
    if !left.is_empty() {
        println!("Still in ~/.local/state/mesimon: {}.", left_words(&left));
    }
    println!("Done. Remove the program itself with:\n  {}", remove_program());
    Ok(0)
}

/// What stays in the state root, by name, the boards' keys as a count.
fn left_words(left: &[PathBuf]) -> String {
    let names: Vec<String> = left
        .iter()
        .map(|p| scrub_text(&p.file_name().unwrap_or_default().to_string_lossy()))
        .collect();
    let is_board = |n: &&String| n.len() == 16 && n.bytes().all(|c| c.is_ascii_hexdigit());
    let boards = names.iter().filter(is_board).count();
    let mut out: Vec<String> = names.iter().filter(|n| !is_board(n)).cloned().collect();
    if boards > 0 {
        out.insert(0, format!("the unfinished work of {}", count(boards, "project")));
    }
    out.join(", ")
}

fn computer_plan(plans: &[Plan], found: &Found, delete_tickets: bool) -> String {
    let mut out = String::new();
    let all: Vec<&Plan> = plans.iter().collect();
    section(&mut out, "Will stop", &stops(plans));

    let mut goes = finished_work(&all);
    let here: Vec<&Plan> =
        all.iter().copied().filter(|p| p.state && p.board.root.is_some()).collect();
    if !here.is_empty() {
        goes += &format!("  sessions, logs and settings of {}\n", count(here.len(), "project"));
        goes += &table(
            here.iter().map(|p| (scrub_text(&p.board.name()), shown(&p.board.paths.repo_root))),
        );
    }
    let gone: Vec<&Plan> = all.iter().copied().filter(|p| p.board.root.is_none()).collect();
    if !gone.is_empty() {
        goes += &format!(
            "  the same of {} whose folder is gone or not mounted; any tickets are still in it\n",
            count(gone.len(), "project")
        );
        goes += &table(gone.iter().map(|p| {
            let was = p
                .board
                .was
                .as_ref()
                .map_or("folder unknown".into(), |w| format!("was {}", shown(w)));
            (scrub_text(&p.board.name()), was)
        }));
    }
    if !found.scrap.is_empty() {
        goes += &format!("  {}\n", count(found.scrap.len(), "leftover folder"));
    }
    goes += "  mesimon's own settings, agent tiers and Remote Control sign-in\n";
    let with_tickets: Vec<&Plan> = all.iter().copied().filter(|p| p.tickets.is_some()).collect();
    let mut tickets = String::new();
    if !with_tickets.is_empty() {
        tickets += "  each project's board, in its .mesimon folder\n";
        tickets += &table(with_tickets.iter().filter_map(|p| {
            p.tickets.as_ref().map(|t| (scrub_text(&p.board.name()), contents(t)))
        }));
    }
    if let Some(crown) = &found.crown {
        tickets += &format!("  your crown instructions, {}\n", shown(crown));
    }
    if delete_tickets {
        goes += &tickets;
    }
    section(&mut out, "Will remove", &goes);

    let mut stays = kept_work(&all);
    let mut others = strangers(&all, delete_tickets);
    others.extend(found.strangers.iter().map(|p| shown(p)));
    stays += &untouched(others);
    if let Some(links) = &found.links {
        stays += "  the links between your boards, written by a newer mesimon\n";
        stays += &table(std::iter::once((shown(links), String::new())));
    }
    if !delete_tickets {
        stays += &tickets;
    }
    stays += YOURS;
    section(&mut out, "Will keep", &stays);
    section(&mut out, "Remote Control", &remote_control(plans));
    out
}

// ---- the parts both plans are made of ---------------------------------------

fn section(out: &mut String, title: &str, body: &str) {
    if !body.is_empty() {
        *out += &format!("{title}\n{body}\n");
    }
}

/// Two columns, indented under the line above them.
fn table(rows: impl Iterator<Item = (String, String)>) -> String {
    let rows: Vec<(String, String)> = rows.collect();
    let wide = rows.iter().map(|(a, _)| a.chars().count()).max().unwrap_or(0).min(56);
    rows.iter().map(|(a, b)| format!("    {a:<wide$}  {b}").trim_end().to_string() + "\n").collect()
}

fn stops(plans: &[Plan]) -> String {
    let mut out = String::new();
    match plans.iter().filter(|p| p.daemon).count() {
        0 => {}
        1 if plans.len() == 1 => out += "  the board's background process\n",
        n => out += &format!("  the background process of {}\n", count(n, "project")),
    }
    let agents = plans.iter().map(|p| p.agents).sum();
    let terminals = plans.iter().map(|p| p.terminals).sum();
    let mut panes = Vec::new();
    if agents > 0 {
        panes.push(count(agents, "running agent"));
    }
    if terminals > 0 {
        panes.push(count(terminals, "open terminal"));
    }
    if !panes.is_empty() {
        out += &format!("  {}\n", panes.join(" and "));
    }
    out
}

/// Each line of work, its project before it where there are several.
fn work_rows<'a>(plans: &[&'a Plan], pick: impl Fn(&Work) -> bool) -> Vec<(String, &'a Work)> {
    let rows: Vec<(String, &Work)> = plans
        .iter()
        .flat_map(|p| p.work.iter().map(|w| (scrub_text(&p.board.name()), w)))
        .filter(|(_, w)| pick(w))
        .collect();
    let wide = rows.iter().map(|(board, _)| board.chars().count()).max().unwrap_or(0);
    rows.into_iter()
        .map(|(board, w)| {
            let name = scrub_text(&w.name);
            (if plans.len() > 1 { format!("{board:<wide$}  {name}") } else { name }, w)
        })
        .collect()
}

/// Finished work by name, the first few of a long list: every commit of it
/// is merged. What stays is always listed whole.
fn names_of(rows: Vec<(String, &Work)>) -> String {
    const SHOWN: usize = 10;
    let more = rows.len().saturating_sub(SHOWN);
    let mut out = table(rows.into_iter().take(SHOWN).map(|(name, _)| (name, String::new())));
    if more > 0 {
        out += &format!("    and {more} more\n");
    }
    out
}

fn finished_work(plans: &[&Plan]) -> String {
    let mut out = String::new();
    let trees = work_rows(plans, |w| w.finished() && w.dir.is_some());
    let branches = work_rows(plans, |w| w.finished() && w.dir.is_none());
    if !trees.is_empty() {
        let branches = if trees.len() == 1 { "its branch" } else { "their branches" };
        let trees_word = count(trees.len(), "finished worktree");
        out += &format!("  {trees_word} and {branches}, already merged\n");
        out += &names_of(trees);
        out += "    files git ignores in them, like build output or a copied .env, go too\n";
    }
    if !branches.is_empty() {
        out += &format!("  {}, already merged\n", count(branches.len(), "finished branch"));
        out += &names_of(branches);
    }
    out
}

fn kept_work(plans: &[&Plan]) -> String {
    let mut out = String::new();
    let (tickets, others) = (
        work_rows(plans, |w| !w.keep.is_empty() && is_ticket(w)),
        work_rows(plans, |w| !w.keep.is_empty() && !is_ticket(w)),
    );
    if !tickets.is_empty() {
        out += &format!("  unfinished work of {}, untouched\n", count(tickets.len(), "ticket"));
        out += &table(tickets.into_iter().map(|(name, w)| (name, reasons(w))));
    }
    if !others.is_empty() {
        out +=
            &format!("  {} mesimon cannot vouch for, untouched\n", count(others.len(), "folder"));
        out += &table(others.into_iter().map(|(name, w)| (name, reasons(w))));
    }
    let folders = plans.iter().filter(|p| p.kept().any(|w| w.dir.is_some()));
    for p in folders {
        out += &format!("    in {}\n", shown(&p.board.paths.worktrees_root()));
    }
    let unproven = work_rows(plans, |w| w.keep.is_empty() && w.unproven).len();
    if unproven > 0 {
        out += &format!(
            "  merged branches of {}, whose worktrees are gone:\n",
            count(unproven, "ticket")
        );
        out += "    mesimon cannot tell any more that their repositories are the ones it used\n";
    }
    let unowned: usize = plans.iter().filter(|p| p.tickets.is_some()).map(|p| p.unowned).sum();
    if unowned > 0 {
        let what = if unowned == 1 { "branch" } else { "branches" };
        out += &format!("  {unowned} msmn/ {what} that mesimon has no record of making\n");
    }
    for record in plans.iter().filter_map(|p| p.record.as_ref()) {
        out += "  a record of worktrees that is damaged or from a newer mesimon\n";
        out += &table(std::iter::once((shown(record), String::new())));
    }
    out
}

/// What is in these boards' folders and is not mesimon's. In a `.mesimon` that
/// stays whole there is nothing to say of it.
fn strangers(plans: &[&Plan], deletes: bool) -> Vec<String> {
    plans
        .iter()
        .flat_map(|p| p.strangers.iter().map(move |s| (p, s)))
        .filter(|(p, s)| deletes || !s.starts_with(&p.board.paths.board_dir))
        .map(|(_, s)| shown(s))
        .collect()
}

fn untouched(paths: Vec<String>) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let what = if paths.len() == 1 { "one thing" } else { "things" };
    let mut out = format!("  {what} in mesimon's folders that mesimon did not make, untouched\n");
    out += &table(paths.into_iter().map(|p| (p, String::new())));
    out
}

/// A ticket's work goes by its branch; anything else in `worktrees/`, by its
/// folder.
fn is_ticket(work: &Work) -> bool {
    work.name.starts_with("msmn/")
}

fn reasons(work: &Work) -> String {
    scrub_text(&work.keep.join(", "))
}

fn remote_control(plans: &[Plan]) -> String {
    let phones: usize = plans.iter().map(|p| p.phones).sum();
    let assistants: usize = plans.iter().map(|p| p.assistants).sum();
    let mut out = String::new();
    let mut who = Vec::new();
    if phones > 0 {
        who.push(count(phones, "paired device"));
    }
    if assistants > 0 {
        who.push(count(assistants, "assistant"));
    }
    if !who.is_empty() {
        let what = if plans.len() == 1 { "this board" } else { "these boards" };
        out += &format!("  {} will lose {what}\n", who.join(" and "));
        out += "  the relay deletes its sealed copy within 7 days; to delete it now, answer no,\n";
        out += "  then on the board choose Esc > Remote Control > Turn off Remote Control\n";
    }
    if plans.iter().any(|p| p.shared) {
        out += "  a board shared with your team stays with them; this computer leaves it\n";
    }
    out
}

/// Why nothing can be done from here, whatever the answer would be.
fn refusal(plans: &[Plan]) -> Option<String> {
    let names = |pick: &dyn Fn(&Plan) -> bool| -> Vec<String> {
        plans.iter().filter(|p| pick(p)).map(|p| scrub_text(&p.board.name())).collect()
    };
    if let [name, ..] = &names(&|p| p.inside)[..] {
        return Some(format!(
            "Stopped: this terminal is inside the {name} board, and would be closed half way.\n\
             Open another terminal and run it there. Nothing changed."
        ));
    }
    let open = names(&|p| p.open == Some(true));
    (!open.is_empty()).then(|| {
        format!(
            "Stopped: {} open in another terminal. Quit it there with q, then run this again.\n\
             Nothing changed.",
            if open.len() == 1 {
                format!("{} is", open[0])
            } else {
                format!("{} are", open.join(", "))
            }
        )
    })
}

/// A board whose daemon would not say whether a terminal has it open: one
/// that does would start it again.
fn unsure(plans: &[Plan]) -> String {
    let names: Vec<String> =
        plans.iter().filter(|p| p.open.is_none()).map(|p| scrub_text(&p.board.name())).collect();
    if names.is_empty() {
        return String::new();
    }
    format!("First quit {} in every terminal that has it open.\n\n", names.join(", "))
}

/// Ask, unless `--yes`: `Some(exit status)` when the answer is not a go.
/// Deleting tickets takes the word, since nothing brings them back.
fn declined(args: &Args, question: &str, deletes: bool) -> Option<i32> {
    if args.yes {
        return None;
    }
    if !std::io::stdin().is_terminal() {
        println!("Nothing changed: run it in a terminal to answer, or add --yes.");
        return Some(1);
    }
    if deletes {
        print!("{question} The tickets cannot be brought back. Type delete to go on: ");
    } else {
        print!("{question} [y/N] ");
    }
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    if agreed(&answer, deletes) {
        return None;
    }
    println!("Nothing changed.");
    Some(0)
}

fn agreed(answer: &str, deletes: bool) -> bool {
    let answer = answer.trim().to_lowercase();
    if deletes {
        answer == "delete"
    } else {
        matches!(answer.as_str(), "y" | "yes")
    }
}

/// What happened, beside what the plan said: finished work that stayed after
/// all is named with its reason.
fn outcome(done: &[(&Plan, &Done)]) -> String {
    let mut out = String::new();
    let removed: usize = done.iter().map(|(_, d)| d.removed.len()).sum();
    if removed > 0 {
        out += &format!("Removed the finished work of {}.\n", count(removed, "ticket"));
    }
    let kept: usize = done
        .iter()
        .map(|(_, d)| d.kept.iter().filter(|w| is_ticket(w) && !w.keep.is_empty()).count())
        .sum();
    if kept > 0 {
        out += &format!("Kept the unfinished work of {}. ", count(kept, "ticket"));
        out += "Merge it or delete it, then run this again to remove it.\n";
    }
    let after_all: Vec<(String, String)> = done
        .iter()
        .flat_map(|(p, d)| {
            d.kept
                .iter()
                .filter(|k| p.finished().any(|w| w.name == k.name))
                .map(|k| (scrub_text(&k.name), reasons(k)))
        })
        .collect();
    if !after_all.is_empty() {
        out += "Kept after all:\n";
        out += &table(after_all.into_iter());
    }
    // Several projects can say the same of a file they share.
    let notes: std::collections::BTreeSet<_> = done.iter().flat_map(|(_, d)| &d.notes).collect();
    for note in notes {
        out += &format!("{}\n", scrub_text(note));
    }
    out
}

/// The one line that removes this binary, by how it was installed.
fn remove_program() -> String {
    if mesimon_tui::by_homebrew() {
        return "brew uninstall mesimon".into();
    }
    let Ok(exe) = mesimon_core::exe::current_exe() else {
        return "rm \"$(command -v mesimon)\"".into();
    };
    if exe.parent().is_some_and(|d| d.ends_with(".cargo/bin")) {
        return "cargo uninstall mesimon".into();
    }
    let tmux = exe.with_file_name(mesimon_backend_tmux::BUNDLED_TMUX);
    let mut out = format!("rm {}", quoted(&exe));
    if tmux.is_file() {
        out += &format!(" {}", quoted(&tmux));
    }
    out
}

/// `~/…` under the home folder, for reading.
fn shown(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_absolute());
    // `/var` and `/private/var` are one folder on macOS.
    let real = home.as_ref().and_then(|h| h.canonicalize().ok());
    let under = [home, real].into_iter().flatten().find_map(|h| {
        path.strip_prefix(&h).ok().filter(|r| !r.as_os_str().is_empty()).map(Path::to_path_buf)
    });
    scrub_text(&under.map_or_else(|| path.display().to_string(), |r| format!("~/{}", r.display())))
}

/// A path to paste into a shell.
fn quoted(path: &Path) -> String {
    let short = shown(path);
    let plain = |s: &str| {
        s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '+'))
    };
    if plain(short.strip_prefix('~').unwrap_or(&short)) {
        return short;
    }
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_the_documented_flags_are_a_go() {
        assert_eq!(parse(Verb::Clean, &[]), Some(Args::default()));
        let p = parse(Verb::Uninstall, &a(&["--all", "--dry-run"])).unwrap();
        assert!(p.all && p.dry_run && !p.yes && !p.delete_tickets);
        for bad in [&["--al"][..], &["--repo"], &["--repo", "--yes"], &["now"], &["--dryrun"]] {
            assert_eq!(parse(Verb::Uninstall, &a(bad)), None, "{bad:?}");
        }
        assert_eq!(parse(Verb::Clean, &a(&["--all"])), None, "clean is one project's");
        assert_eq!(parse(Verb::Uninstall, &a(&["--all", "--repo", "/r"])), None);
    }

    #[test]
    fn silence_is_no_and_deleting_tickets_takes_the_word() {
        for no in ["", "\n", "n\n", "delete\n", "yep\n"] {
            assert!(!agreed(no, false), "{no:?}");
        }
        assert!(agreed("y\n", false) && agreed("YES\n", false));
        for no in ["", "y\n", "yes\n", "del\n"] {
            assert!(!agreed(no, true), "{no:?}");
        }
        assert!(agreed("delete\n", true));
    }

    #[test]
    fn a_path_to_paste_is_quoted_only_where_it_must_be() {
        assert_eq!(quoted(Path::new("/opt/bin/mesimon")), "/opt/bin/mesimon");
        assert_eq!(quoted(Path::new("/opt/my bin/it's")), "'/opt/my bin/it'\\''s'");
    }
}
