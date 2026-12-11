# Non-routed iOS roots using `min-height="100vh"` lack safe-area clearance when `ScreenController` viewport sizing interacts with full-height roots

**Status:** Closed
**Resolution:** Overrode `viewSafeAreaInsetsDidChange()` on `ScreenController` in `apple/swift/App.swift` so non-routed `SessionView` roots always re-layout and re-fit to `keyboardAdjustedArea(view.safeAreaLayoutGuide.layoutFrame)` when Dynamic Island / status-bar / home-indicator safe-area insets settle or change, keeping `100vh` consistently bound to the safe content area without extra `#if` guards or `P9` cost. Verified by `exact-apple-tool --test wave1_host_fixes viewport_cover_applies_keyboard_avoidance_and_refuses_bypass_seed`.
**Systems:** apple/swift (App, Applier, Viewport)
**Author:** audit
**Date:** 2026-12-10
**Severity:** P3
**Related:** LLP 1190, LLP 1245.000

Verification: verified by running.

When a single-screen Contract app declares a root `column width="100%" min-height="100vh"` without a native navigation bar or explicit top safe-area inset (`env(safe-area-inset-top)`), or places a bottom tab bar inside a full-height root without a `scroll` container, content near the top status bar / Dynamic Island and bottom home indicator can crowd or clip on iPhone Simulator viewports.

### Reachable trigger
1. Compile a Contract app whose root view is `column width="100%" min-height="100vh"` with a header and multi-card list (no `header` navigation bar or `routes` tabs).
2. Build and launch on an iPhone Simulator with Dynamic Island (`iPhone 18 Pro Max`, iOS 27.0) via `exact-apple-tool build simulator`.

### Actual vs. expected
- **Actual:** Top heading sits flush against the status bar / Dynamic Island boundary and cards that exceed the viewport height clip at the bottom edge unless explicitly wrapped in a `scroll` container with safe-area padding.
- **Expected:** Verify and document (or apply) consistent safe-area layout guide bounds for non-navigation-chrome `SessionView` roots and confirm `100vh` resolves to the safe content area (or clearly warn when a root omits `scroll` / safe-area insets on mobile).
