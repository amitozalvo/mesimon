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
export function swipePanes(el, step, { canPrev = true, canNext = true } = {}) {
  let press, axis, offset;
  const track = () => el.firstElementChild;
  const settle = () => {
    track()?.style.removeProperty("--drag");
    el.classList.remove("swiping");
  };
  const down = (event) => {
    if (!event.isPrimary || event.button > 0 || event.pointerType === "mouse") return;
    press = { x: event.clientX, y: event.clientY, at: event.timeStamp, id: event.pointerId };
    axis = undefined;
    offset = 0;
  };
  const move = (event) => {
    if (!press || event.pointerId !== press.id) return;
    if (el.closest?.("#shell")?.dataset.slide === "drag") {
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
      el.setPointerCapture?.(event.pointerId);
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
    const size = el.offsetWidth || 1;
    const gone = event.type === "pointerup" &&
      (Math.abs(offset) > size * FAR || (speed > FLICK && Math.abs(offset) > SLOP * 3));
    if (gone) step(offset < 0 ? 1 : -1);
  };
  el.addEventListener("pointerdown", down);
  el.addEventListener("pointermove", move);
  el.addEventListener("pointerup", end);
  el.addEventListener("pointercancel", end);
  return () => {
    el.removeEventListener("pointerdown", down);
    el.removeEventListener("pointermove", move);
    el.removeEventListener("pointerup", end);
    el.removeEventListener("pointercancel", end);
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
