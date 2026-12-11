# `game/asset`: `AssetBundle::decode` passes untrusted `rec_count` into `Vec::with_capacity` before bounds-checking

**Status:** Closed
**Systems:** game (`game/asset/src/bundle.rs`, `game/core/src/save/autosave/format.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Checked `rec_count <= (bytes.len() - at) / 12` before preallocating in `AssetBundle::decode` and tightened `RootImage::decode_blob` count checks by minimum entry wire size, with regression test `asset_bundle_decode_refuses_oversized_rec_count_without_allocating` in `game/asset/tests/bundle.rs`.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries, allocation before validation)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `game/asset/src/bundle.rs:152-153`, `AssetBundle::decode` reads an untrusted `u32` `rec_count` and immediately calls `Vec::with_capacity(rec_count as usize)` without checking that `bytes.len() - at` can hold `rec_count` 12-byte records. As a related sibling note, `RootImage::decode_blob` (`game/core/src/save/autosave/format.rs:222-276`) bounds allocations via `Reader::count()` (`<= remaining_bytes`) rather than `remaining / entry_wire_size` (32-48 bytes per item), unlike `save.rs:185` and `page.rs:529`.

### Reachable trigger
Pass a 46-byte `EXASBND1` payload (`EXASBND1` + 1 family with an empty 28-byte `EXAC` catalogue + `rec_count = u32::MAX`) to `AssetBundle::decode(&bytes)`.

### Actual vs. expected
- **Actual:** Attempts to allocate `4,294,967,295 * size_of::<(u64, Vec<u8>)>()` (`137,438,953,440` bytes, ~128 GiB) and aborts with `SIGABRT` (exit 134).
- **Expected:** Check `rec_count <= (bytes.len() - at) / 12` before allocating and return `Err(Refused::Short)` on truncated inputs (and tighten `RootImage::decode_blob` preallocation by entry wire size).
