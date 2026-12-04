//! `mesimon link` (T-1612): "Link my computer" from the shell, the way the
//! Sharing dialog does it. Two halves, one per computer:
//!
//! - On a computer already in the board's seat, `mesimon link` mints a
//!   `LINK-` code, prints it, waits for the other computer to claim it, and
//!   asks the person to confirm once both screens show the same six
//!   characters.
//! - On the new computer, inside a clone of the board's repository,
//!   `mesimon link LINK-…` claims the code and prints those six characters.
//!
//! The daemon for the current directory does the work; nothing here touches
//! the relay or a key.
use anyhow::{bail, Context, Result};
use mesimon_core::command::{Command, Response};
use mesimon_core::team::TeamInfo;
use mesimon_tui::client::{Client, Transport};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

const ANSWER: Duration = Duration::from_secs(20);
/// A link code's whole life (`LINK_TTL_SECS`) and a little.
const CEREMONY: Duration = Duration::from_secs(660);
const USAGE: &str = "usage: mesimon link                      on a computer already in the board's seat\n       mesimon link LINK-… [--allow-empty-repo]   on the new computer, in a clone of the board's repository";

pub fn run(args: &[String]) -> Result<()> {
    let mut code = None;
    let mut allow_empty_repo = false;
    for arg in args {
        match arg.as_str() {
            "--allow-empty-repo" => allow_empty_repo = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            a if !a.starts_with('-') && code.is_none() => code = Some(a.to_owned()),
            _ => bail!("{USAGE}"),
        }
    }
    let cwd = std::env::current_dir()?;
    let mut client = Client::connect(&cwd).context("connect to the daemon")?;
    if !team(&mut client)?.device.as_ref().is_some_and(|d| d.registered) {
        bail!("sign in first: open mesimon, Esc › Sharing");
    }
    match code {
        Some(code) => claim(&mut client, code, allow_empty_repo),
        None if allow_empty_repo => bail!("{USAGE}"),
        None => grant(&mut client),
    }
}

fn team(client: &mut Client) -> Result<TeamInfo> {
    match client.request(Command::Snapshot)? {
        Response::Board { team, .. } => Ok(team),
        other => bail!("unexpected answer to a snapshot: {other:?}"),
    }
}

fn ask(client: &mut Client, command: Command) -> Result<()> {
    match client.request(command)? {
        Response::Ok => Ok(()),
        Response::Err { message } => bail!("{message}"),
        other => bail!("unexpected answer: {other:?}"),
    }
}

/// The team's error when it is about linking or the seat.
fn link_error(team: &TeamInfo) -> Option<&str> {
    team.error.as_deref().filter(|e| e.contains("link") || e.contains("seat"))
}

/// Poll the snapshot until `done` answers, or a `linking` failure, or time.
fn wait<T>(
    client: &mut Client,
    within: Duration,
    what: &str,
    mut done: impl FnMut(&TeamInfo) -> Option<T>,
) -> Result<T> {
    let start = Instant::now();
    loop {
        let team = team(client)?;
        if let Some(found) = done(&team) {
            return Ok(found);
        }
        if let Some(e) = link_error(&team) {
            bail!("{e}");
        }
        if start.elapsed() > within {
            bail!("{what} did not happen in {}s", within.as_secs());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn grant(client: &mut Client) -> Result<()> {
    ask(client, Command::TeamMintLink)?;
    let code = wait(client, ANSWER, "the relay registering the code", |t| {
        t.board.as_ref().and_then(|b| b.link_code.clone())
    })?;
    println!("On your other computer, inside a clone of this repository, run:");
    println!("  mesimon link {code}");
    println!("Waiting for it (the code works for ten minutes)…");
    let pending = wait(client, CEREMONY, "the other computer's claim", |t| {
        t.board.as_ref().and_then(|b| b.pending_links.first().cloned())
    })?;
    println!();
    println!("{} wants to join this board's seat.", pending.display_name);
    println!("Its code: {}", pending.sas);
    print!("Confirm only if your other computer shows the same code. Confirm? [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    if !matches!(line.trim(), "y" | "Y" | "yes") {
        println!("Not linked. The code stops working in ten minutes.");
        return Ok(());
    }
    ask(client, Command::TeamConfirmLink { device: pending.device.clone() })?;
    wait(client, ANSWER, "the confirmation", |t| {
        let board = t.board.as_ref()?;
        let admitted = board.pending_links.iter().all(|p| p.device != pending.device)
            && t.busy.as_deref() != Some("linking");
        admitted.then_some(())
    })?;
    if let Some(e) = link_error(&team(client)?) {
        bail!("{e}");
    }
    println!("Linked. {} is now one of this board's computers.", pending.display_name);
    Ok(())
}

fn claim(client: &mut Client, code: String, allow_empty_repo: bool) -> Result<()> {
    ask(client, Command::TeamClaimLink { code, allow_empty_repo })?;
    let sas = wait(client, ANSWER, "the relay answering the claim", |t| {
        t.board.as_ref().and_then(|b| b.link_sas.clone())
    })?;
    println!("This computer's code: {sas}");
    println!("Confirm on your other computer only if it shows the same code.");
    wait(client, CEREMONY, "the other computer's confirmation", |t| {
        let board = t.board.as_ref()?;
        (board.link_sas.is_none() && board.role == "owner").then_some(())
    })?;
    println!("Linked. This board opens here as it syncs.");
    Ok(())
}
