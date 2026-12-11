// Session-scoped Web adapter for `@exact/sign-in` (`apple` P9 slice)
// (LLP 1209.003 D1 row 3, LLP 1172.008 E2/E3/E7/E12).
// Standalone Apple slice linking ZERO Google code (P9). Verifies the expected hashed nonce
// against the decoded JWT `nonce` claim, takes `userId` from that token's `sub`, enforces
// non-empty origin checks, acquires the active-sheet lock synchronously before any await, and
// requires `{ userId }` for state checks.

export const PACKAGE_ID = "@exact/sign-in";
export const SLICE_NAME = "apple";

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

function createDefaultAppleBridge(context) {
  const win = context?.window ?? globalThis.window ?? globalThis;
  return {
    async authenticate({ clientId, hashedNonce }) {
      const appleAuth = win?.AppleID?.auth;
      if (!appleAuth || typeof appleAuth.signIn !== "function") {
        throw makeError("Unavailable", "AppleID.auth browser SDK is unavailable");
      }
      const res = await appleAuth.signIn({
        clientId,
        nonce: hashedNonce,
        usePopup: true,
      });
      return {
        origin: win?.location?.origin ?? globalThis.location?.origin ?? "",
        identityToken: res?.authorization?.id_token ?? "",
      };
    },
  };
}

/**
 * Creates a session-scoped `@exact/sign-in` Apple-only web host adapter.
 */
export function createAppleSignInSession(context = {}) {
  const appleClientId =
    context?.appleClientId ?? context?.config?.["apple.clientId"] ?? context?.config?.appleClientId ?? "";
  const resolvedAllowedOrigin =
    context?.allowedOrigin ??
    context?.config?.allowedOrigin ??
    context?.window?.location?.origin ??
    globalThis.location?.origin ??
    "";
  const subtle = context?.subtle ?? context?.crypto?.subtle ?? globalThis.crypto?.subtle;
  const providerBridge = context?.providerBridge ?? createDefaultAppleBridge(context);
  const timeoutMs = context?.signInTimeoutMs ?? DEFAULT_SIGN_IN_TIMEOUT_MS;

  let destroyed = false;
  let active = false;
  let endActive = null;
  let attempt = null;
  const authorizedUsers = new Set();
  const revokedUsers = new Set();

  function armAttempt() {
    const controller = new AbortController();
    attempt = controller;
    let onAbort = null;
    const stop = new Promise((_, reject) => {
      onAbort = () => reject(controller.signal.reason);
      controller.signal.addEventListener("abort", onAbort, { once: true });
    });
    stop.catch(() => {});
    const timer =
      timeoutMs > 0
        ? setTimeout(
            () => controller.abort(makeError("Timeout", "Apple sign-in timed out")),
            timeoutMs
          )
        : null;
    const release = () => {
      if (timer !== null) clearTimeout(timer);
      controller.signal.removeEventListener("abort", onAbort);
      if (attempt === controller) attempt = null;
    };
    return { controller, stop, release };
  }

  function ensureAlive() {
    if (destroyed) {
      throw makeError("SESSION_DESTROYED", `${PACKAGE_ID} apple session is destroyed`);
    }
  }

  return {
    packageId: PACKAGE_ID,
    sliceName: SLICE_NAME,

    async signInWithApple({ nonce, userActivation = true, foreground = true } = {}) {
      ensureAlive();
      if (!foreground) {
        throw makeError("FOREGROUND_REQUIRED", "signInWithApple requires foreground state");
      }
      if (!userActivation) {
        throw makeError("USER_ACTIVATION_REQUIRED", "signInWithApple requires user activation");
      }
      if (!appleClientId) {
        throw makeError("ClientIdGrantDenied", "missing clientId grant for apple");
      }
      if (!resolvedAllowedOrigin || resolvedAllowedOrigin === "null") {
        throw makeError("InvalidOrigin", "allowedOrigin must be configured and non-null");
      }
      if (active) {
        throw makeError("Busy", "apple sign-in sheet already active");
      }
      // Acquire single-flight lock synchronously BEFORE the first await.
      active = true;
      const { controller, stop, release } = armAttempt();
      // `destroy()` ends the attempt even when the provider never answers.
      endActive = () =>
        controller.abort(makeError("SESSION_DESTROYED", `${PACKAGE_ID} apple session is destroyed`));
      try {
        const digestPromise = Promise.resolve().then(() => hashNonceSha256Hex(nonce, subtle));
        digestPromise.catch(() => {});
        const hashedNonce = await Promise.race([digestPromise, stop]);
        if (controller.signal.aborted) throw controller.signal.reason;
        // A `destroy()` after the digest settled but before this line opens no sheet.
        ensureAlive();
        const provider = new Promise((resolve, reject) => {
          try {
            Promise.resolve(
              providerBridge.authenticate({
                provider: "apple",
                clientId: appleClientId,
                hashedNonce,
                signal: controller.signal,
              })
            ).then(resolve, reject);
          } catch (err) {
            reject(err);
          }
        });
        provider.catch(() => {});
        const response = await Promise.race([provider, stop]);
        ensureAlive();
        if (controller.signal.aborted) throw controller.signal.reason;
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
        // The stable user identifier is the nonce-bound token's `sub`; per-response values
        // such as the one-time authorization code are never an identity.
        const userId = typeof claims?.sub === "string" ? claims.sub : "";
        if (!userId) {
          throw makeError("InvalidCredential", "Apple identityToken carries no sub claim");
        }
        revokedUsers.delete(userId);
        authorizedUsers.add(userId);
        return {
          provider: "apple",
          identityToken: response.identityToken,
          userId,
        };
      } finally {
        release();
        active = false;
        endActive = null;
      }
    },

    async getAppleCredentialState(args) {
      ensureAlive();
      if (!args || typeof args !== "object" || typeof args.userId !== "string" || !args.userId) {
        throw makeError("InvalidArgument", "getAppleCredentialState requires { userId }");
      }
      if (revokedUsers.has(args.userId)) return "revoked";
      if (authorizedUsers.has(args.userId)) return "authorized";
      return "not-found";
    },

    revokeCredential(userId) {
      ensureAlive();
      const id = String(userId);
      authorizedUsers.delete(id);
      revokedUsers.add(id);
    },

    cancel() {
      attempt?.abort(makeError("Cancelled", "Apple sign-in was cancelled"));
    },

    destroy() {
      destroyed = true;
      endActive?.();
      active = false;
      authorizedUsers.clear();
      revokedUsers.clear();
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
  return createAppleSignInSession(context);
}
