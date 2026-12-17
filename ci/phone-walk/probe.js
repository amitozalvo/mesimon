// Injected before the page's own scripts (Playwright init script, outside
// the page's CSP). Every animation frame it samples what a person would see
// of the words being followed (`__walk.follow(words)`) and of the page's
// state, and keeps a frame only when something in it changed. Reads only:
// it changes nothing on the page.
(() => {
  if (window.top !== window || window.__walk) return;
  const W = (window.__walk = {
    words: "",
    anchor: null, // { selector, text }: the row being read
    frames: [],
    marks: [],
    shifts: [],
    longtasks: [],
    count: 0,
    last: "",
  });
  W.follow = (words) => { W.words = words || ""; };
  W.read = (selector, text) => { W.anchor = selector ? { selector, text } : null; };
  W.mark = (name, detail) => W.marks.push({ t: Date.now(), name, ...(detail ? { detail } : {}) });
  W.take = (since = 0) => ({
    frames: W.frames.filter((f) => f.t >= since),
    marks: W.marks.filter((m) => m.t >= since),
    shifts: W.shifts.filter((s) => s.t >= since),
    longtasks: W.longtasks.filter((s) => s.t >= since),
    count: W.count,
  });
  W.clear = () => { W.frames = []; W.marks = []; W.shifts = []; W.longtasks = []; W.last = ""; };

  // The conversation's scrolling box: the nearest ancestor of #chat that scrolls.
  W.scroller = () => {
    for (let el = document.getElementById("chat"); el && el !== document.body; el = el.parentElement) {
      const o = getComputedStyle(el).overflowY;
      if ((o === "auto" || o === "scroll") && el.scrollHeight > el.clientHeight) return el;
    }
    return document.scrollingElement;
  };
  const shown = (el) => {
    if (!el || !el.isConnected) return false;
    const r = el.getBoundingClientRect();
    if (r.width === 0 || r.height === 0) return false;
    if (r.bottom < 0 || r.top > innerHeight) return false;
    const s = getComputedStyle(el);
    return s.visibility !== "hidden" && s.display !== "none" && Number(s.opacity) > 0.05;
  };
  const has = (el) => W.words && (el.textContent || "").includes(W.words);
  const countIn = (selector) =>
    [...document.querySelectorAll(selector)].filter((el) => has(el) && shown(el)).length;
  const text = (id) => {
    const el = document.getElementById(id);
    return el && shown(el) ? (el.textContent || "").trim().replace(/\s+/g, " ").slice(0, 120) : "";
  };

  function sample() {
    const field = document.getElementById("prompt");
    const send = document.getElementById("send");
    const stop = document.getElementById("stop");
    const s = {
      field: field && shown(field) ? field.value.slice(0, 80) : null,
      fieldHas: !!(field && W.words && field.value.includes(W.words)),
      ghost: countIn("#chat .chat-ghost"),
      row: countIn("#chat .chat-prompt:not(.chat-ghost)"),
      queued: countIn("#queued-row"),
      letter: countIn("#letter-row"),
      returned: countIn("#returned-row"),
      elsewhere: 0,
      send: send && shown(send) ? `${send.className}${send.disabled ? " disabled" : ""}|${send.getAttribute("aria-label") || send.textContent.trim()}` : "",
      stop: !!(stop && shown(stop)),
      delivery: text("delivery"),
      connection: text("connection") || text("link-pill"),
      toast: text("toast"),
      focus: document.activeElement?.id || document.activeElement?.tagName?.toLowerCase() || "",
      view: location.hash.slice(0, 40),
    };
    // The words anywhere else in view (a toast, a hand, a list row).
    if (W.words) {
      const all = [...document.querySelectorAll("#app *")].filter(
        (el) => el.children.length === 0 && has(el) && shown(el),
      ).length;
      s.elsewhere = Math.max(0, all - s.ghost - s.row - s.queued - s.letter - s.returned);
    }
    if (W.anchor) {
      const el = [...document.querySelectorAll(W.anchor.selector)].find(
        (e) => !W.anchor.text || (e.textContent || "").includes(W.anchor.text),
      );
      s.anchorTop = el ? Math.round(el.getBoundingClientRect().top) : null;
    }
    const scroller = W.scroller();
    if (scroller) s.scrollTop = Math.round(scroller.scrollTop);
    return s;
  }

  function frame() {
    W.count++;
    try {
      const s = sample();
      const key = JSON.stringify(s);
      if (key !== W.last) {
        W.last = key;
        W.frames.push({ t: Date.now(), n: W.count, ...s });
        if (W.frames.length > 20000) W.frames.splice(0, 5000);
      }
    } catch (e) {
      W.frames.push({ t: Date.now(), n: W.count, error: String(e) });
    }
    requestAnimationFrame(frame);
  }
  requestAnimationFrame(frame);

  // Every control-socket frame's kind, size and time, and every close: the
  // page's own words for a failed frame ("did not verify") name no frame.
  W.ws = [];
  const Native = window.WebSocket;
  if (Native) {
    const kind = (d) => (typeof d === "string" ? (/"kind":"(\w+)"/.exec(d.slice(0, 200)) || [])[1] || "text" : "binary");
    const size = (d) => (typeof d === "string" ? d.length : d?.byteLength || d?.size || 0);
    const note = (e) => { W.ws.push({ t: Date.now(), ...e }); if (W.ws.length > 600) W.ws.shift(); };
    let seq = 0;
    window.WebSocket = class extends Native {
      constructor(...a) {
        super(...a);
        const id = ++seq;
        note({ id, ev: "open-asked", url: String(a[0]).replace(/\?.*/, "") });
        this.addEventListener("open", () => note({ id, ev: "open" }));
        this.addEventListener("message", (m) => note({ id, ev: "in", kind: kind(m.data), bytes: size(m.data) }));
        this.addEventListener("close", (c) => note({ id, ev: "close", code: c.code, clean: c.wasClean, reason: c.reason }));
      }
      send(d) {
        note({ ev: "out", kind: kind(d), bytes: size(d) });
        return super.send(d);
      }
      close(...a) {
        note({ ev: "close-asked", by: new Error().stack.split("\n").slice(2, 4).join(" | ").slice(0, 200) });
        return super.close(...a);
      }
    };
  }

  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries())
        if (!e.hadRecentInput) W.shifts.push({ t: Math.round(performance.timeOrigin + e.startTime), value: e.value });
    }).observe({ type: "layout-shift", buffered: true });
  } catch {}
  try {
    new PerformanceObserver((list) => {
      for (const e of list.getEntries())
        W.longtasks.push({ t: Math.round(performance.timeOrigin + e.startTime), ms: Math.round(e.duration) });
    }).observe({ type: "longtask", buffered: true });
  } catch {}
})();
