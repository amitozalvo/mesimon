//! `mesimon doctor` — diagnoses and prints copy-pasteable fixes. It has no
//! `--fix` (D8): mesimon never mutates your config, so every remedy here is a
//! line for you to run, never one we run for you.
//!
//! Shape is 16 §8's, and the constraints are deliberate:
//!   * Records are vim.health's `ok` / `note` / `WARN` / `FAIL`.
//!   * Output is ASCII-only. `⚠` is East-Asian *Ambiguous* — width 1 in some
//!     terminals, 2 in others — and this is the command you run WHEN YOUR
//!     TERMINAL IS MISBEHAVING, pasted into issues where the font is unknown.
//!     A report that misaligns in exactly the environments it exists to
//!     diagnose is self-refuting.
//!   * Every section rule is exactly 78 columns (`section_rule`, asserted by
//!     a unit test, because a mockup nobody checks drifts).
//!   * Paths are redacted by default: `$HOME` becomes `~`. The default view is
//!     what people screenshot, so redaction that only applies to a flag is not
//!     redaction.
//!
//! Exit codes (16 §8.2): 0 clean or warnings only, 1 any FAIL, 2 doctor itself
//! failed.

use std::path::Path;
use std::process::Command;

use anyhow::Result;
use mesimon_core::board::AgentProvider;
use mesimon_core::text::plural;
use mesimon_core::usage::{Problem, Usage};

#[derive(PartialEq, Clone, Copy)]
enum Level {
    Ok,
    Note,
    Warn,
    Fail,
}

impl Level {
    fn marker(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::Note => "note",
            Level::Warn => "WARN",
            Level::Fail => "FAIL",
        }
    }
}

struct Record {
    level: Level,
    label: String,
    value: String,
    advice: Option<String>,
}

fn rec(level: Level, label: &str, value: impl Into<String>) -> Record {
    Record { level, label: label.into(), value: value.into(), advice: None }
}

impl Record {
    fn line(&self) -> String {
        let value = mesimon_core::text::scrub_text(&self.value.replace('\n', " "));
        format!("  {:<6}{:<16} {value}\n", self.level.marker(), self.label)
    }

    fn advice(mut self, a: impl Into<String>) -> Self {
        self.advice = Some(a.into());
        self
    }
}

struct Section {
    name: &'static str,
    records: Vec<Record>,
}

/// `-- name ` + dashes + ` ` + a 14-column right-aligned summary = 78 columns
/// exactly. The arithmetic is the test's business, not a comment's.
fn section_rule(name: &str, records: &[Record]) -> String {
    let fails = records.iter().filter(|r| r.level == Level::Fail).count();
    let warns = records.iter().filter(|r| r.level == Level::Warn).count();
    let summary = match (fails, warns) {
        (0, 0) => String::new(),
        (0, w) => format!("{w} warn"),
        (f, 0) => format!("{f} fail"),
        (f, w) => format!("{f} fail {w} warn"),
    };
    let dashes = 59usize.saturating_sub(name.len());
    format!("-- {} {} {:>14}", name, "-".repeat(dashes), summary)
}

fn render(sections: &[Section], verbose: bool) -> String {
    let mut out = String::new();
    let head = format!("mesimon doctor{:>width$}", crate::version_line(), width = 64);
    out.push_str(&head);
    out.push('\n');
    out.push_str(&format!("{:>78}\n\n", "redacted by default"));
    for s in sections {
        out.push_str(&section_rule(s.name, &s.records));
        out.push('\n');
        for r in &s.records {
            if r.level == Level::Note && !verbose {
                continue;
            }
            out.push_str(&r.line());
            if let Some(a) = &r.advice {
                for (i, line) in wrap(a, 58).into_iter().enumerate() {
                    let tag = if i == 0 { "ADVICE" } else { "      " };
                    let row = format!("        {tag}  {line}");
                    // A blank paragraph break is blank: sixteen spaces of
                    // indent on an empty line is trailing whitespace in
                    // whatever the user pipes this into.
                    out.push_str(row.trim_end());
                    out.push('\n');
                }
            }
        }
        out.push('\n');
    }
    let fails: usize = sections.iter().map(|s| count(s, Level::Fail)).sum();
    let warns: usize = sections.iter().map(|s| count(s, Level::Warn)).sum();
    out.push_str(&format!("{}, {}", plural(fails, "failure"), plural(warns, "warning")));
    if fails + warns == 0 {
        out.push_str(".\n");
    } else {
        out.push_str(":\n");
        for level in [Level::Fail, Level::Warn] {
            for r in sections.iter().flat_map(|s| &s.records).filter(|r| r.level == level) {
                out.push_str(&r.line());
            }
        }
        out.push_str("  advice for each is in its section above\n");
    }
    if !verbose {
        out.push_str("  mesimon doctor <section>   re-run one section\n");
        out.push_str("  mesimon doctor --verbose   every note, unredacted paths\n");
    }
    out
}

fn count(s: &Section, l: Level) -> usize {
    s.records.iter().filter(|r| r.level == l).count()
}

/// Wrap advice to `width`, one PARAGRAPH at a time.
///
/// The paragraph split is load-bearing, not cosmetic: doctor's promise is
/// copy-pasteable fixes, and a fix that is meant to be pasted verbatim — a
/// command, or T-217's CLAUDE.md snippet — stops being one the moment its
/// newlines are reflowed into prose. A line already inside the measure is
/// therefore passed through untouched; only prose that overruns is wrapped.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.split('\n') {
        if para.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        if para.chars().count() <= width {
            lines.push(para.to_string());
            continue;
        }
        let mut cur = String::new();
        for word in para.split_whitespace() {
            if !cur.is_empty() && cur.len() + 1 + word.len() > width {
                lines.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    lines
}

/// Redaction for a line the user will PASTE INTO A SHELL: `$HOME`, not `~`.
/// A tilde inside double quotes does not expand, so `~` in a fix line hands
/// out a command that silently does the wrong thing.
fn redact_cmd(p: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && p.starts_with(&h) => p.replacen(&h, "$HOME", 1),
        _ => p.to_string(),
    }
}

/// `$HOME` → `~`. The default view is what gets screenshotted into issues.
fn redact(p: &str, verbose: bool) -> String {
    if verbose {
        return p.to_string();
    }
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && p.starts_with(&h) => p.replacen(&h, "~", 1),
        _ => p.to_string(),
    }
}

fn tool_version(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().next().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned)
}

fn which(bin: &str) -> Option<String> {
    mesimon_daemon::agents::executable_on_path(bin, &std::env::var("PATH").unwrap_or_default())
}

fn environment(repo: &std::path::Path, verbose: bool) -> Section {
    let mut records = Vec::new();
    let os = tool_version("uname", &["-sr"]).unwrap_or_else(|| "unknown".into());
    let arch = tool_version("uname", &["-m"]).unwrap_or_else(|| "unknown".into());
    let wsl = if is_wsl() { ", WSL" } else { "" };
    records.push(rec(Level::Ok, "os", format!("{os} ({arch}{wsl})")));

    let shell = std::env::var("SHELL").unwrap_or_default();
    records.push(if shell.is_empty() {
        // server.rs falls back to /bin/zsh for bash-kind panes.
        rec(Level::Warn, "shell", "SHELL unset")
            .advice("mesimon falls back to /bin/zsh for shell panes. Set SHELL in your login environment if that is not what you want.")
    } else {
        rec(Level::Ok, "shell", redact(&shell, verbose))
    });

    let term = std::env::var("TERM").unwrap_or_default();
    records.push(if term.is_empty() {
        rec(Level::Warn, "TERM", "unset")
            .advice("mesimon forces TERM=xterm-256color on child panes, so agents still work, but the board itself needs a real TERM.")
    } else {
        rec(Level::Ok, "TERM", term)
    });

    // The two theme slots, and whether MESIMON_THEME is pinning one. Never
    // which ground the terminal is on: doctor runs in pipes.
    records.push(rec(Level::Note, "theme", mesimon_tui::theme_status()));
    records.push(rec(Level::Ok, "board colors", mesimon_tui::color_status()));
    // The editor `^g` opens on a note, and which variable chose it.
    records.push(rec(Level::Note, "editor", mesimon_tui::editor_status(repo)));
    // What `^k` opens a link with (T-256): the platform's opener, or
    // MESIMON_OPEN's; none is a note, since a link can still be copied.
    records.push(rec(Level::Note, "opener", mesimon_tui::opener_status()));
    // How a snoozed ticket returns (T-74) — the third preference in the file.
    records.push(rec(Level::Note, "snooze", mesimon_tui::snooze_status()));
    // The rung the board's reply row was left on (T-365): `p`/`P` set it and
    // the next board opens on it, so a board that opens with every card
    // open is answered here.
    records.push(rec(Level::Note, "replies", mesimon_tui::peek_status()));
    // How a ticket's `Summary` section shows on its card (T-696).
    records.push(rec(Level::Note, "summary", mesimon_tui::summary_status()));
    // The merge train (2026-09-04): the one standing consent for mesimon to
    // prompt an agent with no per-press gesture, so doctor says when it is on.
    records.push(rec(Level::Note, "merge train", mesimon_tui::train_status()));
    // What the `$` corner and the ticket page count (T-1894).
    records.push(rec(Level::Note, "cost covers", mesimon_tui::cost_period_status()));
    // Where the private tmux server's status line sits over a pane (T-264).
    records.push(rec(Level::Note, "status line", mesimon_tui::status_line_status()));
    // What the board does to the terminal's own tab (T-492).
    records.push(rec(Level::Note, "terminal", mesimon_tui::terminal_status()));
    // The subscription quota (T-327): what the line shows, and the last
    // reading each provider gave, from the machine's file — no probe here.
    records.push(rec(Level::Note, "usage", mesimon_tui::usage_status()));
    // What the board says outside its own window (T-282): whether it is on,
    // and which rung of each ladder would answer if it were.
    records.push(rec(Level::Note, "notifications", mesimon_tui::notify_status()));
    // Whether the board holds this machine awake while an agent works
    // (T-288), and what would do it. A note, like the opener: where nothing
    // answers, the machine sleeps exactly as it always did.
    records.push(rec(Level::Note, "keep awake", mesimon_tui::keep_awake_status()));
    // Whether the board plays by itself after an idle hour (T-870).
    records.push(rec(Level::Note, "snake while idle", mesimon_tui::idle_snake_status()));
    // Which of the machine's preferences this repo's board overrides
    // (T-361), and what the machine holds for each.
    records.push(rec(Level::Note, "board prefs", mesimon_tui::board_prefs_status(repo)));

    records.push(match std::env::var("HOME") {
        Ok(h) if !h.is_empty() => rec(Level::Ok, "HOME", redact(&h, verbose)),
        _ => rec(Level::Fail, "HOME", "unset").advice(
            "mesimon keeps its state under $HOME/.local/state/mesimon and cannot start without it.",
        ),
    });
    Section { name: "environment", records }
}

fn install(verbose: bool) -> Section {
    let mut records = Vec::new();
    match mesimon_core::exe::current_exe() {
        Ok(exe) => {
            records.push(rec(Level::Ok, "binary", redact(&exe.display().to_string(), verbose)));
            // The hook settings of every spawned session embed this absolute
            // path, and the TUI's `update ready` offer watches its mtime. A
            // binary that moves per version breaks both, silently.
            let dir = exe.parent().map(|d| d.display().to_string()).unwrap_or_default();
            // By the directory, or by a PATH entry whose `mesimon` IS this
            // file: Homebrew on Linux runs us as `<prefix>/opt/mesimon/bin/
            // mesimon` and puts `<prefix>/bin`, a link to the same file, on
            // PATH (exe.rs).
            let same = |p: &str| {
                let found = exe.file_name().map(|n| Path::new(p).join(n));
                matches!(
                    (found.map(std::fs::canonicalize), std::fs::canonicalize(&exe)),
                    (Some(Ok(a)), Ok(b)) if a == b
                )
            };
            let path = std::env::var("PATH").unwrap_or_default();
            let on_path = path.split(':').find(|p| *p == dir || same(p));
            records.push(if let Some(on_path) = on_path {
                rec(Level::Ok, "on PATH", redact(on_path, verbose))
            } else {
                rec(Level::Warn, "on PATH", format!("{} is not in PATH", redact(&dir, verbose)))
                    .advice(format!("Add it: export PATH=\"{}:$PATH\"", redact_cmd(&dir)))
            });
        }
        Err(e) => records.push(rec(Level::Warn, "binary", format!("unknown ({e})"))),
    }
    records.push(rec(Level::Note, "version", crate::version_line()));
    // A checker that quietly does nothing looks exactly like one that broke,
    // so the reason it is off is printed even when the reason is the point.
    records.push(rec(Level::Note, "update checks", mesimon_tui::update_check_status()));
    // Both the check and the download ride `curl`. macOS ships it; a minimal
    // Linux (a fresh WSL distro, a container) may not, and then the checker
    // is silently a no-op — exactly the shape the line above exists to catch.
    if which("curl").is_none() {
        records.push(rec(Level::Warn, "curl", "not found on PATH").advice(
            "The release check and install.sh both use curl. Install it with your package manager.",
        ));
    }
    Section { name: "install", records }
}

fn multiplexer(repo: &Path, verbose: bool) -> Section {
    let mut records = Vec::new();
    // The same ladder the daemon uses, so this reports the tmux that will
    // actually run — not whatever `tmux` means to your shell.
    let bin = mesimon_backend_tmux::tmux_bin();
    let shown = redact(&bin.display().to_string(), verbose);
    let bundled = bin.file_name().is_some_and(|n| n == mesimon_backend_tmux::BUNDLED_TMUX);
    records.push(if std::env::var_os("MESIMON_TMUX_BIN").is_some() {
        rec(Level::Note, "tmux binary", format!("{shown} (MESIMON_TMUX_BIN)"))
    } else if bundled {
        rec(Level::Note, "tmux binary", format!("{shown} (shipped with mesimon)"))
    } else {
        // The ladder resolves PATH to an absolute path too, so "absolute"
        // does not mean "ours": only the sibling's NAME does. Every release
        // ships one (Linux since T-1097), so PATH means a source build, a
        // missing sibling, or a Linux install from before the bundle that
        // `U` updates never plant one into (release.rs).
        rec(Level::Note, "tmux binary", format!("{shown} (from PATH)"))
    });
    match tool_version(&bin.display().to_string(), &["-V"]) {
        None => records.push(rec(Level::Fail, "tmux", "not found").advice(format!(
            "mesimon runs every agent in its own private tmux server and cannot spawn without it. {}",
            if cfg!(target_os = "macos") {
                "A release build ships one; if you built from source, install tmux: brew install tmux".to_string()
            } else {
                format!("A release build ships one; if you built from source, install tmux: {}", tmux_pkg_line("install"))
            }
        ))),
        Some(v) => records.push(tmux_verdict(&v)),
    }
    // The private server, asked through the live one (T-690): whether a
    // process under it may read the checkout — which on macOS it may not,
    // once the terminal app that opened the board has quit. The one way to
    // see the cut-off from outside a pane, and the acceptance test of the
    // fix: a server mesimon starts now answers to macOS for itself.
    if let Ok(paths) = mesimon_daemon::Paths::for_repo(repo) {
        let sock = paths.tmux_sock();
        match mesimon_backend_tmux::inspect_servers(&sock, &paths.state_dir) {
            Err(e) => records.push(rec(Level::Warn, "private server", format!("{e:#}"))),
            Ok(servers) if servers.is_empty() => records.push(private_server(
                &mesimon_backend_tmux::Access::NoServer,
                None,
                &Answers::Unknown,
                &bin,
                &sock,
            )),
            Ok(servers) => {
                if servers.len() > 1 {
                    records.push(rec(
                        Level::Warn,
                        "private servers",
                        "two live servers, both reachable",
                    ));
                }
                for server in servers {
                    let access = mesimon_backend_tmux::folder_access(&server.path, repo);
                    let pid = server.pid as u32;
                    records.push(private_server(
                        &access,
                        Some(pid),
                        &server_answers_to(pid),
                        &bin,
                        &server.path,
                    ));
                }
            }
        }
    }
    // The detach key, and the one layout where pressing it is worse than
    // doing nothing. `conf.rs` binds both C-] and C-5 to detach-client; on
    // Hebrew the bracket keys are mirrored, so ctrl+physical-] emits 0x1B,
    // tmux never sees its key, and the byte lands in the pane as Esc — which
    // interrupts the agent. C-5 exists for exactly that (digits do not move).
    // The terminal can also fix the keystroke, which is the better repair:
    // it leaves the Escape key itself — and so vim, the board's menu and
    // Claude's own Esc — untouched.
    records.push(rec(Level::Note, "back to board", "Ctrl+] or Ctrl+5").advice(
        "On Hebrew and other layouts that mirror the bracket keys, Ctrl+] arrives as Esc, \
         which interrupts the agent instead of detaching. Ctrl+5 is an alias only where the \
         terminal sends it; Terminal.app may beep and send nothing. Use Ctrl+] with the \
         English layout there.\nRemapping the keystroke fixes the key itself and leaves Escape alone:\n\
         iTerm2: Keys > Key Bindings > Ctrl+] > Send Hex Code 0x1d",
    ));
    Section { name: "multiplexer", records }
}

/// Who a server answers to for its folder access, on macOS (T-690): the
/// fact that says a week ahead whether a board will be cut off.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answers {
    /// Started by this build's `ensure_server`: its own responsible process.
    Itself,
    /// Forked by an older build's first `new-session`: the terminal app that
    /// opened the board, by name, still running.
    To(u32, String),
    /// The same, and that app has quit: the cut-off is coming.
    Gone(u32),
    /// Not macOS, or no answer.
    Unknown,
}

fn server_answers_to(pid: u32) -> Answers {
    match mesimon_backend_tmux::responsible_pid(pid) {
        None => Answers::Unknown,
        Some(r) if r == pid => Answers::Itself,
        Some(r) => process_name(r).map_or(Answers::Gone(r), |n| Answers::To(r, n)),
    }
}

/// The short name of a live process (`iTerm2`), or `None` for one that is gone.
fn process_name(pid: u32) -> Option<String> {
    let out = Command::new("ps").args(["-o", "comm=", "-p", &pid.to_string()]).output().ok()?;
    let comm = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !comm.is_empty()).then(|| {
        Path::new(&comm).file_name().map_or(comm.clone(), |n| n.to_string_lossy().into_owned())
    })
}

/// The kill line on the server's own tmux, never a bare `tmux` (a client
/// from another build refuses the server), spelled over three lines with
/// continuations because `wrap` reflows any line past the measure, and a
/// socket path alone is most of it.
fn kill_line(bin: &Path, sock: &Path) -> String {
    format!(
        "{} \\\n  -S {} \\\n  kill-server",
        redact_cmd(&bin.display().to_string()),
        redact_cmd(&sock.display().to_string())
    )
}

/// The private server's record (T-690): `ok` while a process under it reads
/// the checkout — saying who the server answers to, and the way to a server
/// that answers for itself where it still answers to a terminal app — a
/// note while there is none, a WARN while it answers to an app that has
/// quit, and a FAIL with the two repairs (the board's menu row, or the same
/// kill by hand) once macOS has cut it off.
fn private_server(
    access: &mesimon_backend_tmux::Access,
    pid: Option<u32>,
    answers: &Answers,
    bin: &Path,
    sock: &Path,
) -> Record {
    use mesimon_backend_tmux::Access;
    let running = pid.map_or_else(|| "running".to_string(), |p| format!("running (pid {p})"));
    let name =
        bin.file_name().map_or_else(|| "tmux".to_string(), |n| n.to_string_lossy().into_owned());
    match access {
        Access::NoServer => {
            rec(Level::Note, "private server", "not running (starts with the first session)")
        }
        Access::Readable => match answers {
            Answers::Itself => rec(
                Level::Ok,
                "private server",
                format!("{running}, answers for itself, reads the checkout"),
            ),
            Answers::Unknown => {
                rec(Level::Ok, "private server", format!("{running}, reads the checkout"))
            }
            Answers::To(r, app) => rec(
                Level::Ok,
                "private server",
                format!("{running}, reads the checkout ∙ answers to {app}"),
            )
            .advice(format!(
                "Started before this build, so macOS keys its folder access to {app} (pid {r}) \
                 and cuts it off a while after that app quits. It exits by itself once every \
                 session on this board is asleep, and the next start answers for itself. To get \
                 there now, with every session asleep:\n{}",
                kill_line(bin, sock)
            )),
            Answers::Gone(r) => rec(
                Level::Warn,
                "private server",
                format!(
                    "{running}, reads the checkout for now ∙ answers to a process that has quit \
                     (pid {r})"
                ),
            )
            .advice(format!(
                "macOS keys its folder access to that process and cuts the server off once its \
                 cached permission lapses; every agent under it then dies at launch. Restart it \
                 first: with every session asleep,\n{}\nor take `Restart the private tmux \
                 server` from the board's Esc menu once it is cut off. If macOS then asks \
                 whether {name} may access the folder, allow it.",
                kill_line(bin, sock)
            )),
        },
        Access::Denied(why) if !mesimon_backend_tmux::is_cut_off(why) => {
            rec(Level::Warn, "private server", format!("{running}, but ls under it failed: {why}"))
                .advice(
                    "The probe lists the checkout through the server's run-shell, under its \
                     default-shell. A shell that is not POSIX fails it in its own words while a \
                     pane may still read the folder; macOS's cut-off reads `Operation not \
                     permitted`.",
                )
        }
        Access::Denied(why) => rec(
            Level::Fail,
            "private server",
            format!("{running}, cannot read the checkout: {why}"),
        )
        .advice(format!(
            "macOS keys a folder permission (Documents, Desktop, Downloads) to the app that \
                     started this server, and that terminal has quit; every agent under it dies at \
                     launch. Restart the server: open the board and take `Restart the private tmux \
                     server` from the Esc menu, or run\n{}\nSessions park and wake back; `!` \
                     terminals close. If macOS then asks whether {name} may access the folder, \
                     allow it: the new server answers for itself and outlives any terminal.",
            kill_line(bin, sock),
        )),
    }
}

/// The line that installs or upgrades tmux here. Advice only — doctor prints
/// fixes and never applies them (16 §8). An upgrade on Linux names the
/// install line too: a distro's tmux may stop short of the floor (Ubuntu
/// 22.04 packages 3.2a), and a Linux install from before T-1097 has no
/// `mesimon-tmux` beside it until the install line is run again.
fn tmux_pkg_line(verb: &str) -> String {
    if cfg!(target_os = "macos") {
        return format!("brew {verb} tmux");
    }
    let install =
        "sudo apt install tmux (Debian, Ubuntu, WSL; otherwise your distro's package manager)";
    if verb == "upgrade" {
        format!(
            "{install}, or re-run mesimon's install line, which places its own tmux 3.6a beside \
             mesimon"
        )
    } else {
        install.into()
    }
}

/// Two floors, and they read differently on purpose. Below 3.1 the generated
/// conf does not parse (brace-literal hooks, `extended-keys`). Between 3.1
/// and 3.3 it runs, but `allow-passthrough` is an option that tmux does not
/// have yet — and before the option existed, passthrough was simply on — so
/// an agent can write straight to the outer terminal and T-10's containment
/// is a line tmux ignored. Every tmux a distro ships today is 3.2a or newer,
/// which is why the middle band is a warning and not a failure.
fn tmux_verdict(v: &str) -> Record {
    let num: f32 = v
        .split_whitespace()
        .nth(1)
        .unwrap_or("0")
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .parse()
        .unwrap_or(0.0);
    if num >= 3.3 {
        rec(Level::Ok, "tmux", format!("{v} (needs >= 3.3)"))
    } else if num >= 3.1 {
        rec(Level::Warn, "tmux", format!("{v} runs, but is below the 3.3 containment floor")).advice(
            format!(
                "tmux gained allow-passthrough in 3.3; before it an agent's escape sequences reach your terminal unfiltered. Upgrade: {}",
                tmux_pkg_line("upgrade")
            ),
        )
    } else {
        rec(Level::Warn, "tmux", format!("{v} is below the 3.1 floor")).advice(format!(
            "mesimon's generated conf uses brace-literal hooks and extended-keys, both 3.1+. Upgrade: {}",
            tmux_pkg_line("upgrade")
        ))
    }
}

/// Windows Subsystem for Linux announces itself in the kernel string, and it
/// is the one Linux where a repo can sit on a foreign filesystem (`/mnt/c`).
fn is_wsl() -> bool {
    cfg!(target_os = "linux")
        && std::fs::read_to_string("/proc/version")
            .is_ok_and(|v| v.to_ascii_lowercase().contains("microsoft"))
}

fn codex_evidence(version: Option<&str>) -> Record {
    let tested = crate::state::CODEX_TESTED_VERSION;
    let installed = version.and_then(|line| {
        line.split_whitespace()
            .map(|word| word.trim_matches(|c: char| c.is_ascii_punctuation()))
            .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))
    });
    let (level, value) = match installed {
        Some(v) if v == tested => {
            (Level::Ok, format!("measured on {tested}; installed version matches"))
        }
        Some(v) => (Level::Warn, format!("measured on {tested}; {v} not yet measured")),
        None => {
            (Level::Warn, format!("runtime paths measured on {tested}; installed version untested"))
        }
    };
    rec(level, "codex evidence", value).advice(format!(
        "Measured on {tested}: starting, resume, sleep and wake, hooks, questions and plans.\n\
         mesimon state compatibility codex {tested} lists each; a newer Codex may change any. \
         A version match is not proof that every workflow was tested."
    ))
}

fn provider_installation(
    provider: AgentProvider,
    selected: AgentProvider,
    binary: &str,
    path: Option<&str>,
    version: Option<&str>,
    usage: &Usage,
    verbose: bool,
) -> Vec<Record> {
    let label = mesimon_core::tier::builtin_id(provider);
    let Some(path) = path else {
        return vec![rec(if provider == selected { Level::Fail } else { Level::Warn }, label,
            format!("{} not found; {}", redact(binary, verbose), if provider == selected { "selected for new sessions" } else { "optional provider unavailable" }))
            .advice(format!("Install {} or select the installed provider under Settings > Agents. Existing sessions retain their original provider.", provider.label()))];
    };
    let path = redact(path, verbose);
    // A usage result belongs to the machine's last attempt. It cannot establish
    // the current sign-in, even when the last reading succeeded.
    let login = match provider {
        AgentProvider::ClaudeCode => Some((&usage.claude, "run claude, then /login")),
        AgentProvider::Codex => Some((&usage.codex, "run codex login")),
        AgentProvider::Agy => None, // Its live login screen is checked separately.
    };
    let mut records = Vec::new();
    if let Some((account, step)) = login {
        let advice = format!(
            "{} asks you to sign in when its first agent starts. To do it first: {step}.",
            provider.label()
        );
        if account.problem == Some(Problem::SignedOut) {
            records.push(rec(Level::Ok, label, path));
            records.push(
                rec(
                    Level::Warn,
                    &format!("{label} sign-in"),
                    "last usage check reported signed out",
                )
                .advice(advice),
            );
        } else {
            records.push(
                rec(Level::Ok, label, format!("{path} ∙ sign-in not checked")).advice(advice),
            );
        }
    } else {
        records.push(rec(Level::Ok, label, path));
    }
    let version = version.filter(|v| !v.trim().is_empty());
    records.push(match version {
        Some(version) => rec(Level::Ok, &format!("{label} version"), version),
        None => {
            rec(Level::Warn, &format!("{label} version"), "executable did not report a version")
                .advice(format!("Run {label} --version to inspect the installation."))
        }
    });
    if provider == AgentProvider::Codex {
        records.push(codex_evidence(version));
        records.push(rec(Level::Note, "codex trust", "native /hooks review controls generated hooks")
            .advice("Review new or changed hook definitions in native Codex. Doctor does not trust hooks, alter approval/sandbox policy, sign in, or submit a model turn."));
    }
    records
}

/// The tiers a person made, each with their words on when to use it
/// (T-584), which the crown reads in `list_board` to pick one. `None` while
/// nobody made a tier.
fn tiers_line(book: &mesimon_core::tier::Book) -> Option<String> {
    let names: Vec<String> = book
        .custom()
        .into_iter()
        .map(|(t, _)| match mesimon_core::tier::sanitize_description(&t.description) {
            words if words.is_empty() => t.name,
            words => format!("{} ({words})", t.name),
        })
        .collect();
    (!names.is_empty()).then(|| names.join(" ∙ "))
}

fn agents(repo: &Path, verbose: bool) -> Section {
    let paths = mesimon_daemon::Paths::for_repo(repo).ok();
    // Everything this section reads off `columns.toml`, parsed once (T-247).
    let cols = paths.as_ref().map(mesimon_daemon::store::read_columns_scalars).unwrap_or_default();
    // The board and machine layers are read only. Use the last launch
    // environment when available, as the board does after shell capture.
    let machine = mesimon_daemon::paths::machine_tiers_file()
        .ok()
        .and_then(|p| mesimon_daemon::store::read_machine_tiers(&p))
        .unwrap_or_default();
    let layer = mesimon_core::board::Board {
        agent_provider: cols.agent_provider,
        default_tier: cols.default_tier.clone(),
        tiers: cols.tiers.clone(),
        ..Default::default()
    };
    let book = mesimon_core::tier::Book::new(&machine, &layer);
    let launch_path = paths
        .as_ref()
        .and_then(|p| mesimon_daemon::shellenv::read_last(&p.shell_env_file()).ok().flatten())
        .and_then(|env| env.path)
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let installed = mesimon_daemon::agents::installed_agents(&launch_path);
    let default = book.new_ticket_tier(Some(&installed));
    let selected = default.provider;
    let suffix = if installed.len() == 1 && installed.contains(&selected) {
        " ∙ the one agent installed"
    } else {
        ""
    };
    let mut records = vec![rec(
        Level::Ok,
        "default tier",
        format!("{} ∙ {}{suffix}", default.name, default.summary()),
    )
    .advice("Settings > Agents > Default tier picks what a ticket starts on. Existing and sleeping sessions keep their original provider.")];
    if let Some(line) = tiers_line(&book) {
        records.push(rec(Level::Note, "tiers", line));
    }
    let usage = mesimon_daemon::usage::read_shared();
    for provider in [AgentProvider::ClaudeCode, AgentProvider::Codex, AgentProvider::Agy] {
        let binary = mesimon_daemon::agents::cli_bin(provider);
        let path = mesimon_daemon::agents::executable_on_path(&binary, &launch_path);
        let version = path.as_deref().and_then(|path| tool_version(path, &["--version"]));
        if provider == AgentProvider::Agy
            && path.is_some()
            && paths.as_ref().is_some_and(|p| agy_waits_for_sign_in(&p.orch_sock()))
        {
            records.push(
                rec(Level::Warn, "agy sign-in", "agy is waiting for sign-in on this board")
                    .advice("Open the agent's pane and sign in."),
            );
        }
        records.extend(provider_installation(
            provider,
            selected,
            &binary,
            path.as_deref(),
            version.as_deref(),
            &usage,
            verbose,
        ));
    }

    // The agent tool surface, and whether the repo tells a session to use it
    // (T-217). Both read the board's own files; neither writes one.
    if let Some(paths) = paths {
        records.push(claude_road(&paths));
        records.push(cost_sources(&paths));
        let on = cols.mcp_tools;
        if on {
            records.push(rec(Level::Ok, "agent tools", "on for this repo"));
        } else {
            records.push(
                rec(Level::Note, "agent tools", "off for this repo").advice(
                    "Sessions spawn without Mesimon MCP configuration, so these tools cannot identify their ticket. Settings > Agents > Agent tools turns them back on; existing sessions pick up launch settings on sleep/wake.",
                ),
            );
        }

        // The agent brief (T-224): the one line mesimon puts in the system
        // prompt of the sessions it starts, opt-in. Printed VERBATIM either
        // way — on, so the user can see what every agent of theirs is told;
        // off, so the offer is never a surprise.
        let brief = cols.system_prompt;
        if brief && on {
            records.push(
                rec(
                    Level::Ok,
                    "agent brief",
                    "on - optional agent context for sessions Mesimon starts here",
                )
                .advice(format!("The line, verbatim:\n\n{}\n", mesimon_core::brief::TEXT)),
            );
        } else if brief {
            records.push(rec(Level::Note, "agent brief", "on, but inert while the agent tools are off").advice(
                "The brief tells the agent to call get_ticket and is enabled only beside those tools. Claude receives appended system context; Codex and agy receive a SessionStart hook (Codex's subject to native hook trust).",
            ));
        } else {
            records.push(
                rec(Level::Note, "agent brief", "off - no optional Mesimon context").advice(format!(
                    "A new session may receive only the ticket title; get_ticket reads its description and notes. Settings > Agents > Agent brief opts into this exact context line:\n\n{}\n",
                    mesimon_core::brief::TEXT,
                )),
            );
        }

        // The four sentences Mesimon itself types into an agent's box
        // (T-353, T-414). Printed VERBATIM either way, the brief's rule and for the
        // brief's reason: these are the only words Mesimon adds to a
        // conversation, so "what does it say" must be answerable without
        // opening the TUI.
        let prompts = &cols.prompts;
        let custom = prompts.custom_count();
        // A template over the limit (T-896) — only a hand-edited
        // `columns.toml` holds one — is never sent cut: the default goes,
        // and this is where the file's own words are said to be standing
        // down.
        let over: Vec<_> = mesimon_core::prompts::AgentPrompt::ALL
            .iter()
            .filter(|w| prompts.over_limit(**w).is_some())
            .collect();
        let body = mesimon_core::prompts::AgentPrompt::ALL
            .iter()
            .map(|w| {
                if *w == mesimon_core::prompts::AgentPrompt::BackgroundTaskNotice
                    && prompts.background_task_notice_off
                {
                    return format!("{} (off)\n", w.label());
                }
                let whose = match prompts.over_limit(*w) {
                    Some(bytes) => format!(
                        "{}; the default is sent until it fits",
                        mesimon_core::command::too_long_words("yours", bytes)
                    ),
                    None if prompts.is_custom(*w) => "yours".to_string(),
                    None => "default".to_string(),
                };
                format!("{} ({whose}):\n  {}\n", w.label(), prompts.text(*w))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let summary = match (custom, over.len()) {
            (_, n) if n > 0 => format!("{n} over the limit"),
            (0, _) => "default wording".to_string(),
            (n, _) => {
                format!("{n} of {} rewritten here", mesimon_core::prompts::AgentPrompt::ALL.len())
            }
        };
        let level = if over.is_empty() { Level::Ok } else { Level::Warn };
        records.push(
            rec(level, "agent prompts", summary)
                .advice(format!(
                    "Settings > Agents > Agent prompts lists and edits the messages Mesimon types into a live session; an emptied field restores the default wording. A template longer than {} KiB is not sent: shorten it in Settings, and the default stands in until then.\n\n{body}",
                    mesimon_core::command::PROMPT_MAX_BYTES / 1024
                )),
        );

        // The crown's spawn budget (T-412): the one number that bounds an
        // agent starting agents on this board. Printed either way, because
        // "how many could it start" must be answerable without the TUI.
        records.push(match cols.crown_budget {
            0 => rec(Level::Note, "crown budget", "0 - a crowned agent starts no agents").advice(
                "start_agent is refused on this board. Settings > Agents > Crown may start ... sets the cap.",
            ),
            n => rec(Level::Ok, "crown budget", format!("{n} - the most awake agents a crowned agent may have started at once"))
                .advice("Counted over the awake agents the crown started; a sleeping one frees its seat until it is woken. A crown-started ticket cannot itself be crowned. Settings > Agents > Crown may start ... sets it."),
        });

        if cols.legacy_crown_setting {
            records.push(rec(Level::Note, "crown", "columns.toml names a crown mode this build ignores")
                .advice("A crown can send and receive words, answer workers' questions, accept plans and merge eligible branches. Ctrl+O on its ticket takes the crown off."));
        }

        records.push(crown_archives(cols.crown_archives));
        records.push(crown_watches(cols.crown_watches));
        records.push(crown_context(cols.crown_context));
        records.push(crown_cost(cols.crown_cost));
        records.push(crown_samples(cols.crown_samples));
        records.push(crown_proposes(cols.crown_proposes));
        records.push(crown_playbook(&paths));

        // The columns and what each one DOES (T-117): every automation is a
        // column setting now, so this line is the whole answer to "why did
        // that card move". A board with no file prints nothing — doctor
        // never creates one.

        if let Some(columns) = &cols.columns {
            let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
            let mut rules: Vec<String> = Vec::new();
            for c in columns {
                let words = c.settings.summary();
                if !words.is_empty() {
                    rules.push(format!("{}: {}", c.name, words.join(" ∙ ")));
                }
            }
            let mut line = names.join(" → ");
            // The default column (T-279), only when one was chosen: unset
            // means the first, which the arrow line already shows first.
            if let Some(d) = &cols.default_column {
                line.push_str(&format!(" ∙ an agent's create_ticket lands in {d}"));
            }
            let record = rec(Level::Ok, "columns", line);
            records.push(if rules.is_empty() {
                record.advice("No column carries an automation: nothing moves a card but a hand.")
            } else {
                record.advice(format!(
                    "What each column does, and nothing else does (Enter on a column header changes it):\n\n{}",
                    rules.join("\n")
                ))
            });
        }

        // The worktree init script (T-614): the one file in the repository
        // mesimon reads before an agent starts in a fresh worktree, and never
        // writes. Printed either way, because "why does every worktree build
        // from nothing" is answered here, and so is "what runs before my
        // agent starts".
        let init_script = mesimon_core::workspace::INIT_SCRIPT;
        records.push(if mesimon_daemon::worktree::init_script(&paths.repo_root).is_some() {
            rec(Level::Ok, "worktree init", format!("{init_script} runs in each new worktree before its agent starts"))
                .advice("Read from this checkout, run in the new worktree through your login shell's environment, with MESIMON_CHECKOUT (this checkout), MESIMON_WORKTREE (the worktree) and MESIMON_TICKET set. Executable, it runs as itself; otherwise under sh. Its output goes to the daemon journal, the activity feed keeps its exit code and time, and a failure marks the ticket page and never holds the agent back. Ten minutes is the limit (MESIMON_WORKTREE_INIT_MS).")
        } else {
            rec(Level::Ok, "worktree init", "none - every worktree starts cold")
                .advice(format!("A {init_script} at the repository root runs once in each new worktree before its agent starts: seed a build cache (cp -c -R \"$MESIMON_CHECKOUT/target\" target on macOS), install dependencies (npm ci, uv sync), anything. Mesimon never creates it; docs/USING.md has the examples."))
        });

        // And the CLAUDE.md road, for a user who would rather keep the words
        // in their own file. Always printed with the snippet when it is
        // missing — including on a board that answered the offer with "never
        // ask again". Doctor is deliberately the one door that stamp does
        // not close, which is what makes "never" a safe thing to press.
        let mut sampler = mesimon_daemon::claudemd::Sampler::default();
        sampler.refresh(&paths.repo_root);
        let md = sampler.status();
        if selected == AgentProvider::Codex {
            records.push(rec(Level::Note, "repo guidance", "Codex uses its native AGENTS.md loading")
                .advice("Mesimon does not rewrite AGENTS.md. Agent tools and the optional reviewed startup brief are separate settings."));
        } else if selected == AgentProvider::Agy {
            records.push(rec(Level::Note, "repo guidance", "agy uses its native AGENTS.md and GEMINI.md loading")
                .advice("Mesimon does not rewrite AGENTS.md or GEMINI.md. Agent tools and the optional reviewed startup brief ride the per-session folder under Mesimon's state dir."));
        } else if md.present {
            records.push(rec(Level::Ok, "claude.md", "tells sessions to read their ticket"));
        } else if brief {
            records.push(rec(
                Level::Ok,
                "claude.md",
                "does not mention MESIMON_TICKET ∙ the agent brief covers it",
            ));
        } else {
            records.push(
                rec(Level::Note, "claude.md", "does not mention MESIMON_TICKET")
                    .advice(format!(
                        "The alternative to the agent brief, if you would rather keep the words in your own file (it reaches every Claude Code session in the repo, not only mesimon's). Add this to {}:\n\n{}",
                        md.path,
                        mesimon_core::claudemd::SNIPPET,
                    )),
            );
        }
    }

    Section { name: "agents", records }
}

/// Whether the crown takes a card off the board (T-590): a person's gesture,
/// off by default, printed either way.
fn crown_archives(on: bool) -> Record {
    if on {
        rec(Level::Note, "crown archives", "on - the crown may archive and restore tickets")
            .advice("archive_ticket takes a ticket off the board and reclaims its merged worktree, and restores one; the card and the feed say what it did. It is refused while a session on the ticket is awake. Settings > Agents > Crown archives tickets turns it off.")
    } else {
        rec(Level::Ok, "crown archives", "off - the crown may not archive or restore tickets")
            .advice("A DONE ticket keeps its merged worktree until you archive it. Settings > Agents > Crown archives tickets lets the crown archive and restore tickets.")
    }
}

/// Whether the crown watches tickets it did not start (T-712): on by
/// default (T-732), printed either way.
fn crown_watches(on: bool) -> Record {
    if on {
        rec(Level::Note, "crown watches", "on - the crown may watch tickets it did not start")
            .advice("watch_ticket has the board wake the crown when a ticket you started delivers, finishes a turn, raises its hand or is merged, as it does for the agents the crown started; nothing is sent to that ticket's agent, and its questions stay yours. The watch ends when, after a merge under it, no pull request on the ticket is still open, one its agent reviewed included. Settings > Agents > Crown watches tickets turns it off, which ends every watch.")
    } else {
        rec(Level::Ok, "crown watches", "off - the crown hears only of the agents it started")
            .advice("A crown asked to wait for a ticket you started cannot be woken for it; it is refused in words naming the row. Settings > Agents > Crown watches tickets lets it watch such a ticket.")
    }
}

/// Whether the crown's get_ticket carries an agent's context fill (T-969):
/// on by default, printed either way.
fn crown_context(on: bool) -> Record {
    if on {
        rec(Level::Ok, "crown reads context", "on - the crown's get_ticket says how full each agent's context window is")
            .advice("The number is the input of the agent's last request against its model's window, read off its transcript every 30 seconds and at each turn's end. Settings > Crown > Reads context turns it off.")
    } else {
        rec(Level::Ok, "crown reads context", "off - the crown's get_ticket says nothing of an agent's context")
            .advice("Settings > Crown > Reads context lets the crown read how full each agent's context window is.")
    }
}

/// Whether the crown's get_ticket carries a ticket's cost (T-969): off by
/// default, printed either way.
fn crown_cost(on: bool) -> Record {
    if on {
        rec(Level::Note, "crown reads cost", "on - the crown's get_ticket says what each ticket has cost")
            .advice("The figure is the card's: the tokens the ticket's sessions spent, at the models' API list prices, an estimate and not a bill. Settings > Crown > Reads cost turns it off.")
    } else {
        rec(Level::Ok, "crown reads cost", "off - the crown's get_ticket says nothing of a ticket's cost")
            .advice("Settings > Crown > Reads cost lets the crown read each ticket's estimate, as its card shows it.")
    }
}

/// Whether the crown may sample an agent it started (T-973): on by
/// default, printed either way.
fn crown_samples(on: bool) -> Record {
    if on {
        rec(Level::Ok, "crown samples", "on - sample_agent reads an agent the crown started: its turn, its tools, its last text and its pane's last rows")
            .advice("A read at the crown's call, bounded and scrubbed; nothing is sent to the agent, and an agent you started is never read. Settings > Crown > Samples agents turns it off.")
    } else {
        rec(Level::Ok, "crown samples", "off - the crown reads no agent's pane or transcript")
            .advice("Settings > Crown > Samples agents lets the crown read an agent it started: its turn, its tools, its last text and its pane's last rows.")
    }
}

/// Whether the crown may propose setup changes (T-1573): on by default,
/// printed either way. A proposal writes nothing; the person's Apply does.
fn crown_proposes(on: bool) -> Record {
    if on {
        rec(Level::Ok, "crown proposes setup", "on - propose_change shows changes to crown instructions, tiers, columns and new tags; only your Approve on the board writes them")
            .advice("You approve or reject a proposal whole, with an optional note; one whose target changed since cannot be approved. Settings > Crown > Proposes setup turns it off.")
    } else {
        rec(Level::Ok, "crown proposes setup", "off - the crown proposes no change to this board's setup")
            .advice("Settings > Crown > Proposes setup lets the crown show changes to crown instructions, tiers, columns and new tags, which only your Approve writes.")
    }
}

/// User-authored global and board `CROWN.md` playbooks (T-1515, T-1554):
/// read-only check through `crowndocs::Sampler`.
fn crown_playbook(paths: &mesimon_daemon::Paths) -> Record {
    let mut sampler = mesimon_daemon::crowndocs::Sampler::default();
    sampler.refresh(paths);
    let metas = sampler.metas();
    if metas.is_empty() {
        rec(
            Level::Ok,
            "crown playbook",
            "none - a crowned agent receives built-in board mechanics only",
        )
        .advice(
            "Settings > Crown > Playbook (or crowning a ticket while Starter offer is on) offers a starter ~/.local/state/mesimon/CROWN.md or .mesimon/CROWN.md.",
        )
    } else {
        let parts: Vec<String> = metas
            .iter()
            .map(|m| {
                let len = sampler.body(m.scope).map_or(0, |(_, t)| t.len());
                format!("{} ({} bytes)", m.scope.display_path(), len)
            })
            .collect();
        rec(Level::Ok, "crown playbook", parts.join(" ∙ "))
    }
}

/// Whose pull requests a ticket carries (T-859), on a board that merges
/// through them: on by default, printed either way.
fn reviewed_prs(on: bool) -> Record {
    if on {
        rec(Level::Ok, "reviewed pull requests", "on - a PR the ticket's agent reviewed, or named in a note's Summary, is the ticket's too")
            .advice("A pull request someone else opened reaches a ticket when its agent acts on it through gh or glab (a review, a comment, an approval, a checkout) or writes its address on a plain line under a note's Summary heading. It shows on the card and the page and is followed, and it never holds the ticket's merge, DONE or pipeline gate. Settings > Behaviour > Reviewed pull requests turns it off.")
    } else {
        rec(Level::Ok, "reviewed pull requests", "off - a ticket's pull requests are the ones this account opened")
            .advice("A PR the ticket's agent reviewed is not the ticket's. Settings > Behaviour > Reviewed pull requests lets a review, a comment or a Summary line bind one.")
    }
}

/// How Claude sessions report to this board (T-574): which road the last
/// Claude launch got and why (`<state>/mod/road.json`, because the daemon's
/// seam is not in doctor's environment). No setting chooses the road
/// (T-588), and since T-577 the mod carries a session alone.
fn claude_road(paths: &mesimon_daemon::Paths) -> Record {
    use mesimon_core::road::NativeCompaction;
    use mesimon_daemon::modroad::{read_verdict, Source};
    let advice = "mesimon loads its mod where Claude Code is 2.1.287 or newer, `claude plugin validate` passes on it and Claude Code loads mods: the mod reports the session's events, refuses writes to the board's files and serves the board's tools. Below that, the hook set and the MCP server mesimon generates. Each launch decides; `mesimon state ping <KEY>` times one session's mod.";
    let Some(v) = read_verdict(paths) else {
        return rec(Level::Note, "claude road", "auto ∙ no Claude launch yet").advice(advice);
    };
    let mut value = v.road.word().to_string();
    if v.source == Source::Seam {
        value.push_str(&format!(" ∙ MESIMON_CLAUDE_ROAD={}", v.setting));
    }
    if let Some(probe) = &v.probe {
        value.push_str(&format!(" ∙ {probe}"));
    }
    if let Some(e) = &v.lay_error {
        return rec(Level::Warn, "claude road", value)
            .advice(format!("The mod could not be laid, so launches take the hook set: {e}"));
    }
    // Claude Code turning mods off (T-598), or keeping the hook events from
    // them on a Team or Enterprise account (T-650), is its own call and
    // costs the board nothing: the hook set carries every session as it did
    // before 2.1.287, or the mod reports from Claude Code's own events with
    // one hook for permissions (T-658), and the probe asks again by itself.
    if v.mods_off {
        let road = "Claude Code has mods turned off, or keeps hook events from a person's plugins (a Team or Enterprise account, or managed settings). With mods off, the hook set reports each session as it did before 2.1.287. With hook events kept, the mod still loads: it reports each session from Claude Code's own events and carries the prompts and the board's tools, and one hook beside it reports permission requests. mesimon asks again at its next start and every 6 hours.";
        // What a native launch may not hear (T-1069): from 2.1.299 Claude Code
        // keeps compaction from a person's plugins too, and a release not read
        // is not known. There no compaction leaves the mod a trace, a typed
        // `/compact` included (T-1297: its `command.run` stand-in left a
        // managed seat reading compacting), so a compaction is lost to
        // everything the board does around one, not only to the card.
        let Some(compaction) = v.native_compaction else {
            return rec(Level::Ok, "claude road", value)
                .advice(format!("Nothing is needed from you: {road} {advice}"));
        };
        let unseen = "no compaction is seen, automatic or a /compact typed in the session or sent from the board: while Claude Code compacts, the session's card keeps the state it had, auto-park may put the session to sleep in the middle of it, and a crown is not given the board's rules again afterwards.";
        let (tag, limit) = match compaction {
            NativeCompaction::PassedOver => (
                "compactions unseen",
                format!("This Claude Code keeps compaction from a person's plugins too, so {unseen}"),
            ),
            NativeCompaction::Unread | NativeCompaction::Heard => (
                "compaction coverage unknown",
                format!("Whether this Claude Code keeps compaction from a person's plugins too is not known: 2.1.287 to 2.1.296 do not, 2.1.299 to 2.1.312 do, and no other release was read. If it does, {unseen}"),
            ),
        };
        value.push_str(&format!(" ∙ {tag}"));
        return rec(Level::Warn, "claude road", value).advice(format!(
            "{road} {advice}\n\n{limit} No setting in mesimon changes which events Claude Code lets reach a person's plugins."
        ));
    }
    let level = if v.fallback { Level::Warn } else { Level::Ok };
    let advice = if v.fallback {
        format!("The mod stopped passing its checks after a Claude Code update (`claude plugin validate`, or `claude plugin test` on the load probe), so launches take the hook set. {advice}")
    } else {
        advice.into()
    };
    rec(level, "claude road", value).advice(advice)
}

/// Where the tickets' token counts come from (T-581): a Claude session
/// whose mod reports its turns is counted from those reports, and its
/// transcript is still read beside them. Where the two disagree, this line
/// says by how much; the board shows the mod's.
fn cost_sources(paths: &mesimon_daemon::Paths) -> Record {
    let advice = "A Claude session on the mod road is counted from Claude Code's own report of each turn; its transcript is read beside it as a check. The hook set's sessions, Codex and agy are counted from their transcripts. A turn still running reads ahead on the transcript until it ends.";
    let Some(ledger) = mesimon_daemon::cost::read_only(paths) else {
        return rec(Level::Note, "costs", "nothing counted yet").advice(advice);
    };
    let by_mod = ledger.by_mod();
    if by_mod == 0 {
        return rec(Level::Note, "costs", "from the transcripts").advice(advice);
    }
    let apart = ledger.disagreements();
    let tickets = |n: usize| if n == 1 { "1 ticket".to_string() } else { format!("{n} tickets") };
    let mut value = format!("{} counted from the mod's reports", tickets(by_mod));
    let Some((_, m, t)) = apart.iter().max_by_key(|(_, m, t)| m.abs_diff(*t)) else {
        value.push_str(", each agreeing with its transcript");
        return rec(Level::Note, "costs", value).advice(advice);
    };
    value.push_str(&format!(
        "; {} disagree with the transcript, the most by {} tokens (mod {m}, transcript {t})",
        apart.len(),
        m.abs_diff(*t)
    ));
    rec(Level::Note, "costs", value).advice(advice)
}

fn git_section(repo: &Path, verbose: bool) -> Section {
    let mut records = Vec::new();
    match tool_version("git", &["--version"]) {
        Some(v) => records.push(rec(Level::Ok, "git", v)),
        None => records.push(rec(Level::Fail, "git", "not found on PATH").advice(
            "Per-ticket worktrees, the diff viewer and the merge flow all shell out to git.",
        )),
    }
    // The checkout the board sits in (T-124): what the header will say, and
    // whether the opt-in fetch is armed — read through the daemon's own
    // sampler, so doctor and the header cannot disagree.
    let g = mesimon_daemon::gitstatus::sample(repo);
    // Where this board's worktree branches land (T-810): the forge is read,
    // here as on the board, only where they land through pull requests.
    let scalars = mesimon_daemon::Paths::for_repo(repo)
        .map(|p| mesimon_daemon::store::read_columns_scalars(&p))
        .unwrap_or_default();
    let merge_into = scalars.merge_into;
    let prs = merge_into.pull_requests();
    // A workspace (T-225): repositories nested one level under the root.
    // Said before the branch line, because the branch line is then about
    // the meta repo and reads as the whole board's without this.
    if !g.repos.is_empty() {
        let shown: Vec<&str> = g.repos.iter().take(4).map(String::as_str).collect();
        let more = if g.repos.len() > shown.len() { ", …" } else { "" };
        let mut how = String::from(
            "The header counts changes across all of them and v on the board diffs them \
             together. A worktree ticket here cuts one worktree per nested repo (and of \
             the root, when it is a repository) under one directory, all on the ticket's \
             branch; m merges each fast-forward into the branch it was cut from, and a \
             repo whose branch moved on is named for the rebase.",
        );
        // T-762: Claude Code keeps its trust answer per folder and carries a
        // trusted checkout's to that checkout's git worktrees. A root that is
        // not a repository has none to carry, so every ticket asks.
        if !repo.join(".git").exists() {
            how.push_str(
                "\nClaude Code asks to trust every ticket's worktree here, each time: it keeps \
                 its answer per folder and carries it only to git worktrees of a trusted \
                 checkout, and this root is not a repository. mesimon never answers that \
                 dialog and never writes ~/.claude.json. To ask once: run git init in the \
                 root, commit a README and a .gitignore naming the nested repos, then run \
                 claude there once and accept. Each ticket's worktree is then a git worktree \
                 of the trusted root.",
            );
        }
        records.push(
            rec(
                // `Ok`, not `Note`: a note hides without `--verbose`, and the
                // `branch` line under it reads `root: …` on its account.
                Level::Ok,
                "workspace",
                format!(
                    "{} nested here ({}{more})",
                    mesimon_core::workspace::repos_word(g.repos.len()),
                    shown.join(", ")
                ),
            )
            .advice(how),
        );
    }
    if g.sampled && !g.branch.is_empty() {
        let every = mesimon_daemon::Paths::for_repo(repo)
            .map(|p| mesimon_daemon::gitstatus::fetch_every_resolved(&p))
            .unwrap_or_else(|_| mesimon_daemon::gitstatus::fetch_every_from_env());
        let by_env = std::env::var("MESIMON_GIT_FETCH").is_ok_and(|v| !v.trim().is_empty());
        let fetch = match (every.is_zero(), by_env) {
            (true, _) => "fetch off (Settings > Behaviour > Fetch from the remote)".to_string(),
            (false, true) => format!("fetch every {}m (MESIMON_GIT_FETCH)", every.as_secs() / 60),
            (false, false) => {
                format!("fetch every {}m (Settings > Behaviour)", every.as_secs() / 60)
            }
        };
        let upstream = match &g.upstream {
            Some(u) => format!("upstream {u}"),
            None => "no upstream".to_string(),
        };
        // Whose branch: the root's where the root is a repository with others
        // nested under it, the one nested repo's where a folder holds exactly
        // one, unlabelled on a plain checkout.
        let whose = match &g.repos[..] {
            [] => String::new(),
            _ if repo.join(".git").exists() => "root: ".to_string(),
            [only] => format!("{only}: "),
            _ => String::new(),
        };
        let mut line = format!("{whose}{}, {upstream}, {fetch}", g.branch);
        // Where a fresh worktree starts when the forge moved the upstream
        // past a local base nothing else moves (T-779), on a board whose
        // branches land through pull requests (T-810).
        if let Some(base) = mesimon_daemon::worktree::default_branch(repo).ok().filter(|_| prs) {
            let local = mesimon_daemon::worktree::branch_tip(repo, &base);
            if !local.is_empty() {
                let cut = mesimon_daemon::worktree::cut_point(repo, &base, &local);
                if let Some(words) = mesimon_daemon::worktree::cut_words(&base, &cut) {
                    line.push_str("; ");
                    line.push_str(&words);
                }
            }
        }
        records.push(rec(Level::Ok, "branch", line));
    }
    // Which ref a ticket's branch is judged merged against (T-267). A PR
    // squashed on a forge lands on the remote-tracking ref and on nothing
    // else until you pull, so the answer is worth printing beside the fetch.
    if let Ok(base) = mesimon_daemon::worktree::default_branch(repo) {
        let (word, advice) = match mesimon_daemon::worktree::upstream_base(repo, &base) {
            Some(up) => (
                format!("{base}, or {up} once fetched"),
                "A worktree branch reads merged when its work is on either one: its tip an \
                 ancestor, or its patch already there under a squash or a rebase-merge. A \
                 fetch is what makes a merge someone else made visible.",
            ),
            None => (
                format!("{base} (no remote-tracking ref)"),
                "A worktree branch reads merged when its work is on it: its tip an ancestor, \
                 or its patch already there under a local squash merge.",
            ),
        };
        records.push(rec(Level::Ok, "merge base", word).advice(advice));
        records.push(if prs {
            rec(Level::Ok, "merge into", "pull requests - a worktree branch lands through its PR, merged on the forge")
                .advice("The board reads each ticket's pull requests through the forge's CLI, and the merge train and m fast-forward no worktree branch: the merge train asks a rebase only where the forge reports a conflict. Settings > Behaviour > Merge into sets main.")
        } else {
            rec(Level::Ok, "merge into", format!("main - the merge train and m fast-forward a worktree branch into {base}"))
                .advice("No forge is read on this board. Settings > Behaviour > Merge into sets pull requests, where a branch lands through its PR and the board reads GitHub or GitLab.")
        });
        if prs {
            records.push(reviewed_prs(scalars.reviewed_prs));
        }
        // Which CLI would read this repository's pull requests (T-739): a
        // stat of PATH, and the CLI's own `auth status` for the host the
        // remote reaches, an `~/.ssh/config` alias resolved (T-800) — the
        // one question the board's probe asks, so this line says what the
        // board will find.
        if let Some(remote) = mesimon_daemon::forge::remote_of(repo, &base).filter(|_| prs) {
            use mesimon_core::forge::Forge;
            let clis: Vec<mesimon_daemon::forge::Cli> = remote
                .candidates()
                .iter()
                .filter_map(|f| mesimon_daemon::forge::find_cli(*f, None))
                .collect();
            let name = |c: &mesimon_daemon::forge::Cli| {
                c.bin.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            };
            let found: Vec<String> = clis.iter().map(name).collect();
            let mut refusals: Vec<String> = Vec::new();
            let signed =
                clis.iter().any(|c| match mesimon_daemon::forge::signed_in(c, &remote.host) {
                    Ok(()) => true,
                    Err(why) => {
                        refusals.push(format!("{}: {why}", name(c)));
                        false
                    }
                });
            // The advisory row's own words (T-810): on a board that merges
            // through pull requests a host nothing reads is trouble.
            if found.is_empty() {
                let words = mesimon_core::forge::missing_trouble(&remote.host, remote.candidates());
                records.push(rec(Level::Warn, "forge", words).advice(
                    "This board merges through pull requests, and reads them only through the \
                     forge's CLI, signed in: it reads none for this repository until one is.",
                ));
            } else if !signed {
                // ASCII, as every doctor line is: gh marks its refusal with
                // a glyph.
                let why: String = refusals
                    .join("; ")
                    .chars()
                    .filter(char::is_ascii)
                    .collect::<String>()
                    .trim()
                    .to_string();
                let forge = clis.first().map_or(Forge::GitHub, |c| c.forge);
                records.push(
                    rec(
                        Level::Warn,
                        "forge",
                        mesimon_core::forge::sign_in_trouble(forge, &remote.host, &why),
                    )
                    .advice(
                        "The board reads pull requests only through a CLI signed in to the host, \
                         so it reads none for this repository until one is.",
                    ),
                );
            } else {
                records.push(
                    rec(
                        Level::Ok,
                        "forge",
                        format!("{} reads {} ({})", found.join(" or "), remote.host, remote.path),
                    )
                    .advice(
                        "Pull requests the signed-in account opened from a ticket's worktree show \
                             on the ticket and its card; a sign-in failure shows on the board's \
                             advisory row.",
                    ),
                );
            }
        }
    }
    // A repo on the Windows drive reaches git through WSL's 9p bridge, where
    // every operation is many times slower — and worktrees, the diff viewer
    // and the merge flow shell out to git constantly. Only WSL mounts drives
    // under /mnt/<letter>, so the path is the whole test.
    if is_wsl() && repo.starts_with("/mnt") {
        records.push(
            rec(Level::Warn, "repo", format!("{} is on a Windows drive", redact(&repo.display().to_string(), verbose)))
                .advice("Keep the repo in the Linux filesystem (under ~): git across the WSL boundary is an order of magnitude slower, and mesimon shells out to it for worktrees, diffs and merges."),
        );
    }
    Section { name: "git", records }
}

/// Use agy's observed login screen. Its files may coexist with keyring or
/// Cloud credentials, and launching agy to check would write to its home.
fn agy_waits_for_sign_in(sock: &Path) -> bool {
    use mesimon_core::command::{Command, Envelope, Response};
    let request =
        Envelope { principal: mesimon_core::Principal::Local, command: Command::Snapshot };
    let timeout = Some(std::time::Duration::from_secs(2));
    matches!(mesimon_daemon::oneshot::one_shot(sock, &request, timeout, timeout),
        Ok(Response::Board { board, .. }) if board.sessions.iter().any(|s| s.on_agy_sign_in()))
}

/// One-shot Hello over `orch.sock`. Deliberately not the TUI's client: doctor
/// must never spawn a daemon, restart one, or change anything it is reporting
/// on. If nothing is listening, that is the finding.
fn daemon_hello(sock: &Path) -> Option<(u32, u32, String)> {
    let env = mesimon_core::command::Envelope {
        principal: mesimon_core::Principal::Local,
        command: mesimon_core::command::Command::Hello {
            version: mesimon_core::command::PROTOCOL_VERSION,
            client: format!("mesimon-doctor/{}", env!("CARGO_PKG_VERSION")),
        },
    };
    let read = Some(std::time::Duration::from_secs(2));
    match mesimon_daemon::oneshot::one_shot(sock, &env, None, read).ok()? {
        mesimon_core::command::Response::Hello { version, daemon_pid, build, .. } => {
            Some((version, daemon_pid, build))
        }
        _ => None,
    }
}

fn daemon(repo: &Path, verbose: bool) -> Section {
    let mut records = Vec::new();
    let paths = match mesimon_daemon::Paths::for_repo(repo) {
        Ok(p) => p,
        Err(e) => {
            records.push(rec(Level::Fail, "paths", format!("{e}")));
            return Section { name: "daemon", records };
        }
    };
    records.push(rec(Level::Note, "project key", paths.proj16.clone()));
    records.push(rec(
        Level::Note,
        "state dir",
        redact(&paths.state_dir.display().to_string(), verbose),
    ));
    // The daemon's journal (2026-09-05): what the process did — started,
    // stopping and why, slow writer turns. The last stop is the one question
    // a restarted board asks of the daemon before it.
    let log = paths.daemon_log();
    let last_stop = mesimon_daemon::journal::Journal::last_stop(&log)
        .map_or_else(|| "no stop recorded".to_string(), |l| format!("last stop: {l}"));
    records.push(rec(
        Level::Note,
        "daemon log",
        format!("{} ∙ {last_stop}", redact(&log.display().to_string(), verbose)),
    ));
    // The writer turns that outlasted a second in the last day (T-856): a
    // board that waited on the daemon — `daemon slow` in its status row —
    // waited on one of these, and the line names the stage.
    let day_ago = mesimon_core::clock::now_ms().saturating_sub(24 * 3600 * 1000);
    let slow = mesimon_daemon::journal::Journal::slow_turns(&log, day_ago, 3);
    if slow.is_empty() {
        records.push(rec(Level::Ok, "slow turns", "none in the last 24 h"));
    } else {
        let lines: Vec<String> = slow.iter().map(|t| t.words()).collect();
        records.push(
            rec(
                Level::Warn,
                "slow turns",
                format!("last 24 h, newest first: {}", lines.join(" ∙∙ ")),
            )
            .advice(
                "Each is a writer turn past 1 s; the board waits on it and reads `daemon slow`. \
                     The stage named is where the time went; the journal has every line.",
            ),
        );
    }

    match daemon_hello(&paths.orch_sock()) {
        None => records.push(rec(Level::Ok, "daemon", "not running (starts with the board)")),
        Some((proto, pid, build)) => {
            records.push(rec(
                Level::Ok,
                "daemon",
                format!("running (pid {pid}, protocol {proto})"),
            ));
            let ours = env!("CARGO_PKG_VERSION");
            records.push(if build.is_empty() {
                rec(Level::Warn, "daemon build", "too old to report its version").advice(
                    "Open the board once: a newer client restarts a stale daemon by itself.",
                )
            } else if build == ours {
                rec(Level::Ok, "daemon build", build)
            } else {
                rec(Level::Warn, "daemon build", format!("{build}, this binary is {ours}"))
                    .advice("Open the board: a newer client restarts a stale daemon by itself.")
            });
        }
    }

    // Quarantined state files: the standing condition behind a board notice.
    let mut quarantined = Vec::new();
    for dir in [paths.state_dir.clone(), paths.board_dir.join("board")] {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.contains(".quarantine-") {
                    quarantined.push(e.path().display().to_string());
                }
            }
        }
    }
    records.push(if quarantined.is_empty() {
        rec(Level::Ok, "state files", "all readable")
    } else {
        rec(
            Level::Warn,
            "state files",
            format!("{} file(s) mesimon could not read", quarantined.len()),
        )
        .advice(format!(
            "The originals are preserved and mesimon started from a default. Inspect, then delete when you are done: {}",
            quarantined.iter().map(|p| redact_cmd(p)).collect::<Vec<_>>().join("  ")
        ))
    });
    records.push(archived_trees(&paths));
    Section { name: "daemon", records }
}

/// How long `archived_trees` walks for a size before it settles for a floor.
const TREE_SIZE_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// The worktrees of archived tickets still on disk (T-481): the number that
/// would have said "126 GB" weeks before the disk filled. An archived
/// ticket's tree stays while its work has not landed, which is what keeps
/// the archive reversible, and the daemon tears it down once it has — so a
/// merged one still standing is a WARN, a reclaim that never reached it.
/// Shown as `ok` otherwise, never as a note: a note is hidden without
/// `--verbose`, and the size is the point.
fn archived_trees(paths: &mesimon_daemon::Paths) -> Record {
    use mesimon_daemon::worktree;
    let archived = mesimon_daemon::store::read_archived(paths);
    let bindings = match worktree::load_bindings(paths) {
        Ok(b) => b,
        Err(e) => return rec(Level::Warn, "archived trees", format!("unreadable: {e}")),
    };
    let standing: Vec<&worktree::Binding> = bindings
        .iter()
        .filter(|(id, b)| archived.contains(id) && b.path.is_dir())
        .map(|(_, b)| b)
        .collect();
    if standing.is_empty() {
        return rec(Level::Ok, "archived trees", "none on disk");
    }
    let repo = &paths.repo_root;
    let base = worktree::default_branch(repo).unwrap_or_default();
    let merged = standing
        .iter()
        .filter(|b| {
            !b.branch.is_empty()
                && b.legs(repo, &base)
                    .iter()
                    .all(|l| !l.base.is_empty() && worktree::is_merged(&l.repo, &b.branch, &l.base))
        })
        .count();
    let deadline = std::time::Instant::now() + TREE_SIZE_BUDGET;
    let mut bytes = 0;
    let mut whole = true;
    for b in &standing {
        whole &= mesimon_daemon::resources::tree_bytes(&b.path, Some(deadline), &mut bytes);
    }
    let value = format!(
        "{} on disk, {}{}, {merged} merged",
        standing.len(),
        if whole { "" } else { "at least " },
        gib(bytes)
    );
    if merged == 0 {
        return rec(Level::Ok, "archived trees", value);
    }
    rec(Level::Warn, "archived trees", value).advice(
        "An archived ticket whose work is on the base branch should not keep its worktree: \
         the daemon tears these down when it starts and each time it samples the worktrees. \
         Open the board, since a daemon older than this build restarts itself, then run \
         doctor again. One whose ticket has its terminal open waits for that terminal to \
         close. If the rest stay, `pkill -f \"mesimon daemon\"` stops the daemon (sessions \
         survive it) and the next board starts a fresh one.",
    )
}

fn gib(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    let mib = bytes as f64 / MIB;
    if mib < 1024.0 {
        format!("{mib:.0} MiB")
    } else {
        format!("{:.1} GiB", mib / 1024.0)
    }
}

/// `mesimon doctor --mcp` — everything mesimon adds to a spawned session's
/// model input, printed verbatim.
///
/// This is the P1-printable half of the promise the README makes. mesimon does
/// not write these tools into any config file, so the only way to read what an
/// agent will actually be handed is to ask mesimon to print it — and it prints
/// the real bytes, generated by the same function the spawner calls, not a
/// description of them.
fn render_mcp(repo: &std::path::Path) -> Result<String> {
    use mesimon_core::mcp;
    use std::fmt::Write as _;

    let paths = mesimon_daemon::Paths::for_repo(repo)?;
    let bin = mesimon_daemon::hook_settings::mesimon_bin();
    // A fixed nil uuid: the real blob differs only in the session id, and a
    // fresh one on every run would make this output impossible to diff.
    let config = mesimon_daemon::hook_settings::mcp_config(
        &paths,
        &bin,
        uuid::Uuid::nil(),
        mesimon_core::board::AgentTools::Full,
    );

    let mut out = String::new();
    writeln!(out, "Mesimon MCP launch configuration (when agent tools are enabled)")?;
    writeln!(out, "Claude Code:")?;
    writeln!(out, "  --mcp-config '{config}'")?;
    writeln!(
        out,
        "  --allowedTools {}",
        mcp::allowed_tool_names(mesimon_core::board::AgentTools::Full).join(",")
    )?;
    writeln!(out, "Codex app-server and native TUI:")?;
    writeln!(out, "  -c '{}'", mesimon_daemon::agents::codex::mcp_config_flag(&config))?;
    let agy_root = paths.state_dir.join("agy");
    writeln!(out, "agy:")?;
    writeln!(
        out,
        "  --add-dir {}/<session> --settings {}/<session>.json",
        agy_root.display(),
        agy_root.display()
    )?;
    writeln!(
        out,
        "  writes {}/<session>/.agents/mcp_config.json and permissions.allow: [\"mcp({}/*)\"]",
        agy_root.display(),
        mcp::SERVER_NAME
    )?;
    writeln!(out)?;
    writeln!(out, "  --strict-mcp-config is NOT passed: your own MCP servers still load.")?;
    writeln!(out, "  Claude Code's --allowedTools pre-approves read tools. Writers still prompt on the hooks road.")?;
    writeln!(out, "  <session> above is the per-session uuid; nothing else varies.")?;
    writeln!(out, "Claude Code 2.1.287 and newer, with mesimon's mod (see `claude road`):")?;
    writeln!(out, "  no --mcp-config and no --allowedTools. The mod registers the same tools,")?;
    writeln!(out, "  by the same names, descriptions and input schemas, from")?;
    writeln!(out, "  `mesimon mcp --list --tools <tier>`, and serves each call through")?;
    writeln!(out, "  `mesimon mcp --call`. Claude Code asks no permission for a tool a mod")?;
    writeln!(out, "  registers, in any mode: mesimon checks the tier and the ticket at every")?;
    writeln!(out, "  call, which is the same check the MCP server's calls get.")?;
    writeln!(out)?;

    writeln!(out, "what the model sees ({} tools)", mcp::tools().len())?;
    let mut total = 0usize;
    for t in mcp::tools() {
        let bytes = serde_json::to_string(&t)?.len();
        total += bytes;
        writeln!(
            out,
            "  mcp__{}__{}  ({bytes} bytes)",
            mcp::SERVER_NAME,
            t["name"].as_str().unwrap_or("")
        )?;
        for line in wrap(t["description"].as_str().unwrap_or(""), 70) {
            writeln!(out, "      {line}")?;
        }
    }
    writeln!(out)?;
    writeln!(out, "  {total} serialized bytes in the complete tools/list response.")?;
    let registered: usize = mcp::registered_for(mesimon_core::board::AgentTools::Full)
        .iter()
        .map(|t| serde_json::to_string(t).map(|s| s.len()).unwrap_or(0))
        .sum();
    writeln!(
        out,
        "  {registered} bytes registered by the mod (the same, less each readOnlyHint)."
    )?;
    writeln!(out, "  Native providers decide when tool definitions enter model context.")?;
    writeln!(out)?;

    writeln!(out, "what mesimon does NOT send")?;
    writeln!(out, "  initialize.instructions   (empty)      the largest injection surface")?;
    writeln!(
        out,
        "  skills/list               -32601       registers SKILL.md into the system prompt"
    )?;
    writeln!(out, "  server/discover           -32601")?;
    writeln!(out, "  resources, prompts        not declared")?;
    writeln!(out, "  MCP initialization adds no system prompt, reminders, or prompt templates.")?;
    writeln!(out)?;
    writeln!(out, "optional agent brief (a separate opt-in setting)")?;
    writeln!(out, "  {}", mesimon_core::brief::TEXT)?;
    writeln!(out, "  Claude Code appends this context; Codex and agy use a SessionStart hook.")?;
    writeln!(out, "  Pressing w on the board answers Codex's hook screen and trusts all the hooks Codex lists.")?;
    writeln!(out)?;

    writeln!(out, "what an agent may ask for")?;
    writeln!(out, "  The definitions above are complete and come from the same registry returned")?;
    writeln!(out, "  by tools/list. Ticket-scoped operations stay bound to the caller's ticket;")?;
    writeln!(out, "  a newly filed ticket starts no session. Notes are markdown files under")?;
    writeln!(out, "  .mesimon/, which the write gate below refuses, so a tool is the one road an")?;
    writeln!(out, "  agent has to them.")?;
    writeln!(out, "  There is no tool, at any tier, to spawn or kill a session, delete or")?;
    writeln!(out, "  archive or rename a ticket, merge a branch, or read a session, a")?;
    writeln!(out, "  transcript or a cost. The daemon refuses those commands outright.")?;
    writeln!(out)?;

    writeln!(out, "what the write gate refuses")?;
    writeln!(
        out,
        "  Claude Edit / Write / NotebookEdit; Codex apply_patch sources and destinations;"
    )?;
    writeln!(
        out,
        "  agy structured file writes (write_to_file, write_file, replace_file_content,"
    )?;
    writeln!(out, "  multi_replace_file_content, edit_file, sed_file, notebook_edit) under:")?;
    writeln!(out, "    {}", paths.board_dir.display())?;
    writeln!(out, "    {}", paths.state_dir.display())?;
    writeln!(
        out,
        "    {}   (global CROWN.md, tiers, links, team/device.toml)",
        paths.gate_root().display()
    )?;
    writeln!(out, "  except this board's worktrees, the agent's own:")?;
    writeln!(out, "    {}", paths.worktrees_root().display())?;
    writeln!(
        out,
        "  Bash and agy run_command are NOT hooked: `sed -i` into those paths still works."
    )?;
    writeln!(out, "  The tiers govern mesimon's tools and its structured writes, not your shell.")?;
    writeln!(out)?;

    writeln!(out, "files mesimon writes for any of this")?;
    writeln!(out, "  {}/<session>.json   the hook settings (0600)", paths.hooks_dir().display())?;
    writeln!(
        out,
        "  {}/   mesimon's mod under the mod road (0700/0600; Claude Code adds types/ and tsconfig.json there), its probe.json and road.json",
        paths.mod_root().display()
    )?;
    writeln!(
        out,
        "  {}/<session>.codex.json   Codex runtime configuration (0600)",
        paths.hooks_dir().display()
    )?;
    writeln!(
        out,
        "  {}/<session>/.agents/hooks.json   agy lifecycle and write-gate hooks (0600; mcp_config.json beside it when agent tools are on)",
        agy_root.display()
    )?;
    writeln!(out, "  {}/<session>.json   agy session settings (0600)", agy_root.display())?;
    writeln!(out, "  Codex sockets, observation snapshots, and previews use Mesimon's private runtime directory.")?;
    writeln!(
        out,
        "  No user .mcp.json, ~/.claude.json, settings.local.json, Codex config, ~/.gemini/,"
    )?;
    writeln!(out, "  hook trust, or plugin marketplace is rewritten. Doctor itself writes none of these files.")?;
    Ok(out)
}

fn print_mcp(repo: &std::path::Path) -> Result<()> {
    print!("{}", render_mcp(repo)?);
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    if args.iter().any(|a| a == "--mcp") {
        return print_mcp(&std::env::current_dir()?);
    }
    let verbose = args.iter().any(|a| a == "--verbose" || a == "-v");
    let wanted: Vec<&str> =
        args.iter().filter(|a| !a.starts_with('-')).map(|s| s.as_str()).collect();
    let repo = std::env::current_dir()?;

    let all = vec![
        environment(&repo, verbose),
        install(verbose),
        multiplexer(&repo, verbose),
        agents(&repo, verbose),
        git_section(&repo, verbose),
        daemon(&repo, verbose),
    ];
    let names: Vec<&str> = all.iter().map(|s| s.name).collect();
    for w in &wanted {
        if !names.contains(w) {
            eprintln!("unknown section: {w}\nsections: {}", names.join(" "));
            std::process::exit(2);
        }
    }
    let sections: Vec<Section> =
        all.into_iter().filter(|s| wanted.is_empty() || wanted.contains(&s.name)).collect();

    print!("{}", render(&sections, verbose));
    let fails: usize = sections.iter().map(|s| count(s, Level::Fail)).sum();
    // 16 §8.2: 0 clean or warnings only, 1 any FAIL, 2 doctor itself failed.
    if fails > 0 {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    /// The private server line (T-690): the three states, and a kill line
    /// every piece of which sits inside doctor's measure, so `wrap` passes
    /// it through and it pastes as one command.
    #[test]
    fn the_private_server_line_names_the_cut_off_and_its_repairs() {
        use super::*;
        use mesimon_backend_tmux::Access;
        let home = std::env::var("HOME").unwrap();
        let bin = std::path::PathBuf::from(format!("{home}/.local/bin/mesimon-tmux"));
        let sock = Path::new("/tmp/mesimon-501/0123456789abcdef/tmux.sock");
        let cmd = "$HOME/.local/bin/mesimon-tmux \\\n  -S /tmp/mesimon-501/0123456789abcdef/tmux.sock \\\n  kill-server";
        let unknown = Answers::Unknown;
        let r = private_server(&Access::NoServer, None, &unknown, &bin, sock);
        assert!(r.level == Level::Note && r.value.contains("not running"), "{}", r.value);
        let r = private_server(&Access::Readable, Some(42), &unknown, &bin, sock);
        assert!(r.level == Level::Ok, "{}", r.value);
        assert_eq!(r.value, "running (pid 42), reads the checkout");
        // Who it answers to, a week ahead of the cut-off: itself is the
        // fixed state; a live app gets the way there; a quit app is a WARN.
        let r = private_server(&Access::Readable, Some(42), &Answers::Itself, &bin, sock);
        assert_eq!(r.value, "running (pid 42), answers for itself, reads the checkout");
        assert!(r.level == Level::Ok && r.advice.is_none());
        let to = Answers::To(50177, "iTerm2".into());
        let r = private_server(&Access::Readable, Some(42), &to, &bin, sock);
        assert_eq!(r.value, "running (pid 42), reads the checkout ∙ answers to iTerm2");
        assert!(r.level == Level::Ok);
        let advice = r.advice.unwrap();
        assert!(advice.contains("iTerm2 (pid 50177)") && advice.contains(cmd), "{advice}");
        let r = private_server(&Access::Readable, Some(42), &Answers::Gone(50177), &bin, sock);
        assert!(r.level == Level::Warn, "{}", r.value);
        assert!(r.value.contains("answers to a process that has quit (pid 50177)"), "{}", r.value);
        assert!(r.advice.unwrap().contains(cmd));
        let r =
            private_server(&Access::Denied("parse error".into()), Some(42), &unknown, &bin, sock);
        assert!(r.level == Level::Warn, "another refusal is not the cut-off");
        assert!(!r.advice.unwrap().contains("Restart the private tmux server"));
        let r = private_server(
            &Access::Denied("Operation not permitted".into()),
            Some(42),
            &unknown,
            &bin,
            sock,
        );
        assert!(r.level == Level::Fail);
        assert_eq!(r.value, "running (pid 42), cannot read the checkout: Operation not permitted");
        let advice = r.advice.unwrap();
        assert!(advice.contains("`Restart the private tmux server` from the Esc menu"), "{advice}");
        assert!(advice.contains("whether mesimon-tmux may access"), "{advice}");
        assert!(advice.contains(cmd), "{advice}");
        let lines = wrap(&advice, 58);
        for piece in cmd.split('\n') {
            assert!(
                lines.iter().any(|l| l == piece),
                "{piece:?} was reflowed:\n{}",
                lines.join("\n")
            );
        }
    }

    use super::wrap;

    /// T-588: the road line says which road the last Claude launch got and
    /// why, in the probe's own words, and names no settings row.
    #[test]
    fn the_road_line_says_which_road_and_why() {
        use mesimon_core::road::Road;
        use mesimon_daemon::modroad::{write_verdict, RoadVerdict, Source};
        let dir = std::env::temp_dir().join(format!("msmn-doctor-road-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut paths = mesimon_daemon::Paths::for_repo(&dir).unwrap();
        paths.state_dir = dir.join("state");
        let none = super::claude_road(&paths);
        assert_eq!(none.value, "auto ∙ no Claude launch yet");
        assert!(!none.advice.as_deref().unwrap_or_default().contains("Settings"));
        let line = |road, setting: &str, source, probe: Option<&str>| {
            let verdict = RoadVerdict {
                road,
                setting: setting.into(),
                source,
                probe: probe.map(Into::into),
                lay_error: None,
                fallback: false,
                mods_off: false,
                native_compaction: None,
            };
            write_verdict(&paths, &verdict);
            super::claude_road(&paths).value
        };
        let auto = Source::Default;
        assert_eq!(
            line(Road::Mod, "auto", auto, Some("claude 2.1.287, the mod validated")),
            "mod ∙ claude 2.1.287, the mod validated"
        );
        assert_eq!(
            line(Road::Hooks, "auto", auto, Some("claude 2.1.280 is older than 2.1.287")),
            "hooks ∙ claude 2.1.280 is older than 2.1.287"
        );
        assert_eq!(
            line(
                Road::Hooks,
                "auto",
                auto,
                Some("claude plugin validate failed on 2.1.290: hooks: no such event")
            ),
            "hooks ∙ claude plugin validate failed on 2.1.290: hooks: no such event"
        );
        assert_eq!(
            line(Road::Hooks, "hooks", Source::Seam, None),
            "hooks ∙ MESIMON_CLAUDE_ROAD=hooks"
        );
        // T-598: Claude Code turned mods off. The line says so in the
        // verdict's words, and the advice asks nothing of the person.
        let off =
            "claude 2.1.288: mods are off in this Claude Code (seen 02:00); the hook set is used";
        write_verdict(
            &paths,
            &RoadVerdict {
                road: Road::Hooks,
                setting: "auto".into(),
                source: auto,
                probe: Some(off.into()),
                lay_error: None,
                fallback: true,
                mods_off: true,
                native_compaction: None,
            },
        );
        let r = super::claude_road(&paths);
        assert_eq!(r.value, format!("hooks ∙ {off}"));
        assert!(matches!(r.level, super::Level::Ok), "nothing to fix");
        let advice = r.advice.unwrap_or_default();
        assert!(advice.starts_with("Nothing is needed from you"), "{advice}");
        // T-650: a Team or Enterprise account keeps the hook events from the
        // mod. The same flag, the verdict's own words, the same advice.
        let deaf = "claude 2.1.289: hook events do not reach the mod in this Claude Code (seen 11:44; an enterprise account); the plugin reports from its own events, with one hook for permissions";
        write_verdict(
            &paths,
            &RoadVerdict {
                road: Road::Mod,
                setting: "auto".into(),
                source: auto,
                probe: Some(deaf.into()),
                lay_error: None,
                fallback: true,
                mods_off: true,
                native_compaction: None,
            },
        );
        let r = super::claude_road(&paths);
        assert_eq!(r.value, format!("mod ∙ {deaf}"));
        assert!(matches!(r.level, super::Level::Ok), "nothing to fix");
        let advice = r.advice.unwrap_or_default();
        assert!(advice.starts_with("Nothing is needed from you"), "{advice}");
        assert!(advice.contains("Team or Enterprise"), "{advice}");
        assert!(!advice.contains("compaction"), "2.1.289 hears every compaction: {advice}");
        // T-1069: from 2.1.299 compaction is kept from the mod too. The line
        // says so as a warning naming what the board then cannot do around
        // an automatic one, and no longer that nothing is needed; a release
        // not read is said to be unknown, never heard.
        use mesimon_core::road::NativeCompaction;
        let native = |version: &str, compaction| {
            let probe = format!("claude {version}: hook events do not reach the mod in this Claude Code (seen 11:44; managed settings on this machine); the plugin reports from its own events, with one hook for permissions");
            write_verdict(
                &paths,
                &RoadVerdict {
                    road: Road::Mod,
                    setting: "auto".into(),
                    source: auto,
                    probe: Some(probe.clone()),
                    lay_error: None,
                    fallback: true,
                    mods_off: true,
                    native_compaction: Some(compaction),
                },
            );
            (probe, super::claude_road(&paths))
        };
        let (probe, r) = native("2.1.312", NativeCompaction::PassedOver);
        assert_eq!(r.value, format!("mod ∙ {probe} ∙ compactions unseen"));
        assert!(matches!(r.level, super::Level::Warn), "a degraded road is no ok");
        let advice = r.advice.unwrap_or_default();
        assert!(!advice.contains("Nothing is needed"), "{advice}");
        assert!(advice.contains("keeps compaction from a person's plugins too, so no compaction is seen, automatic or a /compact typed in the session or sent from the board"), "{advice}");
        for consequence in [
            "the session's card keeps the state it had",
            "auto-park may put the session to sleep",
            "a crown is not given the board's rules again",
            "No setting in mesimon changes",
        ] {
            assert!(advice.contains(consequence), "{consequence}: {advice}");
        }
        assert!(!advice.contains("all of that holds"), "no list read both ways: {advice}");
        for cause in ["server error", "server_error", "interrupted"] {
            assert!(!advice.contains(cause), "no word on a failure's cause: {advice}");
        }
        let (probe, r) = native("2.1.313", NativeCompaction::Unread);
        assert_eq!(r.value, format!("mod ∙ {probe} ∙ compaction coverage unknown"));
        assert!(matches!(r.level, super::Level::Warn));
        let advice = r.advice.unwrap_or_default();
        assert!(
            advice.contains("is not known: 2.1.287 to 2.1.296 do not, 2.1.299 to 2.1.312 do"),
            "{advice}"
        );
        assert!(advice.contains("If it does, no compaction is seen"), "{advice}");
        assert!(
            !advice.contains("still seen"),
            "T-1297: a typed /compact is not seen there: {advice}"
        );
        assert!(
            !advice.contains("held back"),
            "T-1297: no road holds words for a compaction: {advice}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-584: the tiers line names each tier with the person's words on when
    /// to use it, a board's version with the board's words.
    #[test]
    fn the_tiers_line_carries_each_tiers_words() {
        use mesimon_core::board::{AgentProvider, Board};
        use mesimon_core::tier::{Book, Effort, MachineTiers, Tier};
        let tier = |id: &str, name: &str, description: &str| Tier {
            id: id.into(),
            name: name.into(),
            provider: AgentProvider::ClaudeCode,
            model: String::new(),
            effort: Effort::Default,
            description: description.into(),
        };
        let none = MachineTiers::default();
        assert_eq!(super::tiers_line(&Book::new(&none, &Board::default())), None);
        let machine = MachineTiers {
            default_tier: None,
            tiers: vec![tier("A", "quick", "docs, renames"), tier("B", "deep", "refactors")],
        };
        let board = Board {
            tiers: vec![tier("B", "deep", "the daemon's writer"), tier("C", "plain", "")],
            ..Board::default()
        };
        assert_eq!(
            super::tiers_line(&Book::new(&machine, &board)).as_deref(),
            Some("quick (docs, renames) ∙ deep (the daemon's writer) ∙ plain")
        );
    }

    /// T-712: and the crown's watch switch.
    #[test]
    fn the_crown_watches_line_names_the_row() {
        let off = super::crown_watches(false);
        assert_eq!(off.label, "crown watches");
        assert!(off.value.starts_with("off - "), "{}", off.value);
        let on = super::crown_watches(true);
        assert!(on.value.starts_with("on - "), "{}", on.value);
        for r in [off, on] {
            let advice = r.advice.unwrap();
            assert!(advice.contains("Settings > Agents > Crown watches tickets"), "{advice}");
        }
    }

    /// T-969: and the crown's two reads; T-973: and its samples.
    #[test]
    fn the_crown_reads_lines_name_their_rows() {
        for (line, label, row) in [
            (
                super::crown_context as fn(bool) -> super::Record,
                "crown reads context",
                "Settings > Crown > Reads context",
            ),
            (super::crown_cost, "crown reads cost", "Settings > Crown > Reads cost"),
            (super::crown_samples, "crown samples", "Settings > Crown > Samples agents"),
            (super::crown_proposes, "crown proposes setup", "Settings > Crown > Proposes setup"),
        ] {
            let off = line(false);
            assert_eq!(off.label, label);
            assert!(off.value.starts_with("off - "), "{}", off.value);
            let on = line(true);
            assert!(on.value.starts_with("on - "), "{}", on.value);
            for r in [off, on] {
                let advice = r.advice.unwrap();
                assert!(advice.contains(row), "{advice}");
            }
        }
    }

    /// T-1836: a proposal is approved or rejected whole; doctor never
    /// teaches a skip or an Apply.
    #[test]
    fn the_proposes_line_teaches_approve_or_reject_whole() {
        for r in [super::crown_proposes(true), super::crown_proposes(false)] {
            let all = format!("{} {}", r.value, r.advice.unwrap_or_default());
            assert!(all.contains("Approve"), "{all}");
            assert!(!all.contains("skip") && !all.contains("Apply"), "{all}");
        }
    }

    /// T-859: doctor prints the reviewed pull requests switch either way,
    /// naming the row.
    #[test]
    fn the_reviewed_prs_line_names_the_row() {
        let off = super::reviewed_prs(false);
        assert_eq!(off.label, "reviewed pull requests");
        assert!(off.value.starts_with("off - "), "{}", off.value);
        let on = super::reviewed_prs(true);
        assert!(on.value.starts_with("on - "), "{}", on.value);
        for r in [off, on] {
            let advice = r.advice.unwrap();
            assert!(advice.contains("Settings > Behaviour > Reviewed pull requests"), "{advice}");
        }
    }

    /// T-590: doctor prints the crown's archive switch either way, naming
    /// the row that turns it.
    #[test]
    fn the_crown_archives_line_names_the_row() {
        let off = super::crown_archives(false);
        assert_eq!(off.label, "crown archives");
        assert!(off.value.starts_with("off - "), "{}", off.value);
        let on = super::crown_archives(true);
        assert!(on.value.starts_with("on - "), "{}", on.value);
        for r in [off, on] {
            let advice = r.advice.unwrap();
            assert!(advice.contains("Settings > Agents > Crown archives tickets"), "{advice}");
        }
    }

    /// Advice that is meant to be pasted keeps its shape. `wrap` reflows
    /// prose that overruns and leaves everything else exactly as written,
    /// which is what lets a fix be a fix rather than a description of one.
    #[test]
    fn advice_keeps_the_lines_it_was_given() {
        let snippet = mesimon_core::claudemd::SNIPPET;
        let advice = format!("Add this:\n\n{snippet}");
        let out = wrap(&advice, 58);
        for line in snippet.lines() {
            assert!(out.iter().any(|l| l == line), "`{line}` was reflowed: {out:#?}");
        }
        // And prose still wraps.
        let long = "a ".repeat(60);
        assert!(wrap(&long, 58).len() > 1);
    }

    use super::*;

    /// The size walk counts what is under the root, and a budget already
    /// spent says the figure is a floor rather than pretending it is whole.
    #[test]
    fn tree_bytes_sums_a_tree_and_owns_up_to_a_spent_budget() {
        let dir = std::env::temp_dir().join(format!("msmn-doctor-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("target/debug")).unwrap();
        // Each file is synced before the walk (T-971): APFS's private size of
        // a file just written can read 0 for a moment while other writes run
        // (its blocks already say 64 KiB), and the walk takes that count.
        // 10 of 120 runs of this binary's tests read one 0; synced, 0 of 120.
        for (file, byte) in [("a.txt", b'a'), ("target/debug/b.o", b'b')] {
            let mut f = std::fs::File::create(dir.join(file)).unwrap();
            std::io::Write::write_all(&mut f, &[byte; 64 * 1024]).unwrap();
            f.sync_all().unwrap();
        }
        let later = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut total = 0;
        assert!(mesimon_daemon::resources::tree_bytes(&dir, Some(later), &mut total));
        assert!(total >= 128 * 1024, "both files counted: {total}");
        let mut floor = 0;
        let now = Some(std::time::Instant::now());
        assert!(
            !mesimon_daemon::resources::tree_bytes(&dir, now, &mut floor),
            "the budget ran out"
        );
        assert!(floor <= total);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(gib(3 * 1024 * 1024), "3 MiB");
        assert_eq!(gib(126 * 1024 * 1024 * 1024), "126.0 GiB");
    }

    #[test]
    fn missing_selected_provider_fails_without_requiring_both_installations() {
        let selected = provider_installation(
            AgentProvider::Codex,
            AgentProvider::Codex,
            "codex",
            None,
            None,
            &Usage::default(),
            false,
        );
        assert!(selected[0].level == Level::Fail);
        let other = provider_installation(
            AgentProvider::ClaudeCode,
            AgentProvider::Codex,
            "claude",
            None,
            None,
            &Usage::default(),
            false,
        );
        assert!(other[0].level == Level::Warn);
        assert!(other[0].value.contains("optional provider"));
        // agy's rows say agy (T-1234), never another provider's word.
        let agy = provider_installation(
            AgentProvider::Agy,
            AgentProvider::ClaudeCode,
            "agy",
            Some("/fixture/agy"),
            Some("1.5.9"),
            &Usage::default(),
            false,
        );
        let labels: Vec<&str> = agy.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["agy", "agy version"]);
    }

    #[test]
    fn sign_in_warning_needs_an_installed_provider_and_its_own_signed_out_result() {
        use mesimon_core::usage::Reading;
        let claude = |usage: &Usage, path: Option<&str>| {
            provider_installation(
                AgentProvider::ClaudeCode,
                AgentProvider::Codex,
                "claude",
                path,
                Some("2.1.353"),
                usage,
                false,
            )
        };
        let mut usage = Usage::default();
        usage.codex.failed(Problem::SignedOut, 1);
        let unchecked = |usage: &Usage| {
            let rows = claude(usage, Some("/bin/claude"));
            assert_eq!(rows[0].value, "/bin/claude ∙ sign-in not checked");
            assert!(rows[0].advice.as_ref().unwrap().contains("run claude, then /login"));
            assert!(rows.iter().all(|r| r.level == Level::Ok));
        };
        unchecked(&usage);
        for problem in [
            Problem::Missing,
            Problem::NoPlan,
            Problem::Unsupported,
            Problem::Failed("login".into()),
        ] {
            usage.claude.failed(problem, 2);
            unchecked(&usage);
        }
        usage.claude.failed(Problem::SignedOut, 3);
        let missing = claude(&usage, None);
        assert_eq!(missing.len(), 1);
        assert!(missing[0].value.contains("not found"));
        let rows = claude(&usage, Some("/bin/claude"));
        assert_eq!(rows[0].value, "/bin/claude");
        assert!(rows[0].advice.is_none());
        assert_eq!(rows[1].label, "claude sign-in");
        assert!(rows[1].level == Level::Warn);
        assert!(rows[1].advice.as_ref().unwrap().contains("run claude, then /login"));
        usage.claude.read(Reading { read_at_ms: 4, ..Default::default() });
        unchecked(&usage);
    }

    #[test]
    fn codex_evidence_uses_the_version_before_build_details_or_keeps_it_unknown() {
        let other = codex_evidence(Some("codex-cli 0.177.3 (build 4)"));
        assert!(other.level == Level::Warn);
        assert_eq!(other.value, "measured on 0.153.4; 0.177.3 not yet measured");
        let advice = other.advice.unwrap();
        assert!(advice.contains("starting, resume, sleep and wake, hooks, questions and plans"));
        assert!(advice.contains("mesimon state compatibility codex 0.153.4"));
        assert!(codex_evidence(Some("codex-cli (0.153.4), build 4")).level == Level::Ok);
        for version in [None, Some("   "), Some("codex-cli")] {
            let rows = provider_installation(
                AgentProvider::Codex,
                AgentProvider::Codex,
                "codex",
                Some("/bin/codex"),
                version,
                &Usage::default(),
                false,
            );
            let evidence = rows.iter().find(|r| r.label == "codex evidence").unwrap();
            assert!(evidence.level == Level::Warn);
            assert!(evidence.value.ends_with("installed version untested"));
            if version.is_none_or(|v| v.trim().is_empty()) {
                assert!(rows.iter().any(|r| r.label == "codex version" && r.level == Level::Warn));
            }
        }
    }

    #[test]
    fn codex_version_evidence_never_claims_full_acceptance() {
        let measured = provider_installation(
            AgentProvider::Codex,
            AgentProvider::Codex,
            "codex",
            Some("/fixture/codex"),
            Some("codex-cli 0.153.4"),
            &Usage::default(),
            false,
        );
        let evidence = measured.iter().find(|r| r.label == "codex evidence").unwrap();
        assert!(evidence.level == Level::Ok);
        assert!(evidence.advice.as_ref().unwrap().contains("not proof"));
        let unknown = provider_installation(
            AgentProvider::Codex,
            AgentProvider::Codex,
            "codex",
            Some("/fixture/codex"),
            Some("codex-cli 9.0.0"),
            &Usage::default(),
            false,
        );
        assert!(unknown.iter().any(|r| r.label == "codex evidence" && r.level == Level::Warn));
    }

    #[test]
    fn executable_override_is_a_path_not_shell_code() {
        let path = std::env::temp_dir()
            .join(format!("msmn-doctor-{}-tool $(false)", uuid::Uuid::new_v4()));
        std::fs::write(&path, "not executed").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(which(path.to_str().unwrap()), Some(path.display().to_string()));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(which(path.to_str().unwrap()), None);
        std::fs::remove_file(path).unwrap();
    }

    /// Two floors, read differently: 3.3 is where containment starts, 3.1 is
    /// where the conf parses at all. Every distro tmux today sits in or above
    /// the middle band, so the middle band must warn, never fail.
    #[test]
    fn the_tmux_floor_is_3_3_and_3_1_still_runs() {
        let new = tmux_verdict("tmux 3.6a");
        assert!(new.level == Level::Ok);
        assert!(new.value.contains(">= 3.3"), "{}", new.value);
        assert!(tmux_verdict("tmux 3.3a").level == Level::Ok, "3.3 is the floor, inclusive");

        let mid = tmux_verdict("tmux 3.2a");
        assert!(mid.level == Level::Warn, "runs, but unfiltered");
        assert!(mid.advice.as_deref().unwrap_or("").contains("allow-passthrough"));

        let old = tmux_verdict("tmux 3.0");
        assert!(old.level == Level::Warn);
        assert!(old.value.contains("3.1 floor"), "{}", old.value);
        assert!(tmux_verdict("tmux next-3.7").level == Level::Warn, "unreadable is not a pass");
    }

    /// The rule is 78 columns, always — including when the summary is empty.
    /// A mockup nobody checks drifts, so this is the check (16 §8).
    #[test]
    fn section_rule_is_78_columns() {
        for name in ["environment", "daemon", "git", "multiplexer", "install", "agents"] {
            let clean = section_rule(name, &[]);
            assert_eq!(clean.chars().count(), 78, "clean {name}: {clean:?}");
            let dirty =
                section_rule(name, &[rec(Level::Fail, "x", "y"), rec(Level::Warn, "a", "b")]);
            assert_eq!(dirty.chars().count(), 78, "dirty {name}: {dirty:?}");
        }
    }

    /// The `--mcp` page is the only place a user can read what an agent is
    /// actually handed, because mesimon writes it to no config file. It must
    /// name the flag, every tool, and the two things it deliberately omits.
    #[test]
    fn the_mcp_page_prints_the_real_surface() {
        let dir = std::env::temp_dir().join(format!("msmn-doctor-mcp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Rendering must not fail on a directory that is not a git repo: the
        // page describes what WOULD be injected, and a user asking "what does
        // this send" deserves an answer wherever they ask it.
        let rendered = render_mcp(&dir).unwrap();
        assert!(rendered.is_ascii(), "non-ascii in doctor --mcp:\n{rendered}");
        for needle in [
            "/agy/<session>/.agents/hooks.json",
            "/agy/<session>.json",
            "~/.gemini/",
            "write_to_file, write_file",
            "(global CROWN.md, tiers, links, team/device.toml)",
            "except this board's worktrees, the agent's own:",
        ] {
            assert!(rendered.contains(needle), "missing {needle:?} in:\n{rendered}");
        }
        // The gate's three roots and its exception, as the daemon passes them.
        let paths = mesimon_daemon::Paths::for_repo(&dir).unwrap();
        for root in
            [&paths.board_dir, &paths.state_dir, &paths.gate_root(), &paths.worktrees_root()]
        {
            assert!(
                rendered.contains(&format!("    {}", root.display())),
                "missing {} in:\n{rendered}",
                root.display()
            );
        }
        print_mcp(&dir).unwrap();
        for t in mesimon_core::mcp::tools() {
            let bytes = serde_json::to_string(&t).unwrap().len();
            assert!(bytes <= mesimon_core::mcp::tool_cap(t["name"].as_str().unwrap()));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ASCII only — this is the command people run when their terminal is
    /// misbehaving, and paste where the font is unknown.
    #[test]
    fn output_is_ascii_only() {
        let s = render(
            &[
                environment(std::path::Path::new("."), false),
                install(false),
                git_section(std::path::Path::new("."), false),
            ],
            false,
        );
        assert!(s.is_ascii(), "non-ascii in doctor output:\n{s}");
    }

    /// $HOME never appears in the default view.
    #[test]
    fn home_is_redacted_by_default() {
        let home = std::env::var("HOME").unwrap_or_default();
        if home.is_empty() {
            return;
        }
        let s = render(&[install(false), daemon(&std::env::current_dir().unwrap(), false)], false);
        assert!(!s.contains(&home), "raw $HOME leaked:\n{s}");
        assert!(!s.contains("PATH=\"~"), "a tilde in double quotes does not expand:\n{s}");
        assert!(redact(&format!("{home}/x"), false).starts_with('~'));
        assert!(redact(&format!("{home}/x"), true).starts_with(&home), "verbose keeps it");
    }

    #[test]
    fn recap_replays_each_finding_once_in_severity_then_section_order() {
        let sections = [
            Section {
                name: "first",
                records: vec![
                    rec(Level::Warn, "repeated", "first\nwarning").advice("fix it here"),
                    rec(Level::Ok, "healthy", "fine"),
                    rec(Level::Fail, "12345678901234567", "broken"),
                ],
            },
            Section {
                name: "second",
                records: vec![
                    rec(Level::Note, "extra", "detail"),
                    rec(Level::Warn, "repeated", "second warning"),
                    rec(Level::Fail, "crown proposes setup", "also broken"),
                ],
            },
        ];
        for verbose in [false, true] {
            let report = render(&sections, verbose);
            let (body, recap) = report.split_once("2 failures, 2 warnings:\n").unwrap();
            let expected = [
                "  FAIL  12345678901234567 broken",
                "  FAIL  crown proposes setup also broken",
                "  WARN  repeated         first warning",
                "  WARN  repeated         second warning",
            ];
            for line in expected {
                assert!(body.contains(line));
            }
            let (rows, hints) =
                recap.split_once("  advice for each is in its section above\n").unwrap();
            assert!(rows.lines().eq(expected), "{rows}");
            assert_eq!(report.matches("fix it here").count(), 1);
            assert_eq!(hints.is_empty(), verbose);
        }
        assert_eq!(rec(Level::Ok, "1234567890123456", "value").line().find("value"), Some(25));
    }

    #[test]
    fn recap_handles_clean_and_singular_totals() {
        let mut s = Section { name: "only", records: Vec::new() };
        assert!(render(std::slice::from_ref(&s), true).ends_with("0 failures, 0 warnings.\n"));
        s.records.push(rec(Level::Warn, "optional", "absent"));
        assert!(render(std::slice::from_ref(&s), true).contains("0 failures, 1 warning:\n"));
        s.records.push(rec(Level::Fail, "required", "absent"));
        assert!(render(&[s], true).contains("1 failure, 1 warning:\n"));
    }

    /// Notes are behind --verbose; warnings and failures never are.
    #[test]
    fn notes_are_verbose_only() {
        let s = Section {
            name: "install",
            records: vec![rec(Level::Note, "quiet", "hidden"), rec(Level::Warn, "loud", "shown")],
        };
        assert!(!render(std::slice::from_ref(&s), false).contains("hidden"));
        assert!(render(std::slice::from_ref(&s), false).contains("shown"));
        assert!(render(&[s], true).contains("hidden"));
    }
}
