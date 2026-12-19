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

// A tap follows its content through a scroll. Each rectangle names the
// scroll containers it belongs to, indexed in the snapshot's view.
export function tapPoint({ x, y }, { left, top, right, bottom }) {
  return { x: Math.max(left, Math.min(right - 0.01, x)), y: Math.max(top, Math.min(bottom - 0.01, y)) };
}

export function movedPoint(point, control, before, view) {
  let x = point.x + view.rootLeft - before.rootLeft;
  let y = point.y + view.rootTop - before.rootTop;
  for (const i of control.containers) {
    x += before.offsets[i].x - view.offsets[i].x;
    y += before.offsets[i].y - view.offsets[i].y;
  }
  return { x, y };
}

export function adjustedBox(rect, point) {
  const clamped = tapPoint(point, rect);
  return {
    left: rect.left + Math.min(0, point.x - clamped.x),
    right: rect.right + Math.max(0, point.x - clamped.x),
    top: rect.top + Math.min(0, point.y - clamped.y),
    bottom: rect.bottom + Math.max(0, point.y - clamped.y),
  };
}

const contains = ({ left, right, top, bottom }, { x, y }) => left <= x && x < right && top <= y && y < bottom;

// Decide once per candidate at pointer down. In particular the next
// control can have moved AND be close by without covering the first tap.
export function pressAllowed(candidate, point, guard, view, at) {
  if (!guard || at < guard.at || at - guard.at >= 500 || guard.view.scale !== view.scale) return true;
  // Actual typing starts a fresh submission in just that editor.
  if (guard.edited && guard.edited === candidate.submitFor) return true;
  const { first, before } = guard;
  if (candidate.key === first.key ||
      !contains(adjustedBox(candidate, point), movedPoint(guard.point, first, guard.view, view))) return true;
  const second = tapPoint(point, candidate);
  // Move the probe back to the old rectangle's coordinate system.
  return before.some(old => {
    if (old.key !== candidate.key) return false;
    const hit = movedPoint(second, old, view, guard.view);
    return contains(old, hit) && !old.covers?.some(box => contains(box, hit));
  });
}
