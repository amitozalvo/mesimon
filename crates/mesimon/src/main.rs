//! mesimon — me-si-MON. The task instrument.

mod approve;
mod clean;
mod doctor;
mod exec;
mod gate;
mod hook;
mod join;
mod link;
mod mcp;
mod mesophon;
mod mod_bridge;
mod state;
mod ticket;

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;
use mesimon_daemon::control::{StopAgents, StopOutcome};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        // First: the hot path. Runs inside the user's agent turn (≤5 ms p99,
        // docs/14 §1.7) and must touch nothing else in the binary.
        Some("hook") => hook::run(&args[1..]),
        // Also inside the turn, and also before anything else is touched:
        // `gate` decides a PreToolUse, `mcp` is the board's tool server. Both
        // are spawned by Claude Code, never by a person.
        Some("gate") => gate::run(&args[1..]),
        Some("approve") => approve::run(&args[1..]),
        Some("mcp") => mcp::run(&args[1..]),
        // The mod's bridge (T-574): spawned by the mod mesimon laid, inside
        // the session, to carry the daemon's commands to it.
        Some("mod-bridge") => mod_bridge::run(&args[1..]),
        // Separate opt-in context handler: the observer remains silent and
        // the write gate remains deny-only. Codex records hook trust. Pressing w on
        // the board trusts all the hooks Codex lists.
        Some("agent-brief") => {
            // agy's hook is written per launch, and only with the brief on
            // (T-1232): the word on argv is the switch and the shape.
            if arg_value(&args, "--provider").as_deref()
                == Some(mesimon_daemon::agents::agy::BRIEF_PROVIDER)
            {
                println!(
                    "{}",
                    mesimon_daemon::agents::agy::brief_answer(args.iter().any(|a| a == "--helper"))
                );
            } else if let Some(brief) = mesimon_daemon::agents::codex::brief_from_env() {
                println!(
                    "{}",
                    serde_json::json!({"hookSpecificOutput": {
                        "hookEventName": "SessionStart",
                        "additionalContext": brief,
                    }})
                );
            }
            Ok(())
        }
        // The pane launcher: applies the captured environment and execs.
        Some("exec") => exec::run(&args[1..]),
        Some("agent-runtime") => {
            let path = arg_value(&args, "--config")
                .ok_or_else(|| anyhow::anyhow!("agent-runtime needs --config"))?;
            let code = mesimon_daemon::agents::codex::runtime::run(std::path::Path::new(&path))?;
            std::process::exit(code)
        }
        Some("daemon") => run_daemon_command(parse_daemon_args(&args[1..])),
        Some("stop") => run_daemon_command(parse_daemon_args(&args)),
        // A board at an explicit root: a joined team board lives under the
        // state dir, not in a checkout (T-215).
        Some("open") => {
            let root = args
                .get(1)
                .map(PathBuf::from)
                .ok_or_else(|| anyhow::anyhow!("open needs a directory"))?;
            mesimon_tui::run(&root)
        }
        Some("doctor") => doctor::run(&args[1..]),
        // Taking mesimon off one project, or off this computer (T-2133).
        Some("clean") => std::process::exit(clean::run(clean::Verb::Clean, &args[1..])),
        Some("uninstall") => std::process::exit(clean::run(clean::Verb::Uninstall, &args[1..])),
        // An `install.sh` from before T-903 asks for the intro here; it is the
        // first board's now, so this exits 1 and that installer prints its
        // picture. Kept for that script and unlisted in `--help`.
        Some("welcome") => std::process::exit(mesimon_tui::welcome_command()),
        Some("update") => {
            let Some(check_only) = parse_update_args(&args[1..]) else {
                eprintln!("usage: mesimon update [--check]");
                std::process::exit(2);
            };
            std::process::exit(mesimon_tui::update_command(check_only))
        }
        // The release channel (T-946): said, or chosen and saved through the
        // board's own preference writer — `install.sh --channel` calls this.
        Some("channel") => {
            let pick = match &args[1..] {
                [] => None,
                [word] => match mesimon_core::channel::Channel::from_word(word) {
                    Some(c) => Some(c),
                    None => {
                        eprintln!("usage: mesimon channel [stable|unstable]");
                        std::process::exit(2);
                    }
                },
                _ => {
                    eprintln!("usage: mesimon channel [stable|unstable]");
                    std::process::exit(2);
                }
            };
            std::process::exit(mesimon_tui::channel_command(pick))
        }
        Some("mesophon") => mesophon::run(&args[1..]),
        // Redeem an invite code from the shell (T-335): the current
        // directory's daemon joins, and the joined board's root is printed.
        Some("join") if mesimon_core::team::enabled() => join::run(&args[1..]),
        // "Link my computer" (T-1612): another of the person's computers
        // into this board's seat, from either end.
        Some("link") if mesimon_core::team::enabled() => link::run(&args[1..]),
        Some("state") => state::run(&args[1..]),
        // File a ticket from the shell (T-693): a script's road onto a board.
        Some("ticket") => ticket::run(&args[1..]),
        Some("--version" | "-V") => {
            println!("mesimon {}", version_line());
            Ok(())
        }
        Some("--help" | "-h") => {
            print_help();
            Ok(())
        }
        Some(other) => {
            eprintln!("unknown command: {other}\n");
            print_help();
            std::process::exit(2);
        }
        None => {
            let cwd = std::env::current_dir()?;
            mesimon_tui::run(&cwd)
        }
    }
}

/// What `mesimon daemon`'s arguments ask for.
#[derive(Debug, PartialEq, Eq)]
enum DaemonArgs {
    /// Run the daemon, for this repository or the current directory's.
    Run(Option<PathBuf>),
    Stop {
        repo: Option<PathBuf>,
        park_agents: bool,
    },
    Help,
    StopHelp,
    Unknown,
}

const DAEMON_USAGE: &str = "usage: mesimon daemon [--repo <path>]";
const DAEMON_STOP_USAGE: &str = "usage: mesimon stop [--repo <path>] [--park-agents]\nusage: mesimon daemon stop [--repo <path>] [--park-agents]";

/// Accept only the documented forms. `daemon --help` used to start a daemon
/// in the foreground for the current directory (T-1201).
fn parse_daemon_args(args: &[String]) -> DaemonArgs {
    match args {
        [verb, flags @ ..] if verb == "stop" => parse_stop_args(flags),
        [] => DaemonArgs::Run(None),
        [flag, repo] if flag == "--repo" && !repo.starts_with('-') => {
            DaemonArgs::Run(Some(PathBuf::from(repo)))
        }
        [flag] if flag == "--help" || flag == "-h" => DaemonArgs::Help,
        _ => DaemonArgs::Unknown,
    }
}

fn parse_stop_args(mut args: &[String]) -> DaemonArgs {
    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
        return DaemonArgs::StopHelp;
    }
    let mut repo = None;
    let mut park_agents = false;
    while !args.is_empty() {
        args = match args {
            [flag, rest @ ..] if flag == "--park-agents" && !park_agents => {
                park_agents = true;
                rest
            }
            [flag, path, rest @ ..]
                if flag == "--repo" && repo.is_none() && !path.starts_with('-') =>
            {
                repo = Some(PathBuf::from(path));
                rest
            }
            _ => return DaemonArgs::Unknown,
        };
    }
    DaemonArgs::Stop { repo, park_agents }
}

fn run_daemon_command(args: DaemonArgs) -> Result<()> {
    let repo_or_current_dir = |repo: Option<PathBuf>| repo.map_or_else(std::env::current_dir, Ok);
    match args {
        DaemonArgs::Run(repo) => {
            let repo = repo_or_current_dir(repo)?;
            mesimon_daemon::install_sigterm_handler();
            // The board's release check, for a restart a paired device asks
            // to install a release first (T-1994).
            mesimon_daemon::hostupdate::set_releases(mesimon_daemon::hostupdate::Releases {
                offer: mesimon_tui::host_offer,
                install: mesimon_tui::host_install,
            });
            mesimon_daemon::run_foreground(&repo)
        }
        DaemonArgs::Stop { repo, park_agents } => {
            stop_board(&repo_or_current_dir(repo)?, park_agents)
        }
        DaemonArgs::Help => {
            print_help();
            Ok(())
        }
        DaemonArgs::StopHelp => {
            println!(
                "{DAEMON_STOP_USAGE}\nStop the board's background service (default: current directory).\n\
                 In a terminal, Mesimon asks whether to park idle agents. Enter keeps agents running.\n\
                 Use --park-agents to park idle agents without prompting, including in scripts.\n\
                 Working agents keep running."
            );
            Ok(())
        }
        DaemonArgs::Unknown => {
            eprintln!("{DAEMON_USAGE}\n{DAEMON_STOP_USAGE}");
            std::process::exit(2);
        }
    }
}

fn stop_board(repo: &Path, park_agents: bool) -> Result<()> {
    let mut confirm = |running, working| {
        let noun = if running == 1 { "agent" } else { "agents" };
        println!("This board has {running} running {noun} ({working} working).");
        print!("Park idle agents before stopping the background service? [y/N] ");
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        Ok(matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
    };
    let agents = if park_agents {
        StopAgents::Park
    } else if io::stdin().is_terminal() && io::stdout().is_terminal() {
        StopAgents::Ask(&mut confirm)
    } else {
        StopAgents::Keep
    };
    let path = mesimon_core::text::scrub_text(&repo.to_string_lossy());
    match mesimon_daemon::control::stop(repo, agents)? {
        StopOutcome::AlreadyStopped => {
            println!("No daemon running for {path}");
            if park_agents {
                println!("Open the board before using --park-agents.");
            }
        }
        StopOutcome::Stopped => println!("Stopped daemon for {path}"),
        StopOutcome::Parked { parked, running, pending } => {
            let noun = if parked == 1 { "agent" } else { "agents" };
            println!("Parked {parked} {noun}. {running} still running.");
            if pending > 0 {
                println!("Mesimon saved {pending} more sessions whose exit was still unconfirmed.");
            }
            println!("Stopped daemon for {path}");
        }
    }
    Ok(())
}

/// `mesimon update`'s one flag: `Some(check_only)`, or `None` for anything
/// else — an unknown flag must not be read as "go ahead and install".
fn parse_update_args(args: &[String]) -> Option<bool> {
    match args {
        [] => Some(false),
        [flag] if flag == "--check" => Some(true),
        _ => None,
    }
}

fn arg_value(args: &[String], key: &str) -> Option<String> {
    args.iter().position(|a| a == key).and_then(|i| args.get(i + 1).cloned())
}

/// `<version> (<git sha>, <build date>)` — the string a bug report should carry
/// (16 §8.1).
pub fn version_line() -> String {
    format!(
        "{} ({}, {})",
        env!("CARGO_PKG_VERSION"),
        env!("MESIMON_GIT_SHA"),
        env!("MESIMON_BUILD_DATE"),
    )
}

fn print_help() {
    println!("{}", help_text());
}

fn help_text() -> &'static str {
    "mesimon (me-si-MON) — a terminal kanban that orchestrates coding-agent sessions\n\n\
         usage:\n  mesimon              open the board for the current directory\n  \
         mesimon doctor [section]       diagnose the environment; prints fixes, applies none\n  \
         mesimon doctor --mcp           print everything mesimon adds to a session's model input\n  \
         mesimon daemon [--repo <path>] run the daemon in the foreground; ^C stops it\n  \
         mesimon stop [--repo <path>] [--park-agents] stop the board's background service; asks before parking idle agents\n  \
         mesimon daemon stop [--repo <path>] [--park-agents] same as mesimon stop\n  \
         mesimon open <dir>             open the board at a directory (a joined team board)\n  \
         mesimon update [--check]       install the newest release; --check only asks\n  \
         mesimon clean [--repo <path>]  take mesimon off one project; asks first, keeps unfinished work\n  \
         mesimon uninstall --all        take mesimon off this computer; asks first, keeps unfinished work\n  \
         mesimon channel [stable|unstable]  the release channel updates follow; a word sets it\n  \
         mesimon ticket create ...      file a ticket on a board from a script; prints its key\n  \
         mesimon join <code>            redeem a team invite code; prints the board's directory\n  \
         mesimon link [LINK-…]          link another of your computers to this board's seat\n  \
         mesimon mesophon setup         check the relay and open its browser app\n  \
         mesimon state explain [session]   explain observed state and movement\n  \
         mesimon state replay <files...>  replay offline state scenarios\n  \
         mesimon state compatibility [claude|codex|agy] <version>  show measured coverage\n  \
         mesimon --version\n\n\
         spawned by Claude Code inside a mesimon session, never run by hand:\n  \
         mesimon hook   observer; reports one event, writes no stdout, exits 0\n  \
         mesimon gate   PreToolUse decider; refuses writes into paths mesimon owns\n  \
         mesimon mcp    the board's scoped MCP server; doctor --mcp shows current tools\n  \
         mesimon exec   pane launcher; applies the captured shell environment, then execs"
}

#[cfg(test)]
mod tests {
    use super::{help_text, parse_daemon_args, parse_update_args, DaemonArgs};

    #[test]
    fn daemon_runs_on_nothing_or_a_repo_and_on_no_other_word() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_daemon_args(&a(&[])), DaemonArgs::Run(None));
        assert_eq!(
            parse_daemon_args(&a(&["--repo", "/r"])),
            DaemonArgs::Run(Some(std::path::PathBuf::from("/r")))
        );
        assert_eq!(parse_daemon_args(&a(&["--help"])), DaemonArgs::Help);
        assert_eq!(parse_daemon_args(&a(&["-h"])), DaemonArgs::Help);
        assert_eq!(parse_daemon_args(&a(&["--repo"])), DaemonArgs::Unknown, "a flag with no path");
        assert_eq!(parse_daemon_args(&a(&["--rep", "/r"])), DaemonArgs::Unknown);
        assert_eq!(parse_daemon_args(&a(&["--repo", "/r", "--help"])), DaemonArgs::Unknown);
        assert_eq!(parse_daemon_args(&a(&["--repo", "--help"])), DaemonArgs::Unknown);
        assert_eq!(parse_daemon_args(&a(&["restart"])), DaemonArgs::Unknown);
    }

    #[test]
    fn daemon_stop_takes_the_same_repo_flag_and_has_its_own_help() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse_daemon_args(&a(&["stop"])),
            DaemonArgs::Stop { repo: None, park_agents: false }
        );
        assert_eq!(
            parse_daemon_args(&a(&["stop", "--repo", "/r"])),
            DaemonArgs::Stop { repo: Some("/r".into()), park_agents: false }
        );
        assert_eq!(parse_daemon_args(&a(&["stop", "--help"])), DaemonArgs::StopHelp);
        assert_eq!(parse_daemon_args(&a(&["stop", "-h"])), DaemonArgs::StopHelp);
        for args in [
            &["stop", "--park-agents", "--repo", "/r"][..],
            &["stop", "--repo", "/r", "--park-agents"],
        ] {
            assert_eq!(
                parse_daemon_args(&a(args)),
                DaemonArgs::Stop { repo: Some("/r".into()), park_agents: true }
            );
        }
        for args in [
            &["stop", "now"][..],
            &["stop", "--repo"],
            &["stop", "--repo", "--help"],
            &["stop", "--repo", "/r", "extra"],
            &["stop", "--park-agents", "--park-agents"],
        ] {
            assert_eq!(parse_daemon_args(&a(args)), DaemonArgs::Unknown);
        }
        assert!(help_text().contains("mesimon daemon stop [--repo <path>]"));
    }

    #[test]
    fn update_takes_one_flag_and_refuses_the_rest() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_update_args(&a(&[])), Some(false));
        assert_eq!(parse_update_args(&a(&["--check"])), Some(true));
        assert_eq!(parse_update_args(&a(&["--chek"])), None, "a typo is not an install");
        assert_eq!(parse_update_args(&a(&["--check", "--check"])), None);
        assert_eq!(parse_update_args(&a(&["now"])), None);
        assert!(help_text().contains("mesimon update [--check]"));
    }

    #[test]
    fn help_points_to_the_canonical_mcp_disclosure() {
        let help = help_text();
        assert!(help.contains("mesimon doctor --mcp"));
        assert!(help.contains("doctor --mcp shows current tools"));
        for tool in mesimon_core::mcp::tools() {
            let name = tool["name"].as_str().expect("every tool has a name");
            assert!(!help.contains(name), "help duplicated the registered tool {name}");
        }
    }
}
