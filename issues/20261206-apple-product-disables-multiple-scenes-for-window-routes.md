# Published iPad apps disable multiple scenes even when their routes request new windows

**Status:** Open  
**Systems:** Apple app packaging and scene activation  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1184  
**Lenses:** Dropped plumbing · Feature-flag and link-unit seams · Back doors  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by reading the generated product manifest, scene delegate and window-intent consumer.

Build an iPad app with a route declaring `window=new` and invoke `openWindow`. The product template always writes `UIApplicationSupportsMultipleScenes` as false at line 201. Its `WindowHost` selects the single-scene fallback when that capability is unavailable and opens the URL in the current session. An authored request for a second window therefore replaces the current navigation on devices that support multiple windows. [Product manifest](../apple/tool/src/build/publication.rs) · [Window-intent consumer](../apple/swift/WindowHost.swift)

Enabling the manifest alone leaves the incoming location unwired. The activation request carries an `NSUserActivity` with `exactUrl` at lines 64–70. The ordinary scene delegate reads only `options.urlContexts` at line 43 and otherwise initializes the default URL. The product constructor selection also uses per-session constructors with no shared app handle. [Scene connection](../apple/swift/App.swift) · [Product constructors](../apple/tool/src/build.rs)

Select multiple-scene support for products that require it, connect the incoming activity and share the app handle across the resulting sessions. Exercise a packaged two-window route on iPad and check that the original scene stays put and the second opens the requested URL.
