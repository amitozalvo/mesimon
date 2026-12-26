import { retryDelay, stableSince } from "./connection.js";

// How long a frame's answer may take before the socket is dead (T-2087): the
// relay answers each one this sends.
const SILENCE_MS = 10000;
// A page back on screen renews its mailbox once its board is live. This long
// after, it no longer waits for that.
const RENEW_MS = 1000;

// The relay's mailbox (T-497): this browser's own socket, apart from the
// host channel, where tickets wait for an away host. It opens whether or not
// the host is reachable and carries only sealed envelopes and their answers.
// The store decides what to send; this owns the socket and its retries.
export class Mailbox {
  constructor({ crypto, identity, onReady, onFrame, onDown }) {
    Object.assign(this, { crypto, identity, onReady, onFrame, onDown });
    this.generation = 0;
    this.ready = false;
    this.wanted = false;
    this.attempt = 0;
  }
  // Keep a socket open while a paired board is on screen.
  want(wanted) {
    this.wanted = wanted;
    if (!wanted) {
      this.stop();
      this.attempt = 0;
    } else if (!this.socket && this.retry === undefined && this.renewal === undefined) this.connect();
  }
  // The page is back on screen, or its network is (T-2087). Its socket may
  // have died while nothing ran, and mail put into a dead one waits there
  // unseen: it takes no more, and another replaces it. That one is dialled
  // after the board's, since a browser opens one socket to a host at a time.
  doubt() {
    if (!this.wanted) return;
    this.ready = false;
    clearTimeout(this.retry);
    this.retry = undefined;
    clearTimeout(this.renewal);
    this.renewal = setTimeout(() => this.renew(), RENEW_MS);
  }
  renew() {
    if (this.renewal === undefined) return;
    this.stop();
    this.connect();
  }
  // A frame nobody answered: what it carried goes again on a new socket.
  tick() {
    if (this.ready && this.askedAt !== undefined && Date.now() - this.askedAt >= SILENCE_MS) this.lost();
  }
  stop() {
    ++this.generation;
    clearTimeout(this.renewal);
    this.renewal = this.askedAt = this.lost = undefined;
    clearTimeout(this.retry);
    this.retry = undefined;
    clearTimeout(this.deadline);
    this.ready = false;
    const socket = this.socket;
    this.socket = undefined;
    socket?.close();
  }
  send(frame) {
    if (!this.ready || this.socket?.readyState !== WebSocket.OPEN) return false;
    try {
      this.socket.send(JSON.stringify(frame));
      this.askedAt ??= Date.now();
      return true;
    } catch {
      this.socket.close();
      return false;
    }
  }
  connect() {
    if (this.socket) return;
    if (!this.identity.credential || navigator.onLine === false) return;
    const gen = ++this.generation;
    const ws = (this.socket = new WebSocket(`${location.origin.replace(/^http/, "ws")}/control`));
    let authenticatedAt;
    const lost = (this.lost = () => {
      if (gen !== this.generation) return;
      const was = this.ready;
      this.stop();
      if (stableSince(authenticatedAt)) this.attempt = 0;
      if (this.wanted) {
        this.retry = setTimeout(() => {
          this.retry = undefined;
          this.connect();
        }, retryDelay(this.attempt++));
      }
      if (was) this.onDown();
    });
    this.deadline = setTimeout(lost, 12000);
    ws.onopen = () => {
      if (gen === this.generation)
        ws.send(this.crypto.auth(this.identity.credential, this.identity.name || "My browser"));
    };
    ws.onmessage = (event) => {
      if (gen !== this.generation) return;
      let wire;
      try {
        wire = JSON.parse(event.data);
      } catch {
        return lost();
      }
      if (wire.kind === "authenticated") {
        if (authenticatedAt !== undefined) return;
        clearTimeout(this.deadline);
        authenticatedAt = Date.now();
        if (this.renewal !== undefined) return;
        this.ready = true;
        this.onReady();
      } else if (authenticatedAt !== undefined) {
        this.askedAt = undefined;
        this.onFrame(wire);
      }
    };
    ws.onclose = ws.onerror = lost;
  }
}

// ---- Web Push control socket & key helpers (T-2097) ------------------------

const PUSH_IDLE_MS = 5000;
const PUSH_CONNECT_MS = 12000;

export function randomObjectId() {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  let out = "";
  for (let i = 0; i < bytes.length; i++) out += bytes[i].toString(16).padStart(2, "0");
  return out;
}

export function toBase64Url(buffer) {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
  let binary = "";
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function fromBase64Url(text) {
  if (typeof text !== "string" || !/^[A-Za-z0-9_-]+$/.test(text) || text.length % 4 === 1)
    return undefined;
  const padded = text.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((text.length + 3) % 4);
  try {
    const raw = atob(padded);
    const out = new Uint8Array(raw.length);
    for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
    return out;
  } catch {
    return undefined;
  }
}

export function parsePushInfo(info) {
  if (!info || typeof info !== "object" || info.version !== 1) return { state: "unsupported" };
  if (typeof info.public_key === "string" && typeof info.vapid_key_id === "string" && info.vapid_key_id.trim()) {
    const key = fromBase64Url(info.public_key);
    if (key?.length === 65 && key[0] === 4) {
      return {
        state: "available",
        publicKey: info.public_key,
        applicationServerKey: key,
        vapidKeyId: info.vapid_key_id,
      };
    }
  }
  if (info.clear === true) return { state: "clear_only" };
  return { state: "unsupported" };
}

function normalizeB64Url(text) {
  if (typeof text !== "string" || !text) return undefined;
  const clean = text.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  const bytes = fromBase64Url(clean);
  return bytes ? { text: toBase64Url(bytes), bytes } : undefined;
}

export function extractSubscriptionKeys(sub) {
  if (!sub || typeof sub.endpoint !== "string" || !sub.endpoint.startsWith("https://")) return undefined;
  let p256dhBytes, authBytes;
  if (typeof sub.getKey === "function") {
    const p = sub.getKey("p256dh");
    const a = sub.getKey("auth");
    if (p) p256dhBytes = new Uint8Array(p);
    if (a) authBytes = new Uint8Array(a);
  }
  if (!p256dhBytes || !authBytes) {
    const json = typeof sub.toJSON === "function" ? sub.toJSON() : sub;
    if (!p256dhBytes && json?.keys?.p256dh) p256dhBytes = normalizeB64Url(json.keys.p256dh)?.bytes;
    if (!authBytes && json?.keys?.auth) authBytes = normalizeB64Url(json.keys.auth)?.bytes;
  }
  if (!p256dhBytes || p256dhBytes.length !== 65 || p256dhBytes[0] !== 4) return undefined;
  if (!authBytes || authBytes.length !== 16) return undefined;
  const p256dh = toBase64Url(p256dhBytes);
  const auth = toBase64Url(authBytes);
  if (p256dh.length !== 87 || auth.length !== 22) return undefined;
  return { endpoint: sub.endpoint, p256dh, auth };
}

export async function subscriptionDigest(p256dh, auth) {
  const input = new TextEncoder().encode(`${p256dh}.${auth}`);
  if (crypto.subtle?.digest) {
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", input));
    let out = "";
    for (let i = 0; i < digest.length; i++) out += digest[i].toString(16).padStart(2, "0");
    return out;
  }
  // Fallback for test environments without SubtleCrypto.
  let h1 = 0x811c9dc5, h2 = 0x01000193;
  for (let i = 0; i < input.length; i++) {
    h1 = Math.imul(h1 ^ input[i], 0x01000193) >>> 0;
    h2 = Math.imul(h2 ^ input[i], 0x85ebca6b) >>> 0;
  }
  return h1.toString(16).padStart(8, "0") + h2.toString(16).padStart(8, "0");
}

// Why a push request failed, as one word the page can explain: the relay's own
// outcome, or `timeout`, `lost` or `offline` when no answer came (T-2117).
const pushError = (message, outcome) => Object.assign(new Error(message), { outcome });

// Separate authenticated `/control` socket for PushGet / PushSet / PushClear /
// PushClearAll. Opened on demand only after `/push-info` confirms v1 support
// (or `clear: true`), serialized so expected_revision never races itself, and
// closed when idle.
export class PushControl {
  constructor({ crypto, identity }) {
    Object.assign(this, { crypto, identity });
    this.generation = 0;
    this.ready = false;
    this.authedCredential = undefined;
    this.queue = Promise.resolve();
    this.inflight = undefined;
    this.rejectOpening = undefined;
  }
  stop() {
    ++this.generation;
    clearTimeout(this.idleTimer);
    clearTimeout(this.deadline);
    clearTimeout(this.frameTimer);
    this.idleTimer = this.deadline = this.frameTimer = undefined;
    this.ready = false;
    this.authedCredential = undefined;
    this.opening = undefined;
    const rejectOpening = this.rejectOpening;
    this.rejectOpening = undefined;
    const inflight = this.inflight;
    this.inflight = undefined;
    const socket = this.socket;
    this.socket = undefined;
    socket?.close?.();
    rejectOpening?.(pushError("push control closed", "lost"));
    inflight?.reject(pushError("push control closed", "lost"));
  }
  touchIdle() {
    clearTimeout(this.idleTimer);
    this.idleTimer = setTimeout(() => {
      if (!this.inflight) this.stop();
    }, PUSH_IDLE_MS);
  }
  ensureOpen(authOverride) {
    const credential = authOverride?.credential ?? this.identity?.credential;
    const authCrypto = authOverride?.crypto ?? this.crypto;
    const name = authOverride?.name ?? this.identity?.name ?? "My browser";
    if (!credential || !authCrypto || (typeof navigator !== "undefined" && navigator.onLine === false))
      return Promise.reject(pushError("push control offline", "offline"));
    if (this.ready && this.socket?.readyState === 1 && this.authedCredential === credential)
      return Promise.resolve();
    if (this.opening && this.openingCredential === credential) return this.opening;
    if (this.socket || this.opening) this.stop();
    const gen = ++this.generation;
    this.openingCredential = credential;
    this.opening = new Promise((resolve, reject) => {
      this.rejectOpening = (err) => {
        this.openingCredential = undefined;
        reject(err);
      };
      let ws;
      try {
        ws = this.socket = new WebSocket(`${location.origin.replace(/^http/, "ws")}/control`);
      } catch (err) {
        this.opening = undefined;
        this.rejectOpening = undefined;
        this.openingCredential = undefined;
        reject(err);
        return;
      }
      let authed = false;
      const fail = (reason = "push control lost", outcome = "lost") => {
        if (gen !== this.generation) return;
        this.rejectOpening = undefined;
        this.openingCredential = undefined;
        this.stop();
        reject(pushError(reason, outcome));
      };
      this.deadline = setTimeout(() => fail("push control timeout", "timeout"), PUSH_CONNECT_MS);
      ws.onopen = () => {
        if (gen !== this.generation) return;
        try {
          ws.send(authCrypto.auth(credential, name));
        } catch {
          fail("push control auth failed");
        }
      };
      ws.onmessage = (event) => {
        if (gen !== this.generation) return;
        let wire;
        try {
          wire = JSON.parse(event.data);
        } catch {
          return fail("push control bad frame");
        }
        if (!authed) {
          if (wire.kind === "authenticated") {
            authed = true;
            clearTimeout(this.deadline);
            this.deadline = undefined;
            this.ready = true;
            this.authedCredential = credential;
            this.opening = undefined;
            this.rejectOpening = undefined;
            this.openingCredential = undefined;
            this.touchIdle();
            resolve();
          } else fail(wire.code || "push control denied", wire.code || "denied");
          return;
        }
        const active = this.inflight;
        if (!active) return;
        if (wire.kind === "error") {
          this.inflight = undefined;
          clearTimeout(this.frameTimer);
          this.frameTimer = undefined;
          active.reject(pushError(wire.code || "push control error", wire.code || "failed"));
          this.stop();
          return;
        }
        if (wire.id === active.id && wire.kind === active.expect) {
          this.inflight = undefined;
          clearTimeout(this.frameTimer);
          this.frameTimer = undefined;
          this.touchIdle();
          active.resolve(wire);
        } else if (wire.id === active.id && active.expect === "push_state" && wire.kind === "push_result") {
          this.inflight = undefined;
          clearTimeout(this.frameTimer);
          this.frameTimer = undefined;
          this.touchIdle();
          active.reject(pushError(wire.outcome || "push_get failed", wire.outcome || "failed"));
        }
      };
      ws.onclose = ws.onerror = () => {
        if (gen !== this.generation) return;
        if (!authed) fail("push control closed");
        else this.stop();
      };
    });
    return this.opening;
  }
  sendRaw(frame, expect, authOverride) {
    return this.ensureOpen(authOverride).then(
      () =>
        new Promise((resolve, reject) => {
          if (!this.ready || this.socket?.readyState !== 1) {
            reject(pushError("push control not open", "lost"));
            return;
          }
          clearTimeout(this.idleTimer);
          const id = frame.id || randomObjectId();
          const wire = { ...frame, id };
          this.inflight = { id, expect, resolve, reject };
          this.frameTimer = setTimeout(() => {
            if (this.inflight?.id === id) {
              this.inflight = undefined;
              reject(pushError("push frame timeout", "timeout"));
              this.stop();
            }
          }, SILENCE_MS);
          try {
            this.socket.send(JSON.stringify(wire));
          } catch (err) {
            clearTimeout(this.frameTimer);
            this.frameTimer = undefined;
            this.inflight = undefined;
            this.stop();
            reject(err);
          }
        }),
    );
  }
  enqueue(task) {
    const run = this.queue.then(task, task);
    this.queue = run.catch(() => {});
    return run;
  }
  get(board, authOverride) {
    return this.enqueue(() => this.sendRaw({ kind: "push_get", board }, "push_state", authOverride));
  }
  mutate(board, buildFrame, { maxAttempts = 3, authOverride } = {}) {
    return this.enqueue(async () => {
      try {
        for (let attempt = 0; attempt < maxAttempts; attempt++) {
          const state = await this.sendRaw({ kind: "push_get", board }, "push_state", authOverride);
          const frame = await buildFrame(state, attempt);
          if (!frame) return { state, skipped: true };
          const result = await this.sendRaw(
            { ...frame, expected_revision: state.revision },
            "push_result",
            authOverride,
          );
          if (result.outcome === "stale" && attempt + 1 < maxAttempts) continue;
          return { state, result };
        }
        throw pushError("stale", "stale");
      } finally {
        if (authOverride) this.stop();
      }
    });
  }
}
