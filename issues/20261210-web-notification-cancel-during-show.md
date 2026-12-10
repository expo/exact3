# A cancelled web reminder reappears when notification delivery finishes

**Open · P2 · notifications**

Reviewed at `c8fd61b7eb`. LLP 1184 covers mid-flight cancellation and the second call.

**Verification** Ran the web adapter with a deferred service-worker acknowledgement.

Schedule a one-shot reminder named `reminder` with a 1 ms delay. Let its timer fire and hold the promise returned by `showNotification`. At this point `cancelLocal("reminder")` returned `true` and `scheduledIds()` was empty. Fulfilling the promise put `reminder` back in `scheduledIds()` and issued no close to the service worker.

While delivery is pending, cancellation sees a `pending-timer` entry. After the await, delivery checks only session destruction and unconditionally publishes the reminder again. Track the identity of the current scheduling operation across the await. Cover cancellation and same-ID replacement with the older promise completing last. [Delivery acknowledgement](../modules/packages/notifications/web/notifications.mjs#L163) · [Cancellation](../modules/packages/notifications/web/notifications.mjs#L215)
