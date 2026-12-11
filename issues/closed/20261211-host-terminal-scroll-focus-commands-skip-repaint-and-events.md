# `host/terminal` pure `scrollBy`/`scrollIntoView`/`focus` commands skip repaint, and wheel/`Home`/`End` skip `Event::Scroll`

**Status:** Closed
**Systems:** host/terminal (`src/host.rs`, `src/input.rs`, `src/term/unix.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Incremented `self.generation` in `execute_command` / `scroll_node_into_view` whenever pure `focus`, `scrollBy`, or `scrollIntoView` commands change state, and routed `scroll_primary`, `scroll_primary_to`, and wheel handling in `handle_mouse` through shared `apply_scroll_offset` so `Event::Scroll` is posted on all scroll paths. Added regression tests in `host/terminal/tests/regressions.rs`.
**Severity:** P2
**Related:** LLP 1184 (copy-paste drift; two sources of truth)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`host/terminal/src/host.rs` has two scroll and focus synchronization gaps:

1. **Missing `self.generation` bump on pure commands (`host.rs:587-628`, `term/unix.rs:443`):** Actions that only emit `scrollBy` (for example `apps/llp/terminal.contract:166-170` `scrollDown`/`scrollUp`), `scrollIntoView`, or `focus` without mutating state slots produce `Ok(None)` from `take_revision_with_terminal`. `execute_command` updates `self.scroll` or `self.focus` without incrementing `self.generation`, so `run_interactive`'s render key `(host.generation, ...)` matches the previous frame and skips repainting.
2. **Missing `Event::Scroll` on wheel and jump scrolling (`host.rs:1389-1402, 1437-1451`):** `scroll_primary_to` (`Home`/`End`/`g`/`G`) and `handle_mouse` (`WheelUp`/`WheelDown`) mutate `self.scroll` without posting `Event::Scroll` to `CoreEngine` (unlike `scroll_primary` and `host/linux`'s `scroll_to`), starving `scroll=` handlers and virtualized `reachend`.

### Reachable trigger
1. Trigger a pure `scrollBy`, `scrollIntoView`, or `focus` action in an interactive terminal app (`apps/llp`), or scroll to the bottom of a virtualized list with the mouse wheel or `End`/`G`.

### Actual vs. expected
- **Actual:** The screen does not repaint after pure scroll/focus commands until an unrelated event bumps `generation`, and mouse-wheel / `Home` / `End` scrolling never fires `scroll=` or `reachend` handlers.
- **Expected:** Bump `self.generation` whenever `execute_command` changes `self.scroll` or `self.focus`, and post `Event::Scroll` from `scroll_primary_to` and `handle_mouse` wheel events.
