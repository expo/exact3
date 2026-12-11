# `@exact/sign-in` skips JWT `nonce` verification on Apple Swift and Android, returns mutable email on Android, and fails open in Web Apple credential state

**Status:** Closed
**Systems:** modules/packages (`modules/packages/sign-in/swift/ExactSignIn.swift`, `modules/packages/sign-in/android/ExactSignIn.kt`, `modules/packages/sign-in/web/apple.mjs`, `modules/packages/sign-in/swift/ExactSignInGoogle.swift`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added compact-JWS decoding and constant-time JWT `nonce` claim verification to Apple Swift `ExactSignIn.swift` and Android `ExactSignIn.kt`, returned immutable JWT `sub` as `userId` on Android, changed Web `apple.mjs` `getAppleCredentialState` to track authorized users and fail closed to `not-found`, and hardened iOS `ExactSignInGoogle.swift` with an ephemeral non-redirecting `URLSession`, duplicate query rejection, and non-empty JWS segment validation.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, cross-host drift, fail-open defaults), LLP 1172.008.000 §3.3

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`@exact/sign-in` drifts from its contract (`modules/packages/sign-in/src/lib.rs:152,164-171,306,366`) across three hosts:

1. **Missing JWT `nonce` check on Apple Swift and Android (`ExactSignIn.swift:186-191,300-331`, `ExactSignIn.kt:109,157-164`, verified by reading):** Both hash `args.nonce` when constructing the OS request but never decode or verify `claims["nonce"]` on the returned `identityToken` JWT (unlike siblings `web/apple.mjs:154-160`, `web/google.mjs:220-226`, and `ExactSignInGoogle.swift:125-150,247-250`).
2. **Mutable email returned as `userId` on Android (`ExactSignIn.kt:163`, verified by reading):** Returns `googleCred.id` (the user's mutable email address) instead of the JWT's immutable `sub` claim.
3. **Web Apple fail-open credential state (`web/apple.mjs:179-185`, verified by running):** `getAppleCredentialState({ userId: "never-signed-in" })` returns `"authorized"` instead of `"not-found"`.
4. **iOS Google token exchange hardening (`ExactSignInGoogle.swift:409-427,529`, verified by reading):** Uses `URLSession.shared` (following 3xx redirects with shared cookies on token POST), accepts duplicate query parameters, and accepts `.payload.` with empty JWS header/signature segments.

### Reachable trigger
1. Complete Sign in with Apple on Swift or Google Sign-In on Android with a replayed or mismatched-nonce `identityToken`, or inspect `userId` returned by `ExactSignIn.kt`.
2. Call `getAppleCredentialState({ userId: "never-signed-in" })` in `modules/packages/sign-in/web/apple.mjs`.

### Actual vs. expected
- **Actual:** Mismatched JWT nonces are accepted on Swift Apple and Android Google; Android returns mutable email instead of `sub`; Web `getAppleCredentialState` fails open to `"authorized"`; iOS Google token POST follows redirects with shared cookies.
- **Expected:** Decode and verify `nonce` against the expected hash/value on Swift and Android (`NonceMismatch` on mismatch), return immutable `sub` on Android, fail closed to `"not-found"` in `web/apple.mjs`, and harden `ExactSignInGoogle.swift`'s `URLSession`, query parsing, and JWS structure checks.
