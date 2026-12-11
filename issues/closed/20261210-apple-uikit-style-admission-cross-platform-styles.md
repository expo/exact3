# UIKit style admission refuses common cross-platform CSS styles (`cursor`, `text-transform`, `box-shadow`, `content-visibility`, `contain-intrinsic-height`) on iOS

**Status:** Closed
**Resolution:** Admitted `cursor`, `content-visibility`, and `contain-intrinsic-height` as UIKit no-ops, added `text-transform` (`uppercase`, `lowercase`, `capitalize`, `none`) through `engine/core`, `engine/core-plan`, `engine/core-layout`, and `engine/core-engine`, and added opt-in `Table::BoxShadow` projection with `apple/shadow/BoxShadowHost.swift` (`CALayer` shadow carrier linked only when `plan_uses_box_shadow` is true, 0 B on non-shadow apps).
**Systems:** apple/tool (`selection.rs`), apple/stamp (`classify.rs`), scene (`tables/scene.json`), apple/swift
**Author:** audit
**Date:** 2026-12-10
**Severity:** P2
**Related:** LLP 1077, LLP 1186.003

Verification: verified by running.

When a single-source Contract app written for both web and iOS uses standard CSS styles that `exact --static-web build` accepts cleanly, `exact-apple-tool build simulator` refuses the build because UIKit style admission (`apple/tool/src/selection.rs::style_refusals_for_tier` and `apple/stamp/src/classify.rs::uikit_style_refusals`) rejects every style absent from `scene/tables/scene.json`'s `uikit_styles` sets.

### Reachable trigger
1. Compile a cross-platform storefront `.contract` app that uses `cursor="pointer"` on interactive elements, `text-transform="uppercase"` on badge/section labels, `box-shadow="0 1px 3px rgba(0,0,0,0.08)"` on cards, or `content-visibility="auto"` / `contain-intrinsic-height="auto 320px"` on list rows.
2. Run `exact-apple-tool build simulator --app <app>/app.contract`.

### Actual vs. expected
- **Actual:** `exact-apple-tool` fails before linking with:
  `UIKit cannot present cursor on plan node ..., text_transform on plan node ..., box_shadow on plan node ..., content_visibility on plan node ..., contain_intrinsic_height on plan node ...; remove those styles or add their scene and applier translation`
- **Expected:**
  1. Touch-only no-op / web-hint styles (`cursor`, `content_visibility`, `contain_intrinsic_height`) should be explicitly classified and admitted as no-ops on UIKit (touch iOS has no hover cursor and UIKit handles offscreen rendering natively) rather than blocking single-source cross-platform Contract apps from building for iOS.
  2. Visual styles (`text_transform`, `box_shadow`) should gain scene and UIKit applier translations (`NSAttributedString` / transformed label text for `text_transform`, `CALayer` shadow properties for outer `box_shadow` under `P9` zero-cost when unused).
