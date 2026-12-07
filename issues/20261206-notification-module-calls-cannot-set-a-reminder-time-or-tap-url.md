# An app cannot set the reminder time or note URL through the notifications module

**Status:** Open  
**Systems:** Module schema, notifications adapters and Notes  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184, LLP 1209.003  
**Lenses:** Dropped plumbing · Back doors · Vacuous or bypassed tests  
**Reviewed revision:** `38ce9d9fe` (LLP 1184 pass)  
**Verification:** Traced the declared arguments through the Rust, Swift and Kotlin module entry points and checked the beta Notes requirement.

The beta Notes flow requires tapping a local reminder to open its note URL. The public `scheduleLocal` declaration exposes only `id` and `title`. An authored app has no argument for the note URL or the delay before a reminder fires. [Beta lifecycle requirement, D2](../llp/1209.003-beta-packages-lifecycle-and-external-distribution.rfc.md) · [Notification declaration](../modules/registry/declarations/notifications.json)

The Rust dispatch constructs an immediate reminder with `tap_url: None` at lines 384–393. The Swift module entry point at lines 421–430 and Kotlin entry point at lines 201–210 build the same two-field reminder. The lower-level adapter methods accept delay and URL. Exercising those methods directly can demonstrate the feature while an authored app still cannot use it. [Rust dispatch](../modules/packages/notifications/src/native.rs) · [Swift adapter](../modules/packages/notifications/swift/ExactNotifications.swift) · [Kotlin adapter](../modules/packages/notifications/android/ExactNotifications.kt) · [Package tests](../modules/packages/notifications/src/tests.rs)

Add the optional trigger and validated destination to the declaration and carry both through the generated interface. Schedule a reminder through an authored module call, verify its requested time and open the expected note from its tap.
