# Static-web resource JSON decode failures silently leave views on `else empty()` with no diagnostic console message

**Status:** Open
**Systems:** web (`sources.rs`, `resource.rs`)
**Author:** audit
**Date:** 2026-12-10
**Severity:** P3
**Related:** LLP 1018

Verification: verified by running.

In `exact --static-web build`, when an HTTP resource endpoint returns HTTP 200 JSON whose runtime payload does not match the declared Contract `type` shape (for example, a nullable JSON field `"badge": null` decoded against a non-optional `badge: string`), `$record` / `$scalar` in `web/src/sources.rs:186` correctly throws fail-closed (`field \`badge\`: expected a string, got null`). The static-web runtime catches that error into `row.failure` and falls back to `else empty()`.

If the app does not explicitly render `failure(res)` in its view, the page silently renders an empty list with **zero** warnings or errors in the browser console (`console.error` / `console.warn` is never called), making schema-vs-API mismatches very slow to diagnose in development and browser testing.

### Reachable trigger
1. Declare a Contract `type Item = { id: string, badge: string }` and `resource page = fetchItems() as shape Item[] else empty()` in a static-web app that does not render `failure(page)`.
2. Serve JSON from `fetchItems()` containing `[{"id": "1", "badge": null}]`.
3. Build with `exact --static-web build` (especially `--development` or standard dev preview) and open the page in a browser.

### Actual vs. expected
- **Actual:** HTTP 200 succeeds in Network devtools, the view stays empty (`else empty()`), and the browser console emits nothing indicating why the payload was discarded (`field \`badge\`: expected a string, got null`).
- **Expected:** Preserve fail-closed rejection and `0 B` overhead in release builds when unused (`P9`), while logging unhandled resource decode/network failures to `console.error` in development builds (or surfacing a `check` warning when a `resource ... else empty()` never observes `failure(res)`).
