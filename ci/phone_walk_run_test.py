"""Offline checks of ci/phone-walk/run.sh: curl, python3 and node are stubs
on PATH, so no shaper, sandbox, daemon or browser starts."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
STUBS = {
    # A healthy shaper: its control port answers.
    "curl": "exit 0\n",
    # live.py up: the run's JSON on stdout.
    "python3": "echo '{\"dir\": \"/run\"}'\n",
    "node": "echo \"$@\" >> \"$STUB_LOG\"\n",
}


class Live(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        # run.sh finds its checkout from its own path.
        script = self.root / "ci/phone-walk/run.sh"
        script.parent.mkdir(parents=True)
        shutil.copy(HERE / "phone-walk/run.sh", script)
        (self.root / "web/mesophon/node_modules/playwright").mkdir(parents=True)
        self.script = script
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name, body in STUBS.items():
            stub = self.bin / name
            stub.write_text("#!/bin/sh\n" + body)
            stub.chmod(0o755)
        self.log = self.root / "node.log"

    def live(self, out):
        env = {"PATH": f"{self.bin}:/usr/bin:/bin", "PHONE_WALK_OUT": str(out),
               "STUB_LOG": str(self.log), "HOME": str(self.root)}
        return subprocess.run(["bash", str(self.script), "live"], env=env,
                              capture_output=True, text=True, timeout=30)

    def modes(self, out):
        """The folder's and its run.json's: the pairing link is in there."""
        return tuple(p.stat().st_mode & 0o777 for p in (out, out / "run.json"))

    def drove(self):
        return self.log.exists() and "drive.mjs" in self.log.read_text()

    def test_live_reaches_the_phone_with_a_shaper_already_up_and_no_run_folder_yet(self):
        out = self.root / "target/phone-walk/fresh"
        done = self.live(out)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual((out / "run.json").read_text(), '{"dir": "/run"}\n')
        self.assertTrue(self.drove(), "drive.mjs never ran")
        self.assertIn(f"--out {out}", self.log.read_text())
        self.assertEqual(self.modes(out), (0o700, 0o600))

    def test_live_reaches_the_phone_with_a_run_folder_already_there(self):
        out = self.root / "target/phone-walk/there"
        out.mkdir(parents=True)
        (out / "run.json").write_text("an earlier run's, open to all")
        out.chmod(0o755)
        (out / "run.json").chmod(0o644)
        done = self.live(out)
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertTrue(self.drove(), "drive.mjs never ran")
        self.assertEqual((out / "run.json").read_text(), '{"dir": "/run"}\n')
        self.assertEqual(self.modes(out), (0o700, 0o600))


if __name__ == "__main__":
    unittest.main()
