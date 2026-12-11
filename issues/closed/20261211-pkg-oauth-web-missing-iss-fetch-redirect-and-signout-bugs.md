# `@exact/oauth` Web skips `iss` and `authorizationEndpoint` checks, allows `authorizedFetch` redirects, drops `Headers`, and native `sign_out_with` leaves tokens live on revoke error

**Status:** Closed
**Systems:** modules/packages (`modules/packages/oauth/web/oauth.mjs`, `modules/packages/oauth/src/native.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Enforced HTTPS/loopback and `net.fetch` grant checks on Web `authorizationEndpoint`, verified RFC 9207 callback `iss` and `id_token` `iss`/`aud`/`exp` claims, enforced `redirect: "error"` and `Headers`/tuple normalization in `authorizedFetch`, hardened `endSession` callback/state checks and abort-signal teardown, and ensured native `OAuthNativeHost::sign_out_with` always clears local tokens even when remote revocation fails.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, halfway failure, mid-flight teardown), LLP 1172.008.000 §3.3, LLP 1209.003 D1

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Five security and lifecycle defects affect `@exact/oauth` across Web and Rust native hosts:

1. **Ungranted plain-HTTP `authorizationEndpoint` (`web/oauth.mjs:301-304`, verified by running):** `signIn` verifies `tokenEndpoint` against `grants.fetch` but never runs `assertFetchGranted` or an HTTPS/loopback check on `authorizationEndpoint`.
2. **Missing RFC 9207 `iss` and `id_token` validation (`web/oauth.mjs:321-340`, verified by running):** `runSignIn` never verifies the callback `iss` parameter against `issuer` (permitting mix-up attacks) and never validates `id_token` `iss`/`aud`/`exp`.
3. **`authorizedFetch` follows 3xx redirects and drops `Headers` (`web/oauth.mjs:713-723`, verified by running):** Omits `redirect: "error"` (unlike `postForm` at line 238), allowing 3xx redirects off a granted origin, and spreads `{ ...(init?.headers ?? {}) }`, dropping all entries when `init.headers` is a `Headers` instance or tuple array.
4. **`endSession` / `signOut` validation & listener leak (`web/oauth.mjs:456-466,687-692`, verified by reading):** `endSession` skips `callbackMatchesGrant` and accepts missing `state` (`returnedStates.length === 0`); `signOut({ endSession: true })` passes no `signal`, so `destroy()` leaks the `message` listener and `BroadcastChannel`.
5. **Native revocation failure leaves tokens live (`src/native.rs:676-690`, verified by reading):** `OAuthNativeHost::sign_out_with` clears `login_id` and bumps `auth_epoch`, but if `revoke_token` returns `Err`, it never calls `complete_revocation`, leaving local access and refresh tokens live in `self.client.tokens`.

### Reachable trigger
1. Call Web `signIn` with `authorizationEndpoint: "http://ungranted.example/auth"` or return `?iss=https://attacker.example` on the callback.
2. Call `authorizedFetch` with `new Headers({ "X-Custom": "1" })` or against an endpoint returning a 302 redirect.
3. Call `signOut({ endSession: true })` followed by `destroy()`, or trigger an `Err` from `revoke_token` inside `OAuthNativeHost::sign_out_with`.

### Actual vs. expected
- **Actual:** Ungranted HTTP authorization endpoints open; mismatched callback `iss` is accepted; `authorizedFetch` passes `redirect: undefined` and drops `Headers` instances; `endSession` leaks listeners; failed native remote revoke retains local tokens.
- **Expected:** Enforce HTTPS/loopback and grant checks on `authorizationEndpoint`; verify RFC 9207 `iss` and `id_token` claims; set `redirect: "error"` and normalize `Headers`/tuples in `authorizedFetch`; enforce `callbackMatchesGrant`, `state`, and abort signals in `endSession`; clear local tokens even when remote revocation fails.
