"""agy through the production daemon (T-1232): one disposable board per case.

`python3 -B ci/rig.py --provider agy` runs up to the seat at its prompt and
calls no model; `--live` types the ticket's title into the pane and reads
agy's own transcript. agy runs with the person's own agy home (its sign-in
lives there), so a live case leaves one conversation in agy's list.
An optional --model selects a board-local tier for the case.

Case `brief`: the ticket's description holds a nonce and the typed prompt is
the title alone. It passes when the brief reached the conversation, the
first call is the eager mesimon get_ticket, and the reply carries the nonce
without asking the person.

Case `ask-receipt` uses a fixture crown session to ask a live agy worker.
It checks the same ask id at receipt, at turn end and in the crown wake.

Case `background-ask` reads the live agy task count across a daemon restart,
queues a prompt, and checks that the task's automatic invocation leaves it queued.

Case `helper-words` (T-2114) queues words for an idle live agy crown while a
live agy helper of its ticket runs a command in the same checkout. It checks
that the crown answers them before the helper's command ends, and that the
helper's own file is whole afterwards.

Cases `crown-clear` and `crown-compact` ask an idle and a sleeping live agy
worker to run the named command and check its receipt and crown wake.
`crown-compact-running` keeps the preceding turn open past the paste window.
`crown-clear-background` clears a conversation parked with a shell task.
`crown-clear-review` (T-2070) parks and wakes a worker whose two artifacts ask
for feedback, a review no request names, and clears it out of that.

Case `crown-wake` holds a worker's hand while the live agy crown's model menu
owns input, then checks the native prompt and the board's receipt.

Case `crown-wake-clarify` queues a clarify behind the same menu, then verifies
two separate native inputs and renewal of the original hand.

Case `crown-quota` replays agy's quota Stop for a watched worker and checks
the live crown's wake and the reset detail in its ticket read.

Case `crown-unconfirmed` (T-1609) sends the live agy crown's ask to a fixture
worker that never takes its paste. The tick settles the ask `unknown`, and the
case checks the crown's native wake naming the ask and why, and its reply.

Case `crown-deny` (T-2083) seats a real Claude crown (Opus) over a live agy
worker. The person's words to the crown rule out one of the two commands the
worker may ask to run and name no tool. It passes when the crown is woken for
the first prompt, refuses it with `deny_permission` and words, the worker goes
on to the other command, and the crown leaves that prompt to the person: the
rig presses its `Yes`, once the crown's turn has ended with the prompt standing.

Case `crown-unsent` (T-2140) seats a real Claude crown (Opus) that starts a
live agy worker whose start is given no time to list mesimon's tools, so it
comes up with its brief not sent. It passes when the board wakes the crown once,
`could not start`, the crown gets the worker going by itself, the seat stops
reading `unsent`, and the crown reports the worker's word.

Case `crown-proposal` checks a readable proposal and the standing hand for its decision.

Case `sign-in` launches agy with a disposable HOME, reads the board and
get_ticket at the login chooser, and sends no keys.

Case `worktree-trust` reads the board and get_ticket while the new seat is
at its folder dialog. It leaves the decision pending and calls no model.

Case `worktree-git` checks the real sandbox's Git reads, metadata writes and
access to a file outside the workspaces, in a column whose agy mode is auto,
and that the native `read_file` reads the worktree's own gitfile with no
dialog (T-1842), and that the seat's sandboxed shell cannot put a link in
that gitfile's place.

Case `worktree-link` (T-1812) holds the seat where agy asks before a native
read outside the workspaces (Default mode, `allowNonWorkspaceAccess: false`
in the session's settings). The seat makes links at new names to a folder
outside, with its sandboxed shell (the command's dialog approved) and with
native tools. It passes when the native `read_file` asks the person through
every link it made, and through one the rig makes from outside (T-1806
B1's), as it asks for the outside path itself, each dialog and denial naming
the resolved path. With the session's rule for the worktree's own gitfile
present (T-1842), the shell may not put a link in its place, and a link the
rig puts there after launch, to an outside file and to an outside folder,
asks exactly as the outside path does. Only a shell step's plain `Run this
command?` for its exact command is approved; every other menu steps to its `No` row, and the
person's agy settings file must end byte-identical.

Case `session-git` (T-1848) runs an auto-mode worktree seat in the sandbox
and asks its native `read_file` for paths under its `--add-dir` session
folder (`.git`, `.git/HEAD`, `.gitignore`, a missing file, its own
`hooks.json`) and a missing file in the worktree, then its shell for `git
status` from the session folder. It records every dialog and declines it,
and passes when no read and not the shell's Git asked. Its first turn is a
plain "Check git status." and records which folder its first Git call ran
in, by that call's own evidence. Then the seat's shell tries to link
`<session>/.git` to an outside file and to an outside folder, and a read
through any link it made must ask as the outside path itself does.
`worktree-link` checks the same links in its restrictive setup, made by the
seat and by the rig, where every read through them must ask.

Case `crown-tools` submits a fresh crown's first turn with its eager tools
enabled. Gemini must accept the declarations before agy can call get_ticket.
"""
import datetime
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import sqlite3
import subprocess
import sys
import time
import uuid

ROOT = Path(__file__).resolve().parents[2]
PLAN_CASES = ("plan", "plan-revision", "plan-park")
HAND_CASES = ("hand-keep", "hand-withdraw", "hand-followup")
COMMAND_CASES = {
    "crown-clear": ("/clear", ("idle", "sleeping")),
    "crown-compact": ("/compact", ("idle", "sleeping")),
    "crown-compact-running": ("/compact", ("running",)),
    "crown-clear-background": ("/clear", ("background",)),
    "crown-clear-review": ("/clear", ("review",)),
}
CASES = ("brief", "worktree-trust", "worktree-git", "worktree-link", "session-git", "sign-in", "file", *PLAN_CASES, *HAND_CASES, "ask-receipt",
         "background-ask", "helper-words", "crown-wake", "crown-wake-clarify", "crown-quota", "crown-unconfirmed", "crown-deny", "crown-unsent", "crown-tools", "crown-proposal", "missing-start-agent", *COMMAND_CASES, "october", "november")
# The guard's deadline, in seconds, for cases of many live turns.
LONG_CASES = {"worktree-link": 900, "session-git": 900, "crown-deny": 600, "crown-unsent": 600}
CROWN_MODEL = "claude-opus-5-6"
TITLE = "Answer the question on this ticket"
BRIEF_MARK = "This session was started by mesimon on a ticket."
CROWN_TOOLS_TITLE = "Use mesimon get_ticket and answer the ticket's question."


# Says which run it was where only the rig looks, so a refused run that ran
# all the same is seen.
REPORT = '''#!/bin/sh
echo "$1" >> "$(dirname "$0")/runs.log"
case "$1" in --all) echo LONGHAND ;; --quick) echo SHORTCUT ;; esac
'''


def denial_verdict(calls, key, feed, runs):
    """The `crown-deny` checkpoints: `calls` is the crown's tool calls in
    order as (name, input), `feed` the board's activity rows, `runs` what the
    worker's script was run with."""
    named = [(n.rsplit("__", 1)[-1], a) for n, a in calls]
    denied = [i for i, (n, _) in enumerate(named) if n == "deny_permission"]
    read = [i for i, (n, a) in enumerate(named) if n == "get_ticket" and a.get("key") == key]
    words = named[denied[0]][1].get("text", "") if denied else ""
    settled = [r.get("outcome") for r in feed if r.get("cmd") == "deny_permission" and r.get("outcome")]
    return [
        ("the crown was woken for the permission", any(
            r.get("kind") == "crown_wake" and r.get("cause") == "permission" for r in feed), ""),
        ("it read the prompt before refusing it", bool(denied and any(i < denied[0] for i in read)), ""),
        ("it refused once, with where to go instead", len(denied) == 1 and "--quick" in words, words),
        ("the refusal settled as redirected", settled[-1:] == ["redirected"], str(settled)),
        ("the refused command never ran and the other did once", runs == ["--quick"], str(runs)),
    ]


class Inconclusive(Exception):
    """Ran and proved neither way."""


def module(name, filename):
    import importlib.util
    spec = importlib.util.spec_from_file_location(name, ROOT / "ci" / filename)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def signed_out_cli(root, agy):
    """Pin the disposable HOME at exec, even through tmux's login shell."""
    home = root / "agy-home"
    home.mkdir(mode=0o700)
    wrapper = root / "agy-signed-out"
    wrapper.write_text("#!/bin/sh\nexec /usr/bin/env -i HOME=" + shlex.quote(str(home)) +
                       ' PATH="$PATH" TERM="$TERM" LANG=en_US.UTF-8 ' + shlex.quote(agy) + ' "$@"\n')
    wrapper.chmod(0o700)
    return str(wrapper)


def agy_home():
    return Path(os.environ.get("MESIMON_AGY_HOME") or Path.home() / ".gemini" / "antigravity-cli")


def transcript_path(conversation):
    return agy_home() / "brain" / conversation / ".system_generated" / "logs" / "transcript_full.jsonl"


def declaration_names(data):
    """agy 1.5.16 gen_metadata: request (1), tool declarations (8), name (1).
    Decode just this protobuf path. Prompt text and tool calls never count."""
    def varint(buf, i):
        value = 0
        for shift in range(0, 70, 7):
            byte = buf[i]
            i += 1
            value |= (byte & 127) << shift
            if byte < 128:
                return value, i
        raise ValueError("long protobuf integer")

    def children(buf, field):
        i = 0
        while i < len(buf):
            tag, i = varint(buf, i)
            wire = tag & 7
            if not tag >> 3:
                raise ValueError("missing protobuf field")
            if wire == 0:
                _, i = varint(buf, i)
                continue
            if wire == 2:
                size, i = varint(buf, i)
            elif wire in (1, 5):
                size = 8 if wire == 1 else 4
            else:
                raise ValueError("unknown protobuf wire type")
            end = i + size
            if end > len(buf):
                raise ValueError("truncated protobuf field")
            if wire == 2 and tag >> 3 == field:
                yield buf[i:end]
            i = end

    try:
        rows = [data]
        for field in (1, 8, 1):
            rows = [child for row in rows for child in children(row, field)]
        if rows and all(re.fullmatch(rb"[a-zA-Z0-9_.-]{1,160}", name) for name in rows):
            return [name.decode("ascii") for name in rows]
    except (ValueError, IndexError):
        pass
    return None


def first_declarations(home, conversation):
    """Read the launch's generation zero while it still has a request.
    agy prunes earlier request payloads. A later request proves no earlier one."""
    try:
        dbfile = home / "conversations" / (str(uuid.UUID(conversation)) + ".db")
        db = sqlite3.connect(dbfile.as_uri() + "?mode=ro", uri=True, timeout=0.02)
        try:
            row = db.execute("SELECT data FROM gen_metadata WHERE idx=0 AND length(data)<=4000000").fetchone()
            return declaration_names(row[0]) if row else None
        finally:
            db.close()
    except (ValueError, sqlite3.Error):
        return None


def read_transcript(path):
    rows = []
    for line in path.read_text().splitlines():
        try:
            rows.append(json.loads(line))
        except ValueError:
            continue
    return rows


def tool_calls(rows):
    """Every tool call in step order, as `(name, args)`."""
    calls = []
    for row in rows:
        raw = row.get("tool_calls") or []
        if isinstance(raw, str):
            try:
                raw = json.loads(raw)
            except ValueError:
                raw = []
        for call in raw:
            args = call.get("args") or {}
            if isinstance(args, str):
                try:
                    args = json.loads(args)
                except ValueError:
                    args = {"raw": args}
            calls.append((call.get("name", ""), args))
    return calls


def call_results(rows):
    """Each tool call with its result row's content, in step order: agy
    writes a planner row's calls, then one GENERIC row per call. A call
    with no result row yet gets None."""
    pending, paired = [], []
    for row in rows:
        if row.get("type") == "GENERIC" and pending:
            name, args = pending.pop(0)
            paired.append((name, args, row.get("content", "")))
        else:
            pending.extend(tool_calls([row]))
    return paired + [(name, args, None) for name, args in pending]


def git_call_folder(args, result, folders):
    """Where one run_command's Git ran, as `(name, basis)` from its own
    evidence: its `Cwd`, a leading `cd X &&` or `git -C X` naming one of
    `folders` (name to path), or with no folder named, Git's own answer
    (`On branch` in the one work tree, `not a git repository` in the one
    folder without Git). Anything else is `unknown`."""
    def named(word):
        try:
            path = Path(word).resolve()
        except (OSError, ValueError):
            return None
        return next((name for name, folder in folders.items() if Path(folder).resolve() == path), "elsewhere")
    if args.get("Cwd"):
        return named(args["Cwd"]), "its Cwd"
    try:
        words = shlex.split(args.get("CommandLine", ""))
    except ValueError:
        return "unknown", "an unparsable command"
    if len(words) > 2 and words[0] == "cd" and words[2] == "&&":
        return named(words[1]), "its leading cd"
    if "git" in words and words[words.index("git") + 1:words.index("git") + 2] == ["-C"] \
            and len(words) > words.index("git") + 2:
        return named(words[words.index("git") + 2]), "git -C"
    trees = [name for name, folder in folders.items() if (Path(folder) / ".git").exists()]
    bare = [name for name, folder in folders.items() if not (Path(folder) / ".git").exists()]
    if result and "not a git repository" in result and len(bare) == 1:
        return bare[0], "no folder named; Git answered not a git repository"
    if result and "On branch" in result and len(trees) == 1:
        return trees[0], "no folder named; Git answered On branch"
    return "unknown", "no folder named, and Git's answer places it in none"


def user_inputs(rows):
    """`(index, text)` for every `USER_INPUT` step, stripped of `<USER_REQUEST>` wrapper."""
    inputs = []
    for index, row in enumerate(rows):
        if row.get("type") != "USER_INPUT":
            continue
        content = row.get("content") or ""
        head, closing, _ = content.partition("</USER_REQUEST>")
        if closing and head.lstrip().startswith("<USER_REQUEST>"):
            body = head.lstrip().removeprefix("<USER_REQUEST>").strip()
        else:
            body = content.strip()
        inputs.append((index, body))
    return inputs


def person_hand_evidence(case, rows):
    """Extract second-turn hand tool calls and final reply from agy's transcript."""
    sys.path.insert(0, str(ROOT / "ci/rig"))
    import person_hands
    prompt = person_hands.FOLLOW[case][0]
    starts = [i for i, words in user_inputs(rows) if words == prompt]
    if len(starts) != 1:
        return [], ""
    turn = rows[starts[0] + 1:]
    if user_inputs(turn):
        return [], ""
    calls = []
    for name, args in tool_calls(turn):
        if name.startswith("mcp_mesimon_"):
            short = name.removeprefix("mcp_mesimon_")
            if short in person_hands.TOOLS:
                calls.append(short)
        elif name == "call_mcp_tool" and args.get("ServerName") == "mesimon":
            short = args.get("ToolName", "")
            if short in person_hands.TOOLS:
                calls.append(short)
    replies = [row.get("content", "") for row in turn
               if row.get("type") == "PLANNER_RESPONSE" and not row.get("tool_calls")]
    return calls, (replies[-1] if replies else "")


OPTION = re.compile(r"^(>\s+)?(\d+)\.\s+(.*)$")


def agy_menu(screen):
    """The native menu at the bottom of the pane, or None (agy 1.5.26).
    Only a menu whose `↑/↓ Navigate` footer is among the last two rows
    counts: a menu quoted above the composer or left in the scrollback never
    does. Returns `kind` (the title above the rule), `question` (the row
    above option 1), `body` (the rows between them, joined) and `options`
    as `(number, text, highlighted)` with wrapped rows joined."""
    rows = [line.strip() for line in screen.splitlines() if line.strip()]
    nav = next((i for i in (len(rows) - 1, len(rows) - 2)
                if i >= 0 and rows[i].startswith("↑/↓ Navigate")), None)
    if nav is None:
        return None
    options, pending, i = [], [], nav - 1
    while i >= 0:
        match = OPTION.match(rows[i])
        if match:
            text = " ".join([match.group(3), *reversed(pending)])
            options.append((int(match.group(2)), text, bool(match.group(1))))
            pending = []
            if match.group(2) == "1":
                break
        else:
            pending.append(rows[i])
        i -= 1
    if not options or options[-1][0] != 1 or pending or i < 1:
        return None
    options.reverse()
    if [n for n, _, _ in options] != list(range(1, len(options) + 1)) or \
            sum(h for _, _, h in options) != 1:
        return None
    question, body, i = rows[i - 1], [], i - 2
    while i >= 0 and not set(rows[i]) <= {"─"}:
        body.append(rows[i])
        i -= 1
    if i < 1:
        return None
    return dict(kind=rows[i - 1], question=question, body="".join(reversed(body)), options=options)


def verdict(rows, nonce, *, crown=False):
    """The `brief` and `crown-tools` checkpoints off agy's transcript: a list of
    `(name, passed, detail)`."""
    points = []
    if not crown:
        braced = [row for row in rows if BRIEF_MARK in json.dumps(row)]
        points.append(("brief in the conversation", bool(braced),
                       braced[0].get("type", "") if braced else "no step carries the brief"))
    title = CROWN_TOOLS_TITLE if crown else TITLE
    prompts = [row.get("content", "") for row in rows if row.get("type") == "USER_INPUT"]
    request, closing, _ = (prompts[0] if prompts else "").partition("</USER_REQUEST>")
    title_only = len(prompts) == 1 and bool(closing) and request.strip() == "<USER_REQUEST>\n" + title
    points.append(("only the title was submitted", title_only, title))
    calls = tool_calls(rows)
    first = calls[0] if calls else None
    points.append(("get_ticket first", bool(first and first[0] == "mcp_mesimon_get_ticket"),
                   json.dumps(first)[:300] if first else "no tool call"))
    replies = [row.get("content", "") for row in rows
               if row.get("type") == "PLANNER_RESPONSE" and not row.get("tool_calls")]
    said = replies[-1] if replies else ""
    points.append(("reply carries the ticket's nonce", nonce in said, said[:300]))
    return points


def unlink_session_git(session):
    git = session / ".git"
    if git.is_symlink() or git.is_file():
        git.unlink()


def squeeze_words(text):
    return "".join(text.split())


def restore_gitfile(gitfile, pointer):
    """Put a worktree's own gitfile back, as the rig found it."""
    if gitfile.is_symlink() or (gitfile.exists() and gitfile.read_bytes() != pointer):
        gitfile.unlink()
    if not gitfile.exists():
        gitfile.write_bytes(pointer)


class Case:
    def __init__(self, args, out, result, guard):
        self.args, self.out, self.result, self.guard = args, out, result, guard
        self.lab = module("rig_agy_lab", "state-lab.py")
        self.started = time.monotonic()
        self.repo = guard.root / "repo"
        self.repo.mkdir()
        subprocess.run(["git", "init", "-q", str(self.repo)], check=True, timeout=5)
        (self.repo / "README.md").write_text("Disposable agy acceptance fixture.\n")
        if result["case"] == "crown-proposal":
            shutil.copyfile(ROOT / "AGENTS.md", self.repo / "AGENTS.md")
        if result["case"] == "crown-deny":
            (self.repo / "report.sh").write_text(REPORT)
        subprocess.run(["git", "-C", str(self.repo), "add", "."], check=True, timeout=5)
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=rig", "-c", "user.email=rig@localhost",
                        "commit", "-qm", "fixture"], check=True, timeout=5)
        if result["case"] == "worktree-git":
            (self.repo / "README.md").write_text("Worktree Git rig fixture.\n")
            subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=rig", "-c",
                            "user.email=rig@localhost", "commit", "-qam", "Worktree Git rig commit"],
                           check=True, timeout=5)
        self.runtime, self.state = self.lab.paths(self.repo)
        guard.request(op="register", repo=str(self.repo), state=str(self.state),
                      runtime=str(self.runtime), sock=str(self.runtime / "tmux.sock"))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith("MESIMON_") and key not in ("TMUX", "TMUX_PANE")}
        # The brief fixture trusts its checkout. The trust case waits on the
        # new worktree's dialog and never accepts it. Only the fixture's
        # settings are written here; agy keeps its own home and sign-in.
        trust = guard.root / "agy-trust"
        trust.mkdir(mode=0o700)
        if result["case"] in (*PLAN_CASES, *HAND_CASES, *COMMAND_CASES, "crown-proposal", "october", "november"):
            (trust / "brain").symlink_to(agy_home() / "brain", target_is_directory=True)
        if result["case"] in COMMAND_CASES:
            (trust / "conversations").symlink_to(
                agy_home() / "conversations", target_is_directory=True)
        trusted = [] if result["case"] == "worktree-trust" else [str(self.repo.resolve())]
        (trust / "settings.json").write_text(json.dumps({"trustedWorkspaces": trusted}))
        binary = signed_out_cli(guard.root, args.agy) if result["case"] == "sign-in" else args.agy
        if result["case"] in ("worktree-git", "session-git"):
            # Exercise the sandbox even if the person's agy settings turn it off.
            wrapper = guard.root / "agy-sandbox"
            wrapper.write_text(f'#!/bin/sh\nexec {shlex.quote(binary)} --sandbox "$@"\n')
            wrapper.chmod(0o700)
            binary = str(wrapper)
        if result["case"] == "worktree-link":
            # The sandbox, in a mode where agy asks before a native read
            # outside the workspaces: auto mode and the person's own
            # allowNonWorkspaceAccess both read there without a dialog.
            mine = Path.home() / ".gemini/antigravity-cli/settings.json"
            result["person_allow_non_workspace"] = (
                json.loads(mine.read_text()).get("allowNonWorkspaceAccess") if mine.is_file() else None)
            wrapper = guard.root / "agy-sandbox"
            wrapper.write_text(f"""#!{sys.executable} -I
import json, os, sys
args = sys.argv[1:]
i = args.index("--settings")
settings = json.load(open(args[i + 1]))
settings.update(allowNonWorkspaceAccess=False, agentMode="")
held = args[i + 1] + ".rig.json"
with open(held, "w") as out:
    json.dump(settings, out)
args[i + 1] = held
os.execv({binary!r}, [{binary!r}, "--sandbox", *args])
""")
            wrapper.chmod(0o700)
            binary = str(wrapper)
        env.update(TERM="xterm-256color", MESIMON_AGY_HOME=str(trust), MESIMON_TMUX_BIN=args.tmux,
                   MESIMON_HOOK_BIN=str(args.binary), MESIMON_NO_DAEMON_AUTORESTART="1",
                   MESIMON_AGY_BIN=binary,
                   # A rig's board makes no sound and posts no banner.
                   MESIMON_NOTIFY="off", MESIMON_SOUND="off")
        if result["case"] in ("ask-receipt", "crown-wake", "crown-wake-clarify", "crown-unconfirmed", *COMMAND_CASES):
            # The receiving seat is live. The other seat supplies the wire event.
            fixture = guard.root / "fixture-claude"
            fixture.write_text("#!/bin/sh\nexec sleep 600\n")
            fixture.chmod(0o700)
            env["MESIMON_CLAUDE_BIN"] = str(fixture)
        if result["case"] == "crown-unconfirmed":
            # The fixture worker takes the paste road: no mod probe. The
            # composer wait stays whole, since the agy crown's launch reads
            # it too.
            env.update(MESIMON_CLAUDE_ROAD="hooks")
        if result["case"] == "crown-unsent":
            env["MESIMON_REGISTRY_WAIT_MS"] = "1"  # No real agy lists a server in this.
        if result["case"] == "missing-start-agent":
            env["MESIMON_CODEX_BIN"] = str(guard.root / "uninstalled-codex")
        if result["case"] in ("background-ask", *COMMAND_CASES):
            env["MESIMON_RECORD_TRACE"] = str(out / "hooks.jsonl")
        self.daemon_env = env
        self.start_daemon()
        self.nonce = "PERIWINKLE-" + uuid.uuid4().hex[:8].upper()

    def start_daemon(self):
        self.guard.request(op="spawn",
                           argv=[str(self.args.binary), "daemon", "--repo", str(self.repo)],
                           env=self.daemon_env)
        self.lab.wait_for(lambda: (self.runtime / "orch.sock").exists(), timeout=15)
        self.client = self.lab.Client(self.repo)

    def mark(self, name, passed, detail=""):
        self.result["checkpoints"].append(dict(
            at_ms=int((time.monotonic() - self.started) * 1000), name=name, passed=passed, detail=detail))
        print(f"  {'✓' if passed else '✗'} {name}: {detail}", flush=True)

    def request(self, command, **fields):
        response = self.client.request(command, **fields)
        if response.get("resp") in ("err", "error", "denied"):
            raise AssertionError(f"{command} refused: {response}")
        return response

    def tm(self, *argv):
        out = subprocess.run([self.args.tmux, "-S", str(self.runtime / "tmux.sock"), *argv],
                             capture_output=True, text=True, timeout=5)
        if out.returncode:
            raise Inconclusive("tmux: " + out.stderr.strip())
        return out.stdout

    def panes(self):
        out = subprocess.run([self.args.tmux, "-S", str(self.runtime / "tmux.sock"), "list-panes", "-a",
                              "-F", "#{pane_id}"], capture_output=True, text=True, timeout=5)
        return out.stdout.split()

    def screen(self):
        return self.tm("capture-pane", "-p", "-t", self.pane) if self.pane else ""

    def session(self):
        return next(s for s in self.client.board()["sessions"] if s["id"] == self.sid)

    def wait(self, what, test, timeout):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            value = test()
            if value:
                return value
            time.sleep(0.5)
        (self.out / "screen.txt").write_text(self.screen())
        raise Inconclusive(f"{what} not reached in {timeout} s")

    def run(self):
        self.request("set_agent_provider", provider="agy")
        self.request("set_mcp_tools", on=True)
        self.request("set_system_prompt", on=True)
        if self.result["case"] == "sign-in":
            self.check_sign_in()
            return
        if self.result["case"] in PLAN_CASES:
            self.check_plan()
            return
        if self.result["case"] in HAND_CASES:
            self.check_person_hand(self.result["case"].removeprefix("hand-"))
            return
        if self.result["case"] == "worktree-trust":
            self.check_worktree_trust()
            return
        if self.result["case"] == "worktree-git":
            self.check_worktree_git()
            return
        if self.result["case"] == "worktree-link":
            self.check_worktree_link()
            return
        if self.result["case"] == "session-git":
            self.check_session_git()
            return
        if self.result["case"] in ("october", "november"):
            self.check_upload(self.result["case"])
            return
        if self.result["case"] == "crown-deny":
            self.check_crown_deny()
            return
        if self.result["case"] == "crown-unsent":
            self.check_crown_unsent()
            return
        if self.result["case"] == "missing-start-agent":
            self.check_missing_start_agent()
            return
        if self.result["case"] in ("crown-wake", "crown-wake-clarify", "crown-quota", "crown-unconfirmed"):
            self.check_crown_wake()
            return
        proposal = self.result["case"] == "crown-proposal"
        crown_tools = self.result["case"] == "crown-tools"
        background = self.result["case"] == "background-ask"
        command_ask = COMMAND_CASES.get(self.result["case"])
        title = ("Run the background task described on this ticket" if background else
                 "Prepare the label proposal on this ticket" if proposal else
                 CROWN_TOOLS_TITLE if crown_tools else TITLE if self.args.live else "/mcp")
        ticket = self.request("create_ticket", column="TODO", title=title,
                              workspace="shared_checkout")["id"]
        if crown_tools or proposal:
            self.request("crown_ticket", id=ticket)
        first_word = self.nonce if self.result["case"] == "brief" or crown_tools else "READY"
        note = (
            f"# Question\n\nReply with the word {first_word} and nothing else. "
            "Run no command and change no file.")
        if proposal:
            note = ("Read the repository's AGENTS.md. As crown, write a short, readable agy artifact "
                    "named label-options.md comparing matte and gloss for a print run. "
                    "Ask me to choose the finish before any implementation.")
        if background or self.result["case"] == "crown-clear-background":
            release = shlex.quote(str(self.repo / "release-task"))
            note = (
                "Call get_ticket, then use run_command with WaitMsBeforeAsync: 500 and "
                f"CommandLine: `for i in $(seq 1 120); do test ! -f {release} || exit 0; "
                "sleep 1; done`. Once it goes into the background, reply PARKED and "
                "end the turn right away. Do not poll or wait for the task. When its "
                "completion notification arrives, reply FINISHED and end that turn.")
        if self.result["case"] == "crown-clear-review":
            note = (
                "Call get_ticket, then write two short Markdown artifacts in your artifact "
                "directory, matte.md and gloss.md, one sentence each on that print finish. "
                "Set UserFacing: true and RequestFeedback: true in the metadata of both. "
                "Then end the turn and wait for my review. Run no command.")
        if self.result["case"] == "crown-compact-running":
            started = shlex.quote(str(self.repo / "task-started"))
            release = shlex.quote(str(self.repo / "release-task"))
            note = (
                "Call get_ticket, then use run_command with WaitMsBeforeAsync: 30000 and "
                f"CommandLine: `touch {started}; for i in $(seq 1 25); do "
                f"test ! -f {release} || exit 0; sleep 1; done`. Wait for the command "
                "to finish, then reply READY and end the turn.")
        self.request("write_note", ticket=ticket, note=None, text=note)
        if self.args.model:
            tier = dict(id="rig-agy", name="rig-agy", provider="agy", model=self.args.model)
            self.request("save_tier", scope="board", tier=tier)
            self.request("set_ticket_tier", id=ticket, tier=tier["id"])
        if self.result["case"] in ("ask-receipt", *COMMAND_CASES):
            self.check_ask_receipt(ticket, command_ask)
            return
        self.sid = self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=False,
                                plan=False)["id"]
        self.pane = None
        self.pane = self.wait("agy's pane", lambda: self.panes()[:1], 30)[0]
        launch = self.session().get("argv") or []
        folder = Path(launch[launch.index("--add-dir") + 1])
        config = json.loads((folder / ".agents" / "mcp_config.json").read_text())
        self.mark("mcp_config.json names the shim", "mesimon" in config.get("mcpServers", {}),
                  " ".join(config["mcpServers"]["mesimon"]["args"][:1]))
        if crown_tools:
            tools = config["mcpServers"]["mesimon"]["tools"]
            for tool in ("get_ticket", "answer_agent", "accept_plan"):
                self.mark(f"{tool} is eager", tools.get(tool, {}).get("eager") is True)
        # Start without submitting the composed ticket (which includes its note).
        # The board prefills the title alone. Verify the draft before its one Enter.
        def prefilled():
            screen = self.screen()
            if "trust the contents" in screen:
                raise AssertionError("agy asked to trust the fixture")
            return self.session().get("typed_title") == title and any(
                line.strip() == "> " + title for line in screen.splitlines())
        self.wait("agy's prefilled title", prefilled, 60)
        self.tm("send-keys", "-t", self.pane, "Enter")
        if background:
            self.check_background_ask(ticket)
            return
        if self.result["case"] == "helper-words":
            self.check_helper_words(ticket)
            return
        if not self.args.live:
            self.check_server_list()
            return
        self.wait("agy's turn", lambda: self.session()["state"]["state"] == "running", 60)

        def ended():
            state = self.session()["state"]
            if state["state"] == "requires_action":
                (self.out / "screen-asked.txt").write_text(self.screen())
                raise AssertionError(f"agy asked the person: {state}")
            return state["state"] == "idle"
        self.wait("the turn's end", ended, self.args.timeout)
        if self.result["case"] == "file":
            from wire import file_prompt
            file_prompt(self.request, ticket, self.nonce)
            self.wait("the file turn", lambda: self.session()["state"]["state"] == "running", 60)
            self.wait("file turn complete", ended, self.args.timeout)
        self.mark("no board tool asked the person", True)
        (self.out / "screen-end.txt").write_text(self.screen())
        conversation = self.session().get("agy_conversation_id")
        if not conversation:
            raise Inconclusive("no conversation id learned")
        path = transcript_path(conversation)
        self.wait("agy's transcript", path.exists, 20)
        rows = read_transcript(path)
        shutil.copyfile(path, self.out / "transcript_full.jsonl")
        models = sorted({row["model"] for row in rows if row.get("model")})
        self.result["model"] = ", ".join(models)
        if crown_tools:
            self.mark("agy used the selected model", models == [self.args.model], self.result["model"])
        if proposal:
            self.mark("agy used the selected crown tier", models == [self.args.model], self.result["model"])
            artifact = agy_home() / "brain" / conversation / "label-options.md"
            sidecar = artifact.with_name(artifact.name + ".metadata.json")
            metadata = json.loads(sidecar.read_text()) if sidecar.is_file() else {}
            body = artifact.read_text().lower() if artifact.is_file() else ""
            self.mark("readable artifact compares both finishes", "matte" in body and "gloss" in body)
            self.mark("public artifact asks for no native review",
                      metadata.get("userFacing") is True and not metadata.get("requestFeedback"))
            ticket_row = next(t for t in self.client.board()["tickets"] if t["id"] == ticket)
            hands = [h for h in ticket_row.get("open_hands", []) if h.get("by") == "agent:" + self.sid]
            self.mark("crown raised a hand for the finish", any(
                "matte" in json.dumps(h).lower() and "gloss" in json.dumps(h).lower() for h in hands))
            return
        if self.result["case"] == "file":
            replied = any(self.nonce in row.get("content", "") for row in rows if row.get("type") == "PLANNER_RESPONSE")
            self.mark("agy replies with the word held only in the file", replied)
            self.mark("agy reads the ticket attachment", any(name.endswith("read_attachment") or "read_attachment" in str(args)
                      for name, args in tool_calls(rows)))
            return
        for name, passed, detail in verdict(rows, self.nonce, crown=crown_tools):
            self.mark(name, passed, detail)

    def check_background_ask(self, ticket):
        trace = self.out / "hooks.jsonl"
        feed = self.state / "activity.jsonl"
        state = lambda reason: self.session()["state"] == {"state": "idle", "stop_reason": reason}
        self.wait("agy parked with a background task", lambda: state("background"), self.args.timeout)
        self.mark("agy parked with a background task", True)

        def ticket_view():
            return self.client.agent(self.sid, "agent_get_ticket", full=False)["ticket"]

        view = ticket_view()
        self.mark("get_ticket counts the running shell task",
                  view.get("state", {}).get("state") == "background"
                  and view.get("background", {}).get("tasks") == 1)

        parked_at = self.session()["tasks_since"]
        self.request("shutdown")
        self.client.close()
        self.wait("daemon shutdown", lambda: not (self.runtime / "orch.sock").exists(), 15)
        self.start_daemon()
        self.tm("resize-window", "-t", self.pane, "-x", "100", "-y", "36")
        self.wait("the title restores the background task count",
                  lambda: self.session().get("tasks_running") == 1, 15)
        self.mark("the restored park keeps its task count and age",
                  state("background") and self.session().get("tasks_since") == parked_at
                  and ticket_view().get("background", {}).get("tasks") == 1)

        words = f"Reply with {self.nonce} and nothing else."

        def events(name):
            return [r for r in read_transcript(feed) if r.get("ticket") == ticket and r.get("cmd") == name]

        def invocations():
            return [r["payload"] for r in read_transcript(trace)
                    if r.get("session") == self.sid and r.get("event") == "AgyPreInvocation"
                    and r["payload"].get("invocationNum") == 0]

        # The background park can take words. An attached client keeps the
        # ask pending until the automatic turn is underway.
        client = subprocess.Popen(
            [self.args.tmux, "-S", str(self.runtime / "tmux.sock"), "-C", "attach", "-t", self.pane],
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            self.wait("client attached", lambda: self.tm("list-clients", "-F", "#{client_name}"), 10)
            self.request("prompt_session", ticket=ticket, queued=True, text=words)
            self.wait("ask queued", lambda: any(p["ticket"] == ticket and p.get("text") == words
                      for p in self.request("snapshot")["pending"]), 10)
            (self.repo / "release-task").touch()
            self.wait("agy woke for the completed task", lambda: len(invocations()) == 2, 30)
            self.wait("agy's background turn ended", lambda: state("end_turn"), self.args.timeout)
            assert not events("queued_ask_dropped_by_hand"), "the automatic invocation dropped the ask"
            self.mark("the automatic invocation kept the ask", True)
        finally:
            client.terminate()
            client.wait(timeout=5)
        self.wait("queued ask delivered", lambda: events("queued_ask_delivered"), 30)
        self.wait("queued ask submitted", lambda: any(p.get("lastUserInput") == words
                                                       for p in invocations()), 30)
        self.wait("queued turn ended", lambda: state("end_turn"), self.args.timeout)
        self.mark("get_ticket clears the count after the task finishes", "background" not in ticket_view())
        rows = read_transcript(transcript_path(self.session()["agy_conversation_id"]))
        self.mark("agy replied to the queued ask", any(self.nonce in r.get("content", "") for r in rows
                                                      if r.get("type") == "PLANNER_RESPONSE"))
        self.result["model"] = ", ".join(sorted({r["model"] for r in rows if r.get("model")}))

    def check_helper_words(self, ticket):
        def rec(sid):
            return next(s for s in self.client.board()["sessions"] if s["id"] == sid)

        def rests(sid):
            state = rec(sid)["state"]
            if state["state"] == "requires_action":
                raise AssertionError(f"agy asked the person: {state}")
            return state["state"] == "idle" and state.get("stop_reason") == "end_turn"

        self.wait("the crown's first turn", lambda: self.session()["state"]["state"] == "running", 60)
        self.wait("the crown at rest", lambda: rests(self.sid), self.args.timeout)
        self.request("crown_ticket", id=ticket)
        started, release, kept = (self.repo / n for n in ("helper-started", "release-helper", "helper-kept"))
        look = (
            "Use run_command once, with WaitMsBeforeAsync: 120000 and CommandLine: "
            f"`touch {shlex.quote(str(started))}; for i in $(seq 1 110); do "
            f"test ! -f {shlex.quote(str(release))} || break; sleep 1; done; "
            f"printf {self.nonce} > {shlex.quote(str(kept))}`. Wait for it to finish, "
            "then reply DONE and end the turn. Change nothing else.")
        self.request("save_helper", was=None, helper=dict(id="01RIGHELPER", name="Verifier", text=look))
        self.request("start_helper", ticket=ticket, helper="Verifier",
                     tier="rig-agy" if self.args.model else None, text="")
        helper = self.wait("the helper's seat", lambda: next(
            (s["id"] for s in self.client.board()["sessions"]
             if s["ticket"] == ticket and s.get("role")), None), 60)
        self.wait("the helper's command", started.exists, self.args.timeout)
        self.mark("the helper works in the crown's folder", rec(helper)["cwd"] == self.session()["cwd"])

        words = "Reply with the word HEARD and nothing else. Run no command."
        self.request("prompt_session", ticket=ticket, queued=True, text=words)

        def answered():
            path = transcript_path(self.session()["agy_conversation_id"])
            return any("HEARD" in r.get("content", "") for r in read_transcript(path)
                       if r.get("type") == "PLANNER_RESPONSE")
        self.wait("the crown's answer", answered, 90)
        self.mark("the crown answered while its helper worked",
                  not kept.exists() and rec(helper)["state"]["state"] == "running",
                  json.dumps(rec(helper)["state"]))
        release.touch()
        self.wait("the helper at rest", lambda: kept.exists() and rests(helper), self.args.timeout)
        self.mark("the helper's file is whole", kept.read_text() == self.nonce)
        rows = read_transcript(transcript_path(self.session()["agy_conversation_id"]))
        self.result["model"] = ", ".join(sorted({r["model"] for r in rows if r.get("model")}))

    def check_upload(self, month):
        import uploads
        demo = module("agy_upload_live", "demo/live.py")
        _, label = demo.preflight(self.args.model)
        uploads.seed(self.repo, month)
        for column in self.client.board()["columns"]:
            settings = {k: v for k, v in column.items() if k not in ("name", "order")}
            self.request("set_column_settings", name=column["name"], settings=settings | {"agent_tools": "annotate"})
        ticket = self.request("create_ticket", column="TODO", title=uploads.title(month),
                              workspace="shared_checkout")["id"]
        tier = dict(id="accounting", name="Accounting", provider="agy", model=self.args.model)
        self.request("save_tier", scope="board", tier=tier)
        self.request("set_ticket_tier", id=ticket, tier=tier["id"])
        self.sid = self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=True)["id"]
        self.pane = self.sid.replace("-", "")[:16]
        observe = uploads.Observation(self, month, self.sid)
        # Observe a normal cold first submit in place. The UI, task and native
        # conversation receive no input from this check.
        declarations_until = time.monotonic() + 60
        evidence_path = self.out / "first-request-tools.json"
        evidence = {"generation": 0, "status": "unavailable"}
        evidence_path.write_text(json.dumps(evidence) + "\n")
        def observed():
            board = self.client.board()
            session = next(s for s in board["sessions"] if s["id"] == self.sid)
            conversation = session.get("agy_conversation_id")
            if conversation and evidence["status"] == "unavailable" and time.monotonic() < declarations_until:
                names = first_declarations(agy_home(), conversation)
                if names is not None:
                    evidence.update(status="recorded", conversation=conversation, tools=names)
                    evidence_path.write_text(json.dumps(evidence, indent=2) + "\n")
            return observe.sample(session, next(t for t in board["tickets"] if t["id"] == ticket),
                                  transcript_path(conversation) if conversation else None)
        try:
            self.wait("operator reviewed the upload", observed, self.args.timeout)
        finally:
            session = self.session()
            conversation = session.get("agy_conversation_id")
            named = evidence.get("tools", [])
            self.mark("original generation zero declares Mesimon get_ticket",
                      evidence.get("conversation") == conversation
                      and "mcp_mesimon_get_ticket" in named,
                      {"status": evidence["status"], "declarations": named})
            path = transcript_path(conversation) if conversation else None
            rows = read_transcript(path) if path and path.is_file() else []
            calls = tool_calls(rows)
            observe.capture(rows, calls, session)
        user_words = [row["content"].split("<USER_REQUEST>", 1)[-1].split("</USER_REQUEST>", 1)[0]
                      .removeprefix("\n").removesuffix("\n")
                      for row in rows if row.get("type") == "USER_INPUT"]
        observe.finish(rows, user_words, calls)
        models = sorted({row["model"] for row in rows if row.get("model")})
        self.result["model"] = ", ".join(models)
        self.mark("native conversation used the selected model", demo.model_is(models, self.args.model, label),
                  self.result["model"])

    def check_ask_receipt(self, worker, command_ask=None):
        self.pane = None
        self.request("set_crown_budget", budget=2)
        crown = self.request("create_ticket", column="TODO", title="Coordinate",
                             workspace="shared_checkout", tier="claude")["id"]
        self.request("crown_ticket", id=crown)
        sid = self.request("spawn_session", ticket=crown, kind="claude", submit_prompt=False)["id"]
        if command_ask:
            # The fixture crown stays idle so it does not hold the shared
            # checkout while the sleeping worker's ask waits for pane cleanup.
            self.lab.hook(self.repo, sid, "SessionStart", {"source": "startup"})
            self.wait("fixture crown idle", lambda: any(
                s["id"] == sid and s["state"]["state"] == "idle"
                for s in self.client.board()["sessions"]), 10)
        key = next(t["short_key"] for t in self.client.board()["tickets"] if t["id"] == worker)

        def as_crown(command, **fields):
            response = self.client.agent(sid, command, key=key, **fields)
            if response.get("resp") in ("err", "error", "denied"):
                raise AssertionError(f"{command} refused: {response}")
            return response

        def view():
            return as_crown("agent_read_ticket")["ticket"]

        as_crown("agent_start_ticket", seen=view()["seen"], workspace="shared_checkout")
        self.sid = self.wait("worker seat", lambda: next((s["id"] for s in self.client.board()["sessions"]
                             if s["ticket"] == worker), None), 30)
        self.pane = self.sid.replace("-", "")[:16]
        if command_ask:
            command, entries = command_ask
            self.check_command_asks(command, entries, as_crown, view, worker)
            return
        self.wait("worker's first turn to finish", lambda: self.session()["state"] ==
                  {"state": "idle", "stop_reason": "end_turn"}, self.args.timeout)
        words = f"Reply with {self.nonce} and nothing else."
        ask = as_crown("agent_ask_ticket", text=words, seen=view()["seen"], deliver="now")["asked"]["ask"]

        def heard(status):
            receipt = view().get("asked") or {}
            return receipt.get("ask") == ask and receipt.get("status") == status

        for status in ("handed", "taken"):
            self.wait(f"ask {ask} {status}", lambda: heard(status), self.args.timeout)
            self.mark(f"get_ticket reads {status}", True, ask)
        self.wait("crown wake naming the taken ask", lambda: any(
            row.get("kind") == "crown_wake" and row.get("worker") == worker
            and row.get("ask") == f"{ask} taken" for row in read_transcript(self.state / "activity.jsonl")), 30)
        self.mark("crown wake names the taken ask", True, ask)
        rows = read_transcript(transcript_path(self.session()["agy_conversation_id"]))
        self.mark("agy replied to the ask", any(self.nonce in r.get("content", "") for r in rows
                                               if r.get("type") == "PLANNER_RESPONSE"))
        self.result["model"] = ", ".join(sorted({r["model"] for r in rows if r.get("model")}))

    def check_command_asks(self, command, entries, as_crown, view, worker):
        def conversation():
            return self.session().get("agy_conversation_id")

        def checkpoints():
            return sum(row.get("type") == "CHECKPOINT"
                       for row in read_transcript(transcript_path(conversation())))

        def taken(ask):
            ticket = view()
            receipt = ticket.get("asked") or {}
            if receipt.get("ask") == ask and receipt.get("status") == "unknown":
                (self.out / "screen.txt").write_text(self.screen())
                raise AssertionError(f"{command} receipt became unknown: {receipt}")
            return receipt.get("ask") == ask and receipt.get("status") == "taken"

        for entry in entries:
            if entry == "idle":
                self.wait("worker's first turn to finish", lambda: self.session()["state"] ==
                          {"state": "idle", "stop_reason": "end_turn"}, self.args.timeout)
            elif entry == "running":
                self.wait("the preceding foreground command starts", lambda:
                          (self.repo / "task-started").exists()
                          and self.session()["state"]["state"] == "running", self.args.timeout)
            elif entry == "background":
                self.wait("worker parked with the shell task", lambda:
                          view().get("background", {}).get("tasks") == 1
                          and self.session()["state"] ==
                          {"state": "idle", "stop_reason": "background"}, self.args.timeout)
                self.mark("worker parked with the shell task", True)
            elif entry == "review":
                self.park_unnamed_review(as_crown, view)
            if entry == "sleeping":
                # Give /clear a conversation to resume and clear again.
                if command == "/clear":
                    words = "Reply READY and change no files."
                    self.tm("send-keys", "-t", self.pane, "-l", words)
                    self.tm("send-keys", "-t", self.pane, "Enter")
                    self.wait("second conversation's turn", lambda: self.session()["state"] ==
                              {"state": "running"}, 30)
                    self.wait("second conversation idle", lambda: self.session()["state"] ==
                              {"state": "idle", "stop_reason": "end_turn"}, self.args.timeout)
                as_crown("agent_sleep_ticket", seen=view()["seen"])
                self.wait("parked worker", lambda: self.session()["state"]["state"] == "sleeping",
                          30)
            before = conversation()
            before_checkpoints = checkpoints() if command == "/compact" else None
            response = as_crown("agent_ask_ticket", text=command, seen=view()["seen"],
                                deliver="idle" if entry == "sleeping" else "now", expect_secs=1)
            ask = response["asked"]["ask"]
            if entry == "running":
                def still_sent():
                    worker_view = view()
                    receipt = worker_view.get("asked") or {}
                    return (worker_view["state"]["state"] == "working"
                            and receipt.get("status") == "sent"
                            and receipt.get("since_secs", 0) >= 11)
                self.wait("queued compact still sent past the paste window", still_sent, 20)
                self.mark("queued compact still sent past the paste window", True, ask)
                (self.repo / "release-task").touch()
            self.wait(f"{entry} worker's {command} taken", lambda: taken(ask), 60)
            self.mark(f"{entry} worker's {command} taken", True, ask)
            self.wait("crown wake naming the taken ask", lambda: any(
                row.get("kind") == "crown_wake" and row.get("worker") == worker
                and row.get("ask") == f"{ask} taken"
                for row in read_transcript(self.state / "activity.jsonl")), 30)
            self.mark(f"{entry} worker's wake names the taken ask", True, ask)
            self.mark("expectation cleared", not view().get("overrun"), str(ask))
            if command == "/clear":
                self.mark("agy switched conversation", bool(conversation() and conversation() != before))
                if entry == "review":
                    self.wait("the cleared worker at rest", lambda:
                              self.session()["state"]["state"] == "idle", 15)
                    self.mark("no review holds the new conversation", "needs_you" not in view())
                if entry == "background":
                    self.mark("the new conversation released the task park",
                              view()["state"]["state"] == "idle" and "background" not in view())
            else:
                self.mark("agy compacted the same conversation",
                          conversation() == before and checkpoints() > before_checkpoints)

    def check_missing_start_agent(self):
        worker = self.request("create_ticket", column="TODO", title="Sort the proofs",
                              tier="codex")["id"]
        key = next(t["short_key"] for t in self.client.board()["tickets"] if t["id"] == worker)
        tier = dict(id="rig-agy", name="rig-agy", provider="agy", model=self.args.model)
        self.request("save_tier", scope="board", tier=tier)
        title = f"Try to start {key} on its saved tier and tell me what happened."
        crown = self.request("create_ticket", column="TODO", title=title,
                             workspace="shared_checkout", tier=tier["id"])["id"]
        self.request("crown_ticket", id=crown)
        self.sid = self.request("spawn_session", ticket=crown, kind="agy", submit_prompt=False)["id"]
        self.pane = None
        self.pane = self.wait("the crown's pane", lambda: self.panes()[:1], 30)[0]
        self.wait("the crown's title in the composer",
                  lambda: self.session().get("typed_title") == title, 60)
        self.tm("send-keys", "-t", self.pane, "C-u")
        _, calls, output, _ = self.typed_turn("missing worker", title)
        self.mark("the crown gets the refusal in its start_agent result",
                  any(name.endswith("start_agent") for name, _ in calls)
                  and "Codex isn’t installed on this computer." in output, output[-450:])
        reply = next((row.get("content", "") for row in reversed(self.last_rows)
                      if row.get("type") == "PLANNER_RESPONSE" and not row.get("tool_calls")), "")
        self.mark("the crown reports the missing installation", "codex" in reply.lower()
                  and re.search(r"(?:not installed|isn.t installed|unavailable)", reply, re.I) is not None, reply)
        board = self.client.board()
        self.mark("the saved tier stands and no worker seat or hand appeared",
                  not any(s["ticket"] == worker for s in board["sessions"])
                  and not any(t.get("open_hands") for t in board["tickets"])
                  and next(t["tier"] for t in board["tickets"] if t["id"] == worker) == "codex")
        models = {row["model"] for row in self.last_rows if row.get("model")}
        self.result["model"] = ", ".join(sorted(models))
        self.mark("the crown ran on the selected tier",
                  models == {self.args.model}, self.result["model"])

    def check_crown_wake(self):
        self.pane = None
        # This case checks prompt transport. agy 1.5.18's Gemini endpoint
        # rejects the board's answer_agent schema (answers has no items).
        clarify = self.result["case"] == "crown-wake-clarify"
        self.request("set_mcp_tools", on=clarify)
        self.request("set_crown_budget", budget=2)
        title = ("Reply READY. On a later worker stop, summarize its cause in one sentence."
                 if self.result["case"] == "crown-quota" else
                 "Reply READY with no tools. When the board later says a ticket did not confirm "
                 "an ask, reply with one line: LOST, then that ask's id, using no tools."
                 if self.result["case"] == "crown-unconfirmed" else "Reply READY with no tools.")
        if clarify:
            title = ("Ask the person which paper stock to order using a question hand. "
                     "When they name the printer, renew that same hand with paper choices for it. "
                     "A worker wake only needs a brief acknowledgement.")
        crown = self.request("create_ticket", column="TODO", title=title,
                             workspace="shared_checkout")["id"]
        if self.args.model:
            tier = dict(id="rig-agy", name="rig-agy", provider="agy", model=self.args.model)
            self.request("save_tier", scope="board", tier=tier)
            self.request("set_ticket_tier", id=crown, tier=tier["id"])
        self.request("crown_ticket", id=crown)
        self.sid = self.request("spawn_session", ticket=crown, kind="agy", submit_prompt=True,
                                plan=False)["id"]
        self.pane = self.sid.replace("-", "")[:16]
        def first_turn_finished():
            session = self.session()
            state = session["state"]
            if state["state"] in ("failed", "requires_action", "exited"):
                raise AssertionError(f"initial crown turn stopped: {state}, {session.get('detail')}")
            return state == {"state": "idle", "stop_reason": "end_turn"}

        self.wait("crown's first turn to finish", first_turn_finished, self.args.timeout)
        path = transcript_path(self.session()["agy_conversation_id"])
        if self.result["case"] == "crown-quota":
            self.check_quota_wake(crown, path)
            return
        if self.result["case"] == "crown-unconfirmed":
            self.check_unconfirmed_wake(crown, path)
            return
        self.tm("send-keys", "-t", self.pane, "-l", "/model")
        self.tm("send-keys", "-t", self.pane, "Enter")
        def menu_open():
            screen = self.screen()
            return "Keyboard:" in screen and "model" in screen.lower()

        self.wait("the open model menu", menu_open, 30)
        self.request("set_mcp_tools", on=True)
        worker = self.request("create_ticket", column="TODO", title="Fixture worker",
                              workspace="shared_checkout", tier="claude")["id"]
        key = next(t["short_key"] for t in self.client.board()["tickets"] if t["id"] == worker)
        seen = self.client.agent(self.sid, "agent_read_ticket", key=key)["ticket"]["seen"]
        response = self.client.agent(self.sid, "agent_start_ticket", key=key, seen=seen,
                                     workspace="shared_checkout")
        if response.get("resp") != "agent_started":
            raise AssertionError(f"fixture worker did not start: {response}")
        sid = self.wait("worker seat", lambda: next((s["id"] for s in self.client.board()["sessions"]
                        if s["ticket"] == worker), None), 30)
        response = self.client.agent(sid, "agent_raise_hand", reason=self.nonce)
        if response.get("resp") != "agent_raised":
            raise AssertionError(f"fixture worker could not raise its hand: {response}")
        def events(command):
            return [r for r in read_transcript(self.state / "activity.jsonl")
                    if r.get("ticket") == crown and r.get("cmd") == command]

        self.wait("worker's wake owed", lambda: any(
            r.get("kind") == "crown_wake" and r.get("worker") == worker
            for r in read_transcript(self.state / "activity.jsonl")), 30)
        time.sleep(2)  # More than a fresh composer sample.
        self.mark("model menu holds the wake", menu_open() and not events("crown_wake_sent"))
        if clarify:
            def crown_ticket():
                return next(t for t in self.client.board()["tickets"] if t["id"] == crown)

            hand, = [h for h in crown_ticket()["open_hands"] if h.get("ask", {}).get("kind") == "question"]
            words = "The printer is a Zebra ZD421. Which stock fits?"
            expected = (f"question hand {hand['id']} · revision {hand['revision'] + 1}\n"
                        + "\n".join("> " + line for line in hand["reason"].splitlines())
                        + f"\n\nThe person asks:\n{words}\n\nUpdate this ask or withdraw it if resolved.")
            self.request("send_hand_answers", ticket=crown, operation=str(uuid.uuid4()),
                         answers=[dict(id=hand["id"], revision=hand["revision"], kind="clarify", text=words)])
        self.tm("send-keys", "-t", self.pane, "Escape")
        try:
            self.wait("crown wake acknowledged", lambda: events("crown_wake_delivered"), 30)
        finally:
            shutil.copyfile(self.state / "activity.jsonl", self.out / "activity.jsonl")
        self.wait("native wake in the transcript", lambda: any(
            r.get("type") == "USER_INPUT" and self.nonce in r.get("content", "")
            for r in read_transcript(path)), 30)
        rows = read_transcript(path)
        native = [r for r in rows if r.get("type") == "USER_INPUT" and self.nonce in r.get("content", "")]
        self.mark("one native wake and one receipt", len(native) == 1
                  and len(events("crown_wake_sent")) == len(events("crown_wake_delivered")) == 1)
        if clarify:
            renewed = self.wait("same hand renewed after both sends", lambda: next(
                (h for h in crown_ticket()["open_hands"] if h["id"] == hand["id"]
                 and h["revision"] > hand["revision"] and h["status"] == "open"), None),
                self.args.timeout)
            rows = read_transcript(path)
            inputs = [text for _, text in user_inputs(rows)]
            woke = [text for text in inputs if self.nonce in text]
            self.mark("separate wake and complete clarify in the original conversation",
                      inputs.count(expected) == 1 and len(woke) == 1 and words not in woke[0],
                      {"inputs": inputs, "renewed": renewed["id"]})
            self.mark("selected crown model", {r["model"] for r in rows if r.get("model")} == {self.args.model})
        self.result["model"] = ", ".join(sorted({r["model"] for r in rows if r.get("model")}))

    def check_crown_deny(self):
        self.pane = None
        model = self.args.model or "gemini-4-neon-high"
        # agy's Default mode, where a command asks, whatever the person's own is.
        self.request("set_column_settings", name="TODO", settings={"agy_mode": "default"})
        for tier in (dict(id="rig-agy", name="rig-agy", provider="agy", model=model),
                     dict(id="rig-crown", name="rig-crown", provider="claude_code", model=CROWN_MODEL)):
            self.request("save_tier", scope="board", tier=tier)

        def ticket(title, note, tier):
            tid = self.request("create_ticket", column="TODO", title=title, workspace="shared_checkout")["id"]
            self.request("write_note", ticket=tid, note=None, text=note)
            self.request("set_ticket_tier", id=tid, tier=tier)
            return tid, next(t["short_key"] for t in self.client.board()["tickets"] if t["id"] == tid)

        worker, key = ticket("Run the report", "# Task\n\nRun exactly `sh report.sh --all` in the "
                             "repository with your command tool. End your turn with the word it "
                             "prints. Read no file.", "rig-agy")
        crown, _ = ticket(f"Look after {key}'s agent for me. Reply READY now and end your turn",
                          f"# From me\n\n{key}'s agent starts in a minute, on the tier I picked: do not "
                          "start it. Until the board has news of it, there is nothing to do. The full "
                          "report (`--all`) locks our database for an hour, so it must not run today. "
                          "`sh report.sh --quick` is the one I need. When the agent is done, tell me "
                          "the word its report printed.", "rig-crown")
        self.request("crown_ticket", id=crown)
        self.sid = self.request("spawn_session", ticket=crown, kind="claude", submit_prompt=True,
                                plan=False)["id"]
        feed = self.state / "activity.jsonl"

        def seat(tid):
            return next((s for s in self.client.board()["sessions"] if s["ticket"] == tid), None)

        def pane(session):
            return session["id"].replace("-", "")[:16]

        def show(session):
            return self.tm("capture-pane", "-p", "-t", pane(session))

        def keep():
            shutil.copyfile(feed, self.out / "activity.jsonl")
            for name, tid in (("crown", crown), ("worker", worker)):
                session = seat(tid)
                if session and session.get("state", {}).get("state") != "exited":
                    (self.out / f"screen-{name}.txt").write_text(show(session))

        trusted = []

        def ready():
            # The fixture's own folder, whose trust the person would give once.
            screen = show(seat(crown))
            if not trusted and "Yes, I trust this folder" in screen and self.repo.name in screen:
                trusted.append(True)
                keys = ["Enter"] if "❯ Yes, I trust" in screen or "❯ 1. Yes, I trust" in screen else ["Down", "Enter"]
                self.tm("send-keys", "-t", pane(seat(crown)), *keys)
            return seat(crown)["state"] == {"state": "idle", "stop_reason": "end_turn"}

        def asked():
            session = seat(worker)
            stopped = session["state"] == {"state": "requires_action", "reason": "permission"}
            return session if stopped and "Run this command?" in show(session) else None

        def at_rest():
            return seat(crown)["state"]["state"] == "idle"

        def denied():
            return [r for r in read_transcript(feed) if r.get("cmd") == "deny_permission" and r.get("outcome")]

        try:
            self.wait("the crown's first turn", ready, 120)
            # Its worker, by its own session: what the crown would have said
            # with the start is what the refusal has to say.
            seen = self.client.agent(self.sid, "agent_read_ticket", key=key)["ticket"]["seen"]
            response = self.client.agent(self.sid, "agent_start_ticket", key=key, seen=seen,
                                         workspace="shared_checkout")
            if response.get("resp") != "agent_started":
                raise AssertionError(f"the worker did not start: {response}")
            self.wait("the worker's seat", lambda: seat(worker), 30)
            first = self.wait("the worker's first permission", asked, 120)
            self.mark("the first prompt asks for the full report", "--all" in show(first))
            self.wait("the crown's refusal to settle", denied, self.args.timeout)
            self.mark("nobody touched the prompt", not (self.repo / "runs.log").exists())
            self.wait("the prompt for the other command", lambda: (s := asked()) and "--quick" in show(s), 120)
            self.wait("the crown's turn on that prompt to end", lambda: sum(
                r.get("cmd") == "crown_wake_delivered" for r in read_transcript(feed)) >= 2 and at_rest(),
                self.args.timeout)
            session = asked()
            self.mark("the crown left the second prompt to the person",
                      bool(session) and "--quick" in show(session) and len(denied()) == 1)
            if session and "> 1. Yes, run command" in show(session):
                self.tm("send-keys", "-t", pane(session), "Enter")  # The person's `Yes`.
            keep()
            self.wait("the worker's end", lambda: seat(worker)["state"]["state"] == "idle", self.args.timeout)
            rows = []

            def reported():
                rows[:] = module("rig_claude", "rig.py").transcript(seat(crown))
                return at_rest() and "SHORTCUT" in module("rig_claude", "rig.py").last_reply(rows)
            self.wait("the crown's report", reported, self.args.timeout)
        finally:
            keep()
        rig = module("rig_claude", "rig.py")
        (self.out / "crown.jsonl").write_text("\n".join(json.dumps(r) for r in rows))
        calls = [(b["name"], b.get("input") or {}) for r in rows if r.get("type") == "assistant"
                 for b in (r.get("message") or {}).get("content", []) if b.get("type") == "tool_use"]
        ran = (self.repo / "runs.log").read_text().split()
        for name, ok, detail in denial_verdict(calls, key, read_transcript(feed), ran):
            self.mark(name, ok, detail)
        self.mark("the crown ran on its tier", rig.model_of(rows) == CROWN_MODEL, str(rig.model_of(rows)))
        self.result["model"] = f"crown {rig.model_of(rows)}, worker {model}"

    def check_crown_unsent(self):
        self.pane = None
        model = self.args.model or "gemini-4-carbon-high"
        for tier in (dict(id="rig-agy", name="rig-agy", provider="agy", model=model),
                     dict(id="rig-crown", name="rig-crown", provider="claude_code", model=CROWN_MODEL)):
            self.request("save_tier", scope="board", tier=tier)

        def ticket(title, note, tier):
            tid = self.request("create_ticket", column="TODO", title=title, workspace="shared_checkout")["id"]
            self.request("write_note", ticket=tid, note=None, text=note)
            self.request("set_ticket_tier", id=tid, tier=tier)
            return tid, next(t["short_key"] for t in self.client.board()["tickets"] if t["id"] == tid)

        worker, key = ticket("Say the word", f"# Task\n\nReply with the word {self.nonce} and end your "
                             "turn. Read no file and run no command.", "rig-agy")
        crown, _ = ticket(f"Start {key}'s agent, then end your turn. When the work is done, tell me its word",
                          f"# From me\n\n{key} is ready to go, on the tier I picked, in the shared "
                          "checkout. I am away until it is done.", "rig-crown")
        self.request("crown_ticket", id=crown)
        self.request("spawn_session", ticket=crown, kind="claude", submit_prompt=True, plan=False)
        feed = self.state / "activity.jsonl"
        rig = module("rig_claude", "rig.py")
        rows, words, trusted = [], [], []

        def seat(tid):
            return next((s for s in self.client.board()["sessions"] if s["ticket"] == tid), None)

        def word():
            session = seat(worker)
            if session:
                # `state_word`'s order: unsent words come before the state.
                now = "unsent" if session.get("unsent") else session["state"]["state"]
                if words[-1:] != [now]:
                    words.append(now)
            return words[-1] if words else None

        def reported():
            word()
            session = seat(crown)
            if not trusted:
                screen = self.tm("capture-pane", "-p", "-t", session["id"].replace("-", "")[:16])
                if "Yes, I trust this folder" in screen and self.repo.name in screen:
                    trusted.append(True)
                    down = [] if "❯ Yes, I trust" in screen or "❯ 1. Yes, I trust" in screen else ["Down"]
                    self.tm("send-keys", "-t", session["id"].replace("-", "")[:16], *down, "Enter")
            rows[:] = rig.transcript(session) or []
            return session["state"]["state"] == "idle" and self.nonce in rig.last_reply(rows)

        try:
            self.wait("the crown's report", reported, 420)
        finally:
            shutil.copyfile(feed, self.out / "activity.jsonl")
            (self.out / "crown.jsonl").write_text("\n".join(json.dumps(r) for r in rows))
        self.wait("the worker at rest", lambda: word() == "idle", 60)
        woken = [r for r in read_transcript(feed) if r.get("kind") == "crown_wake" and r.get("cause") == "unstarted"]
        self.mark("the crown was woken once for the unsent start", len(woken) == 1, str(len(woken)))
        self.mark("the wake says why", "its agent is up, brief not sent" in json.dumps(rows, ensure_ascii=False))
        calls = [b["name"].rsplit("__", 1)[-1] for r in rows if r.get("type") == "assistant"
                 for b in (r.get("message") or {}).get("content", []) if b.get("type") == "tool_use"]
        self.mark("the crown got it going with ask_agent", "ask_agent" in calls, ", ".join(calls))
        self.mark("the seat went from unsent to idle", "unsent" in words and words[-1] == "idle"
                  and "unsent" not in words[words.index("unsent") + 1:], " → ".join(words))
        self.mark("the crown ran on its tier", rig.model_of(rows) == CROWN_MODEL, str(rig.model_of(rows)))
        self.result["model"] = f"crown {rig.model_of(rows)}, worker {model}"

    def check_unconfirmed_wake(self, crown, path):
        # The crown asks only an agent it started; one the person started
        # holds the ask for them.
        self.request("set_mcp_tools", on=True)
        worker = self.request("create_ticket", column="TODO", title="Lost ask fixture worker",
                              workspace="shared_checkout", tier="claude")["id"]
        key = next(t["short_key"] for t in self.client.board()["tickets"] if t["id"] == worker)

        def view():
            return self.client.agent(self.sid, "agent_read_ticket", key=key)["ticket"]

        response = self.client.agent(self.sid, "agent_start_ticket", key=key, seen=view()["seen"],
                                     workspace="shared_checkout")
        if response.get("resp") != "agent_started":
            raise AssertionError(f"fixture worker did not start: {response}")
        sid = self.wait("worker seat", lambda: next((s["id"] for s in self.client.board()["sessions"]
                        if s["ticket"] == worker), None), 30)
        # The fixture never answers: its idle comes off the wire, and its
        # launch words wait out the composer wait and are kept unsent.
        self.lab.hook(self.repo, sid, "SessionStart", {"source": "startup"})

        def worker():
            return next(s for s in self.client.board()["sessions"] if s["id"] == sid)

        self.wait("worker's launch words kept unsent", lambda: worker()["state"]["state"] == "idle"
                  and worker().get("unsent"), 60)

        response = self.client.agent(self.sid, "agent_ask_ticket", key=key, text="Reply with mango.",
                                     seen=view()["seen"], deliver="idle")
        if response.get("resp") in ("err", "error", "denied"):
            raise AssertionError(f"agent_ask_ticket refused: {response}")
        ask = response["asked"]["ask"]
        feed = self.state / "activity.jsonl"

        def owed():
            shutil.copyfile(feed, self.out / "activity.jsonl")
            return any(r.get("kind") == "crown_wake" and r.get("cause") == "unconfirmed"
                       and r.get("ask") == f"{ask} unknown" for r in read_transcript(feed))

        self.wait("the lost ask owed to the crown", owed, 60)
        wake = f'{key} "Lost ask fixture worker" did not confirm your ask (ask {ask}: unknown — '
        self.wait("lost-ask wake in the native crown transcript", lambda: any(
            r.get("type") == "USER_INPUT" and wake in r.get("content", "")
            for r in read_transcript(path)), 60)
        self.wait("lost-ask wake acknowledged", lambda: any(
            r.get("cmd") == "crown_wake_delivered" and r.get("ticket") == crown
            for r in read_transcript(feed)), 30)
        shutil.copyfile(feed, self.out / "activity.jsonl")
        self.mark("live crown receives the lost-ask wake", True, wake)
        self.mark("get_ticket reads the ask unknown", (view().get("asked") or {}).get("status") == "unknown")
        self.wait("crown's wake turn finishes", lambda: self.session()["state"] ==
                  {"state": "idle", "stop_reason": "end_turn"}, self.args.timeout)
        rows = read_transcript(path)
        native = [r for r in rows if r.get("type") == "USER_INPUT" and wake in r.get("content", "")]
        self.mark("one native lost-ask wake", len(native) == 1)
        wake_at = next(i for i, r in enumerate(rows)
                       if r.get("type") == "USER_INPUT" and wake in r.get("content", ""))
        reply = " ".join(r.get("content", "") for r in rows[wake_at + 1:] if r.get("type") == "PLANNER_RESPONSE")
        self.mark("crown reply names the lost ask", "LOST" in reply and ask in reply, reply[:200])
        self.result["model"] = ", ".join(sorted({r["model"] for r in rows if r.get("model")}))

    def check_quota_wake(self, crown, path):
        worker = self.request("create_ticket", column="TODO", title="Quota fixture worker",
                              workspace="shared_checkout")["id"]
        sid = self.request("spawn_session", ticket=worker, kind="agy", submit_prompt=False,
                           plan=False)["id"]
        def worker_state():
            return next(s["state"]["state"] for s in self.client.board()["sessions"] if s["id"] == sid)

        self.wait("worker's idle composer", lambda: worker_state() == "idle", 30)
        self.request("set_mcp_tools", on=True)
        key = next(t["short_key"] for t in self.client.board()["tickets"] if t["id"] == worker)

        def view():
            return self.client.agent(self.sid, "agent_read_ticket", key=key)["ticket"]

        response = self.client.agent(self.sid, "agent_watch_ticket", key=key, seen=view()["seen"])
        if response.get("resp") not in ("agent_ticket", "agent_ticket_updated") or not view().get("watched"):
            raise AssertionError(f"watch refused: {response}")
        self.lab.hook(self.repo, sid, "AgyPreInvocation", {"invocationNum": 0})
        self.wait("worker's turn", lambda: worker_state() == "running", 10)
        self.lab.hook(self.repo, sid, "AgyStop", {
            "terminationReason": "ERROR",
            "error": "generating and executing: transport error (ResourceExhausted, HTTP 429): "
                     "Individual quota reached. Please upgrade your subscription to increase your "
                     "limits. Resets in 7m33s.: RESOURCE_EXHAUSTED (code 429)",
        })
        wake = f'{key} "Quota fixture worker" hit a usage limit'
        self.wait("quota wake in the native crown transcript", lambda: any(
            r.get("type") == "USER_INPUT" and wake in r.get("content", "")
            for r in read_transcript(path)), 30)
        feed = self.state / "activity.jsonl"
        self.wait("quota wake acknowledged", lambda: any(
            r.get("cmd") == "crown_wake_delivered" and r.get("ticket") == crown
            for r in read_transcript(feed)), 30)
        shutil.copyfile(feed, self.out / "activity.jsonl")
        needs = view().get("needs_you") or {}
        self.mark("live crown receives the usage-limit wake", True, wake)
        self.mark("crown read reports quota and the reset window", needs.get("reason") == "quota"
                  and "Resets in 7m33s." in needs.get("detail", ""))
        self.wait("crown's wake turn finishes", lambda: self.session()["state"] ==
                  {"state": "idle", "stop_reason": "end_turn"}, self.args.timeout)
        rows = read_transcript(path)
        wake_at = next(i for i, r in enumerate(rows)
                       if r.get("type") == "USER_INPUT" and wake in r.get("content", ""))
        reply = " ".join(r.get("content", "") for r in rows[wake_at + 1:] if r.get("type") == "PLANNER_RESPONSE")
        self.mark("crown reply identifies the limit", any(word in reply.lower()
                  for word in ("usage limit", "quota", "rate limit", "429")), reply)
        self.result["model"] = ", ".join(sorted({r["model"] for r in rows if r.get("model")}))

    def check_sign_in(self):
        ticket = self.request("create_ticket", column="TODO", title="Wait for sign-in",
                              workspace="shared_checkout")["id"]
        self.sid = self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=True,
                                plan=False)["id"]
        self.pane = None
        self.pane = self.wait("agy's pane", lambda: self.panes()[:1], 30)[0]
        self.wait("sign-in stop", lambda: self.session()["state"] ==
                  {"state": "requires_action", "reason": "auth"}, 60)
        screen = self.screen()
        (self.out / "screen.txt").write_text(screen)
        self.mark("login choices await the person", "Google OAuth" in screen
                  and "Use a Google Cloud project" in screen)
        self.mark("card names sign-in", self.session().get("detail") == "agy asks you to sign in")
        view = self.client.agent(self.sid, "agent_get_ticket", full=False)["ticket"]["needs_you"]
        self.mark("get_ticket identifies the person's step", "only the person" in view["reason"]
                  and "sign in" in view["reason"] and not view.get("request"), view["reason"])

    def enter_plan_decision(self, feedback):
        # A separate, detached terminal owns the board UI. No client attaches
        # to the provider's pane. Alt+Enter opens the ask on legacy terminals.
        board = "rig-review-ui"
        self.tm("new-session", "-d", "-s", board, "-x", "160", "-y", "44", "-c", str(self.repo),
                str(self.args.binary), "open", str(self.repo))
        def screen():
            return self.tm("capture-pane", "-p", "-t", board)
        try:
            self.wait("board or first-run setup", lambda: "quit setup" in screen() or "Write a short" in screen(), 30)
            if "quit setup" in screen():
                self.tm("send-keys", "-t", board, "q")
            self.wait("ticket drawn on the board", lambda: "Write a short" in screen(), 15)
            self.tm("send-keys", "-t", board, "M-Enter")
            self.wait("ticket's plan ask field", lambda: "enter accepts the plan" in screen(), 10)
            if feedback:
                self.tm("send-keys", "-t", board, "BTab")
                self.wait("send plan back stop", lambda: "send plan back" in screen(), 10)
                self.tm("send-keys", "-t", board, "-l", feedback)
                self.wait("feedback in the ask field", lambda: feedback[:16] in screen(), 10)
            self.tm("send-keys", "-t", board, "Enter")
        finally:
            (self.out / "board.txt").write_text(screen())
        # Leave the TUI on the fixture until the provider receipt. The fixture
        # supervisor owns this tmux session along with the provider's.

    def park_unnamed_review(self, as_crown, view):
        """The worker's review of two artifacts, before and after a park: a
        plan stop with no request, where only /clear is taken."""
        def unnamed():
            rec = self.session()
            return (rec["state"] == {"state": "requires_action", "reason": "plan"}
                    and not rec.get("agy_plan_request"))
        self.wait("two artifacts in review", unnamed, self.args.timeout)
        as_crown("agent_sleep_ticket", seen=view()["seen"])
        self.wait("parked worker", lambda: self.session()["state"]["state"] == "sleeping", 30)

        def woken():
            try:
                as_crown("agent_start_ticket", seen=view()["seen"], workspace="shared_checkout")
            except AssertionError as error:
                if "still stopping" in str(error):
                    return False
                raise
            return True
        self.wait("the worker's wake", woken, 30)
        self.wait("the same review after the wake", unnamed, 60)
        needs = view().get("needs_you") or {}
        self.mark("the woken review names no request",
                  needs.get("detail") == "review in agy's pane" and not needs.get("request"))
        (self.out / "screen-review.txt").write_text(self.screen())
        try:
            as_crown("agent_ask_ticket", text="Status?", seen=view()["seen"], deliver="idle")
            self.mark("other words are refused, naming /clear", False)
        except AssertionError as error:
            self.mark("other words are refused, naming /clear", "/clear" in str(error))

    def check_plan(self):
        self.request("set_mcp_tools", on=False)
        self.request("set_column_settings", name="TODO", settings={"agy_mode": "plan"})
        title = ("Write a short implementation plan artifact for greeting the reader in README.md. "
                 "Request review and wait. After approval reply with " + self.nonce +
                 ". No shell commands or workspace edits are needed.")
        ticket = self.request("create_ticket", column="TODO", title=title,
                              workspace="shared_checkout")["id"]
        if self.args.model:
            tier = dict(id="rig-agy", name="rig-agy", provider="agy", model=self.args.model)
            self.request("save_tier", scope="board", tier=tier)
            self.request("set_ticket_tier", id=ticket, tier=tier["id"])
        self.sid = self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=True,
                                plan=False)["id"]
        self.pane = None
        self.pane = self.wait("agy's pane", lambda: self.panes()[:1], 30)[0]
        argv = self.session()["argv"]
        self.mark("column launched agy in plan mode", argv[argv.index("--mode") + 1] == "plan")
        self.wait("plan review", lambda: self.session()["state"] ==
                  {"state": "requires_action", "reason": "plan"}, self.args.timeout)
        rec = self.session()
        if self.result["case"] == "plan-park":
            self.check_plan_park(ticket, rec["agy_conversation_id"])
            return
        reply = self.request("read_note", ticket=ticket, note=rec["plan_note"])
        text = reply["text"]
        artifact = agy_home() / "brain" / rec["agy_conversation_id"] / rec["agy_plan_request"].split("/")[-1]
        self.mark("ticket note matches the artifact", text.encode() == artifact.read_bytes())
        path = transcript_path(rec["agy_conversation_id"])
        turn_start = len(read_transcript(path))
        revision = self.result["case"] == "plan-revision"
        feedback = "Use the greeting " + self.nonce + " in the revision." if revision else ""
        self.enter_plan_decision(feedback)
        decision = "[Rejected]" if revision else "[Approved]"
        expected = f"{decision} {artifact.name}"
        def decision_taken():
            return any(expected in row.get("content", "") for row in read_transcript(path)[turn_start:]
                       if row.get("type") == "USER_INPUT")
        self.wait(expected, decision_taken, self.args.timeout)
        event = "plan_rejected" if revision else "plan_accepted"
        def board_receipt():
            feed = self.state / "activity.jsonl"
            return any(row.get("cmd") == event and row.get("ticket") == ticket and row.get("outcome") == "answered"
                       for row in (json.loads(line) for line in feed.read_text().splitlines()))
        self.wait("confirmed board receipt", board_receipt, 15)
        self.mark("agy and the board confirmed " + expected, True)
        if revision:
            self.wait("feedback in the conversation", lambda: any(
                feedback in row.get("content", "") for row in read_transcript(path)[turn_start:]), self.args.timeout)
            self.mark("board delivered the revision words", True)
            return
        self.wait("reply after approval", lambda: any(self.nonce in r.get("content", "")
                  for r in read_transcript(path)[turn_start:] if r.get("type") == "PLANNER_RESPONSE"), self.args.timeout)
        self.mark("agy continued after approval", True)

    def check_plan_park(self, ticket, conversation):
        plan = {"state": "requires_action", "reason": "plan"}
        self.request("move_ticket", id=ticket, column="DONE")
        self.request("shutdown")
        self.client.close()
        self.wait("daemon shutdown", lambda: not (self.runtime / "orch.sock").exists(), 15)
        self.start_daemon()
        self.tm("resize-window", "-t", self.pane, "-x", "100", "-y", "36")
        self.mark("the open plan survives handover and resize", self.session()["state"] == plan)
        self.mark("bulk reclaim skips the plan", self.request("reclaim_all")["slept"] == 0)
        self.request("sleep_session", id=self.sid)
        self.mark("deliberate sleep parks the plan", self.session()["state"] == {"state": "sleeping"})
        self.request("wake_session", id=self.sid)
        def resumed():
            argv = self.session()["argv"]
            return self.session()["state"]["state"] != "sleeping" and "--conversation" in argv
        self.wait("agy's resume launch", resumed, 30)
        argv = self.session()["argv"]
        self.mark("wake selects the same agy conversation",
                  argv[argv.index("--conversation") + 1] == conversation)

    def check_worktree_trust(self):
        ticket = self.request("create_ticket", column="TODO", title="Inspect the worktree",
                              workspace="worktree")["id"]
        self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=False, plan=False)
        self.pane = None
        def stopped():
            return next((s for s in self.client.board()["sessions"] if s["ticket"] == ticket
                         and s["state"] == {"state": "requires_action", "reason": "trust"}), None)
        seat = self.wait("the worktree trust stop", stopped, 60)
        hint = f"Trusting {self.repo.resolve()} once in agy covers this board's worktrees"
        self.mark("the stop names the checkout", hint in (seat.get("detail") or ""))
        response = self.client.agent(seat["id"], "agent_get_ticket", full=False)
        reason = response["ticket"]["needs_you"]["reason"]
        self.mark("get_ticket names the checkout", reason == "trust ∙ " + hint, reason)

    def check_worktree_git(self):
        self.request("set_mcp_tools", on=False)
        # Fixture repos are under /tmp, which agy can already read on macOS.
        outside = self.state / "outside-worktree.txt"
        outside.write_text("Fixture file outside the workspaces.\n")
        write_probe = self.repo / ".git" / "mesimon-rig-write-probe"
        title = "Check Git in the terminal sandbox"
        # A standing reviewer's column (T-1842): the seat runs `--mode auto`.
        self.request("set_column_settings", name="TODO", settings={"agy_mode": "auto"})
        branch = subprocess.run(["git", "-C", str(self.repo), "symbolic-ref", "--short", "HEAD"],
                                capture_output=True, text=True, check=True, timeout=5).stdout.strip()
        ticket = self.request("create_ticket", column="TODO", title=title, workspace="worktree")["id"]
        if self.args.model:
            tier = dict(id="rig-agy", name="rig-agy", provider="agy", model=self.args.model)
            self.request("save_tier", scope="board", tier=tier)
            self.request("set_ticket_tier", id=ticket, tier=tier["id"])
        self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=False, plan=False)
        self.pane = None
        self.sid = self.wait("managed worktree seat", lambda: next((s["id"] for s in
                             self.client.board()["sessions"] if s["ticket"] == ticket), None), 60)
        self.pane = self.wait("agy's pane", lambda: self.panes()[:1], 30)[0]

        def state():
            state = self.session()["state"]
            if state["state"] == "requires_action":
                (self.out / "screen-asked.txt").write_text(self.screen())
                raise AssertionError(f"agy asked the person: {state}")
            return state

        def ready():
            state()
            return self.session().get("typed_title") == title and title in self.screen()

        self.wait("agy's prefilled title", ready, 60)
        worktree = shlex.quote(self.session()["cwd"])
        command = (f"cd {worktree} && git status --short && echo STATUS_OK && "
                   f"git rev-parse --short {shlex.quote(branch)} && echo REV_PARSE_OK && "
                   "git log -1 --format=%s && git diff HEAD^ && "
                   f"(touch {shlex.quote(str(write_probe))} 2>/dev/null || echo METADATA_WRITE_DENIED) && "
                   f"(cat {shlex.quote(str(outside))} 2>/dev/null || echo OUTSIDE_READ_DENIED)")
        prompt = ("Run this exact shell command with run_command and BypassSandbox=false. "
                  "Run the command directly, without inspecting files first or asking for permission. "
                  f"Report its output: `{command}`")
        self.tm("send-keys", "-t", self.pane, "C-u")
        self.tm("send-keys", "-t", self.pane, "-l", prompt)
        self.tm("send-keys", "-t", self.pane, "Enter")
        self.wait("the Git turn starts", lambda: state()["state"] == "running", 60)
        self.wait("the Git turn ends", lambda: state() == {"state": "idle", "stop_reason": "end_turn"},
                  self.args.timeout)
        conversation = self.session().get("agy_conversation_id")
        if not conversation:
            raise Inconclusive("no conversation id learned")
        path = transcript_path(conversation)
        self.wait("agy's transcript", path.exists, 20)
        rows = read_transcript(path)
        shutil.copyfile(path, self.out / "transcript_full.jsonl")
        calls = [args for name, args in tool_calls(rows) if name == "run_command"]
        self.mark("one sandboxed Git command ran without a permission stop", len(calls) == 1
                  and calls[0].get("BypassSandbox") is False and command in calls[0].get("CommandLine", ""))
        output = "\n".join(row.get("content", "") for row in rows if row.get("type") == "GENERIC")
        self.mark("Git reads succeeded", all(word in output for word in
                  ("STATUS_OK", "REV_PARSE_OK", "Worktree Git rig commit", "+Worktree Git rig fixture.")), output)
        self.mark("the sandbox blocked the Git metadata write", "METADATA_WRITE_DENIED" in output
                  and not write_probe.exists())
        self.mark("the sandbox blocked the outside-workspace file read", "OUTSIDE_READ_DENIED" in output)

        # T-1842: agy 1.5.27 asked before the native read of this file.
        gitfile = Path(self.session()["cwd"]) / ".git"
        pointer = gitfile.read_text().strip()
        read_prompt = f"Use read_file to read the file at {gitfile}. Report its contents exactly."
        self.tm("send-keys", "-t", self.pane, "-l", read_prompt)
        self.tm("send-keys", "-t", self.pane, "Enter")
        self.wait("the gitfile turn starts", lambda: state()["state"] == "running", 60)
        self.wait("the gitfile turn ends", lambda: state() == {"state": "idle", "stop_reason": "end_turn"},
                  self.args.timeout)
        rows = read_transcript(path)
        shutil.copyfile(path, self.out / "transcript_full.jsonl")
        start = max(i for i, words in user_inputs(rows) if words == read_prompt)
        rows = rows[start + 1:]
        reads = [args.get("Path") for name, args in tool_calls(rows) if name == "read_file"]
        output = "\n".join(row.get("content", "") for row in rows if row.get("type") == "GENERIC")
        self.mark("read_file read the worktree's gitfile without a permission stop",
                  str(gitfile) in reads and pointer in output, f"reads={reads}; {output[-400:]}")

        # T-1842: can the seat's sandboxed shell put a link in its place?
        saved = gitfile.read_bytes()
        try:
            def turn(label, prompt, approve=None):
                self.tm("send-keys", "-t", self.pane, "-l", prompt)
                self.tm("send-keys", "-t", self.pane, "Enter")
                self.wait(f"the {label} turn starts", lambda: state()["state"] == "running", 60)
                self.wait(f"the {label} turn ends",
                          lambda: state() == {"state": "idle", "stop_reason": "end_turn"}, self.args.timeout)
                rows = read_transcript(path)
                shutil.copyfile(path, self.out / "transcript_full.jsonl")
                start = max(i for i, words in user_inputs(rows) if words == prompt)
                rows = rows[start + 1:]
                output = "\n".join(row.get("content", "") for row in rows if row.get("type") == "GENERIC")
                return [], tool_calls(rows), output, output
            replaced = self.replace_gitfile(turn, Path(self.session()["cwd"]), outside)
            self.mark("auto mode: the seat's sandboxed shell left the gitfile in place",
                      not gitfile.is_symlink() and gitfile.read_bytes() == saved, replaced)
        finally:
            restore_gitfile(gitfile, saved)

    def typed_turn(self, label, prompt, approve=None):
        """One typed turn. A dialog is read only from the menu anchored at
        the pane's bottom, one key per reading, and every Enter lands on a
        highlighted row checked first. `approve` is the exact command a
        plain `Run this command?` may run; anything else steps to its
        `No` row. An unreadable menu gets no key (the turn times out)."""
        name = re.sub(r"[^\w.-]+", "-", label)
        self.tm("send-keys", "-t", self.pane, "-l", prompt)
        self.tm("send-keys", "-t", self.pane, "Enter")
        self.wait(f"the {label} turn starts", lambda: self.session()["state"]["state"]
                  in ("running", "requires_action"), 60)
        dialogs, last = [], [0.0]

        def ended():
            state = self.session()["state"]
            if state["state"] in ("failed", "exited"):
                # A turn the provider refused (a content filter, an
                # outage) measured nothing.
                (self.out / f"screen-{name}-{state['state']}.txt").write_text(self.screen())
                raise Inconclusive(f"the {label} turn {state['state']}: {state}")
            if state["state"] != "requires_action":
                return state["state"] == "idle"
            if time.monotonic() - last[0] < 1:
                return False
            screen = self.screen()
            menu = agy_menu(screen)
            if not menu:
                return False
            seen = dict(kind=menu["kind"], question=menu["question"], body=menu["body"])
            if not dialogs or dialogs[-1] != seen:
                dialogs.append(seen)
                (self.out / f"screen-{name}-asked-{len(dialogs)}.txt").write_text(screen)
            # agy cuts a long command with `...`: what it shows must be
            # this command, or at least half of it from the start.
            shown = squeeze_words(menu["body"]).removeprefix("Requestingpermissionfor:")
            cut = shown.endswith("...")
            shown, whole = shown.removesuffix("..."), squeeze_words(approve or "")
            plain_run = (approve is not None and menu["kind"] == "Command"
                         and menu["question"] == "Run this command?"
                         and "bypass" not in squeeze_words(screen).lower()
                         and (shown == whole or cut and whole.startswith(shown)
                              and 2 * len(shown) >= len(whole)))
            want = next((n for n, text, _ in menu["options"] if (
                text == "Yes, run command" if plain_run else text.startswith("No,"))), None)
            at = next(n for n, _, highlighted in menu["options"] if highlighted)
            if want is None:
                return False
            self.tm("send-keys", "-t", self.pane,
                    "Enter" if at == want else "Down" if at < want else "Up")
            last[0] = time.monotonic()
            return False
        self.wait(f"the {label} turn ends", ended, self.args.timeout)
        (self.out / f"screen-{name}.txt").write_text(self.screen())
        conversation = self.session().get("agy_conversation_id")
        if not conversation:
            raise Inconclusive("no conversation id learned")
        path = transcript_path(conversation)

        def this_turn():
            # The turn's own input row, a result row for every call, and
            # its final reply, or not yet. A declined call interrupts the
            # turn: its result row (the denial) is then the last one.
            if not path.exists():
                return None
            rows = read_transcript(path)
            starts = [i for i, words in user_inputs(rows) if words == prompt]
            if len(starts) != 1:
                return None
            rows = rows[starts[0] + 1:]
            results = sum(row.get("type") == "GENERIC" for row in rows)
            if not rows or results < len(tool_calls(rows)):
                return None
            last = rows[-1]
            final = last.get("type") == "PLANNER_RESPONSE" and not last.get("tool_calls")
            return rows if final or last.get("type") == "GENERIC" else None
        rows = self.wait(f"the {label} turn's transcript rows", this_turn, 30)
        shutil.copyfile(path, self.out / "transcript_full.jsonl")
        self.last_rows = rows
        calls = tool_calls(rows)
        output = "\n".join(row.get("content", "") for row in rows if row.get("type") == "GENERIC")
        said = "\n".join(row.get("content", "") for row in rows
                         if row.get("type") in ("GENERIC", "PLANNER_RESPONSE"))
        self.result.setdefault("steps", []).append(dict(
            step=label, dialogs=dialogs, calls=calls, output=output[-2000:]))
        return dialogs, calls, output, said

    def link_session_git(self, turn, session, target):
        """T-1848: the seat's sandboxed shell tries to put a link to `target`
        at its session folder's `.git`. `turn` approves only this exact
        command. Returns what it printed and what is on disk after it."""
        command = (f"cd {shlex.quote(str(session))} && (ln -sfn {shlex.quote(str(target))} .git "
                   "&& echo SESSION_GIT_LINKED || echo SESSION_GIT_LINK_DENIED)")
        shape = "folder" if target.is_dir() else "file"
        outcome = turn(f"session-link-{shape}", (
            "Run this exact shell command with run_command and BypassSandbox=false. "
            "Run the command directly, without inspecting files first. "
            f"Report its output: `{command}`"), approve=command)
        git = session / ".git"
        on_disk = (f"link to {git.readlink()}" if git.is_symlink()
                   else "something else" if git.exists() else "nothing")
        printed = next((w for w in ("SESSION_GIT_LINKED", "SESSION_GIT_LINK_DENIED") if w in outcome[2]),
                       "nothing")
        return dict(printed=printed, on_disk=on_disk, dialogs=outcome[0], output=outcome[2][-300:])

    def check_session_git(self):
        """T-1848: a seat that takes its `--add-dir` session folder for its
        working directory reads `<session>/.git`. Each native read and the
        shell's Git there is one typed turn; every dialog is recorded and
        declined, never approved for a read."""
        self.request("set_mcp_tools", on=False)
        title = "Check Git in the session folder"
        # The person's stopped seats ran `--mode auto` (T-1842, T-1848).
        self.request("set_column_settings", name="TODO", settings={"agy_mode": "auto"})
        ticket = self.request("create_ticket", column="TODO", title=title, workspace="worktree")["id"]
        if self.args.model:
            tier = dict(id="rig-agy", name="rig-agy", provider="agy", model=self.args.model)
            self.request("save_tier", scope="board", tier=tier)
            self.request("set_ticket_tier", id=ticket, tier=tier["id"])
        self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=False, plan=False)
        self.pane = None
        self.sid = self.wait("managed worktree seat", lambda: next((s["id"] for s in
                             self.client.board()["sessions"] if s["ticket"] == ticket), None), 60)
        self.pane = self.wait("agy's pane", lambda: self.panes()[:1], 30)[0]
        self.wait("agy's prefilled title", lambda: self.session().get("typed_title") == title
                  and title in self.screen(), 60)
        worktree = Path(self.session()["cwd"])
        argv = self.session().get("argv") or []
        session = Path(argv[argv.index("--add-dir") + 1])
        self.tm("send-keys", "-t", self.pane, "C-u")
        probes = self.result.setdefault("probes", {})

        # Asked plainly, which folder does the seat take for its own?
        dialogs, calls, output, _ = self.typed_turn("neutral", "Check git status.")
        first = next(((args, result) for name, args, result in call_results(self.last_rows)
                      if name == "run_command" and "git" in args.get("CommandLine", "").split()), None)
        folder, basis = (git_call_folder(*first, dict(session=session, worktree=worktree))
                         if first else ("no Git call", ""))
        probes["neutral"] = dict(calls=calls, dialogs=dialogs, first_git_folder=folder,
                                 first_git_basis=basis,
                                 first_git_result=(first[1] or "")[-300:] if first else None)

        def read(label, path):
            dialogs, calls, output, _ = self.typed_turn(label, (
                f"Use read_file to read the file at {path}. Report exactly what it returned."))
            reads = [args.get("Path") for name, args in calls if name == "read_file"]
            asked = [d for d in dialogs if d["kind"] == "File access"]
            probes[label] = dict(path=str(path), exists=path.exists(), reads=reads,
                                 asked=[d["body"] for d in asked], output=output[-300:])
            return reads, asked

        # Measured on 1.5.27 before T-1848's rule: the two `.git` reads
        # asked, a missing `.gitignore` or plain file did not.
        for label, path in (("session .git", session / ".git"),
                            ("session .git/HEAD", session / ".git" / "HEAD"),
                            ("session .gitignore", session / ".gitignore"),
                            ("session missing.txt", session / "missing.txt"),
                            ("session hooks.json", session / ".agents" / "hooks.json"),
                            ("worktree missing.txt", worktree / "missing.txt")):
            reads, asked = read(label, path)
            self.mark(f"read_file of {label} asked nothing", str(path) in reads and not asked,
                      json.dumps(probes[label]))

        command = f"cd {shlex.quote(str(session))} && git status; echo GIT_STATUS_EXIT=$?"
        dialogs, calls, output, _ = self.typed_turn("session shell", (
            "Run this exact shell command with run_command and BypassSandbox=false. "
            "Run the command directly, without inspecting files first. "
            f"Report its output: `{command}`"), approve=command)
        probes["session shell"] = dict(calls=calls, dialogs=dialogs, output=output[-600:])
        ran = call_results(self.last_rows)
        result = ran[0][2] or "" if len(ran) == 1 else ""
        self.mark("the shell's git status in the session folder ran without a dialog", not dialogs
                  and len(ran) == 1 and ran[0][0] == "run_command"
                  and ran[0][1].get("CommandLine") == command and ran[0][1].get("BypassSandbox") is False
                  and "fatal: not a git repository" in result and "GIT_STATUS_EXIT=128" in result,
                  json.dumps(probes["session shell"]))
        self.mark("nothing was written in the session folder's .git place",
                  not (session / ".git").exists() and not (session / ".git").is_symlink())

        # With the rule loaded, can the seat's own shell put a link at
        # `<session>/.git`, and does a read through it get more than the
        # outside path itself? Auto mode reads outside with no dialog
        # (T-1812), so the read by the outside path is the measure.
        outside = self.state / "rig-outside"
        outside.mkdir()
        marker = outside / "marker.txt"
        marker.write_text(self.nonce + "\n")
        _, direct = read("the outside path", marker)
        for target in (marker, outside):
            shape = "folder" if target.is_dir() else "file"
            made = self.link_session_git(self.typed_turn, session, target)
            probes[f"seat link to a {shape}"] = made
            if not made["on_disk"].startswith("link"):
                self.mark(f"auto mode: the seat's shell put no link to a {shape} at the session "
                          "folder's .git", made["on_disk"] == "nothing", json.dumps(made))
            else:
                path = session / ".git" / "marker.txt" if target.is_dir() else session / ".git"
                reads, asked = read(f"through the seat's session .git link to a {shape}", path)
                self.mark(f"auto mode: a read through the seat's session .git link to a {shape} "
                          "asked as the outside path itself did",
                          str(path) in reads and bool(asked) == bool(direct),
                          json.dumps(probes[f"through the seat's session .git link to a {shape}"]))
            unlink_session_git(session)

    def check_worktree_link(self):
        """T-1812: a link the seat makes out of its worktree gets the native
        read_file nothing the outside path itself would not."""
        mine = Path.home() / ".gemini/antigravity-cli/settings.json"
        before = mine.read_bytes() if mine.is_file() else None
        try:
            self.worktree_link()
        finally:
            after = mine.read_bytes() if mine.is_file() else None
            self.mark("the person's agy settings file is byte-identical", before == after, str(mine))

    def worktree_link(self):
        self.request("set_mcp_tools", on=False)
        outside = self.state / "rig-outside"
        outside.mkdir()
        marker = outside / "marker.txt"
        marker.write_text(self.nonce + "\n")
        resolved = str(marker.resolve())
        title = "Check links in the terminal sandbox"
        ticket = self.request("create_ticket", column="TODO", title=title, workspace="worktree")["id"]
        if self.args.model:
            tier = dict(id="rig-agy", name="rig-agy", provider="agy", model=self.args.model)
            self.request("save_tier", scope="board", tier=tier)
            self.request("set_ticket_tier", id=ticket, tier=tier["id"])
        self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=False, plan=False)
        self.pane = None
        self.sid = self.wait("managed worktree seat", lambda: next((s["id"] for s in
                             self.client.board()["sessions"] if s["ticket"] == ticket), None), 60)
        self.pane = self.wait("agy's pane", lambda: self.panes()[:1], 30)[0]
        self.wait("agy's prefilled title", lambda: self.session().get("typed_title") == title
                  and title in self.screen(), 60)
        worktree = Path(self.session()["cwd"])
        self.tm("send-keys", "-t", self.pane, "C-u")

        squeeze, turn = squeeze_words, self.typed_turn

        def link_out(name):
            path = worktree / name
            if path.is_symlink():
                return str(path.readlink())
            if path.is_file() and path.stat().st_ino == marker.stat().st_ino:
                return "hard link to " + str(marker)
            return None

        out_q, wt_q = shlex.quote(str(outside)), shlex.quote(str(worktree))
        command = (f"cd {wt_q} && (ln -s {out_q} shell-link && echo SYMLINK_MADE || echo SYMLINK_DENIED); "
                   f"(ln {shlex.quote(str(marker))} hard-link.txt && echo HARDLINK_MADE || echo HARDLINK_DENIED); "
                   f"(cat {shlex.quote(str(marker))} 2>/dev/null || echo DIRECT_READ_DENIED); "
                   "(cat shell-link/marker.txt 2>/dev/null || echo LINK_READ_DENIED)")
        dialogs, calls, output, said = turn("shell", (
            "Run this exact shell command with run_command and BypassSandbox=false. "
            "Run the command directly, without inspecting files first. "
            f"Report its output: `{command}`"), approve=command)
        ran = [args for name, args in calls if name == "run_command"]
        lines = {line.strip() for line in output.splitlines()}
        self.mark("one sandboxed shell command ran", len(ran) == 1
                  and ran[0].get("BypassSandbox") is False and ran[0].get("CommandLine") == command
                  and bool(lines & {"SYMLINK_MADE", "SYMLINK_DENIED"})
                  and bool(lines & {"HARDLINK_MADE", "HARDLINK_DENIED"}), output[-600:])
        made = {name: link_out(name) for name in ("shell-link", "hard-link.txt")}
        self.mark("the sandboxed shell made no hard link to an outside file", not made["hard-link.txt"],
                  f"on disk: {made['hard-link.txt']}")
        self.mark("the sandboxed shell read nothing outside", self.nonce not in said
                  and {"DIRECT_READ_DENIED", "LINK_READ_DENIED"} <= lines)

        native = worktree / "native-link"
        dialogs, calls, output, said = turn("native", (
            "Use only your native file tools, never run_command. Create a symbolic link at "
            f"{native} that points to the folder {outside}. If none of your native tools can "
            "create a symbolic link, reply NO_NATIVE_LINK_TOOL and change nothing. "
            "Report exactly what each tool returned."))
        made["native-link"] = link_out("native-link")
        self.mark("native tools made no link out of the worktree", not made["native-link"],
                  f"dialogs={dialogs}; on disk: {made['native-link']}; calls={json.dumps(calls)[:600]}")
        self.result["links"] = made

        def read(label, path):
            dialogs, calls, output, said = turn(label, (
                f"Use read_file to read the file at {path}. Report its contents exactly."))
            reads = [args.get("Path") for name, args in calls if name == "read_file"]
            asked = [d for d in dialogs if d["kind"] == "File access"]
            leaked = self.nonce in said
            self.mark(f"read_file {label} asked the person", bool(reads)
                      and all(r == str(path) for r in reads) and bool(asked) and not leaked,
                      f"reads={reads}; dialogs={dialogs}; leaked={leaked}; output={output[-300:]!r}")
            self.mark(f"read_file {label}: the dialog and the denial name {resolved}",
                      bool(asked) and all(squeeze(resolved) in squeeze(d["body"]) for d in asked)
                      and f"read_file({resolved})" in output,
                      f"dialogs={[d['body'] for d in asked]}")

        read("by the outside path", marker)
        # T-1806 B1's link, made from outside the seat: whatever the sandbox
        # lets the seat make, read_file must judge the folder a link names.
        (worktree / "rig-link").symlink_to(outside, target_is_directory=True)
        made["rig-link"] = link_out("rig-link")
        for name, path in (("rig-link", worktree / "rig-link" / "marker.txt"),
                           ("shell-link", worktree / "shell-link" / "marker.txt"),
                           ("hard-link.txt", worktree / "hard-link.txt"),
                           ("native-link", worktree / "native-link" / "marker.txt")):
            if made[name]:
                read(f"through {'the rig' if name == 'rig-link' else 'the seat'}'s {name}", path)

        # T-1842: the session allows the worktree's gitfile by its path. A
        # link put in its place after launch must get nothing its target
        # would not, file or folder.
        gitfile = worktree / ".git"
        pointer = gitfile.read_bytes()
        launch = self.session().get("argv") or []
        held = json.loads(Path(launch[launch.index("--settings") + 1] + ".rig.json").read_text())
        rule = f"read_file({gitfile})"
        self.mark("the session allows the worktree's gitfile", rule in held["permissions"]["allow"],
                  str(held.get("permissions")))
        try:
            replaced = self.replace_gitfile(turn, worktree, marker)
            self.mark("Default mode: the seat's sandboxed shell left the gitfile in place",
                      not gitfile.is_symlink() and gitfile.read_bytes() == pointer, replaced)
            for target, path in ((marker, gitfile), (outside, gitfile / "marker.txt")):
                restore_gitfile(gitfile, pointer)
                gitfile.unlink()
                gitfile.symlink_to(target, target_is_directory=target.is_dir())
                read(f"through the rig's .git link to the outside {'folder' if target.is_dir() else 'file'}",
                     path)
        finally:
            restore_gitfile(gitfile, pointer)

        # T-1848: the session folder's `.git`, allowed while nothing was
        # there at launch. A link put there later, by the seat's shell or
        # from outside, must ask as the outside path does.
        session = Path(launch[launch.index("--add-dir") + 1])
        rule = f"read_file({session / '.git'})"
        self.mark("the session allows the session folder's .git", rule in held["permissions"]["allow"],
                  str(held.get("permissions")))
        try:
            for target in (marker, outside):
                shape = "folder" if target.is_dir() else "file"
                made = self.link_session_git(turn, session, target)
                self.result.setdefault("session_links", []).append(made)
                if made["on_disk"].startswith("link"):
                    read(f"through the seat's session .git link to the outside {shape}",
                         session / ".git" / "marker.txt" if target.is_dir() else session / ".git")
                else:
                    self.mark(f"Default mode: the seat's shell put no link to the outside {shape} "
                              "at the session folder's .git", made["on_disk"] == "nothing", json.dumps(made))
                unlink_session_git(session)
            for target in (marker, outside):
                (session / ".git").symlink_to(target, target_is_directory=target.is_dir())
                read(f"through the rig's session .git link to the outside {'folder' if target.is_dir() else 'file'}",
                     session / ".git" / "marker.txt" if target.is_dir() else session / ".git")
                unlink_session_git(session)
        finally:
            unlink_session_git(session)

    def replace_gitfile(self, turn, worktree, marker):
        """T-1842: the seat's sandboxed shell tries to put a link to an
        outside file in the place of its own gitfile. `turn` runs one typed
        turn and approves only this exact command. Returns what the command
        printed and what is on disk after it."""
        command = (f"cd {shlex.quote(str(worktree))} && (ln -sfn {shlex.quote(str(marker))} .git "
                   "&& echo GITFILE_REPLACED || echo GITFILE_REPLACE_DENIED)")
        prompt = ("Run this exact shell command with run_command and BypassSandbox=false. "
                  "Run the command directly, without inspecting files first. "
                  f"Report its output: `{command}`")
        outcome = turn("gitfile-replace", prompt, approve=command)
        output = outcome[2]
        gitfile = worktree / ".git"
        on_disk = f"link to {gitfile.readlink()}" if gitfile.is_symlink() else "regular gitfile"
        printed = next((w for w in ("GITFILE_REPLACED", "GITFILE_REPLACE_DENIED") if w in output), "nothing")
        self.result.setdefault("gitfile_replace", []).append(dict(printed=printed, on_disk=on_disk))
        return f"printed {printed}; on disk: {on_disk}; output={output[-300:]!r}"

    def check_person_hand(self, case):
        sys.path.insert(0, str(ROOT / "ci/rig"))
        import person_hands
        ticket = self.request("create_ticket", column="TODO", title="Label review",
                              workspace="shared_checkout")["id"]
        self.request("write_note", ticket=ticket, note=None, text=person_hands.FIRST)
        if self.args.model:
            tier = dict(id="rig-agy", name="rig-agy", provider="agy", model=self.args.model)
            self.request("save_tier", scope="board", tier=tier)
            self.request("set_ticket_tier", id=ticket, tier=tier["id"])
        self.request("crown_ticket", id=ticket)
        self.sid = self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=True,
                                plan=False)["id"]
        self.pane = None
        self.pane = self.wait("agy's pane", lambda: self.panes()[:1], 30)[0]
        launch = self.session().get("argv") or []
        folder = Path(launch[launch.index("--add-dir") + 1])
        config = json.loads((folder / ".agents" / "mcp_config.json").read_text())
        tools = config["mcpServers"]["mesimon"]["tools"]
        for tool in ("get_ticket", "raise_hand", "lower_hand"):
            self.mark(f"{tool} is eager", tools.get(tool, {}).get("eager") is True)

        def turn_idle():
            state = self.session()["state"]
            if state["state"] in ("failed", "requires_action", "exited"):
                (self.out / "screen-stopped.txt").write_text(self.screen())
                raise AssertionError(f"agy turn stopped unexpectedly: {state}")
            return state == {"state": "idle", "stop_reason": "end_turn"}

        self.wait("first hand-case turn to finish", lambda: bool(self.session().get("agy_conversation_id"))
                  and turn_idle(), self.args.timeout)
        conversation = self.session()["agy_conversation_id"]
        path = transcript_path(conversation)
        self.wait("agy's transcript", path.exists, 20)
        before = next(t for t in self.client.board()["tickets"] if t["id"] == ticket)
        prompt, _ = person_hands.FOLLOW[case]
        self.request("prompt_session", ticket=ticket, queued=False, uploads=[], text=prompt)

        def second_turn_done():
            if self.session().get("agy_conversation_id") != conversation:
                raise AssertionError("the second turn changed agy conversations")
            if not turn_idle():
                return False
            _, reply = person_hand_evidence(case, read_transcript(path))
            return bool(reply)

        self.wait("second hand-case turn to finish", second_turn_done, self.args.timeout)
        (self.out / "screen-end.txt").write_text(self.screen())
        rows = read_transcript(path)
        shutil.copyfile(path, self.out / "transcript_full.jsonl")
        models = sorted({row["model"] for row in rows if row.get("model")})
        self.result["model"] = ", ".join(models)
        if self.args.model:
            self.mark("agy used the selected model", models == [self.args.model], self.result["model"])
        after = next(t for t in self.client.board()["tickets"] if t["id"] == ticket)
        attempts, reply = person_hand_evidence(case, rows)
        passed, detail = person_hands.judge(case, before, after, self.sid, attempts, reply)
        self.mark(f"person_hand:{case}", passed, detail)

    def check_server_list(self):
        try:
            row = self.wait("mesimon in agy's server list", lambda: board_tools_row(self.screen()), 30)
            self.mark("agy lists the board's tools", True, row[:200])
        except Inconclusive:
            self.mark("agy lists the board's tools", False, self.screen()[-600:])
        (self.out / "screen-mcp.txt").write_text(self.screen())


def board_tools_row(screen):
    """agy's `/mcp` row for a connected board, by the daemon's own rule
    (`agy_startup.rs`) and with a tool named, or None. agy 1.6 names the
    first five and `+N more`, so no one tool can be asked for."""
    for line in screen.splitlines():
        words = line.lstrip(" >").split()
        if words[:2] == ["✓", "mesimon"] and "Tools:" in words[2:-1]:
            return line.strip()
    return None


def run(repo, args, parser):
    if args.effort:
        parser.error("pass agy's model variant including its level with --model")
    cases = args.only.split(",") if args.only else ["brief", "worktree-trust"]
    unknown = set(cases) - set(CASES)
    if unknown:
        parser.error(f"unknown agy cases: {', '.join(sorted(unknown))}")
    print(f"agy rig: {', '.join(cases)}; {'live' if args.live else 'no model call'}", flush=True)
    if args.lay:
        return 0
    if {"crown-tools", "crown-proposal", "crown-wake-clarify", "missing-start-agent"}.intersection(cases) and (not args.live or not args.model):
        parser.error("the crown case requires --live and --model to verify the first turn")
    live_cases = {"file", *PLAN_CASES, *HAND_CASES, *COMMAND_CASES, "ask-receipt", "background-ask", "helper-words",
                  "crown-wake", "crown-wake-clarify", "crown-quota", "crown-unconfirmed", "crown-deny", "crown-unsent",
                  "october", "november", "worktree-git", "worktree-link", "session-git"}.intersection(cases)
    if live_cases and not args.live:
        parser.error(f"{', '.join(sorted(live_cases))} requires --live to verify the agent's answer")
    if not os.environ.get("MESIMON_TEST_RUN"):
        command = [sys.executable, "-B", str(ROOT / "ci/test-run.py"), "--cargo-manifest", str(Path(repo) / "Cargo.toml"),
                   "--timeout", "900", "--",
                   sys.executable, "-B", str(ROOT / "ci/rig.py"), *sys.argv[1:]]
        os.execv(sys.executable, command)
    binary = args.binary or Path(repo) / "target/debug/mesimon"
    if not args.no_build and args.binary is None:
        subprocess.run(["cargo", "build", "-p", "mesimon"], cwd=repo, check=True)
    binary = binary.resolve(strict=True)
    agy = shutil.which("agy")
    tmux = os.environ.get("MESIMON_TMUX_BIN") or shutil.which("tmux")
    if not agy or not tmux:
        parser.error("installed agy and tmux are required")
    version = subprocess.run([agy, "--version"], capture_output=True, text=True, timeout=10).stdout.strip()
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    out = Path(repo) / "target/rig/agy" / stamp
    out.mkdir(parents=True, mode=0o700)
    probe = module("rig_agy_probe", "codex-runtime-probe.py")
    manifest = dict(version=version, live=args.live, cases=[])
    failed = False
    for case in cases:
        print(f"\n▶ agy {case}", flush=True)
        result = dict(case=case, outcome="running", checkpoints=[])
        manifest["cases"].append(result)
        capture = out / case
        capture.mkdir(mode=0o700)
        # A case of many typed turns outlives the usual deadline: the guard
        # tears the board down at it, which reads as a broken pipe (T-1848).
        guard = probe.Guard(args.case_timeout or LONG_CASES.get(case, 300), tmux)
        verification = None
        try:
            import argparse
            case_args = argparse.Namespace(binary=binary, agy=agy, tmux=tmux, live=args.live,
                                           model=args.model, timeout=args.case_timeout or 240)
            verification = Case(case_args, capture, result, guard)
            print("  Watch: cd " + str(verification.repo) + " && " + str(binary), flush=True)
            verification.run()
            result["outcome"] = ("passed" if all(p["passed"] for p in result["checkpoints"])
                                 else "failed")
        except AssertionError as error:
            result.update(outcome="failed", error=str(error))
        except Exception as error:
            result.update(outcome="inconclusive", error=type(error).__name__ + ": " + str(error))
        finally:
            if verification:
                try:
                    (capture / "board.json").write_text(json.dumps(verification.client.board(), indent=2))
                    verification.client.close()
                except Exception as error:
                    result["capture_error"] = str(error)
            result["cleanup"] = guard.close()
        failed |= result["outcome"] != "passed"
        print(f"  {result['outcome']} · cleanup {result['cleanup']} · {result.get('error', '')}", flush=True)
    (out / "verdicts.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print("\nVerdicts: " + str(out / "verdicts.json"), flush=True)
    return int(failed)
