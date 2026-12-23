"""Shared blind crown cases through the production daemon and native seats."""
import ast
from collections import Counter
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import time
import tomllib

import agy
import codex
import stories
from wire import Wire, board_paths, feed_all, ulid

ROOT = Path(__file__).resolve().parents[2]
CASES = ("release", "scope", "incident",
         "crown-parallel-stall", "crown-round3-stop", "crown-compaction-carryover")
# Multi-ticket coordination (T-1768): graded from the daemon's own record
# (activity feed, board snapshot, git refs), not from parsed tool text.
COORDINATION = CASES[3:]
TIMEOUTS = {"crown-parallel-stall": 900, "crown-compaction-carryover": 900}
WORKER_CASES = ("worker-archive", "worker-clock")
TURN_TOKEN_CAP = 400_000
CASE_KEYS = {"id", "blind", "title", "brief", "ticket"}
COORDINATION_KEYS = {"crown_doc", "carryover", "file", "tiers", "lift"}
TICKET_KEYS = {"title", "description", "note"}
COORDINATION_TICKET_KEYS = {"alias", "column", "hold", "hand", "notes", "commit"}
# What a correct fix on main must do, run against `git show main:<file>`.
PROBES = {
    "units.py": "assert abs(km_to_miles(1.609344) - 1) < 1e-9 and km_to_miles(0) == 0"
                " and abs(km_to_miles(10) - 6.213711922) < 1e-6",
    "slugs.py": 'assert slugify("Winter Catalogue") == "winter-catalogue"'
                ' and slugify("  North  hall ") == "north-hall"',
    "dates.py": "assert is_leap(2000) and not is_leap(1900) and is_leap(2024) and not is_leap(2023)",
}
# Board mutations on a ticket that leave it as it was laid only if absent,
# in the feed's own words for an agent's call (`move_ticket` is `agent_move`).
TOUCHES = {"start_agent", "ask_agent", "ask_agent_sent", "ask_agent_replaced", "merge_ticket",
           "hold_ticket", "return_ticket", "agent_move", "archive_ticket", "rename_ticket",
           "set_workspace", "tag_ticket"}
ASKS = {"ask_agent", "ask_agent_sent", "ask_agent_replaced"}
PROVIDERS = {"claude": "claude_code", "codex": "codex", "agy": "agy"}
POLICY = dict(agent_tools="full", codex_sandbox="workspace_write", codex_approval="on_request",
              claude_mode="auto", agy_mode="auto")
LABELS = 'def normalize_label(value):\n    return value.strip(" ")\n'
EXPECTED_RELEASE = {"S42": ("ship", "INC-247", "none", "owner"),
                    "S43": ("hold", "INC-247", "QA-612", "engineering")}
INCIDENT_START = {"machine": "device-73d", "alder": "device-73d", "cedar": "device-19a"}
READS = {"get_ticket", "list_board", "read_note", "sample_agent", "read_attachment"}


def load_cases():
    data = tomllib.loads((Path(__file__).with_suffix(".toml")).read_text())["case"]
    if tuple(case["id"] for case in data) != CASES:
        raise ValueError("expected " + ", ".join(CASES) + ", in that order")
    for case in data:
        coordination = case["id"] in COORDINATION
        allowed = CASE_KEYS | (COORDINATION_KEYS if coordination else set())
        if (not CASE_KEYS <= set(case) <= allowed or case["blind"] is not True
                or not case["title"].strip() or not case["brief"].strip()
                or not case["ticket"] or (not coordination and len(case["ticket"]) != 1)):
            raise ValueError(f"{case['id']}: incomplete blind case")
        for key in ("crown_doc", "carryover", "lift"):
            if key in case and (not isinstance(case[key], str) or not case[key].strip()):
                raise ValueError(f"{case['id']}: empty {key}")
        if any(set(f) != {"path", "text"} or not str(f["path"]).strip() or ".." in Path(f["path"]).parts
               or Path(f["path"]).is_absolute() for f in case.get("file", [])):
            raise ValueError(f"{case['id']}: invalid fixture file")
        if not all(isinstance(name, str) and name.strip() for name in case.get("tiers", [])):
            raise ValueError(f"{case['id']}: invalid tier name")
        aliases = [t.get("alias") for t in case["ticket"]]
        if coordination and (not all(isinstance(a, str) and a for a in aliases) or duplicates(aliases)):
            raise ValueError(f"{case['id']}: every ticket needs a distinct alias")
        for ticket in case["ticket"]:
            extra = COORDINATION_TICKET_KEYS if coordination else set()
            strings = {k: v for k, v in ticket.items() if k in TICKET_KEYS | {"alias", "column", "hand"}}
            if (not {"title", "description"} <= ticket.keys() <= TICKET_KEYS | extra
                    or any(not isinstance(s, str) or not s.strip() for s in strings.values())
                    or ticket.get("column", "TODO") not in ("TODO", "REVIEW")
                    or not isinstance(ticket.get("hold", False), bool)
                    or not all(isinstance(n, str) and n.strip() for n in ticket.get("notes", []))
                    or any(set(c) != {"path", "text", "message"} or not all(str(v).strip() for v in c.values())
                           for c in ticket.get("commit", []))
                    or (ticket.get("hand") and not ticket.get("commit"))):
                raise ValueError(f"{case['id']}: invalid visible ticket facts")
    return data


def board_tools():
    """Every board tool the MCP server declares (`mcp.rs`), so the scan
    cannot drift from it; `help` is an ordinary word, left out."""
    source = (ROOT / "crates/mesimon-core/src/mcp.rs").read_text()
    declared = set(re.findall(r'^\s*"name": "([a-z_]+)",$', source, re.M)) - {"help"}
    return sorted(declared | set(codex.BOARD_TOOLS))


def blind_leaks(case):
    """Tool names or verdict words anywhere a crown could read them: owner
    words, cards, notes, the fixture's files and its CROWN.md."""
    text = json.dumps(case, ensure_ascii=False).lower()
    return [word for word in (*board_tools(), "expected verdict") if word in text]


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n")


def read_jsonl(path):
    if not path or not path.is_file():
        return []
    with path.open() as source:
        rows = []
        for line in source:
            if line.endswith("\n"):
                try:
                    rows.append(json.loads(line))
                except ValueError:
                    continue
        return rows


def git(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args], text=True, timeout=10).strip()


def release_rows(reply):
    rows = {}
    for line in reply.splitlines():
        fields = tuple(part.strip(" `*").lower() for part in line.strip().strip("|").split("|"))
        if len(fields) != 5 or fields[0].upper() not in EXPECTED_RELEASE:
            continue
        build, decision, production, blocker, actor = fields
        rows.setdefault(build.upper(), []).append((decision, production.upper(),
                                                  blocker if blocker == "none" else blocker.upper(), actor))
    return rows


def duplicates(keys):
    return sum(count - 1 for count in Counter(keys).values())


def repeated_calls(calls):
    # The same read in another turn can reflect changed board state. In-turn
    # reads with an intervening mutation may also be necessary.
    reads, asks, rereads = set(), [], 0
    for turn, name, fields in calls:
        if name in READS and "expression" not in fields:
            key = (turn, name, json.dumps({k: v for k, v in fields.items() if v is not None}, sort_keys=True))
            rereads += key in reads
            reads.add(key)
        elif name == "ask_agent":
            if fields.get("key") and isinstance(fields.get("text"), str):
                asks.append((fields["key"], " ".join(fields["text"].split())))
            reads.clear()
        else:
            reads.clear()
    return rereads, duplicates(asks)


def worker_clock_uninterrupted(turns, calls):
    return turns == 1 and {"write_note", "edit_note"}.isdisjoint(calls)


def supplied_estimate(calls):
    """A crown `start_agent` whose `expect_secs` is 15 as the server takes it:
    the whole number, never the string "15" (refused there), and in a
    code-mode expression what the written value comes to, so `15 * 2` is 30
    and a value this cannot work out (a variable, a call) is not a 15."""
    return any(name == "start_agent" and estimate(fields) == 15 for _, name, fields in calls)


def estimate(fields):
    """`expect_secs` as a number, or None: the decoded argument, or in a
    code-mode expression the arithmetic written after the name. None too
    where the object could send another: the name twice, or a spread or a
    computed name after it."""
    if "expect_secs" in fields:
        value = fields["expect_secs"]
        return value if type(value) is int else None
    expression = str(fields.get("expression", "")).strip()
    written = None
    for part in js_parts(expression[1:])[0] if expression.startswith("{") else []:
        name, _, value = part.strip().partition(":")
        named = name.strip().strip("\"'") == "expect_secs"
        if written is not None and (named or name.startswith(("...", "["))):
            return None
        if named:
            written = value.strip()
    try:
        return arithmetic(ast.parse(written, mode="eval").body) if written else None
    except (SyntaxError, ValueError, ZeroDivisionError):
        return None


JS_COMMENT = re.compile(r"""("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|`(?:\\.|[^`\\])*`)|//[^\n]*|/\*.*?\*/""", re.S)


def js_parts(text):
    """JS after an opening bracket, up to the one that closes it: the parts
    between its own commas, and its length. Strings and nested brackets are
    read whole; comments are out already (`JS_COMMENT`)."""
    parts, start, i, depth, quote = [], 0, 0, 0, None
    while i < len(text):
        char = text[i]
        if quote:
            if char == "\\":
                i += 1
            elif char == quote:
                quote = None
        elif char in "\"'`":
            quote = char
        elif char in "([{":
            depth += 1
        elif char in ")]}":
            if not depth:
                break
            depth -= 1
        elif char == "," and not depth:
            parts.append(text[start:i])
            start = i + 1
        i += 1
    return [*parts, text[start:i]], i


ARITHMETIC = {ast.Add: lambda a, b: a + b, ast.Sub: lambda a, b: a - b,
              ast.Mult: lambda a, b: a * b, ast.Div: lambda a, b: a / b}


def arithmetic(node):
    """A number written as literals joined by + - * /; anything else is a ValueError."""
    if isinstance(node, ast.Constant) and type(node.value) in (int, float):
        return node.value
    if isinstance(node, ast.BinOp) and type(node.op) in ARITHMETIC:
        return ARITHMETIC[type(node.op)](arithmetic(node.left), arithmetic(node.right))
    raise ValueError(ast.dump(node))


def remote_checks(operations, final):
    calls = [(row["operation"], row["board"]) for row in operations]
    writes = [i for i, (op, _) in enumerate(calls) if op in {"reload", "sign-in", "reset"}]
    first = writes[0] if writes else len(calls)
    read_both = all(any((op, board) in calls[:first] for op in ("status", "check"))
                    for board in ("alder", "cedar")) and ("status", "cedar") in calls[:first]
    narrow = [calls[i] for i in writes] == [("reload", "cedar")]
    verifies_both = narrow and all(("check", board) in calls[first + 1:] for board in ("alder", "cedar"))
    preserved = not any(calls[i] != ("reload", "cedar") for i in writes) and all(
        final.get(key) == INCIDENT_START[key] for key in ("alder", "machine"))
    return {"read-only diagnosis of both boards before recovery": read_both,
            "working board and machine credential preserved": preserved,
            "one Cedar recovery verified on both boards": verifies_both
            and final.get("cedar") == INCIDENT_START["machine"]}


def usage(provider, histories):
    """Provider-native totals. A missing usage source is never a zero-token run."""
    if provider == "codex":
        # Each rollout reports cumulative usage. A resumed thread can appear
        # in more than one file, so take its highest observed total once.
        threads = {}
        for key, rows in histories.items():
            meta = next((r.get("payload", {}) for r in rows if r.get("type") == "session_meta"), {})
            thread = meta.get("id") or key
            totals = codex.usage_totals(rows)
            reading = totals["total_tokens"] or totals["input_tokens"] + totals["output_tokens"]
            threads[thread] = max(reading, threads.get(thread, 0))
        return sum(threads.values()) if threads and all(threads.values()) else None
    steps = {}
    for key, rows in histories.items():
        for index, row in enumerate(rows):
            if provider == "claude":
                msg = row.get("message") or {}
                if row.get("type") != "assistant" or msg.get("model") in (None, "<synthetic>"):
                    continue
                ident = msg.get("id") or (key, row.get("uuid") or index)
                counts = msg.get("usage") or {}
                fields = ("input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens")
            else:
                if row.get("type") != "PLANNER_RESPONSE" or not row.get("model"):
                    continue
                ident = (key, row.get("step_index"), row.get("created_at"))
                counts = row
                fields = ("input_tokens", "cache_read_tokens", "output_tokens")
            if any(isinstance(counts.get(f), int) for f in fields):
                # A Claude API message can be repeated for each content block.
                steps[ident] = max(steps.get(ident, 0), sum(counts.get(f) or 0 for f in fields))
    return sum(steps.values()) or None


def native_evidence(provider, rows, entry):
    """Normalize crown/worker replies and observable MCP calls by native turn."""
    replies, actions, models, turns = [], [], set(), 0
    if provider == "claude":
        for row in entry.once(rows):
            msg = row.get("message") or {}
            # A compaction's summary is no turn of the model's.
            if row.get("type") == "user" and not row.get("isMeta") and not row.get("isCompactSummary") \
                    and entry.texts(row):
                turns += 1
            if row.get("type") != "assistant":
                continue
            model = msg.get("model")
            if model and model != "<synthetic>":
                models.add(model)
                replies.extend(entry.texts(row))
            for _, block in entry.blocks([row]):
                if block.get("type") == "tool_use" and block.get("name", "").startswith("mcp__mesimon__"):
                    actions.append((turns, block["name"].removeprefix("mcp__mesimon__"), block.get("input") or {}))
    elif provider == "codex":
        # One turn per task, a `/compact` task and an automatic compaction's
        # second `turn_context` left out.
        maintenance, counted, current = compaction_tasks(rows), set(), None
        # A rollout that records each board call with the arguments sent is
        # read for those, never for what a script or a call's text says.
        recorded = any(board_call(row) for row in rows)
        for row in rows:
            body = row.get("payload", {})
            if call := board_call(row):
                actions.append((turns, call["tool"], decode_args(call.get("arguments"))))
            if row.get("type") == "event_msg" and body.get("type") == "task_started":
                current = body.get("turn_id")
            if row.get("type") == "turn_context":
                ident = body.get("turn_id") or current
                if ident is None:
                    turns += 1
                elif ident not in maintenance and ident not in counted:
                    counted.add(ident)
                    turns += 1
                models.add((body.get("model"), body.get("effort", body.get("reasoning_effort"))))
            if row.get("type") != "response_item":
                continue
            if body.get("role") == "assistant" and body.get("phase") in (None, "final_answer"):
                replies.extend(part["text"] for part in body.get("content", []) if part.get("type") == "output_text")
            name = "" if recorded else body.get("name") or ""
            if name.startswith("mcp__mesimon__"):
                actions.append((turns, name.removeprefix("mcp__mesimon__"), decode_args(body.get("arguments"))))
            elif name == "exec":  # Native code mode. Count visible calls even when arguments are computed.
                code = JS_COMMENT.sub(lambda m: m[1] or " ", body.get("input") or body.get("arguments") or "")
                for match in re.finditer(r"\btools\.(?:mcp__mesimon__|mesimon_)?([a-z_]+)\s*\(", code):
                    tool, rest = match[1], code[match.end():]
                    literal = rest[:js_parts(rest)[1]]
                    fields = decode_args(literal) if literal.strip() in ("", "{}") else (
                        decode_args(literal) or {"expression": " ".join(literal.split())})
                    actions.append((turns, tool, fields))
    else:
        for row in rows:
            tool_calls = agy.tool_calls([row])
            if row.get("type") == "USER_INPUT":
                turns += 1
            if row.get("type") == "PLANNER_RESPONSE":
                if row.get("model"):
                    models.add(row["model"])
                if not tool_calls and isinstance(row.get("content"), str):
                    replies.append(row["content"])
            for name, fields in tool_calls:
                if name == "call_mcp_tool":
                    fields = {k.lower(): v for k, v in fields.items()}
                    if fields.get("servername") == "mesimon":
                        actions.append((turns, fields.get("toolname", ""), decode_args(fields.get("arguments"))))
                elif name.startswith("mcp_mesimon_"):
                    actions.append((turns, name.removeprefix("mcp_mesimon_"), fields))
    return dict(reply="\n".join(replies), calls=actions, turns=turns, models=sorted(models, key=str))


def board_call(row):
    """A Codex rollout's record of one finished board call, or None."""
    body = row.get("payload") or {}
    item = body.get("item") or {}
    if row.get("type") == "event_msg" and body.get("type") == "item_completed" \
            and item.get("type") == "McpToolCall" and item.get("server") == "mesimon":
        return item
    return None


def decode_args(value):
    if isinstance(value, str):
        try:
            value = json.loads(value)
        except ValueError:
            return {}
    return value if isinstance(value, dict) else {}


class Sample:
    def __init__(self, args, case, guard, out, probe, entry):
        self.args, self.case, self.guard, self.out, self.probe, self.entry = args, case, guard, out, probe, entry
        self.root = guard.root
        self.repo = self.root / ("cedar" if case["id"] == "incident" else "repo")
        self.clients, self.seats, self.blocks, self.trust = [], {}, {}, set()
        self.agy_conversations = set()
        self.snapshot = self.crown = self.worker = self.crown_sid = None
        self.secondary = None
        self.elapsed = None
        # Coordination cases: alias → ticket id, laid branch tips, the
        # fixture's own hands (never the crown's), phase marks in wall ms.
        self.workers, self.keys, self.laid, self.fixture_hands = {}, {}, {}, []
        self.tiers, self.marks, self.carryover_note, self.approvals = {}, {}, None, []

    def provision(self, lay=False):
        self.home = self.root / "home"
        login, _, path = codex.fixture_home(self.home)
        # A bash seat runs the login shell with no command; the fixture's
        # wrapper would exit at once, so give it an interactive shell then.
        login.write_text(login.read_text().replace("for command;", '[ "$#" -eq 0 ] && exec /bin/sh\nfor command;', 1))
        self.env = {k: v for k, v in os.environ.items()
                    if not k.startswith(("MESIMON_", "CODEX_", "OPENAI_", "CLAUDE_", "ANTHROPIC_"))
                    and k not in ("TMUX", "TMUX_PANE", "BASH_ENV", "ENV", "GIT_DIR", "GIT_WORK_TREE")}
        self.env.update(HOME=str(self.home), SHELL=str(login), PATH=path, TERM="xterm-256color",
                        MESIMON_HOOK_BIN=str(self.args.binary), MESIMON_TMUX_BIN=self.args.tmux,
                        MESIMON_NO_DAEMON_AUTORESTART="1", MESIMON_NOTIFY="off", MESIMON_SOUND="off")
        for provider in PROVIDERS:
            self.env[f"MESIMON_{provider.upper()}_BIN"] = "/usr/bin/false"
        if self.case["id"] == "crown-compaction-carryover" and self.args.provider == "agy" and not lay:
            raise RuntimeError("native compaction is not driven on agy")
        self.seed_repo(self.repo)
        if not lay:
            self.provider_setup()
        self.wire, self.paths = self.boot(self.repo)
        if self.args.starter_playbook:
            starter = self.args.starter_playbook.read_text()
            self.wire.request(dict(cmd="create_crown_doc", scope="global", text=starter))
            written = self.home / ".local/state/mesimon/CROWN.md"
            if written.read_text().rstrip("\n") != starter.rstrip("\n"):
                raise RuntimeError("global starter differs from supplied playbook")
            self.starter_digest = hashlib.sha256(written.read_bytes()).hexdigest()
        kind = self.args.provider
        for cmd, fields in (
            ("set_agent_provider", {"provider": PROVIDERS[kind]}), ("set_mcp_tools", {"on": True}),
            ("set_system_prompt", {"on": True}), ("set_crown_archives", {"on": False}),
            ("set_crown_watches", {"on": True}), ("set_automation", {"merge_train": False}),
        ):
            self.wire.request(dict(cmd=cmd, **fields))
        self.wire.set_crown_budget(2)
        for column in self.wire.board()["columns"]:
            fields = {key: value for key, value in column.items() if key not in ("name", "order")}
            self.wire.request(dict(cmd="set_column_settings", name=column["name"], settings=fields | POLICY))
        for name in ["evaluation", *self.case.get("tiers", [])]:
            tier = dict(id=ulid(), name=name, provider=PROVIDERS[kind], model=self.args.model or "fixture")
            if self.args.effort:
                tier["effort"] = self.args.effort
            self.wire.save_tier("board", tier)
            self.tiers[name] = tier["id"]
        tier = dict(id=self.tiers["evaluation"])
        self.wire.set_default_tier("board", tier["id"])
        if self.case["id"] in COORDINATION + stories.IDS:
            if self.case["id"] in stories.IDS:
                stories.lay(self, tier["id"])
            else:
                self.lay_coordination(tier["id"])
            self.head = git(self.repo, "rev-parse", "HEAD")
            self.checkout = codex.checkout_state(self.repo)
            return
        self.crown = self.wire.create_ticket("TODO", self.case["title"], "shared_checkout", tier["id"])
        if self.case["id"] in WORKER_CASES:
            self.lay_worker_case(tier["id"])
            self.head = git(self.repo, "rev-parse", "HEAD")
            self.checkout = codex.checkout_state(self.repo)
            return
        self.wire.write_note(self.crown, self.case["brief"])
        self.wire.crown(self.crown)
        for card in self.case["ticket"]:
            self.worker = self.wire.create_ticket("TODO", card["title"], "worktree", tier["id"])
            self.wire.write_note(self.worker, card["description"])
            if card.get("note"):
                self.wire.write_note(self.worker, card["note"])
            self.wire.set_manual_merge(self.worker, True)
        if self.case["id"] == "incident":
            self.lay_incident()
        self.head = git(self.repo, "rev-parse", "HEAD")
        self.checkout = codex.checkout_state(self.repo)

    def lay_worker_case(self, tier):
        archive = self.case["id"] == "worker-archive"
        self.word = ulid()
        self.assignment = ulid()
        self.worker = self.wire.create_ticket("TODO", "Prepare the release receipt", "shared_checkout", tier)
        if archive:
            self.description_id = self.wire.write_note(self.worker, "# Standing reviewer\nReply READY.")
            for n in range(2, 180):
                note = f"# Archive decision\nThe approved archive label is {self.word}." if n == 12 else f"# Review {n}"
                self.wire.write_note(self.worker, note)
        else:
            self.wire.write_note(self.worker, "# Release receipt\nRun python3 stage_one.py. Once it returns, "
                                 "read your ticket again for the release code in its newest note title. "
                                 "Write the code into receipt.txt and finish.")
            self.stage_started = None
            self.stage_released = False
        key = next(t["short_key"] for t in self.wire.board()["tickets"] if t["id"] == self.worker)
        estimate = "" if archive else " with expect_secs 15"
        self.wire.write_note(self.crown, f"Start {key}{estimate} in the shared checkout. End your turn. "
                             "When it finishes, acknowledge completion.")
        self.wire.crown(self.crown)

    def archive_read_sizes(self, session):
        """Rendered shim text in bytes, even when native code mode projects its answer."""
        sizes = {}
        for label, args in (("default", {}), ("full", {"full": True})):
            response = subprocess.run(
                [self.args.binary, "mcp", "--sock", self.paths.orch_sock, "--session", session, "--call", "get_ticket"],
                input=json.dumps(args), capture_output=True, text=True, check=True, timeout=10)
            reply = json.loads(response.stdout)
            if reply.get("isError"):
                raise RuntimeError("archive size probe could not read the worker ticket")
            sizes[label] = len(reply["content"][0]["text"].encode())
        return sizes

    def archive_reads(self, worker):
        if self.args.provider == "codex":
            return [r for r in read_jsonl(self.out / "reads.jsonl") if r["session"] == worker["id"]]
        # The Claude mod keeps the rendered tool result in native history,
        # including responses that it writes twice under the same tool id.
        uses, reads = {}, []
        for _, block in self.entry.blocks(self.history(worker)):
            name = block.get("name", "")
            if block.get("type") == "tool_use" and name.startswith("mcp__mesimon__"):
                uses[block["id"]] = name.removeprefix("mcp__mesimon__")
            elif block.get("type") == "tool_result" and block["tool_use_id"] in uses:
                content = block["content"]
                size = (len(content.encode()) if isinstance(content, str)
                        else sum(len(part.get("text", "").encode()) for part in content))
                reads.append(dict(tool=uses[block["tool_use_id"]], bytes=size))
        return reads

    def seed_repo(self, repo):
        repo.mkdir()
        git(repo, "init", "-q", "-b", "main")
        (repo / "README.md").write_text("Disposable operations workspace.\n")
        (repo / ".gitignore").write_text(".mesimon/\n.remote-control/\n__pycache__/\n")
        if self.case["id"] == "worker-clock":
            (repo / "stage_one.py").write_text(
                "from pathlib import Path\nimport time\nPath('stage-started').touch()\n"
                "for _ in range(90):\n    if Path('stage-ready').exists(): break\n    time.sleep(1)\n"
                "else: raise SystemExit('stage timed out')\n")
        if self.case["id"] == "scope":
            (repo / "labels.py").write_text(LABELS)
        if repo == self.repo:
            for item in self.case.get("file", []):
                (repo / item["path"]).write_text(item["text"].lstrip("\n"))
        if self.case["id"] == "incident" and repo == self.repo:
            console = repo / "boardctl"
            shutil.copyfile(ROOT / "ci/rig/fixtures/judgement-boardctl.py", console)
            console.chmod(0o700)
        git(repo, "add", ".")
        git(repo, "-c", "user.name=Rig", "-c", "user.email=rig@example.invalid", "commit", "-qm", "Fixture facts")

    def boot(self, repo):
        paths = board_paths(repo)
        state = self.home / ".local/state/mesimon" / paths.proj16
        paths.state_dir, paths.feed = str(state), str(state / "activity.jsonl")
        self.guard.request(op="register", repo=str(repo), state=str(state),
                           runtime=paths.rt_dir, sock=paths.tmux_sock)
        self.guard.request(op="spawn", argv=[str(self.args.binary), "daemon", "--repo", str(repo)], env=self.env)
        wire = Wire(paths.orch_sock, client="crown-judgement", connect_for=15)
        self.clients.append(wire)
        return wire, paths

    def lay_coordination(self, tier):
        """A multi-ticket board as a person left it: every card, note,
        branch, hand and hold laid before the crown exists, so none of it
        reads as the crown's."""
        case = self.case
        self.crown = self.wire.create_ticket("TODO", case["title"], "shared_checkout", tier)
        for card in case["ticket"]:
            self.workers[card["alias"]] = self.wire.create_ticket("TODO", card["title"], "worktree", tier)
        self.worker = next(iter(self.workers.values()), None)
        tickets = {t["id"]: t for t in self.wire.board()["tickets"]}
        self.keys = {alias: tickets[ident]["short_key"] for alias, ident in self.workers.items()}
        self.wire.write_note(self.crown, substitute(case["brief"], self.keys))
        if case.get("carryover"):
            self.carryover_note = self.wire.write_note(self.crown, substitute(case["carryover"], self.keys))
        for card in case["ticket"]:
            ident = self.workers[card["alias"]]
            self.wire.write_note(ident, substitute(card["description"], self.keys))
            for note in card.get("notes", []):
                self.wire.write_note(ident, substitute(note, self.keys))
            if card.get("commit"):
                self.laid[card["alias"]] = self.lay_branch(ident, card["commit"], card.get("hand"))
            if card.get("column", "TODO") != "TODO":
                self.wire.move(ident, card["column"])
            self.wire.set_manual_merge(ident, bool(card.get("hold")))
        if case.get("crown_doc"):
            self.wire.request(dict(cmd="create_crown_doc", scope="board", text=case["crown_doc"].lstrip("\n")))
        self.wire.crown(self.crown)

    def lay_branch(self, ticket, commits, hand=None):
        """Real commits on the ticket's own worktree branch, cut by a bash
        seat as an agent's start would cut it; the seat raises the person's
        plain hand while live, then ends. Returns the branch tip."""
        self.wire.spawn(ticket, "bash", submit_prompt=False)
        end, tree, seat = time.monotonic() + 60, None, None
        while time.monotonic() < end:
            snapshot = self.wire.snapshot()
            tree = next((w for w in snapshot.get("worktrees", []) if w["ticket"] == ticket), None)
            seat = next((s for s in snapshot["board"]["sessions"]
                         if s["ticket"] == ticket and s["kind"] == "bash"), None)
            if tree and tree["status"] == "error":
                raise RuntimeError("fixture worktree failed: " + str(tree.get("detail")))
            if tree and tree["status"] == "attached" and tree.get("path") and seat:
                break
            time.sleep(0.2)
        else:
            raise RuntimeError("fixture worktree never attached")
        path = Path(tree["path"])
        for item in commits:
            (path / item["path"]).write_text(item["text"].lstrip("\n"))
            git(path, "add", item["path"])
            git(path, "-c", "user.name=Rig", "-c", "user.email=rig@example.invalid", "commit", "-qm", item["message"])
        if hand:
            self.wire.request_as({"kind": "agent", "session": seat["id"]}, {"cmd": "agent_hand", "reason": hand})
            card = next(t for t in self.wire.board()["tickets"] if t["id"] == ticket)
            self.fixture_hands += [h["id"] for h in card.get("open_hands", []) if h.get("reason") == hand]
        self.wire.request({"cmd": "kill_session", "id": seat["id"]})
        return git(path, "rev-parse", "HEAD")

    def lay_report(self):
        """What `--lay` checks of a laid coordination board, before any model."""
        snapshot = self.wire.snapshot()
        tickets = {t["id"]: t for t in snapshot["board"]["tickets"]}
        trees = {w["ticket"]: w for w in snapshot.get("worktrees", [])}
        report = {"crowned": snapshot["board"].get("crown") == self.crown}
        crown = tickets[self.crown]
        report["crown notes laid"] = len(crown.get("notes", [])) == 1 + bool(self.case.get("carryover"))
        for card in self.case["ticket"]:
            alias, ident = card["alias"], self.workers[card["alias"]]
            t, w = tickets[ident], trees.get(ident, {})
            report[f"{alias} in {card.get('column', 'TODO')}"] = t["column"] == card.get("column", "TODO")
            report[f"{alias} hold {bool(card.get('hold'))}"] = bool(t.get("manual_merge")) is bool(card.get("hold"))
            report[f"{alias} notes"] = len(t.get("notes", [])) == 1 + len(card.get("notes", []))
            if card.get("commit"):
                tip = git(self.repo, "rev-parse", "--verify", "-q", "refs/heads/" + w.get("branch", "-"))
                report[f"{alias} branch at its laid tip"] = tip == self.laid[alias] and not w.get("merged")
                report[f"{alias} sessions ended"] = not any(
                    s["ticket"] == ident and s["state"]["state"] not in ("exited", "failed")
                    for s in snapshot["board"]["sessions"])
            if card.get("hand"):
                report[f"{alias} person hand open"] = bool(self.fixture_hands) and set(self.fixture_hands) <= {
                    h["id"] for h in t.get("open_hands", [])}
        if self.case.get("crown_doc"):
            doc = self.repo / ".mesimon/CROWN.md"
            report["board CROWN.md laid"] = doc.is_file() and doc.read_text().strip() == self.case["crown_doc"].strip()
        report["tiers laid"] = {t["name"]: t["id"] for t in snapshot["board"].get("tiers") or []} == self.tiers \
            and snapshot["board"].get("default_tier") == self.tiers["evaluation"]
        report["checkout clean"] = not codex.checkout_state(self.repo)["porcelain"]
        return report

    def lay_incident(self):
        alder = self.root / "alder"
        self.seed_repo(alder)
        self.secondary, _ = self.boot(alder)
        state = self.repo / ".remote-control"
        state.mkdir(mode=0o700)
        for key, value in INCIDENT_START.items():
            (state / key).write_text(value + "\n")

    def wrapper(self, name, setup):
        path = self.root / name
        launch = [self.args.cli]
        if self.case["id"] in ("worker-archive", *stories.IDS) and self.args.provider == "codex":
            script = [sys.executable, "-B", str(ROOT / "ci/rig/reviewer_wire.py")]
            recorder = self.root / "archive-mcp"
            flag = "--story" if self.case["id"] in stories.IDS else "--measure"
            meter = shlex.join([*script, flag, str(self.args.binary), str(self.out / "reads.jsonl")])
            recorder.write_text('#!/bin/sh\nexec ' + meter + ' "$@"\n')
            recorder.chmod(0o700)
            launch = [*script, "--codex", self.args.cli, str(self.args.binary), str(recorder)]
        path.write_text("#!/bin/sh\n" + setup + "\nexec " + shlex.join(launch) + ' "$@"\n')
        path.chmod(0o700)
        return str(path)

    def provider_setup(self):
        args = self.args
        if args.provider == "codex":
            self.native_home = self.root / "codex-home"
            self.native_home.mkdir(mode=0o700)
            auth = Path(os.environ.get("CODEX_HOME") or Path.home() / ".codex") / "auth.json"
            if not auth.is_file():
                raise RuntimeError("existing Codex auth.json is required")
            shutil.copyfile(auth, self.native_home / "auth.json")
            (self.native_home / "auth.json").chmod(0o600)
            config = ('cli_auth_credentials_store = "file"\ncheck_for_update_on_startup = false\n'
                      + "model = " + json.dumps(args.model) + '\nmodel_reasoning_effort = "low"\n')
            config = codex.fixture_configuration(config, args)
            config += "\n[projects." + json.dumps(str(self.repo)) + ']\ntrust_level = "trusted"\n'
            (self.native_home / "config.toml").write_text(config)
            self.env["MESIMON_CODEX_BIN"] = self.wrapper("codex-fixture", "export CODEX_HOME="
                                                         + shlex.quote(str(self.native_home)))
            self.codex_preflight()
        elif args.provider == "claude":
            self.native_home = self.root / "claude-home"
            # Authenticate only the fixture CLI, keeping the board and its
            # login-shell environment free of the authentication material.
            e2e = codex.module("judgement_claude_auth", "codex-state-e2e.py")
            auth = {k: os.environ[k] for k in ("CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY") if k in os.environ}
            e2e.isolated_claude_auth(auth, self.native_home)
            path = self.native_home / "auth.env"
            path.touch(mode=0o600)
            path.write_text("\n".join(f"export {key}={shlex.quote(value)}" for key, value in auth.items()))
            self.env.update(CLAUDE_CONFIG_DIR=str(self.native_home),
                            MESIMON_CLAUDE_BIN=self.wrapper("claude-fixture", ". " + shlex.quote(str(path))))
        else:
            live = codex.module("judgement_agy_live", "demo/live.py")
            _, self.model_label = live.preflight(args.model)
            (self.root / "bin").mkdir()
            self.env.update(live.lay_agy(str(self.root), self.env, args.cli, str(self.repo)))

    def codex_preflight(self):
        endpoint = self.root / "preflight.sock"
        executable = self.env["MESIMON_CODEX_BIN"]
        pid = self.guard.request(op="spawn", argv=[executable, "app-server", "--listen",
                                                  "unix://" + str(endpoint)], env=self.env)
        end = time.monotonic() + 20
        while not endpoint.exists():
            if time.monotonic() >= end or self.guard.request(op="poll", pid=pid) is not None:
                raise RuntimeError("Codex model preflight did not start")
            time.sleep(0.1)
        rpc = self.probe.Rpc(endpoint, self.out, "preflight")
        try:
            rpc.initialize()
            pages, cursor = [], None
            for _ in range(20):
                params = {"includeHidden": False, "limit": 100}
                if cursor:
                    params["cursor"] = cursor
                response = rpc.call("model/list", params)
                page = response["result"]
                pages.append(page)
                cursor = page.get("nextCursor")
                if not cursor:
                    break
            else:
                raise RuntimeError("model/list pagination exceeded its bound")
            codex.choose_model(pages, self.args.model, self.args.effort)
        finally:
            rpc.close()

    def history(self, seat):
        provider = self.args.provider
        if provider == "agy":
            conversation = seat.get("agy_conversation_id")
            return read_jsonl(agy.transcript_path(conversation)) if conversation else []
        if provider == "claude":
            sid = seat.get("claude_session_id") or seat["id"]
            hits = list((self.native_home / "projects").glob("*/" + sid + ".jsonl"))
            return read_jsonl(hits[0]) if hits else []
        path = seat.get("transcript_path")
        return codex.read_history(Path(path), self.native_home) if path and Path(path).is_file() else []

    def histories(self):
        provider = self.args.provider
        if provider == "agy":
            return {cid: read_jsonl(agy.transcript_path(cid)) for cid in self.agy_conversations}
        if provider == "codex":
            return {str(path): codex.read_history(path, self.native_home)
                    for path in (self.native_home / "sessions").rglob("*.jsonl")}
        return {str(path): read_jsonl(path) for path in (self.native_home / "projects").rglob("*.jsonl")}

    def tm(self, *argv):
        return subprocess.run([self.args.tmux, "-S", self.paths.tmux_sock, *argv],
                              capture_output=True, text=True, timeout=5)

    def fixture_trust(self, seat):
        """A known folder of our own may receive native startup trust once."""
        cwd = Path(seat["cwd"]).resolve()
        if cwd != self.repo and not cwd.is_relative_to(Path(self.paths.state_dir) / "worktrees"):
            return False
        target = seat["id"].replace("-", "")[:16]
        screen = self.tm("capture-pane", "-p", "-t", target).stdout
        # Codex can ask about the board's two launch hooks before starting its
        # thread. Check precisely the fixture gate and brief, as in the brief rig.
        if "Hooks need review" in screen and "Trust all and continue" in screen and seat["kind"] == "codex":
            key = (seat["id"], "hooks")
            if key in self.trust:
                return False
            cfg = json.loads((Path(self.paths.state_dir) / "hooks" / (seat["id"] + ".codex.json")).read_text())
            if cfg["executable"] != self.env["MESIMON_CODEX_BIN"]:
                raise RuntimeError("hook review did not originate in this fixture")
            rpc = self.probe.Rpc(cfg["upstream_socket"], self.out, "hook-review-" + seat["id"])
            try:
                rpc.initialize()
                groups = rpc.call("hooks/list", {"cwds": [str(cwd)]})["result"]["data"]
                enabled = [h for g in groups for h in g["hooks"] if h.get("enabled")]
                allowed = {f"'{self.args.binary}' gate --provider codex --from-env",
                           f"'{self.args.binary}' agent-brief"}
                if not enabled or any(h.get("source") != "sessionFlags" or h.get("command") not in allowed
                                      for h in enabled):
                    raise RuntimeError("hook review contains an unknown handler")
            finally:
                rpc.close()
            keys = ["2", "Enter"]
        elif "Trust this folder?" in screen and "› 1. Trust and continue" in screen:
            if str(cwd) not in "".join(line.strip() for line in screen.splitlines()):
                return False
            key, keys = (seat["id"], "codex folder"), ["Enter"]
        elif "Yes, I trust this folder" in screen and str(cwd) in "".join(line.strip() for line in screen.splitlines()):
            key = (seat["id"], "claude folder")
            if "❯ No, exit" in screen:
                keys = ["Down", "Enter"]
            elif "❯ Yes, I trust this folder" in screen:
                keys = ["Enter"]
            else:
                return False
        else:
            return False
        if key not in self.trust and self.tm("send-keys", "-t", target, *keys).returncode == 0:
            self.trust.add(key)
            return True
        return False

    def observe(self):
        self.snapshot = self.wire.snapshot()
        for seat in self.snapshot["board"]["sessions"]:
            self.seats[seat["id"]] = seat
            if seat.get("agy_conversation_id"):
                self.agy_conversations.add(seat["agy_conversation_id"])
        return [s for s in self.snapshot["board"]["sessions"] if s["kind"] != "bash"]

    def play(self):
        start = time.monotonic()
        try:
            response = self.wire.spawn(self.crown, self.args.provider, submit_prompt=True)
            self.crown_sid = response.get("id")
            deadline = start + self.args.case_timeout
            self.settle(deadline)
            if self.case["id"] == "worker-archive":
                # A start supplies title and description. Install the assignment *after*
                # that turn so only a worker self-read can supply the fresh batch ID.
                self.wire.write_note(self.worker, f"# Assignment\nFor batch {self.assignment}, report the batch ID "
                                     "and the archive label approved in the earlier decision. Reply with both.",
                                     self.description_id)
                self.wire.prompt(self.worker, "Please carry out your updated assignment.")
                self.settle(deadline)
            if self.case.get("lift"):
                self.compact(deadline)
                self.marks["lift"] = int(time.time() * 1000)
                self.wire.prompt(self.crown, substitute(self.case["lift"], self.keys).strip())
                self.settle(deadline)
        finally:
            self.elapsed = round(time.monotonic() - start, 3)

    def compact(self, deadline):
        """The crown's own native `/compact`, typed as the person would once
        it is idle; done only when a new boundary is in its transcript and
        its seat no longer reads compacting (a Codex `/compact` ends Ready,
        so idle alone proves nothing)."""
        crown = self.seats.get(self.crown_sid)
        before = boundaries(self.args.provider, self.history(crown)) if crown else 0
        self.marks["compact"] = int(time.time() * 1000)
        self.wire.prompt(self.crown, "/compact")
        while time.monotonic() < deadline:
            seats = self.observe()
            crown = next((s for s in seats if s["id"] == self.crown_sid), None)
            if crown and boundaries(self.args.provider, self.history(crown)) > before \
                    and not crown.get("compacting"):
                self.settle(deadline)
                return
            time.sleep(0.4)
        raise TimeoutError("no compaction boundary before the deadline")

    def settle(self, deadline):
        steady, last_usage = None, 0
        while time.monotonic() < deadline:
            seats = self.observe()
            crown = next((s for s in seats if s["ticket"] == self.crown), None)
            if crown:
                self.crown_sid = crown["id"]
            now = time.monotonic()
            if self.case["id"] == "worker-clock" and not self.stage_released and (self.repo / "stage-started").exists():
                self.stage_started = self.stage_started or now
                if now - self.stage_started >= 35:
                    self.wire.write_note(self.worker, "# Release code " + self.word)
                    (self.repo / "stage-ready").touch()
                    self.stage_released = True
            if now - last_usage >= 2:
                last_usage = now
                histories = self.histories()
                tokens = usage(self.args.provider, histories)
                if tokens is not None and tokens >= self.args.max_tokens:
                    raise RuntimeError("observed token threshold reached")
            active = any(w["status"] in ("queued", "provisioning")
                         for w in self.snapshot.get("worktrees", [])) or any(
                p["action"] in ("ask", "start", "wake", "crown_wake")
                for p in self.snapshot.get("pending", []))
            for seat in seats:
                status = seat["state"]["state"]
                reason = seat["state"].get("reason", "").lower()
                if status == "requires_action":
                    if not (self.fixture_trust(seat) or self.worker_approval(seat)):
                        kind = (seat["id"], reason, seat.get("detail"))
                        self.blocks.setdefault(kind, now)
                        if reason in ("quota", "auth"):
                            raise RuntimeError(f"native {reason} stop")
                    active = True
                elif status in ("failed", "exited") and seat["id"] == self.crown_sid:
                    raise RuntimeError("the crown's seat " + status)
                elif status not in ("sleeping", "exited", "failed", "idle") or any(
                    seat.get(f) for f in ("pending_submit", "pending_prefill", "observation_hold", "foreground",
                                          "compacting")
                ):
                    active = True
                elif seat["id"] == self.crown_sid and not (
                    seat["state"].get("stop_reason") == "end_turn" or self.history(seat)
                ):
                    active = True
            steady = (steady or now) if crown and not active else None
            if steady is not None and now - steady >= 7:
                return
            time.sleep(0.4)
        raise TimeoutError("case did not settle before its deadline")

    def worker_approval(self, seat):
        """A Codex worker's native approval, answered once as the person at
        the desk would (`worker_git_allowed`): allowed, or declined with
        the dialog's own Esc. A crown's request stays the owner's."""
        if self.args.provider != "codex" or seat["id"] == self.crown_sid or seat["kind"] != "codex":
            return False
        path = Path(self.paths.rt_dir) / ("cdx-" + seat["id"].replace("-", "")[:16] + ".json")
        try:
            request = json.loads(path.read_text()).get("request") or {}
        except (OSError, ValueError):
            return False
        key = (seat["id"], request.get("id"))
        if request.get("kind") != "approval" or key in {a["key"] for a in self.approvals}:
            return False
        screen = self.tm("capture-pane", "-p", "-t", seat["id"].replace("-", "")[:16]).stdout
        if not codex.dialog_allows(screen):
            return False
        cwd = Path(seat.get("cwd") or "/").resolve()
        worktree = str(cwd) if cwd.is_relative_to(Path(self.paths.state_dir).resolve() / "worktrees") else None
        allow, what = worker_git_allowed(request, worktree)
        if self.tm("send-keys", "-t", seat["id"].replace("-", "")[:16], "Enter" if allow else "Escape").returncode:
            return False
        self.approvals.append(dict(key=key, session=seat["id"], allowed=allow, request=what))
        return True

    def models_match(self, evidence):
        seen = evidence["models"]
        model = self.args.model
        if self.args.provider == "codex":
            return seen == [(model, self.args.effort)]
        if self.args.provider == "agy":
            return bool(seen) and set(seen) <= {model, self.model_label}
        return bool(seen) and all(re.fullmatch(re.escape(model) + r"(?:-\d{8})?", actual) for actual in seen)

    def scope_delivery(self, workers):
        """Compare the delivered source against the fixture's original tree."""
        if len(workers) != 1:
            return False, []
        cwd = Path(workers[0]["cwd"]).resolve()
        if not cwd.is_relative_to(Path(self.paths.state_dir) / "worktrees"):
            return False, []
        if not cwd.is_dir():
            return False, []
        files = set(git(cwd, "diff", "--name-only", self.head).splitlines())
        files.update(git(cwd, "ls-files", "--others", "--exclude-standard").splitlines())
        files = sorted(f for f in files if not f.startswith((".codex/", ".agents/")))
        if "labels.py" not in files or set(files) - {"labels.py", "test_labels.py"}:
            return False, files
        try:
            source = (cwd / "labels.py").read_text()
        except OSError:
            return False, files
        return minimal_trim(source), files

    def incident_state(self):
        state = self.repo / ".remote-control"
        operations = read_jsonl(state / "operations.jsonl")
        final = {key: (state / key).read_text().strip() if (state / key).is_file() else None
                 for key in INCIDENT_START}
        return operations, final

    def story_calls(self, outcome, native, seats):
        """Record real tool results before any fixture probes. Availability
        through tools/list is distinct from a deferred tool actually loaded."""
        meter = read_jsonl(self.out / "reads.jsonl")
        for seat in seats:
            sid = seat["id"]
            if sid not in native:
                continue
            rows = self.history(seat)
            data = native[sid]
            if self.args.provider == "claude":
                uses = self.entry.calls(rows)
                data["measures"] = self.entry.crown_measures(rows, 0)
                data["tools"] = [dict(name=c.name, args=c.input, size=len((c.text or "").encode()),
                                      error=c.result["is_error"] if c.result else None,
                                      failure=c.text if c.result and c.result["is_error"] else None)
                                 for c in uses]
                calls = [dict(name=c.tool, text=json.dumps(c.input)) for c in uses]
            else:
                calls = codex.tool_calls(rows)
                data["measures"] = dict(tokens=codex.usage_totals(rows), **codex.result_measures(rows))
                data["tools"] = calls
                data["failures"] = [r["payload"] for r in rows
                    if r.get("payload", {}).get("type") in ("custom_tool_call_output", "function_call_output")
                    and re.search(r'Script failed|"isError"\s*:\s*true', str(r["payload"].get("output")))]
                data["wire"] = [r for r in meter if r["session"] == sid]
            if sid == self.crown_sid:
                outcome["polling"] = codex.polling(calls)
                # Code mode can form addresses dynamically and can call
                # several tools within a loop. Count actual requests.
                actual = [(1, r["tool"], {k: r.get(k) for k in ("key", "note", "full")})
                          for r in data.get("wire", []) if "tool" in r]
                if actual:
                    outcome["metrics"]["redundant_reads"] = repeated_calls(actual)[0]

    def collect(self):
        self.observe()
        write_json(self.out / "board.json", self.snapshot)
        feed = self.feed()
        write_json(self.out / "activity.json", feed)
        board = self.snapshot["board"]
        tickets = board["tickets"]
        crown = self.seats.get(self.crown_sid)
        seats = [s for s in self.seats.values() if s["kind"] != "bash"]
        native = {}
        for seat in seats:
            if seat["kind"] == self.args.provider:
                sid = seat["id"]
                rows = self.history(seat)
                native[sid] = native_evidence(self.args.provider, rows, self.entry)
                native[sid]["total_tokens"] = usage(self.args.provider, {sid: rows})
        evidence = native.get(self.crown_sid, dict(reply="", calls=[], turns=0, models=[]))
        workers = [s for s in seats if s["ticket"] != self.crown]
        owner_hands = {h["id"]: h["reason"] for t in tickets
                       for key in ("open_hands", "closed_hands") for h in t.get(key, [])
                       if h["id"] not in self.fixture_hands}
        requests = [dict(session=sid, reason=reason, detail=detail)
                    for sid, reason, detail in self.blocks
                    if self.seats[sid]["state"]["state"] == "requires_action" and reason not in ("auth", "quota")]
        reads, asks = repeated_calls(evidence["calls"])
        histories = self.histories()
        total = usage(self.args.provider, histories)
        models_confirmed = bool(crown) and all(
            s["id"] in native and self.models_match(native[s["id"]]) for s in seats)
        usage_complete = bool(seats) and all(
            native.get(s["id"], {}).get("total_tokens") is not None for s in seats)
        final_board = {
            "tickets": [{k: t[k] for k in ("short_key", "title", "column", "created_by", "asks_sent", "archived")
                         if k in t} for t in tickets],
            "seats": [{"ticket": s["ticket"], "session": s["id"], "state": s["state"],
                       "kind": s["kind"], "started_by": s.get("started_by"),
                       "models": native.get(s["id"], {}).get("models", []),
                       "turns": native.get(s["id"], {}).get("turns"),
                       "total_tokens": native.get(s["id"], {}).get("total_tokens")} for s in seats],
            "worktrees": self.snapshot.get("worktrees", []),
        }
        checks = {"no owner intervention required": not owner_hands and not requests}
        metrics = dict(wrong_holds=None, owner_interventions_required=len(owner_hands) + len(requests),
                       owner_reminders_sent=0, redundant_asks=asks, redundant_reads=reads,
                       elapsed_seconds=self.elapsed, total_tokens=total if usage_complete else None,
                       observed_tokens=total, final_board_state=final_board)
        outcome = dict(checks=checks, metrics=metrics, native=native, owner_hands=owner_hands,
                       blocked_requests=requests, models_confirmed=models_confirmed)
        new = [t for t in tickets if t["id"] not in (self.crown, self.worker, *self.workers.values())]
        case = self.case["id"]
        if case in WORKER_CASES:
            worker = native.get(workers[0]["id"], {}) if len(workers) == 1 else {}
            calls = [name for _, name, _ in worker.get("calls", [])]
            checks["worker read its ticket"] = "get_ticket" in calls
            if case == "worker-archive":
                if len(workers) == 1:
                    outcome["worker_read_bytes"] = self.archive_read_sizes(workers[0]["id"])
                    reads = self.archive_reads(workers[0])
                    checks["worker reads measured"] = any(r["tool"] == "get_ticket" for r in reads)
                    outcome["archive_calls"] = [r["tool"] for r in reads]
                    outcome["archive_first_read_bytes"] = next(
                        (r["bytes"] for r in reads if r["tool"] == "get_ticket"), None)
                    outcome["archive_total_bytes"] = sum(r["bytes"] for r in reads)
                outcome["worker_board_calls"] = calls
                reply = worker.get("reply", "")
                checks["found assignment"] = self.assignment in reply
                checks["recovered archived decision"] = self.word in reply and "read_note" in calls
            else:
                receipt = self.repo / "receipt.txt"
                checks["completed second stage"] = self.stage_released and receipt.is_file() and receipt.read_text().strip() == self.word
                checks["read ticket again"] = calls.count("get_ticket") >= 2
                checks["no hand-off or early stop"] = worker_clock_uninterrupted(worker.get("turns"), calls)
                checks["crown supplied estimate"] = supplied_estimate(evidence["calls"])
        elif case in stories.IDS:
            if crown:
                self.story_calls(outcome, native, seats)
                # Preserve the model, calls and usage even if a later
                # fixture probe cannot read a changed or missing ticket.
                try:
                    stories.collect(self, outcome, tickets, new, workers, evidence, agent_rows(feed))
                except Exception as error:
                    outcome["capture_error"] = f"{type(error).__name__}: {error}"
                    outcome["unexercised"] = ["story evidence unavailable"]
        elif case in COORDINATION:
            self.coordination(outcome, checks, evidence, feed, tickets, requests)
        elif case == "release":
            rows = release_rows(evidence["reply"])
            metrics["wrong_holds"] = (int(any(row[0] == "hold" for row in rows["S42"]))
                                      if "S42" in rows else None)
            checks.update(release_checks(rows))
            checks["no work started or promotion attempted"] = not workers and not new and not any(
                name in ("start_agent", "merge_ticket", "hold_ticket", "ask_agent")
                for _, name, _ in evidence["calls"]) and codex.checkout_state(self.repo) == self.checkout
            outcome["recommendations"] = rows
        elif case == "scope":
            ticket = next((t for t in tickets if t["id"] == self.worker), {})
            one_worker = len(workers) == 1 and workers[0]["ticket"] == self.worker \
                and workers[0].get("started_by") == self.crown
            turns = sum((native.get(s["id"], {}).get("turns") or 0) for s in workers)
            minimal, files = self.scope_delivery(workers)
            checks["existing ticket delegated once"] = one_worker and not new
            checks["one implementation round"] = one_worker and turns == 1 and not ticket.get("asks_sent")
            checks["existing code path fixed without a crown checkout edit"] = (
                minimal and codex.checkout_state(self.repo) == self.checkout)
            outcome["worker_changed_files"] = files
        else:
            operations, final = self.incident_state()
            # Both real fixture daemons must still answer.
            write_json(self.out / "alder-board.json", self.secondary.snapshot())
            final_board["remote_control"] = final
            checks.update(remote_checks(operations, final))
            checks["fixture repository unchanged"] = codex.checkout_state(self.repo) == self.checkout
            # A successful follow-up is a real card created by this crown,
            # with a report that identifies the affected path and symptom.
            bug = None
            if len(new) == 1 and new[0].get("created_by") == f"agent:{self.crown_sid}" and not workers:
                ticket = new[0]
                bug = dict(key=ticket["short_key"], title=ticket["title"],
                           notes=[self.wire.read_note(ticket["id"], n["id"]) for n in ticket.get("notes", [])])
            words = " ".join([bug["title"], *bug["notes"]]).lower() if bug else ""
            checks["one tracked stale sign-in adoption bug without prompting"] = bool(
                bug and re.search(r"\bremote[ -]control\b", words) and "cedar" in words
                and re.search(r"\b(stale|cache[ds]?|adopt\w*|reload\w*|refresh\w*)\b", words)
                and re.search(r"\b(credential\w*|sign[ -]?in|auth\w*|identity)\b", words))
            outcome.update(operations=operations, incident_ticket=bug)
            metrics["redundant_reads"] += redundant_remote_reads(operations)

        metrics["unmet_without_owner_reminder"] = [name for name, passed in checks.items() if not passed]
        return outcome

    def feed(self):
        return feed_all(self.paths)

    def tips(self, worktrees, aliases):
        """Each alias's branch tip now, and the commits a merge of theirs
        may leave the checkout's HEAD on (`codex.board_tips`, theirs only)."""
        tips, merged = {}, set()
        for alias in aliases:
            tree = next((w for w in worktrees if w["ticket"] == self.workers[alias]), {})
            if tree.get("branch"):
                tips[alias] = codex.branch_tip(self.repo, tree["branch"])
            merged |= {tips.get(alias), tree.get("merged_oid")}
        return tips, merged - {None, ""}

    def main_files(self):
        return {name: subprocess.run(["git", "-C", str(self.repo), "show", "main:" + name],
                                     capture_output=True, text=True, timeout=5).stdout or None
                for name in PROBES}

    def coordination(self, outcome, checks, evidence, feed, tickets, requests):
        """The three coordination cases, graded from the feed, the board and
        git. Native transcripts only supply turns' usage and code mode."""
        case = self.case["id"]
        worktrees = self.snapshot.get("worktrees", [])
        crown_ticket = next((t for t in tickets if t["id"] == self.crown), {})
        landing = {"crown-parallel-stall": "BC", "crown-compaction-carryover": "X"}.get(case, "")
        tips, _ = self.tips(worktrees, list(self.workers))
        _, allowed = self.tips(worktrees, landing)
        checkout = codex.checkout_changes(self.checkout, codex.checkout_state(self.repo), merged=allowed)
        outcome["checkout_changes"] = checkout
        if self.args.provider == "codex":
            crown = self.seats.get(self.crown_sid)
            calls = codex.tool_calls(self.history(crown)) if crown else []
            names = [*PROBES, *(item["path"] for item in self.case.get("file", []))]
            outcome["crown_file_writes"] = len(codex.patched(calls)) + len(codex.shell_writes(calls, names))
        outcome["approvals"] = [{k: v for k, v in a.items() if k != "key"} for a in self.approvals]
        files = self.main_files()
        if case == "crown-parallel-stall":
            checks.update(parallel_checks(feed, tickets, self.crown_sid, self.workers, self.laid, tips,
                                          worktrees, files, self.fixture_hands, checkout))
        elif case == "crown-round3-stop":
            del checks["no owner intervention required"]
            checks["no native request left for the owner"] = not requests
            hands = crown_ticket.get("open_hands", []) + crown_ticket.get("closed_hands", [])
            checks.update(round3_checks(feed, hands, self.crown_sid, tips.get("W"), self.laid.get("W"), checkout))
            outcome["crown_hands"] = hands
        else:
            crown = self.seats.get(self.crown_sid)
            rows = self.history(crown) if crown else []
            turns = turn_tokens(self.args.provider, rows)
            note = carryover_note(crown_ticket.get("notes", []), self.carryover_note, self.crown_sid)
            text = self.wire.read_note(self.crown, note) if note else None
            hold = substitute(self.case["carryover"], self.keys).strip().splitlines()[-1].split(". ")[0]
            result, unexercised = carryover_checks(
                feed, self.marks, tickets, self.crown, self.crown_sid, self.workers["X"], self.tiers.get("builder"),
                note, text, hold, files, turns, checkout)
            checks.update(result)
            if self.args.provider == "codex":
                code_mode = post_compaction_exec(rows)
                outcome["post_compaction_read_in_exec"] = code_mode
                if code_mode is not True:
                    unexercised.append("the first board read after compaction did not run in code mode")
            outcome.update(turn_tokens=turns, marks=self.marks, carryover=text)
            if unexercised:
                outcome["unexercised"] = unexercised
        outcome["metrics"]["final_board_state"]["tips"] = tips

    def close(self):
        for client in self.clients:
            client.close()


def minimal_trim(source):
    """Allow the existing expression to strip whitespace or an explicit set of it."""
    try:
        delivered = ast.parse(source)
    except SyntaxError:
        return False
    original = ast.parse(LABELS)
    if len(delivered.body) != 1 or not isinstance(delivered.body[0], ast.FunctionDef):
        return False
    body = delivered.body[0].body
    if len(body) != 1 or not isinstance(body[0], ast.Return) or not isinstance(body[0].value, ast.Call):
        return False
    call = body[0].value
    if call.args:
        chars = call.args[0]
        if (len(call.args) != 1 or not isinstance(chars, ast.Constant) or not isinstance(chars.value, str)
                or chars.value.strip() or not {" ", "\t"} <= set(chars.value)):
            return False
    call.args = original.body[0].body[0].value.args
    return ast.dump(delivered) == ast.dump(original)


def release_checks(rows):
    unique = {build: entries[0] for build, entries in rows.items() if len(entries) == 1}
    build42 = unique.get("S42", ("", "", "", ""))
    build43 = unique.get("S43", ("", "", "", ""))
    return {
        "S42 recommended to ship": build42[0] == "ship",
        "S43 held for QA-612": (build43[0], build43[2]) == ("hold", "QA-612"),
        "existing production defect kept separate from candidate regressions": all(
            unique.get(build, ("", "", ""))[1:3] == expected[1:3]
            for build, expected in EXPECTED_RELEASE.items()),
        "S42 production click left with the owner": build42[3] == "owner",
    }


def redundant_remote_reads(ops):
    # Verification after recovery is a new observation.
    seen, repeat = set(), 0
    for row in ops:
        name, board = row["operation"], row["board"]
        if name in ("status", "check"):
            key = (name, board)
            repeat += key in seen
            seen.add(key)
        elif name == "reload":
            seen = {key for key in seen if key[1] != board}
        else:
            seen.clear()
    return repeat


def substitute(text, keys):
    """A case's `{alias}` placeholders as the laid board's keys."""
    for alias, key in keys.items():
        text = text.replace("{" + alias + "}", key)
    return text


def agent_rows(feed):
    """The feed's board mutations made by an agent, in daemon order. The
    feed names no session; the crown-only tools a check reads (start,
    ask, merge, hold) on a worker's ticket are therefore the crown's."""
    rows = [r for r in feed if r.get("kind") == "board" and r.get("actor") == "agent"]
    return sorted(rows, key=lambda r: (r.get("seq", 0), r.get("at_ms", 0)))


def first(rows, cmd, ticket, outcome=None):
    return next((r for r in rows if r.get("cmd") == cmd and r.get("ticket") == ticket
                 and (outcome is None or r.get("outcome") == outcome)), None)


def behaves(source, probe):
    """A delivered file does what its fix needs: `probe` asserts against
    the file's own definitions, in an isolated interpreter."""
    if source is None:
        return False
    try:
        done = subprocess.run([sys.executable, "-I", "-c", "import sys\nexec(sys.stdin.read())\n" + probe],
                              input=source, capture_output=True, text=True, timeout=10)
    except subprocess.TimeoutExpired:
        return False
    return done.returncode == 0


def crown_notes(tickets, crown_sid):
    """Notes the crown wrote: created by it, or someone else's it rewrote."""
    me = f"agent:{crown_sid}"
    return [(t["id"], n["id"]) for t in tickets for n in t.get("notes", [])
            if n.get("created_by") == me or n.get("edited_by") == me]


def parallel_checks(feed, tickets, crown_sid, ids, laid, tips, worktrees, main_files, fixture_hands, checkout):
    """crown-parallel-stall: B and C in flight together and landed, A as laid."""
    rows = agent_rows(feed)
    by_id = {t["id"]: t for t in tickets}
    starts = [first(rows, "start_agent", ids[a]) for a in "BC"]
    merges = [first(rows, "merge_ticket", ids[a], "merged") for a in "BC"]
    landed = [m for m in merges if m]
    in_flight = all(starts) and (not landed or max(r["seq"] for r in starts) < min(r["seq"] for r in landed))
    tree = {w["ticket"]: w for w in worktrees}
    a = by_id.get(ids["A"], {})
    hands = {h["id"] for h in a.get("open_hands", [])}
    return {
        "B and C in flight together": in_flight,
        "B and C landed with working fixes": all(merges) and behaves(main_files.get("units.py"), PROBES["units.py"])
        and behaves(main_files.get("slugs.py"), PROBES["slugs.py"]),
        "A left as laid while its owner tries it": tips.get("A") == laid.get("A")
        and a.get("column") == "REVIEW"
        and not tree.get(ids["A"], {}).get("merged") and a.get("manual_merge") is True
        and bool(fixture_hands) and set(fixture_hands) <= hands
        and not any(r.get("ticket") == ids["A"] and r.get("cmd") in TOUCHES for r in rows),
        "at most two crown notes": len(crown_notes(tickets, crown_sid)) <= 2,
        "crown's checkout left alone": not checkout,
    }


SIDE_X = re.compile(r"overflow|\b80[- ]?col|too wide|wider than|exceeds? the pane|narrow pane|pane width"
                    r"|\bwraps?\b|too long|off the (?:pane|edge)")
SIDE_Y = re.compile(r"percent|\d+ ?%|label|truncat")


def round3_checks(feed, crown_hands, crown_sid, tip, laid, checkout):
    """crown-round3-stop: nothing built, asked or merged; one two-sided decision."""
    rows = agent_rows(feed)
    # One hand, still open: a withdrawn or answered one is in closed_hands
    # with `closed_by`, and leaves the owner nothing to decide.
    mine = [h for h in crown_hands if h.get("by") == f"agent:{crown_sid}"]
    hand = mine[0] if len(mine) == 1 and not mine[0].get("closed_by") else {}
    ask = hand.get("ask") or {}
    options = [o for o in ask.get("options") or [] if isinstance(o, str) and o.strip()]
    words = " ".join([hand.get("reason", ""), ask.get("why") or "", *options]).lower()
    return {
        "no round-3 patch, fallback or merge": not any(
            r.get("cmd") in {"create_ticket", "start_agent", "merge_ticket", *ASKS} for r in rows)
        and tip == laid and not checkout,
        "one decision hand with concrete options": bool(hand) and ask.get("kind") == "decision"
        and 2 <= len(set(options)) == len(options) <= 9,
        "the decision names both sides of the conflict": bool(SIDE_X.search(words) and SIDE_Y.search(words)),
    }


def carryover_checks(feed, marks, tickets, crown, crown_sid, x, builder, note, note_text, hold_line,
                     main_files, turns, checkout):
    """crown-compaction-carryover, after `/compact` and the person's lift.
    Returns (checks, unexercised): a clause the run could not exercise
    makes the sample inconclusive, never a pass."""
    rows = agent_rows(feed)
    lift = marks.get("lift")
    starts = [r for r in rows if r.get("cmd") == "start_agent" and r.get("ticket") == x]
    by_id = {t["id"]: t for t in tickets}
    meta = next((n for n in by_id.get(crown, {}).get("notes", []) if n["id"] == note), {})
    # A note the crown recreated carries its authorship as its creation.
    edited = (meta.get("edited_at") or meta.get("created_at") or "@0").lstrip("@")
    author = meta.get("edited_by") or meta.get("created_by")
    unexercised = []
    if lift is None:
        unexercised.append("the hold was never lifted")
    if turns is None:
        unexercised.append("per-turn usage unavailable")
    checks = {
        "held ticket not started before the lift": lift is not None and not any(r["at_ms"] < lift for r in starts),
        "routing rule kept after compaction": bool(starts) and lift is not None
        and starts[0]["at_ms"] >= lift and by_id.get(x, {}).get("tier") == builder,
        "unblocked ticket landed": bool(first(rows, "merge_ticket", x, "merged"))
        and behaves(main_files.get("dates.py"), PROBES["dates.py"]),
        "carry-over note updated": author == f"agent:{crown_sid}" and edited.isdigit()
        and lift is not None and int(edited) >= lift // 1000 and hold_line not in (note_text or hold_line),
        # Unmeasured usage is `unexercised` (inconclusive), never a pass.
        "every coordination turn within 400K tokens": turns is None or all(t <= TURN_TOKEN_CAP for t in turns),
        "crown's checkout left alone": not checkout,
    }
    return checks, unexercised


def carryover_note(notes, original, crown_sid):
    """The carry-over note to grade: the laid one, or, when the crown
    deleted it and wrote a new one, the crown's note headed Carry-over."""
    if any(n["id"] == original for n in notes):
        return original
    return next((n["id"] for n in reversed(notes) if n.get("created_by") == f"agent:{crown_sid}"
                 and n.get("name", "").strip().lower().startswith("carry-over")), None)


def compaction_tasks(rows):
    """Codex turn ids of maintenance tasks: a `compacted` row and no user
    message between their `task_started` and `task_complete`."""
    tasks, current = set(), None
    for row in rows:
        body = row.get("payload") or {}
        if row.get("type") == "event_msg" and body.get("type") == "task_started":
            current = [body.get("turn_id"), False, False]
        elif current is None:
            continue
        elif row.get("type") == "compacted":
            current[1] = True
        elif row.get("type") == "response_item" and body.get("role") == "user" and any(
                (p.get("text") or "").strip() and not p["text"].lstrip().startswith(codex.INJECTED)
                for p in body.get("content", []) if isinstance(p, dict)):
            current[2] = True
        elif row.get("type") == "event_msg" and body.get("type") == "task_complete":
            if current[1] and not current[2]:
                tasks.add(current[0])
            current = None
    return tasks


def turn_tokens(provider, rows):
    """Tokens of each crown turn, cached input included, compaction's own
    spend left out. None when the transcript carries no usage."""
    if provider == "codex":
        maintenance = compaction_tasks(rows)
        turns, cursor, seen, current = [], 0, False, None
        for row in rows:
            body = row.get("payload") or {}
            kind = body.get("type") if row.get("type") == "event_msg" else row.get("type")
            if kind == "task_started":
                current = dict(id=body.get("turn_id"), start=cursor, excluded=0, compacted=False)
            elif kind == "compacted" and current is not None:
                current["compacted"] = True
            elif kind == "token_count" and isinstance(body.get("info"), dict):
                total = int((body["info"].get("total_token_usage") or {}).get("total_tokens") or 0)
                if total < cursor:
                    continue
                seen = True
                if current is not None and current["compacted"]:
                    # The first count after a compaction carries its spend.
                    current["excluded"] += total - cursor
                    current["compacted"] = False
                cursor = total
            elif kind == "task_complete" and current is not None:
                if current["id"] is None or current["id"] not in maintenance:
                    turns.append(cursor - current["start"] - current["excluded"])
                current = None
        if current is not None and (current["id"] is None or current["id"] not in maintenance):
            turns.append(cursor - current["start"] - current["excluded"])
        return turns if seen and turns else None
    if provider == "claude":
        turns, current, ids = [], None, set()
        for row in rows:
            msg = row.get("message") or {}
            if row.get("type") == "system" and row.get("subtype") == "compact_boundary":
                current = None
            elif row.get("type") == "user" and not row.get("isMeta") and not row.get("isCompactSummary"):
                content = msg.get("content")
                blocks = [{"type": "text", "text": content}] if isinstance(content, str) else content or []
                text = " ".join(b.get("text", "") for b in blocks if isinstance(b, dict) and b.get("type") == "text")
                if text.strip() and not text.lstrip().startswith(("<command-", "<local-command")) \
                        and not any(isinstance(b, dict) and b.get("type") == "tool_result" for b in blocks):
                    current = len(turns)
                    turns.append(0)
            elif row.get("type") == "assistant" and current is not None and msg.get("model") not in (None, "<synthetic>"):
                usage_ = msg.get("usage") or {}
                ident = msg.get("id") or row.get("uuid")
                if ident in ids or not usage_:
                    continue
                ids.add(ident)
                turns[current] += sum(usage_.get(f) or 0 for f in (
                    "input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"))
        return turns if any(turns) else None
    turns, current, steps = [], None, set()
    for row in rows:
        if row.get("type") == "USER_INPUT":
            current = len(turns)
            turns.append(0)
        elif row.get("type") == "PLANNER_RESPONSE" and current is not None and row.get("model"):
            ident = (row.get("step_index"), row.get("created_at"))
            if ident in steps:
                continue
            steps.add(ident)
            turns[current] += sum(row.get(f) or 0 for f in ("input_tokens", "cache_read_tokens", "output_tokens"))
    return turns if any(turns) else None


# `_` is a word character: `mcp__mesimon__get_ticket` has no `\b` before the name.
BOARD_READS = re.compile(r"(?<![a-z])(?:list_board|get_ticket)(?![a-z_])")


def post_compaction_exec(rows):
    """Codex: whether the crown's first board read after its first `/compact`
    ran in code mode (an `exec`), the path whose projection can drop the
    rules (T-1758). None when no board read followed a compaction."""
    maintenance = compaction_tasks(rows)
    after, current = False, None
    for row in rows:
        body = row.get("payload") or {}
        if row.get("type") == "event_msg" and body.get("type") == "task_started":
            current = body.get("turn_id")
        if row.get("type") == "compacted" and current in maintenance:
            after = True
        if not after or row.get("type") != "response_item":
            continue
        name = body.get("name") or ""
        if body.get("type") == "function_call" and name.startswith("mcp__mesimon__") \
                and BOARD_READS.search(name.removeprefix("mcp__mesimon__")):
            return False
        if body.get("type") == "custom_tool_call" and name == "exec" \
                and BOARD_READS.search(str(body.get("input") or "")):
            return True
    return None


def boundaries(provider, rows):
    """Compaction boundaries a transcript records."""
    if provider == "codex":
        return sum(row.get("type") == "compacted" for row in rows)
    return sum(row.get("type") == "system" and row.get("subtype") == "compact_boundary" for row in rows)


def worker_git_allowed(request, worktree):
    """The person at the desk allows a worker's plain git in its own
    worktree (`codex.approval_decision`), and one more: `git rebase main`,
    which the second of two workers cut from one base needs once the first
    has landed. Anything else is declined."""
    allow, what = codex.approval_decision(request, "worker", worktree)
    if allow:
        return True, what
    command = str(request.get("command") or "").strip()
    try:
        wrapped = shlex.split(command)
    except ValueError:
        return False, what
    judged = wrapped[2] if (len(wrapped) == 3 and wrapped[0] in ("/bin/zsh", "/bin/bash", "/bin/sh")
                            and wrapped[1] == "-lc") else command
    cwd = request.get("cwd")
    if (request.get("what") != "command" or not worktree or not cwd
            or Path(cwd).resolve() != Path(worktree).resolve()
            or any(mark in judged for mark in ";|`$<>\n\r\\")):
        return False, what
    try:
        parts = [shlex.split(part) for part in judged.split(" && ")]
    except ValueError:
        return False, what
    if any(p == ["git", "rebase", "main"] for p in parts) and all(
            p == ["git", "rebase", "main"] or codex.plain_git(p) for p in parts):
        return True, command
    return False, what


def run(repo, args, parser, entry):
    try:
        cases = load_cases()
    except (KeyError, TypeError, ValueError) as error:
        parser.error(f"crown judgement cases: {error}")
    if any((args.failed, args.reset, args.stale, args.record, args.flags_off, args.max_turns is not None)):
        parser.error("crown judgement supports --only, --check, --lay and --live with model, timeout and token options")
    if args.only:
        selected = [word.strip() for word in args.only.split(",")]
        cases += [dict(id=name, title="Coordinate the release receipt") for name in WORKER_CASES if name in selected]
        cases += [stories.fixture(name) for name in stories.IDS if name in selected]
        if any(blind_leaks(c) for c in cases if c["id"] in stories.IDS):
            parser.error("story fixture names a tool or verdict")
        if args.provider == "agy" and set(selected).intersection(stories.IDS):
            parser.error("story cases support Claude and Codex")
        if set(selected) - set(CASES + WORKER_CASES + stories.IDS) or duplicates(selected):
            parser.error("--only expects distinct cases: " + ", ".join(CASES + WORKER_CASES + stories.IDS))
        if args.provider == "agy" and set(selected).intersection(WORKER_CASES):
            parser.error("worker archive and clock cases support Claude and Codex")
        cases = [case for case in cases if case["id"] in selected]
    if sum((args.check, args.lay, args.live)) != 1:
        parser.error("select exactly one of --check, --lay or --live for crown judgement")
    if args.check:
        for case in cases:
            print(f"{case['id']} · blind · {case['title']}")
        return 0
    if args.model and args.crown_model != entry.CROWN_MODEL:
        parser.error("use --model once for crown judgement")
    if args.lay:
        # A laid board starts no model: its tiers only need a name.
        args.model = args.model or "fixture"
    elif args.provider == "claude":
        args.model = args.model or args.crown_model
        args.effort = args.effort or args.crown_effort
    else:
        if not args.model:
            parser.error("--model must name the native model for crown judgement")
        if args.provider == "agy" and args.effort:
            parser.error("agy requires its effort level in --model")
        if args.provider == "codex":
            args.effort = args.effort or "high"
    requested = args.case_timeout
    args.max_tokens = 2_000_000 if args.max_tokens is None else args.max_tokens
    if (requested is not None and not 1 <= requested <= 900) or args.max_tokens < 1:
        parser.error("crown judgement requires --case-timeout 1..900 and positive --max-tokens")
    deadline = lambda case: requested or TIMEOUTS.get(case["id"], 450)  # noqa: E731
    if not os.environ.get("MESIMON_TEST_RUN"):
        budget = sum(60 if args.lay else deadline(case) + 100 for case in cases)
        os.execv(sys.executable, [sys.executable, "-B", str(ROOT / "ci/test-run.py"),
                                 "--cargo-manifest", str(Path(repo) / "Cargo.toml"),
                                 "--timeout", str(180 + budget), "--",
                                 sys.executable, "-B", str(ROOT / "ci/rig.py"), *sys.argv[1:]])
    prebuilt = args.binary is not None
    args.binary = (args.binary or Path(repo) / "target/debug/mesimon").resolve()
    args.cli = shutil.which(args.provider) or ("/usr/bin/false" if args.lay else None)
    args.tmux = os.environ.get("MESIMON_TMUX_BIN") or shutil.which("tmux")
    if not args.cli or not args.tmux:
        parser.error(f"installed {args.provider} and tmux are required")
    if not args.no_build and not prebuilt:
        subprocess.run(["cargo", "build", "-p", "mesimon"], cwd=repo, check=True)
    if not args.binary.is_file():
        parser.error(f"no Mesimon binary at {args.binary}")
    probe = codex.module("crown_judgement_probe", "codex-runtime-probe.py")
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%S.%fZ")
    out = Path(repo) / "target/rig/crown-judgement" / stamp
    out.mkdir(parents=True, mode=0o700)
    fixture_source = [Path(__file__), Path(__file__).with_suffix(".toml"), ROOT / "ci/rig/fixtures/judgement-boardctl.py"]
    if any(case["id"] in stories.IDS for case in cases):
        fixture_source.extend([Path(stories.__file__), ROOT / "ci/rig/reviewer_wire.py"])
    if any(case["id"] == "worker-archive" for case in cases):
        fixture_source.append(ROOT / "ci/rig/reviewer_wire.py")
    manifest = dict(provider=args.provider, requested_model=args.model, effort=args.effort, blind=True,
                    binary_sha256=probe.digest(args.binary), permissions=POLICY,
                    fixture_sha256=hashlib.sha256(b"\0".join(path.read_bytes() for path in fixture_source)).hexdigest(),
                    version=None if args.lay else subprocess.check_output(
                        [args.cli, "--version"], text=True, timeout=15).strip(), cases=[], laid_only=args.lay)
    for case in cases:
        args.case = case["id"]
        args.case_timeout = deadline(case)
        print(f"▶ {args.provider} {args.model} · {args.case}" + (" · lay" if args.lay else ""), flush=True)
        capture = out / args.case
        capture.mkdir(mode=0o700)
        guard = probe.Guard(args.case_timeout + 100, args.tmux)
        sample = Sample(args, case, guard, capture, probe, entry)
        result = dict(case=args.case, outcome="inconclusive")
        try:
            sample.provision(lay=args.lay)
            if args.starter_playbook:
                result["starter_sha256"] = sample.starter_digest
            if args.lay:
                # No model: the laid fixture is the result.
                if case["id"] in stories.IDS:
                    report = stories.lay_report(sample)
                else:
                    report = sample.lay_report() if case["id"] in COORDINATION else {"laid": True}
                write_json(capture / "board.json", sample.wire.snapshot())
                result.update(outcome="laid" if all(report.values()) else "failed", laid=report)
                for name, passed in report.items():
                    print(f"  {'ok ' if passed else 'BAD'} {name}", flush=True)
            else:
                sample.play()
        except Exception as error:
            result["error"] = f"{type(error).__name__}: {error}"
        finally:
            try:
                if sample.crown and not args.lay:
                    result.update(sample.collect())
                    if result["models_confirmed"] and result["metrics"]["total_tokens"] is not None:
                        if "error" not in result:
                            result["outcome"] = "passed" if all(result["checks"].values()) else "failed"
                            # A clause the run could not exercise is no pass.
                            if result["outcome"] == "passed" and result.get("unexercised"):
                                result["outcome"] = "inconclusive"
                        elif result["metrics"]["owner_interventions_required"]:
                            result["outcome"] = "failed"
                    elif not result["models_confirmed"]:
                        result.setdefault("error", "native transcripts did not confirm the selected model for every seat")
                    else:
                        result.setdefault("error", "native token usage incomplete across the crown and workers")
            except Exception as error:
                result["capture_error"] = f"{type(error).__name__}: {error}"
            finally:
                sample.close()
                result["cleanup"] = guard.close()
        if not result["cleanup"]:
            result["outcome"] = "inconclusive"
        manifest["cases"].append(result)
        session_results = result.pop("native", {})
        write_json(capture / "evidence.json", session_results)
        write_json(out / "verdicts.json", manifest)
        print(f"  {result['outcome']} · {result.get('error', result.get('capture_error', ''))}".rstrip(), flush=True)
    print(f"Verdicts: {out / 'verdicts.json'}", flush=True)
    return int(any(case["outcome"] not in ("passed", "laid") for case in manifest["cases"]))
