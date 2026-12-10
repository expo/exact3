# Web monthly reminders fire immediately and repeat within milliseconds

**Open · P1 · notifications**

Reviewed at `c8fd61b7eb`. LLP 1184 covers units, clocks and cross-host drift.

**Verification** Ran the notifications module in headless Chromium with a recording service-worker double.

Schedule a one-shot and a repeating reminder with `delayMs: 2592000000` (30 days). In a 150 ms browser window the service worker received the one-shot once and the repeating reminder four times before teardown. Neither reminder was due. A monthly repeating reminder can keep presenting notifications within a single page visit.

The adapter passes a positive delay directly to `setTimeout` or `setInterval`. Both browser APIs take a signed 32-bit delay. Track an absolute due time and schedule representable waits, retaining cancellation and the interval between deliveries. Cover both forms just above the browser timer maximum. [Scheduling and timer selection](../modules/packages/notifications/web/notifications.mjs#L197)
