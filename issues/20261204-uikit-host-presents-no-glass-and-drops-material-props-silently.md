# The UIKit host presents no glass, and drops `backgroundMaterial`, `glassGroup` and `glassInteractive` without refusing them

**Status:** Open
**Systems:** apple/tool (selection, build), scene (UIKit dispositions), apple/swift (appliers)
**Author:** audit
**Date:** 2026-12-04
**Severity:** P2
**Related:** LLP 1053.000 D4 (`backgroundMaterial`), LLP 1053.000.000 (glass groups), `contract vocab glass`

Verification: verified by building.

The Contract vocabulary (`contract/cli/src/vocab/concepts.md`, "glass") and the kernel schema (`kernel/tables/schema.json`: prop 54 `backgroundMaterial`, prop 216 `glassGroup`, prop 303 `glassInteractive`, style `glass_tint`) say a box with `backgroundMaterial="glass"` is `UIGlassEffect` on iOS 26, that `glassGroup` merges glass as `GlassEffectContainer` does, and that `-exact-glass-tint` is `UIGlassEffect.tintColor`. No code in `apple/` or `scene/` reads any of them: `grep -rn "UIGlassEffect\|UIVisualEffectView\|BackgroundMaterial\|GlassGroup" apple scene` finds nothing. The web hosts draw them (`host/web/src/css.rs`, `host/web-js/src/style.rs`).

### Reachable trigger
1. In an app's contract, give a box `backgroundMaterial="glass"`, and its parent `glassGroup=8` (as `apps/spectacle/app.contract`'s scene switcher does).
2. Build for a device (`exact_apple_tool::build::build_app(.., "spectacle")`).

### Actual vs. expected
- **Actual:** the build succeeds, and the app shows each box with its `background-color` and no material: no glass, no merging, no reaction to a touch. Adding `-exact-glass-tint` to the same box fails the build: `UIKit cannot present glass_tint on plan node 5, …; remove those styles or add their scene and applier translation` (`apple/tool/src/build.rs:266`). That is because unsupported styles are refused by `selection::style_refusals`, while unsupported props have no refusal at all.
- **Expected:** on iOS 26, a `UIVisualEffectView` with `UIGlassEffect` (tinted by `glass_tint`, interactive per `glassInteractive`) behind the box's children, and boxes inside a `glassGroup` inside a `UIGlassContainerEffect` of that spacing. The other materials should map to their `UIBlurEffect` rows in the schema's `_materials` table. Until then, the build should refuse these props by name, as it refuses unsupported styles, instead of dropping them.

### Suggested fix and regression test
- Carry `backgroundMaterial`, `glassGroup` and `glassInteractive` through the UIKit scene (`scene/tables/scene.json`, `scene/build.rs`), and add `glass_tint` to `uikit_styles.carried`.
- In the Swift applier, install the effect view under the box's content, and a container effect for a group.
- Extend `selection::style_refusals` (or a sibling) to refuse any styleable prop with no UIKit disposition, so a missing translation fails the build instead of shipping an unstyled box.
- Test on the iOS 26 simulator: a glass box over a coloured page differs from the page by its blur, a tinted one takes the tint, and a group of two boxes renders one merged shape. A seeded applier that drops the effect should be refused. A unit test should refuse an app whose plan carries a styleable prop the UIKit table does not name.

### Siblings checked
`backdrop-filter` (LLP 1053.000) is not presented on iOS either: no Apple code reads it. `glassGroup` and `glassInteractive` are dropped the same way as `backgroundMaterial`.
