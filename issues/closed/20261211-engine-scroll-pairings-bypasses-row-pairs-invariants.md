# `CoreEngine` structural `scroll_pairings` bypasses `exact_scene::row_pairs`, pairing non-list children and mismatched archetypes

**Status:** Closed
**Resolution:** Removed the bypass `scroll_pairings` computation from `engine/core-engine/src/publication/structure.rs`, routed all native and incremental row pairing in `engine/core-engine/src/publish.rs` through the single audited `exact_scene::row_pairs::collect_from_revision` collector restricted to active virtualized list parents, and excluded `Kind::Video`, `Kind::Canvas`, and `Kind::WebView` alongside `Kind::Field` in `scene/src/row_pairs.rs`.
**Systems:** Core engine publication and scene row pairing (`engine/core-engine/src/publication/structure.rs`, `engine/core-engine/src/publish.rs`, `scene/src/row_pairs.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Two sources of truth, Recycled reuse), LLP 1251.000, LLP 1042

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, reproduced under both `exact_native=false` and `exact_native=true`).

`scroll_pairings` in `engine/core-engine/src/publication/structure.rs:673-762` computes structural `replaces` independently of `exact_scene::row_pairs::collect_from_revision`. In `engine/core-engine/src/publish.rs:145-149, 212, 309-337, 392-420`, `direct_native_fast` and `structural_replaces` populate `rev.replaces` first and `publish.rs:322` only calls `attach_row_pairs` when `rev.replaces.is_empty()` (and skips it when `list_parents` is empty). Furthermore, `structure.rs:691-695` omits `Kind::Video` (`LLP 1042`) from its exclusion list, and lines 750-761 fall back to pairing remaining nodes without checking `Role::Listitem`, `Kind`, `Tier`, or `SHAPE_FLAGS`.

### Reachable trigger
1. **Non-list `ScrollView` pairing (`exact_native=false` and `exact_native=true`):** In an app with `set_row_pairs(Some(RowPairConfig::DEFAULT))` (Apple list apps, and Android unconditionally), swap two conditional children inside a plain `scroll` container (not a virtualized `List` and not `Role::Listitem`), e.g. `column > button` replaced by `column > box`.
2. **Mismatched archetype pairing in virtualized lists (`exact_native=true`):** On a virtualized `List`, swap rows containing `button` with rows containing `box` (same subtree count, different `Kind`/`Tier`/`SHAPE_FLAGS`).

### Actual vs. expected
- **Actual:**
  - In trigger 1, publication emits `replaces=[Replace { node: 8, from: 5 }]` with `from_role=Some(None)`.
  - In trigger 2 under `exact_native=true` (all real Apple/Android builds), `walk_native` emits `replaces count=16` pairing `Button` subtrees with `Box` subtrees while `scene/src/row_pairs.rs` is bypassed (under `exact_native=false`, `attach_row_pairs` overwrites it to `0` pairs).
- **Expected:** Route all row pairing through the single audited `exact_scene::row_pairs::collect_from_revision` implementation restricted to active virtualized `list_parents`, enforcing `Role::Listitem`, `ShapeNode` (`kind`, `tier`, `SHAPE_FLAGS`), and `Kind::Field`/`Video`/`Canvas`/`WebView` guards uniformly.
