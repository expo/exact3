# `exact-fs` fails to compile on Windows due to four cross-platform drift bugs

**Status:** Closed
**Systems:** fs (`fs/Cargo.toml`, `fs/src/fs.rs`, `fs/src/windows_fs.rs`, `fs/src/fs_known_windows.rs`, `fs/src/app_fs_windows.rs`, `fs/src/windows_directory.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Aligned `windows_fs::run_native` to accept the 6-argument `fs::dispatch` signature including `_locks`, fixed `fs_known_windows.rs` to import `fs_roots::KnownFolder`, replaced Unix-only `libc::O_*` open flags in all Windows modules with platform-independent `OPEN_*` bitflags in `windows_directory.rs`, enabled `Win32_System_WindowsProgramming` in `fs/Cargo.toml` for `DRIVE_*` constants, added `AppDirectories::snapshot` and `AppDirectories::publish_file` on Windows (and `publish_file` on the fallback), and switched `reach`'s known-folder symlink identity check to `fstatat` on the pinned parent fd; covered by `windows_fs_sources_keep_cross_platform_contract`.
**Severity:** P1
**Related:** LLP 1184 (feature-flag and platform seams, copy-paste drift), LLP 1198 D2

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Four cross-platform drift errors prevent `exact-fs` from compiling on `#[cfg(windows)]` targets:

1. **Arity mismatch:** `fs/src/fs.rs:925` passes 6 arguments (`ctx.grants, ctx.locks, op, path, destination, data`) to `crate::windows_fs::run_native` (`fs/src/windows_fs.rs:246-252`), which accepts 5 arguments (omitting `locks`).
2. **Broken import path:** `fs/src/fs_known_windows.rs:3` imports `super::fs::KnownFolder`, but `KnownFolder` is defined in `fs/src/fs_roots.rs:18` (and re-exported at `fs/src/lib.rs:37`), not `fs/src/fs.rs`.
3. **Missing `libc` dependency on Windows:** `fs/Cargo.toml:14-15` declares `libc = "0.2"` strictly under `[target.'cfg(unix)'.dependencies]`, yet `app_fs_windows.rs:95-98,195,240,390`, `windows_directory.rs:454-479,629`, `windows_fs.rs:149-171`, and `fs_known_windows.rs:56,104` reference `libc::O_*`.
4. **Missing `AppDirectories` methods:** `fs/src/app_fs_windows.rs` omits `AppDirectories::snapshot` (present in Unix `app_fs_unix.rs:324` and fallback `app_fs.rs:41`) and `AppDirectories::publish_file` (`app_fs_publish.rs:8`).

### Reachable trigger
Compile `exact-fs` for any `#[cfg(windows)]` target triple.

### Actual vs. expected
- **Actual:** Hard compilation failure across four Windows-only modules.
- **Expected:** `exact-fs` compiles cleanly on Windows with matching `run_native` arity, valid `KnownFolder` import, platform-appropriate open flags (without Unix-only `libc`), and full `AppDirectories` method parity per LLP 1198 D2.
