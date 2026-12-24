// Owns only transport, authentication, request correlation and reconnect.
// A reconnect may query receipts; it never retains or replays request bodies.

// The one line a retry loop shows, from the first loss to the next welcome:
// a closed socket and the next attempt say the same thing (T-639).
const RECONNECTING = "Reconnecting…";
// Attempts in a row that ended without a welcome before the page names what
// is out of reach (T-706): a live socket that closed is no failed attempt,
// one that failed is often a network still waking, and the retry after it
// is connecting, not unreachable.
const SURE = 2;
const SILENCE_MS = 10000;
// The relay's `error` code for an authentication it refuses, before
// `authenticated` (`control::DENIED`).
const DENIED = "denied";

// A closed socket doesn't tell us a code expired. Even after authentication
// the computer may be away or waiting for the other computers on the board.
const CHECK_HOST = "If Remote Control says Waiting, let the linked computers finish syncing.";
const NEW_CODE = "For a new code on your computer, press Esc, then Remote Control › Set up your phone, or Phones to add another.";

// A brief interruption costs no wait. Space out consecutive failures, but
// keep probing even when the phone never reports an "online" transition.
export const retryDelay = attempt => Math.min(attempt, 5) * 1000;
// A socket can fail right after a good first frame on every attempt.
export const stableSince = since => since !== undefined && Date.now() - since >= 5000;

export class Connection {
  constructor({ Browser, identity, save, onState, onReady, onReply, onLost }) {
    Object.assign(this, {
      Browser,
      identity,
      save,
      onState,
      onReady,
      onReply,
      onLost,
    });
    this.generation = 0;
    this.pending = new Map();
    this.processing = Promise.resolve();
    this.online = false;
    this.misses = 0;
  }
  // Whether the loss is a reading yet: a retry failed too, or the host was
  // silent past the deadline (T-706).
  get sure() {
    return this.misses >= SURE;
  }
  stop() {
    ++this.generation;
    clearTimeout(this.retry);
    clearTimeout(this.deadline);
    this.lost = undefined;
    this.online = false;
    this.features = [];
    this.socket?.close();
    this.socket = undefined;
    this.pending.clear();
    this.lastPacketAt = undefined;
    this.crypto?.free();
    this.crypto = undefined;
    this.onLost();
  }
  request(body, context, operation) {
    if (!this.online || this.socket?.readyState !== WebSocket.OPEN) return;
    if (body.op === "snapshot" && this.features?.includes("hand_decision_v1"))
      body = { ...body, hand_decision_v1: true };
    const v2 = this.features?.includes("hand_answers_v2");
    if (["review_hand", "reply_hand"].includes(body.op) &&
        !(v2 && this.features.includes("hand_recovery_v1"))) return;
    if ((body.op === "answer_hand" && !v2) ||
        (["answer_decision", "hand_detail"].includes(body.op) && !this.features?.includes("hand_decision_v1"))) return;
    const p1 = this.features?.includes("proposal_decisions_v1");
    if (["proposal_diff", "proposal_skips", "apply_proposal", "reject_proposal", "undo_proposal", "dismiss_proposal"].includes(body.op) && !p1)
      return;
    if (v2 && ["snapshot", "ticket_detail", "hand_detail"].includes(body.op))
      body = { ...body, hand_answers_v2: true };
    if (p1 && ["snapshot", "ticket_detail", "hand_detail"].includes(body.op))
      body = { ...body, proposal_decisions_v1: true };
    const id = this.next++;
    try {
      this.socket.send(
        this.crypto.packet(
          JSON.stringify({ incarnation: this.incarnation, id, request: body,
            ...(operation && this.features?.includes("write_operations_v1") && { operation }) }),
        ),
      );
      this.pending.set(id, { body, context, operation, at: Date.now() });
      return id;
    } catch {
      this.socket.close();
      return undefined;
    }
  }
  has(op) {
    return [...this.pending.values()].some((p) => p.body.op === op);
  }
  tick() {
    // A large snapshot can still be in flight when a hand answer arrives
    // (T-2007). Allow one extra window while replies arrive. A lost
    // snapshot must still recover even if the transcript keeps updating.
    const now = Date.now();
    const silent = this.lastPacketAt === undefined || now - this.lastPacketAt >= SILENCE_MS;
    const limit = silent ? SILENCE_MS : 2 * SILENCE_MS;
    if ([...this.pending.values()].some((p) => now - p.at >= limit)) {
      if (silent) this.misses = SURE;
      this.lost();
    }
  }
  async connect(entry, code, attempt = 0) {
    this.stop();
    // Whether this attempt got past the relay's authentication: a closed
    // attempt that did is the host (or its grant) out of reach, not the relay.
    this.reached = false;
    if (!attempt) this.misses = 0;
    const gen = this.generation;
    this.entry = entry;
    this.crypto = new this.Browser(this.identity.seed);
    // Prepare this attempt's challenge locally. Only the authenticated
    // socket below may send it. A typo cannot be fixed by a network retry.
    let pairRequest;
    if (code) {
      try {
        pairRequest = this.crypto.pair(code);
      } catch {
        this.stop();
        this.onState("unpaired", "We couldn’t read this code.\nCheck every group of four characters or scan the QR code again.");
        return;
      }
    }
    // A retry (attempt past 0) keeps the loss's word rather than flipping
    // back to a first connect's.
    if (code) this.onState("connecting", "Pairing…");
    else if (attempt) this.onState("reconnecting", RECONNECTING);
    else this.onState("connecting", "Connecting…");
    const credential = this.identity.credential;
    const ws = (this.socket = new WebSocket(
      `${location.origin.replace(/^http/, "ws")}/control`,
    ));
    let registering = false;
    let welcomed = false;
    let pairFailure;
    let firstBoardAt;
    ws.onopen = () => {
      if (gen === this.generation)
        ws.send(
          this.crypto.auth(
            credential || undefined,
            this.identity.name || "My browser",
          ),
        );
    };
    ws.onmessage = (event) => {
      this.processing = this.processing
        .then(async () => {
          if (gen !== this.generation) return;
          const wire = JSON.parse(event.data);
          if (wire.kind === "authenticated") {
            this.reached = true;
            if (wire.credential) {
              this.identity.credential = wire.credential;
              await this.save();
              if (gen !== this.generation) return;
            }
            if (code) {
              if (!pairRequest) return;
              ws.send(pairRequest);
              pairRequest = undefined;
              this.onState("connecting", "Waiting for your board…");
            } else ws.send(this.crypto.connect(JSON.stringify(entry.pin)));
          } else if (wire.kind === "welcome") {
            if (pairRequest) throw new Error("Unsent pairing challenge");
            const ready = JSON.parse(
              this.crypto.accept(
                JSON.stringify(wire.welcome),
                code || undefined,
                code ? undefined : JSON.stringify(entry.pin),
              ),
            ).reply;
            if (ready.result !== "ready")
              throw new Error("Unsupported handshake");
            if (code) {
              entry = { pin: wire.welcome, title: "Paired board" };
              this.identity.boards = this.identity.boards.filter(
                (b) => b.pin.board !== entry.pin.board,
              );
              this.identity.boards.push(entry);
              this.identity.lastBoard = entry.pin.board;
              await this.save();
              if (gen !== this.generation) return;
              this.entry = entry;
              code = undefined;
            }
            clearTimeout(this.deadline);
            welcomed = true;
            this.misses = 0;
            this.features = Array.isArray(ready.features) ? ready.features : [];
            this.incarnation = ready.incarnation;
            this.next = ready.next;
            this.online = true;
            this.onState("loading", "Connected. Loading board…");
            this.onReady(entry);
          } else if (wire.kind === "packet") {
            const { id, reply } = JSON.parse(this.crypto.open(event.data));
            const original = this.pending.get(id);
            this.pending.delete(id);
            // A board change also proves the host is sending. Only a matched
            // reply removes a request from the bounded wait above.
            this.lastPacketAt = Date.now();
            if (reply.result === "revoked") {
              this.stop();
              this.onState(
                "revoked",
                "Access revoked. Pair again from the host to restore access.",
              );
            } else {
              this.onReply(reply, original, id);
              if (reply.result === "board") firstBoardAt ??= Date.now();
            }
          } else if (wire.kind === "error") {
            // Before `authenticated` the relay speaks for this browser's own
            // credential, never a board: one it refuses (its database was
            // reset) is dropped and the next attempt registers again (T-852).
            if (!this.reached && wire.code === DENIED && credential) {
              registering = true;
              delete this.identity.credential;
              await this.save();
              if (gen !== this.generation) return;
              this.connect(entry, code, attempt + 1);
              return;
            }
            // The relay deliberately cannot distinguish an offline host from a
            // removed grant. Only an authenticated Revoked clears protected data.
            if (code && this.reached)
              pairFailure = `This code may have expired or been used.\n${NEW_CODE}\n${CHECK_HOST}`;
            ws.close();
          }
        })
        .catch(lost);
    };
    // Retire this generation immediately on a bad frame. Queued messages
    // and a delayed close must not act on this socket or its replacement.
    const lost = () => {
      if (gen !== this.generation) return;
      this.relayReached = this.reached;
      if (!welcomed) this.misses++;
      this.stop();
      if (entry) {
        if (stableSince(firstBoardAt)) attempt = 0;
        this.onState("reconnecting", RECONNECTING);
        this.retry = setTimeout(
          () => this.connect(entry, undefined, attempt + 1),
          retryDelay(attempt),
        );
      } else if (code && attempt < 3)
        this.retry = setTimeout(
          () => this.connect(undefined, code, attempt + 1),
          1000,
        );
      else
        this.onState(
          "unpaired",
          pairFailure || `We couldn’t connect.\nCheck your internet connection and Remote Control on your computer, then try again. ${CHECK_HOST}`,
        );
    };
    // A dead link can take tens of seconds to acknowledge close().
    this.lost = lost;
    this.deadline = setTimeout(lost, 12000);
    ws.onclose = () => {
      if (!registering) lost();
    };
    ws.onerror = () => ws.close();
  }
}
