# `exact --static-web build --json` `control_needs` reports raw node indices without `testId` or source location

**Status:** Closed
**Systems:** Static web emitter (`web/src/control.rs`, `web/src/projection.rs`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Added `control_sources` to `control::Needs` carrying each control's `site`, `tag`, `test_id`, `source` (`file:line`), and `parts` while preserving existing `controls` tuple shape for backward compatibility; covered by `control_needs_includes_source_location_tag_and_test_id`.
**Severity:** P3

### Summary
Across 5 of 5 Muse Spark Contributor 1.3 diaries (`06-unit-converter`, `07-markdown-notes`, `08-kanban-board`, `09-weather-dash`, `10-tip-splitter`), authors hit `early-control-interference` notes (`indirect-binding` / `foreign-writer`) in `control_needs`.
The envelope reports bare numeric plan node indices (e.g., `11, 27, 56, 57`) with no `testId`, element tag, or `file:line` provenance, forcing authors to guess which control triggered the note and rebuild repeatedly to attribute it.

### Expected behavior
Each entry in `control_needs` should include the control's source `file:line` (and `testId` when authored) so authors can immediately tell whether the interference is accidental (e.g., `value=`${tipPercent}`` instead of `value=tipPercent`) or intentional (e.g., form reset / tab presets).
