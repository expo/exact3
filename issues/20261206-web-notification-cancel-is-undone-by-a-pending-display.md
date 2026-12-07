# A cancelled reminder reappears when the service worker finishes displaying it

**Status:** Open  
**Systems:** Web notifications  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184, LLP 1209.003  
**Lenses:** Mid-flight cancellation and teardown · Out of order  
**Reviewed revision:** `38ce9d9fe` (LLP 1184 pass)  
**Verification:** Ran the web adapter with a service-worker registration whose display completion could be held and released.

Schedule a one-shot reminder with a one-millisecond delay. Once its timer has fired and the worker has received `showNotification`, cancel the reminder while the display promise is pending. `cancelLocal` returned `true` and the session listed zero reminders. Resolving the display promise put the same ID back in `scheduledIds()` and left its notification visible.

The timer leaves a pending entry at lines 163–174. Cancel removes that entry at lines 180–191. When the display completes, lines 127–133 check whether the whole session was destroyed and then reinstall the reminder. The existing service-worker test covers destruction in that interval. [Web adapter](../modules/packages/notifications/web/notifications.mjs) · [Notification tests](../modules/packages/notifications/web/notifications.test.mjs)

Track the operation currently entitled to display each reminder ID. Exercise cancellation during display and replacement with the same ID, checking both the session's state and the platform notification after the outstanding operations settle.
