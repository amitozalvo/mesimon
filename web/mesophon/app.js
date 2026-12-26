// Boot: load the Wasm crypto and the device identity, then hand the page to
// the store and the view. Window-level events are wired here and nowhere else.
import init, { Browser } from "./pkg/mesimon_web.js";
import { openIdentity } from "./identity.js";
import { Store } from "./store.js";
import { html, render } from "./html.js";
import { App } from "./shell.js";
import { paintBar } from "./themes.js";
import { followViewport, pressAllowed, sameSeat, TAP_WAIT_MS } from "./viewport.js";

const store = new Store(Browser);
try {
  store.theme = localStorage.getItem("mesophon-theme") || "terminal";
  store.lastWorn = localStorage.getItem("mesophon-worn") || "";
  store.density = localStorage.getItem("mesophon-density") === "comfortable" ? "comfortable" : "compact";
  store.rail = localStorage.getItem("mesophon-sidebar") === "rail";
  store.haptics = localStorage.getItem("mesophon-haptics") !== "off";
  // The Chat or Terminal choice (T-1208). The raw switch's own key from
  // before it meant something else, and is dropped (T-1219).
  localStorage.removeItem("mesophon-output");
  store.outputView = localStorage.getItem("mesophon-view") === "raw" ? "raw" : "chat";
  // The computer a start went to last, on a board on several (T-1618).
  store.startOn = localStorage.getItem("mesophon-host") || undefined;
} catch {
  /* System appearance remains usable when preferences are unavailable. */
}
document.documentElement.dataset.theme = store.worn;
paintBar(document, (store.barWorn = store.worn));
document.documentElement.dataset.density = store.density;
// Opened from the service worker's kept copy (sw.js), not from the relay:
// it shows what this browser remembers and talks to nothing until the
// relay's own page can be had (T-497).
store.kept = document.documentElement.dataset.page === "kept";

followViewport();
// Let CSS :active feedback paint under a touch on iOS Safari (T-1925).
document.addEventListener("touchstart", () => {}, { passive: true });
// A control acts only on a press that began on it (T-1900), once it has sat
// still for 500 ms (T-1970): below. The page's first draw is its first screen
// past starting and loading: a board, remembered or live, or the pairing page.
const firstDraw = guardPresses(window);
const undrawn = store.subscribe(() => {
  if (store.screen === "boot" || (store.screen === "shell" && !store.board)) return;
  undrawn();
  requestAnimationFrame(firstDraw);
});
store.resumeVisible = (ticket, started) => {
  const button = document.querySelector(`#tickets .ticket[data-id="${CSS.escape(ticket)}"]`);
  const card = button?.closest(".stopped") || (started && button);
  if (!card) return false;
  const list = card.closest("#tickets").getBoundingClientRect();
  const r = card.getBoundingClientRect();
  return r.height > 0 && r.top < list.bottom && r.bottom > list.top;
};

render(html`<${App} store=${store} />`, document.getElementById("app"));

addEventListener("hashchange", () => {
  const link = new URLSearchParams(location.hash.slice(1));
  if (link.has("pair")) store.pairFromLink(link.get("pair"));
  else if (link.has("board") || link.has("ticket")) {
    const wasDetail = store.detailOpen;
    history.replaceState(history.state, "", location.pathname + location.search);
    store.navigateTicket(link.get("board"), link.get("ticket"), { fromLink: true, wasDetail });
  }
});
addEventListener("popstate", (event) => store.popstate(event.state));
addEventListener("keydown", (event) => {
  if (event.key !== "Escape") return;
  if (store.boardMenuOpen) {
    store.openBoardMenu(false);
    document.getElementById("board-picker")?.focus();
  } else if (store.sheetOpen) {
    store.openSheet(false);
    document.getElementById("board-menu")?.focus();
  } else if (store.needsOpen) {
    store.openNeeds(false);
    document.getElementById("needs-mark")?.focus();
  }
});
// The board picker (T-510) closes on a press anywhere else.
addEventListener("pointerdown", (event) => {
  if (store.boardMenuOpen && !event.target.closest?.("#board-picker, #board-list")) store.openBoardMenu(false);
  // So does the needs-you list (T-1598).
  if (store.needsOpen && !event.target.closest?.("#needs-mark, #needs-sheet")) store.openNeeds(false);
});
for (const event of ["focus", "blur"]) addEventListener(event, () => store.foreground());
addEventListener("online", () => store.setOnline(true));
addEventListener("offline", () => store.setOnline(false));
document.addEventListener("visibilitychange", () => store.visibility());
// Restored whole by the browser's back and forward: its sockets are gone (T-2087).
addEventListener("pageshow", (event) => {
  if (event.persisted && !document.hidden) store.recheck(true);
});
// Which build this page runs (T-1866).
if (document.documentElement.dataset.page === "kept") store.keptBuild();
store.readBuild(true);
setInterval(() => store.tick(), 2000);
// A browser that can put the page on the home screen says so once; the
// Settings button asks for it when the person does.
addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  store.installable(event);
});
addEventListener("appinstalled", () => store.installable(undefined, true));
// The kept copy for opening with no signal. A browser without service
// workers, or one that refuses this one, just has no offline page.
navigator.serviceWorker?.register("./sw.js").catch(() => {});
navigator.serviceWorker?.addEventListener("message", (event) => {
  if (typeof event.data?.pushShown === "string") store.pushShown(event.data.pushShown);
});

// A control acts only on a press that began on it (T-1900). When the page
// moves between a finger or a button going down and coming up, the
// browser's click lands on whatever is under the pointer at the end: a
// hand's Send a note grew under, Jump to latest where a withdrawn hand's
// Send was, a permission's Approve when the snapshot put another request
// behind it. One rule for the whole page, wired once here, so no control
// carries its own guard. It lives in this module, not one of its own: a
// worker from before it renews the copy kept for no signal from its own
// file list, so a module that list lacks would leave that copy unable to
// load (T-1900 review, `releaseGraphOn`).
//
// A pointer press records what it began on: the control at its point and,
// for a touch, any within the contact's own size (an engine may give a tap
// near a button to that button). A pointer's click on a control not among
// them is dropped before any handler hears it, with its default action (a
// link, a radio, a label's forward).
//
// A stable action in a scope survives remounts. An unmarked control
// (e.g. one of several Copy buttons) is local to its node. Never use
// changing words or counts to decide what a press meant.
//
// And a press begins only on a control that sat still (T-1970): the same
// control, in the same place and in sight, as it was 500 ms earlier, or
// unchanged since the page's first draw. One record per control says when
// it last took its seat (`sameSeat`); `gone` keeps for 500 ms the boxes
// that left the glass, so what they uncover waits too, and so does what
// scrolls onto their spot (T-2091). Nothing here knows
// why a control changed: it appeared, moved, was replaced, or came with a
// cached board's live one. A waiting control wears `data-wait`.
//
// Not covered, on purpose: a click with no pointer press (Enter, Space, a
// screen reader's activate, a script's `click()`), which the browser aims
// at the control itself; anything that acts on other events than click;
// the person's own scroll, which a control rides in its content; and VIEW:
// tabs and disclosures, which only show or hide something on this page. A
// tab's width follows live counts, and a fold in a conversation that is
// being written moves with every line.
const CONTROLS = [
  "button", "a[href]", "summary", "select",
  "input:is([type=button], [type=submit], [type=reset], [type=checkbox], [type=radio], [type=image])",
  ":is([role=button], [role=link], [role=tab], [role=radio], [role=checkbox], [role=switch], [role=option], [role=menuitem])",
].join(", ");
const SCOPE = "[data-acts-on]";
const VIEW = "[role=tab], #modes .mode[data-mode], .column-tab, summary, [aria-expanded]";

function controlOf(el) {
  if (!el?.closest) return null;
  const own = el.closest(CONTROLS);
  if (own) return own;
  const target = el.closest("label")?.control;
  return target?.matches(CONTROLS) ? target : null;
}

const ids = new WeakMap();
let serial = 0;
function nodeId(node) {
  if (!ids.has(node)) ids.set(node, ++serial);
  return ids.get(node);
}

function pressKey(node) {
  const scope = [store.active?.pin.board];
  for (let s = node.closest(SCOPE); s; s = s.parentElement?.closest(SCOPE)) {
    scope.push(s.dataset.actsOn);
    if (s.dataset.session) scope.push(s.dataset.session);
  }
  return JSON.stringify([scope, node.dataset.press || node.id || node.dataset.mode || nodeId(node)]);
}

const meet = (a, b) => {
  const l = Math.max(a.l, b.l), t = Math.max(a.t, b.t), r = Math.min(a.r, b.r), bottom = Math.min(a.b, b.b);
  return r > l && bottom > t ? { l, t, r, b: bottom } : undefined;
};

function guardPresses(win) {
  const doc = win.document, clock = () => win.performance.now();
  // Every control: its seat, since when, the part of its box in sight
  // (`box`), that box cut into parts with who owns each (`parts`), and what
  // was found over it (`covers`). `vacated` is when something last left a spot
  // it now has.
  const recs = new Map(), ranges = new WeakMap(), waiting = new Set();
  let gone = [], drawn = false, raf = 0, sweeper = 0, idle = 0, dirtyAt, press = null;
  let ox = 0, oy = 0;

  // The box a control is pressed through: its label's, or the positioned
  // parent a pseudo-element stretches it over (the Inbox card's open button).
  function pressBox(node, style) {
    const label = node.closest("label");
    if (label?.control === node) return label;
    if (style.position !== "static" || !node.offsetParent) return node;
    const after = win.getComputedStyle(node, "::after");
    return after.position === "absolute" && after.content !== "none" ? node.offsetParent : node;
  }

  function sweep() {
    win.clearTimeout(sweeper);
    let next = Infinity;
    for (const node of waiting) {
      const rec = recs.get(node), left = (rec ? Math.max(rec.since, rec.vacated) : -Infinity) + TAP_WAIT_MS - clock();
      if (left > 0) next = Math.min(next, left);
      else {
        node.removeAttribute("data-wait");
        waiting.delete(node);
      }
    }
    if (waiting.size) sweeper = win.setTimeout(sweep, Math.ceil(next));
  }

  // What left this spot uncovered the control unless it is part of it, is
  // around it, or still lies under it. `x` and `y` are on the glass.
  function leftAt(control, x, y) {
    const here = gone.filter((g) => g.l <= x && x < g.r && g.t <= y && y < g.b);
    if (!here.length) return here;
    const stack = doc.elementsFromPoint(x + ox, y + oy), top = stack.findIndex((el) => controlOf(el) === control);
    const under = new Set(top < 0 ? [] : stack.slice(top + 1));
    return here.filter(({ node }) => node !== control && !node.contains(control) && !control.contains(node) && !under.has(node));
  }

  function look(stamp = clock()) {
    ox = win.visualViewport?.offsetLeft || 0;
    oy = win.visualViewport?.offsetTop || 0;
    const glass = (r) => ({ l: r.left - ox, t: r.top - oy, r: r.right - ox, b: r.bottom - oy });
    const view = { l: 0, t: 0, r: win.innerWidth, b: win.innerHeight };
    // What an element's ancestors do to it: their scroll offsets summed,
    // whether one jumped, and the box they clip it to.
    const memo = new Map();
    const around = (el) => {
      if (!el || el === doc.body || el === doc.documentElement) return { sx: 0, sy: 0, jumped: false, clip: view };
      let info = memo.get(el);
      if (info) return info;
      info = around(el.parentElement);
      const style = win.getComputedStyle(el);
      if (style.overflowX !== "visible" || style.overflowY !== "visible") {
        const now = [el.scrollLeft, el.scrollTop, el.scrollWidth, el.scrollHeight, el.clientWidth, el.clientHeight];
        const old = ranges.get(el);
        const jumped = !!old && (old[0] !== now[0] || old[1] !== now[1]) && old.some((v, i) => i > 1 && v !== now[i]);
        ranges.set(el, now);
        info = {
          sx: info.sx + now[0], sy: info.sy + now[1], jumped: info.jumped || jumped,
          clip: info.clip && meet(info.clip, glass(el.getBoundingClientRect())),
        };
      }
      memo.set(el, info);
      return info;
    };
    // Where an element sits now: its seat (`sameSeat`) and its box in sight.
    const sits = new Map();
    const sit = (el, key, shown = true) => {
      if (sits.has(el)) return sits.get(el);
      const r = shown ? el.getBoundingClientRect() : { left: 0, top: 0, right: 0, bottom: 0 };
      const whole = glass(r), up = shown ? around(el.parentElement) : { sx: 0, sy: 0, jumped: false };
      const seat = {
        key, cx: (whole.l + whole.r) / 2, cy: (whole.t + whole.b) / 2,
        w: shown ? el.offsetWidth || whole.r - whole.l : 0, h: shown ? el.offsetHeight || whole.b - whole.t : 0,
        sx: up.sx, sy: up.sy, jumped: up.jumped,
      };
      const here = { seat, box: seat.w && seat.h && up.clip ? meet(up.clip, whole) : undefined };
      sits.set(el, here);
      return here;
    };
    const same = (a, b) => !!a && !!b && ["l", "t", "r", "b"].every((k) => Math.abs(a[k] - b[k]) <= 1.5);
    const fresh = new Set();
    const reseat = (node, rec) => {
      rec.since = drawn ? stamp : -Infinity;
      if (drawn) fresh.add(node);
    };
    const leave = (node, rec) => {
      if (drawn) for (const part of rec.parts) if (part.mine) gone.push({ ...part, node, at: stamp });
    };
    const found = new Set(doc.querySelectorAll(CONTROLS));
    for (const [node, rec] of recs) if (!found.has(node)) {
      leave(node, rec);
      recs.delete(node);
    }
    for (const node of found) {
      const style = win.getComputedStyle(node), shown = style.visibility === "visible";
      const { seat, box } = sit(shown ? pressBox(node, style) : node, pressKey(node), shown);
      let rec = recs.get(node);
      const kept = rec && sameSeat(rec.seat, seat);
      if (kept) rec.seat = kept;
      else {
        if (rec) leave(node, rec);
        else recs.set(node, (rec = { parts: [], covers: new Map(), vacated: -Infinity }));
        rec.seat = seat;
        rec.parts = [];
        reseat(node, rec);
      }
      rec.was = rec.box;
      rec.box = box;
    }
    // Which parts of each control are its own to press, by the browser's own
    // hit test. A control waits again when a part is uncovered where it sits,
    // or when anything found over it has left its own seat.
    for (const [node, rec] of recs) {
      const b = rec.box, before = rec.parts, parts = [], covers = new Map();
      if (b) {
        const nx = Math.min(3, Math.ceil((b.r - b.l) / 120)), ny = Math.min(3, Math.ceil((b.b - b.t) / 120));
        const w = (b.r - b.l) / nx, h = (b.b - b.t) / ny;
        for (let i = 0; i < nx; i++) for (let j = 0; j < ny; j++) {
          const part = { l: b.l + i * w, t: b.t + j * h, r: b.l + (i + 1) * w, b: b.t + (j + 1) * h };
          const top = doc.elementFromPoint((part.l + part.r) / 2 + ox, (part.t + part.b) / 2 + oy);
          part.mine = controlOf(top) === node;
          parts.push(part);
          if (part.mine || !top || top.contains(node)) continue;
          let outer = top;
          while (outer.parentElement && !outer.parentElement.contains(node)) outer = outer.parentElement;
          covers.set(top, sit(top, "").seat).set(outer, sit(outer, "").seat);
        }
      }
      const opened = same(rec.was, b) && before.length === parts.length && parts.some((part, i) => part.mine && !before[i].mine);
      const bared = [...rec.covers].some(([el, seat]) => !el.isConnected || !sameSeat(seat, sit(el, "").seat));
      if (rec.since !== stamp && (opened || bared)) reseat(node, rec);
      else if (drawn && !waiting.has(node) && stamp - rec.since < TAP_WAIT_MS) fresh.add(node);
      rec.parts = parts;
      rec.covers = covers;
    }
    const at = clock();
    gone = gone.filter((g) => at - g.at < TAP_WAIT_MS);
    // A control that rode a scroll keeps its seat, yet a press on it is refused
    // where something else just was (`allowed`), so it wears the wait too: Back
    // came to rest where Jump to latest had hidden, and looked ready (T-2091).
    for (const [node, rec] of recs) {
      let vacated = -Infinity;
      for (const part of rec.parts) if (part.mine) for (const g of gone) {
        const both = meet(part, g);
        if (both) for (const left of leftAt(node, (both.l + both.r) / 2, (both.t + both.b) / 2)) vacated = Math.max(vacated, left.at);
      }
      if (vacated > Math.max(rec.since, rec.vacated) || (vacated > rec.since && !waiting.has(node))) fresh.add(node);
      rec.vacated = vacated;
    }
    // A control in sight wears the wait, and its fade starts over with it
    // (style.css, `tap-ready`).
    for (const node of fresh) if (node.matches(VIEW) || !recs.get(node).parts.some((part) => part.mine)) fresh.delete(node);
    const again = [...fresh].filter((node) => node.hasAttribute("data-wait"));
    for (const node of again) node.removeAttribute("data-wait");
    if (again.length) void doc.documentElement.offsetWidth;
    for (const node of fresh) {
      node.setAttribute("data-wait", "");
      waiting.add(node);
    }
    if (waiting.size) sweep();
    // While an animation with an end still runs, a box can be moving: look
    // again next frame, so a control stays dim until it has come to rest.
    if (doc.getAnimations?.().some((a) => a.playState === "running" && a.animationName !== "tap-ready" &&
        Number.isFinite(a.effect?.getComputedTiming().endTime))) soon();
  }

  const lookNow = () => {
    if (raf) win.cancelAnimationFrame(raf);
    win.clearTimeout(idle);
    raf = 0;
    const stamp = dirtyAt;
    dirtyAt = undefined;
    look(stamp);
  };
  const soon = () => { raf ||= win.requestAnimationFrame(lookNow); };
  if (typeof MutationObserver === "function") {
    new MutationObserver((records) => {
      if (records.every((r) => r.type === "attributes" && r.attributeName === "data-wait")) return;
      dirtyAt ??= clock();
      soon();
    }).observe(doc.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
  }
  // What moves a box with no change to the page: a finished animation, a
  // loaded picture, the keyboard, a turned phone. A scroll moves none in its
  // content; the look after it only keeps the boxes in sight current.
  for (const type of ["animationstart", "transitionrun", "animationend", "transitionend", "load"]) doc.addEventListener(type, soon, true);
  for (const target of [win, win.visualViewport]) for (const type of ["resize", "scroll"]) target?.addEventListener(type, soon);
  win.addEventListener("scroll", () => {
    win.clearTimeout(idle);
    idle = win.setTimeout(lookNow, 120);
  }, true);

  function allowed(control, x, y, at) {
    if (control.matches(VIEW)) return true;
    const rec = recs.get(control);
    if (!rec) return false;
    const point = { x: x - ox, y: y - oy };
    return pressAllowed(rec.since, leftAt(control, point.x, point.y), point, at);
  }

  // What a press covers: the point, and for a touch its contact's corners and
  // edges (half its width and height, as the event reports them).
  function pressedAt(event, at) {
    const found = new Set(), sampled = new Set();
    const rx = event.pointerType === "touch" ? Math.max(0, (event.width || 0) / 2) : 0;
    const ry = event.pointerType === "touch" ? Math.max(0, (event.height || 0) / 2) : 0;
    const points = [[0, 0]];
    if (rx || ry) for (const dx of [-rx, 0, rx]) for (const dy of [-ry, 0, ry]) if (dx || dy) points.push([dx, dy]);
    const probe = (control, x, y) => {
      if (!control || sampled.has(control)) return;
      sampled.add(control);
      if (allowed(control, x, y, at)) found.add(pressKey(control));
    };
    probe(controlOf(event.target), event.clientX, event.clientY);
    for (const [dx, dy] of points) {
      const x = event.clientX + dx, y = event.clientY + dy;
      probe(controlOf(doc.elementFromPoint(x, y)), x, y);
    }
    return found;
  }

  // The press in progress: what it began on. Cleared by the click it makes,
  // or by a cancelled touch or a drag, which make none (on WebKit a card's
  // drag left standing refused the next click, opening a ticket).
  win.addEventListener("pointerdown", (event) => {
    if (!event.isPrimary) return;
    lookNow();
    press = { controls: pressedAt(event, clock()), began: event.timeStamp };
  }, true);
  win.addEventListener("pointercancel", (event) => { if (event.isPrimary) press = null; }, true);
  win.addEventListener("dragstart", () => { press = null; }, true);
  // A click follows its release at once; a press with none (a release off
  // the page, a gesture the engine kept) is forgotten soon after.
  win.addEventListener("pointerup", (event) => {
    if (!event.isPrimary) return;
    const was = press;
    win.setTimeout(() => { if (press === was) press = null; }, 1000);
  }, true);
  win.addEventListener("click", (event) => {
    // `detail` counts the pointer's clicks: a keyboard's or a script's click
    // has none, is not this press's, and leaves it for the release.
    store.sendPress = undefined;
    if (!event.detail) return;
    const down = press;
    press = null;
    const control = controlOf(event.target);
    if (!control) return;
    const cancel = () => {
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    // A second press can start on Stop, retry, mail or a replacement
    // session's launch. Only the two composer buttons share this guard.
    const at = down?.began ?? event.timeStamp;
    const guard = store.sendGuard;
    if (guard && at < guard.until && guard.board === store.active?.pin.board &&
        (control.id === "send" || control.id === "stop") &&
        control.closest(SCOPE)?.dataset.actsOn === JSON.stringify(["composer", guard.ticket])) return cancel();
    if (down) {
      if (!down.controls.has(pressKey(control))) return cancel();
    } else {
      // A click whose press was not seen is measured where it lands.
      lookNow();
      if (!allowed(control, event.clientX, event.clientY, clock())) return cancel();
    }
    // The submit default action follows click. requestSubmit() from the
    // keyboard has no submitter and must never borrow a pointer's clock.
    if (control.id === "send") store.sendPress = at;
  }, true);

  // The page's first draw: what it shows is pressed at once.
  return () => {
    lookNow();
    drawn = true;
  };
}

try {
  await init();
  const storage = await openIdentity();
  let identity = await storage.read();
  if (!identity) {
    const crypto = new Browser();
    identity = { seed: crypto.seed(), boards: [] };
    crypto.free();
    await storage.save(identity);
  }
  await store.boot(storage, identity);
} catch {
  // The pairing page carries the status line the failure is read from.
  store.screen = "pair";
  store.status =
    "Could not load the browser module or device storage. Check the deployment and browser storage permissions.";
  store.emit();
}
