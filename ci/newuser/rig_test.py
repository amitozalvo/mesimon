"""The fresh-user rig's own checks: the stable-screen wait and the cleanup.

    python3 -B ci/newuser/rig_test.py
"""
import argparse
import contextlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import rig  # noqa: E402


class Clock:
    """A clock that moves only when the wait sleeps."""
    def __init__(self):
        self.t = 0.0

    def __call__(self):
        return self.t

    def sleep(self, dt):
        self.t += dt


def screens(*frames):
    """read() that returns each (seconds, text) frame for its seconds, then the last forever."""
    clock = Clock()
    timeline, at = [], 0.0
    for seconds, text in frames:
        timeline.append((at, text))
        at += seconds

    def read():
        return [text for start, text in timeline if start <= clock.t + 1e-9][-1]
    return clock, read


def wait(read, clock, **kw):
    return rig.wait_stable(read, clock=clock, sleep=clock.sleep, **kw)


class StableScreen(unittest.TestCase):
    def test_settles_once_the_screen_holds_for_quiet(self):
        clock, read = screens((0.5, "loading"), (0.4, "loading."), (99, "board"))
        value, how = wait(read, clock, quiet=1.0, timeout=10)
        self.assertEqual((value, how), ("board", "stable"))
        self.assertGreaterEqual(clock.t, 1.9)  # the board appeared at 0.9 and held 1.0
        self.assertLess(clock.t, 2.2)

    def test_a_spinner_is_no_motion(self):
        frames = [(0.1, f" {c} Fix the login redirect") for c in "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏" * 3]
        clock, read = screens(*frames)
        _, how = wait(read, clock, quiet=1.0, timeout=10)
        self.assertEqual(how, "stable")
        self.assertLess(clock.t, 1.5)

    def test_a_screen_that_only_alternates_is_cycling(self):
        clock, read = screens(*[(0.6, "Tap 5"), (0.6, "Back to the board")] * 20)
        value, how = wait(read, clock, quiet=1.0, timeout=20)
        self.assertEqual(how, "cycling")
        self.assertIn(value, ("Tap 5", "Back to the board"))
        self.assertLess(clock.t, 4)

    def test_new_text_keeps_it_waiting_until_the_timeout(self):
        clock, read = screens(*[(0.3, f"line {i}") for i in range(200)])
        value, how = wait(read, clock, quiet=1.0, timeout=5)
        self.assertEqual(how, "timeout")
        self.assertTrue(value.startswith("line "))  # the last read still comes back
        self.assertAlmostEqual(clock.t, 5.0, delta=0.2)

    def test_until_holds_a_stable_screen_back(self):
        clock, read = screens((3, "starting"), (99, "BOARD ready"))
        value, how = wait(read, clock, quiet=1.0, timeout=10, until=re.compile("BOARD"))
        self.assertEqual((value, how), ("BOARD ready", "stable"))
        self.assertGreaterEqual(clock.t, 4.0)


class WhichProcesses(unittest.TestCase):
    HOME = "/private/tmp/nu-abc123/home"

    def rows(self):
        # pid, ppid, command, environment
        return [
            (1, 0, "launchd", ""),
            (10, 1, "zsh", "HOME=/Users/person"),                       # the walker's shell
            (11, 10, f"zsh -c rig stop HOME={self.HOME}", ""),          # names the HOME in its args only
            (20, 1, "mesimon daemon --repo x", f"PATH=/bin HOME={self.HOME}"),
            (21, 20, "mesimon-tmux -S sock", f"HOME={self.HOME}"),
            (22, 21, "/bin/zsh -l", ""),                                 # Apple binary: env hidden
            (23, 22, "claude", ""),
            (30, 1, "mesimon daemon --repo y", "HOME=/Users/person"),   # the person's own board
            (40, 1, "tmux -L x", f"HOME={self.HOME}/sub"),              # a longer HOME is not ours
        ]

    def test_environment_and_descendants(self):
        self.assertEqual(rig.pids_with_home(self.rows(), self.HOME, me=11), [20, 21, 22, 23])

    def test_never_the_rig_or_its_ancestors(self):
        # A rig run from a shell beside the agent: the agent's tree is taken,
        # the rig and the shell that ran it are not.
        rows = self.rows() + [(24, 21, "/bin/zsh", ""), (50, 24, "python3 rig.py stop", "")]
        self.assertEqual(rig.pids_with_home(rows, self.HOME, me=50), [22, 23])


def env_visible():
    """Can ps read our own child's environment here? Apple's binaries hide it."""
    p = subprocess.Popen(["env", "-i", "HOME=/private/tmp/nu-probe/home", sys.executable, "-c",
                          "import time; time.sleep(5)"])
    try:
        time.sleep(0.3)
        return p.pid in rig.pids_with_home(rig.ps_table(), "/private/tmp/nu-probe/home")
    finally:
        p.kill()
        p.wait()


class Cleanup(unittest.TestCase):
    """Real processes: stop takes this run's tree and leaves another HOME's alone."""

    def setUp(self):
        if not env_visible():
            self.skipTest(f"ps cannot read {sys.executable}'s environment on this machine")
        self.home = tempfile.mkdtemp(prefix="nu-")
        self.procs = []

    def spawn(self, home, code):
        p = subprocess.Popen(["env", "-i", f"HOME={home}", sys.executable, "-c", code],
                             start_new_session=True)
        self.procs.append(p)
        return p

    def tearDown(self):
        if hasattr(self, "home"):
            rig.stop_home(self.home, grace=1.0)
        for p in getattr(self, "procs", []):
            if p.poll() is None:
                p.kill()
            p.wait()

    def test_stop_kills_the_tree_and_spares_the_rest(self):
        # A parent whose child is /bin/sleep: ps hides the child's environment.
        parent = self.spawn(self.home, "import subprocess; subprocess.run(['/bin/sleep', '30'])")
        other = self.spawn(self.home + "-other", "import time; time.sleep(30)")
        deadline = time.time() + 5
        while time.time() < deadline:
            found = rig.pids_with_home(rig.ps_table(), self.home)
            if len(found) == 2:
                break
            time.sleep(0.05)
        self.assertEqual(len(found), 2, found)
        child = [p for p in found if p != parent.pid][0]
        report = rig.stop_home(self.home, grace=2.0)
        self.assertEqual(report["left"], [])
        parent.wait(timeout=5)
        self.assertFalse(rig.alive(child))
        self.assertIsNone(other.poll())

    def test_a_respawned_daemon_is_taken_in_the_next_round(self, rounds=4):
        # A "board client" that outlives SIGTERM and restarts its daemon when the
        # daemon dies, as the board does: the restarted one is not in the first
        # round's list, so only a second round finds it.
        child = "import signal, time; signal.signal(signal.SIGTERM, signal.SIG_DFL); time.sleep(30)"
        code = ("import signal, subprocess, sys\n"
                "signal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
                "for _ in range(2):\n"
                f"    subprocess.run([sys.executable, '-c', {child!r}])\n")
        self.spawn(self.home, code)
        deadline = time.time() + 5
        while len(rig.pids_with_home(rig.ps_table(), self.home)) < 2 and time.time() < deadline:
            time.sleep(0.05)
        report = rig.stop_home(self.home, grace=1.0, rounds=rounds)
        self.assertEqual(report["left"], [])


class FakeRun(rig.Run):
    def __init__(self):
        self.state = {}
        self.sent = []

    def save(self):
        pass

    def tmux(self, *args, check=True):
        self.sent.append((time.monotonic(), args))
        return ""


class Keys(unittest.TestCase):
    def test_key_names_and_text(self):
        for key in ("Enter", "Escape", "C-c", "C-]", "M-Enter", "S-Tab", "F5", "Up"):
            self.assertTrue(rig.TMUX_KEY.match(key), key)
        for text in ("q", "o", "?", "Add a count command", "enter", "cd ~/code/pantry && mesimon"):
            self.assertFalse(rig.TMUX_KEY.match(text), text)

    def test_text_goes_literal_and_escape_and_text_get_their_gap(self):
        run = FakeRun()
        run.send_keys(["Escape", "j", "Enter", "Down"])
        (t0, esc), (t1, j), (t2, enter), (t3, down) = run.sent
        self.assertEqual(esc[-1], "Escape")
        self.assertEqual(j[-2:], ("-l", "j"))
        self.assertEqual(enter[-1], "Enter")
        self.assertGreaterEqual(t1 - t0, rig.KEY_GAP - 0.02)   # Escape, then a key
        self.assertGreaterEqual(t2 - t1, rig.KEY_GAP - 0.02)   # text, then Enter
        self.assertLess(t3 - t2, rig.KEY_GAP / 2)              # key after key: no pause


class Picture(unittest.TestCase):
    def test_colours_reverse_and_cursor(self):
        rows = rig.ansi_to_html(["\x1b[38;2;1;2;3mA\x1b[0m\x1b[7;38;5;196mB\x1b[0mC"], cursor=(2, 0))
        html = rows[0]
        self.assertIn("color:#010203", html)
        self.assertIn("color:#1b1d21;background:#ff0000", html)  # reversed red
        self.assertIn("outline", html.split("</span>")[2])        # the cursor on C

    @unittest.skipUnless(rig.chrome_binary(), "no headless Chromium here")
    def test_png_is_written(self):
        with tempfile.TemporaryDirectory() as d:
            png, why = rig.render_png(["\x1b[1mhello\x1b[0m"], 20, 2, Path(d) / "s.png", None, Path(d) / "c")
            self.assertIsNone(why)
            self.assertEqual(Path(png).read_bytes()[:8], b"\x89PNG\r\n\x1a\n")


def jwt(payload):
    import base64, json
    enc = lambda d: base64.urlsafe_b64encode(json.dumps(d).encode()).decode().rstrip("=")
    return f"{enc({'alg': 'none'})}.{enc(payload)}.signaturesignaturesig"


FAKE = {
    "claude": {"accessToken": "sk-ant-oat01-FAKEACCESSTOKENfakeaccesstoken", "refreshToken": "sk-ant-ort01-FAKEREFRESHfakerefresh",
               "expiresAt": int((time.time() + 3600) * 1000), "refreshTokenExpiresAt": 1, "scopes": ["user:inference"],
               "subscriptionType": "max"},
    "codex": {"OPENAI_API_KEY": None, "auth_mode": "chatgpt", "last_refresh": "2026-12-16T12:54:28Z",
              "tokens": {"access_token": "codex-FAKEACCESS-0123456789abcdef", "refresh_token": "codex-FAKEREFRESH-0123456789",
                         "id_token": jwt({"email": "walker-owner@example.invalid"}), "account_id": "acct"}},
}


class SignIn(unittest.TestCase):
    """The person's sign-ins go into the throwaway HOME only, and stop takes them out."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="nu-signin-"))
        self.home = self.tmp / "home"
        self.home.mkdir()
        run_dir = self.tmp / "run"
        run_dir.mkdir()
        tmux = shutil.which("tmux") or "/usr/bin/false"
        (run_dir / "rig.json").write_text(json.dumps({
            "variant": "mac", "id": "test", "home": str(self.home), "tools": ["claude", "codex"],
            "socket": "mesimon-newuser-test-signin", "tmux": tmux, "step": 0}))
        self.run = rig.Run(run_dir)
        self.saved = rig.person_signins, rig.person_home
        rig.person_signins = lambda: FAKE      # never the real keychain in a test
        rig.person_home = lambda: self.tmp     # no real ~/.claude.json either

    def tearDown(self):
        rig.person_signins, rig.person_home = self.saved
        shutil.rmtree(self.tmp, ignore_errors=True)

    def tokens(self):
        return rig.secret_strings(FAKE)

    def test_signin_copies_without_refresh_tokens_and_records_no_secret(self):
        rec = rig.signin(self.run)
        self.assertEqual(rec["copied"], ["claude", "codex"])
        claude = self.home / rig.CLAUDE_FILE
        codex = self.home / rig.CODEX_FILE
        self.assertEqual(stat.S_IMODE(claude.stat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(claude.parent.stat().st_mode), 0o700)
        copied = json.loads(claude.read_text())["claudeAiOauth"]
        self.assertEqual(copied["accessToken"], FAKE["claude"]["accessToken"])
        self.assertNotIn("refreshToken", copied)
        self.assertEqual(json.loads(codex.read_text())["tokens"]["refresh_token"], "")
        log = (self.run.dir / "run.jsonl").read_text() + (self.run.dir / "rig.json").read_text()
        for token in self.tokens():
            self.assertNotIn(token, log)

    def test_stop_removes_the_sign_ins_and_every_copy_of_a_token(self):
        rig.signin(self.run)
        # What a crashed walk can leave: a log that caught a token, Claude's
        # account profile, and a transcript naming the account's email.
        (self.home / ".claude").mkdir(exist_ok=True)
        (self.home / ".claude" / "debug.log").write_text("auth " + FAKE["codex"]["tokens"]["access_token"])
        (self.home / ".claude.json").write_text(json.dumps({"oauthAccount": {"emailAddress": "owner@example.invalid"}}))
        transcript = self.home / ".claude" / "projects" / "t.jsonl"
        transcript.parent.mkdir(parents=True)
        transcript.write_text("hello owner@example.invalid and walker-owner@example.invalid\n")
        self.run.state["stopped"] = "earlier"    # stop works on a run that already ended
        self.run.save()
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rig.cmd_stop(argparse.Namespace(run=str(self.run.dir)))
        report = json.loads(out.getvalue().splitlines()[0])["signin"]
        self.assertFalse((self.home / rig.CLAUDE_FILE).exists())
        self.assertFalse((self.home / rig.CODEX_FILE).exists())
        self.assertEqual(len(report["removed"]), 2)
        self.assertEqual(report["scrubbed"], [str(self.home / ".claude" / "debug.log")])
        self.assertEqual(report["account_profile_removed"], [str(self.home / ".claude.json")])
        self.assertEqual(report["leaks_left"], 0)
        self.assertEqual(transcript.read_text(), "hello <account email> and <account email>\n")
        everything = b"".join(f.read_bytes() for f in rig.run_files(self.run))
        for token in self.tokens():
            self.assertNotIn(token.encode(), everything)
        self.assertNotIn(b"example.invalid", everything)

    def test_stop_twice_is_harmless(self):
        rig.signin(self.run)
        first = rig.scrub(self.run)
        second = rig.scrub(self.run)
        self.assertEqual(len(first["removed"]), 2)
        self.assertEqual(second["removed"], [])
        self.assertEqual(second["leaks_left"], 0)


FAKE2 = {   # the same account later, its access token rotated
    "claude": {**FAKE["claude"], "accessToken": "sk-ant-oat01-SECONDACCESSsecondaccess0000"},
    "codex": FAKE["codex"],
}
EMAIL = "owner@example.invalid"           # the Claude account's email (its profile)
CODEX_EMAIL = "walker-owner@example.invalid"


class Hold(SignIn):
    """The security review's points (2026-12-20): each test fails with its fix reverted."""

    def setUp(self):
        super().setUp()
        (self.tmp / ".claude.json").write_text(json.dumps({"oauthAccount": {"emailAddress": EMAIL}}))
        self.run.state.update({"size": [60, 6], "env": {"HOME": str(self.home), "PATH": "/usr/bin:/bin"}})
        self.run.save()

    def secrets(self):
        token = FAKE["claude"]["accessToken"]
        return [EMAIL, CODEX_EMAIL, token, token[:rig.FRAGMENT], FAKE["codex"]["tokens"]["access_token"]]

    def assert_clean(self, *blobs):
        for blob in blobs:
            text = blob if isinstance(blob, str) else blob.decode(errors="replace")
            for s in self.secrets():
                self.assertNotIn(s, text)

    def run_dir_bytes(self):
        return b"".join(f.read_bytes() for f in self.run.dir.rglob("*") if f.is_file() and not f.is_symlink())

    # 1. redacted before capture ------------------------------------------------
    def test_a_screen_is_redacted_before_anything_is_written_or_drawn(self):
        rig.signin(self.run)
        token = FAKE["claude"]["accessToken"]
        rows = [
            f" Logged in as \x1b[1mowner@exa\x1b[0mmple.invalid",      # colour codes inside the email
            " token " + token[:20],                                     # a token wrapped over two rows
            token[20:] + " end",
            " cut short: " + token[:18] + "…",                          # truncated on screen
            " codex: " + CODEX_EMAIL,
            "",
        ]
        self.run.capture = lambda colour=False: "\n".join(rows if colour else [rig.ESC.sub("", r) for r in rows])
        self.run.pane = lambda fmt: "0 0 0"
        drawn = []
        real = rig.render_png

        def spy(lines, *a, **kw):
            drawn.append("".join(rig.ansi_to_html(lines)))
            return real(lines, *a, **kw)
        rig.render_png = spy
        try:
            text, rec = self.run.screen(quiet=0.0, timeout=1.0)
        finally:
            rig.render_png = real
        self.assertIn("<account email>", text)
        self.assertEqual(len(drawn), 1)
        self.assert_clean(text, drawn[0], self.run_dir_bytes())      # .txt .ansi run.jsonl screen.html
        self.assertEqual(len(text.splitlines()[0]), len(rig.ESC.sub("", rows[0])))  # geometry kept
        if rec["png"]:
            self.assertTrue((self.run.dir / rec["png"]).exists())
            import html as h
            page = h.unescape(re.sub(r"<[^>]+>", "", (self.run.dir / ".chrome" / "screen.html").read_text()))
            self.assertIn("<account email>", page)                     # the PNG's own page, as drawn
            self.assert_clean(page)

    def test_shell_output_and_notes_are_redacted(self):
        rig.signin(self.run)
        secret_file = self.home / "found.txt"
        secret_file.write_text(f"email {EMAIL}\ntoken {FAKE['claude']['accessToken']}\n")
        out, code = self.run.shell(f"cat {secret_file}", timeout=30)
        self.assertEqual(code, 0)
        self.run.log({"cmd": "note", "text": f"I saw {EMAIL} and {FAKE['codex']['tokens']['access_token']}"})
        self.assertIn("<account email>", out)
        self.assert_clean(out, self.run_dir_bytes())

    # 2. every copied value is tracked ------------------------------------------
    def test_a_repeated_signin_is_still_caught_at_stop(self):
        rig.signin(self.run)
        rig.person_signins = lambda: FAKE2
        rig.signin(self.run)                     # a second signin, after the token rotated
        stray = self.home / "old.log"
        stray.write_text("first copy " + FAKE["claude"]["accessToken"])
        report = rig.scrub(self.run, signins=FAKE2)
        self.assertFalse(stray.exists())
        self.assertIn(str(stray), report["scrubbed"])
        self.assertEqual(report["leaks_left"], 0)
        self.assertFalse((self.home / rig.INVENTORY).exists())

    def test_a_signin_interrupted_partway_is_still_caught_at_stop(self):
        real = rig.write_private

        def dies_at_codex(run, path, data):
            if str(path).endswith(rig.CODEX_FILE):
                raise KeyboardInterrupt
            return real(run, path, data)
        rig.write_private = dies_at_codex
        try:
            with self.assertRaises(KeyboardInterrupt):
                rig.signin(self.run)
        finally:
            rig.write_private = real
        self.assertTrue((self.home / rig.CLAUDE_FILE).exists())
        stray = self.home / "half.log"
        stray.write_text("codex " + FAKE["codex"]["tokens"]["access_token"])
        report = rig.scrub(self.run, signins={})     # the person signed out meanwhile
        self.assertFalse((self.home / rig.CLAUDE_FILE).exists())
        self.assertFalse(stray.exists())
        self.assertEqual(report["leaks_left"], 0)

    # 3. the container is confirmed gone ----------------------------------------
    def linux_run(self):
        self.run.state.update({"variant": "linux", "container": "mesimon-newuser-test", "id": "test"})
        self.run.save()
        rig.add_to_inventory(self.run, [("token", FAKE["claude"]["accessToken"])],
                             ["/home/stranger/.claude/.credentials.json"])

    def runner(self, rm_works):
        calls = []

        def run(cmd, **kw):
            calls.append(cmd)
            done = lambda code, out="", err="": subprocess.CompletedProcess(cmd, code, out, err)
            if cmd[:3] == ["docker", "inspect", "-f"] and "Labels" in cmd[3]:
                return done(0, "test\n") if not calls_removed(calls) else done(1, "", "Error: No such object")
            if cmd[:2] == ["docker", "rm"]:
                return done(0) if rm_works else done(1, "", "Error response from daemon: device busy")
            if cmd[:3] == ["docker", "inspect", "-f"]:
                return done(1, "", "Error: No such object: x") if rm_works else done(0, "abc\n")
            return done(1)                        # tmux: no server
        calls_removed = lambda calls: False
        return run, calls

    def test_a_failed_docker_rm_is_reported_incomplete_and_keeps_the_retry(self):
        self.linux_run()
        runner, calls = self.runner(rm_works=False)
        report = rig.stop_run(self.run, runner=runner, signins={})
        self.assertIn(["docker", "rm", "-f", "mesimon-newuser-test"], calls)
        self.assertFalse(report["container_gone"])
        self.assertIn("cleanup_incomplete", report)
        self.assertNotIn("removed_with_container", report["signin"])
        self.assertEqual(report["signin"]["still_in_container"], ["/home/stranger/.claude/.credentials.json"])
        self.assertTrue((self.home / rig.INVENTORY).exists())        # what a retry needs
        self.assertEqual(rig.Run(self.run.dir).state["container"], "mesimon-newuser-test")
        # The retry, with docker working again, finishes it.
        runner, _ = self.runner(rm_works=True)
        report = rig.stop_run(self.run, runner=runner, signins={})
        self.assertTrue(report["container_gone"])
        self.assertNotIn("cleanup_incomplete", report)
        self.assertEqual(report["signin"]["removed_with_container"], ["/home/stranger/.claude/.credentials.json"])
        self.assertFalse((self.home / rig.INVENTORY).exists())

    # 4. containment ------------------------------------------------------------
    def test_nothing_outside_the_run_is_written_or_deleted_even_through_a_link(self):
        outside = Path(tempfile.mkdtemp(prefix="nu-outside-"))
        self.addCleanup(shutil.rmtree, outside, True)
        victim = outside / "victim.json"
        victim.write_text("keep me " + FAKE["claude"]["accessToken"])
        (outside / "codex").mkdir()
        (self.home / ".codex").symlink_to(outside / "codex")            # a write through a linked folder
        (self.home / ".claude").mkdir()
        (self.home / ".claude" / "linked.log").symlink_to(victim)        # a scan through a linked file
        rec = rig.signin(self.run)
        self.assertEqual(rec["refused"], [str(self.home / rig.CODEX_FILE)])
        self.assertFalse((outside / "codex" / "auth.json").exists())
        self.run.state["signin"]["files"].append(str(victim))           # a listed path outside
        self.run.save()
        rig.add_to_inventory(self.run, [], [str(victim), str(self.home / ".claude" / ".." / ".." / ".." /
                                                              outside.name / "victim.json")])
        report = rig.scrub(self.run, signins=FAKE)
        self.assertEqual(victim.read_text(), "keep me " + FAKE["claude"]["accessToken"])
        self.assertIn(str(victim), report["refused"])
        self.assertTrue((outside / "codex").is_dir())
        with self.assertRaises(rig.Refused):
            rig.write_private(self.run, self.home / ".claude" / "linked.log", {"x": 1})
        self.assertEqual(victim.read_text(), "keep me " + FAKE["claude"]["accessToken"])

    # 5. atomic run state --------------------------------------------------------
    def test_the_run_state_is_never_seen_half_written(self):
        import threading
        self.run.state["blob"] = "x" * (4 << 20)
        self.run.save()
        done, bad = threading.Event(), []

        def writer():
            for i in range(25):
                self.run.state["n"] = i
                self.run.save()
            done.set()
        th = threading.Thread(target=writer)
        th.start()
        while not done.is_set():
            try:
                json.loads(self.run.state_file.read_text())
            except ValueError:
                bad.append(1)
        th.join()
        self.assertEqual(bad, [])

    # 6. the scan's limits -------------------------------------------------------
    def test_a_large_file_and_the_email_are_not_skipped(self):
        rig.signin(self.run)
        big = self.home / "big.bin"
        with open(big, "wb") as f:
            f.truncate(rig.BIG_FILE + (1 << 20))
            f.seek(rig.BIG_FILE + 100)
            f.write(EMAIL.encode())
        notes = self.home / "notes.txt"
        notes.write_text(f"mail me at {EMAIL}\n")
        real = rig.redact_file
        rig.redact_file = lambda run, f, emails: False             # the email left where it is
        try:
            kept = rig.scrub(self.run, signins=FAKE, keep_inventory=True)
        finally:
            rig.redact_file = real
        self.assertEqual(kept["leaks_left"], 1)                    # the scan sees the email
        self.assertIn(str(big), kept["deleted_large"])
        self.assertFalse(big.exists())
        report = rig.scrub(self.run, signins=FAKE)
        self.assertIn(str(notes), report["redacted"])
        self.assertEqual(notes.read_text(), "mail me at <account email>\n")
        self.assertEqual(report["leaks_left"], 0)


class SecondHold(Hold):
    """The second review's four points (2026-12-20): each test fails with its fix reverted."""

    def stop(self):
        """cmd_stop as a person runs it: (its report as printed, exit code, run.jsonl)."""
        out, code = io.StringIO(), 0
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            try:
                rig.cmd_stop(argparse.Namespace(run=str(self.run.dir)))
            except SystemExit as e:
                code = e.code
        return out.getvalue(), code, (self.run.dir / "run.jsonl").read_text()

    # 1. the stop report is masked before the inventory goes -------------------
    def test_the_final_stop_report_is_masked_though_the_inventory_is_deleted(self):
        rig.signin(self.run)
        # A file named for the account, holding a token: stop deletes it and names it.
        named = self.home / ".claude" / "projects" / f"{EMAIL}.jsonl"
        named.parent.mkdir(parents=True)
        named.write_text("auth " + FAKE["claude"]["accessToken"])
        printed, code, log = self.stop()
        self.assertEqual(code, 0)
        self.assertFalse((self.home / rig.INVENTORY).exists())     # the cleanup did finish
        report = json.loads(printed.splitlines()[0])
        self.assertTrue(any(p.endswith("<account email>.jsonl") for p in report["signin"]["scrubbed"]))
        self.assert_clean(printed, log)
        self.assertEqual(json.loads(log.splitlines()[-1])["signin"], report["signin"])  # one report

    # 2. an unreadable inventory is not an empty one ---------------------------
    def corrupt(self, how):
        inv = self.home / rig.INVENTORY
        if how == "garbage":
            inv.write_text("{not json")
        else:
            os.chmod(inv, 0)        # rmtree still deletes it if the test fails
        return inv

    def test_stop_with_an_unreadable_inventory_is_incomplete_and_keeps_it(self):
        for how in ("garbage", "unreadable"):
            with self.subTest(how):
                rig.signin(self.run)
                inv = self.corrupt(how)
                printed, code, log = self.stop()
                self.assertEqual(code, 1)
                report = json.loads(printed.splitlines()[0])
                self.assertIn("inventory_unreadable", report["signin"])
                self.assertTrue(any("inventory" in c for c in report["cleanup_incomplete"]))
                self.assertTrue(inv.exists())                         # kept for a retry
                self.assertNotIn("inventory_deleted", report["signin"])
                self.assert_clean(printed, log)
                os.chmod(inv, 0o600)
                inv.unlink()
                self.run = rig.Run(self.run.dir)
                self.run.state.pop("stopped", None)
                self.run.save()

    def test_signin_and_the_log_refuse_an_unreadable_inventory(self):
        rig.signin(self.run)
        inv = self.corrupt("unreadable")
        lines = (self.run.dir / "run.jsonl").read_text()
        with self.assertRaises(rig.InventoryUnreadable):
            rig.signin(self.run)                  # would replace it with this signin's values only
        with self.assertRaises(rig.InventoryUnreadable):
            self.run.log({"cmd": "note", "text": "I saw " + EMAIL})
        self.assertEqual((self.run.dir / "run.jsonl").read_text(), lines)
        os.chmod(inv, 0o600)
        kept = {v["value"] for v in json.loads(inv.read_text())["values"]}
        self.assertIn(FAKE["claude"]["accessToken"], kept)            # the first signin's values

    # 3. the log, the screen files and the PNG page stay inside the run --------
    def started(self):
        """A run that has taken one screen, so screens/, .chrome/ and run.jsonl exist."""
        os.environ["NEWUSER_CHROME"] = "/usr/bin/true"   # writes the page, draws no PNG
        self.addCleanup(os.environ.pop, "NEWUSER_CHROME", None)
        self.run.capture = lambda colour=False: "a stranger's screen"
        self.run.pane = lambda fmt: "0 0 0"
        self.run.screen(quiet=0.0, timeout=1.0)
        for f in ("screens", ".chrome/screen.html", "run.jsonl"):
            self.assertTrue((self.run.dir / f).exists(), f)
        outside = Path(tempfile.mkdtemp(prefix="nu-outside-"))
        self.addCleanup(shutil.rmtree, outside, True)
        return outside

    def swap(self, rel, target):
        """Replace a run path with a link, after the run started."""
        path = self.run.dir / rel
        shutil.rmtree(path) if path.is_dir() and not path.is_symlink() else path.unlink()
        path.symlink_to(target)

    def test_a_log_swapped_for_a_link_is_refused(self):
        outside = self.started()
        victim = outside / "victim.jsonl"
        victim.write_text("keep\n")
        self.swap("run.jsonl", victim)
        with self.assertRaises(rig.Refused):
            self.run.log({"cmd": "note", "text": "hello"})
        self.assertEqual(victim.read_text(), "keep\n")

    def test_a_screens_folder_swapped_for_a_link_is_refused(self):
        outside = self.started()
        self.swap("screens", outside)
        with self.assertRaises(rig.Refused):
            self.run.screen(quiet=0.0, timeout=1.0)
        self.assertEqual(list(outside.iterdir()), [])

    def test_a_png_scratch_folder_swapped_for_a_link_is_refused(self):
        outside = self.started()
        self.swap(".chrome", outside)
        with self.assertRaises(rig.Refused):
            self.run.screen(quiet=0.0, timeout=1.0)
        self.assertEqual(list(outside.iterdir()), [])

    # 4. docker rm's success is not the container's absence --------------------
    def test_rm_succeeds_but_inspect_still_shows_the_container(self):
        self.linux_run()
        calls = []

        def runner(cmd, **kw):
            calls.append(cmd)
            done = lambda code, out="", err="": subprocess.CompletedProcess(cmd, code, out, err)
            if cmd[:3] == ["docker", "inspect", "-f"] and "Labels" in cmd[3]:
                return done(0, "test\n")
            if cmd[:2] == ["docker", "rm"]:
                return done(0, "mesimon-newuser-test\n")       # rm says it worked
            if cmd[:3] == ["docker", "inspect", "-f"]:
                return done(0, "abc\n")                         # and the container is still there
            return done(1)
        report = rig.stop_run(self.run, runner=runner, signins={})
        self.assertIn(["docker", "rm", "-f", "mesimon-newuser-test"], calls)
        self.assertFalse(report["container_gone"])
        self.assertTrue(any(c.startswith("container mesimon-newuser-test") for c in report["cleanup_incomplete"]))
        self.assertEqual(report["signin"]["still_in_container"], ["/home/stranger/.claude/.credentials.json"])
        self.assertTrue((self.home / rig.INVENTORY).exists())


if __name__ == "__main__":
    unittest.main()
