# `apple/stamp` `collect_bundled_fonts` checks symlinks only on leaf files, violating `fs_confined` directory confinement

**Status:** Closed
**Resolution:** Updated `collect_bundled_fonts` in `apple/stamp/src/plist.rs` to validate `plan.faces`, `assets/fonts`, and every discovered font path component-wise with `fs_confined::clean_relative` and `fs_confined::join_confined`.
**Systems:** apple/stamp (`src/plist.rs`, `src/fs_confined.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (trust boundaries; asymmetric pairs)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`apple/stamp/src/plist.rs:299-355` (`collect_bundled_fonts`) calls `symlink_metadata` only on leaf entries rather than checking every traversed directory component (unlike `apple/stamp/src/fs_confined.rs:38-61`).

### Reachable trigger
1. Build an iOS app whose `assets` or `assets/<subdir>` is a symlink pointing outside `app_dir` to a directory containing `.ttf` or `.otf` files.

### Actual vs. expected
- **Actual:** `collect_bundled_fonts` follows the directory symlink and emits external font paths into `UIAppFonts`, violating `app_dir` confinement and conflicting with `copy_dir_confined` / `resident::copy_dir`.
- **Expected:** Walk font asset directories using the same component-wise symlink confinement check as `fs_confined.rs:38-61`, rejecting symlinked directories.
