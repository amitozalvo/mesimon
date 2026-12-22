"""Build T-2017 comparison binaries from one committed, isolated source export."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
WORDS = Path(__file__).with_name("story_words.json")
BASE = "1fbd612d856a41bd2b1aab1ffb30f8bb644f9f1e"


def wording(source, arm):
    if arm == "A":
        return source
    words = json.loads(WORDS.read_text())
    start = source.index('"description": "', source.index('"name": "write_note"')) + len('"description": ')
    end = source.index('",', start) + 1
    source = source[:start] + json.dumps(words["write_note"]) + source[end:]
    start = source.index('"', source.index("pub const SUMMARY_ABOUT:"))
    end = source.index('";', start) + 1
    source = source[:start] + json.dumps(words["about"], ensure_ascii=False) + source[end:]
    if arm == "C":
        end = source.index('";', source.index("pub const CROWN_ROLE:"))
        source = source[:end] + " " + words["role"] + source[end:]
    return source


def build():
    parent = ROOT / "target/rig"
    parent.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="story-", dir=parent))
    print(out, flush=True)
    repo = out / "source"
    repo.mkdir()
    commit = subprocess.check_output(["git", "rev-parse", BASE], cwd=ROOT, text=True).strip()
    with subprocess.Popen(["git", "archive", commit], cwd=ROOT, stdout=subprocess.PIPE) as export:
        subprocess.run(["tar", "-xf", "-"], cwd=repo, stdin=export.stdout, check=True)
    if export.returncode:
        raise RuntimeError("source export failed")
    core = repo / "crates/mesimon-core/src"
    summary = core / "summary.rs"
    switch = "pub const CURRENT: Self = Self::Off;"
    if summary.read_text().count(switch) != 1:
        raise RuntimeError("expected the pre-activation classifier")
    summary.write_text(summary.read_text().replace(switch, switch.replace("Off", "On")))
    mcp = core / "mcp.rs"
    source = mcp.read_text()
    manifest = dict(base=commit, words=json.loads(WORDS.read_text()), arms={})
    for arm in "ABC":
        mcp.write_text(wording(source, arm))
        target = out / "build"
        subprocess.run(["cargo", "build", "--locked", "--target-dir", str(target),
                        "-p", "mesimon", "--bin", "mesimon"], cwd=repo, check=True)
        directory = out / arm
        directory.mkdir()
        binary = directory / "mesimon"
        shutil.copy2(target / "debug/mesimon", binary)
        shutil.copy2(mcp, directory)
        manifest["arms"][arm] = hashlib.sha256(binary.read_bytes()).hexdigest()
        (out / "arms.json").write_text(json.dumps(manifest, indent=2) + "\n")


if __name__ == "__main__":
    build()
