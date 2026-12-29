#!/usr/bin/env python3
"""Drive one docs/WALKS.md row inside testboard --exec. Keep frames in OUTPUT."""
import argparse
from collections import namedtuple
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import time

from testboard import Wire

ROOT = Path(__file__).resolve().parents[2]
SGR = re.compile(r"\x1b\[[0-9;:]*m")
HELD_REASON = "Wake held · turn in progress"
DEFAULT_FG = "terminal foreground"
DEFAULT_BG = "terminal background"
Ink = namedtuple("Ink", "fg bg bold")


def wait(read, matches, description, seconds=20):
    deadline = time.monotonic() + seconds
    while True:
        value = read()
        if matches(value):
            return value
        if time.monotonic() >= deadline:
            raise RuntimeError(f"Did not see {description}. Last read:\n{value}")
        time.sleep(0.1)


def board():
    with Wire(os.environ["TESTBOARD_ORCH_SOCK"]) as wire:
        return wire.board()


def tmux(socket, *args):
    return subprocess.check_output([os.environ["TESTBOARD_TMUX_BIN"], "-S", os.environ[socket],
                                    *args], text=True, timeout=10)


def has(frame, want):
    return bool(want.search(frame)) if hasattr(want, "search") else want in frame


class Page:
    def __init__(self, output, width, height):
        self.output = output
        self.tmux("-f", "/dev/null", "new-session", "-d", "-e", "COLORTERM=truecolor", "-x", str(width), "-y", str(height),
                  shlex.quote(os.environ["MESIMON_BIN"]))
        self.see(" BOARD ")

    def tmux(self, *args):
        return tmux("TESTBOARD_DRIVER_TMUX_SOCK", *args)

    def keys(self, *keys):
        self.tmux("send-keys", *keys)

    def frame(self):
        return self.tmux("capture-pane", "-ep")

    def see(self, *words):
        return wait(self.frame, lambda frame: all(has(SGR.sub("", frame), w) for w in words),
                    " and ".join(str(getattr(w, "pattern", w)) for w in words))

    def keep(self, name, *words):
        frame = self.see(*words)
        (self.output / f"{name}.ansi").write_text(frame)
        plain = SGR.sub("", frame)
        (self.output / f"{name}.txt").write_text(plain)
        return frame

    def focus(self, key):
        self.keys("/")
        self.keys("-l", key)
        self.keys("Enter")
        self.see(" BOARD ")

    def select(self, key):
        self.focus(key)
        self.keys("Space")
        self.see(f"TICKET ({key})")

    def hover(self, word, tip):
        # The preview moves as the live pane arrives. Follow the transcript row
        # until the tooltip is visible at the current coordinates.
        point = None

        def follow():
            nonlocal point
            frame = SGR.sub("", self.frame())
            for y, line in enumerate(frame.splitlines(), 1):
                if "Compare T-2 and" not in line or word not in line:
                    continue
                pos = f"{line.index(word) + 2};{y}"  # 1-based, ASCII prefix
                if pos != point:
                    self.keys("-l", f"\x1b[<35;{pos}M")
                    point = pos
                break
            return frame

        wait(follow, lambda frame: has(frame, tip), str(getattr(tip, "pattern", tip)))
        return point

    def ctrl_click(self, point):
        self.keys("-l", f"\x1b[<16;{point}M\x1b[<16;{point}m")


def rounds(output):
    sock = os.environ["TESTBOARD_ORCH_SOCK"]
    prompts = ["Review the cover", "Review the inside pages", "Review the final proof"]
    groups = [[f"{label} proof {n}" for n in range(1, count + 1)]
              for label, count in [("Cover", 7), ("Pages", 7), ("Final", 2)]]
    ticket_id = next(t["id"] for t in board()["tickets"] if t["short_key"] == "T-1")

    def ticket(snapshot):
        return next(t for t in snapshot["tickets"] if t["id"] == ticket_id)

    def idle_hands():
        snap = board()
        session = next(s for s in snap["sessions"] if s["ticket"] == ticket_id)
        if session["state"]["state"] == "idle":
            return ticket(snap).get("open_hands", [])

    with Wire(sock) as wire:
        for i, reasons in enumerate(groups):
            if i:
                wire.prompt(ticket_id, prompts[i])
            hands = wait(idle_hands, lambda hs: hs and [h["reason"] for h in hs] == reasons,
                         f"the finished turn with {reasons}")
            if i < 2:
                for h in hands:
                    wire.request({"cmd": "lower_hand_by_id", "ticket": ticket_id, "hand": h["id"]})

        # Confirm the native conversation actually places each raise inside its
        # own turn. Board counts alone also pass with every raise in one round.
        session = next(s for s in wire.board()["sessions"] if s["ticket"] == ticket_id)
        turns = []
        for line in Path(session["transcript_path"]).read_text().splitlines():
            row = json.loads(line)
            for block in row["message"]["content"]:
                if row["type"] == "user" and block["type"] == "text":
                    turns.append((block["text"], []))
                if block.get("name") == "mcp__mesimon__raise_hand":
                    turns[-1][1].append(block["input"]["reason"])
        assert turns == list(zip(prompts, groups)), f"unexpected transcript turns: {turns}"

    def hand_ids():
        t = ticket(board())
        return {k: [(h["id"], h["reason"]) for h in t[k]] for k in ("closed_hands", "open_hands")}

    history = hand_ids()
    assert len(history["closed_hands"]) == 14

    def capture(stage):
        page = Page(output, 80, 24)
        page.select("T-1")
        frame = page.keep(f"1-{stage}", "claude raised a hand", *groups[-1])
        plain = SGR.sub("", frame)
        # The conversation gives each reason its own line, the lit hand's by its bar.
        rows = [line.strip(" ▎") for line in plain.splitlines()]
        assert all(hand in rows for hand in groups[-1]), f"missing final hand in 1-{stage}.txt"
        # An earlier hand the conversation still shows reads as lowered (T-2180).
        older = [hand for group in groups[:2] for hand in group]
        raised = [rows[i + 1] for i, row in enumerate(rows[:-1])
                  if re.match(r"(› )?! claude raised a hand", row)]
        assert raised == groups[-1], f"raised in 1-{stage}.txt: {raised}"
        heads = [rows[i - 1] for i, row in enumerate(rows) if i and row in older and rows[i - 1]]
        assert all("lowered by you" in head for head in heads), f"1-{stage}.txt: {heads}"
        return page

    page = capture("before")
    page.tmux("kill-server")  # Only the disposable driver's client.
    with Wire(sock) as wire:
        old_pid = wire.hello["daemon_pid"]
        try:
            wire.shutdown()
        except ConnectionError:
            pass  # Shutdown may close the socket before its acknowledgement.
    wait(lambda: Path(sock).exists(), lambda exists: not exists, "the old socket to close")
    capture("cold")
    with Wire(sock) as wire:
        new_pid = wire.hello["daemon_pid"]
    assert new_pid != old_pid, f"still on daemon {old_pid}"
    assert hand_ids() == history, "the hands changed across the restart"
    print(f"Restarted daemon {old_pid} → {new_pid}. Same 14 closed and two open hands.")


def delivered(key):
    ticket = next(t for t in board()["tickets"] if t["short_key"] == key)
    return [h for h in ticket.get("closed_hands", []) if h["status"] == "delivered"]


def forge(output):
    tmp = Path(os.environ["TESTBOARD_TMP"])
    page = Page(output, 120, 30)
    page.select("T-1")
    page.keep("4-badge", "PR #41 open", "pipeline passed", "approved")
    page.keys("M-Enter")
    page.keys("-l", "Retain proof draft")
    page.see("ASK ", "Retain proof draft", "Compare T-2")

    def views(number):
        calls = (tmp / "bin/gh.jsonl").read_text().splitlines()
        return sum(json.loads(line)[:3] == ["pr", "view", str(number)] for line in calls)

    assert views(42) == 0, "the second PR must be uncached before the pointer arrives"
    point = page.hover("pull/42", "Fix proof spacing")
    page.keep("4-pr-tooltip", "Fix proof spacing", "CI passed", "Retain proof draft")
    assert views(42) > 0
    page.ctrl_click(point)
    opened = tmp / "bin/opened"
    wait(lambda: opened.read_text().splitlines() if opened.exists() else [],
         lambda urls: urls == ["https://github.com/demo/walk/pull/42"], "recorded PR URL")

    # The tooltip draws a `! ` hand mark while T-2 has an open hand.
    tip = re.compile(r"│ (?:! )?Printer proof")
    point = page.hover("T-2 and", tip)
    page.keep("4-ticket-tooltip", tip, "Retain proof draft")
    page.ctrl_click(point)
    page.see("TICKET (T-2)", "Check PR #41 with the printer")
    page.keys("Up", "Enter")
    page.keep("4-check-now", "Check now", "Hold")
    page.keys("1")
    wait(lambda: delivered("T-2"), bool, "the PR-linked decision delivered")
    page.keys("C-]")
    page.see(" BOARD ")
    page.select("T-1")
    page.keys("M-Enter")
    page.keep("4-final", "ASK ", "Retain proof draft", "PR #41 open")


def background(output):
    def parked(b):
        return any(s["state"] == {"state": "idle", "stop_reason": "background"}
                   and s.get("tasks_running") == 1 for s in b["sessions"])
    wait(board, parked, "a stop with one running background task")
    page = Page(output, 80, 24)
    page.focus("T-1")
    page.keep("5-card", "Which paper stock?", "idle ∙ 1 task")
    page.keys("Space")
    # The card says the background task; the page does not (T-1896): its
    # row came and went under the subtitle and moved the whole page.
    shown = SGR.sub("", page.keep("5-page", "Which paper stock?", "enter answer"))
    assert "idle ∙" not in shown, "the ticket page draws no tasks row"
    page.keys("Up", "Enter")
    page.see("Your answer ❯")
    page.keys("-l", "Recycled matte")
    assert parked(board()), "the asker must still be parked when answered"
    page.keys("Enter")
    hand = wait(lambda: delivered("T-1"), bool, "delivery to the parked asker", seconds=10)[0]
    answer = hand["responses"][0]
    assert answer["text"] == "Recycled matte"
    print(f"Delivered after {answer['sent_ms'] - answer['queued_ms']} ms.")
    page.keep("5-final", "Your answer", "Recycled matte", "answered")
    pane = tmux("TESTBOARD_TMUX_SOCK", "capture-pane", "-ep", "-t",
                answer["recipient"]["session"].replace("-", "")[:16])
    assert "Recycled matte" in SGR.sub("", pane)
    (output / "5-recipient.ansi").write_text(pane)


def agy(output):
    page = Page(output, 120, 30)
    page.select("T-1")
    thought = "Checking the proof before running the layout tests."
    rows = ["agy · thinking", thought, "• Read(proof.md)", "• Bash(cargo test)", "Running command"]
    page.see(*rows)
    seat = board()["sessions"][0]
    assert seat["kind"] == "agy" and seat["state"]["state"] == "running"
    raw = tmux("TESTBOARD_TMUX_SOCK", "capture-pane", "-ep", "-t", seat["id"].replace("-", "")[:16])
    (output / "6-pane.ansi").write_text(raw)
    assert "Checking the proof before running..." in SGR.sub("", raw)
    assert "esc to cancel" in SGR.sub("", raw)
    # Read the colour-bearing cells through several spinner frames. A crest
    # would split or recolour the persisted thought even if its words stayed.
    styles = set()
    # Two 2.4 s sweeps and the 1.6 s rest (theme::shimmer_crest).
    until = time.monotonic() + 6.5
    while time.monotonic() < until:
        frame = page.frame()
        plain = SGR.sub("", frame)
        assert plain.count("Checking the proof before") == 1 and plain.count("agy · thinking") == 1
        positions = [plain.index(word) for word in rows]
        assert positions == sorted(positions), "tools moved above the persisted thought"
        line = next(line for line in frame.splitlines() if thought in SGR.sub("", line))
        styles.add(line.split(thought)[0])
        assert thought in line, "ink changed inside the persisted thought"
        time.sleep(0.12)
    assert len(styles) == 1, "ink changed across frames"
    page.keep("6-final", *rows)


def mesophon(output):
    b = board()
    assert not b["tickets"] and not b["sessions"], "walk-empty must have no tickets or sessions"
    snapshot = {"columns": [c["name"] for c in b["columns"]], "tickets": b["tickets"]}
    env = dict(os.environ, MESOPHON_WALK_BOARD=json.dumps(snapshot))
    for size in ("phone", "desktop"):
        subprocess.run(["node", str(ROOT / "web/mesophon/ux.test.js"), "--cell", str(output),
                        "chromium", size, "chalk", "hands", "chat", "empty-boot"],
                       check=True, env=env)


def styled_rows(frame):
    """Resolve tmux's SGR to displayed foreground, background and weight."""
    fg, bg = DEFAULT_FG, DEFAULT_BG
    bold = reverse = hidden = False

    def displayed():
        front, back = (bg, fg) if reverse else (fg, bg)
        return Ink(back if hidden else front, back, bold)

    for line in frame.splitlines():
        ink = []
        end = 0
        for sgr in SGR.finditer(line):
            ink.extend([displayed()] * (sgr.start() - end))
            end = sgr.end()
            # tmux writes semicolon-separated SGR, including compound resets like 0;7.
            params = iter(int(n or 0) for n in sgr[0][2:-1].split(";"))
            for code in params:
                if code == 0:
                    fg, bg = DEFAULT_FG, DEFAULT_BG
                    bold = reverse = hidden = False
                elif code in (1, 22):
                    bold = code == 1
                elif code in (7, 27):
                    reverse = code == 7
                elif code in (8, 28):
                    hidden = code == 8
                elif code in (38, 48):
                    mode = next(params)
                    if mode == 2:
                        colour = (next(params), next(params), next(params))
                    elif mode == 5:
                        colour = next(params)
                    else:
                        raise ValueError(f"unexpected tmux colour mode {mode}")
                    if code == 38:
                        fg = colour
                    else:
                        bg = colour
                elif code == 39:
                    fg = DEFAULT_FG
                elif code == 49:
                    bg = DEFAULT_BG
                elif 30 <= code <= 37 or 90 <= code <= 97:
                    fg = code - 30 if code < 90 else 8 + (code - 90)
                elif 40 <= code <= 47 or 100 <= code <= 107:
                    bg = code - 40 if code < 100 else 8 + (code - 100)
        ink.extend([displayed()] * (len(line) - end))
        yield SGR.sub("", line), ink


def check_held_wake(frame):
    rows = styled_rows(frame)
    header, ink = next(rows, ("", []))
    badge = re.search(r"(?<!\S)!1(?!\S)", header)
    assert badge, "expected !1 in the board header"
    badge_ink = ink[badge.start():badge.end()]
    accent = badge_ink[0].bg

    def on_accent(cell):
        return cell.bg == accent and cell.fg != cell.bg

    assert accent != DEFAULT_BG and all(on_accent(i) for i in badge_ink), (
        "expected a visible needs-you badge")

    for title, ink in rows:
        mark = re.search(r"! (?P<crown>[♛K]) Coordinate the release\b", title)
        if mark:
            assert on_accent(ink[mark.start()]), "expected a visible ! on the crown's attention colour"
            notice, ink = next(rows, ("", []))
            col = mark.start("crown")
            assert notice.startswith(HELD_REASON, col), "expected the reason directly below the crown"
            reason_ink = ink[col:col + len(HELD_REASON)]
            assert all(i.fg != i.bg and (i.bold if accent == DEFAULT_FG else i.fg == accent)
                       for i in reason_ink), "expected the full reason in visible needs-you ink"
            return
    raise AssertionError("expected ! beside the crown title")


def held_wake(output):
    page = Page(output, 80, 24)
    page.focus("T-1")
    check_held_wake(page.keep("9-held", "!1", "Coordinate the release", HELD_REASON))


def answer_selection(output):
    key = "T-1"
    paper = "Which paper for the winter catalogue?"
    print_run = "How many copies should we print?"

    def open_hands():
        ticket = next(t for t in board()["tickets"] if t["short_key"] == key)
        return [h["reason"] for h in ticket.get("open_hands", [])]

    wait(open_hands, lambda hands: hands == [paper, print_run], "both catalogue asks")
    page = Page(output, 120, 30)
    page.select(key)
    page.see("NEEDS YOU")
    page.keys("Up", "Up", "Enter")
    page.keep("11-choices", f"▎ {paper}", "1  Recycled matte", "2  Silk")
    time.sleep(0.35)  # Clear the held-key guard on terminals without repeat events.
    page.keys("1")
    receipt = wait(lambda: delivered(key), bool, "the paper answer delivered to the asker")[0]
    assert receipt["reason"] == paper and receipt["responses"][0]["text"] == "Recycled matte"
    assert open_hands() == [print_run]
    page.keep("11-answered", f"▎ {paper}", "answered", "Your answer", "Recycled matte")
    page.keys("Down")
    page.keep("11-next", f"▎ {print_run}")


def provisioning_footer(output):
    title = "Review the launch checklist"
    release = Path(os.environ["TESTBOARD_TMP"], "release-init")
    Path(release.parent, "agents.json").write_text("{}")
    Path(os.environ["REPO"], ".mesimon-worktree-init.sh").write_text(
        f"while [ ! -f {shlex.quote(str(release))} ]; do sleep 0.1; done\n"
    )
    page = Page(output, 120, 30)
    page.keys("o")
    page.see(" NEW ")
    page.keys("-l", title)
    page.keys("-l", "\x1b[Z")  # Shift+Tab, independent of tmux's extended keys.
    page.see("worktree")
    page.keys("-l", "\x1b\r")  # The legacy Shift+Enter chord.

    def footer(frame):
        return SGR.sub("", frame).splitlines()[-1].strip()

    receipt = "provisioning worktree ∙ agent starts when ready"
    wait(page.frame, lambda frame: footer(frame) == receipt, receipt)
    print(footer(page.frame()), flush=True)

    # From this point the Board receives no input. The init script and the
    # agent speak to the daemon, which pushes each state to the Board.
    release.touch()

    def running():
        return next(
            (s for s in board()["sessions"] if s["state"]["state"] == "running"), None
        )

    session = wait(running, bool, "a running agent")
    wait(page.frame, lambda frame: "provisioning worktree" not in footer(frame),
         "the launch receipt to clear")
    with Wire(os.environ["TESTBOARD_ORCH_SOCK"]) as wire:
        wire.request_as({"kind": "agent", "session": session["id"]},
                        {"cmd": "agent_raise_hand", "reason": "Please review the checklist"})

    def lit(frame):
        return "!1" in SGR.sub("", frame).splitlines()[0]

    frame = wait(page.frame, lit, "the Board's needs-you mark")
    hint = "the agent needs you ∙ enter ticket"
    assert footer(frame).startswith(hint), footer(frame)
    print("First needs-you frame without Board input:", footer(frame), flush=True)
    (output / "board-120x30.ansi").write_text(frame)
    page.tmux("resize-window", "-x", "80", "-y", "24")
    frame = wait(page.frame, lambda frame: len(frame.splitlines()) == 24
                 and lit(frame) and footer(frame).startswith(hint), "the 80×24 needs-you footer")
    (output / "board-80x24.ansi").write_text(frame)


def scroll(output):
    """Row 12: with the ask draft open at 120x30 (80x24 draws no preview
    beside the rail), wheel from the tail to the top and back, one notch a
    frame, keeping every frame (T-1745)."""
    page = Page(output, 120, 30)
    page.select("T-1")
    # The scripted turn has ended: the preview reads the finished transcript.
    page.see("REVIEW", "page preview", "Tail: the last message.")
    page.keys("M-Enter")
    page.keys("-l", "Scroll draft")
    full = SGR.sub("", page.see("ASK ", "Scroll draft", "Tail: the last message."))
    at = next(y for y, line in enumerate(full.splitlines(), 1) if "Tail: the last message." in line)
    frames = [full]

    def preview(frame):
        # The transcript's rows, PREVIEW header to the draft's rule, in the
        # preview's own columns (the rail and the animated mascot sit right
        # of them). A status subtitle that comes and goes moves the header.
        lines = [line[:88] for line in frame.splitlines()]
        top = next(i for i, line in enumerate(lines) if "PREVIEW" in line)
        rule = next(i for i, line in enumerate(lines) if i > top and line.lstrip().startswith("───"))
        return lines[top + 1:rule]

    def same_tail(a, b):
        rows = min(len(a), len(b))
        return rows > 0 and a[-rows:] == b[-rows:]

    tail = preview(full)

    def wheel(button, limit=80):
        for _ in range(limit):
            before = preview(frames[-1])
            page.keys("-l", f"\x1b[<{button};10;{at}M")
            time.sleep(0.15)
            frame = SGR.sub("", page.frame())
            assert "Scroll draft" in frame, f"the draft left the page at frame {len(frames)}"
            frames.append(frame)
            if same_tail(preview(frame), before):
                return
        raise AssertionError("the transcript never reached its end")

    try:
        wheel(64)
        assert "Proof line 01" in frames[-1], "the top of the transcript never showed"
        wheel(65)
        assert same_tail(preview(frames[-1]), tail), "the tail frame differs after the round trip"
    finally:
        for index, frame in enumerate(frames):
            (output / f"12-{index:03d}.txt").write_text(frame)
    page.keep("12-tail", "Tail: the last message.", "Scroll draft")

if __name__ == "__main__":
    rows = {"1": rounds, "4": forge, "5": background, "6": agy, "8": mesophon, "9": held_wake,
            "11": answer_selection, "12": scroll, "provisioning-footer": provisioning_footer}
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("row", choices=rows)
    parser.add_argument("output", type=Path, help="directory outside the disposable board")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    rows[args.row](output)
    print(f"Row {args.row} captured in {output}.")
