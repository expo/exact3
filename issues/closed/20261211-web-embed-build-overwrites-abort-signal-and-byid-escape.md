# `embed_build.rs` `__on` overwrites caller-supplied `AbortSignal` and `__byId` fails to escape backslashes

**Status:** Closed
**Resolution:** Added `__sig(opt.signal)` in `web/src/embed_build.rs` (using `AbortSignal.any` with a dual-listener `AbortController` fallback) so `__on` detaches listeners when either the caller's `opt.signal` or `routeEmbedAc.signal` aborts, and updated `__byId` to escape backslashes before double quotes. Verified by `cargo test -p exact-static-web --test llp1184_web_p2 p2_embed_build_combines_abort_signal_and_escapes_backslash_in_by_id`.
**Systems:** web (`web/src/embed_build.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (mid-flight teardown, resource leaks, escaping)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `web/src/embed_build.rs:314,326-327`:

1. `__on` registers event listeners with `{...opt, signal: routeEmbedAc.signal}`, silently overwriting any caller-supplied `opt.signal` (such as `STARTUP_BOUNDARY`).
2. `__byId` builds an attribute/ID selector without escaping `\`, allowing IDs containing backslashes to fail lookup or corrupt the selector.

### Reachable trigger
Build with `--embed` and register a `window` listener passing `{ signal }` (including the built-in `STARTUP_BOUNDARY` listener), then abort the caller's `AbortController` before `destroy()`; or query an embedded element whose ID contains `\`.

### Actual vs. expected
- **Actual:** Aborting the caller's `AbortSignal` does not remove the `window` listener, leaking it until embed `destroy()`; `__byId` fails on backslash-containing IDs.
- **Expected:** Combine `opt.signal` and `routeEmbedAc.signal` (e.g., via `AbortSignal.any` or dual abort forwarding) so either signal detaches the listener, and escape `\` (or use `CSS.escape`) in `__byId`.
