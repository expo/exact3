# `CoreEngine::find_active_back_guard` descends into covered background routes in `outlet_slot`

**Status:** Closed
**Resolution:** Updated `CoreEngine::find_active_back_guard` in `engine/core-engine/src/dialogs.rs` to resolve the pre-revision outlet via `entry_slot`'s nearest enclosing `NavigationBack` ancestor, respect ancestor `PropId::Inert` (with modal escape), and never descend into sibling `NavigationKey` route entries.
**Systems:** Core engine dialog and navigation back handling (`engine/core-engine/src/dialogs.rs`, `engine/core-engine/src/publication.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (UI modality disagreement, Two sources of truth), LLP 1212 D3

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`CoreEngine::find_active_back_guard` (`engine/core-engine/src/dialogs.rs:163-245`) searches `[entry_slot, outlet_slot]` (line 216) without stopping at covered sibling `NavigationKey` entries. By contrast, `entry_back_guarded` (`engine/core-engine/src/publication.rs:1367-1411`) searches only `entry_slot`. In addition, `find_active_back_guard` does not check `PropId::Inert` on ancestors above `entry_slot`, and its pre-revision fallback (`dialogs.rs:179-205`) picks the first `NavigationBack` node in arena order rather than `entry_slot`'s enclosing outlet.

### Reachable trigger
1. Open a routed app with `<main navigationBack="back">` where route `/` has `button id="back" press=guardHome` and pushed route `/detail` has no `id="back"` button.
2. Navigate to `/detail`.
3. Dispatch `Event::Back`.

### Actual vs. expected
- **Actual:** The published `/detail` entry correctly reports `back_guarded == false`, yet `Event::Back` falls through into `outlet_slot`, descends into the covered `/` route entry, and fires `guardHome` (`url` stays `"/detail"`, `homeGuardRan = 1`) instead of popping to `"/"`.
- **Expected:** Never descend into covered sibling `NavigationKey` entries, resolve `outlet_slot` as `entry_slot`'s nearest ancestor carrying `NavigationBack`, respect ancestor `PropId::Inert`, and keep `Event::Back` guard dispatch aligned with `entry_back_guarded`.
