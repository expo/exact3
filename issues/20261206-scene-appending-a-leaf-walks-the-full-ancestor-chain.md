# Appending one scene leaf gets more expensive with every ancestor

**Status:** Open  
**Systems:** Scene revision validation  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P2  
**Related:** LLP 1184  
**Lenses:** Quadratic work, stack depth and allocation · Self-aliasing, cycles and mutation during iteration · Vacuous or bypassed tests  
**Reviewed revision:** `027b6d105` (LLP 1184 pass)  
**Verification:** Verified by running the existing ignored scene regression.

Run `cargo test --locked -p exact-scene --lib appending_a_leaf_does_not_read_its_ancestor_chain -- --ignored --nocapture`. Appending one new leaf to chains of 100, 1,000 and 8,000 nodes took 106, 1,006 and 8,006 parent reads. The regression specifies a bound of four. Repeating the append to grow a chain accumulates quadratic work. [Existing growth test](../scene/src/apply_growth_tests.rs)

The accepted delta changes the old leaf's child list and adds one childless node. The cycle check at lines 638–650 walks from that new leaf all the way to the root even though it cannot be the ancestor of another node. The plain terminal host runs this validator when it consumes a revision. [Scene tree validator](../scene/src/snapshot.rs) · [Terminal consumer](../host/terminal/src/host.rs)

Avoid redundant ancestor walks for newly added leaves while preserving rejection of actual cycles and multiply listed nodes. Enable the existing depth-growth test once it passes.
