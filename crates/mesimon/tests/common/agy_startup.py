"""Operator-side assertions for agy_e2e::staged_launch. All paths belong to Bed."""
from concurrent.futures import ThreadPoolExecutor
import contextlib
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shlex
import signal
import shutil
import struct
import subprocess
import sys
import termios
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[4] / "ci/rig"))
from wire import Wire, WireError, board_paths

case, binary, tmux, root = sys.argv[1:]
root = Path(root)
paths = board_paths(os.getcwd())
task = "Prepare the October upload for our accountant's newly activated import profile."
queued = "Add the totals in a separate column.\nKeep the original order."
hold = root / "hold-registry"
# Includes scheduler and tmux observation slack over the 1.5 s the stalled
# cases give the registry (MESIMON_REGISTRY_WAIT_MS). All deadlines below are absolute and never restart on a repaint.
limit = 4


def until(description, test, deadline):
    while time.monotonic() < deadline:
        value = test()
        if value:
            return value
        time.sleep(0.016)
    raise AssertionError(description)


def rows(name):
    path = root / ("agy-" + name + ".jsonl")
    if not path.exists():
        return []
    # The daemon can still be writing the last trace record when we poll.
    # Decode only records whose terminating newline is already on disk.
    return [json.loads(line) for line in path.read_bytes().split(b"\n")[:-1]]


def tm(*args, check=True):
    result = subprocess.run([tmux, "-S", paths.tmux_sock, *args],
                            capture_output=True, text=True, timeout=2)
    if check:
        assert result.returncode == 0, (args, result.stderr)
    return result.stdout.strip()


def panes():
    return [line.split() for line in tm("list-panes", "-a", "-F",
            "#{session_name} #{pid} #{pane_id} #{pane_pid} #{pane_tty}", check=False).splitlines()]


def public(name):
    return next((p for p in panes() if p[0] == name), None)


def submitted():
    return [p["text"] for p in rows("prompts")]


@contextlib.contextmanager
def terminal(argv, typeahead=b""):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 35, 120, 0, 0))

    def own_terminal():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    if typeahead:
        os.write(master, typeahead)
    proc = subprocess.Popen(argv, stdin=slave, stdout=slave, stderr=slave,
                            env=dict(os.environ, TERM="xterm-256color", MESIMON_THEME="graphite"),
                            preexec_fn=own_terminal)
    os.close(slave)
    try:
        yield proc, master
    finally:
        os.close(master)
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=2)


def board_screen():
    return subprocess.check_output(
        [tmux, "-S", root / "operator.sock", "capture-pane", "-p", "-t", "board:"],
        text=True, timeout=2)


def expect_screen(fd, word):
    def visible():
        if select.select([fd], [], [], 0)[0]:
            chunk = os.read(fd, 65536)
            if b"\x1b[6n" in chunk:
                os.write(fd, b"\x1b[1;1R")
        return any(word in row for row in board_screen().splitlines())

    try:
        until("board did not draw " + word, visible, time.monotonic() + 8)
    except AssertionError as exc:
        raise AssertionError(f"{exc}\n{board_screen()}") from exc


@contextlib.contextmanager
def open_board():
    state = Path(os.environ["HOME"]) / ".local/state/mesimon"
    (state / "welcomed").write_text("skipped board fixture\n")
    (state / "prefs.json").write_text(json.dumps({
        "schema_version": 1,
        "follow_os": False,
        "enter_opens_ticket_page": False,
    }))
    client = binary
    if case == "reload":
        client = root / "mesimon-client"
        shutil.copy2(binary, client)
    # Re-exec and its detached daemon must agree on the newly stamped file;
    # another binary here would trigger a second, automatic skew handover.
    # tmux keeps the rendered cells across frames and waits. The operator's
    # terminal is separate from the provider server inspected by the tests.
    operator = [tmux, "-S", root / "operator.sock", "-f", "/dev/null"]
    try:
        subprocess.run([*operator, "new-session", "-d", "-s", "board", "-x", "120", "-y", "35",
                        "env", "-u", "TMUX", "-u", "TMUX_PANE", "MESIMON_THEME=graphite",
                        "TERM=xterm-256color", f"MESIMON_DAEMON_BIN={client}", client, "open",
                        os.getcwd(), ";", "set-option", "-t", "board", "status", "off"],
                       check=True, timeout=2)
        with terminal([*operator, "attach-session", "-t", "board"]) as board:
            yield board
    finally:
        subprocess.run([*operator, "kill-server"], capture_output=True, timeout=2)


def waiting_panel():
    until("fresh agy never opened its native registry before the first task",
          lambda: rows("panel-open"), time.monotonic() + limit)
    assert not submitted(), submitted()


def publication(w, ticket):
    # Arm a send in tmux's creation notification before requesting the seat.
    # A second command that disables input after new-session leaves this hole.
    # An ordinary sender also addresses the pane by ID while the panel is open.
    w.request({"cmd": "open_terminal", "ticket": None})
    tm("set-option", "-s", "exit-empty", "off")
    w.request({"cmd": "terminal_end"})
    old, = panes()
    tm("kill-session", "-t", "=" + old[0])
    tm("set-hook", "-g", "session-created",
       'set-environment -Fg STAGE_BIRTH "#{pane_id} #{pane_input_off}" ; send-keys -l BIRTH_BYTES')
    hold.touch()
    partial = root / "hold-partial"
    partial.touch()
    name = w.spawn(ticket, "agy")["id"].replace("-", "")[:16]
    birth = until("tmux did not observe seat creation", lambda: tm(
        "show-environment", "-g", "STAGE_BIRTH", check=False), time.monotonic() + limit)
    assert birth.endswith(" 1"), f"ordinary input was enabled at seat creation: {birth}"
    waiting_panel()
    before, = panes()
    stage, server, pane, pid, tty = before
    assert stage != name and public(name) is None, before
    assert birth == f"STAGE_BIRTH={pane} 1"
    provider, = rows("process")
    assert (provider["pane"], provider["pgid"], provider["tty"]) == (pane, int(pid), tty)
    attach = [tmux, "-S", paths.tmux_sock, "attach-session"]
    # Keep the calling shell alive while it reads its typeahead back. A
    # session leader exiting can revoke its tty before a parent reads it.
    line = b"ATTACH_BYTES\n"
    readback = root / "caller-line"
    caller = ('"$@"; rc=$?; IFS= read -r line && printf "%s\\n" "$line" > "$CALLER_LINE"; exit "$rc"')
    env = ["env", f"CALLER_LINE={readback}", "/bin/sh", "-c", caller, "caller"]
    with terminal([*env, *attach, "-t", "=" + name], typeahead=line) as (_proc, _fd):
        until("early attach consumed the caller's pending line",
              lambda: readback.is_file() and readback.read_bytes() == line, time.monotonic() + 0.8)
    for target in (["-t", "=" + stage], []):
        with terminal([*attach, *target]) as (proc, fd):
            os.write(fd, b"ATTACH_BYTES\r")
            # Even after the server detaches, the client can block printing
            # its notice if nobody reads the PTY. Drain it within the same deadline.
            deadline = time.monotonic() + 0.8
            notice = f"[detached (from session {stage})]".encode()
            output = bytearray()
            while notice not in output:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not select.select([fd], [], [], remaining)[0]:
                    break
                try:
                    chunk = os.read(fd, 65536)
                except OSError as error:
                    if error.errno != errno.EIO:
                        raise
                    break  # Linux PTY hangup.
                if not chunk:
                    break
                output.extend(chunk)
            assert proc.wait(timeout=max(0, deadline - time.monotonic())) == 0
            assert notice in output, (target, output)
    tm("send-keys", "-t", pane, "-l", "PANEL_BYTES")
    tm("send-keys", "-t", pane, "Enter")
    assert not public(name)
    hold.unlink()
    until("native panel began closing", lambda: rows("closing"), time.monotonic() + limit)
    assert public(name) is None, "a partially repainted composer admitted input"
    tm("send-keys", "-t", pane, "-l", "PARTIAL_BYTES")
    partial.unlink()
    until("published pane", lambda: public(name), time.monotonic() + limit)
    assert panes() == [[name, server, pane, pid, tty]], panes()
    until("ordinary launch submitted", lambda: submitted(), time.monotonic() + 10)
    first, = rows("at-submit")
    assert submitted() == [task] and first["words"] == task
    assert first["pid"] == provider["pid"] and "get_ticket" in first["tools"], first
    data = b"".join(bytes.fromhex(r["hex"]) for r in rows("input"))
    assert not any(s in data for s in (b"BIRTH_BYTES", b"PANEL_BYTES", b"ATTACH_BYTES", b"PARTIAL_BYTES")), data
    assert not rows("wrong-view"), rows("wrong-view")
    # Same public address now accepts unmodified ordinary keys.
    tm("send-keys", "-t", pane, "-l", "my next draft")
    until("public pane accepts my own draft", lambda: (root / "agy-box.txt").read_text()
          == "my next draft", time.monotonic() + 2)


def fallback(w, ticket):
    if case == "dead":
        (root / "dead-shim").touch()
    else:
        hold.touch()
    deadline = time.monotonic() + limit
    sid = w.spawn(ticket, "agy")["id"]
    waiting_panel()
    if case == "dead":
        until("actual stdio shim never died", lambda: rows("shim-died"), deadline)
    name = sid.replace("-", "")[:16]
    until("bounded public fallback", lambda: public(name), deadline)
    def unsent():
        rec = next(s for s in w.board()["sessions"] if s["id"] == sid)
        return (rec.get("unsent") or {}).get("brief")
    until("the person's launch is visibly unsent", unsent, deadline)
    assert rows("closing") and cursor_in_composer(name), "published before Escape restored the box"
    # The registry let go after the board gave up: nothing submits the held
    # brief or presses a key.
    before = rows("input")
    hold.unlink(missing_ok=True)
    time.sleep(0.65)
    assert rows("input") == before and not submitted(), (rows("input"), submitted())
    assert unsent() and len(panes()) == 1


def bypass(w, ticket):
    w.request({"cmd": "set_mcp_tools", "on": False})
    sid = w.spawn(ticket, "agy")["id"]
    name = sid.replace("-", "")[:16]
    until("normal launch without tools", lambda: submitted() == [task], time.monotonic() + 10)
    assert public(name) and not rows("panel-open")
    (root / "agy-cue/stop").touch()
    def idle():
        return any(s["id"] == sid and "idle" in str(s["state"]) and s.get("agy_conversation_id")
                   for s in w.board()["sessions"])
    until("known conversation at idle", idle, time.monotonic() + 8)
    w.sleep(sid)
    until("cold process parked", lambda: not public(name), time.monotonic() + 8)
    w.request({"cmd": "set_mcp_tools", "on": True})
    w.prompt(ticket, queued)
    until("ordinary resumed prompt", lambda: submitted() == [task, queued], time.monotonic() + 12)
    argv = rows("argv")[-1]
    assert argv[argv.index("--conversation") + 1] == "11111111-2222-4333-8444-555555555555"
    assert public(name) and not rows("panel-open")


def modal(w, ticket):
    if case == "auth":
        cue = root / "agy-cue"
        cue.mkdir(exist_ok=True)
        (cue / "signed-out").touch()
    sid = w.spawn(ticket, "agy")["id"]
    name = sid.replace("-", "")[:16]
    text = "Select login method" if case == "auth" else "Do you trust"
    def visible():
        return any(text in tm("capture-pane", "-p", "-t", p[2], check=False) for p in panes())
    until("provider painted the modal", visible, time.monotonic() + limit)
    until("modal must be accessible promptly", lambda: public(name), time.monotonic() + 0.8)
    assert text in tm("capture-pane", "-p", "-t", name)
    assert not rows("input") and not submitted() and not rows("panel-open")
    tm("send-keys", "-t", name, "Down")
    until("the person's arrow reaches the modal", lambda: any(r["modal"] and bytes.fromhex(r["hex"])
          in (b"\x1b[B", b"\x1bOB") for r in rows("input")), time.monotonic() + 1)
    assert not submitted() and not rows("panel-open")
    assert w.request({"cmd": "focus_start", "session": sid})["resp"] == "attach"
    w.request({"cmd": "focus_end", "session": sid})


def start_and_focus(w, ticket, fd, draft):
    expect_screen(fd, "TODO")
    # In agent mode, Enter on the newly saved card starts and focuses agy.
    os.write(fd, b"o")
    os.write(fd, draft.encode())
    expect_screen(fd, "September")
    os.write(fd, b"\r")
    # The save status appears when the snapshot lands and selects the card.
    expect_screen(fd, "ticket saved")
    os.write(fd, b"\r")
    until("start-and-focus created the native process", lambda: rows("process"),
          time.monotonic() + limit)
    sid = next(s["id"] for s in w.board()["sessions"]
               if s["ticket"] != ticket)
    assert not public(sid.replace("-", "")[:16]), "pending focus exposed the cold seat"
    waiting_panel()
    assert not tm("list-clients", "-F", "#{client_tty}")
    return sid


def navigate(w, ticket):
    hold.touch()
    with open_board() as (_, fd):
        draft = "Audit the September totals"
        start_and_focus(w, ticket, fd, draft)
        os.write(fd, b"o")
        os.write(fd, b"Independent")
        expect_screen(fd, "Independent")
        hold.unlink()
        until("drafted title after publication", lambda: (root / "agy-box.txt").read_text().rstrip()
              == draft, time.monotonic() + 8)
        os.write(fd, b" card")
        expect_screen(fd, "card")
        os.write(fd, b"\r")
        until("board retained the field through publication", lambda: any(
            t["title"] == "Independent card" for t in w.board()["tickets"]), time.monotonic() + 4)
        assert not tm("list-clients", "-F", "#{client_tty}")
        assert not submitted()


def await_replacement(old_pid, board_client, fd):
    # The board's own reconnect/reexec starts the replacement process.
    def replaced():
        # Drain the real terminal during its reload animation; a full
        # PTY output queue can otherwise block restoration before exec.
        if select.select([fd], [], [], 0)[0]:
            chunk = os.read(fd, 65536)
            if b"\x1b[6n" in chunk:
                os.write(fd, b"\x1b[1;1R")
        assert board_client.poll() is None, "board exited during daemon replacement"
        try:
            with Wire(paths.orch_sock, connect_for=0, timeout=0.3) as new:
                return new.hello["daemon_pid"] != old_pid
        except (OSError, ConnectionError):
            return False
    until("a different daemon accepted the real board", replaced, time.monotonic() + 12)


def interruption(w, ticket):
    gate = root / "hold-first-paint"
    gate.touch()
    with open_board() as (board_client, fd):
        expect_screen(fd, "TODO")
        if case == "reload":
            # U only appears once the client sees a changed executable.
            # Change the timestamp of this fixture's private copy only.
            os.utime(root / "mesimon-client")
            expect_screen(fd, "ready")
        old_pid = w.hello["daemon_pid"]
        sid = w.spawn(ticket, "agy", submit_prompt=False)["id"]
        until("seat alive before its first frame", lambda: rows("process"), time.monotonic() + limit)
        assert w.prompt(ticket, queued, queued=True)["resp"] == "queued"
        assert any(p.get("ticket") == ticket and p.get("text") == queued
                   for p in w.snapshot()["pending"])
        assert not submitted() and not rows("input")
        if case == "reload":
            os.write(fd, b"U")
        else:
            os.kill(old_pid, signal.SIGKILL)
        await_replacement(old_pid, board_client, fd)
        gate.unlink()
        with Wire(paths.orch_sock) as new:
            taken = new.request({"cmd": "take_queued_ask", "ticket": ticket})
            assert (taken["resp"], taken["text"]) == ("prompt_taken_back", queued), taken
            def recovered():
                rec = next((s for s in new.board()["sessions"] if s["id"] == sid), {})
                box = root / "agy-box.txt"
                return (public(sid.replace("-", "")[:16]) and box.exists()
                        and box.read_text().rstrip(" ") == task) or (rec.get("unsent") or {}).get("brief")
            until("unsubmitted launch recoverable on its original ticket", recovered,
                  time.monotonic() + 8)
            assert all(p[0] == sid.replace("-", "")[:16] for p in panes()), panes()
            assert not submitted() and not rows("wrong-view")
            assert queued.encode() not in b"".join(bytes.fromhex(r["hex"]) for r in rows("input"))


def stay(w, ticket):
    draft = "Audit the September totals"
    hold.touch()
    with open_board() as (_, fd):
        sid = start_and_focus(w, ticket, fd, draft)
        name = sid.replace("-", "")[:16]
        stage, = panes()
        before = len(rows("input"))
        # Observe the handoff at attachment, before the person types anything.
        tm("set-hook", "-ag", "client-attached", f"capture-pane -b at-attach -t {stage[2]}")
        hold.unlink()
        until("default focus attached to the published seat", lambda:
              tm("list-clients", "-F", "#{session_name}", check=False) == name, time.monotonic() + 6)
        screen = until("frame at attachment", lambda:
                       tm("save-buffer", "-b", "at-attach", "-", check=False), time.monotonic() + 2)
        assert public(name)[1:] == stage[1:], (public(name), stage)
        assert sum(line.rstrip() == "> " + draft for line in screen.splitlines()) == 1, screen
        box = root / "agy-box.txt"
        prefill = box.read_text()
        assert prefill.rstrip(" ") == draft, repr(prefill)
        suffix = " for the accountant"
        os.write(fd, suffix.encode())
        until("typing in the attached composer extends the original title", lambda:
              box.read_text() == prefill + suffix, time.monotonic() + 2)
        time.sleep(1.2)  # Let any deferred submission run while the person's edit is present.
        after_close = b"".join(bytes.fromhex(r["hex"]) for r in rows("input")[before:]
                               if not r["panel"])
        assert after_close.count(draft.encode()) == 1, after_close
        assert b"\r" not in after_close and b"\n" not in after_close, after_close
        assert not submitted() and not rows("wrong-view")


def session_record(w, sid):
    return next(s for s in w.board()["sessions"] if s["id"] == sid)


def unsent(w, sid):
    return session_record(w, sid).get("unsent") or {}


def reopened_panel(w, ticket):
    hold.touch()
    sid = w.spawn(ticket, "agy")["id"]
    name = sid.replace("-", "")[:16]
    waiting_panel()

    until("timeout published the original unsent brief", lambda: public(name) and unsent(w, sid).get("brief"),
          time.monotonic() + limit)
    assert cursor_in_composer(name)
    # The person opens the menu again after the daemon has released the seat.
    tm("send-keys", "-t", name, "-l", "/mcp")
    tm("send-keys", "-t", name, "Enter")
    until("person's registry opened", lambda: len(rows("panel-open")) == 2
          and "MCP Servers" in tm("capture-pane", "-p", "-t", name), time.monotonic() + 2)
    panel = tm("capture-pane", "-p", "-t", name).splitlines()
    x, y = map(int, tm("display-message", "-p", "-t", name, "#{cursor_x} #{cursor_y}").split())
    assert "MCP Servers" in panel and x == 0 and "mesimon" in panel[y], (x, y, panel)
    return sid


def cursor_in_composer(name):
    x, y = map(int, tm("display-message", "-p", "-t", name, "#{cursor_x} #{cursor_y}").split())
    lines = tm("capture-pane", "-p", "-t", name).splitlines()
    return x == 2 and y < len(lines) and lines[y].startswith("> ") and "MCP Servers" not in lines


def close_registry(sid):
    name = sid.replace("-", "")[:16]
    tm("send-keys", "-t", name, "Escape")
    until("the cursor returned to the original composer", lambda: cursor_in_composer(name),
          time.monotonic() + 2)


def resend(w, ticket):
    sid = reopened_panel(w, ticket)
    before = rows("input")
    retry = {"cmd": "prompt_session", "ticket": ticket, "text": "", "resend": True}
    with contextlib.suppress(WireError):
        w.request(retry)
    time.sleep(6)  # Covers the writer's deferred paste and Enter retries.
    extra = [bytes.fromhex(r["hex"]) for r in rows("input")[len(before):]]
    assert not extra, f"Resend delivered bytes to the open registry: {extra!r}"
    assert unsent(w, sid).get("brief") and not submitted()
    close_registry(sid)
    time.sleep(1.2)
    assert [r["hex"] for r in rows("input")[len(before):]] == ["1b"]
    assert unsent(w, sid).get("brief") and not submitted()
    w.request(retry)
    until("explicit retry reached the native turn", lambda: submitted(), time.monotonic() + 8)
    until("the receipt cleared the unsent brief", lambda: not unsent(w, sid).get("brief"), time.monotonic() + 6)
    time.sleep(1.2)
    assert submitted() == [task], submitted()
    turn, = rows("at-submit")
    original, = rows("process")
    assert turn["pid"] == original["pid"]


def pending_words(w, ticket):
    return [q["text"] for q in w.snapshot()["pending"] if q.get("ticket") == ticket]


def ordinary_prompt(w, ticket):
    sid = reopened_panel(w, ticket)
    words = "Check the two totals again."
    if case == "prompt-closed":
        close_registry(sid)
        w.prompt(ticket, words)
        until("ordinary prompt started on the returned composer", submitted, time.monotonic() + 6)
        time.sleep(1.2)
        assert submitted() == [words] and not rows("wrong-view"), (submitted(), rows("wrong-view"))
        assert [t["pid"] for t in rows("at-submit")] == [rows("process")[0]["pid"]]
        assert not pending_words(w, ticket) and unsent(w, sid).get("text") != words
        return

    before = len(rows("input"))
    try:
        receipt = w.prompt(ticket, words)
        refused = False
    except WireError as exc:
        receipt = str(exc)
        refused = True
    time.sleep(6)
    extra = rows("input")[before:]
    assert not extra and not submitted(), (receipt, extra, submitted())
    held = pending_words(w, ticket)
    saved = unsent(w, sid).get("text")
    assert refused or held == [words] or saved == words, (receipt, held, saved)


def paste_barrier():
    # Only replacement writers inherit this tmux executable. Pause immediately
    # before the explicit paste reaches the original pane, independently of
    # when (or how) the writer checkpoints the accepted words.
    gate = root / "hold-dispatch"
    reached = root / "dispatch-target"
    wrapper = root / "tmux-at-dispatch"
    helper = Path(__file__).with_name("agy_dispatch_barrier.py")
    command = shlex.join([sys.executable, "-B", str(helper), tmux, str(gate)])
    wrapper.write_text(f"""#!/bin/sh
if [ -f {shlex.quote(str(gate))} ]; then exec {command} "$@"; fi
exec {shlex.quote(tmux)} "$@"
""")
    wrapper.chmod(0o755)
    os.environ["MESIMON_TMUX_BIN"] = str(wrapper)
    return gate, reached


def interrupt_paste(conn, send, sid, gate, reached):
    armed = gate.with_suffix(".tmp")
    armed.write_text(json.dumps({"socket": str(paths.tmux_sock), "seat": sid.replace("-", "")[:16],
                                 "text": queued}))
    armed.replace(gate)
    with ThreadPoolExecutor(max_workers=1) as worker:
        pending = worker.submit(conn.request, send)
        try:
            until("explicit send reached the pane paste", reached.is_file, time.monotonic() + 5)
            print("interrupted explicit dispatch:", reached.read_text(), file=sys.stderr, flush=True)
            assert submitted() == [task]
            os.kill(conn.hello["daemon_pid"], signal.SIGKILL)
            with contextlib.suppress(ConnectionError):
                pending.result(timeout=2)
        finally:
            gate.unlink(missing_ok=True)


def explicit_dispatch(w, ticket):
    hold.touch()
    if case == "send-crash":
        gate, reached = paste_barrier()
    with open_board() as (client, fd):
        expect_screen(fd, "TODO")
        sid = w.spawn(ticket, "agy")["id"]
        waiting_panel()
        assert w.prompt(ticket, queued, queued=True)["resp"] == "queued"
        launch = next(s["launched_at"] for s in w.board()["sessions"] if s["id"] == sid)
        hold.unlink()
        until("original native turn", lambda: submitted() == [task], time.monotonic() + 8)
        original, = rows("process")
        old = w.hello["daemon_pid"]
        os.kill(old, signal.SIGKILL)
        await_replacement(old, client, fd)

        def check_review(conn):
            entries = [q for q in conn.snapshot()["pending"] if q.get("ticket") == ticket]
            assert [e["text"] for e in entries] == [queued], f"expected queued words for review: {entries}"
            assert entries[0].get("held"), f"queue was armed for automatic replay: {entries}"
            # The held entry must still name this physical launch, across writer replacement.
            entries = json.loads((Path(paths.state_dir) / "queue.json").read_text())["entries"]
            entry, = [e for e in entries if e["ticket"] == ticket and e["text"] == queued]
            seat = entry["seat"]
            assert (seat.get("session"), seat.get("launched_at")) == (sid, launch), seat

        with Wire(paths.orch_sock) as new:
            (root / "agy-cue/stop").touch()
            until("original recipient idle", lambda: any(s["id"] == sid and "idle" in str(s["state"])
                  for s in new.board()["sessions"]), time.monotonic() + 8)
            # At 80 columns the final period of the October turn occupies
            # its own row. The next rule is not the empty input field.
            name = sid.replace("-", "")[:16]
            location = tm("display-message", "-p", "-t", name,
                          "#{pane_width} #{pane_height} #{cursor_x} #{cursor_y}")
            screen = tm("capture-pane", "-p", "-t", name).splitlines()
            assert screen[2:5] == ["> " + task[:-1], ".", "─" * 80], screen
            assert location == "80 24 2 5" and screen[5].startswith("> Auto mode:"), (location, screen)
            check_review(new)
            assert submitted() == [task]
            send = {"cmd": "send_queued_ask", "ticket": ticket}
            if case == "send-ok":
                new.request(send)
                until("explicit send reached the original session", lambda: len(submitted()) >= 2,
                      time.monotonic() + 8)
                until("confirmed queue retired", lambda: not any(q.get("ticket") == ticket
                      for q in new.snapshot()["pending"]), time.monotonic() + 4)
                time.sleep(1.2)
                assert submitted() == [task, queued], submitted()
                assert [r["pid"] for r in rows("at-submit")] == [original["pid"]] * 2
                return

            old = new.hello["daemon_pid"]
            interrupt_paste(new, send, sid, gate, reached)
        await_replacement(old, client, fd)
        with Wire(paths.orch_sock) as recovered:
            time.sleep(1.2)  # Leave the idle original pane available for an automatic replay.
            assert submitted() == [task], submitted()
            data = b"".join(bytes.fromhex(r["hex"]) for r in rows("input"))
            assert queued.encode() not in data, data
            check_review(recovered)
            taken = recovered.request({"cmd": "take_queued_ask", "ticket": ticket})
            assert (taken["resp"], taken["text"]) == ("prompt_taken_back", queued), taken


def start_with_queued_words(w, ticket, words):
    hold.touch()
    sid = w.spawn(ticket, "agy")["id"]
    waiting_panel()
    assert w.prompt(ticket, words, queued=True)["resp"] == "queued"
    hold.unlink()
    until("original native task is running", lambda: submitted() == [task]
          and session_record(w, sid)["state"]["state"] == "running", time.monotonic() + 8)
    return sid


def initial_receipts(sid, conversation):
    return [(f["payload"]["lastUserInput"], f["at_ms"]) for f in rows("trace")
            if f.get("event") == "AgyPreInvocation" and f["session"] == sid
            and f["payload"].get("conversationId") == conversation
            and f["payload"].get("invocationNum") == 0]


def busy_receipt(w, ticket):
    sid = start_with_queued_words(w, ticket, queued)
    conversation = session_record(w, sid)["agy_conversation_id"]

    send = {"cmd": "send_queued_ask", "ticket": ticket}
    sent_at_ms = time.time_ns() // 1_000_000
    with contextlib.suppress(WireError):
        w.request(send)  # A busy refusal may leave these exact words on the board.
    time.sleep(11.5 if case == "receipt-late" else 0.6)
    native_queue = rows("queued")
    local = pending_words(w, ticket)
    assert submitted() == [task] and native_queue in ([], [queued]), (submitted(), native_queue)
    assert local in ([], [queued]) and (native_queue or local), (native_queue, local)
    assert [words for words, _ in initial_receipts(sid, conversation)] == [task]
    (root / "agy-cue/stop").touch()
    if not native_queue:
        # A board that kept the words locally may wait for an explicit idle send.
        until("first turn finished", lambda: len(submitted()) > 1
              or session_record(w, sid)["state"]["state"] == "idle", time.monotonic() + 5)
        time.sleep(1.2)  # Give ordinary idle delivery a turn before using Send queued again.
        if submitted() == [task] and pending_words(w, ticket) == [queued]:
            with contextlib.suppress(WireError):
                w.request(send)

    until("writer received the follow-up's exact first invocation from its original conversation",
          lambda: [words for words, _ in initial_receipts(sid, conversation)] == [task, queued],
          time.monotonic() + 8)
    receipts = initial_receipts(sid, conversation)
    elapsed_ms = receipts[1][1] - sent_at_ms
    if case == "receipt-late":
        assert elapsed_ms > 10_000, elapsed_ms
    assert submitted() == [task, queued], submitted()
    (root / "agy-cue/stop").touch()
    until("original recipient idle again", lambda: session_record(w, sid)["state"]["state"] == "idle",
          time.monotonic() + 5)
    time.sleep(1.2)
    # Probe the actual Send queued command too: a missing row alone does not
    # prove the writer has retired the action, or a stale row that it can replay.
    offered = pending_words(w, ticket)
    try:
        retry = w.request(send)
    except WireError as exc:
        retry = str(exc)
    time.sleep(1.5)
    turns = submitted()
    assert not offered and turns == [task, queued], {
        "receipt_after_ms": elapsed_ms, "native_queue": native_queue,
        "offered": offered, "retry": retry, "native_turns": turns,
    }
    assert not pending_words(w, ticket) and unsent(w, sid).get("text") != queued
    assert initial_receipts(sid, conversation) == receipts
    assert [t["pid"] for t in rows("at-submit")] == [rows("process")[0]["pid"]] * 2


def native_queue_order(w, ticket):
    board_words = "Check the totals twice."
    native_words = board_words if case == "receipt-same" else "Check the tax column first."
    sid = start_with_queued_words(w, ticket, board_words)
    name = sid.replace("-", "")[:16]
    original = public(name)
    provider, = rows("process")
    conversation = session_record(w, sid)["agy_conversation_id"]
    assert original[2] == provider["pane"] and conversation
    assert not rows("queued") and pending_words(w, ticket) == [board_words]
    with terminal([tmux, "-S", paths.tmux_sock, "attach-session", "-t", "=" + name]) as (_, fd):
        until("attached to the original seat", lambda: tm("list-clients", "-F", "#{session_name}")
              == name, time.monotonic() + 3)
        os.write(fd, native_words.encode())
        until("the person's edit reached the native composer", lambda:
              (root / "agy-box.txt").read_text() == native_words, time.monotonic() + 3)
        os.write(fd, b"\r")
        until("agy queued the person's own input", lambda: rows("queued") == [native_words],
              time.monotonic() + 4)
    until("person detached", lambda: not tm("list-clients", "-F", "#{session_name}"),
          time.monotonic() + 3)
    assert session_record(w, sid)["state"]["state"] == "running" and submitted() == [task]
    assert pending_words(w, ticket) == [board_words]
    send = {"cmd": "send_queued_ask", "ticket": ticket}
    with contextlib.suppress(WireError):
        w.request(send)  # A safe refusal may keep the board's words locally.
    assert pending_words(w, ticket) == [board_words]

    def received():
        return [words for words, _ in initial_receipts(sid, conversation)]

    def idle():
        return session_record(w, sid)["state"]["state"] == "idle"

    native_only = [task, native_words]
    both = [*native_only, board_words]
    stop = root / "agy-cue/stop"
    stop.touch()
    until("first queued input started on the original conversation", lambda: received() == native_only,
          time.monotonic() + 5)
    # Leave this turn running across writer ticks. The board occurrence
    # cannot have started yet, even when its text matches the native input.
    time.sleep(1.2)
    assert submitted() == native_only and received() == native_only
    after_native = pending_words(w, ticket)
    assert rows("queued") in ([native_words], [native_words, board_words]), rows("queued")

    stop.touch()
    until("native-only turn finished", lambda: len(submitted()) >= 3 or idle(), time.monotonic() + 5)
    if submitted() == native_only and idle():
        time.sleep(1.2)  # Allow ordinary idle delivery before requesting the held words.
        offered = [q.get("text") for q in w.snapshot()["pending"]
                   if q["ticket"] == ticket and not q.get("in_flight")]
        if (submitted() == native_only and rows("queued") == [native_words] and idle()
                and offered == [board_words] and (root / "agy-box.txt").read_text() == ""):
            with contextlib.suppress(WireError):
                w.request(send)
    until("board occurrence started on the original conversation", lambda: received() == both,
          time.monotonic() + 6)
    assert submitted() == both, submitted()
    assert [t["pid"] for t in rows("at-submit")] == [provider["pid"]] * 3
    assert public(name) == original and session_record(w, sid)["agy_conversation_id"] == conversation
    stop.touch()
    until("both intentional turns finished", idle, time.monotonic() + 5)
    until(f"board still offers {pending_words(w, ticket)!r} after native turns {both!r}",
          lambda: not pending_words(w, ticket), time.monotonic() + 4)
    time.sleep(1.2)
    assert submitted() == received() == both and idle(), (submitted(), received())
    assert not pending_words(w, ticket) and unsent(w, sid).get("text") != board_words
    assert after_native == [board_words], (
        f"after the pane's occurrence {native_only!r}, board pending was {after_native!r}; "
        f"the board's occurrence only started next: {submitted()!r}")


def slow_boot(w, ticket):
    note = "happened in T-1501, why?"
    w.request({"cmd": "write_note", "ticket": ticket, "note": None, "text": note})
    gate = root / "hold-first-paint"
    gate.touch()
    sid = w.request({"cmd": "spawn_session", "ticket": ticket, "kind": "agy",
                     "submit_prompt": True, "plan": True})["id"]
    name = sid.replace("-", "")[:16]
    until("seat alive before first paint", lambda: rows("process"), time.monotonic() + limit)
    # Hold cold CLI boot past what an uncued boot takes.
    time.sleep(2.7)
    assert not public(name) and not submitted()
    gate.unlink()
    waiting_panel()
    until("published pane after slow boot", lambda: public(name), time.monotonic() + limit)
    expected = f"{task}\n\n{note}"
    until("plan-mode launch submitted full brief", lambda: submitted() == [expected],
          time.monotonic() + 6)
    first, = rows("at-submit")
    assert first["words"] == expected and "get_ticket" in first["tools"], first
    assert "--mode" in rows("argv")[-1] and "plan" in rows("argv")[-1], rows("argv")[-1]
    until("turn running with no unsent mark",
          lambda: session_record(w, sid)["state"]["state"] == "running" and not unsent(w, sid),
          time.monotonic() + 4)


(root / "lazy-registry").touch()
with Wire(paths.orch_sock) as w:
    w.request({"cmd": "apply_setup", "template": "kanban", "noun": "PR", "merge_into": "main",
               "workspace": "shared_checkout", "agent_tools": "annotate"})
    w.request({"cmd": "gate_passed"})
    w.request({"cmd": "set_agent_provider", "provider": "agy"})
    w.request({"cmd": "set_mcp_tools", "on": True})
    ticket = w.create_ticket("TODO", task, workspace="shared_checkout")
    {"publication": publication, "stalled": fallback, "dead": fallback, "auth": modal,
     "trust": modal, "bypass": bypass, "navigate": navigate, "crash": interruption,
     "reload": interruption, "stay": stay, "resend": resend,
     "send-crash": explicit_dispatch, "send-ok": explicit_dispatch,
     "prompt-open": ordinary_prompt, "prompt-closed": ordinary_prompt,
     "receipt-late": busy_receipt, "receipt-fast": busy_receipt,
     "receipt-same": native_queue_order, "receipt-other": native_queue_order,
     "slow-boot": slow_boot}[case](w, ticket)
