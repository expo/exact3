# `dynamic_asset_sources` scans all `plan.strings`, causing unrelated UI text starting with `"assets/"` to fail builds

**Status:** Closed
**Resolution:** Replaced the global `plan.strings` scan in `dynamic_asset_sources` (`web/src/assets.rs`) with a bytecode reachability walk starting strictly from dynamic `PropId::ImageSource` bindings across derives, slots, slot-writing actions/handlers, component use props, enclosing `Each`/`Match` region subjects, and baked resource values, leaving unrelated UI text literals untouched. Verified by `cargo test -p exact-static-web --test llp1184_web_p2 p2_dynamic_asset_sources_ignores_unrelated_ui_text_literals` and `cargo test -p exact-static-web --test static_data_pages`.
**Systems:** web (`web/src/assets.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1184 (over-broad matching, false-positive build refusal)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `web/src/assets.rs:144-156,179-181`, when an app contains any dynamic `image` binding, `dynamic_asset_sources` scans every literal in `plan.strings` rather than only strings reachable from image source expressions, treating any UI text literal beginning with `"assets/"` as a local asset path that must exist on disk.

### Reachable trigger
In an app with any dynamic `image img` binding, include an unrelated text node such as `text "assets/example.png"` where `assets/example.png` does not exist on disk, and run `exact --static-web build`.

### Actual vs. expected
- **Actual:** Build fails with `Cannot open local asset assets/example.png` even though the literal is ordinary UI text and never passed to an image element.
- **Expected:** Collect dynamic asset candidate strings only from image-source expressions (or static asset tables), leaving unrelated UI text literals untouched.
