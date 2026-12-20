#!/usr/bin/env python3
"""The fresh-user rig: a stranger's terminal for new-user walks (T-1968).

A walker drives mesimon through this as a brand-new user would: an empty
HOME, the public install line, a small project repo, and one terminal of a
fixed size. Every step lands in the run directory's run.jsonl with the screen
as text and as a PNG, so a judge can replay the walk. ci/newuser/WALKER.md is
the walker's brief; this file is the machinery and the walker never reads it.

    rig start --variant mac|mac-nocommit|mac-codex-only|linux
    rig keys <key or text>...      tmux key names (Enter, Escape, C-c, Up) or literal text
    rig screen [--until RE]        wait for a stable screen; print it; save .txt/.ansi/.png
    rig shell <cmd>                a second terminal tab: run, record the output
    rig signin                     at an agent's login screen: copy the person's sign-ins in
    rig note|score|fail ...        the walker's own words, into run.jsonl
    rig status                     the run's variant, paths and what is still alive
    rig stop                       kill only this run's processes, delete the copied
                                   sign-ins; keep its files

The run is --run DIR, else $NEWUSER_RUN, else the newest run (runs/current).
Runs live in $NEWUSER_RUNS (default ~/.local/state/mesimon-newuser/runs). The
stranger's HOME is short, under /private/tmp/nu-<id>, because mesimon puts
Unix sockets under it (a socket path has 104 bytes on macOS); the run
directory links to it as `home`.

What the Mac stranger has: launchd's PATH, Apple's /etc/zprofile, a ~/.zshrc
holding only the line Claude Code's installer asks for (`export
PATH="$HOME/.local/bin:$PATH"`), the variant's agent CLIs linked into
~/.local/bin where their installers put them, and a git identity. mesimon
reads the login shell's environment for agents (daemon/src/shellenv.rs), so
a PATH given any other way never reaches them. No login and no agent config:
Claude Code and Codex each ask to sign in, and `rig signin` (the person's
choice, 2026-12-19) then copies the person's own sign-ins in without their
refresh tokens; `rig stop` deletes them (see the signin section).

Not isolated: mesimon's runtime folder is /tmp/mesimon-<uid>, per user, not
per HOME, so the stranger's board can see this user's own open boards
(Setup's "Like another board" lists them). The rig never touches them; stop
finds the run's processes by HOME=<its home> in their environment, and
their descendants, and kills nothing else. linux runs in a container of
the sandbox's host image (ci/sandbox.sh builds it) as a user `stranger`.
"""
import argparse
import datetime as dt
import html
import json
import os
from pathlib import Path
import re
import secrets
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time

VARIANTS = ("mac", "mac-nocommit", "mac-codex-only", "linux")
DEFAULT_TOOLS = {"mac": ("claude",), "mac-nocommit": ("claude",),
                 "mac-codex-only": ("codex",), "linux": ()}
INSTALL_LINE = "curl -fsSL https://mesimon.dev/install.sh | sh"
SITE_URL = "https://mesimon.dev/"
README_URL = "https://raw.githubusercontent.com/amitozalvo/mesimon/main/README.md"
LINUX_IMAGE = "mesimon-sandbox-host"
PROJECT = "pantry"
SHELLS = {"zsh", "-zsh", "bash", "-bash", "sh"}
# Spinners animate for as long as an agent works; a screen whose only motion
# is one is stable. Braille is mesimon's spinner (and Claude Code's).
SPINNER = re.compile("[\u2800-\u28ff\u00b7\u2722\u2733\u2736\u273b\u273d\u2217]")
TMUX_KEY = re.compile(
    r"^(?:[CMS]-)*(?:Enter|Escape|Esc|Tab|BTab|Space|BSpace|Up|Down|Left|Right|Home|End|"
    r"PageUp|PageDown|PgUp|PgDn|PPage|NPage|DC|IC|F(?:[1-9]|1[0-2]))$|^(?:[CM]-)+.$")
KEY_GAP = 0.3
ESC = re.compile(r"\x1b(?:\[([0-9;:?]*)([A-Za-z])|\][^\x07\x1b]*(?:\x07|\x1b\\)|[()][0-9A-B]|.)")


def now_iso():
    return dt.datetime.now().astimezone().isoformat(timespec="milliseconds")


# --- the stable-screen wait ---------------------------------------------------

def normalize(text):
    """The screen as stability judges it: spinners masked, trailing blanks dropped."""
    return "\n".join(SPINNER.sub("~", line).rstrip() for line in text.split("\n")).rstrip("\n")


def wait_stable(read, *, quiet=1.0, timeout=30.0, interval=0.1, until=None,
                clock=time.monotonic, sleep=time.sleep):
    """Poll read() until the screen settles; return (last read, how it settled).

    "stable": the normalized screen held for `quiet` seconds. "cycling": it
    still moves, but for 2 x `quiet` seconds only through shapes this wait
    already saw (a lesson that alternates two lines). "timeout": neither by
    `timeout`, and the last read still comes back, never an exception, so a
    screen that never settles is still a step. With `until` (a compiled
    regex) the screen must also match it to settle.
    """
    start = clock()
    last, seen, since_change, since_new = None, set(), start, start
    while True:
        value = read()
        shape = normalize(value)
        t = clock()
        if shape != last:
            last, since_change = shape, t
        if shape not in seen:
            seen.add(shape)
            since_new = t
        if until is None or until.search(value):
            if t - since_change >= quiet:
                return value, "stable"
            if len(seen) > 1 and t - since_new >= 2 * quiet:
                return value, "cycling"
        if t - start >= timeout:
            return value, "timeout"
        sleep(interval)


# --- processes this run started -------------------------------------------------

def ps_table():
    """(pid, ppid, command, environment) of every process this user may read.

    `ps -E` appends the environment to the command; the environment is what
    it adds to plain `ps`'s command, so a HOME=... in a command's arguments
    is never taken for one. macOS hides the environment of Apple's own
    binaries (/bin/zsh, /bin/sleep): those are found as descendants.
    """
    def read(*flags):
        out = subprocess.run(["ps", *flags, "-ww", "-axo", "pid=,ppid=,command="], capture_output=True,
                             text=True, check=False).stdout
        rows = {}
        for line in out.splitlines():
            parts = line.strip().split(None, 2)
            if len(parts) >= 2 and parts[0].isdigit() and parts[1].isdigit():
                rows[int(parts[0])] = (int(parts[1]), parts[2] if len(parts) == 3 else "")
        return rows
    plain, full = read(), read("-E")
    rows = []
    for pid, (ppid, command) in plain.items():
        with_env = full.get(pid, (ppid, command))[1]
        env = with_env[len(command):] if with_env.startswith(command) else ""
        rows.append((pid, ppid, command, env))
    return rows


def ancestors(rows, pid):
    parent = {p: pp for p, pp, _, _ in rows}
    seen = set()
    while pid in parent and pid not in seen and pid > 1:
        seen.add(pid)
        pid = parent[pid]
    return seen


def pids_with_home(rows, home, me=None):
    """Processes whose environment holds HOME=<home>, and all their descendants.

    Only this run starts a process with that HOME, and what such a process
    starts is the run's too. This process and its ancestors are never taken.
    """
    token = "HOME=" + str(home)
    me = os.getpid() if me is None else me
    spared = ancestors(rows, me) | {me}
    found = {pid for pid, _, _, env in rows if token in env.split()}
    children = {}
    for pid, ppid, _, _ in rows:
        children.setdefault(ppid, []).append(pid)
    todo = list(found)
    while todo:
        for child in children.get(todo.pop(), []):
            if child not in found:
                found.add(child)
                todo.append(child)
    return sorted(found - spared)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    # A zombie answers kill(0); it is gone for our purposes.
    stat = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True,
                          text=True, check=False).stdout.strip()
    return bool(stat) and not stat.startswith("Z")


def terminate(pids, grace, clock=time.monotonic):
    """SIGTERM, wait up to `grace`, SIGKILL what is left. Returns the killed ones."""
    for pid in pids:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
    end = clock() + grace
    while clock() < end and any(alive(p) for p in pids):
        time.sleep(0.1)
    killed = [p for p in pids if alive(p)]
    for pid in killed:
        try:
            os.kill(pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    return killed


def stop_home(home, table=ps_table, grace=5.0, rounds=4):
    """Stop every process carrying this HOME: mesimon daemons first, then the rest.

    Repeated, because a board client that outlives its daemon starts a new one:
    the caller kills the run's own terminal (and the client in it) first.
    """
    report = {"daemons": [], "terminated": [], "sigkilled": []}
    for _ in range(rounds):
        rows = table()
        found = [p for p in pids_with_home(rows, home) if alive(p)]
        if not found:
            break
        commands = {pid: command for pid, _, command, _ in rows}
        daemons = [p for p in found if re.search(r"mesimon\S*\s+daemon", commands[p])]
        report["daemons"] += daemons
        report["sigkilled"] += terminate(daemons, grace)
        rest = [p for p in pids_with_home(table(), home) if alive(p)]
        report["terminated"] += rest
        report["sigkilled"] += terminate(rest, grace)
    report["left"] = [p for p in pids_with_home(table(), home) if alive(p)]
    return report


# --- the PNG ------------------------------------------------------------------

def xterm256(n):
    base = ["#1d1f21", "#cc6666", "#b5bd68", "#f0c674", "#81a2be", "#b294bb", "#8abeb7", "#c5c8c6",
            "#666666", "#d54e53", "#b9ca4a", "#e7c547", "#7aa6da", "#c397d8", "#70c0b1", "#eaeaea"]
    if n < 16:
        return base[n]
    if n < 232:
        n -= 16
        steps = [0, 95, 135, 175, 215, 255]
        return "#%02x%02x%02x" % (steps[n // 36], steps[n // 6 % 6], steps[n % 6])
    g = 8 + (n - 232) * 10
    return "#%02x%02x%02x" % (g, g, g)


FG, BG = "#d4d4d4", "#1b1d21"


def sgr(state, params):
    codes = [p for p in re.split("[;:]", params)] if params else ["0"]
    i = 0
    while i < len(codes):
        c = int(codes[i] or 0)
        if c == 0:
            state.clear()
        elif c in (1, 2, 3, 4, 7, 8, 9):
            state[{1: "b", 2: "dim", 3: "i", 4: "u", 7: "rev", 8: "hide", 9: "s"}[c]] = True
        elif c in (21, 22, 23, 24, 27, 28, 29):
            for k in {21: ("u",), 22: ("b", "dim"), 23: ("i",), 24: ("u",), 27: ("rev",),
                      28: ("hide",), 29: ("s",)}[c]:
                state.pop(k, None)
        elif 30 <= c <= 37 or 90 <= c <= 97:
            state["fg"] = xterm256(c - 30 if c < 90 else c - 82)
        elif 40 <= c <= 47 or 100 <= c <= 107:
            state["bg"] = xterm256(c - 40 if c < 100 else c - 92)
        elif c in (39, 49):
            state.pop("fg" if c == 39 else "bg", None)
        elif c in (38, 48, 58):
            key = {38: "fg", 48: "bg", 58: None}[c]
            mode = codes[i + 1] if i + 1 < len(codes) else ""
            if mode == "5" and i + 2 < len(codes):
                if key:
                    state[key] = xterm256(int(codes[i + 2] or 0))
                i += 2
            elif mode == "2" and i + 4 < len(codes):
                rgb = [int(x or 0) for x in codes[i + 2:i + 5]]
                if key:
                    state[key] = "#%02x%02x%02x" % tuple(rgb)
                i += 4
        i += 1


def ansi_to_html(lines, cursor=None):
    """Rows of tmux capture-pane -e output as HTML spans, one div a row."""
    rows = []
    state = {}
    for y, line in enumerate(lines):
        out, col, pos = [], 0, 0
        def emit(text):
            nonlocal col
            for ch in text:
                fg, bg = state.get("fg", FG), state.get("bg", BG)
                if state.get("rev"):
                    fg, bg = bg, fg
                css = [f"color:{fg}"]
                if bg != BG:
                    css.append(f"background:{bg}")
                if state.get("b"):
                    css.append("font-weight:bold")
                if state.get("dim"):
                    css.append("opacity:.6")
                if state.get("i"):
                    css.append("font-style:italic")
                deco = [d for d, k in (("underline", "u"), ("line-through", "s")) if state.get(k)]
                if deco:
                    css.append("text-decoration:" + " ".join(deco))
                if cursor == (col, y):
                    css.append("outline:1px solid #e0e0e0;outline-offset:-1px")
                glyph = " " if state.get("hide") else ch
                out.append(f'<span style="{";".join(css)}">{html.escape(glyph)}</span>')
                col += 1
        for m in ESC.finditer(line):
            emit(line[pos:m.start()])
            if m.group(2) == "m":
                sgr(state, m.group(1))
            pos = m.end()
        emit(line[pos:])
        if cursor and cursor[1] == y and cursor[0] >= col:
            out.append(" " * (cursor[0] - col))
            out.append('<span style="outline:1px solid #e0e0e0;outline-offset:-1px"> </span>')
        rows.append("<div>" + "".join(out) + "</div>")
    return rows


def chrome_binary():
    if os.environ.get("NEWUSER_CHROME"):
        return os.environ["NEWUSER_CHROME"]
    cache = Path.home() / "Library/Caches/ms-playwright"
    shells = sorted(cache.glob("chromium_headless_shell-*/chrome-headless-shell-*/chrome-headless-shell"),
                    key=lambda p: int(re.sub(r"\D", "", p.parts[-3]) or 0))
    if shells:
        return str(shells[-1])
    for app in ("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                "/Applications/Chromium.app/Contents/MacOS/Chromium"):
        if os.path.exists(app):
            return app
    return shutil.which("chromium") or shutil.which("google-chrome")


def render_png(lines, cols, rows, png, cursor=None, scratch=None, check=None):
    """Draw the screen with headless Chromium. Returns the PNG path or None (and why).

    `check(path)` vets every path written here (the run's check_write) and
    raises to refuse one.
    """
    check = check or (lambda path: path)
    chrome = chrome_binary()
    if not chrome:
        return None, "no headless Chromium (set NEWUSER_CHROME or install Playwright's)"
    cell_w, cell_h, pad = 8.43, 16, 10
    width, height = int(cols * cell_w + 2 * pad) + 4, rows * cell_h + 2 * pad
    body = "".join(ansi_to_html(lines, cursor))
    page = f"""<!doctype html><meta charset="utf-8"><style>
html,body{{margin:0;background:{BG};}}
#s{{padding:{pad}px;font:14px/{cell_h}px Menlo,"SF Mono",monospace;color:{FG};white-space:pre;}}
#s div{{height:{cell_h}px;overflow:hidden;}}
</style><div id="s">{body}</div>"""
    scratch = Path(check(Path(scratch or tempfile.mkdtemp())))
    scratch.mkdir(parents=True, exist_ok=True)
    page_file = check(scratch / "screen.html")
    atomic_write(page_file, page, 0o644)
    check(scratch / "profile")
    check(png)
    cmd = [chrome, "--headless", "--disable-gpu", "--hide-scrollbars", "--no-first-run",
           "--force-device-scale-factor=1", f"--user-data-dir={scratch / 'profile'}",
           f"--window-size={width},{height}", f"--screenshot={png}", page_file.as_uri()]
    try:
        subprocess.run(cmd, capture_output=True, timeout=60, check=False)
    except subprocess.TimeoutExpired:
        return None, "headless Chromium timed out"
    return (str(png), None) if Path(png).exists() else (None, "headless Chromium wrote no PNG")


# --- the run ------------------------------------------------------------------

def runs_root():
    return Path(os.environ.get("NEWUSER_RUNS") or Path.home() / ".local/state/mesimon-newuser/runs")


class Run:
    def __init__(self, path):
        self.dir = Path(path).resolve()
        self.state_file = self.dir / "rig.json"
        self.state = json.loads(self.state_file.read_text()) if self.state_file.exists() else {}

    @classmethod
    def find(cls, arg):
        path = arg or os.environ.get("NEWUSER_RUN") or runs_root() / "current"
        run = cls(path)
        if not run.state:
            sys.exit(f"rig: no run at {path} (rig start makes one; --run or NEWUSER_RUN names one)")
        return run

    def save(self):
        # Atomic: a kill mid-write must not lose what stop needs.
        atomic_write(self.state_file, json.dumps(self.state, indent=2) + "\n", 0o644)

    def redactor(self):
        """Every value signin copied this run, from the inventory in its HOME."""
        return Redactor(load_inventory(self)["values"]) if self.state.get("home") else Redactor([])

    @property
    def home(self):
        return self.state["home"]

    @property
    def linux(self):
        return self.state["variant"] == "linux"

    def next_step(self):
        self.state["step"] = self.state.get("step", 0) + 1
        self.save()
        return self.state["step"]

    def log(self, record, redactor=None):
        """Append a record, masked by `redactor` (default: the inventory as it stands)."""
        masked = (redactor or self.redactor()).obj(record)
        record = {"step": self.next_step(), "time": now_iso(), **masked}
        path = check_write(self, self.dir / "run.jsonl")
        fd = os.open(path, os.O_WRONLY | os.O_APPEND | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0), 0o644)
        with os.fdopen(fd, "a", encoding="utf-8") as f:
            f.write(json.dumps(record, ensure_ascii=False) + "\n")
        return record

    def tmux(self, *args, check=True):
        cmd = [self.state["tmux"], "-L", self.state["socket"], *args]
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=15)
        if check and r.returncode:
            sys.exit(f"rig: tmux {' '.join(args)} failed: {r.stderr.strip()}")
        return r.stdout

    def env(self):
        return dict(self.state["env"])

    # --- the screen -----------------------------------------------------------

    def capture(self, colour=False):
        args = ["capture-pane", "-p", "-t", "walk"] + (["-e"] if colour else [])
        return self.tmux(*args)

    def pane(self, fmt):
        return self.tmux("display-message", "-p", "-t", "walk", fmt).strip()

    def shot(self, step, label, text_lines, ansi_lines, cursor=None):
        """Save text, colour text and PNG for a step; return their paths."""
        screens = check_write(self, self.dir / "screens")
        screens.mkdir(exist_ok=True)
        stem = f"{step:03d}-{label}"
        txt, ansi = screens / f"{stem}.txt", screens / f"{stem}.ansi"
        atomic_write(check_write(self, txt), "\n".join(text_lines) + "\n", 0o644)
        atomic_write(check_write(self, ansi), "\n".join(ansi_lines) + "\n", 0o644)
        cols, rows = self.state["size"]
        png, why = render_png(ansi_lines, cols, max(rows, len(ansi_lines)), screens / f"{stem}.png",
                              cursor, self.dir / ".chrome", check=lambda path: check_write(self, path))
        return {"screen_text": str(txt.relative_to(self.dir)), "screen_ansi": str(ansi.relative_to(self.dir)),
                "png": str(Path(png).relative_to(self.dir)) if png else None,
                **({"png_error": why} if why else {})}

    def screen(self, quiet=1.0, timeout=30.0, until=None, label="screen"):
        cols, rows = self.state["size"]
        _, settled = wait_stable(self.capture, quiet=quiet, timeout=timeout,
                                   until=re.compile(until) if until else None)
        ansi = self.capture(colour=True)
        cur = self.pane("#{cursor_x} #{cursor_y} #{cursor_flag}").split()
        cursor = (int(cur[0]), int(cur[1])) if len(cur) == 3 and cur[2] == "1" else None
        # Redacted before anything is printed or written: the text, the ANSI,
        # the HTML and so the PNG all come from the masked cells.
        ansi_lines, text_lines = self.redactor().rows((ansi.split("\n") + [""] * rows)[:rows])
        step = self.state.get("step", 0) + 1
        files = self.shot(step, label, text_lines, ansi_lines, cursor)
        rec = self.log({"cmd": "screen", "settled": settled, "until": until, **files})
        return "\n".join(l.rstrip() for l in text_lines).rstrip("\n"), rec

    def send_keys(self, keys, literal=False):
        """Send each key, with a person's pause after an Escape or typed text.

        A terminal app reads ESC and a byte close behind it as one Alt chord
        (two rig calls 50 ms apart did exactly that), and Codex reads an Enter
        right behind typed text as part of a paste, which it does not submit.
        """
        for key in keys:
            is_text = literal or not TMUX_KEY.match(key)
            gap_from = self.state.get("esc_at", 0) or (0 if is_text else self.state.get("text_at", 0))
            wait = gap_from + KEY_GAP - time.time()
            if wait > 0:
                time.sleep(wait)
            if is_text:
                self.tmux("send-keys", "-t", "walk", "-l", key)
            else:
                self.tmux("send-keys", "-t", "walk", key)
            self.state["esc_at"] = time.time() if not is_text and key in ("Escape", "Esc") else 0
            self.state["text_at"] = time.time() if is_text else 0
        self.save()

    def wait_prompt(self, timeout):
        """Until the pane's shell is back at its prompt (no foreground child)."""
        def read():
            if self.linux:
                lines = [l for l in self.capture().split("\n") if l.strip()]
                return "prompt" if lines and lines[-1].rstrip().endswith("$") else self.capture()
            return "prompt" if self.pane("#{pane_current_command}") in SHELLS else self.capture()
        _, settled = wait_stable(read, quiet=1.0, timeout=timeout, until=re.compile("^prompt$"))
        return settled == "stable"

    # --- the second tab -------------------------------------------------------

    def shell(self, command, timeout):
        cwd = self.state.get("cwd") or self.home
        if self.linux:
            script = f"cd {shlex.quote(cwd)} 2>/dev/null; {command}\n__rc=$?; echo \"__RIG_CWD=$PWD\"; exit $__rc"
            cmd = ["docker", "exec", "-u", "stranger", "-e", "LANG=C.UTF-8", "-e", "TERM=xterm-256color", self.state["container"],
                   "bash", "-lc", script]
            env = None
        else:
            script = f"cd {shlex.quote(cwd)} 2>/dev/null; {command}\n__rc=$?; echo \"__RIG_CWD=$PWD\"; exit $__rc"
            cmd = ["/bin/zsh", "-l", "-i", "-c", script]  # what a terminal tab runs
            env = self.env()
        try:
            r = subprocess.run(cmd, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                               timeout=timeout)
            out, code = r.stdout + r.stderr, r.returncode
        except subprocess.TimeoutExpired as e:
            out = (e.stdout or b"").decode(errors="replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
            out += f"\n[rig: no exit after {timeout}s; stopped]"
            code = None
        m = re.search(r"^__RIG_CWD=(.*)$", out, re.M)
        if m:
            self.state["cwd"] = m.group(1)
            self.save()
        out = re.sub(r"^__RIG_CWD=.*\n?", "", out, flags=re.M)
        prompt = "stranger$ " if self.linux else "% "
        # Shell output may carry its own SGR; the PNG reads it and drops other
        # escapes. Redacted before it is printed, written or drawn.
        ansi_lines, text_lines = self.redactor().rows([prompt + command] + out.rstrip("\n").split("\n"))
        step = self.state.get("step", 0) + 1
        files = self.shot(step, "shell", text_lines, ansi_lines)
        self.log({"cmd": "shell", "command": command, "exit": code, "cwd": self.state.get("cwd"), **files})
        return "\n".join(text_lines[1:]), code


# --- start ----------------------------------------------------------------------

PANTRY = {
    "README.md": "# pantry\n\nA tiny command-line list of what is in the kitchen.\n\n"
                 "```sh\npython3 -m pantry add rice 2\npython3 -m pantry list\n```\n",
    ".gitignore": "__pycache__/\n*.pyc\n.venv/\npantry.json\n",
    "pyproject.toml": "[project]\nname = \"pantry\"\nversion = \"0.1.0\"\nrequires-python = \">=3.9\"\n",
    "pantry/__init__.py": "\"\"\"What is in the kitchen.\"\"\"\n",
    "pantry/__main__.py": (
        "import json\nimport sys\nfrom pathlib import Path\n\nSTORE = Path(\"pantry.json\")\n\n\n"
        "def load():\n    return json.loads(STORE.read_text()) if STORE.exists() else {}\n\n\n"
        "def main(argv):\n    items = load()\n    if argv[:1] == [\"add\"] and len(argv) == 3:\n"
        "        items[argv[1]] = items.get(argv[1], 0) + int(argv[2])\n"
        "        STORE.write_text(json.dumps(items, indent=2))\n"
        "    elif argv[:1] == [\"list\"]:\n        for name, count in sorted(items.items()):\n"
        "            print(f\"{name}: {count}\")\n    else:\n"
        "        print(\"usage: pantry add <item> <count> | pantry list\")\n        return 2\n    return 0\n\n\n"
        "if __name__ == \"__main__\":\n    sys.exit(main(sys.argv[1:]))\n"),
    "tests/test_pantry.py": (
        "from pantry.__main__ import main\n\n\n"
        "def test_usage(capsys):\n    assert main([]) == 2\n    assert \"usage\" in capsys.readouterr().out\n"),
}
IDENTITY = ("Sam Stranger", "sam@stranger.invalid")


def write_project(where):
    for rel, text in PANTRY.items():
        f = where / rel
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text)


def fetch_text(url):
    r = subprocess.run(["curl", "-fsSL", "--max-time", "20", url], capture_output=True, check=False)
    return r.stdout.decode(errors="replace") if r.returncode == 0 else None


def html_to_text(page):
    page = re.sub(r"(?is)<(script|style)[^>]*>.*?</\1>", "", page)
    page = re.sub(r"(?i)<br\s*/?>|</(p|div|h[1-6]|li|pre|section|tr)>", "\n", page)
    page = re.sub(r"(?i)<a [^>]*href=\"([^\"]+)\"[^>]*>(.*?)</a>", r"\2 [\1]", page)
    text = html.unescape(re.sub(r"<[^>]+>", "", page))
    return re.sub(r"\n\s*\n+", "\n\n", "\n".join(l.strip() for l in text.splitlines())).strip() + "\n"


def stranger_env(home, tmp):
    user = os.environ.get("USER") or os.getlogin()
    return {
        "HOME": str(home), "USER": user, "LOGNAME": user, "SHELL": "/bin/zsh",
        "TERM": "xterm-256color", "COLORTERM": "truecolor", "LANG": "en_US.UTF-8",
        "TMPDIR": str(tmp) + "/",
        # What launchd hands a terminal; /etc/zprofile and ~/.zshrc build the rest.
        "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
    }


def cmd_start(args):
    variant = args.variant
    rid = f"{variant}-{dt.datetime.now():%Y%m%d-%H%M%S}-{secrets.token_hex(2)}"
    run_dir = runs_root() / rid
    run_dir.mkdir(parents=True)
    short = Path(f"/private/tmp/nu-{secrets.token_hex(3)}")
    # The agent CLIs sit where their own installers put them (Claude Code's
    # native installer and Codex's standalone one both use ~/.local/bin), and
    # ~/.zshrc holds the one line Claude Code's installer asks for. Nothing of
    # mesimon's, no login, no agent config.
    home, tmp = short / "home", short / "tmp"
    tools = home / ".local" / "bin"
    for d in (home, tmp) + ((tools,) if variant != "linux" else ()):
        d.mkdir(parents=True)
    (run_dir / "home").symlink_to(home)
    cols, rows = (int(x) for x in args.size.split("x"))
    tools_wanted = tuple(t for t in (args.tools.split(",") if args.tools is not None else DEFAULT_TOOLS[variant]) if t)
    for tool in tools_wanted:
        real = shutil.which(tool)
        if not real:
            sys.exit(f"rig: {tool} is not on this machine's PATH, so the stranger cannot have it")
        (tools / tool).symlink_to(os.path.realpath(real))
    tmux = shutil.which("tmux")
    if not tmux:
        sys.exit("rig: tmux is not on PATH (the stranger's terminal is a private tmux server)")
    if variant != "linux":
        (home / ".zshrc").write_text('export PATH="$HOME/.local/bin:$PATH"\n')
    env = stranger_env(home, tmp)
    state = {"variant": variant, "id": rid, "home": str(home), "short": str(short), "tmp": str(tmp),
             "tools": list(tools_wanted), "size": [cols, rows], "socket": f"mesimon-newuser-{rid}",
             "tmux": tmux, "env": env, "step": 0, "cwd": str(home), "started": now_iso()}
    run = Run(run_dir)
    run.state = state

    # What a stranger has besides the terminal: the site and the README.
    (run_dir / "stranger").mkdir()
    site = fetch_text(SITE_URL)
    (run_dir / "stranger" / "mesimon.dev.txt").write_text(html_to_text(site) if site else "(mesimon.dev did not load)\n")
    readme = fetch_text(README_URL)
    (run_dir / "stranger" / "README.md").write_text(readme or "(the public README did not load)\n")

    if variant == "linux":
        if subprocess.run(["docker", "info"], capture_output=True).returncode:
            sys.exit("rig: Docker is not running. The linux variant needs Docker Desktop up; "
                     "the rig never opens it.")
        if subprocess.run(["docker", "image", "inspect", LINUX_IMAGE], capture_output=True).returncode:
            sys.exit(f"rig: no {LINUX_IMAGE} image; build it with "
                     f"docker build -t {LINUX_IMAGE} -f ci/sandbox/host.Dockerfile ci/sandbox")
        name = f"mesimon-newuser-{rid}"
        subprocess.run(["docker", "run", "-d", "--init", "--name", name, "--label", f"mesimon-newuser={rid}",
                        "--entrypoint", "sleep", LINUX_IMAGE, "infinity"], check=True, capture_output=True)
        state["container"] = name
        # A person, not root: the image's root carries the sandbox's git identity.
        subprocess.run(["docker", "exec", name, "useradd", "-m", "-s", "/bin/bash", "stranger"],
                       check=True, capture_output=True)
        state["cwd"] = "/home/stranger"
        pane = [shutil.which("docker"), "exec", "-it", "-u", "stranger", "-w", "/home/stranger", "-e", "TERM=xterm-256color",
                "-e", "COLORTERM=truecolor", "-e", "LANG=C.UTF-8", "-e", "SHELL=/bin/bash", name, "bash", "-l"]
    else:
        pane = ["env", "-u", "TMUX", "-u", "TMUX_PANE", "-u", "TERM_PROGRAM", "-u", "TERM_PROGRAM_VERSION",
                "TERM=xterm-256color", "/bin/zsh", "-l"]
    run.save()
    conf = run_dir / "tmux.conf"
    conf.write_text("set -g status off\nset -g escape-time 10\nset -g window-size manual\n"
                    "set -g history-limit 10000\nset -g default-terminal xterm-256color\n")
    # The terminal's own environment: the stranger's on a Mac. On linux the
    # stranger is inside the container and the terminal is this machine's
    # docker client, which needs this user's HOME (~/.docker) and PATH.
    outer = env if variant != "linux" else {
        k: os.environ[k] for k in ("HOME", "USER", "LOGNAME", "PATH", "LANG") if k in os.environ}
    outer = {**outer, "TERM": "xterm-256color"}
    subprocess.run(["env", "-i", *(f"{k}={v}" for k, v in outer.items()), tmux, "-L", state["socket"], "-f", str(conf),
                    "new-session", "-d", "-s", "walk", "-c", str(home), "-x", str(cols), "-y", str(rows), shlex.join(pane)],
                   check=True)
    run.log({"cmd": "start", "variant": variant, "tools": list(tools_wanted), "home": str(home),
             "size": [cols, rows], "socket": state["socket"], "container": state.get("container")})
    if not run.wait_prompt(30):
        print("rig: the stranger's shell did not reach a prompt in 30 s", file=sys.stderr)
    run.screen(label="terminal")

    # Agents commit; a developer with a repo has a git identity and nothing else of ours.
    git_id = f"git config --global user.name {shlex.quote(IDENTITY[0])} && " \
             f"git config --global user.email {IDENTITY[1]}"
    if variant == "linux":
        subprocess.run(["docker", "exec", "-u", "stranger", state["container"], "bash", "-c", git_id], check=True)
    else:
        subprocess.run(["/bin/sh", "-c", git_id], env=env, check=True)

    if not args.no_install:
        run.send_keys([INSTALL_LINE, "Enter"])
        run.log({"cmd": "keys", "keys": [INSTALL_LINE, "Enter"], "by": "rig"})
        if not run.wait_prompt(300):
            print("rig: install.sh did not return to the prompt in 5 min", file=sys.stderr)
        run.screen(label="install")

    make_repo(run, variant)
    runs_root().joinpath("current").unlink(missing_ok=True)
    runs_root().joinpath("current").symlink_to(run_dir)
    print(f"run  {run_dir}")
    print(f"home {home}")
    print(f"repo {state['repo']}{'' if variant != 'mac-nocommit' else '  (no commits)'}")
    print(f"next rig keys 'cd {state['repo_shown']}' Enter ; rig screen")


def make_repo(run, variant):
    commit = variant != "mac-nocommit"
    steps = "git init -q && git add -A" + (" && git commit -qm 'Start pantry'" if commit else "")
    if variant == "linux":
        with tempfile.TemporaryDirectory() as t:
            write_project(Path(t) / PROJECT)
            ctr = run.state["container"]
            subprocess.run(["docker", "exec", "-u", "stranger", ctr, "mkdir", "-p", "/home/stranger/code"], check=True)
            subprocess.run(["docker", "cp", f"{t}/{PROJECT}", f"{ctr}:/home/stranger/code/{PROJECT}"], check=True,
                           capture_output=True)
            subprocess.run(["docker", "exec", ctr, "chown", "-R", "stranger:stranger", "/home/stranger/code"], check=True)
            subprocess.run(["docker", "exec", "-u", "stranger", "-w", f"/home/stranger/code/{PROJECT}", ctr,
                            "bash", "-c", steps], check=True)
        repo = f"/home/stranger/code/{PROJECT}"
    else:
        where = Path(run.home) / "code" / PROJECT
        write_project(where)
        subprocess.run(["/bin/sh", "-c", steps], cwd=where, env=run.env(), check=True)
        repo = str(where)
    run.state["repo"] = repo
    run.state["repo_shown"] = f"~/code/{PROJECT}"
    run.save()
    run.log({"cmd": "repo", "path": repo, "commits": 1 if commit else 0, "by": "rig"})


# --- signin ---------------------------------------------------------------------
#
# The person's own sign-ins, copied into the throwaway HOME when the walker has
# met and scored a login screen (the person's choice, 2026-12-19), and deleted
# by stop. Only what an agent needs to work: no refresh token, so the copy can
# never refresh and so never rotate (and invalidate) the person's own sign-in;
# an expired copy shows the login screen again.
#
# Every value copied (the tokens and the account email) is listed, before any
# copy is written, in an inventory inside the throwaway HOME. From then on
# every screen, shell output and run.jsonl record is redacted against the whole
# inventory before it is printed or written, so a PNG never holds one; stop
# scans the run against it and deletes it last. Every write or delete here is
# checked to stay inside the run directory or the throwaway HOME.

CLAUDE_SERVICE = "Claude Code-credentials"
CLAUDE_FILE = ".claude/.credentials.json"   # Claude Code's store where it has no keychain
CODEX_FILE = ".codex/auth.json"
INVENTORY = ".rig-signin/inventory.json"
MIN_TOKEN = 16
FRAGMENT = 16             # any 16 characters of a copied value are redacted on a screen
BIG_FILE = 64 << 20       # scanned in chunks; deleted, and said, if it holds a value
MARKS = {"token": "<redacted>", "email": "<account email>"}


class Refused(Exception):
    """A write or delete that would leave the run directory and the throwaway HOME."""


def person_home():
    import pwd
    return Path(pwd.getpwuid(os.getuid()).pw_dir)


def person_signins():
    """The person's sign-ins, read and never changed: {'claude': dict, 'codex': dict}.

    Claude Code keeps its sign-in in the login keychain; a throwaway HOME's
    `security` sees only the System keychain, so the walk's Claude can neither
    find nor touch the person's item and falls back to its credentials file.
    """
    found = {}
    user = os.environ.get("USER") or os.getlogin()
    r = subprocess.run(["security", "find-generic-password", "-a", user, "-s", CLAUDE_SERVICE, "-w"],
                       capture_output=True, text=True, env={**os.environ, "HOME": str(person_home())})
    if r.returncode == 0:
        try:
            oauth = json.loads(r.stdout).get("claudeAiOauth")
        except ValueError:
            oauth = None
        if oauth and oauth.get("accessToken"):
            found["claude"] = oauth
    codex_home = Path(os.environ.get("CODEX_HOME") or person_home() / ".codex")
    try:
        auth = json.loads((codex_home / "auth.json").read_text())
        if auth.get("tokens", {}).get("access_token") or auth.get("OPENAI_API_KEY"):
            found["codex"] = auth
    except (OSError, ValueError):
        pass
    return found


def secret_strings(signins):
    """Every token in the sign-ins, refresh tokens included: never to be found in a run."""
    out = set()
    for key, value in signins.items():
        if key == "claude":
            vals = [value.get("accessToken"), value.get("refreshToken")]
        elif key == "codex":
            t = value.get("tokens") or {}
            vals = [t.get("access_token"), t.get("refresh_token"), t.get("id_token"), value.get("OPENAI_API_KEY")]
        else:
            vals = []
        out |= {v for v in vals if isinstance(v, str) and len(v) >= MIN_TOKEN}
    return out


def copied_tokens(tool, data):
    """The token values a copy written for `tool` holds."""
    if tool == "claude":
        vals = [data["claudeAiOauth"].get("accessToken")]
    else:
        t = data.get("tokens") or {}
        vals = [t.get("access_token"), t.get("id_token"), data.get("OPENAI_API_KEY")]
    return [v for v in vals if isinstance(v, str) and len(v) >= MIN_TOKEN]


def claude_copy(oauth):
    return {"claudeAiOauth": {k: v for k, v in oauth.items() if k not in ("refreshToken", "refreshTokenExpiresAt")}}


def codex_copy(auth):
    copy = json.loads(json.dumps(auth))
    if isinstance(copy.get("tokens"), dict):
        copy["tokens"]["refresh_token"] = ""
    return copy


def account_emails(files):
    for f in files:
        try:
            email = json.loads(Path(f).read_text()).get("oauthAccount", {}).get("emailAddress")
        except (OSError, ValueError, AttributeError):
            continue
        if isinstance(email, str) and "@" in email:
            yield email


def codex_emails(signins):
    """The email inside Codex's id token (a JWT), read in memory."""
    import base64
    token = signins.get("codex", {}).get("tokens", {}).get("id_token") or ""
    try:
        part = token.split(".")[1]
        email = json.loads(base64.urlsafe_b64decode(part + "=" * (-len(part) % 4))).get("email")
    except (IndexError, ValueError, AttributeError):
        return set()
    return {email} if isinstance(email, str) and "@" in email else set()


# --- containment and atomic writes ---------------------------------------------

def roots(run):
    return [run.dir.resolve(), Path(run.home).resolve()]


def inside(run, real):
    return any(real == r or r in real.parents for r in roots(run))


def check_write(run, path):
    """A path a write may use: resolved inside the run, and no symlink on the way."""
    path = Path(path)
    if not inside(run, path.resolve()):
        raise Refused(str(path))
    tops = roots(run)
    for part in [path, *path.parents]:          # from the file up to the run's root
        if part.is_symlink():
            if part != path and part.resolve() in tops:
                break                           # a link to the root itself (run/home)
            raise Refused(str(path))
        if part.resolve() in tops:
            break
    return path


def check_delete(run, path):
    """A path a delete may remove: the entry itself (a link, never its target) inside the run."""
    path = Path(path)
    if not inside(run, path.parent.resolve() / path.name):
        raise Refused(str(path))
    return path


def atomic_write(path, data, mode=0o600):
    """Write a temp file beside `path`, then rename it into place: never half a file."""
    path = Path(path)
    tmp = path.parent / f".{path.name}.{os.getpid()}.{secrets.token_hex(3)}.tmp"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), mode)
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data if isinstance(data, bytes) else data.encode())
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, path)
    except BaseException:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def write_private(run, path, data):
    """A secret file, 0600 in a 0700 folder, inside the run only."""
    path = check_write(run, path)
    path.parent.mkdir(parents=True, exist_ok=True)
    check_write(run, path)
    os.chmod(path.parent, 0o700)
    atomic_write(path, json.dumps(data), 0o600)


def safe_unlink(run, path, report):
    """Delete inside the run, or record the refusal. True when the entry is gone."""
    path = Path(path)
    try:
        check_delete(run, path)
    except Refused:
        if path.exists() or path.is_symlink():
            report.setdefault("refused", []).append(str(path))
        return False
    if path.is_file() or path.is_symlink():
        path.unlink()
        return True
    return False


# --- the inventory and the redactor ---------------------------------------------

class InventoryUnreadable(Exception):
    """The inventory exists but cannot be read or parsed: what signin copied is unknown."""


def load_inventory(run):
    """The inventory: empty only when there is no file (first use).

    A file that cannot be read or parsed raises InventoryUnreadable, so no
    caller takes it for an empty one: signin would overwrite it, stop would
    delete it and call the cleanup complete, a screen would go out unmasked.
    """
    f = Path(run.home) / INVENTORY
    try:
        os.lstat(f)
    except FileNotFoundError:
        return {"values": [], "files": []}
    except OSError as e:
        raise InventoryUnreadable(f"{f}: {e.strerror or e}")
    try:
        inv = json.loads(f.read_text())
    except OSError as e:
        raise InventoryUnreadable(f"{f}: {e.strerror or e}")
    except ValueError as e:
        raise InventoryUnreadable(f"{f}: not JSON ({e})")
    values, files = (inv.get("values", []), inv.get("files", [])) if isinstance(inv, dict) else (None, None)
    if not (isinstance(values, list) and isinstance(files, list)
            and all(isinstance(v, dict) and v.get("kind") in MARKS and isinstance(v.get("value"), str)
                    and v["value"] for v in values)
            and all(isinstance(x, str) for x in files)):
        raise InventoryUnreadable(f"{f}: not an inventory")
    return {"values": values, "files": files}


def read_inventory(run):
    """(inventory, None), or (an empty one, why) when the file is unreadable."""
    try:
        return load_inventory(run), None
    except InventoryUnreadable as e:
        return {"values": [], "files": []}, str(e)


def add_to_inventory(run, values, files):
    """Add (kind, value) pairs and file paths; written before the copies they list."""
    inv = load_inventory(run)
    have = {(v["kind"], v["value"]) for v in inv["values"]}
    inv["values"] += [{"kind": k, "value": v} for k, v in values if (k, v) not in have]
    inv["files"] = sorted(set(inv["files"]) | set(files))
    write_private(run, Path(run.home) / INVENTORY, inv)


class Redactor:
    """Masks every copied value, whole or any FRAGMENT characters of it."""

    def __init__(self, values):
        pieces = {}
        for item in values:
            kind, v = item["kind"], item["value"]
            if len(v) <= FRAGMENT:
                pieces.setdefault(v, kind)
            else:
                for i in range(len(v) - FRAGMENT + 1):
                    pieces.setdefault(v[i:i + FRAGMENT], kind)
        self.pieces = pieces

    def spans(self, text):
        """Merged (start, end, kind) runs of text covered by a piece."""
        if not self.pieces or not text:
            return []
        kind_at = [None] * len(text)
        for piece, kind in self.pieces.items():
            i = text.find(piece)
            while i >= 0:
                for j in range(i, i + len(piece)):
                    if kind_at[j] != "email":
                        kind_at[j] = kind
                i = text.find(piece, i + 1)
        spans, start = [], None
        for i, k in enumerate(kind_at + [None]):
            if k and start is None:
                start, kinds = i, {k}
            elif k:
                kinds.add(k)
            elif start is not None:
                spans.append((start, i, "email" if "email" in kinds else "token"))
                start = None
        return spans

    def text(self, s):
        out, last = [], 0
        for a, b, kind in self.spans(s):
            out += [s[last:a], MARKS[kind]]
            last = b
        return "".join(out + [s[last:]])

    def obj(self, value):
        if isinstance(value, str):
            return self.text(value)
        if isinstance(value, list):
            return [self.obj(v) for v in value]
        if isinstance(value, dict):
            return {k: self.obj(v) for k, v in value.items()}
        return value

    def rows(self, rows):
        """Mask rows of terminal text (SGR kept) cell for cell, the rows read as one stream,
        so a value wrapped across rows or broken by colour codes is still found.
        Returns (masked rows with their escapes, masked plain rows)."""
        positions, stream = [], []
        for r, row in enumerate(rows):
            pos = 0
            for m in list(ESC.finditer(row)) + [None]:
                end = m.start() if m else len(row)
                for k in range(pos, end):
                    positions.append((r, k))
                    stream.append(row[k])
                if m:
                    pos = m.end()
        cells = [list(row) for row in rows]
        for a, b, kind in self.spans("".join(stream)):
            n, mark = b - a, MARKS[kind]
            fill = (mark + "#" * n)[:n] if n >= len(mark) else "#" * n
            for j, ch in enumerate(fill):
                r, k = positions[a + j]
                cells[r][k] = ch
        masked = ["".join(c) for c in cells]
        return masked, [ESC.sub("", m) for m in masked]


def signin(run, signins=None):
    """Copy the sign-ins the stranger's agent CLIs need; return a record without secrets."""
    signins = person_signins() if signins is None else signins
    tools = set(run.state.get("tools") or ()) | ({"claude"} if run.linux else set())
    plan, missing = [], []
    for tool, rel, make in (("claude", CLAUDE_FILE, claude_copy), ("codex", CODEX_FILE, codex_copy)):
        if tool not in tools:
            continue
        if tool not in signins:
            missing.append(tool)
            continue
        if run.linux and tool == "codex":
            continue
        target = f"/home/stranger/{rel}" if run.linux else str(Path(run.home) / rel)
        plan.append((tool, target, make(signins[tool])))
    values = [("token", v) for tool, _, data in plan for v in copied_tokens(tool, data)]
    if any(t == "claude" for t, _, _ in plan):
        values += [("email", e) for e in account_emails([person_home() / ".claude.json"])]
    if any(t == "codex" for t, _, _ in plan):
        values += [("email", e) for e in codex_emails(signins)]
    # The inventory first: a signin stopped halfway leaves nothing stop cannot find.
    add_to_inventory(run, values, [target for _, target, _ in plan])
    copied, files, refused = [], [], []
    for tool, target, data in plan:
        if run.linux:
            subprocess.run(["docker", "exec", "-i", "-u", "stranger", run.state["container"], "sh", "-c",
                            f"umask 077; mkdir -p \"$(dirname {target})\" && cat > {target}"],
                           input=json.dumps(data), text=True, check=True, capture_output=True)
        else:
            try:
                write_private(run, Path(target), data)
            except Refused:
                refused.append(target)
                continue
        files.append(target)
        copied.append(tool)
    before = set(run.state.get("signin", {}).get("tools", []))
    run.state["signin"] = {"files": sorted(set(run.state.get("signin", {}).get("files", []) + files)),
                           "tools": sorted(before | set(copied)), "at": now_iso()}
    run.save()
    # An agent started before its tool had a sign-in can only be at its login
    # screen, which never notices a sign-in made elsewhere: it is stopped, and
    # the board offers to resume it. An agent signed in before is never touched.
    restarted = restart_agents(run, [t for t in copied if t not in before])
    record = {"cmd": "signin", "copied": copied, "missing": missing, "files": files,
              "refresh_tokens": "withheld", "restarted": restarted, "inventory_values": len(values)}
    if refused:
        record["refused"] = refused
    exp = signins.get("claude", {}).get("expiresAt") if "claude" in copied else None
    if exp:
        record["claude_valid_min"] = int((exp / 1000 - time.time()) // 60)
    run.log(record)
    return record


def restart_agents(run, tools):
    """Stop the run's own processes of these agent CLIs; return what was stopped."""
    if not tools:
        return []
    if run.linux:
        # Both enumeration and signaling are confined to this run's user in
        # its container. Match the exact executable name, then signal its PID.
        script = r"""
ps -u stranger -o pid=,comm= | while read -r pid name; do
    for tool do
        if [ "${name##*/}" = "$tool" ] && kill -TERM "$pid" 2>/dev/null; then
            printf '%s %s (in the container)\n' "$tool" "$pid"
        fi
    done
done
"""
        out = subprocess.run(["docker", "exec", "-u", "stranger", run.state["container"],
                              "sh", "-c", script, "restart-agents", *tools],
                             capture_output=True, text=True)
        return out.stdout.splitlines()
    rows = ps_table()
    command = {pid: cmd for pid, _, cmd, _ in rows}
    agents = [p for p in pids_with_home(rows, run.home)
              if os.path.basename(command[p].split(" ")[0]) in tools]
    terminate(agents, 5.0)
    return [f"{os.path.basename(command[p].split(' ')[0])} {p}" for p in agents]


# --- the stop scan --------------------------------------------------------------

def run_files(run):
    """Every regular file under the run directory and its HOME (links not followed)."""
    for root in (Path(run.home), run.dir):
        for dirpath, _, filenames in os.walk(root, followlinks=False):
            for name in filenames:
                f = Path(dirpath) / name
                if not f.is_symlink() and f.is_file():
                    yield f


def file_has(path, needles, chunk=8 << 20):
    """Does the file hold any needle? Read in overlapping chunks, any size."""
    if not needles:
        return False
    overlap = max(len(n) for n in needles) - 1
    tail = b""
    with open(path, "rb") as f:
        while True:
            block = f.read(chunk)
            if not block:
                return False
            window = tail + block
            if any(n in window for n in needles):
                return True
            tail = window[-overlap:] if overlap else b""


def leaks(run, needles, skip=()):
    """Files under the run directory or its HOME that still hold a token or the email."""
    return [str(f) for f in run_files(run) if f.resolve() not in skip and file_has(f, needles)]


def redact_file(run, f, emails):
    data = f.read_bytes()
    new = data
    for e in sorted(emails, key=len, reverse=True):     # a longer one may contain a shorter
        new = new.replace(e, MARKS["email"].encode())
    if new != data:
        check_write(run, f)
        atomic_write(f, new, stat_mode(f))
        return True
    return False


def stat_mode(f):
    import stat as st
    return st.S_IMODE(f.stat().st_mode)


def scrub(run, signins=None, keep_inventory=False):
    """Delete the copied sign-ins and every trace of an inventoried value in the run.

    Runs on every stop, also after a crash, also twice. Reports paths and counts
    only. The inventory goes last, and only when nothing is left and nothing
    was refused, so a retry still knows what to look for.
    """
    signins = person_signins() if signins is None else signins
    report = {"removed": [], "scrubbed": [], "redacted": [], "deleted_large": [], "refused": [],
              "account_profile_removed": [], "scanned_files": 0}
    inv, unreadable = read_inventory(run)
    if unreadable:
        report["inventory_unreadable"] = unreadable      # kept, and the stop is incomplete
    home = Path(run.home)
    inventory = (home / INVENTORY).resolve()
    listed = inv["files"] + run.state.get("signin", {}).get("files", [])
    for f in [home / CLAUDE_FILE, home / CODEX_FILE] + [Path(x) for x in listed]:
        if run.linux and not str(f).startswith(str(home)):
            continue                                   # inside the container: it goes with it
        if safe_unlink(run, f, report):
            report["removed"].append(str(f))
    tokens = {v["value"] for v in inv["values"] if v["kind"] == "token"} | secret_strings(signins)
    profiles = [home / ".claude.json", *sorted((home / ".claude" / "backups").glob(".claude.json*"))]
    emails = ({v["value"] for v in inv["values"] if v["kind"] == "email"}
              | set(account_emails(profiles + [person_home() / ".claude.json"])) | codex_emails(signins))
    # Not a credential, but the person's identity: Claude Code saves the signed-in
    # account's profile (email, name, organization) in ~/.claude.json and its backups.
    for f in profiles:
        if f.is_file() and not f.is_symlink() and file_has(f, [b'"oauthAccount"']):
            if safe_unlink(run, f, report):
                report["account_profile_removed"].append(str(f))
    tok_n, em_n = [t.encode() for t in tokens], [e.encode() for e in emails]
    for f in run_files(run):
        if f.resolve() == inventory:
            continue
        report["scanned_files"] += 1
        try:
            if f.stat().st_size > BIG_FILE:
                if file_has(f, tok_n + em_n) and safe_unlink(run, f, report):
                    report["deleted_large"].append(str(f))
                continue
            data = f.read_bytes()
            if any(n in data for n in tok_n):
                if safe_unlink(run, f, report):
                    report["scrubbed"].append(str(f))
            elif any(e in data for e in em_n) and redact_file(run, f, em_n):
                report["redacted"].append(str(f))
        except Refused:
            report["refused"].append(str(f))
    left = leaks(run, tok_n + em_n, skip={inventory})
    report["leaks_left"] = len(left)
    report["tokens_checked"], report["emails_checked"] = len(tok_n), len(em_n)
    if not left and not report["refused"] and not keep_inventory and not unreadable:
        if safe_unlink(run, home / INVENTORY, report):
            report["inventory_deleted"] = True
        try:
            check_delete(run, inventory.parent)
            inventory.parent.rmdir()
        except (OSError, Refused):
            pass
        run.state.pop("signin", None)
        run.save()
    else:
        report["inventory_kept"] = (home / INVENTORY).exists()
    return report


# --- stop -----------------------------------------------------------------------

def container_gone(stderr):
    return bool(re.search(r"no such (object|container)", stderr or "", re.I))


def remove_container(run, runner=subprocess.run):
    """Remove the run's container and confirm it is gone. Never reports a removal it did not see."""
    name = run.state["container"]
    out = {"container": name, "container_gone": False}
    insp = runner(["docker", "inspect", "-f", "{{index .Config.Labels \"mesimon-newuser\"}}", name],
                  capture_output=True, text=True)
    if insp.returncode:
        if container_gone(insp.stderr):
            out["container_gone"] = True
        else:
            out["error"] = "docker inspect failed: " + (insp.stderr or "").strip()[:200]
        return out
    if insp.stdout.strip() != run.state["id"]:
        out["error"] = "the container's label is not this run's; left alone"
        return out
    rm = runner(["docker", "rm", "-f", name], capture_output=True, text=True)
    check = runner(["docker", "inspect", "-f", "{{.Id}}", name], capture_output=True, text=True)
    if check.returncode and container_gone(check.stderr):
        out["container_gone"] = True
    else:
        out["error"] = "still there after docker rm -f" + (f": {(rm.stderr or '').strip()[:200]}" if rm.returncode else "")
    return out


def stop_mask(run, inv, signins):
    """The stop report's mask, made before scrub can delete the inventory: every
    inventoried value, and the person's current tokens and account emails."""
    home = Path(run.home)
    values = list(inv["values"]) + [{"kind": "token", "value": t} for t in secret_strings(signins)]
    emails = codex_emails(signins) | set(account_emails([home / ".claude.json", person_home() / ".claude.json"]))
    return Redactor(values + [{"kind": "email", "value": e} for e in emails])


def stop_run(run, runner=subprocess.run, signins=None):
    signins = person_signins() if signins is None else signins
    inv, unreadable = read_inventory(run)
    redact = stop_mask(run, inv, signins)
    report = {"tmux": False, "container": None}
    incomplete = []
    if run.linux and run.state.get("container"):
        report.update(remove_container(run, runner))
        if not report["container_gone"]:
            incomplete.append(f"container {report['container']}: {report.get('error')}")
    # The terminal first: the board client in it would start a new daemon.
    report["tmux"] = runner([run.state["tmux"], "-L", run.state["socket"], "kill-server"],
                            capture_output=True).returncode == 0
    report.update(stop_home(run.home))
    if report["left"]:
        incomplete.append(f"processes still alive: {report['left']}")
    # The copied sign-ins go once nothing of the run can write them back; the
    # inventory stays for a retry while anything is incomplete.
    in_container = sorted({f for f in inv["files"] + run.state.get("signin", {}).get("files", [])
                           if f.startswith("/home/stranger/")})
    report["signin"] = scrub(run, signins, keep_inventory=bool(incomplete))
    if in_container:
        report["signin"]["removed_with_container" if report.get("container_gone") else "still_in_container"] = in_container
    if report["signin"]["leaks_left"] or report["signin"]["refused"]:
        incomplete.append("sign-in traces left or refused")
    if report["signin"].get("inventory_unreadable"):
        incomplete.append("the sign-in inventory cannot be read, so what to clean is unknown; it is kept")
    # tmux leaves its socket file behind a killed server.
    sock = Path(f"/private/tmp/tmux-{os.getuid()}") / run.state["socket"]
    if sock.exists() and runner([run.state["tmux"], "-S", str(sock), "ls"], capture_output=True).returncode:
        sock.unlink()
    if incomplete:
        report["cleanup_incomplete"] = incomplete
    # One masked report for the state, the log and stdout (cmd_stop prints it).
    report = redact.obj(report)
    if incomplete:
        run.state["cleanup_incomplete"] = report["cleanup_incomplete"]
    else:
        run.state.pop("cleanup_incomplete", None)
    run.state["stopped"] = now_iso()
    run.save()
    run.log({"cmd": "stop", **report}, redactor=redact)
    return report


def cmd_stop(args):
    run = Run.find(args.run)
    report = stop_run(run)
    print(json.dumps(report))
    if report.get("cleanup_incomplete"):
        print("rig: cleanup is INCOMPLETE; fix the cause and run rig stop again", file=sys.stderr)
        print(f"kept {run.dir}")
        sys.exit(1)
    print(f"kept {run.dir}")


def cmd_status(args):
    run = Run.find(args.run)
    alive_pids = [p for p in pids_with_home(ps_table(), run.home) if alive(p)]
    print(json.dumps({"run": str(run.dir), "variant": run.state["variant"], "home": run.home,
                      "repo": run.state.get("repo"), "step": run.state.get("step"),
                      "stopped": run.state.get("stopped"), "processes": alive_pids,
                      "container": run.state.get("container")}, indent=2))


def main(argv=None):
    p = argparse.ArgumentParser(prog="rig", description=__doc__.split("\n\n")[0])
    p.add_argument("--run", help="the run directory (default $NEWUSER_RUN, else the newest)")
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("start")
    s.add_argument("--variant", choices=VARIANTS, required=True)
    s.add_argument("--size", default="160x48")
    s.add_argument("--tools", help="comma list of agent CLIs on the stranger's PATH (default per variant)")
    s.add_argument("--no-install", action="store_true", help="skip the install line (the walker types it)")
    k = sub.add_parser("keys")
    k.add_argument("--literal", action="store_true", help="send every argument as text")
    k.add_argument("keys", nargs="+")
    sc = sub.add_parser("screen")
    sc.add_argument("--quiet", type=float, default=1.0, help="seconds the screen must hold still")
    sc.add_argument("--timeout", type=float, default=30.0)
    sc.add_argument("--until", help="also wait for this regex on the screen")
    sh = sub.add_parser("shell")
    sh.add_argument("--timeout", type=float, default=120.0)
    sh.add_argument("command", nargs="+")
    n = sub.add_parser("note")
    n.add_argument("text", nargs="+")
    sco = sub.add_parser("score")
    sco.add_argument("confusion", type=int, choices=range(1, 6))
    sco.add_argument("reason", nargs="+")
    f = sub.add_parser("fail")
    f.add_argument("--kind", choices=("stuck", "guessed", "read"), default="stuck")
    f.add_argument("reason", nargs="+")
    sub.add_parser("status")
    sub.add_parser("signin", help="at a login screen, after scoring it: copy the person's sign-ins in")
    sub.add_parser("stop")
    a = p.parse_args(argv)
    try:
        return dispatch(a)
    except Refused as e:
        sys.exit(f"rig: refused a write outside the run directory and its HOME: {e}")
    except InventoryUnreadable as e:
        sys.exit(f"rig: the sign-in inventory cannot be read ({e}); nothing more is printed or "
                 "written until it can, and rig stop reports the cleanup incomplete")


def dispatch(a):
    if a.cmd == "start":
        return cmd_start(a)
    if a.cmd == "stop":
        return cmd_stop(a)
    if a.cmd == "status":
        return cmd_status(a)
    run = Run.find(a.run)
    if run.state.get("stopped") and a.cmd in ("keys", "screen", "shell", "signin"):
        sys.exit(f"rig: this run was stopped at {run.state['stopped']}")
    if a.cmd == "keys":
        run.send_keys(a.keys, a.literal)
        run.log({"cmd": "keys", "keys": a.keys, "literal": a.literal})
    elif a.cmd == "screen":
        text, rec = run.screen(a.quiet, a.timeout, a.until)
        print(text)
        print(f"\n[step {rec['step']} · {rec['settled']} · "
              f"{rec['png'] or rec.get('png_error')}]")
    elif a.cmd == "shell":
        command = " ".join(a.command)
        out, code = run.shell(command, a.timeout)
        print(out.rstrip("\n"))
        print(f"\n[exit {code}]")
    elif a.cmd == "signin":
        rec = signin(run)
        said = f"signed in: {', '.join(rec['copied']) or 'nothing'}"
        if rec["missing"]:
            said += f" · no sign-in on this machine for {', '.join(rec['missing'])}"
        if "claude_valid_min" in rec:
            said += f" · Claude's copy is good for {rec['claude_valid_min']} min"
        if rec["restarted"]:
            said += (" · the agent waiting at its login screen was stopped: on its ticket page, "
                     "enter resumes it")
        print(said + " · rig stop deletes the copies")
    elif a.cmd == "note":
        run.log({"cmd": "note", "text": " ".join(a.text)})
    elif a.cmd == "score":
        run.log({"cmd": "score", "confusion": a.confusion, "reason": " ".join(a.reason)})
    elif a.cmd == "fail":
        run.log({"cmd": "fail", "kind": a.kind, "reason": " ".join(a.reason)})


if __name__ == "__main__":
    main()
