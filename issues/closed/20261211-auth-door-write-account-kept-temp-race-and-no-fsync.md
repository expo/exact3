# `auth/door`: `write_account_kept` uses predictable PID-only temp file, skips `fsync`, and follows symlinks

**Status:** Closed
**Resolution:** Updated `write_account_kept` in `auth/door/src/door.rs` to create unique random per-call temp files with `create_new(true)` (`O_CREAT | O_EXCL`), `O_NOFOLLOW`, and `0600` mode on Unix, `sync_all()` the temp file before atomic rename, and `sync_all()` the parent directory afterward, with regression tests in `auth/door/src/door.rs`.
**Systems:** auth (`auth/door/src/door.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (halfway failure, concurrency races, TOCTOU)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`write_account_kept` (`auth/door/src/door.rs:908-938`) writes to a predictable `kept.<pid>.tmp` filename using `fs::write` (which follows symlinks and performs no `sync_all` on the file or parent directory) and then renames it into place.

### Reachable trigger
Run two `AccountDoor` instances (for example multi-scene in a single process) delivering account responses concurrently for the same account, or power-cut immediately after `write_account_kept` returns.

### Actual vs. expected
- **Actual:** Concurrent callers in the same process overwrite each other's `kept.<pid>.tmp` or fail `rename` with `ENOENT`; a pre-existing symlink at `kept.<pid>.tmp` is followed; without `sync_all` on file and parent directory, crashes can leave corrupt or lost kept-account state.
- **Expected:** Create a unique `O_CREAT | O_EXCL | O_NOFOLLOW` temp file (unique per call, not PID-only), `sync_all()` the file, rename atomically, and `sync_all()` the parent directory.
