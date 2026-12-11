# iOS `DeliveryHost` closes `FileHandle` concurrently on timeout while delegate writes, and `close()` leaves downloads running

**Status:** Closed
**Resolution:** Serialized `FileHandle` writes and closing in `BoundedDeliveryFetcher` under `sinkLock` with `closeSinkLocked()` and added `DeliveryCancelGate` wired to `DeliveryHost.close()`/`deinit` to invalidate active `URLSession`s and halt `fetchAndApply` loops immediately.
**Systems:** apple/delivery (`swift/DeliveryHost.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (mid-flight cancellation and teardown; concurrent fd lifetime), LLP 1172.014 E1, E5, RULES.md P12

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`apple/delivery/swift/DeliveryHost.swift:48-56, 78-84, 129-135, 582-590, 627-641` has two OTA download teardown races:

1. **Concurrent `FileHandle.close()` vs `write()` on timeout (`DeliveryHost.swift:48-56, 78-84, 129-135`):** When an OTA blob download exceeds `timeoutSeconds + 2` while data chunks are still arriving on `opQueue`, `BoundedDeliveryFetcher.download()` catches the timeout and immediately calls `handle.close()` while `URLSession`'s delegate callback on `opQueue` can concurrently run `sink.write(contentsOf: data)`, causing `NSFileHandleOperationException` or writing into a recycled file descriptor.
2. **Uncancelled loop in `DeliveryHost.close()` (`DeliveryHost.swift:582-590, 627-641`):** `DeliveryHost.close()` does not cancel in-flight blob downloads or halt `fetchAndApply` looping over remaining blobs on `fetchQueue`.

### Reachable trigger
1. Stream a slow OTA blob that hits the download timeout while chunks arrive on `opQueue`, or call `DeliveryHost.close()` while `fetchAndApply` is fetching a multi-blob release.

### Actual vs. expected
- **Actual:** Timeout closes the `FileHandle` out from under active delegate writes, and `close()` leaves background blob downloads continuing on `fetchQueue`.
- **Expected:** Serialize `FileHandle` writes and closing under a single lock/queue (and invalidate/cancel the task before closing once the delegate drains), and propagate cancellation from `DeliveryHost.close()` to abort both the active download and the `fetchAndApply` loop.
