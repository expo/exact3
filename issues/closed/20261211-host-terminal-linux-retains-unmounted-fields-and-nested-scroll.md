# `host/terminal` and `host/linux` retain unmounted field text forever (`is_none_or`) and miscalculate nested `reveal`/`scroll_node_into_view` offsets

**Status:** Closed
**Systems:** host/linux (`src/host.rs`), host/terminal (`src/host.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Changed field retention predicates in both hosts from `is_none_or` to `is_some_and`, pruned `self.scroll` for unmounted nodes in `host/linux/src/host.rs`, and subtracted each inner scroller's applied offset while walking ancestor scrollers in `Host::reveal` (`host/linux`) and `Host::scroll_node_into_view` (`host/terminal`). Added regression tests in both crates.
**Severity:** P2
**Related:** LLP 1184 (unbounded growth; incomplete reset; units and coordinates)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Both `host/linux/src/host.rs` and `host/terminal/src/host.rs` share two bugs:

1. **Inverted predicate retains unmounted field values forever (`host/linux/src/host.rs:374-375`, `host/terminal/src/host.rs:456-461`):** Both hosts execute `self.typed.retain(|id, _| held.get(id).is_none_or(|m| m.value.is_none()))`. When a field unmounts, `held.get(id)` is `None`, so `is_none_or` evaluates to `true` and retains every unmounted field's typed string (including password inputs) for the lifetime of the session. In `host/linux`, `self.scroll` is also never pruned on unmount.
2. **Wrong offsets for nested scrollers (`host/linux/src/host.rs:800-820`, `host/terminal/src/host.rs:636-676`):** `Host::reveal` and `scroll_node_into_view` compute `top = window_frame(target).1` once and never adjust `top` by inner scroller offsets (`top -= self.offset(scroller)`) while walking up to enclosing scrollers, scrolling outer scrollers to the wrong un-scrolled offset.

### Reachable trigger
1. Type text into a password or text field, unmount the route/field, and inspect `self.typed` (and `self.scroll` on Linux).
2. Place a focusable target inside an inner scrollable container nested inside an outer scrollable container, scroll the inner container, and focus or call `scrollIntoView` on the target.

### Actual vs. expected
- **Actual:** Unmounted field text (including passwords) leaks permanently in `self.typed`, and revealing a target inside nested scrollers scrolls the outer scroller to the wrong offset.
- **Expected:** Use `held.get(id).is_some_and(|m| m.value.is_none())` (and prune `self.scroll` on unmount in `host/linux`), and subtract each inner scroller's applied offset as `reveal` / `scroll_node_into_view` walks up ancestor scrollers.
