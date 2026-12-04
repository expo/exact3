// @exact/notifications real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses browser Notification API + ServiceWorker PushManager with zero global mutable state.

export const PACKAGE_ID = "@exact/notifications";
export const LINK_SYMBOLS = Object.freeze([
  "exact_pkg_notifications_local",
  "exact_pkg_notifications_push",
]);

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

function decodeBase64Url(input) {
  if (typeof input !== "string" || input.length < 32 || !/^[A-Za-z0-9_-]+$/.test(input)) {
    throw new ExactModuleError("InvalidVapidKey", "invalid base64url VAPID public key");
  }
  const pad = "=".repeat((4 - (input.length % 4)) % 4);
  const b64 = (input + pad).replace(/-/g, "+").replace(/_/g, "/");
  const raw = atob(b64);
  const out = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i++) {
    out[i] = raw.charCodeAt(i);
  }
  return out;
}

export function createNotificationsAdapter(options = {}) {
  const NotificationCtor =
    options.Notification ?? (typeof Notification !== "undefined" ? Notification : null);
  const hostNavigator =
    options.navigator ?? (typeof navigator !== "undefined" ? navigator : null);
  let destroyed = false;
  const activeNotifications = new Map();

  function assertLive() {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "notifications adapter has been destroyed");
    }
  }

  async function ensurePermission(signal) {
    if (!NotificationCtor) {
      throw new ExactModuleError("DeclaredRefusal", "Notification API is unavailable");
    }
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "notification permission request aborted");
    }
    if (NotificationCtor.permission === "granted") {
      return;
    }
    if (NotificationCtor.permission === "denied") {
      throw new ExactModuleError("GrantDenied", "notification permission denied");
    }
    const status = await NotificationCtor.requestPermission();
    if (signal?.aborted || destroyed) {
      throw new ExactModuleError("Cancelled", "notification permission cancelled");
    }
    if (status !== "granted") {
      throw new ExactModuleError("GrantDenied", `notification permission ${status}`);
    }
  }

  async function scheduleLocal(args = {}, callOptions = {}) {
    assertLive();
    const { id, title, body = "", data = null } = args;
    const signal = callOptions?.signal ?? args?.signal;
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "notification schedule aborted");
    }
    if (typeof id !== "string" || id.length === 0 || id.length > 128) {
      throw new ExactModuleError("InvalidTrigger", "notification id must be 1..128 bytes");
    }
    if (typeof title !== "string" || title.length === 0 || title.length > 512) {
      throw new ExactModuleError("InvalidTrigger", "notification title must be 1..512 bytes");
    }
    await ensurePermission(signal);
    const instance = new NotificationCtor(title, { tag: id, body, data });
    activeNotifications.set(id, instance);
    if (signal && typeof signal.addEventListener === "function") {
      signal.addEventListener(
        "abort",
        () => {
          instance.close?.();
          activeNotifications.delete(id);
        },
        { once: true },
      );
    }
  }

  async function subscribePush(callOptions = {}) {
    assertLive();
    const { signal, vapidPublicKey = null } = callOptions;
    await ensurePermission(signal);
    if (!hostNavigator?.serviceWorker?.ready) {
      throw new ExactModuleError(
        "DeclaredRefusal",
        "ServiceWorker PushManager is unavailable in this browser context",
      );
    }
    const registration = await hostNavigator.serviceWorker.ready;
    if (signal?.aborted || destroyed) {
      throw new ExactModuleError("Cancelled", "push subscription cancelled");
    }
    const subscribeOpts = { userVisibleOnly: true };
    if (vapidPublicKey !== null) {
      subscribeOpts.applicationServerKey = decodeBase64Url(vapidPublicKey);
    }
    const sub = await registration.pushManager.subscribe(subscribeOpts);
    return {
      token: JSON.stringify(sub.toJSON ? sub.toJSON() : { endpoint: sub.endpoint }),
      apnsEnvironment: null,
    };
  }

  async function unsubscribePush(callOptions = {}) {
    assertLive();
    const { signal } = callOptions;
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "push unsubscribe aborted");
    }
    if (!hostNavigator?.serviceWorker?.ready) {
      throw new ExactModuleError("NotSubscribed", "ServiceWorker PushManager unavailable");
    }
    const registration = await hostNavigator.serviceWorker.ready;
    const sub = await registration.pushManager.getSubscription();
    if (!sub) {
      throw new ExactModuleError("NotSubscribed", "no active Web Push subscription");
    }
    await sub.unsubscribe();
  }

  function destroy() {
    destroyed = true;
    for (const notif of activeNotifications.values()) {
      try {
        notif.close?.();
      } catch (_) {}
    }
    activeNotifications.clear();
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    scheduleLocal,
    subscribePush,
    unsubscribePush,
    destroy,
  });
}

export async function scheduleLocal(args, options = {}) {
  const adapter = createNotificationsAdapter(options);
  return adapter.scheduleLocal(args, options);
}

export async function subscribePush(options = {}) {
  const adapter = createNotificationsAdapter(options);
  return adapter.subscribePush(options);
}

export async function unsubscribePush(options = {}) {
  const adapter = createNotificationsAdapter(options);
  return adapter.unsubscribePush(options);
}
