// @exact/sign-in real Web host adapter (LLP 1210.005 D2/D4, P12, P14).
// Implements explicit Apple and Google sign-in slices with Web Crypto SHA-256 nonce hashing.

export const PACKAGE_ID = "@exact/sign-in";
export const LINK_SYMBOLS = Object.freeze([
  "exact_pkg_sign_in_apple",
  "exact_pkg_sign_in_google",
]);

export class ExactModuleError extends Error {
  constructor(code, message) {
    super(message || code);
    this.name = "ExactModuleError";
    this.code = code;
  }
}

export async function hashNonceSha256Hex(rawNonce, cryptoImpl = null) {
  if (typeof rawNonce !== "string" || rawNonce.length < 16 || rawNonce.length > 256) {
    throw new ExactModuleError("InvalidNonce", "nonce must be 16..256 characters");
  }
  const webCrypto = cryptoImpl ?? (typeof crypto !== "undefined" ? crypto : null);
  if (!webCrypto?.subtle?.digest) {
    throw new ExactModuleError("Unavailable", "Web Crypto SHA-256 is unavailable");
  }
  const bytes = new TextEncoder().encode(rawNonce);
  const digest = new Uint8Array(await webCrypto.subtle.digest("SHA-256", bytes));
  return Array.from(digest, (b) => b.toString(16).padStart(2, "0")).join("");
}

export function createSignInAdapter(options = {}) {
  const hostWindow = options.window ?? (typeof window !== "undefined" ? window : null);
  const hostNavigator =
    options.navigator ?? (typeof navigator !== "undefined" ? navigator : null);
  const hostCrypto = options.crypto ?? (typeof crypto !== "undefined" ? crypto : null);
  let destroyed = false;
  let activeProvider = null;

  function checkReady(signal) {
    if (destroyed) {
      throw new ExactModuleError("Destroyed", "sign-in adapter has been destroyed");
    }
    if (signal?.aborted) {
      throw new ExactModuleError("Cancelled", "sign-in operation aborted");
    }
  }

  async function signInWithApple(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    if (activeProvider !== null) {
      throw new ExactModuleError("Busy", `sign-in flow already active for ${activeProvider}`);
    }
    const hashedNonce = await hashNonceSha256Hex(args?.nonce, hostCrypto);
    const appleAuth = hostWindow?.AppleID?.auth;
    if (!appleAuth || typeof appleAuth.signIn !== "function") {
      throw new ExactModuleError("Unavailable", "AppleID.auth web SDK is not loaded");
    }
    activeProvider = "apple";
    try {
      const result = await appleAuth.signIn({ nonce: hashedNonce });
      if (callOptions.signal?.aborted || destroyed) {
        throw new ExactModuleError("Cancelled", "signInWithApple cancelled");
      }
      const idToken = result?.authorization?.id_token;
      if (typeof idToken !== "string" || !idToken) {
        throw new ExactModuleError("Cancelled", "Apple sign-in returned no identity token");
      }
      return {
        provider: "apple",
        identityToken: idToken,
        userId: String(result?.user?.id || result?.authorization?.state || "apple-web-user"),
      };
    } finally {
      activeProvider = null;
    }
  }

  async function getAppleCredentialState(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    const userId = String(args?.userId || "").trim();
    if (!userId) {
      throw new ExactModuleError("InvalidArgument", "userId is required");
    }
    return "not-found";
  }

  async function signInWithGoogle(args = {}, callOptions = {}) {
    checkReady(callOptions.signal);
    if (activeProvider !== null) {
      throw new ExactModuleError("Busy", `sign-in flow already active for ${activeProvider}`);
    }
    const hashedNonce = await hashNonceSha256Hex(args?.nonce, hostCrypto);
    const creds = hostNavigator?.credentials;
    if (!creds || typeof creds.get !== "function") {
      throw new ExactModuleError("Unavailable", "navigator.credentials is unavailable");
    }
    activeProvider = "google";
    try {
      const cred = await creds.get({
        signal: callOptions.signal,
        identity: {
          providers: [
            {
              configURL: "https://accounts.google.com/gsi/fedcm.json",
              clientId: String(args?.clientId || options.googleClientId || ""),
              nonce: hashedNonce,
            },
          ],
        },
      });
      if (callOptions.signal?.aborted || destroyed || !cred?.token) {
        throw new ExactModuleError("Cancelled", "Google sign-in cancelled");
      }
      return {
        provider: "google",
        identityToken: String(cred.token),
        userId: String(cred.id || "google-web-user"),
      };
    } finally {
      activeProvider = null;
    }
  }

  function destroy() {
    destroyed = true;
    activeProvider = null;
  }

  return Object.freeze({
    packageId: PACKAGE_ID,
    linkSymbols: LINK_SYMBOLS,
    signInWithApple,
    getAppleCredentialState,
    signInWithGoogle,
    destroy,
  });
}

export async function signInWithApple(args = {}, options = {}) {
  const adapter = createSignInAdapter(options);
  try {
    return await adapter.signInWithApple(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function getAppleCredentialState(args = {}, options = {}) {
  const adapter = createSignInAdapter(options);
  try {
    return await adapter.getAppleCredentialState(args, options);
  } finally {
    adapter.destroy();
  }
}

export async function signInWithGoogle(args = {}, options = {}) {
  const adapter = createSignInAdapter(options);
  try {
    return await adapter.signInWithGoogle(args, options);
  } finally {
    adapter.destroy();
  }
}
