// `@exact/notifications` Web ES module (`local` Beta slice, LLP 1209.003 D1/D2).
// Session-scoped local reminder scheduling via ServiceWorker / Notification API
// with validated tap-to-URL routing and deterministic `destroy()` cleanup (P12).

export const PACKAGE_ID = "@exact/notifications";
export const SLICE_NAME = "local";
const MAX_TIMER_MS = 2_147_483_647;

const originHost = (origin) => {
  try {
    return new URL(origin).host;
  } catch {
    return null;
  }
};

/**
 * The one wire shape of an `actions` stream item on every target: a JSON string with keys
 * `notificationId, actionId, foreground, navigate, data` in that order (Rust
 * `action_stream_item` produces the same bytes).
 */
export function actionStreamItem({ notificationId, actionId, foreground = true, navigate = null, data = null }) {
  return JSON.stringify({ notificationId, actionId, foreground, navigate, data });
}

function hasDotSegmentTraversal(rawPath) {
  for (const rawSeg of rawPath.split("/")) {
    if (rawSeg === "." || rawSeg === "..") return true;
    let decoded = rawSeg;
    try {
      decoded = decodeURIComponent(rawSeg);
    } catch {
      return true;
    }
    if (decoded === "." || decoded === ".." || decoded.includes("/") || decoded.includes("\\")) {
      return true;
    }
  }
  return false;
}

export function validateTapUrl(raw, { allowedSchemes = ["https", "exact-notes"], allowedOrigins = [] } = {}) {
  if (typeof raw !== "string") {
    throw new Error("invalid tapUrl: expected a URL string");
  }
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > 2048) {
    throw new Error("invalid tapUrl: URL must be 1..=2048 characters");
  }
  if (/[\x00-\x1f\x7f\\\s]/.test(trimmed)) {
    throw new Error("invalid tapUrl: URL must not contain whitespace, backslashes, or control chars");
  }
  const schemeSep = trimmed.indexOf("://");
  if (schemeSep !== -1) {
    const afterScheme = trimmed.slice(schemeSep + 3);
    const pathStart = afterScheme.search(/[/?#]/);
    if (pathStart !== -1 && afterScheme[pathStart] === "/") {
      const rawPath = afterScheme.slice(pathStart).split(/[?#]/)[0];
      if (hasDotSegmentTraversal(rawPath)) {
        throw new Error("invalid tapUrl: path traversal segments are forbidden");
      }
    }
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error("invalid tapUrl: malformed URL");
  }
  const scheme = parsed.protocol.replace(/:$/, "").toLowerCase();
  if (scheme === "javascript" || scheme === "data" || scheme === "file" || scheme === "vbscript") {
    throw new Error(`invalid tapUrl: forbidden scheme ${scheme}`);
  }
  const schemes = new Set(allowedSchemes.map((s) => s.toLowerCase()));
  if (!schemes.has(scheme)) {
    throw new Error(`invalid tapUrl: scheme ${scheme} is not in allowlist`);
  }
  if (parsed.username || parsed.password) {
    throw new Error("invalid tapUrl: embedded credentials are forbidden");
  }
  if (parsed.host === "") {
    throw new Error("invalid tapUrl: URL must include a non-empty host");
  }
  if (allowedOrigins.length > 0) {
    // http(s) URLs have a real origin; custom schemes (`exact-notes://host/...`) have the
    // opaque origin "null", so their host is matched against the allowlist entries' hosts.
    const web = scheme === "http" || scheme === "https";
    const allowed = web
      ? allowedOrigins.includes(parsed.origin)
      : allowedOrigins.some((origin) => originHost(origin) === parsed.host);
    if (!allowed) {
      throw new Error(`invalid tapUrl: ${web ? `origin ${parsed.origin}` : `host ${parsed.host}`} is outside session allowlist`);
    }
  }
  if (hasDotSegmentTraversal(parsed.pathname)) {
    throw new Error("invalid tapUrl: path traversal segments are forbidden");
  }
  return parsed.toString();
}

export function createNotificationsSession({
  sessionId,
  generation = 1,
  allowedSchemes = ["https", "exact-notes"],
  allowedOrigins = [],
  serviceWorker = null,
  notificationCtor = typeof Notification === "function" ? Notification : null,
  onTapUrl = null,
  now = () => Date.now(),
} = {}) {
  if (!Number.isInteger(sessionId) || sessionId < 0) {
    throw new Error("sessionId must be a non-negative integer");
  }
  let destroyed = false;
  let nextOp = 0;
  const timers = new Map();
  const active = new Map();
  const ops = new Map();
  const deliveredTaps = [];

  const ensureAlive = () => {
    if (destroyed) {
      throw new Error(`@exact/notifications session ${sessionId} is destroyed`);
    }
  };

  // The browser shows nothing without the permission, so a reminder it would drop is refused
  // before anything is stored or shown (`PermissionDenied`, as on Android).
  const requireGranted = () => {
    const permission =
      notificationCtor?.permission ?? (serviceWorker ? globalThis.Notification?.permission : undefined);
    if (permission !== undefined && permission !== "granted") {
      const err = new Error(
        `PermissionDenied: notifications are ${permission} for this origin; ask with Notification.requestPermission() from a user gesture`,
      );
      err.code = "PermissionDenied";
      throw err;
    }
  };
  // A reminder needs something that shows it: a service worker registration or the page's
  // Notification API. Without either it is refused, never kept as if shown.
  const canShow = () =>
    Boolean(serviceWorker && typeof serviceWorker.showNotification === "function") ||
    typeof notificationCtor === "function";
  const requireShowable = () => {
    if (canShow()) return;
    const err = new Error(
      "Unavailable: this page has neither the Notification API nor a service worker registration; pass a ServiceWorkerRegistration as serviceWorker",
    );
    err.code = "Unavailable";
    throw err;
  };
  const tagPrefix = `exact.${sessionId}.${generation}.`;
  const scopedTag = (id) => `${tagPrefix}${id}`;

  const closeServiceWorkerNotifications = async (matches) => {
    if (!serviceWorker || typeof serviceWorker.getNotifications !== "function") return;
    for (const shown of await serviceWorker.getNotifications()) {
      if (typeof shown.tag === "string" && matches(shown.tag)) shown.close();
    }
  };

  const clearTimer = (id) => {
    const timer = timers.get(id);
    if (timer === undefined) return;
    (timer.repeating ? globalThis.clearInterval : globalThis.clearTimeout)(timer.handle);
    timers.delete(id);
  };

  const isCurrentOp = (id, op) => !destroyed && ops.get(id) === op;

  const deliverNow = async (reminder, op) => {
    if (!isCurrentOp(reminder.id, op)) return;
    try {
      requireGranted();
    } catch {
      // Revoked since it was scheduled: the browser would drop it, so no record says it was
      // shown, and a repeating reminder stops rather than showing again on a later grant.
      clearTimer(reminder.id);
      active.delete(reminder.id);
      if (ops.get(reminder.id) === op) ops.delete(reminder.id);
      return;
    }
    const tag = scopedTag(reminder.id);
    const options = {
      body: reminder.body ?? "",
      tag,
      data: {
        notificationId: reminder.id,
        sessionId,
        generation,
        tapUrl: reminder.tapUrl ?? null,
        payload: reminder.data ?? null,
      },
    };
    if (serviceWorker && typeof serviceWorker.showNotification === "function") {
      await serviceWorker.showNotification(reminder.title, options);
      if (!isCurrentOp(reminder.id, op)) {
        // Close if this reminder was cancelled or the session was destroyed. If a replacement
        // reminder with the same id is active, do not close the replacement's tag unless only
        // the stale notification is present (e.g. replacement is still pending its timer).
        const current = destroyed ? undefined : active.get(reminder.id);
        if (!current || current.via === "pending-timer") {
          await closeServiceWorkerNotifications((t) => t === tag);
        }
        return;
      }
      active.set(reminder.id, { reminder, handle: null, via: "service-worker", op });
    } else if (notificationCtor) {
      const handle = new notificationCtor(reminder.title, options);
      handle.onclick = () => {
        dispatchTap(reminder.id, "default");
      };
      active.set(reminder.id, { reminder, handle, via: "notification", op });
    }
  };

  const armChunked = (reminder, op, dueAt, intervalMs) => {
    const remaining = Math.max(0, dueAt - now());
    const wait = Math.min(remaining, MAX_TIMER_MS);
    const handle = globalThis.setTimeout(() => {
      if (!isCurrentOp(reminder.id, op)) return;
      if (now() < dueAt) {
        armChunked(reminder, op, dueAt, intervalMs);
        return;
      }
      if (intervalMs !== null) {
        armChunked(reminder, op, dueAt + intervalMs, intervalMs);
      } else {
        timers.delete(reminder.id);
      }
      deliverNow(reminder, op).catch(() => {});
    }, wait);
    timers.set(reminder.id, { handle, repeating: false });
  };

  const scheduleLocal = async (reminder) => {
    ensureAlive();
    if (!reminder || typeof reminder.id !== "string" || reminder.id.length === 0 || reminder.id.length > 128) {
      throw new Error("invalid id: reminder id must be 1..=128 chars");
    }
    if (typeof reminder.title !== "string" || reminder.title.length > 512) {
      throw new Error("invalid title: title must be <= 512 chars");
    }
    if (reminder.repeats && (reminder.delayMs ?? 0) < 60_000) {
      throw new Error("invalid trigger: repeating reminder requires delayMs >= 60000");
    }
    if (reminder.delayMs != null && (!Number.isFinite(reminder.delayMs) || reminder.delayMs < 0)) {
      throw new Error("invalid trigger: delayMs must be a finite non-negative number");
    }
    const tapUrl =
      reminder.tapUrl != null
        ? validateTapUrl(reminder.tapUrl, { allowedSchemes, allowedOrigins })
        : null;
    const normalized = { ...reminder, tapUrl };
    requireShowable();
    requireGranted();
    clearTimer(reminder.id);
    const prev = active.get(reminder.id);
    if (prev?.handle && typeof prev.handle.close === "function") {
      prev.handle.close();
    }
    const op = ++nextOp;
    ops.set(reminder.id, op);
    if (reminder.delayMs && reminder.delayMs > 0) {
      if (prev?.via === "service-worker") {
        await closeServiceWorkerNotifications((t) => t === scopedTag(reminder.id));
      }
      if (!isCurrentOp(reminder.id, op)) {
        return scopedTag(reminder.id);
      }
      // A repeating reminder fires every `delayMs` until cancelled or destroyed.
      // Browser timers take signed 32-bit delays (<= 2,147,483,647 ms), so longer waits
      // sleep in bounded chunks against an absolute due time.
      const repeating = reminder.repeats === true;
      if (reminder.delayMs > MAX_TIMER_MS) {
        armChunked(normalized, op, now() + reminder.delayMs, repeating ? reminder.delayMs : null);
      } else {
        const fire = () => {
          if (!isCurrentOp(reminder.id, op)) return;
          if (!repeating) timers.delete(reminder.id);
          deliverNow(normalized, op).catch(() => {});
        };
        const handle = repeating
          ? globalThis.setInterval(fire, reminder.delayMs)
          : globalThis.setTimeout(fire, reminder.delayMs);
        timers.set(reminder.id, { handle, repeating });
      }
      active.set(reminder.id, { reminder: normalized, handle: null, via: "pending-timer", op });
    } else {
      active.set(reminder.id, { reminder: normalized, handle: null, via: "pending-delivery", op });
      try {
        await deliverNow(normalized, op);
      } catch (err) {
        if (active.get(reminder.id)?.op === op) {
          active.delete(reminder.id);
        }
        if (ops.get(reminder.id) === op) {
          ops.delete(reminder.id);
        }
        throw err;
      }
    }
    return scopedTag(reminder.id);
  };

  const cancelLocal = (id) => {
    ensureAlive();
    clearTimer(id);
    ops.delete(id);
    const entry = active.get(id);
    if (entry?.via === "service-worker") {
      void closeServiceWorkerNotifications((t) => t === scopedTag(id));
    }
    if (entry?.handle && typeof entry.handle.close === "function") {
      entry.handle.close();
    }
    return active.delete(id);
  };

  const dispatchTap = (id, actionId = "default", navigateOverride = null) => {
    ensureAlive();
    const entry = active.get(id);
    const rawUrl = navigateOverride ?? entry?.reminder?.tapUrl ?? null;
    const tapUrl =
      rawUrl != null ? validateTapUrl(rawUrl, { allowedSchemes, allowedOrigins }) : null;
    const event = {
      notificationId: id,
      actionId,
      tapUrl,
      data: entry?.reminder?.data ?? null,
    };
    deliveredTaps.push(event);
    if (typeof onTapUrl === "function") {
      onTapUrl(event);
    }
    return event;
  };

  const destroy = () => {
    destroyed = true;
    for (const id of Array.from(timers.keys())) {
      clearTimer(id);
    }
    ops.clear();
    for (const entry of active.values()) {
      if (entry.handle && typeof entry.handle.close === "function") {
        entry.handle.close();
      }
    }
    active.clear();
    deliveredTaps.length = 0;
    return closeServiceWorkerNotifications((t) => t.startsWith(tagPrefix));
  };

  return {
    packageId: PACKAGE_ID,
    sliceName: SLICE_NAME,
    sessionId,
    generation,
    scopedTag,
    scheduleLocal,
    cancelLocal,
    dispatchTap,
    scheduledIds: () => Array.from(active.keys()).sort(),
    taps: () => [...deliveredTaps],
    isDestroyed: () => destroyed,
    destroy,
  };
}

/**
 * Web host extension entry point loaded by `host/web-js/build.mjs` (`ext-<name>.js`).
 * Session-scoped with zero process-wide mutable state (P12) and zero test-only methods (P9).
 */
export function implementation(context = {}) {
  const cfg = context.config ?? {};
  const session = createNotificationsSession({
    sessionId: Number.isInteger(cfg.sessionId) ? cfg.sessionId : 0,
    generation: Number.isInteger(cfg.generation) ? cfg.generation : 1,
    allowedSchemes: Array.isArray(cfg.allowedSchemes) ? cfg.allowedSchemes : ["https", "exact-notes"],
    allowedOrigins: Array.isArray(cfg.allowedOrigins) ? cfg.allowedOrigins : [],
    serviceWorker: cfg.serviceWorker ?? null,
    onTapUrl: (event) => {
      if (typeof context.emit === "function") {
        // The host's emit takes the event's argument list; anything else raises it with none.
        context.emit("actions", [
          actionStreamItem({
            notificationId: event.notificationId,
            actionId: event.actionId,
            foreground: true,
            navigate: event.tapUrl,
            data: event.data,
          }),
        ]);
      }
    },
  });
  return {
    scheduleLocal: (args) => session.scheduleLocal(args),
    cancelLocal: ({ id } = {}) => session.cancelLocal(id),
    // Routes a tap the page's service worker forwarded from `notificationclick`.
    dispatchTap: ({ id, actionId = "default" } = {}) => session.dispatchTap(id, actionId),
    destroy: () => session.destroy(),
  };
}
