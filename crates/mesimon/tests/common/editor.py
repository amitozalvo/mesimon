"""Interactive stdin for line-recording shell fixtures. Paint to the tty,
forward submitted lines to the pipeline. Pipes alone cannot prove delivery."""
import os
import select
from pathlib import Path
import sys
import termios
import tty

tty.setraw(0, termios.TCSANOW)
raw = "--record-keys" in sys.argv
if not raw or "--bracketed" in sys.argv:
    os.write(2, b"\033[?2004h")
prompt = sys.argv[1] if len(sys.argv) > 1 else "❯"
rule = "─" * 20 if prompt != "›" else ""
heading = sys.argv[sys.argv.index("--heading")+1] + "\r\n" if "--heading" in sys.argv else ""
box = b""
pending = b""
absent = False
turn = None
if "--session-id" in sys.argv and os.environ.get("TMUX"):
    session = sys.argv[sys.argv.index("--session-id")+1]
    turn = Path(os.environ["TMUX"].split(",")[0]).with_name("turn-"+session)
blank = Path(sys.argv[sys.argv.index("--blank")+1]) if "--blank" in sys.argv else None
while True:
    if blank and blank.exists():
        os.write(2, b"\033[2J\033[H  loading the session")
        while blank.exists():
            select.select([], [], [], .04)
    text = box.decode(errors="replace").replace("\n", "\r\n  ")
    if ("--fold" in sys.argv and box) or ("--fold-long" in sys.argv and len(box) > 1024):
        text = "[folded input]"
    if absent:
        os.write(2,b"\033[H\033[2JDo you want to proceed?\r\n  1. Yes\r\n  2. No\r\n")
    else:
        row = "! " + text[1:] if prompt == "❯" and text.startswith("!") else prompt + " " + text
        os.write(2, ("\033[H\033[2J" + heading + rule + "\r\n" + row +
                 "\0337\r\n" + rule + "\r\n  ? for shortcuts\0338").encode())
    data = None
    while (turn or blank) and not select.select([0], [], [], .04)[0]:
        if blank and blank.exists():
            break
        if turn and turn.exists():
            turn = None
            box = b""
            break
    else:
        data = os.read(0, 65536)
    if data is None:
        continue
    if not data:
        break
    if raw:
        os.write(1, data)
    pending += data
    while pending:
        if pending.startswith(b"\033[200~"):
            body, end, rest = pending[6:].partition(b"\033[201~")
            if not end:
                break
            turn = None
            box += body.replace(b"\r", b"\n")
            pending = rest
            continue
        ch, pending = pending[:1], pending[1:]
        if ch in b"\r\n\x13":
            turn = None
            if "--ignore-enter" in sys.argv:
                continue
            absent = box == b"@absent"
            if not raw:
                os.write(1, box + b"\n")
            box = b""
        elif ch in b"\x03\x15":
            box = b""
        elif ch in b"\x7f\b":
            box = box[:-1]
        elif ch >= b" ":
            box += ch
