# iOS `ChromeBarCache` grows unboundedly and `ObjectIdentifier` reuse hides navigation bar buttons on pushed routes

**Status:** Closed
**Resolution:** Stored weak `UIViewController` references alongside `ChromeBarSignature` in `ChromeBarCache`, pruned dead/unmounted controllers and bar items in `applyNavigationChrome`, and explicitly assigned `leftItemsSupplementBackButton = !sig.leading.isEmpty` (and `false` when chrome clears).
**Systems:** apple/swift (`Chrome.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (unbounded growth; pointer/identity reuse; incomplete reset)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `apple/swift/Chrome.swift:20-40, 106-206`, `ChromeBarCache.signatures` (keyed by `ObjectIdentifier(controller)`) and `itemsByNode` (strongly retaining `UIBarButtonItem`s) never prune entries when `UIViewController`s are popped. When a newly pushed `UIViewController` allocates at a recycled heap address matching a previously popped controller's `ObjectIdentifier` and bar signature, line `161` hits the cache and skips setting `leftBarButtonItems` and `rightBarButtonItems`. Additionally, `leftItemsSupplementBackButton` is never reset to `false`.

### Reachable trigger
1. Push and pop routes repeatedly in any iOS `NAV_CHROME` app until a new `UIViewController` reuses a prior controller's address with the same chrome signature (or remove left chrome items after `leftItemsSupplementBackButton` was set `true`).

### Actual vs. expected
- **Actual:** `ChromeBarCache` retains popped `UIBarButtonItem`s indefinitely, newly pushed routes at recycled controller addresses render blank navigation bars, and `leftItemsSupplementBackButton` remains stuck `true`.
- **Expected:** Prune `signatures` and `itemsByNode` against currently mounted controllers/nodes (or store the signature on the controller / weak-keyed table) and reset `leftItemsSupplementBackButton = false` when no left chrome items apply.
