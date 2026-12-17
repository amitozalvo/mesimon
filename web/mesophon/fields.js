// Fields with a byte limit the daemon enforces (T-1887): the person sees
// the count as the words near it and how far over they are, the field says
// it is invalid, and the words stay theirs until they fit.
import { html, useLayoutEffect, useRef } from "./html.js";

// A hand's or a proposal's note: one readable line (decisions.rs `note_refusal`,
// proposals.rs `note_ok`, answers.rs `valid_words(n, 512)`).
export const LINE_NOTE_MAX_BYTES = 512;
// A written answer or a question back (answers.rs `ANSWER_MAX`).
export const ANSWER_MAX_BYTES = 8192;

const encoder = new TextEncoder();
export const byteCount = (text) => encoder.encode(text || "").length;
export const overBytes = (text, max) => byteCount(text) > max;

// The count follows the words that would be sent (`text`), the draft kept
// as written. It shows from four fifths of the limit on. A screen reader
// hears only a crossing, near or over, never each keystroke; the figures
// are the field's description, read when it is reached.
export function ByteCount({ text, max, id }) {
  const n = byteCount(text);
  const level = n > max ? "over" : n >= max * 0.8 ? "near" : "";
  const shown = (v) => v.toLocaleString("en-US");
  const said = { over: `Over the ${shown(max)}-byte limit.`, near: `Near the ${shown(max)}-byte limit.` }[level] || "";
  return html`<span class="sr-only" role="status">${said}</span>${level && html`<span id=${id} class="field-bytes"
    data-over=${String(level === "over")}>${shown(n)} of ${shown(max)} bytes${level === "over" ? ` · ${shown(n - max)} over` : ""}</span>`}`;
}

// A line break, or a tab, which the daemon refuses in a note as it does any
// control character, becomes a space.
const BREAKS = /\r\n|[\r\n\u2028\u2029\t]/g;
const hasBreak = (text) => /[\r\n\u2028\u2029\t]/.test(text);

// Words go in through the browser's own edit, so the caret, the selection
// and Undo stay the browser's (T-1887 review: replacing the value mid-edit
// lost WebKit's later inserts and the undo step).
function insert(el, text) {
  if (document.execCommand?.("insertText", false, text)) return;
  el.setRangeText(text, el.selectionStart, el.selectionEnd, "end");
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

// One line that wraps and grows as it is written. A line break never goes
// in: Enter is inert, and a break typed, pasted or inserted is a space, as
// the board's own note field does with a paste. It grows by
// `field-sizing: content` (an engine without it measured by hand, as the ask
// field is) up to what `room(el)` leaves it, at most half the screen, then
// scrolls: the count and the action under it stay in view, the keyboard up
// included. Once its words wrap it is `data-wrapped` until emptied, so a
// layout may give it the whole width without flipping back and forth.
// `invalid` is the caller's: whether the words that would be sent are over.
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
    onBeforeInput=${(e) => {
      const el = e.currentTarget;
      if (e.inputType === "insertParagraph" || e.inputType === "insertLineBreak") {
        e.preventDefault();
        insert(el, " ");
      } else if (typeof e.data === "string" && hasBreak(e.data)) {
        e.preventDefault();
        insert(el, e.data.replace(BREAKS, " "));
      }
    }}
    onPaste=${(e) => {
      const text = e.clipboardData?.getData("text/plain");
      if (!text || !hasBreak(text)) return;
      e.preventDefault();
      insert(e.currentTarget, text.replace(BREAKS, " "));
    }}
    onInput=${(e) => {
      // A break that came another way (a drop): the same, character for character.
      const el = e.currentTarget;
      if (hasBreak(el.value) && !e.isComposing) {
        const [start, end] = [el.selectionStart, el.selectionEnd];
        el.value = el.value.replace(/[\r\n\u2028\u2029\t]/g, " ");
        el.setSelectionRange(start, end);
      }
      onInput(el.value);
    }}></textarea>`;
}
