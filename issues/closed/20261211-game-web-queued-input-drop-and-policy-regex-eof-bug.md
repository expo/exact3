# `game/web` drops remaining queued inputs on recoverable refusal; `game/dev/policy.mjs` `\Z` regex fails to strip EOF `[dev-dependencies]`

**Status:** Closed
**Systems:** game (`game/web/src/lib.rs`, `game/dev/policy.mjs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Re-queued unprocessed remaining items in `Session::flush_queued` and `Session::live_placed` (`game/web/src/lib.rs`) before returning a recoverable `Refusal`, and replaced invalid JS `\Z` with `$(?![\s\S])` in `game/dev/policy.mjs`.
**Severity:** P2
**Related:** LLP 1184 (halfway failure and unwinding, platform/language cliff)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

1. **Dropped queued events on refusal (`game/web/src/lib.rs:161-170,429-455`, verified by reading):** `Session::flush_queued` and `Session::live_placed` take `self.queued` into a local iterator via `std::mem::take` and return early via `?` on any recoverable `Refusal` before reaching `self.queued.extend(items)` at line 454. A single refused stamped event (such as non-finite pointer motion) discards all subsequent events in the batch, including `Key(..., false)` releases and `Focus(false)` loss, leaving controls stuck held.
2. **Broken JS `\Z` anchor (`game/dev/policy.mjs:39`, verified by running):** `/^\[(?:dev-dependencies|...)\][\s\S]*?(?=^\[|\Z)/gm` uses PCRE/Rust `\Z`, which in JavaScript RegExp matches literal `'Z'` rather than end-of-string. Any `[dev-dependencies]` section at EOF is never stripped before dependency scanning.

### Reachable trigger
1. Enqueue a non-finite pointer event followed by `Key(..., false)` or `Focus(false)` in `game/web` `Session`, then call `live_placed` / `flush_queued`.
2. Call `scanCargoManifestText` in `game/dev/policy.mjs` on a `Cargo.toml` ending with `[dev-dependencies]\nlibloading = "0.8"\n`.

### Actual vs. expected
- **Actual:** Recoverable refusal discards the rest of `self.queued`, stranding held keys/focus; `scanCargoManifestText` falsely reports `forbidden-dep` on allowed EOF `[dev-dependencies]`.
- **Expected:** Re-queue unprocessed remaining items before returning a recoverable `Refusal` in `game/web/src/lib.rs`, and replace `\Z` with `$(?![\s\S])` (or end-of-string logic) in `game/dev/policy.mjs`.
