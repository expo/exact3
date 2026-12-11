# Static-web builds omit `lower-width-padding` (`width="100%"` + `padding` under `content-box`) warnings, causing silent horizontal right-edge clipping

**Status:** Closed
**Resolution:** Added `contract::compile_path_mapped_with_omissions_and_warnings` and wired `lower-width-padding` warnings through `web/src/lib.rs` and `web/src/build_entry.rs` (`outcome.text` and `outcome.result["layout_warnings"]`, preserving `findings.is_empty()` on passing builds). Verified by `static_web_surfaces_width_padding_warning_and_admits_readonly_search_param_resource`.
**Systems:** web (`build_entry.rs`, `styles.rs`, `lib.rs`), contract/lower (`warnings/width.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1186, `contract/lower/src/warnings/width.rs`

Verification: verified by running at `f7adcab36`.

Contract's layout model defaults to CSS `box-sizing: content-box` (`contract/lower/src/warnings/width.rs:2`, `web/src/styles.rs:276`). When an author writes a standard root container like:

```contract
column testId="app-root" width="100%" min-height="100vh" padding=16 gap=16:
```

without explicitly adding `box-sizing="border-box"`, the rendered element is `100% + 32px` wide, pushing the rightmost controls and card borders 16–32px past the viewport edge on desktop and mobile browsers (clipping right-aligned buttons such as a top-right Refresh button and card right borders).

`contract/lower/src/warnings/width.rs:279` already detects this exact footgun and produces a clear warning (`width="100%" with padding is wider than its parent by the padding ... drop the width ... or say box-sizing="border-box"`), **but `exact --static-web build` discards Contract compiler warnings** (`web/src/build_entry.rs:34` calls `compile_path_mapped_with_omissions`, which never forwards `contract/lower` warnings into `prepared.warnings`).

### Reachable trigger
1. Build an app whose root is `column width="100%" min-height="100vh" padding=16:` with a right-aligned button inside a row.
2. Run `exact --static-web build <app> --out dist` and open `dist/index.html` in a browser at `1280x800`.

### Actual vs. expected
- **Actual:** `exact --static-web build` prints `pass: Built N files` with zero mention of the `width="100%"` + `padding` overflow warning, and the rendered page clips 32px off the right edge.
- **Expected:** Forward `contract/lower` warnings (including `lower-width-padding`) into `exact --static-web build` output/envelope notes (or surface them in `exact check` / build receipts) so authors immediately see and fix `width="100%"` + `padding` clipping; also evaluate whether root containers without explicit `box-sizing` should warn or document `box-sizing="border-box"` prominently in `web/AUTHORING.md`.
