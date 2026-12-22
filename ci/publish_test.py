"""Offline checks for the publishing entry points. Run python3 -B ci/publish_test.py."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

CI = Path(__file__).resolve().parent
TOKEN = "publish-fixture-only"


class Publishing(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.ci = self.root / "ci"
        self.ci.mkdir()
        for name in ("publish-lib.sh", "publish-file.sh", "release.sh", "release-lib.sh",
                     "release-channel.sh", "site.sh", "releases-readme.md"):
            shutil.copy(CI / name, self.ci)
        for name in ("Cargo.toml", "site", "assets", "web", "README.md", "docs", "install.sh"):
            (self.root / name).symlink_to(CI.parent / name)
        self.config = self.root / ".config/mesimon/release.env"
        self.config.parent.mkdir(parents=True)
        self.env = dict(HOME=str(self.root), TMPDIR=str(self.root), PATH=f"{self.root}:{os.environ['PATH']}",
                        GIT_CONFIG_NOSYSTEM="1", GIT_ALLOW_PROTOCOL="file")
        self.stub("uname", 'if [ "$1" = -sm ]; then echo "Darwin arm64"; else echo Darwin; fi')
        self.stub("caffeinate", """
            [ "$1" = -is ] && [ "$MESIMON_PUBLISH_AWAKE" = 1 ] || exit 2
            echo wrapped >> "$HOME/awake"
            shift
            exec "$@"
        """)
        self.stub("gh", """
            [ "$GH_TOKEN" = publish-fixture-only ]
            [ "$MESIMON_DEPLOY_KEYCHAIN" = optional ]
            case "$*" in
              "api user --silent") echo checked >> "$HOME/gh-calls" ;;
              "api repos/test/repo/contents/file --jq .sha") git hash-object "$HOME/source" ;;
              "api repos/"*"/git/trees/HEAD?recursive=1 "*) echo "fixture tree stop" >&2; exit 4 ;;
              *) exit 3 ;;
            esac
        """)
        (self.root / "source").write_text("unchanged")
        self.config.write_text(f"export GH_TOKEN={TOKEN}\nMESIMON_DEPLOY_KEYCHAIN=optional\n")
        self.config.chmod(0o600)

    def stub(self, name, script):
        path = self.root / name
        path.write_text("#!/bin/bash\nset -eu\n" + script + "\n")
        path.chmod(0o700)

    def command(self, *args, ok=True):
        result = subprocess.run(args, cwd=self.root, env=self.env, text=True, timeout=15,
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.assertNotIn(TOKEN, result.stdout)
        self.assertEqual(result.returncode == 0, ok, result.stdout)
        return result.stdout

    def library(self, script, **kwargs):
        self.stub("driver", f'. "{CI}/publish-lib.sh"\npublish_init "$PWD" "$@"\n' + script)
        return self.command("./driver", **kwargs)

    def test_syntax(self):
        for name in ("publish-lib.sh", "release.sh", "site.sh", "publish-file.sh"):
            self.command("bash", "-n", CI / name)
            if sys.platform == "darwin":  # These entry points use Bash arrays and here strings.
                self.command("sh", "-n", CI / name)

    def test_refuse_before_sourcing(self):
        self.config.write_text('touch "$HOME/sourced"\n')
        for mode in (0o640, 0o604, 0o700, 0o400):
            self.config.chmod(mode)
            for args in (("release.sh", "--dry-run"), ("site.sh",),
                         ("publish-file.sh", "test/repo", "source", "file", "message")):
                out = self.command(self.ci / args[0], *args[1:], ok=False)
                self.assertIn("0600", out)
                self.assertFalse((self.root / "sourced").exists())

    def test_gh_and_nested_publish(self):
        out = self.library(f'''publish_check_gh
            "{self.ci}/publish-file.sh" test/repo source file "message with spaces"
        ''')
        self.assertIn("unchanged", out)
        self.assertEqual((self.root / "gh-calls").read_text(), "checked\n")
        self.assertEqual((self.root / "awake").read_text(), "wrapped\n")

    def test_site_publish_stops_at_stubbed_tree_read(self):
        self.stub("jq", "exit 1")
        out = self.command("ci/site.sh", "--publish", ok=False)
        self.assertIn("built dist/site", out)
        self.assertIn("fixture tree stop", out)

    def test_git_askpass(self):
        # Real credential plumbing, with a configured helper that must never run.
        (self.root / ".gitconfig").write_text(
            '[credential]\n    username = old-user\n    helper = "!touch $HOME/consulted"\n')
        self.library("""
            export -n GH_TOKEN
            [ "$(publish_git ls-remote --get-url git@github.com:test/repo)" = https://github.com/test/repo ]
            answer=$(printf 'protocol=https\\nhost=github.com\\n\\n' | publish_git credential fill)
            grep -qx 'username=x-access-token' <<<"$answer"
            grep -qx "password=$GH_TOKEN" <<<"$answer"
            if printf 'protocol=https\\nhost=github.com.invalid\\n\\n' | publish_git credential fill; then
                exit 1
            fi
            [ -z "${GIT_ASKPASS:-}" ]
        """)
        self.assertFalse((self.root / "consulted").exists())
        self.assertNotIn(TOKEN, (self.root / ".gitconfig").read_text())

    def test_release_scopes_and_cleans_askpass_on_failure(self):
        self.stub("cargo", "exit 1")
        self.stub("git", """
            case " $* " in
              *" ls-remote "*)
                [ "$GIT_TERMINAL_PROMPT" = 0 ]
                [ "$GH_TOKEN" = publish-fixture-only ]
                [ "$(ls -ld "$GIT_ASKPASS" | cut -c1-10)" = -rwx------ ]
                ! grep -q "$GH_TOKEN" "$GIT_ASKPASS" || exit 1
                echo "$GIT_ASKPASS" > "$HOME/helper"
                exit 1 ;;
              *) [ -z "${GH_TOKEN:-}" ] && [ -z "${GIT_ASKPASS:-}" ] || exit 1 ;;
            esac
        """)
        out = self.command(self.ci / "release.sh", "--dry-run", ok=False)
        self.assertIn("is not on origin", out)
        self.assertFalse(Path((self.root / "helper").read_text().strip()).exists())

    def test_unconfigured(self):
        self.config.unlink()
        self.stub("uname", "echo Linux")
        self.stub("git", '[ "$*" = "ls-remote origin" ] && [ -z "${GIT_ASKPASS:-}" ]')
        self.library("publish_git ls-remote origin")
        self.assertFalse((self.root / "awake").exists())

    @unittest.skipUnless(shutil.which("gh"), "GitHub CLI unavailable")
    def test_installed_gh_reads_fixture_token_offline(self):
        self.env["REAL_GH"] = shutil.which("gh")
        self.library('[ "$("$REAL_GH" auth token --hostname github.com)" = "$GH_TOKEN" ]')


if __name__ == "__main__":
    unittest.main()
