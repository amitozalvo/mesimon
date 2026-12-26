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
  if (filter.onlyNeeds && meta.completed) return false;
  if (filter.onlyCompleted && !meta.completed) return false;
  if (filter.session) {
    if (meta.session) return meta.session === filter.session;
    return !!filter.primary && !meta.helper;
  }
  if (filter.primary === true) return !meta.helper;
  if (filter.primary === false) return !!meta.helper;
  return true;
}
export function clearAlerts(filter = undefined) {
  for (const [tag, entry] of [...nativeNotices]) {
    if (!matchesFilter(entry, filter)) continue;
    nativeNotices.delete(tag);
    entry.notice?.close?.();
  }
}
export function pruneAlerts(tickets = []) {
  const byId = new Map((tickets || []).map((t) => [t.id, t]));
  for (const [tag, entry] of [...nativeNotices]) {
    const card = byId.get(entry.ticket);
    const missingHelper =
      card && entry.helper && entry.session && !(card.helpers || []).some((h) => h?.session === entry.session);
    if (!card || missingHelper) {
      nativeNotices.delete(tag);
      entry.notice?.close?.();
    }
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
export function showAlert(reply, visibleTicket, navigate, visibleSession = null, viewingHelper = false, hideDetails = false) {
  if (!shouldAlert(reply, visibleTicket, visibleSession, viewingHelper)) return;
  const session = linkSession(reply) || undefined;
  const tag = alertTag(reply, session);
  const completed = reply.awareness.phase === "completed";
  const title = hideDetails ? "Mesimon" : alertTitle(reply.awareness.phase);
  const body = hideDetails ? (completed ? "A turn finished" : "Your board needs you") : alertBody(reply);
  notify(
    title,
    { body, tag },
    { ticket: reply.ticket, session, helper: !!reply.helper, completed },
    () => navigate(reply.ticket, session),
  );
}

// A hand on another ticket opens its page. A hand from another session on
// the current ticket switches to that session when known, else brings this window forward.
export function showHandAlert({ ticket, session, hand, words, sibling, helper = false, hideDetails = false }, navigate) {
  const tag = session ? `hand:${ticket}:${session}` : hand ? `hand:${ticket}:${hand}` : `hand:${ticket}`;
  const open = sibling && !session ? undefined : () => navigate(ticket, session);
  const title = hideDetails ? "Mesimon" : "Hand raised";
  const body = hideDetails ? "Your board needs you" : words;
  notify(title, { body, tag }, { ticket, session, hand, helper: !!helper, completed: false }, open);
}
