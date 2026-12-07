# The core iOS scene consumer scans all retained visits for local changes

**Status:** Open  
**Systems:** Core iOS scene catalogue and navigation coverage  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Feature-flag and link-unit seams · Quadratic work, stack depth and allocation · Vacuous or bypassed tests  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the fallback's checked-in work-counter test on the host.

Run `cargo test --locked -p exact-scene --lib core_ios_fallback_reads_follow_the_change -- --ignored --nocapture`. With 100, 1,000 and 8,000 retained visits, removing one unreferenced node read 100, 1,000 and 8,000 entries. Updating coverage after one entry changed read 300, 3,000 and 24,000 entries. The test's respective bounds are zero and four. [Existing fallback test](../scene/src/apply_growth_tests.rs)

The core iOS build selects `held_unbound` at lines 324–343. It scans the retained entry table for a removed node. The same build selects `cover_reference` at lines 512–524, which clears and rebuilds coverage. The indexed path used by native-enabled builds handles the first lookup from reverse references. The test calls the production fallback functions directly. [Scene catalogue](../scene/src/snapshot.rs)

Keep these operations proportional to the affected references and outlets while respecting the core product's size budget. Enable the existing fallback check and retain coverage for the native-enabled catalogue.
