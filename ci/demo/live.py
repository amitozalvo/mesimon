"""Live test boards (T-1479): the agents are real agy sessions on a named
model, and every hand on the board is one an agent raised itself.

A scenario with a `[live]` table is played here instead of on
`scripted_agent.py`:

    [live]
    provider = "agy"                        the one live provider so far
    model = "gemini-4-hydrogen-medium"      an `agy models` id; no substitute
    first_hand_minutes = 10                 optional; --check's bound on the wait below

    [files]                                 the repository's files, path = text
    "report.py" = '''…'''

    [[ticket]]  name, title, description    no `steps`: the description is the
                                            person's brief, and the agent's words,
                                            calls and hands are its own

What stays the person's: agy runs with the person's own HOME, where its
sign-in lives, so each live session leaves one conversation in agy's list.
Nothing of theirs is copied or written. The board's own processes keep the
test board's HOME; the daemon reads agy's data through a view folder (a
`settings.json` trusting only the throwaway repository, and links to agy's
`brain` and `conversations`), the way `ci/rig/agy.py` does, so agy never
shows its folder-trust dialog and the person's trust list is unchanged.

The interactive board opens as soon as its seats are ready (each launched on
the named model, its board tools connected, its brief sent): no hand and no
model call is awaited, and hands arrive on it as the agents raise them. On
leaving, it reports what each agent did (`report`). Starting stops with the
reason, and cleans up, on: agy missing, the model not listed, a seat launched
on another model, agy asking to sign in or any other dialog before the first
prompt, a seat that never draws. `--check` alone waits, bounded, until every
live ticket has an open hand that its own agent's transcript shows as a
raise_hand call, on the named model in that transcript too, before judging
anything. Nothing ever falls back to another model or to scripted agents.
"""

import json
import os
import re
import shutil
import subprocess
import threading
import time

from wire import WireError

AGY_MODELS_SECONDS = 60
SEAT_SECONDS = 90
PROVIDERS = ("agy",)
TIER_ID = "testboard-live"
TIER_NAME_MAX = 16  # core/src/tier.rs


class LiveError(Exception):
    """A live board cannot be laid as asked; the words say why."""


def validate(sc):
    live = sc.get("live")
    if live is None:
        return sc
    if live.get("provider") not in PROVIDERS:
        raise LiveError(f"[live] provider is one of {', '.join(PROVIDERS)}, "
                        f"not {live.get('provider')!r}")
    if not live.get("model"):
        raise LiveError("[live] names the model its agents run on")
    for t in sc.get("ticket") or []:
        if t.get("steps"):
            raise LiveError(f"{t['name']}: a live agent plays no scripted steps")
        if t.get("crown"):
            raise LiveError(f"{t['name']}: a live board crowns nobody")
        if not t.get("description"):
            raise LiveError(f"{t['name']}: a live ticket's description is the person's brief")
        followups = t.get("followups", [])
        if not isinstance(followups, list) or not all(
                isinstance(f, str) and f.strip() for f in followups):
            raise LiveError(f"{t['name']}: followups are the task's next prompts, as words")
    if sc.get("check"):
        raise LiveError("a live scenario's check is the launcher's own (--check)")
    return sc


# ---------------------------------------------------------------- agy


def person_agy_home():
    return os.environ.get("MESIMON_AGY_HOME") or os.path.join(
        os.path.expanduser("~"), ".gemini", "antigravity-cli")


def preflight(model):
    """agy's path and the model's label from `agy models`, or a LiveError."""
    agy = shutil.which("agy")
    if not agy:
        raise LiveError("agy is not on PATH: install the Antigravity CLI and sign in once")
    try:
        out = subprocess.run([agy, "models"], capture_output=True, text=True,
                             timeout=AGY_MODELS_SECONDS)
    except subprocess.TimeoutExpired:
        raise LiveError(f"`agy models` did not answer in {AGY_MODELS_SECONDS} s") from None
    listed = {}
    for line in out.stdout.splitlines():
        model_id, _, label = line.partition("\t")
        if label:
            listed[model_id.strip()] = label.strip()
    if model not in listed:
        said = (out.stderr or out.stdout).strip().splitlines()[-1:] or ["nothing"]
        raise LiveError(f"`agy models` does not list {model} (it said: {said[0]}); "
                        "the board runs no other model in its place")
    return agy, listed[model]


def lay_agy(tmp, home_env, agy, repo):
    """The wrapper the board launches as agy and the view folder the daemon
    reads agy through. Returns the env the board's processes take."""
    real_home = os.path.expanduser("~")
    wrapper = os.path.join(tmp, "bin", "agy")
    with open(wrapper, "w") as f:
        # agy alone takes the person's HOME: its sign-in is there.
        f.write("#!/bin/sh\nHOME=" + quote(real_home) + "\nexport HOME\nexec "
                + quote(agy) + ' "$@"\n')
    os.chmod(wrapper, 0o700)
    view = os.path.join(tmp, "agy-view")
    os.makedirs(view, mode=0o700)
    with open(os.path.join(view, "settings.json"), "w") as f:
        json.dump({"trustedWorkspaces": [os.path.realpath(repo)]}, f)
    theirs = person_agy_home()
    for name in ("brain", "conversations"):
        os.symlink(os.path.join(theirs, name), os.path.join(view, name),
                   target_is_directory=True)
    return {"MESIMON_AGY_BIN": wrapper, "MESIMON_AGY_HOME": view}


def quote(s):
    return "'" + s.replace("'", "'\\''") + "'"


def read_rows(path):
    rows = []
    try:
        with open(path) as f:
            for line in f:
                try:
                    rows.append(json.loads(line))
                except ValueError:
                    continue
    except OSError:
        pass
    return rows


def _json(value):
    if isinstance(value, str):
        try:
            return json.loads(value)
        except ValueError:
            return value
    return value


def _lower_keys(d):
    return {str(k).lower(): v for k, v in d.items()} if isinstance(d, dict) else d


def raise_calls(rows):
    """The reasons of every raise_hand call in agy's transcript, in order:
    the board tool called directly (`mcp_mesimon_raise_hand`) or through
    agy's `call_mcp_tool` (`{ServerName, ToolName, Arguments}`, agy 1.5.15)."""
    found = []
    for row in rows:
        for call in _json(row.get("tool_calls")) or []:
            name = call.get("name", "")
            args = _lower_keys(_json(call.get("args")) or {})
            if not isinstance(args, dict):
                continue
            if not name.endswith("raise_hand"):
                tool = " ".join(str(args.get(k, "")) for k in ("toolname", "tool_name", "tool"))
                inner = _lower_keys(_json(args.get("arguments") or args.get("args")
                                          or args.get("input")))
                if "raise_hand" not in tool or not isinstance(inner, dict):
                    continue
                args = inner
            if isinstance(args.get("reason"), str):
                found.append(args["reason"])
    return found


def receipts(rows):
    """The ids of the hands the board's raise_hand receipts in agy's
    transcript name (`{"id", "status": "opened", "stays", …}`): the board's
    own answer to this agent's call."""
    ids = set()
    for row in rows:
        content = row.get("content")
        if row.get("type") != "GENERIC" or not isinstance(content, str):
            continue
        for line in content.splitlines():
            line = line.strip()
            if line.startswith("{"):
                got = _json(line)
                if (isinstance(got, dict) and got.get("id") and
                        ("stays" in got or (got.get("route") == "person" and
                         got.get("status") in ("opened", "renewed", "updated", "already_open") and
                         isinstance(got.get("revision"), int)))):
                    ids.add(got["id"])
    return ids


def models_used(rows):
    return sorted({row["model"] for row in rows if row.get("model")})


def model_is(seen, model, label):
    return bool(seen) and all(m in (model, label) for m in seen)


def hand_was_called(reason, calls):
    """Whether an agent's raise_hand call carried a hand's words (the board
    scrubs them to one line, so compare that way)."""
    def one_line(s):
        return " ".join(s.split())
    return any(one_line(c).startswith(one_line(reason)) or one_line(reason) == one_line(c)
               for c in calls)


def genuine(hands, rows):
    """The hands whose words this agent's raise_hand call carried and whose
    id the board's receipt in its transcript names (an older build's hand
    has no id to match)."""
    calls, ids = raise_calls(rows), receipts(rows)
    return [h for h in hands if (not h.get("id") or h["id"] in ids)
            and hand_was_called(h.get("reason", ""), calls)]


# ---------------------------------------------------------------- the board


def configure(board, w, model, label):
    """Board settings for live agents: agy, the board's tools, one tier on
    the named model for every live ticket."""
    w.request({"cmd": "set_agent_provider", "provider": "agy"})
    w.request({"cmd": "set_mcp_tools", "on": True})
    w.request({"cmd": "set_system_prompt", "on": True})
    w.save_tier("board", {"id": TIER_ID, "name": tier_name(label), "provider": "agy",
                          "model": model})
    for tid in board.ids.values():
        w.request({"cmd": "set_ticket_tier", "id": tid, "tier": TIER_ID})


def tier_name(label):
    """agy's label as a tier's name, which is at most sixteen characters:
    `Gemini 4 Hydrogen (Medium)` is `Hydrogen-Medium`."""
    words = re.sub(r"^Gemini [\d.]+ ", "", label)
    name = "-".join(re.findall(r"[A-Za-z0-9_]+", words))
    return name[:TIER_NAME_MAX].strip("-")


def seat(w, ticket):
    return next((s for s in w.board()["sessions"] if s["ticket"] == ticket), None)


def screen(board, sid):
    tmux = board.tmux()
    out = subprocess.run([tmux, "-S", board.paths.tmux_sock, "capture-pane", "-p", "-t",
                          sid.replace("-", "")[:16]], capture_output=True, text=True)
    return out.stdout if out.returncode == 0 else ""


def transcript(board, rec):
    path = rec.get("transcript_path")
    if not path and rec.get("agy_conversation_id"):
        path = os.path.join(person_agy_home(), "brain", rec["agy_conversation_id"],
                            ".system_generated", "logs", "transcript_full.jsonl")
    return read_rows(path) if path else []


def hands_of(board, name):
    """A ticket's (open, closed) hands as its file holds them: phase 1's
    `open_hands` and `closed_hands`, or an older build's single `[raised]`
    as one open hand with no id."""
    return file_hands(board.ticket_file(name))


def file_hands(f):
    open_hands = f.get("open_hands") or []
    raised = f.get("raised")
    if not open_hands and isinstance(raised, dict) and raised.get("reason"):
        open_hands = [{"id": "", "by": raised.get("by", ""), "reason": raised["reason"]}]
    return open_hands, f.get("closed_hands") or []


def key(hand):
    """A hand's identity: its id, or an older build's words."""
    return hand.get("id") or hand.get("reason", "")


def describe(state):
    word = state.get("state", "?")
    reason = state.get("reason") or state.get("stop_reason")
    return f"{word} ({reason})" if reason else word


class Watch:
    """The first-hand wait: one line per change, a LiveError on a stop."""

    def __init__(self, board, model, label, say):
        self.board, self.model, self.label, self.say = board, model, label, say
        self.last = {}
        self.t0 = time.time()

    def line(self, name, text):
        if self.last.get(name) != text:
            self.last[name] = text
            self.say(f"  {time.time() - self.t0:5.0f}s  {name}: {text}")

    def poll(self, w, name):
        """None while waiting; the verified first hand once there."""
        tid = self.board.ids[name]
        rec = seat(w, tid)
        if rec is None:
            if time.time() - self.t0 > SEAT_SECONDS:
                raise LiveError(f"{name}'s agy seat never appeared")
            self.line(name, "starting agy")
            return None
        state = rec.get("state") or {}
        argv = rec.get("argv") or []
        launched = argv[argv.index("--model") + 1] if "--model" in argv else None
        if launched != self.model:
            raise LiveError(f"{name}'s agy was launched on {launched or 'agy default'}, "
                            f"not {self.model}")
        if state.get("state") == "requires_action" and state.get("reason") == "auth":
            raise LiveError("agy asks to sign in: run `agy` once in a terminal, sign in, "
                            "and launch this board again")
        if state.get("state") in ("exited", "failed", "stopped"):
            tail = screen(self.board, rec["id"]).strip().splitlines()[-6:]
            raise LiveError(f"{name}'s agy seat {describe(state)}: " + " | ".join(tail))
        rows = transcript(self.board, rec)
        seen = models_used(rows)
        if seen and not model_is(seen, self.model, self.label):
            raise LiveError(f"{name}'s transcript names {', '.join(seen)}, not {self.model}")
        open_hands, _ = hands_of(self.board, name)
        real = genuine(open_hands, rows)
        model_word = seen[0] if seen else "model not yet in its transcript"
        self.line(name, f"{describe(state)}, {model_word}, "
                        f"{len(open_hands)} open hand{'s' * (len(open_hands) != 1)}")
        if real and seen:
            return {"session": rec["id"], "model": seen, "launched": launched,
                    "hand": real[0], "state": state}
        return None

    def wait(self, w, names, minutes):
        deadline = time.time() + minutes * 60
        got = {}
        while time.time() < deadline:
            for name in names:
                if name not in got:
                    found = self.poll(w, name)
                    if found:
                        got[name] = found
                        self.say(f"         {name}: hand from its own raise_hand call: "
                                 f"{found['hand']['reason']}")
            self.board.remember()
            if len(got) == len(names):
                return got
            time.sleep(1)
        missing = [n for n in names if n not in got]
        raise LiveError(f"no hand of its own from {', '.join(missing)} in {minutes} min "
                        f"(last: {'; '.join(self.last.get(n, '?') for n in missing)})")


def keys(board, rec, *argv):
    out = subprocess.run([board.tmux(), "-S", board.paths.tmux_sock, "send-keys", "-t",
                          rec["id"].replace("-", "")[:16], *argv], capture_output=True, text=True)
    if out.returncode != 0:
        raise LiveError(f"typing into agy's pane: {out.stderr.strip()}")


RULE_MIN = 8  # the shortest run of `─` read as a rule (composer.rs)
EMPTY, HOLDING, ABSENT = "empty", "holding", "absent"


def cursor(board, rec):
    """The pane's cursor, `(x, y)` in screen cells, or None."""
    out = subprocess.run([board.tmux(), "-S", board.paths.tmux_sock, "display-message", "-p",
                          "-t", rec["id"].replace("-", "")[:16], "#{cursor_x} #{cursor_y}"],
                         capture_output=True, text=True)
    parts = out.stdout.split()
    return (int(parts[0]), int(parts[1])) if len(parts) == 2 and all(
        p.isdigit() for p in parts) else None


def pane(board, rec):
    return screen(board, rec["id"]), cursor(board, rec)


def read_box(text, at=None):
    """agy's composer as the daemon reads it (`composer::AGY`, T-1233):
    the `>` row between two `─` rules of the same length, the rows it wraps
    onto indented two. `(EMPTY, "")` when it holds nothing, or when the
    cursor is parked at its start in front of words agy drew there (its
    mode notice, `Auto mode: …`, measured on 1.5.16); `(HOLDING, words)`;
    `(ABSENT, "")` with no box (a dialog, the `/mcp` list)."""
    lines = text.split("\n")

    def rule(line):
        t = line.strip()
        return len(t) if len(t) >= RULE_MIN and set(t) == {"─"} else 0

    for bottom in range(len(lines) - 1, -1, -1):
        width = rule(lines[bottom])
        if not width:
            continue
        top = next((i for i in range(bottom - 1, -1, -1) if rule(lines[i])), None)
        if top is None or rule(lines[top]) != width or top + 1 >= bottom:
            continue
        row = lines[top + 1]
        if not row.startswith(">"):
            continue
        wrapped = lines[top + 2:bottom]
        if any(w.strip() and not w.startswith("  ") for w in wrapped):
            continue
        rest = row[1:].strip()
        more = " ".join(w.strip() for w in wrapped if w.strip())
        if not rest and not more:
            return EMPTY, ""
        if not more and at == (2, top + 1):
            return EMPTY, ""
        return HOLDING, " ".join(x for x in (rest, more) if x)
    return ABSENT, ""


def squeeze(words):
    return "".join(words.split())


def until(what, test, seconds, seen=None):
    """`test()` once it is truthy; else a LiveError after `seconds`, with
    what `seen()` says the pane last showed, so a failed start can be read."""
    deadline = time.time() + seconds
    while time.time() < deadline:
        value = test()
        if value:
            return value
        time.sleep(0.3)
    detail = ""
    if seen:
        try:
            detail = "; the pane showed: " + seen()
        except (OSError, LiveError):
            pass
    raise LiveError(f"{what} not seen in {seconds} s{detail}")


def showed(board, rec):
    """The pane's last rows and its cursor, one line, for a failed start."""
    text, at = pane(board, rec)
    rows = [r.rstrip() for r in text.split("\n") if r.strip()][-6:]
    return " | ".join(rows) + f" (cursor {at}, box {read_box(text, at)[0]})"


def start(board, w, name, say):
    """One live seat, started as the person starts one, with the board's
    tools in its first turn.

    agy connects a workspace's MCP servers in the background, so a first
    prompt sent as its box draws has no board tool and no raise_hand
    (T-1380; the product's warm-up is shelved, T-1381, because a person
    may be typing in that box). Nobody is at this board yet: the seat
    starts with its title typed and not sent (`c`), the launcher clears
    the box, opens `/mcp` (agy connects its servers; no model call) and
    closes it, then sends the ticket's title and description through the
    board's prompt road, the words a Shift+Enter start sends."""
    t = next(t for t in board.sc["ticket"] if t["name"] == name)
    tid, title = board.ids[name], t["title"].strip()
    w.spawn(tid, "agy", submit_prompt=False)
    rec = until(f"{name}'s agy seat", lambda: seat(w, tid), SEAT_SECONDS)
    # The model it was launched on, off its command line: no model call.
    argv = rec.get("argv") or []
    launched = argv[argv.index("--model") + 1] if "--model" in argv[:-1] else None
    if launched != board.live["model"]:
        raise LiveError(f"{name}'s agy was launched on {launched or 'agy default'}, "
                        f"not {board.live['model']}")

    def drawn():
        r = seat(w, tid) or {}
        state = r.get("state") or {}
        if state.get("state") == "requires_action" and state.get("reason") == "auth":
            raise LiveError("agy asks to sign in: run `agy` once in a terminal, sign in, "
                            "and launch this board again")
        if state.get("state") == "requires_action":
            raise LiveError(f"{name}'s agy stopped at {describe(state)} before its first "
                            f"prompt: {r.get('detail') or ''}")
        state, words = read_box(*pane(board, rec))
        return state == HOLDING and squeeze(words) == squeeze(title)
    seen = lambda: showed(board, rec)  # noqa: E731
    until(f"{name}'s title in agy's box", drawn, SEAT_SECONDS, seen)
    # agy's own clear (the daemon's, T-570): Ctrl+U empties the box.
    keys(board, rec, "C-u")
    until(f"{name}'s box cleared", lambda: read_box(*pane(board, rec))[0] == EMPTY, 10, seen)
    keys(board, rec, "-l", "/mcp")
    until(f"{name}'s /mcp in its box",
          lambda: read_box(*pane(board, rec)) == (HOLDING, "/mcp"), 10, seen)
    keys(board, rec, "Enter")

    def listed():
        rows = [line for line in screen(board, rec["id"]).splitlines()
                if " mesimon " in line + " " and "Tools:" in line]
        return rows[0].strip() if rows else None
    row = until(f"mesimon in {name}'s agy server list", listed, 30, seen)
    keys(board, rec, "Escape")
    until(f"{name}'s box after /mcp", lambda: read_box(*pane(board, rec))[0] == EMPTY, 10, seen)
    say(f"  {name}: agy on --model {launched} lists the board's tools before its first prompt "
        f"({row[:40]})")
    if getattr(board, "send_briefs", True):
        brief = title + ("\n\n" + t["description"].strip() if t.get("description") else "")
        w.prompt(tid, brief)
    return rec["id"]


def wait_idle(w, board, names, seconds, say):
    deadline = time.time() + seconds
    while time.time() < deadline:
        states = {n: (seat(w, board.ids[n]) or {}).get("state", {}) for n in names}
        if all(s.get("state") == "idle" for s in states.values()):
            return True
        busy = {n: describe(s) for n, s in states.items() if s.get("state") != "idle"}
        if any(s.get("state") == "requires_action" for s in states.values()):
            say(f"  waiting on the person's step: {busy}")
            return False
        time.sleep(2)
    return False


FOLLOWUP_TURN_SECONDS = 600


def user_inputs(rows):
    return sum(1 for row in rows if row.get("type") == "USER_INPUT")


class Followups(threading.Thread):
    """A live ticket's next prompts (`followups`), the task's later steps,
    each sent through the board's prompt road (queued: the board waits for
    an idle seat and keeps any draft) once the turn the last one started
    has ended, while no client is in the seat's pane. The person's own
    words to the seat end it: from then on the conversation is theirs. It
    answers and closes no hand; each wait is bounded."""

    def __init__(self, board, name, texts, say):
        super().__init__(daemon=True)
        self.board, self.name, self.texts, self.say = board, name, list(texts), say
        self.stop = threading.Event()
        self.sent = 1  # the brief
        self.poll = 2  # seconds between reads of the seat

    def state(self):
        with self.board.wire(connect_for=2) as w:
            rec = seat(w, self.board.ids[self.name])
        rows = transcript(self.board, rec) if rec else []
        return rec, user_inputs(rows)

    def in_pane(self, rec):
        out = subprocess.run([self.board.tmux(), "-S", self.board.paths.tmux_sock,
                              "list-clients", "-F", "#{session_name}"],
                             capture_output=True, text=True)
        return rec["id"].replace("-", "")[:16] in out.stdout.split()

    def ready(self):
        """True to send now, None to keep waiting, False to stop."""
        rec, inputs = self.state()
        if rec is None or inputs > self.sent:
            return False  # gone, or the person spoke to it
        idle = (rec.get("state") or {}).get("state") == "idle"
        return True if idle and inputs >= self.sent and not self.in_pane(rec) else None

    def run(self):
        for text in self.texts:
            deadline = time.time() + FOLLOWUP_TURN_SECONDS
            go = None
            while go is None and time.time() < deadline and not self.stop.wait(self.poll):
                try:
                    go = self.ready()
                except (OSError, WireError):
                    go = None
            if not go or self.stop.is_set():
                return
            try:
                with self.board.wire(connect_for=2) as w:
                    w.prompt(self.board.ids[self.name], text, queued=True)
            except (OSError, WireError):
                return
            self.sent += 1


def report(board, names, say):
    """After an interactive board (T-1479): what each live ticket's agent
    really did, read once the person is done, never awaited: the model on
    its launch line and in its transcript, and how many of the ticket's
    hands its own raise_hand calls made (the board's receipt and its words)."""
    try:
        with board.wire(connect_for=0.5) as w:
            sessions = w.board()["sessions"]
    except (OSError, WireError):
        return
    for name in names:
        rec = next((s for s in sessions if s["ticket"] == board.ids[name]), None)
        if rec is None:
            say(f"  {name}: no seat")
            continue
        argv = rec.get("argv") or []
        launched = argv[argv.index("--model") + 1] if "--model" in argv[:-1] else "agy default"
        rows = transcript(board, rec)
        try:
            open_hands, closed = hands_of(board, name)
        except OSError:
            open_hands, closed = [], []
        hands = open_hands + closed
        own = genuine(hands, rows)
        seen = ", ".join(models_used(rows)) or "no model call in its transcript yet"
        say(f"  {name}: launched --model {launched}; transcript: {seen}; "
            f"{len(own)} of {len(hands)} hand(s) from its own raise_hand calls")


def summary(board, names, say):
    """What each live ticket's hands are now, and who closed the closed ones."""
    for name in names:
        try:
            open_hands, closed = hands_of(board, name)
        except OSError:
            continue
        active = sum(h.get("status", "open") == "open" for h in open_hands)
        say(f"  {name}: {active} open, {len(closed)} closed")
        for h in open_hands:
            say(f"     {h.get('status', 'open')}    {h.get('reason')}")
        for h in closed:
            who = "the person" if not h.get("closed_by", "").startswith("agent:") \
                else "its agent"
            say(f"     closed  {h.get('reason')}  (by {who})")


def check(board, w, names, say):
    """The paid live check: real hands, then the person's words to the first
    agent, then one lowered by id. (passed, failed)."""
    passed = failed = 0

    def judge(ok, what):
        nonlocal passed, failed
        say(f"  {'pass' if ok else 'FAIL'}  {what}")
        passed, failed = passed + ok, failed + (not ok)

    first, other = names[0], names[1:]
    wait_idle(w, board, names, 600, say)
    before = {n: [key(h) for h in hands_of(board, n)[0]] for n in names}
    for n in names:
        judge(bool(before[n]), f"{n} has {len(before[n])} open hand(s) of its own")
    w.prompt(board.ids[first], "Quick aside while you wait on me: which file did you "
                               "change so far? One line.")
    deadline = time.time() + 120
    while time.time() < deadline:
        if (seat(w, board.ids[first]) or {}).get("state", {}).get("state") == "running":
            break
        time.sleep(1)
    wait_idle(w, board, [first], 600, say)
    open_now, closed = hands_of(board, first)
    still = [key(h) for h in open_now]
    by_agent = {key(h) for h in closed if h.get("closed_by", "").startswith("agent:")}
    lost = [i for i in before[first] if i not in still and i not in by_agent]
    judge(not lost, f"the person's words closed none of {first}'s hands "
                    f"({len(still)} open, {len(by_agent)} withdrawn by its agent)")
    if not still:
        # Nothing left for the person to lower: the check did not exercise
        # the person's lower, so it cannot pass.
        judge(False, f"incomplete: {first} had no open hand left for the person to lower "
                     f"(its agent withdrew {len(by_agent)})")
    else:
        target = still[0]
        try:
            w.request({"cmd": "lower_hand_by_id", "ticket": board.ids[first], "hand": target})
        except (WireError, OSError) as e:
            judge(False, f"this build lowers no hand by id: {e}")
        else:
            open_after, closed_after = hands_of(board, first)
            judge(target not in [key(h) for h in open_after]
                  and [key(h) for h in open_after] == still[1:],
                  f"lowering one of {first}'s hands closed that one alone")
            row = next((h for h in closed_after if key(h) == target), {})
            judge(row.get("closed_by") and not row["closed_by"].startswith("agent:"),
                  f"the lowered hand reads closed by the person ({row.get('closed_by')})")
    for n in other:
        now = [key(h) for h in hands_of(board, n)[0]]
        judge(all(i in now for i in before[n]), f"{n}'s hand(s) untouched by {first}'s")
    return passed, failed


def process_table():
    """`{pid: (ppid, pgid, command)}` for every process `ps` lists."""
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,pgid=,command="], capture_output=True,
                         text=True)
    rows = {}
    for line in out.stdout.splitlines():
        parts = line.split(None, 3)
        if len(parts) >= 3 and all(p.isdigit() for p in parts[:3]):
            rows[int(parts[0])] = (int(parts[1]), int(parts[2]),
                                   parts[3] if len(parts) == 4 else "")
    return rows


def process_states():
    """`{pid: stat}` for every process `ps` lists (`Z…` is a zombie)."""
    out = subprocess.run(["ps", "-axo", "pid=,stat="], capture_output=True, text=True)
    rows = {}
    for line in out.stdout.splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[0].isdigit():
            rows[int(parts[0])] = parts[1]
    return rows


def owned(rows, roots, groups=(), me=None):
    """The processes the board owns in `rows` (`process_table`'s shape):
    every descendant of `roots` (its daemon and its tmux server), and every
    process in a process group one of them leads or ever held (`groups`,
    remembered while the board ran), which keeps an agy helper that outlived
    its pane. Never `me`, what started it, or its process group. Returns
    `(pids, groups)`."""
    me = os.getpid() if me is None else me
    mine, pid = set(), me
    while pid and pid not in mine:
        mine.add(pid)
        pid = rows.get(pid, (0, 0, ""))[0]
    my_group = rows.get(me, (0, 0, ""))[1]
    children = {}
    for p, (pp, _, _) in rows.items():
        children.setdefault(pp, []).append(p)
    seen, todo = set(), [r for r in roots if r in rows]
    while todo:
        p = todo.pop()
        if p in seen or p in mine:
            continue
        seen.add(p)
        todo.extend(children.get(p, []))
    held = set(groups) | {rows[p][1] for p in seen}
    held -= {0, 1, my_group}
    pids = seen | {p for p, (_, g, _) in rows.items() if g in held}
    return {p for p in pids if p not in mine}, held
