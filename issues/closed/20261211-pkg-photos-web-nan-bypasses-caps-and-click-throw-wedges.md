# `@exact/photos` Web lets `NaN` bypass the 64-file cap and `file.size` bounds, and wedges permanently if `input.click()` throws

**Status:** Closed
**Systems:** modules/packages (`modules/packages/photos/web/photos.mjs`, `modules/packages/photos/src/lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Guarded `file.size`, `maxBytesPerItem`, and `maxCount` with `Number.isFinite` and `Number.isInteger` checks in Web `photos.mjs`, and wrapped `input.click()` in `try/catch` to detach listeners and clear `pending` on throw.
**Severity:** P1
**Related:** LLP 1184 (boundaries, NaN comparisons, halfway failure), LLP 1172.008 E2/E3, P13

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `modules/packages/photos/web/photos.mjs:41-43,65,82-101,125`:

1. Numeric comparisons against `MAX_SCHEMA_SELECTION` (64, per `photos/src/lib.rs:263`) and `file.size` bounds do not guard with `Number.isFinite(...)` / `Number.isInteger(...)`, so `NaN` comparisons evaluate to `false` and bypass both caps.
2. A synchronous throw from `input.click()` leaves the busy/in-flight picker guard set without cleanup, permanently wedging the session.

### Reachable trigger
1. Call `validatePickedFile({ type: "image/jpeg", size: NaN })` or `createPhotosSession({ maxCount: NaN })` and pick 100 files.
2. Trigger a synchronous exception from `input.click()` during a pick call, then attempt a subsequent pick on the same session.

### Actual vs. expected
- **Actual:** `size: NaN` is accepted; `maxCount: NaN` returns all 100 picked items (exceeding the schema's 64-item cap); a synchronous throw in `click()` wedges every subsequent call with `"picker-sheet busy"`.
- **Expected:** Validate finiteness and integer bounds before comparing against schema limits, and wrap `input.click()` in `try/catch` (or reset picker state on throw) so the session recovers cleanly.
