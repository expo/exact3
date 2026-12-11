# Bare `<hr>` inside a `column` collapses to a ~2px centered dot on static web

**Status:** Open
**Systems:** Static web emitter (`web/src/`)
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P3

### Summary
Reported in `dogfood/diaries/10-tip-splitter.md` (Muse Spark 1.3):
When an author writes a bare `hr` inside a `column` (which emits `display: flex; flex-direction: column`), the static-web emitter outputs `<hr>` with no default width or margin reset. Chromium's UA stylesheet applies `margin-inline: auto` and flex shrink-to-fit, collapsing the horizontal rule into a tiny ~2px dot centered in the column instead of a horizontal divider line.

### Expected behavior
`hr` inside a flex column should span the available width (`width: 100%` or `align-self: stretch`) by default, matching what authors expect of a horizontal divider (and matching `web/AUTHORING.md` which tells authors `divider -> hr`).
