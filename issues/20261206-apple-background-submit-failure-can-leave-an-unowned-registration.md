# A failed iOS task submission can leave a durable registration that teardown cannot remove

**Status:** Open  
**Systems:** iOS background scheduler and registration store  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184, LLP 1209.003  
**Lenses:** Halfway failure and unwinding · Swallowed errors · Two sources of truth  
**Reviewed revision:** `38ce9d9fe` (LLP 1184 pass)  
**Verification:** Ran the production Swift adapter and file store with the package's scheduler and store test doubles on macOS.

Start with an empty file store. Allow the registration write, have the scheduler refuse the submission and have the store refuse the rollback removal. The register call threw. Once storage was writable again, `destroy()` reported zero registrations left to clean up. Reopening the store still found the refused task.

At lines 320–331, the adapter persists a replacement before submitting it. A submission error runs `try?` on the rollback, then returns the scheduler error. The token enters `ownedTokens` only after successful submission. This leaves the failed write outside teardown's retry set. For a replacement, the same error path can leave the failed replacement in place of the previous record. Cold wakes read the persisted request by task ID. [Swift adapter](../modules/packages/background/swift/ExactBackground.swift) · [Swift boundary doubles](../modules/packages/background/src/swift_tests.rs)

Retain enough information to reconcile a failed rollback and report its failure. Exercise both first registration and replacement, restore storage availability, and verify that cleanup leaves either the original record or an empty store as appropriate.
