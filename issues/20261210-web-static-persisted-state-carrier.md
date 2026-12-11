# Static-web builds refuse `state ... persist` instead of persisting scalar root settings in browser storage

**Status:** Open
**Systems:** web/ (sources, active, bindings)
**Author:** audit
**Date:** 2026-12-10
**Severity:** P2
**Related:** LLP 1116 (D5), LLP 1240.006 (D3)

Verification: verified by running.

At `7d3744c2`, `exact --static-web build` refuses any app whose root component declares a persisted scalar setting (`state darkMode = false persist`) with `web.static-required`:

- `web/src/sources.rs:723-728`: `state(...)` returns `source persisted state needs a session persistence carrier; remove persist`.
- Similar guards reject `slot.persist` in `web/src/active.rs:416`, `web/src/bindings.rs:55`, `web/src/binding-stops.rs:142`, `web/src/lowering.rs:341`, and `web/src/control/admission.rs:498`.

Meanwhile, `web/src/web_keep.rs` already injects a compact, opt-in `localStorage` runtime (`0 B` when unused under `P9`) for `keep` resources.

### Reachable trigger
1. Declare a root persisted boolean or string setting in a static-web app:
   `state darkMode = false persist`
2. Run `exact --static-web build <app> --out dist`.

### Actual vs. expected
- **Actual:** Compilation refuses with `web.static-required` (`source persisted state needs a session persistence carrier; remove persist`). Apps that drop `persist` to compile lose theme and preference state across browser reloads.
- **Expected:** Under `P9` (zero bytes when no slot sets `persist`), static-web builds should hydrate and persist admitted scalar/option/list root `persist` slots (`contract/types/src/persist.rs`) via fail-closed browser `localStorage` decoding matching `LLP 1116 D5`, keeping non-persisted publications unchanged.
