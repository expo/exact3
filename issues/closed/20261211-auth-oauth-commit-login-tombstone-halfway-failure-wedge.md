# `auth/oauth`: Halfway failure in `commit_login` after writing tombstone wedges `AuthSessionController`

**Status:** Closed
**Resolution:** Updated `AuthSessionController::commit_login` and `retry_unlock` in `auth/oauth/src/session.rs` to arm `self.fence = Some(Fence::Record)` whenever staging `access_key`, `refresh_key`, or the final `SESSION` commit fails after writing a first-login tombstone, and to reconcile pending tombstone cleanup in `retry_unlock()`, preventing controller wedging while preserving durable recovery semantics; added regression tests in `auth/oauth/tests/session/storage_regressions.rs`.
**Systems:** auth (`auth/oauth/src/session.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (halfway failure and unwinding, implicit state machines)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `auth/oauth/src/session.rs:408-430,571-588,691-725`, during a fresh sign-in `commit_login` writes `Tombstone { rev: k+1, cleanup: [0] }` to `SESSION` (lines 693-697), setting `self.stored = Some(SignedOut(tombstone))` and `*write_attempted = true`. If writing `access_key` or `refresh_key` immediately after fails transiently (such as `Locked` or `StorageBusy`), `self.pending` is dropped (losing the redeemed tokens) while both `self.load_error` and `self.fence` remain `None`.

### Reachable trigger
Execute a fresh sign-in through `AuthSessionController::commit_login` where the `SESSION` tombstone write succeeds and the subsequent `access_key` or `refresh_key` secret write returns a transient `Locked` or `StorageBusy` error; then call `retry_unlock()` or `begin_sign_in()`.

### Actual vs. expected
- **Actual:** `retry_unlock()` is a no-op (because `load_error` and `fence` are `None`), and `begin_sign_in()` fails with `CredentialCleanup` until the caller explicitly runs `load_initial()` or `sign_out()`.
- **Expected:** Preserve recovery state (or reconcile/clear the tombstone cleanup fence cleanly) so `retry_unlock()` or a subsequent `begin_sign_in()` can recover without wedging the controller.
