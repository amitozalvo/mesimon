// A notice goes with a swipe, as a phone's own notifications do (T-628):
// sideways either way, and with `up` upward too. A press that never moves
// past the slop stays a tap on whatever it pressed. The drag rides the
// `translate` property, so a notice's own `transform` keeps placing it.
const SLOP = 10; // px before a press is a drag
const FAR = 0.35; // of the notice's size, or a flick
const FLICK = 0.5; // px per ms

export function swipeAway(el, dismiss, { up = false } = {}) {
  let press, axis, offset, swallow;
  const reset = () => {
    el.classList.remove("swiping");
    el.style.translate = "";
    el.style.opacity = "";
  };
  const down = (event) => {
    swallow = false;
    if (!event.isPrimary || event.button > 0) return;
    press = { x: event.clientX, y: event.clientY, at: event.timeStamp, id: event.pointerId };
    axis = undefined;
    offset = 0;
  };
  const move = (event) => {
    if (!press || event.pointerId !== press.id) return;
    const x = event.clientX - press.x;
    const y = event.clientY - press.y;
    if (!axis) {
      if (Math.hypot(x, y) < SLOP) return;
      if (Math.abs(x) >= Math.abs(y)) axis = "x";
      else if (up && y < 0) axis = "y";
      else {
        press = undefined;
        return;
      }
      el.setPointerCapture?.(event.pointerId);
      el.classList.add("swiping");
    }
    offset = axis === "x" ? x : Math.min(0, y);
    const size = axis === "x" ? el.offsetWidth : el.offsetHeight;
    el.style.translate = axis === "x" ? `${offset}px 0` : `0 ${offset}px`;
    el.style.opacity = String(Math.max(0.2, 1 - Math.abs(offset) / (size || 1)));
  };
  const end = (event) => {
    if (!press || event.pointerId !== press.id) return;
    const dragged = axis;
    const speed = Math.abs(offset) / Math.max(1, event.timeStamp - press.at);
    press = undefined;
    if (!dragged) return;
    // The click a drag ends in is not a tap on a button inside.
    swallow = true;
    const size = dragged === "x" ? el.offsetWidth : el.offsetHeight;
    const gone = event.type === "pointerup" &&
      (Math.abs(offset) > size * FAR || (speed > FLICK && Math.abs(offset) > SLOP * 3));
    el.classList.remove("swiping");
    if (!gone) {
      reset();
      return;
    }
    const away = Math.sign(offset) * (size + 48);
    el.style.translate = dragged === "x" ? `${away}px 0` : `0 ${away}px`;
    el.style.opacity = "0";
    setTimeout(dismiss, 160);
  };
  const click = (event) => {
    if (!swallow) return;
    swallow = false;
    event.preventDefault();
    event.stopPropagation();
  };
  el.addEventListener("pointerdown", down);
  el.addEventListener("pointermove", move);
  el.addEventListener("pointerup", end);
  el.addEventListener("pointercancel", end);
  el.addEventListener("click", click, true);
  return () => {
    el.removeEventListener("pointerdown", down);
    el.removeEventListener("pointermove", move);
    el.removeEventListener("pointerup", end);
    el.removeEventListener("pointercancel", end);
    el.removeEventListener("click", click, true);
    reset();
  };
}

// The ticket page's panes (T-701): a sideways drag past the slop follows the
// finger, and past FAR of the width, or a flick, `step` is told which way;
// an upright drag is the pane's own scroll. The track is `el`'s first
// child, placed by `--pane` and nudged by `--drag` while the finger is down.
// A mouse never swipes: its drag marks the pane's words to copy (T-2009),
// and a computer steps the panes by the tabs and the bar.
export function swipePanes(el, step, { canPrev = true, canNext = true, host = el, exclude } = {}) {
  let press, axis, offset;
  const track = () => el.firstElementChild;
  const settle = () => {
    track()?.style.removeProperty("--drag");
    el.classList.remove("swiping");
  };
  const down = (event) => {
    if (!event.isPrimary || event.button > 0 || event.pointerType === "mouse") return;
    if (exclude && event.target?.closest?.(exclude)) return;
    press = { x: event.clientX, y: event.clientY, at: event.timeStamp, id: event.pointerId };
    axis = undefined;
    offset = 0;
  };
  const move = (event) => {
    if (!press || event.pointerId !== press.id) return;
    if (host.closest?.("#shell")?.dataset.slide === "drag") {
      press = undefined;
      settle();
      return;
    }
    const x = event.clientX - press.x;
    const y = event.clientY - press.y;
    if (!axis) {
      if (Math.hypot(x, y) < SLOP) return;
      if (Math.abs(x) >= Math.abs(y) * 1.5 && !((x > 0 && !canPrev) || (x < 0 && !canNext))) axis = "x";
      else {
        press = undefined;
        return;
      }
      try { host.setPointerCapture?.(event.pointerId); } catch {}
      el.classList.add("swiping");
    }
    offset = x;
    track()?.style.setProperty("--drag", `${offset}px`);
  };
  const end = (event) => {
    if (!press || event.pointerId !== press.id) return;
    const dragged = axis;
    const speed = Math.abs(offset) / Math.max(1, event.timeStamp - press.at);
    press = undefined;
    settle();
    if (!dragged) return;
    const size = el.offsetWidth || host.offsetWidth || 1;
    const gone = event.type === "pointerup" &&
      (Math.abs(offset) > size * FAR || (speed > FLICK && Math.abs(offset) > SLOP * 3));
    if (gone) step(offset < 0 ? 1 : -1);
  };
  host.addEventListener("pointerdown", down);
  host.addEventListener("pointermove", move);
  host.addEventListener("pointerup", end);
  host.addEventListener("pointercancel", end);
  return () => {
    host.removeEventListener("pointerdown", down);
    host.removeEventListener("pointermove", move);
    host.removeEventListener("pointerup", end);
    host.removeEventListener("pointercancel", end);
    settle();
  };
}

// Dragging an open phone ticket away from the left side (T-2132, Slice 8):
// leaves the outermost 16 px bezel to the phone's own system back gesture,
// locks only on a clear rightward drag (dx >= 1.5 * |dy|), yields to text
// fields, open dialogs, note panes (at > 0) and horizontally scrolled boxes,
// and resets cleanly if the OS claims or cancels the touch.
export const BACK_BEZEL = 16;
export const BACK_ZONE = 144;
export const BACK_ZONE_FRAC = 0.38;
const BACK_SLOP = 12;
const BACK_RATIO = 1.5;
const BACK_FAR = 0.32;
const BACK_FLICK = 0.45;

function scrolledHorizontally(target, boundary) {
  for (let el = target?.nodeType === 1 ? target : target?.parentElement; el && el !== boundary; el = el.parentElement) {
    if (el.scrollLeft > 0 && el.scrollWidth > el.clientWidth + 1) {
      const ox = el.ownerDocument?.defaultView?.getComputedStyle?.(el)?.overflowX;
      if (ox === "auto" || ox === "scroll") return true;
    }
  }
  return false;
}

export function swipeBack(shell, detail, { isOpen, canStart, onDragStart, onCommit, onSnap, onCancel, onBack }) {
  const doc = shell.ownerDocument;
  const win = doc?.defaultView || globalThis;
  const phone = () => !!win.matchMedia?.("(max-width: 700px)").matches;
  const reduced = () => !!win.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
  let press, swallow = false, swallowTimer = 0;

  const disarmSwallow = () => {
    swallow = false;
    if (swallowTimer) {
      win.clearTimeout?.(swallowTimer);
      swallowTimer = 0;
    }
  };

  const armSwallow = () => {
    disarmSwallow();
    swallow = true;
    swallowTimer = win.setTimeout?.(() => {
      swallow = false;
      swallowTimer = 0;
    }, 50) || 0;
  };

  const clearVars = () => {
    shell.style?.removeProperty?.("--detail-drag");
    shell.style?.removeProperty?.("--detail-open");
  };

  const abort = () => {
    if (!press) return;
    const wasDragging = press.axis === "x" && !press.reduced;
    if (press.captured) {
      try { detail.releasePointerCapture?.(press.id); } catch {}
    }
    press = undefined;
    clearVars();
    if (wasDragging) onCancel?.();
  };

  const down = (event) => {
    disarmSwallow();
    if (!event.isPrimary) {
      abort();
      return;
    }
    if (event.button > 0 || event.pointerType === "mouse" || !phone() || !isOpen()) return;
    if (doc?.querySelector?.("dialog[open]")) return;
    if (canStart && !canStart(event)) return;
    if (event.target?.closest?.('input, textarea, select, [contenteditable="true"]')) return;
    if (scrolledHorizontally(event.target, detail)) return;
    const rect = shell.getBoundingClientRect?.() || { left: 0, width: detail.offsetWidth || 0 };
    const width = rect.width || detail.offsetWidth || 0;
    const localX = event.clientX - (rect.left || 0);
    if (width <= 0 || localX < BACK_BEZEL || localX > Math.min(BACK_ZONE, width * BACK_ZONE_FRAC)) return;
    const t = Number.isFinite(event.timeStamp) ? event.timeStamp : 0;
    press = {
      x: event.clientX,
      y: event.clientY,
      at: t,
      id: event.pointerId,
      width,
      offset: 0,
      axis: undefined,
      captured: false,
      reduced: reduced(),
      samples: [[t, 0]],
    };
  };

  const move = (event) => {
    if (!press || event.pointerId !== press.id) return;
    const dx = event.clientX - press.x;
    const dy = event.clientY - press.y;
    if (!press.axis) {
      if (Math.hypot(dx, dy) < BACK_SLOP) return;
      if (dx <= 0 || dx < Math.abs(dy) * BACK_RATIO) {
        press = undefined;
        return;
      }
      press.axis = "x";
      try {
        detail.setPointerCapture?.(event.pointerId);
        press.captured = true;
      } catch {}
      if (!press.reduced) onDragStart?.();
    }
    const offset = Math.max(0, Math.min(press.width, dx));
    press.offset = offset;
    const now = Number.isFinite(event.timeStamp) ? event.timeStamp : press.at;
    press.samples.push([now, offset]);
    while (press.samples.length > 2 && now - press.samples[0][0] > 90) press.samples.shift();
    if (!press.reduced) {
      shell.style?.setProperty?.("--detail-drag", `${offset}px`);
      shell.style?.setProperty?.("--detail-open", (1 - offset / press.width).toFixed(4));
    }
  };

  const up = (event) => {
    if (!press || event.pointerId !== press.id) return;
    if (event.type !== "pointerup") {
      abort();
      return;
    }
    const cur = press;
    press = undefined;
    if (!cur.axis) return;
    armSwallow();
    const now = Number.isFinite(event.timeStamp) ? event.timeStamp : cur.at;
    cur.samples.push([now, cur.offset]);
    while (cur.samples.length > 2 && now - cur.samples[0][0] > 90) cur.samples.shift();
    const [t0, x0] = cur.samples[0];
    const dt = now - t0;
    const vx = dt >= 12 ? (cur.offset - x0) / dt : 0;
    const dismiss = vx >= -0.25 && (cur.offset >= cur.width * BACK_FAR || (vx >= BACK_FLICK && cur.offset >= BACK_SLOP * 3));
    clearVars();
    if (cur.reduced) {
      if (dismiss) onBack?.();
      return;
    }
    if (dismiss) {
      onCommit?.(cur.offset >= cur.width - 2);
      onBack?.();
    } else {
      onSnap?.(cur.offset <= 1);
    }
  };

  const touchStart = (event) => {
    if (event.touches?.length > 1) abort();
  };

  const click = (event) => {
    if (!swallow || event.detail === 0) return;
    disarmSwallow();
    event.preventDefault();
    event.stopPropagation();
  };

  const onVis = () => {
    if (doc?.hidden) abort();
  };

  detail.addEventListener("pointerdown", down);
  detail.addEventListener("pointermove", move);
  detail.addEventListener("pointerup", up);
  detail.addEventListener("pointercancel", abort);
  detail.addEventListener("touchstart", touchStart, { passive: true });
  detail.addEventListener("touchcancel", abort);
  detail.addEventListener("click", click, true);
  win.addEventListener?.("blur", abort);
  doc?.addEventListener?.("visibilitychange", onVis);
  return () => {
    detail.removeEventListener("pointerdown", down);
    detail.removeEventListener("pointermove", move);
    detail.removeEventListener("pointerup", up);
    detail.removeEventListener("pointercancel", abort);
    detail.removeEventListener("touchstart", touchStart);
    detail.removeEventListener("touchcancel", abort);
    detail.removeEventListener("click", click, true);
    win.removeEventListener?.("blur", abort);
    doc?.removeEventListener?.("visibilitychange", onVis);
    disarmSwallow();
    abort();
  };
}

// Finger-following horizontal track and sliding tab marker (T-2139, Slice 9):
// moves a phone's Board columns or Ticket tabs 1:1 with a touch/pen drag,
// interpolates the active highlight pill across adjacent tab boxes, clamps at
// the first and last stops, yields to vertical scroll, mouse selection, open
// dialogs, text fields, horizontally scrollable boxes, and `#shell[data-slide]`.
export const TRACK_SLOP = 10;
export const TRACK_RATIO = 1.5;
export const TRACK_FAR = 56;
export const TRACK_FLICK = 0.42;
const TOUCH_SNAP_SWIPE = TRACK_FAR;

export function mixTrackMark(rects, p) {
  if (!rects?.length) return null;
  const clamped = Math.max(0, Math.min(rects.length - 1, p));
  if (rects.length === 1) {
    const only = rects[0];
    return { x: only.x, y: only.y || 0, w: only.w, h: only.h || 44, lit: 0, p: 0 };
  }
  const i = Math.min(rects.length - 2, Math.floor(clamped));
  const f = clamped - i;
  const a = rects[i], b = rects[i + 1];
  return {
    x: a.x * (1 - f) + b.x * f,
    y: (a.y || 0) * (1 - f) + (b.y || 0) * f,
    w: a.w * (1 - f) + b.w * f,
    h: (a.h || 44) * (1 - f) + (b.h || 44) * f,
    lit: Math.round(clamped),
    p: clamped,
  };
}

function canScrollHorizontally(target, boundary, dx) {
  for (let el = target?.nodeType === 1 ? target : target?.parentElement; el && el !== boundary; el = el.parentElement) {
    if (el.scrollWidth > el.clientWidth + 1) {
      const ox = el.ownerDocument?.defaultView?.getComputedStyle?.(el)?.overflowX;
      if (ox === "auto" || ox === "scroll") {
        if (dx < 0 && el.scrollLeft + el.clientWidth < el.scrollWidth - 1) return true;
        if (dx > 0 && el.scrollLeft > 0) return true;
      }
    }
  }
  return false;
}

export function swipeTrack(
  host,
  { getIndex, getCount, canStart, allowDir, exclude, onDragStart, onDrag, onCommit, onSnap, onCancel, onStep },
) {
  const doc = host.ownerDocument;
  const win = doc?.defaultView || globalThis;
  const phone = () => !!win.matchMedia?.("(max-width: 700px)").matches;
  const reduced = () => !!win.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
  let press, swallow = false, swallowTimer = 0;

  const disarmSwallow = () => {
    swallow = false;
    if (swallowTimer) {
      win.clearTimeout?.(swallowTimer);
      swallowTimer = 0;
    }
  };

  const armSwallow = () => {
    disarmSwallow();
    swallow = true;
    swallowTimer = win.setTimeout?.(() => {
      swallow = false;
      swallowTimer = 0;
    }, 50) || 0;
  };

  const shellDragging = () => host.closest?.("#shell")?.dataset.slide === "drag";

  const abort = () => {
    if (!press) return;
    const wasDragging = press.axis === "x" && !press.reduced;
    if (press.captured) {
      try { host.releasePointerCapture?.(press.id); } catch {}
    }
    press = undefined;
    if (wasDragging) onCancel?.();
  };

  const begin = (via, id, x, y, timeStamp, target, event) => {
    if (!phone() || shellDragging()) return;
    if (doc?.querySelector?.("dialog[open]")) return;
    const count = getCount();
    if (count <= 1) return;
    if (canStart && !canStart(event)) return;
    if (target?.closest?.('input, textarea, select, [contenteditable="true"]')) return;
    if (exclude && target?.closest?.(exclude)) return;
    const rect = host.getBoundingClientRect?.() || { width: host.offsetWidth || 0 };
    const width = rect.width || host.offsetWidth || 0;
    if (width <= 0) return;
    const t = Number.isFinite(timeStamp) ? timeStamp : 0;
    const index = Math.max(0, Math.min(count - 1, getIndex()));
    press = {
      via,
      id,
      x,
      y,
      at: t,
      width,
      index,
      count,
      offset: 0,
      axis: undefined,
      captured: false,
      reduced: reduced(),
      target,
      samples: [[t, 0]],
    };
  };

  const advance = (via, id, clientX, clientY, timeStamp) => {
    if (!press || press.via !== via || press.id !== id) return;
    if (shellDragging() || doc?.querySelector?.("dialog[open]")) {
      abort();
      return;
    }
    const dx = clientX - press.x;
    const dy = clientY - press.y;
    if (!press.axis) {
      if (Math.hypot(dx, dy) < TRACK_SLOP) return;
      if (Math.abs(dx) < Math.abs(dy) * TRACK_RATIO) {
        press = undefined;
        return;
      }
      if (allowDir && !allowDir(dx)) {
        press = undefined;
        return;
      }
      if (canScrollHorizontally(press.target, host, dx)) {
        press = undefined;
        return;
      }
      press.axis = "x";
      if (via === "pointer") {
        try {
          host.setPointerCapture?.(id);
          press.captured = true;
        } catch {}
      }
      if (!press.reduced) onDragStart?.(press.index);
    }
    const count = getCount();
    if (count <= 1) {
      abort();
      return;
    }
    press.count = count;
    press.index = Math.max(0, Math.min(count - 1, getIndex()));
    const minOffset = press.index < count - 1 ? -press.width : 0;
    const maxOffset = press.index > 0 ? press.width : 0;
    const offset = Math.max(minOffset, Math.min(maxOffset, dx));
    press.offset = offset;
    const now = Number.isFinite(timeStamp) ? timeStamp : press.at;
    press.samples.push([now, offset]);
    while (press.samples.length > 2 && now - press.samples[0][0] > 90) press.samples.shift();
    if (!press.reduced) {
      const p = Math.max(0, Math.min(count - 1, press.index - offset / press.width));
      onDrag?.({ offset, width: press.width, index: press.index, p });
    }
  };

  const finish = (via, id, clientX, clientY, timeStamp, cancelled) => {
    if (!press || press.via !== via || press.id !== id) return;
    if (cancelled || shellDragging()) {
      abort();
      return;
    }
    const count = getCount();
    if (count <= 1) {
      abort();
      return;
    }
    const cur = press;
    press = undefined;
    const curIdx = Math.max(0, Math.min(count - 1, getIndex()));
    if (!cur.axis) {
      if (via === "touch") {
        const dx = clientX - cur.x;
        const dy = clientY - cur.y;
        if (
          Math.abs(dx) >= TOUCH_SNAP_SWIPE &&
          Math.abs(dx) > 2 * Math.abs(dy) &&
          (!allowDir || allowDir(dx)) &&
          !canScrollHorizontally(cur.target, host, dx)
        ) {
          const step = dx < 0 ? 1 : -1;
          const next = curIdx + step;
          if (next >= 0 && next < count) onStep?.(step, next, 0);
        }
      }
      return;
    }
    armSwallow();
    const now = Number.isFinite(timeStamp) ? timeStamp : cur.at;
    cur.samples.push([now, cur.offset]);
    while (cur.samples.length > 2 && now - cur.samples[0][0] > 90) cur.samples.shift();
    const [t0, x0] = cur.samples[0];
    const dt = now - t0;
    const vx = dt >= 12 ? (cur.offset - x0) / dt : 0;
    const dir = cur.offset < 0 ? 1 : cur.offset > 0 ? -1 : 0;
    const pulledBack = (dir > 0 && vx > 0.2) || (dir < 0 && vx < -0.2);
    const next = curIdx + dir;
    const commit =
      dir !== 0 &&
      !pulledBack &&
      next >= 0 &&
      next < count &&
      (Math.abs(cur.offset) >= TRACK_FAR || (Math.abs(vx) >= TRACK_FLICK && Math.abs(cur.offset) >= TRACK_SLOP * 3));
    if (cur.reduced) {
      if (commit) onStep?.(dir, next, 0);
      return;
    }
    if (commit) {
      onCommit?.({ step: dir, from: curIdx, to: next, offset: cur.offset, width: cur.width });
      onStep?.(dir, next, cur.offset);
    } else {
      onSnap?.(Math.abs(cur.offset) <= 1, { index: curIdx, offset: cur.offset, width: cur.width });
    }
  };

  const down = (event) => {
    disarmSwallow();
    if (!event.isPrimary) {
      abort();
      return;
    }
    if (event.button > 0 || event.pointerType === "mouse") return;
    begin("pointer", event.pointerId, event.clientX, event.clientY, event.timeStamp, event.target, event);
  };

  const move = (event) => {
    advance("pointer", event.pointerId, event.clientX, event.clientY, event.timeStamp);
  };

  const up = (event) => {
    finish("pointer", event.pointerId, event.clientX, event.clientY, event.timeStamp, event.type !== "pointerup");
  };

  const touchStart = (event) => {
    if (event.touches?.length > 1) {
      abort();
      return;
    }
    if (press) return;
    const t = event.touches?.[0];
    if (!t) return;
    disarmSwallow();
    begin("touch", t.identifier ?? 0, t.clientX, t.clientY, event.timeStamp, t.target || event.target, event);
  };

  const touchMove = (event) => {
    if (!press || press.via !== "touch") return;
    if (event.touches?.length > 1) {
      abort();
      return;
    }
    const t = [...(event.touches || [])].find((item) => (item.identifier ?? 0) === press.id) || event.touches?.[0];
    if (t) advance("touch", press.id, t.clientX, t.clientY, event.timeStamp);
  };

  const touchEnd = (event) => {
    if (!press || press.via !== "touch") return;
    if (event.touches?.length) {
      abort();
      return;
    }
    const t = [...(event.changedTouches || [])].find((item) => (item.identifier ?? 0) === press.id) || event.changedTouches?.[0];
    if (!t) {
      abort();
      return;
    }
    finish("touch", press.id, t.clientX, t.clientY, event.timeStamp, false);
  };

  const click = (event) => {
    if (!swallow || event.detail === 0) return;
    disarmSwallow();
    event.preventDefault();
    event.stopPropagation();
  };

  const onVis = () => {
    if (doc?.hidden) abort();
  };

  host.addEventListener("pointerdown", down);
  host.addEventListener("pointermove", move);
  host.addEventListener("pointerup", up);
  host.addEventListener("pointercancel", abort);
  host.addEventListener("touchstart", touchStart, { passive: true });
  host.addEventListener("touchmove", touchMove, { passive: true });
  host.addEventListener("touchend", touchEnd);
  host.addEventListener("touchcancel", abort);
  host.addEventListener("click", click, true);
  win.addEventListener?.("blur", abort);
  doc?.addEventListener?.("visibilitychange", onVis);
  return () => {
    host.removeEventListener("pointerdown", down);
    host.removeEventListener("pointermove", move);
    host.removeEventListener("pointerup", up);
    host.removeEventListener("pointercancel", abort);
    host.removeEventListener("touchstart", touchStart);
    host.removeEventListener("touchmove", touchMove);
    host.removeEventListener("touchend", touchEnd);
    host.removeEventListener("touchcancel", abort);
    host.removeEventListener("click", click, true);
    win.removeEventListener?.("blur", abort);
    doc?.removeEventListener?.("visibilitychange", onVis);
    disarmSwallow();
    abort();
  };
}
