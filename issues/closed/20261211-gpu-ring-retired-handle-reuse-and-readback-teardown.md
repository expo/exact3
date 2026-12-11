# `gpu/ring`: Release `RingDevice` allows reusing retired handle indices, and `#readback` lacks teardown guards and `try/catch` around `unmap()`

**Status:** Closed
**Resolution:** Removed `&& !entry.retired` from the release handle collision check in `gpu/ring/ring.mjs` so retired handle indices cannot be recreated within the same generation, and guarded `#readback` fulfillment, rejection, and `.finally()` `unmap()`/`destroy()` with `!this.#closed && epoch === this.#epoch` and `try/catch` matching `readBuffer`. Verified by `gpu/ring/tests/refusals.test.mjs` and `gpu/ring/tests/upload-fixes.test.mjs`.
**Systems:** gpu (`gpu/ring/ring.mjs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (incomplete reset, copy-paste drift, mid-flight teardown)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Two defects exist in `gpu/ring/ring.mjs`:

1. **Retired handle reuse in release mode (`gpu/ring/ring.mjs:371`, verified by running):** The collision check includes `&& !entry.retired`, permitting a permanently retired handle index to be re-created in the same generation. This violates `gpu/device/src/types.rs:11-16` and `gpu/README.md:25-26` (and diverges from debug `Validation` and native executors).
2. **Unguarded `#readback` (`ReadTexture`) teardown (`gpu/ring/ring.mjs:869-881`, verified by reading):** Unlike sibling `readBuffer` (`ring.mjs:109-121,820`) and `tsReadback` (`ring.mjs:82`), `#readback`'s `mapAsync` fulfillment omits `!this.#closed`, its rejection omits `!this.#closed && epoch === this.#epoch`, and `.finally()` calls bare `buffer.unmap(); buffer.destroy();` without `try/catch`.

### Reachable trigger
1. Submit `CreateBuffer(h(1))` -> `Destroy(Buffer, h(1))` -> `CreateBuffer(h(1))` in the same generation against release `RingDevice`.
2. Close or lose the WebGPU device while a `ReadTexture` (`#readback`) `mapAsync` is pending.

### Actual vs. expected
- **Actual:** Frame 3 (`CreateBuffer(h(1))`) commits instead of refusing; device loss or readback rejection triggers unhandled promise rejections from `buffer.unmap()` or posts stale completions after close.
- **Expected:** Refuse any handle index already used or retired in the current generation, and guard `#readback` fulfillment, rejection, and `.finally()` `unmap()`/`destroy()` matching `readBuffer`.
