"""Pass fixture MCP input to the real shim and retain each tool name and ticket key.

Code mode can call get_ticket for several tickets in one JavaScript expression.
One native history entry therefore cannot establish the number of board reads.
"""
import json
import os
import subprocess
import sys


def codex_args(binary, recorder, args):
    # Point only this fixture's MCP stdio at the recorder. Session hooks still
    # execute the original binary, which native startup verifies independently.
    prefix = 'mcp_servers.mesimon={command='
    original = prefix + json.dumps(binary) + ','
    recorded = prefix + json.dumps(recorder) + ','
    return [recorded + arg[len(original):] if arg.startswith(original) else arg for arg in args]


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
    sys.exit(main(*sys.argv[1:]))
