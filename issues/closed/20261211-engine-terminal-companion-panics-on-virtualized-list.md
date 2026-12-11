# `extract_terminal_companion` panics with OOB `u32::MAX` node lookup on any virtualized `List`

**Status:** Closed
**Systems:** Core engine terminal companion (`engine/core-engine/src/terminal_companion.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Guarded `self.plan.node(NodesId(site.declaration))` in `extract_terminal_companion` with `site.declaration != exact_core_plan::lists::VIEW` so synthetic virtualized list wrapper and spacer slots no longer panic with an out-of-bounds `u32::MAX` lookup.
**Severity:** P1
**Related:** LLP 1184 (Boundaries, Unguarded sentinel)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Synthetic virtualized row wrapper and spacer slots carry `site.declaration == exact_core_plan::lists::VIEW` (`u32::MAX`). `extract_terminal_companion` (`engine/core-engine/src/terminal_companion.rs:395-407`, specifically line 399) calls `self.plan.node(NodesId(site.declaration))` without guarding against `site.declaration == exact_core_plan::lists::VIEW` (unlike sibling call sites in `stacking.rs:17`, `origin_hooks.rs:412,447`, `input.rs:144`, `submit.rs:134`, and `development/mod.rs:362,831`).

### Reachable trigger
1. Boot a plan containing `list virtualized=true` via `CoreEngine::open_terminal(..., exact_core_link::terminal())` (or `host/linux` `dynamic_images()`).
2. Call `take_revision_with_terminal(None)`.

### Actual vs. expected
- **Actual:** Immediate panic on `NodesId(u32::MAX)` (`validated row id` / index out of bounds).
- **Expected:** Skip `self.plan.node(...)` whenever `site.declaration == exact_core_plan::lists::VIEW` and return the terminal companion normally.
