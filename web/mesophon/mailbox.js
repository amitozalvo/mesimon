import { retryDelay, stableSince } from "./connection.js";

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
    } else if (!this.socket && this.retry === undefined) this.connect();
  }
  // Try now rather than at the next retry: the network came back.
  poke() {
    if (!this.wanted || this.ready) return;
    this.stop();
    this.connect();
  }
  stop() {
    ++this.generation;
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
    const lost = () => {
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
    };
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
        if (this.ready) return;
        clearTimeout(this.deadline);
        this.ready = true;
        authenticatedAt = Date.now();
        this.onReady();
      } else if (this.ready) this.onFrame(wire);
    };
    ws.onclose = ws.onerror = lost;
  }
}
