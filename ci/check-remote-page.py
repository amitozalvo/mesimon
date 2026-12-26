#!/usr/bin/env python3
"""Does an address serve the published Remote Control page?

    python3 -I ci/check-remote-page.py [ORIGIN] [--root HEX] [--rebuild]

Run it from a clone of https://github.com/amitozalvo/mesimon at a release tag,
after reading it: this one file is the whole check, and it needs only Python's
standard library and git. ORIGIN is https://remote.mesimon.dev when omitted.

It reads the published fingerprints from GitHub, downloads every file of the
page from ORIGIN, and compares the bytes and how they were served.

  --root HEX       the fingerprint to hold ORIGIN to, from someone you trust.
                   Without it, the newest published page the bytes match.
  --rebuild        also build the page from its commit here (needs Docker) and
                   compare the fingerprints
  --manifest FILE  hold ORIGIN to this manifest instead of a published one
  --index PLACE    read the published records from this https address or folder
  --source REPO    ask this git repository for the source tag

Exit code: 0 a complete match, 1 a mismatch, 2 the check could not finish.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import datetime
import hashlib
import os
from pathlib import Path
import re
import socket
import ssl
import stat
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

ORIGIN = "https://remote.mesimon.dev"
INDEX = "https://raw.githubusercontent.com/amitozalvo/mesimon-releases/main/remote-page"
SOURCE = "https://github.com/amitozalvo/mesimon"

# What a match means and does not. docs/REMOTE-CONTROL.md says the same words.
MATCH = (
    "This check downloaded the listed phone files from this address at this time. "
    "Their bytes match the published fingerprint. "
    "You can independently rebuild it from commit X."
)
LIMITS = (
    "The check cannot tell what your phone ran, what it cached, "
    "or what other pages on that site serve."
)

CSP = (
    "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; "
    "style-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
)
TYPES = {
    ".html": "text/html",
    ".js": "text/javascript",
    ".css": "text/css",
    ".wasm": "application/wasm",
    ".webmanifest": "application/manifest+json",
    ".woff2": "font/woff2",
    ".png": "image/png",
    ".md": "text/markdown",
    ".txt": "text/plain",
    # What the relay's type table says of a `.ts` file. No page loads one.
    ".ts": "video/vnd.dlna.mpeg-tts",
    "": "application/octet-stream",
}
# Every header an answer may carry, and what it must say (None: any one value).
# Anything else fails, so a header that changes what a browser does with the
# right bytes (Link, Refresh, Service-Worker-Allowed) cannot pass unnamed.
HEADERS = {
    "accept-ranges": "bytes",
    "cache-control": "no-cache",
    "connection": "close",
    "content-length": None,
    "content-security-policy": CSP,
    "content-type": None,
    "date": None,
    "last-modified": None,
    "vary": "accept-encoding",
}
REQUIRED = ("cache-control", "content-length", "content-security-policy", "content-type")

HEX = re.compile(r"[0-9a-f]{64}")
COMMIT = re.compile(r"[0-9a-f]{40}")
NAME = r"[A-Za-z0-9_][A-Za-z0-9._-]*"
LINE = re.compile(r"([0-9a-f]{64})  (%s(?:/%s)*)" % (NAME, NAME))
FIELD = re.compile(rb"([!#$%&'*+.^_`|~0-9A-Za-z-]+):[ \t]*([\t\x20-\x7e\x80-\xff]*?)[ \t]*")
MAX_HEAD = 64 * 1024
MAX_BODY = 32 * 1024 * 1024
TIMEOUT = 20
DEADLINE = 60
# How many published pages back a relay on an older version may be.
OLDER = 50


class Mismatch(Exception):
    """The answer is in, and it is not the published page."""


class Incomplete(Exception):
    """Something could not be read, so there is no answer."""


# --- the published records --------------------------------------------------


def sha256(data):
    return hashlib.sha256(data).hexdigest()


class NoRedirect(urllib.request.HTTPRedirectHandler):
    """The records come from the address named, never from one it points at."""

    def redirect_request(self, *_):
        return None


def read_index(place, name):
    if "://" in place and not place.startswith("https://"):
        raise Incomplete("the published records are read over https, not from %s" % place)
    if not place.startswith("https://"):
        try:
            return (Path(place) / name).read_bytes()
        except OSError as error:
            raise Incomplete("could not read %s: %s" % (Path(place) / name, error.strerror))
    url = "%s/%s" % (place.rstrip("/"), name)
    try:
        with urllib.request.build_opener(NoRedirect).open(url, timeout=TIMEOUT) as answer:
            data = answer.read(MAX_BODY + 1)
    except (OSError, urllib.error.URLError) as error:
        raise Incomplete("could not read %s: %s" % (url, error))
    if len(data) > MAX_BODY:
        raise Incomplete("%s is too large" % url)
    return data


def published(place):
    """published.tsv's rows, oldest first: (root, commit, tag).

    One line it cannot read refuses them all. Passing over a row would hide
    the newest page, or the one asked for.
    """
    lines = read_index(place, "published.tsv").decode("utf-8", "replace").split("\n")
    if lines[0] != "when\troot\tcommit\ttag" or lines.pop() != "":
        raise Incomplete("published.tsv does not start with its header and end in a newline")
    rows = {}
    for line in lines[1:]:
        when, root, commit, tag = (line.split("\t") + [""] * 4)[:4]
        if (line.count("\t") != 3 or not is_utc(when) or not HEX.fullmatch(root) or not COMMIT.fullmatch(commit)
                or tag != "remote-page-" + root[:16]):
            raise Incomplete("published.tsv has a line this checker cannot read: %r" % line)
        if root in rows:
            raise Incomplete("published.tsv names the fingerprint %s twice" % root)
        rows[root] = (root, commit, tag)
    if not rows:
        raise Incomplete("no page is published at %s" % place)
    return list(rows.values())


def is_utc(text):
    if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z", text):
        return False
    try:
        datetime.datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ")
    except ValueError:
        return False
    return True


def parse_manifest(data, root=None):
    """{path: sha256}. A manifest that is not canonical, or not `root`'s, is refused."""
    if root is not None and sha256(data) != root:
        raise Mismatch("the manifest hashes to %s, not to the fingerprint %s" % (sha256(data), root))
    files = {}
    lines = data.decode("utf-8", "replace").split("\n")
    if lines.pop() != "":
        raise Mismatch("the manifest does not end in a newline")
    for line in lines:
        found = LINE.fullmatch(line)
        if not found or found[2] in files:
            raise Mismatch("the manifest has a line that is not canonical: %r" % line)
        files[found[2]] = found[1]
    if list(files) != sorted(files):
        raise Mismatch("the manifest is not in order")
    for name in ("index.html", "sw.js"):
        if name not in files:
            raise Mismatch("the manifest does not name %s" % name)
    return files


def check_tag(source, tag, commit):
    ref = "refs/tags/" + tag
    try:
        said = subprocess.run(
            ["git", "-c", "credential.helper=", "ls-remote", "--", source, ref, ref + "^{}"],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            timeout=DEADLINE, check=True, universal_newlines=True,
        ).stdout
    except (OSError, subprocess.SubprocessError) as error:
        raise Incomplete("could not ask %s for the tag %s: %s"
                         % (source, tag, (getattr(error, "stderr", "") or str(error)).strip()))
    refs = dict(reversed(line.split("\t", 1)) for line in said.splitlines() if "\t" in line)
    # An annotated tag names its commit on the peeled line.
    at = refs.get(ref + "^{}") or refs.get(ref)
    if at != commit:
        raise Mismatch("the tag %s names %s, not the published commit %s" % (tag, at or "nothing", commit))


# --- the address --------------------------------------------------------------


def parse_origin(text):
    parts = urllib.parse.urlsplit(text)
    try:
        port = parts.port
    except ValueError:
        port = -1
    if (parts.scheme not in ("http", "https") or not parts.hostname or port == -1 or parts.username is not None
            or parts.path not in ("", "/") or parts.query or parts.fragment):
        raise Incomplete("%r is not an address like https://remote.example" % text)
    if parts.scheme == "http" and parts.hostname not in ("localhost", "127.0.0.1", "::1"):
        raise Incomplete("plain http is only for a relay on this machine")
    if port is None:
        port = 443 if parts.scheme == "https" else 80
    return parts.scheme, parts.hostname, port, parts.netloc


class Reply:
    """One answer: its body, or None; and what is wrong with how it was served."""

    def __init__(self):
        self.status = 0
        self.headers = {}
        self.body = None
        self.wrong = []


def fetch(origin, path, worker=False):
    """GET one path on a connection of its own, reading the bytes off the wire.

    http.client would settle a doubled Content-Length, or one beside a
    Transfer-Encoding, by its own rule. Another client may settle it by another
    and see other bytes, so here each of those is a failure.
    """
    scheme, host, port, authority = origin
    lines = [
        "GET /%s HTTP/1.1" % path,
        "Host: " + authority,
        "Accept: */*",
        "Accept-Encoding: identity",
        "Cache-Control: no-cache",
        "Connection: close",
        # A phone's, so an answer chosen by this header is the phone's.
        "User-Agent: Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 "
        "(KHTML, like Gecko) Version/26.0 Mobile/15E148 Safari/604.1",
    ]
    if worker:
        # What a browser sends when it asks for a new service worker.
        lines += ["Service-Worker: script", "Sec-Fetch-Dest: serviceworker"]
    until = time.monotonic() + DEADLINE
    try:
        with socket.create_connection((host, port), TIMEOUT) as raw:
            if scheme == "http":
                return read_reply(raw, lines, until)
            with ssl.create_default_context().wrap_socket(raw, server_hostname=host) as secure:
                return read_reply(secure, lines, until)
    except OSError as error:
        raise Incomplete("/%s: %s" % (path, error))
    except Incomplete as error:
        raise Incomplete("/%s: %s" % (path, error))


def read_reply(sock, lines, until):
    sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode("ascii"))

    def more():
        if time.monotonic() > until:
            raise Incomplete("the answer took too long")
        return sock.recv(65536)

    data = b""
    while b"\r\n\r\n" not in data:
        got = more()
        if not got:
            raise Incomplete("the connection closed before the answer's headers ended")
        data += got
        if len(data) > MAX_HEAD:
            raise Incomplete("the answer's headers do not end")
    head, _, body = data.partition(b"\r\n\r\n")
    reply = Reply()
    first, *fields = head.split(b"\r\n")
    status = re.fullmatch(rb"HTTP/1\.1 ([0-9]{3})(?: [^\r\n]*)?", first)
    if not status:
        reply.wrong.append("the status line is %r" % first[:80])
        return reply
    reply.status = int(status[1])
    if reply.status == 429 or reply.status >= 500:
        raise Incomplete("answered %d" % reply.status)
    if reply.status != 200:
        to = " (a redirect)" if 300 <= reply.status < 400 else ""
        reply.wrong.append("answered %d%s, not 200" % (reply.status, to))
        return reply
    for field in fields:
        found = FIELD.fullmatch(field)
        if not found:
            reply.wrong.append("a header line is malformed: %r" % field[:80])
            continue
        name, value = found[1].decode("ascii").lower(), found[2].decode("latin-1")
        if name in reply.headers:
            framing = "ambiguous framing: " if name == "content-length" else ""
            reply.wrong.append("%sthe header %s is sent twice" % (framing, name))
        reply.headers.setdefault(name, value)
    size = reply.headers.get("content-length", "")
    if "transfer-encoding" in reply.headers or not re.fullmatch(r"[0-9]{1,9}", size):
        reply.wrong.append("ambiguous framing: Content-Length %r, Transfer-Encoding %r"
                           % (size, reply.headers.get("transfer-encoding", "")))
    if reply.wrong:
        return reply
    size = int(size)
    if size > MAX_BODY:
        reply.wrong.append("%d bytes is too large for a page's file" % size)
        return reply
    # On to the end of the connection, which was asked to close, or three quiet
    # seconds: bytes seen past Content-Length would be another answer.
    parts, have = [body], len(body)
    while have <= size:
        if have == size:
            sock.settimeout(3)
        try:
            got = more()
        except socket.timeout:
            if have == size:
                break
            raise
        if not got:
            break
        parts.append(got)
        have += len(got)
    if have < size:
        raise Incomplete("the connection dropped after %d of %d bytes" % (have, size))
    if have > size:
        reply.wrong.append("ambiguous framing: more bytes than its Content-Length of %d" % size)
        return reply
    reply.body = b"".join(parts)
    return reply


def wrong_headers(name, headers):
    """What `name`'s 200 answer says that the published page's would not."""
    wrong = []
    for header in REQUIRED:
        if header not in headers:
            wrong.append("the header %s is missing" % header)
    for header, value in headers.items():
        if header not in HEADERS:
            wrong.append("unexpected header %s: %s" % (header, value[:80]))
        elif HEADERS[header] is not None and (value.lower() if header == "vary" else value) != HEADERS[header]:
            wrong.append("%s is %r, not %r" % (header, value, HEADERS[header]))
    want = TYPES.get(Path(name).suffix)
    if headers.get("content-type", want) != want:
        wrong.append("content-type is %r, not %r" % (headers["content-type"], want))
    return wrong


# What every version of the page is asked for: itself, and its worker twice.
COMMON = (("", False), ("index.html", False), ("sw.js", False), ("sw.js", True))


class Site:
    """An origin, asked for each (path, worker) once, whatever came of it."""

    def __init__(self, origin):
        self.origin = origin
        self.replies = {}

    def ask(self, wanted):
        """Keep a Reply, or the Incomplete that stands for it, for each key not asked yet."""
        new = [key for key in wanted if key not in self.replies]

        def one(key):
            try:
                return fetch(self.origin, *key)
            except Incomplete as error:
                return error

        with ThreadPoolExecutor(8) as pool:
            self.replies.update(zip(new, pool.map(one, new)))

    def unread(self, keys):
        """Why any of `keys` was asked for and not read."""
        return [str(self.replies[key]) for key in keys if isinstance(self.replies.get(key), Incomplete)]

    def compare(self, files):
        """(what differs in the bytes, what is wrong in the serving, what was not read)."""
        # The page itself at `/`, and the worker again as a browser updates it.
        wanted = {(name, False): name for name in files}
        wanted[("", False)] = "index.html"
        wanted[("sw.js", True)] = "sw.js"
        # `/` alone first: an address that is down costs one wait, not one a file.
        self.ask(COMMON[:1])
        if self.unread(COMMON[:1]):
            return [], [], self.unread(COMMON[:1])
        self.ask(wanted)
        differs, serving = [], []
        for key, name in wanted.items():
            reply = self.replies[key]
            if isinstance(reply, Incomplete):
                continue
            label = "/" + key[0] + (" as a service worker" if key[1] else "")
            if reply.status == 404:
                differs.append(label + ": answered 404, not 200")
                continue
            wrong = reply.wrong + (wrong_headers(name, reply.headers) if reply.status == 200 else [])
            serving += ["%s: %s" % (label, text) for text in wrong]
            if reply.body is not None and sha256(reply.body) != files[name]:
                differs.append("%s: not the published bytes" % label)
        return differs, serving, self.unread(wanted)


# --- the check ----------------------------------------------------------------


def hash_tree(top):
    """{path: sha256} of a directory of regular files. A link or anything else is refused."""
    found = {}

    def walk(folder, prefix):
        for entry in sorted(os.listdir(folder)):
            path, name = os.path.join(folder, entry), prefix + entry
            mode = os.lstat(path).st_mode
            if stat.S_ISDIR(mode):
                walk(path, name + "/")
            elif stat.S_ISREG(mode):
                found[name] = sha256(Path(path).read_bytes())
            else:
                raise Mismatch("the rebuild's %s is not a regular file" % name)

    if not os.path.lexists(top) or not stat.S_ISDIR(os.lstat(top).st_mode):
        raise Mismatch("the rebuild made no page")
    walk(top, "")
    return found


def rebuild(commit, root, files):
    """Build `commit` here and hold the files it makes, not its word for them, to `files`."""
    repo = Path(__file__).resolve().parent.parent
    have = subprocess.run(["git", "-C", str(repo), "cat-file", "-e", commit + "^{commit}"],
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if have.returncode:
        raise Incomplete("this clone does not have commit %s; run: git fetch --tags origin" % commit)
    with tempfile.TemporaryDirectory() as temp:
        out = Path(temp) / "out"
        built = subprocess.run(["sh", str(repo / "ci/build-remote-page.sh"), commit, str(out)],
                               stdin=subprocess.DEVNULL, stdout=sys.stderr)
        if built.returncode:
            raise Incomplete("the rebuild did not finish")
        made = hash_tree(out / "page")
        try:
            got = sha256((out / "manifest.sha256").read_bytes())
        except OSError as error:
            raise Incomplete("the rebuild wrote no manifest: %s" % error.strerror)
    wrong = (["missing: " + name for name in sorted(files.keys() - made.keys())]
             + ["not listed: " + name for name in sorted(made.keys() - files.keys())]
             + ["other bytes: " + name for name in sorted(files.keys() & made.keys()) if files[name] != made[name]])
    if got != root:
        wrong.append("its manifest hashes to %s" % got)
    if wrong:
        raise Mismatch("commit %s does not rebuild to %s here\n%s"
                       % (commit, root, "\n".join("  " + line for line in wrong)))


def report(differs, serving, failed):
    """Raise what a comparison found. A difference is an answer even when something else was not read."""
    lines = differs + serving
    if lines:
        text = "\n".join("  " + line for line in lines + failed)
        if serving:
            text += "\nIf only headers differ, this checker may be older than the page: try the latest release's."
        raise Mismatch("this is not the published page\n" + text)
    if failed:
        raise Incomplete("some files could not be read\n" + "\n".join("  " + line for line in failed))


def brief(lines):
    return "; ".join(lines[:3]) + (" and %d more" % (len(lines) - 3) if len(lines) > 3 else "")


def find_page(site, index, rows):
    """The newest of `rows` whose page `site` serves, and its files.

    A row that could not be compared is not a row that differs: with no match,
    one of those leaves the question open.
    """
    first = unread = None
    for row in reversed(rows[-OLDER:]):
        try:
            files = parse_manifest(read_index(index, row[0] + ".sha256"), row[0])
        except (Incomplete, Mismatch) as error:
            if first is None:
                raise
            # The rest would be asked of the same place, and wait as long.
            unread = unread or str(error)
            break
        found = differs, serving, failed = site.compare(files)
        if not any(found):
            return row, files
        first = first or found
        if failed and not differs and not serving:
            unread = unread or brief(failed)
        # Every version has `/`, so one served wrongly is no version's.
        if any(line.startswith("/: ") for line in serving):
            report(*found)
        # And with a common file unread, no version can match.
        if len(rows) > 1 and site.unread(COMMON):
            unread = unread or brief(site.unread(COMMON))
            break
    if unread:
        raise Incomplete("a page that may be the one served could not be compared: %s" % unread)
    if len(rows) > OLDER:
        first[0].append("(compared with the newest %d published pages; name an older one with --root)" % OLDER)
    report(*first)


def check(args, say):
    # An empty value is a mistake, such as a script's unset variable. Taken as
    # an absent one it would drop the very pin that was asked for.
    for name in ("origin", "root", "manifest", "index", "source"):
        if getattr(args, name) == "":
            raise Incomplete("%s is empty" % (name if name == "origin" else "--" + name))
    if args.root is not None and not HEX.fullmatch(args.root):
        raise Incomplete("--root takes the whole fingerprint, 64 lowercase hex digits")
    if args.manifest is not None and args.rebuild:
        raise Incomplete("--rebuild needs a published commit; --manifest names none")
    site = Site(parse_origin(args.origin))
    at = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d %H:%M:%S UTC")

    if args.manifest is not None:
        try:
            data = Path(args.manifest).read_bytes()
        except OSError as error:
            raise Incomplete("could not read %s: %s" % (args.manifest, error.strerror))
        files = parse_manifest(data, args.root)
        report(*site.compare(files))
        say("%s at %s: %d files match" % (args.origin, at, len(files)))
        say("fingerprint %s" % sha256(data))
        say("\nThis compared the address with the manifest you gave, not with a published one.")
        say(LIMITS)
        return

    rows = published(args.index)
    newest = rows[-1]
    if args.root is not None:
        rows = [row for row in rows if row[0] == args.root]
        if not rows:
            raise Mismatch("%s is not a published fingerprint" % args.root)
    row, files = find_page(site, args.index, rows)
    root, commit, tag = row
    check_tag(args.source, tag, commit)
    if args.rebuild:
        rebuild(commit, root, files)

    say("%s at %s: %d files match" % (args.origin, at, len(files)))
    say("fingerprint %s" % root)
    say("commit      %s (%s)" % (commit, tag))
    if args.rebuild:
        say("rebuilt from that commit here: the same fingerprint")
    if row != newest:
        say("This is an older published page. The newest is %s." % newest[0])
    say("\n" + MATCH.replace("commit X", "commit " + commit))
    say(LIMITS)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter,
        usage="%(prog)s [ORIGIN] [--root HEX] [--rebuild]", add_help=True)
    parser.add_argument("origin", nargs="?", default=ORIGIN, help=argparse.SUPPRESS)
    for name in ("--root", "--manifest"):
        parser.add_argument(name, help=argparse.SUPPRESS)
    parser.add_argument("--index", default=INDEX, help=argparse.SUPPRESS)
    parser.add_argument("--source", default=SOURCE, help=argparse.SUPPRESS)
    parser.add_argument("--rebuild", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    try:
        check(args, print)
    except Mismatch as error:
        print("MISMATCH: %s" % error, file=sys.stderr)
        return 1
    # Any other failure is a check that did not finish, never Python's own
    # exit code for it, which is the mismatch's.
    except Incomplete as error:
        print("INCOMPLETE: %s" % error, file=sys.stderr)
        return 2
    except (Exception, KeyboardInterrupt) as error:
        print("INCOMPLETE: %s: %s" % (type(error).__name__, error), file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
