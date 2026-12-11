# `tx_lazy` replaces the wrong `routeAddress()` call in `route-session.js`, breaking `stamp()` and unpinning `routeOpen()`

**Status:** Closed
**Resolution:** Updated `web/src/tx_lazy.rs` (`build_wrap_payload`) and `web/src/tx_wake.rs` to pin `routeURL(routeAddress(),true)` -> `routeURL(initUrl,true)` and `find_nav_init_span`'s `nav` initializer specifically instead of blindly replacing the first `routeAddress()` occurrence in `stamp()`. Verified by `cargo test -p exact-static-web --test llp1184_web_p1 p1_tx_lazy_pins_route_open_without_corrupting_stamp`.
**Systems:** web (`web/src/tx_lazy.rs`, `web/src/route-session.js`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (fragile string rewrite, dropped plumbing), LLP 1177.022, LLP 1172.011

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `web/src/tx_lazy.rs:288-292`, `.replacen("routeAddress()", "initUrl", 1)` intends to pin `routeOpen()`'s initial URL lookup at `web/src/route-session.js:118` (`routeURL(routeAddress(), true)`). Because `routeAddress()` first appears earlier at `web/src/route-session.js:104` inside `stamp()`, `.replacen(..., 1)` rewrites `stamp()` instead and leaves `routeOpen()` untouched.

### Reachable trigger
Build a release single-session routed app wrapped by `tx_lazy` (`>= 24 KiB` inline script, `coldPatch=true`) with a `render=request` route so `defer_nav_eligible == false` (not using `cold_nav_core`), and inspect the emitted `route-session.js` block or navigate away from the landing URL after a pre-wake link click.

### Actual vs. expected
- **Actual:** Emitted `stamp()` contains `else if(routeTop()[2]!==initUrl)return;`, while `routeURL(routeAddress(),true)` remains unreplaced. Pre-wake Navigation API link clicks boot at the wrong URL, and once the user navigates off the landing route, every non-URL `stamp(false)` returns early and drops `history.state` updates.
- **Expected:** Pin `routeOpen()` specifically (e.g., via an explicit placeholder token or exact target expression) while leaving `stamp()` reading the live `routeAddress()`.
