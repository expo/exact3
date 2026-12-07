# The Core clock loses elapsed time when one due continuation refuses

**Status:** Open  
**Systems:** Core scheduler and asynchronous mutation continuations  
**Author:** audit  
**Date:** 2026-12-06  
**Severity:** P1  
**Related:** LLP 1190  
**Reviewed revision:** `027b6d105` (general review)

Run `cargo test --locked -p exact-core-engine --lib a_refusing_due_item_allows_an_unrelated_due_write`. A 42 ms clock post runs two due continuations. One refuses a division by zero and the other commits `n = 7`. The engine reports the refusal and the independent write succeeds, but the session clock reads 0 ms. The existing [regression test](../engine/core-engine/src/fuzz_tests/actions/queues.rs) fails at line 261 with actual 0 and expected 42.

[`run_clock_due`](../engine/core-engine/src/data.rs) at lines 135–151 advances the remaining interval only if every due item returned `Accepted`. Both items in this case were due at time zero, so dispatch accounts for none of the 42 ms. A subsequent deadline is now relative to an earlier time than the host requested.

Distinguish an individual continuation refusal from exhausting the scheduler's work budget. Preserve the refused verdict and the independent committed write while accounting for the elapsed interval. Keep the existing test and cover an additional timer scheduled after the refusing turn.
