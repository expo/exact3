# `exact-fs`: `FsOp::AtomicWriteFile`, `AtomicTarget::write`, and `Staged::publish`/`publish_if` never `fsync` the parent directory after `rename` on Unix

**Status:** Closed
**Systems:** fs (`fs/src/app_fs_create.rs`, `fs/src/app_fs_unix.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added `dir.sync_all()` after `publish` in `fs/src/app_fs_create.rs::atomic_using` (returning early before syncing on publish error so the temp file is unlinked only on rename failure) and added `self.parent.sync_all()` after `self.temp.clear()` in `fs/src/app_fs_unix.rs::Staged::publish_if`, covered by `atomic_write_staged_publish_and_atomic_target_succeed_and_leave_no_temp_files` and `windows_fs_sources_keep_cross_platform_contract`.
**Severity:** P1
**Related:** LLP 1184 (halfway failure and crash recovery, copy-paste drift)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

While sibling paths `fs/src/app_fs_publish.rs:51-53` (`parent.sync_all()`) and `filesystem/src/directory.rs:341-343` (`self.0.sync_all()`) sync the parent directory after `renameat`, two Unix atomic-publish paths omit parent directory `fsync`:

- `fs/src/app_fs_create.rs:20-29` (`atomic_using`, called from `app_fs_unix.rs:680,827,978,1115` and `create_below` at `:89`).
- `fs/src/app_fs_unix.rs:1081-1095` (`Staged::publish_if` / `Staged::publish`).

### Reachable trigger
Call `FsOp::AtomicWriteFile`, `AtomicTarget::write`, or `Staged::publish` / `publish_if` on Unix (ext4, APFS, XFS), and cut power immediately after `Ok(())` returns.

### Actual vs. expected
- **Actual:** Only the temporary file is synced (`file.sync_all()`); the pinned parent directory `dir` / `self.parent` is never synced after `renameat`, so a power loss can lose the renamed directory entry (dropping a newly published file or reverting an overwrite).
- **Expected:** Call `sync_all()` on the pinned parent directory after `renameat` (and in `Staged::publish_if`, execute `self.temp.clear()` before `self.parent.sync_all()` so a failed parent sync does not make `Drop` unlink the renamed temp name).
