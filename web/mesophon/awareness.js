// Receives only authenticated, decrypted daemon projections.
export function shouldAlert(reply, visibleTicket) {
  return reply.result === "awareness" && reply.alert === true &&
    reply.ticket !== visibleTicket &&
    ["waiting_for_approval", "waiting_for_input", "completed", "failed"].includes(reply.awareness?.phase);
}
function alertTitle(phase) {
  return { waiting_for_approval: "Approval needed", waiting_for_input: "Your input is needed",
    completed: "Turn completed", failed: "Agent failed" }[phase] || "Agent update";
}
let nativeNotice;
export function clearAlerts() {
  nativeNotice?.close();
  nativeNotice = undefined;
}
function notify(title, options, open) {
  if (typeof Notification === "undefined" || Notification.permission !== "granted") return;
  clearAlerts();
  try {
    const notice = nativeNotice = new Notification(title, options);
    notice.onclick = () => { window.focus(); open?.(); notice.close(); };
  } catch { /* This browser does not support notifications from an open page. */ }
}
export function showAlert(reply, visibleTicket, navigate) {
  if (!shouldAlert(reply, visibleTicket)) return;
  notify(alertTitle(reply.awareness.phase), {
    body: reply.awareness.headline,
    tag: reply.awareness.deepLink,
  }, () => navigate(reply.ticket));
}

// A hand on another ticket opens its page. A hand from another session on
// the current ticket brings this window forward.
export function showHandAlert({ ticket, words, sibling }, navigate) {
  notify("Hand raised", { body: words, tag: `hand:${ticket}` }, sibling ? undefined : () => navigate(ticket));
}
