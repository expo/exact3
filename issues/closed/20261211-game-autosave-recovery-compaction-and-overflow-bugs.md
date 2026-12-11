# `game/core/save/autosave`: Uncertain-commit recovery Frankensteins roots, compaction commits broken roots over both slots, and `assemble_column_spans` overflows `u32`

**Status:** Closed
**Systems:** game (`game/core/src/save/autosave.rs`, `game/core/src/save/autosave/assemble.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Recorded `baseline_root: Option<(u64, u64)>` on `AutosaveDelta` and refused incremental commits whose baseline disagrees with the recovered root (`StaleHistory`), returned `AutosaveError::Corrupt` from `compact_sparse_blobs` on missing referenced delta blobs instead of writing broken roots, and used checked `u32` arithmetic with alternate-slot fallback in `assemble_column_spans` / `assemble_autosave`, with regression tests in `game/core/src/save/autosave/assemble.rs` and `game/core/tests/autosave_019.rs`.
**Severity:** P1
**Related:** LLP 1184 (halfway failure and unwinding, two sources of truth, swallowed errors, numeric overflow)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Three durable-storage integrity and crash-recovery defects exist in `game/core/src/save/autosave/`:

1. **Silent Frankensteined root on uncertain recovery (`autosave.rs:529-536`, verified by running):** After `CommitButError` sets `self.uncertain = true`, `commit()` calls `recover_from_store(store)?` and then checks only `if !delta.full_baseline && self.current_root.is_none()`, failing to check whether recovery loaded a different/newer root than `delta`'s baseline (contrary to the comment at lines 531-532). Committing an incremental `delta` with `ResourceUpdate::Unchanged` (or unmodified page spans) splices the newer root's resource/page into the older delta's tick and `world_hash`.
2. **Broken-root commit destroying both alternating slots (`autosave.rs:731-733,749-751`, verified by running):** When a referenced older delta blob is missing (`Ok(None)`), `compact_sparse_blobs` executes `continue` instead of returning `Err(AutosaveError::Corrupt(...))`, writes a higher-generation root still referencing the missing blob, and after two commits overwrites both alternating root slots so `assemble_autosave` fails with `Err(NoCommittedRoot)`.
3. **Release-mode `u32` overflow panic (`autosave/assemble.rs:28-29`, verified by reading):** `*prev_start + *prev_len == start` and `*prev_len += len` are unchecked `u32` additions on untrusted run headers under `overflow-checks = true` (`game/Cargo.toml:89`), panicking instead of returning `Err(AutosaveError::Corrupt(...))` and falling back to the alternate root slot.

### Reachable trigger
1. Induce `CommitButError` on a commit setting `ResA = 2`, then commit an older incremental delta `d_old` (`ResA = 1`, `Unchanged`) and reload via `assemble_autosave` + `Sim::load`.
2. Delete an older referenced delta blob (`slot2-d-0000000000000001`), run two `commit()` calls, then call `assemble_autosave`.
3. Decode a crafted autosave root containing overflowing `u32` column span start/length values.

### Actual vs. expected
- **Actual:** (1) `commit` succeeds and reloads `ResA = 2` with mismatched world hash (`5175063602386830056` vs `8839363674900370591`); (2) both commits return `Ok(...)` while corrupting both root slots so `assemble_autosave` returns `Err(NoCommittedRoot)`; (3) `assemble_column_spans` panics instead of falling back to the intact alternate slot.
- **Expected:** Refuse incremental commits whose baseline does not match the recovered root; fail compaction loudly with `AutosaveError::Corrupt` on missing blobs without overwriting healthy slots; use checked `u32` arithmetic in `assemble_column_spans`.
