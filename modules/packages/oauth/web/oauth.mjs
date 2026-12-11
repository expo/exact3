// Session-scoped Web adapter for `@exact/oauth`
// (LLP 1209.003 D1 row 2, LLP 1172.008 E2/E3/E7/E12).
// Uses WebCrypto CSPRNG + SHA-256 for RFC 7636 PKCE S256 and CSRF state minted inside the
// adapter, callback and constant-time state verification before any token POST, `net.fetch`
// grant checks on every destination with redirects refused and the validated URL string posted
// to, one sign-in at a time cancellable from its first line through the token POST,
// single-flight refresh fenced by a monotonic `authEpoch` that every signIn start advances, and
// deterministic `destroy()`.

export const PACKAGE_ID = "@exact/oauth";
export const SLICE_NAME = "protocol";

function makeError(code, message) {
  const err = new Error(message);
  err.code = code;
  return err;
}

export function base64UrlEncode(bytes) {
  const u8 = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let binary = "";
  for (let i = 0; i < u8.length; i += 1) {
    binary += String.fromCharCode(u8[i]);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

export function constantTimeEqual(a, b) {
  const ab = new TextEncoder().encode(String(a));
  const bb = new TextEncoder().encode(String(b));
  if (ab.length !== bb.length) return false;
  let diff = 0;
  for (let i = 0; i < ab.length; i += 1) {
    diff |= ab[i] ^ bb[i];
  }
  return diff === 0;
}

/**
 * Generates a 43-char RFC 7636 base64url token backed by 32 CSPRNG bytes.
 */
export function generateRandomToken(cryptoObj = globalThis.crypto) {
  if (!cryptoObj || typeof cryptoObj.getRandomValues !== "function") {
    throw makeError("Unavailable", "WebCrypto getRandomValues is unavailable");
  }
  const bytes = new Uint8Array(32);
  cryptoObj.getRandomValues(bytes);
  return base64UrlEncode(bytes);
}

/**
 * Computes RFC 7636 PKCE S256 challenge using WebCrypto `subtle.digest("SHA-256")`.
 */
export async function pkceS256Challenge(verifier, subtle = globalThis.crypto?.subtle) {
  const raw = String(verifier);
  if (raw.length < 43 || raw.length > 128 || !/^[A-Za-z0-9\-._~]+$/.test(raw)) {
    throw makeError("InvalidPkce", "PKCE verifier must be 43..128 RFC 7636 unreserved ASCII chars");
  }
  if (!subtle || typeof subtle.digest !== "function") {
    throw makeError("Unavailable", "WebCrypto subtle.digest is unavailable");
  }
  const digest = await subtle.digest("SHA-256", new TextEncoder().encode(raw));
  return base64UrlEncode(new Uint8Array(digest));
}

/**
 * Reads the app's grants in any of the shapes a host hands them over: the grant-line text
 * (`"net.fetch https://idp.example\nauth.callback https://app.example/cb"`), an array of such
 * lines, or a structured object (`{ origins | "net.fetch": [...], callbacks | "auth.callback": [...] }`).
 */
export function parseGrants(raw) {
  const fetch = [];
  const callbacks = [];
  const addLine = (line) => {
    const [capability, value] = String(line).trim().split(/\s+/);
    if (!value) return;
    if (capability === "net.fetch") fetch.push(value);
    else if (capability === "auth.callback") callbacks.push(value);
  };
  const visit = (value) => {
    if (value == null) return;
    if (typeof value === "string") {
      value.split("\n").forEach(addLine);
    } else if (Array.isArray(value)) {
      value.forEach(visit);
    } else if (typeof value === "object") {
      for (const key of ["origins", "fetch", "net.fetch", "netFetch"]) {
        for (const v of [].concat(value[key] ?? [])) fetch.push(String(v));
      }
      for (const key of ["callbacks", "auth.callback", "authCallback"]) {
        for (const v of [].concat(value[key] ?? [])) callbacks.push(String(v));
      }
      if (value.lines !== undefined) visit(value.lines);
    }
  };
  visit(raw);
  return { fetch, callbacks };
}

function parseUrl(raw, what) {
  let parsed;
  try {
    parsed = new URL(String(raw));
  } catch {
    throw makeError("InvalidUrl", `${what} is not a valid URL`);
  }
  if (parsed.username || parsed.password) {
    throw makeError("InvalidUrl", `${what} must not contain userinfo`);
  }
  if (!parsed.origin || parsed.origin === "null") {
    throw makeError("InvalidUrl", `${what} must have a non-null origin`);
  }
  return parsed;
}

/**
 * True when a `net.fetch` grant value (origin, `https:` scheme, or `https://*.suffix`) admits
 * `url`. A grant carrying userinfo admits nothing, as in the repository's grant parser.
 */
export function fetchGrantAdmits(grant, url) {
  const g = String(grant).trim();
  if (g === "http:" || g === "https:") return url.protocol === g;
  const wild = /^(https?):\/\/\*\.([^/:@]+)(:\d+)?\/?$/.exec(g);
  if (wild) {
    const port = wild[3] ? wild[3].slice(1) : "";
    return (
      url.protocol === `${wild[1]}:` &&
      url.port === port &&
      url.hostname.toLowerCase().endsWith(`.${wild[2].toLowerCase()}`)
    );
  }
  let parsedGrant;
  try {
    parsedGrant = new URL(g);
  } catch {
    return false;
  }
  if (parsedGrant.username || parsedGrant.password || g.includes("@")) return false;
  return parsedGrant.origin === url.origin;
}

function isLoopbackHost(hostname) {
  const h = String(hostname ?? "").toLowerCase();
  return h === "127.0.0.1" || h === "localhost" || h === "::1" || h === "[::1]";
}

function decodeJwtPayload(jwt) {
  if (typeof jwt !== "string") {
    throw makeError("InvalidIdToken", "ID token must be a compact JWS string");
  }
  const parts = jwt.split(".");
  if (parts.length !== 3 || !parts[0] || !parts[1] || !parts[2]) {
    throw makeError("InvalidIdToken", "ID token must be a three-segment compact JWS");
  }
  const b64 = parts[1].replace(/-/g, "+").replace(/_/g, "/");
  const padded = b64 + "=".repeat((4 - (b64.length % 4)) % 4);
  try {
    const binary = atob(padded);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      bytes[i] = binary.charCodeAt(i);
    }
    const claims = JSON.parse(new TextDecoder().decode(bytes));
    if (!claims || typeof claims !== "object" || Array.isArray(claims)) {
      throw new Error("not an object");
    }
    return claims;
  } catch {
    throw makeError("InvalidIdToken", "failed to decode ID token payload");
  }
}

export function validateIdTokenClaims(
  idToken,
  { expectedIssuer, expectedClientId, nowSecs = Math.floor(Date.now() / 1000), leewaySecs = 60 } = {}
) {
  const claims = decodeJwtPayload(idToken);
  if (expectedIssuer && claims.iss !== expectedIssuer) {
    throw makeError("IssuerMismatch", "ID token iss claim did not match expected issuer");
  }
  if (expectedClientId) {
    const audOk =
      claims.aud === expectedClientId ||
      (Array.isArray(claims.aud) && claims.aud.includes(expectedClientId));
    if (!audOk) {
      throw makeError("InvalidIdToken", "ID token aud claim did not match clientId");
    }
  }
  if (typeof claims.exp !== "number" || !Number.isFinite(claims.exp)) {
    throw makeError("InvalidIdToken", "ID token missing numeric exp claim");
  }
  if (nowSecs > claims.exp + leewaySecs) {
    throw makeError("TokenExpired", "ID token is expired");
  }
  return claims;
}

/**
 * Refuses any destination whose origin no `net.fetch` grant admits; no request is made. Returns
 * the validated URL as an immutable string: the caller posts to it, never to an object a caller
 * could change after the check.
 */
export function assertFetchGranted(rawUrl, fetchGrants, what) {
  const url = parseUrl(rawUrl, what);
  if (url.protocol !== "https:" && !(url.protocol === "http:" && isLoopbackHost(url.hostname))) {
    if (url.protocol !== "https:" && url.protocol !== "http:") {
      throw makeError("UngrantedOrigin", `${what} must be http(s)`);
    }
  }
  if (!fetchGrants.some((grant) => fetchGrantAdmits(grant, url))) {
    throw makeError("UngrantedOrigin", `${what} origin ${url.origin} is not granted net.fetch`);
  }
  return url.href;
}

function assertAuthEndpointAllowed(rawUrl, fetchGrants, allowLanDevHttp) {
  const url = parseUrl(rawUrl, "authorization endpoint");
  if (url.protocol !== "https:" && !(url.protocol === "http:" && (allowLanDevHttp || isLoopbackHost(url.hostname)))) {
    throw makeError("UngrantedOrigin", "authorization endpoint must use https or loopback http");
  }
  if (!fetchGrants.some((grant) => fetchGrantAdmits(grant, url))) {
    throw makeError(
      "UngrantedOrigin",
      `authorization endpoint origin ${url.origin} is not granted net.fetch`
    );
  }
  return url;
}

/** True when `url` carries exactly one `state` and it is `expectedState`. */
export function callbackCarriesState(url, expectedState) {
  try {
    const states = new URL(String(url)).searchParams.getAll("state");
    return states.length === 1 && constantTimeEqual(states[0], expectedState);
  } catch {
    return false;
  }
}

// Settles with `promise`, or rejects with the signal's reason as soon as it aborts.
function untilAborted(promise, signal) {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(signal.reason);
  return new Promise((resolve, reject) => {
    const onAbort = () => reject(signal.reason);
    signal.addEventListener("abort", onAbort, { once: true });
    promise.then(
      (value) => {
        signal.removeEventListener("abort", onAbort);
        resolve(value);
      },
      (err) => {
        signal.removeEventListener("abort", onAbort);
        reject(err);
      }
    );
  });
}

/** Exact callback match, or a loopback grant with any port and the same path (RFC 8252 §7.3). */
export function callbackMatchesGrant(callback, grant) {
  if (callback === grant) return true;
  for (const prefix of ["http://127.0.0.1", "http://localhost", "http://[::1]"]) {
    if (!grant.startsWith(prefix)) continue;
    const grantPath = grant.slice(prefix.length);
    if (grantPath.length > 0 && !grantPath.startsWith("/")) continue;
    if (!callback.startsWith(`${prefix}:`)) continue;
    const rest = callback.slice(prefix.length + 1);
    const slash = rest.indexOf("/");
    if (slash <= 0) continue;
    const port = Number(rest.slice(0, slash));
    const cbPath = rest.slice(slash);
    if (/^\d+$/.test(rest.slice(0, slash)) && port >= 1 && port <= 65535) {
      return cbPath === grantPath || (grantPath === "" && cbPath === "/");
    }
  }
  return false;
}

/** The callback URL carried by a host message: `{ type: "exact-auth", url }` or `{ callbackUrl }`. */
export function callbackUrlFromMessage(data) {
  if (data && data.type === "exact-auth" && typeof data.url === "string") return data.url;
  if (data && typeof data.callbackUrl === "string") return data.callbackUrl;
  return null;
}

function createDefaultBrowserTransport(context, grants) {
  const win = context?.window ?? globalThis.window ?? null;
  const fetchFn = context?.fetch ?? globalThis.fetch ?? null;
  const BroadcastChannelCtor =
    context && "BroadcastChannel" in context ? context.BroadcastChannel : globalThis.BroadcastChannel;
  const config = context?.config ?? context ?? {};
  const redirectUri = config.redirectUri ?? "";
  const clientId = config.clientId ?? "";
  const authorizationEndpoint = config.authorizationEndpoint ?? "";
  const tokenEndpoint = config.tokenEndpoint ?? "";
  const revocationEndpoint = config.revocationEndpoint ?? "";
  const endSessionEndpoint = config.endSessionEndpoint ?? "";
  const logoutRedirectParam = config.logoutRedirectParam ?? "post_logout_redirect_uri";
  const requireRfc9207Iss = config.requireRfc9207Iss === true;
  const allowLanDevHttp = config.allowLanDevHttp === true;
  let cancelPending = null;
  let cancelPendingEndSession = null;

  // Every POST carries a secret: refuse redirects so a 3xx cannot forward the body elsewhere,
  // and send no ambient credentials. `url` is a string validated by `assertFetchGranted`.
  async function postForm(url, fields, failureCode, signal) {
    const resp = await untilAborted(
      fetchFn(url, {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams(fields).toString(),
        redirect: "error",
        credentials: "omit",
        ...(signal ? { signal } : {}),
      }),
      signal
    );
    if (!resp.ok) {
      throw makeError(failureCode, `endpoint returned ${resp.status}`);
    }
    return resp;
  }

  // Waits for this attempt's callback. Another tab's callback on the shared channel carries
  // another `state` and is ignored; an opener message must come from this attempt's popup.
  function awaitCallback(popup, expectedOrigin, expectedState, signal) {
    return new Promise((resolve, reject) => {
      let settled = false;
      let channel = null;
      const finish = (err, url) => {
        if (settled) return;
        settled = true;
        win.removeEventListener?.("message", onMessage);
        signal.removeEventListener("abort", onAbort);
        if (channel) {
          channel.removeEventListener?.("message", onChannel);
          channel.close?.();
        }
        popup.close?.();
        if (err) reject(err);
        else resolve(url);
      };
      const onAbort = () => finish(signal.reason);
      const onMessage = (event) => {
        if (event?.origin !== expectedOrigin || event?.source !== popup) return;
        const url = callbackUrlFromMessage(event?.data);
        if (url !== null) finish(null, url);
      };
      // The broadcast channel is same-origin by construction, and every tab hears it.
      const onChannel = (event) => {
        const url = callbackUrlFromMessage(event?.data);
        if (url !== null && callbackCarriesState(url, expectedState)) finish(null, url);
      };
      if (signal.aborted) {
        onAbort();
        return;
      }
      signal.addEventListener("abort", onAbort, { once: true });
      win.addEventListener?.("message", onMessage);
      if (typeof BroadcastChannelCtor === "function") {
        try {
          channel = new BroadcastChannelCtor("exact-auth");
          channel.addEventListener?.("message", onChannel);
        } catch {
          channel = null;
        }
      }
    });
  }

  async function runSignIn({ issuer, codeChallenge, codeVerifier, state }, signal) {
    // Every destination is checked before the popup opens and before any secret is sent.
    const validatedTokenUrl = assertFetchGranted(tokenEndpoint, grants.fetch, "token endpoint");
    const redirectUriText = String(redirectUri);
    const authUrl = assertAuthEndpointAllowed(authorizationEndpoint, grants.fetch, allowLanDevHttp);
    const redirect = parseUrl(redirectUriText, "redirectUri");
    if (!grants.callbacks.some((grant) => callbackMatchesGrant(redirectUriText, grant))) {
      throw makeError("GrantDenied", `auth.callback grant missing for ${redirectUriText}`);
    }
    authUrl.searchParams.set("response_type", "code");
    authUrl.searchParams.set("client_id", clientId);
    authUrl.searchParams.set("redirect_uri", redirectUriText);
    authUrl.searchParams.set("code_challenge", codeChallenge);
    authUrl.searchParams.set("code_challenge_method", "S256");
    authUrl.searchParams.set("state", state);

    if (signal.aborted) throw signal.reason;
    const popup = win.open(authUrl.toString(), "exact-oauth", "popup=yes,width=520,height=680");
    if (!popup) {
      throw makeError("PopupBlocked", "browser blocked OAuth popup");
    }
    const callbackUrl = await awaitCallback(popup, redirect.origin, state, signal);

    // The callback must be the expected one and carry the expected state before the code
    // and verifier go anywhere.
    const parsed = parseUrl(callbackUrl, "callback URL");
    const base = String(callbackUrl).split(/[?#]/)[0];
    if (!callbackMatchesGrant(base, redirectUriText)) {
      throw makeError("CallbackMismatch", "OAuth callback did not match redirectUri");
    }
    const returnedStates = parsed.searchParams.getAll("state");
    const returnedState = returnedStates.length === 1 ? returnedStates[0] : "";
    if (!constantTimeEqual(returnedState, state)) {
      throw makeError("StateMismatch", "returned OAuth state did not match request state");
    }
    const returnedIssList = parsed.searchParams.getAll("iss");
    if (returnedIssList.length > 1) {
      throw makeError("IssuerMismatch", "OAuth callback contained duplicate iss parameters");
    }
    if (returnedIssList.length === 1 || requireRfc9207Iss) {
      if (!issuer || returnedIssList[0] !== issuer) {
        throw makeError("IssuerMismatch", "OAuth callback iss did not match expected issuer");
      }
    }
    if (parsed.searchParams.get("error")) {
      throw makeError("AuthorizationDenied", "authorization server returned an error");
    }
    const codes = parsed.searchParams.getAll("code");
    const code = codes.length === 1 ? codes[0] : "";
    if (!code) {
      throw makeError("MissingCode", "OAuth callback missing authorization code");
    }
    const resp = await postForm(
      validatedTokenUrl,
      {
        grant_type: "authorization_code",
        client_id: clientId,
        redirect_uri: redirectUriText,
        code,
        code_verifier: codeVerifier,
      },
      "TokenExchangeFailed",
      signal
    );
    const data = await untilAborted(resp.json(), signal);
    const nowSecs = Math.floor(Date.now() / 1000);
    if (data.id_token != null) {
      validateIdTokenClaims(data.id_token, {
        expectedIssuer: issuer,
        expectedClientId: clientId,
        nowSecs,
      });
    }
    return {
      accessToken: data.access_token,
      refreshToken: data.refresh_token ?? null,
      idToken: data.id_token ?? null,
      expiresAtSecs: nowSecs + Number(data.expires_in ?? 3600),
      returnedState,
      issuer,
    };
  }

  return {
    /**
     * One attempt at a time. The caller's `signal` (which carries the session's cancellation,
     * destroy and timeout) stays armed until the token response is read, and aborts the token
     * POST itself.
     */
    async signIn({ issuer, codeChallenge, codeVerifier, state, signal } = {}) {
      if (!win || typeof win.open !== "function" || typeof fetchFn !== "function") {
        throw makeError("Unavailable", "browser popup/fetch transport is unavailable");
      }
      if (!authorizationEndpoint || !tokenEndpoint || !clientId || !redirectUri) {
        throw makeError("Unavailable", "OAuth endpoints and clientId must be configured");
      }
      if (typeof state !== "string" || state.length < 43) {
        throw makeError("InvalidState", "OAuth state must be adapter-minted");
      }
      if (cancelPending !== null) {
        throw makeError("Busy", "an OAuth sign-in is already pending");
      }
      const controller = new AbortController();
      const cancel = (err) => controller.abort(err ?? makeError("Cancelled", "OAuth sign-in cancelled"));
      const onOuterAbort = () => cancel(signal.reason);
      cancelPending = cancel;
      signal?.addEventListener?.("abort", onOuterAbort, { once: true });
      if (signal?.aborted) onOuterAbort();
      try {
        return await runSignIn({ issuer, codeChallenge, codeVerifier, state }, controller.signal);
      } finally {
        signal?.removeEventListener?.("abort", onOuterAbort);
        if (cancelPending === cancel) cancelPending = null;
      }
    },

    async refresh({ refreshToken }) {
      if (typeof fetchFn !== "function" || !tokenEndpoint || !clientId) {
        throw makeError("Unavailable", "OAuth refresh endpoint or fetch is unavailable");
      }
      const validatedTokenUrl = assertFetchGranted(tokenEndpoint, grants.fetch, "token endpoint");
      const resp = await postForm(
        validatedTokenUrl,
        { grant_type: "refresh_token", client_id: clientId, refresh_token: refreshToken },
        "RefreshFailed"
      );
      const data = await resp.json();
      const nowSecs = Math.floor(Date.now() / 1000);
      return {
        accessToken: data.access_token,
        refreshToken: data.refresh_token ?? null,
        idToken: data.id_token ?? null,
        expiresAtSecs: nowSecs + Number(data.expires_in ?? 3600),
      };
    },

    async revoke({ token }) {
      if (!revocationEndpoint || typeof fetchFn !== "function") return;
      const validatedUrl = assertFetchGranted(revocationEndpoint, grants.fetch, "revocation endpoint");
      await postForm(validatedUrl, { token, client_id: clientId }, "RevocationFailed");
    },

    async endSession({ idTokenHint = null, state, postLogoutRedirectUri, signal } = {}) {
      if (!endSessionEndpoint) return { completed: false, code: "end_session" };
      const validatedEndSession = assertFetchGranted(
        endSessionEndpoint,
        grants.fetch,
        "end_session endpoint"
      );
      if (!win || typeof win.open !== "function") {
        return { completed: false, code: "end_session" };
      }
      const targetRedirect = String(postLogoutRedirectUri ?? redirectUri);
      const logoutUrl = new URL(validatedEndSession);
      if (idTokenHint) logoutUrl.searchParams.set("id_token_hint", String(idTokenHint));
      if (clientId) logoutUrl.searchParams.set("client_id", String(clientId));
      if (targetRedirect) {
        if (!grants.callbacks.some((grant) => callbackMatchesGrant(targetRedirect, grant))) {
          throw makeError("GrantDenied", `auth.callback grant missing for ${targetRedirect}`);
        }
        logoutUrl.searchParams.set(logoutRedirectParam, targetRedirect);
      }
      if (state) logoutUrl.searchParams.set("state", String(state));

      const controller = new AbortController();
      const cancelLogout = (err) =>
        controller.abort(err ?? makeError("Cancelled", "OAuth endSession cancelled"));
      const onOuterAbort = () => cancelLogout(signal.reason);
      cancelPendingEndSession = cancelLogout;
      signal?.addEventListener?.("abort", onOuterAbort, { once: true });
      if (signal?.aborted) onOuterAbort();
      try {
        if (controller.signal.aborted) return { completed: false, code: "end_session" };
        const popup = win.open(logoutUrl.toString(), "exact-oauth-logout", "popup=yes,width=520,height=680");
        if (!popup) return { completed: false, code: "end_session" };
        if (!targetRedirect) return { completed: true, code: "" };
        const redirectOrigin = parseUrl(targetRedirect, "postLogoutRedirectUri").origin;
        const callbackUrl = await awaitCallback(popup, redirectOrigin, state, controller.signal);
        const parsed = parseUrl(callbackUrl, "logout callback URL");
        const base = String(callbackUrl).split(/[?#]/)[0];
        if (!callbackMatchesGrant(base, targetRedirect)) {
          return { completed: false, code: "end_session" };
        }
        if (parsed.searchParams.get("code") || parsed.searchParams.get("error")) {
          return { completed: false, code: "end_session" };
        }
        const returnedStates = parsed.searchParams.getAll("state");
        if (returnedStates.length !== 1 || !constantTimeEqual(returnedStates[0], state)) {
          return { completed: false, code: "end_session" };
        }
        return { completed: true, code: "" };
      } catch (err) {
        if (err?.code === "UngrantedOrigin" || err?.code === "GrantDenied" || err?.code === "InvalidUrl") {
          throw err;
        }
        return { completed: false, code: "end_session" };
      } finally {
        signal?.removeEventListener?.("abort", onOuterAbort);
        if (cancelPendingEndSession === cancelLogout) cancelPendingEndSession = null;
      }
    },

    cancel(err) {
      let cancelled = false;
      if (cancelPending !== null) {
        cancelPending(err);
        cancelled = true;
      }
      if (cancelPendingEndSession !== null) {
        cancelPendingEndSession(err);
        cancelled = true;
      }
      return cancelled;
    },
  };
}

/**
 * Creates a session-scoped `@exact/oauth` web host adapter.
 */
export function createOAuthSession(context = {}) {
  const cryptoObj = context?.crypto ?? globalThis.crypto;
  const subtle = context?.subtle ?? cryptoObj?.subtle;
  const fetchFn = context?.fetch ?? globalThis.fetch ?? null;
  const grants = parseGrants(context?.grants);
  const transport = context?.transport ?? createDefaultBrowserTransport(context, grants);
  const setTimer = context?.setTimeout ?? globalThis.setTimeout;
  const clearTimer = context?.clearTimeout ?? globalThis.clearTimeout;
  const timeoutMs = Number((context?.config ?? context ?? {}).timeoutMs ?? 300_000);

  let destroyed = false;
  let issuer = null;
  let accessToken = null;
  let refreshToken = null;
  let idToken = null;
  let loginId = null;
  let rotationEpoch = 0;
  let authEpoch = 0;
  let nextFlightId = 0;
  let activeRefreshFlightId = null;
  let inFlightRefresh = null;
  let activeSignIn = null;
  let activeEndSession = null;
  // The attempt whose `transport.signIn` is pending, so `cancelActive` can tell the transport.
  let transportAttempt = null;

  function ensureAlive() {
    if (destroyed) {
      throw makeError("SESSION_DESTROYED", `${PACKAGE_ID} session is destroyed`);
    }
  }

  function abortAttempt(attempt, reason) {
    const inTransport = transportAttempt === attempt;
    if (inTransport) {
      transportAttempt = null;
    }
    attempt.abort(reason);
    if (inTransport) {
      transport.cancel?.(reason);
    }
  }

  return {
    packageId: PACKAGE_ID,
    sliceName: SLICE_NAME,

    /**
     * The adapter mints `state` and the PKCE verifier itself; a caller cannot supply either.
     * One sign-in at a time: a second call is refused with `Busy` before it touches
     * `authEpoch`, so it cannot fence the first. Starting a sign-in advances `authEpoch`, which
     * supersedes any in-flight refresh, and the result commits only if no later signOut or
     * destroy advanced it again, and only if the attempt was not aborted. The attempt is
     * cancellable, and its timeout armed, from its first line: cancel, signOut, destroy or the
     * timeout during the PKCE digest opens no popup and frees the slot.
     */
    async signIn({ issuer: issuerUrl } = {}) {
      ensureAlive();
      if (activeSignIn !== null) {
        throw makeError("Busy", "an OAuth sign-in is already pending");
      }
      const attempt = new AbortController();
      activeSignIn = attempt;
      let timerId = null;
      if (typeof setTimer === "function" && timeoutMs > 0) {
        timerId = setTimer(
          () => abortAttempt(attempt, makeError("Cancelled", "OAuth sign-in timed out")),
          timeoutMs
        );
      }
      try {
        authEpoch += 1;
        const capturedEpoch = authEpoch;
        inFlightRefresh = null;
        activeRefreshFlightId = null;
        const verifier = generateRandomToken(cryptoObj);
        const reqState = generateRandomToken(cryptoObj);
        const challenge = await untilAborted(pkceS256Challenge(verifier, subtle), attempt.signal);
        if (attempt.signal.aborted) throw attempt.signal.reason;
        ensureAlive();
        transportAttempt = attempt;
        const outcome = await untilAborted(
          Promise.resolve(
            transport.signIn({
              issuer: issuerUrl,
              codeChallenge: challenge,
              codeVerifier: verifier,
              state: reqState,
              signal: attempt.signal,
            })
          ),
          attempt.signal
        );
        ensureAlive();
        if (authEpoch !== capturedEpoch) {
          throw makeError("AuthEpochStale", "signIn superseded by signOut or a newer signIn");
        }
        // An abort that landed after the transport resolved still refuses the tokens.
        if (attempt.signal.aborted) throw attempt.signal.reason;
        if (
          typeof outcome?.returnedState !== "string" ||
          !constantTimeEqual(outcome.returnedState, reqState)
        ) {
          throw makeError("StateMismatch", "returned OAuth state missing or did not match request state");
        }
        // A refresh admitted while this sign-in was pending used the previous token: fence it.
        authEpoch += 1;
        inFlightRefresh = null;
        activeRefreshFlightId = null;
        issuer = issuerUrl;
        accessToken = outcome.accessToken ?? null;
        refreshToken = outcome.refreshToken ?? null;
        idToken = outcome.idToken ?? null;
        loginId = generateRandomToken(cryptoObj);
        rotationEpoch += 1;
        return {
          accessToken: outcome.accessToken,
          expiresAtSecs: outcome.expiresAtSecs,
        };
      } finally {
        if (timerId !== null) clearTimer?.(timerId);
        if (transportAttempt === attempt) transportAttempt = null;
        if (activeSignIn === attempt) activeSignIn = null;
      }
    },

    /** Coalesces concurrent refresh calls onto a single rotating token exchange fenced by `authEpoch`. */
    async refresh() {
      ensureAlive();
      if (inFlightRefresh) {
        return inFlightRefresh;
      }
      if (!issuer || !refreshToken) {
        throw makeError("NoRefreshToken", "no refresh token stored in session");
      }
      const activeIssuer = issuer;
      const activeRefresh = refreshToken;
      const capturedEpoch = authEpoch;
      nextFlightId += 1;
      const flightId = nextFlightId;
      activeRefreshFlightId = flightId;

      const flight = (async () => {
        try {
          const outcome = await transport.refresh({
            issuer: activeIssuer,
            refreshToken: activeRefresh,
          });
          ensureAlive();
          if (authEpoch !== capturedEpoch || activeRefreshFlightId !== flightId) {
            throw makeError("AuthEpochStale", "refresh superseded by signOut or new signIn");
          }
          if (outcome.accessToken) {
            accessToken = outcome.accessToken;
          }
          if (outcome.refreshToken) {
            refreshToken = outcome.refreshToken;
          }
          if (outcome.idToken) {
            idToken = outcome.idToken;
          }
          rotationEpoch += 1;
          return {
            accessToken: outcome.accessToken,
            expiresAtSecs: outcome.expiresAtSecs,
          };
        } finally {
          if (activeRefreshFlightId === flightId) {
            inFlightRefresh = null;
            activeRefreshFlightId = null;
          }
        }
      })();
      inFlightRefresh = flight;
      return flight;
    },

    async signOut(options = {}) {
      ensureAlive();
      authEpoch += 1;
      const superseded = makeError("AuthEpochStale", "signIn superseded by signOut");
      activeSignIn?.abort(superseded);
      transport.cancel?.(superseded);
      const currentIssuer = issuer;
      const currentToken = refreshToken;
      const currentIdToken = idToken;
      accessToken = null;
      refreshToken = null;
      idToken = null;
      loginId = null;
      inFlightRefresh = null;
      activeRefreshFlightId = null;
      if (currentIssuer && currentToken && typeof transport.revoke === "function") {
        await transport.revoke({ issuer: currentIssuer, token: currentToken });
      }
      if (options?.endSession === true) {
        if (typeof transport.endSession !== "function") {
          return { ok: true, endSession: false, code: "end_session" };
        }
        const logoutState = generateRandomToken(cryptoObj);
        const endSessionAttempt = new AbortController();
        activeEndSession = endSessionAttempt;
        let endTimerId = null;
        if (typeof setTimer === "function" && timeoutMs > 0) {
          endTimerId = setTimer(
            () => endSessionAttempt.abort(makeError("Cancelled", "OAuth endSession timed out")),
            timeoutMs
          );
        }
        let outcome;
        try {
          outcome = await transport.endSession({
            issuer: currentIssuer,
            idTokenHint: currentIdToken,
            state: logoutState,
            postLogoutRedirectUri: options.postLogoutRedirectUri,
            signal: endSessionAttempt.signal,
          });
        } finally {
          if (endTimerId !== null) clearTimer?.(endTimerId);
          if (activeEndSession === endSessionAttempt) activeEndSession = null;
        }
        const completed = outcome?.completed !== false;
        return {
          ok: true,
          endSession: completed,
          code: completed ? "" : outcome?.code || "end_session",
        };
      }
    },

    /**
     * Sends an authenticated request carrying the current login's bearer token and retries ONCE on
     * HTTP 401 after refreshing ONLY when the same `loginId` is still active. If the session signed
     * out or another account signed in before the 401 arrived (or while refreshing), refuses with
     * `signed_out` or `session_changed` and never sends the new account's bearer token.
     */
    async authorizedFetch(rawUrl, init = {}) {
      ensureAlive();
      if (typeof fetchFn !== "function") {
        throw makeError("Unavailable", "fetch transport is unavailable");
      }
      const validatedUrl = assertFetchGranted(rawUrl, grants.fetch, "authorized fetch URL");
      if (!accessToken || !loginId) {
        throw makeError("signed_out", "cannot send authorized request while signed out");
      }
      const capturedLogin = loginId;
      const capturedToken = accessToken;
      const withAuth = (token) => {
        const headers = {};
        if (init?.headers) {
          if (typeof Headers === "function" && init.headers instanceof Headers) {
            for (const [k, v] of init.headers.entries()) {
              headers[k] = v;
            }
          } else if (Array.isArray(init.headers)) {
            for (const entry of init.headers) {
              if (Array.isArray(entry) && entry.length >= 2) {
                headers[String(entry[0])] = String(entry[1]);
              }
            }
          } else if (typeof init.headers.forEach === "function") {
            init.headers.forEach((v, k) => {
              headers[String(k)] = String(v);
            });
          } else {
            Object.assign(headers, init.headers);
          }
        }
        for (const key of Object.keys(headers)) {
          if (key.toLowerCase() === "authorization") {
            delete headers[key];
          }
        }
        headers.Authorization = `Bearer ${token}`;
        return fetchFn(validatedUrl, { ...init, headers, redirect: "error" });
      };
      const first = await withAuth(capturedToken);
      if (first?.status !== 401) {
        return first;
      }
      ensureAlive();
      if (loginId === null) {
        throw makeError("signed_out", "session signed out before 401 retry");
      }
      if (loginId !== capturedLogin) {
        throw makeError("session_changed", "account changed before 401 retry");
      }
      let nextToken;
      if (accessToken && accessToken !== capturedToken) {
        nextToken = accessToken;
      } else {
        const refreshed = await this.refresh();
        ensureAlive();
        if (loginId === null) {
          throw makeError("signed_out", "session signed out during 401 refresh");
        }
        if (loginId !== capturedLogin) {
          throw makeError("session_changed", "account changed during 401 refresh");
        }
        nextToken = refreshed.accessToken;
      }
      return withAuth(nextToken);
    },

    getLoginId() {
      return loginId;
    },

    getRotationEpoch() {
      return rotationEpoch;
    },

    getAuthEpoch() {
      return authEpoch;
    },

    /**
     * Cancels a pending sign-in at any stage; its promise rejects with `Cancelled`. Once the
     * attempt has reached the transport, the transport is told too, so its own pending
     * operation ends.
     */
    cancelActive() {
      if (activeSignIn !== null) {
        abortAttempt(activeSignIn, makeError("Cancelled", "OAuth sign-in cancelled"));
        return true;
      }
      return transport.cancel?.() ?? false;
    },

    destroy() {
      if (destroyed) return;
      destroyed = true;
      authEpoch += 1;
      const gone = makeError("SESSION_DESTROYED", `${PACKAGE_ID} session is destroyed`);
      activeSignIn?.abort(gone);
      activeEndSession?.abort(gone);
      transport.cancel?.(gone);
      issuer = null;
      accessToken = null;
      refreshToken = null;
      idToken = null;
      loginId = null;
      inFlightRefresh = null;
      activeRefreshFlightId = null;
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
  return createOAuthSession(context);
}
