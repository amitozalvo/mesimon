#!/usr/bin/env python3
"""A scripted agent (T-1463): what a test board launches in Claude Code's
place, playing one part of a scenario with no model behind it.

The board launches it as it launches `claude` (`MESIMON_CLAUDE_BIN`, on
the hook set's road), so it gets Claude Code's argv: `--settings` names the
hook file, `--mcp-config` the board's tool server. It does what the e2e
harness's stubs and `common::Shim` do from outside a pane, from inside one:

- paints Claude Code's title and composer (`common::COMPOSER`'s shape), so
  the board reads the pane as Claude's and its words go into the box;
- runs the hook set's own commands (`mesimon hook …`) for `SessionStart`,
  `UserPromptSubmit`, `PreToolUse`, `PostToolUse` and `Stop`;
- speaks to `mesimon mcp` over stdio as Claude Code does, and calls any
  board tool by name with JSON arguments, printing its receipt;
- waits; and takes what the person types in its pane as a prompt.

Its part is the `steps` list its ticket's entry holds in `--board`'s JSON
(`testboard.py` writes it from the scenario). Every mark it reaches goes
to `marks/<agent>.log` beside that file, which `--check` waits on.

It never writes outside the test board's own directory.
"""

import json
import os
import re
import select
import signal
import subprocess
import sys
import termios
import threading
import time
import tty
import uuid
from collections import deque
from datetime import datetime, timezone

# Claude Code's own answers to the probes a daemon may run on its binary.
PROBES = {
    ("--version",): "2.1.316 (Claude Code)",
    ("auth", "status"): '{"loggedIn":true,"subscriptionType":"max"}',
}


def flag(argv, name):
    """The value after `name` in argv, or None."""
    for i, a in enumerate(argv):
        if a == name and i + 1 < len(argv):
            return argv[i + 1]
    return None


def load_json_arg(value):
    """A flag's JSON: inline, or the file it names."""
    if value is None:
        return None
    text = value
    if not value.lstrip().startswith("{") and os.path.isfile(value):
        with open(value) as f:
            text = f.read()
    try:
        return json.loads(text)
    except ValueError:
        return None


def hook_commands(settings, event, subject=None):
    """The hook set's command lines for `event`: every entry whose matcher
    is absent or matches `subject` (a tool's name, `SessionStart`'s
    source), as Claude Code picks them. The write gate (`mesimon gate`)
    answers for file tools only and is left out."""
    out = []
    for entry in ((settings or {}).get("hooks") or {}).get(event, []):
        if not matches(entry.get("matcher"), subject):
            continue
        for h in entry.get("hooks", []):
            args = h.get("args") or []
            if h.get("type") == "command" and args[:1] == ["hook"]:
                out.append([h["command"], *args])
    return out


def matches(matcher, subject):
    """Claude Code's matcher rule: none, empty or `*` is everything;
    otherwise a regular expression over the subject (`Edit|Write`)."""
    if matcher in (None, "", "*"):
        return True
    if not subject:
        return False
    try:
        return re.fullmatch(matcher, subject) is not None
    except re.error:
        return matcher == subject


def receipt_words(text):
    """A raise's receipt as the pane says it where it is the point: its
    status and id, else the text as it came."""
    try:
        r = json.loads(text)
    except ValueError:
        return text
    if not isinstance(r, dict) or "status" not in r:
        return text
    return f"status {r['status']} ∙ id {r.get('id', '')} ∙ {r.get('open_count', '?')} open"


def with_read(args, read):
    """`args` with every string `$<key>` replaced by `read[key]`: what an
    earlier call answered, as a crown passes `list_board`'s `setup` stamp
    on to `propose_change`'s `seen`. A key nothing answered stays as written."""
    if isinstance(args, dict):
        return {k: with_read(v, read) for k, v in args.items()}
    if isinstance(args, list):
        return [with_read(v, read) for v in args]
    if isinstance(args, str) and args.startswith("$") and args[1:] in read:
        return read[args[1:]]
    return args


class Pane:
    """The pane: a scrolling log above, Claude Code's composer below; once
    `show_companion`, Claude Code's `/buddy` duck beside it (T-1874), as the
    crown's pane drew it on 2.1.347: the rules stop 14 columns short of the
    edge, the art past them from the row over the box to its name under the
    footer, its inner spaces no-break ones."""

    RULE = "─" * 24
    # The duck, by row from the one over the box: the column past the box's
    # own width it starts at, and its cells.
    DUCK = [(5, "[___]"), (5, "__"), (3, "<(◉\u00a0)___"), (4, "(\u00a0\u00a0._>"),
            (4, "`--´"), (3, "\u00a0duck\u00a0")]

    def __init__(self, companion=False):
        self.lock = threading.Lock()
        self.box = ""
        self.companion = companion
        self.size()

    def size(self):
        try:
            cols, rows = os.get_terminal_size(sys.stdout.fileno())
        except OSError:
            cols, rows = 80, 24
        self.cols, self.rows = max(cols, 20), max(rows, 8)

    def out(self, s):
        sys.stdout.write(s)
        sys.stdout.flush()

    def start(self):
        # The title first, as Claude Code names itself (T-1002); then the
        # log's scroll region above the four composer rows; bracketed paste
        # on, as Claude Code asks.
        self.out("\x1b]0;✳ Claude Code\x07\x1b[?2004h\x1b[2J")
        self.frame()

    def show_companion(self):
        """The duck comes to an idle pane, as Claude Code's does once a turn
        has ended: drawn from the start, the board would not read the box
        its launch words go into (the daemon's read is main's, T-1874)."""
        with self.lock:
            old = self.rows - self.foot()
            self.companion = True
            self.out(f"\x1b[r\x1b[{old + 1};1H\x1b[J")
        self.frame()

    def foot(self):
        """The rows under the log: four, six with the duck."""
        return 6 if self.companion else 4

    def frame(self):
        with self.lock:
            top = self.rows - self.foot()
            if not self.companion:
                self.out(f"\x1b[1;{top}r\x1b[{top + 1};1H\x1b[J{self.RULE}\r\n❯ {self.box}\r\n"
                         f"{self.RULE}\r\n  ? for shortcuts\x1b[{top + 2};{3 + len(self.box)}H")
                return
            width = self.cols - 14
            rule = "─" * width
            rows = ["", rule, f"❯ {self.box}", rule, "  ? for shortcuts", ""]
            drawn = "".join(
                f"{row}\x1b[{top + 1 + i};{width + at + 1}H\x1b[38;5;147m{art}\x1b[39m\r\n"
                for i, (row, (at, art)) in enumerate(zip(rows, self.DUCK)))
            self.out(f"\x1b[1;{top}r\x1b[{top + 1};1H\x1b[J{drawn.rstrip()}"
                     f"\x1b[{top + 3};{3 + len(self.box)}H")

    def say(self, text):
        with self.lock:
            top = self.rows - self.foot()
            lines = []
            for line in str(text).splitlines() or [""]:
                while len(line) > self.cols:
                    lines.append(line[:self.cols])
                    line = line[self.cols:]
                lines.append(line)
            # Each line at the region's bottom, scrolled up by a newline.
            self.out("\x1b7" + "".join(f"\x1b[{top};1H\n\r{l}" for l in lines) + "\x1b8")
        self.frame()


class Agent:
    def __init__(self, argv, board_file):
        self.argv = argv
        with open(board_file) as f:
            board = json.load(f)
        self.dir = os.path.dirname(os.path.abspath(board_file))
        key = os.environ.get("MESIMON_TICKET", "")
        self.part = board.get("agents", {}).get(key) or {"name": key or "agent", "steps": []}
        self.name = self.part.get("name") or key
        self.steps = deque(self.part.get("steps", []))
        self.transcript = None
        if any("reply" in step or "user_message" in step for step in self.part.get("steps", [])):
            self.transcript = os.path.join(self.dir, f"{uuid.uuid4()}.jsonl")
        self.settings = load_json_arg(flag(argv, "--settings"))
        mcp = load_json_arg(flag(argv, "--mcp-config")) or {}
        self.server = (mcp.get("mcpServers") or {}).get("mesimon")
        self.shim = None
        self.next_id = 1
        self.calls = 0
        # The top-level fields of the last answers, by name: `$<name>` in
        # a later call's args (`with_read`).
        self.read = {}
        self.turn_open = False
        self.begun = False
        self.steps_done = False
        self.typed_in_turn = 0
        self.prompts = 0
        self.state = threading.Lock()
        self.pane = Pane()
        self.companion = bool(self.part.get("companion"))

    # ---- marks, for --check

    def mark(self, what):
        os.makedirs(os.path.join(self.dir, "marks"), exist_ok=True)
        with open(os.path.join(self.dir, "marks", f"{self.name}.log"), "a") as f:
            f.write(f"{int(time.time() * 1000)} {what}\n")

    # ---- the hook set

    def hook(self, event, body, tool=None):
        subject = tool or body.get("source") or body.get("reason")
        body = {"hook_event_name": event, "cwd": os.getcwd(), **body}
        for cmd in hook_commands(self.settings, event, subject):
            try:
                subprocess.run(cmd, input=json.dumps(body).encode(), stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL, timeout=5)
            except (OSError, subprocess.TimeoutExpired):
                pass

    def turn_start(self, prompt):
        self.hook("UserPromptSubmit", {"prompt": prompt})
        self.turn_open = True
        self.typed_in_turn = 0

    def turn_end(self, background=False):
        tasks = []
        if background:
            tasks.append({"id": "proof", "type": "subagent", "status": "running",
                          "description": "Checking the proof"})
        self.hook("Stop", {"stop_hook_active": False, "background_tasks": tasks})
        self.turn_open = False
        self.mark("turn-ended")

    def record(self, role, block):
        if self.transcript:
            row = {"uuid": str(uuid.uuid4()), "type": role,
                   "timestamp": datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
                   "message": {"role": role, "content": [block]}}
            with open(self.transcript, "a") as f:
                f.write(json.dumps(row) + "\n")

    # ---- the board's tools, over stdio as Claude Code speaks to them

    def rpc(self, method, params=None, notify=False):
        if self.shim is None:
            if not self.server:
                raise RuntimeError("no --mcp-config: this launch has no board tools")
            self.shim = subprocess.Popen([self.server["command"], *self.server.get("args", [])],
                                         stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                         stderr=subprocess.DEVNULL)
            self.rpc("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                                    "clientInfo": {"name": "scripted-agent", "version": "1"}})
            self.rpc("notifications/initialized", notify=True)
        msg = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            msg["params"] = params
        if not notify:
            msg["id"] = self.next_id
            self.next_id += 1
        self.shim.stdin.write((json.dumps(msg) + "\n").encode())
        self.shim.stdin.flush()
        if notify:
            return None
        line = self.shim.stdout.readline()
        if not line:
            raise RuntimeError("the board's tool server closed")
        return json.loads(line)

    def call(self, name, args, show):
        self.calls += 1
        args = with_read(args, self.read)
        tool = f"mcp__mesimon__{name}"
        use = f"toolu_scripted_{os.getpid()}_{self.calls}"
        # A raise is one plain line in the pane; the receipt is shown where
        # the step asks for it (the repeated raise: its status and id).
        plain = name == "raise_hand" and not show
        if not plain:
            self.pane.say(f"● mesimon - {name} ({json.dumps(args, ensure_ascii=False)})")
        self.record("assistant", {"type": "tool_use", "id": use, "name": tool, "input": args})
        self.hook("PreToolUse", {"tool_name": tool, "tool_use_id": use, "tool_input": args}, tool)
        try:
            reply = self.rpc("tools/call", {"name": name, "arguments": args,
                                            "_meta": {"claudecode/toolUseId": use}})
            result = reply.get("result") or {}
            text = "\n".join(c.get("text", "") for c in result.get("content", []))
            failed = bool(result.get("isError")) or "error" in reply
            if "error" in reply:
                text = reply["error"].get("message", "refused")
        except (OSError, RuntimeError, ValueError) as e:
            text, failed = str(e), True
        if not failed:
            try:
                answer = json.loads(text)
            except ValueError:
                answer = None
            if isinstance(answer, dict):
                self.read.update({k: v for k, v in answer.items() if isinstance(v, str)})
        self.record("user", {"type": "tool_result", "tool_use_id": use, "content": text, "is_error": failed})
        self.hook("PostToolUse", {"tool_name": tool, "tool_use_id": use, "tool_input": args,
                                  "tool_response": text}, tool)
        if plain and not failed:
            kind = (args.get("ask") or {}).get("kind")
            self.pane.say(f"{f'asked ({kind})' if kind else 'raised'}: {args.get('reason', '')}")
        elif show and not failed and name == "raise_hand":
            self.pane.say("  ⎿ " + receipt_words(text))
        elif show or failed:
            if plain:
                self.pane.say(f"raise_hand: {args.get('reason', '')}")
            self.pane.say(("  ⎿ refused: " if failed else "  ⎿ ") + text)
        else:
            self.pane.say("  ⎿ done")
        return text

    # ---- the part

    def run_steps(self):
        try:
            ending = self.play()
        except Exception as e:  # noqa: BLE001 -- said in the pane, never a traceback over it
            self.pane.say(f"  the part stopped: {type(e).__name__}: {e}")
            self.mark("broken")
            ending = None
        with self.state:
            self.steps_done = True
            # Words typed while the part played end its turn now (Claude
            # Code fires their `UserPromptSubmit` at the typing and runs
            # them after the turn in hand).
            if ending:
                self.turn_end(background=ending["turn"] == "background")
                if "mark" in ending:
                    self.mark(ending["mark"])
            elif self.turn_open and self.typed_in_turn:
                self.turn_end()
            if not self.steps:
                self.mark("steps-done")
        if self.companion:
            self.pane.show_companion()

    def play(self):
        while self.steps:
            step = self.steps.popleft()
            if "call" in step:
                self.call(step["call"], step.get("args") or {}, bool(step.get("show")))
            elif "wait" in step:
                time.sleep(float(step["wait"]))
            elif "reply" in step or "user_message" in step:
                person = "user_message" in step
                role = "user" if person else "assistant"
                words = step["user_message"] if person else step["reply"]
                self.record(role, {"type": "text", "text": words})
                self.pane.say(f"> {words}" if person else words)
            elif "say" in step:
                self.pane.say(step["say"])
            elif "turn" in step:
                return step  # The next prompt plays the next turn.
            if "mark" in step:
                self.mark(step["mark"])

    def typed(self, words):
        """Words sent from the box: the launch's first (the turn the part
        plays in), then the person's."""
        self.pane.say(f"> {words}")
        with self.state:
            self.prompts += 1
            if self.begun:
                self.record("user", {"type": "text", "text": words})
            if not self.begun or (not self.turn_open and self.steps):
                self.steps_done = False
                self.begun = True
                self.turn_start(words)
                threading.Thread(target=self.run_steps, daemon=True).start()
            elif self.turn_open:
                self.hook("UserPromptSubmit", {"prompt": words})
                self.typed_in_turn += 1
                if self.steps_done:
                    self.turn_end()
            else:
                self.turn_start(words)
                self.turn_end()
            self.mark(f"prompt-{self.prompts}")

    def keys(self):
        # The box shows a pasted line break as a space; the words sent keep
        # it (`raw`), as Claude Code's prompt does, so a board's multi-line
        # message (a hand answer with its note) arrives as it was sent.
        fd = sys.stdin.fileno()
        esc, paste, raw = "", False, ""
        while True:
            data = os.read(fd, 4096)
            if not data:
                return
            for ch in data.decode("utf-8", "replace"):
                if esc:
                    esc += ch
                    if ch.isalpha() or ch == "~":
                        if esc == "\x1b[200~":
                            paste = True
                        elif esc == "\x1b[201~":
                            paste = False
                        esc = ""
                    continue
                if ch == "\x1b":
                    esc = ch
                elif ch in "\r\n" and not paste:
                    words, self.pane.box, raw = raw.strip(), "", ""
                    self.pane.frame()
                    if words:
                        threading.Thread(target=self.typed, args=(words,), daemon=True).start()
                elif ch == "\x03":
                    self.pane.box, raw = "", ""
                elif ch in "\x7f\x08":
                    self.pane.box, raw = self.pane.box[:-1], raw[:-1]
                elif ch >= " " or (paste and ch in "\r\n"):
                    self.pane.box += " " if ch in "\r\n" else ch
                    raw += "\n" if ch in "\r\n" else ch
            self.pane.frame()

    def main(self):
        fd = sys.stdin.fileno()
        saved = termios.tcgetattr(fd)
        tty.setraw(fd, termios.TCSANOW)

        def resized(*_):
            # The foot drawn for the old size goes, or it stays in the log.
            old = self.pane.rows - self.pane.foot()
            self.pane.size()
            self.pane.out(f"\x1b[r\x1b[{old + 1};1H\x1b[J")
            self.pane.frame()

        signal.signal(signal.SIGWINCH, resized)
        try:
            self.pane.start()
            self.pane.say(f"scripted agent · {self.name} · no model, no quota")
            start = {"source": "startup"}
            if self.transcript:
                start["transcript_path"] = self.transcript
            self.hook("SessionStart", start)
            self.mark("started")
            self.keys()
        finally:
            termios.tcsetattr(fd, termios.TCSANOW, saved)
            self.hook("SessionEnd", {"reason": "other"})


def main():
    argv = sys.argv[1:]
    board = flag(argv, "--board")
    rest = argv[2:] if argv[:1] == ["--board"] else argv
    for key, answer in PROBES.items():
        if tuple(rest[:len(key)]) == key:
            print(answer)
            return 0
    # Print mode (the usage probe) or no terminal: nothing to play.
    if "-p" in rest or "--print" in rest or not sys.stdin.isatty() or not board:
        return 0
    Agent(rest, board).main()
    return 0


if __name__ == "__main__":
    sys.exit(main())
