//! The private server's tmux.conf — every line justified by docs/19 or a spike.

/// The button that leads the session bar (T-2162). `BACK_CLICK` counts its
/// cells, so the words and the click target change together.
pub const BACK_BUTTON: &str = " ← Back to Mesimon ";

/// Click the button, and only the button: the ticket's title beside it is
/// `StatusLeft` too, and a click or a drag's end there must not leave the
/// session. `e|<` compares numbers; a plain `<` compares strings, where
/// column 4 is not below 19.
const BACK_CLICK: &str = "#{e|<:#{mouse_x},19}";

/// The session option the board sets as it attaches (`handover::with_back_key`):
/// F12's name on the keyboard in front of the person, which this machine
/// cannot know over SSH.
pub const BACK_KEY_OPTION: &str = "@mesimon_back_key";

/// Every way back to the board: F12 and the button are the ones shown, and
/// `C-]` and `C-5` stay for hands that know them. Terminal.app can beep at
/// Ctrl+5 without sending a byte, and Ctrl+] arrives as Esc on Hebrew, so the
/// bar promises neither. One list for a fresh conf and a surviving server.
pub const BACK_BINDINGS: [&[&str]; 4] = [
    &["bind-key", "-n", "C-]", "detach-client"],
    &["bind-key", "-n", "C-5", "detach-client"],
    &["bind-key", "-n", "F12", "detach-client"],
    &["bind-key", "-n", "MouseDown1StatusLeft", "if-shell", "-F", BACK_CLICK, "detach-client"],
];

/// The bar under the button. Neutral on every theme: the one saturated
/// colour is the needs-you count's.
pub const STATUS_STYLE: &str = "fg=#A8A399,bg=#272B31";

/// What the bar opens with: the button, then its key. A board too old to
/// name the key gets the spelling that is right on any keyboard.
pub fn way_back() -> String {
    format!(
        "#[fg=#131417,bg=#E9E7E1,bold]{BACK_BUTTON}#[default]#[fg=#E9E7E1,bg=#3A3F47,bold] \
         #{{?{BACK_KEY_OPTION},#{{{BACK_KEY_OPTION}}},F12 (Mac fn+F12)}} #[default]"
    )
}

/// `ESC [ 27 ; 2 ; 13 ~` — Shift+Enter in the xterm modified-key form — as
/// `send-keys -H` spells it. The root-table `S-Enter` bind sends these bytes
/// to the focused pane, so under `extended-keys on` a pane that never asked
/// for modified keys (Codex) still tells Shift+Enter from Enter (T-488).
/// Terminal.app reports Shift+Enter as ESC CR (`M-Enter`), bound to these
/// same bytes. Rendered into the conf and replayed live by `TmuxBackend::set_status_left`.
pub const SHIFT_ENTER_HEX: &str = "1b 5b 32 37 3b 32 3b 31 33 7e";

/// Three lines per wheel event: faster for a physical wheel while remaining
/// smaller than tmux's default five-line step. Shared by fresh configs and
/// live-server upgrades. Keep pane selection and leave root-table mouse
/// forwarding to applications intact.
pub const SCROLL_BINDINGS: [(&str, &str, &str); 4] = [
    ("copy-mode", "WheelUpPane", "select-pane; send-keys -N 3 -X scroll-up"),
    ("copy-mode", "WheelDownPane", "select-pane; send-keys -N 3 -X scroll-down"),
    ("copy-mode-vi", "WheelUpPane", "select-pane; send-keys -N 3 -X scroll-up"),
    ("copy-mode-vi", "WheelDownPane", "select-pane; send-keys -N 3 -X scroll-down"),
];

/// `BACK_BINDINGS` as conf lines, each argument that needs it quoted.
fn back_bindings() -> String {
    let quote = |a: &&str| if a.contains('#') { format!("'{a}'") } else { a.to_string() };
    let line = |b: &&[&str]| b.iter().map(quote).collect::<Vec<_>>().join(" ");
    BACK_BINDINGS.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// The `status-position` word for a preference: tmux's own two values.
pub fn status_position(top: bool) -> &'static str {
    if top {
        "top"
    } else {
        "bottom"
    }
}

/// Render the conf. `pane_died_cmd` is the daemon's notify command (spike T-7:
/// the `pane-died` hook is the ONLY timely death signal — control mode is
/// silent on pane death); `None` renders the hook-less M1 conf (unit tests).
/// `status_top` is the Settings preference (T-264): where the status line
/// sits over an agent's pane. Rendered for FRESH servers and pushed live by
/// `TmuxBackend::set_status_position` for running ones.
pub fn render(pane_died_cmd: Option<&str>, status_top: bool) -> String {
    // Spike references: T-2 (update-environment), T-6 (extended-keys, focus-events),
    // T-7 (remain-on-exit + pane-died), T-10 (clipboard/passthrough containment).
    // C-5 needs its own bind: `extended-keys` (on or always) negotiates CSI-u with the
    // outer terminal, so Ctrl+5 arrives as a distinct key (CSI 53;5u), not the legacy
    // 0x1D alias docs/04 §2.14 rung 1b assumed.
    // `on`, not `always` (T-488): `always` hands every pane the modified-key
    // encodings whether it asked or not, and snacks.nvim's terminal probe reads
    // that as "tmux will leak our reply" and skips its tmux-side workaround —
    // so it sends XTVERSION through a passthrough, and tmux, which keeps only
    // the first XDA reply per client, types iTerm2's `ESC P >|iTerm2 …` into
    // the pane as M-P plus text. Under `on` a pane gets modified keys when it
    // asks (Claude Code and nvim send `CSI > 4;2 m`); Codex asks in kitty terms
    // tmux 3.6a does not honour, so Shift+Enter alone is bound in the root
    // table and sent as bytes, which reaches every pane the way `always` did.
    let mut conf =
        r##"# mesimon private tmux server — generated, do not edit (docs/19-tmux-backend-v01.md)
set -g prefix None
unbind-key -a
@BACK_BINDINGS@
bind-key -n S-Enter send-keys -H @SHIFT_ENTER_HEX@
bind-key -n M-Enter send-keys -H @SHIFT_ENTER_HEX@
set -g remain-on-exit on
set -g update-environment ""
set -g set-clipboard off
set -g allow-passthrough off
set -g extended-keys on
set -g focus-events on
set -g mouse on
set -g history-limit 50000
set -g window-size latest
set -g default-terminal "tmux-256color"
set -g escape-time 10
set -g status-style "@STATUS_STYLE@"
set -g status-left "@WAY_BACK@"
set -g status-left-length 120
set -g status-right ""
set -g status-position @STATUS_POSITION@
set -g window-status-format ""
set -g window-status-current-format ""
"##
        .replace("@BACK_BINDINGS@", &back_bindings())
        .replace("@STATUS_STYLE@", STATUS_STYLE)
        .replace("@WAY_BACK@", &way_back())
        .replace("@SHIFT_ENTER_HEX@", SHIFT_ENTER_HEX)
        .replace("@STATUS_POSITION@", status_position(status_top));
    for (table, key, command) in SCROLL_BINDINGS {
        conf.push_str(&format!("bind-key -T {table} {key} {{ {command} }}\n"));
    }
    for (table, key, pipe) in copy_pipe_bindings() {
        conf.push_str(&format!(
            "bind-key -T {table} {key} send-keys -X copy-pipe-and-cancel \"{pipe}\"\n"
        ));
    }
    if let Some(cmd) = pane_died_cmd {
        // Brace literal keeps the nested quoting sane (tmux ≥ 3.1).
        conf.push_str(&format!("set-hook -g pane-died {{ {cmd} }}\n"));
    }
    conf
}

/// The command tmux pipes a finished copy-mode selection into, reaching the
/// system clipboard WITHOUT `set-clipboard on` — T-10's OSC-52 containment
/// stays: inner apps still can't touch the clipboard, only tmux's own copy
/// does, via a local pipe. None on platforms without a known clipboard tool
/// (defaults keep the selection in tmux's buffer, as before).
///
/// macOS is `pbcopy`. Linux is decided at runtime by [`linux_clipboard`],
/// because which clipboard a Linux box has is not a compile-time fact: under
/// WSL it is Windows' own, on a desktop it is Wayland's or X's, on a server
/// there is none.
fn copy_pipe_cmd() -> Option<String> {
    if cfg!(target_os = "macos") {
        return Some("pbcopy".into());
    }
    if cfg!(target_os = "linux") {
        let kernel = std::fs::read_to_string("/proc/version").unwrap_or_default();
        return linux_clipboard(
            &kernel,
            std::env::var_os("WAYLAND_DISPLAY").is_some(),
            std::env::var_os("DISPLAY").is_some(),
            |name| {
                crate::which_on_path(name).or_else(|| {
                    // WSL puts the Windows System32 on PATH by default, but a
                    // user who turned that off still has the drive mounted.
                    let fixed = std::path::PathBuf::from("/mnt/c/Windows/System32").join(name);
                    (name == "clip.exe" && fixed.is_file()).then_some(fixed)
                })
            },
        );
    }
    None
}

/// Which clipboard a Linux copy reaches, from three facts so the choice is a
/// pure function: a kernel string naming Microsoft is WSL, whose clipboard is
/// Windows' own (`clip.exe`, reachable through interop); a Wayland session is
/// `wl-copy`; an X session is `xclip`. Paths come back ABSOLUTE, because the
/// pipe runs under the tmux server's frozen environment (D29) and a bare name
/// would be looked up on whatever PATH the server was born with.
pub(crate) fn linux_clipboard(
    kernel: &str,
    wayland: bool,
    x11: bool,
    which: impl Fn(&str) -> Option<std::path::PathBuf>,
) -> Option<String> {
    if kernel.to_ascii_lowercase().contains("microsoft") {
        return which("clip.exe").map(|p| p.display().to_string());
    }
    if wayland {
        if let Some(p) = which("wl-copy") {
            return Some(p.display().to_string());
        }
    }
    if x11 {
        if let Some(p) = which("xclip") {
            return Some(format!("{} -in -selection clipboard", p.display()));
        }
    }
    None
}

/// Copy-mode bindings `(table, key, pipe_cmd)` that end a selection through
/// `copy_pipe_cmd`. Rendered into the conf for fresh servers AND issued as
/// live commands (`TmuxBackend::install_copy_bindings`) — a running server
/// never re-reads `-f`. Mouse drag-end plus the two keyboard copy keys;
/// `copy-pipe-and-cancel` matches the default bindings' cancel behavior.
pub fn copy_pipe_bindings() -> Vec<(&'static str, &'static str, String)> {
    let Some(pipe) = copy_pipe_cmd() else {
        return Vec::new();
    };
    vec![
        ("copy-mode", "MouseDragEnd1Pane", pipe.clone()),
        ("copy-mode-vi", "MouseDragEnd1Pane", pipe.clone()),
        ("copy-mode", "Enter", pipe.clone()),
        ("copy-mode-vi", "y", pipe),
    ]
}

/// The `run-shell` command the `pane-died` hook executes: one invocation of
/// the mesimon binary's hook path, session identified by sid16, exit status
/// carried in `--reason`, the dead pane's key in `--pane` (a wake reuses the
/// session name for its new pane; the key is what tells them apart, T-245).
/// `-b` keeps the notify off tmux's own thread.
pub fn pane_died_cmd(hook_bin: &str, hook_sock: &str) -> String {
    format!(
        r##"run-shell -b '"{hook_bin}" hook --sock "{hook_sock}" --session "#{{session_name}}" --event PaneDied --reason "#{{pane_dead_status}}" --pane "{PANE_KEY}"'"##
    )
}

/// A pane's identity across the server's life: `<server pid>:<pane id>`. The
/// pane id alone is unique per SERVER only — a fresh server hands out `%0`
/// again, and a wake that kills the last session restarts the server.
/// `TmuxBackend::spawn` returns it and the hook binary rebuilds the same
/// string from `TMUX` and `TMUX_PANE`, so the three must agree.
pub const PANE_KEY: &str = "#{pid}:#{pane_id}";

#[cfg(test)]
mod tests {
    use super::*;

    /// `extended-keys on`, never `always` (T-488): `always` is what made
    /// snacks.nvim's terminal probe leak iTerm2's XTVERSION reply into the
    /// pane as keystrokes. Shift+Enter keeps reaching every pane through the
    /// root bind, whose bytes are the xterm form a pane that asked would get.
    #[test]
    fn extended_keys_on_and_shift_enter_reaches_every_pane() {
        let conf = render(None, false);
        assert!(conf.contains("set -g extended-keys on\n"), "{conf}");
        assert!(!conf.contains("extended-keys always"), "{conf}");
        assert!(conf.contains(&format!("bind-key -n S-Enter send-keys -H {SHIFT_ENTER_HEX}\n")));
        assert!(conf.contains(&format!("bind-key -n M-Enter send-keys -H {SHIFT_ENTER_HEX}\n")));
        let bytes: Vec<u8> =
            SHIFT_ENTER_HEX.split(' ').map(|h| u8::from_str_radix(h, 16).unwrap()).collect();
        assert_eq!(bytes, b"\x1b[27;2;13~");
    }

    #[test]
    fn hookless_render_has_no_hook() {
        assert!(!render(None, false).contains("pane-died"));
    }

    /// The status line's side is the preference's (T-264): bottom, tmux's
    /// own default, unless Settings said top — and the conf always says
    /// which, so a fresh server never inherits a stale word.
    #[test]
    fn the_status_line_sits_where_the_preference_says() {
        assert!(render(None, false).contains("set -g status-position bottom\n"));
        assert!(render(None, true).contains("set -g status-position top\n"));
        assert_eq!(status_position(true), "top");
    }

    /// The bar leads with the button, and the click target is its cells, not
    /// a column more: beside it stands the ticket's title (T-2162).
    #[test]
    fn the_bar_leads_with_the_way_back_and_only_the_button_is_clickable() {
        assert!(BACK_CLICK.ends_with(&format!(",{}}}", BACK_BUTTON.chars().count())));
        let conf = render(None, false);
        assert!(conf.contains(&format!("set -g status-left \"{}\"\n", way_back())), "{conf}");
        for key in ["C-]", "C-5", "F12"] {
            assert!(conf.contains(&format!("bind-key -n {key} detach-client\n")), "{conf}");
        }
        let click =
            "bind-key -n MouseDown1StatusLeft if-shell -F '#{e|<:#{mouse_x},19}' detach-client\n";
        assert!(conf.contains(click), "{conf}");
        assert!(way_back().contains("F12") && !way_back().contains("^]"));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn render_pipes_copy_to_the_clipboard_without_osc52() {
        let conf = render(None, false);
        assert!(conf.contains(r#"copy-pipe-and-cancel "pbcopy""#));
        assert!(conf.contains("bind-key -T copy-mode-vi MouseDragEnd1Pane"));
        // T-10 containment must survive the clipboard fix.
        assert!(conf.contains("set-clipboard off"));
    }

    /// The Linux choice is a pure function of three facts, so every branch is
    /// pinned here without a Wayland session or a Windows drive in the room.
    #[test]
    fn a_linux_copy_finds_the_clipboard_it_has() {
        use std::path::PathBuf;
        let have = |names: &'static [&'static str]| {
            move |n: &str| names.contains(&n).then(|| PathBuf::from("/usr/bin").join(n))
        };
        let wsl = "Linux version 5.15.167.4-microsoft-standard-WSL2 (root@...)";
        let plain = "Linux version 6.8.0-45-generic (buildd@lcy02) ...";

        assert_eq!(
            linux_clipboard(wsl, false, false, have(&["clip.exe", "xclip"])).as_deref(),
            Some("/usr/bin/clip.exe"),
            "WSL is Windows' clipboard, whatever else is installed"
        );
        assert_eq!(linux_clipboard(wsl, false, false, have(&[])), None, "no interop, no pipe");
        assert_eq!(
            linux_clipboard(plain, true, true, have(&["wl-copy", "xclip"])).as_deref(),
            Some("/usr/bin/wl-copy"),
            "Wayland outranks X when both are up"
        );
        assert_eq!(
            linux_clipboard(plain, false, true, have(&["xclip"])).as_deref(),
            Some("/usr/bin/xclip -in -selection clipboard")
        );
        assert_eq!(
            linux_clipboard(plain, false, false, have(&["xclip"])),
            None,
            "no display: a server"
        );
        assert_eq!(
            linux_clipboard(plain, true, false, have(&["xclip"])),
            None,
            "wayland without wl-copy"
        );
    }

    #[test]
    fn hooked_render_carries_the_notify() {
        let cmd = pane_died_cmd("/abs/mesimon", "/tmp/m/hook.sock");
        let conf = render(Some(&cmd), false);
        assert!(conf.contains("set-hook -g pane-died"));
        assert!(conf.contains(r#""/abs/mesimon" hook"#));
        assert!(conf.contains("#{session_name}"));
        assert!(conf.contains("#{pane_dead_status}"));
        assert!(conf.contains(r##"--pane "#{pid}:#{pane_id}""##));
    }
}
