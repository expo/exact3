# Release builds ignore the foresight page-copy budget

**Open · P1 · game foresight**

Reviewed at `c8fd61b7eb`. LLP 1184 covers feature-flag seams and dropped plumbing.

**Verification** Ran the same sequential rollout in debug and release builds.

Use the foresight test’s moving `LineGame`, three candidate schedules, a 12-tick horizon and `max_pages_copied = 1`, leaving the other budgets ample. Debug returned 12 samples, one copied page and `truncated = true`. Release returned 36 samples, zero copied pages and `truncated = false` for the same simulation.

Accounting and accumulation compile only with `debug_assertions`. The public budget and the returned metric still exist in release, where the accumulator stays zero. The parallel worker has the same conditional. Retain the accounting needed for enforcement in release and exercise both entry points with an actively written shared page. [Sequential rollout](../game/foresight/src/lib.rs#L106) · [Parallel rollout](../game/foresight/src/lib.rs#L223)
