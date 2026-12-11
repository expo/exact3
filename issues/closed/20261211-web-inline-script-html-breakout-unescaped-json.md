# Inline `<script>` and `<style>` HTML breakout via unescaped JSON and CSS interpolation

**Status:** Closed
**Resolution:** Sanitized all five inline `<script>` / `<style>` JSON and CSS sinks through `crate::sanitize::escape_inline_script` (`crate::resource::quote`) and `crate::sanitize::escape_inline_style`: `web/src/props.rs` (`image_runtime`), `web/src/tx_opt.rs` (`cold_visit_params`), `web/src/css_sheet.rs` (`fold_js_style_parts`), `web/src/sdui/stream.rs` (`emit_streaming_document_head`, hashing the escaped style/importmap bytes for CSP), and `web/src/route_window.rs` (`runtime`). Verified by `cargo test -p exact-static-web --test llp1184_web_p1 p0_inline_script_and_style_sinks_escape_html_breakout`.
**Systems:** web (`web/src/props.rs`, `web/src/tx_opt.rs`, `web/src/css_sheet.rs`, `web/src/sdui/stream.rs`, `web/src/route_window.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P0
**Related:** LLP 1184 (trust boundaries, escaping and injection), LLP 1191 D2.4

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Five inline `<script>` / `<style>` emitters serialize JSON or CSS without applying `crate::sanitize::escape_inline_script` or `escape_inline_style`:

- `web/src/props.rs:1291` (`image_runtime`): interpolates raw `serde_json::to_string(&map).unwrap()` into an inline `<script>` (verified by running).
- `web/src/tx_opt.rs:801` (`cold_visit_params`): interpolates raw `serde_json::to_string(&values).unwrap()` into an inline `<script>` (verified by running).
- `web/src/css_sheet.rs:23-44` (`fold_js_style_parts`): decodes `\u003c` via `serde_json::from_str::<String>` and re-encodes with raw `serde_json::to_string` (verified by reading).
- `web/src/sdui/stream.rs:65,89-96` (`emit_streaming_document_head`): interpolates raw `map_root.to_string()` into `<script type="importmap">` and raw `cfg.inline_css` into `<style>` (verified by reading).
- `web/src/route_window.rs:109-111`: interpolates raw JSON into an inline `<script>` (verified by reading).

### Reachable trigger
1. Place an image asset at `assets/</script><img src=x>.png` and render a dynamic `image img` binding, then run `exact --static-web build`.
2. In a `tx_split` app with `pages=slugs`, include `"a<!--<script>b"` in `slugs.json` and build.

### Actual vs. expected
- **Actual:** `image_runtime` emits raw `{"assets/</script><img src=x>.png":...}` inside `<script>(()=>{function $image(s){...`, closing `<script>` mid-function and injecting `<img src=x>`. `cold_visit_params` emits raw `["a<!--<script>b"]` into inline `<script>`, triggering HTML5 script-data-double-escaped state breakout. Sibling sinks likewise admit raw `</script>`, `<!--<script>`, `-->`, `</style>`, and U+2028/U+2029.
- **Expected:** Every inline `<script>` and `<style>` sink must sanitize serialized payloads with `crate::sanitize::escape_inline_script` or `escape_inline_style` per LLP 1191 D2.4.
