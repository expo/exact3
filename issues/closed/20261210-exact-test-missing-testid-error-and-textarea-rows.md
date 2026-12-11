# `exact test` reports `got None` on misspelled `testId`, silently passes `tap` on missing `testId`, and rejects `textarea rows=`

**Status:** Closed
**Systems:** `session/src/test_driver.rs`, `engine/core`, `engine/core-layout`, `engine/core-plan`
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Updated `expect text` on missing `testId` to report `no node has testId "..."` (while `tap` already fails with `found no control "..."`), and admitted + sized `<textarea rows=N>` through `Turn::set_textarea_rows` and `CoreLeaf` measurement.
**Severity:** P2

### Summary
Discovered in Round 2 (`r2-01-tab-journal.md`):
1. `expect text "nonexistent" == "..."` reports `got None` instead of "no node with testId `nonexistent`", misleading authors into debugging state instead of a typo.
2. `tap "nonexistent"` silently succeeds instead of failing loudly when no node matches.
3. `<textarea rows=6>` passes `exact check --strict` and static web, then fails `exact test` with `implement missing format-7 constructs: {"value.prop.rows": 1}`.

### Expected behavior
- Fail loudly when `tap` or `expect` names a `testId` not present in the mounted tree.
- Admit `prop.rows` on `TextInput` (`textarea`) in `engine/core-plan`.
