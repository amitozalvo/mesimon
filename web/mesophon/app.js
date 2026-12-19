// Boot: load the Wasm crypto and the device identity, then hand the page to
// the store and the view. Window-level events are wired here and nowhere else.
import init, { Browser } from "./pkg/mesimon_web.js";
import { openIdentity } from "./identity.js";
import { Store } from "./store.js";
import { html, render } from "./html.js";
import { App } from "./shell.js";
import { paintBar } from "./themes.js";
import { followViewport, movedPoint, pressAllowed, tapPoint } from "./viewport.js";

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
matchMedia("(max-width: 700px)").addEventListener("change", (e) => { if (e.matches) store.clearHiddenSearch(); });
// Let CSS :active feedback paint under a touch on iOS Safari (T-1925).
document.addEventListener("touchstart", () => {}, { passive: true });
// A control acts only on a press that began on it (T-1900): below.
guardPresses(window);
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
  else store.navigateTicket(link.get("board"), link.get("ticket"));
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
// Not covered, on purpose: a click with no pointer press (Enter, Space, a
// screen reader's activate, a script's `click()`), which the browser aims
// at the control itself and which leaves a held press alone; a press that
// began on a control and is released on it after it moved; anything that
// acts on other events than click (the hand chip's touch release, swipes,
// drags, keys); fields, whose focus is not an action. Its known limit: a
// contact wide enough to touch two neighbours begins on both.
const CONTROLS = [
  "button", "a[href]", "summary", "select",
  "input:is([type=button], [type=submit], [type=reset], [type=checkbox], [type=radio], [type=image])",
  ":is([role=button], [role=link], [role=tab], [role=radio], [role=checkbox], [role=switch], [role=option], [role=menuitem])",
].join(", ");
const SCOPE = "[data-acts-on]";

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

function rect(node) {
  const label = node.closest("label");
  const box = label?.control === node ? label : node.matches?.(".need-rich > .need-open") ? node.parentElement : node;
  const { left, top, right, bottom } = box.getBoundingClientRect();
  return { key: pressKey(node), left, top, right, bottom };
}

function readView(nodes, before) {
  const scale = window.visualViewport?.scale ?? 1;
  // The keyboard shifts client coordinates even for taps inside a dialog.
  const { left: rootLeft, top: rootTop } = document.body.getBoundingClientRect();
  // Hiding a scroller during navigation can make its reported offset
  // zero. The person didn't scroll the old page back to the top.
  const offsets = nodes.map((n, i) => before && !n.getClientRects().length
    ? before.offsets[i] : { x: n.scrollLeft, y: n.scrollTop });
  return { scale, rootLeft, rootTop, offsets };
}

// A mounted control can be covered at just part of its rectangle. Capture
// the overlap before the first click dismisses the layer. Ask the browser
// for paint order so the scrim never obscures controls in its own sheet.
const LAYERS = ".toast-body, #sidebar.open, .scrim, #needs-sheet, #latest, #attach-menu, " +
  '#board-list, .detail-scrim, #shell[data-mode="board"][data-detail="true"] #detail, ' +
  ".need-rich :is(.need-body, .need-actions) :is(button, a, input, textarea, select, pre, code, .need-code)";
function coveredParts(node, r, layers) {
  const covers = [];
  for (const [layer, box] of layers) {
    if (layer.contains(node)) continue;
    const left = Math.max(r.left, box.left), right = Math.min(r.right, box.right);
    const top = Math.max(r.top, box.top), bottom = Math.min(r.bottom, box.bottom);
    if (right <= left || bottom <= top) continue;
    const stack = document.elementsFromPoint(
      (Math.max(0, left) + Math.min(innerWidth, right)) / 2,
      (Math.max(0, top) + Math.min(innerHeight, bottom)) / 2,
    );
    if (stack.find(el => el === layer || controlOf(el) === node) === layer)
      covers.push({ left, right, top, bottom });
  }
  return covers;
}

// Capture before any click handler can replace a control. Keep the DOM
// references here, separate from the plain descriptors used by the verdict.
function snapshot(control, point, at) {
  const nodes = [], before = [];
  const ancestors = new Map();
  function containers(n) {
    if (!n || n === document.body) return [];
    if (ancestors.has(n)) return ancestors.get(n);
    let chain = containers(n.parentElement);
    if (/(auto|scroll)/.test(getComputedStyle(n).overflow)) chain = [...chain, nodes.push(n) - 1];
    ancestors.set(n, chain);
    return chain;
  }
  let first;
  // Controls behind a modal do not own hits while it is open.
  const root = control.closest("dialog[open]") || document;
  const layers = Array.from(root.querySelectorAll(LAYERS), n => [n, n.getBoundingClientRect()])
    .filter(([, box]) => box.width && box.height);
  for (const n of root.querySelectorAll(CONTROLS)) {
    const r = rect(n);
    if (n !== control && (r.bottom <= 0 || r.right <= 0 || r.left >= innerWidth || r.top >= innerHeight ||
        r.right <= r.left || r.bottom <= r.top || getComputedStyle(n).visibility !== "visible")) continue;
    r.containers = containers(n.parentElement);
    if (layers.length) r.covers = coveredParts(n, r, layers);
    before.push(r);
    if (n === control) first = r;
  }
  if (!first) return;
  const clamped = tapPoint(point, first);
  if (clamped.x !== point.x || clamped.y !== point.y) {
    const pad = {
      left: first.left + Math.min(0, point.x - clamped.x),
      right: first.right + Math.max(0, point.x - clamped.x),
      top: first.top + Math.min(0, point.y - clamped.y),
      bottom: first.bottom + Math.max(0, point.y - clamped.y),
    };
    for (const r of before)
      if (r !== first && r.left <= point.x && point.x < r.right && r.top <= point.y && point.y < r.bottom)
        (r.covers ??= []).push(pad);
  }
  const view = readView(nodes);
  return { nodes, guard: { first, point: clamped, at, before, view } };
}

// What a press covers: the point, and for a touch its contact's corners and
// edges (half its width and height, as the event reports them).
function pressedAt(doc, event, guards) {
  const found = new Set();
  const rx = event.pointerType === "touch" ? Math.max(0, (event.width || 0) / 2) : 0;
  const ry = event.pointerType === "touch" ? Math.max(0, (event.height || 0) / 2) : 0;
  const points = [[0, 0]];
  if (rx || ry) for (const dx of [-rx, 0, rx]) for (const dy of [-ry, 0, ry]) if (dx || dy) points.push([dx, dy]);
  const views = guards.map(g => readView(g.nodes, g.guard.view));
  const sampled = new Set();
  const point = { x: event.clientX, y: event.clientY };
  function probe(control) {
    if (!control || sampled.has(control)) return;
    sampled.add(control);
    const candidate = rect(control);
    if (control.matches('button[type="submit"],[data-press="send-words"],[data-press="send"],[data-press="send-question"]'))
      candidate.submitFor = editorOf(control);
    if (guards.every(({ guard }, i) => pressAllowed(candidate, point, guard, views[i], event.timeStamp)))
      found.add(candidate.key);
  }
  probe(controlOf(event.target));
  for (const [dx, dy] of points)
    probe(controlOf(doc.elementFromPoint(point.x + dx, point.y + dy)));
  return found;
}

function editorOf(node) {
  const editor = node.closest(".hand-editor, .proposal-clarify, form");
  return editor && nodeId(editor);
}

function guardPresses(win) {
  const doc = win.document;
  // The press in progress: what it began on. Cleared by the click it makes,
  // or by a cancelled touch or a drag, which make none (on WebKit a card's
  // drag left standing refused the next click, opening a ticket).
  let press = null, activation, last;
  const settlements = new Set();
  // Only the synchronous send can borrow this click. Its reply may be
  // much later, even during a different hand's press.
  store.handSettlement = () => {
    if (!activation?.event.eventPhase) return;
    const origin = activation.shot;
    return () => {
      const { guard, nodes } = origin;
      const view = readView(nodes, guard.view);
      if (view.scale !== guard.view.scale) return;
      const p = movedPoint(guard.point, guard.first, guard.view, view);
      const owner = () => controlOf(doc.elementFromPoint(p.x, p.y));
      const button = owner();
      if (!button || pressKey(button) !== guard.first.key) return;
      const shot = snapshot(button, p, performance.now());
      win.requestAnimationFrame(() => {
        const after = owner();
        if (!shot || (after && pressKey(after) === guard.first.key)) return;
        // The collapse can clamp scrollTop. Only a subsequent scroll
        // moves the protected point away from the finger.
        shot.guard.view.offsets = readView(shot.nodes, shot.guard.view).offsets;
        settlements.add(shot);
        win.setTimeout(() => settlements.delete(shot), 500);
      });
    };
  };
  win.addEventListener("pointerdown", (event) => {
    if (!event.isPrimary) return;
    const guards = last ? [last, ...settlements] : [...settlements];
    press = { controls: pressedAt(doc, event, guards), began: event.timeStamp, point: { x: event.clientX, y: event.clientY } };
  }, true);
  // Typing starts a new submission. It does not release other controls
  // under the finger, and neither wheel nor keydown cancels protection.
  win.addEventListener("input", ({ target }) => {
    if (last && target.matches('textarea,input[type="text"],input:not([type])'))
      last.guard.edited = editorOf(target);
  }, true);
  win.addEventListener("pointercancel", (event) => {
    if (event.isPrimary) press = null;
  }, true);
  win.addEventListener("dragstart", () => { press = null; }, true);
  // A click follows its release at once; a press with none (a release off
  // the page, a gesture the engine kept) is forgotten soon after.
  win.addEventListener("pointerup", (event) => {
    if (!event.isPrimary) return;
    if (press) press.point = { x: event.clientX, y: event.clientY };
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
    if (down && !down.controls.has(pressKey(control))) return cancel();
    const shot = snapshot(control, down?.point ?? { x: event.clientX, y: event.clientY }, event.timeStamp);
    last = shot;
    activation = shot && { event, shot };
    win.setTimeout(() => { if (activation?.event === event) activation = undefined; }, 0);
    win.setTimeout(() => { if (last === shot) last = undefined; }, 500);
    // The submit default action follows click. requestSubmit() from the
    // keyboard has no submitter and must never borrow a pointer's clock.
    if (control.id === "send") store.sendPress = at;
  }, true);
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
