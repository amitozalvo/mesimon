"""Offline checks of ci/phone-walk/live.py's cleanup: no daemon, relay or model."""
import argparse
import importlib.util
import json
from pathlib import Path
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
            run.save({"dir": run.dir, "claude_project": str(folder)})
        return run, folder

    def down(self, run):
        live.down(argparse.Namespace(dir=run.dir, keep_relay=True))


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
        """No run.json, or one from before the claim: nothing under
        ~/.claude is known to be the run's, a session naming its path too."""
        for name, meta in (("no-meta", None), ("old-meta", {"dir": "x"})):
            with self.subTest(name):
                run, folder = self.run_at(name, claimed=False)
                if meta is not None:
                    run.save(meta)
                session(folder, "session", run.repo)
                self.down(run)
                self.assertTrue((folder / "session.jsonl").is_file())
                self.assertTrue((folder / "session/subagents/agent.jsonl").is_file())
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

    def test_a_free_claude_folder_is_claimed_by_name(self):
        run, folder = self.run_at("walk_b", claimed=False)
        self.assertEqual(live.claim_project(run), str(folder))


if __name__ == "__main__":
    unittest.main()
