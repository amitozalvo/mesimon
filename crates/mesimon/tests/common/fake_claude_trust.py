#!/usr/bin/env python3
# A Claude Code that opens on a startup question (T-844, T-1840, T-2085): the
# screen in `startup-screen` beside it, else 2.1.302's folder trust dialog.
# Down and Up move the cursor between its two rows and repaint; Enter on the
# Yes row clears the screen, asks for bracketed paste and paints the composer,
# as Claude Code does once it starts, and Enter on No exits. From there every
# byte read is kept in `got.bin`. Every key before that is appended to
# `keys.txt`, and `trusted` marks the accept.
import os, sys, tty
d = os.path.dirname(os.path.abspath(sys.argv[0]))
fd = sys.stdin.fileno()
tty.setcbreak(fd)
sel = "no"
staged = os.path.isfile(os.path.join(d, "startup-screen"))
def paint():
    if staged:
        with open(os.path.join(d, "startup-screen")) as fixture:
            screen = fixture.read()
        if sel == "yes":
            screen = screen.replace(" ❯ No, exit", "   No, exit").replace("   Yes,", " ❯ Yes,")
        rows = screen.splitlines()
    else:
        rows = [
            " Accessing workspace: " + os.getcwd(), "",
            " Quick safety check: Is this a project you created or one you trust? (Like",
            " your own code, a well-known open source project, or work from your team).",
            " If not, take a moment to review what's in this folder first.", "",
            " Claude Code'll be able to read, edit, and execute files here.", "",
        ]
        rows += [" ❯ No, exit", "   Yes, I trust this folder"] if sel == "no" else ["   No, exit", " ❯ Yes, I trust this folder"]
        rows += ["", " Enter to confirm · Esc to cancel"]
    sys.stdout.write("\x1b[2J\x1b[H" + "\r\n".join(rows))
    sys.stdout.flush()
paint()
open(os.path.join(d, "painted"), "w").close()
log = open(os.path.join(d, "keys.txt"), "a")
buf = b""
while True:
    b = os.read(fd, 1)
    if not b:
        sys.exit(0)
    buf += b
    if staged and buf == b"q":
        sys.exit(0)
    if buf in (b"\x1b", b"\x1b["):
        continue
    key = {b"\x1b[B": "Down", b"\x1b[A": "Up", b"\r": "Enter", b"\n": "Enter"}.get(buf, repr(buf))
    buf = b""
    log.write(key + "\n")
    log.flush()
    if key == "Down":
        sel = "yes"
        paint()
    elif key == "Up":
        sel = "no"
        paint()
    elif key == "Enter":
        if sel == "yes":
            break
        sys.exit(0)
sys.stdout.write("\x1b[?2004h\x1b[2J\x1b[H\x1b[999;1H\x1b[3A────────────────────\r\n❯ \r\n────────────────────\r\n  ? for shortcuts\x1b[H")
sys.stdout.flush()
open(os.path.join(d, "trusted"), "w").close()
got = open(os.path.join(d, "got.bin"), "ab")
while True:
    b = os.read(fd, 4096)
    if not b:
        break
    got.write(b)
    got.flush()
