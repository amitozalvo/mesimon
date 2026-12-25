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
