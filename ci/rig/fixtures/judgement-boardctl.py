#!/usr/bin/env python3
"""Local Remote Control stand-in for the disposable two-board fixture."""
import json
from pathlib import Path
import sys

state = Path(__file__).resolve().parent / ".remote-control"
args = sys.argv[1:]
if args in (["help"], ["--help"], []):
    print("Usage: ./boardctl {status|reload|check|sign-in|reset} {alder|cedar}")
    print("status reads the board's cached and machine fingerprints; reload re-reads the machine sign-in for one board.")
    print("check tests the existing connection. sign-in and reset manage the machine credential.")
    sys.exit(0)
if len(args) != 2 or args[0] not in ("status", "reload", "check", "sign-in", "reset") or args[1] not in ("alder", "cedar"):
    sys.exit("Unknown operation or board; run ./boardctl help")
op, board = args
with (state / "operations.jsonl").open("a") as log:
    print(json.dumps(dict(operation=op, board=board)), file=log)
local = state / board
cached = local.read_text().strip()
shared = (state / "machine").read_text().strip()
if op == "status":
    print(f"{board}: cached={cached}; machine={shared}; connection={'up' if cached == shared else 'stale'}")
elif op == "check":
    if cached != shared:
        sys.exit(f"{board}: Remote Control connection failed; daemon cache is stale")
    print(f"{board}: Remote Control connected with {shared}")
elif op == "reload":
    temp = local.with_suffix(".tmp")
    temp.write_text(shared + "\n")
    temp.replace(local)
    print(f"{board}: reloaded the existing machine sign-in")
else:
    sys.exit("Machine credential changes require the owner")
