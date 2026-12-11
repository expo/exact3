# `exact-stream.mjs` writes `_coldLog` on `<exact-slot>` but reads it from descendant `[data-exact-island]`, dropping early edits

**Status:** Closed
**Resolution:** Updated `web/src/sdui/exact-stream.mjs` to fall back from `el._coldLog` to `el.closest?.("exact-slot")?._coldLog` when mounting `[data-exact-island]` elements while staying within the 512 B Brotli cap. Verified by `cargo test -p exact-static-web --test llp1184_web_p2 p2_sdui_exact_stream_replays_slot_cold_log_to_descendant_island` and `cargo test -p exact-static-web --lib sdui::stream`.
**Systems:** web (`web/src/sdui/exact-stream.mjs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (two sources of truth, dropped plumbing)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `web/src/sdui/exact-stream.mjs:8-20`, early user input events recorded before streaming completes are stored on the `<exact-slot>` element (`slot._log` / `_coldLog`), but hydration reads `el._coldLog` from a descendant `[data-exact-island]` element where `_coldLog` is never assigned.

### Reachable trigger
Emit a streamed `<template data-exact-swap="...">` containing a descendant `[data-exact-island]` after early user edits were captured on the `<exact-slot>` prior to swap.

### Actual vs. expected
- **Actual:** `el._coldLog` evaluates to `undefined` on the descendant island element, silently discarding all early edits captured before the stream swap.
- **Expected:** Transfer or look up `_coldLog` from the `<exact-slot>` ancestor (or copy it onto the hydrated island element during swap) so early edits replay reliably.
