# Native format-2 store panics in `layout_slot_bytes` on crash-recovery reopen with overflow run-file list

**Status:** Closed
**Systems:** store (`store/file-host/src/native/volume.rs`, `store/file-host/src/native/heads.rs`, `store/file-host/src/native/open.rs`, `store/web/src/native/mod.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Hydrated `v.head_resolution.layout` in `Volume::load` (`store/file-host/src/native/volume.rs`) by reusing `v.layout.list` when the head's overflow root and count match or reading overflow pages via `list_past_slot`, and guarded unhydrated overflow layouts in `layout_slot_bytes` (`store/web/src/native/mod.rs`); added regression tests in `store/web/tests/native_parts/layout.rs` and `store/file-host/src/native/explore_tests/readers_tests/head_sync_tests/r4_tests/host_edges.rs`.
**Severity:** P1
**Related:** LLP 1184 (halfway failure and crash recovery, asymmetric pairs, two sources of truth), LLP 1172.026.004.002.003 §3, LLP 1172.026.004.002.000 §2.6

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

During crash-recovery reopen of a native format-2 store whose run-file list overflows `SLOT_FILES` (136 run files), `Volume::load` (`store/file-host/src/native/volume.rs:257-266`) hydrates `v.layout` via `list_past_slot` (`volume.rs:248`), but at `volume.rs:259` decodes `v.head_resolution.layout` via `head_layout(...)` (`layout_at`) without hydrating `list.levels` or `files`. This leaves `layout.files.len() == K` while `layout.list.count == M > K`. When `settle_open` (`store/file-host/src/native/open.rs:190`) invokes `self.resolve_heads()` -> `sync_and_witness` -> `put_head(..., Some(&class.layout))` (`heads.rs:68-86,105-124`) -> `layout_slot_bytes(..., &class.layout)` (`store/web/src/native/mod.rs:286-291,310-319,357-395,554-556`), `fits(layout)` computes `layout.files.len().checked_sub(overflow)` -> `None` whenever `K < M` and panics.

### Reachable trigger
1. Grow a native format-2 store past `SLOT_FILES` (136 run files) so its run-file list overflows (`layout.list.root = Some(...)`, `layout.list.count = M > K` inline entries, e.g., `K = 70`, `M = 100`).
2. Crash or cut power after `sync_and_witness` (`heads.rs:95-96`) writes and barriers a synced head `H`, before its trailing unsynced witness head reaches disk.
3. Reopen the store via `NativeDirectory::open` or `NativeDirectory::open_next`.

### Actual vs. expected
- **Actual:** Reopen panics at `store/web/src/native/mod.rs:291` (`the slot holds the layout's inline files`), rendering the store unopenable.
- **Expected:** Hydrate `v.head_resolution.layout` consistently (or encode the resolved head without assuming unhydrated inline files match `list.count`) so crash recovery cleanly restates the head and opens the store.
