# `@exact/auth-session` loopback callback uses unhardened `serve_one_http`, `bind_unix_socket` has umask/symlink TOCTOU, and hosts drift on duplicate query params

**Status:** Closed
**Systems:** modules/packages (`modules/packages/auth-session/src/lib.rs`, `modules/packages/local-server/src/lib.rs`, `modules/packages/auth-session/web/auth-session.mjs`, `modules/packages/auth-session/swift/ExactAuthSession.swift`, `modules/packages/auth-session/android/ExactAuthSession.kt`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Hardened `local-server` `serve_one_http` with bounded accept/read/write deadlines, complete header reads up to `MAX_HTTP_REQUEST_BYTES`, loopback `Host` validation, and CRLF header refusal; eliminated the Unix socket pre-`chmod` / symlink TOCTOU window via a `0700` staging directory and atomic rename; added constant-time state comparison and uniform rejection of duplicate `state`/`code`/`error` parameters and whitespace-only `state` across Rust, Web, Swift, and Kotlin `@exact/auth-session` adapters.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, cross-host drift, TOCTOU), LLP 1172.008 E9, LLP 1172.008.000 §3.3-3.4

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

1. **Unhardened loopback HTTP handling (`auth-session/src/lib.rs:325-398` -> `local-server/src/lib.rs:406-482`):** Unlike `local-server/src/callback.rs` (`LoopbackOAuthServer`), `serve_one_http` sets no accept/read timeout (allowing a local preconnect socket to hang `accept_loopback_callback` indefinitely), does not validate the `Host` header (DNS rebinding), issues a single `stream.read` (truncating fragmented TCP requests), formats response headers without rejecting CRLF, and compares OAuth `state` with non-constant-time `!=` (`auth-session/src/lib.rs:207`).
2. **Unix socket permissions and symlink TOCTOU (`local-server/src/lib.rs:610-638`):** `bind_unix_socket` creates the socket under the process umask before calling path-based `fs::set_permissions(0o600)` (leaving a world-connectable window and following symlinks).
3. **Duplicate `state`/`code` parameter confusion & whitespace `state`:** `auth-session/src/lib.rs:205-218` lets the last duplicate win, `auth-session.mjs:78-82` lets the first win (and accepts whitespace-only `state: "   "`, verified by running), while `ExactAuthSession.swift:124` and `ExactAuthSession.kt:122` also diverge.

### Reachable trigger
1. Connect to `AuthSessionCore::accept_loopback_callback`'s loopback port without sending bytes (or send a non-loopback `Host` header or fragmented HTTP request).
2. Race a local client connection or symlink swap against `bind_unix_socket`.
3. Send a callback URL containing duplicate `state=` / `code=` parameters or whitespace-only `state`.

### Actual vs. expected
- **Actual:** Callback handler hangs indefinitely on idle connections, ignores `Host`, truncates fragmented reads, exposes a pre-`chmod` Unix socket window, and resolves duplicate `state`/`code` inconsistently across hosts.
- **Expected:** Enforce accept/read timeouts, loopback `Host` checks, complete header reads, CRLF refusal, constant-time `state` comparison, safe Unix socket creation/permissions, and uniform rejection of duplicate or whitespace-only `state`/`code` parameters across all hosts.
