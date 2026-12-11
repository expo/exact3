# `@exact/notifications` leaks replaced notifications, loses mid-flight Swift cancellations, and mishandles non-finite or overflowed delays across all three hosts

**Status:** Closed
**Systems:** modules/packages (`modules/packages/notifications/web/notifications.mjs`, `modules/packages/notifications/swift/ExactNotifications.swift`, `modules/packages/notifications/android/ExactNotifications.kt`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Closed replaced service-worker notifications on delayed replacement, cleaned up rejected immediate deliveries, and handled delayed `deliverNow` rejections in Web `notifications.mjs`; added generation fencing against concurrent `cancelLocal` and finite/non-negative delay bounds in Swift `ExactNotifications.swift`; cancelled prior alarms on immediate replacement, validated non-negative and non-overflowing `delayMs`, and added `rwLock.read`/`destroyed` guards to `onActivityCreated` in Android `ExactNotifications.kt`.
**Severity:** P2
**Related:** LLP 1184 (mid-flight cancellation, boundaries, cross-host drift)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

All three host implementations of `@exact/notifications` have notification replacement, mid-flight cancellation, or delay validation defects:

1. **Web (`notifications/web/notifications.mjs:169-181,232-276`, verified by running):** Replacing a shown service-worker notification with a delayed reminder overwrites `active` (`via: "pending-timer"`) without closing the shown SW notification, so `cancelLocal()` leaks it. A rejected immediate `showNotification()` leaves a phantom `"pending-delivery"` entry in `scheduledIds()`, and delayed firing via `void deliverNow(...)` produces unhandled rejections on error.
2. **Swift (`notifications/swift/ExactNotifications.swift:352-409,434-448`, verified by reading):** `cancelLocal(id:)` running while `await targetCenter.add(request)` is in flight does not fence completion, so `add()` re-inserts `scopedId` and leaves the cancelled notification scheduled. Also `delaySeconds: .nan` bypasses `< 60.0` for repeating reminders, and `delaySeconds: .infinity` crashes in `UNTimeIntervalNotificationTrigger` with an uncaught `NSInternalInconsistencyException`.
3. **Android (`notifications/android/ExactNotifications.kt:338-342,437-513`, verified by reading):** Replacing a delayed alarm with an immediate notification for the same `id` does not clear `liveAlarms[tag]` or cancel `scheduledAlarms[tag]`, allowing the stale alarm to fire later and overwrite the immediate notification. Negative `delayMs` is not rejected, `System.currentTimeMillis() + Long.MAX_VALUE` overflows `Long` to fire immediately, and `onActivityCreated` lacks `rwLock.read` / `destroyed` guards.

### Reachable trigger
1. On Web, replace a displayed SW notification with a delayed reminder and call `cancelLocal()`, or reject `showNotification()` and read `scheduledIds()`.
2. On Swift, call `cancelLocal(id:)` while `add(request)` is suspended, or pass `.nan`/`.infinity` as `delaySeconds`.
3. On Android, schedule a delayed alarm for `id`, replace it with an immediate notification for `id`, or pass negative / `Long.MAX_VALUE` `delayMs`.

### Actual vs. expected
- **Actual:** Old SW notifications and Android alarms leak or overwrite newer ones; cancelled Swift reminders survive; rejected immediate Web deliveries leave phantom IDs; non-finite/extreme delays crash or fire immediately.
- **Expected:** Cancel prior delivery state cleanly on replacement across all hosts; fence async `add()` against concurrent `cancelLocal()`/`destroy()`; reject non-finite, negative, or overflowing delays before scheduling.
