//! Focus handover (docs/19 §2): fully restore the terminal, exec the tmux attach
//! as a child, wait, drain stale query replies from stdin (spike T-4), resume.

use std::io::Read;
use std::process::Command;

use anyhow::{bail, Context, Result};

/// Run outside raw mode / alt screen — the caller restores the terminal first
/// and re-initializes after. Returns when the user detaches (`conf::BACK_BINDINGS`).
/// `cwd` is for the `!` shell-in-worktree handover (M4b); attach argvs pass None,
/// and so does the note editor's `^g` (`external.rs`), which rides the same
/// road and wants the exit status judged.
///
/// Returns as soon as the child exits — the caller must re-enter the alt
/// screen immediately (the primary screen shows stale shell output) and then
/// call `drain_stdin`.
pub fn run(argv: &[String], cwd: Option<&std::path::Path>) -> Result<()> {
    run_attached(argv, cwd, |_| {})
}

pub fn run_attached(
    argv: &[String],
    cwd: Option<&std::path::Path>,
    attached: impl FnOnce(u32),
) -> Result<()> {
    let Some((prog, rest)) = argv.split_first() else {
        bail!("empty attach argv");
    };
    let mut cmd = Command::new(prog);
    cmd.args(rest);
    let shell = cwd.is_some();
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    // system(3) semantics: raw mode is off, so ISIG is live again, and until
    // the child takes the terminal (tmux client / zsh job control) a Ctrl+C
    // lands on OUR process group too — default SIGINT then kills the TUI
    // silently while the interactive child survives, stranding the user
    // inside it (dogfood 2026-08-30: `!` shell appeared to "crash mesimon").
    // Ignore INT/QUIT for exactly the wait, restore after. drain_stdin stays
    // the caller's, after the alt screen is back up.
    let (old_int, old_quit) = unsafe {
        (libc::signal(libc::SIGINT, libc::SIG_IGN), libc::signal(libc::SIGQUIT, libc::SIG_IGN))
    };
    let status = cmd
        .spawn()
        .and_then(|mut child| {
            if !shell {
                attached(child.id())
            }
            child.wait()
        })
        .context("attach child");
    unsafe {
        libc::signal(libc::SIGINT, old_int);
        libc::signal(libc::SIGQUIT, old_quit);
    }
    let status = status?;
    // An interactive shell exits with its LAST command's status — meaningless
    // here, never an attach failure. Only the attach path reports non-zero.
    if !shell && !status.success() {
        bail!("exited with {status}");
    }
    Ok(())
}

/// A daemon's attach argv (`tmux -S … attach …`) with the client's terminal
/// features (`tmux -T`, a client flag, so right after the binary) for what
/// the board knows of its own terminal and tmux cannot learn by asking it
/// (T-1095, `title::Terminal::client_features`). The daemon builds the argv
/// and never sees this terminal; the board that execs it does.
pub fn with_client_features(mut argv: Vec<String>, features: Option<&str>) -> Vec<String> {
    if let Some(f) = features.filter(|_| !argv.is_empty()) {
        argv.splice(1..1, ["-T".to_string(), f.to_string()]);
    }
    argv
}

/// A daemon's attach argv, naming F12 in the session's bar as this board's
/// keyboard has it (T-2162). The option is set on the session just before
/// the attach, in the same tmux call, so the first frame already says it.
pub fn with_back_key(mut argv: Vec<String>, key: &str) -> Vec<String> {
    let Some(at) = argv.iter().position(|a| a == "attach") else { return argv };
    let Some(session) = argv.get(at + 2).cloned() else { return argv };
    let option = mesimon_backend_tmux::conf::BACK_KEY_OPTION;
    let set = ["set-option", "-t", &session, option, key, ";"].map(String::from);
    argv.splice(at..at, set);
    argv
}

/// F12's name on the person's own keyboard. A Mac's top row needs fn unless
/// its owner turned that round, and over SSH the keyboard may be any.
pub fn back_key(ssh: bool, mac: bool) -> &'static str {
    match (ssh, mac) {
        (true, _) => "F12 (Mac fn+F12)",
        (false, true) => "fn+F12",
        (false, false) => "F12",
    }
}

/// Spike T-4: tmux queries DA1/DA2/OSC 10/11 at attach; on a fast detach the
/// terminal's replies can land in our stdin. Drain before the event loop
/// reads keys. Called AFTER the alt screen is back up: the 50 ms settle would
/// otherwise flash the primary screen's stale output at the user.
pub fn drain_stdin() {
    unsafe {
        let fd = 0;
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags < 0 {
            return;
        }
        libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        let mut buf = [0u8; 4096];
        // A short settle so late replies arrive before we drain.
        std::thread::sleep(std::time::Duration::from_millis(50));
        while let Ok(n) = std::io::stdin().read(&mut buf) {
            if n == 0 {
                break;
            }
        }
        libc::fcntl(fd, libc::F_SETFL, flags);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_features_ride_right_after_the_binary() {
        let argv: Vec<String> =
            ["tmux", "-S", "/s", "attach", "-t", "a"].map(String::from).to_vec();
        assert_eq!(with_client_features(argv.clone(), None), argv);
        assert_eq!(
            with_client_features(argv, Some("hyperlinks")),
            ["tmux", "-T", "hyperlinks", "-S", "/s", "attach", "-t", "a"].map(String::from)
        );
        assert!(with_client_features(Vec::new(), Some("hyperlinks")).is_empty());
    }

    #[test]
    fn the_back_key_is_named_on_the_session_before_the_attach() {
        let argv: Vec<String> = ["tmux", "-S", "/s", "attach", "-t", "a"].map(String::from).into();
        assert_eq!(
            with_back_key(argv, "F12").join(" "),
            "tmux -S /s set-option -t a @mesimon_back_key F12 ; attach -t a"
        );
        assert!(with_back_key(Vec::new(), "F12").is_empty());
        assert_eq!(back_key(false, true), "fn+F12");
        assert_eq!(back_key(false, false), "F12");
        assert_eq!(back_key(true, true), back_key(true, false), "SSH hides the keyboard");
    }
}
