# Launch prefetch loses the route when a deep link uses the scheme authority or contains a URL-valued query

**Status:** Open  
**Systems:** Launch request derivation and Apple carrier  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Copy-paste drift · Numeric narrowing, Unicode slicing and escaping · Vacuous or bypassed tests  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the public resolver against the checked-in launch fixture.

Encode the launch fixture and call `exact_loader::launch::requests` on `custom://items/7?q=blue`. The shared host location parser returns `/items/7?q=blue`, and resolving that path requested `/way/B`. Passing the incoming URL directly omitted the request. Likewise `/items/7?q=https://example.test/other` omitted `/way/M`, while the same query value with percent-encoded punctuation produced it. [Launch fixture](../loader/tests/launch/app.contract) · [Host URL conversion](../location/src/url.rs)

At lines 19–26 the public resolver searches the entire input for `://` and discards everything up to the next slash. This treats a non-HTTP scheme's first route segment as a host and can treat a query value as the start of the incoming URL. The Apple carrier invokes this wrapper. The launch parity test imports the inner `resolve` function directly. [Launch resolver](../loader/src/launch.rs) · [Apple caller](../apple/transport/carrier.rs) · [Parity test](../loader/tests/launch.rs)

Use the same incoming-URL conversion as route opening. Compare the exported resolver's requests with the requests issued by opening equivalent custom-scheme, relative and HTTP locations.
