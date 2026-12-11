# `exact check` emits generic `exact explain check.finding` fix boilerplate and `lower-count-plural` misses `"X of Y <plural>"`

**Status:** Open
**Systems:** CLI (`cli/src/ops/check.rs`), Contract lowering (`contract/lower/`)
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P3

### Summary
Reported across diaries `06-unit-converter.md` and `07-markdown-notes.md`:
1. Every compiler error reported by `exact check` emits:
   `fix: Explain check.finding: exact explain check.finding [a step to complete]`
   instead of naming the specific compiler diagnostic or actionable repair.
2. `lower-count-plural` catches `${n} chars` and `${n} tasks`, but misses `${visible.length} of ${totalCount} notes` (which renders `"1 of 1 notes"` when `totalCount == 1`).

### Expected behavior
- Provide specific fix guidance (or omit redundant boilerplate) for compiler findings in `exact check`.
- Extend `lower-count-plural` to check nouns following `of ${total}` interpolations as well.
