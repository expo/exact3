# `route_window.rs` / `route-session.js` leak `BroadcastChannel` and `WindowProxy` entries; `sdui/stream.rs` allows `</template>` breakout

**Status:** Closed
**Resolution:** Updated `web/src/route_window.rs` and `web/src/route-session.js` to close `routeWinBc` and `routeAfBc` on `pagehide` (reopening on BFCache `pageshow` and polling `routeFencePoll()`), pruned closed `WindowProxy` entries from `routeWins` in `routeOpenWindow`, and rejected ASCII case-insensitive `</template` inside `emit_deferred_slot_template` in `web/src/sdui/stream.rs`. Verified by `cargo test -p exact-static-web --test llp1184_web_p2 p2_route_window_and_route_session_close_bc_prune_windows_and_stream_blocks_template_breakout`.
**Systems:** web (`web/src/route_window.rs`, `web/src/route-session.js`, `web/src/sdui/stream.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (resource leaks, escaping and injection)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

1. **Resource leaks (`web/src/route_window.rs:103,107-108`, `web/src/route-session.js:89`):** Standalone `BroadcastChannel` instances (`routeWinBc`, `routeAfBc`) are never closed on `pagehide` (preventing BFCache and leaking channel handles), and `routeWins` retains closed `WindowProxy` references unboundedly.
2. **Template breakout (`web/src/sdui/stream.rs:113-130`):** `emit_deferred_slot_template` checks slot HTML for `<script` but does not reject or escape `</template`, allowing slot content to break out of `<template data-exact-swap>` prematurely.

### Reachable trigger
1. Repeatedly open and close child route windows or navigate away from a routed page (`pagehide`).
2. Stream a deferred SDUI slot whose payload contains `</template>` followed by arbitrary HTML markup.

### Actual vs. expected
- **Actual:** `routeWinBc`/`routeAfBc` stay open across `pagehide`, `routeWins` grows without pruning closed windows, and `</template>` terminates the deferred swap template early.
- **Expected:** Close `routeWinBc`/`routeAfBc` on `pagehide` and prune closed `WindowProxy` entries from `routeWins`; reject or escape `</template` inside `emit_deferred_slot_template`.
