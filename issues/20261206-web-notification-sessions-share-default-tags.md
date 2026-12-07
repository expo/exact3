# Destroying one web notification session can close another session's reminders

**Status:** Open  
**Systems:** Web notifications and the browser module host  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184, LLP 1209.003  
**Lenses:** Wrong scope · Under-keyed caches and unstable identity · Unsaid, inherited and explicit defaults  
**Reviewed revision:** `38ce9d9fe` (LLP 1184 pass)  
**Verification:** Ran two instances of the production extension entry point with the default identity and a shared service-worker registration double.

Mount the extension twice with the same worker registration, schedule `alpha` from the first instance and `bravo` from the second, then destroy the first. The worker initially listed `exact.0.1.alpha` and `exact.0.1.bravo`. Destroy closed both. With the default Notification constructor path, two mounts scheduling the same local ID also supplied the identical platform tag.

The production entry point defaults every mount to session 0, generation 1 at lines 247–255. The browser host supplies a package configuration serialized at build time. The worker cleanup at lines 212–224 closes every notification with the matching prefix. The isolation test supplies distinct session IDs by hand. [Notification adapter](../modules/packages/notifications/web/notifications.mjs) · [Module host](../host/web-js/modules.js) · [Configuration assembly](../host/web-js/build.mjs) · [Isolation test](../modules/packages/notifications/web/notifications.test.mjs)

Give each live mount an identity that distinguishes its notification tags across tabs sharing a registration. Test concurrent production entry points with both identical and distinct local IDs, including teardown of either mount.
