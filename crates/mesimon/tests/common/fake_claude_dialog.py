#!/usr/bin/env python3
"""A stand-in for Claude Code's AskUserQuestion dialog (T-571).

It draws the screens measured on Claude Code 2.1.287 and walks them under the
keys tmux sends, so an answer's walk is tested against the shape it was built
from (the daemon's unit tests hold the captured screens themselves):

* one question with one choice: ` ☐ Header`, the question, numbered rows with
  their descriptions, `Type something.`, a rule, `Chat about this`, and the
  footer; Enter on a row answers it at once.
* a batch, or a question that takes several choices: the tab bar
  `←  ☐ A  ☒ B  ✔ Submit  →` (☒ once a tab has an answer), the question,
  then rows. A one-choice row's Enter answers it and moves to the next tab. A
  several-choice row is `[ ] label` or `[✔] label`; Space or Enter ticks it,
  the text row is `[ ] Type something` and pasted words tick it, and the
  unnumbered row under it reads `Next`, or `Submit` on the last question.
  After the last question comes the review: `Review your answers`, a
  `● question` / `→ answer` pair per question (ticks in the order they were
  made, joined by `, `), `Ready to submit your answers?`, `1. Submit answers`
  and `2. Cancel`, and no footer.

* a plan (T-582), when the tool input is `{"plan": "..."}`: the plan's lines,
  `Would you like to proceed?` and the three rows measured on 2.1.287 (T-573,
  row 6) — `1. Yes, auto-accept edits`, `2. Yes, manually approve edits`,
  `3. Tell Claude what to change` — the cursor on the first — and under them
  the two lines 2.1.310 draws (T-943): `shift+tab to approve with this
  feedback` and `ctrl+g to edit in Nvim · <plan file>`, the plan file named
  and the line wrapped as 2.1.330 does (T-1432). Enter on either `Yes`
  row accepts it: the row's label is written to `accepted-<ticket>`. The
  third row is a field in place, as measured on 2.1.310: words typed or
  pasted with the cursor on it are drawn in place of its label, and Enter on
  it with words in it sends the plan back, written to `changed-<ticket>.json`
  (`{"row": <its label>, "text": <the words>}`); Enter on it empty does
  nothing. Two switches for the tests, files next to this one: with
  `paste-delay-<ticket>` (seconds) a paste into the field is drawn that much
  later, a window for what a person does between a paste and its Enter; with
  `keep-<ticket>` the dialog stays up after a plan sent back, as one whose
  Enter was not taken.

Escape anywhere declines. The dialog is `dialog-<MESIMON_TICKET>.json` next to
this file, the tool input (`{"questions": [...]}` or `{"plan": "..."}`),
written by the test. With `"transcript"` and `"tool_use_id"` beside the input,
the transcript is written as Claude Code 2.1.310 writes it (T-957, measured):
the call when the dialog is drawn, and at the key that ends it the call's
result — `is_error` with the words for a plan sent back, `is_error` with
"STOP …" and then an interrupt record and the turn's close for an Escape, the
approval or the answers for an accept. While
it is absent the pane paints Claude's composer and appends each line typed or
pasted into it to `got.txt`, as the shell stubs do. An answer is written to
`answered-<ticket>.json` as Claude's `tool_response.answers` reads (question
to answer), a refusal to `declined-<ticket>`, and the dialog file is removed.
Every chunk of keys read is appended to `keys-<ticket>`. A `banner` file next
to this one, when there is one, is drawn above everything (the relay's tests
wait for theirs before they go on).
"""
import json
import os
import select
import sys
import termios
import time
import tty

HERE = os.path.dirname(os.path.abspath(__file__))
TICKET = os.environ.get("MESIMON_TICKET", "none")
DIALOG = os.path.join(HERE, f"dialog-{TICKET}.json")
RULE = "─" * 60


def put_whole(path, text):
    """`text` at `path`, there whole or not at all: a test that waits for
    the file to exist reads it at once, and an open file is empty until its
    write (T-1019, `the_crown_sends_a_plan_back_with_words` on ubuntu)."""
    part = path + ".part"
    with open(part, "w") as f:
        f.write(text)
    os.replace(part, path)


def append(name, text):
    with open(os.path.join(HERE, name), "a") as f:
        f.write(text)


def banner():
    try:
        with open(os.path.join(HERE, "banner")) as f:
            return f.read().splitlines()
    except OSError:
        return []


def transcribed():
    """The dialog file's transcript path and call id, if it carries them."""
    try:
        with open(DIALOG) as f:
            raw = json.load(f)
        return raw["transcript"], raw["tool_use_id"]
    except (OSError, ValueError, KeyError, TypeError):
        return None


REFUSED = ("The user doesn't want to proceed with this tool use. The tool use was rejected "
           "(eg. if it was a file edit, the new_string was NOT written to the file). ")


def write(transcript, *records):
    """Records stamped as Claude Code stamps them, UTC to the millisecond."""
    now = time.time()
    stamp = time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(now)) + f".{int(now * 1000) % 1000:03d}Z"
    with open(transcript, "a") as f:
        for record in records:
            f.write(json.dumps({"timestamp": stamp, **record}) + "\n")


def result(call, content, error):
    block = {"type": "tool_result", "content": content, "tool_use_id": call}
    if error:
        block["is_error"] = True
    return {"uuid": f"result-{call}", "type": "user",
            "message": {"role": "user", "content": [block]}}


def load():
    try:
        with open(DIALOG) as f:
            tool_input = json.load(f)
        if "plan" in tool_input:
            return tool_input
        return tool_input["questions"]
    except (OSError, ValueError, KeyError, TypeError):
        return None


# 2.1.330 names a plan file after its prompt and its session id (this one is
# invented, of that shape and length; T-1432), and wraps the editor line itself at the pane's width, each piece
# indented, so `-J` does not join it: at 80 columns this one is two lines.
PLAN_FILE = "~/.claude/plans/brave-whistling-otter-of-3f1c9a52-7d04-4b8e-a6f1-2c9e5b0d7a43.md"


def editor_line():
    line = "ctrl+g to edit in Nvim · " + PLAN_FILE
    try:
        width = max(os.get_terminal_size(sys.stdout.fileno()).columns - 6, 20)
    except OSError:
        width = 74
    return ["   " + line[at:at + width] for at in range(0, len(line), width)]


class Plan:
    ROWS = ["Yes, auto-accept edits", "Yes, manually approve edits", "Tell Claude what to change"]

    def __init__(self, tool_input):
        self.plan = tool_input["plan"]
        self.cursor = 0
        self.accepted = None
        self.field = ""
        self.pending = []

    def tick(self):
        """Draw the pastes whose delay is over."""
        now = time.monotonic()
        while self.pending and self.pending[0][0] <= now:
            self.field += self.pending.pop(0)[1]

    def draw(self):
        lines = [RULE, " Ready to code?", "", " Here is Claude's plan:", ""]
        lines += ["  " + line for line in self.plan.splitlines()]
        lines += ["", " Would you like to proceed?", ""]
        for i, row in enumerate(self.ROWS):
            label = self.field if i == 2 and self.field else row
            lines.append((" ❯ " if self.cursor == i else "   ") + f"{i + 1}. {label}")
        lines.append("      shift+tab to approve with this feedback")
        lines += editor_line()
        return lines

    def key(self, kind, text=""):
        if kind == "esc":
            return "decline"
        if kind == "up":
            self.cursor = max(self.cursor - 1, 0)
        elif kind == "down":
            self.cursor = min(self.cursor + 1, len(self.ROWS) - 1)
        elif kind == "enter" and self.cursor < 2:
            self.accepted = self.ROWS[self.cursor]
            return "accept"
        elif kind == "enter" and self.field:
            return "change"
        elif kind == "paste" and self.cursor == 2:
            try:
                with open(os.path.join(HERE, f"paste-delay-{TICKET}")) as f:
                    delay = float(f.read().strip() or "0")
            except (OSError, ValueError):
                delay = 0.0
            self.pending.append((time.monotonic() + delay, text))
            self.tick()
        elif kind in ("char", "space") and self.cursor == 2:
            self.field += text or " "
        return None


class Dialog:
    def __init__(self, questions):
        self.qs = questions
        self.batched = len(questions) > 1 or any(q.get("multiSelect") for q in questions)
        self.tab = 0
        self.cursor = 0
        self.picked = [None] * len(questions)
        self.ticks = [[] for _ in questions]
        self.texts = [""] * len(questions)
        self.text_ticked = [False] * len(questions)

    def multi(self):
        return self.tab < len(self.qs) and self.qs[self.tab].get("multiSelect")

    def rows(self):
        """How many cursor positions the tab has."""
        if self.tab == len(self.qs):
            return 2
        n = len(self.qs[self.tab]["options"])
        return n + 3 if self.multi() else n + 2

    def answered(self, i):
        return self.picked[i] is not None or bool(self.ticks[i]) or self.text_ticked[i]

    def answer(self, i):
        q = self.qs[i]
        if q.get("multiSelect"):
            words = [q["options"][o]["label"] if o >= 0 else self.texts[i] for o in self.ticks[i]]
            return ", ".join(words)
        if self.picked[i] == "text":
            return self.texts[i]
        return q["options"][self.picked[i]]["label"]

    def draw(self):
        lines = []
        mark = lambda at: "❯ " if self.cursor == at else "  "
        if self.batched:
            tabs = "  ".join(("☒ " if self.answered(i) else "☐ ") + q["header"]
                             for i, q in enumerate(self.qs))
            lines += [RULE, f"←  {tabs}  ✔ Submit  →", ""]
        else:
            lines += [RULE, " ☐ " + self.qs[0]["header"], ""]
        if self.tab == len(self.qs):
            lines += ["Review your answers", ""]
            for i, q in enumerate(self.qs):
                lines += [" ● " + q["question"], "   → " + self.answer(i)]
            lines += ["", "Ready to submit your answers?", "",
                      mark(0) + "1. Submit answers", mark(1) + "2. Cancel"]
            return lines
        q = self.qs[self.tab]
        n = len(q["options"])
        lines += [q["question"], ""]
        if self.multi():
            for i, o in enumerate(q["options"]):
                tick = "✔" if i in self.ticks[self.tab] else " "
                lines.append(f"{mark(i)}{i + 1}. [{tick}] {o['label']}")
                if o.get("description"):
                    lines.append("         " + o["description"])
            tick = "✔" if self.text_ticked[self.tab] else " "
            lines.append(f"{mark(n)}{n + 1}. [{tick}] {self.texts[self.tab] or 'Type something'}")
            button = "Submit" if self.tab == len(self.qs) - 1 else "Next"
            lines.append(("❯    " if self.cursor == n + 1 else "     ") + button)
            chat = n + 2
        else:
            for i, o in enumerate(q["options"]):
                lines.append(f"{mark(i)}{i + 1}. {o['label']}")
                if o.get("description"):
                    lines.append("     " + o["description"])
            lines.append(f"{mark(n)}{n + 1}. {self.texts[self.tab] or 'Type something.'}")
            chat = n + 1
        # Numbered after the text row either way: the button has no number.
        lines += [RULE, f"{mark(chat)}{n + 2}. Chat about this", ""]
        nav = "Tab/Arrow keys to navigate" if self.batched else "↑/↓ to navigate"
        lines.append(f"Enter to select · {nav} · Esc to cancel")
        return lines

    def advance(self):
        self.tab += 1
        self.cursor = 0
        if not self.batched or self.tab > len(self.qs):
            return "submit"
        return None

    def key(self, kind, text=""):
        """Apply one key; `submit` or `decline` when the dialog ends."""
        if kind == "esc":
            return "decline"
        if kind == "up":
            self.cursor = max(self.cursor - 1, 0)
        elif kind == "down":
            self.cursor = min(self.cursor + 1, self.rows() - 1)
        elif self.tab == len(self.qs):
            if kind == "enter" and self.cursor == 0:
                return "submit"
        elif kind == "paste" or kind == "char":
            n = len(self.qs[self.tab]["options"])
            if self.cursor == n:
                self.texts[self.tab] += text
                if self.multi() and self.texts[self.tab] and not self.text_ticked[self.tab]:
                    self.text_ticked[self.tab] = True
                    self.ticks[self.tab].append(-1)
        elif self.multi():
            n = len(self.qs[self.tab]["options"])
            ticks = self.ticks[self.tab]
            if kind in ("space", "enter") and self.cursor < n:
                if self.cursor in ticks:
                    ticks.remove(self.cursor)
                else:
                    ticks.append(self.cursor)
            elif kind == "enter" and self.cursor == n:
                self.text_ticked[self.tab] = not self.text_ticked[self.tab]
                if -1 in ticks:
                    ticks.remove(-1)
                if self.text_ticked[self.tab]:
                    ticks.append(-1)
            elif kind == "space" and self.cursor == n:
                self.texts[self.tab] += " "
            elif kind == "enter" and self.cursor == n + 1 and self.answered(self.tab):
                return self.advance()
        elif kind == "enter":
            n = len(self.qs[self.tab]["options"])
            if self.cursor < n:
                self.picked[self.tab] = self.cursor
            elif self.cursor == n and self.texts[self.tab]:
                self.picked[self.tab] = "text"
            else:
                return None
            if not self.batched:
                return "submit"
            return self.advance()
        return None


def tokens(data):
    """Split what tmux sent into keys: pastes, arrows, Escape, Enter, Space."""
    i = 0
    while i < len(data):
        if data.startswith(b"\x1b[200~", i):
            end = data.find(b"\x1b[201~", i)
            end = len(data) if end < 0 else end
            yield "paste", data[i + 6:end].decode("utf-8", "replace")
            i = end + 6
        elif data.startswith((b"\x1b[A", b"\x1bOA"), i):
            yield "up", ""
            i += 3
        elif data.startswith((b"\x1b[B", b"\x1bOB"), i):
            yield "down", ""
            i += 3
        elif data.startswith(b"\x1b[", i) or data.startswith(b"\x1bO", i):
            i += 3
        elif data[i:i + 1] == b"\x1b":
            yield "esc", ""
            i += 1
        elif data[i:i + 1] in (b"\r", b"\n"):
            yield "enter", ""
            i += 1
        elif data[i:i + 1] == b" ":
            yield "space", ""
            i += 1
        else:
            j = i + 1
            while j < len(data) and data[j] >= 0x80 and data[j] < 0xC0:
                j += 1
            yield "char", data[i:j].decode("utf-8", "replace")
            i = j


def main():
    fd = sys.stdin.fileno()
    tty.setraw(fd, termios.TCSANOW)
    attrs = termios.tcgetattr(fd)
    attrs[0] &= ~termios.ICRNL
    termios.tcsetattr(fd, termios.TCSANOW, attrs)
    # Claude asks for bracketed paste, so tmux brackets what it pastes.
    sys.stdout.write("\x1b[?2004h")
    dialog, source, typed, drawn, record = None, None, "", None, None
    # A synthetic UserPromptSubmit consumes the launch title just as Enter does.
    turn = None
    if "--session-id" in sys.argv and os.environ.get("TMUX"):
        session = sys.argv[sys.argv.index("--session-id") + 1]
        turn = os.path.join(os.path.dirname(os.environ["TMUX"].split(",")[0]), "turn-" + session)
    while True:
        if turn and os.path.exists(turn) and not select.select([fd], [], [], 0)[0]:
            turn, typed = None, ""
        questions = load()
        if questions is None:
            dialog, source = None, None
        elif json.dumps(questions) != source:
            typed = ""
            shape = Plan if isinstance(questions, dict) else Dialog
            dialog, source = shape(questions), json.dumps(questions)
            record = transcribed()
            if record:
                name = "ExitPlanMode" if shape is Plan else "AskUserQuestion"
                tool_input = questions if shape is Plan else {"questions": questions}
                write(record[0], {"uuid": f"call-{record[1]}", "type": "assistant",
                                  "message": {"role": "assistant", "content": [
                                      {"type": "tool_use", "id": record[1], "name": name,
                                       "input": tool_input}]}})
        if isinstance(dialog, Plan):
            dialog.tick()
        top = "\x1b[2J\x1b[H" + "".join(line + "\r\n" for line in banner())
        if dialog:
            screen = top + "\r\n".join(dialog.draw())
        else:
            screen = top + "\r\n".join(
                [RULE, "❯ " + typed.replace("\n", "\r\n  ") + "\x1b7", RULE, "  ? for shortcuts\x1b8"])
        if screen != drawn:
            sys.stdout.write(screen)
            sys.stdout.flush()
            drawn = screen
        if not select.select([fd], [], [], 0.1)[0]:
            continue
        data = os.read(fd, 65536)
        append(f"keys-{TICKET}", repr(data) + "\n")
        for kind, text in tokens(data):
            if not dialog:
                if kind == "enter":
                    append("got.txt", typed + "\n")
                    typed = ""
                elif kind == "paste":
                    turn = None
                    typed += text.replace("\r", "\n")
                elif kind == "char" and text in ("\x03", "\x15"):
                    typed = ""
                elif kind in ("char", "space"):
                    typed += text or " "
                continue
            ended = dialog.key(kind, text)
            kept = ended == "change" and os.path.exists(os.path.join(HERE, f"keep-{TICKET}"))
            # The dialog file goes before any word of how it ended: a test
            # that reads one writes the next dialog, which a remove after
            # it would take with it (T-1002).
            if ended and not kept:
                os.remove(DIALOG)
            if ended == "accept":
                put_whole(os.path.join(HERE, f"accepted-{TICKET}"), dialog.accepted)
                if record:
                    write(record[0], result(record[1], "User has approved your plan.", False))
            elif ended == "change":
                put_whole(os.path.join(HERE, f"changed-{TICKET}.json"),
                          json.dumps({"row": dialog.ROWS[2], "text": dialog.field}))
                if kept:
                    continue
                if record:
                    said = REFUSED + "To tell you how to proceed, the user said: " + dialog.field
                    write(record[0], result(record[1], said, True))
            elif ended == "submit":
                answers = {q["question"]: dialog.answer(i) for i, q in enumerate(dialog.qs)}
                put_whole(os.path.join(HERE, f"answered-{TICKET}.json"), json.dumps(answers))
                if record:
                    write(record[0], result(record[1], "Your questions have been answered.", False))
            elif ended == "decline":
                append(f"declined-{TICKET}", "declined\n")
                if record:
                    stop = REFUSED + ("STOP what you are doing and wait for the user to tell "
                                      "you how to proceed.")
                    write(record[0], result(record[1], stop, True),
                          {"uuid": f"abort-{record[1]}", "type": "user", "message": {
                              "role": "user", "content": [{"type": "text", "text":
                                  "[Request interrupted by user for tool use]"}]}},
                          {"uuid": f"close-{record[1]}", "type": "system",
                           "subtype": "turn_duration", "durationMs": 1})
            if ended:
                dialog, source = None, None
                break


main()
