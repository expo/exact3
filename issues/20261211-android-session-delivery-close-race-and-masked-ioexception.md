# `android/session` `ExactDelivery.close()` is non-atomic on a thread-safe handle and `stageBlobStream()` masks primary `IOException`

**Status:** Open
**Systems:** android/session (`java/dev/exact/core/ExactDelivery.java`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (check-then-act; halfway failure and unwinding)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`ExactDelivery.java` has two concurrency and error-handling bugs:

1. **Non-atomic `close()` (`ExactDelivery.java:211-218`):** `ExactDelivery` is documented thread-safe (`SharedShell`), yet `close()` performs a non-atomic read and write on `volatile long handle` (`L213-214`). Two concurrent `close()` calls can both observe the same non-zero `raw` handle and call `nativeDestroy(raw)`, throwing `IllegalArgumentException` on the second call and violating `AutoCloseable` idempotency.
2. **Primary `IOException` masked in `stageBlobStream()` (`ExactDelivery.java:172-187`):** `stageBlobStream` uses manual `try { ... } finally { out.close(); }` instead of try-with-resources, so an `IOException` thrown by `out.close()` (for example `ENOSPC` or `EIO`) replaces and discards the primary oversize or stream-read `IOException`.

### Reachable trigger
1. Call `ExactDelivery.close()` concurrently from two threads, or hit an input read/size error in `stageBlobStream()` when the destination filesystem is full so `out.close()` also throws.

### Actual vs. expected
- **Actual:** Concurrent `close()` double-destroys the handle and throws `IllegalArgumentException`; `out.close()` errors replace the root-cause `IOException`.
- **Expected:** Use `AtomicLong.getAndSet(0L)` (or `synchronized`) in `close()`, and use Java try-with-resources in `stageBlobStream()` so close exceptions are attached as suppressed exceptions.
