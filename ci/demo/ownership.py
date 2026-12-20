"""Supervise a disposable testboard through a control pipe, like ci/test_guard.py."""

import fcntl
import json
import os
from pathlib import Path
import select
import shutil
import signal
import stat
import subprocess
import sys
import time

CI = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(CI))
sys.path.insert(0, str(CI / "rig"))
from test_guard import descendants, process_table, same_process  # noqa: E402
from wire import BoardPaths  # noqa: E402

PREFIX = "mesimon-testboard-"
MANIFEST = "owner.json"
SAMPLE_SECONDS = 0.25


def directory_identity(path):
    st = path.lstat()
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.getuid() or st.st_mode & 0o077:
        raise ValueError(f"expected a private directory owned by this user: {path}")
    return [st.st_dev, st.st_ino]


def session_of(pid):
    try:
        return os.getsid(pid)
    except (ProcessLookupError, PermissionError):
        return None


class Owner:
    def __init__(self, root):
        self.root = root
        self.manifest = root / MANIFEST
        self.runtime = Path(BoardPaths(str(root / "repo")).rt_dir)
        self.processes = {}
        self.sessions = {}
        self.saved = None

    def start(self, launcher, tmux):
        table = process_table()
        self.launcher = (launcher, table.get(launcher))
        self.launcher_session = session_of(launcher)
        self.tmux = tmux
        self.dirs = {str(self.root): directory_identity(self.root)}
        self.runtime.parent.mkdir(mode=0o700, exist_ok=True)
        # A collision gives us no ownership of the existing directory.
        self.runtime.mkdir(mode=0o700)
        self.dirs[str(self.runtime)] = directory_identity(self.runtime)
        self.persist("active")
        self.capture()

    def restore(self):
        data = json.loads(self.manifest.read_text())
        self.dirs = data["dirs"]
        if (set(self.dirs) - {str(self.root), str(self.runtime)}
                or directory_identity(self.root) != self.dirs[str(self.root)]):
            raise ValueError("ownership record does not match this testboard directory")
        self.launcher = data["launcher"]
        self.launcher_session = data["launcher_session"]
        self.tmux = data["tmux"]
        self.processes = {int(pid): row for pid, row in data["processes"].items()}
        self.sessions = {int(sid): birth for sid, birth in data["sessions"].items()}
        if data["status"] != "kept" and self.launcher_alive(process_table()):
            raise ValueError(f"testboard is still running (pid {self.launcher[0]})")

    def launcher_alive(self, table):
        pid, before = self.launcher
        return before and same_process(tuple(before), table.get(pid))

    def persist(self, status):
        data = dict(dirs=self.dirs, launcher=self.launcher, launcher_session=self.launcher_session,
                    supervisor=os.getpid(),
                    tmux=self.tmux, processes=self.processes, sessions=self.sessions,
                    status=status)
        payload = json.dumps(data, sort_keys=True) + "\n"
        if payload != self.saved:
            if directory_identity(self.root) != self.dirs[str(self.root)]:
                raise ValueError(f"testboard directory was replaced: {self.root}")
            tmp = self.manifest.with_suffix(".tmp")
            tmp.write_text(payload)
            tmp.replace(self.manifest)
            self.saved = payload

    def tmux_roots(self):
        if not self.runtime.exists() or str(self.runtime) not in self.dirs:
            return set()
        if directory_identity(self.runtime) != self.dirs[str(self.runtime)]:
            raise ValueError(f"testboard runtime directory was replaced: {self.runtime}")
        roots = set()
        for name in ("tmux.sock", "driver.sock"):
            sock = self.runtime / name
            if sock.is_symlink() or not sock.is_socket():
                continue
            try:
                result = subprocess.run([self.tmux, "-S", str(sock), "display-message", "-p", "#{pid}"],
                                        capture_output=True, text=True, timeout=1)
            except subprocess.TimeoutExpired:
                continue  # An unresponsive server can still be known from an earlier sample.
            if result.returncode == 0 and result.stdout.strip().isdigit() and int(result.stdout) > 1:
                roots.add(int(result.stdout))
        return roots

    def capture(self, *, registered=None, status="active"):
        roots = self.tmux_roots()
        table = process_table()
        # Trust a known PID across exec while its birth time agrees. Check
        # both birth and the latest command just before signaling it.
        known = {pid for pid, old in self.processes.items()
                 if pid in table and table[pid][2] == old[2]}
        roots.update(known)
        # Omit the supervisor and its children, the launcher itself, and
        # their ancestors. The launcher may share a session with the caller.
        supervisor = os.getpid()
        excluded = set(descendants(table, {supervisor}))
        launcher_alive = self.launcher_alive(table)
        pid = self.launcher[0] if launcher_alive else supervisor
        while pid in table:
            excluded.add(pid)
            pid = table[pid][0]
        shared = {self.launcher_session, session_of(supervisor), 1, None}
        sessions = {}
        for pid, row in table.items():
            if pid > 1 and pid not in excluded and "Z" not in row[1]:
                sid = session_of(pid)
                if sid not in shared:
                    sessions[pid] = sid
        # A leaderless session can reuse an old ID. Require a living
        # recorded member with the same birth time to carry it forward,
        # including on the first sample after recovery.
        anchored = {sessions[pid] for pid in known & sessions.keys()}
        trusted = {sid: birth for sid, birth in self.sessions.items()
                   if sid in anchored and (sid not in table or table[sid][2] == birth)}
        if registered is not None:
            # The child is waiting at its exec gate while we record it.
            pid, private = registered
            if pid not in table or (private and sessions.get(pid) != pid):
                raise RuntimeError(f"could not register child {pid}")
            roots.add(pid)
        owned = set(descendants(table, roots)) - excluded
        for pid in owned & sessions.keys():
            sid = sessions[pid]
            if sid in owned:
                trusted[sid] = table[sid][2]
        # A separate process group in a pane's session can survive both the
        # pane and its tmux server. Keep the session while it has known members.
        owned.update(pid for pid, sid in sessions.items() if sid in trusted)
        owned = set(descendants(table, owned)) - excluded
        self.sessions = {sid: trusted[sid] for sid in {sessions[p] for p in owned & sessions.keys()}
                         if sid in trusted}
        self.processes = {pid: table[pid] for pid in owned if "Z" not in table[pid][1] and pid > 1}
        self.persist(status)

    def cleanup(self):
        # Refresh before either signal so helpers started during teardown
        # are recorded too. Recheck identity immediately before signaling.
        for sig, seconds in ((signal.SIGTERM, 2), (signal.SIGKILL, 3)):
            deadline = time.monotonic() + seconds
            signaled = set()
            while True:
                self.capture(status="cleaning")
                if not self.processes or time.monotonic() >= deadline:
                    break
                table = process_table()
                for pid, before in self.processes.items():
                    identity = (pid, *before[2:])
                    if identity not in signaled and same_process(before, table.get(pid)):
                        try:
                            os.kill(pid, sig)
                        except ProcessLookupError:
                            pass
                        signaled.add(identity)
                time.sleep(0.05)
            if not self.processes:
                break
        if self.processes:
            raise RuntimeError(f"owned processes survived: {sorted(self.processes)}")
        for path in (self.runtime, self.root):
            if str(path) in self.dirs and os.path.lexists(path):
                if directory_identity(path) != self.dirs[str(path)]:
                    raise ValueError(f"testboard directory was replaced: {path}")
                shutil.rmtree(path)


def locked_owner(root):
    root = Path(root)
    if not root.name.startswith(PREFIX) or root.is_symlink():
        raise ValueError(f"expected a testboard run directory: {root}")
    root = root.resolve()
    directory_identity(root)
    # One writer, including when recovering after a killed supervisor.
    fd = os.open(root / "owner.lock", os.O_CREAT | os.O_NOFOLLOW | os.O_WRONLY, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        os.close(fd)
        raise
    return os.fdopen(fd, "w"), Owner(root)


def recover(root):
    lock, owner = locked_owner(root)
    with lock:
        owner.restore()
        owner.cleanup()


def supervise(root, parent, tmux):
    os.umask(0o077)
    lock, owner = locked_owner(root)
    with lock:
        owner.start(parent, tmux)
        try:
            print("ready", flush=True)
            while True:
                if select.select([sys.stdin], [], [], SAMPLE_SECONDS)[0]:
                    request = sys.stdin.readline()
                    if not request:  # EOF even when the launcher dies from SIGKILL.
                        break
                    if request == "keep\n":
                        owner.capture(status="kept")
                        return
                    owner.capture(registered=tuple(map(int, request.split())))
                    print("ready", flush=True)
                else:
                    try:
                        owner.capture()
                    except (OSError, subprocess.SubprocessError):
                        # Keep the last record and retry on the next sample.
                        # Registration and final cleanup require a fresh sample.
                        pass
        except BrokenPipeError:
            pass
        owner.cleanup()


def supervise_error(root, exc):
    print(f"testboard: {exc}; ownership record: {Path(root) / MANIFEST}", file=sys.stderr)


if __name__ == "__main__":
    if sys.argv[1] == "exec":
        fd, *command = sys.argv[2:]
        with os.fdopen(int(fd), "rb") as gate:
            if gate.read(1) != b"1":
                sys.exit(1)
        try:
            os.execvpe(command[0], command, os.environ)
        except OSError as exc:
            print(f"testboard: {command[0]}: {exc.strerror}", file=sys.stderr)
            sys.exit(1)
    root, parent, tmux = sys.argv[1:]
    try:
        supervise(root, int(parent), tmux)
    except Exception as exc:
        supervise_error(root, exc)
        sys.exit(1)
