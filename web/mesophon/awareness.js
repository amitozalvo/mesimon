// Receives only authenticated, decrypted daemon projections.
function linkSession(reply) {
  if (typeof reply?.session === "string" && reply.session) return reply.session;
  const link = reply?.awareness?.deepLink;
  if (typeof link !== "string" || !link.includes("session=")) return null;
  return new URLSearchParams(link.replace(/^#/, "")).get("session");
}
export function shouldAlert(reply, visibleTicket, visibleSession = null, viewingHelper = false) {
  if (
    reply?.result !== "awareness" ||
    reply.alert !== true ||
    !["waiting_for_approval", "waiting_for_input", "completed", "failed"].includes(reply.awareness?.phase)
  ) {
    return false;
  }
  if (!visibleTicket || reply.ticket !== visibleTicket) return true;
  const session = linkSession(reply);
  if (session && visibleSession) return session !== visibleSession;
  if (session) return !!reply.helper !== !!viewingHelper;
  return !!viewingHelper;
}
function alertTitle(phase) {
  return { waiting_for_approval: "Approval needed", waiting_for_input: "Your input is needed",
    completed: "Turn completed", failed: "Agent failed" }[phase] || "Agent update";
}
function alertBody(reply) {
  const headline = reply?.awareness?.headline || "";
  const helper = typeof reply?.helper === "string" ? reply.helper.trim() : "";
  if (!helper || headline.includes(helper)) return headline;
  return headline ? `${helper} · ${headline}` : helper;
}
function alertTag(reply, session) {
  const base = reply?.awareness?.deepLink || `ticket:${reply?.ticket || ""}`;
  if (session && !base.includes("session=")) return `${base}&session=${session}`;
  return base;
}
const nativeNotices = new Map();
function matchesFilter(meta, filter) {
  if (!filter) return true;
  if (filter.ticket && meta.ticket !== filter.ticket) return false;
  if (filter.session) {
    if (meta.session) return meta.session === filter.session;
    return !!filter.primary;
  }
  return meta.session ? false : filter.primary !== false;
}
export function clearAlerts(filter = undefined) {
  for (const [tag, entry] of [...nativeNotices]) {
    if (!matchesFilter(entry, filter)) continue;
    nativeNotices.delete(tag);
    entry.notice?.close?.();
  }
}
function notify(title, options, meta, open) {
  if (typeof Notification === "undefined" || Notification.permission !== "granted") return;
  const tag = options?.tag || `notice:${meta?.ticket || ""}:${meta?.session || ""}`;
  if (nativeNotices.has(tag)) {
    const prev = nativeNotices.get(tag);
    nativeNotices.delete(tag);
    prev.notice?.close?.();
  }
  try {
    const notice = new Notification(title, { ...options, tag });
    nativeNotices.set(tag, { notice, ...meta });
    notice.onclick = () => {
      window.focus();
      open?.();
      if (nativeNotices.get(tag)?.notice === notice) nativeNotices.delete(tag);
      notice.close();
    };
  } catch { /* This browser does not support notifications from an open page. */ }
}
export function showAlert(reply, visibleTicket, navigate, visibleSession = null, viewingHelper = false) {
  if (!shouldAlert(reply, visibleTicket, visibleSession, viewingHelper)) return;
  const session = linkSession(reply) || undefined;
  const tag = alertTag(reply, session);
  notify(
    alertTitle(reply.awareness.phase),
    { body: alertBody(reply), tag },
    { ticket: reply.ticket, session },
    () => navigate(reply.ticket, session),
  );
}

// A hand on another ticket opens its page. A hand from another session on
// the current ticket switches to that session when known, else brings this window forward.
export function showHandAlert({ ticket, session, words, sibling }, navigate) {
  const tag = session ? `hand:${ticket}:${session}` : `hand:${ticket}`;
  const open = sibling && !session ? undefined : () => navigate(ticket, session);
  notify("Hand raised", { body: words, tag }, { ticket, session }, open);
}
