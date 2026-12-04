// @exact/auth-session real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses browser popup / BroadcastChannel / postMessage callback flows with zero global mutable state.

export const PACKAGE_ID = "@exact/auth-session";
export const LINK_SYMBOLS = Object.freeze(["exact_pkg_auth_session_core"]);

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

function isAllowedAuthUrl(raw) {
  if (typeof raw !== "string" || raw.length === 0 || raw.length > 4096) {
    return false;
  }
  const lower = raw.toLowerCase();
  return (
    lower.startsWith("https://") ||
    lower.startsWith("http://127.0.0.1:") ||
    lower.startsWith("http://localhost:") ||
    lower.startsWith("http://[::1]:")
  );
}

export function verifyCallbackRedirect(expectedCallback, expectedState, redirectUrl) {
  const base = String(redirectUrl).split(/[?#]/, 1)[0];
  if (base !== expectedCallback) {
    throw new ExactModuleError(
      "CallbackMismatch",
      `callback mismatch: expected ${expectedCallback}, got ${base}`,
    );
  }
  const parsed = new URL(redirectUrl);
  const actualState = parsed.searchParams.get("state") || "";
  if (actualState !== expectedState) {
    throw new ExactModuleError(
      "StateMismatch",
      "returned OAuth state does not match session state",
    );
  }
  return {
    callbackUrl: redirectUrl,
    code: parsed.searchParams.get("code"),
    state: actualState,
    error: parsed.searchParams.get("error"),
  };
}

export function createAuthSessionAdapter(options = {}) {
  const hostWindow = options.window ?? (typeof window !== "undefined" ? window : null);
  let destroyed = false;
  let activeCleanup = null;

  function assertLive() {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "auth-session adapter has been destroyed");
    }
  }

  async function openAuthSession(args = {}, callOptions = {}) {
    assertLive();
    const { url, callback, state, ephemeral = false } = args;
    const { signal } = callOptions;

    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "auth session aborted before launch");
    }
    if (activeCleanup !== null) {
      throw new ExactModuleError("Busy", "an auth session is already active");
    }
    if (!isAllowedAuthUrl(url)) {
      throw new ExactModuleError("InvalidUrl", "auth URL must use https or loopback http");
    }
    if (typeof callback !== "string" || callback.length === 0 || callback.length > 1024) {
      throw new ExactModuleError("InvalidUrl", "callback URL is required");
    }
    if (typeof state !== "string" || state.trim().length === 0 || state.length > 512) {
      throw new ExactModuleError("InvalidUrl", "non-empty CSRF state <= 512 bytes is required");
    }
    if (!hostWindow || typeof hostWindow.open !== "function") {
      throw new ExactModuleError("DeclaredRefusal", "browser window.open is unavailable");
    }

    const expectedOrigin = new URL(callback).origin;
    const popupFeatures = "popup=yes,width=520,height=680,noopener=no,noreferrer=no";
    const popup = hostWindow.open(url, `exact_auth_${Date.now()}`, popupFeatures);
    if (!popup) {
      throw new ExactModuleError("GrantDenied", "browser blocked the authentication popup");
    }

    return new Promise((resolve, reject) => {
      let settled = false;
      let pollTimer = null;
      let channel = null;

      const finish = (err, value) => {
        if (settled) return;
        settled = true;
        cleanup();
        if (err) {
          reject(err);
        } else {
          resolve(value);
        }
      };

      const onRedirect = (redirectUrl) => {
        try {
          const verified = verifyCallbackRedirect(callback, state, redirectUrl);
          finish(null, {
            callbackUrl: verified.callbackUrl,
            ephemeral: Boolean(ephemeral),
          });
        } catch (err) {
          finish(err);
        }
      };

      const onMessage = (event) => {
        if (event.origin !== expectedOrigin) return;
        const data = event.data;
        if (data && data.type === "exact-auth-callback" && typeof data.url === "string") {
          onRedirect(data.url);
        }
      };

      const onAbort = () => {
        finish(new ExactModuleError("Cancelled", "auth session cancelled by AbortSignal"));
      };

      const cleanup = () => {
        activeCleanup = null;
        if (pollTimer !== null && typeof clearInterval === "function") {
          clearInterval(pollTimer);
          pollTimer = null;
        }
        if (typeof hostWindow.removeEventListener === "function") {
          hostWindow.removeEventListener("message", onMessage);
        }
        if (channel) {
          try {
            channel.close();
          } catch (_) {}
          channel = null;
        }
        if (signal && typeof signal.removeEventListener === "function") {
          signal.removeEventListener("abort", onAbort);
        }
        try {
          if (!popup.closed) {
            popup.close();
          }
        } catch (_) {}
      };

      activeCleanup = () => {
        finish(new ExactModuleError("Cancelled", "auth session destroyed"));
      };

      if (typeof hostWindow.addEventListener === "function") {
        hostWindow.addEventListener("message", onMessage);
      }
      if (typeof BroadcastChannel === "function") {
        try {
          channel = new BroadcastChannel(`exact-auth:${state}`);
          channel.onmessage = (event) => {
            if (event.data && typeof event.data.url === "string") {
              onRedirect(event.data.url);
            }
          };
        } catch (_) {
          channel = null;
        }
      }
      if (signal && typeof signal.addEventListener === "function") {
        signal.addEventListener("abort", onAbort, { once: true });
      }
      if (typeof setInterval === "function") {
        pollTimer = setInterval(() => {
          try {
            if (popup.closed) {
              finish(new ExactModuleError("Cancelled", "authentication popup closed by user"));
            }
          } catch (_) {}
        }, 250);
      }
    });
  }

  function destroy() {
    destroyed = true;
    if (activeCleanup) {
      const stop = activeCleanup;
      activeCleanup = null;
      stop();
    }
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    openAuthSession,
    destroy,
  });
}

export async function openAuthSession(args, options = {}) {
  const adapter = createAuthSessionAdapter(options);
  try {
    return await adapter.openAuthSession(args, options);
  } finally {
    adapter.destroy();
  }
}
