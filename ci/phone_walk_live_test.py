"""Offline checks of ci/phone-walk/live.py's cleanup: no daemon, relay or model."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("phone_walk_live", HERE / "phone-walk/live.py")
live = importlib.util.module_from_spec(spec)
spec.loader.exec_module(live)


def mangled(repo):
    return str(repo).replace("/", "-").replace(".", "-").replace("_", "-")


def session(folder, name, cwd):
    """One Claude Code session as it lies on disk: its transcript, naming the
    folder it ran in, and its own folder of subagent transcripts."""
    (folder / name / "subagents").mkdir(parents=True)
    (folder / f"{name}.jsonl").write_text(
        json.dumps({"type": "user", "cwd": str(cwd), "sessionId": name}) + "\n")
    (folder / name / "subagents/agent.jsonl").write_text("{}\n")


class Scratch(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.home = self.root / "home"
        for patch in (mock.patch.object(live, "REAL_HOME", str(self.home)),
                      mock.patch.object(live.Run, "wire", side_effect=OSError("no daemon"))):
            patch.start()
            self.addCleanup(patch.stop)

    def run_at(self, name, claimed=True):
        """A run's folder as `up` leaves it, its Claude Code folder claimed or not."""
        run_dir = self.root / name
        (run_dir / "repo").mkdir(parents=True)
        run = live.Run(str(run_dir))
        folder = self.home / ".claude/projects" / mangled(run.repo)
        if claimed:
            run.save(self.meta(run, claude_project=str(folder)))
        return run, folder

    def meta(self, run, **more):
        return {"dir": run.dir, "repo": run.repo, "home": run.home, "project": "walk-test", **more}

    def down(self, run, keep_relay=True):
        live.down(argparse.Namespace(dir=run.dir, keep_relay=keep_relay))

    def refused(self, run):
        """`down` on a folder it cannot show to be a run's: nothing is
        asked of a daemon, tmux, Compose or the disk."""
        with mock.patch.object(live.Run, "wire", side_effect=AssertionError("daemon")), \
                mock.patch.object(live.subprocess, "run", side_effect=AssertionError("command")), \
                mock.patch.object(live.os, "kill", side_effect=AssertionError("signal")), \
                mock.patch.object(live.shutil, "rmtree", side_effect=AssertionError("delete")), \
                self.assertRaises(SystemExit) as refused:
            self.down(run, keep_relay=False)
        self.assertTrue(Path(run.repo).is_dir())
        return str(refused.exception)


class Down(Scratch):
    def test_down_removes_the_claude_project_folder_of_a_run_named_with_underscores(self):
        run, folder = self.run_at("mesimon-phone-live-a_b")
        session(folder, "session", run.repo)
        neighbour = self.home / ".claude/projects/-elsewhere"
        neighbour.mkdir()
        self.down(run)
        self.assertFalse(folder.exists())
        self.assertTrue(neighbour.is_dir())
        self.assertFalse(Path(run.dir).exists())

    def test_down_keeps_the_history_of_another_folder_that_shares_the_name(self):
        """`walk_a/repo` and `walk-a/repo` are one Claude Code folder: the
        run's own session goes, the other project's sessions and memory stay."""
        run, folder = self.run_at("walk_a")
        other = self.root / "walk-a/repo"
        self.assertEqual(mangled(other), mangled(run.repo))
        session(folder, "ours", run.repo)
        session(folder, "sibling", other)
        (folder / "memory").mkdir()
        (folder / "memory/MEMORY.md").write_text("theirs\n")
        self.down(run)
        self.assertFalse((folder / "ours.jsonl").exists())
        self.assertFalse((folder / "ours").exists())
        self.assertTrue((folder / "sibling.jsonl").is_file())
        self.assertTrue((folder / "sibling/subagents/agent.jsonl").is_file())
        self.assertEqual((folder / "memory/MEMORY.md").read_text(), "theirs\n")
        self.assertFalse(Path(run.dir).exists())

    def test_down_leaves_a_folder_the_run_never_claimed(self):
        """A run.json from before the claim: nothing under ~/.claude is
        known to be the run's, a session naming its path too."""
        run, folder = self.run_at("old-meta", claimed=False)
        run.save(self.meta(run))
        session(folder, "session", run.repo)
        self.down(run)
        self.assertTrue((folder / "session.jsonl").is_file())
        self.assertTrue((folder / "session/subagents/agent.jsonl").is_file())
        self.assertFalse(Path(run.dir).exists())

    def test_down_leaves_a_folder_no_run_was_made_in(self):
        run, _ = self.run_at("someones", claimed=False)
        self.assertIn(run.dir, self.refused(run))
        for name, text in (("torn", "{"), ("list", "[]"), ("empty", "{}")):
            with self.subTest(name):
                Path(run.meta).write_text(text)
                self.refused(run)

    def test_down_leaves_a_folder_holding_another_runs_record(self):
        """`run.sh live` keeps a copy of the run's JSON beside its shots, and
        a run's folder can be copied: neither is the run."""
        theirs, _ = self.run_at("run")
        results, _ = self.run_at("results", claimed=False)
        Path(results.meta).write_text(Path(theirs.meta).read_text())
        self.assertIn(theirs.dir, self.refused(results))
        self.assertTrue(Path(theirs.meta).is_file())

    def test_down_takes_the_relay_of_the_runs_own_compose_project(self):
        """Its volumes go with it, so the project is the one `up` recorded,
        never what COMPOSE_PROJECT_NAME says at `down`."""
        run, _ = self.run_at("relay")
        with mock.patch.object(live, "PROJECT", "someone-elses"), \
                mock.patch.object(live.subprocess, "run") as ran:
            self.down(run, keep_relay=False)
        self.assertEqual(ran.call_args.args[0][1:], ["compose", "down", "-v"])
        self.assertEqual(ran.call_args.kwargs["env"]["COMPOSE_PROJECT_NAME"], "walk-test")
        self.assertFalse(Path(run.dir).exists())

    def test_down_signals_the_runs_daemon_and_no_later_process_of_its_pid(self):
        def process(*argv):
            p = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)", *argv])
            self.addCleanup(p.wait)
            self.addCleanup(p.kill)
            return p
        for name, own in (("daemon", True), ("reused", False)):
            with self.subTest(name):
                run, folder = self.run_at(name)
                p = process("daemon", "--repo", run.repo if own else run.repo + "-other")
                run.save(self.meta(run, claude_project=str(folder), daemon_pid=p.pid))
                with mock.patch.object(live.time, "sleep"), mock.patch.object(live, "say"):
                    self.down(run)
                if own:
                    self.assertEqual(p.wait(10), -live.signal.SIGTERM)
                else:
                    self.assertIsNone(p.poll())
                self.assertFalse(Path(run.dir).exists())

    def test_a_transcript_naming_no_folder_or_another_is_not_the_runs(self):
        run, folder = self.run_at("plain")
        session(folder, "ours", run.repo)
        session(folder, "nested", Path(run.repo) / "src")
        session(folder, "prefix", run.repo + "-other")
        (folder / "bare.jsonl").write_text("{}\nnot json\n")
        self.assertEqual([Path(p).name for p in live.transcripts(run)],
                         ["nested.jsonl", "ours.jsonl"])


class Up(Scratch):
    def test_up_refuses_a_run_whose_claude_folder_is_occupied_before_anything_starts(self):
        run, folder = self.run_at("walk_a", claimed=False)
        session(folder, "sibling", self.root / "walk-a/repo")
        with mock.patch.object(live, "compose", side_effect=AssertionError("started")), \
                mock.patch.object(live, "say"), self.assertRaises(SystemExit) as refused:
            live.up(argparse.Namespace(dir=run.dir))
        self.assertIn(str(folder), str(refused.exception))
        self.assertFalse(Path(run.home).exists())
        self.assertFalse(Path(run.meta).exists())

    def test_up_refuses_a_folder_with_something_in_it(self):
        """`down` deletes the run's folder whole, so nothing else may be in it."""
        theirs = self.root / "theirs"
        theirs.mkdir()
        (theirs / "notes.txt").write_text("mine\n")
        with mock.patch.object(live, "compose", side_effect=AssertionError("started")), \
                mock.patch.object(live, "say"), self.assertRaises(SystemExit):
            live.up(argparse.Namespace(dir=str(theirs)))
        self.assertEqual([p.name for p in theirs.iterdir()], ["notes.txt"])

    def test_an_up_that_dies_starting_leaves_a_run_down_can_take(self):
        """The record is written before anything starts, for its owner alone."""
        umask = os.umask(0o022)
        self.addCleanup(os.umask, umask)
        for name, made in (("fresh", False), ("made", True)):
            with self.subTest(name):
                run = live.Run(str(self.root / name))
                if made:
                    os.mkdir(run.dir)
                with mock.patch.object(live, "compose", side_effect=RuntimeError("no docker")), \
                        mock.patch.object(live, "say"), self.assertRaises(RuntimeError):
                    live.up(argparse.Namespace(dir=run.dir))
                self.assertEqual(os.stat(run.dir).st_mode & 0o777, 0o700)
                self.assertEqual(os.stat(run.meta).st_mode & 0o777, 0o600)
                self.assertEqual(run.load()["dir"], run.dir)
                self.down(run)
                self.assertFalse(Path(run.dir).exists())

    def test_a_record_others_could_read_is_closed_when_the_link_is_written(self):
        run, _ = self.run_at("open")
        os.chmod(run.meta, 0o644)
        run.save(self.meta(run, pair="http://localhost/#pair=x"))
        self.assertEqual(os.stat(run.meta).st_mode & 0o777, 0o600)
        self.assertEqual(run.load()["pair"], "http://localhost/#pair=x")

    def test_a_free_claude_folder_is_claimed_by_name(self):
        run, folder = self.run_at("walk_b", claimed=False)
        self.assertEqual(live.claim_project(run), str(folder))


if __name__ == "__main__":
    unittest.main()
