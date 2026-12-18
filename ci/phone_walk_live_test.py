"""Offline checks of ci/phone-walk/live.py's cleanup: no daemon, relay or model."""
import argparse
import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("phone_walk_live", HERE / "phone-walk/live.py")
live = importlib.util.module_from_spec(spec)
spec.loader.exec_module(live)


class Down(unittest.TestCase):
    def test_down_removes_the_claude_project_folder_of_a_run_named_with_underscores(self):
        with tempfile.TemporaryDirectory() as scratch:
            home = Path(scratch) / "home"
            run_dir = Path(scratch) / "mesimon-phone-live-a_b"
            (run_dir / "repo").mkdir(parents=True)
            run = live.Run(str(run_dir))
            mangled = run.repo.replace("/", "-").replace(".", "-").replace("_", "-")
            folder = home / ".claude/projects" / mangled
            (folder / "session/subagents").mkdir(parents=True)
            (folder / "session.jsonl").write_text("{}\n")
            (folder / "session/subagents/agent.jsonl").write_text("{}\n")
            neighbour = home / ".claude/projects/-elsewhere"
            neighbour.mkdir()
            with mock.patch.object(live, "REAL_HOME", str(home)), \
                    mock.patch.object(live.Run, "wire", side_effect=OSError("no daemon")):
                live.down(argparse.Namespace(dir=str(run_dir), keep_relay=True))
            self.assertFalse(folder.exists())
            self.assertTrue(neighbour.is_dir())
            self.assertFalse(run_dir.exists())


if __name__ == "__main__":
    unittest.main()
