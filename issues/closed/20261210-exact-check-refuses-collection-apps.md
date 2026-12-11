# `exact check` refuses `apps/notebook/app.contract` (and any app using `collection`) with `[lower-collection-port]`

**Status:** Closed
**Systems:** `cli/src/ops/check.rs`, `contract/lower`
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Enabled the collection port in `contract::compile_path_warned_with_holes_in` (`contract/cli/src/lowered.rs`) so `exact check` accepts valid `collection` apps including `apps/notebook/app.contract` while keeping non-ported compile entries rejecting `lower-collection-port`.
**Severity:** P2

### Summary
Running `exact check apps/notebook/app.contract` (an in-tree shipping beta reference app using declared `collection notes: Note key id origin:`) fails with:
```
apps/notebook/app.contract:11: [lower-collection-port] no target carries the collection port yet for `notes`
```
Because `exact check` compiles without setting a collection-capable target, any author writing a `collection` app gets a hard error from `exact check` even when the app is completely valid.

### Suggested fix
Enable the collection port (or pass the appropriate target capabilities) when running `exact check` on Contract files so valid `collection` apps pass `exact check`.
