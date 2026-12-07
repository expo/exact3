# Browser delivery startup never settles if its Web Lock request rejects

**Status:** Open  
**Systems:** Web delivery startup and release pinning  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Lost wakeups and stalled pumps · Swallowed errors · Asymmetric pairs  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified in Chrome with a rejecting lock manager and a successful bootstrap fetch.

Give `bootBrowserDelivery` a valid configuration response and a lock manager whose lease request rejects before its grant callback. Chrome reported an unhandled `InvalidStateError`. The public boot promise was still pending when observed 120 ms later. Its caller's rejection handler received nothing.

At lines 1304–1311 the outer promise resolves only in the grant callback and the promise returned by `locks.request` is discarded. No other code can settle that wait after a rejection. The per-tab pin in `sessionWatch` at lines 1241–1247 uses the same construction. The default bootstrap attaches its error handler to the outer promise. [Web delivery](../web/src/delivery.js)

Propagate a failed acquisition to the waiter and keep the lifetime of a successfully held lock separate from the acquisition result. Exercise a rejected boot lease and a rejected per-tab pin alongside the existing unavailable-lock case.
