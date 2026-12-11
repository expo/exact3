# Bare `<hr>` fails at iOS runtime with `paint.border-current-colour` and `value.style.text_color` (`-exact-separator`)

**Status:** Open
**Systems:** `engine/core-plan`, `apple/tool/src/build.rs`
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P1

### Summary
Discovered in Round 3 (`r3-01-asset-gallery`, `r3-02-virtual-directory`, `r3-03-flight-board`):
All three Round 3 apps pass `exact check --strict`, `exact test`, Web Playwright, and Android (`exact-37` live launch & render!), and pass `exact-apple-tool build simulator`, yet fail at iOS Simulator runtime with:
```
Exact refused: implement missing format-7 constructs: {"paint.border-current-colour": 2, "value.style.text_color": 2}
```
Because `contract/lower/src/menus.rs::HR` emits `(StyleId::TextColor, "-exact-separator")` and `(StyleId::BorderStyleTop, "solid")` (which uses `currentcolor`), the iOS release archive (built without `exact_scene_admission` unless triggered) refuses `-exact-separator` / `paint.border-current-colour` at runtime — while `apple/tool/src/build.rs`'s build-time `exact_core_link::admit` ran in host cfg where those were admitted.

### Expected behavior
Admit `<hr>`'s built-in `-exact-separator` / `currentcolor` border on iOS release archives (and run build-time admission against the exact cfg flags of the selected iOS archive).
