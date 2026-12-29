"""Intercept only the explicit paste into the expected seat on the fixture server."""
import json
import os
from pathlib import Path
import subprocess
import sys
import time


def paste_command(cmd, seat):
    exact = f"={seat}:"
    if (len(cmd) == 7 and cmd[:3] == ["paste-buffer", "-p", "-b"]
            and cmd[4:] == ["-d", "-t", seat]):
        return "direct", cmd[3]
    if len(cmd) == 7 and cmd[:4] == ["if-shell", "-F", "-t", exact]:
        # Only the success branch of the guard can authorize this paste.
        success = cmd[5].split()
        if (len(success) == 7 and success[:4] == ["paste-buffer", "-p", "-d", "-b"]
                and success[5:] == ["-t", exact]):
            return "guarded", success[4]
    return None


def intercept(tmux, gate, args):
    try:
        expected = json.loads(gate.read_text())
    except FileNotFoundError:
        return False
    offset = 1 if args[:1] == ["-N"] else 0
    if args[offset:offset + 2] != ["-S", expected["socket"]]:
        return False
    start = offset + 2
    if args[start:start + 1] == ["-f"]:
        start += 2
    cmd = args[start:]
    match = paste_command(cmd, expected["seat"])
    if match is None:
        return False
    form, buffer = match
    server = [tmux, *args[:start]]
    if form == "guarded":
        verdict = subprocess.check_output([*server, "display-message", "-p", "-t", cmd[3], cmd[4]],
                                          timeout=2)
        if verdict.strip() != b"1":
            return False
    loaded = subprocess.run([*server, "save-buffer", "-b", buffer, "-"], capture_output=True, timeout=2)
    if loaded.returncode or loaded.stdout != expected["text"].encode():
        return False

    observed = gate.with_name("dispatch-target")
    tmp = observed.with_suffix(".tmp")
    tmp.write_text(json.dumps({"form": form, "command": cmd, "buffer": buffer}))
    tmp.replace(observed)
    end = time.monotonic() + 5
    while gate.exists() and time.monotonic() < end:
        time.sleep(0.02)
    return True  # The interrupted child must never paste after its writer dies.


if __name__ == "__main__":
    real_tmux, gate, *args = sys.argv[1:]
    if intercept(real_tmux, Path(gate), args):
        sys.exit(1)
    os.execv(real_tmux, [real_tmux, *args])
