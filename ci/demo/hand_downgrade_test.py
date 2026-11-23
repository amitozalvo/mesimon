#!/usr/bin/env python3
"""Read and write one disposable board with two real daemons.

Run with python3 -B ci/test-run.py -- python3 -B ci/demo/hand_downgrade_test.py
--old-bin <v7 binary from 96a4e5f4> --new-bin <phase 1 binary>.
"""

import argparse
import os
import re
from pathlib import Path
import subprocess
import time

from testboard import TestBoard


def shutdown(board):
    with board.wire() as wire:
        pid = wire.hello["daemon_pid"]
        try:
            wire.shutdown()
        except ConnectionError:
            pass  # Exit can close the stream before the acknowledgement.
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        try:
            if os.waitpid(pid, os.WNOHANG)[0] == pid:
                break
        except ChildProcessError:
            if not os.path.exists(board.paths.orch_sock):
                break
        time.sleep(0.1)
    else:
        raise AssertionError("disposable daemon failed to exit")
    board.pid = None


def restart(board, binary):
    with open(board.paths.daemon_log, "ab") as log:
        child = subprocess.Popen(
            [binary, "daemon", "--repo", board.repo], cwd=board.repo, env=board.env,
            stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True,
        )
    board.pid = child.pid
    with board.wire(connect_for=30) as wire:
        assert wire.hello["daemon_pid"] == child.pid
    return child


def round_trip(old_binary, new_binary):
    questions = ["First choice?", "Second choice?", "Third choice?"]
    steps = [{"call": "raise_hand", "args": {"reason": q}} for q in questions]
    scenario = {
        "title": "Version round trip",
        "start_here": ["Read the three questions."],
        "ticket": [
            {"name": "A", "title": "Keep the questions", "steps": steps + [{"turn": "end", "mark": "ready"}]},
            {"name": "Control", "title": "Writable in both versions", "agent": False},
        ],
        "check": [{"until": "A:ready"}, {"expect": "Three questions", "ticket": "A", "reasons": questions}],
    }
    board = TestBoard(scenario, new_binary)
    children = []
    try:
        started_ms = time.time_ns() // 1_000_000
        board.lay()
        assert board.check() == (1, 0)
        finished_ms = time.time_ns() // 1_000_000
        shutdown(board)
        file = Path(board.repo) / ".mesimon/board/tickets" / board.keys["A"] / "ticket.toml"
        before = file.read_bytes()
        ticket = board.ticket_file("A")
        rows = ticket["open_hands"]
        assert ticket["schema_version"] == 8
        assert [h["reason"] for h in rows] == questions
        assert len({h["id"] for h in rows}) == 3
        for hand in rows:
            assert re.fullmatch(r"[0-7][0-9A-HJKMNP-TV-Z]{25}", hand["id"])
            assert hand["by"] == "agent:" + board.sessions["A"]
            assert started_ms <= hand["at_ms"] <= finished_ms

        children.append(restart(board, old_binary))
        with board.wire() as wire:
            snapshot = wire.snapshot()
            assert board.ids["A"] not in {t["id"] for t in snapshot["board"]["tickets"]}
            assert any(n["kind"] == "future_version" and n["path"] == str(file)
                       for n in snapshot["notices"])
            wire.request({"cmd": "rename_ticket", "id": board.ids["Control"], "title": "Old writer was here"})
            assert board.ticket_file("Control")["title"] == "Old writer was here"
        shutdown(board)
        assert file.read_bytes() == before, "the old writer changed the protected ticket"

        children.append(restart(board, new_binary))
        with board.wire() as wire:
            cards = {t["id"]: t for t in wire.board()["tickets"]}
            assert cards[board.ids["A"]]["open_hands"] == rows
            assert cards[board.ids["Control"]]["title"] == "Old writer was here"
        shutdown(board)
    finally:
        board.clean()
        for child in children:
            child.poll()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--old-bin", type=Path, required=True)
    parser.add_argument("--new-bin", type=Path, required=True)
    args = parser.parse_args()
    round_trip(args.old_bin.resolve(strict=True), args.new_bin.resolve(strict=True))
    print("Passed: old writer skipped the three-hand ticket, wrote its control, and preserved every row.")
