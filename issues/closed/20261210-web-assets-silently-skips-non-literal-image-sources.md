# Static web asset pipeline silently skips non-literal `image` sources (e.g. `image p.file`)

**Status:** Closed
**Systems:** Static web emitter (`web/src/assets.rs`, `web/src/props.rs`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Collected plan-referenced `assets/*` paths when non-literal `ImageSource` bindings exist and rewrote matching dynamic `assets/*` URLs to their content-hashed published paths inside `$image(...)` (zero overhead when no local assets are published), covered by `wave4_web_fixes_static_nav_push_routes_modal_dynamic_assets_and_persist`.
**Severity:** P2

### Summary
Discovered in Round 3 (`r3-01-asset-gallery.md`):
`web/src/assets.rs::collect` only publishes local `assets/*` files when `ImageSource` lowers to a constant `Expr::Text` literal. A data-driven `image p.file` inside a `for` loop is silently skipped (no error, no published asset bytes, no intrinsic dimensions), leaving broken image URLs in `dist/`.

### Expected behavior
Either resolve static `data` expression image paths against `assets/` at build time or fail loudly with an actionable diagnostic instead of silently skipping them (P13).
