"""Open the built board on a terminal that answers its colours late.

Called by colour_reply_e2e. The colour query is left to time out; the reply's
opener lands under the loader, the rest once the board is drawn, and a real
`1` right after it.
"""
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import termios
import time

binary, repo = sys.argv[1:]
state = Path(os.environ['HOME']) / '.local/state/mesimon'
state.mkdir(parents=True, exist_ok=True)
(state / 'welcomed').write_text('skipped board test\n')
OPENER = b'\x1b]1'
REST = b'0;rgb:dcaa/dcab/dcaa\x07\x1b]11;rgb:53ec/53ec/53ec\x07\x1b[?62;4c'

master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 70, 225, 0, 0))
env = dict(os.environ, TERM='xterm-256color', MESIMON_NO_DAEMON_RESTART='1')


def terminal_session():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


proc = subprocess.Popen([binary, 'open', repo], stdin=slave, stdout=slave,
                        stderr=slave, env=env, preexec_fn=terminal_session)
output = bytearray()


def pump():
    if select.select([master], [], [], 0.02)[0]:
        output.extend(os.read(master, 65536))
    assert proc.poll() is None, f'board exited: {output[-4000:]!r}'


def until(check, label, seconds=15):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        pump()
        if check():
            return
    raise AssertionError(f'{label}: {output[-4000:]!r}')


try:
    until(lambda: b'\x1b]11;?' in output, 'the terminal was asked its background')
    # The colour query's own DA1 stays unanswered; the keyboard's is not.
    until(lambda: b'\x1b[?u\x1b[c' in output, 'the keyboard was asked')
    os.write(master, b'\x1b[?1;2c' + OPENER)
    until(lambda: b'TODO' in output, 'board drawn')
    os.write(master, REST + b'1')
    end = time.monotonic() + 1
    while time.monotonic() < end:
        pump()
finally:
    # Release the terminal before waiting (preview_pty.py says why).
    os.close(master)
    os.close(slave)
    if proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=5)
