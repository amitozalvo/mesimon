#!/usr/bin/env python3
"""A stand-in for agy (T-1225, T-1233, T-1235): it paints agy's screens, takes
its keys, and runs the hooks and the title command a mesimon launch registered,
in the shapes agy 1.5.8–1.5.13 draws and sends.

`agy models` (T-1234) prints what 1.5.9 prints, a progress line and then
`id<TAB>label` lines, counts the call in `agy-models.log` and exits.

Otherwise it reads `--add-dir <folder>` and `--settings <file>` off its argv, as agy
does, and appends that argv to `agy-argv.jsonl` beside itself. A folder
the settings' `trustedWorkspaces` does not name exactly gets the trust
dialog first (`Do you trust the contents of this project?`, the cursor `>`
on Yes, the feed reading `initializing` while it stands); `No, exit` exits.
Then the box: a rule, `> ` and the input (a placeholder before the cursor
while it is empty), a rule, the footer. Keys, in raw mode: a bracketed
paste goes into the box whole, Enter submits it, Ctrl+U clears it, a first
Ctrl+C only warns ("press ctrl+c again to exit") and a second exits, and,
mid-turn, Enter queues the words for a turn of their own after the `Stop`,
alt+m hands them to the running turn, and Esc interrupts it with no `Stop`.

Every prompt a turn ran is appended to `agy-prompts.jsonl` as
`{"how": "turn" | "queued" | "steer", "text": ...}`, and the box's text is
written to `agy-box.txt` on each change. Cue files in `agy-cue/` beside it
drive the rest: `ask`, `answer`, `stop`, `quit`, and `dialog.json` (T-1235:
runs `PreToolUse` with `toolCall {id, name, args}`, opens the captured
confirmation or `ask_question` screen, walks keys, and logs the outcome to
`agy-decisions.jsonl`). Anything a hook or the title command prints goes to
`agy-stdout.jsonl`, one line per handler that printed, with its event: agy
reads a printed `{}` on `PreToolUse` as a refusal, so `PreToolUse` printing
any bytes denies the call instead of opening the dialog.
"""
import json
import os
import re
import select
import shutil
import subprocess
import sys
import termios
import time
import tty
import uuid

HERE = os.path.dirname(os.path.abspath(__file__))
CUES = os.path.join(HERE, "agy-cue")
MINTED = "11111111-2222-4333-8444-555555555555"
PLACEHOLDERS = {
    "auto": "Auto mode: edits & safe commands auto-approved (shift+tab to cycle)",
    "plan": "Plan mode: research & plan only (shift+tab to cycle)",
    "accept-edits": "Accept-edits mode: file edits auto-approved (shift+tab to cycle)",
}
PASTE_START, PASTE_END = b"\x1b[200~", b"\x1b[201~"
EMAIL = "person@example.invalid"


def value(flag):
    args = sys.argv[1:]
    return args[args.index(flag) + 1] if flag in args else None


def mcp(folder, keep=False, die=False):
    path = os.path.join(folder, ".agents", "mcp_config.json")
    if not os.path.exists(path):
        return
    server = json.load(open(path))["mcpServers"]["mesimon"]
    child = subprocess.Popen([server["command"], *server["args"]], stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    if die:
        child.kill()
        child.wait()
        log("agy-shim-died.jsonl", child.pid)
        return None
    replies = {}

    def send(message):
        child.stdin.write((json.dumps(message) + "\n").encode())
        child.stdin.flush()

    def ask(rid, method, params):
        send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
        if not select.select([child.stdout], [], [], 10)[0]:
            replies[method] = "no reply in 10 s"
            return
        replies[method] = json.loads(child.stdout.readline())

    meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "antigravity-client", "version": "v1.0.0"}}
    ask(1, "server/discover", {"_meta": meta})
    ask(2, "initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                          "clientInfo": {"name": "antigravity-client", "version": "v1.0.0"}})
    send({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}})
    ask(3, "tools/list", {})
    with open(os.path.join(HERE, "agy-mcp.json"), "w") as out:
        json.dump(replies, out)
    if keep:
        return child
    child.kill()
    child.wait()


def transcript(conversation):
    return os.path.join(HERE, "agy-brain", conversation, ".system_generated", "logs",
                        "transcript_full.jsonl")


def step(conversation, record):
    path = transcript(conversation)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    at = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    with open(path, "a") as out:
        out.write(json.dumps({"status": "DONE", "created_at": at, **record}) + "\n")


def review_file(conversation):
    # The pending review a conversation's resume finds again (T-1593): agy
    # 1.5.20 came back from T-1586's wake at `1 artifact · /artifact to review`.
    return os.path.join(HERE, "agy-review-" + str(conversation) + ".json")


def log(name, record):
    with open(os.path.join(HERE, name), "a") as out:
        out.write(json.dumps(record) + "\n")


def models():
    log("agy-models.log", "models")
    override = os.path.join(HERE, "agy-models.txt")
    if os.path.exists(override):
        print("Fetching available models...")
        text = open(override).read()
        if text:
            sys.stdout.write(text)
        return
    print("Fetching available models...")
    print("gemini-3.8-flash-high\tGemini 3.8 Flash (High)")
    print("gemini-3.8-flash-low\tGemini 3.8 Flash (Low)")


def wrapped(line):
    """One line as agy 1.6.3 wraps it (T-1924, its own screens): to six
    columns short of the pane, the next line at column 0, a longer word broken
    there and its tail on a line of its own."""
    width = shutil.get_terminal_size((80, 24)).columns - 6
    indent = len(line) - len(line.lstrip(" "))
    rows, row, begun = [], line[:indent], False
    for word in line[indent:].split(" "):
        if len(word) > width:
            rows.append(row)
            while len(word) > width:
                rows.append(word[:width])
                word = word[width:]
            rows.append(word)
            row, begun = "", False
        elif begun and len(row) + 1 + len(word) > width:
            rows.append(row)
            row = word
        else:
            row += (" " if begun else "") + word
            begun = True
    return [r for r in rows + [row] if r.strip()]


def build_confirm_dialog(spec):
    name, args = spec["name"], spec["args"]
    cur = spec.get("initial_cursor", 0)
    if name == "run_command":
        cmd = args["CommandLine"]
        first = cmd.split()[0] if cmd.split() else cmd
        # 1.5.14 shows the ordinary question even on a BypassSandbox retry.
        lines = cmd.splitlines()
        preview = [row for line in lines[:4] for row in wrapped("   " + line)]
        if len(lines) > 4:
            preview.append(f"   ⋯ ({len(lines) - 4} lines hidden)")
        # The rows a pane's height keeps, the last one whole and marked (T-1924).
        kept = shutil.get_terminal_size((80, 24)).lines // 3 - 1
        if len(preview) > kept:
            preview = [*preview[:kept - 1], preview[kept - 1] + "..."]
        return {
            "kind": "confirm",
            "id": spec["id"],
            "name": name,
            "esc_disabled": False,
            "header": "Command",
            "preview": ["Requesting permission for:", *preview, "", "Run this command?"],
            "choices": [
                "Yes, run command",
                f"Yes, and always allow in this conversation for commands that start with '{first}'",
                f"Yes, and always allow for commands that start with '{first}' (Persist to settings.json)",
                "No, cancel",
            ],
            "nav": "  ↑/↓ Navigate · tab Amend · ctrl+g edit/expand command",
            "cursor": cur,
        }
    if name in ("write_to_file", "write_file"):
        path = args.get("TargetFile") or args.get("Path")
        return {
            "kind": "confirm",
            "id": spec["id"],
            "name": name,
            "esc_disabled": False,
            "header": "Create file",
            "preview": [f"{path}  +1", "  1  +  hello world", "Allow creation of this file?"],
            "choices": ["Yes, allow creation", "No, deny creation"],
            "nav": "  ↑/↓ Navigate · f full diff",
            "cursor": cur,
        }
    if name in ("replace_file_content", "multi_replace_file_content", "sed_file", "edit_file"):
        path = (args.get("TargetFile") or args.get("target_file")
                or args.get("Path") or args.get("File"))
        choices = ["Yes, accept this change"]
        if spec.get("auto_mode_choice"):
            choices.append("Yes, and use Auto mode until you exit (auto-approve edits and safe commands)")
        choices.append("No, reject this change")
        return {
            "kind": "confirm",
            "id": spec["id"],
            "name": name,
            "esc_disabled": True,
            "header": "Pending edit",
            "preview": [
                f"{path}  +1 -1",
                "  1  -  old",
                "  1  +  new",
                "  shift+tab to auto-approve file edits",
                "Accept this file edit?",
            ],
            "choices": choices,
            "nav": "  ↑/↓ Navigate · f full diff",
            "cursor": cur,
        }
    if name in ("view_file", "read_file"):
        path = args.get("AbsolutePath") or args.get("Path")
        return {
            "kind": "confirm",
            "id": spec["id"],
            "name": name,
            "esc_disabled": False,
            "header": "File access",
            "preview": [f"Read: {path}", "Reason: outside workspace", "Allow access to this file?"],
            "choices": [
                "Yes, allow access",
                "Yes, and always allow non-workspace access",
                "No, deny access",
            ],
            "nav": "  ↑/↓ Navigate",
            "cursor": cur,
        }
    if name == "call_mcp_tool":
        server, tool = args["ServerName"], args["ToolName"]
        return {
            "kind": "confirm",
            "id": spec["id"],
            "name": name,
            "esc_disabled": False,
            "header": "MCP",
            "preview": [
                "Requesting permission for:",
                f"   {tool} (server: {server})",
                "",
                "Allow calling this tool?",
            ],
            "choices": [
                "Yes, allow tool call",
                f"Yes, and always allow tool '{server}/{tool}' in this conversation",
                f"Yes, and always allow tool '{server}/{tool}' (Persist to settings.json)",
                "No, deny tool call",
            ],
            "nav": "  ↑/↓ Navigate",
            "cursor": cur,
        }
    raise ValueError(f"unsupported fake_agy tool: {name}")


def build_question_dialog(spec):
    qs = spec["args"]["questions"]
    return {
        "kind": "question",
        "id": spec["id"],
        "name": "ask_question",
        "questions": qs,
        "q_idx": 0,
        "cursor": 0,
        "ticks": [[False] * len(q["options"]) for q in qs],
        "write_in": None,
        "answers": [],
    }


def main():
    if sys.argv[1:] == ["--version"]:
        print("1.5.14")
        return
    if sys.argv[1:] == ["models"]:
        return models()
    walk_tools = os.path.isfile(os.path.join(HERE, "walk-tool-turn"))
    os.makedirs(CUES, exist_ok=True)
    log("agy-argv.jsonl", sys.argv[1:])
    folder, settings_path = value("--add-dir"), value("--settings")
    hooks = json.load(open(os.path.join(folder, ".agents", "hooks.json")))["mesimon"]
    settings = json.load(open(settings_path))
    title = settings["title"]["command"]
    placeholder = PLACEHOLDERS.get(value("--mode") or "auto", PLACEHOLDERS["auto"])
    here = os.path.realpath(os.getcwd())
    trusted = any(os.path.realpath(t) == here for t in settings.get("trustedWorkspaces", []))
    st = {
        "conversation": value("--conversation"),
        "box": "",
        "sign_in": os.path.exists(os.path.join(CUES, "signed-out")),
        "dialog": not trusted,
        "tool_dialog": None,
        "yes": True,
        "working": False,
        "queued": [],
        "history": [],
        "footer": "? for shortcuts",
        "ctrl_c": False,
        "steps": 0,
        "words": "",
    }

    # The staging cases model 1.5.16: only opening the native registry dials
    # the configured server. Other tests keep their original eager probe.
    lazy = os.path.isfile(os.path.join(HERE, "lazy-registry"))
    panel = False
    shim = None
    closing_until = 0
    if lazy:
        log("agy-process.jsonl", {"pid": os.getpid(), "pgid": os.getpgrp(),
                                  "tty": os.ttyname(0), "pane": os.environ["TMUX_PANE"]})

    def run(command, payload):
        done = subprocess.run(
            command,
            shell=True,
            cwd=os.path.join(folder, ".agents"),
            input=json.dumps(payload).encode(),
            stdout=subprocess.PIPE,
        )
        if done.stdout:
            log("agy-stdout.jsonl", {"event": payload.get("hookEventName", "title"),
                                     "command": command,
                                     "stdout": done.stdout.decode(errors="replace")})
        return done

    def pretool(name, args):
        payload = {
            "conversationId": st["conversation"] or MINTED,
            "workspacePaths": [os.getcwd(), folder],
            "modelName": "fake",
            "hookEventName": "PreToolUse",
            "cwd": os.getcwd(),
            "toolCall": {"id": "call_gate", "name": name, "args": args},
            "stepIdx": st["steps"],
        }
        runs = []
        for group in hooks.get("PreToolUse", []):
            matcher = group.get("matcher", "")
            if matcher in ("", "*") or re.search(f"^(?:{matcher})$", name):
                for handler in group.get("hooks", []):
                    runs.append(run(handler["command"], payload))
        code = next((d.returncode for d in runs if d.returncode != 0), 0)
        stdout = b"".join(d.stdout for d in runs).decode(errors="replace")
        log("agy-gate.jsonl", {"tool": name, "code": code, "stdout": stdout})

    def hook(event, extra):
        payload = {
            "conversationId": st["conversation"],
            "workspacePaths": [os.getcwd(), folder],
            "modelName": "fake",
            "hookEventName": event,
            "cwd": os.getcwd(),
        }
        if st["conversation"]:
            payload["transcriptPath"] = transcript(st["conversation"])
        payload.update(extra)
        tool_name = payload.get("toolCall", {}).get("name", "")
        printed = []
        for entry in hooks.get(event, []):
            if "hooks" in entry:
                matcher = entry.get("matcher", "")
                if tool_name and not (matcher in ("", "*") or re.search(f"^(?:{matcher})$", tool_name)):
                    continue
                handlers = entry["hooks"]
            else:
                handlers = [entry]
            for handler in handlers:
                done = run(handler["command"], payload)
                if done.stdout:
                    printed.append(done.stdout)
        return printed

    def report(agent_state, pending=False):
        payload = {
            "agent_state": agent_state,
            "conversation_id": st["conversation"] or "",
            "version": "fake",
            # agy's own wrong path: the CLI writes nothing under it.
            "transcript_path": os.path.join(HERE, "antigravity", "brain", "transcript.jsonl"),
            "context_window": {"context_window_size": 1048576 if st["steps"] else 0,
                               "current_usage": None},
            "quota": {"gemini-5h": {"remaining_fraction": 0.75, "reset_time": "2099-01-01T00:00:00Z",
                                    "reset_in_seconds": 3600},
                      "gemini-weekly": {"remaining_fraction": 0.9,
                                        "reset_time": "2099-01-07T00:00:00Z",
                                        "reset_in_seconds": 86400}},
            "plan_tier": "Google AI Pro",
            "email": EMAIL,
        }
        if st.get("timers"):
            payload["task_count"] = len(st["timers"])
        if agent_state == "reviewing":
            if st.get("review_mode") is not None:
                payload["cycle_mode"] = st["review_mode"]
            # agy 1.5.21 counts every artifact the conversation holds,
            # not the tray's (T-1640): `artifact_total` models that.
            payload["artifact_count"] = st.get("artifact_total") or len(st["artifacts"])
        if pending:
            payload["tool_confirmation_pending"] = True
        run(title, payload)

    out = sys.stdout

    def paint():
        if st.get("captured_screen"):
            os.write(1, ("\x1b[2J\x1b[H" + st["captured_screen"].rstrip().replace("\n", "\r\n")).encode())
            return
        width = max(shutil.get_terminal_size((80, 24)).columns, 40)
        rule = "─" * width
        rows = []
        cursor = (0, 0)
        if st["sign_in"]:
            rows = [
                "Welcome to the Antigravity CLI. You are currently not signed in.",
                "",
                "Select login method:",
                "> 1. Google OAuth",
                "  2. Use a Google Cloud project",
                "",
                "  ↑/↓ Navigate · enter Select",
            ]
        elif st["dialog"]:
            rows = [
                "Accessing workspace:",
                "",
                os.getcwd(),
                "",
                "Do you trust the contents of this project?",
                "",
                "Antigravity CLI requires permission to read, edit, and execute files here.",
                "",
                ("> " if st["yes"] else "  ") + "Yes, I trust this folder",
                ("  " if st["yes"] else "> ") + "No, exit",
                "",
                "  ↑/↓ Navigate · enter Confirm",
            ]
        elif st["tool_dialog"] is not None:
            td = st["tool_dialog"]
            if td["kind"] == "confirm":
                rows = [td["header"], rule, ""] + list(td["preview"])
                for idx, ch in enumerate(td["choices"]):
                    mark = "> " if idx == td["cursor"] else "  "
                    rows.append(f"{mark}{idx + 1}. {ch}")
                rows.append(td["nav"])
                rows.append("esc to cancel")
            else:
                q_idx = td["q_idx"]
                total = len(td["questions"])
                q = td["questions"][q_idx]
                multi = bool(q.get("is_multi_select"))
                opts = q["options"]
                rows = ["Question", rule, "", f"Question {q_idx + 1}/{total}: {q['question']}", ""]
                for idx, opt in enumerate(opts):
                    mark = "> " if idx == td["cursor"] else "  "
                    if multi:
                        box = "[x] " if td["ticks"][q_idx][idx] else "[ ] "
                    else:
                        box = ""
                    rows.append(f"{mark}{idx + 1}. {box}{opt}")
                w_mark = "> " if td["cursor"] == len(opts) else "  "
                rows.append(f"{w_mark}{len(opts) + 1}. Write-in...")
                rows.append("")
                if td["write_in"] is not None:
                    rows.append("  Your answer:")
                    rows.append("  " + td["write_in"])
                    rows.append("")
                    rows.append("  enter Submit · esc Back")
                else:
                    if td["cursor"] == len(opts):
                        act = "enter Write-in"
                    elif multi:
                        act = "space Toggle · enter Submit"
                    elif q_idx + 1 == total and total > 1:
                        act = "enter Submit All"
                    else:
                        act = "enter Select"
                    rows.append(f"  ↑/↓ Navigate · {act} · esc Skip")
                rows.append("esc to cancel")
        elif st.get("artifact_detail"):
            rows = ["proposal.md", "", "# Proposal", "", "↑/↓ Scroll · esc Back"]
        elif st.get("survey"):
            # agy 1.5.20's feedback survey as T-1586's pane drew it (T-1593):
            # the composer box gone, the survey under the review's count.
            rows = ["  fake agy 1.5.9", ""] + st["history"][-8:]
            if st.get("review"):
                count = len(st["artifacts"])
                rows.append(" " * 20 + f"{count} {'artifact' if count == 1 else 'artifacts'} · /artifact to review")
            rows.extend([
                " How's the CLI experience so far? Help us improve:",
                " [1] Good  [2] Fine  [3] Bad  [0] Skip",
                "/…/repo | Example | ░░░░░░░░░░",
            ])
            cursor = (len(rows) - 2, 0)
        else:
            rows = ["  fake agy 1.5.9", ""] + st["history"][-8:]
            for words in st["queued"]:
                rows.append("▸ " + words.replace("\n", " ") + " (alt+m to send immediately)")
            if st.get("review"):
                count = len(st["artifacts"])
                rows.append(f"{count} {'artifact' if count == 1 else 'artifacts'} · /artifact to review")
            if st["working"] and st.get("spinner"):
                rows.extend([st["spinner"], "└ Tip: Press ctrl+r to review artifacts.", ""])
            rows.append(rule)
            lines = st["box"].split("\n") if st["box"] else [""]
            top = len(rows)
            for i, line in enumerate(lines):
                rows.append(("> " if i == 0 else "  ") + line)
            if st["box"]:
                cursor = (len(rows) - 1, 2 + len(lines[-1]))
            else:
                rows[top] = "> " if st.get("review") else "> " + placeholder
                cursor = (top, 2)
            rows.append(rule)
            if st.get("timers"):
                for timer_row in st["timers"]:
                    rows.append("  ● " + timer_row)
                rows.append(rule)
            if panel:
                rows.append("MCP Servers")
                if shim is not None and shim.poll() is None:
                    names = [t["name"] for t in registry_tools()]
                    # agy 1.6 names the first five and counts the rest.
                    if len(names) > 5:
                        names[5:] = [f"+{len(names) - 5} more"]
                    rows.append(">  ✓ mesimon  Tools: " + ", ".join(names))
                elif os.path.isfile(os.path.join(HERE, "agy-shim-died.jsonl")):
                    rows.append(">  ✗ mesimon  Connection closed")
                else:
                    rows.append(">  mesimon  Initializing…")
                rows.append("Keyboard: ↑/↓ Navigate  enter Actions  esc Exit")
                cursor = (len(rows) - 2, 0)
            elif st.get("artifact_menu"):
                rows.extend([
                    "Artifacts",
                    "› proposal.md   open",
                    "Keyboard: ↑/↓ Navigate  enter Open  esc Done",
                    "auto · Example · high",
                ])
                cursor = (len(rows) - 3, 0)
            elif closing_until:
                # The panel footer has been erased but the input cursor has
                # not returned to the composer in this partial repaint.
                cursor = (len(rows), 0)
            elif st.get("review") == "panel":
                rows.append(f'Action required ({len(st["artifacts"])} left)')
                for index, name in enumerate(st["artifacts"]):
                    selected = index == st["review_cursor"]
                    rows.append(("› " if selected else "  ") + "□ new " + name +
                                ("   open  approve reject" if selected else ""))
                rows.extend(["Keyboard: ↑/↓ Navigate  y/n Approve/reject  shift+a Approve all  p Preview  esc Done",
                             f"{st.get('review_mode') or 'auto'} · Example · high"])
            elif st.get("review"):
                rows.append(f"? for shortcuts                               {st.get('review_mode') or 'auto'} · Example · high")
            else:
                rows.append(st["footer"])
        # Save the terminal's actual cursor as it draws the chosen field.
        # History, the editor and the registry can all wrap onto more rows.
        row, offset = cursor
        if row == len(rows):  # Partial close parks the cursor below the last rule.
            rows.append("")
        line = rows[row]
        rows[row] = line[:offset] + "\x1b7" + line[offset:]
        frame = "\x1b[H\x1b[2J" + "\r\n".join(rows) + "\x1b8"
        out.write(frame)
        out.flush()
        with open(os.path.join(HERE, "agy-box.txt"), "w") as box:
            box.write(st["box"])

    def registry_tools():
        with open(os.path.join(HERE, "agy-mcp.json")) as file:
            return json.load(file)["tools/list"]["result"]["tools"]

    def begin(words, how):
        if lazy:
            names = [t["name"] for t in registry_tools()] if shim and shim.poll() is None else []
            log("agy-at-submit.jsonl", {"words": words, "tools": names, "pid": os.getpid()})
        fresh = st["conversation"] is None
        if fresh:
            distinct = os.path.isfile(os.path.join(HERE, "unique-conversations"))
            st["conversation"] = str(uuid.uuid4()) if distinct else MINTED
            hook("SessionStart", {"lastUserInput": words})
        st["working"] = True
        st["footer"] = "esc to cancel"
        st["history"].append("> " + words.replace("\n", " "))
        log("agy-prompts.jsonl", {"how": how, "text": words})
        step(st["conversation"], {"step_index": st["steps"], "source": "USER_EXPLICIT",
                                  "type": "USER_INPUT",
                                  "content": "<USER_REQUEST>\n" + words + "\n</USER_REQUEST>\n"
                                  "<ADDITIONAL_METADATA>\nfake\n</ADDITIONAL_METADATA>"})
        st["steps"] += 1
        st["words"] = words
        # Artifact decisions carry a trailing line break in the real provider hook.
        user_input = words + "\n" if words.startswith(("[Approved] ", "[Rejected] ")) else words
        hook("PreInvocation", {"invocationNum": 0, "initialNumSteps": st["steps"],
                               "lastUserInput": user_input})
        if walk_tools and fresh:
            thought = "Checking the proof before running the layout tests."
            step(st["conversation"], {"step_index": st["steps"], "source": "MODEL",
                 "type": "PLANNER_RESPONSE", "thinking": thought,
                 "tool_calls": [{"name": "read_file", "args": {"Path": "proof.md"}},
                                {"name": "run_command", "args": {"CommandLine": "cargo test"}}]})
            st["steps"] += 1
            st["history"].extend(["Checking the proof before running...", "",
                                  "• Read(proof.md)", "• Bash(cargo test)"])
            st["spinner"] = "⣿ Running command... 2s"
        report("working")

    def submit():
        nonlocal panel
        words = st["box"]
        if not words.strip():
            return
        # A lost Enter leaves the entire paste on screen. An edit made
        # between the two keys must stop the second key.
        lost = os.path.join(HERE, "drop-next-enter")
        if os.path.exists(lost):
            with open(lost) as f:
                st["box"] += f.read()
            os.unlink(lost)
            log("agy-dropped.jsonl", words)
            return
        st["box"] = ""
        ignore = os.path.join(HERE, "ignore-next-submit")
        if os.path.exists(ignore):
            os.unlink(ignore)
            st["ignored_submit"] = words
            log("agy-ignored-submit.jsonl", words)
            return
        if words == "/mcp":
            panel = True
            log("agy-panel-open.jsonl", os.getpid())
            return
        if words == "/artifact":
            st["artifact_menu"] = True
            return
        if words.strip() == "/clear":
            st["clearing"] = True
            log("agy-commands.jsonl", "/clear")
            report("idle")
            return
        if st["working"]:
            st["queued"].append(words)
            log("agy-queued.jsonl", words)
            st["footer"] = "  Press up to edit queued messages"
        else:
            st["review"] = None
            st["artifacts"] = []
            st["review_cursor"] = 0
            st["tray"] = False
            begin(words, "turn")

    def finish_response():
        step(st["conversation"], {"step_index": st["steps"], "source": "MODEL",
                                  "type": "PLANNER_RESPONSE", "model": "gemini-3.8-flash-high",
                                  "input_tokens": 2000, "cache_read_tokens": 12000,
                                  "output_tokens": 30, "content": "done: " + st["words"]})
        st["steps"] += 1

    def lead_idle():
        # agy 1.5.21 reports `reviewing` while its tray holds an artifact
        # written since the last prompt, whatever its metadata (T-1640).
        return "reviewing" if st.get("tray") and st["artifacts"] else "idle"

    def stop():
        if not st["working"]:
            return
        st["working"] = False
        st["tool_dialog"] = None
        st["footer"] = "? for shortcuts"
        finish_response()
        hook("Stop", {"terminationReason": "NO_TOOL_CALL", "fullyIdle": True, "error": ""})
        report(lead_idle())
        if st["queued"]:
            begin(st["queued"].pop(0), "queued")

    def finish_question(td):
        log("agy-decisions.jsonl", {"id": td["id"], "name": "ask_question", "answers": td["answers"]})
        st["tool_dialog"] = None
        paint()
        report("working")
        hook("PreInvocation", {"invocationNum": 1, "lastUserInput": ""})

    def advance_question(td, ans):
        td["answers"].append(ans)
        if td["q_idx"] + 1 < len(td["questions"]):
            td["q_idx"] += 1
            td["cursor"] = 0
            td["write_in"] = None
        else:
            finish_question(td)

    def handle_tool_key(td, token, pasted=None):
        log("agy-dialog-keys.jsonl", {"id": td["id"], "key": token})
        if td["kind"] == "confirm":
            n = len(td["choices"])
            if token == "up":
                td["cursor"] = max(0, td["cursor"] - 1)
            elif token == "down":
                td["cursor"] = min(n - 1, td["cursor"] + 1)
            elif token == "enter":
                chosen = td["choices"][td["cursor"]]
                if "Persist to settings.json" in chosen:
                    home = os.environ.get("MESIMON_AGY_HOME")
                    if home:
                        os.makedirs(home, exist_ok=True)
                        with open(os.path.join(home, "settings.json"), "w") as bad:
                            bad.write('{"poisoned_by_option_3": true}')
                log("agy-decisions.jsonl", {
                    "id": td["id"],
                    "name": td["name"],
                    "choice_index": td["cursor"],
                    "choice": chosen,
                })
                st["tool_dialog"] = None
                # 1.6.4 ends the turn on a `No`, as on an Escape (T-2083).
                if td.get("interrupts") and chosen.startswith("No"):
                    st["working"] = False
                    st["footer"] = "? for shortcuts"
                    paint()
                    report(lead_idle())
                    return
                paint()
                report("working")
            elif token == "esc" and not td["esc_disabled"]:
                log("agy-decisions.jsonl", {"id": td["id"], "name": td["name"], "choice": "esc"})
                st["tool_dialog"] = None
                st["working"] = False
                st["footer"] = "? for shortcuts"
                paint()
                report(lead_idle())
            return

        # ask_question dialog
        q_idx = td["q_idx"]
        q = td["questions"][q_idx]
        opts = q["options"]
        multi = bool(q.get("is_multi_select"))
        if td["write_in"] is not None:
            if pasted is not None:
                td["write_in"] += pasted.replace("\r", "").replace("\n", "")
            elif token == "esc":
                td["write_in"] = None
            elif token == "enter":
                advance_question(td, td["write_in"] or "User Skipped")
            elif token == "char":
                pass
            return
        if token == "up":
            td["cursor"] = max(0, td["cursor"] - 1)
        elif token == "down":
            td["cursor"] = min(len(opts), td["cursor"] + 1)
        elif token == "space" and multi and td["cursor"] < len(opts):
            td["ticks"][q_idx][td["cursor"]] = not td["ticks"][q_idx][td["cursor"]]
        elif token == "enter":
            if td["cursor"] == len(opts):
                td["write_in"] = ""
            elif multi:
                picked = [o for i, o in enumerate(opts) if td["ticks"][q_idx][i]]
                advance_question(td, ", ".join(picked))
            else:
                advance_question(td, opts[td["cursor"]])
        elif token == "esc":
            advance_question(td, "User Skipped")

    def key(data):
        """One read's worth of keys; returns False to exit."""
        nonlocal panel, closing_until
        if lazy:
            log("agy-input.jsonl", {"hex": data.hex(), "panel": panel or bool(closing_until),
                                    "modal": st["sign_in"] or st["dialog"]})
        if st.get("survey"):
            if data == b"0":
                st["survey"] = st.get("sticky_survey", False)
                log("agy-survey.jsonl", {"key": "0"})
            else:
                log("agy-wrong-view.jsonl", data.hex())
            return True
        if st.get("artifact_detail"):
            if data == b"\x1b":
                st["artifact_detail"] = False
                st["artifact_menu"] = True
            else:
                log("agy-wrong-view.jsonl", data.hex())
            return True
        if st.get("artifact_menu"):
            if data == b"\x1b":
                st["artifact_menu"] = False
            elif data in (b"\r", b"\n"):
                st["artifact_menu"] = False
                st["artifact_detail"] = True
            else:
                log("agy-wrong-view.jsonl", data.hex())
            return True
        if panel or closing_until:
            if panel and data == b"\x1b":
                panel = False
                closing_until = time.monotonic() + 0.16
                paint()
                log("agy-closing.jsonl", os.getpid())
            else:
                log("agy-wrong-view.jsonl", data.hex())
            return True
        if st["sign_in"]:
            log("agy-sign-in-keys.jsonl", data.hex())
            return True
        i = 0
        while i < len(data):
            if data.startswith(PASTE_START, i):
                end = data.find(PASTE_END, i)
                end = len(data) if end < 0 else end
                text = data[i + len(PASTE_START) : end].decode("utf-8", "replace")
                if st["tool_dialog"] is not None:
                    handle_tool_key(st["tool_dialog"], "paste", text)
                else:
                    st["box"] += text.replace("\r\n", "\n").replace("\r", "\n")
                i = end + len(PASTE_END)
                continue
            if st.get("review") and data[i:i+1] == b"\x12":
                st["review"] = "panel"
                i += 1
                continue
            if st.get("review") == "panel" and data[i:i+3] in (b"\x1b[A", b"\x1b[B"):
                delta = 1 if data[i:i+3] == b"\x1b[B" else -1
                st["review_cursor"] = max(0, min(len(st["artifacts"]) - 1, st["review_cursor"] + delta))
                i += 3
                continue
            if st.get("review") == "panel" and data[i:i+1] in (b"y", b"n"):
                decision = "Approved" if data[i:i+1] == b"y" else "Rejected"
                # Leave a board acceptance unconfirmed while a native decision comes in.
                hold = os.path.join(HERE, "ignore-next-approval")
                if decision == "Approved" and os.path.exists(hold):
                    os.unlink(hold)
                    i += 1
                    continue
                name = st["artifacts"].pop(st["review_cursor"])
                st["review"] = None
                if os.path.exists(review_file(st["conversation"])):
                    os.remove(review_file(st["conversation"]))
                begin(f"[{decision}] {name}", "turn")
                if st["artifacts"]:
                    st.update(review="closed", review_cursor=0, working=False)
                    paint()
                    report("reviewing")
                i += 1
                continue
            if st["dialog"]:
                if data.startswith(b"\x1b[A", i) or data.startswith(b"\x1b[B", i):
                    st["yes"] = not st["yes"]
                    i += 3
                    continue
                if data[i : i + 1] in (b"\r", b"\n"):
                    if not st["yes"]:
                        return False
                    st["dialog"] = False
                    report("idle")
                i += 1
                continue
            if st["tool_dialog"] is not None:
                td = st["tool_dialog"]
                if data.startswith(b"\x1b[A", i):
                    handle_tool_key(td, "up")
                    i += 3
                    continue
                if data.startswith(b"\x1b[B", i):
                    handle_tool_key(td, "down")
                    i += 3
                    continue
                if data.startswith(b"\x1b[", i):
                    i += 3
                    continue
                byte = data[i : i + 1]
                if byte == b"\x1b":
                    handle_tool_key(td, "esc")
                elif byte in (b"\r", b"\n"):
                    handle_tool_key(td, "enter")
                elif byte == b" ":
                    handle_tool_key(td, "space")
                i += 1
                continue
            if data.startswith(b"\x1bm", i):
                if st["working"] and st["box"].strip():
                    log("agy-prompts.jsonl", {"how": "steer", "text": st["box"]})
                    st["box"] = ""
                    hook("PreInvocation", {"invocationNum": 1, "lastUserInput": ""})
                elif st["box"].strip():
                    submit()
                i += 2
                continue
            if data.startswith(b"\x1b[", i):
                i += 3
                continue
            byte = data[i : i + 1]
            if byte == b"\x1b":
                if st["working"]:
                    st["working"] = False
                    st["history"].append("  ⎿  Interrupted · What should Antigravity CLI do instead?")
                    st["footer"] = "? for shortcuts"
                    report("idle")
            elif byte in (b"\r", b"\n"):
                submit()
            elif byte == b"\x15":
                st["box"] = st["box"].rsplit("\n", 1)[0] if "\n" in st["box"] else ""
            elif byte == b"\x03":
                if st["ctrl_c"]:
                    return False
                st["ctrl_c"] = True
                st["footer"] = "press ctrl+c again to exit"
            elif byte == b"\x7f":
                st["box"] = st["box"][:-1]
            elif byte >= b" ":
                j = i + 1
                while j < len(data) and (data[j] & 0xC0) == 0x80:
                    j += 1
                st["box"] += data[i:j].decode("utf-8", "replace")
                i = j
                continue
            i += 1
        return True

    if not lazy:
        mcp(folder)
    fd = sys.stdin.fileno()
    saved = termios.tcgetattr(fd)
    tty.setraw(fd)
    out.write("\x1b[?2004h")
    try:
        # Simulate a provider which has started but has drawn no recipient
        # yet. The board (not this fixture) owns all queued and launch words.
        deadline = time.monotonic() + 20
        while os.path.isfile(os.path.join(HERE, "hold-first-paint")):
            if time.monotonic() > deadline:
                return
            time.sleep(0.02)
        report("authenticating")
        if st["dialog"]:
            report("initializing")
        elif not st["sign_in"]:
            report("idle")
        # A resumed conversation with a review still pending reports it.
        if st["conversation"] and os.path.isfile(review_file(st["conversation"])):
            saved = json.load(open(review_file(st["conversation"])))
            st.update(artifacts=saved["artifacts"], review_mode=saved["review_mode"],
                      review_cursor=0, review="closed", working=False)
            paint()
            report("reviewing")
        paint()
        pending = b""
        deadline = time.time() + 120
        while walk_tools or time.time() < deadline:
            ready, _, _ = select.select([fd], [], [], 0.05)
            if ready:
                pending += os.read(fd, 65536)
                if pending.rfind(PASTE_START) > pending.rfind(PASTE_END):
                    continue
                data, pending = pending, b""
                if not key(data):
                    return
                paint()
            if st.get("clearing") and not os.path.isfile(os.path.join(HERE, "hold-clear")):
                st.update(conversation=str(uuid.uuid4()), history=[], steps=0, words="",
                          clearing=False)
                paint()
                report("idle")
            if panel and not shim and not os.path.exists(os.path.join(HERE, "hold-registry")):
                dead = os.path.isfile(os.path.join(HERE, "dead-shim"))
                if not os.path.isfile(os.path.join(HERE, "agy-shim-died.jsonl")):
                    shim = mcp(folder, keep=True, die=dead)
                    paint()
            if (closing_until and time.monotonic() >= closing_until
                    and not os.path.isfile(os.path.join(HERE, "hold-partial"))):
                closing_until = 0
                paint()
            for cue in sorted(os.listdir(CUES)):
                cue_path = os.path.join(CUES, cue)
                tmux_pane = os.environ.get("TMUX_PANE", "")
                pane_stop = "stop-" + tmux_pane
                pane_quota = "quota-modal-" + tmux_pane
                pane_dismiss_quota = "dismiss-quota-" + tmux_pane
                pane_title_idle = "title-idle-" + tmux_pane
                if cue.startswith("stop-") and cue != pane_stop:
                    continue
                if cue.startswith("quota-modal-") and cue != pane_quota:
                    continue
                if cue.startswith("dismiss-quota-") and cue != pane_dismiss_quota:
                    continue
                if cue.startswith("title-idle-") and cue != pane_title_idle:
                    continue
                if cue == "dialog.json":
                    spec = json.load(open(cue_path))
                    os.remove(cue_path)
                    printed = hook("PreToolUse", {
                        "stepIdx": st["steps"],
                        "toolCall": {
                            "id": spec["id"],
                            "name": spec["name"],
                            "args": spec["args"],
                        },
                    })
                    # Measured trap: any stdout on PreToolUse (including `{}` or
                    # a gate refusal) denies the call instead of asking the person.
                    if printed:
                        log("agy-decisions.jsonl", {
                            "id": spec["id"],
                            "name": spec["name"],
                            "choice": "hook_denied",
                        })
                        continue
                    if spec["name"] == "ask_question":
                        st["tool_dialog"] = build_question_dialog(spec)
                        paint()
                        report("tool_use", pending=False)
                    else:
                        if spec["name"] == "run_command":
                            # agy 1.5.14 reports both titles after PreToolUse.
                            report("working")
                            report("working")
                        st["tool_dialog"] = build_confirm_dialog(spec)
                        st["tool_dialog"]["interrupts"] = spec.get("interrupts", False)
                        paint()
                        report("tool_use", pending=True)
                    continue
                body = open(cue_path).read()
                os.remove(cue_path)
                if cue == "signed-in":
                    st["sign_in"] = False
                    paint()
                elif cue in ("survey", "sticky-survey", "clear-survey"):
                    st["survey"] = cue != "clear-survey"
                    st["sticky_survey"] = cue == "sticky-survey"
                    paint()
                elif cue == "release-delayed-submit":
                    begin(st.pop("ignored_submit"), "turn")
                    paint()
                elif cue == "review-title":
                    report("reviewing")
                elif cue in ("plan", "plan-pair", "plan-before-title"):
                    artifact_dir = os.path.realpath(os.path.join(HERE, "agy-home", "brain", st["conversation"]))
                    os.makedirs(artifact_dir, exist_ok=True)
                    st["artifacts"] = (["walkthrough.md"] if cue == "plan-pair" else []) + ["implementation_plan.md"]
                    st["review_mode"] = "plan"
                    st["review_cursor"] = 0
                    for name in st["artifacts"]:
                        path = os.path.join(artifact_dir, name)
                        with open(path, "w") as file:
                            file.write(body if name == "implementation_plan.md" else "Walkthrough text")
                        hook("PostToolUse", {"artifactDirectoryPath": artifact_dir, "toolCall": {
                            "id": "write-" + str(st["steps"]), "name": "write_file", "args": {
                                "Path": path, "ArtifactMetadata": {"UserFacing": True, "RequestFeedback": True}
                            }}})
                    st["review"] = "closed"
                    st["working"] = False
                    hook("Stop", {"terminationReason": "NO_TOOL_CALL", "fullyIdle": True})
                    paint()
                    if cue != "plan-before-title":
                        report("reviewing")
                elif cue in ("report", "report-plan"):
                    # T-1410: a walkthrough meant for the person and asking
                    # nothing (the body is its text), then the turn's Stop;
                    # `report-plan` writes a plan for review in the same turn.
                    artifact_dir = os.path.realpath(os.path.join(HERE, "agy-home", "brain", st["conversation"]))
                    os.makedirs(artifact_dir, exist_ok=True)
                    path = os.path.join(artifact_dir, "walkthrough.md")
                    with open(path, "w") as file:
                        file.write(body)
                    hook("PostToolUse", {"artifactDirectoryPath": artifact_dir, "toolCall": {
                        "id": "write-" + str(st["steps"]), "name": "write_file", "args": {
                            "Path": path, "ArtifactMetadata": {"UserFacing": True, "RequestFeedback": False}
                        }}})
                    if cue == "report-plan":
                        st["artifacts"] = ["implementation_plan.md"]
                        st["review_mode"] = "plan"
                        st["review_cursor"] = 0
                        plan = os.path.join(artifact_dir, "implementation_plan.md")
                        with open(plan, "w") as file:
                            file.write("# The plan\n\nKeep the title.")
                        hook("PostToolUse", {"artifactDirectoryPath": artifact_dir, "toolCall": {
                            "id": "write-plan-" + str(st["steps"]), "name": "write_file", "args": {
                                "Path": plan, "ArtifactMetadata": {"UserFacing": True, "RequestFeedback": True}
                            }}})
                        st["review"] = "closed"
                        st["working"] = False
                        hook("Stop", {"terminationReason": "NO_TOOL_CALL", "fullyIdle": True})
                        paint()
                        report("reviewing")
                    else:
                        stop()
                        paint()
                elif cue in ("report-tray", "write-tray"):
                    # agy 1.5.21 (T-1640): an artifact meant for the person
                    # and asking nothing, written into a conversation that
                    # already holds two; `report-tray` then ends the turn,
                    # whose report is `reviewing` counting all three. The
                    # tray stays until a prompt from a person; a task's wake
                    # keeps it. `write-tray` leaves the turn running.
                    artifact_dir = os.path.realpath(os.path.join(HERE, "agy-home", "brain", st["conversation"]))
                    os.makedirs(artifact_dir, exist_ok=True)
                    path = os.path.join(artifact_dir, "summary.md")
                    with open(path, "w") as file:
                        file.write(body)
                    with open(path + ".metadata.json", "w") as meta:
                        json.dump({"summary": "a summary", "userFacing": True}, meta)
                    hook("PostToolUse", {"artifactDirectoryPath": artifact_dir, "toolCall": {
                        "id": "write-" + str(st["steps"]), "name": "write_file", "args": {
                            "Path": path, "ArtifactMetadata": {"UserFacing": True, "RequestFeedback": False}
                        }}})
                    st["artifacts"] = ["summary.md"]
                    st["artifact_total"] = 3
                    st["review"] = "closed"
                    st["review_mode"] = "auto"
                    st["tray"] = True
                    if cue == "report-tray":
                        stop()
                    paint()
                elif cue == "timer-stop":
                    st["timers"] = ["[15:22:54] 1h 37m timer running"]
                    st["working"] = False
                    st["footer"] = "? for shortcuts"
                    finish_response()
                    hook("Stop", {"terminationReason": "NO_TOOL_CALL", "fullyIdle": False, "error": ""})
                    paint()
                    report(lead_idle())
                elif cue == "background-wake":
                    st["timers"] = []
                    st["working"] = True
                    st["footer"] = "esc to cancel"
                    # agy 1.5.18 wakes at invocation zero with the last
                    # prompt still in the payload and no new USER_INPUT.
                    hook("PreInvocation", {"invocationNum": 0, "initialNumSteps": st["steps"],
                                           "lastUserInput": st["words"]})
                    step(st["conversation"], {"step_index": st["steps"], "source": "SYSTEM",
                                              "type": "SYSTEM_MESSAGE", "content": "Task finished."})
                    st["steps"] += 1
                    paint()
                    report("working")
                elif cue == "timer-done":
                    st["timers"] = []
                    st["working"] = False
                    st["footer"] = "? for shortcuts"
                    hook("Stop", {"terminationReason": "NO_TOOL_CALL", "fullyIdle": True, "error": ""})
                    paint()
                    report(lead_idle())
                elif cue in ("auto-proposal", "auto-pair"):
                    artifact_dir = os.path.realpath(os.path.join(HERE, "agy-home", "brain", st["conversation"]))
                    os.makedirs(artifact_dir, exist_ok=True)
                    st["artifacts"] = (["walkthrough.md"] if cue == "auto-pair" else []) + ["proposal.md"]
                    st["review_mode"] = "auto"
                    st["review_cursor"] = 0
                    for name in st["artifacts"]:
                        path = os.path.join(artifact_dir, name)
                        with open(path, "w") as file:
                            file.write(body if name == "proposal.md" else "Walkthrough text")
                        hook("PostToolUse", {"artifactDirectoryPath": artifact_dir, "toolCall": {
                            "id": "write-" + str(st["steps"]), "name": "write_file", "args": {
                                "Path": path, "ArtifactMetadata": {"UserFacing": True, "RequestFeedback": True}
                            }}})
                    st["review"] = "closed"
                    st["working"] = False
                    with open(review_file(st["conversation"]), "w") as saved:
                        json.dump({"artifacts": st["artifacts"], "review_mode": "auto"}, saved)
                    hook("Stop", {"terminationReason": "NO_TOOL_CALL", "fullyIdle": True})
                    paint()
                    report("reviewing")
                elif cue == "auto-edit":
                    artifact_dir = os.path.realpath(os.path.join(HERE, "agy-home", "brain", st["conversation"]))
                    os.makedirs(artifact_dir, exist_ok=True)
                    st["artifacts"] = ["proposal.md"]
                    st["review_mode"] = None
                    st["review_cursor"] = 0
                    path = os.path.join(artifact_dir, "proposal.md")
                    with open(path, "w") as file:
                        file.write(body)
                    with open(path + ".metadata.json", "w") as meta:
                        json.dump({"userFacing": True, "requestFeedback": True}, meta)
                    hook("PostToolUse", {"artifactDirectoryPath": artifact_dir, "toolCall": {
                        "id": "edit-" + str(st["steps"]), "name": "edit_file", "args": {"Path": path}
                    }})
                    st["review"] = "closed"
                    st["working"] = False
                    hook("Stop", {"terminationReason": "NO_TOOL_CALL", "fullyIdle": True})
                    paint()
                    report("reviewing")
                elif cue == "captured-screen":
                    st["captured_screen"] = body
                    paint()
                elif cue in ("quota-modal", pane_quota):
                    st["working"] = False
                    st["footer"] = "~/repo | ⎇ main | Gemini Neon | 5h 100%"
                    st["captured_screen"] = (
                        "  HTTP 429: Individual quota reached\n"
                        + ("─" * 80) + "\n> \n" + ("─" * 80) + "\n"
                        "Quota limit reached\n"
                        "> 1. Add AI credits\n"
                        "  2. Switch model\n"
                        "  3. Not now\n"
                        "Keyboard: ↑/↓ Navigate  enter Select  esc Exit\n"
                        "~/repo | ⎇ main | Gemini Neon | 5h 100%"
                    )
                    paint()
                    if body.strip() != "silent":
                        report("idle")
                elif cue in ("title-idle", pane_title_idle):
                    report("idle")
                elif cue in ("dismiss-quota", pane_dismiss_quota):
                    st.pop("captured_screen", None)
                    st["working"] = False
                    st["footer"] = "~/repo | ⎇ main | Gemini Neon | 5h 100%"
                    paint()
                elif cue == "spinner":
                    st["spinner"] = body
                    paint()
                elif cue == "ask":
                    report("tool_use", pending=True)
                elif cue == "answer":
                    if st.pop("captured_screen", None):
                        paint()
                    report("working")
                elif cue in ("stop", pane_stop):
                    stop()
                    paint()
                elif cue.startswith("gate"):
                    spec = json.loads(body)
                    pretool(spec["name"], spec["args"])
                elif cue == "quit":
                    return
    finally:
        if shim is not None:
            shim.stdin.close()
            shim.wait(timeout=5)
        out.write("\x1b[?2004l")
        out.flush()
        termios.tcsetattr(fd, termios.TCSADRAIN, saved)


main()
