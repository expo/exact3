# `observeSduiSurfaces` leaks immortal `subscribeRemotePush` reconnect loops when unmounted during async mount

**Status:** Open
**Systems:** web (`web/src/sdui/surface-host.mjs`, `apps/sdui-demo/web/demo-client.mjs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (mid-flight teardown, resource leaks)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `web/src/sdui/surface-host.mjs:651-672` (exercised by `apps/sdui-demo/web/demo-client.mjs:36-98`), `observeSduiSurfaces` stores an `entry` in `mounts` with `entry.cleanup = null` while `fn(host, entry)` awaits `mountRemoteSurface(...)`. If the surface unmounts before `fn` resolves, `sync()` runs `entry.cleanup?.()` (a no-op because `cleanup` is still `null`) and removes `key` from `mounts`. When `fn` subsequently resolves, it assigns `entry.cleanup = () => ctrl.cancel()` on the orphaned entry and never invokes it.

### Reachable trigger
Navigate away from a page hosting an SDUI surface while `mountRemoteSurface(...)` is still awaiting its initial response, so `observeSduiSurfaces`'s `sync()` unmounts the surface before the mount promise settles.

### Actual vs. expected
- **Actual:** `ctrl.cancel()` is never called, leaking an immortal `subscribeRemotePush` reconnect loop in the background.
- **Expected:** Mark the mount entry cancelled on unmount and immediately invoke the returned cleanup callback if the async mount completes after cancellation.
