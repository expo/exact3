# A rejected Web Lock leaves a visible page waiting for a store it can never acquire

**Status:** Open  
**Systems:** Web store ownership  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Implicit state machines · Swallowed errors · Lost wakeups and stalled pumps  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the owner with a rejecting Web Locks implementation.

Create a visible, focused owner and have its first lock request reject before invoking the grant callback. After the configured retry interval and another focus event, the owner had requested the lock once, started zero workers and delivered zero change notifications. A store call still returned `NotOwner`. A page that stays visible cannot recover on focus after the lock service becomes available again.

`ask` sets `state` to `asking` at lines 103–109. Line 112 consumes every request rejection. Only `none` can request the lock, so subsequent focus events announce a pending request that no longer exists. A hide/show cycle can clear the state, which accounts for the dependence on page visibility. [Web store owner](../store/web-host/owner.mjs)

Distinguish a deliberately aborted old request from failure of the current live request. Release the current request state, report the host failure and allow reacquisition. Exercise an initial rejection followed by a successful grant while the page remains visible.
