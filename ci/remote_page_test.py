"""The Remote Control page's recipe and checker. Run python3 -B ci/remote_page_test.py.

The checker runs as a person runs it (`python3 -I`), against a relay stand-in on
loopback that writes its answers byte by byte, so each failure is on the wire.
No network and no Docker: the real build is `ci/build-remote-page.sh HEAD out`.
"""
import hashlib
import http.server
import io
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest

CI = Path(__file__).resolve().parent
ROOT = CI.parent
CHECK = CI / "check-remote-page.py"
CSP = (b"default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; "
       b"style-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'")
PAGE = {
    "index.html": (b"<!doctype html>\n", b"text/html"),
    "app.js": (b"import './pkg/mesimon_web.js';\n", b"text/javascript"),
    "sw.js": (b"const PAGE = [];\n", b"text/javascript"),
    "style.css": (b"body {}\n", b"text/css"),
    "manifest.webmanifest": (b"{}\n", b"application/manifest+json"),
    "fonts/OFL.txt": (b"licence\n", b"text/plain"),
    "fonts/plex.woff2": (b"wOF2\0\r\n\r\n", b"font/woff2"),
    "icons/icon-192.png": (b"\x89PNG\r\n", b"image/png"),
    "pkg/mesimon_web.d.ts": (b"export {};\n", b"video/vnd.dlna.mpeg-tts"),
    "pkg/mesimon_web_bg.wasm": (b"\0asm" + bytes(range(256)) * 400, b"application/wasm"),
    "vendor/LICENSE-htm": (b"licence\n", b"application/octet-stream"),
    "vendor/README.md": (b"# vendor\n", b"text/markdown"),
}


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def manifest(files):
    return "".join("%s  %s\n" % (sha256(files[name]), name) for name in sorted(files)).encode()


class Relay:
    """Serves PAGE as the relay does. `change(path, headers, body, request)` may
    edit the header list or return whole bytes to send instead."""

    def __init__(self, change=None, files=None):
        self.files = files or {name: body for name, (body, _) in PAGE.items()}
        self.change = change or (lambda *_: None)
        self.requests = []
        self.socket = socket.create_server(("127.0.0.1", 0), backlog=64)
        self.origin = "http://127.0.0.1:%d" % self.socket.getsockname()[1]
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            try:
                peer, _ = self.socket.accept()
            except OSError:
                return
            threading.Thread(target=self.answer, args=(peer,), daemon=True).start()

    def answer(self, peer):
        with peer:
            data = b""
            while b"\r\n\r\n" not in data:
                got = peer.recv(65536)
                if not got:
                    return
                data += got
            self.requests.append(data)
            path = data.split(b" ")[1].decode()[1:]
            name = path or "index.html"
            if name not in self.files:
                peer.sendall(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n")
                return
            body = self.files[name]
            headers = [
                (b"content-type", PAGE[name][1]), (b"accept-ranges", b"bytes"),
                (b"last-modified", b"Fri, 25 Dec 2026 20:53:13 GMT"),
                (b"content-length", str(len(body)).encode()), (b"cache-control", b"no-cache"),
                (b"content-security-policy", CSP), (b"connection", b"close"),
                (b"date", b"Sat, 26 Dec 2026 11:51:25 GMT"),
            ]
            whole = self.change(path, headers, body, data)
            peer.sendall(whole if whole is not None else wire(headers, body))

    def close(self):
        self.socket.close()


def wire(headers, body, status=b"200 OK"):
    return b"HTTP/1.1 " + status + b"\r\n" + b"".join(k + b": " + v + b"\r\n" for k, v in headers) + b"\r\n" + body


def put(headers, name, value):
    headers[:] = [(k, v) for k, v in headers if k != name] + [(name, value)]


class Fixture(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dir = Path(temp.name).resolve()
        self.env = dict(os.environ, HOME=str(self.dir), GIT_CONFIG_NOSYSTEM="1", TMPDIR=str(self.dir),
                        GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.invalid",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.invalid")
        for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
            self.env.pop(name, None)

    def git(self, repo, *args):
        return subprocess.run(["git", "-C", str(repo), *args], env=self.env, check=True,
                              capture_output=True, text=True).stdout.strip()

    def repo(self, files):
        repo = self.dir / "source"
        for name, text in files.items():
            (repo / name).parent.mkdir(parents=True, exist_ok=True)
            (repo / name).write_text(text)
        self.git(self.dir, "init", "-q", "source")
        return repo, self.commit(repo)

    def commit(self, repo):
        self.git(repo, "add", "-A")
        self.git(repo, "commit", "-q", "--allow-empty", "-m", "fixture")
        return self.git(repo, "rev-parse", "HEAD")


class Checker(Fixture):
    def setUp(self):
        super().setUp()
        self.checker = CHECK
        self.index = self.dir / "index"
        self.index.mkdir()
        (self.index / "published.tsv").write_text("when\troot\tcommit\ttag\n")
        self.source, self.at = self.repo({"README.md": "source\n"})
        self.root = self.publish({name: body for name, (body, _) in PAGE.items()}, self.at)

    def publish(self, files, commit):
        data = manifest(files)
        root = sha256(data)
        (self.index / (root + ".sha256")).write_bytes(data)
        with open(self.index / "published.tsv", "a") as rows:
            rows.write("2026-12-26T12:00:00Z\t%s\t%s\tremote-page-%s\n" % (root, commit, root[:16]))
        self.git(self.source, "tag", "remote-page-" + root[:16], commit)
        return root

    def check(self, *args, change=None, files=None, records=True):
        relay = Relay(change, files)
        self.addCleanup(relay.close)
        self.relay = relay
        where = ["--index", str(self.index), "--source", str(self.source)] if records else []
        return subprocess.run([sys.executable, "-I", str(self.checker), relay.origin, *where, *args],
                              env=self.env, capture_output=True, text=True, timeout=90)

    def refused(self, code, *words, **kwargs):
        ran = self.check(*kwargs.pop("args", ()), **kwargs)
        self.assertEqual(ran.returncode, code, ran.stdout + ran.stderr)
        self.assertIn("MISMATCH" if code == 1 else "INCOMPLETE", ran.stderr)
        for word in words:
            self.assertIn(word, ran.stderr)
        # A check that did not match never prints the claim.
        self.assertNotIn("match the published fingerprint", ran.stdout)
        return ran

    def on(self, name, edit):
        """Refuse a change to one file's headers alone."""
        def change(path, headers, body, request):
            if path == name:
                return edit(headers, body)
        return change

    # --- a match ---

    def test_the_published_page_matches(self):
        ran = self.check()
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn(self.root, ran.stdout)
        self.assertIn("You can independently rebuild it from commit %s." % self.at, ran.stdout)
        self.assertIn("The check cannot tell what your phone ran", ran.stdout)
        self.assertNotIn("older", ran.stdout)
        asked = sorted(request.split(b" ")[1].decode() for request in self.relay.requests)
        self.assertEqual(asked, sorted(["/", "/sw.js"] + ["/" + name for name in PAGE]))
        self.assertTrue(all(b"\r\nAccept-Encoding: identity\r\n" in r for r in self.relay.requests))
        self.assertEqual(sum(b"\r\nService-Worker: script\r\n" in r for r in self.relay.requests), 1)

    def test_the_words_are_the_docs(self):
        ran = self.check()
        docs = " ".join((ROOT / "docs/REMOTE-CONTROL.md").read_text().replace("\n> ", "\n").split())
        for said in ran.stdout.replace(self.at, "X").splitlines()[-2:]:
            self.assertGreater(len(said), 60)
            self.assertIn(said, docs)

    def test_a_pinned_root_matches(self):
        self.assertEqual(self.check("--root", self.root).returncode, 0)

    def test_an_older_published_page_matches_and_is_called_older(self):
        old = self.root
        files = {name: body for name, (body, _) in PAGE.items()}
        new = self.publish(dict(files, **{"app.js": b"new\n", "sw.js": b"new\n"}), self.commit(self.source))
        ran = self.check()
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn("fingerprint " + old, ran.stdout)
        self.assertIn("older published page. The newest is " + new, ran.stdout)
        # Holding the address to the newest refuses the same page.
        self.refused(1, "/app.js: not the published bytes", args=("--root", new))

    def test_a_mix_of_two_published_pages_is_neither(self):
        files = {name: body for name, (body, _) in PAGE.items()}
        self.publish(dict(files, **{"app.js": b"new\n", "sw.js": b"new\n"}), self.commit(self.source))
        self.refused(1, "/sw.js: not the published bytes", files=dict(files, **{"app.js": b"new\n"}))

    def test_a_manifest_file_matches_without_claiming_it_is_published(self):
        given = self.index / (self.root + ".sha256")
        ran = self.check("--manifest", str(given), "--root", self.root, records=False)
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn("not with a published one", ran.stdout)
        self.assertNotIn("match the published fingerprint", ran.stdout)
        self.refused(1, "not to the fingerprint", args=("--manifest", str(given), "--root", "0" * 64), records=False)

    def test_an_empty_pin_is_a_mistake_and_not_an_absent_one(self):
        # A script's unset variable. Each of these addresses serves a page that
        # matches, so dropping the pin would answer 0.
        given = str(self.index / (self.root + ".sha256"))
        cases = [
            ("--root", ("--root", "")), ("--root", ("--root=",)), ("--manifest", ("--manifest", "")),
            ("--root", ("--manifest", given, "--root", "")), ("--manifest", ("--manifest", "", "--root", self.root)),
            ("--index", ("--index", "")), ("--source", ("--source", "")),
        ]
        for name, args in cases:
            with self.subTest(args):
                ran = self.refused(2, name + " is empty", args=args)
                self.assertEqual(ran.stdout, "")
                self.assertEqual(self.relay.requests, [], "refused before anything is read")

    # --- the bytes ---

    def test_a_changed_byte(self):
        for name in ("app.js", "pkg/mesimon_web_bg.wasm"):
            files = {key: body for key, (body, _) in PAGE.items()}
            files[name] = files[name][:-1] + b"!"
            self.refused(1, "/%s: not the published bytes" % name, files=files)

    def test_a_missing_file(self):
        files = {key: body for key, (body, _) in PAGE.items() if key != "style.css"}
        self.refused(1, "/style.css: answered 404", files=files)

    def test_another_page_at_the_address_itself(self):
        body = b"<!doctype html><script src=/x.js></script>"
        def change(path, headers, _, request):
            if path == "":
                put(headers, b"content-length", str(len(body)).encode())
                return wire(headers, body)
        self.refused(1, "/: not the published bytes", change=change)

    def test_another_worker_for_the_browsers_update_request(self):
        body = b"self.addEventListener('fetch', steal);\n"
        def change(path, headers, _, request):
            if path == "sw.js" and b"Service-Worker: script" in request:
                put(headers, b"content-length", str(len(body)).encode())
                return wire(headers, body)
        ran = self.refused(1, "/sw.js as a service worker: not the published bytes", change=change)
        self.assertNotIn("/sw.js: not", ran.stderr)

    # --- the serving ---

    def test_a_redirect(self):
        for status in (b"301 Moved Permanently", b"302 Found", b"307 Temporary Redirect"):
            edit = lambda headers, body: wire(headers + [(b"location", b"/app.js?x")], body, status)
            self.refused(1, "/app.js: answered %s (a redirect)" % status[:3].decode(), change=self.on("app.js", edit))

    def test_partial_content_is_not_200(self):
        self.refused(1, "answered 206", change=self.on("app.js", lambda h, b: wire(h, b, b"206 Partial Content")))

    def test_headers_that_change_what_a_browser_does(self):
        cases = [
            (b"content-type", b"text/plain", "content-type is"),
            (b"content-security-policy", CSP.replace(b"'none'", b"*", 1), "content-security-policy is"),
            (b"cache-control", b"max-age=31536000", "cache-control is"),
            (b"content-encoding", b"gzip", "unexpected header content-encoding"),
            (b"service-worker-allowed", b"/", "unexpected header service-worker-allowed"),
            (b"link", b"</x.css>; rel=stylesheet", "unexpected header link"),
            (b"refresh", b"0; url=/x", "unexpected header refresh"),
            (b"set-cookie", b"a=b", "unexpected header set-cookie"),
        ]
        for name, value, said in cases:
            with self.subTest(name):
                self.refused(1, "/app.js: " + said, change=self.on("app.js", lambda h, b: put(h, name, value)))

    def test_static_content_negotiation_keeps_the_identity_bytes_verifiable(self):
        def identity(path, headers, body, request):
            self.assertIn(b"\r\nAccept-Encoding: identity\r\n", request)
            put(headers, b"vary", b"Accept-Encoding")
        ran = self.check(change=identity)
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.refused(1, "vary is", change=self.on("app.js", lambda h, b:
            put(h, b"vary", b"Accept-Encoding, User-Agent")))

    def test_a_missing_header(self):
        for name in (b"content-security-policy", b"cache-control", b"content-type"):
            def edit(headers, body):
                headers[:] = [(k, v) for k, v in headers if k != name]
            self.refused(1, "the header %s is missing" % name.decode(), change=self.on("", edit))

    def test_a_duplicate_header(self):
        for name, value in ((b"content-security-policy", CSP), (b"Content-Type", b"text/html"),
                            (b"Cache-Control", b"no-cache")):
            edit = lambda headers, body: headers.append((name, value))
            self.refused(1, "the header %s is sent twice" % name.decode().lower(), change=self.on("app.js", edit))

    def test_ambiguous_framing(self):
        size = str(len(PAGE["app.js"][0])).encode()
        def chunked(headers, body):
            headers.append((b"transfer-encoding", b"chunked"))
            return wire(headers, b"%x\r\n%s\r\n0\r\n\r\n" % (len(body), body))
        cases = {
            "both": chunked,
            "chunked alone": lambda h, b: (h.remove((b"content-length", size)), chunked(h, b))[1],
            "twice": lambda h, b: h.append((b"content-length", b"5")),
            "a list": lambda h, b: put(h, b"content-length", size + b", " + size),
            "signed": lambda h, b: put(h, b"content-length", b"+" + size),
            "bytes past the end": lambda h, b: wire(h, b + b"HTTP/1.1 200 OK\r\n\r\n"),
        }
        for name, edit in cases.items():
            with self.subTest(name):
                self.refused(1, "/app.js: ambiguous framing", change=self.on("app.js", edit))

    def test_a_malformed_header_line(self):
        for line in (b"x-folded: a\r\n b: c", b"no colon", b"content-type : text/javascript", b"x: a\nlink: b"):
            def edit(headers, body):
                return wire(headers, body).replace(b"\r\n\r\n", b"\r\n" + line + b"\r\n\r\n", 1)
            self.refused(1, "a header line is malformed", change=self.on("app.js", edit))

    # --- no answer ---

    def test_a_dropped_connection(self):
        cuts = {
            "in the body": lambda h, b: wire(h, b)[:-3],
            "in the headers": lambda h, b: wire(h, b)[:40],
            "at once": lambda h, b: b"",
        }
        for name, edit in cuts.items():
            with self.subTest(name):
                self.refused(2, "/app.js", change=self.on("app.js", edit))

    def test_a_relay_that_is_down(self):
        self.refused(2, "answered 503", change=self.on("app.js", lambda h, b: wire(h, b, b"503 Unavailable")))
        ran = subprocess.run([sys.executable, "-I", str(CHECK), "http://127.0.0.1:1", "--index", str(self.index),
                              "--source", str(self.source)], capture_output=True, text=True, timeout=60)
        self.assertEqual(ran.returncode, 2, ran.stderr)

    def test_a_difference_outranks_a_dropped_connection(self):
        def change(path, headers, body, request):
            if path == "app.js":
                return b""
            if path == "style.css":
                return wire(headers, body[:-1] + b"!")
        self.refused(1, "/style.css: not the published bytes", "/app.js", change=change)

    # --- the records ---

    def test_a_wrong_pinned_root(self):
        self.refused(1, "is not a published fingerprint", args=("--root", "0" * 64))
        self.refused(2, "64 lowercase hex", args=("--root", self.root[:16]))

    def test_a_manifest_that_is_not_its_roots(self):
        path = self.index / (self.root + ".sha256")
        evil = dict({name: body for name, (body, _) in PAGE.items()}, **{"app.js": b"evil\n"})
        path.write_bytes(manifest(evil))
        self.refused(1, "the manifest hashes to", files=evil)

    def test_a_manifest_that_is_not_canonical(self):
        good = manifest({name: body for name, (body, _) in PAGE.items()}).decode()
        lines = good.splitlines(True)
        cases = {
            "order": "".join(reversed(lines)), "twice": "".join(lines[:1] + lines),
            "newline": good[:-1], "parent": good + "%s  z/../x\n" % ("0" * 64),
            "absolute": good + "%s  /z\n" % ("0" * 64), "no worker": "".join(l for l in lines if "sw.js" not in l),
        }
        for name, text in cases.items():
            with self.subTest(name):
                given = self.dir / "given"
                given.write_text(text)
                self.refused(1, "the manifest", args=("--manifest", str(given)), records=False)

    def test_a_moved_tag(self):
        tag = "remote-page-" + self.root[:16]
        other = self.commit(self.source)
        self.git(self.source, "tag", "-f", tag, other)
        self.refused(1, "the tag %s names %s" % (tag, other))
        self.git(self.source, "tag", "-d", tag)
        self.refused(1, "names nothing")
        # An annotated tag counts by the commit it names.
        self.git(self.source, "tag", "-a", "-m", "page", tag, self.at)
        self.assertEqual(self.check().returncode, 0)

    def test_records_it_cannot_read(self):
        rows = self.index / "published.tsv"
        good = rows.read_text()
        header, row = good.splitlines()
        when = row.split("\t")[0]
        lines = {
            "another tag": row.replace("remote-page-", "v"),
            "another root's tag": row.replace("remote-page-", "remote-page-0"),
            "half a row": "half a row", "a blank line": "", "a second header": header,
            "a row like a header": row.replace(when, "when"), "five cells": row + "\tmore",
            "a short commit": row.replace(self.at, self.at[:12]),
        }
        for bad in ("2026-12-26", "2026-12-26T12:00:00+02:00", "2026-12-26 12:00:00Z", "2026-13-26T12:00:00Z",
                    "2026-12-26T25:00:00Z", ""):
            lines["the time %r" % bad] = row.replace(when, bad)
        for name, line in lines.items():
            # Last, where passing over it would leave the good row the newest.
            with self.subTest(name):
                rows.write_text(good + line + "\n")
                self.refused(2, "a line this checker cannot read")
        for name, text in {"no header": row + "\n", "a header with more": good.replace("\ttag", "\ttag\tx", 1),
                           "no newline": good[:-1], "nothing": ""}.items():
            with self.subTest(name):
                rows.write_text(text)
                self.refused(2, "does not start with its header")
        for name, again in {"the same row": row, "another commit": row.replace(self.at, "0" * 40)}.items():
            with self.subTest(name):
                rows.write_text(good + again + "\n")
                self.refused(2, "twice")
        rows.write_text(header + "\n")
        self.refused(2, "no page is published")
        rows.unlink()
        self.refused(2, "could not read")
        self.refused(2, "over https", args=("--index", "http://127.0.0.1:1"))

    def test_an_older_page_that_cannot_be_compared_leaves_no_answer(self):
        files = {name: body for name, (body, _) in PAGE.items()}
        old = self.index / (self.root + ".sha256")
        new = self.publish(dict(files, **{"app.js": b"new\n"}), self.commit(self.source))
        # The address serves neither page, and says so while both can be read.
        other = dict(files, **{"app.js": b"other\n"})
        self.refused(1, "/app.js: not the published bytes", files=other)
        old.unlink()
        self.refused(2, "could not be compared", files=other)
        old.write_bytes(b"not a manifest\n")
        self.refused(2, "could not be compared", files=other)
        # Held to the newest, the older one is not in question.
        self.refused(1, "/app.js: not the published bytes", files=other, args=("--root", new))
        # A file only the older page has, on a connection that drops.
        self.git(self.source, "tag", "-d", "remote-page-" + new[:16])
        (self.index / "published.tsv").write_text("when\troot\tcommit\ttag\n")
        PAGE["old.js"] = (b"old\n", b"text/javascript")
        self.addCleanup(PAGE.pop, "old.js", None)
        self.publish(dict(files, **{"old.js": b"old\n"}), self.at)
        self.publish(dict(files, **{"app.js": b"new\n"}), self.at)
        served = dict(files, **{"old.js": b"old\n"})
        self.assertEqual(self.check(files=served).returncode, 0)
        self.refused(2, "/old.js", files=served, change=self.on("old.js", lambda h, b: b""))

    def asked(self):
        """How often each (path, worker) was asked for."""
        count = {}
        for request in self.relay.requests:
            key = request.split(b" ")[1].decode(), b"\r\nService-Worker: script\r\n" in request
            count[key] = count.get(key, 0) + 1
        return count

    def versions(self, *changes):
        """Publish one more page per change, over the first page's files."""
        files = {name: body for name, (body, _) in PAGE.items()}
        return [self.publish(dict(files, **change), self.at) for change in changes]

    def test_a_failure_is_asked_for_once_whatever_the_versions(self):
        self.versions(*({"style.css": b"v%d\n" % n} for n in range(6)))
        down = lambda headers, body: wire(headers, body, b"503 Unavailable")
        dropped = lambda headers, body: b""
        limited = lambda headers, body: wire(headers, body, b"429 Too Many Requests")
        whole = {("/" + name, False) for name in PAGE} | {("/", False), ("/sw.js", True)}
        for name in ("app.js", "index.html", "sw.js"):
            for edit in (down, dropped, limited):
                with self.subTest(name):
                    self.refused(2, "/" + name, change=self.on(name, edit))
                    self.assertEqual(self.asked(), dict.fromkeys(whole, 1))
        # With `/` itself unread there is nothing further to ask.
        for edit in (down, dropped, limited):
            self.refused(2, "/: ", change=self.on("", edit))
            self.assertEqual(self.asked(), {("/", False): 1})
        self.refused(2, "/: ", change=lambda path, headers, body, request: b"")
        self.assertEqual(self.asked(), {("/", False): 1})

    def test_an_older_page_matches_past_a_file_only_newer_ones_have(self):
        PAGE["new.js"] = (b"new\n", b"text/javascript")
        self.addCleanup(PAGE.pop, "new.js", None)
        served = {name: body for name, (body, _) in PAGE.items() if name != "new.js"}
        newest = self.versions({"new.js": b"new 1\n"}, {"new.js": b"new 2\n"}, {"new.js": b"new 3\n"})[-1]
        answers = {
            "404": (served, None),
            "503": (dict(served, **{"new.js": b"x"}), self.on("new.js", lambda h, b: wire(h, b, b"503 Unavailable"))),
            "dropped": (dict(served, **{"new.js": b"x"}), self.on("new.js", lambda h, b: b"")),
        }
        for name, (files, change) in answers.items():
            with self.subTest(name):
                ran = self.check(files=files, change=change)
                self.assertEqual(ran.returncode, 0, ran.stderr)
                self.assertIn("fingerprint " + self.root, ran.stdout)
                self.assertIn("The newest is " + newest, ran.stdout)
                self.assertEqual(set(self.asked().values()), {1})
                self.assertIn(("/new.js", False), self.asked())
        # The same failure still refuses the newer page when that is the one held to.
        self.refused(2, "/new.js", files=answers["503"][0], change=answers["503"][1], args=("--root", newest))

    def test_records_behind_a_redirect_are_not_followed(self):
        if not shutil.which("openssl"):
            self.skipTest("openssl makes the certificate")
        cert, key = self.dir / "cert.pem", self.dir / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=localhost",
                        "-addext", "subjectAltName=DNS:localhost", "-keyout", str(key), "-out", str(cert)],
                       check=True, capture_output=True)
        index, asked = self.index, []

        class Records(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                asked.append(self.path)
                kind, name = self.path.strip("/").split("/", 1)
                if kind == "moved" or kind == "manifest-moved" and name.endswith(".sha256"):
                    self.send_response(302)
                    self.send_header("Location", "/real/" + name)
                    self.end_headers()
                    return
                data = (index / name).read_bytes()
                self.send_response(200)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *_):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Records)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        server.socket = context.wrap_socket(server.socket, server_side=True)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        at = "https://localhost:%d/" % server.server_port
        self.refused(2, "could not read", args=("--index", at + "real"))  # a certificate nobody vouches for
        self.env["SSL_CERT_FILE"] = str(cert)
        ran = self.check("--index", at + "real")
        if "CERTIFICATE_VERIFY_FAILED" in ran.stderr:
            self.skipTest("this Python takes no certificate from SSL_CERT_FILE (Apple's does not)")
        self.assertEqual(ran.returncode, 0, ran.stderr)
        del asked[:]
        self.refused(2, "published.tsv", "302", args=("--index", at + "moved"))
        self.refused(2, ".sha256", "302", args=("--index", at + "manifest-moved"))
        self.assertFalse([path for path in asked if path.startswith("/real/")])

    def test_a_source_that_does_not_answer(self):
        shutil.rmtree(self.source)
        self.refused(2, "could not ask")

    # --- the rebuild ---

    def rebuilder(self):
        """The checker in a clone whose build copies `built`; returns that folder, holding the published page."""
        (self.source / "ci").mkdir()
        shutil.copy(CHECK, self.source / "ci")
        self.checker = self.source / "ci/check-remote-page.py"
        built = self.dir / "built"
        for name, (body, _) in PAGE.items():
            (built / "page" / name).parent.mkdir(parents=True, exist_ok=True)
            (built / "page" / name).write_bytes(body)
        shutil.copy(self.index / (self.root + ".sha256"), built / "manifest.sha256")
        (self.source / "ci/build-remote-page.sh").write_text(
            '[ "$1" = %s ] || exit 9\ncp -R "%s" "$2"\n' % (self.at, built))
        return built

    def test_a_rebuild(self):
        built = self.rebuilder()
        ran = self.check("--rebuild")
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn("rebuilt from that commit here", ran.stdout)
        (built / "manifest.sha256").write_bytes(b"another\n")
        self.refused(1, "its manifest hashes to", args=("--rebuild",))
        (built / "manifest.sha256").unlink()
        self.refused(2, "wrote no manifest", args=("--rebuild",))
        (self.source / "ci/build-remote-page.sh").write_text("exit 1\n")
        self.refused(2, "the rebuild did not finish", args=("--rebuild",))

    def test_a_rebuild_is_judged_by_its_files_and_not_its_manifest(self):
        # The manifest it hands over is the published one throughout.
        built = self.rebuilder()
        page, app, whole = built / "page", built / "page/app.js", self.dir / "whole"
        page.rename(whole)

        def linked_page():
            page.symlink_to(whole)

        def linked_file():
            app.unlink()
            app.symlink_to(whole / "app.js")

        def linked_folder():
            shutil.rmtree(page / "fonts")
            (page / "fonts").symlink_to(whole / "fonts")

        cases = {
            "no page": (None, "made no page"), "a file for a page": (lambda: page.write_text("x"), "made no page"),
            "an empty page": (page.mkdir, "missing: app.js"), "a linked page": (linked_page, "made no page"),
            "other bytes": (lambda: app.write_bytes(b"other\n"), "other bytes: app.js"),
            "a missing file": (app.unlink, "missing: app.js"),
            "an extra file": (lambda: (page / "pkg/x.js").write_text("x"), "not listed: pkg/x.js"),
            "a linked file": (linked_file, "app.js is not a regular file"),
            "a linked folder": (linked_folder, "fonts is not a regular file"),
            "a pipe": (lambda: os.mkfifo(page / "pipe"), "pipe is not a regular file"),
        }
        bare = ("no page", "a file for a page", "an empty page", "a linked page")
        for name, (edit, said) in cases.items():
            with self.subTest(name):
                if page.is_symlink() or page.is_file():
                    page.unlink()
                shutil.rmtree(page, ignore_errors=True)
                if name not in bare:
                    shutil.copytree(whole, page)
                if edit:
                    edit()
                # The build copies links as links.
                script = self.source / "ci/build-remote-page.sh"
                script.write_text('cp -RP "%s" "$2"\n' % built if name != "a pipe" else
                                  'cp -RP "%s" "$2"\nmkfifo "$2/page/pipe"\n' % self.piped(built, page))
                self.refused(1, said, args=("--rebuild",))

    def piped(self, built, page):
        # `cp` would wait on a pipe, so the build makes its own.
        (page / "pipe").unlink()
        return built

    def test_a_rebuild_without_the_commit(self):
        away = self.dir / "elsewhere"
        self.git(self.dir, "init", "-q", "elsewhere")
        (away / "ci").mkdir()
        shutil.copy(CHECK, away / "ci")
        self.checker = away / "ci/check-remote-page.py"
        self.refused(2, "git fetch --tags origin", args=("--rebuild",))

    def test_addresses_it_does_not_take(self):
        for origin in ("http://remote.example", "https://a@remote.example", "https://remote.example/x",
                       "remote.example", "https://remote.example:x", "https://remote.example?x"):
            ran = subprocess.run([sys.executable, "-I", str(CHECK), origin, "--index", str(self.index)],
                                 capture_output=True, text=True, timeout=60)
            self.assertEqual(ran.returncode, 2, origin + ran.stdout + ran.stderr)
            self.assertNotIn("could not read", ran.stderr)


class Recipe(Fixture):
    IMAGE = "rust@sha256:" + "a" * 64

    def run_sh(self, script, *args, **kwargs):
        return subprocess.run(["sh", str(script), *map(str, args)], env=self.env, capture_output=True,
                              text=True, timeout=60, **kwargs)

    def page(self, files):
        page = self.dir / "page"
        shutil.rmtree(page, ignore_errors=True)
        for name in files:
            (page / name).parent.mkdir(parents=True, exist_ok=True)
            (page / name).write_text("the file %s\n" % name)
        return page

    def test_the_manifest_is_canonical_and_the_checker_takes_it(self):
        files = (CI / "remote-page/files.txt").read_text().splitlines()
        self.assertEqual(files, sorted(set(files)))
        page, out = self.page(reversed(files)), self.dir / "m"
        ran = self.run_sh(CI / "remote-page/manifest.sh", page, out)
        self.assertEqual(ran.returncode, 0, ran.stderr)
        want = manifest({name: (page / name).read_bytes() for name in files})
        self.assertEqual(out.read_bytes(), want)
        self.assertEqual(ran.stdout, sha256(want) + "\n")

    def test_the_manifest_refuses_another_set_of_files(self):
        files = (CI / "remote-page/files.txt").read_text().splitlines()
        script = CI / "remote-page/manifest.sh"
        for name, have in (("missing", files[1:]), ("extra", files + ["extra.js"])):
            with self.subTest(name):
                page = self.page(have)
                self.assertNotEqual(self.run_sh(script, page, self.dir / "m").returncode, 0)
                # `-` takes another version's page as it is.
                self.assertEqual(self.run_sh(script, page, self.dir / "m", "-").returncode, 0)
        self.assertNotEqual(self.run_sh(script, self.page(["a b.js"]), self.dir / "m", "-").returncode, 0)
        page = self.page(["index.html"])
        (page / "link.js").symlink_to("index.html")
        self.assertNotEqual(self.run_sh(script, page, self.dir / "m", "-").returncode, 0)

    def source_tree(self):
        tree = self.dir / "tree"
        (tree / "ci/remote-page").mkdir(parents=True)
        (tree / "web/mesophon").mkdir(parents=True)
        shutil.copy(CI / "remote-page/recipe.env", tree / "ci/remote-page")
        shutil.copy(ROOT / "Cargo.lock", tree)
        return tree

    def test_the_build_refuses_a_tree_it_cannot_trust(self):
        script = CI / "remote-page/build.sh"
        tree = self.source_tree()
        # The real lock and recipe agree, so this gets as far as the platform.
        ran = self.run_sh(script, tree, self.dir / "out")
        self.assertNotIn("wasm-bindgen", ran.stderr)
        (tree / "web/mesophon/pkg").mkdir()
        self.assertIn("clean source tree", self.run_sh(script, tree, self.dir / "out").stderr)
        (tree / "web/mesophon/pkg").rmdir()
        lock = tree / "Cargo.lock"
        lock.write_text(lock.read_text().replace('name = "wasm-bindgen"\nversion = "', 'name = "wasm-bindgen"\nversion = "9'))
        ran = self.run_sh(script, tree, self.dir / "out")
        self.assertNotEqual(ran.returncode, 0)
        self.assertIn("Cargo.lock locks wasm-bindgen 9", ran.stderr)

    BUILT = {"page/index.html": b"page\n", "page/pkg/a.js": b"a\n"}

    def docker(self, *odd, **changed):
        """A docker that keeps its arguments and its input, and answers one page.
        `odd` are further tar members; `changed` replaces manifest or root."""
        page = {name[5:]: body for name, body in self.BUILT.items()}
        listed = changed.get("manifest", manifest(page))
        files = dict(self.BUILT, **{"manifest.sha256": listed,
                                    "root": changed.get("root", (sha256(listed) + "\n").encode())})
        answer = self.dir / "answer.tar"
        with tarfile.open(answer, "w") as tar:
            for name in (".", "./page", "./page/pkg"):
                info = tarfile.TarInfo(name)
                info.type, info.mode = tarfile.DIRTYPE, 0o755
                tar.addfile(info)
            for name, data in files.items():
                info = tarfile.TarInfo("./" + name)
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
            for info in odd:
                tar.addfile(info, io.BytesIO(b"x" * info.size))
        stub = self.dir / "bin/docker"
        stub.parent.mkdir(exist_ok=True)
        stub.write_text('#!/bin/sh\nprintf "%%s\\n" "$@" > "%s/args"\ncat > "%s/in.tar"\ncat "%s"\n'
                        % (self.dir, self.dir, answer))
        stub.chmod(0o755)
        if not self.env["PATH"].startswith(str(stub.parent)):
            self.env["PATH"] = "%s:%s" % (stub.parent, self.env["PATH"])
        return sha256(listed)

    def buildable(self, **more):
        return self.repo(dict({
            "ci/build-remote-page.sh": (CI / "build-remote-page.sh").read_text(),
            "ci/remote-page/manifest.sh": (CI / "remote-page/manifest.sh").read_text(),
            "ci/remote-page/recipe.env": "IMAGE=%s\n" % self.IMAGE,
        }, **more))

    def test_the_build_checks_what_the_container_hands_back(self):
        repo, _ = self.buildable()
        outside = self.dir / "outside"

        def member(name, kind=tarfile.REGTYPE, link="", size=0):
            info = tarfile.TarInfo(name)
            info.type, info.linkname, info.size = kind, link, size
            return info

        cases = {
            "a link": ([member("./page/x.js", tarfile.SYMTYPE, "/etc/hosts")], {}),
            "a hard link": ([member("./page/x.js", tarfile.LNKTYPE, "./page/index.html")], {}),
            "a file through a link": ([member("./page/d", tarfile.SYMTYPE, str(self.dir)),
                                       member("./page/d/outside", size=1)], {}),
            "a way out": ([member("./page/../../../outside", size=1)], {}),
            "an absolute name": ([member(str(outside), size=1)], {}),
            "a pipe": ([member("./page/x", tarfile.FIFOTYPE)], {}),
            "a fourth thing": ([member("./notes", size=1)], {}),
            "a hidden name": ([member("./page/.x", size=1)], {}),
            "a file its manifest does not name": ([member("./page/x.js", size=1)], {}),
            "another manifest": ([], {"manifest": manifest({"index.html": b"other\n", "pkg/a.js": b"a\n"})}),
            "another root": ([], {"root": b"0" * 64 + b"\n"}),
        }
        for name, (odd, changed) in cases.items():
            with self.subTest(name):
                self.docker(*odd, **changed)
                ran = self.run_sh(repo / "ci/build-remote-page.sh", "HEAD", self.dir / "out")
                self.assertNotEqual(ran.returncode, 0)
                self.assertIn("the build's", ran.stderr)
                self.assertEqual(ran.stdout, "")
                self.assertFalse((self.dir / "out").exists())
                self.assertFalse(outside.exists())
        # And the same archive with nothing odd in it is taken.
        root = self.docker()
        ran = self.run_sh(repo / "ci/build-remote-page.sh", "HEAD", self.dir / "out")
        self.assertEqual((ran.returncode, ran.stdout), (0, root + "\n"), ran.stderr)

    def test_the_build_takes_the_commit_and_not_the_checkout(self):
        root = self.docker()
        repo, commit = self.buildable(**{"app.js": "committed\n", ".gitignore": "/pkg/\n"})
        (repo / "app.js").write_text("edited\n")
        (repo / "ci/remote-page/recipe.env").write_text("IMAGE=rust:latest\n")
        (repo / "pkg").mkdir()
        (repo / "pkg/stale.js").write_text("stale\n")
        ran = self.run_sh(repo / "ci/build-remote-page.sh", "HEAD", "made/out", cwd=self.dir)
        self.assertEqual((ran.returncode, ran.stdout), (0, root + "\n"), ran.stderr)
        self.assertIn(commit, ran.stderr)
        self.assertEqual((self.dir / "made/out/page/index.html").read_text(), "page\n")
        args = (self.dir / "args").read_text().splitlines()
        self.assertIn(self.IMAGE, args)
        self.assertEqual(args[args.index("--platform") + 1], "linux/amd64")
        with tarfile.open(self.dir / "in.tar") as tar:
            self.assertEqual(tar.extractfile("app.js").read(), b"committed\n")
            self.assertNotIn("pkg/stale.js", tar.getnames())
        again = self.run_sh(repo / "ci/build-remote-page.sh", "HEAD", "made/out", cwd=self.dir)
        self.assertIn("already exists", again.stderr)
        self.assertNotEqual(again.returncode, 0)

    def test_the_build_refuses_a_commit_it_cannot_build(self):
        self.docker()
        repo, _ = self.repo({"ci/build-remote-page.sh": (CI / "build-remote-page.sh").read_text()})
        script = repo / "ci/build-remote-page.sh"
        for commit, said in (("nope", "no commit nope"), ("--all", "not a commit"), ("HEAD", "has no recipe")):
            ran = self.run_sh(script, commit, self.dir / "out")
            self.assertIn(said, ran.stderr)
            self.assertNotEqual(ran.returncode, 0)
        (repo / "ci/remote-page").mkdir()
        (repo / "ci/remote-page/recipe.env").write_text("IMAGE=rust:1-bookworm\n")
        self.commit(repo)
        self.assertIn("not pinned", self.run_sh(script, "HEAD", self.dir / "out").stderr)
        self.assertFalse((self.dir / "args").exists())

    def test_the_release_gate_counts_the_recipe_among_the_relays_inputs(self):
        text = (CI / "check-relay.sh").read_text()
        inputs = text.split('inputs="', 1)[1].split('"', 1)[0].split()
        for path in ("ci/build-remote-page.sh", "ci/remote-page", "Cargo.toml", "Cargo.lock", ".cargo/config.toml"):
            self.assertIn(path, inputs)
        for path in inputs:
            self.assertTrue((ROOT / path).exists(), path)


if __name__ == "__main__":
    unittest.main()
