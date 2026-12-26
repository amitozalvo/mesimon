// Fields with a byte limit the daemon enforces (T-1887): the person sees
// the count as the words near it and how far over they are, the field says
// it is invalid, and the words stay theirs until they fit.
import { html, useLayoutEffect, useRef } from "./html.js";

// Read the feature on the computer that owns this hand, including on reconnect.
export const noteLimit = conn => conn?.features?.includes("answer_notes_2048") ? 2048 : 512;
// A written answer or a question back (answers.rs `ANSWER_MAX`).
export const ANSWER_MAX_BYTES = 8192;

const encoder = new TextEncoder();
export const byteCount = (text) => encoder.encode(text || "").length;
export const overBytes = (text, max) => byteCount(text) > max;
// A note goes out as one line: every break and tab in the person's draft is
// a space in what is sent, never rewritten in the field itself. The daemon
// refuses a note with either (decisions.rs `note_refusal`).
export const oneLine = (text) => (text || "").replace(/\r\n|[\r\n\t\u2028\u2029]/g, " ");

// Keep written answers multiline. A tab separates words and CRLF is one break.
export const answerLines = text => text.replace(/\r\n?/g, "\n").replace(/\t/g, " ");

// The count follows the words that would be sent (`text`), the draft kept
// as written. It shows from four fifths of the limit on. Only crossing a
// threshold changes the live region. The figures describe the field.
export function ByteCount({ text, max, id }) {
  const n = byteCount(text);
  const level = n > max ? "over" : n >= max * 0.8 ? "near" : "";
  const shown = (v) => v.toLocaleString("en-US");
  const said = { over: `Over the ${shown(max)}-byte limit.`, near: `Near the ${shown(max)}-byte limit.` }[level] || "";
  return html`<span class="sr-only" role="status">${said}</span>${level && html`<span id=${id} class="field-bytes"
    data-over=${String(level === "over")}>${shown(n)} of ${shown(max)} bytes${level === "over" ? ` · ${shown(n - max)} over` : ""}</span>`}`;
}

// A note's field: it wraps and grows as it is written, up to what
// `room(el)` leaves it (at most half the screen), then scrolls, so the count
// and the action under it stay in view, the keyboard up included. Its words
// are the browser's own edit, never rewritten while the person types (IME,
// paste, undo and redo stay the browser's): a break pasted or dictated shows
// here and goes out as a space (`oneLine`, above). Enter is inert, as
// on main. `field-sizing: content` grows it; an engine without it is
// measured by hand, as the ask field is. Once its words wrap it is
// `data-wrapped` until emptied, so a layout may give it the whole width
// without flipping back and forth. `invalid` is the caller's: whether the
// words that would be sent are over.
export function LineField({ value, onInput, invalid = false, room, ...rest }) {
  const ref = useRef();
  const fit = () => {
    const el = ref.current;
    if (!el?.isConnected) return;
    const screen = window.visualViewport?.height || innerHeight;
    const left = room?.(el);
    const cap = Math.floor(Math.min(screen / 2, left ?? Infinity));
    el.style.maxHeight = `${Math.max(cap, 44)}px`;
    if (!CSS.supports("field-sizing", "content")) {
      el.style.height = "";
      el.style.height = `${el.scrollHeight + el.offsetHeight - el.clientHeight}px`;
    }
  };
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    fit();
    const style = getComputedStyle(el);
    const line = parseFloat(style.lineHeight) || 24;
    const words = el.scrollHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
    if (!value) delete el.dataset.wrapped;
    else if (words > line * 1.5) el.dataset.wrapped = "true";
    // The room settles with the layout around it: once more after it.
    const again = requestAnimationFrame(fit);
    return () => cancelAnimationFrame(again);
  });
  // Chromium can leave the bottom of the last line clipped after the count
  // appears. Follow an edit at the end only, leaving scroll and selection alone.
  useLayoutEffect(() => {
    const el = ref.current;
    if (el === document.activeElement && el.selectionStart === el.value.length)
      el.scrollTop = el.scrollHeight;
  }, [value]);
  useLayoutEffect(() => {
    const view = window.visualViewport;
    view?.addEventListener("resize", fit);
    addEventListener("resize", fit);
    return () => {
      view?.removeEventListener("resize", fit);
      removeEventListener("resize", fit);
    };
  }, []);
  return html`<textarea ref=${ref} rows="1" dir="auto" autocomplete="off" enterkeyhint="done" class="line-field"
    ...${rest} value=${value} aria-invalid=${String(!!invalid)}
    onKeyDown=${(e) => { if (e.key === "Enter" && !e.isComposing) e.preventDefault(); }}
    onInput=${(e) => onInput(e.currentTarget.value)}></textarea>`;
}

// A code from a link is bounded to the characters a pairing code uses.
export const linkCode = (text) => (text || "").trim().slice(0, 80).replace(/[^0-9A-Za-z -]/g, "");
