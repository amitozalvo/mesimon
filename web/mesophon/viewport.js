// The page is the visual viewport (T-700). `body` is sized to it, not to the
// layout viewport, because a software keyboard on a phone shrinks only the
// visual one on iOS Safari: `100dvh` and `interactive-widget=resizes-content`
// change nothing there. Safari then scrolls the visual viewport down the
// layout viewport to show the focused field, so a body that is the right
// height but still at the top sat above what the person saw, by up to the
// keyboard's height: the whole page pushed out of view. `--viewport-top` is
// that scroll, and `body` moves down by it.
export function viewportVars(visual, fallbackHeight) {
  const height = visual?.height || fallbackHeight;
  // pageTop is the visible top in the page's own coordinates: the layout
  // viewport's scroll plus the visual viewport's offset within it.
  const top = Math.max(0, visual?.pageTop || 0);
  return { "--viewport-height": `${height}px`, "--viewport-top": `${top}px` };
}

// The phone layout's breakpoint, for what a phone says differently (T-2122).
export const PHONE_QUERY = "(max-width: 700px)";
export const onPhone = () => typeof matchMedia === "function" && matchMedia(PHONE_QUERY).matches;

// A keyboard is at least this much shorter than the window; a collapsed
// address bar changes both heights together and a pinch-zoom is the one
// other thing that parts them, where a dropped inset costs nothing.
export const KEYBOARD_MIN_PX = 100;

// Whether something covers the bottom of the window: the visual viewport is
// shorter than the layout viewport, a keyboard in practice. iOS reports
// `safe-area-inset-bottom` for the home indicator all the while, though the
// keyboard sits on it, so the page kept a band of padding under the composer.
export function keyboardUp(visual, windowHeight) {
  return !!visual?.height && windowHeight - visual.height > KEYBOARD_MIN_PX;
}

// Keeps the two variables on the root element as the viewport moves. iOS
// reports the keyboard's shrink on `resize` and its scroll on `scroll`, so
// both are followed. Set through the CSSOM, outside the page's CSP.
export function followViewport(win = window, root = win.document.documentElement) {
  const apply = () => {
    for (const [name, value] of Object.entries(viewportVars(win.visualViewport, win.innerHeight))) {
      root.style.setProperty(name, value);
    }
    // `--safe-bottom` (style.css) is the bottom inset, 0 while the keyboard is up.
    if (keyboardUp(win.visualViewport, win.innerHeight)) root.dataset.keyboard = "up";
    else delete root.dataset.keyboard;
  };
  win.visualViewport?.addEventListener("resize", apply);
  win.visualViewport?.addEventListener("scroll", apply);
  win.addEventListener("resize", apply);
  apply();
}

// All rectangles are in client coordinates. The pane ends above the mascot
// and composer. Flex layout normally already excludes both them and the
// keyboard, so intersect the three edges instead of subtracting heights.
export const FADE_PX = 72;
export function chatGeometry({
  box, outerBottom = Infinity, visualBottom = Infinity, screenHeight,
  scrollHeight, clientHeight, scrollTop, pending = false, awayReader = false,
  editor, pill, handControls = [],
}) {
  const usableBottom = Math.min(box.bottom, outerBottom, visualBottom);
  const usableHeight = Math.max(0, usableBottom - box.top);
  // Clipping doesn't extend the browser's scroll range. In particular,
  // rubber-band offsets at either end don't change what can be reached.
  const max = Math.max(0, scrollHeight - clientHeight);
  const top = Math.max(0, Math.min(max, scrollTop));
  const remaining = max - top;
  const atLatest = remaining < 24;
  const more = remaining > 2 || pending || awayReader;

  let editorDelta = 0, noteMaxHeight;
  if (editor) {
    const { hand, question, controls, editorFoot, noteOffsetHeight } = editor;
    // Jump and the fade take no room. A change of label must never move
    // Send under a finger. Allow for the count and Close below the note.
    if (noteOffsetHeight != null) {
      const room = usableHeight - (editorFoot - controls.top - noteOffsetHeight) - 8;
      noteMaxHeight = Math.max(44, Math.floor(Math.min(screenHeight / 2, room)));
    }
    let { top: start, bottom: end } = hand;
    // Only on the transition that hides the composer (T-1947).
    if (editor.stepBottom > end && editor.stepBottom - start <= usableHeight) end = editor.stepBottom;
    // When bringing the first hand down into view, include the space above
    // it if it fits. A later hand can then close under a press without a
    // clamp to zero moving this hand's Send (T-1944).
    if (editor.first && start < box.top && end + top <= usableBottom) start = box.top - top;
    if (end - start > usableHeight) {
      end = editorFoot - controls.top <= usableHeight ? editorFoot : controls.bottom;
      start = end - question.top <= usableHeight ? question.top : controls.top;
    }
    // Even the controls can exceed a short screen. Keep their action end
    // visible, including when the top is already above the viewport.
    if (end - start > usableHeight || end > usableBottom) editorDelta = Math.ceil(end - usableBottom);
    else if (start < box.top) editorDelta = Math.floor(start - box.top);
  }

  const bandTop = Math.max(box.top, usableBottom - FADE_PX), slop = 4;
  let underPill = false, inBand = false;
  if (more && usableHeight > 0) for (const r of handControls) {
    if (r.right <= r.left || r.bottom <= r.top || r.bottom <= box.top || r.top >= usableBottom) continue;
    if (r.right > box.left && r.left < box.right && r.bottom > bandTop) inBand = true;
    if (pill && r.right > pill.left - slop && r.left < pill.right + slop &&
        r.bottom > pill.top - slop && r.top < pill.bottom + slop) underPill = true;
    if (inBand && (underPill || !pill)) break;
  }
  return { usableBottom, usableHeight, max, top, remaining, atLatest, more,
    editorDelta, noteMaxHeight, underPill, inBand };
}

// Observe before a render diff, at resize entry or on scroll. A placement
// commits its actual readback immediately, even when no event will fire.
// A native caret move also sets the baseline without changing reader intent.
export function chatScrollStep(previous, { top, max, atLatest }, source = "observe") {
  const expected = Math.min(previous.top, max);
  const reader = source === "observe" && Math.abs(top - expected) > 1;
  // Don't forgive a fresh pixel on every frame of a slow drag.
  return { top: !reader && source === "observe" ? expected : top,
    reader, following: reader ? atLatest : previous.following };
}

// A list that follows its newest line stays on it when its box or its rows
// change size without a render (T-1219): the keyboard opening shrinks the
// box, a larger text size or a picture loading grows a row. A reader who
// scrolled up stays where they are. A box that shrinks fires a scroll
// before the resize is seen, its offset unchanged or moved by the browser's
// scroll anchoring, and the list's own handler reads that as the reader
// leaving the end: a scroll that comes while the box is not the height last
// seen is the resize's, and the resize judges the end by what was known
// before it. What each list knows lives with its element, and its scroll
// listener with it: a render that subscribes again (the list's own scroll
// handler can cause one, mid-event) never drops a scroll.
const ends = new WeakMap();
export function keepAtEnd(node, following) {
  if (!node || typeof ResizeObserver !== "function") return undefined;
  let end = ends.get(node);
  if (!end) {
    end = { top: node.scrollTop, height: node.clientHeight, atEnd: following(), following, watched: new Set() };
    end.watch = new ResizeObserver(() => {
      end.height = node.clientHeight;
      if (end.atEnd && node.getClientRects().length) node.scrollTop = node.scrollHeight;
      end.top = node.scrollTop;
    });
    ends.set(node, end);
    node.addEventListener("scroll", () => {
      if (node.clientHeight !== end.height || node.scrollTop === end.top) return;
      end.top = node.scrollTop;
      end.atEnd = end.following();
    });
  }
  end.following = following;
  if (node.scrollTop !== end.top) {
    if (node.clientHeight === end.height) end.atEnd = following();
    end.top = node.scrollTop;
  }
  const now = new Set([node, ...node.children]);
  for (const el of end.watched) if (!now.has(el)) end.watch.unobserve(el);
  for (const el of now) if (!end.watched.has(el)) end.watch.observe(el);
  end.watched = now;
  return () => queueMicrotask(() => {
    if (!node.isConnected && ends.get(node) === end) {
      end.watch.disconnect();
      ends.delete(node);
    }
  });
}

// Whether a key in a message field sends it (T-1267). On a computer Enter
// sends and Shift+Enter breaks the line, as at the agent's own prompt. On a
// phone or a tablet without a mouse, Return is the keyboard's only way to a
// new line, so it stays one and the Send button sends. Ctrl or Cmd+Enter
// sends on both. A computer is a page whose primary pointer is fine: a mouse
// or a trackpad. An Enter that commits an IME's text is never a send; Safari
// reports that one as keyCode 229 with `isComposing` already false.
export function enterSends(event, win = window) {
  if (event.key !== "Enter" || event.isComposing || event.keyCode === 229) return false;
  if (event.ctrlKey || event.metaKey) return true;
  if (event.shiftKey || event.altKey) return false;
  return !!win.matchMedia?.("(pointer: fine)").matches;
}

// The sit-still rule (T-1970). A press acts only on a control that is the same
// control, in the same place and in sight, as it was TAP_WAIT_MS earlier.
export const TAP_WAIT_MS = 500;
// A card's press feedback scales it by 1.5%, which moves its buttons up to 3 px.
const SEAT_SLACK = 4;

// A seat is where a control sits: its key, its centre on the glass (cx, cy),
// its layout size (w, h), the scroll offsets above it summed (sx, sy), and
// whether a scroller above it jumped (its offset and its range changed
// together: a clamp or an anchor, never the person's own scroll). It kept its
// seat if it is the same on the glass or, with no jump, in the content it
// scrolls with. Returns the seat to compare the next look against, which
// stays the first one's so that small steps cannot add up to a move.
export function sameSeat(was, is) {
  if (was.key !== is.key || Math.abs(was.w - is.w) > 1.5 || Math.abs(was.h - is.h) > 1.5) return undefined;
  const near = (dx, dy) => Math.abs(dx) <= SEAT_SLACK && Math.abs(dy) <= SEAT_SLACK;
  if (near(is.cx - was.cx, is.cy - was.cy)) return { ...was, sx: is.sx, sy: is.sy };
  const cx = was.cx + was.sx - is.sx, cy = was.cy + was.sy - is.sy;
  return !is.jumped && near(is.cx - cx, is.cy - cy) ? { ...was, cx, cy, sx: is.sx, sy: is.sy } : undefined;
}

// `since` is when the control last took its seat (-Infinity at the page's
// first draw). `gone` lists what left the glass lately: the box another
// control or a cover had in sight until `at`, when it moved, changed or went.
export function pressAllowed(since, gone, point, at) {
  if (at - since < TAP_WAIT_MS) return false;
  return !gone.some((g) => at - g.at < TAP_WAIT_MS && g.l <= point.x && point.x < g.r && g.t <= point.y && point.y < g.b);
}

// A control acts only on a press that began on it (T-1900). When the page
// moves between a finger or a button going down and coming up, the
// browser's click lands on whatever is under the pointer at the end: a
// hand's Send a note grew under, Jump to latest where a withdrawn hand's
// Send was, a permission's Approve when the snapshot put another request
// behind it. One rule for the whole page, wired once here, so no control
// carries its own guard.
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

function pressKey(node, store) {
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

export function guardPresses(win, store) {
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
  // around it, or still lies under it. `x` and `y` are on the glass (in the
  // control's settled plane frame while `#shell[data-slide]` moves it by `tx`).
  function leftAt(control, x, y, tx = 0) {
    const here = gone.filter((g) => g.l <= x && x < g.r && g.t <= y && y < g.b);
    if (!here.length) return here;
    const gx = x + ox + tx, gy = y + oy;
    const stack = gx >= 0 && gx < win.innerWidth ? doc.elementsFromPoint(gx, gy) : [];
    const top = stack.findIndex((el) => controlOf(el) === control);
    const under = new Set(top < 0 ? [] : stack.slice(top + 1));
    return here.filter(({ node }) => node !== control && !node.contains(control) && !control.contains(node) && !under.has(node));
  }

  // While a phone ticket slides in, out or back (`#shell[data-slide]`, T-2132)
  // or a phone Board column / Ticket tab track slides horizontally
  // (`.column-track[data-sliding]`, `.detail-tabs-track[data-sliding]`, T-2139),
  // controls inside the destination plane ride that plane's `translateX` into
  // their settled rest seats without changing layout, while leaving/off-track
  // planes are inert. Measuring the destination plane in its settled rest
  // frame starts its 500 ms sit-still clock at the navigation commit rather
  // than after the ~300 ms slide, and leaves real layout shifts guarded.
  function slideState() {
    const shell = doc.getElementById?.("shell");
    if (!shell) return null;
    const shellKind = shell.dataset.slide;
    const colTrack = shell.querySelector?.(".column-track[data-sliding]");
    const tabTrack = shell.querySelector?.(".detail-tabs-track[data-sliding]");
    if (!shellKind && !colTrack && !tabTrack) return null;
    return {
      shell,
      shellKind,
      detailActive: shell.dataset.detail === "true",
      left: shell.getBoundingClientRect().left,
      colTrack,
      tabTrack,
      planes: new Map(),
    };
  }
  function planeInfo(slide, el) {
    if (!slide || !el || !slide.shell.contains(el)) return { active: true, tx: 0 };
    let tx = 0;
    let clipL = 0;
    let clipR = win.innerWidth;
    if (slide.shellKind) {
      const plane = el.closest("#detail, #work-list, #board-header");
      if (plane) {
        let info = slide.planes.get(plane);
        if (!info) {
          const active = (plane.id === "detail") === slide.detailActive;
          info = { active, tx: active ? plane.getBoundingClientRect().left - slide.left : 0 };
          slide.planes.set(plane, info);
        }
        if (!info.active) return { active: false, tx: 0, clipL, clipR };
        tx += info.tx;
      }
    }
    if (slide.colTrack && slide.colTrack.contains(el)) {
      const col = el.closest(".column");
      if (col) {
        let info = slide.planes.get(col);
        if (!info) {
          const active = col.getAttribute("aria-hidden") !== "true";
          const vp = slide.colTrack.parentElement;
          const vr = vp.getBoundingClientRect();
          info = {
            active,
            tx: active ? col.getBoundingClientRect().left - vr.left : 0,
            clipL: vr.left - ox,
            clipR: vr.right - ox,
          };
          slide.planes.set(col, info);
        }
        if (!info.active) return { active: false, tx: 0, clipL: info.clipL, clipR: info.clipR };
        const baseTx = tx;
        tx += info.tx;
        clipL = info.clipL - baseTx;
        clipR = info.clipR - baseTx;
      }
    }
    if (slide.tabTrack && slide.tabTrack.contains(el)) {
      const page = el.closest(".detail-tab-page");
      if (page) {
        let info = slide.planes.get(page);
        if (!info) {
          const active = !page.classList.contains("detail-tab-peer");
          const vp = slide.tabTrack.parentElement;
          const vr = vp.getBoundingClientRect();
          info = {
            active,
            tx: active ? page.getBoundingClientRect().left - vr.left : 0,
            clipL: vr.left - ox,
            clipR: vr.right - ox,
          };
          slide.planes.set(page, info);
        }
        if (!info.active) return { active: false, tx: 0, clipL: info.clipL, clipR: info.clipR };
        const baseTx = tx;
        tx += info.tx;
        clipL = info.clipL - baseTx;
        clipR = info.clipR - baseTx;
      }
    }
    return { active: true, tx, clipL, clipR };
  }

  function look(stamp = clock()) {
    ox = win.visualViewport?.offsetLeft || 0;
    oy = win.visualViewport?.offsetTop || 0;
    const slide = slideState();
    const planeFor = (el) => planeInfo(slide, el);
    const glass = (r, tx = 0) => ({ l: r.left - ox - tx, t: r.top - oy, r: r.right - ox - tx, b: r.bottom - oy });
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
        const { tx } = planeFor(el);
        info = {
          sx: info.sx + now[0], sy: info.sy + now[1], jumped: info.jumped || jumped,
          clip: info.clip && meet(info.clip, glass(el.getBoundingClientRect(), tx)),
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
      const { tx } = shown ? planeFor(el) : { tx: 0 };
      const whole = glass(r, tx), up = shown ? around(el.parentElement) : { sx: 0, sy: 0, jumped: false };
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
      if (drawn) for (const part of rec.parts) if (part.mine || part.offSlide) gone.push({ ...part, node, at: stamp });
    };
    const found = new Set(doc.querySelectorAll(CONTROLS));
    for (const [node, rec] of recs) if (!found.has(node)) {
      leave(node, rec);
      recs.delete(node);
    }
    for (const node of found) {
      const style = win.getComputedStyle(node), shown = style.visibility === "visible" && planeFor(node).active;
      const { seat, box } = sit(shown ? pressBox(node, style) : node, pressKey(node, store), shown);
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
        const { tx, clipL = 0, clipR = view.r } = planeFor(node);
        const nx = Math.min(3, Math.ceil((b.r - b.l) / 120)), ny = Math.min(3, Math.ceil((b.b - b.t) / 120));
        const w = (b.r - b.l) / nx, h = (b.b - b.t) / ny;
        for (let i = 0; i < nx; i++) for (let j = 0; j < ny; j++) {
          const part = { l: b.l + i * w, t: b.t + j * h, r: b.l + (i + 1) * w, b: b.t + (j + 1) * h };
          const mx = (part.l + part.r) / 2, my = (part.t + part.b) / 2, gx = mx + tx;
          if (tx && (gx < clipL || gx >= clipR)) {
            const over = doc.elementFromPoint(mx + ox, my + oy);
            const blocked = !!over && !slide.shell.contains(over);
            part.mine = false;
            part.offSlide = !blocked;
            parts.push(part);
            if (!blocked || over.contains(node)) continue;
            let outer = over;
            while (outer.parentElement && !outer.parentElement.contains(node)) outer = outer.parentElement;
            covers.set(over, sit(over, "").seat).set(outer, sit(outer, "").seat);
            continue;
          }
          const top = doc.elementFromPoint(gx + ox, my + oy);
          part.mine = controlOf(top) === node;
          parts.push(part);
          if (part.mine || !top || top.contains(node)) continue;
          let outer = top;
          while (outer.parentElement && !outer.parentElement.contains(node)) outer = outer.parentElement;
          covers.set(top, sit(top, "").seat).set(outer, sit(outer, "").seat);
        }
      }
      const opened = same(rec.was, b) && before.length === parts.length &&
        parts.some((part, i) => part.mine && !before[i].mine && !before[i].offSlide);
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
      const { tx } = rec.parts.length ? planeFor(node) : { tx: 0 };
      for (const part of rec.parts) if (part.mine || part.offSlide) for (const g of gone) {
        const both = meet(part, g);
        if (both) for (const left of leftAt(node, (both.l + both.r) / 2, (both.t + both.b) / 2, tx)) vacated = Math.max(vacated, left.at);
      }
      if (vacated > Math.max(rec.since, rec.vacated) || (vacated > rec.since && !waiting.has(node))) fresh.add(node);
      rec.vacated = vacated;
    }
    // A control in sight wears the wait, and its fade starts over with it
    // (style.css, `tap-ready`).
    for (const node of fresh) if (node.matches(VIEW) || !recs.get(node).parts.some((part) => part.mine || part.offSlide)) fresh.delete(node);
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
    const slide = slideState();
    const { active, tx } = planeInfo(slide, control);
    if (!active) return false;
    const point = { x: x - ox - tx, y: y - oy };
    return pressAllowed(rec.since, leftAt(control, point.x, point.y, tx), point, at);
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
      if (allowed(control, x, y, at)) found.add(pressKey(control, store));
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
      if (!down.controls.has(pressKey(control, store))) return cancel();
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
