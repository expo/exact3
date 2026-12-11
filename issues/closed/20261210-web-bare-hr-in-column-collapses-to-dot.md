# Bare `<hr>` inside a `column` collapses to a ~2px centered dot on static web

**Status:** Closed
**Systems:** Static web emitter (`web/src/`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Added `LayoutDefaults` rule `"r"` (`:where([data-exact-layout=r]){width:100%}`) in `web/src/styles.rs` for bare `<hr>` elements without an authored `width`, covered by `bare_hr_emits_layout_default_rule_and_tabpanel_covering_css_is_scoped`.
**Severity:** P3

### Summary
Reported in `dogfood/diaries/10-tip-splitter.md` (Muse Spark 1.3):
When an author writes a bare `hr` inside a `column` (which emits `display: flex; flex-direction: column`), the static-web emitter outputs `<hr>` with no default width or margin reset. Chromium's UA stylesheet applies `margin-inline: auto` and flex shrink-to-fit, collapsing the horizontal rule into a tiny ~2px dot centered in the column instead of a horizontal divider line.

### Expected behavior
`hr` inside a flex column should span the available width (`width: 100%` or `align-self: stretch`) by default, matching what authors expect of a horizontal divider (and matching `web/AUTHORING.md` which tells authors `divider -> hr`).
