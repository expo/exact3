// Session-scoped Web adapter for `@exact/auth-session`
// (LLP 1209.003 D1 row 1, LLP 1172.008 E2/E3/E7/E12).
// Uses a popup window + strict `event.origin` postMessage verification, enforces single
// active sheet per session, parsed HTTPS/strict-loopback URLs without userinfo, CSRF state
// verification, and full listener + timer + popup cleanup in `destroy()` (P12).

export const PACKAGE_ID = "@exact/auth-session";
export const SLICE_NAME = "core";

function makeError(code, message) {
  const err = new Error(message);
  err.code = code;
  return err;
}

/**
 * Parses `rawUrl` first, rejects userinfo (`username`/`password`) and `"null"` origins, and
 * allows only `https:` or strict loopback `http:` (`127.0.0.1`, `::1`, `[::1]`, `localhost`).
 */
export function validateAuthUrl(rawUrl) {
  let parsed;
  try {
    parsed = new URL(String(rawUrl));
  } catch {
    throw makeError("InvalidUrl", `auth URL is not a valid URL: ${rawUrl}`);
  }
  if (parsed.username || parsed.password) {
    throw makeError("InvalidUrl", `auth URL must not contain userinfo: ${rawUrl}`);
  }
  if (!parsed.origin || parsed.origin === "null") {
    throw makeError("InvalidUrl", `auth URL must have a non-null origin: ${rawUrl}`);
  }
  const proto = parsed.protocol.toLowerCase();
  if (proto === "https:") {
    return parsed;
  }
  const host = parsed.hostname.toLowerCase();
  if (
    proto === "http:" &&
    (host === "127.0.0.1" || host === "::1" || host === "[::1]" || host === "localhost")
  ) {
    return parsed;
  }
  throw makeError("InvalidUrl", `auth URL must use https or strict loopback http: ${rawUrl}`);
}

export function callbackMatchesGrant(callback, grant) {
  if (callback === grant) return true;
  for (const prefix of ["http://127.0.0.1", "http://localhost", "http://[::1]"]) {
    if (grant.startsWith(prefix)) {
      const grantPath = grant.slice(prefix.length);
      if (grantPath.length > 0 && !grantPath.startsWith("/")) continue;
      const withColon = `${prefix}:`;
      if (callback.startsWith(withColon)) {
        const rest = callback.slice(withColon.length);
        const slash = rest.indexOf("/");
        if (slash > 0) {
          const port = Number(rest.slice(0, slash));
          const cbPath = rest.slice(slash);
          if (Number.isInteger(port) && port >= 1 && port <= 65535) {
            return cbPath === grantPath || (grantPath === "" && cbPath === "/");
          }
        }
      }
    }
  }
  return false;
}

function constantTimeEqual(a, b) {
  const ab = new TextEncoder().encode(String(a));
  const bb = new TextEncoder().encode(String(b));
  if (ab.length !== bb.length) return false;
  let diff = 0;
  for (let i = 0; i < ab.length; i += 1) {
    diff |= ab[i] ^ bb[i];
  }
  return diff === 0;
}

export function verifyCallbackRedirect(expectedCallback, expectedState, redirectUrl) {
  const base = String(redirectUrl).split(/[?#]/)[0];
  if (!callbackMatchesGrant(base, expectedCallback)) {
    throw makeError(
      "CallbackMismatch",
      `callback URL ${base} did not match expected ${expectedCallback}`
    );
  }
  const parsed = new URL(redirectUrl);
  const states = parsed.searchParams.getAll("state");
  const codes = parsed.searchParams.getAll("code");
  const errors = parsed.searchParams.getAll("error");
  if (states.length > 1 || codes.length > 1 || errors.length > 1) {
    throw makeError("InvalidUrl", "OAuth callback contains duplicate state, code, or error parameter");
  }
  const actualState = states.length === 1 ? states[0] : "";
  if (
    typeof expectedState !== "string" ||
    expectedState.trim().length === 0 ||
    actualState.trim().length === 0 ||
    !constantTimeEqual(actualState, expectedState)
  ) {
    throw makeError("StateMismatch", "returned OAuth state did not match request state");
  }
  return redirectUrl;
}

/**
 * Reads `auth.callback` grants from any shape a host hands over: the grant-line text
 * (`"auth.callback https://app.example/cb\nnet.fetch ..."`), an array of lines, or a structured
 * object (`{ callbacks | "auth.callback": [...] }`).
 */
export function parseCallbackGrants(raw) {
  const out = [];
  const visit = (value) => {
    if (value == null) return;
    if (typeof value === "string") {
      for (const line of value.split("\n")) {
        const [capability, arg] = line.trim().split(/\s+/);
        if (capability === "auth.callback" && arg) out.push(arg);
      }
    } else if (Array.isArray(value)) {
      value.forEach(visit);
    } else if (typeof value === "object") {
      for (const key of ["callbacks", "auth.callback", "authCallback"]) {
        for (const v of [].concat(value[key] ?? [])) out.push(String(v));
      }
      if (value.lines !== undefined) visit(value.lines);
    }
  };
  visit(raw);
  return out;
}

/** The callback URL carried by a host message: `{ type: "exact-auth", url }` or `{ callbackUrl }`. */
export function callbackUrlFromMessage(data) {
  if (data && data.type === "exact-auth" && typeof data.url === "string") return data.url;
  if (data && typeof data.callbackUrl === "string") return data.callbackUrl;
  return null;
}

/** True when `url` carries exactly one `state` and it is `expectedState`. */
export function callbackCarriesState(url, expectedState) {
  try {
    const params = new URL(String(url)).searchParams;
    const states = params.getAll("state");
    return (
      states.length === 1 &&
      params.getAll("code").length <= 1 &&
      params.getAll("error").length <= 1 &&
      states[0].trim().length > 0 &&
      constantTimeEqual(states[0], expectedState)
    );
  } catch {
    return false;
  }
}

/**
 * Creates a session-scoped `@exact/auth-session` web host adapter.
 * Falls back to `globalThis` for browser globals to match `host/web-js/modules.js`.
 */
export function createAuthSession(context = {}) {
  const win = context?.window ?? globalThis.window ?? context ?? globalThis;
  const setTimer =
    typeof context?.setTimeout === "function"
      ? (fn, ms) => context.setTimeout(fn, ms)
      : typeof globalThis.setTimeout === "function"
        ? (fn, ms) => globalThis.setTimeout(fn, ms)
        : null;
  const clearTimer =
    typeof context?.clearTimeout === "function"
      ? (id) => context.clearTimeout(id)
      : typeof globalThis.clearTimeout === "function"
        ? (id) => globalThis.clearTimeout(id)
        : null;
  const allowedCallbacks = new Set([
    ...[].concat(context?.allowedCallbacks ?? []),
    ...[].concat(context?.config?.allowedCallbacks ?? []),
    ...parseCallbackGrants(context?.grants),
  ]);
  const BroadcastChannelCtor =
    context && "BroadcastChannel" in context ? context.BroadcastChannel : globalThis.BroadcastChannel;
  let destroyed = false;
  let activeCleanup = null;

  function ensureAlive() {
    if (destroyed) {
      throw makeError("SESSION_DESTROYED", `${PACKAGE_ID} session is destroyed`);
    }
  }

  return {
    packageId: PACKAGE_ID,
    sliceName: SLICE_NAME,

    openAuthSession({
      url,
      callback,
      state,
      ephemeral = false,
      userActivation = true,
      foreground = true,
      timeoutMs = 300_000,
    }) {
      return new Promise((resolve, reject) => {
        try {
          ensureAlive();
          if (!foreground) {
            throw makeError("FOREGROUND_REQUIRED", "openAuthSession requires foreground state");
          }
          if (!userActivation) {
            throw makeError("USER_ACTIVATION_REQUIRED", "openAuthSession requires user activation");
          }
          if (
            !state ||
            typeof state !== "string" ||
            state.trim().length === 0 ||
            new TextEncoder().encode(state).byteLength > 512
          ) {
            throw makeError("InvalidUrl", "state must be non-empty and <= 512 bytes");
          }
          const grantMatched = [...allowedCallbacks].some((grant) =>
            callbackMatchesGrant(callback, grant)
          );
          if (!grantMatched) {
            throw makeError("GrantDenied", `auth.callback grant missing for ${callback}`);
          }
          validateAuthUrl(url);
          if (activeCleanup !== null) {
            throw makeError("Busy", "an auth session sheet is already active");
          }

          let parsedCallback;
          try {
            parsedCallback = new URL(String(callback));
          } catch {
            throw makeError("InvalidUrl", `callback URL is not valid: ${callback}`);
          }
          const expectedOrigin = parsedCallback.origin;
          if (!expectedOrigin || expectedOrigin === "null") {
            throw makeError("InvalidUrl", `callback URL must have a non-null origin: ${callback}`);
          }

          const popup =
            typeof win?.open === "function"
              ? win.open(url, "exact-auth-session", "popup=yes,width=520,height=680")
              : null;
          if (!popup) {
            throw makeError("PopupBlocked", "browser blocked authentication popup");
          }

          let settled = false;
          let timerId = null;
          let channel = null;

          const finish = (err, value) => {
            if (settled) return;
            settled = true;
            activeCleanup = null;
            if (timerId !== null && clearTimer) {
              clearTimer(timerId);
            }
            if (typeof win?.removeEventListener === "function") {
              win.removeEventListener("message", onMessage);
            }
            if (channel) {
              channel.removeEventListener?.("message", onChannel);
              channel.close?.();
            }
            if (typeof popup.close === "function") {
              popup.close();
            }
            if (err) reject(err);
            else resolve(value);
          };

          const deliver = (redirectUrl) => {
            try {
              const verified = verifyCallbackRedirect(callback, state, redirectUrl);
              finish(null, { callbackUrl: verified, ephemeral: Boolean(ephemeral) });
            } catch (err) {
              finish(err);
            }
          };
          // The opener path: the callback's origin, from the popup this sheet opened. Whatever
          // that popup carries is this sheet's, and `deliver` checks it.
          const onMessage = (event) => {
            if (event?.origin !== expectedOrigin || event?.source !== popup) {
              return;
            }
            const redirectUrl = callbackUrlFromMessage(event?.data);
            if (redirectUrl !== null) deliver(redirectUrl);
          };
          // The callback page also posts on a same-origin channel, which survives a provider's
          // Cross-Origin-Opener-Policy severing `window.opener`. Every same-origin tab hears it,
          // so a callback there is this sheet's only when it carries this sheet's one `state`;
          // another tab's is ignored and leaves this sheet open.
          const onChannel = (event) => {
            const redirectUrl = callbackUrlFromMessage(event?.data);
            if (redirectUrl !== null && callbackCarriesState(redirectUrl, state)) {
              deliver(redirectUrl);
            }
          };

          if (typeof win?.addEventListener === "function") {
            win.addEventListener("message", onMessage);
          }
          if (typeof BroadcastChannelCtor === "function") {
            try {
              channel = new BroadcastChannelCtor("exact-auth");
              channel.addEventListener?.("message", onChannel);
            } catch {
              channel = null;
            }
          }
          if (setTimer && timeoutMs > 0) {
            timerId = setTimer(() => {
              finish(makeError("Cancelled", "auth session timed out"));
            }, timeoutMs);
          }

          activeCleanup = (reasonErr) => {
            finish(reasonErr ?? makeError("Cancelled", "auth session cancelled"));
          };
        } catch (err) {
          reject(err);
        }
      });
    },

    cancelActive() {
      if (activeCleanup) {
        activeCleanup(makeError("Cancelled", "auth session cancelled"));
        return true;
      }
      return false;
    },

    destroy() {
      if (destroyed) return;
      destroyed = true;
      if (activeCleanup) {
        activeCleanup(makeError("SESSION_DESTROYED", `${PACKAGE_ID} session is destroyed`));
      }
    },

    dispose() {
      this.destroy();
    },

    isDestroyed() {
      return destroyed;
    },
  };
}

/** Web host module-loader entrypoint (`host/web-js/modules.js`). */
export function implementation(context = {}) {
  return createAuthSession(context);
}
