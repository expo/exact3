// Session-scoped Web adapter for `@exact/sign-in` (`google` P9 slice)
// (LLP 1209.003 D1 row 3, LLP 1172.008 E2/E3/E7/E12).
// Standalone Google slice linking ZERO Apple code (P9). Verifies the expected hashed nonce
// against the decoded JWT `nonce` claim, takes `userId` from that token's `sub`, enforces
// non-empty origin checks, acquires the active-sheet lock and arms cancellation synchronously
// before any await, and settles every attempt on prompt dismissal, cancellation, destroy or
// timeout, including during the nonce digest, which then shows no prompt.

export const PACKAGE_ID = "@exact/sign-in";
export const SLICE_NAME = "google";

function makeError(code, message) {
  const err = new Error(message);
  err.code = code;
  return err;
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

export async function hashNonceSha256Hex(rawNonce, subtle = globalThis.crypto?.subtle) {
  const bytes = new TextEncoder().encode(String(rawNonce));
  if (bytes.byteLength < 16 || bytes.byteLength > 256) {
    throw makeError("InvalidNonce", "nonce must be 16..256 bytes");
  }
  if (!subtle || typeof subtle.digest !== "function") {
    throw makeError("Unavailable", "WebCrypto subtle.digest is unavailable");
  }
  const digest = new Uint8Array(await subtle.digest("SHA-256", bytes));
  return Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
}

export function decodeJwtPayload(identityToken) {
  if (typeof identityToken !== "string") {
    throw makeError("InvalidCredential", "identityToken must be a compact JWT string");
  }
  const parts = identityToken.split(".");
  if (parts.length !== 3 || !parts[0] || !parts[1] || !parts[2]) {
    throw makeError("InvalidCredential", "identityToken must be a three-segment compact JWT");
  }
  const b64 = parts[1].replace(/-/g, "+").replace(/_/g, "/");
  const padded = b64 + "=".repeat((4 - (b64.length % 4)) % 4);
  try {
    const binary = atob(padded);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    throw makeError("InvalidCredential", "failed to decode JWT payload");
  }
}

// Bounds every attempt so the single-flight lock always releases, even when the provider
// never reports an outcome.
const DEFAULT_SIGN_IN_TIMEOUT_MS = 300000;

function createDefaultGoogleBridge(context) {
  const win = context?.window ?? globalThis.window ?? globalThis;
  return {
    authenticate({ clientId, hashedNonce, signal }) {
      const gis = win?.google?.accounts?.id;
      if (!gis || typeof gis.initialize !== "function" || typeof gis.prompt !== "function") {
        return Promise.reject(
          makeError("Unavailable", "Google Identity Services browser SDK is unavailable")
        );
      }
      return new Promise((resolve, reject) => {
        let settled = false;
        const settle = (fn, value) => {
          if (settled) return;
          settled = true;
          signal?.removeEventListener?.("abort", onAbort);
          fn(value);
        };
        const onAbort = () => {
          if (typeof gis.cancel === "function") gis.cancel();
          settle(reject, makeError("Cancelled", "Google sign-in was cancelled"));
        };
        if (signal?.aborted) {
          onAbort();
          return;
        }
        signal?.addEventListener?.("abort", onAbort, { once: true });
        gis.initialize({
          client_id: clientId,
          nonce: hashedNonce,
          callback: (resp) => {
            if (!resp?.credential) {
              settle(reject, makeError("Cancelled", "Google sign-in returned no credential"));
              return;
            }
            settle(resolve, {
              origin: win?.location?.origin ?? globalThis.location?.origin ?? "",
              identityToken: resp.credential,
            });
          },
        });
        gis.prompt((notification) => {
          if (notification?.isNotDisplayed?.()) {
            settle(reject, makeError("Cancelled", "Google sign-in prompt was not displayed"));
          } else if (notification?.isSkippedMoment?.()) {
            settle(reject, makeError("Cancelled", "Google sign-in prompt was skipped"));
          } else if (
            notification?.isDismissedMoment?.() &&
            notification?.getDismissedReason?.() !== "credential_returned"
          ) {
            settle(reject, makeError("Cancelled", "Google sign-in prompt was dismissed"));
          }
        });
      });
    },
  };
}

/**
 * Creates a session-scoped `@exact/sign-in` Google-only web host adapter.
 */
export function createGoogleSignInSession(context = {}) {
  const googleClientId =
    context?.googleClientId ??
    context?.config?.["google.serverClientId"] ??
    context?.config?.googleClientId ??
    "";
  const resolvedAllowedOrigin =
    context?.allowedOrigin ??
    context?.config?.allowedOrigin ??
    context?.window?.location?.origin ??
    globalThis.location?.origin ??
    "";
  const subtle = context?.subtle ?? context?.crypto?.subtle ?? globalThis.crypto?.subtle;
  const providerBridge = context?.providerBridge ?? createDefaultGoogleBridge(context);
  const timeoutMs = context?.signInTimeoutMs ?? DEFAULT_SIGN_IN_TIMEOUT_MS;

  let destroyed = false;
  let active = false;
  let attempt = null;

  // Arms one attempt: cancellation, destroy and the timeout all abort its controller, and
  // `stop` rejects with the reason, so every await the attempt makes can race it.
  function armAttempt() {
    const controller = new AbortController();
    attempt = controller;
    let onAbort = null;
    const stop = new Promise((_, reject) => {
      onAbort = () => reject(controller.signal.reason);
      controller.signal.addEventListener("abort", onAbort, { once: true });
    });
    stop.catch(() => {});
    const timer = setTimeout(
      () => controller.abort(makeError("Timeout", "Google sign-in timed out")),
      timeoutMs
    );
    const release = () => {
      clearTimeout(timer);
      controller.signal.removeEventListener("abort", onAbort);
      if (attempt === controller) attempt = null;
    };
    return { controller, stop, release };
  }

  function ensureAlive() {
    if (destroyed) {
      throw makeError("SESSION_DESTROYED", `${PACKAGE_ID} google session is destroyed`);
    }
  }

  return {
    packageId: PACKAGE_ID,
    sliceName: SLICE_NAME,

    async signInWithGoogle({ nonce, userActivation = true, foreground = true } = {}) {
      ensureAlive();
      if (!foreground) {
        throw makeError("FOREGROUND_REQUIRED", "signInWithGoogle requires foreground state");
      }
      if (!userActivation) {
        throw makeError("USER_ACTIVATION_REQUIRED", "signInWithGoogle requires user activation");
      }
      if (!googleClientId) {
        throw makeError("ClientIdGrantDenied", "missing clientId grant for google");
      }
      if (!resolvedAllowedOrigin || resolvedAllowedOrigin === "null") {
        throw makeError("InvalidOrigin", "allowedOrigin must be configured and non-null");
      }
      if (active) {
        throw makeError("Busy", "google sign-in sheet already active");
      }
      // Take the single-flight lock and arm cancellation BEFORE the first await, so cancel,
      // destroy or the timeout during the nonce digest settles the call and shows no prompt.
      active = true;
      const { controller, stop, release } = armAttempt();
      try {
        const hashedNonce = await Promise.race([hashNonceSha256Hex(nonce, subtle), stop]);
        if (controller.signal.aborted) throw controller.signal.reason;
        ensureAlive();
        const provider = Promise.resolve().then(() =>
          providerBridge.authenticate({
            provider: "google",
            clientId: googleClientId,
            hashedNonce,
            signal: controller.signal,
          })
        );
        provider.catch(() => {});
        const response = await Promise.race([provider, stop]);
        ensureAlive();
        if (response?.origin !== resolvedAllowedOrigin) {
          throw makeError("OriginMismatch", `unexpected sign-in origin ${response?.origin}`);
        }
        const claims = decodeJwtPayload(response?.identityToken);
        if (typeof claims?.nonce !== "string" || !constantTimeEqual(claims.nonce, hashedNonce)) {
          throw makeError(
            "NonceMismatch",
            "returned identityToken JWT nonce claim did not match hashed request nonce"
          );
        }
        const userId = typeof claims?.sub === "string" ? claims.sub : "";
        if (!userId) {
          throw makeError("InvalidCredential", "Google identityToken carries no sub claim");
        }
        return {
          provider: "google",
          identityToken: response.identityToken,
          userId,
        };
      } finally {
        release();
        active = false;
      }
    },

    cancel() {
      attempt?.abort(makeError("Cancelled", "Google sign-in was cancelled"));
    },

    destroy() {
      destroyed = true;
      attempt?.abort(makeError("SESSION_DESTROYED", `${PACKAGE_ID} google session is destroyed`));
      active = false;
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
  return createGoogleSignInSession(context);
}
