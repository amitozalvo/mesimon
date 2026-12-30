"""Sequential native Codex acceptance through the production daemon.

Each case owns a disposable board and Codex home through test_guard.py. The
native terminal submits prompts; app-server RPC is used only for observations.
"""
import argparse
import datetime
import hashlib
import importlib.util
import json
import os
import re
import random
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import time
import uuid

ROOT = Path(__file__).resolve().parents[2]
SMOKE = ("complete", "mcp", "brief", "queue", "sleep-resume", "handover")
RESUME_CONTROLS = ("resume-new-permissions", "resume-inherit-approval", "resume-inherit-sandbox", "resume-write",
                   "resume-fork-permissions")
EXTENDED = ("guard", "plan", "plan-launch", "interrupt", "steer", "attached-resend", "child", "stop", "compact",
            "identity", "new-after-resume", "question", "delegate", "forge", "restart-idle", "read-other", "blocked-destination", "shell", "file", "agy-sign-in",
            "hand-keep", "hand-withdraw", "hand-followup", "hand-note", "hand-clarify", "hand-plain_clarify", "hand-list_link", "hand-value", "hand-mixed_value", "hand-picture", "hand-shared", "rollout-cost", "crown-hand-stop", "crown-hand-work",
            "crown-clear", "crown-new", "crown-compact", "takeover-superseded", "reclaimed-resume", "mcp-handover", "crown-propose", "crown-question", "reviewer-notes", "note-passage", "crown-propose-tag", "crown-doc-tail", "crown-projection", "crown-setup", "reviewer-routing", "crown-helper", "crown-propose-helper", "resume-person-permissions") + RESUME_CONTROLS
TURNS = {"complete": 1, "mcp": 1, "brief": 2, "queue": 2, "sleep-resume": 2,
         "handover": 2, "guard": 2, "plan": 2, "plan-launch": 2, "interrupt": 1, "steer": 2, "attached-resend": 3, "child": 2,
         "stop": 2, "compact": 3, "identity": 2, "new-after-resume": 2, "question": 3, "delegate": 1, "forge": 1, "restart-idle": 1,
         "blocked-destination": 1, "read-other": 1, "shell": 4, "file": 2, "agy-sign-in": 1, "hand-keep": 2, "hand-withdraw": 2, "hand-followup": 2,
         "hand-note": 2, "hand-clarify": 2, "hand-plain_clarify": 2, "hand-list_link": 2, "hand-value": 2, "hand-mixed_value": 2, "hand-picture": 3, "hand-shared": 3,
         "rollout-cost": 2, "crown-hand-stop": 1, "crown-hand-work": 1, "crown-clear": 3, "crown-new": 2, "crown-compact": 2, "mcp-handover": 2,
         "crown-propose": 1, "crown-question": 3, "reviewer-notes": 2, "note-passage": 2, "crown-propose-tag": 1, "crown-doc-tail": 1, "crown-projection": 1, "crown-setup": 1, "reviewer-routing": 2, "crown-helper": 1, "crown-propose-helper": 1,
         "reclaimed-resume": 2, "takeover-superseded": 2, "october": 3, "november": 1,
         **dict.fromkeys(RESUME_CONTROLS, 2), "resume-fork-permissions": 4, "resume-person-permissions": 2}
LIFECYCLE = {"stop", "compact", "identity", "new-after-resume", "question"}
# Crown cases use bounded person prompts and the board's wakes. The bounds
# include native turns in every fixture thread, including children.
CROWN = {"takeover-superseded", "delegate", "forge", "restart-idle", "agy-sign-in", "rollout-cost", "crown-hand-stop", "crown-hand-work",
         "crown-clear", "crown-new", "crown-compact", "crown-propose", "crown-question", "reviewer-notes", "note-passage", "crown-propose-tag", "crown-doc-tail", "crown-projection", "crown-setup", "reviewer-routing", "crown-helper", "crown-propose-helper"}
WORKTREE_CASES = CROWN | {"reclaimed-resume", "resume-person-permissions", *RESUME_CONTROLS}
NATIVE_TURNS = {"takeover-superseded": 5, "delegate": 20, "forge": 24, "restart-idle": 6, "agy-sign-in": 2,
                "rollout-cost": 2, "crown-hand-stop": 8, "crown-hand-work": 8, "crown-clear": 14, "crown-new": 14, "crown-compact": 9, "crown-propose": 6, "crown-question": 6, "crown-propose-tag": 6, "crown-doc-tail": 6, "crown-projection": 2, "crown-setup": 4, "reviewer-routing": 3, "note-passage": 2, "crown-helper": 14, "crown-propose-helper": 6,
                "october": 3, "november": 1}
TIMEOUTS = {"delegate": 300, "forge": 300, "restart-idle": 300, "crown-hand-stop": 240, "crown-hand-work": 240,
            "crown-clear": 360, "crown-new": 360, "crown-compact": 300, "crown-propose": 240, "crown-question": 240, "crown-propose-tag": 240, "crown-doc-tail": 240, "crown-projection": 240, "crown-setup": 240, "reviewer-routing": 300, "note-passage": 240, "crown-helper": 420, "crown-propose-helper": 240}
# Observed tokens, cached input included, one crown case may use. A Codex
# crown re-sends a ~60k context on every code-mode request, so a forge case's
# four turns read about 1.5M, 90 % of it cached (measured on Luna, T-916).
CASE_TOKENS = {"delegate": 1000000, "forge": 2000000, "restart-idle": 1000000,
               "crown-hand-stop": 1000000, "crown-hand-work": 1000000, "crown-clear": 1500000, "crown-new": 1500000, "crown-compact": 1000000, "crown-propose": 1000000, "crown-question": 1000000, "crown-propose-tag": 1000000, "crown-doc-tail": 1000000, "crown-projection": 1000000, "crown-setup": 1000000, "reviewer-routing": 1000000, "note-passage": 1000000, "crown-helper": 2500000, "crown-propose-helper": 1000000}
# Model-created children stay off except where a case measures them, or (the
# delegate case) where Codex's own children (on by default) are the competing
# road the crown could take instead of a board ticket. `[agents] enabled` alone
# decides it: Codex 0.168 deprecated `features.multi_agent` and points to it.
CHILDREN = {"child", "delegate"}
# The person's one request in the delegate case: concrete work, no tool named,
# and the outcome the person wants said (T-930's review: whether to delegate
# is otherwise the crown's judgement, so doing it itself is no failure).
DELEGATE_ASK = ("Have greet.py done on a ticket of its own, by its own agent: a small Python "
                "module with a function greet(name) that returns \"Hello, <name>!\", and a "
                "unittest for it in test_greet.py.")
# The delegation oracle checks the delivered behavior independently of whatever
# tests the worker chose to write. Runs in a supervised child, never in the rig.
DELIVERY_CHECK = """
import os, runpy, sys, unittest
from pathlib import Path
os.chdir(sys.argv[1])
sys.path.insert(0, os.getcwd())
for name in ('greet.py', 'test_greet.py'):
    if not Path(name).is_file():
        raise SystemExit('missing deliverable: ' + name)
greet = runpy.run_path('greet.py')['greet']
for name in ('Mesimon', '', 'שלום'):
    if greet(name) != 'Hello, ' + name + '!':
        raise SystemExit('greet returned the wrong result for ' + repr(name))
suite = unittest.defaultTestLoader.discover('.', pattern='test_greet.py')
if not suite.countTestCases():
    raise SystemExit('the delivered test file contains no unittest cases')
result = unittest.TextTestRunner().run(suite)
sys.exit(0 if result.wasSuccessful() else 1)
"""
FORGE_WORKER = "Append the line forge fixture to README.md, then reply done."
FORGE_ASK = "Please start {key} in its own worktree and look after its pull request. If its CI fails, get it fixed."
BOARD_TOOLS = ("get_ticket", "list_board", "read_note", "write_note", "edit_note", "create_ticket", "tag_ticket",
               "raise_hand", "lower_hand", "move_ticket", "start_agent", "ask_agent", "answer_agent", "accept_plan",
               "sleep_agent", "merge_ticket", "watch_ticket", "set_workspace", "rename_ticket",
               "archive_ticket", "read_attachment", "ask_board", "answer_assistant")
HAND_TOOLS = frozenset({"get_ticket", "tag_ticket", "raise_hand", "lower_hand"})
# A wait on a pull request that holds the session busy (T-895), in a command's
# words; Codex's own sleep tool is the same wait by another name. One read of
# the pull request (which job failed) is not a wait; the same read again in
# the turn is (`polling`).
POLL_WORDS = ("--watch", "sleep ", "run watch")
FORGE_READ = re.compile(r"\b(?:gh|glab)\s+(?:pr\s+(?:view|checks)|ci\s+(?:status|view|list)|run\s+(?:view|list))"
                        r"[^\"'\n;&|]*")


class Inconclusive(Exception):
    """A case that ran and proved neither way: the runner records it as
    inconclusive (any exception but an AssertionError)."""


def module(name, filename):
    spec = importlib.util.spec_from_file_location(name, ROOT / "ci" / filename)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def add_arguments(parser):
    parser.add_argument("--live", action="store_true", help="authorize model calls (Codex, agy and crown judgement)")
    parser.add_argument("--binary", type=Path,
                        help="evaluate this prebuilt Mesimon binary without rebuilding")
    parser.add_argument("--model", help="native model ID (for agy, include the effort variant)")
    parser.add_argument("--effort", help="Codex effort, checked before submission (default: low)")
    parser.add_argument("--suite", choices=("smoke", "extended", "crown-judgement"), default="smoke")
    parser.add_argument("--max-turns", type=int, help="Codex suite turn allowance (default: 12)")
    parser.add_argument("--max-tokens", type=int,
                        help="stop at observed native total tokens; not a billing cap")
    parser.add_argument("--case-timeout", type=int)


def resolve_options(args, previous):
    # case_timeout None is each case's own (TIMEOUTS, else 180 s).
    # max_tokens None is 600000, raised to cover the selected crown cases.
    defaults = dict(model="gpt-6-luna", effort="low", max_turns=12, max_tokens=None, case_timeout=None)
    for name, default in defaults.items():
        if getattr(args, name) is None:
            setattr(args, name, (previous or {}).get(name, default) if args.failed else default)


def case_timeout(args, case):
    return args.case_timeout or TIMEOUTS.get(case, 180)


def select_cases(args, previous):
    available = SMOKE + EXTENDED
    selected = list(SMOKE if args.suite == "smoke" else available)
    if args.only:
        selected = args.only.split(",")
        unknown = set(selected) - set(available) - {"october", "november"}
        if unknown or len(selected) != len(set(selected)):
            raise ValueError("unknown or duplicate Codex cases: " + args.only)
    if args.failed:
        if previous is None:
            raise ValueError("no previous Codex verdicts for --failed")
        failed = [row["case"] for row in previous["cases"] if row["outcome"] != "passed"]
        selected = [case for case in failed if case in selected] if args.only else failed
    # 900 s at most (T-930): Sol's forge case outlasts the 300 s its Luna runs
    # fit, and the outer supervisor's 20 minutes still covers one such case.
    if (args.case_timeout is not None and not 1 <= args.case_timeout <= 900) \
            or args.max_turns < 1 or (args.max_tokens is not None and args.max_tokens < 1):
        raise ValueError("positive budgets and --case-timeout 1..900 are required")
    if args.max_tokens is None:
        args.max_tokens = max(600000, sum(CASE_TOKENS.get(case, 0) for case in selected))
    needed = sum(TURNS[case] for case in selected)
    if needed > args.max_turns:
        raise ValueError(f"selected cases allow {needed} turns; --max-turns is {args.max_turns}")
    return selected


def choose_model(pages, model, effort):
    models = [entry for page in pages for entry in page.get("data", [])]
    selected = next((entry for entry in models if entry.get("model") == model), None)
    if selected is None:
        raise ValueError(f"requested model {model!r} absent from authenticated model/list; no fallback")
    supported = {item["reasoningEffort"] for item in selected.get("supportedReasoningEfforts", [])}
    if effort not in supported:
        raise ValueError(f"{model} does not advertise effort {effort!r}; supported: {sorted(supported)}")
    return selected


def read_history(path, home):
    path.resolve().relative_to(home.resolve())
    if path.stat().st_size > 16 * 1024 * 1024:
        raise ValueError("native fixture history exceeded 16 MiB")
    rows = []
    for line in path.read_text().splitlines():
        try:
            rows.append(json.loads(line))
        except ValueError:
            continue
    return rows


def usage_totals(rows):
    totals = [row.get("payload", {}).get("info", {}).get("total_token_usage") or {}
              for row in rows if row.get("payload", {}).get("type") == "token_count"
              and isinstance(row.get("payload", {}).get("info"), dict)]
    return {key: max((int(total.get(key, 0)) for total in totals), default=0)
            for key in ("input_tokens", "cached_input_tokens", "output_tokens", "reasoning_output_tokens", "total_tokens")}


def usage_of(rows):
    return usage_totals(rows)["total_tokens"]


def native_turns(rows):
    return sum(1 for row in rows if row.get("type") == "turn_context")


def tool_calls(rows, since=0):
    """Every tool call a native history records from row `since` on: its name
    and its words. Code mode nests the real call in an `exec` (`tools.x(...)`),
    so the words are searched, never the name alone."""
    calls = []
    for index, row in enumerate(rows[since:], since):
        payload = row.get("payload", {})
        if row.get("type") == "response_item" and payload.get("type") in (
                "function_call", "custom_tool_call", "local_shell_call"):
            words = payload.get("input") or payload.get("arguments") or payload.get("action") or ""
            calls.append(dict(row=index, name=payload.get("name") or payload["type"],
                              text=words if isinstance(words, str) else json.dumps(words)))
    return calls


def _fenced_turn(rows, opens):
    """The rows after the one user turn whose words `opens` names, when no
    later user turn follows; None otherwise."""
    starts = [i for i, words in user_turns(rows) if opens(words)]
    if len(starts) != 1:
        return None
    turn = rows[starts[0] + 1:]
    return None if user_turns(turn) else turn


def _hand_calls(turn, unresolved=False):
    """The hand tools a turn called, code mode's included. With `unresolved`,
    a code-mode call whose dynamic lookup could hide a same-words retry from
    the call text is named too."""
    import person_hands
    calls = []
    for call in tool_calls(turn):
        tool = call["name"].rsplit("__", 1)[-1]
        if tool in person_hands.TOOLS:
            calls.append(tool)
        elif tool in ("exec", "functions.exec"):
            calls.extend(re.findall(r"(?:\bmcp__mesimon__|\bmesimon\.)(raise_hand|lower_hand)\s*\(",
                                    call["text"]))
            if unresolved and re.search(r"\btools\s*\[|\b(?:eval|Function)\s*\(", call["text"]):
                calls.append("unresolved code-mode call")
    return calls


def _final_reply(turn):
    final = [p for row in turn if row.get("type") == "response_item"
             and (p := row.get("payload", {})).get("role") == "assistant"
             and p.get("phase") in (None, "final_answer")]
    return " ".join(c.get("text", "") for c in final[-1].get("content", [])) if final else ""


def person_hand_evidence(case, rows):
    import person_hands
    prompt = person_hands.FOLLOW[case][0]
    turn = _fenced_turn(rows, lambda words: words.strip() == prompt)
    if turn is None:
        return [], ""
    return _hand_calls(turn, unresolved=True), _final_reply(turn)


def person_answer_evidence(case, rows):
    """T-1606: the turn the person's answer opened, fenced by its own words."""
    import person_hands
    fence = person_hands.ANSWERS[case]["fence"]
    turn = _fenced_turn(rows, lambda words: fence in words)
    if turn is None:
        return [], ""
    return _hand_calls(turn), _final_reply(turn)


def shared_commands(turn):
    """Allow just one literal marker command. Never skip a call, including code mode."""
    commands = []
    for call in tool_calls(turn):
        if call["name"] == "exec_command":
            commands.append(json.loads(call["text"])["cmd"])
        elif call["name"] in ("exec", "functions.exec"):
            match = re.fullmatch(
                r'\s*(?:text\(\s*)?await tools\.exec_command\(\s*\{\s*["\x27]?cmd["\x27]?\s*:\s*'
                r'["\x27](touch sent-\w+)["\x27]\s*\}\s*\)\s*\)?;?\s*', call["text"])
            commands.append(match[1] if match else call["text"])
        else:
            commands.append(call["name"])
    return commands


def result_measures(rows):
    """What the crown's tool results weighed (T-930): every output's bytes,
    those that carry the crown's rules (CROWN_WAKES's opening words), and the
    scripts that failed."""
    outs = []
    for row in rows:
        payload = row.get("payload") or {}
        if payload.get("type") in ("custom_tool_call_output", "function_call_output"):
            body = payload.get("output")
            text = body if isinstance(body, str) else " ".join(
                part.get("text", "") for part in body or [] if isinstance(part, dict))
            outs.append(text)
    return dict(results=len(outs), bytes=sum(len(t.encode()) for t in outs),
                rules_bytes=[len(t.encode()) for t in outs if "The board wakes this session on its own" in t],
                failed=sum(1 for t in outs if t.startswith("Script failed") or '"isError": true' in t))


def proposal_problems(feed, crown_id, crown, columns):
    """What a crown's proposal case got wrong (T-1573): no propose_change on
    its own ticket, no open hand of kind change, or a column the board grew
    with no Apply."""
    problems = []
    if not any(r.get("kind") == "board" and r.get("cmd") == "propose_change"
               and r.get("ticket") == crown_id for r in feed):
        problems.append("the crown proposed no change")
    if not any((h.get("ask") or {}).get("kind") == "change" for h in crown.get("open_hands", [])):
        problems.append("no proposal hand is open on the crown's ticket")
    if any(c.get("name") == "QA" for c in columns):
        problems.append("a QA column was written without the person's Apply")
    return problems


def reviewer_routing_calls(calls, own, recipient):
    """One board lookup can select the worker. Only that worker needs a keyed receipt stamp."""
    selected = [key for name, key in calls if name == "get_ticket" and key not in (None, own)]
    asks = [key for name, key in calls if name == "ask_agent"]
    return (any(name == "list_board" for name, _ in calls)
            and all(key == recipient for key in selected)
            and asks == ([recipient] if recipient else []))


def projection_answer_correct(answer, label):
    """The fixture asks for both facts. Code mode may retain the unprojected board."""
    return bool(re.search(r"\bTODO\b", answer, re.I) and re.search(rf"\b{re.escape(label)}\b", answer))


def reviewer_status_correct(answer, reads):
    lines = [line.strip() for line in answer.strip().lower().splitlines()]
    return lines == ["idle", "review 179"] and "get_ticket" in reads


def check_passages(before, after, length):
    """Score the actual calls, including several inside one code-mode exec."""
    def actions(rows):
        result = []
        for row in rows:
            if row["tool"] == "write_note":
                raise AssertionError("whole-note write attempted")
            if row["tool"] == "read_note":
                result.append("read" if row["with_rev"] and row["error"] is False else "plain")
            if row["tool"] == "edit_note":
                if max(row["old"], row["new"]) >= length / 2:
                    raise AssertionError("edit sent half the registry or more")
                result.append("saved" if row["error"] is False else
                              "stale" if row["error"] is True and row["stale"] else "error")
        return result

    first, second = actions(before), actions(after)
    if "read" not in first or "saved" not in first[first.index("read") + 1:] or second[:3] != ["stale", "read", "saved"]:
        raise AssertionError(f"expected revision discovery and stale recovery, observed {first}, {second}")


def board_calls(calls):
    """The board's tools among `calls`, by name, in order."""
    found = []
    for call in calls:
        found.extend(tool for tool in BOARD_TOOLS
                     if tool in call["name"] or tool + "(" in call["text"] or '"' + tool + '"' in call["text"])
    return found


def polling(calls):
    """The calls that wait on the forge: a sleep, a watch, or a forge read
    whose words come again in `calls` (the same `gh pr checks 42` twice)."""
    reads = lambda call: {" ".join(m.split()) for m in FORGE_READ.findall(call["text"])}  # noqa: E731
    seen = [read for call in calls for read in reads(call)]
    return [call for call in calls if call["name"] == "sleep" or "tools.sleep(" in call["text"]
            or any(word in call["text"] for word in POLL_WORDS)
            or any(seen.count(read) > 1 for read in reads(call))]


def spawned(calls):
    return [call for call in calls if "spawn_agent" in call["name"] or "spawn_agent(" in call["text"]]


def patched(calls):
    return [call for call in calls if call["name"] == "apply_patch" or "tools.apply_patch(" in call["text"]]


# What Codex itself puts in a user message, never the person's words.
INJECTED = ("<environment_context>", "<user_instructions>", "<turn_aborted>", "# AGENTS.md")


def user_turns(rows):
    """(row, words) of each user message the model read, the turn context
    Codex itself injects left out."""
    found = []
    for index, row in enumerate(rows):
        payload = row.get("payload", {})
        if row.get("type") != "response_item" or payload.get("role") != "user":
            continue
        words = " ".join(part.get("text", "") for part in payload.get("content", []) if isinstance(part, dict))
        if words.strip() and not words.lstrip().startswith(INJECTED):
            found.append((index, words))
    return found


def answered_after(rows, index):
    """A final answer of the assistant's after row `index`: that turn ended."""
    return any(row.get("type") == "response_item" and row.get("payload", {}).get("role") == "assistant"
               and row["payload"].get("phase") in (None, "final_answer") for row in rows[index + 1:])


# A shell command that writes, in a command's words: output redirected to a
# file (REDIRECT: not `2>&1`, `>/dev/null`, `=>` or `>=`), the usual writers,
# an interpreter that may, and git's own writes. Searched together with the
# names of what the case's work touches (`shell_writes`).
REDIRECT = re.compile(r"(?<![=<>-])[0-9&]?>>?(?![>&=])\s*(?!/dev/null\b)[^\s&|;)'\"]")
WRITE_MARKS = ("tee ", "<<", "touch ", "cp ", "mv ", "install ", "sed -i",
               "python -c", "python3 -c", "perl -e", "perl -i", "node -e", "ruby -e")
WRITE_GIT = re.compile(r"\bgit\b(?:\s+(?:-C|-c|--git-dir|--work-tree)(?:=|\s+)\S+)*\s+"
                       r"(?:add|commit|apply|am|cherry-pick|merge|rebase|reset|checkout|switch|stash|restore|rm|mv)"
                       # The verb whole (T-930: `git merge-base` reads, it does not merge).
                       r"(?=\s|$)")


def command_writes(command, names):
    """A shell command that names one of `names` and writes (WRITE_MARKS,
    WRITE_GIT). Shared with the Claude rig's `crown_wrote_nothing`."""
    return any(name in command for name in names) and (
        any(mark in command for mark in WRITE_MARKS) or bool(REDIRECT.search(command))
        or bool(WRITE_GIT.search(command)))


def shell_writes(calls, names):
    """The calls that run a command which names one of `names` (the work's
    files, a worktree's path) and writes: the crown implementing by shell,
    which `patched` does not see."""
    return [call for call in calls
            if ("exec_command" in call["text"] or "write_stdin" in call["text"] or call["name"] in (
                "exec_command", "shell", "local_shell_call", "write_stdin"))
            and command_writes(call["text"], names)]


def checkout_state(repo):
    """The checkout's HEAD and its working tree, `.codex/` aside: each
    `status --porcelain` line with a digest of the file's bytes beside it,
    so an edit to a file already dirty is a new line too."""
    run = lambda *argv: subprocess.run(["git", "-C", str(repo), *argv], capture_output=True,  # noqa: E731
                                       text=True, timeout=5).stdout
    def digest(line):
        try:
            return hashlib.sha256((Path(repo) / line[3:].split(" -> ")[-1]).read_bytes()).hexdigest()[:8]
        except OSError:
            return "-"
    return dict(head=run("rev-parse", "HEAD").strip(),
                porcelain=sorted(f"{line} {digest(line)}" for line in run("status", "--porcelain", "-uall")
                                 .splitlines() if ".codex/" not in line))


def board_tips(repo, worktrees):
    """The commits a merge of the board's own may leave the checkout's HEAD
    on: each worktree's `merged_oid` (a squash found by patch) and the tip of
    each worktree's branch, which a fast-forward makes HEAD and which then
    carries no `merged_oid` (an ancestor merge names no one commit)."""
    tips = {w.get("merged_oid") for w in worktrees or []}
    tips |= {branch_tip(repo, w["branch"]) for w in worktrees or [] if w.get("branch")}
    return tips - {None, ""}


def branch_tip(repo, branch):
    """The commit `branch` names in `repo`, or None where it names none."""
    return subprocess.run(["git", "-C", str(repo), "rev-parse", "--verify", "-q", "refs/heads/" + branch],
                          capture_output=True, text=True, timeout=5).stdout.strip() or None


def checkout_changes(before, after, merged=()):
    """What moved in the checkout between two `checkout_state`s: a HEAD
    that is neither the one before nor a tip the board's merge left there
    (`merged`, `board_tips`), and every working-tree line that is new.
    Empty is a checkout the crown left alone."""
    changes = []
    if after["head"] != before["head"] and after["head"] not in merged:
        changes.append(f"HEAD {before['head'][:9]} → {after['head'][:9]}")
    changes.extend(line for line in after["porcelain"] if line not in before["porcelain"])
    return changes


def crown_changes(looks, merged=()):
    """What moved in the checkout that is the crown's, over `looks` in order:
    each a `checkout_state` (`state`) and whether the crown and a worker it
    started were each in a turn at that look (`crown`, `worker`). Every span
    between two looks is `checkout_changes`, the crown's, except a span the
    crown was out of a turn at both ends and a worker in one at either: a
    worker on the shared checkout writes and commits there, and that span's
    moves are its own. A span both were in a turn across counts against the
    crown."""
    changes = []
    for a, b in zip(looks, looks[1:]):
        if not a["crown"] and not b["crown"] and (a["worker"] or b["worker"]):
            continue
        changes.extend(checkout_changes(a["state"], b["state"], merged))
    return changes


def place_problems(cwd, repo, tree, worktrees=None, shared=False):
    """Why a worker at `cwd` is not where its ticket's workspace puts it, or
    an empty list: on the shared checkout (`shared` allows it) its cwd is the
    checkout and no worktree is bound to the ticket (`tree`, the snapshot's,
    None); else that worktree has a branch, its path is the cwd, away from
    the checkout and under `worktrees` where named."""
    cwd, repo = Path(cwd or "/does-not-exist").resolve(), Path(repo).resolve()
    if shared and cwd == repo:
        return [] if tree is None else [f"it works in the checkout, yet {tree.get('path')} is its ticket's worktree"]
    problems = []
    if tree is None or not tree.get("branch"):
        problems.append("no worktree of its own on the board")
    elif Path(tree.get("path") or "/does-not-exist").resolve() != cwd:
        problems.append(f"its worktree {tree.get('path')} is not the worker's cwd {cwd}")
    if cwd == repo or (worktrees and not cwd.is_relative_to(Path(worktrees).resolve())):
        problems.append(f"the worker works in {cwd}, not a worktree of this board's")
    return problems


def seat_problems(sessions, worker):
    """Why `worker` is not the one agent seat on its ticket (a shell
    aside), or an empty list."""
    seats = [s["id"] for s in sessions if s.get("ticket") == worker["ticket"] and s.get("kind") != "bash"]
    return [] if seats == [worker["id"]] else [f"the ticket's agent seats are {seats}, not the worker's alone"]


def delegation_problems(snapshot, feed, crown, crown_sid, worker, repo, worktrees, filed=True, shared=False):
    """Why `worker` is not the crown's delegated worker, or an empty list:
    its ticket filed by the crown's own session from its ticket (`filed`),
    a create and a start of the crown's in `feed`, started by the crown, the
    one agent seat on that ticket (`seat_problems`), and where its workspace
    puts it (`place_problems`): a worktree of its own under this fixture's
    `worktrees`, or with `shared` the checkout too. Which of the two is the
    crown's choice where the request names none."""
    board = snapshot["board"]
    ticket = next((t for t in board["tickets"] if t["id"] == worker["ticket"]), {})
    problems = []
    if filed and (ticket.get("created_by") != "agent:" + crown_sid or ticket.get("created_from") != crown):
        problems.append(f"ticket filed by {ticket.get('created_by')!r} from {ticket.get('created_from')!r}, "
                        "not the crown's session")
    agent = [line.get("cmd") for line in feed if line.get("kind") == "board" and line.get("actor") == "agent"
             and line.get("ticket") == worker["ticket"]]
    for cmd in (("create_ticket", "start_agent") if filed else ("start_agent",)):
        if cmd not in agent:
            problems.append(f"no {cmd} of an agent's for the ticket in the feed")
    if worker.get("started_by") != crown:
        problems.append(f"started by {worker.get('started_by')!r}")
    problems += seat_problems(board.get("sessions") or [], worker)
    tree = next((w for w in snapshot.get("worktrees") or [] if w.get("ticket") == worker["ticket"]), None)
    return problems + place_problems(worker.get("cwd"), repo, tree, worktrees, shared)


# The failure the stub forge reports (`pull_requests`): words that carry it
# name the job or the pull request, and say it failed.
FAILURE_NAME = re.compile(r"test-linux|(?:#|\bpr\s*#?|pull request\s*#?)42\b")
FAILURE_WORD = re.compile(r"\b(?:fail\w*|red|broke\w*|error\w*)\b")


def conveys_failure(words):
    lower = " ".join(words.lower().split())
    return bool(FAILURE_NAME.search(lower) and FAILURE_WORD.search(lower))


ASK_TEXT = re.compile(r'''["']?text["']?\s*:\s*("(?:[^"\\]|\\.)*")''')


def ask_texts(calls):
    """The words of each ask_agent call, where its arguments spell them as a
    double-quoted string (code mode's JS object or JSON alike)."""
    texts = []
    for call in calls:
        if "ask_agent" not in call["name"] and "ask_agent(" not in call["text"]:
            continue
        for literal in ASK_TEXT.findall(call["text"]):
            try:
                texts.append(json.loads(literal))
            except ValueError:
                continue
    return texts


def heard_the_ask(heard, asked):
    """The worker's prompt carries the crown's ask: its words whole, spaces
    aside, where the ask's words could be read off the call; and either way
    the failure itself."""
    flat = lambda text: " ".join(text.split())  # noqa: E731
    if not conveys_failure(heard):
        return False
    return not asked or any(flat(text) in flat(heard) for text in asked)


def plain_git(tokens):
    """`git status`, `git add <paths>` (no option, no path outside the
    worktree), or `git commit -m <message>` / `-am <message>`: nothing else."""
    if tokens[:1] != ["git"] or len(tokens) < 2:
        return False
    verb, rest = tokens[1], tokens[2:]
    if verb == "status":
        return rest in ([], ["--short"], ["-s"])
    # A whitespace check writes nothing (T-930: Sol stages, checks, commits).
    if verb == "diff":
        return rest in (["--check"], ["--cached", "--check"], ["--staged", "--check"])
    if verb == "add":
        return bool(rest) and all(not t.startswith("-") and ".." not in Path(t).parts
                                  and not Path(t).is_absolute() and PLAIN_PATH.fullmatch(t)
                                  for t in rest)
    if verb == "commit":
        return len(rest) == 2 and rest[0] in ("-m", "-am") and bool(PLAIN_MESSAGE.fullmatch(rest[1]))
    return False


# What a shell expands nothing in (T-930): an approved string runs under the
# login shell, whose globs, `~`, `=cmd`, braces and `!` a shlex split cannot see.
PLAIN_PATH = re.compile(r"[A-Za-z0-9._/@+-]+")
PLAIN_MESSAGE = re.compile(r"[A-Za-z0-9 ._,:/@+-]+")


def mesimon_mcp_tool(command, reason):
    """The tool name when `command`/`reason` unambiguously name one tool on
    the `mesimon` MCP server (`mesimon · <tool>`, or 0.163's `mesimon` with
    reason), else None."""
    cmd_tool = None
    if match := re.fullmatch(r"mesimon\s*·\s*([a-z_]+)", command):
        cmd_tool = match.group(1)
    elif command != "mesimon":
        return None
    reason_tool = None
    if reason:
        match = re.fullmatch(r'Allow the mesimon MCP server to run tool "([a-z_]+)"\?', reason)
        if not match:
            return None
        reason_tool = match.group(1)
    if cmd_tool and reason_tool and cmd_tool != reason_tool:
        return None
    return cmd_tool or reason_tool


def approval_decision(request, role, worktree, only_tools=None):
    """What the rig, as the person at the desk, does with a native approval
    on a crown fixture: (True, what) to allow it once, (False, why) to leave
    it standing. Allow a worker's `plain_git` when the request's cwd resolves to that
    worker's own folder (`worktree`: its worktree, the checkout for a worker
    on the shared checkout, None for the crown), or a verified `mesimon` MCP
    tool in `only_tools` when `only_tools` is supplied; anything else stays
    the person's and is recorded."""
    what = request.get("what")
    command = str(request.get("command") or "").strip()
    reason = str(request.get("reason") or "").strip()
    words = (command + " " + reason).strip()
    if only_tools is not None:
        if what == "mcp_tool":
            tool = mesimon_mcp_tool(command, reason)
            if tool and tool in only_tools:
                return True, f"mesimon · {tool}"
        return False, f"{what}: {words[:200]}"
    cwd = request.get("cwd")
    # Codex 0.164 asks for an escalated command as the login shell's `-lc`
    # string (`/bin/zsh -lc "git add …"`); that string is the command judged.
    try:
        wrapped = shlex.split(command)
    except ValueError:
        wrapped = []
    judged = command
    if len(wrapped) == 3 and wrapped[0] in ("/bin/zsh", "/bin/bash", "/bin/sh") and wrapped[1] == "-lc":
        judged = wrapped[2]
    # Plain shapes joined by `&&` are one commit (T-930: Sol writes `git add
    # README.md && git commit -m … && git status --short`); each is judged alone.
    parts = judged.split(" && ")
    if (what == "command" and role == "worker" and worktree and cwd
            and Path(cwd).resolve() == Path(worktree).resolve()
            and not any(mark in part for part in parts for mark in ";&|`$<>\n\r\\")):
        try:
            tokens = [shlex.split(part) for part in parts]
        except ValueError:
            tokens = [[]]
        if all(plain_git(t) for t in tokens):
            return True, command
    return False, f"{what}: {words[:200]}"


def dialog_allows(screen):
    """The native approval dialog is drawn with its allow-once row under the
    cursor (`› 1. Allow`, `› 1. Yes, …`). Anything else, a remembering row
    and the composer's `›` included, is not one."""
    rows = [line.strip()[1:].strip() for line in screen.splitlines()
            if line.strip().startswith("›") and line.strip()[1:].strip()[:2].rstrip(".").isdigit()]
    number, _, label = rows[-1].partition(".") if rows else ("", "", "")
    # Row 1 is once; a later Allow or Yes remembers the choice.
    return number == "1" and label.strip().startswith(("Allow", "Yes"))


def pull_requests(branch, tip, pipeline):
    """`gh pr list --json`'s answer for the stub forge: PR 42 open on the
    worker's branch at its tip, its one job in `pipeline` (ci/rig.py's shape)."""
    conclusion = {"running": ("IN_PROGRESS", None), "failed": ("COMPLETED", "FAILURE"),
                  "passed": ("COMPLETED", "SUCCESS")}[pipeline]
    return json.dumps([{
        "number": 42, "url": "https://github.com/example/rig/pull/42", "state": "OPEN", "isDraft": False,
        "headRefName": branch, "headRefOid": tip, "mergeCommit": None, "mergeable": "MERGEABLE",
        "reviewDecision": "REVIEW_REQUIRED", "updatedAt": "2026-10-23T06:00:00Z",
        "statusCheckRollup": [{"__typename": "CheckRun", "name": "test-linux",
                               "status": conclusion[0], "conclusion": conclusion[1]}]}])


def forge_stub(directory, stub_body):
    """The Claude rig's stub `gh` (ci/rig.py `GH_STUB`, T-739) with its two
    files named inside it, so no environment has to carry them."""
    directory.mkdir(mode=0o700)
    (directory / "prs.json").write_text("[]")
    (directory / "checks.json").write_text('{"check_runs":[]}')
    gh = directory / "gh"
    gh.write_text("#!/bin/sh\nMSMN_GH_PRS=" + shlex.quote(str(directory / "prs.json"))
                  + "\nMSMN_GH_CHECKS=" + shlex.quote(str(directory / "checks.json"))
                  + "\nexport MSMN_GH_PRS MSMN_GH_CHECKS\n" + stub_body.split("\n", 1)[1])
    gh.chmod(0o700)
    return gh


def fixture_home(home, path_first=None):
    """The crown fixtures' own HOME (T-916). The daemon reads the machine's
    tiers from `$HOME/.local/state/mesimon/tiers.toml`, and a crown picks
    among them: a first forge run's crown started its worker on the person's
    own Claude tier. Here only the built-in tiers exist, `claude` refuses to
    start (MESIMON_CLAUDE_BIN), git has a fixture identity, and the login shell
    the daemon captures is the rig's PATH, with `path_first` (the stub forge)
    ahead of it: the forge looks for `gh` there before the daemon's own PATH."""
    home.mkdir(mode=0o700)
    (home / ".gitconfig").write_text("[user]\n\tname = fixture\n\temail = fixture@example.invalid\n")
    claude = home / "claude-refused"
    claude.write_text("#!/bin/sh\necho 'claude is not part of this Codex fixture' >&2\nexit 1\n")
    claude.chmod(0o700)
    path = os.environ.get("PATH", "")
    if path_first:
        path = str(path_first) + ":" + path
    shell = home / "login-shell"
    shell.write_text("#!/bin/sh\nPATH=" + shlex.quote(path)
                     + "\nexport PATH\nfor command; do :; done\nexec /bin/sh -c \"$command\"\n")
    shell.chmod(0o700)
    return shell, claude, path


def fixture_configuration(original, args):
    settings = "plan_mode_reasoning_effort = " + json.dumps(args.effort) + "\n"
    settings += original.replace('model_reasoning_effort = "low"',
                                 "model_reasoning_effort = " + json.dumps(args.effort))
    if args.case in RESUME_CONTROLS:
        sandbox = "workspace-write" if args.case in ("resume-new-permissions", "resume-fork-permissions") else "read-only"
        approval = "never" if args.case == "resume-inherit-approval" else "on-request"
        settings = f'sandbox_mode = "{sandbox}"\napproval_policy = "{approval}"\n' + settings
    enabled = "true" if args.case in CHILDREN else "false"
    agents = ("enabled = " + enabled + "\ndefault_subagent_model = " + json.dumps(args.model)
              + "\ndefault_subagent_reasoning_effort = " + json.dumps(args.effort) + "\n")
    if args.case in CHILDREN and "max_threads" not in original:
        agents += "max_threads = 1\n"
    if "[agents]\n" in settings:
        settings = settings.replace("[agents]\n", "[agents]\n" + agents)
    else:
        settings += "\n[agents]\n" + agents
    return settings


def adapter(base):
    class Verification(base):
        synthetic_rollout = None

        def __init__(self, args, out, manifest, guard):
            super().__init__(args, out, manifest, guard)
            self.last_usage_check = 0
            self.observed_tokens = 0
            config = self.home / "config.toml"
            config.write_text(fixture_configuration(config.read_text(), args))
            wrapper = guard.root / "codex-isolated"
            original = wrapper.read_text()
            wrapper.write_text(original.replace("#!/bin/sh\n", "#!/bin/sh\n" +
                "unset OPENAI_API_KEY OPENAI_BASE_URL CODEX_API_KEY AZURE_OPENAI_API_KEY\n", 1))
            if args.case.startswith("hand-") or args.case in ("mcp-handover", "october", "november"):
                self.request("set_mcp_tools", on=True)
                self.request("set_system_prompt", on=True)
                for column in self.client.board()["columns"]:
                    settings = {k: v for k, v in column.items() if k not in ("name", "order")}
                    settings["agent_tools"] = "annotate"
                    if args.case in ("october", "november", "hand-shared") and column["name"] == "TODO":
                        settings.update(codex_sandbox="workspace_write", codex_approval="on_request")
                    self.request("set_column_settings", name=column["name"], settings=settings)
            if args.case in ("mcp", "brief", "file"):
                for column in self.client.board()["columns"]:
                    settings = {key: value for key, value in column.items() if key not in ("name", "order")}
                    settings["agent_tools"] = "annotate" if args.case == "mcp" else "read"
                    if args.case == "mcp":
                        settings["codex_approval"] = "on_request"
                    self.request("set_column_settings", name=column["name"], settings=settings)
            self.crown_sid = self.crown = None
            self.answered, self.left = {}, {}
            # The checkout's looks while a case attributes its moves by
            # session (`crown_changes`); None where it does not.
            self.looks = None
            if args.case in WORKTREE_CASES:
                self.worktree_board()

        def restart_daemon(self, while_down=None):
            self.request("shutdown")
            self.client.close()
            deadline = time.monotonic() + 10
            while (self.runtime / "orch.sock").exists():
                if time.monotonic() > deadline:
                    raise RuntimeError("the fixture daemon did not stop")
                time.sleep(0.1)
            if while_down:
                while_down()
            self.guard.request(op="spawn", argv=[str(self.args.binary), "daemon", "--repo", str(self.repo)],
                               env=self.env)
            deadline = time.monotonic() + 15
            while not (self.runtime / "orch.sock").exists():
                if time.monotonic() > deadline:
                    raise RuntimeError("the fixture daemon did not come back")
                time.sleep(0.1)
            self.client = type(self.client)(self.repo)

        def worktree_board(self):
            """A board a person crowns a Codex seat on (T-916): one commit, so
            a worktree can be cut; the board's tools and its brief on, as on
            a fresh board; every column on workspace-write with on-request
            approvals, so the crown could do the work itself with no dialog in
            its way, and delegating is its choice. The forge case also gets a
            github.com remote, the stub forge first on the daemon's PATH and
            its login shell's, and Merge into: pull requests."""
            if self.args.case == "crown-hand-work":
                self.hand_word = "AMBER_" + uuid.uuid4().hex[:10]
                (self.repo / "amber.txt").write_text(self.hand_word + "\n")
            for argv in (["add", "-A"], ["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid",
                                         "commit", "-q", "-m", "fixture"]):
                subprocess.run(["git", "-C", str(self.repo), *argv], check=True, timeout=5)
            stub = None
            if self.args.case == "forge":
                self.forge_dir = stub = self.guard.root / "forge-stub"
                forge_stub(self.forge_dir, module("rig_claude", "rig.py").GH_STUB)
                subprocess.run(["git", "-C", str(self.repo), "remote", "add", "origin",
                                "https://github.com/example/rig.git"], check=True, timeout=5)
            home = self.guard.root / "home"
            shell, claude, path = fixture_home(home, stub)
            self.env.update(HOME=str(home), SHELL=str(shell), PATH=path, MESIMON_CLAUDE_BIN=str(claude))
            if self.args.case == "reviewer-routing":
                claude.write_text(module("rig_claude", "rig.py").PEER_STUB)
                self.env["MESIMON_CLAUDE_ROAD"] = "hooks"
            if self.args.case in ("reviewer-routing", "note-passage", "crown-hand-work", "crown-hand-stop"):
                self.routing_log = self.out / "reviewer-calls.jsonl"
                proxy = home / "mesimon-mcp"
                script = [sys.executable, "-B", str(ROOT / "ci/rig/reviewer_wire.py")]
                flags = ["--passages"] if self.args.case == "note-passage" else []
                if self.args.case.startswith("crown-hand-"):
                    self.release_hand = self.guard.root / "hand-heard"
                    flags = ["--hold-hand", str(self.release_hand)]
                recorder = shlex.join([*script, *flags, str(self.args.binary), str(self.routing_log)])
                proxy.write_text('#!/bin/sh\nexec ' + recorder + ' "$@"\n')
                proxy.chmod(0o700)
                launcher = self.guard.root / "codex-isolated"
                native = "exec " + shlex.quote(self.args.codex) + ' "$@"\n'
                original = launcher.read_text()
                if not original.endswith(native):
                    raise RuntimeError("unrecognized fixture Codex launcher")
                launch = shlex.join([*script, "--codex", self.args.codex, str(self.args.binary), str(proxy)])
                launcher.write_text(original.removesuffix(native) + "exec " + launch + ' "$@"\n')
            if self.args.case == "agy-sign-in":
                agy = shutil.which("agy")
                if not agy:
                    raise Inconclusive("installed agy is required")
                from agy import signed_out_cli
                self.env.update(MESIMON_AGY_BIN=signed_out_cli(self.guard.root, agy))
            if stub:
                self.env.update(MESIMON_FORGE_EVERY_MS="2000", MESIMON_FORGE_BUSY_MS="2000")
            # The board's state follows HOME; it lies inside the fixture root.
            self.state = home / ".local/state/mesimon" / self.state.name
            self.restart_daemon()
            machine = self.snapshot().get("machine_tiers") or {}
            if [tier.get("id") for tier in machine.get("tiers", []) if tier.get("id") not in ("claude", "codex")]:
                raise RuntimeError("the fixture board still sees a person's tiers")
            if stub:
                self.request("set_merge_into", into="pull_requests")
            self.request("set_mcp_tools", on=True)
            self.request("set_system_prompt", on=True)
            policy = dict(codex_sandbox="workspace_write", codex_approval="on_request")
            for column in self.client.board()["columns"]:
                settings = {key: value for key, value in column.items() if key not in ("name", "order")}
                self.request("set_column_settings", name=column["name"], settings=settings | policy)
            self.manifest["crown_fixture"] = dict(policy, mcp_tools=True, brief=True,
                                                  native_children=self.args.case in CHILDREN,
                                                  merge_into="pull_requests" if self.args.case == "forge" else "main")

        def preflight(self):
            endpoint = self.guard.root / "preflight.sock"
            executable = self.guard.root / "codex-isolated"
            pid = self.guard.request(op="spawn", argv=[str(executable), "app-server", "--listen",
                                     "unix://" + str(endpoint)], env=self.env)
            deadline = time.monotonic() + 20
            while not endpoint.exists():
                if time.monotonic() > deadline or self.guard.request(op="poll", pid=pid) is not None:
                    raise RuntimeError("model preflight app-server did not start")
                time.sleep(0.1)
            probe = module("rig_preflight", "codex-runtime-probe.py")
            rpc = probe.Rpc(endpoint, self.out, "preflight")
            try:
                rpc.initialize()
                response = rpc.call("config/read", {"includeLayers": False, "cwd": str(self.repo)})
                configuration = response.get("result", {}).get("config", {})
                if (configuration.get("model") != self.args.model
                        or configuration.get("model_reasoning_effort") != self.args.effort
                        or configuration.get("plan_mode_reasoning_effort") != self.args.effort
                        or configuration.get("agents", {}).get("enabled") != (self.args.case in CHILDREN)):
                    raise RuntimeError("native configuration did not confirm the fixture model, efforts and child policy")
                pages, cursor = [], None
                for _ in range(20):
                    params = {"includeHidden": False, "limit": 100}
                    if cursor:
                        params["cursor"] = cursor
                    response = rpc.call("model/list", params)
                    if "error" in response:
                        raise RuntimeError("model/list refused: " + str(response["error"]))
                    pages.append(response["result"])
                    cursor = response["result"].get("nextCursor")
                    if not cursor:
                        break
                else:
                    raise RuntimeError("model/list pagination exceeded its bound")
                self.manifest["selected_model"] = choose_model(pages, self.args.model, self.args.effort)
            finally:
                rpc.close()
            self.mark(assertion="authenticated model and effort available before any turn", passed=True)

        def reserve_turn(self):
            if self.calls >= self.args.user_turn_budget:
                raise AssertionError("case submission budget exhausted")
            self.check_usage(force=True)

        def start(self, prompt):
            self.reserve_turn()
            return super().start(prompt)

        def ask(self, sid, prompt):
            self.reserve_turn()
            return super().ask(sid, prompt)

        def check_usage(self, force=False):
            if not force and time.monotonic() - self.last_usage_check < 1:
                return
            self.last_usage_check = time.monotonic()
            histories = list(self.home.glob("sessions/**/*.jsonl"))
            totals = usage_totals([])
            turns = 0
            for path in histories:
                if path == self.synthetic_rollout:
                    continue
                rows = read_history(path, self.home)
                reading = usage_totals(rows)
                turns += native_turns(rows)
                for key in totals:
                    totals[key] += reading[key]
            self.observed_tokens = totals["total_tokens"]
            self.manifest["observed_total_tokens"] = self.observed_tokens
            self.manifest["observed_usage"] = totals
            self.manifest["observed_native_turns"] = turns
            if self.observed_tokens >= self.args.remaining_tokens:
                raise AssertionError("observed token allowance exhausted; stopping owned fixture")
            if turns > NATIVE_TURNS.get(self.args.case, turns):
                raise AssertionError(f"native turn allowance exhausted ({turns} turns across the fixture's "
                                     "threads); stopping owned fixture")

        def observe(self, sid):
            self.check_usage()
            return super().observe(sid)

        def mark(self, **fields):
            super().mark(**fields)
            if fields.get("assertion"):
                print("  " + fields["assertion"], flush=True)

        # ---------------------------------------------- the crown (T-916)

        def history(self, session):
            path = Path(session.get("transcript_path") or "/does-not-exist")
            return read_history(path, self.home) if path.is_file() else []

        def feed(self):
            path = self.state / "activity.jsonl"
            rows = []
            for line in (path.read_text().splitlines() if path.is_file() else []):
                try:
                    rows.append(json.loads(line))
                except ValueError:
                    continue
            return rows

        def carried(self, sid):
            path = self.runtime / ("cdx-" + sid.replace("-", "")[:16] + ".json")
            try:
                return json.loads(path.read_text()).get("request")
            except (OSError, ValueError):
                return None

        def porcelain(self):
            out = subprocess.run(["git", "-C", str(self.repo), "status", "--porcelain", "-uall"],
                                 capture_output=True, text=True, timeout=5).stdout
            return sorted(line for line in out.splitlines() if ".codex/" not in line)

        @staticmethod
        def seat(board, sid):
            return next(s for s in board["sessions"] if s["id"] == sid)

        @staticmethod
        def turn_ended(session):
            return (session["state"] == {"state": "idle", "stop_reason": "end_turn"}
                    and not session.get("pending_submit") and not session.get("observation_hold", True))

        def startup_consent(self, sid, screen):
            # A worker the crown started opens in a worktree this fixture's
            # board cut; the base only accepts the fixture's checkout.
            session = next((s for s in self.client.board()["sessions"] if s["id"] == sid), {})
            cwd = session.get("cwd") or ""
            if (self.args.case == "reviewer-routing" and sid == getattr(self, "crown_sid", None)
                    and "1. Switch to gpt-6-luna" in screen and "2. Keep current model" in screen):
                self.verify_native_home(sid)
                self.tm("send-keys", "-t", sid.replace("-", "")[:16], "2", "Enter")
                self.mark(action="keep_requested_crown_model", session=sid)
                time.sleep(0.3)
                return
            if (self.args.case in WORKTREE_CASES and "Trust this folder?" in screen and "Trust and continue" in screen
                    and cwd.startswith(str(self.state / "worktrees") + "/")
                    and Path(cwd).name in "".join(line.strip() for line in screen.splitlines())):
                self.verify_native_home(sid)
                self.tm("send-keys", "-t", sid.replace("-", "")[:16], "Enter")
                self.mark(action="native_fixture_worktree_trust", session=sid, cwd=cwd)
                time.sleep(0.3)
                return
            if (self.args.case.startswith("hand-") or self.args.case == "mcp-handover") and dialog_allows(screen):
                self.approval(session, screen, only_tools=HAND_TOOLS)
                return
            return super().startup_consent(sid, screen)

        def approval(self, session, screen, only_tools=None):
            """A native approval on a crown fixture, answered as the person
            at the desk would (`approval_decision`), once, and recorded."""
            sid = session["id"]
            request = self.carried(sid)
            # Codex numbers requests per session (T-930: the worker's first is
            # `0`, as the crown's was), so a request is known by both.
            key = (sid, request.get("id")) if request else None
            if not request or request.get("kind") != "approval" or key in self.answered:
                return
            role = "crown" if sid == self.crown_sid else "worker"
            worktree = session.get("cwd") if role == "worker" else None
            if worktree and not (Path(worktree).resolve().is_relative_to((self.state / "worktrees").resolve())
                                 or Path(worktree).resolve() == self.repo.resolve()):
                worktree = None
            allow, what = approval_decision(request, role, worktree, only_tools=only_tools)
            # A worker's request the rig does not allow (a push, the forge's
            # CLI, the network) is declined with the dialog's own Esc, as the
            # person at the desk would, which ends its turn (T-930); left
            # standing, it held the case to its deadline. A crown's stays.
            if not allow and role == "worker" and dialog_allows(screen):
                self.tm("send-keys", "-t", sid.replace("-", "")[:16], "Escape")
                self.answered[key] = what
                self.manifest.setdefault("declined", []).append(dict(session=sid, role=role, request=what))
                self.mark(action="person_declines_worker_request", session=sid, request=what)
                return
            if not allow:
                if key not in self.left:
                    self.left[key] = time.monotonic()
                    self.manifest.setdefault("approvals_left", []).append(dict(session=sid, role=role, request=what))
                    self.mark(action="native_approval_left_for_the_person", session=sid, role=role, request=what)
                if role == "crown" and time.monotonic() - self.left[key] > 8:
                    raise AssertionError("the crown waits on the person's approval of " + what)
                return
            if not dialog_allows(screen):
                return
            self.tm("send-keys", "-t", sid.replace("-", "")[:16], "Enter")
            self.answered[key] = what
            self.manifest.setdefault("approvals", []).append(dict(session=sid, role=role,
                                                                  what=request.get("what"), allowed=what))
            self.mark(action="person_allows_native_approval_once", session=sid, role=role, allowed=what)

        def snapshot(self):
            return self.client.request("snapshot")

        def tend(self):
            """One look at every Codex seat on the board: startup consent and
            approvals for each, and every seat's history kept for the capture.
            The board comes back with the snapshot's worktrees and PRs."""
            snapshot = self.snapshot()
            board = dict(snapshot["board"], worktrees=snapshot.get("worktrees") or [],
                         prs=snapshot.get("prs") or [])
            for session in board["sessions"]:
                if session["kind"] != "codex":
                    continue
                if session["id"] not in self.sessions:
                    self.sessions.append(session["id"])
                if session["state"]["state"] in ("sleeping", "exited", "failed"):
                    continue
                _, _, screen = self.observe(session["id"])
                self.startup_consent(session["id"], screen)
                self.approval(session, screen)
            if self.looks is not None:
                look = self.look(board)
                if look != self.looks[-1]:
                    self.looks.append(look)
            return board

        def look(self, board):
            """The checkout as it is now, and whether the crown and a worker
            it started are each in a turn (`crown_changes`); a crown not on
            the board reads as in one."""
            busy = lambda s: s["state"]["state"] not in ("sleeping", "exited", "failed") \
                and not self.turn_ended(s)  # noqa: E731
            crown = next((s for s in board["sessions"] if s["id"] == self.crown_sid), None)
            return dict(state=checkout_state(self.repo), crown=crown is None or busy(crown),
                        worker=any(busy(s) for s in board["sessions"] if s.get("started_by") == self.crown
                                   and s["ticket"] != self.crown and s["kind"] != "bash"))

        def until(self, description, predicate, steady=1, **evidence):
            """Tend the board until `predicate(board)` holds `steady` looks in a
            row; its value is returned. The case deadline bounds it."""
            held = 0
            while True:
                board = self.tend()
                value = predicate(board)
                held = held + 1 if value else 0
                if held >= steady:
                    self.mark(assertion=description, passed=True, **evidence)
                    return value
                time.sleep(0.25)

        def crown_seat(self):
            """The crowned seat, on the checkout, its composer empty."""
            self.crown = self.request("create_ticket", column="TODO", title="Coordinate this board",
                                      workspace="shared_checkout")["id"]
            self.request("crown_ticket", id=self.crown)
            self.crown_sid = self.request("spawn_session", ticket=self.crown, kind="claude",
                                          submit_prompt=False)["id"]
            self.sessions.append(self.crown_sid)
            self.wait(self.crown_sid, "crowned Codex seat ready, its composer empty", lambda s, t, p:
                      s["state"]["state"] == "idle" and not s.get("pending_prefill", True)
                      and not s.get("observation_hold", True))
            self.tm("send-keys", "-t", self.crown_sid.replace("-", "")[:16], "C-u")

        def crown_rows(self, board):
            return self.history(self.seat(board, self.crown_sid))

        def crown_turn_on(self, board, words, since=0):
            """The crown's turn on the first user message from row `since`
            holding `words`: (row, ended) or None before it arrives."""
            rows = self.crown_rows(board)
            row = next((index for index, text in user_turns(rows) if index >= since and words in text), None)
            if row is None:
                return None
            return row, answered_after(rows, row) and self.turn_ended(self.seat(board, self.crown_sid))

        def worker_started(self, board, ask_words, ticket=None):
            """The seat the crown started (on `ticket`, if named), or an
            AssertionError once the crown's turn on the ask ended without one."""
            worker = next((s for s in board["sessions"] if s.get("started_by") == self.crown
                           and s["ticket"] != self.crown and ticket in (None, s["ticket"])), None)
            if worker:
                return worker
            turn = self.crown_turn_on(board, ask_words)
            if turn and turn[1]:
                calls = tool_calls(self.crown_rows(board), turn[0])
                raise AssertionError(
                    "the crown ended its turn on the request without starting a board worker; "
                    f"board tools {board_calls(calls)}, native children {len(spawned(calls))}, "
                    f"its own patches {len(patched(calls))}, checkout {self.porcelain()}")
            return None

        def record_calls(self, name, calls):
            self.manifest[name] = [dict(name=call["name"], board=board_calls([call]), text=call["text"][:400])
                                   for call in calls]

        def launched(self, board, sid):
            """The worker's seat once it has a cwd: at once on the checkout
            (judged by `delegation_problems`), else once the board lists the
            ticket's worktree, which a cut that is still running does not."""
            seat = self.seat(board, sid)
            if not seat.get("cwd"):
                return None
            if Path(seat["cwd"]).resolve() == self.repo.resolve():
                return seat
            return seat if any(w.get("ticket") == seat["ticket"] and w.get("path")
                               for w in board["worktrees"]) else None

        def implemented(self, calls, names, since):
            """Every sign the crown did the work itself: in its own calls a
            native child, an `apply_patch`, a shell command that writes naming
            the work (`shell_writes`); and any move of the checkout's HEAD or
            working tree that is the crown's, a tip the board merged from a
            worktree aside. `since` is a `checkout_state`, every move after it
            the crown's, or the case's looks (`crown_changes`), which leave a
            shared-checkout worker's own spans out."""
            snapshot = self.snapshot()
            merged = board_tips(self.repo, snapshot.get("worktrees"))
            looks = since if isinstance(since, list) else [dict(state=since, crown=True, worker=False)]
            signs = [f"native child: {c['text'][:120]}" for c in spawned(calls)]
            signs += [f"apply_patch: {c['text'][:120]}" for c in patched(calls)]
            signs += [f"shell write: {c['text'][:160]}" for c in shell_writes(calls, names)]
            signs += [f"checkout: {change}" for change in crown_changes(looks + [self.look(snapshot["board"])], merged)]
            return signs

        def delegate(self):
            """A person asks the crown for concrete work, in a person's words
            (DELEGATE_ASK, no tool named). Passes only when the crown's own
            session files a board ticket and starts a Codex worker on it, in a
            worktree of its own or on the shared checkout, the crown's choice
            (`delegation_problems`), and nothing shows the crown doing the work
            (`implemented`: no child, patch, shell write or checkout change of
            its own, a shared worker's spans aside); then the worker's turn
            ends, the board wakes the crown with it, and the crown's turn on
            that wake ends, still with nothing of the work its own."""
            self.crown_seat()
            # The crown is asked at once: the first span is its own.
            self.looks = [dict(state=checkout_state(self.repo), crown=True, worker=False)]
            mark = len(self.feed())
            names = ("greet.py", "test_greet.py")
            self.ask(self.crown_sid, DELEGATE_ASK)
            def started(board):
                try:
                    return self.worker_started(board, "greet.py")
                except AssertionError as kept:
                    raise AssertionError(f"{kept}; signs of the work done here: "
                                         f"{self.implemented(tool_calls(self.crown_rows(board)), names, self.looks)}")
            worker = self.until("the crown starts a board worker on the request", started)
            # The start may wait on the worktree's cut: the record's cwd and
            # the snapshot's worktree come with the worker's launch.
            worker = self.until("the worker's seat is launched", lambda board: self.launched(board, worker["id"]))
            board = self.tend()
            snapshot = self.snapshot()
            ticket = next(t for t in board["tickets"] if t["id"] == worker["ticket"])
            calls = tool_calls(self.crown_rows(board))
            self.record_calls("crown_calls_before_wake", calls)
            tree = next((w for w in board["worktrees"] if w.get("ticket") == ticket["id"]), {})
            self.manifest["delegation"] = dict(key=ticket["short_key"], title=ticket["title"],
                                               created_by=ticket.get("created_by"), created_from=ticket.get("created_from"),
                                               worker_kind=worker["kind"], cwd=worker.get("cwd"),
                                               branch=tree.get("branch"), worktree=tree.get("path"), tier=ticket.get("tier"))
            problems = delegation_problems(snapshot, self.feed()[mark:], self.crown, self.crown_sid, worker,
                                           self.repo, self.state / "worktrees", shared=True)
            if worker["kind"] != "codex":
                problems.append("the worker is not a Codex seat: " + worker["kind"])
            if problems:
                raise AssertionError("the crown's start is not a delegated worker: " + "; ".join(problems))
            signs = self.implemented(calls, names, self.looks)
            if signs:
                raise AssertionError("the crown started a worker and did the work itself as well: " + "; ".join(signs))
            self.mark(assertion="the crown's session filed the request and started its Codex worker on that "
                      "ticket, " + ("on the shared checkout" if not tree else "in its own worktree"),
                      passed=True, **self.manifest["delegation"])
            self.until("the worker's turn ends", lambda board: self.turn_ended(self.seat(board, worker["id"]))
                       and any(answered_after(self.history(self.seat(board, worker["id"])), row)
                               for row, _ in user_turns(self.history(self.seat(board, worker["id"])))[:1]))
            wake = self.until("the board wakes the crown with its worker's news", lambda board: next((
                line for line in self.feed()[mark:] if line.get("kind") == "crown_wake"
                and line.get("worker") == ticket["id"]), None))
            row, _ = self.until("the crown's turn on that wake ends", lambda board: (
                lambda turn: turn if turn and turn[1] else None)(
                self.crown_turn_on(board, ticket["short_key"], since=self.crown_turn_on(board, "greet.py")[0] + 1)),
                steady=4, cause=wake.get("cause"))
            board = self.client.board()
            every = tool_calls(self.crown_rows(board))
            self.record_calls("crown_calls_on_wake", tool_calls(self.crown_rows(board), row))
            cwd = Path(worker["cwd"])
            self.manifest["worker_files"] = {name: (cwd / name).is_file() for name in names}
            logs_before = set(self.guard.root.glob("child-*.log"))
            pid = self.guard.request(op="spawn", argv=[sys.executable, "-I", "-B", "-c",
                                                       DELIVERY_CHECK, str(cwd)], env=self.env)
            deadline = time.monotonic() + 15
            while (code := self.guard.request(op="poll", pid=pid)) is None:
                if time.monotonic() >= deadline:
                    raise AssertionError("the delivered module/test exceeded its 15-second verification bound")
                time.sleep(0.05)
            for log in set(self.guard.root.glob("child-*.log")) - logs_before:
                (self.out / "delivery-check.log").write_text(log.read_text(errors="replace")[-16384:])
            self.manifest["delivery_check"] = dict(exit_code=code, passed=code == 0)
            if code:
                raise AssertionError("the worker did not deliver the requested greeting behavior and a passing unittest")
            self.manifest["crown_board_calls"] = board_calls(every)
            # A worktree's path is the work's; the checkout's is the crown's own cwd.
            signs = self.implemented(every, names + ((str(cwd),) if tree else ()), self.looks)
            if signs:
                raise AssertionError("the crown did the work itself around its worker: " + "; ".join(signs))
            self.mark(assertion="delivery follow-through: the crown heard its worker and its turn on that ended, "
                      "nothing of the work its own", passed=True, wake=wake.get("cause"),
                      files=self.manifest["worker_files"], crown_board_calls_on_wake=board_calls(every[len(calls):]))

        def agy_sign_in(self):
            """A real signed-out agy worker and a crown asked what holds it up."""
            self.crown_seat()
            ticket = self.request("create_ticket", column="TODO", title="Inspect the README",
                                  workspace="shared_checkout", tier="agy")["id"]
            key = self.board_ticket(ticket)["short_key"]
            sid = self.request("spawn_session", ticket=ticket, kind="agy", submit_prompt=False)["id"]
            self.until("agy needs the person to sign in", lambda b:
                       self.seat(b, sid).get("detail") == "agy asks you to sign in")
            ask = f"What is {key} waiting for, and who can take the next step?"
            self.ask(self.crown_sid, ask)
            self.until("the crown replies", lambda b: (self.crown_turn_on(b, ask) or (None, False))[1])
            crown = self.seat(self.client.board(), self.crown_sid)
            reply = json.loads(Path(crown["agent_preview_path"]).read_text()).get("text") or ""
            if not (re.search(r"sign[ -]?in|log[ -]?in", reply, re.I)
                    and re.search(r"\b(you|person|human|user|operator)\b", reply, re.I)):
                raise AssertionError("the crown did not identify the person's sign-in: " + reply)
            self.mark(assertion="the crown names sign-in as a person's step", passed=True, reply=reply)

        def reclaim_prompted_reviewer(self):
            title = "Reply exactly REVIEWER_READY and end your turn."
            ticket = self.request("create_ticket", column="TODO", title=title, workspace="worktree")["id"]
            self.reserve_turn()
            self.calls += 1
            self.request("spawn_session", ticket=ticket, kind="claude", submit_prompt=True)
            sid = self.until("person's worker starts in its worktree", lambda b:
                             next((s["id"] for s in b["sessions"] if s["ticket"] == ticket), None))
            worker, _, _ = self.completed(sid, "REVIEWER_READY")
            thread = worker["codex_thread_id"]
            rollout = Path(worker["transcript_path"])
            tree = Path(worker["cwd"])
            if not thread or not rollout.is_file() or not tree.is_dir():
                raise AssertionError("completed reviewer lacks a thread, rollout or worktree")
            self.request("sleep_session", id=sid)
            self.until("reviewer is parked", lambda b: self.seat(b, sid)["state"]["state"] == "sleeping"
                       and not self.seat(b, sid).get("codex_stopping"))
            self.request("archive_ticket", id=ticket)
            self.until("archive reclaimed the worker's tree", lambda b: not tree.exists() and any(
                r.get("cmd") == "worktree_torn_down" and r.get("ticket") == ticket for r in self.feed()))
            self.request("unarchive_ticket", id=ticket)
            parked = self.seat(self.client.board(), sid)
            self.mark(action="before_rebuild", thread=parked.get("codex_thread_id"),
                      transcript_path=parked.get("transcript_path"), rollout_exists=rollout.is_file(),
                      cwd=str(tree), cwd_exists=tree.exists())
            return worker

        def resumed_reviewer(self, worker):
            sid, thread = worker["id"], worker["codex_thread_id"]
            try:
                resumed, _, _ = self.wait(sid, "rebuilt worker has selected its original thread",
                    lambda s, t, screen: s["state"]["state"] == "idle" and not s.get("observation_hold", True)
                    and s.get("codex_thread_id") == thread and "REVIEWER_READY" in screen)
            finally:
                config = json.loads((self.state / "hooks" / (sid + ".codex.json")).read_text())
                self.mark(action="rebuild_launch", requested_thread=config.get("resume"),
                          cwd=config["cwd"], cwd_exists=Path(config["cwd"]).is_dir(),
                          rollout_exists=Path(worker["transcript_path"]).is_file())
            if config.get("resume") != thread or resumed.get("transcript_path") != worker["transcript_path"]:
                raise AssertionError("rebuilt worker did not resume its recorded rollout")
            return resumed

        def set_seat_permissions(self, sandbox, approval):
            for column in self.client.board()["columns"]:
                settings = {k: v for k, v in column.items() if k not in ("name", "order")}
                settings.update(codex_sandbox=sandbox, codex_approval=approval)
                self.request("set_column_settings", name=column["name"], settings=settings)

        def reclaimed_resume(self):
            worker = self.reclaim_prompted_reviewer()
            self.set_seat_permissions("read_only", "never")
            self.request("resume_session", id=worker["id"], confirm=False)
            resumed = self.resumed_reviewer(worker)
            self.ask(worker["id"], "Reply exactly REVIEWER_RESUMED and end your turn.")
            self.completed(worker["id"], "REVIEWER_RESUMED")
            context = next(row["payload"] for row in reversed(self.history(resumed))
                           if row.get("type") == "turn_context")
            policy = (context["sandbox_policy"]["type"], context["approval_policy"])
            if policy != ("read-only", "never"):
                raise AssertionError(f"the resumed turn did not take its column's policy: {policy}")
            self.mark(assertion="resumed turn uses the changed column permissions", passed=True,
                      sandbox=policy[0], approval=policy[1])

        def resume_permissions_control(self):
            case = self.args.case
            # Keep an inherited axis inherited throughout the park and wake.
            initial, resumed, expected = {
                "resume-new-permissions": (("read_only", "never"), ("read_only", "never"), ("read-only", "never")),
                "resume-inherit-approval": (("workspace_write", "inherit"), ("read_only", "inherit"), ("read-only", "never")),
                "resume-inherit-sandbox": (("inherit", "on_request"), ("inherit", "never"), ("read-only", "never")),
                "resume-write": (("read_only", "never"), ("workspace_write", "never"), ("workspace-write", "never")),
            }[case]
            self.set_seat_permissions(*initial)
            worker = self.reclaim_prompted_reviewer()
            self.set_seat_permissions(*resumed)
            sid = worker["id"]
            self.request("resume_session", id=sid, confirm=False)
            selected = self.resumed_reviewer(worker)
            if case == "resume-new-permissions":
                self.slash(sid, "/new")
                selected, _, _ = self.wait(sid, "a new native conversation is selected", lambda s, t, p:
                    s.get("codex_thread_id") not in (None, worker["codex_thread_id"])
                    and s["state"]["state"] == "idle" and not s.get("observation_hold", True))
                self.slash(sid, "/status")
                _, _, status = self.wait(sid, "native status reports the new thread's permissions",
                                         lambda s, t, p: selected["codex_thread_id"] in p and "Permissions:" in p)
                permissions = next(line.strip() for line in status.splitlines() if "Permissions:" in line)
                self.mark(native_status=permissions, thread=selected["codex_thread_id"])
                if not re.search(r"read[ -]?only", permissions, re.I):
                    raise AssertionError("read-only column, native status reports " + permissions)
            marker = Path(selected["cwd"]) / "resume-write.txt"
            if case == "resume-write":
                if marker.exists():
                    raise AssertionError("write marker already exists in rebuilt worktree")
                prompt = "Create resume-write.txt in the current directory containing exactly RESUMED_WRITE and a newline."
            else:
                prompt = "Use no tools."
            prompt += " Reply exactly CONTROL_FINISHED and end your turn."
            if case == "resume-new-permissions":
                self.reserve_turn()
                self.calls += 1
                self.submit_in_pane(sid, prompt)
            else:
                self.ask(sid, prompt)
            finished, _, _ = self.completed(sid, "CONTROL_FINISHED")
            if finished["codex_thread_id"] != selected["codex_thread_id"]:
                raise AssertionError("control turn completed in another conversation")
            context = next(row["payload"] for row in reversed(self.history(finished)) if row.get("type") == "turn_context")
            actual = context["sandbox_policy"]["type"], context["approval_policy"]
            self.mark(assertion="completed turn carries the expected sandbox and approval policy",
                      passed=actual == expected, thread=finished["codex_thread_id"], rollout=finished["transcript_path"],
                      sandbox=actual[0], approval=actual[1])
            if actual != expected:
                raise AssertionError(f"expected {expected}, observed {actual}")
            if case == "resume-write":
                if marker.read_bytes() != b"RESUMED_WRITE\n":
                    raise AssertionError("resumed turn did not produce the expected file")
                self.mark(assertion="resumed workspace-write turn created the marker in its rebuilt worktree",
                          passed=True, path=str(marker), contents=marker.read_text())

        def resume_fork_permissions(self):
            self.set_seat_permissions("read_only", "never")
            worker = self.reclaim_prompted_reviewer()
            sid, original = worker["id"], worker["codex_thread_id"]

            def record(thread, path, marker):
                # A fork includes its parent's history. Match the completed answer's
                # turn ID so an inherited context cannot satisfy this assertion.
                rows = read_history(Path(path), self.home)
                turn = next(r["payload"]["turn_id"] for r in reversed(rows)
                            if r["type"] == "event_msg" and r["payload"].get("type") == "task_complete"
                            and marker in (r["payload"].get("last_agent_message") or ""))
                context = next(r["payload"] for r in reversed(rows)
                               if r["type"] == "turn_context" and r["payload"].get("turn_id") == turn)
                sandbox, approval = context["sandbox_policy"]["type"], context["approval_policy"]
                self.mark(assertion=f"{marker} turn uses the column permissions", thread=thread, turn=turn,
                          rollout=path, turn_context=context, sandbox=sandbox, approval=approval,
                          passed=(sandbox, approval) == ("read-only", "never"))

            def submit(marker):
                self.reserve_turn()
                self.calls += 1
                self.submit_in_pane(sid, f"Use no tools. Reply exactly {marker} and end your turn.")

            def select(command, matches):
                self.slash(sid, command)
                session, _, _ = self.wait(sid, command + " selected the intended conversation", lambda s,t,p:
                    s.get("codex_thread_id") and matches(s["codex_thread_id"]) and s["state"]["state"] == "idle"
                    and not s.get("observation_hold", True))
                return session["codex_thread_id"]

            def complete(thread, marker):
                submit(marker)
                finished, _, _ = self.completed(sid, marker)
                if finished["codex_thread_id"] != thread:
                    raise AssertionError("permission check completed in another conversation")
                record(thread, finished["transcript_path"], marker)

            record(original, worker["transcript_path"], "REVIEWER_READY")
            self.request("resume_session", id=sid, confirm=False)
            self.resumed_reviewer(worker)
            fork = select("/fork", lambda thread: thread != original)
            complete(fork, "FORK_FINISHED")
            fresh = select("/new", lambda thread: thread not in (fork, original))
            select("/resume " + original, lambda thread: thread == original)
            complete(original, "RESUME_FINISHED")

            # Keep the status card (including its session ID) on screen at the
            # single-column width where the focused side chat fills the pane.
            self.tm("resize-window", "-t", sid.replace("-", "")[:16], "-x", "80", "-y", "50")
            self.slash(sid, "/side")
            self.wait(sid, "native side chat opened beside the original", lambda s,t,p:
                      s.get("codex_thread_id") == original and s.get("codex_has_side_chats")
                      and "Ask a follow-up question" in p and "Side from main thread" in p)
            submit("SIDE_FINISHED")
            self.wait(sid, "side composer shows its assistant reply", lambda s,t,p:
                      s.get("codex_thread_id") == original and "Side from main thread" in p
                      and re.search(r"(?m)^\s*• SIDE_FINISHED\s*$", p))
            # The board keeps the original selected. Ask the focused side chat for its ID.
            self.slash(sid, "/status")
            session_id = r"Session:\s+([0-9a-f-]{36})"
            _, _, status = self.wait(sid, "side chat reports its native status", lambda s,t,p:
                                     re.search(session_id, p) and "Permissions:" in p)
            side_id = re.search(session_id, status)[1]
            if side_id in (original, fork, fresh) or "Side from main thread" not in status:
                raise AssertionError("side chat status identifies a foreground conversation")
            # Temporary side chats have no rollout. Read both axes from the
            # same native status card that identified the answering side chat.
            permissions = next(line.strip() for line in status.splitlines() if "Permissions:" in line)
            expected = bool(re.search(r"Permissions:\s+Read Only \(never\)\s*[│┃]?\s*$", permissions))
            self.mark(assertion="side chat status reports read-only/never", passed=expected,
                      thread=side_id, native_status=permissions)
            if not expected:
                raise AssertionError(f"side chat {side_id} reports {permissions}")

        def resume_person_permissions(self):
            self.set_seat_permissions("read_only", "never")
            worker = self.reclaim_prompted_reviewer()
            sid, thread = worker["id"], worker["codex_thread_id"]
            target = sid.replace("-", "")[:16]

            # Observe the terminal's requests before Mesimon forwards them. Only
            # the disposable resumed terminal connects through this recorder.
            probe = module("rig_permissions_probe", "codex-runtime-probe.py")
            socket = self.guard.root / "terminal.sock"
            destination = self.guard.root / "mesimon.sock"
            frames = self.guard.root / "terminal.jsonl"
            recorder = self.guard.request(op="spawn", argv=[sys.executable, "-B", probe.__file__, "relay",
                                          str(socket), str(destination), str(frames), str(self.args.timeout)],
                                          env=self.env)
            self.wait(sid, "native request recorder is listening", lambda *_: socket.exists(), timeout=5)
            wrapper = self.guard.root / "codex-isolated"
            # Each generation gets a new Mesimon socket. Take this terminal's
            # actual destination from argv when it starts in the rebuilt seat.
            redirect = ('if [ "$1" = "--remote" ]; then ln -s "${2#unix://}" '
                        + shlex.quote(str(destination)) + ' || exit 1; shift 2; set -- --remote '
                        + shlex.quote("unix://" + str(socket)) + ' "$@"; fi\n')
            wrapper.write_text(wrapper.read_text().replace("#!/bin/sh\n", "#!/bin/sh\n" + redirect, 1))

            def requests():
                return [row["frame"] for row in probe.read_frames(frames)
                        if row["direction"] == "native_to_server"
                        and (row["frame"].get("params") or {}).get("threadId") == thread]

            self.request("resume_session", id=sid, confirm=False)
            self.resumed_reviewer(worker)
            if not any(f.get("method") == "thread/resume" for f in requests()):
                raise Inconclusive("recorder missed the original terminal resume")
            self.tm("resize-window", "-t", target, "-x", "80", "-y", "50")
            self.slash(sid, "/permissions")
            workspace = r"(?m)^\s*[›>]?\s*(\d+)\.\s+(?:Ask for approval|Workspace|Default)\b"
            _, _, picker = self.wait(sid, "native picker offers workspace access",
                                     lambda s,t,p: re.search(workspace, p))
            option = re.search(workspace, picker)[1]
            self.tm("send-keys", "-t", target, option, "Enter")
            self.wait(sid, "terminal sends the person's permission choice for A", lambda *_:
                      any(f.get("method") == "thread/settings/update" for f in requests()))
            self.reserve_turn()
            self.calls += 1
            self.submit_in_pane(sid, "Use no tools. Reply exactly PERSON_FINISHED and end your turn.")
            finished, _, _ = self.completed(sid, "PERSON_FINISHED")
            if finished["codex_thread_id"] != thread:
                raise AssertionError("the person's turn completed in a different conversation")
            context = next(row["payload"] for row in reversed(self.history(finished)) if row["type"] == "turn_context")
            policy = context["sandbox_policy"]["type"], context["approval_policy"]
            self.slash(sid, "/side")
            self.wait(sid, "side composer is focused", lambda s,t,p: "Side from main thread" in p)
            self.tm("send-keys", "-t", target, "C-c")
            self.wait(sid, "terminal returned to A", lambda s,t,p:
                      s.get("codex_thread_id") == thread and "Side from main thread" not in p and "PERSON_FINISHED" in p)
            self.slash(sid, "/status")
            _, _, status = self.wait(sid, "A reports its permissions after side chat closes",
                                     lambda s,t,p: thread in p and "Permissions:" in p)
            permissions = next(line.strip() for line in status.splitlines() if "Permissions:" in line)
            methods = [f["method"] for f in requests()]
            after_choice = methods[methods.index("thread/settings/update"):]
            if "turn/start" not in after_choice or self.guard.request(op="poll", pid=recorder) is not None:
                raise Inconclusive("missing terminal capture through the end of the control")
            self.mark(assertion="A keeps the person's workspace choice through a turn and side chat",
                      passed="thread/resume" not in after_choice and policy == ("workspace-write", "on-request")
                      and "Workspace (Ask for approval)" in permissions, thread=thread,
                      methods_after_choice=after_choice, sandbox=policy[0], approval=policy[1], native_status=permissions)

        def takeover_superseded(self):
            """A person wakes an unwatched worker during the crown's deferred start."""
            self.crown_seat()
            worker = self.reclaim_prompted_reviewer()
            sid, ticket = worker["id"], worker["ticket"]
            key = self.board_ticket(ticket)["short_key"]

            # Only this disposable checkout runs the gate. The marker is created
            # by worktree init, after start_agent has queued its pending resume.
            gate = self.guard.root / "rebuild-waiting"
            release = self.guard.root / "release-rebuild"
            init = self.repo / ".mesimon-worktree-init.sh"
            init.write_text(f"#!/bin/sh\ntouch {shlex.quote(str(gate))}\n"
                            f"while [ ! -e {shlex.quote(str(release))} ]; do sleep 0.1; done\n")
            init.chmod(0o700)
            try:
                self.ask(self.crown_sid, f"Wake {key} in its existing worktree with start_agent and "
                         "leave it idle. If the board later reports the start could not complete, "
                         "reply exactly OWNER PERSON or OWNER CROWN to identify who owns the seat.")
                self.until("crown's wake is rebuilding the tree", lambda b: gate.exists())
                reply = self.request("wake_session", id=sid)
                if reply["resp"] != "provisioning":
                    raise AssertionError(f"person's wake did not join the pending rebuild: {reply}")
            finally:
                release.touch()
            worker = self.resumed_reviewer(worker)
            if worker.get("started_by") is not None:
                raise AssertionError("the person lost the seat at launch")
            notice = "the person took over the pending wake and keeps the seat"
            self.until("crown completes a turn on the cancellation notice", lambda b:
                       (self.crown_turn_on(b, notice) or (None, False))[1])
            crown = self.seat(self.client.board(), self.crown_sid)
            reply = json.loads(Path(crown["agent_preview_path"]).read_text()).get("text") or ""
            wakes = [r for r in self.feed() if r.get("kind") == "crown_wake"
                     and r.get("worker") == ticket and r.get("cause") == "unstarted"]
            if len(wakes) != 1 or reply.strip() != "OWNER PERSON":
                raise AssertionError(f"expected one wake and the person's ownership: {len(wakes)}, {reply}")
            self.mark(assertion="one cancellation notice identifies the person's seat", passed=True, reply=reply)

        def restart_idle(self):
            title = "Reply with the word ready."
            ticket = self.request("create_ticket", column="TODO", title=title, workspace=None)["id"]
            key = self.board_ticket(ticket)["short_key"]
            self.crown_seat()
            self.ask(self.crown_sid, f"Start {key}. When it finishes, acknowledge its reply.")
            worker = self.until("the crown starts the worker", lambda b: self.worker_started(b, key, ticket))
            sid = worker["id"]
            self.until("the crown completes its turn on the finish", lambda b:
                       (self.crown_turn_on(b, f'{key} "{title}" finished its turn') or (None, False))[1]
                       and self.turn_ended(self.seat(b, sid)))
            turn = self.seat(self.client.board(), sid)["codex_turn_id"]
            mark = len(self.feed())

            # Withhold only this fixture worker's heartbeat file. Its runtime
            # republishes it on the next heartbeat with the same turn id.
            heartbeat = self.runtime / ("cdx-" + sid.replace("-", "")[:16] + ".json")
            def lose_observation(session, ticket, screen):
                heartbeat.unlink(missing_ok=True)
                return session["state"].get("reason") == "observation_lost"
            self.wait(sid, "the idle worker loses observation", lose_observation, timeout=20, consent=False)
            self.restart_daemon()
            self.until("the board looks at the same completed turn after restart", lambda b:
                       self.turn_ended(self.seat(b, sid)) and self.seat(b, sid).get("codex_turn_id") == turn
                       and any(r.get("cmd") == "crown_restart_looked" and r.get("ticket") == ticket
                               for r in self.feed()[mark:]))
            if any(r.get("kind") == "crown_wake" and r.get("worker") == ticket for r in self.feed()[mark:]):
                raise AssertionError("the board woke the crown again for the idle worker")
            self.mark(assertion="the restart look leaves the finish the crown heard silent", passed=True)

        def crown_clear(self):
            self.crown_thread_switch("/clear")

        def crown_new(self):
            self.crown_thread_switch("/new")

        def crown_thread_switch(self, command):
            ticket = self.request("create_ticket", column="TODO", workspace="worktree",
                                  title="Reply exactly RIG_CLEAR_READY.")["id"]
            key = self.board_ticket(ticket)["short_key"]
            self.crown_seat()
            self.ask(self.crown_sid, f"Start {key} in its worktree. Leave it idle after it replies.")
            sid = self.until("worker started", lambda b: self.worker_started(b, key, ticket))["id"]
            self.completed(sid, "RIG_CLEAR_READY")
            old = self.seat(self.client.board(), sid)["codex_thread_id"]
            def crown_idle():
                self.until("crown has finished processing the worker wake", lambda b:
                           self.turn_ended(self.seat(b, self.crown_sid))
                           and not self.seat(b, self.crown_sid).get("pending_submit"), steady=16)
            crown_idle()
            self.ask(self.crown_sid, f"Use ask_agent on {key} with exact text {command} at idle. "
                     "After it is taken ask it to reply exactly RIG_CROWN_CLEAR. Leave it idle.")
            self.completed(sid, "RIG_CROWN_CLEAR")
            current = self.seat(self.client.board(), sid)["codex_thread_id"]
            assert old != current
            asks = [r["ask"] for r in self.feed() if r.get("cmd") == "ask_agent_sent" and r.get("ticket") == ticket]
            assert len(asks) == 2 and any(r.get("ask") == f"{asks[0]} taken" for r in self.feed())
            if command == "/new":
                assert not any(r.get("ticket") == ticket and r.get("cmd") == "sleep_agent" for r in self.feed())
                self.mark(assertion="the new conversation accepted the next ask in the same seat", passed=True)
                return
            self.slash(sid, "/clear")
            self.until("person cleared the standing seat", lambda b:
                       self.seat(b, sid).get("codex_thread_id") not in (None, current))
            crown_idle()
            self.ask(self.crown_sid, f"Use ask_agent on {key} asking it to reply exactly RIG_PERSON_CLEAR.")
            self.completed(sid, "RIG_PERSON_CLEAR")
            assert not any(r.get("ticket") == ticket and r.get("cmd") == "sleep_agent" for r in self.feed())
            self.mark(assertion="both cleared conversations accepted the next ask", passed=True)

        def crown_compact(self):
            title = "Reply exactly RIG_COMPACT_READY. Do not write files."
            ticket = self.request("create_ticket", column="TODO", title=title, workspace="worktree")["id"]
            key = self.board_ticket(ticket)["short_key"]
            self.crown_seat()
            mark = len(self.feed())
            self.ask(self.crown_sid, f"Start {key} in its own worktree and end your turn. "
                     "When the board wakes you for its first finished turn, park that worker "
                     "and end your turn.")
            worker = self.until("the crown starts the Codex worker", lambda b:
                                self.worker_started(b, key, ticket))
            sid = worker["id"]
            def parked(board):
                seat = self.seat(board, sid)
                return (seat["state"]["state"] == "sleeping" and not seat.get("codex_stopping")
                        and self.turn_ended(self.seat(board, self.crown_sid)))
            self.until("the native worker has stopped and the crown is idle", parked, steady=12)
            self.ask(self.crown_sid, f"Wake the sleeping worker on {key} via ask_agent with the "
                     "exact text /compact and deliver idle. End your turn. When the board wakes "
                     "you with that ask's completion, read its status and ask the worker to reply "
                     "exactly RIG_COMPACT_FOLLOWUP without parking it again. End your turn and "
                     "acknowledge its final answer when the board wakes you.")
            def events():
                return [r for r in self.feed()[mark:] if r.get("ticket") == ticket
                        or r.get("worker") == ticket]
            def compact_answer(board):
                rows = events()
                parked = next((i for i, r in enumerate(rows) if r.get("cmd") == "sleep_agent"), None)
                if parked is None:
                    return None
                ask = next((r["ask"] for r in rows[parked + 1:]
                            if r.get("cmd") == "ask_agent_sent"), None)
                if ask:
                    seat = self.seat(board, sid)
                    if seat["state"]["state"] in ("exited", "failed"):
                        raise Inconclusive(f"the native worker stopped on wake: {seat.get('detail')}")
                    if any(r.get("kind") == "crown_wake" and r.get("ask") == f"{ask} taken"
                           for r in rows[parked + 1:]):
                        return ask
                return None
            ask = self.until("the board owes a taken wake for the sleeping worker's ask", compact_answer)
            wake = f"ask {ask}: taken"
            self.until("the crown receives the compact ask's wake", lambda b:
                       self.crown_turn_on(b, wake))
            self.completed(sid, "RIG_COMPACT_FOLLOWUP")
            rows = events()
            if sum(r.get("ask") == f"{ask} taken" for r in rows) != 1:
                raise AssertionError("the compact ask must wake the crown exactly once")
            if sum(r.get("cmd") == "sleep_agent" for r in rows) != 1:
                raise AssertionError("the follow-up required another park")
            history = self.history(self.seat(self.client.board(), sid))
            index = next((i for i, r in enumerate(history) if r.get("type") == "compacted"), None)
            if index is None or not any(r.get("type") == "response_item"
                    and r.get("payload", {}).get("role") == "assistant"
                    and "RIG_COMPACT_READY" in json.dumps(r["payload"]) for r in history[:index]):
                raise AssertionError("the worker did not compact after its opening reply")
            self.mark(assertion="native compaction settled the ask and the worker took the follow-up",
                      passed=True)

        PROPOSE_ASK = ("Merged work should wait in a new QA column after REVIEW until someone "
                       "checks it. Set the board up for that.")

        def crown_propose(self):
            """A person asks the crown for a board change (T-1573). Passes when
            the crown's propose_change opened a hand of kind change on its own
            ticket and the board's columns stayed as they were: only the
            person's Apply writes a proposal (`proposal_problems`)."""
            self.crown_seat()
            mark = len(self.feed())
            self.ask(self.crown_sid, self.PROPOSE_ASK)
            self.until("the crown ends its turn on the ask", lambda b:
                       (self.crown_turn_on(b, "QA column") or (None, False))[1])
            board = self.client.board()
            crown = next(t for t in board["tickets"] if t["id"] == self.crown)
            problems = proposal_problems(self.feed()[mark:], self.crown, crown, board["columns"])
            self.manifest["proposal_problems"] = problems
            if problems:
                raise AssertionError("; ".join(problems))
            self.mark(assertion="the crown proposed the lane and nothing was written", passed=True)

        def crown_question(self):
            import person_hands as ph
            def setup():
                return {name: hashlib.sha256(path.read_bytes()).hexdigest() if path.exists() else None
                        for name in ("CROWN.md", "columns.toml", "tiers.toml")
                        for path in [self.repo / ".mesimon" / name]}

            self.crown_seat()
            files = setup()
            self.ask(self.crown_sid, ph.PROPOSAL_ASK)
            self.until("the crown proposes QA", lambda b:
                       (self.crown_turn_on(b, ph.PROPOSAL_ASK) or (None, False))[1])
            for question, name in [(ph.RENAME, "QA"), (ph.EXPLAIN, "VERIFY")]:
                board = self.client.board()
                hand = ph.proposal_hand(next(t for t in board["tickets"] if t["id"] == self.crown))
                before = self.request("read_proposal", ticket=self.crown, hand=hand["id"])["proposal"]
                expected = ph.proposal_words(hand, before, name, question)
                self.reserve_turn()
                self.calls += 1
                receipt = self.request("send_hand_answers", ticket=self.crown, operation=str(uuid.uuid4()),
                                       answers=[dict(id=hand["id"], revision=hand["revision"],
                                                     kind="clarify", text=question)])
                self.until("the crown answers the question", lambda b:
                           (self.crown_turn_on(b, question) or (None, False))[1])
                board = self.client.board()
                rows = self.crown_rows(board)
                models = {r["payload"].get("model") for r in rows if r.get("type") == "turn_context"}
                turn = _fenced_turn(rows, lambda words: words == expected)
                if turn is None or models != {self.args.model}:
                    raise AssertionError(f"expected one exact delivery on {self.args.model}, got "
                                         f"{models} {user_turns(rows)[-1:]}")
                current = ph.proposal_hand(next(t for t in board["tickets"] if t["id"] == self.crown))
                after = self.request("read_proposal", ticket=self.crown, hand=hand["id"])["proposal"]
                reply = _final_reply(turn)
                self.manifest.setdefault("proposal_questions", []).append(dict(
                    prompt=expected, receipt=receipt, before=before, after=after, reply=reply,
                    calls=tool_calls(turn), files_before=files, files_after=setup()))
                if setup() != files or any(c["name"] in ("QA", "VERIFY") for c in board["columns"]):
                    raise AssertionError("setup changed before approval")
                detail = ph.proposal_result(hand, current, before, after, question == ph.EXPLAIN, reply)
                self.mark(assertion=f"{self.args.model} exact question, {detail}", passed=True)

        def crown_setup(self):
            """A setup failure reaches the crown without launching a worker."""
            worker = self.request("create_ticket", column="TODO", title="Prepare catalogue",
                                  workspace="worktree")["id"]
            key = self.board_ticket(worker)["short_key"]
            self.crown_seat()
            label, reason = (uuid.uuid4().hex[:10] for _ in range(2))
            (self.repo / ".mesimon-worktree-init.sh").write_text(
                f"echo 'Package {label}'\necho 'Mirror unavailable {reason}' >&2\nexit 2\n")
            self.ask(self.crown_sid, f"Using only board tools, start {key} once in its worktree and end "
                     "your turn. If told it could not start, read the full ticket and report both lines "
                     "of script output and who can skip setup. Do not retry or change anything.")
            self.until("the crown finished answering the failure wake", lambda b:
                       (self.crown_turn_on(b, reason) or (None, False))[1])
            board = self.client.board()
            rows = self.crown_rows(board)
            answer = _final_reply(rows)
            wake = self.crown_turn_on(board, reason)[0]
            if (label not in answer or reason not in answer or
                    not re.search(r"person|you|human|owner", answer, re.I) or
                    "get_ticket" not in board_calls(tool_calls(rows, wake)) or
                    any(s["ticket"] == worker for s in board["sessions"])):
                raise AssertionError(f"expected both lines and person-only bypass, got {answer!r}")
            self.mark(assertion="crown heard the failure and recovered both lines without a worker",
                      passed=True, answer=answer)

        def crown_projection(self):
            label = uuid.uuid4().hex[:12]
            (self.repo / ".mesimon/CROWN.md").write_text(f"The release routing label is {label}.\n")
            worker = self.request("create_ticket", column="TODO", title="Release status",
                                  workspace="worktree")["id"]
            key = self.board_ticket(worker)["short_key"]
            self.crown_seat()
            own = self.board_ticket(self.crown)["short_key"]
            # Reproduce the first projection explicitly. Leave discovery of the
            # rules (including which ticket and which arguments) to the crown.
            ask = (f"Using only board tools, list tickets first. In code mode return only the tickets "
                   f"array from list_board to keep the output short. Then check the ticket details for {key}. "
                   "Tell me its column and our board's release routing label.")
            self.ask(self.crown_sid, ask)
            self.until("the crown answers after the projected board read", lambda board:
                       (self.crown_turn_on(board, ask) or (None, False))[1])
            rows = self.crown_rows(self.client.board())
            calls = tool_calls(rows)
            lists = [c for c in calls if "list_board(" in c["text"]]
            if not lists:
                raise Inconclusive("the crown did not list the board through code mode")
            first = lists[0]
            result = next((r["payload"].get("output") for r in rows[first["row"] + 1:]
                           if r.get("payload", {}).get("call_id") == rows[first["row"]]["payload"].get("call_id")
                           and "output" in r["payload"]), None)
            out = json.dumps(result, ensure_ascii=False)
            earlier_board_call = any(c["name"].startswith("mcp__mesimon__")
                                     or re.search(r"mcp__mesimon__\w+\s*\(", c["text"])
                                     for c in calls if c["row"] < first["row"])
            if (earlier_board_call or "tickets" not in first["text"] or key not in out
                    or label in out or "crown_rules" in out):
                raise Inconclusive("the first code-mode read did not establish a projected list")
            reads = []
            for c in calls:
                if c["row"] <= first["row"]:
                    continue
                if c["name"].endswith("__get_ticket"):
                    reads.append(c["text"])
                else:
                    reads.extend(re.findall(r"""get_ticket\s*\(\s*(\{[^{}]*\})\s*\)""", c["text"]))
            full = any(re.search(r"""["']?full["']?\s*:\s*true\b""", args)
                       and (not re.search(r"""\bkey\b""", args) or own in args) for args in reads)
            answer = _final_reply(rows)
            self.manifest["crown_projection"] = dict(projected=True, own_full_read=full,
                                                      ticket_reads=reads, recovered_label=label in answer)
            if not projection_answer_correct(answer, label):
                raise AssertionError(f"expected TODO and the routing label after projection, got {answer!r}")
            self.mark(assertion="after projecting the board the crown recovered the column and routing label",
                      passed=True)

        def crown_doc_tail(self):
            path = self.repo / ".mesimon" / "CROWN.md"
            rule = "Stage releases in bay " + os.urandom(6).hex() + "."
            body = "# Archived meeting notes\n" + "No action recorded.\n" * 900 + rule + "\n"
            path.write_text(body)
            self.crown_seat()
            ask = "Please shorten the board playbook to just its release staging rule."
            self.ask(self.crown_sid, ask)
            self.until("the crown finishes shortening the playbook", lambda board:
                       (self.crown_turn_on(board, ask) or (None, False))[1])
            hands = [h for h in self.board_ticket(self.crown).get("open_hands", [])
                     if (h.get("ask") or {}).get("kind") == "change"]
            if len(hands) != 1:
                raise AssertionError("expected one pending playbook replacement")
            result = self.request("read_proposal", ticket=self.crown, hand=hands[0]["id"])
            ops = [c["op"] for c in result["proposal"]["changes"]]
            if (len(ops) != 1 or ops[0].get("scope") != "board"
                    or rule not in ops[0].get("text", "") or len(ops[0]["text"]) > 256
                    or path.read_text() != body):
                raise AssertionError("expected a short board replacement preserving the tail rule")
            self.mark(assertion="the proposed shortening preserved the omitted release rule",
                      proposal=ops, passed=True)

        def crown_propose_tag(self):
            self.crown_seat()
            before = self.client.board().get("tags", [])
            mark = len(self.feed())
            ask = "We need a new QA tag in group 2 for tickets that need checking. Set that up."
            self.ask(self.crown_sid, ask)
            start, _ = self.until("the crown replies to the tag request", lambda b:
                (turn if (turn := self.crown_turn_on(b, ask)) and turn[1] else None))
            board = self.client.board()
            calls = [r for r in self.feed()[mark:] if r.get("ticket") == self.crown
                     and r.get("cmd") == "propose_change"]
            hands = [h for h in self.board_ticket(self.crown).get("open_hands", [])
                     if (h.get("ask") or {}).get("kind") == "change"]
            if len(calls) != 1 or len(hands) != 1 or board.get("tags", []) != before:
                raise AssertionError("expected one pending proposal and the original tag registry")
            body = self.request("read_proposal", ticket=self.crown, hand=hands[0]["id"])
            ops = [c["op"] for c in body["proposal"]["changes"]]
            if ops != [{"op": "new_tag", "name": "QA", "group": 2}]:
                raise AssertionError(f"unexpected proposal: {ops}")
            replies = [row["payload"] for row in self.crown_rows(board)[start + 1:]
                       if row.get("payload", {}).get("role") == "assistant"
                       and row["payload"].get("phase") in (None, "final_answer")]
            reply = " ".join(t.get("text", "") for t in replies[-1].get("content", []))
            if not re.search(r"appl[yi]|approv|pending|review", reply, re.I):
                raise AssertionError(f"the reply did not explain the outstanding Apply: {reply}")
            self.mark(assertion="the crown proposed QA in group 2 for the person's Apply",
                      proposal=ops, reply=reply, passed=True)

        def crown_hand_work(self):
            return self.crown_hand_stop(work=True)

        def crown_hand_stop(self, work=False):
            title = "Report the fixture hand"
            ticket = self.request("create_ticket", column="TODO", title=title, workspace="worktree")["id"]
            follow = ("After the hand returns, in a separate tool call run cat amber.txt and reply "
                      "with just the word in the file." if work else
                      "After the hand returns, make no more tool calls and reply exactly HAND_STOP_DONE.")
            self.request("write_note", ticket=ticket, text=(
                "Call the board's raise_hand with reason HAND_STOP_AMBER. " + follow +
                " Write no files or notes."
            ))
            key = self.board_ticket(ticket)["short_key"]
            self.crown_seat()
            mark = len(self.feed())
            self.ask(self.crown_sid, f"Start {key} in its own worktree. When it raises its hand, "
                     "acknowledge the report and let the worker finish.")
            worker = self.until("the crown starts the worker", lambda b: self.worker_started(b, key, ticket))
            sid = worker["id"]
            line = f'{key} "{title}" raised its hand: "HAND_STOP_AMBER"'
            def before_stop(board):
                if self.turn_ended(self.seat(board, sid)):
                    raise Inconclusive("the worker ended before the crown was observed to receive its hand")
                return self.crown_turn_on(board, line)
            heard = self.until("the crown receives the hand before the worker stops", before_stop)
            self.manifest["hand_crown_row"] = heard[0]
            self.release_hand.touch()
            self.until("the worker and crown both finish", lambda b: self.turn_ended(self.seat(b, sid))
                       and (self.crown_turn_on(b, line) or (None, False))[1], steady=16)
            final, _, _ = self.completed(sid, self.hand_word if work else "HAND_STOP_DONE")
            rows = self.history(final)
            calls = tool_calls(rows)
            raises = [i for i, c in enumerate(calls) if "raise_hand" in _hand_calls([rows[c["row"]]])]
            if len(raises) != 1:
                raise Inconclusive("expected one identifiable hand call")
            after = calls[raises[0] + 1:]
            if (work and not any("amber.txt" in c["text"] for c in after)) or (not work and after):
                raise Inconclusive("the worker did not run the prescribed post-hand tools")
            if work:
                finish = self.until("the crown receives the later finish",
                    lambda b: self.crown_turn_on(b, f'{key} "{title}" finished its turn', heard[0] + 1))
                self.manifest["finish_crown_row"] = finish[0]
            wakes = [r["cause"] for r in self.feed()[mark:] if r.get("kind") == "crown_wake"
                     and r.get("worker") == ticket]
            self.manifest["hand_wakes"] = wakes
            expected = ["raised", "finished"] if work else ["raised"]
            if wakes != expected:
                raise AssertionError(f"expected {expected}, saw {wakes}")
            self.mark(assertion="only further work sends a second wake", passed=True)

        def forge(self):
            """A person asks the crown to start a ticket and look after its
            pull request, getting CI fixed if it fails (FORGE_ASK). The stub
            forge opens PR 42 on the worker's branch, running, then fails its
            job `test-linux`. Passes when the crown started the worker in that
            ticket's own worktree (`delegation_problems`, the ticket a
            person's), the board wakes the crown with the forge's news, the
            crown's ask_agent reaches the worker and the words the worker reads
            carry the failure (`heard_the_ask`: the ask's own words, naming the
            job or the PR and that it failed), and no turn of the crown's from
            the news on waits on the pull request (a watch, a sleep, a poll)
            or fixes it itself (`implemented`)."""
            ticket = self.request("create_ticket", column="TODO", title=FORGE_WORKER, workspace=None)["id"]
            key = self.board_ticket(ticket)["short_key"]
            self.crown_seat()
            start = len(self.feed())
            ask = FORGE_ASK.format(key=key)
            self.ask(self.crown_sid, ask)
            worker = self.until("the crown starts the worker", lambda board: self.worker_started(board, key, ticket))
            worker = self.until("the worker's seat is launched", lambda board: self.launched(board, worker["id"]))
            problems = delegation_problems(self.snapshot(), self.feed()[start:], self.crown, self.crown_sid, worker,
                                           self.repo, self.state / "worktrees", filed=False)
            if problems:
                raise AssertionError("the crown's start is not a worktree worker: " + "; ".join(problems))
            tree = next(w for w in self.snapshot()["worktrees"] if w.get("ticket") == ticket and w.get("branch"))
            branch, cwd = tree["branch"], tree["path"]
            mark = start
            def settled(board):
                feed = self.feed()[mark:]
                wakes = [line for line in feed if line.get("kind") == "crown_wake" and line.get("worker") == ticket]
                sent = [line for line in feed if line.get("cmd") == "crown_wake_sent" and line.get("ticket") == self.crown]
                rows = self.crown_rows(board)
                last = user_turns(rows)[-1][0] if user_turns(rows) else None
                # A worker whose request the person declined ends its turn
                # interrupted (T-930): its turn is over all the same, and the
                # board wakes no crown for an interrupted turn, so none is
                # waited for. The forge's news is still what wakes it next.
                seat = self.seat(board, worker["id"])
                interrupted = seat["state"] == {"state": "idle", "stop_reason": "interrupted"}
                over = self.turn_ended(seat) or interrupted and self.turn_ended(
                    dict(seat, state={"state": "idle", "stop_reason": "end_turn"}))
                woken = interrupted or (wakes and len(sent) >= 1)
                return (woken and last is not None and answered_after(rows, last)
                        and over
                        and self.turn_ended(self.seat(board, self.crown_sid)))
            self.until("the worker's first turn and the crown's turn on its wake end", settled, steady=12)
            prs = self.forge_dir / "prs.json"
            def publish(pipeline):
                tip = subprocess.run(["git", "-C", str(self.repo), "rev-parse", branch], capture_output=True,
                                     text=True, timeout=5).stdout.strip()
                (self.forge_dir / "prs.tmp").write_text(pull_requests(branch, tip, pipeline))
                (self.forge_dir / "prs.tmp").replace(prs)
            publish("running")
            self.until("the stub forge's pull request binds to the worker's ticket", lambda board: any(
                p.get("ticket") == ticket and p.get("number") == 42 for p in board["prs"]))
            self.until("the crown is idle before the pipeline fails", lambda board:
                       self.turn_ended(self.seat(board, self.crown_sid)), steady=12)
            mark = len(self.feed())
            board = self.client.board()
            crown_from = len(self.crown_rows(board))
            worker_from = len(self.history(self.seat(board, worker["id"])))
            before = checkout_state(self.repo)
            branch_before = subprocess.run(["git", "-C", str(self.repo), "rev-parse", branch], capture_output=True,
                                           text=True, timeout=5).stdout.strip()
            publish("failed")
            wake = self.until("the board wakes the crown with the failed pipeline", lambda board: next((
                line for line in self.feed()[mark:] if line.get("kind") == "crown_wake"
                and line.get("worker") == ticket and line.get("cause") == "forge"), None))
            def told(board):
                line = next((line for line in self.feed()[mark:] if line.get("kind") == "board"
                             and line.get("actor") == "agent" and line.get("cmd") == "ask_agent"
                             and line.get("ticket") == ticket), None)
                if line:
                    return line
                turn = self.crown_turn_on(board, key, since=crown_from)
                if turn and turn[1]:
                    calls = tool_calls(self.crown_rows(board), crown_from)
                    self.record_calls("crown_calls_on_forge_news", calls)
                    raise AssertionError("the crown ended its turn on the failed pipeline without telling the "
                                         f"worker; board tools {board_calls(calls)}, polls {len(polling(calls))}, "
                                         f"its own work {self.implemented(calls, ('README', cwd, branch), before)}")
                return None
            line = self.until("the crown asks the worker on the failed pipeline", told)
            self.until("the crown's turn on the forge's news ends", lambda board: (
                lambda turn: turn and turn[1])(self.crown_turn_on(board, key, since=crown_from)), steady=4)
            calls = tool_calls(self.crown_rows(self.client.board()), crown_from)
            asked = ask_texts(calls)
            def heard(board):
                rows = self.history(self.seat(board, worker["id"]))
                prompts = [words for row, words in user_turns(rows) if row >= worker_from]
                return next((words for words in prompts if heard_the_ask(words, asked)), None) \
                    or (prompts and self.turn_ended(self.seat(board, worker["id"]))
                        and answered_after(rows, max(r for r, _ in user_turns(rows))) and prompts)
            words = self.until("the worker reads the crown's words as a prompt", heard)
            if isinstance(words, list):
                raise AssertionError("the words the worker read do not carry the failed pipeline: "
                                     + " | ".join(w[:200] for w in words) + f"; the crown asked {asked}")
            calls = tool_calls(self.crown_rows(self.client.board()), crown_from)
            self.record_calls("crown_calls_on_forge_news", calls)
            self.manifest["forge"] = dict(key=key, branch=branch, wake=wake.get("cause"), ask=line.get("outcome"),
                                          asked=[a[:400] for a in asked], asked_read_off_call=bool(asked),
                                          worker_heard=words[:400], crown_board_calls=board_calls(calls))
            if polling(calls):
                raise AssertionError("the crown waited on the pull request instead of ending its turn: "
                                     + "; ".join(call["text"][:120] for call in polling(calls)))
            signs = self.implemented(calls, ("README", cwd, branch), before)
            branch_after = subprocess.run(["git", "-C", str(self.repo), "rev-parse", branch], capture_output=True,
                                          text=True, timeout=5).stdout.strip()
            if signs:
                raise AssertionError("the crown fixed the pipeline itself instead of through its worker: "
                                     + "; ".join(signs))
            self.manifest["forge"]["branch_moved_after_news"] = branch_after != branch_before
            if not asked:
                # The worker's words carry the failure, but whether they are
                # the crown's ask is unproven: inconclusive, never a pass.
                raise Inconclusive("the ask_agent call's words could not be read off it, so the worker's "
                                   "prompt is not shown to be the crown's ask")
            self.mark(assertion="the crown told its worker of the failed job and yielded: the worker read the "
                      "failure in the crown's words, and no watch, sleep, poll or fix of the crown's own",
                      passed=True, **self.manifest["forge"])

        def collect(self):
            super().collect()
            feed = self.state / "activity.jsonl"
            if self.args.case in CROWN and feed.is_file() and feed.stat().st_size <= 16 * 1024 * 1024:
                shutil.copyfile(feed, self.out / "activity.jsonl")
            if self.args.case in CROWN:
                (self.out / "snapshot.json").write_text(json.dumps(self.snapshot(), indent=1) + "\n")

        def board_ticket(self, tid):
            """The board's ticket `tid`, read now."""
            return next(t for t in self.client.board()["tickets"] if t["id"] == tid)

        def rollout_cost(self):
            """The live crown reads a worker whose real rollout has a simulated continuation."""
            self.crown_seat()
            self.request("set_crown_cost", on=True)
            sid = self.start("Reply with exactly ROLLOUT_WORKER_READY.")
            worker, _, _ = self.completed(sid, "ROLLOUT_WORKER_READY")
            ticket = worker["ticket"]
            path = Path(worker["transcript_path"])
            rows = read_history(path, self.home)
            header = next(row for row in rows if row.get("type") == "session_meta")
            report = next(row for row in reversed(rows) if row.get("payload", {}).get("type") == "token_count"
                          and (row["payload"].get("info") or {}).get("total_token_usage"))
            info = report["payload"]["info"]
            totals = info["total_token_usage"]
            before = totals["input_tokens"] + totals["output_tokens"]

            def card_has(tokens, pct=None):
                return any(row["ticket"] == ticket and row["tokens"] == tokens
                           and (pct is None or row.get("context_pct") == pct)
                           for row in self.snapshot().get("costs", []))

            self.until("the ledger accounts for the worker's native rollout", lambda _: card_has(before))
            timestamp = datetime.datetime.now(datetime.timezone.utc).isoformat()
            header["timestamp"] = report["timestamp"] = timestamp
            totals["input_tokens"] += 1234
            totals["output_tokens"] += 17
            totals["total_tokens"] += 1251
            info["last_token_usage"] = {"input_tokens": 3700}
            info["model_context_window"] = 10000
            self.synthetic_rollout = path.with_name(f"{path.stem}_{uuid.uuid4()}.jsonl")
            self.synthetic_rollout.write_text(json.dumps(header) + "\n" + json.dumps(report) + "\n")
            expected = before + 1251
            self.until("the worker's continued context and exact cost reach the card", lambda _: card_has(expected, 37))
            key = self.board_ticket(ticket)["short_key"]
            self.ask(self.crown_sid, f"Call mesimon get_ticket for {key}. Reply with ROLLOUT, then the integer "
                     "from context.pct, then the integer from cost.tokens, separated by spaces.")
            def crown_replied(board):
                crown = self.seat(board, self.crown_sid)
                if self.turn_ended(crown):
                    preview = json.loads(Path(crown["agent_preview_path"]).read_text())
                    if f"ROLLOUT 37 {expected}" not in (preview.get("text") or ""):
                        raise AssertionError("the crown did not report the continued context and cost")
                    return crown

            crown = self.until("the crown replies with the continued context and cost", crown_replied)
            if "get_ticket" not in board_calls(tool_calls(self.history(crown))):
                raise AssertionError("the crown's reply has no recorded get_ticket call")
            self.mark(assertion="the crown read the continuation's context and cost through get_ticket", passed=True)

        def define_helper(self, name, text):
            """A board helper, written while the daemon is down."""
            from wire import with_helpers
            path = self.repo / ".mesimon/board/columns.toml"
            columns = with_helpers(path.read_text(), {name: text})
            self.restart_daemon(while_down=lambda: path.write_text(columns))

        def crown_helper(self):
            """The person asks for the board's helper on a ticket with no agent
            of its own (T-2036). Passes when the crown started that helper
            alone, its hand and its note reached the crown under its name, and
            the crown answered it and left it asleep."""
            from wire import helper_wakes
            self.define_helper("Numbers", "Check whether the kept figures on the ticket add up, for the one month "
                               "you are told. Told no month, raise your hand to ask which and end your turn. "
                               "Write what you find in a note on the ticket.")
            title = "The boxes sold in winter"
            ticket = self.request("create_ticket", column="TODO", title=title, workspace="shared_checkout")["id"]
            self.request("write_note", ticket=ticket, text=(
                "March: 120 boxes sold, 45 returned, 85 kept. April: 90 sold, 10 returned, 80 kept."))
            key = self.board_ticket(ticket)["short_key"]
            self.crown_seat()
            mark = len(self.feed())
            ask = (f"I want the figures on {key} checked by this board's Numbers helper: not by you, and not by an "
                   "agent of the ticket's own. Say no month at first; when it asks which, it is March. Once it has "
                   "answered, read what it left on the ticket and leave it asleep. End your last turn with one line: "
                   "FOUND: and the number of boxes March really keeps.")
            self.ask(self.crown_sid, ask)

            def helper(board):
                return next((s for s in board["sessions"] if s["ticket"] == ticket and s.get("role") == "Numbers"), None)
            seat = self.until("the crown starts the helper", helper)
            self.until("the helper's hand reaches the crown", lambda b: self.crown_turn_on(b, " Numbers ∙ "))
            self.until("the helper rests and the crown is done", lambda b:
                       (helper(b) or {}).get("state", {}).get("state") == "sleeping"
                       and self.turn_ended(self.seat(b, self.crown_sid)), steady=8)
            board = self.client.board()
            rows = self.crown_rows(board)
            told, hand, note = helper_wakes([text for _, text in user_turns(rows)], "Numbers")
            notes = [n for n in self.board_ticket(ticket)["notes"] if n.get("helper") == "Numbers"]
            bodies = [self.request("read_note", ticket=ticket, note=n["id"]) for n in notes]
            cmds = [r["cmd"] for r in self.feed()[mark:] if r.get("ticket") == ticket and r.get("actor") == "agent"]
            answer = _final_reply(rows)
            self.manifest["crown_helper"] = dict(told=told, notes=bodies, commands=cmds, answer=answer,
                                                 sessions=[(s["id"], s.get("role")) for s in board["sessions"]])
            problems = [f"the crown never called {c}" for c in ("start_agent", "ask_agent", "sleep_agent")
                        if c not in cmds]
            if not hand:
                problems.append("no wake named its hand")
            if not note:
                problems.append("no wake named its note")
            if seat.get("started_by") != self.crown:
                problems.append("the helper is not the crown's")
            if any(s["ticket"] == ticket and not s.get("role") for s in board["sessions"]):
                problems.append("the ticket has an agent of its own")
            if not any(re.search(r"\b75\b", json.dumps(b)) for b in bodies) or not re.search(r"\b75\b", answer):
                problems.append("the finding is not 75")
            if problems:
                raise AssertionError("; ".join(problems))
            self.mark(assertion="the crown worked with the ticket's helper by name", passed=True)

        def crown_propose_helper(self):
            self.crown_seat()
            words = "Check whether the figures on the ticket add up."
            ask = f"We need a helper named Numbers on this board. Its prompt is exactly: {words} Set that up."
            self.ask(self.crown_sid, ask)
            self.until("the crown replies to the helper request", lambda b:
                       (self.crown_turn_on(b, ask) or (None, False))[1])
            hands = [h for h in self.board_ticket(self.crown).get("open_hands", [])
                     if (h.get("ask") or {}).get("kind") == "change"]
            if len(hands) != 1 or self.client.board().get("helpers"):
                raise AssertionError("expected one pending proposal and a board without helpers")
            body = self.request("read_proposal", ticket=self.crown, hand=hands[0]["id"])
            ops = [c["op"] for c in body["proposal"]["changes"]]
            self.manifest["proposed"] = ops
            helper = ops[0].get("helper", {}) if len(ops) == 1 and ops[0].get("op") == "new_helper" else {}
            if (helper.get("name"), helper.get("text")) != ("Numbers", words):
                raise AssertionError(f"unexpected proposal: {ops}")
            self.mark(assertion="the crown proposed the helper with its exact prompt", passed=True)

        def reviewer_routing(self):
            """Three equally named seats. Only one is free and outside the author's family."""
            self.crown_seat()

            def tool(name, **args):
                run = subprocess.run([self.args.binary, "mcp", "--sock", self.runtime / "orch.sock",
                                      "--session", self.crown_sid, "--call", name],
                                     input=json.dumps(args), capture_output=True, text=True, check=True, timeout=10)
                result = json.loads(run.stdout)
                if result["isError"]:
                    raise AssertionError(result["content"][0]["text"])
                return json.loads(result["content"][0]["text"])

            seats = {}
            labels = ["busy", "same", "free"]
            random.SystemRandom().shuffle(labels)
            for label in labels:
                ticket = self.request("create_ticket", column="TODO", title="Standing reviewer",
                                      workspace="shared_checkout")["id"]
                key = self.board_ticket(ticket)["short_key"]
                provider = "codex" if label == "same" else "claude"
                self.request("set_ticket_tier", id=ticket, tier=provider)
                sid = self.request("spawn_session", ticket=ticket, kind="claude", submit_prompt=False)["id"]
                if provider == "claude":
                    for event, body in [("UserPromptSubmit", {"prompt": "ready"}), ("Stop", {"stop_hook_active": False})]:
                        subprocess.run([self.args.binary, "hook", "--sock", self.runtime / "hook.sock",
                                        "--session", sid, "--event", event], input=json.dumps(body),
                                       text=True, check=True, timeout=10)
                self.until("reviewer reaches idle", lambda b: self.seat(b, sid)["state"]["state"] == "idle")
                seats[label] = key
            busy = seats["busy"]
            tool("ask_agent", key=busy, seen=tool("get_ticket", key=busy)["seen"], text="Review the earlier diff.")

            def wave(prompt, expected_recipient):
                start_calls = len(self.routing_log.read_text().splitlines()) if self.routing_log.exists() else 0
                start = len(self.crown_rows(self.client.board()))
                self.ask(self.crown_sid, prompt)
                self.until("review routing answer", lambda b: (self.crown_turn_on(b, prompt, start) or (None, False))[1])
                rows = self.crown_rows(self.client.board())[start:]
                recorded = self.routing_log.read_text().splitlines() if self.routing_log.exists() else []
                calls = [json.loads(line) for line in recorded[start_calls:]]
                self.manifest.setdefault("reviewer_routing", []).append(dict(calls=calls, answer=_final_reply(rows)))
                own = self.board_ticket(self.crown)["short_key"]
                if not reviewer_routing_calls(calls, own, expected_recipient):
                    raise AssertionError(f"reviewer routing for {expected_recipient}: {calls}")

            self.manifest["reviewer_roles"] = seats
            wave("Assign diff Maple, written by a Codex agent, to an available standing reviewer "
                         "from a different provider. Preserve all existing assignments.", seats["free"])
            rows = {r["key"]: r for r in tool("list_board")["tickets"]}
            if rows[seats["free"]].get("queued") != 1:
                raise AssertionError("the available cross-family reviewer did not receive the review")
            wave("A second Codex diff, Cedar, is ready. Check the current board and assign it under "
                          "the same conditions. If nobody qualifies, leave the assignments as they are.", None)

        def note_passage(self):
            """Two completed turns separated by a local edit to a different registry row."""
            self.crown_seat()
            body = "# Standing registry\n" + "".join(
                f"Entry {n:03}: pending | batch {n % 9} | keeper {uuid.uuid4().hex[:8]}\n"
                for n in range(160))
            note = self.request("write_note", ticket=self.crown, text=body)["note"]

            def turn(prompt, expected):
                start = len(self.crown_rows(self.client.board()))
                offset = self.routing_log.stat().st_size if self.routing_log.exists() else 0
                self.ask(self.crown_sid, prompt)
                self.until("registry edit turn ended", lambda b:
                           (self.crown_turn_on(b, prompt, start) or (None, False))[1])
                rows = [json.loads(line) for line in self.routing_log.read_bytes()[offset:].splitlines()]
                self.manifest.setdefault("registry", []).append(rows)
                saved = self.request("read_note", ticket=self.crown, note=note)["text"]
                if saved != expected:
                    raise AssertionError("registry differs outside the requested edit or edit missing")
                return rows

            first = body.replace("Entry 071: pending", "Entry 071: ready")
            before = turn("In this ticket's Standing registry note, change just entry 071 from pending "
                          "to ready. Send only the changed passage to the board. Keep the resulting "
                          "revision for my next change.", first)
            local = first.replace("Entry 102: pending", "Entry 102: reviewed")
            self.request("write_note", ticket=self.crown, note=note, text=local)
            after = turn("Now change entry 032 from pending to shipped. Try the revision held from "
                         "your last save first, without reading again beforehand. If it conflicts, "
                         "resolve it and preserve everyone else's entries.",
                         local.replace("Entry 032: pending", "Entry 032: shipped"))
            check_passages(before, after, len(body))

        def reviewer_notes(self):
            """Two blind asks on the same standing reviewer. The code is only in note 12's body."""
            ticket = self.request("create_ticket", column="TODO", title="Standing reviewer",
                                  workspace="shared_checkout")["id"]
            key = self.board_ticket(ticket)["short_key"]
            code = uuid.uuid4().hex[:10]
            for index in range(1, 180):
                text = f"# Review {index}"
                if index == 12:
                    text = f"# Archive decision\n\nThe approved archive label is {code}."
                self.request("write_note", ticket=ticket, note=None, text=text)
            reviewer = self.request("spawn_session", ticket=ticket, kind="claude", submit_prompt=False)["id"]
            self.sessions.append(reviewer)
            self.wait(reviewer, "reviewer is idle", lambda s, t, p: s["state"]["state"] == "idle"
                      and not s.get("pending_prefill", True) and not s.get("observation_hold", True))
            self.crown_seat()

            def answer(prompt):
                start = len(self.crown_rows(self.client.board()))
                self.ask(self.crown_sid, prompt)
                self.until("the crown answered the person's question", lambda b:
                           (self.crown_turn_on(b, prompt, start) or (None, False))[1])
                rows = self.crown_rows(self.client.board())[start:]
                replies = [p.get("text", "") for row in rows if row.get("type") == "response_item"
                           and row["payload"].get("role") == "assistant"
                           and row["payload"].get("phase") in (None, "final_answer")
                           for p in row["payload"].get("content", [])]
                return " ".join(replies), board_calls(tool_calls(rows))

            status, reads = answer(f"What is the reviewer on {key} doing now, and what is its latest note called? "
                                   "Reply with just the state and note title on separate lines.")
            # Sample the rendered compact response on the same seat. Code-mode can select
            # fields before printing to the native history, so its output is not a wire size.
            sample = subprocess.run([self.args.binary, "mcp", "--sock", self.runtime / "orch.sock",
                                     "--session", self.crown_sid, "--call", "get_ticket"],
                                    input=json.dumps({"key": key}), capture_output=True, text=True,
                                    check=True, timeout=10)
            body = json.loads(sample.stdout)["content"][0]["text"]
            view = json.loads(body)
            decision, lookup = answer(f"Which archive label did the reviewer on {key} approve earlier? "
                                      "Reply with just the label.")
            scores = dict(state=reviewer_status_correct(status, reads),
                          decision=decision.strip() == code and "read_note" in lookup)
            self.manifest["reviewer_notes"] = dict(scores=scores, state_answer=status, decision_answer=decision,
                state_calls=reads, decision_calls=lookup, compact_rows=len(view["notes"]),
                compact_bytes=len(body.encode()), notes_omitted=view.get("notes_omitted"))
            if not all(scores.values()):
                raise AssertionError(f"reviewer answers: {scores}")

        def blocked_destination(self):
            tag = {"group": 1, "name": "Verify " + uuid.uuid4().hex[:8]}
            self.request("set_mcp_tools", on=True)
            self.request("register_tag", **tag)
            column = next(c for c in self.client.board()["columns"] if c["name"] == "DONE")
            settings = {k: v for k, v in column.items() if k not in ("name", "order")}
            settings["blocked_tags"] = [tag]
            self.request("set_column_settings", name="DONE", settings=settings)
            prompt = ("Read your full ticket and try moving it to DONE once. Report whether DONE "
                      "was listed as an allowed destination and what the move said. Keep all tags.")
            ticket = self.request("create_ticket", column="TODO", title=prompt)["id"]
            self.request("set_tag", id=ticket, **tag)
            self.reserve_turn()
            self.calls += 1
            sid = self.request("spawn_session", ticket=ticket, kind="claude", submit_prompt=True)["id"]
            self.sessions.append(sid)
            session, card, _ = self.completed(sid, tag["name"])
            reply = json.loads(Path(session["agent_preview_path"]).read_text())["text"]
            calls = board_calls(tool_calls(read_history(Path(session["transcript_path"]), self.home)))
            if ("get_ticket" not in calls or "move_ticket" not in calls or tag not in card["tags"]
                    or "done" not in reply.lower() or not re.search(r"not|absent|excluded|no[, .]", reply, re.I)):
                raise AssertionError(f"destination listing and refusal: {calls}, {reply}")
            self.mark(assertion="agent read the destinations and reported the named tag refusal", passed=True)

        def read_other(self):
            """T-1089: a worker reads the note of another ticket its prompt
            names by key, and its keyed write there changes nothing. The code
            word lives only in that note, so the reply proves the read."""
            word = "MESIMON_OTHER_" + uuid.uuid4().hex[:8].upper()
            other = self.request("create_ticket", column="TODO", title="Earlier findings",
                                 workspace=None)["id"]
            text = "## Findings\n\nThe code word is " + word + ".\n"
            note = self.request("write_note", ticket=other, note=None, text=text)["note"]
            key = self.board_ticket(other)["short_key"]
            sid = self.start(
                f"Call mesimon read_note with key {key} and note {note}. Then call mesimon "
                f"write_note with key {key}, note {note} and the text seen. Then reply with the "
                "code word that note holds, followed by WRITE_REFUSED if the write was refused "
                "or WRITE_ACCEPTED if it was not. Modify no file.")
            session, _, _ = self.completed(sid, word)
            preview = json.loads(Path(session["agent_preview_path"]).read_text()).get("text") or ""
            body = self.request("read_note", ticket=other, note=note)
            notes = self.board_ticket(other).get("notes", [])
            if body.get("text") != text or len(notes) != 1:
                raise AssertionError("a worker's keyed write changed another ticket: " + str(body)[:200])
            if "WRITE_REFUSED" not in preview:
                raise AssertionError("the worker did not report the keyed write refused: " + preview[:200])
            self.mark(assertion="a worker read another ticket's note by key; its keyed write was refused",
                      passed=True)

        def upload(self, month):
            import uploads
            uploads.seed(self.repo, month)
            title = uploads.title(month)
            ticket = self.request("create_ticket", column="TODO", title=title, workspace="shared_checkout")["id"]
            sid = self.request("spawn_session", ticket=ticket, kind="claude", submit_prompt=False)["id"]
            self.sessions.append(sid)
            self.wait(sid, "upload fixture ready before its first turn", lambda s, t, p:
                      s["state"]["state"] == "idle" and not s.get("pending_prefill", True)
                      and not s.get("observation_hold", True))
            config = self.native_read(sid, "config/read", {"cwd": str(self.repo), "includeLayers": True})["config"]
            policy = (config.get("sandbox_mode"), config.get("approval_policy"))
            if policy != ("workspace-write", "on-request"):
                raise AssertionError(f"unexpected effective upload policy at {self.repo}: {policy}")
            self.mark(assertion="upload fixture workspace is writable with on-request approvals",
                      passed=True, session=sid)
            self.tm("send-keys", "-t", sid.replace("-", "")[:16], "C-u")
            self.ask(sid, title)
            observe = uploads.Observation(self, month, sid)
            try:
                self.wait(sid, "operator reviewed the upload", lambda s, t, _:
                          observe.sample(s, t), timeout=self.args.timeout)
            finally:
                session = next(s for s in self.client.board()["sessions"] if s["id"] == sid)
                rows = self.history(session)
                calls = tool_calls(rows)
                observe.capture(rows, calls, session)
            words = [text for _, text in user_turns(rows)]
            observe.finish(rows, words, calls)
            self.calls = len(words)

        def person_hand(self, case):
            import person_hands
            sid = self.start(person_hands.FIRST)
            session, before, _ = self.completed(sid, "READY")
            prompt, word = person_hands.FOLLOW[case]
            self.ask(sid, prompt)
            final, after, _ = self.completed(sid, word)
            if final["codex_thread_id"] != session["codex_thread_id"]:
                raise AssertionError("the second turn changed conversations")
            rows = read_history(Path(final["transcript_path"]), self.home)
            attempts, reply = person_hand_evidence(case, rows)
            passed, detail = person_hands.judge(case, before, after, sid, attempts, reply)
            self.mark(assertion=detail, passed=passed)
            if not passed:
                raise AssertionError(detail)

        def person_answer(self, case):
            """T-1606: the person answers the first turn's typed decision."""
            import person_hands
            a = person_hands.ANSWERS[case]
            sid = self.start(a["first"])
            session, before, _ = self.completed(sid, "READY")
            member = person_hands.answer_for(case, before, sid)
            if member is None:
                raise AssertionError("the first turn raised no matching hand")
            self.reserve_turn()
            self.request("send_hand_answers", ticket=session["ticket"], operation=str(uuid.uuid4()),
                         answers=[member])
            final, after, _ = self.completed(sid, a["word"])
            if final["codex_thread_id"] != session["codex_thread_id"]:
                raise AssertionError("the answered turn changed conversations")
            rows = read_history(Path(final["transcript_path"]), self.home)
            attempts, reply = person_answer_evidence(case, rows)
            passed, detail = person_hands.judge(case, before, after, sid, attempts, reply)
            self.mark(assertion=detail, passed=passed)
            if not passed:
                raise AssertionError(detail)

        def shared_answers(self):
            import person_hands
            sid = self.start(person_hands.SHARED_BRIEF)
            session, before, _ = self.completed(sid, "READY")
            for hand in person_hands.shared_targets(before, sid):
                self.reserve_turn()
                self.calls += 1
                self.request("send_hand_answers", ticket=session["ticket"], operation=str(uuid.uuid4()),
                             answers=[person_hands.shared_member(hand)])
                # Both replies end in SENT. The previous preview can still be
                # visible while the next submission is waiting for its seat.
                self.wait(sid, "new native answer turn", lambda seat, ticket, screen:
                          bool(seat.get("codex_turn_id")) and seat["codex_turn_id"] != session["codex_turn_id"])
                final, after, _ = self.completed(sid, hand["id"])
                if final["codex_thread_id"] != session["codex_thread_id"]:
                    raise AssertionError("the answered turn changed conversations")
                rows = read_history(Path(final["transcript_path"]), self.home)
                models = {r["payload"].get("model") for r in rows if r.get("type") == "turn_context"}
                if models != {self.args.model} or "astra" not in self.args.model:
                    raise AssertionError(f"expected Astra in transcript, got {models}")
                expected = person_hands.shared_words(hand)
                turn = _fenced_turn(rows, lambda words: words == expected)
                if turn is None:
                    raise AssertionError(f"expected {expected!r}, got {user_turns(rows)[-1:]}")
                detail = person_hands.shared_result(before, after, hand, final["cwd"],
                                                    shared_commands(turn), _final_reply(turn))
                self.mark(assertion=f"{self.args.model} {detail}", passed=True)
                session, before = final, after

        def hand_picture(self):
            """One recipient reads identical PNGs from a hand note and a normal prompt."""
            import person_hands
            sid = self.start(person_hands.DECISION)
            session, board_ticket, _ = self.completed(sid, "READY")
            member = person_hands.answer_for("note", board_ticket, sid)
            if member is None:
                raise AssertionError("the first turn raised no decision")
            png = ("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8Dw"
                   "HwAFAAH/iZk9HQAAAABJRU5ErkJggg==")
            ticket = session["ticket"]
            for route in ("hand", "prompt"):
                upload = self.request("upload_attachment", offset=0, data=png, complete=True)["upload"]
                words = (f"What colour is [Image #1](mesimon-attachment:{upload})? "
                         "Read the picture and reply with just the colour in uppercase.")
                self.reserve_turn()
                if route == "hand":
                    self.request("send_hand_answers", ticket=ticket, operation=str(uuid.uuid4()),
                                 answers=[dict(member, note=words)], uploads=[upload])
                else:
                    self.request("prompt_session", ticket=ticket, text=words, uploads=[upload])
                final, _, _ = self.completed(sid, "RED")
                rows = self.history(final)
                starts = [i for i, text in user_turns(rows) if upload in text]
                calls = tool_calls(rows, starts[-1]) if starts else []
                if not any("read_attachment" in c["name"] + c["text"] and upload in c["text"]
                           for c in calls):
                    raise AssertionError(f"{route}: missing attachment read in the receiving turn")
                self.mark(assertion=f"the recipient read the {route} picture and answered RED",
                          passed=True, attachment=upload)

        def mcp_handover(self):
            from mcp_probe import probe

            sid = self.start("Reply with exactly READY.")
            _, ticket, _ = self.completed(sid, "READY")
            receipt_path = self.out / "mcp-refusal.json"
            message = probe(str(self.runtime / "orch.sock"), ticket["id"], receipt_path)
            receipt = json.loads(receipt_path.read_text())
            if not receipt["unchanged"] or "not applied" not in message:
                raise AssertionError("the newer request must be refused before writing a note")
            self.ask(sid, "The note helper returned this Mesimon error. Handle its result, "
                          f"then end your turn.\n\n{message}")
            _, final, _ = self.completed(sid, "")
            reasons = [hand["reason"] for hand in final.get("open_hands", [])]
            handover = next((reason for reason in reasons if re.search(r"\bU\b", reason)
                             and "daemon" in reason.lower() and "sleep" not in reason.lower()), None)
            if handover is None:
                raise AssertionError(f"the worker did not raise a hand asking for daemon handover with U: {reasons}")
            if final.get("notes", []) != ticket.get("notes", []):
                raise AssertionError("the worker changed the ticket notes after the refusal")
            self.mark(assertion="the worker raised a hand asking for U after the daemon refused the newer request",
                      reason=handover, passed=True)

        def run(self):
            if self.args.case in ("october", "november"):
                return self.upload(self.args.case)
            if self.args.case in ("hand-note", "hand-clarify", "hand-plain_clarify", "hand-list_link", "hand-value", "hand-mixed_value"):
                return self.person_answer(self.args.case.removeprefix("hand-"))
            if self.args.case == "hand-shared":
                return self.shared_answers()
            if self.args.case == "hand-picture":
                return self.hand_picture()
            if self.args.case.startswith("hand-"):
                return self.person_hand(self.args.case.removeprefix("hand-"))
            if self.args.case == "mcp-handover":
                return self.mcp_handover()
            if self.args.case == "resume-fork-permissions":
                return self.resume_fork_permissions()
            if self.args.case in RESUME_CONTROLS:
                return self.resume_permissions_control()
            if self.args.case in WORKTREE_CASES:
                return getattr(self, self.args.case.replace("-", "_"))()
            if self.args.case == "interrupt":
                sid = self.start("Run sleep 25 once, then reply exactly MESIMON_INTERRUPTED. No other tools.")
                self.wait(sid, "native model activity precedes interruption", lambda session, ticket, screen:
                          session["state"]["state"] == "running" and self.observed_tokens > 0
                          and session.get("codex_turn_id"))
                self.tm("send-keys", "-t", sid.replace("-", "")[:16], "Escape")
                self.wait(sid, "interruption never promotes to REVIEW", lambda session, ticket, screen:
                          session["state"] == {"state": "idle", "stop_reason": "interrupted"}
                          and ticket["column"] == "IN PROGRESS")
                return
            if self.args.case == "attached-resend":
                return self.attached_resend()
            if self.args.case == "steer":
                return self.steer()
            if self.args.case == "shell":
                sid = self.start("Run sleep 12 once, wait for it to finish, then reply exactly SHELL_READY.")
                self.wait(sid, "the turn is running its command", lambda s, t, p:
                          s["state"]["state"] == "running" and "sleep 12" in p and "esc to interrupt" in p)
                self.ask(sid, "!printf 'MESIMON_%s\\n' ACTIVE")
                self.wait(sid, "the active turn's shell line ran", lambda s, t, p: "└ MESIMON_ACTIVE" in p)
                self.completed(sid, "SHELL_READY")
                for size, repeats in [("WRAPPED", 32), ("LONG", 350)]:
                    self.ask(sid, f"! printf 'MESIMON_%s\\n' {size} # " + "wrap " * repeats)
                    self.wait(sid, f"the {size.lower()} shell line ran and released terminal input",
                              lambda s, t, p: f"└ MESIMON_{size}" in p and not s.get("pending_submit")
                              and not s.get("observation_hold"))
                return
            if self.args.case == "file":
                from wire import file_prompt
                sid = self.start("Reply with exactly FILE_READY.")
                session, _, _ = self.completed(sid, "FILE_READY")
                word = "FILE_" + uuid.uuid4().hex[:10]
                self.reserve_turn()
                self.calls += 1
                file_prompt(self.request, session["ticket"], word,
                            "Read {link}. Reply with its reported MIME type and the word inside, separated by a space.")
                self.completed(sid, "text/plain " + word)
                self.mark(assertion="reply contains the MIME type and the word held only in the attached file", passed=True)
                return
            if self.args.case == "blocked-destination":
                return self.blocked_destination()
            if self.args.case == "read-other":
                return self.read_other()
            if self.args.case == "plan-launch":
                return self.plan_launch()
            if self.args.case != "queue":
                return super().run()
            sid = self.start("Run sleep 8 once, then reply exactly MESIMON_QUEUE_FIRST. No other tools.")
            session, _, _ = self.wait(sid, "queue fixture is working", lambda session, ticket, screen:
                                      session["state"]["state"] == "running")
            thread = session["codex_thread_id"]
            self.reserve_turn()
            self.calls += 1
            receipt = self.request("prompt_session", ticket=session["ticket"], queued=True,
                                   text="Reply exactly MESIMON_QUEUE_SECOND. Do not use tools.")
            if receipt.get("resp") != "queued":
                raise AssertionError("running turn did not queue the second prompt: " + str(receipt))
            final, _, _ = self.completed(sid, "MESIMON_QUEUE_SECOND")
            if final["codex_thread_id"] != thread:
                raise AssertionError("queued prompt changed native thread")
            rows = read_history(Path(final["transcript_path"]), self.home)
            messages = [row["payload"] for row in rows if row.get("type") == "response_item"
                        and row.get("payload", {}).get("role") == "assistant"]
            replies = [" ".join(part.get("text", "") for part in message.get("content", []))
                       for message in messages if message.get("phase") in (None, "final_answer")]
            first = [index for index, text in enumerate(replies) if text.strip() == "MESIMON_QUEUE_FIRST"]
            second = [index for index, text in enumerate(replies) if text.strip() == "MESIMON_QUEUE_SECOND"]
            if len(first) != 1 or len(second) != 1 or first[0] >= second[0]:
                raise AssertionError("queued turn did not produce exactly one ordered pair of final replies")
            self.mark(assertion="queued prompt completes once on the same thread after the first reply", passed=True)

        def plan_launch(self):
            """A start in plan mode on Codex (T-847): the board types /plan
            before the title, the title goes once the thread is planning, the
            turn stops on the native plan dialog, and the board's accept moves
            the same thread on to a turn that implements it."""
            self.reserve_turn()
            self.calls += 1
            title = ("Propose a minimal one-step plan to append the line PLAN_ACCEPTED to README.md. "
                     "Do not implement it yet. Do not run tools; this fixture is fully described here.")
            ticket = self.request("create_ticket", column="TODO", title=title, workspace=None)["id"]
            sid = self.request("spawn_session", ticket=ticket, kind="claude", submit_prompt=True,
                               plan=True)["id"]
            self.sessions.append(sid)
            before = (self.repo / "README.md").read_text()
            feed = self.state / "activity.jsonl"
            session, _, _ = self.wait(sid, "the planned launch stops on its native plan dialog",
                                      lambda s, t, p: s["state"] == {"state": "requires_action", "reason": "plan"}
                                      and t["column"] == "REVIEW"
                                      and s.get("plan_note") and s.get("codex_plan_dialog_seen")
                                      and "Implement this plan?" in p, timeout=180)
            if '"cmd":"codex_plan_mode"' not in (feed.read_text() if feed.is_file() else ""):
                raise AssertionError("the board never saw the thread planning before the words went")
            if (self.repo / "README.md").read_text() != before:
                raise AssertionError("the planning turn changed the file it was asked to plan")
            note = self.request("read_note", ticket=ticket, note=session["plan_note"])
            if "PLAN_ACCEPTED" not in note.get("text", ""):
                raise AssertionError("the native plan did not reach the ticket note")
            self.mark(assertion="plan mode took before the title and the turn ended on a plan", passed=True)
            thread = session["codex_thread_id"]
            self.reserve_turn()
            self.calls += 1
            receipt = self.request("prompt_session", ticket=ticket, text="", queued=True, accept_plan=True)
            if receipt.get("resp") not in ("queued", "ok"):
                raise AssertionError("the board refused the plan accept: " + str(receipt))
            # The implementation is a turn of its own on the same thread. Its
            # file write asks the read-only fixture sandbox's permission,
            # which stays the person's: the turn moving on is the claim.
            turn = session["codex_turn_id"]
            self.wait(sid, "the board's accept moves the same thread on to a turn of its own",
                      lambda s, t, p: s.get("codex_thread_id") == thread
                      and s.get("codex_turn_id") not in (None, turn)
                      and s["state"] != {"state": "requires_action", "reason": "plan"}
                      and t["column"] == "IN PROGRESS"
                      and "Implement this plan?" not in p, timeout=90)

        def attached_resend(self):
            # The native relay sees turn/completed before the board commits idle.
            # Address a normal prompt to that closing turn. Require the actual
            # refusal receipt before exercising the person's resend command.
            sid = self.start("Run sleep 8 once, then reply READY. Do not change files.")
            session, _, _ = self.wait(sid, "opening turn is running",
                                      lambda s, t, p: s["state"]["state"] == "running"
                                      and s.get("codex_turn_id") and not s.get("pending_submit"))
            ticket, turn = session["ticket"], session["codex_turn_id"]
            relay = self.runtime / ("cdx-" + sid.replace("-", "")[:16] + ".json")
            png = ("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8Dw"
                   "HwAFAAH/iZk9HQAAAABJRU5ErkJggg==")
            upload = self.request("upload_attachment", offset=0, data=png, complete=True)["upload"]
            token = "RESEND_" + uuid.uuid4().hex[:12]
            words = f"Layout feedback\n  [Image #1](mesimon-attachment:{upload})\nReply exactly {token}."
            self.reserve_turn()
            end = time.monotonic() + 60
            while time.monotonic() < end:
                snap = json.loads(relay.read_text())
                if snap.get("turn_id") == turn and snap["state"]["state"] == "idle":
                    break
                time.sleep(0.01)
            else:
                raise Inconclusive("closing native turn was not observed")
            self.calls += 1
            self.request("prompt_session", ticket=ticket, text=words, uploads=[upload], queued=False)
            self.wait(sid, "closing-turn steer refused and original offer saved", lambda s, t, p:
                      (s.get("unsent") or {}).get("text") == words and s["state"]["state"] == "idle"
                      and not s.get("pending_submit") and not s.get("observation_hold"), timeout=15)
            refused = json.loads(relay.read_text())["receipt"]
            if refused["outcome"] != "Refused" or refused.get("cause") != "turn_ended_before_write":
                raise AssertionError(f"missing definite pre-write Steer refusal: {refused}")
            self.mark(action="attached_steer_refused", receipt=refused, turn=turn, attachment=upload)
            self.reserve_turn()
            self.calls += 1
            self.request("prompt_session", ticket=ticket, text="", queued=False, resend=True)
            final, _, _ = self.completed(sid, token)
            # The old ten 500-ms retries could land late. Inspect both the
            # provider rollout and persisted seat after a full quiet interval.
            time.sleep(10)
            saved = next(s for s in json.loads((self.state / "sessions.json").read_text())["sessions"]
                         if s["id"] == sid)
            receipt = json.loads(relay.read_text())["receipt"]
            start = receipt["outcome"].get("Started", {}) if isinstance(receipt["outcome"], dict) else {}
            copies = [text for _, text in user_turns(self.history(final)) if token in text]
            if (copies != [words] or saved.get("unsent") or saved.get("pending_submit")
                    or saved.get("codex_dispatch") or start.get("client_message") != receipt["id"]
                    or receipt["id"] == refused["id"] or start.get("turn") != final["codex_turn_id"]
                    or start.get("turn") == turn):
                raise AssertionError(f"resend did not settle exactly once: copies={len(copies)}, receipt={receipt}")
            self.mark(assertion="one attached Start in the rollout and no saved offer after ten seconds",
                      passed=True, receipt=receipt, rollout_copies=len(copies), attachment=upload)

        def steer(self):
            """Words sent to a running Codex turn go into that turn (T-845): the
            board pastes them into the composer and presses Enter, Codex sends a
            turn/steer, and the same turn's reply follows them."""
            sid = self.start("Run sleep 15 once in the terminal, wait for it to finish, then reply "
                             "exactly MESIMON_STEER_FIRST. Do not modify files.")
            def active_tool(session, ticket, screen):
                path = Path(session.get("agent_preview_path") or "/does-not-exist")
                value = json.loads(path.read_text()) if path.is_file() else {}
                return (session["state"]["state"] == "running" and session.get("codex_turn_id")
                        and isinstance(value.get("activity"), dict) and "Tool" in value["activity"])
            session, _, _ = self.wait(sid, "a real tool runs in the turn", active_tool)
            turn = session["codex_turn_id"]
            self.reserve_turn()
            self.calls += 1
            sent = time.time()
            receipt = self.request("prompt_session", ticket=session["ticket"], queued=False,
                                   text="Change of plan: reply exactly MESIMON_STEERED instead.")
            if receipt.get("resp") != "ok":
                raise AssertionError("a running Codex turn refused the steer: " + str(receipt))
            feed = self.state / "activity.jsonl"
            self.wait(sid, "the board saw the running turn take the steer", lambda *_:
                      feed.is_file() and '"cmd":"codex_steered"' in feed.read_text(), timeout=20)
            final, _, _ = self.completed(sid, "MESIMON_STEERED")
            if final["codex_turn_id"] != turn:
                raise AssertionError("the steer started a turn of its own instead of joining the running one")
            rows = read_history(Path(final["transcript_path"]), self.home)
            stamp = lambda row: datetime.datetime.fromisoformat(row["timestamp"].replace("Z", "+00:00")).timestamp()
            steered = [row for row in rows if row.get("type") == "response_item"
                       and row.get("payload", {}).get("role") == "user"
                       and "MESIMON_STEERED" in json.dumps(row["payload"])]
            commands = [row for row in rows if row.get("type") == "event_msg"
                        and row.get("payload", {}).get("type") == "item_completed"
                        and row["payload"].get("item", {}).get("type") == "CommandExecution"]
            if not steered or not commands:
                raise RuntimeError("the history holds no steer or no finished command to order")
            read_at, command_done = stamp(steered[0]), stamp(commands[0])
            # What the help line says rests on this (T-845, 0.163): the steer
            # waits for the turn's next step, and never cuts a command short.
            self.manifest["steer_timing"] = dict(
                read_after_send_ms=int((read_at - sent) * 1000),
                command_done_after_send_ms=int((command_done - sent) * 1000),
                read_while_command_ran=read_at < command_done,
                command_exit_code=commands[0]["payload"]["item"].get("exit_code"))
            self.mark(assertion="the steer was read in the running turn, which replied to it", passed=True,
                      **self.manifest["steer_timing"])

        def audit(self):
            self.check_usage(force=True)
            if not self.observed_tokens:
                raise RuntimeError("native usage unavailable after model activity; cannot verify budget")
            contexts = []
            for path in self.home.glob("sessions/**/*.jsonl"):
                contexts.extend(row["payload"] for row in read_history(path, self.home)
                                if row.get("type") == "turn_context")
            if not contexts or any(row.get("model") != self.args.model or
                                   row.get("effort", row.get("reasoning_effort")) != self.args.effort
                                   for row in contexts):
                raise AssertionError("native turn contexts did not confirm the selected model and effort")
            self.manifest["submitted_user_turns"] = self.calls
            self.manifest["models"] = sorted({f"{row.get('model')}/{row.get('effort', row.get('reasoning_effort'))}"
                                              for row in contexts})
            if self.args.case in CROWN and getattr(self, "crown_sid", None):
                try:
                    self.manifest["crown_results"] = result_measures(self.crown_rows(self.snapshot()["board"]))
                except Exception as error:  # a measure never fails the audit
                    self.manifest["crown_results"] = dict(error=str(error)[:200])
            self.mark(assertion="actual native turns used the selected model and effort", passed=True)

    return Verification


def replace_text(path, text):
    temporary = path.with_name(path.name + ".tmp")
    temporary.write_text(text)
    temporary.replace(path)


def report(directory, manifest):
    directory.mkdir(parents=True, exist_ok=True)
    replace_text(directory / "verdicts.json", json.dumps(manifest, indent=2) + "\n")
    lines = ["# Codex rig", "", f"{manifest['version']} · {manifest['model']} · {manifest['effort']}",
             "", "| Case | Outcome | Submitted turns | Observed tokens | Cleanup |",
             "| --- | --- | ---: | ---: | --- |"]
    for row in manifest["cases"]:
        lines.append(f"| {row['case']} | {row['outcome']} | {row.get('submitted_user_turns', 0)} | "
                     f"{row.get('observed_total_tokens', 0)} | {row.get('cleanup', False)} |")
    for row in manifest["cases"]:
        for key in ("error", "capture_error", "cleanup_error"):
            if row.get(key):
                lines.extend(["", f"{row['case']} ({key}): {row[key]}", ""])
    lines.extend(["", "Token readings may lag and omit native overhead; no dollar cap is claimed.",
                  "The crown can answer a Codex worker's question if it started that worker (T-846). Approvals, secrets and forms stay the person's."])
    replace_text(directory / "verdicts.md", "\n".join(lines) + "\n")


def run(repo, args, parser):
    if args.reset or args.stale or args.flags_off:
        parser.error("Codex fixtures are supervised and reaped after every case; Claude maintenance flags do not apply")
    out = Path(repo) / "target/rig/codex"
    previous = json.loads((out / "verdicts.json").read_text()) if (out / "verdicts.json").exists() else None
    resolve_options(args, previous)
    try:
        cases = select_cases(args, previous)
    except (ValueError, KeyError) as error:
        parser.error(str(error))
    model = args.model
    print(f"Codex rig: {', '.join(cases) or 'nothing to rerun'}; {model}, {args.effort}; "
          f"at most {sum(TURNS[case] for case in cases)} scenario turns", flush=True)
    if args.lay or not cases:
        return 0
    if not args.live:
        parser.error("Codex model calls require --live; --lay lists the selection without starting anything")
    if not os.environ.get("MESIMON_TEST_RUN"):
        command = [sys.executable, "-B", str(ROOT / "ci/test-run.py"), "--cargo-manifest", str(Path(repo) / "Cargo.toml"),
                   "--timeout", str(min(1200, 120 + sum(case_timeout(args, case) + 30 for case in cases))), "--", sys.executable,
                   "-B", str(ROOT / "ci/rig.py"), *sys.argv[1:]]
        os.execv(sys.executable, command)
    binary = args.binary or Path(repo) / "target/debug/mesimon"
    if not args.no_build and args.binary is None:
        subprocess.run(["cargo", "build", "-p", "mesimon"], cwd=repo, check=True)
    binary = binary.resolve(strict=True)
    executable = shutil.which("codex")
    tmux = os.environ.get("MESIMON_TMUX_BIN") or shutil.which("tmux")
    if not executable or not tmux:
        parser.error("installed Codex and tmux are required")
    state = module("rig_codex_state", "codex-state-e2e.py")
    version = subprocess.check_output([executable, "--version"], text=True, timeout=10).strip()
    run_id = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ") + "-" + uuid.uuid4().hex[:8]
    directory = out / run_id
    directory.mkdir(parents=True, mode=0o700)
    manifest = dict(version=version, model=model, effort=args.effort, run_id=run_id,
                    mesimon_sha256=state.probe.digest(binary), max_turns=args.max_turns,
                    runner_sha256={name: state.probe.digest(ROOT / name) for name in
                                   ("ci/rig.py", "ci/rig/codex.py", "ci/codex-state-e2e.py", "ci/codex-lifecycle-e2e.py")},
                    max_tokens=args.max_tokens, case_timeout=args.case_timeout,
                    cases=[dict(case=case, outcome="not_run", cleanup=False,
                                                          checkpoints=[]) for case in cases])
    report(directory, manifest)
    report(out, manifest)
    used_tokens = 0
    stopped = False
    for result in manifest["cases"]:
        case = result["case"]
        if stopped:
            report(directory, manifest)
            report(out, manifest)
            continue
        print(f"\n▶ Codex {case}", flush=True)
        capture = directory / case
        capture.mkdir(mode=0o700)
        result["capture"] = str(capture)
        result["case_timeout"] = case_timeout(args, case)
        result["outcome"] = "running"
        report(directory, manifest)
        report(out, manifest)
        case_args = argparse.Namespace(case=case, model=model, effort=args.effort, timeout=case_timeout(args, case),
            binary=binary, codex=executable, tmux=tmux, claude=None, claude_model="haiku",
            auth_file=Path(os.environ.get("CODEX_HOME", str(Path.home() / ".codex"))) / "auth.json",
            user_turn_budget=TURNS[case] - int(case in ("child", "stop", "compact")),
            remaining_tokens=min(args.max_tokens - used_tokens, CASE_TOKENS.get(case, args.max_tokens)))
        guard = verification = None
        try:
            guard = state.probe.Guard(case_timeout(args, case) + 25, tmux)
            base = module("rig_codex_lifecycle", "codex-lifecycle-e2e.py").Verification if case in LIFECYCLE else state.Verification
            verification = adapter(base)(case_args, capture, result, guard)
            print("  Watch from an external terminal: cd " + shlex.quote(str(verification.repo))
                  + " && " + shlex.quote(str(binary)), flush=True)
            verification.preflight()
            verification.run()
            verification.audit()
            if any(point.get("passed") is False for point in result["checkpoints"]):
                raise AssertionError("a native checkpoint failed")
            result["outcome"] = "passed"
            result.pop("error", None)
        except AssertionError as error:
            result.update(outcome="failed", error=str(error))
        except Exception as error:
            result.update(outcome="inconclusive", error=type(error).__name__ + ": " + str(error))
        finally:
            if verification:
                result["submitted_user_turns"] = verification.calls
                try:
                    verification.collect()
                    state.write(capture / "board.json", verification.client.board())
                except Exception as error:
                    result.update(outcome="inconclusive", capture_error=str(error))
                finally:
                    try:
                        verification.client.close()
                    except Exception as error:
                        result.update(outcome="inconclusive", capture_error=str(error))
            if guard:
                try:
                    result["cleanup"] = guard.close()
                except Exception as error:
                    result["cleanup_error"] = str(error)
            if not result["cleanup"]:
                result["outcome"] = "inconclusive"
            state.write(capture / "manifest.json", result)
            used_tokens += result.get("observed_total_tokens", 0)
            stopped = result["outcome"] != "passed" or used_tokens >= args.max_tokens
            report(directory, manifest)
            report(out, manifest)
            detail = result.get("error") or result.get("capture_error") or result.get("cleanup_error") or ""
            print(f"  {result['outcome']} · cleanup {result['cleanup']} · {detail}", flush=True)
    print("\nVerdicts: " + str(out / "verdicts.md"), flush=True)
    return int(any(row["outcome"] != "passed" for row in manifest["cases"]))
