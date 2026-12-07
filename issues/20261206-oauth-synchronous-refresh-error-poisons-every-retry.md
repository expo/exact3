# A synchronous OAuth transport failure makes every later refresh return the old error

**Status:** Open  
**Systems:** Web OAuth session and transport  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** The second call · Halfway failure and unwinding  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the public OAuth session with its transport extension point.

Sign in successfully with a transport that throws synchronously on its first refresh and would return a new access token on its next call. Two sequential calls to `session.refresh()` both rejected with the first error. An invocation counter confirmed that the transport ran only once. A retry should start a new exchange after the previous one has settled.

The async function at lines 565–589 can execute its `finally` before returning its rejected promise when `transport.refresh` throws before producing a promise. The assignment at line 590 then stores that settled rejection after cleanup. Every later call returns it at line 553. The default asynchronous transport and the existing coalescing test take a different scheduling path. [OAuth session](../modules/packages/oauth/web/oauth.mjs) · [Web tests](../modules/packages/oauth/web/oauth.test.mjs)

Publish the in-flight operation before invoking transport code, or attach cleanup after publishing the promise. Check synchronous failure, asynchronous failure, successful retry and coalescing of two genuinely overlapping calls.
