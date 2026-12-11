# `host/terminal` authored `inert=true` erases descendant visuals, keeps leaf controls clickable, and allows modal Tab focus

**Status:** Closed
**Systems:** host/terminal (`src/paint.rs`, `src/host.rs`, `src/reload.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Switched visual/surface/row visibility checks (`paint_node`, `document_rows`, `collect_mounted_surfaces`) to `snapshot.navigation_covered(id)` and enforced `!snapshot.inert(id)` uniformly for hit targets in `paint_node` and focus collection in `collect_focusable` both inside and outside modals. Added regression coverage in `host/terminal/tests/regressions.rs`.
**Severity:** P1
**Related:** LLP 1184 (UI modality disagreement; incomplete walks)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`host/terminal` conflates `snapshot.inert(id)` with `snapshot.navigation_covered(id)` and skips `inert` checks in hit-testing and modal focus collection:

1. **Erased children of `inert=true` containers (`paint.rs:240-245`):** `paint_node` returns early when `ctx.snapshot.inert(node_id) && item.node.flags & AUTHOREDINERT == 0`. Descendants of `<column inert=true>` inherit `snapshot.inert(child) == true` with `AUTHOREDINERT == 0`, so every child inside an `inert=true` container is erased from rendering.
2. **Mouse-focusable `inert=true` leaves (`paint.rs:353-361`):** `<button inert=true>` passes line `240` because it has `AUTHOREDINERT`, and line `359` pushes it into `out.hits` without checking `!ctx.snapshot.inert(node_id)`, allowing mouse clicks to focus it even though `CoreEngine` drops presses.
3. **Keyboard-focusable `inert=true` inside modals (`host.rs:908`):** `collect_focusable` checks `if !in_modal && self.snapshot.inert(node)`, skipping the `inert` filter inside modals so `Tab` focuses `inert=true` controls inside open modals.
4. **Wrong predicate for visibility/surfaces (`host.rs:762`, `reload.rs:266`):** `document_rows` and `collect_mounted_surfaces` check `snapshot.inert(nid)` instead of `snapshot.navigation_covered(nid)`.

### Reachable trigger
1. Render `<column inert=true><button>Go</button></column>`, click `<button inert=true>`, or press `Tab` inside an open modal containing an `inert=true` control.

### Actual vs. expected
- **Actual:** Children of `inert=true` containers disappear visually, leaf `inert=true` controls accept mouse focus, and `inert=true` controls inside modals remain Tab-focusable.
- **Expected:** Use `snapshot.navigation_covered(id)` for visual visibility and mounted surfaces, and enforce `!snapshot.inert(id)` uniformly for hit targets and focus collection inside and outside modals (matching `host/linux/src/paint.rs:148, 189`).
