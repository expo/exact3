# `dispatch_terminal_key` and `dismiss_terminal_modal` never reproject `self.url` and `self.view.entries` on router mutation

**Status:** Closed
**Resolution:** Updated `dispatch_terminal_key` and `dismiss_terminal_modal` in `engine/core-engine/src/terminal_companion.rs` to check router slot changes and invoke `routing::reproject`, update `self.view.status.changed(routed)`, and mark `self.view.status.changed(false)` immediately after `close_modal` even if `Cancel` errors.
**Systems:** Core engine terminal companion dispatch (`engine/core-engine/src/terminal_companion.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (Two sources of truth, Dropped plumbing)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, `dispatch_terminal_key` reproduced by running; `dismiss_terminal_modal` verified by reading).

Neither `CoreEngine::dispatch_terminal_key` (`engine/core-engine/src/terminal_companion.rs:251-266`) nor `CoreEngine::dismiss_terminal_modal` (`engine/core-engine/src/terminal_companion.rs:291-308`) checks `changed.contains(&router_slot)` or invokes `routing::reproject(...)` after an action mutates `plan.router` (unlike sibling dispatch paths `engine/core-engine/src/input.rs:817-828` and `engine/core-engine/src/origin_hooks.rs:187-205`). Additionally, in `dismiss_terminal_modal`, if the `Cancel` action errors after `close_modal` mutated `open_modals`, `self.view.status.changed(false)` is skipped.

### Reachable trigger
1. Open a routed terminal/Linux app at `"/"` with a `keydown` handler that runs `nav = push(nav, "/detail")` (or a modal whose `cancel` handler mutates `nav`).
2. Dispatch the key via `dispatch_terminal_key` (or dismiss the modal via `dismiss_terminal_modal`).
3. Query `engine.url()` and `self.view.entries` (or trigger a live reload).

### Actual vs. expected
- **Actual:** After `dispatch_terminal_key` commits `nav = push(nav, "/detail")`, `engine.url()` remains `"/"`, `self.view.entries` is stale, and live reload reopens `"/"`.
- **Expected:** Call `routing::reproject` when `plan.router` changes and update `self.view.status.changed(routed)` (including after `close_modal` when `Cancel` errors), matching `input.rs` and `origin_hooks.rs`.
