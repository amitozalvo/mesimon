#!/usr/bin/env python3
"""Test boards (T-1463): one command opens a throwaway mesimon board with a
scenario already playing, on scripted agents, so a person can try a phase
of a roadmap before approving it.

    ci/demo/testboard <scenario> [--bin <mesimon>]   lay it, open the board; leaving cleans up
    ci/demo/testboard <scenario> --check [--bin B]   no terminal: play, assert, print, clean up
    ci/demo/testboard <scenario> [--bin B] --hold    print JSON; hold until stdin EOF or signal
    ci/demo/testboard <scenario> [--bin B] --exec command [args ...]   run in the board's repo
    ci/demo/testboard --list                         the scenarios under ci/demo/scenarios/

The headless modes print one JSON object to stdout when the board is ready.
Use it as the environment for external drivers and `REPO` as their cwd.
`--exec` also passes that environment to the command, relays its output and
returns its exit status after cleanup. Put testboard options before `--exec`.
Use `TESTBOARD_DRIVER_TMUX_SOCK` for a separate TUI-driving tmux server so
testboard can stop it too. `--hold` needs stdin kept open while driving.

A scenario with a `[live]` table runs real agents instead (T-1479, `live.py`):
real agy sessions on the model it names, whose hands are their own calls. Its
`--check` is a paid live run; the scripted scenarios are the offline checks.

`<scenario>` is a name under `ci/demo/scenarios/` or a path to a `.toml`.
The default binary is this checkout's `target/debug/mesimon`, else the main
checkout's.

A scenario is one TOML file:

    title = "…"                          the board's README heading
    empty = true                         optional: no tickets, seats or Start here
    offline_forge = true                 optional: demo/walk origin, canned gh, recorded opens
    wake_hold_ms, pane_quiet_ms          optional: held-wake and silent-pane thresholds in ms
    start_here = ["…", …]                the person's steps, one to five, numbered on
                                         a "Start here" ticket atop the first column
    [[ticket]]  name, title, crown?, description?, column?, agent = false?, provider = "agy"?
      move_to = "<column>"               move after filing, including into work-only columns
      steps = [ … ]                      its scripted agent's part, played in the turn
                                         its launch words start. After a turn ends, the next
                                         prompt plays the remaining steps. One kind per step:
        { call = "<tool>", args = {…}, show? }   a board tool; show prints the receipt
        { wait = <seconds> }  { say = "…" }      { turn = "end" | "background" }
        { user_message = "…" }                   a person’s words in the transcript and pane
        { reply = "…" }                          an assistant reply in the transcript and pane
        mark = "<name>" on any step       recorded for --check's `until`
      [ticket.cost_hours]                frozen ledger hours, keyed by UTC hour then model
                                         with token kinds as in costs.json. Pins TZ to UTC.
      [ticket.ask_history]               persisted history on the disposable ticket at startup:
                                         sent, first_send_seconds_ago, model, input_tokens
    [[check]]   one of, in order:
        until = "<ticket>:<mark>"         wait for a mark reached since the last type
                                          (`turn-ended`, `prompt-N`, `steps-done` come free)
        type = "…", into = "<ticket>"     keys typed into its pane, then Enter
        settle = <seconds>
        expect = "<words>", ticket, hands = N, reasons = [ … ] and/or kinds = [ … ]
                                          the open hands in its ticket.toml; kinds
                                          are their asks' kinds in raise order
                                          (`plain` for a hand of words alone)

Everything lives in one new directory under the system temp directory: the
repository (so the board, its daemon and its tmux are its own), and a
`home` the board's processes take as `HOME`, so the board's state, its
machine files and every agent configuration read or written are that
directory's, never the person's. The agents are `scripted_agent.py`
launched in Claude Code's place (`MESIMON_CLAUDE_BIN`, the e2e harness's
seam, on the hook set's road: `MESIMON_CLAUDE_ROAD=hooks`); Codex is disabled. The offline agy scenario uses the e2e pane fixture.

Leaving the board, or a headless run ending, shuts this board's daemon down over
its own `orch.sock`, kills its tmux server by its own socket, and removes
the board's runtime directory and the temp directory. Nothing is stopped by
a process name.
"""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

try:
    import tomllib
except ImportError:  # Python before 3.11
    tomllib = None

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "rig"))
from wire import BoardPaths, Wire, WireError  # noqa: E402
sys.path.insert(0, HERE)
import live  # noqa: E402

SCENARIOS = os.path.join(HERE, "scenarios")
AGENT = os.path.join(HERE, "scripted_agent.py")
START_HERE_TITLE = "Start here"
MAX_START_STEPS = 5
UNTIL_SECONDS = 120
# What the board's processes keep of the person's environment: the terminal
# and the tools on PATH. HOME and SHELL are the test board's own.
KEEP_ENV = ("USER", "LOGNAME", "PATH", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "COLORTERM",
            "TERM_PROGRAM", "TERM_PROGRAM_VERSION", "TMPDIR", "__CF_USER_TEXT_ENCODING",
            "MESIMON_TMUX_BIN", "MESIMON_TEST_WAKE_HOLD_MS")
STEP_KEYS = ("call", "wait", "say", "reply", "user_message", "turn")
# Mesimon's banner and sound ladders' own off (`mesimon-tui/src/notify.rs`).
QUIET = {"MESIMON_NOTIFY": "off", "MESIMON_SOUND": "off"}
CHECK_KEYS = ("until", "expect", "type", "settle")


def say(text="", *, file=None):
    # A closed terminal (the tab shut after `q`) must not stop the cleanup
    # that follows: what cannot be printed is dropped.
    try:
        print(text, file=file, flush=True)
    except OSError:
        pass


class ScenarioError(Exception):
    pass


@contextmanager
def on_signals(handler):
    saved = {}
    for sig in (signal.SIGINT, signal.SIGHUP, signal.SIGTERM):
        try:
            saved[sig] = signal.signal(sig, handler)
        except ValueError:  # a caller outside the main thread cannot install handlers
            pass
    try:
        yield
    finally:
        for sig, old in saved.items():
            signal.signal(sig, old)


@contextmanager
def finish_starting():
    """Record ownership before acting on a signal received during startup."""
    held = []
    with on_signals(lambda sig, _: held.append(sig)):
        yield
    if held:
        raise KeyboardInterrupt


# ---------------------------------------------------------------- scenario


def scenario_path(name):
    if os.path.sep in name or name.endswith(".toml"):
        return os.path.abspath(name)
    return os.path.join(SCENARIOS, f"{name}.toml")


def load_scenario(path):
    if tomllib is None:
        raise ScenarioError("Python 3.11 or later is needed to read a scenario (tomllib)")
    try:
        with open(path, "rb") as f:
            sc = tomllib.load(f)
    except FileNotFoundError:
        raise ScenarioError(f"no scenario at {path}") from None
    except tomllib.TOMLDecodeError as e:
        raise ScenarioError(f"{os.path.basename(path)}: {e}") from None
    return validate(sc)


def validate(sc):
    """The scenario as the launcher reads it, or a ScenarioError naming the
    first thing wrong."""
    steps = sc.get("start_here") or []
    tickets = sc.get("ticket") or []
    if sc.get("empty"):
        if steps or tickets or sc.get("live") or sc.get("check"):
            raise ScenarioError("an empty board takes no tickets, start steps, live seats or checks")
    elif not steps or len(steps) > MAX_START_STEPS:
        raise ScenarioError(f"start_here takes one to {MAX_START_STEPS} steps, not {len(steps)}")
    elif not tickets:
        raise ScenarioError("a scenario needs at least one [[ticket]]")
    if sc.get("live") and sc.get("offline_forge"):
        raise ScenarioError("offline_forge requires a scripted board")
    for key in ("wake_hold_ms", "pane_quiet_ms"):
        if key in sc and (type(sc[key]) is not int or sc[key] <= 0):
            raise ScenarioError(f"{key} needs a positive integer in milliseconds")
    if sc.get("wake_hold_ms", 0) > 600_000:
        raise ScenarioError("wake_hold_ms cannot exceed the ten-minute wake threshold")
    names = set()
    for t in tickets:
        if not t.get("name") or not t.get("title"):
            raise ScenarioError("every [[ticket]] needs a name and a title")
        if t["name"] in names:
            raise ScenarioError(f"two tickets are named {t['name']}")
        names.add(t["name"])
        if "cost_hours" in t:
            hours = t["cost_hours"]
            if ("ask_history" in t or not isinstance(hours, dict) or not hours or
                    not all(hour.isdecimal() and isinstance(models, dict) and models
                            and all(model and isinstance(tokens, dict) and tokens
                                    and all(k in ("in", "out", "rd", "w5m", "w1h")
                                            and type(v) is int and v >= 0 for k, v in tokens.items())
                                    for model, tokens in models.items())
                            for hour, models in hours.items())):
                raise ScenarioError(f"{t['name']}: expected cost_hours by hour, model and token kind")
        if "ask_history" in t:
            history = t["ask_history"]
            counts = ("sent", "first_send_seconds_ago", "input_tokens")
            if (not isinstance(history, dict)
                    or not all(type(history.get(k)) is int and history[k] > 0 for k in counts)
                    or not isinstance(history.get("model"), str) or not history["model"]):
                raise ScenarioError(f"{t['name']}: ask_history needs positive sent, "
                                    "first_send_seconds_ago, input_tokens and a model")
        if t.get("provider") not in (None, "agy"):
            raise ScenarioError("the scripted providers are Claude (default) and agy")
        if t.get("provider") and (sc.get("live") or t.get("steps") or t.get("agent") is False):
            raise ScenarioError("a scripted agy ticket plays the tool turn on its first prompt")
        for s in t.get("steps") or []:
            if sum(k in s for k in STEP_KEYS) != 1 and set(s) - {"mark"}:
                raise ScenarioError(f"{t['name']}: a step is one of {', '.join(STEP_KEYS)}: {s}")
            if "turn" in s and s["turn"] not in ("end", "background"):
                raise ScenarioError(f"{t['name']}: a part's turn starts on its launch words; "
                                    f"a turn ends with end or background: {s}")
    try:
        live.validate(sc)
    except live.LiveError as e:
        raise ScenarioError(str(e)) from None
    files = sc.get("files") or {}
    if not isinstance(files, dict):
        raise ScenarioError("files is a table of path = text")
    for path, text in files.items():
        repo_path(path)
        if not isinstance(text, str):
            raise ScenarioError(f"files: {path} needs its text")
    if sum(1 for t in tickets if t.get("crown")) > 1:
        raise ScenarioError("a board has one crown")
    for c in sc.get("check") or []:
        if sum(k in c for k in CHECK_KEYS) != 1:
            raise ScenarioError(f"a check step is one of {', '.join(CHECK_KEYS)}: {c}")
        if "until" in c and c["until"].partition(":")[0] not in names:
            raise ScenarioError(f"until names no ticket: {c['until']}")
        if "expect" in c:
            if c.get("ticket") not in names:
                raise ScenarioError(f"expect names no ticket: {c}")
            if not any(k in c for k in ("hands", "reasons", "kinds")):
                raise ScenarioError(f"expect needs hands, reasons or kinds: {c}")
        if "type" in c and c.get("into") not in names:
            raise ScenarioError(f"type names no ticket to type into: {c}")
    return sc


def repo_path(path):
    """A `[files]` path as the repository-relative path it must be: plain,
    inside the repository, and not under `.git` or the board's `.mesimon`.
    A ScenarioError names one that is not."""
    norm = os.path.normpath(path) if isinstance(path, str) and path else ""
    parts = norm.split(os.sep)
    if (not norm or os.path.isabs(path) or norm == "." or ".." in path.split("/")
            or "\\" in path or parts[0] in (".git", ".mesimon")):
        raise ScenarioError(f"files: {path!r} is not a path inside the repository")
    return norm


# The keys that leave a pane, as the board's footer spells them, where the
# board's tmux cannot be asked: its conf binds both (ctrl+5 is the one no
# keyboard layout moves).
LEAVE_KEYS = "ctrl+5 (or ctrl+])"


def start_here_text(sc, leave=LEAVE_KEYS):
    """The numbered steps, `{leave}` in them naming the keys that leave a
    pane on this board."""
    return "\n".join(f"{i}. {s.replace('{leave}', leave)}"
                     for i, s in enumerate(sc["start_here"], 1)) + "\n"


def leave_keys(tmux, sock):
    """The keys the board's tmux binds to leave a pane (`detach-client` in
    its root table), as the footer spells them; None where it cannot say."""
    out = subprocess.run([tmux, "-S", sock, "list-keys", "-T", "root"],
                         capture_output=True, text=True)
    if out.returncode != 0:
        return None
    keys = []
    for line in out.stdout.splitlines():
        parts = line.split()
        if "detach-client" in parts and len(parts) > 3:
            key = parts[3]
            if key.startswith("C-"):
                keys.append("ctrl+" + key[2:])
    # The layout-independent one first: ctrl+] is Esc on some layouts.
    keys.sort(key=lambda k: k != "ctrl+5")
    if not keys:
        return None
    return keys[0] + "".join(f" (or {k})" for k in keys[1:])


def machine_lessons(state_root, real_root):
    """A read-only copy of the person's own machine state the board's keys
    and lessons read: `prefs.json` (their machine preferences) and
    `welcomed` (the intro seen), and the first-focus practice marked passed
    where they passed it on a board of their own, so no first-run lesson
    stands in the way. Reads theirs, writes only the copy."""
    if not os.path.isdir(real_root):
        return None
    copied = []
    for name in ("prefs.json", "welcomed"):
        src = os.path.join(real_root, name)
        if os.path.isfile(src):
            dst = os.path.join(state_root, name)
            shutil.copyfile(src, dst)
            os.chmod(dst, 0o444)
            copied.append(name)
    # Only a board's own directory (its sixteen-hex-digit project key)
    # says the person passed the practice there.
    board = re.compile(r"[0-9a-f]{16}")
    try:
        passed = any(board.fullmatch(d) and os.path.isfile(os.path.join(real_root, d, "gate-passed"))
                     for d in os.listdir(real_root))
    except OSError:
        passed = False
    return copied, passed


# ---------------------------------------------------------------- ticket files


def open_hands(ticket_file):
    """The reasons of every hand open in a parsed `ticket.toml`: each row of
    an `open_hands` array (phase 1's hands for the person), and each `raised`
    table holding a `reason` (a v7 hand, or the crown's worker mark),
    wherever it sits, and nothing under a closed hand's record
    (`closed_hands`, `hand_done`, `closed_keys`)."""
    found = []

    def walk(node, key=None):
        if key in ("closed_hands", "hand_done", "closed_keys"):
            return
        if key == "open_hands" and isinstance(node, list):
            found.extend(h["reason"] for h in node if isinstance(h, dict) and "reason" in h)
            return
        if isinstance(node, dict):
            if key == "raised" and "reason" in node:
                found.append(node["reason"])
                return
            for k, v in node.items():
                walk(v, k)
        elif isinstance(node, list):
            for v in node:
                walk(v, key)

    walk(ticket_file)
    return found


def open_kinds(ticket_file):
    """The kind of every hand in a parsed `ticket.toml`'s `open_hands`, in
    raise order: its typed ask's kind (phase 2's `decision`, `question`,
    `step`, `notice`), or `plain` for a hand raised with words alone."""
    return [(h.get("ask") or {}).get("kind") or "plain"
            for h in ticket_file.get("open_hands") or [] if isinstance(h, dict)]


def judge(c, reasons, kinds=()):
    """One `expect`: (passed, what was found)."""
    ok = True
    if "hands" in c:
        ok = ok and len(reasons) == int(c["hands"])
    if "reasons" in c:
        ok = ok and sorted(reasons) == sorted(c["reasons"])
    if "kinds" in c:
        ok = ok and list(kinds) == list(c["kinds"])
    found = f"{len(reasons)} open" + (": " + "; ".join(reasons) if reasons else "")
    if "kinds" in c:
        found += f" (kinds {', '.join(kinds) or 'none'})"
    return ok, found


# ---------------------------------------------------------------- the board


def default_bin():
    """This checkout's build (a ticket worktree tries its own phase), else
    the main checkout's."""
    own = os.path.join(HERE, "..", "..", "target", "debug", "mesimon")
    if os.access(own, os.X_OK):
        return os.path.realpath(own)
    out = subprocess.run(["git", "-C", HERE, "rev-parse", "--path-format=absolute",
                          "--git-common-dir"], capture_output=True, text=True)
    if out.returncode != 0:
        return None
    return os.path.join(os.path.dirname(out.stdout.strip()), "target", "debug", "mesimon")


def tmux_bin(binary, path):
    """`mesimon_backend_tmux::tmux_bin`'s ladder: the seam, `mesimon-tmux`
    beside the binary, then PATH."""
    if os.environ.get("MESIMON_TMUX_BIN"):
        return os.environ["MESIMON_TMUX_BIN"]
    sibling = os.path.join(os.path.dirname(binary), "mesimon-tmux")
    if os.path.exists(sibling):
        return sibling
    return shutil.which("tmux", path=path) or "tmux"


def quote(s):
    return "'" + s.replace("'", "'\\''") + "'"


class TestBoard:
    def __init__(self, sc, binary):
        self.sc = sc
        self.bin = os.path.abspath(binary)
        self.tmp = os.path.realpath(tempfile.mkdtemp(prefix="mesimon-testboard-"))
        self.home = os.path.join(self.tmp, "home")
        self.repo = os.path.join(self.tmp, "repo")
        self.paths = None
        self.pid = None
        self.proc = None    # the daemon as this launcher started it, to reap
        self.driver = None  # the --exec child, to reap
        self.driver_sock = None
        self.interrupted = []  # signals that arrived during the cleanup
        self.keys = {}      # scenario name -> short key
        self.ids = {}       # scenario name -> ticket id
        self.sessions = {}  # scenario name -> session id
        self.env = None
        # Headless boards start with a fresh Mesimon machine configuration.
        self.isolated = False
        self.report = say
        self.gate_passed = False
        self.live = sc.get("live")
        self.groups = set()  # process groups the board's processes held
        self.send_briefs = True  # a live seat's brief goes in once it is warm
        self.agy = None     # (agy's path, the model's label) on a live board

    # ---- lay

    def tmux(self):
        return tmux_bin(self.bin, (self.env or {}).get("PATH"))

    def roots(self):
        """The board's daemon, tmux servers and wrapped command."""
        roots = [p.pid for p in (self.proc, self.driver) if p is not None and p.poll() is None]
        if self.pid and self.pid not in roots:
            roots.append(self.pid)
        sockets = (self.paths.tmux_sock, self.driver_sock) if self.paths else ()
        for sock in sockets:
            if not sock or not os.path.exists(sock):
                continue
            try:
                out = subprocess.run([self.tmux(), "-S", sock,
                                      "display-message", "-p", "#{pid}"],
                                     capture_output=True, text=True, timeout=5)
            except subprocess.TimeoutExpired:
                continue
            if out.stdout.strip().isdigit():
                roots.append(int(out.stdout.strip()))
        return roots

    def remember(self):
        """What the board owns now (`live.owned`); its process groups are
        kept, so a helper that outlives its pane is still the board's."""
        roots = self.roots()
        table = live.process_table()
        pids, self.groups = live.owned(table, roots, self.groups)
        return {p: table[p][2] for p in pids}

    def lay(self):
        if self.live:
            self.agy = live.preflight(self.live["model"])
        os.makedirs(self.home)
        os.makedirs(self.repo)
        os.makedirs(os.path.join(self.tmp, "bin"))
        path = os.environ.get("PATH", "/usr/bin:/bin")
        if self.sc.get("offline_forge"):
            path = os.path.join(self.tmp, "bin") + os.pathsep + path
            for fixture in ("gh", "record-open"):
                shutil.copy2(Path(HERE, "testdata", fixture), Path(self.tmp, "bin", fixture))
        with open(os.path.join(self.home, ".profile"), "w") as f:
            f.write(f"PATH={quote(path)}\nexport PATH\n")
        with open(os.path.join(self.home, ".gitconfig"), "w") as f:
            f.write("[user]\n\tname = test board\n\temail = testboard@localhost\n"
                    "[init]\n\tdefaultBranch = main\n")
        # The intro plays once per machine; this HOME is a machine of its own.
        state_root = os.path.join(self.home, ".local", "state", "mesimon")
        os.makedirs(state_root)
        real = os.path.join(os.path.expanduser("~"), ".local", "state", "mesimon")
        lessons = machine_lessons(state_root, real) if not self.isolated else None
        copied, self.gate_passed = lessons or ([], False)
        if "welcomed" not in copied:
            with open(os.path.join(state_root, "welcomed"), "w") as f:
                f.write("skipped board testboard\n")
        claude = os.path.join(self.tmp, "bin", "claude")
        with open(claude, "w") as f:
            f.write(f"#!/bin/sh\nexec {quote(sys.executable)} -B {quote(AGENT)} "
                    f"--board {quote(os.path.join(self.tmp, 'agents.json'))} \"$@\"\n")
        os.chmod(claude, 0o755)
        none = os.path.join(self.tmp, "bin", "not-installed")
        self.env = {k: os.environ[k] for k in KEEP_ENV if k in os.environ}
        if any("cost_hours" in t for t in self.sc.get("ticket", [])):
            self.env["TZ"] = "UTC"
        if "wake_hold_ms" in self.sc:
            self.env["MESIMON_TEST_WAKE_HOLD_MS"] = str(self.sc["wake_hold_ms"])
        if "pane_quiet_ms" in self.sc:
            self.env["MESIMON_PANE_QUIET_MS"] = str(self.sc["pane_quiet_ms"])
        self.env.update({
            "HOME": self.home, "SHELL": "/bin/sh", "PATH": path,
            "MESIMON_CLAUDE_BIN": claude, "MESIMON_CLAUDE_ROAD": "hooks",
            "MESIMON_CODEX_BIN": none, "MESIMON_AGY_BIN": none,
            "MESIMON_AGY_HOME": os.path.join(self.home, "agy"),
            "CODEX_HOME": os.path.join(self.home, "codex"),
            "MESIMON_CLAUDE_HOME": os.path.join(self.home, ".claude"),
            "MESIMON_NO_UPDATE_CHECK": "1", "MESIMON_NO_DAEMON_RESTART": "1",
            "MESIMON_DETACHED": "1",
        })
        if self.sc.get("offline_forge"):
            self.env.update(MESIMON_OPEN=str(Path(self.tmp, "bin", "record-open")),
                            MESIMON_GIT_FETCH="0", GIT_ALLOW_PROTOCOL="file")
        if any(t.get("provider") == "agy" for t in self.sc.get("ticket", [])):
            fake = Path(self.tmp, "fake_agy.py")
            shutil.copyfile(Path(HERE, "../../crates/mesimon/tests/common/fake_agy.py"), fake)
            fake.chmod(0o700)
            home = Path(self.tmp, "agy-home")
            home.mkdir()
            (home / "settings.json").write_text(json.dumps({"trustedWorkspaces": [self.repo]}))
            (Path(self.tmp) / "lazy-registry").touch()
            (Path(self.tmp) / "walk-tool-turn").touch()
            (Path(self.tmp) / "unique-conversations").touch()
            self.env.update(MESIMON_AGY_BIN=str(fake), MESIMON_AGY_HOME=str(home))
        if self.live:
            # No scripted agent on a live board: its seats are agy's alone.
            self.env["MESIMON_CLAUDE_BIN"] = none
            self.env.update(live.lay_agy(self.tmp, self.home, self.agy[0], self.repo))
        # A test board makes no sound and posts no banner, whatever the
        # copied preferences say: both ladders' own off, last so nothing
        # overrides it, in the daemon's and the board client's environment.
        self.env.update(QUIET)
        self.git("init", "-q", "-b", "main")
        with open(os.path.join(self.repo, "README.md"), "w") as f:
            f.write(f"# {self.sc.get('title', 'test board')}\n\nA throwaway test board.\n")
        for rel, text in (self.sc.get("files") or {}).items():
            path = os.path.join(self.repo, repo_path(rel))
            # Written only where it resolves inside the repository.
            inside = os.path.realpath(os.path.dirname(path)) + os.sep
            if not (inside + "x").startswith(os.path.realpath(self.repo) + os.sep):
                raise ScenarioError(f"files: {rel!r} is not a path inside the repository")
            os.makedirs(os.path.dirname(path), exist_ok=True)
            with open(path, "w") as f:
                f.write(text)
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "a test board")
        if self.sc.get("offline_forge"):
            self.git("remote", "add", "origin", "https://github.com/demo/walk.git")
        self.paths = BoardPaths(self.repo)
        self.paths.state_dir = os.path.join(state_root, self.paths.proj16)
        self.paths.daemon_log = os.path.join(self.paths.state_dir, "daemon.log")
        os.makedirs(self.paths.state_dir, mode=0o700)
        if self.gate_passed:
            # The first-focus practice, passed on the person's own boards.
            with open(os.path.join(self.paths.state_dir, "gate-passed"), "w") as f:
                f.write("passed on the person's own board\n")
        self.start_daemon()
        with self.wire(connect_for=30) as w:
            self.pid = w.hello.get("daemon_pid")
            layout = self.fill(w)
            if layout is None:  # The empty scenario is ready as soon as setup lands.
                return
            start, first = layout
        histories = [(t["name"], t["ask_history"]) for t in self.sc["ticket"] if "ask_history" in t]
        costs = [(t["name"], t["cost_hours"]) for t in self.sc["ticket"] if "cost_hours" in t]
        if histories or costs:
            # Seed only fresh tickets, with the writer stopped and before any agent starts.
            self._stop_daemon()
            self._reap_daemon()
            self.seed_histories(histories, costs)
            self.start_daemon()
        with self.wire(connect_for=30) as w:
            self.pid = w.hello.get("daemon_pid")
            self.start_tickets(w, start, first)

    def start_daemon(self):
        with open(self.paths.daemon_log, "ab") as log, finish_starting():
            self.proc = subprocess.Popen([self.bin, "daemon", "--repo", self.repo],
                                         stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                                         env=self.env, start_new_session=True, cwd=self.repo)
            self.groups.add(self.proc.pid)

    def seed_histories(self, histories, costs):
        now = time.time_ns() // 1_000_000
        path = Path(self.paths.state_dir, "costs.json")
        ledger = json.loads(path.read_text()) if path.exists() else {"schema_version": 1, "tickets": {}}
        for name, history in histories:
            ticket = Path(self.repo, ".mesimon", "board", "tickets", self.keys[name], "ticket.toml")
            first = now - 1000 * history["first_send_seconds_ago"]
            ticket.write_text(f"asks_sent = {history['sent']}\nfirst_ask_ms = {first}\n"
                              + ticket.read_text())
            hour = str(now // 3_600_000)
            ledger["tickets"][self.ids[name]] = {
                "hours": {hour: {history["model"]: {"in": history["input_tokens"]}}},
                "conversations": {},
            }
        for name, hours in costs:
            ledger["tickets"][self.ids[name]] = {"hours": hours, "conversations": {}}
        path.write_text(json.dumps(ledger))

    def git(self, *args):
        out = subprocess.run(["git", "-C", self.repo, *args], capture_output=True, text=True,
                             env=self.env)
        if out.returncode != 0:
            raise RuntimeError(f"git {args[0]}: {out.stderr.strip()}")

    def wire(self, connect_for=5):
        return Wire(self.paths.orch_sock, client="testboard", connect_for=connect_for)

    def fill(self, w):
        merge_into = "pull_requests" if self.sc.get("offline_forge") else "main"
        w.request({"cmd": "apply_setup", "template": "kanban", "noun": "PR", "merge_into": merge_into,
                   "workspace": "shared_checkout", "agent_tools": "full"})
        if self.sc.get("empty"):
            return
        columns = [c["name"] for c in w.board()["columns"]]
        first = columns[0]
        work = "TODO" if "TODO" in columns else columns[min(1, len(columns) - 1)]
        tickets = self.sc["ticket"]
        for t in tickets:
            tid = w.create_ticket(t.get("column", work), t["title"], tier=t.get("provider"))
            self.ids[t["name"]] = tid
            if t.get("description"):
                w.write_note(tid, t["description"])
            if t.get("move_to"):
                w.move(tid, t["move_to"])
        start = w.create_ticket(first, START_HERE_TITLE)
        board = w.board()
        for t in board["tickets"]:
            for name, tid in self.ids.items():
                if t["id"] == tid:
                    self.keys[name] = t["short_key"]
        return start, first

    def start_tickets(self, w, start, first):
        tickets = self.sc["ticket"]
        # The parts, by ticket key: what each pane's scripted agent plays.
        with open(os.path.join(self.tmp, "agents.json"), "w") as f:
            json.dump({"agents": {self.keys[t["name"]]: {"name": t["name"],
                                                         "steps": t.get("steps") or [],
                                                         "companion": bool(t.get("companion"))}
                                  for t in tickets}}, f, indent=1)
        for t in tickets:
            if t.get("crown"):
                w.crown(self.ids[t["name"]])
        if self.live:
            live.configure(self, w, self.live["model"], self.agy[1])
        for t in tickets:
            if t.get("agent") is False:
                continue
            if self.live:
                self.sessions[t["name"]] = live.start(self, w, t["name"], self.report)
                continue
            # Launched as Shift+Enter launches: its words submitted, which
            # start the turn its part plays in.
            r = w.spawn(self.ids[t["name"]], t.get("provider", "claude"), submit_prompt=True)
            self.sessions[t["name"]] = r.get("id")
        # The steps once the board's tmux runs, naming the keys it binds.
        leave = leave_keys(tmux_bin(self.bin, self.env.get("PATH")), self.paths.tmux_sock)
        w.write_note(start, start_here_text(self.sc, leave or LEAVE_KEYS))
        # Start here last, so it is the top of the first column whatever a
        # spawn moved.
        w.move(start, first, None)

    # ---- open

    def client_env(self):
        return {k: v for k, v in self.env.items() if k != "MESIMON_DETACHED"}

    def open(self):
        say(f"  board: {self.repo}")
        say("  quitting the board (Esc, then Quit mesimon) stops it and removes everything")
        old = signal.signal(signal.SIGINT, signal.SIG_IGN)
        # While the board is open, what it owns is remembered every few
        # seconds (`remember`), so its cleanup knows a pane's helpers.
        done = threading.Event()

        def watch():
            while not done.wait(5):
                try:
                    self.remember()
                except OSError:
                    pass

        watcher = threading.Thread(target=watch, daemon=True)
        watcher.start()
        try:
            subprocess.run([self.bin], cwd=self.repo, env=self.client_env())
        finally:
            done.set()
            watcher.join(timeout=10)
            signal.signal(signal.SIGINT, old)

    def headless(self, command):
        # Keep the driver socket on the same short path as the board's sockets.
        self.driver_sock = os.path.join(self.paths.rt_dir, "driver.sock")
        env = dict(self.client_env(), REPO=self.repo, MESIMON_BIN=self.bin, TMPDIR=self.tmp,
                   TESTBOARD_TMP=self.tmp, TESTBOARD_RUNTIME_DIR=self.paths.rt_dir,
                   TESTBOARD_STATE_DIR=self.paths.state_dir,
                   TESTBOARD_ORCH_SOCK=self.paths.orch_sock,
                   TESTBOARD_HOOK_SOCK=os.path.join(self.paths.rt_dir, "hook.sock"),
                   TESTBOARD_TMUX_SOCK=self.paths.tmux_sock,
                   TESTBOARD_DRIVER_TMUX_SOCK=self.driver_sock, TESTBOARD_TMUX_BIN=self.tmux(),
                   TESTBOARD_DAEMON_PID=str(self.pid or self.proc.pid))
        print(json.dumps(env), flush=True)
        if command is None:
            if sys.stdin is None:
                return 0
            fd = sys.stdin.fileno()
            while True:
                readable, _, _ = select.select([fd], [], [], 5)
                if readable and not os.read(fd, 4096):
                    return 0
                self.remember()
        with finish_starting():
            self.driver = subprocess.Popen(command, env=env, cwd=self.repo,
                                           start_new_session=True)
            self.groups.add(self.driver.pid)
        while True:
            try:
                code = self.driver.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.remember()
            else:
                return code if code >= 0 else 128 - code

    # ---- check

    def marks(self, name, since_ms=0):
        """The marks `name`'s agent reached, at or after `since_ms`."""
        try:
            with open(os.path.join(self.tmp, "marks", f"{name}.log")) as f:
                rows = [line.split(" ", 1) for line in f if " " in line]
        except OSError:
            return []
        return [m.strip() for at, m in rows if int(at) >= since_ms]

    def ticket_file(self, name):
        path = os.path.join(self.repo, ".mesimon", "board", "tickets", self.keys[name],
                            "ticket.toml")
        with open(path, "rb") as f:
            return tomllib.load(f)

    def type_into(self, name, text):
        sid = self.sessions.get(name)
        if not sid:
            raise RuntimeError(f"{name} has no session to type into")
        tmux = self.tmux()
        # `SessionRecord::sid16`: the id's first sixteen hex digits.
        target = sid.replace("-", "")[:16]
        for keys in (["-l", text], ["Enter"]):
            out = subprocess.run([tmux, "-S", self.paths.tmux_sock, "send-keys", "-t", target,
                                  *keys], capture_output=True, text=True)
            if out.returncode != 0:
                raise RuntimeError(f"typing into {name}'s pane: {out.stderr.strip()}")
            time.sleep(0.2)

    def check(self):
        """Play the scenario's `check` steps; (passed, failed) assertions."""
        passed = failed = 0
        t0, typed_ms = time.time(), 0
        def at():
            return f"{time.time() - t0:5.1f}s"

        for c in self.sc.get("check") or []:
            if "until" in c:
                # A mark counts once reached after the last `type`, so a
                # turn that ended before the person's words is not theirs.
                name, _, mark = c["until"].partition(":")
                deadline = time.time() + float(c.get("within", UNTIL_SECONDS))
                while mark not in self.marks(name, typed_ms) and time.time() < deadline:
                    time.sleep(0.25)
                if mark not in self.marks(name, typed_ms):
                    say(f"  {at()}  FAIL  {name} never reached {mark} "
                        f"(it reached: {', '.join(self.marks(name)) or 'nothing'})")
                    return passed, failed + 1
                say(f"  {at()}  ·     {name} reached {mark}")
            elif "settle" in c:
                time.sleep(float(c["settle"]))
            elif "type" in c:
                typed_ms = int(time.time() * 1000)
                self.type_into(c["into"], c["type"])
                say(f"  {at()}  ·     typed into {c['into']}'s pane: {c['type']}")
            elif "expect" in c:
                f = self.ticket_file(c["ticket"])
                ok, found = judge(c, open_hands(f), open_kinds(f))
                want = " and ".join(
                    ([f"{c['hands']} open"] if "hands" in c else [])
                    + ([f"reasons {c['reasons']}"] if "reasons" in c else [])
                    + ([f"kinds {c['kinds']}"] if "kinds" in c else []))
                say(f"  {at()}  {'pass' if ok else 'FAIL'}  {c['expect']}: "
                    f"{c['ticket']} wants {want}, has {found}")
                passed, failed = passed + ok, failed + (not ok)
        return passed, failed

    # ---- clean up

    def clean(self):
        """This board's daemon by its own socket, its tmux by its own
        socket, then whatever else the board owned, then its runtime
        directory and the temp directory. Every step runs whatever the one
        before it did, and a Ctrl+C, a closed terminal or a TERM that comes
        meanwhile is held until the end (`interrupted`). Returns what is
        left, by name: empty only when it is all gone."""
        self.interrupted = []
        with on_signals(lambda sig, _: self.interrupted.append(sig)):
            return self._clean()

    def _clean(self):
        problems = []

        def step(what, act):
            try:
                act()
            except Exception as e:  # noqa: BLE001 -- named, and the next step still runs
                problems.append(f"{what}: {type(e).__name__}: {e}")

        owned = {}
        if self.paths:
            step("reading what the board owns", lambda: owned.update(self.remember()))
            if self.driver is not None:
                step("stopping the wrapped command", lambda: reap(self.driver))
            if self.driver_sock:
                step("stopping the driver's tmux server",
                     lambda: self._stop_tmux(self.driver_sock))
            # Include helpers that started as the driver was being stopped.
            if self.driver is not None or self.driver_sock:
                step("reading what the board still owns", lambda: owned.update(self.remember()))
            step("asking the daemon to stop", self._stop_daemon)
            step("waiting for the daemon", self._reap_daemon)
            step("stopping the tmux server", lambda: self._stop_tmux(self.paths.tmux_sock))
        # Whatever the board owned that outlived its daemon and tmux (an
        # agy helper), by the process and command it had: never another
        # process that happens to name the board's path.
        step("stopping what the board owned", lambda: stop_owned(owned))
        if self.paths:
            step("removing the runtime directory",
                 lambda: shutil.rmtree(self.paths.rt_dir, ignore_errors=True))
        step("removing the temp directory", lambda: shutil.rmtree(self.tmp, ignore_errors=True))
        # What is left, by evidence rather than by what was asked.
        try:
            left = survivors(owned)
        except Exception as e:  # noqa: BLE001
            left = []
            problems.append(f"reading what is left: {type(e).__name__}: {e}")
        for pid, command in left:
            problems.append(f"still running: pid {pid} {command[:120]}")
        for sock in (self.paths.tmux_sock, self.driver_sock) if self.paths else ():
            if sock and os.path.lexists(sock):
                problems.append(f"tmux socket still there: {sock}")
        for what, path in ((("runtime directory", self.paths.rt_dir),) if self.paths else ()) \
                + (("temp directory", self.tmp),):
            if os.path.lexists(path):
                problems.append(f"{what} not removed: {path}")
        return problems

    def _stop_tmux(self, sock):
        if os.path.exists(sock):
            subprocess.run([self.tmux(), "-S", sock, "kill-server"], capture_output=True,
                           timeout=10)

    def _stop_daemon(self):
        try:
            with self.wire(connect_for=0.5) as w:
                self.pid = w.hello.get("daemon_pid") or self.pid
                try:
                    w.shutdown()
                except (WireError, OSError, ConnectionError):
                    pass
        except (WireError, OSError):
            pass  # no daemon on the socket: it already stopped

    def _reap_daemon(self):
        """The daemon gone, and reaped when this launcher started it: an
        exited child stays a zombie that `kill(pid, 0)` still finds, and the
        wait for it used to run its whole bound before anything else."""
        if self.proc is not None:
            reap(self.proc, grace=10)
        if not self.pid or (self.proc and self.pid == self.proc.pid):
            return
        deadline = time.monotonic() + 10
        while not gone(self.pid) and time.monotonic() < deadline:
            time.sleep(0.1)
        if not gone(self.pid):
            signal_quietly(self.pid, signal.SIGTERM)


def reap(proc, grace=0):
    """Reap a child; bound each wait even if it ignores TERM."""
    try:
        proc.wait(timeout=grace)
        return
    except subprocess.TimeoutExpired:
        pass
    for sig in (signal.SIGTERM, signal.SIGKILL):
        proc.send_signal(sig)
        try:
            proc.wait(timeout=3)
            return
        except subprocess.TimeoutExpired:
            pass
    raise RuntimeError(f"pid {proc.pid} did not exit after SIGKILL")


def signal_quietly(pid, sig):
    """`os.kill`, where a process that already exited is no error."""
    try:
        os.kill(pid, sig)
    except ProcessLookupError:
        pass


def gone(pid, states=None):
    """Whether `pid` has exited: no such process, or a zombie (exited and
    not yet reaped by its parent)."""
    if not alive(pid):
        return True
    states = live.process_states() if states is None else states
    return states.get(pid, "Z").startswith("Z")


def survivors(owned):
    """The processes of `owned` (`{pid: command}`) still running as the
    same command: a reused pid running something else is not the board's."""
    table, states = live.process_table(), live.process_states()
    return [(p, c) for p, c in owned.items()
            if p in table and table[p][2] == c and not states.get(p, "Z").startswith("Z")]


def stop_owned(owned):
    """TERM, then KILL, what the board owned and still runs."""
    for sig in (signal.SIGTERM, signal.SIGKILL):
        pids = [p for p, _ in survivors(owned)]
        for pid in pids:
            signal_quietly(pid, sig)
        deadline = time.time() + 5
        while pids and time.time() < deadline:
            time.sleep(0.1)
            pids = [p for p, _ in survivors(owned)]
        if not pids:
            return


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def main(argv=None):
    ap = argparse.ArgumentParser(prog="ci/demo/testboard", description=__doc__.split("\n\n")[0])
    ap.add_argument("scenario", nargs="?")
    ap.add_argument("--bin", help="the mesimon binary (default: the checkout's build)")
    mode = ap.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="no terminal: play, assert, clean up")
    mode.add_argument("--hold", action="store_true", help="print JSON and hold until stdin EOF")
    mode.add_argument("--exec", dest="command", nargs=argparse.REMAINDER, metavar="COMMAND",
                      help="print JSON and run a command in the test repo, then clean up")
    ap.add_argument("--keep", action="store_true", help="leave everything in place (debugging)")
    ap.add_argument("--no-briefs", action="store_true",
                    help="live: start and warm the seats but send no brief (no model call)")
    ap.add_argument("--list", action="store_true", help="list the scenarios")
    a = ap.parse_args(argv)
    if a.command == []:
        ap.error("--exec requires a command")
    headless = a.hold or a.command is not None
    if headless and a.keep:
        ap.error("--keep conflicts with --hold and --exec")
    if a.list or not a.scenario:
        for n in sorted(os.listdir(SCENARIOS)):
            if n.endswith(".toml"):
                say(n[:-5])
        return 0 if a.list else 2
    report = (lambda text: say(text, file=sys.stderr)) if headless else say
    try:
        sc = load_scenario(scenario_path(a.scenario))
    except ScenarioError as e:
        report(f"testboard: {e}")
        return 2
    binary = a.bin or default_bin()
    if not binary or not os.access(binary, os.X_OK):
        report(f"testboard: no mesimon binary at {binary}: build it, or name one with --bin")
        return 2

    interrupted = []
    cleaning = False

    def leave(sig, _):
        interrupted.append(sig)
        if len(interrupted) == 1 and not cleaning:
            raise KeyboardInterrupt

    with on_signals(leave):
        board = None
        code = 0
        try:
            with finish_starting():
                board = TestBoard(sc, binary)
            board.isolated = a.check or headless
            board.send_briefs = not a.no_briefs
            board.report = report
            report(f"▶ {sc.get('title', a.scenario)} on {binary}")
            board.lay()
            report("  " + ", ".join(f"{n} is {k}" for n, k in board.keys.items())
                   + f"; board {board.paths.proj16}")
            code = play(board, a, headless, report)
        except KeyboardInterrupt:
            report("  stopped")
            code = 130
        except live.LiveError as e:
            report(f"testboard: live board stopped: {e}")
            code = 1
        except (WireError, RuntimeError, OSError) as e:
            report(f"testboard: {e}")
            code = 1
        finally:
            cleaning = True
            if board is not None:
                if a.keep:
                    report(f"  kept: {board.tmp} (daemon pid {board.pid})")
                else:
                    cleanup_code = dispose(board, report)
                    code = code or cleanup_code
    return code or (130 if interrupted else 0)


def play(board, args, headless, report):
    names = [t["name"] for t in board.sc.get("ticket", []) if t.get("agent") is not False]
    if args.check:
        if board.live:
            # The paid check's gate: every ticket's first hand of its own,
            # on the named model, before anything is judged.
            report(f"  live: agy on {board.agy[1]} ({board.live['model']}); waiting for each "
                   f"ticket's first hand of its own (Ctrl+C stops and cleans up)")
            with board.wire() as w:
                got = live.Watch(board, board.live["model"], board.agy[1], report).wait(
                    w, names, float(board.live.get("first_hand_minutes", 10)))
            for n, g in got.items():
                report(f"  verified {n}: agy launched --model {g['launched']}; transcript model "
                       f"{', '.join(g['model'])}; hand {g['hand']['id'] or '(no id on this build)'} "
                       f"from its raise_hand call")
            with board.wire() as w:
                passed, failed = live.check(board, w, names, report)
            live.summary(board, names, report)
        else:
            passed, failed = board.check()
        report(f"{'PASS' if not failed else 'FAIL'}: {passed} passed, {failed} failed")
        return 1 if failed else 0

    # The board is ready as soon as its seats are ready. Hands arrive while
    # the person or driver uses it.
    steps = []
    if board.live:
        report(f"  live: agy on {board.agy[1]} ({board.live['model']}); "
               + ("briefs sent; " if board.send_briefs else "no briefs sent; ")
               + "hands arrive as the agents raise them")
        if board.send_briefs:
            steps = [live.Followups(board, t["name"], t["followups"], report)
                     for t in board.sc["ticket"] if t.get("followups")]
    started = []
    try:
        for step in steps:
            with finish_starting():
                step.start()
                started.append(step)
        if headless:
            code = board.headless(args.command)
        else:
            board.open()
            code = 0
    finally:
        for step in started:
            step.stop.set()
        for step in started:
            step.join(timeout=10)
    if board.live:
        for step in steps:
            report(f"  {step.name}: {step.sent - 1} of {len(step.texts)} next steps sent")
        live.summary(board, names, report)
        live.report(board, names, report)
    return code


def dispose(board, report):
    report("  cleaning up: stopping the daemon, its tmux servers and the agents")
    problems = board.clean()
    if problems:
        report("  cleanup incomplete:")
        for problem in problems:
            report(f"    {problem}")
        return 1
    report("  cleaned up: daemon stopped, tmux servers and agents stopped, temp directory removed")
    return 130 if board.interrupted else 0


if __name__ == "__main__":
    sys.exit(main())
