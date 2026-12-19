"""The fresh-user rig's own checks: the stable-screen wait and the cleanup.

    python3 -B ci/newuser/rig_test.py
"""
import os
from pathlib import Path
import re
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

    def test_text_goes_literal_and_escape_gets_its_gap(self):
        run = FakeRun()
        run.send_keys(["Escape", "j", "Enter"])
        (t0, esc), (t1, j), (_, enter) = run.sent
        self.assertEqual(esc[-1], "Escape")
        self.assertEqual(j[-2:], ("-l", "j"))
        self.assertEqual(enter[-1], "Enter")
        self.assertGreaterEqual(t1 - t0, rig.ESC_GAP - 0.02)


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


if __name__ == "__main__":
    unittest.main()
