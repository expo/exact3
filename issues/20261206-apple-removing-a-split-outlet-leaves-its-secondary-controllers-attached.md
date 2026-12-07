# Removing an Apple split outlet leaves its secondary controllers attached

**Status:** Open  
**Systems:** Apple navigation and split presentation  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Asymmetric pairs · Mid-flight cancellation and teardown · Feature-flag and link-unit seams  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by reading the navigation reconciliation and split-host ownership paths.

Show a multi-column outlet and then reconcile a snapshot in which that outlet no longer has any presented entries. The primary navigation controller is removed. Each secondary controller remains in the split host's dictionary, attached to the host view controller, with its view still in the session's view hierarchy.

Navigation removes missing outlets at lines 149–160 and calls `syncSplitColumns` only while iterating surviving stacks at line 193. The split host attaches secondary views directly to `SessionView` at lines 58–64. Its teardown runs only when that same outlet is synchronized again with no secondary columns. The removed primary does not own those sibling views. [Navigation reconciliation](../apple/swift/Navigation.swift) · [Split host](../apple/swift/SplitHost.swift) · [Generated hook source](../apple/tool/src/build/swift_hooks.rs)

Retire the split host's secondary controllers when navigation removes an outlet, through the optional split hook. Check a transition from a two-column outlet to a different outlet and verify the old secondary views, child controllers and registry entries are all gone.
