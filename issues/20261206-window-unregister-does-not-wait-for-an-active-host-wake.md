# Window teardown can finish while a host wake callback is still active

**Status:** Open  
**Systems:** Core window registration and Apple host callback lifetime  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1184  
**Lenses:** Cross-boundary lifetime and FFI handles · Thread affinity, locks and CPU/GPU races · Mid-flight cancellation and teardown  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by reading the registration, wake, unregister and callback ownership contracts.

The shared app calls registered wake handlers outside its window-map lock. Closing a window sets an atomic flag, but it does not wait for handlers that already passed the flag check. A host can therefore finish unregistering a session while a callback for that session is still running. This matters for embedders that retire their per-session callback context when the session is freed, as the C API permits.

`WindowWaker::wake` checks `closed` and invokes the callback as two separate operations at lines 39–42. `unregister_window` removes the registration and signals closure at lines 125–131. A retained `Arc` keeps the Rust callback wrapper alive. The styled and unstyled Apple constructors both capture a separately owned host context, whose documented lifetime ends at session teardown. [Window registration](../engine/core-engine/src/app.rs) · [Apple callback contracts](../apple/src/window.rs)

Make the callback's context live through admitted notifications, or provide teardown completion after outstanding notifications have retired. Preserve the current ability for a wake handler to reenter the app without holding the window-map lock. Check the lifetime contract with an ordinary callback that is still doing work during unregister.
