// A control acts only on a press that began on it (T-1900). When the page
// moves between a finger or a button going down and coming up, the
// browser's click lands on whatever is under the pointer at the end: a
// hand's Send a note grew under, Jump to latest where a withdrawn hand's
// editor was. One rule for the whole page, wired once on the window
// (`app.js`), so no control carries its own guard.
//
// A pointer press records the controls under it: the one at its point and,
// for a touch, any within the contact's own size, because a browser may
// give a tap near a button to that button (Chromium's and WebKit's touch
// adjustment). A pointer's click on a control that is not among them is
// dropped before any handler hears it, and its default action (a link, a
// radio, a label's forward) with it.
//
// Not covered, on purpose: a click with no pointer press before it (the
// keyboard's Enter and Space, a screen reader's activate, a script's
// `click()`), which the browser aims at the control itself; a press that
// began on the control and is released on it after it moved; anything that
// acts on other events than click (the hand chip's touch release, swipes,
// drags, keys); and what is not a control here, such as a text field taking
// the focus.

// What can be activated: buttons, links, toggles and what stands in for
// them. A label acts for its control (`controlOf`).
const CONTROLS = [
  "button", "a[href]", "summary", "select",
  "input:is([type=button], [type=submit], [type=reset], [type=checkbox], [type=radio], [type=image])",
  ":is([role=button], [role=link], [role=tab], [role=radio], [role=checkbox], [role=switch], [role=option], [role=menuitem])",
].join(", ");

export function controlOf(el) {
  if (!el?.closest) return null;
  const own = el.closest(CONTROLS);
  if (own) return own;
  const target = el.closest("label")?.control;
  return target?.matches(CONTROLS) ? target : null;
}

// What a press covers: the point, and for a touch its contact's corners and
// edges (half its width and height, as the event reports them).
function pressedAt(doc, event) {
  const found = new Set();
  const rx = event.pointerType === "touch" ? Math.max(0, (event.width || 0) / 2) : 0;
  const ry = event.pointerType === "touch" ? Math.max(0, (event.height || 0) / 2) : 0;
  const points = [[0, 0]];
  if (rx || ry) for (const dx of [-rx, 0, rx]) for (const dy of [-ry, 0, ry]) if (dx || dy) points.push([dx, dy]);
  for (const [dx, dy] of points) {
    const c = controlOf(doc.elementFromPoint(event.clientX + dx, event.clientY + dy));
    if (c) found.add(c);
  }
  const own = controlOf(event.target);
  if (own) found.add(own);
  return found;
}

export function guardPresses(win) {
  const doc = win.document;
  // The press in progress: the controls it began on. Cleared by the click it
  // makes, or by a cancelled touch or a drag, which make none (on WebKit a
  // card's drag left standing refused the next click, opening a ticket).
  let press = null;
  win.addEventListener("pointerdown", (event) => {
    if (!event.isPrimary) return;
    press = pressedAt(doc, event);
  }, true);
  win.addEventListener("pointercancel", (event) => {
    if (event.isPrimary) press = null;
  }, true);
  win.addEventListener("dragstart", () => { press = null; }, true);
  // A click follows its release at once; a press with none (a release off
  // the page, a gesture the engine kept) is forgotten soon after.
  win.addEventListener("pointerup", (event) => {
    if (!event.isPrimary) return;
    const was = press;
    win.setTimeout(() => { if (press === was) press = null; }, 1000);
  }, true);
  win.addEventListener("click", (event) => {
    const began = press;
    press = null;
    // `detail` counts the pointer's clicks; a keyboard's or a script's click
    // has none.
    if (!began || !event.detail) return;
    const control = controlOf(event.target);
    if (!control || began.has(control)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);
}
