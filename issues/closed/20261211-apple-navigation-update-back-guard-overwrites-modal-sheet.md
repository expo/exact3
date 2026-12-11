# iOS `Navigation.swift` `updateBackGuard` overwrites `isModalInPresentation` from a single child entry instead of `any` entry in the modal group

**Status:** Closed
**Resolution:** Updated `Navigation.swift` `updateBackGuard` to compute `nav.isModalInPresentation` across all entries in `entry.modal_group` (`contains(where: { $0.backGuarded })`) instead of overwriting from a single entry.
**Systems:** apple/swift (`Navigation.swift`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (incomplete walks; UI modality disagreement)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

In `apple/swift/Navigation.swift:248-249, 486-488`, `updateBackGuard` updates `nav.isModalInPresentation` directly from the single changed navigation entry rather than computing whether *any* entry in the modal sheet stack carries a back guard.

### Reachable trigger
1. Present a modal sheet navigation stack whose root entry has a back guard (`isModalInPresentation = true`) and push an unguarded child entry onto that sheet stack.
2. Trigger an incremental update touching only the unguarded child entry.

### Actual vs. expected
- **Actual:** `updateBackGuard` overwrites `nav.isModalInPresentation = false`, allowing interactive swipe-to-dismiss to bypass the root entry's back guard.
- **Expected:** Compute `nav.isModalInPresentation` across all entries in the modal group (`any` guarded entry keeps interactive dismissal blocked).
