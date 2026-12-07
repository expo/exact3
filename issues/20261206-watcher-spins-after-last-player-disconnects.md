# A watcher keeps stepping forever after the last player leaves

**Status:** Open  
**Systems:** Game rollback watchers  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1183.008.006 M5  
**Reviewed revision:** `027b6d105` (general review)

Start a two-player watcher, deliver `PeerDropped` for both slots, then call `step_watcher()`. A hostless Drift probe entered that call and was still running when the 350 ms watchdog stopped it. With one active slot and no pending input the same loop has an immediate break condition.

At lines 219–243 of [`step_watcher`](../game/net/src/session.rs), the readiness test uses `all` over the active slots. With zero slots the result stays true at every frontier. The code advances an empty frame, and `try_confirm` returns early at line 377 because there is no smallest confirmed peer tick. A disconnected room can occupy the host thread and keep advancing an unobserved world.

Return an idle or ended result when the active set becomes empty. Test a watcher before and after the final disconnect and require a bounded return with an unchanged frontier on subsequent calls.
