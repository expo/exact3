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

  let destroyed = false;
  let active = false;
  let endActive = null;
  const revokedUsers = new Set();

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
      // `destroy()` ends the attempt even when the provider never answers.
      const ended = new Promise((_, reject) => {
        endActive = () =>
          reject(makeError("SESSION_DESTROYED", `${PACKAGE_ID} apple session is destroyed`));
      });
      ended.catch(() => {});
      try {
        const hashedNonce = await Promise.race([hashNonceSha256Hex(nonce, subtle), ended]);
        // A `destroy()` after the digest settled but before this line opens no sheet.
        ensureAlive();
        const response = await Promise.race([
          providerBridge.authenticate({
            provider: "apple",
            clientId: appleClientId,
            hashedNonce,
          }),
          ended,
        ]);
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
        // The stable user identifier is the nonce-bound token's `sub`; per-response values
        // such as the one-time authorization code are never an identity.
        const userId = typeof claims?.sub === "string" ? claims.sub : "";
        if (!userId) {
          throw makeError("InvalidCredential", "Apple identityToken carries no sub claim");
        }
        revokedUsers.delete(userId);
        return {
          provider: "apple",
          identityToken: response.identityToken,
          userId,
        };
      } finally {
        active = false;
        endActive = null;
      }
    },

    async getAppleCredentialState(args) {
      ensureAlive();
      if (!args || typeof args !== "object" || typeof args.userId !== "string" || !args.userId) {
        throw makeError("InvalidArgument", "getAppleCredentialState requires { userId }");
      }
      return revokedUsers.has(args.userId) ? "revoked" : "authorized";
    },

    revokeCredential(userId) {
      ensureAlive();
      revokedUsers.add(String(userId));
    },

    destroy() {
      destroyed = true;
      endActive?.();
      active = false;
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
