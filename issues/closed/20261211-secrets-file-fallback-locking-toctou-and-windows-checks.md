# `secrets`: `JournaledFileFallback` lacks cross-process locking and atomic writes, `OAuthFileStore::try_flight` skips pinning/cleanup, and Windows store truncates lengths and misclassifies UTF-8 errors

**Status:** Closed
**Resolution:** Hardened `JournaledFileFallback` (`secrets/src/desktop.rs`) with cross-process `flock`, fd-anchored `openat`/`O_NOFOLLOW` operations, atomic `0600` temp+`fsync`+rename slot writes, and `0700` directory creation; hardened `OAuthFileStore::try_flight` (`secrets/src/file/oauth.rs`) with pinned `Directory` parent/leaf verification and cleanup of unlocked superseded `.flight-*.r<rev>~` files; validated Windows credential blob length bounds (`CRED_MAX_CREDENTIAL_BLOB_SIZE` and `u32::try_from`) and mapped non-UTF-8 reads to `SecretError::InvalidData` in `secrets/src/windows.rs`, with regression tests in `secrets/src/desktop_tests.rs` and `secrets/src/file/tests.rs`.
**Systems:** secrets (`secrets/src/desktop.rs`, `secrets/src/file/oauth.rs`, `secrets/src/windows.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (halfway failure, TOCTOU, resource leaks, numeric narrowing)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Three persistence hardening gaps exist across desktop, OAuth file, and Windows secret backends:

1. **`JournaledFileFallback` (`secrets/src/desktop.rs:162-292,372-430`):** Synchronizes only with an in-process `Mutex` (no `flock` across processes); `write_private_synced` opens slot files with `.truncate(true)` in place instead of temp+fsync+rename, and `.mode(0o600)` has no effect on pre-existing files; `read_journal` performs `refuse_symlink` followed by `fs::read_to_string` (symlink TOCTOU); `ensure_private_dir` creates directories under umask before path-based `set_permissions`.
2. **`OAuthFileStore::try_flight` (`secrets/src/file/oauth.rs:247-261`):** Opens `.flight-<name>~` directly by path without `Directory` fd pinning, `check_credential_parent`, or `uid`/`nlink`/`0600`/regular-file/`O_NONBLOCK` verification (unlike `lease_until` at lines 87-184), and never deletes superseded `.flight-<binding>.r<rev>~` files, leaking them unboundedly across logins.
3. **Windows credential store (`secrets/src/windows.rs:92,118`):** Casts `blob.len() as u32` without checking `u32::try_from` or `CRED_MAX_CREDENTIAL_BLOB_SIZE`, and `read_typed` maps invalid UTF-8 to `SecretError::Io` instead of `SecretError::InvalidData`, preventing `AuthError::CorruptSession` classification.

### Reachable trigger
Run concurrent processes against `JournaledFileFallback` or interrupt a write mid-truncation; repeatedly sign in through `OAuthFileStore::try_flight`; write an oversized blob or read corrupt non-UTF-8 bytes in `secrets/src/windows.rs`.

### Actual vs. expected
- **Actual:** Cross-process corruption or truncated slots on crash, symlink TOCTOU, unbounded `.flight-*` file accumulation, silent Windows length truncation, and misclassified corrupt-session errors.
- **Expected:** Add `flock` and atomic temp+fsync+rename with fd-anchored checks in `JournaledFileFallback`; pin and clean up `.flight-*` files in `OAuthFileStore`; validate Windows blob length bounds and map invalid UTF-8 to `SecretError::InvalidData`.
