# `TerminalLayoutDriver` drops `set_intrinsic_size`, `set_text_runs`, and `flush_sync` overrides

**Status:** Closed
**Resolution:** Forwarded `set_text_runs`, `set_intrinsic_size`, and `flush_sync` to `self.0` in `TerminalLayoutDriver` (`engine/core-layout/src/terminal.rs`).
**Systems:** Core layout terminal driver (`engine/core-layout/src/terminal.rs`, `engine/core/src/layout_seam/driver.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Dropped plumbing)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, `textarea rows=6` reproduced by running; `set_text_runs` and `flush_sync` verified by reading).

`TerminalLayoutDriver` (`engine/core-layout/src/terminal.rs:161-245`) does not implement `set_intrinsic_size`, `set_text_runs`, or `flush_sync`, silently inheriting the no-op `Ok(())` trait defaults in `engine/core/src/layout_seam/driver.rs:163-178` instead of forwarding them to `self.0`.

### Reachable trigger
1. Open a terminal app containing `<textarea aria-label="Notes" rows=6>` or a multi-run `<text>` paragraph via `CoreEngine::open_terminal(..., exact_core_link::terminal())`.
2. Lay out the scene and inspect the textarea height or multi-run text layout.

### Actual vs. expected
- **Actual:** `<textarea rows=6>` lays out at height `19.203125` (ignoring `rows=6` and collapsing to the 2-row fallback), compared to `57.609375` (3x taller) under the normal layout driver; multi-run text drops all runs, and `flush_sync` is a no-op.
- **Expected:** Forward `set_intrinsic_size`, `set_text_runs`, and `flush_sync` to `self.0` in `TerminalLayoutDriver`.
