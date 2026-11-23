"""The demo's machine preferences, lesson markers, pane keys and visible receipts."""
import json
import os
from pathlib import Path
import stat
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

import scripted_agent
import testboard


class MachineLessons(unittest.TestCase):
    def test_only_the_two_machine_files_are_copied_read_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            person, copy = Path(tmp, "person"), Path(tmp, "copy")
            person.mkdir()
            copy.mkdir()
            files = {"prefs.json": b'{"enter_opens_ticket_page":true}', "welcomed": b"seen"}
            for name, data in files.items():
                (person / name).write_bytes(data)
            (person / "unrelated").write_text("unused")
            board = person / ("a" * 16)
            board.mkdir()
            (board / "gate-passed").touch()
            before = {name: (person / name).stat() for name in files}
            names, passed = testboard.machine_lessons(copy, person)
            self.assertCountEqual(names, files)
            self.assertTrue(passed)
            self.assertCountEqual(os.listdir(copy), files)
            for name, data in files.items():
                self.assertEqual((copy / name).read_bytes(), data)
                self.assertEqual(stat.S_IMODE((copy / name).stat().st_mode), 0o444)
                self.assertNotEqual((copy / name).stat().st_ino, before[name].st_ino)
                self.assertEqual((person / name).stat().st_mode, before[name].st_mode)
                self.assertEqual((person / name).stat().st_mtime_ns, before[name].st_mtime_ns)
                self.assertEqual((person / name).read_bytes(), data)

    def test_only_a_personal_board_counts_as_having_passed_the_lesson(self):
        with tempfile.TemporaryDirectory() as tmp:
            root, dest = Path(tmp, "state"), Path(tmp, "copy")
            dest.mkdir()
            (root / "cache").mkdir(parents=True)
            (root / "cache/gate-passed").touch()
            _, passed = testboard.machine_lessons(dest, root)
            self.assertFalse(passed)

    def test_check_and_interactive_launch_choose_their_own_preference_roads(self):
        # Stop at the first git command. Everything up to here is the real CLI and layout.
        with tempfile.TemporaryDirectory() as tmp:
            for flags, copies in [(["--check"], 0), ([], 1)]:
                with self.subTest(flags=flags), patch.dict(os.environ, HOME=tmp), \
                        patch.object(testboard, "machine_lessons", return_value=None) as read, \
                        patch.object(testboard.TestBoard, "git", side_effect=RuntimeError("stop before git")), \
                        patch.object(testboard.signal, "signal"), patch.object(testboard, "say"):
                    self.assertEqual(testboard.main(["hands-that-stay", "--bin", sys.executable, *flags]), 1)
                    self.assertEqual(read.call_count, copies)
                    if copies:
                        self.assertEqual(Path(read.call_args.args[1]), Path(tmp, ".local/state/mesimon"))

    def test_daemon_runtime_files_belong_to_the_demo_temp_directory(self):
        # Stub spawn and stop at connect. Check the actual daemon launch layout without opening a board.
        class BeforeConnect(Exception):
            pass

        board = testboard.TestBoard({}, sys.executable)
        board.isolated = True
        try:
            with patch.object(board, "git"), patch.object(testboard.subprocess, "Popen"), \
                    patch.object(board, "wire", side_effect=BeforeConnect):
                with self.assertRaises(BeforeConnect):
                    board.lay()
            runtime = Path(board.paths.rt_dir).resolve()
            self.assertTrue(runtime.is_relative_to(Path(board.tmp)), "socket and lock directory outside the demo")
        finally:
            # lay stopped before the daemon: only our own fresh directory exists.
            testboard.shutil.rmtree(board.tmp)


class DemoWords(unittest.TestCase):
    def test_start_here_uses_the_bound_keys_and_prefers_the_layout_independent_one(self):
        listing = "bind-key -T root C-] detach-client\nbind-key -T root C-5 detach-client\n"
        with patch.object(testboard.subprocess, "run", return_value=Mock(returncode=0, stdout=listing)):
            leave = testboard.leave_keys("tmux", "demo.sock")
        self.assertEqual(leave, "ctrl+5 (or ctrl+])")
        self.assertEqual(testboard.start_here_text({"start_here": ["Leave with {leave}"]}, leave),
                         "1. Leave with ctrl+5 (or ctrl+])\n")

    def test_a_plain_raise_and_its_replay_print_the_promised_lines(self):
        agent = object.__new__(scripted_agent.Agent)
        agent.calls, agent.hook, agent.pane = 0, Mock(), Mock()
        receipt = json.dumps({"status": "already_open", "id": "hand-a", "open_count": 3})
        agent.rpc = Mock(return_value={"result": {"content": [{"text": receipt}]}})
        agent.call("raise_hand", {"reason": "Ready?"}, False)
        self.assertEqual([c.args[0] for c in agent.pane.say.call_args_list], ["raised: Ready?"])
        agent.pane.reset_mock()
        agent.call("raise_hand", {"reason": "Ready?"}, True)
        lines = [c.args[0] for c in agent.pane.say.call_args_list]
        self.assertEqual(len(lines), 2)
        self.assertIn("raise_hand", lines[0])
        self.assertIn("status already_open ∙ id hand-a ∙ 3 open", lines[1])

    def test_a_receipt_without_status_is_printed_whole(self):
        raw = '{"id":"historical","reason":"Saved?"}'
        self.assertEqual(scripted_agent.receipt_words(raw), raw)


if __name__ == "__main__":
    unittest.main()
