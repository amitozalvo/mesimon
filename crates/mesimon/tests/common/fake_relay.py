#!/usr/bin/env python3
"""Minimal local loopback stand-in for `mesimon_team`'s public client wire
contract (used in `agy_e2e.rs`, `relay_sign_in_e2e.rs`, `team_link_e2e.rs` and
local browser verification). Zero relay internals: routes opaque JSON frames
between local host daemons and local browser clients on 127.0.0.1, and keeps
Teams boards (members, wrapped keys, sealed records, link codes and seats) in
memory, as the public wire describes them (T-1612).

Seams, files in the state directory:
- `register-pending`: hold a registration's answer while it exists.
- `vault-unavailable`: answer `unavailable` to a put of the seat vault.
- `inject.json`: before the next request, add the members, wrapped keys and
  records it names to a board (a stand-in for a relay that lies), then
  rename it `inject.done`.
- `relay-frames.log`: every request line, as it arrived.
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
    state = {
        "host": None,          # (sock, lock)
        "host_device": "00" * 16,
        "board": None,
        "invites": set(),
        "devices": set(),
        "browsers": {},        # cred_hex -> {"device": dev_hex, "name": str, "public": dict}
        "peers": {},           # peer_id -> (sock, lock)
        "next_peer": 1,
        "registrations": {},
    }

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
                hashed = sha256(b"mesimon-team invite v1\x00", bytes.fromhex(req["secret"])).hex()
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
                return {"kind": "ok"} if writer(board, dev, owner=True) else err("denied")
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

        # Host connection (uses its pre-saved host credential, not in browsers map).
        with mu:
            is_browser_cred = cred in state["browsers"] if cred else False

        if cred and not is_browser_cred:
            with mu:
                state["host"] = (conn, wlock)
                dev = state["host_device"]
            ws_send(conn, wlock, json.dumps({"kind": "authenticated", "device": dev, "credential": None}))
            try:
                while True:
                    msg = ws_recv(conn, wlock)
                    if msg is None:
                        break
                    wire = json.loads(msg)
                    kind = wire.get("kind")
                    if kind == "host":
                        with mu:
                            state["board"] = wire["board"]
                            state["invites"] = set(wire.get("invites", []))
                            state["devices"] = set(wire.get("devices", []))
                        ws_send(conn, wlock, json.dumps({"kind": "published"}))
                    elif kind == "collect":
                        ws_send(conn, wlock, json.dumps({"kind": "mail", "items": []}))
                    elif kind in ("welcome", "packet", "close"):
                        peer_id = wire.get("peer")
                        with mu:
                            target = state["peers"].get(peer_id)
                        if target:
                            psock, plock = target
                            if kind == "close":
                                try:
                                    psock.close()
                                except Exception:
                                    pass
                            else:
                                ws_send(psock, plock, json.dumps(wire))
            finally:
                with mu:
                    if state["host"] and state["host"][0] is conn:
                        state["host"] = None
            return

        # Browser connection.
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

        with mu:
            peer_id = f"peer-{state['next_peer']}"
            state["next_peer"] += 1
            state["peers"][peer_id] = (conn, wlock)

        try:
            while True:
                msg = ws_recv(conn, wlock)
                if msg is None:
                    break
                wire = json.loads(msg)
                kind = wire.get("kind")
                if kind == "pair":
                    with mu:
                        host = state["host"]
                    if host:
                        ws_send(host[0], host[1], json.dumps({
                            "kind": "peer",
                            "peer": peer_id,
                            "device": info["device"],
                            "name": info["name"],
                            "public": wire["public"],
                            "proof": wire["proof"],
                            "challenge": wire["challenge"],
                        }))
                elif kind == "connect":
                    with mu:
                        host = state["host"]
                    if host:
                        ws_send(host[0], host[1], json.dumps({
                            "kind": "peer",
                            "peer": peer_id,
                            "device": info["device"],
                            "name": info["name"],
                            "public": wire["public"],
                            "proof": None,
                            "challenge": wire["challenge"],
                        }))
                elif kind == "packet":
                    with mu:
                        host = state["host"]
                    if host:
                        ws_send(host[0], host[1], json.dumps({
                            "kind": "packet",
                            "peer": peer_id,
                            "record": wire["record"],
                        }))
                elif kind == "sync":
                    ws_send(conn, wlock, json.dumps({
                        "kind": "mailbox",
                        "board": wire["board"],
                        "items": [],
                    }))
                elif kind == "peek":
                    ws_send(conn, wlock, json.dumps({
                        "kind": "shelf",
                        "board": wire["board"],
                        "items": [],
                        "last": True,
                    }))
        finally:
            with mu:
                state["peers"].pop(peer_id, None)
                host = state["host"]
            if host:
                try:
                    ws_send(host[0], host[1], json.dumps({"kind": "gone", "peer": peer_id}))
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
