#!/usr/bin/env python3
"""Minimal local loopback stand-in for `mesimon_team`'s public client wire
contract (used in `agy_e2e.rs`, `relay_sign_in_e2e.rs`, `team_link_e2e.rs` and
local browser verification). Zero relay internals: routes opaque JSON frames
between local host daemons and local browser clients on 127.0.0.1, and keeps
Teams boards (members, wrapped keys, sealed records, link codes and seats) in
memory, as the public wire describes them (T-1612).

Seams, files in the state directory:
- `register-pending`: hold a registration's answer while it exists.
- `hold-updates-<device>`: refuse updates by that device to existing non-reserved objects.
- `vault-unavailable`: answer `unavailable` to a put of the seat vault.
- `inject.json`: before the next request, add the members, wrapped keys and
  records it names to a board (a stand-in for a relay that lies), then
  rename it `inject.done`.
- `relay-frames.log`: every request line, as it arrived.
- `relay-control.json`: written after each Remote Control change: per
  control board, its host, whether it is connected, its ACL, each browser's
  shelf size, its mail and the browsers connected to it; and (T-2072) each
  device a host attached to it with the frame as it came, and each device
  its host asked to be forgotten.
"""
import base64
import hashlib
import json
import mimetypes
import os
import secrets
import socket
import ssl
import struct
import subprocess
import sys
import threading
import time
import traceback

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
MIME = {
    ".html": "text/html; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".js": "text/javascript; charset=utf-8",
    ".mjs": "text/javascript; charset=utf-8",
    ".woff2": "font/woff2",
    ".webmanifest": "application/manifest+json",
    ".png": "image/png",
    ".wasm": "application/wasm",
}


SEAT_LIMIT = 3
SYNC_BYTES = 3_670_016  # 3.5 MiB of records on the wire, under the frame cap
LINK_TTL = 600
INVITE_TTL = 7 * 24 * 3600


def sha256(*parts):
    h = hashlib.sha256()
    for part in parts:
        h.update(part)
    return h.digest()


def err(code):
    return {"kind": "error", "code": code}


def unbound_control_verdict(h, board_id, board, boards):
    """`revoke_control_peer` on a control board not bound to `board_id`
    (T-1631, as mesimon-relay T-1629): `stale_revision` while its host is an
    active owner of the board and the control board is bound to no live
    board (the seat retries once the host publishes its binding);
    `not_found` for anything else not bound here, an unknown control board
    included; `None` when it is bound here and the caller's seat decides."""
    host = h["device"] if h else None
    if host is None:
        return "not_found"
    bound = h.get("team_board")
    if bound == board_id:
        return None
    member = board["members"].get(host)
    unbound = bound is None or bound not in boards
    if (member is not None and member["role"] == "owner"
            and member.get("status") != "revoked" and unbound):
        return "stale_revision"
    return "not_found"


def host_publish_verdict(dev, named, bound, boards):
    """A host's `host` publish against its control board's binding, as
    mesimon-relay T-1635 decides it (`control_publish`): `(code, None, purge)`
    refuses it and changes nothing else, `(None, team_board, False)` takes it
    with the binding the control board keeps.

    A board is live while the relay holds it (unshared is gone); the host
    owns one in full as an active owner whose standing is not a pending
    link. A host no longer an owner in full of the live board its control
    board is bound to is refused, and the board loses its browsers, shelves
    and mail (`purge`). Otherwise the binding answered is the live one, or
    else the board the publish names where the host owns it in full; a
    publish naming any other board is refused. What is stored stays a live
    binding, else takes the owned board named, else keeps what was there."""
    def live(b):
        return b is not None and b in boards

    def owner(b):
        m = boards.get(b, {}).get("members", {}).get(dev) if live(b) else None
        return (m is not None and m.get("role") == "owner"
                and m.get("status", "active") == "active"
                and m.get("standing", "active") == "active")

    team = named if named is not None and owner(named) else None
    if live(bound) and not owner(bound):
        return "denied", None, True
    binding = bound if live(bound) else team
    if named is not None and binding != named:
        return "denied", None, False
    return None, (bound if live(bound) else (team if team is not None else bound)), False


def publish_effective(submitted, withheld_at, invites_seen, pair_hashes):
    """The browsers a `host` publish is taken with (T-1665, as mesimon-relay
    T-1664 decides it): a browser a seat sibling withdrew from this control
    board stays out, however often the host lists it again, until a fresh
    pairing re-admits it: an active, not yet welcomed `pair` child of that
    browser whose invite this board first listed after the withdrawal.

    `withheld_at` maps a browser to the tick of its withdrawal,
    `invites_seen` an invite hash to the tick a publish first listed it, and
    `pair_hashes` a browser to the invite hashes of its waiting pairings;
    all read before this publish's own invites are recorded. Returns the
    sorted effective list and the browsers re-admitted."""
    readmit = {d for d in submitted if d in withheld_at
               and any(invites_seen.get(i, 0) > withheld_at[d] for i in pair_hashes.get(d, ()))}
    effective = sorted({d for d in submitted if d not in withheld_at or d in readmit})
    return effective, readmit


MIN_SEAT_READER = 4


def publish_held(hold, reader, binding):
    """Whether a `host` publish is taken held (T-1669, as mesimon-relay
    T-1668): the host says so (`hold`), or its control board is bound to a
    team board and it reads below the seat's rules (an older host). A held
    publish serves no browser and records no invite, and lets go of nothing
    the board holds out: its withdrawals, invites seen, shelves and mail
    stay as they were."""
    return bool(hold) or (reader < MIN_SEAT_READER and binding is not None)


def live_binding(binding, boards):
    """The team board a stored binding names while the relay still holds it
    (T-1669, as T-1668): an unshared board's binding is kept but holds no
    publish, so a solo publish after an unshare is taken as solo."""
    return binding if binding is not None and binding in boards else None


def take_host_publish(h, wire, binding, pairs, tick):
    """A `host` publish taken onto its control board's record `h` (T-1665,
    T-1669): held, it serves no browser and invites none, and leaves what
    the board holds out, the invites it saw, its shelves and its mail as
    they were; otherwise the browsers `publish_effective` admits are served,
    a browser left out is held out no more, and one no longer served loses
    its shelf. `pairs` maps a browser to its waiting pairings' invite
    hashes; `tick()` is the relay's clock. Returns the list `published`
    answers with."""
    if publish_held(wire.get("hold", False), wire.get("reader", 0), binding):
        h["invites"] = set()
        h["devices"] = set()
        # A held host collects nothing: a subscription from before ends
        # (T-1672, as T-1671).
        h["held"] = True
        h["collecting"] = None
        return []
    h["held"] = False
    invites = list(wire.get("invites", []))
    h["invites"] = set(invites)
    submitted = wire.get("devices", [])
    effective, readmit = publish_effective(submitted, h["withheld_at"], h["invites_seen"], pairs)
    h["withheld_at"] = withheld_after(h["withheld_at"], submitted, readmit)
    for i in invites:
        if i not in h["invites_seen"]:
            h["invites_seen"][i] = tick()
    h["devices"] = set(effective)
    # A browser no longer listed loses its shelf, as the relay forgets a
    # board's browsers (T-698).
    for d in [d for d in h["shelves"] if d not in h["devices"]]:
        del h["shelves"][d]
    return effective


MAIL_BATCH = 16


def mail_offered(mail, resend, limit=MAIL_BATCH):
    """The envelope ids a host is sent now, oldest first and at most
    `limit` of them (T-1672, as the relay's batch), each marked `sent`
    (T-497): what waits, and on a `collect` also what was sent and never
    answered (`resend`, T-1669), since a held host keeps it unanswered. A
    deposit's live push sends only what waits."""
    stages = ("waiting", "sent") if resend else ("waiting",)
    ids = [i for i, m in mail.items() if m["stage"] in stages][:limit]
    for i in ids:
        mail[i]["stage"] = "sent"
    return ids


def mail_frame(mail, ids):
    return {"kind": "mail", "items": [
        {"device": mail[i]["device"], "envelope": mail[i]["envelope"]} for i in ids]}


def collect_answer(h, conn):
    """A host's `collect` on its control board's record `h` from the host
    connection `conn` (T-1672, as T-1671): always answered, an empty batch
    included. Held, it gets no mail and is not subscribed; otherwise it gets
    up to a batch and that connection stays subscribed, so a later deposit
    is pushed to it. The subscription is the connection's own (T-1674)."""
    if h.get("held"):
        h["collecting"] = None
        return {"kind": "mail", "items": []}
    h["collecting"] = conn
    return mail_frame(h["mail"], mail_offered(h["mail"], True))


def collects_here(board, wire):
    """Whether a host's `collect` names the control board its connection
    publishes (T-1674, as the relay and as `collected`, `discard` and
    `shelve`): another board's, or one before any publish, goes unanswered."""
    return board is not None and wire.get("board") == board


def live_push(h):
    """What a deposit pushes to a subscribed host, or None (T-1672): only
    what waits, at most a batch, never to a held host, and only to the
    connection that collected (T-1674). The subscription stays."""
    conn = h.get("conn")
    if not conn or h.get("held") or h.get("collecting") is None or h["collecting"] is not conn[0]:
        return None
    ids = mail_offered(h["mail"], False)
    return mail_frame(h["mail"], ids) if ids else None


def host_attached(h, conn, wlock):
    """The host connection `conn` publishes the board `h`. A connection
    that replaces another starts unsubscribed: it never inherits the
    earlier one's collect (T-1674, as the relay's per-connection
    subscription)."""
    if not h.get("conn") or h["conn"][0] is not conn:
        h["collecting"] = None
    h["conn"] = (conn, wlock)


def host_left(h, conn):
    """The host connection `conn` no longer serves the board `h` (a
    disconnect, or a publish of another board): its collect subscription
    ends with it (T-1672, as T-1671)."""
    if h and h.get("conn") and h["conn"][0] is conn:
        h["conn"] = None
        h["collecting"] = None


MAIL_PENDING = ("waiting", "sent")


def take_collected(h, device, receipt):
    """A host's `collected` receipt on its board's record `h`, for the
    envelope browser `device` sent: the mail it answers, now answered, or
    None. A held host's receipt changes nothing (T-1674, as the relay); nor
    does one naming another browser's envelope, or one for an envelope
    already answered or gone, whose receipt stays (T-1679, as the relay)."""
    if h.get("held"):
        return None
    m = h["mail"].get(receipt["id"])
    if m is None or m["device"] != device or m["stage"] not in MAIL_PENDING:
        return None
    m["stage"] = "answered"
    m["receipt"] = receipt
    return m


def take_discard(h, mail_id, device):
    """Remove the matching browser's envelope when its host may discard it."""
    if h.get("held"):
        return False
    m = h["mail"].get(mail_id)
    if m is None or m["device"] != device:
        return False
    del h["mail"][mail_id]
    return True


def shelf_items(h, dev):
    """A browser's offline shelf read on a control board (T-1672, as
    T-1671): nothing while the board's host is held or the browser is not
    served; the shelf itself is kept."""
    if h is None or h.get("held") or dev not in h["devices"]:
        return []
    return list(h["shelves"].get(dev, {}).values())


def withheld_after(withheld_at, submitted, readmit):
    """What the control board still holds out after a `host` publish it took
    (T-1665, as T-1664, Carbon review B2): a browser the publish left out is
    held out no more, nor is one it re-admitted; the rest stay."""
    listed = set(submitted)
    return {d: t for d, t in withheld_at.items() if d in listed and d not in readmit}


def welcome_verdict(board, h, target):
    """Whether a host's `welcome` reaches its peer (T-1653): only a peer
    that asked this host's control board, whose browser that board's last
    taken publish lists, as the relay took it (T-1665: a browser withheld
    is not). A welcome to a browser not listed yet is dropped, so a host
    must welcome only after the relay took its list."""
    return (target is not None and h is not None and board is not None
            and target.get("board") == board and target.get("device") in h["devices"])


TEAM_KINDS = {
    "whoami", "boards", "create_board", "unshare", "leave", "mint_invite", "join", "members",
    "put_keys", "my_keys", "revoke", "head", "put", "sync", "mint_link", "claim_link",
    "confirm_link", "seat_devices", "release_seat_device", "revoke_control_peer",
}


def device_id_of(public):
    h = hashlib.sha256()
    h.update(b"mesimon-team device v1\x00")
    h.update(bytes.fromhex(public["sign"]))
    return h.digest()[:16].hex()


def ws_send(sock, lock, payload_str):
    raw = payload_str.encode("utf-8")
    n = len(raw)
    if n < 126:
        hdr = bytes([0x81, n])
    elif n < 65536:
        hdr = struct.pack("!BBH", 0x81, 126, n)
    else:
        hdr = struct.pack("!BBQ", 0x81, 127, n)
    with lock:
        sock.sendall(hdr + raw)


def recv_exact(sock, n):
    buf = bytearray()
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise EOFError
        buf.extend(chunk)
    return bytes(buf)


def ws_recv(sock, lock):
    while True:
        b0, b1 = recv_exact(sock, 2)
        opcode = b0 & 0x0F
        masked = (b1 & 0x80) != 0
        ln = b1 & 0x7F
        if ln == 126:
            (ln,) = struct.unpack("!H", recv_exact(sock, 2))
        elif ln == 127:
            (ln,) = struct.unpack("!Q", recv_exact(sock, 8))
        mask = recv_exact(sock, 4) if masked else b""
        data = bytearray(recv_exact(sock, ln))
        if masked:
            for i in range(ln):
                data[i] ^= mask[i & 3]
        if opcode == 0x8:  # Close
            return None
        if opcode == 0x9:  # Ping -> Pong
            with lock:
                sock.sendall(bytes([0x8A, len(data)]) + bytes(data))
            continue
        if opcode == 0xA:  # Pong
            continue
        if opcode == 0x1:  # Text
            return data.decode("utf-8")


def main():
    state_dir = sys.argv[1]
    web_root = sys.argv[2] if len(sys.argv) > 2 else ""
    cert_pem = os.path.join(state_dir, "relay-cert.pem")
    key_pem = os.path.join(state_dir, "relay-key.pem")
    subprocess.run(
        ["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", key_pem],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    subprocess.run(
        [
            "openssl", "req", "-new", "-x509", "-key", key_pem, "-out", cert_pem,
            "-days", "1", "-subj", "/CN=127.0.0.1",
        ],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    der = ssl.PEM_cert_to_DER_cert(open(cert_pem).read())
    pin = hashlib.sha256(der).hexdigest()

    tls_srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    tls_srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    tls_srv.bind(("127.0.0.1", 0))
    tls_srv.listen(16)
    tls_port = tls_srv.getsockname()[1]

    http_srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    http_srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    http_srv.bind(("127.0.0.1", 0))
    http_srv.listen(16)
    http_port = http_srv.getsockname()[1]
    origin = f"http://127.0.0.1:{http_port}"

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(cert_pem, key_pem)

    mu = threading.Lock()
    teams = {"devices": {}, "seats": {}, "boards": {}}
    # Remote Control, per control board (T-1612): each host connection is
    # keyed by the board its `host` frame publishes, with that frame's
    # devices as the board's ACL, and a shelf and a mailbox per board that
    # outlive the host's connection, so a browser reads a stopped host's
    # shelf and leaves it mail.
    state = {
        "hosts": {},           # control board hex -> see `control_board`
        "browsers": {},        # cred_hex -> {"device": dev_hex, "name": str, "public": dict}
        "peers": {},           # peer_id -> {"conn": (sock, lock), "device": dev, "board": hex | None}
        "next_peer": 1,
        "registrations": {},
        "clock": 0,
    }

    def control_board(board):
        """The relay's record of one control board (under `mu`)."""
        return state["hosts"].setdefault(board, {
            "conn": None, "device": None, "devices": set(), "invites": set(),
            "collecting": None, "held": False, "mail": {}, "shelves": {},
            # T-1665: when each browser was withdrawn here, and when each
            # invite was first listed, on one clock.
            "withheld_at": {}, "invites_seen": {},
            # T-2072: device -> the `attach` frame that named it, and the
            # devices this board's host asked to be forgotten, in order.
            "attached": {}, "forgotten": [],
        })

    def tick():
        state["clock"] += 1
        return state["clock"]

    def dump_control():
        """`relay-control.json`: what each control board holds now (under `mu`)."""
        out = {}
        for board, h in state["hosts"].items():
            live = sorted({p["device"] for p in state["peers"].values() if p["board"] == board})
            out[board] = {
                "host": h["device"],
                "online": h["conn"] is not None,
                "devices": sorted(h["devices"]),
                "shelves": {d: len(items) for d, items in h["shelves"].items() if items},
                "mail": [{"id": i, "device": m["device"], "stage": m["stage"]} for i, m in h["mail"].items()],
                "live": live,
                "attached": h["attached"],
                "forgotten": h["forgotten"],
            }
        path = os.path.join(state_dir, "relay-control.json")
        with open(path + ".tmp", "w") as f:
            json.dump(out, f, sort_keys=True)
        os.replace(path + ".tmp", path)

    def host_of_board(board):
        h = state["hosts"].get(board)
        return h["conn"] if h else None

    def send_mail(board):
        """A deposit's live push to a subscribed, connected host (under
        `mu`): `live_push`."""
        h = state["hosts"].get(board)
        frame = live_push(h) if h else None
        if frame is not None:
            ws_send(h["conn"][0], h["conn"][1], json.dumps(frame))

    def purge_control_peer(board, browser):
        """`revoke_control_peer`: the browser leaves the board's ACL, its
        shelf and mail there go, and its live connections to it close, the
        host away or not (under `mu`)."""
        h = state["hosts"].get(board)
        if h is None:
            return False
        h["devices"].discard(browser)
        h.setdefault("withheld_at", {})[browser] = tick()
        h["shelves"].pop(browser, None)
        for i in [i for i, m in h["mail"].items() if m["device"] == browser]:
            del h["mail"][i]
        for pid, p in list(state["peers"].items()):
            if p["board"] == board and p["device"] == browser:
                p["board"] = None
                try:
                    p["conn"][0].shutdown(socket.SHUT_RDWR)
                except Exception:
                    pass
                try:
                    p["conn"][0].close()
                except Exception:
                    pass
        dump_control()
        return True

    def register(req):
        code = req.get("code")
        device = device_id_of(req["public"])
        with mu:
            if device in state["registrations"]:
                resp = {"kind": "error", "code": "denied"}
            elif code is None:
                resp = {"kind": "error", "code": "code_required"}
            elif code == "MSMN-TEST-MANY" or (code == "MSMN-TEST-ONCE" and not state["registrations"]):
                credential = secrets.token_hex(32)
                state["registrations"][device] = credential
                teams["devices"][device] = {
                    "public": req["public"],
                    "name": req.get("display_name", ""),
                    "registered_at": int(time.time()),
                }
                teams["seats"][device] = {device}
                resp = {"kind": "registered", "device": device, "credential": credential}
            else:
                resp = {"kind": "error", "code": "code_invalid"}
        # Hold the reply while the test checks what another board can see or do.
        gate = os.path.join(state_dir, "register-pending")
        if os.path.exists(gate):
            with open(os.path.join(state_dir, "register-arrived"), "w"):
                pass
            while os.path.exists(gate):
                time.sleep(0.01)
        return resp

    teams_mu = threading.Lock()

    def caller_of(frame):
        cred = frame.get("credential")
        with mu:
            for dev, c in state["registrations"].items():
                if c == cred:
                    return dev
        return None

    def member_json(board, dev):
        m = board["members"][dev]
        out = {
            "device": dev,
            "public": m["public"],
            "display_name": m["name"],
            "role": m["role"],
            "status": m["status"],
            "proof": m.get("proof"),
            "epochs": sorted(m["epochs"]),
        }
        if m.get("standing", "active") != "active":
            out["standing"] = m["standing"]
        if m.get("link_proof"):
            out["link_proof"] = m["link_proof"]
        return out

    def head_of(board):
        return {"seq": board["seq"], "epoch": board["epoch"], "rotation_required": board["rotation_required"]}

    def standing(board, dev):
        """`None` for a stranger, else the member row."""
        m = board["members"].get(dev)
        if m is None or m["status"] != "active":
            return None
        return m

    def writer(board, dev, owner=False):
        """An active member past its link confirmation, of the role asked."""
        m = standing(board, dev)
        if m is None or m.get("standing", "active") != "active":
            return None
        if owner and m["role"] != "owner":
            return None
        if m["role"] == "viewer":
            return None
        return m

    def seat_of(dev):
        return teams["seats"].setdefault(dev, {dev})

    def apply_injection():
        path = os.path.join(state_dir, "inject.json")
        if not os.path.exists(path):
            return
        spec = json.load(open(path))
        board = teams["boards"].get(spec["board"])
        if board is not None:
            for m in spec.get("members", []):
                teams["devices"].setdefault(m["device"], {"public": m["public"], "name": m["display_name"],
                                                          "registered_at": 0})
                board["members"][m["device"]] = {
                    "public": m["public"], "name": m["display_name"], "role": m["role"],
                    "status": "active", "standing": "active", "epochs": set(), "proof": None,
                }
            for w in spec.get("keys", []):
                board["keys"][(w["recipient"], w["epoch"])] = w
                if w["recipient"] in board["members"]:
                    board["members"][w["recipient"]]["epochs"].add(w["epoch"])
            if "epoch" in spec:
                board["epoch"] = max(board["epoch"], spec["epoch"])
            for r in spec.get("records", []):
                current = board["objects"].get(r["object"])
                revision = r.get("revision") or (current["revision"] if current else 0) + 1
                board["seq"] += 1
                board["objects"][r["object"]] = {
                    "object": r["object"], "revision": revision, "seq": board["seq"], "record": r["record"],
                }
        os.replace(path, os.path.join(state_dir, "inject.done"))

    def teams_call(frame, kind, req):
        """A Teams request, or `None` for one this stand-in does not serve."""
        with teams_mu:
            apply_injection()
            dev = caller_of(frame)
            if kind == "team_capabilities":
                return {"kind": "team_capabilities", "version": 1, "frame_safe_sync": True,
                        "seat_plane": True, "link_v2": True}
            if dev is None:
                return err("denied") if kind in TEAM_KINDS else None
            boards = teams["boards"]
            if kind == "whoami":
                return {"kind": "device", "device": dev, "display_name": teams["devices"].get(dev, {}).get("name", "")}
            if kind == "boards":
                out = []
                for bid, board in boards.items():
                    m = standing(board, dev)
                    if m is not None:
                        out.append({"board": bid, "role": m["role"], "head": head_of(board),
                                    "owner_name": board["members"][board["genesis"]]["name"]})
                return {"kind": "boards", "boards": out}
            if kind == "create_board":
                bid = secrets.token_hex(16)
                info = teams["devices"][dev]
                boards[bid] = {
                    "genesis": dev, "epoch": 0, "rotation_required": False, "seq": 0,
                    "members": {dev: {"public": info["public"], "name": info["name"], "role": "owner",
                                      "status": "active", "standing": "active", "epochs": set(), "proof": None}},
                    "keys": {}, "objects": {}, "ops": {}, "invites": {}, "links": {},
                }
                return {"kind": "board_created", "board": bid}
            if kind == "seat_devices":
                devices = []
                for d in sorted(seat_of(dev)):
                    info = teams["devices"].get(d, {})
                    devices.append({"device": d, "display_name": info.get("name", ""),
                                    "registered_at": info.get("registered_at", 0), "current": d == dev})
                return {"kind": "seat_devices", "limit": SEAT_LIMIT, "devices": devices}
            if kind == "release_seat_device":
                # A lost sibling, or the caller itself as it signs out (C2).
                target = req["device"]
                seat = seat_of(dev)
                if target not in seat:
                    return err("denied")
                seat.discard(target)
                teams["seats"][target] = {target}
                return {"kind": "ok"}
            if kind == "join":
                # Invite v2 (T-1627): the join carries the claim id, never the
                # secret, and the relay finds the invite by its hash.
                hashed = sha256(b"mesimon-team invite-id-hash v2\x00", bytes.fromhex(req["secret"])).hex()
                for bid, board in boards.items():
                    invite = board["invites"].get(hashed)
                    if invite and not invite.get("used") and invite["expires"] > time.time():
                        invite["used"] = True
                        info = teams["devices"][dev]
                        board["members"][dev] = {"public": info["public"], "name": info["name"],
                                                 "role": invite["role"], "status": "active",
                                                 "standing": "active", "epochs": set(), "proof": req["proof"]}
                        inviter = invite.get("owner", board["genesis"])
                        return {"kind": "joined", "board": bid, "role": invite["role"],
                                "owner": member_json(board, inviter)}
                return err("invite_invalid")
            if kind == "claim_link":
                hashed = sha256(b"mesimon-team link-id-hash v2\x00", bytes.fromhex(req["claim_id"])).hex()
                for bid, board in boards.items():
                    link = board["links"].get(hashed)
                    if link and not link.get("claimed") and link["expires"] > time.time():
                        link["claimed"] = dev
                        info = teams["devices"][dev]
                        board["members"][dev] = {"public": info["public"], "name": info["name"],
                                                 "role": "viewer", "status": "active",
                                                 "standing": "pending_link", "epochs": set(),
                                                 "proof": None, "link_proof": req["proof"]}
                        return {"kind": "linked", "board": bid, "granter": member_json(board, link["granter"]),
                                "granter_tag": link["tag"]}
                return err("link_invalid")
            # Remote Control's own requests (`control_info`, …) are no
            # board's, from a signed-in Teams device too.
            if kind not in TEAM_KINDS or not isinstance(req, dict):
                return None
            board_id = req.get("board") or req.get("team_board")
            board = boards.get(board_id)
            if board is None:
                return err("not_found")
            if kind == "members":
                if board["members"].get(dev) is None:
                    return err("denied")
                return {"kind": "members", "members": [member_json(board, d) for d in sorted(board["members"])]}
            if kind == "head":
                if standing(board, dev) is None:
                    return err("denied")
                return {"kind": "head", "head": head_of(board)}
            if kind == "my_keys":
                if standing(board, dev) is None:
                    return err("denied")
                return {"kind": "keys", "wrapped": [w for (r, _), w in sorted(board["keys"].items()) if r == dev]}
            if kind == "sync":
                m = standing(board, dev)
                if m is None:
                    return err("denied")
                owner = m["role"] == "owner" and m.get("standing", "active") == "active"
                after = req["after"]
                ordered = sorted((o for o in board["objects"].values() if o["seq"] > after), key=lambda o: o["seq"])
                out, used, nxt = [], 0, after
                for o in ordered[: req["limit"]]:
                    oid = bytes.fromhex(o["object"])
                    if oid[:6] == b"\x00" * 6 and oid[6] == 0x03 and not owner:
                        nxt = o["seq"]
                        continue
                    size = len(json.dumps(o))
                    if out and used + size > SYNC_BYTES:
                        break
                    used += size
                    out.append(o)
                    nxt = o["seq"]
                more = any(o["seq"] > nxt for o in ordered)
                return {"kind": "records", "records": out, "next": nxt, "more": more}
            if kind == "revoke_control_peer":
                if not writer(board, dev, owner=True):
                    return err("denied")
                # Only a control board a computer of the caller's own seat
                # runs, bound to this team board by its host (T-1627), or one
                # a seat sibling just revoked from this board ran: its
                # browsers are withdrawn from it after it left the seat.
                with mu:
                    h = state["hosts"].get(req["control_board"])
                    host = h["device"] if h else None
                    locked = unbound_control_verdict(h, board_id, board, teams["boards"])
                    if locked is not None:
                        return err(locked)
                    sibling = host in seat_of(dev)
                    hm = board["members"].get(host)
                    revoked_sibling = hm is not None and hm["role"] == "owner" and hm["status"] != "active"
                    if not (sibling or revoked_sibling):
                        return err("denied")
                    purge_control_peer(req["control_board"], req["browser"])
                return {"kind": "ok"}
            if kind == "leave":
                if dev not in board["members"]:
                    return err("not_found")
                if dev == board["genesis"]:
                    return err("denied")
                board["members"][dev]["status"] = "left"
                for key in [k for k in board["keys"] if k[0] == dev]:
                    del board["keys"][key]
                return {"kind": "ok"}
            # Everything below writes: a pending link reads and never writes.
            if kind in ("unshare", "mint_invite", "mint_link", "confirm_link", "revoke", "put_keys"):
                if writer(board, dev, owner=True) is None:
                    return err("denied")
            if kind == "unshare":
                del boards[board_id]
                return {"kind": "ok"}
            if kind == "mint_invite":
                # The owner that minted it is the one the joiner hears of: a
                # co-owner's code names the co-owner (C2).
                board["invites"][req["secret_hash"]] = {"role": req["role"], "owner": dev,
                                                        "expires": time.time() + INVITE_TTL}
                return {"kind": "invite_minted", "invite": secrets.token_hex(16),
                        "expires_at": int(time.time()) + INVITE_TTL}
            if kind == "mint_link":
                expires = int(time.time()) + LINK_TTL
                board["links"][req["claim_id_hash"]] = {"granter": dev, "tag": req["granter_tag"], "expires": expires}
                return {"kind": "link_minted", "expires_at": expires}
            if kind == "confirm_link":
                target = req["device"]
                m = board["members"].get(target)
                if m is None or m["status"] != "active":
                    return err("not_found")
                seat = seat_of(dev)
                if m.get("standing") != "pending_link":
                    # A confirmation asked again after a restart (A6).
                    return {"kind": "ok"} if target in seat else err("denied")
                if len(seat) >= SEAT_LIMIT:
                    return err("seat_full")
                m["standing"] = "active"
                m["role"] = "owner"
                m.pop("link_proof", None)
                teams["seats"].get(target, set()).discard(target)
                seat.add(target)
                teams["seats"][target] = seat
                return {"kind": "ok"}
            if kind == "revoke":
                target = req["device"]
                if target == dev:
                    return err("denied")
                # One that left still held the keys it had: rotate all the same.
                if target in board["members"]:
                    board["members"][target]["status"] = "revoked"
                board["rotation_required"] = True
                # Every control board the removed computer bound to this
                # board loses its browsers (T-1631).
                with mu:
                    for cb, h in list(state["hosts"].items()):
                        if h["device"] == target and h.get("team_board") == board_id:
                            for browser in list(h["devices"]):
                                purge_control_peer(cb, browser)
                return {"kind": "ok"}
            if kind == "put_keys":
                epoch = req["epoch"]
                rotation = epoch == board["epoch"] + 1
                if not (rotation or epoch == board["epoch"]):
                    return err("stale_epoch")
                wrapped = req["wrapped"]
                if any(w["epoch"] > epoch for w in wrapped):
                    return err("invalid_request")
                # Never overwritten (A3, as C2): a row already there with other
                # bytes (a rotation that lost to a sibling's) is stale, and so
                # is a handout at an epoch no rotation keyed.
                if any(board["keys"].get((w["recipient"], w["epoch"]), w) != w for w in wrapped):
                    return err("stale_revision")
                if not rotation and epoch > 0 and not any(k[1] == epoch for k in board["keys"]):
                    return err("stale_revision")
                for w in wrapped:
                    key = (w["recipient"], w["epoch"])
                    if key in board["keys"] or w["recipient"] not in board["members"]:
                        continue
                    board["keys"][key] = w
                    board["members"][w["recipient"]]["epochs"].add(w["epoch"])
                if rotation:
                    board["epoch"] = epoch
                    board["rotation_required"] = False
                return {"kind": "ok"}
            if kind == "put":
                m = writer(board, dev)
                if m is None:
                    return err("denied")
                obj = req["object"]
                oid = bytes.fromhex(obj)
                # Reserved ids are an owner's, but for an attachment chunk
                # (plane 0x01), which any writer may create, never overwrite.
                chunk_create = oid[6] == 0x01 and req.get("expected") is None
                if oid[:6] == b"\x00" * 6 and m["role"] != "owner" and not chunk_create:
                    return err("denied")
                if board["rotation_required"]:
                    return err("rotation_required")
                record = req["record"]
                if record["epoch"] < board["epoch"]:
                    return err("stale_epoch")
                if oid[:8] == b"\x00" * 6 + b"\x03\x00" and os.path.exists(os.path.join(state_dir, "vault-unavailable")):
                    return err("unavailable")
                # Hold an owner's ticket update behind another computer's put.
                if (req.get("expected") is not None and oid[:6] != bytes(6)
                        and os.path.exists(os.path.join(state_dir, "hold-updates-" + dev))):
                    return err("unavailable")
                payload = json.dumps([obj, req.get("expected"), record], sort_keys=True)
                done = board["ops"].get(req["operation"])
                if done is not None:
                    return done[1] if done[0] == payload else err("operation_mismatch")
                current = board["objects"].get(obj)
                if (current["revision"] if current else None) != req.get("expected"):
                    return err("stale_revision")
                revision = (req.get("expected") or 0) + 1
                board["seq"] += 1
                board["objects"][obj] = {"object": obj, "revision": revision, "seq": board["seq"], "record": record}
                resp = {"kind": "accepted", "receipt": {"object": obj, "revision": revision, "seq": board["seq"]}}
                board["ops"][req["operation"]] = (payload, resp)
                return resp
            return None

    def handle_tls(raw):
        try:
            with ctx.wrap_socket(raw, server_side=True) as conn:
                line = b""
                while not line.endswith(b"\n"):
                    chunk = conn.recv(4096)
                    if not chunk:
                        return
                    line += chunk
                with open(os.path.join(state_dir, "relay-frames.log"), "ab") as log:
                    log.write(line)
                frame = json.loads(line.decode("utf-8"))
                req = frame.get("request", {})
                kind = req if isinstance(req, str) else req.get("kind")
                team_resp = None if kind in ("register", "redeem", "grant") else teams_call(frame, kind, req)
                if team_resp is not None:
                    resp = team_resp
                elif kind == "register":
                    resp = register(req)
                elif kind == "redeem":
                    with mu:
                        known = frame.get("credential") in state["registrations"].values()
                    if known and req.get("code") == "MSMN-TEST-RENEW":
                        resp = {"kind": "ok"}
                    else:
                        resp = {"kind": "error", "code": "code_invalid"}
                elif kind == "grant":
                    resp = {"kind": "grant", "until": None}
                elif kind == "control_info":
                    resp = {"kind": "control_info", "version": 1, "origin": origin}
                elif kind == "control_mail":
                    resp = {"kind": "control_mail", "version": 1}
                elif kind == "control_shelf":
                    resp = {"kind": "control_shelf", "version": 1}
                elif kind == "control_push" and os.path.exists(os.path.join(state_dir, "push-v1")):
                    resp = {"kind": "control_push", "version": 1}
                elif kind == "control_attach":
                    resp = {"kind": "control_attach", "version": 1}
                elif kind == "boards":
                    resp = {"kind": "boards", "boards": []}
                else:
                    resp = {"kind": "error", "code": "invalid_request"}
                conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                try:
                    conn.unwrap()
                except Exception:
                    pass
        except Exception:
            with open(os.path.join(state_dir, "relay-err.log"), "a") as err:
                err.write(traceback.format_exc() + "\n")
        finally:
            try:
                raw.close()
            except Exception:
                pass

    def accept_tls():
        while True:
            conn, _ = tls_srv.accept()
            threading.Thread(target=handle_tls, args=(conn,), daemon=True).start()

    def serve_static(conn, path_str):
        rel = path_str.lstrip("/") or "index.html"
        full = os.path.realpath(os.path.join(web_root, rel))
        if not web_root or not full.startswith(os.path.realpath(web_root)) or not os.path.isfile(full):
            conn.sendall(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            return
        body = open(full, "rb").read()
        ext = os.path.splitext(full)[1]
        ctype = MIME.get(ext) or mimetypes.guess_type(full)[0] or "application/octet-stream"
        hdr = (
            f"HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\n"
            f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n"
        ).encode("utf-8")
        conn.sendall(hdr + body)

    def handle_ws(conn, headers):
        key = headers.get("sec-websocket-key", "")
        accept = base64.b64encode(hashlib.sha1((key + WS_GUID).encode()).digest()).decode()
        conn.sendall(
            (
                "HTTP/1.1 101 Switching Protocols\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                f"Sec-WebSocket-Accept: {accept}\r\n\r\n"
            ).encode("utf-8")
        )
        wlock = threading.Lock()
        first = ws_recv(conn, wlock)
        if first is None:
            return
        auth = json.loads(first)
        cred = auth.get("credential")
        reg = auth.get("register")

        # A host connects with its relay credential, which no browser holds.
        with mu:
            is_browser_cred = cred in state["browsers"] if cred else False
            host_dev = next((d for d, c in state["registrations"].items() if c == cred), None)

        if cred and not is_browser_cred:
            serve_host(conn, wlock, host_dev or "00" * 16)
            return
        serve_browser(conn, wlock, reg, cred, is_browser_cred)

    def serve_host(conn, wlock, dev):
        ws_send(conn, wlock, json.dumps({"kind": "authenticated", "device": dev, "credential": None}))
        board = None
        try:
            while True:
                msg = ws_recv(conn, wlock)
                if msg is None:
                    break
                wire = json.loads(msg)
                kind = wire.get("kind")
                with mu:
                    if kind in ("host", "push_host"):
                        if kind == "push_host":
                            with open(os.path.join(state_dir, "push-host.log"), "a") as log:
                                log.write(msg + "\n")
                        # A computer removed from a team board publishes no
                        # control board bound to it, nor unbinds one it bound
                        # (T-1631).
                        # Nor rebinds a control board bound to a live team
                        # board to another one (T-1636): refused, unanswered
                        # by `published`.
                        bound = state["hosts"].get(wire["board"], {}).get("team_board")
                        refused, binding, purge = host_publish_verdict(
                            dev, wire.get("team_board"), bound, teams["boards"])
                        if refused:
                            # Said before the close, and the connection ends
                            # (T-1635); a revoked host's board keeps nothing.
                            h = state["hosts"].get(wire["board"])
                            if purge and h is not None and h["device"] == dev:
                                h["devices"] = set()
                                h["invites"] = set()
                                h["shelves"] = {}
                                h["mail"] = {}
                            ws_send(conn, wlock, json.dumps({"kind": "error", "code": refused}))
                            dump_control()
                            break
                        if board is not None and board != wire["board"]:
                            host_left(state["hosts"].get(board), conn)
                        board = wire["board"]
                        h = control_board(board)
                        host_attached(h, conn, wlock)
                        h["device"] = dev
                        # The team board this control board serves (T-1627),
                        # kept while it is live (T-1636).
                        h["team_board"] = binding
                        # A withdrawn browser stays out until a fresh
                        # pairing re-admits it (T-1665, as T-1664); a held
                        # publish lets go of nothing (T-1669, as T-1668).
                        pairs = {}
                        for p in state["peers"].values():
                            if p["board"] == board and p.get("pair_hash") and not p.get("admitted"):
                                pairs.setdefault(p["device"], []).append(p["pair_hash"])
                        effective = take_host_publish(
                            h, wire, live_binding(binding, teams["boards"]), pairs, tick)
                        ws_send(conn, wlock, json.dumps({"kind": "published", "devices": effective}))
                    elif kind == "collect" and collects_here(board, wire):
                        h = control_board(board)
                        ws_send(conn, wlock, json.dumps(collect_answer(h, conn)))
                    elif kind == "collected" and board is not None:
                        h = control_board(board)
                        r = wire["receipt"]
                        m = take_collected(h, wire["device"], r)
                        if m is not None:
                            for p in state["peers"].values():
                                if p["board"] == board and p["device"] == m["device"] and p.get("subscribed"):
                                    ws_send(p["conn"][0], p["conn"][1],
                                            json.dumps({"kind": "receipt", "board": board, "receipt": r}))
                    elif kind == "discard" and board is not None:
                        take_discard(control_board(board), wire["id"], wire["device"])
                    elif kind == "shelve" and board is not None:
                        h = control_board(board)
                        device = wire["device"]
                        if device in h["devices"]:
                            shelf = h["shelves"].setdefault(device, {})
                            keep = set(wire.get("keep", []))
                            for slot in [k for k in shelf if k not in keep]:
                                del shelf[slot]
                            item = wire.get("item")
                            if item is not None and item["id"] in keep:
                                shelf[item["id"]] = item
                    elif kind == "attach" and board is not None:
                        # T-2072: this connection's board joins what holds
                        # `anchor_device` on another board of the same host.
                        # The sealed key is kept as it came, unopened, and
                        # the answer names the device of the try.
                        device = device_id_of(wire["public"])
                        anchor = state["hosts"].get(wire["anchor_board"])
                        known = anchor is not None and anchor["device"] == dev and (
                            wire["anchor_device"] in anchor["devices"])
                        if not known or wire["anchor_board"] == board:
                            ws_send(conn, wlock, json.dumps(
                                {"kind": "attach_refused", "device": device, "code": "gone"}))
                        else:
                            control_board(board)["attached"][device] = {
                                k: wire[k] for k in
                                ("anchor_board", "anchor_device", "public", "switches", "envelope")}
                            ws_send(conn, wlock, json.dumps({"kind": "attached", "device": device}))
                    elif kind == "forget" and board is not None:
                        h = control_board(board)
                        for device in wire["devices"]:
                            h["attached"].pop(device, None)
                            h["forgotten"].append(device)
                        ws_send(conn, wlock, json.dumps(
                            {"kind": "forgotten", "devices": wire["devices"]}))
                    elif kind in ("welcome", "packet", "close"):
                        target = state["peers"].get(wire.get("peer"))
                        # The unlisted-child check (T-1653).
                        if kind == "welcome" and not welcome_verdict(
                                board, state["hosts"].get(board), target):
                            target = None
                        if target and kind == "welcome":
                            target["admitted"] = True
                        if target:
                            psock, plock = target["conn"]
                            if kind == "close":
                                try:
                                    psock.close()
                                except Exception:
                                    pass
                            else:
                                ws_send(psock, plock, json.dumps(wire))
                    dump_control()
        finally:
            with mu:
                if board is not None:
                    host_left(state["hosts"].get(board), conn)
                dump_control()

    def serve_browser(conn, wlock, reg, cred, is_browser_cred):
        if reg:
            pub = reg["public"]
            dev_hex = device_id_of(pub)
            cred_hex = secrets.token_hex(32)
            info = {"device": dev_hex, "name": reg.get("name", "Phone"), "public": pub}
            with mu:
                state["browsers"][cred_hex] = info
            ws_send(conn, wlock, json.dumps({
                "kind": "authenticated",
                "device": dev_hex,
                "credential": cred_hex,
            }))
        elif is_browser_cred:
            with mu:
                info = state["browsers"][cred]
            ws_send(conn, wlock, json.dumps({
                "kind": "authenticated",
                "device": info["device"],
                "credential": None,
            }))
        else:
            ws_send(conn, wlock, json.dumps({"kind": "error", "code": "denied"}))
            return

        dev = info["device"]
        with mu:
            peer_id = f"peer-{state['next_peer']}"
            state["next_peer"] += 1
            me = {"conn": (conn, wlock), "device": dev, "board": None}
            state["peers"][peer_id] = me

        def reply(payload):
            ws_send(conn, wlock, json.dumps(payload))

        def to_host(board, payload):
            target = host_of_board(board)
            if target:
                ws_send(target[0], target[1], json.dumps(payload))

        try:
            while True:
                msg = ws_recv(conn, wlock)
                if msg is None:
                    break
                wire = json.loads(msg)
                kind = wire.get("kind")
                with mu:
                    if kind == "pair":
                        # By the invite's hash; one host alone takes any pair.
                        boards = [b for b, h in state["hosts"].items() if wire["hash"] in h["invites"] and h["conn"]]
                        if not boards:
                            boards = [b for b, h in state["hosts"].items() if h["conn"]]
                            boards = boards if len(boards) == 1 else []
                        if not boards:
                            reply({"kind": "error", "code": "offline"})
                            continue
                        me["board"] = boards[0]
                        me["pair_hash"] = wire["hash"]
                        me["admitted"] = False
                        to_host(boards[0], {
                            "kind": "peer", "peer": peer_id, "device": dev, "name": info["name"],
                            "public": wire["public"], "proof": wire["proof"], "challenge": wire["challenge"],
                        })
                    elif kind == "connect":
                        h = state["hosts"].get(wire["board"])
                        if h is None or dev not in h["devices"] or (h["device"] not in (None, "00" * 16) and h["device"] != wire["host"]):
                            reply({"kind": "error", "code": "denied"})
                            continue
                        if not h["conn"]:
                            reply({"kind": "error", "code": "offline"})
                            continue
                        me["board"] = wire["board"]
                        to_host(wire["board"], {
                            "kind": "peer", "peer": peer_id, "device": dev, "name": info["name"],
                            "public": wire["public"], "proof": None, "challenge": wire["challenge"],
                        })
                    elif kind == "packet":
                        if me["board"] is not None:
                            to_host(me["board"], {"kind": "packet", "peer": peer_id, "record": wire["record"]})
                    elif kind == "deposit":
                        h = state["hosts"].get(wire["board"])
                        env = wire["envelope"]
                        if h is None or dev not in h["devices"]:
                            reply({"kind": "refused", "id": env["id"], "code": "denied"})
                            continue
                        h["mail"][env["id"]] = {"device": dev, "envelope": env, "stage": "waiting", "receipt": None}
                        reply({"kind": "deposited", "id": env["id"]})
                        send_mail(wire["board"])
                    elif kind == "withdraw":
                        h = state["hosts"].get(wire["board"])
                        m = h["mail"].get(wire["id"]) if h else None
                        removed = m is not None and m["device"] == dev and m["stage"] == "waiting"
                        if removed:
                            del h["mail"][wire["id"]]
                        reply({"kind": "withdrawn", "id": wire["id"], "removed": removed})
                    elif kind == "sync":
                        h = state["hosts"].get(wire["board"])
                        me["subscribed"] = True
                        items = []
                        for i in wire.get("ids", []):
                            m = h["mail"].get(i) if h else None
                            if m is None or m["device"] != dev:
                                items.append({"id": i, "stage": "gone"})
                            else:
                                item = {"id": i, "stage": m["stage"]}
                                if m["receipt"] is not None:
                                    item["receipt"] = m["receipt"]
                                items.append(item)
                        reply({"kind": "mailbox", "board": wire["board"], "items": items})
                    elif kind == "peek":
                        items = shelf_items(state["hosts"].get(wire["board"]), dev)
                        reply({"kind": "shelf", "board": wire["board"], "items": items, "last": True})
                    dump_control()
        finally:
            with mu:
                state["peers"].pop(peer_id, None)
                board = me["board"]
                target = host_of_board(board) if board else None
                dump_control()
            if target:
                try:
                    ws_send(target[0], target[1], json.dumps({"kind": "gone", "peer": peer_id}))
                except Exception:
                    pass

    def handle_http(conn):
        try:
            raw = b""
            while b"\r\n\r\n" not in raw:
                chunk = conn.recv(4096)
                if not chunk:
                    return
                raw += chunk
            head = raw.split(b"\r\n\r\n", 1)[0].decode("utf-8", "replace")
            lines = head.split("\r\n")
            parts = lines[0].split(" ")
            path_str = parts[1].split("?", 1)[0] if len(parts) > 1 else "/"
            headers = {}
            for l in lines[1:]:
                if ":" in l:
                    k, v = l.split(":", 1)
                    headers[k.strip().lower()] = v.strip()
            if path_str == "/control" and headers.get("upgrade", "").lower() == "websocket":
                handle_ws(conn, headers)
            else:
                serve_static(conn, path_str)
        except Exception:
            pass
        finally:
            try:
                conn.close()
            except Exception:
                pass

    def accept_http():
        while True:
            conn, _ = http_srv.accept()
            threading.Thread(target=handle_http, args=(conn,), daemon=True).start()

    threading.Thread(target=accept_tls, daemon=True).start()
    threading.Thread(target=accept_http, daemon=True).start()

    info_path = os.path.join(state_dir, "relay-info.json")
    with open(info_path + ".tmp", "w") as out:
        json.dump({"tls_port": tls_port, "http_port": http_port, "origin": origin, "pin": pin}, out)
    os.replace(info_path + ".tmp", info_path)

    threading.Event().wait()


if __name__ == "__main__":
    main()
