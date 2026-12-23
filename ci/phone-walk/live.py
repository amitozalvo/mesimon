#!/usr/bin/env python3
"""A throwaway board with real Claude Code agents, for the phone walk's
live pass (T-1890): its own repository, HOME and daemon on this Mac, signed
in to the sandbox relay, reached by the phone through the shaper.

    live.py up [--dir D]     relay, repository, daemon, tiers, tickets, sign-in,
                             Remote Control on; prints the run's JSON
    live.py restart --dir D  its daemon again, from the run's pinned binary
    live.py pair --dir D     a fresh pairing link
    live.py tokens --dir D   each turn's tokens, read from the agents' transcripts
    live.py down --dir D     daemon, tmux, runtime dir, its transcripts, relay, folder

What is whose:
  * The daemon runs with HOME=<dir>/home, so its state, its relay identity
    (`team/device.toml`), its tiers and its preferences are the run's, never
    the person's: one device file per machine means a sign-in to the sandbox
    relay under the real HOME would replace theirs.
  * The agents are the person's own Claude Code, signed in as it already is:
    <dir>/home/.profile hands the panes the real HOME (the daemon's shell
    capture, daemon/src/shellenv.rs), and MESIMON_CLAUDE_HOME points the
    daemon at the real ~/.claude to read their transcripts. No credential is
    read, copied or written by this script. Claude Code itself records the
    throwaway folder in its own project list and writes its transcripts
    under ~/.claude/projects/, in a folder named from the repository's path
    with `/`, `.` and `_` all turned to `-`, so two paths can share one.
    `up` refuses a run whose folder something already has; `down` removes
    the run's own transcripts and their session folders, and nothing else.
  * The run's folder is new or empty at `up`, which records it in its
    run.json (the owner's alone: the pairing link is in it) before anything
    starts. `down` and `restart` touch nothing without that record.
  * Tiers: Haiku at low effort for workers, Sonnet at medium for the crown.

Everything is stopped by its own pid or socket, never by a process name.
"""

import argparse
import glob
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "../.."))
sys.path.insert(0, os.path.join(ROOT, "ci/rig"))
from wire import BoardPaths, Wire, WireError  # noqa: E402

PROJECT = os.environ.get("COMPOSE_PROJECT_NAME", "mesimon-phone-live")
PORT = os.environ.get("MESIMON_SANDBOX_PORT", "8454")
PUBLISH = os.environ.get("MESIMON_SANDBOX_PUBLISH", "1" + PORT)
RELAY_PUBLISH = os.environ.get("MESIMON_SANDBOX_RELAY_PUBLISH", "18443")
REAL_HOME = os.path.expanduser("~")
WORKER = {"id": "01K6PHONEWALKHAIKU0000000LW", "name": "haiku-low", "provider": "claude_code",
          "model": "haiku", "effort": "low"}
CROWN = {"id": "01K6PHONEWALKSONNET000000MD", "name": "sonnet-med", "provider": "claude_code",
         "model": "sonnet", "effort": "medium"}
TICKETS = [
    # (name, column, title, description)
    ("worker", "TODO", "Explain the server",
     "Read server.py and answer in at most four short sentences. Edit nothing."),
    ("crown", "TODO", "Run this board", "Keep this small board moving."),
]


def say(text):
    print(text, file=sys.stderr, flush=True)


def sandbox_env():
    env = dict(os.environ, COMPOSE_PROJECT_NAME=PROJECT, MESIMON_SANDBOX_PUBLISH=PUBLISH,
               MESIMON_SANDBOX_RELAY_PUBLISH=RELAY_PUBLISH,
               MESIMON_SANDBOX_COMPOSE_EXTRA=os.path.join(HERE, "live.compose.yaml"))
    return env


def compose(*args, capture=False, project=None):
    env = sandbox_env()
    if project:
        env["COMPOSE_PROJECT_NAME"] = project
    return subprocess.run([os.path.join(ROOT, "ci/sandbox.sh"), "compose", *args],
                          env=env, check=True, text=True, capture_output=capture).stdout


def relay_pin():
    for _ in range(60):
        if subprocess.run([os.path.join(ROOT, "ci/sandbox.sh"), "compose", "exec", "-T", "relay",
                           "test", "-f", "/var/lib/relay/tls/relay-cert.pem"],
                          env=sandbox_env(), capture_output=True).returncode == 0:
            break
        time.sleep(1)
    return compose("exec", "-T", "relay", "mesimon-relay", "certificate-pin", "--tls-cert",
                   "/var/lib/relay/tls/relay-cert.pem", capture=True).strip()


class Run:
    def __init__(self, d):
        self.dir = os.path.realpath(d)
        self.home = os.path.join(self.dir, "home")
        self.repo = os.path.join(self.dir, "repo")
        self.meta = os.path.join(self.dir, "run.json")
        # BoardPaths reads HOME for the state dir: the run's.
        old = os.environ.get("HOME")
        os.environ["HOME"] = self.home
        self.paths = BoardPaths(self.repo)
        os.environ["HOME"] = old

    def load(self):
        """The record `up` made of this run, or an exit: a folder without
        one, or with another run's (a copy), is not known to be a run's."""
        try:
            with open(self.meta) as f:
                data = json.load(f)
        except (OSError, ValueError) as e:
            sys.exit(f"live: left {self.dir}: no record that `up` made it ({e})")
        theirs = data.get("dir") if isinstance(data, dict) else None
        if theirs != self.dir or (data.get("repo"), data.get("home")) != (self.repo, self.home) \
                or not data.get("project"):
            sys.exit(f"live: left {self.dir}: its run.json is not this folder's, but of {theirs}")
        return data

    def save(self, data):
        # The pairing link is a credential while the run lives.
        with open(os.open(self.meta, os.O_WRONLY | os.O_CREAT, 0o600), "w") as f:
            os.fchmod(f.fileno(), 0o600)
            f.truncate()
            json.dump(data, f, indent=1)

    def wire(self, wait=5.0):
        return Wire(self.paths.orch_sock, client="phone-walk", connect_for=wait, timeout=30)

    def daemon_env(self):
        keep = ("USER", "LOGNAME", "PATH", "LANG", "LC_ALL", "LC_CTYPE", "TERM", "COLORTERM",
                "TMPDIR", "__CF_USER_TEXT_ENCODING", "SSH_AUTH_SOCK")
        env = {k: os.environ[k] for k in keep if k in os.environ}
        env.update(HOME=self.home, SHELL="/bin/sh", MESIMON_DETACHED="1",
                   MESIMON_NO_UPDATE_CHECK="1", MESIMON_NO_DAEMON_RESTART="1",
                   MESIMON_NOTIFY="off", MESIMON_SOUND="off",
                   MESIMON_CLAUDE_HOME=os.path.join(REAL_HOME, ".claude"))
        return env

    def lay(self):
        os.makedirs(self.home)
        shutil.copytree(os.path.join(ROOT, "assets/demo/project"), self.repo)
        path = os.environ.get("PATH", "/usr/bin:/bin")
        with open(os.path.join(self.home, ".profile"), "w") as f:
            # The panes' shell: the person's HOME, so Claude Code is signed
            # in as it always is. The daemon itself keeps the run's HOME.
            f.write(f"PATH='{path}'\nexport PATH\nHOME='{REAL_HOME}'\nexport HOME\n")
        with open(os.path.join(self.home, ".gitconfig"), "w") as f:
            f.write("[user]\n\tname = phone walk\n\temail = phone-walk@localhost\n"
                    "[init]\n\tdefaultBranch = main\n")
        state_root = os.path.join(self.home, ".local/state/mesimon")
        os.makedirs(state_root)
        with open(os.path.join(state_root, "welcomed"), "w") as f:
            f.write("skipped board phone-walk\n")
        env = dict(os.environ, HOME=self.home)
        for argv in (["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "shortlink"]):
            subprocess.run(["git", "-C", self.repo, *argv], check=True, env=env)

    def pin_binary(self):
        """A copy of this checkout's build, so a rebuild anywhere cannot
        change the run: the daemon execs it, and its hooks, gate and board
        tools exec the daemon's own binary (`hook_settings::mesimon_bin`)."""
        bin_ = os.path.join(self.dir, "bin", "mesimon")
        if not os.path.exists(bin_):
            os.makedirs(os.path.dirname(bin_), exist_ok=True)
            shutil.copy2(os.path.join(ROOT, "target/debug/mesimon"), bin_)
        return bin_

    def start_daemon(self):
        os.makedirs(self.paths.state_dir, mode=0o700, exist_ok=True)
        log = open(os.path.join(self.dir, "daemon.out"), "ab")
        bin_ = self.pin_binary()
        env = dict(self.daemon_env(), MESIMON_HOOK_BIN=bin_)
        p = subprocess.Popen([bin_, "daemon", "--repo", self.repo], stdin=subprocess.DEVNULL,
                             stdout=log, stderr=log, env=env,
                             start_new_session=True, cwd=self.repo)
        w = self.wire(wait=30)
        return p.pid, w

    def until(self, w, what, ready, failed=lambda s: None, wait=60.0):
        deadline = time.time() + wait
        while True:
            snap = w.snapshot()
            if ready(snap):
                return snap
            why = failed(snap)
            if why or time.time() > deadline:
                sys.exit(f"live: {what}: {why or 'timed out'}")
            time.sleep(0.25)


def remote(w, action):
    return w.request({"cmd": "mesophon", "action": {"action": action}})["info"]


def pair_link(w):
    info = remote(w, "pair")
    if not info.get("code"):
        sys.exit(f"live: no pairing code: {info.get('error') or info}")
    return f"{info['origin'].rstrip('/')}/#pair={info['code']}"


def up(args):
    d = args.dir or tempfile.mkdtemp(prefix="mesimon-phone-live-")
    os.makedirs(d, mode=0o700, exist_ok=True)
    run = Run(d)
    claimed = claim_project(run)
    if os.listdir(run.dir):
        sys.exit(f"live: {run.dir} is not empty, and `down` would delete all of it. "
                 "Pass another --dir.")
    os.chmod(run.dir, 0o700)
    # The record first: an `up` that dies below leaves a run `down` can take.
    data = {"dir": run.dir, "repo": run.repo, "home": run.home, "project": PROJECT,
            "rt_dir": run.paths.rt_dir, "state_dir": run.paths.state_dir,
            "claude_project": claimed, "started": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
    run.save(data)
    say(f"live: run folder {run.dir}")
    say("live: the sandbox relay (its own compose project)")
    compose("up", "-d", "relay")
    pin = relay_pin()
    run.lay()
    data["daemon_pid"], w = run.start_daemon()
    say(f"live: daemon pid {data['daemon_pid']}")
    run.save(data)
    # Setup answered as for one person on one repository; every ticket in
    # the checkout itself, so no worktree path waits on Claude Code's trust.
    w.request({"cmd": "apply_setup", "template": "kanban", "noun": "PR", "merge_into": "main",
               "workspace": "shared_checkout", "agent_tools": "full"})
    w.request({"cmd": "ignore_brief_offer"})
    w.request({"cmd": "gate_passed"})
    for tier in (WORKER, CROWN):
        w.save_tier("board", tier)
    w.set_default_tier("board", WORKER["id"])
    board = w.board()
    ids = {}
    for name, column, title, desc in TICKETS:
        tid = w.create_ticket(column, title, workspace="shared_checkout")
        ids[name] = tid
        w.write_note(tid, desc)
    w.request({"cmd": "set_ticket_tier", "id": ids["crown"], "tier": CROWN["id"]})
    w.request({"cmd": "set_ticket_tier", "id": ids["worker"], "tier": WORKER["id"]})
    data["tickets"] = ids
    data["columns"] = [c["name"] for c in board["columns"]]
    run.save(data)
    w.request({"cmd": "team_sign_in", "relay": f"localhost:{RELAY_PUBLISH} {pin}",
               "display_name": "phone walk"})
    run.until(w, "sign-in", lambda s: (s["team"].get("device") or {}).get("registered"),
              lambda s: not s["team"].get("busy") and s["team"].get("error"))
    if not remote(w, "status")["enabled"]:
        remote(w, "enable")
    # The shaper must hold the page's address first (run.sh starts it):
    # the daemon reaches Remote Control there too, retrying every 5 s.
    run.until(w, "Remote Control", lambda s: s["mesophon"]["connected"], wait=60)
    data["build"] = subprocess.run([run.pin_binary(), "--version"], capture_output=True,
                                   text=True).stdout.strip()
    data["pair"] = pair_link(w)
    run.save(data)
    print(json.dumps(data, indent=1))


def restart(args):
    """The run's daemon again, from its pinned binary."""
    run = Run(args.dir)
    data = run.load()
    try:
        run.wire(wait=1).request({"cmd": "shutdown"})
    except (OSError, WireError):
        pass
    pid = data.get("daemon_pid")
    for _ in range(100):
        if not pid or not alive(pid):
            break
        time.sleep(0.1)
    data["daemon_pid"], w = run.start_daemon()
    run.until(w, "Remote Control", lambda s: s["mesophon"]["connected"], wait=60)
    data["build"] = subprocess.run([run.pin_binary(), "--version"], capture_output=True,
                                   text=True).stdout.strip()
    run.save(data)
    print(json.dumps(data, indent=1))


def pair(args):
    run = Run(args.dir)
    print(pair_link(run.wire()))


def project_folder(run):
    """Claude Code's folder for the run's repository under ~/.claude/projects.
    The name is not the run's alone: `/`, `.` and `_` all become `-`, so
    `/x/walk_a/repo` and `/x/walk-a/repo` are one folder."""
    mangled = run.repo.replace("/", "-").replace(".", "-").replace("_", "-")
    return os.path.join(REAL_HOME, ".claude/projects", mangled)


def claim_project(run):
    """`up`, before anything starts: the run's Claude Code folder must not
    exist yet. One that does is another path's history under the same name
    (or a run never taken down), and `down` could not tell it from its own."""
    folder = project_folder(run)
    if os.path.lexists(folder):
        sys.exit(f"live: {folder} already exists: Claude Code keeps another folder's history "
                 f"under the name {run.repo} maps to. Pass another --dir.")
    return folder


def ours(path, run):
    """Whether a transcript is this run's: Claude Code writes the folder it
    ran in on its records (`cwd`), and every one that names a folder names
    the run's repository. A file that names none is not known to be ours."""
    folders = set()
    try:
        with open(path, errors="replace") as f:
            for line in f:
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                if isinstance(r, dict) and isinstance(r.get("cwd"), str):
                    folders.add(r["cwd"])
    except OSError:
        return False
    return bool(folders) and all(
        c == run.repo or c.startswith(run.repo + os.sep) for c in folders)


def transcripts(run):
    """The run's own transcripts in its Claude Code folder."""
    found = glob.glob(os.path.join(glob.escape(project_folder(run)), "*.jsonl"))
    return sorted(p for p in found if not os.path.islink(p) and ours(p, run))


def clean_project(run, data):
    """`down`: the run's transcripts and each one's session folder (its
    subagents and tool results), then the folder itself if that left it
    empty. Only for a run whose `up` claimed the folder; what cannot be
    shown to be the run's (another path's sessions, `memory/`) stays."""
    folder = project_folder(run)
    if not os.path.lexists(folder):
        return
    if data.get("claude_project") != folder or os.path.islink(folder):
        say(f"live: left {folder}: this run has no record of claiming it")
        return
    for path in transcripts(run):
        session = path[: -len(".jsonl")]
        if os.path.isdir(session) and not os.path.islink(session):
            shutil.rmtree(session, ignore_errors=True)
        try:
            os.remove(path)
        except OSError:
            pass
    try:
        os.rmdir(folder)
    except OSError:
        say(f"live: left {folder}: what remains there is not known to be this run's")


def tokens(args):
    """Each turn of each session: model, tokens in (fresh, cache write, cache
    read) and out, from the assistant records' usage, one count per message."""
    run = Run(args.dir)
    out = []
    for path in transcripts(run):
        turns, cur, seen = [], None, {}
        for line in open(path):
            try:
                r = json.loads(line)
            except ValueError:
                continue
            if r.get("type") == "user" and not r.get("isMeta") and isinstance(
                    (r.get("message") or {}).get("content"), str):
                cur = {"prompt": r["message"]["content"][:80], "messages": {}}
                turns.append(cur)
            elif r.get("type") == "assistant" and cur is not None:
                m = r.get("message") or {}
                if m.get("usage"):
                    cur["messages"][m.get("id")] = (m.get("model"), m["usage"])
        for t in turns:
            sums = {"in": 0, "cache_write": 0, "cache_read": 0, "out": 0}
            models = set()
            for model, u in t["messages"].values():
                models.add(model)
                sums["in"] += u.get("input_tokens", 0)
                sums["cache_write"] += u.get("cache_creation_input_tokens", 0)
                sums["cache_read"] += u.get("cache_read_input_tokens", 0)
                sums["out"] += u.get("output_tokens", 0)
            out.append({"session": os.path.basename(path)[:8], "prompt": t["prompt"],
                        "models": sorted(m for m in models if m), "calls": len(t["messages"]),
                        **sums})
    print(json.dumps(out, indent=1))


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except OSError:
        return False


def is_daemon(pid, run):
    """Whether `pid` is still the run's daemon, by the repository on its
    command line: the number of one that ended can be another process's."""
    words = subprocess.run(["ps", "-ww", "-o", "command=", "-p", str(pid)],
                           capture_output=True, text=True).stdout.strip()
    return words.endswith(f"daemon --repo {run.repo}")


def down(args):
    run = Run(args.dir)
    data = run.load()
    try:
        w = run.wire(wait=1)
        try:
            remote(w, "disable")
        except (WireError, KeyError, OSError):
            pass
        w.request({"cmd": "shutdown"})
    except (OSError, WireError):
        pass
    pid = data.get("daemon_pid")
    for _ in range(100):
        if not pid or not alive(pid):
            break
        time.sleep(0.1)
    if pid and alive(pid) and is_daemon(pid, run):
        os.kill(pid, signal.SIGTERM)
        say(f"live: daemon {pid} sent SIGTERM")
    if os.path.exists(run.paths.tmux_sock):
        subprocess.run(["tmux", "-S", run.paths.tmux_sock, "kill-server"], capture_output=True)
    shutil.rmtree(run.paths.rt_dir, ignore_errors=True)
    clean_project(run, data)
    if not args.keep_relay:
        compose("down", "-v", project=data["project"])
    shutil.rmtree(run.dir, ignore_errors=True)
    say(f"live: removed {run.dir}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("action", choices=["up", "restart", "pair", "tokens", "down"])
    ap.add_argument("--dir")
    ap.add_argument("--keep-relay", action="store_true", help="down: leave the sandbox relay up")
    args = ap.parse_args()
    if args.action != "up" and not args.dir:
        sys.exit("live: --dir names the run")
    {"up": up, "restart": restart, "pair": pair, "tokens": tokens, "down": down}[args.action](args)


if __name__ == "__main__":
    main()
