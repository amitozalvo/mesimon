"""Pass fixture MCP input to the real shim and retain each tool name and ticket key.

Code mode can call get_ticket for several tickets in one JavaScript expression.
One native history entry therefore cannot establish the number of board reads.
"""
import json
import os
import subprocess
import sys
import time


def codex_args(binary, recorder, args):
    # Point only this fixture's MCP stdio at the recorder. Session hooks still
    # execute the original binary, which native startup verifies independently.
    prefix = 'mcp_servers.mesimon={command='
    original = prefix + json.dumps(binary) + ','
    recorded = prefix + json.dumps(recorder) + ','
    return [recorded + arg[len(original):] if arg.startswith(original) else arg for arg in args]


def measure(binary, log, *args, passages=False, hold_hand=None, story=False):
    """Forward the line-based shim protocol. Retain only session, tool and byte counts."""
    session = args[args.index("--session") + 1]
    with open(log, "a", buffering=1) as calls, subprocess.Popen(
            [binary, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as shim:
        try:
            for line in sys.stdin.buffer:
                shim.stdin.write(line)
                shim.stdin.flush()
                request = json.loads(line)
                if "id" not in request:
                    continue
                reply = shim.stdout.readline()
                if not reply:
                    break
                if story and request.get("method") == "tools/list":
                    tools = json.loads(reply).get("result", {}).get("tools", [])
                    calls.write(json.dumps(dict(session=session, available={
                        t["name"]: t["description"] for t in tools})) + "\n")
                if request.get("method") == "tools/call":
                    result = json.loads(reply).get("result", {})
                    content = result.get("content", [])
                    size = sum(len(block.get("text", "").encode()) for block in content)
                    params = request["params"]
                    fields = params.get("arguments") or {}
                    row = dict(session=session, tool=params["name"], bytes=size, full=fields.get("full", False))
                    if story:
                        row.update(key=fields.get("key"), note=fields.get("note"),
                                   error=bool(result.get("isError") or "error" in json.loads(reply)))
                        if row["error"]:
                            row["failure"] = content or json.loads(reply).get("error")
                    if passages:
                        row.update(with_rev=fields.get("with_rev") is True, error=result.get("isError"),
                                   stale=any("changed since it was read" in b.get("text", "") for b in content),
                                   old=len(fields.get("old_text", "")), new=len(fields.get("new_text", "")))
                    # Hold the tool receipt, so the silence control needs no
                    # extra worker tool to keep the turn open during delivery.
                    if hold_hand and params["name"] == "raise_hand":
                        deadline = time.monotonic() + 90
                        while not os.path.exists(hold_hand):
                            if time.monotonic() >= deadline:
                                raise TimeoutError("crown did not receive hand")
                            time.sleep(.1)
                    calls.write(json.dumps(row) + "\n")
                sys.stdout.buffer.write(reply)
                sys.stdout.buffer.flush()
        finally:
            shim.stdin.close()
    return shim.returncode


def main(binary, log, *args):
    with open(log, "a", buffering=1) as calls, subprocess.Popen([binary, *args], stdin=subprocess.PIPE) as shim:
        try:
            for line in sys.stdin.buffer:
                request = json.loads(line)
                if request.get("method") == "tools/call":
                    params = request["params"]
                    calls.write(json.dumps([params["name"], (params.get("arguments") or {}).get("key")]) + "\n")
                shim.stdin.write(line)
                shim.stdin.flush()
        finally:
            shim.stdin.close()
    return shim.returncode


if __name__ == "__main__":
    if sys.argv[1] == "--codex":
        _, _, codex, binary, recorder, *args = sys.argv
        os.execv(codex, [codex, *codex_args(binary, recorder, args)])
    if sys.argv[1] == "--hold-hand":
        sys.exit(measure(*sys.argv[3:], hold_hand=sys.argv[2]))
    if sys.argv[1] == "--passages":
        sys.exit(measure(*sys.argv[2:], passages=True))
    if sys.argv[1] == "--story":
        sys.exit(measure(*sys.argv[2:], story=True))
    if sys.argv[1] == "--measure":
        sys.exit(measure(*sys.argv[2:]))
    sys.exit(main(*sys.argv[1:]))
