# `web/src/auth.js` permanently fences peer tabs if a signing-out tab closes, and retries `accountAsk()` infinitely on `CommitRefused`

**Status:** Closed
**Resolution:** Updated `web/src/auth.js` to track `accountPendingLeaves` as a `Map` of tab IDs to 15 s TTL expiry timers (cleared on completion, sign-in confirmation, or non-persisted `pagehide`, and reconciling via `accountAsk()` when the last stale leave expires) and capped `CommitRefused` retries in `accountCommit` at 3 attempts with exponential backoff (resetting on accepted commits and cancelling pending retry timers on `pagehide`). Updated `auth-false`/`auth-true` digests in `web/tests/fixtures/mount-entry-main.sha256`. Verified by `cargo test -p exact-static-web --test llp1184_web_p2 p2_auth_js_expires_stale_leave_fence_and_caps_commit_refused_retries`, `bun test web/tests/web-audit-teardown-alloc.test.mjs`, and `cargo test -p exact-static-web --test source_state`.
**Systems:** web (`web/src/auth.js`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (halfway failure, mid-flight teardown, unbounded retry)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`web/src/auth.js` contains two multi-tab and refusal-handling defects:

1. **Permanent cross-tab fence (`web/src/auth.js:99-108`, specifically `:102-103`):** `accountPendingLeaves.add(data.tab)` records a peer tab beginning sign-out, with no timeout, heartbeat, or clear path if that tab closes or crashes before sending its completion broadcast. While `accountPendingLeaves` remains non-empty, peer tabs ignore future broadcasts from every other tab forever.
2. **Uncapped infinite fetch loop (`web/src/auth.js:75-81`, specifically `:78`):** When `accountCommit` receives `CommitRefused`, it immediately calls `accountAsk()` again with zero backoff and no retry cap.

### Reachable trigger
1. Open two tabs of an authenticated web app, initiate sign-out in tab 1, and close or crash tab 1 before sign-out finishes; then sign in or out in tab 2.
2. Return a server account snapshot that triggers `CommitRefused` during `accountCommit`.

### Actual vs. expected
- **Actual:** Peer tabs remain fenced indefinitely and drop all subsequent cross-tab auth broadcasts; a persistent `CommitRefused` spins in an unbounded network fetch loop.
- **Expected:** Bound or expire `accountPendingLeaves` entries (and reconcile against server state) so a crashed tab cannot permanently fence live tabs, and cap/backoff `CommitRefused` retries in `accountCommit`.
