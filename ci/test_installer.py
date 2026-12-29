#!/usr/bin/env python3
"""Offline installer checks with a fake release and an isolated terminal."""
import errno
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import pty
import re
import select
import shutil
import signal
import struct
import subprocess
import tarfile
import tempfile
import termios
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
TMUX = shutil.which("tmux")
DASH = shutil.which("dash")


class InstallerWelcome(unittest.TestCase):
    def install(self, *, tty=True, locale="en_US.UTF-8", term="xterm-256color", broken=False,
                listing=None, version="v0.0.0-test", channel=None, installed=None,
                marker=None, fail_channel=False, wrong_channel=False, expect_ok=None,
                shell="/bin/zsh", default_prefix=False, setup=None, repeats=1,
                pipe=False, open_board=False, overrides=None, flags=(), installer_shell="sh",
                prompt_reply=b"\x04", board_status=0, draw_tmux=False):
        # A short fixture path also fits the macOS Unix socket limit for tmux.
        with tempfile.TemporaryDirectory(prefix="msmn-installer-", dir="/tmp") as tmp:
            root = Path(tmp)
            home = root / "home"
            home.mkdir()
            downloads = root / "downloads"
            downloads.mkdir()
            commands = root / "commands"
            commands.mkdir()

            def command(name, body):
                path = commands / name
                path.write_text("#!/bin/sh\n" + body + "\n")
                path.chmod(0o755)

            command("uname", 'case "$1" in -s) echo Linux ;; -m) echo x86_64 ;; esac')
            command("git", "exit 0")
            command("claude", "exit 0")
            if draw_tmux:
                command("draw-in-tmux", '''case "$1" in
  board) marker='Tmux drew inside Mesimon' ;;
  shell) marker='Tmux drew after Mesimon quit' ;;
esac
exec "$FIXTURE_TMUX" -f /dev/null -S "$FIXTURE_SOCKET" new-session -s "$1" \
  "printf '%s\\n' '$marker'; exec sleep 30"''')
            command("curl", '''while [ "$#" -gt 0 ]; do
  case "$1" in -o) out="$2"; shift 2 ;; *) url="$1"; shift ;; esac
done
case "$url" in */install.sh) cat "$FIXTURE_INSTALLER"; exit 0 ;; esac
case "$url" in *api.github.com*) cat "$FIXTURE_LISTING"; exit 0 ;; esac
case "$url" in */LATEST) [ -f "$FIXTURE_MARKER" ] || exit 22; cat "$FIXTURE_MARKER"; exit 0 ;; esac
case "$url" in *.sha256) cp "$FIXTURE_ASSET.sha256" "$out" ;; *) cp "$FIXTURE_ASSET" "$out" ;; esac''')
            name = f"mesimon-{version}-x86_64-unknown-linux-musl"
            archive = root / (name + ".tar.gz")
            # An older mesimon listed `welcome` in --help; it is recorded if run.
            # `channel <word>` is the binary's own preference writer (T-946):
            # recorded, as the downloaded build, unless the test makes it fail.
            channel_arm = (b"  channel) [ -z \"$FAIL_CHANNEL\" ] || { echo 'prefs.json is not writable'; exit 1; }\n"
                           b"    [ -z \"$WRONG_CHANNEL\" ] || { echo 'follows stable'; exit 0; }\n"
                           b"    echo \"new $2\" >> \"$CHANNEL_LOG\"; echo \"follows $2\"; exit 0 ;;\n")
            binary = (b"#!/bin/sh\n"
                      b"case \"$1\" in --help) echo '  mesimon welcome   the intro' ;;\n"
                      b"  welcome) echo ran >> \"$WELCOME_LOG\" ;;\n" + channel_arm + b"esac\n"
                      b"if [ \"$#\" = 0 ]; then\n"
                      b"  [ -t 0 ] && [ -t 1 ] || exit 1\n"
                      b"  printf 'Mesimon launched on %s\\n' \"$(tty)\"\n"
                      b"  printf 'Mesimon fd 0 is writable\\n' >&0 || { echo 'Mesimon fd 0 is read-only'; exit 1; }\n"
                      b"  [ -z \"$(ls -A \"$TMPDIR\")\" ] || { echo 'Installer downloads still present'; exit 1; }\n"
                      b"  if [ -n \"$FIXTURE_TMUX\" ]; then draw-in-tmux board || exit 1; fi\n"
                      b"  echo 'Mesimon launch finished'\n"
                      b"  exit \"$FIXTURE_BOARD_EXIT\"\n"
                      b"fi\n"
                      b"echo \"mesimon-test $FIXTURE_VERSION\"\n" + (b"exit 1\n" if broken else b""))
            with tarfile.open(archive, "w:gz") as tar:
                entry = tarfile.TarInfo(name + "/mesimon")
                entry.size, entry.mode = len(binary), 0o755
                tar.addfile(entry, io.BytesIO(binary))
            Path(str(archive) + ".sha256").write_text(
                hashlib.sha256(archive.read_bytes()).hexdigest() + "  " + archive.name + "\n"
            )
            prefix = home / ".local/bin" if default_prefix else root / "install with spaces"
            channel_log = root / "channel.log"
            env = dict(os.environ, PATH=str(commands) + ":/usr/bin:/bin", LC_ALL=locale,
                       TERM=term, HOME=str(home), SHELL=shell, TMPDIR=str(downloads),
                       BASH_SILENCE_DEPRECATION_WARNING="1",
                       FIXTURE_VERSION=version.removeprefix("unstable-").removeprefix("v"),
                       FIXTURE_ASSET=str(archive), FIXTURE_BOARD_EXIT=str(board_status),
                       FIXTURE_TMUX=TMUX if draw_tmux else "", FIXTURE_SOCKET=str(root / "tmux.sock"),
                       WELCOME_LOG=str(root / "welcome.log"), CHANNEL_LOG=str(channel_log),
                       FIXTURE_MARKER=str(root / "LATEST"), FIXTURE_INSTALLER=str(ROOT / "install.sh"))
            for name in ("CI", "MESIMON_NONINTERACTIVE", "PREFIX", "ZDOTDIR", "XDG_CONFIG_HOME",
                         "BASH_ENV", "ENV", "FAIL_CHANNEL", "WRONG_CHANNEL", "TMUX", "TMUX_PANE"):
                env.pop(name, None)
            if not default_prefix:
                env["PREFIX"] = str(prefix)
            if overrides:
                env.update(overrides)
            if setup:
                setup(home, prefix, env)
            if fail_channel:
                env["FAIL_CHANNEL"] = "1"
            if wrong_channel:
                env["WRONG_CHANNEL"] = "1"
            if marker is not None:
                (root / "LATEST").write_text(marker + "\n")
            if installed is not None:
                # What `--version` prints: `mesimon <version> (<sha>, <date>)`;
                # `installed=""` is a binary whose version cannot be read.
                prefix.mkdir(parents=True, exist_ok=True)
                said = f"mesimon {installed} (abc1234, 2026-10-24)" if installed else "garbage"
                (prefix / "mesimon").write_text(
                    "#!/bin/sh\n"
                    'if [ "$1" = channel ]; then echo "kept $2" >> "$CHANNEL_LOG"; echo "follows $2"; exit 0; fi\n'
                    f"echo '{said}'\n")
                (prefix / "mesimon").chmod(0o755)
            listing_file = root / "listing.json"
            listing_file.write_text(listing if listing is not None else json.dumps([{"tag_name": version}]))
            env["FIXTURE_LISTING"] = str(listing_file)
            install_flags = ["--version", version] if listing is None and not pipe else []
            if channel is not None:
                install_flags += ["--channel", channel]
            install_flags += flags
            if pipe:
                pipeline = 'curl -fsSL https://mesimon.dev/install.sh | "$0"'
                if install_flags:
                    pipeline += ' -s -- "$@"'
                args = ["sh", "-c", pipeline, installer_shell, *install_flags]
            else:
                args = [installer_shell, str(ROOT / "install.sh"), *install_flags]
            if open_board:
                args = ["sh", "-c", '"$@" && echo "Original shell resumed"', "fixture"] + args
            for _ in range(repeats - 1):
                subprocess.run(args, env=env, check=True, capture_output=True, timeout=5)
            if tty:
                master, slave = pty.openpty()
                process = None
                try:
                    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 100, 0, 0))
                    # The pty is the installer's terminal, so its `/dev/tty` is this one.
                    def own_terminal():
                        os.setsid()
                        fcntl.ioctl(1, termios.TIOCSCTTY, 0)
                        os.tcsetpgrp(1, os.getpgrp())

                    process = subprocess.Popen(args, env=env, cwd=home, stdin=slave,
                                               stdout=slave, stderr=slave,
                                               preexec_fn=own_terminal)
                    os.close(slave)
                    slave = None
                    deadline = time.monotonic() + 5
                    os.set_blocking(master, False)
                    data = bytearray()
                    sent_enter = sent_commands = sent_tmux_shell = False
                    draw_markers = [b"Tmux drew inside Mesimon", b"Tmux drew after Mesimon quit"]
                    while True:
                        if time.monotonic() > deadline:
                            self.fail("installer timed out: " + data.decode(errors="replace"))
                        select.select([master], [], [], .05)
                        try:
                            part = os.read(master, 8192)
                        except BlockingIOError:
                            if process.poll() is not None:
                                break
                            continue
                        except OSError as error:
                            if error.errno == errno.EIO:
                                break
                            raise
                        if not part:
                            break
                        data.extend(part)
                        if not sent_enter and b"Press Enter to open Mesimon\r\n" in data:
                            self.prompt_screen = data.decode()
                            if prompt_reply == b"\x03":
                                # Let the shell enter read before interrupting it.
                                time.sleep(.15)
                            os.write(master, b"\n" if open_board else prompt_reply)
                            sent_enter = True
                            if prompt_reply == b"\x03":
                                deadline = time.monotonic() + 2
                        if b"Mesimon fd 0 is read-only" in data or b"Installer downloads still present" in data:
                            self.fail(data.decode(errors="replace"))
                        if draw_tmux and draw_markers and draw_markers[0] in data:
                            os.write(master, b"\x02d")
                            draw_markers.pop(0)
                        if draw_tmux and not sent_tmux_shell and b"Mesimon launch finished" in data:
                            os.write(master, b"draw-in-tmux shell\n")
                            sent_tmux_shell = True
                        handoff_ready = (b"[detached (from session shell)]" in data if draw_tmux
                                         else b"Mesimon launch finished" in data)
                        if open_board and not sent_commands and handoff_ready:
                            os.write(master, b'printf "Shell fd 0 is writable\\n" >&0\n'
                                             b'printf "PATH resolves to %s\\n" "$(command -v mesimon)"\n'
                                             b'mesimon --version && echo "Mesimon command ran"\nexit\n')
                            sent_commands = True
                    result = subprocess.CompletedProcess(args, process.wait(timeout=1))
                    output = data.decode()
                finally:
                    os.close(master)
                    if slave is not None:
                        os.close(slave)
                    if process is not None and process.poll() is None:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait(timeout=2)
                    if draw_tmux:
                        subprocess.run([TMUX, "-S", env["FIXTURE_SOCKET"], "kill-server"],
                                       env=env, capture_output=True, timeout=5)
            else:
                result = subprocess.run(args, env=env, capture_output=True, text=True, timeout=15)
                output = result.stdout + result.stderr
            self.assertEqual(result.returncode == 0,
                             (not broken) if expect_ok is None else expect_ok, output)
            # The intro is the first board's (T-903): the installer never runs it.
            self.assertFalse((root / "welcome.log").exists(), "the installer ran mesimon welcome")
            self.recorded = channel_log.read_text().split("\n")[:-1] if channel_log.exists() else []
            self.replaced = (prefix / "mesimon").exists() and \
                b"mesimon-test" in (prefix / "mesimon").read_bytes()
            self.startup = {str(path.relative_to(home)): path.read_text()
                            for path in home.rglob("*") if path.is_file() and ".local" not in path.parts}
            self.prefix = prefix
            self.returncode = result.returncode
            return output

    def test_utf8_terminal_gets_the_resting_mascot_after_success(self):
        output = self.install()
        self.assertIn("Mesimon is ready", output)
        # Whole cells of the terminal's own two colours: no block glyph, so no
        # stripes, and nothing but reverse video, so either ground reads (T-2182).
        self.assertIn("\x1b[7m     ■       ■      \x1b[0m\r\n", output)
        self.assertEqual(set(re.findall(r"\x1b\[?[^A-Za-z]*[A-Za-z]?", output)),
                         {"\x1b[7m", "\x1b[0m"})
        for glyph in "█▀▄#":
            self.assertNotIn(glyph, output)
        self.assertLess(output.index("installed mesimon-test"), output.index("Mesimon is ready"))
        self.assertTrue(self.prompt_screen.rstrip().endswith("Press Enter to open Mesimon"))

    def test_pipe_keeps_plain_install_instructions(self):
        output = self.install(tty=False, pipe=True)
        self.assertNotIn("\x1b", output)
        self.assertIn("mesimon doctor", output)
        self.assertNotIn("Press Enter", output)

    def test_dumb_and_non_utf8_terminals_keep_plain_text(self):
        for options in [dict(term="dumb"), dict(locale="C")]:
            with self.subTest(options=options):
                output = self.install(**options)
                self.assertNotIn("\x1b", output)
                self.assertIn("Press Enter to open Mesimon", output)

    def test_failed_binary_never_gets_a_welcome(self):
        output = self.install(broken=True)
        self.assertNotIn("\x1b", output)
        self.assertNotIn("Mesimon is ready", output)
        self.assertIn("would not run", output)


class InstallerPath(unittest.TestCase):
    install = InstallerWelcome.install

    def test_a_fresh_zsh_home_gets_one_path_line_after_two_piped_installs(self):
        output = self.install(tty=False, pipe=True, repeats=2, default_prefix=True)
        self.assertIn("To use Mesimon in your current shell", output)
        self.assertEqual(list(self.startup), [".zshrc"])
        self.assertEqual(self.startup[".zshrc"].count("export PATH="), 1)

    def test_already_on_path_leaves_startup_files_alone(self):
        def setup(_home, prefix, env):
            env["PATH"] = f"{prefix}:{env['PATH']}"

        output = self.install(tty=False, default_prefix=True, setup=setup)
        self.assertEqual(self.startup, {})
        self.assertNotIn("Added Mesimon to PATH", output)

    def test_an_existing_path_line_is_kept(self):
        line = 'export PATH="$HOME/.local/bin:$PATH"\n'

        def setup(home, _prefix, _env):
            (home / ".zshrc").write_text(line)

        self.install(tty=False, default_prefix=True, setup=setup)
        self.assertEqual(self.startup[".zshrc"], line)

    def test_read_only_rc_prints_the_exact_line_without_changing_it(self):
        def setup(home, _prefix, _env):
            rc = home / ".zshrc"
            rc.write_text("# existing settings\n")
            rc.chmod(0o444)

        self.install(tty=False, default_prefix=True)
        saved_line = self.startup[".zshrc"].strip()
        output = self.install(tty=False, default_prefix=True, setup=setup)
        self.assertIn("Could not write to", output)
        self.assertIn(saved_line, output)
        self.assertEqual(self.startup[".zshrc"], "# existing settings\n")

    def test_a_missing_home_with_a_custom_prefix_prints_the_manual_line(self):
        output = self.install(tty=False, overrides={"HOME": ""})
        self.assertIn("Could not find your home directory to save PATH", output)
        self.assertIn(f"export PATH='{self.prefix}'", output)
        self.assertEqual(self.startup, {})

    def test_no_modify_path_skips_startup_files_and_prints_the_manual_command(self):
        def setup(home, _prefix, _env):
            (home / ".bashrc").write_text("# existing settings\n")

        output = self.install(tty=False, shell="/bin/bash", default_prefix=True, setup=setup,
                              flags=("--no-modify-path",))
        self.assertTrue(self.replaced)
        self.assertEqual(self.startup, {".bashrc": "# existing settings\n"})
        self.assertNotIn("Added Mesimon to PATH", output)
        self.assertIn('export PATH="$HOME/.local/bin:$PATH"', output)

    def test_login_bash_updates_its_existing_profile_and_the_interactive_rc(self):
        def setup(home, _prefix, _env):
            (home / ".bash_profile").write_text("# existing profile\n")

        self.install(tty=False, shell="/bin/bash", default_prefix=True, setup=setup, repeats=2)
        self.assertEqual(set(self.startup), {".bash_profile", ".bashrc"})
        for rc in self.startup.values():
            self.assertEqual(rc.count("export PATH="), 1)
        self.assertTrue(self.startup[".bash_profile"].startswith("# existing profile\n"))

    def test_fish_uses_the_config_home(self):
        def setup(home, _prefix, env):
            env["XDG_CONFIG_HOME"] = str(home / "xdg")

        self.install(tty=False, shell="/usr/bin/fish", default_prefix=True, setup=setup, repeats=2)
        self.assertEqual(self.startup, {"xdg/fish/config.fish":
                                        '\nfish_add_path --path "$HOME/.local/bin"\n'})

    def test_headless_and_unattended_installs_do_not_wait_for_enter(self):
        for options in [dict(tty=False, pipe=True),
                        dict(pipe=True, overrides={"CI": "true"}),
                        dict(pipe=True, overrides={"MESIMON_NONINTERACTIVE": "1"}),
                        dict(pipe=True, flags=("--no-interactive",))]:
            with self.subTest(options=options):
                self.assertNotIn("Press Enter", self.install(**options))

    def test_direct_and_plain_pipe_open_mesimon_and_leave_path_in_this_window(self):
        # bash is on both CI platforms. Exercise the macOS default too when available.
        shells = filter(None, (shutil.which("bash"), shutil.which("zsh")))
        for shell in shells:
            for piped in (False, True):
                with self.subTest(shell=shell, piped=piped):
                    output = self.install(shell=shell, default_prefix=True, pipe=piped, open_board=True)
                    self.assert_handoff(output)

    def assert_handoff(self, output):
        self.assertIn("Mesimon launched on /dev/", output)
        self.assertNotIn("Mesimon launched on /dev/tty\r", output)
        self.assertIn("\r\nMesimon fd 0 is writable\r\n", output)
        self.assertIn("\r\nShell fd 0 is writable\r\n", output)
        self.assertIn(f"PATH resolves to {self.prefix}/mesimon\r", output)
        self.assertIn("Mesimon command ran\r", output)
        self.assertIn("Original shell resumed", output)

    @unittest.skipUnless(TMUX, "tmux is required to verify terminal drawing")
    def test_tmux_draws_during_launch_and_after_shell_handoff(self):
        output = self.install(shell="/bin/bash", default_prefix=True, pipe=True,
                              open_board=True, draw_tmux=True)
        self.assert_handoff(output)
        self.assertIn("Tmux drew inside Mesimon", output)
        self.assertIn("Tmux drew after Mesimon quit", output)

    def test_ctrl_c_cancels_the_prompt(self):
        self.check_interrupt("/bin/sh")

    @unittest.skipUnless(DASH, "dash is required to verify interrupt handling on dash")
    def test_ctrl_c_cancels_the_dash_prompt(self):
        self.check_interrupt(DASH)

    def check_interrupt(self, shell):
        for piped in (False, True):
            with self.subTest(shell=shell, piped=piped):
                output = self.install(installer_shell=shell, pipe=piped, default_prefix=True,
                                      prompt_reply=b"\x03", expect_ok=False)
                self.assertIn("Press Enter to open Mesimon", output)
                self.assertNotIn("Mesimon launched", output)
                self.assertNotIn("To use Mesimon in your current shell", output)
                self.assertEqual(self.returncode, 130, output)

    def test_unsuccessful_board_launch_still_hands_over_a_shell(self):
        output = self.install(shell="/bin/bash", default_prefix=True, pipe=True,
                              open_board=True, board_status=2)
        self.assert_handoff(output)

    def test_unsuccessful_launch_without_a_shell_prints_the_path_command(self):
        output = self.install(shell="/missing/sh", default_prefix=True, board_status=2,
                              prompt_reply=b"\n", flags=("--no-modify-path",))
        self.assertIn("Mesimon launch finished", output)
        self.assertIn('export PATH="$HOME/.local/bin:$PATH"', output)

    def test_help_works_from_a_pipe(self):
        output = self.install(tty=False, pipe=True, flags=("--help",))
        self.assertIn("Usage: sh install.sh", output)
        self.assertIn("--no-interactive", output)
        self.assertIn("--no-modify-path", output)
        self.assertIn("MESIMON_NONINTERACTIVE", output)
        self.assertNotIn("downloading", output)


class InstallerVersion(unittest.TestCase):
    """The tag installed with no --version is the highest listed, not the first."""

    install = InstallerWelcome.install

    # The order GitHub listed on 2026-10-19 (T-877): beta.9 and beta.10 sat on
    # one commit of the releases repo, and beta.10 came back third.
    TAGS = ["v0.1.0-beta.9", "v0.1.0-beta.8", "v0.1.0-beta.10", "v0.1.0-beta.7", "v0.1.0-beta.6"]

    def listing(self, indent):
        return json.dumps([
            {"tag_name": tag, "draft": False, "prerelease": True,
             "body": 'notes quoting "tag_name": "v9.9.9"',
             "assets": [{"name": f"mesimon-{tag}-x86_64-unknown-linux-musl.tar.gz"}]}
            for tag in self.TAGS
        ], indent=indent)

    def test_the_highest_tag_is_installed_wherever_it_is_listed(self):
        for indent in [2, None]:
            with self.subTest(pretty=indent is not None):
                output = self.install(tty=False, listing=self.listing(indent),
                                      version="v0.1.0-beta.10")
                self.assertIn("downloading mesimon-v0.1.0-beta.10-x86_64-unknown-linux-musl", output)
                self.assertIn("checksum ok", output)

    def test_an_empty_listing_installs_nothing(self):
        with self.assertRaises(AssertionError) as failed:
            self.install(tty=False, listing="[]")
        self.assertIn("could not find a published stable release", str(failed.exception))


class InstallerChannel(unittest.TestCase):
    """T-946: both channels share one list; the tag says which is which."""

    install = InstallerWelcome.install

    def listing(self, *tags):
        return json.dumps([{"tag_name": t, "draft": False, "prerelease": True} for t in tags])

    TRAIN = ("unstable-0.1.0-beta.13.unstable.2", "v0.1.0-beta.13",
             "unstable-0.1.0-beta.13.unstable.1", "v0.1.0-beta.12",
             # Never minted: an unstable version under `v`, a stable one
             # under `unstable-`. Neither channel takes either.
             "v0.1.0-beta.13.unstable.9", "unstable-0.1.0-beta.99")

    def test_stable_takes_no_unstable_tag(self):
        output = self.install(tty=False, listing=self.listing(*self.TRAIN),
                              version="v0.1.0-beta.13")
        self.assertIn("downloading mesimon-v0.1.0-beta.13-x86_64", output)
        self.assertEqual(self.recorded, [], "a default channel records nothing")

    def test_unstable_takes_the_higher_of_both_and_records_the_choice(self):
        tag = "unstable-0.1.0-beta.13.unstable.2"
        output = self.install(tty=False, listing=self.listing(*self.TRAIN), version=tag,
                              channel="unstable")
        self.assertIn(f"downloading mesimon-{tag}-x86_64", output)
        self.assertEqual(self.recorded, ["new unstable"], "the choice, by the new binary")

    def test_a_promotion_picked_on_unstable_keeps_unstable(self):
        # The highest release is stable; the explicit choice still persists,
        # over an opposite one already saved (the binary's writer replaces it).
        output = self.install(tty=False, listing=self.listing("v0.1.0-beta.14", *self.TRAIN),
                              version="v0.1.0-beta.14", channel="unstable",
                              installed="0.1.0-beta.13")
        self.assertIn("downloading mesimon-v0.1.0-beta.14-x86_64", output)
        self.assertEqual(self.recorded, ["new unstable"])

    def test_a_newer_install_is_kept_and_the_choice_recorded(self):
        output = self.install(tty=False, listing=self.listing(*self.TRAIN),
                              version="v0.1.0-beta.13", channel="stable",
                              installed="0.1.0-beta.13.unstable.2")
        self.assertIn("mesimon 0.1.0-beta.13.unstable.2 is newer than the newest stable", output)
        self.assertNotIn("downloading", output)
        self.assertEqual(self.recorded, ["kept stable"], "the waiting binary records it")
        # An older one is replaced, as ever, and with no --channel nothing
        # is recorded.
        output = self.install(tty=False, listing=self.listing(*self.TRAIN),
                              version="v0.1.0-beta.13", installed="0.1.0-beta.12")
        self.assertIn("downloading mesimon-v0.1.0-beta.13-x86_64", output)
        self.assertEqual(self.recorded, [])

    def test_a_choice_that_cannot_be_saved_replaces_nothing(self):
        output = self.install(tty=False, listing=self.listing(*self.TRAIN),
                              version="unstable-0.1.0-beta.13.unstable.2", channel="unstable",
                              installed="0.1.0-beta.12", fail_channel=True, expect_ok=False)
        self.assertIn("the unstable channel could not be recorded: prefs.json is not writable",
                      output)
        self.assertFalse(self.replaced, "the binary was replaced after the save failed")

    def test_a_choice_answered_with_another_channel_cannot_proceed(self):
        # A binary that exits 0 but says it follows something else did not
        # save this choice (T-946 round 2): nothing proceeds.
        output = self.install(tty=False, listing=self.listing(*self.TRAIN),
                              version="unstable-0.1.0-beta.13.unstable.2", channel="unstable",
                              installed="0.1.0-beta.12", wrong_channel=True, expect_ok=False)
        self.assertIn("the unstable channel could not be recorded: follows stable", output)
        self.assertFalse(self.replaced, "the binary was replaced on another channel's answer")

    def test_an_unreadable_installed_version_is_not_replaced(self):
        output = self.install(tty=False, listing=self.listing(*self.TRAIN),
                              version="v0.1.0-beta.13", installed="", expect_ok=False)
        self.assertIn("could not read the version of the mesimon at", output)
        self.assertNotIn("downloading", output)

    def test_an_explicit_version_alone_records_no_channel(self):
        self.install(tty=False, version="v0.0.0-test")
        self.assertEqual(self.recorded, [])

    def test_a_page_of_unstable_releases_falls_back_to_the_stable_marker(self):
        page = [f"unstable-0.1.0-beta.14.unstable.{n}" for n in range(1, 101)]
        output = self.install(tty=False, listing=self.listing(*page), version="v0.1.0-beta.14",
                              marker="v0.1.0-beta.14")
        self.assertIn("downloading mesimon-v0.1.0-beta.14-x86_64", output)
        # A marker that names no stable tag is no answer.
        output = self.install(tty=False, listing=self.listing(*page), version="v0.1.0-beta.14",
                              marker="unstable-0.1.0-beta.14.unstable.101", expect_ok=False)
        self.assertIn("could not find a published stable release", output)

    def test_a_body_that_is_no_listing_never_reads_the_marker(self):
        # A rate limit's answer is not a page without stable releases.
        output = self.install(tty=False, listing='{"message": "API rate limit exceeded"}',
                              version="v0.1.0-beta.14", marker="v0.1.0-beta.14", expect_ok=False)
        self.assertIn("could not find a published stable release", output)
        self.assertNotIn("downloading", output)

    def test_an_unknown_channel_is_refused(self):
        output = self.install(tty=False, listing=self.listing(*self.TRAIN), channel="nightly",
                              expect_ok=False)
        self.assertIn("unknown channel: nightly", output)


if __name__ == "__main__":
    unittest.main()
