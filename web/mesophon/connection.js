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
// How long the socket a page came back to may stay silent before another is
// dialled beside it (T-2087). A live one answers in a round trip.
const PROBE_MS = 400;
// A handshake younger than this is left to finish when the page comes back
// or the network does: starting it over would only cost its round trips.
const HANDSHAKE_MS = 2500;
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
  constructor({ Browser, identity, save, onState, onReady, onReply, onLost, onDropped, onSwapped }) {
    Object.assign(this, {
      Browser,
      identity,
      save,
      onState,
      onReady,
      onReply,
      onLost,
      // The requests a dropped socket leaves unanswered, before the loss.
      onDropped,
      // A faster socket took this one's place: nothing was lost but answers.
      onSwapped,
    });
    // Counts the sockets this has spoken over; a read is stamped with it.
    this.generation = 0;
    // The attempt in use, and the one dialled beside it while the page asks
    // whether the socket it came back to still answers (T-2087). Frames and
    // closes of any other attempt mean nothing.
    this.line = this.rival = undefined;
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
    this.retry = this.redial = undefined;
    this.settle();
    clearTimeout(this.line?.deadline);
    this.line = undefined;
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
  // The page is back on screen, or its network is (T-2087). A phone's socket
  // often died while the page was frozen, and nothing says so: ask something
  // new of it, and unless the answer comes at once dial another beside it.
  // Whichever answers first is kept. `long` dials without waiting.
  wake(long = false) {
    if (!this.online) return this.poke();
    // Asked before the page was put away again: that dial froze with it.
    if (this.proofFrom !== undefined && Date.now() - this.wokeAt >= HANDSHAKE_MS) this.settle();
    if (this.proofFrom === undefined) {
      this.proofFrom = this.next;
      this.wokeAt = Date.now();
      if (this.request({ op: "snapshot" }) === undefined) return this.lost();
      this.probe = setTimeout(() => this.challenge(), PROBE_MS);
    }
    if (long) this.challenge();
  }
  // Try now rather than at the next retry. A handshake just begun is left
  // alone; one begun before the page froze has nobody at its other end.
  // Pairing keeps its own few tries.
  poke() {
    if (this.redial && !this.redial.code) this.again();
    else if (this.line && !this.line.welcomed && !this.line.code && Date.now() - this.line.at >= HANDSHAKE_MS)
      this.connect(this.line.entry, undefined, this.line.attempt);
  }
  // The question a wake asked is answered, or no longer matters.
  settle() {
    clearTimeout(this.probe);
    this.probe = this.proofFrom = this.wokeAt = undefined;
    const rival = this.rival;
    this.rival = undefined;
    if (rival) this.retire(rival);
  }
  retire(line) {
    clearTimeout(line.deadline);
    line.ws.close();
    line.crypto.free();
  }
  challenge(attempt = 0) {
    clearTimeout(this.probe);
    this.probe = undefined;
    if (this.rival || !this.online || this.proofFrom === undefined) return;
    this.rival = this.dial({ entry: this.entry, attempt, crypto: new this.Browser(this.identity.seed) });
  }
  // The new socket was welcomed before the old one spoke. The requests the
  // old one took are asked after by command (`status`), never sent again.
  // They are returned, to be named once the new socket can take a request.
  promote(line) {
    const old = this.line;
    const dropped = [...this.pending.values()];
    this.rival = undefined;
    this.settle();
    ++this.generation;
    this.take(line);
    this.pending.clear();
    this.lastPacketAt = undefined;
    this.retire(old);
    return dropped;
  }
  take(line) {
    this.line = line;
    this.socket = line.ws;
    this.crypto = line.crypto;
    this.processing = line.processing;
    this.reached = line.reached;
  }
  // The requests in flight are named before the loss clears them.
  drop() {
    const dropped = [...this.pending.values()];
    if (dropped.length) this.onDropped?.(dropped);
    this.stop();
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
    const wp1 = this.features?.includes("web_push_v1");
    if (["push_status", "push_configure", "push_disable", "push_test"].includes(body.op) && !wp1)
      return;
    const ha1 = this.features?.includes("helper_alerts_v1");
    if (body.op === "foreground") {
      if (!this.features?.includes("awareness") && !wp1) return;
      if (!wp1 && "visible" in body) {
        const { visible: _visible, ...legacy } = body;
        body = legacy;
      }
      if (!ha1 && "session" in body) {
        const { session: _session, ...legacy } = body;
        body = legacy;
      }
    }
    if (v2 && ["snapshot", "ticket_detail", "hand_detail"].includes(body.op))
      body = { ...body, hand_answers_v2: true };
    // The host's digest of what a waiting card shows (T-2106), asked for by
    // the snapshot and sent back with the answer.
    const shown = this.features?.includes("answer_shown_v1");
    if (shown && body.op === "snapshot") body = { ...body, answer_shown_v1: true };
    if (!shown && "shown" in body) {
      const { shown: _shown, ...legacy } = body;
      body = legacy;
    }
    const helpers = this.features?.includes("helper_agents_v1");
    if (helpers && body.op === "snapshot") body = { ...body, helper_agents_v1: true };
    if (helpers && shown && this.features?.includes("helper_answers_v1") && body.op === "snapshot")
      body = { ...body, helper_answers_v1: true };
    if (ha1 && body.op === "snapshot") body = { ...body, helper_alerts_v1: true };
    if (!helpers && body.op === "ticket_detail" && "session" in body) {
      const { session: _session, ...legacy } = body;
      body = legacy;
    }
    if (p1 && ["snapshot", "ticket_detail", "hand_detail"].includes(body.op))
      body = { ...body, proposal_decisions_v1: true };
    const id = this.next++;
    try {
      this.socket.send(
        this.crypto.packet(
          JSON.stringify({ incarnation: this.incarnation, id, request: body,
            ...(operation && (this.features?.includes("write_operations_v1") ||
              (wp1 && ["push_configure", "push_disable", "push_test"].includes(body.op))) && { operation }) }),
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
    // Time the page spent frozen is nobody's silence: ages count from the
    // wake that is asking (T-2087).
    const now = Date.now();
    const since = (at) => now - Math.max(at, this.wokeAt ?? 0);
    const silent = this.lastPacketAt === undefined || since(this.lastPacketAt) >= SILENCE_MS;
    const limit = silent ? SILENCE_MS : 2 * SILENCE_MS;
    if ([...this.pending.values()].some((p) => since(p.at) >= limit)) {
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
    this.entry = entry;
    const crypto = (this.crypto = new this.Browser(this.identity.seed));
    // Prepare this attempt's challenge locally. Only the authenticated
    // socket below may send it. A typo cannot be fixed by a network retry.
    let pairRequest;
    if (code) {
      try {
        pairRequest = crypto.pair(code);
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
    this.take(this.dial({ entry, code, attempt, crypto, pairRequest }));
  }
  // One socket and its handshake. Its frames count while it is the line in
  // use or the one beside it, and only the line in use speaks to the page.
  dial(line) {
    const { crypto } = line;
    const credential = this.identity.credential;
    const ws = new WebSocket(`${location.origin.replace(/^http/, "ws")}/control`);
    Object.assign(line, { ws, at: Date.now(), reached: false, welcomed: false, processing: Promise.resolve() });
    const current = () => this.line === line || this.rival === line;
    // A paired phone's request for its board goes right behind its
    // authentication, a round trip sooner (T-2087): it says nothing the
    // relay does not read after signing the phone in. A pairing code, and a
    // browser with no credential yet, wait for the answer. So does the try
    // after one that closed unanswered, or a refused credential whose
    // `denied` was lost with the socket would never be heard (T-852).
    const ahead = !line.code && !!credential && !this.stepwise;
    const reachBoard = () => ws.send(crypto.connect(JSON.stringify(line.entry.pin)));
    ws.onopen = () => {
      if (!current()) return;
      ws.send(crypto.auth(credential || undefined, this.identity.name || "My browser"));
      if (ahead) {
        line.unheard = true;
        reachBoard();
      }
    };
    ws.onmessage = (event) => {
      line.processing = line.processing
        .then(async () => {
          if (!current()) return;
          const wire = JSON.parse(event.data);
          line.unheard = false;
          if (wire.kind === "authenticated") {
            line.reached = true;
            if (this.line === line) this.reached = true;
            if (wire.credential) {
              this.identity.credential = wire.credential;
              await this.save();
              if (!current()) return;
            }
            if (line.code) {
              if (!line.pairRequest) return;
              ws.send(line.pairRequest);
              line.pairRequest = undefined;
              this.onState("connecting", "Waiting for your board…");
            } else if (!ahead) reachBoard();
          } else if (wire.kind === "welcome") {
            if (line.pairRequest) throw new Error("Unsent pairing challenge");
            const ready = JSON.parse(
              crypto.accept(
                JSON.stringify(wire.welcome),
                line.code || undefined,
                line.code ? undefined : JSON.stringify(line.entry.pin),
              ),
            ).reply;
            if (ready.result !== "ready")
              throw new Error("Unsupported handshake");
            if (line.code) {
              const entry = (line.entry = { pin: wire.welcome, title: "Paired board" });
              this.identity.boards = this.identity.boards.filter(
                (b) => b.pin.board !== entry.pin.board,
              );
              this.identity.boards.push(entry);
              this.identity.lastBoard = entry.pin.board;
              await this.save();
              if (!current()) return;
              this.entry = entry;
              line.code = undefined;
            }
            clearTimeout(line.deadline);
            line.welcomed = true;
            const dropped = this.rival === line ? this.promote(line) : undefined;
            this.stepwise = false;
            this.misses = 0;
            this.features = Array.isArray(ready.features) ? ready.features : [];
            this.incarnation = ready.incarnation;
            this.next = ready.next;
            this.online = true;
            if (dropped?.length) this.onDropped?.(dropped);
            if (dropped) this.onSwapped?.();
            this.onState("loading", "Connected. Loading board…");
            this.onReady(line.entry);
          } else if (wire.kind === "packet") {
            const { id, reply } = JSON.parse(crypto.open(event.data));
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
              return;
            }
            // Only an answer to what the wake asked shows this socket alive
            // (T-2087). Frames from before the page froze can still be read
            // from a dead one, and a board among them is no word of now.
            if (this.proofFrom !== undefined) {
              if (id >= this.proofFrom) this.settle();
              else if (reply.result === "board") return;
            }
            this.onReply(reply, original, id);
            if (reply.result === "board") line.firstBoardAt ??= Date.now();
          } else if (wire.kind === "error") {
            // Before `authenticated` the relay speaks for this browser's own
            // credential, never a board: one it refuses (its database was
            // reset) is dropped and the next attempt registers again (T-852).
            if (!line.reached && wire.code === DENIED && credential) {
              line.registering = true;
              delete this.identity.credential;
              await this.save();
              if (!current()) return;
              this.drop();
              this.connect(line.entry, line.code, line.attempt + 1);
              return;
            }
            // The relay deliberately cannot distinguish an offline host from a
            // removed grant. Only an authenticated Revoked clears protected data.
            if (line.code && line.reached)
              line.pairFailure = `This code may have expired or been used.\n${NEW_CODE}\n${CHECK_HOST}`;
            ws.close();
          }
        })
        .catch(() => this.lost(line));
      if (this.line === line) this.processing = line.processing;
    };
    // A dead link can take tens of seconds to acknowledge close().
    line.deadline = setTimeout(() => this.lost(line), 12000);
    ws.onclose = () => {
      if (!line.registering) this.lost(line);
    };
    ws.onerror = () => ws.close();
    return line;
  }
  // Retire an attempt immediately on a bad frame. Queued messages and a
  // delayed close must not act on this socket or its replacement.
  lost(line = this.line) {
    if (!line || (line !== this.line && line !== this.rival)) return;
    if (line.unheard) this.stepwise = true;
    if (line === this.rival) {
      this.rival = undefined;
      this.retire(line);
      // Past the relay, the host is what is gone, and the old socket's with
      // it. Short of it, the network may still be waking: try beside it again.
      if (line.reached) this.lost();
      else this.probe = setTimeout(() => this.challenge(line.attempt + 1), retryDelay(line.attempt));
      return;
    }
    this.relayReached = line.reached;
    if (!line.welcomed) this.misses++;
    // A socket already on its way is the retry.
    const next = this.rival;
    this.rival = undefined;
    const attempt = stableSince(line.firstBoardAt) ? 0 : line.attempt;
    this.drop();
    if (line.entry) {
      if (next) {
        next.attempt = attempt + 1;
        this.take(next);
      } else this.later({ entry: line.entry, attempt: attempt + 1 }, retryDelay(attempt));
      this.onState("reconnecting", RECONNECTING);
    } else if (line.code && attempt < 3) this.later({ code: line.code, attempt: attempt + 1 }, 1000);
    else
      this.onState(
        "unpaired",
        line.pairFailure || `We couldn’t connect.\nCheck your internet connection and Remote Control on your computer, then try again. ${CHECK_HOST}`,
      );
  }
  later(redial, delay) {
    this.redial = redial;
    this.retry = setTimeout(() => this.again(), delay);
  }
  again() {
    const { entry, code, attempt } = this.redial;
    this.connect(entry, code, attempt);
  }
}
