# Inactive `role="tabpanel"` sibling intercepts all pointer clicks on active tab in static web (`COVERING_CSS` hides only `[data-route-pane][inert]`, not its `position:absolute` wrapper)

**Status:** Closed
**Systems:** Static web emitter (`web/src/output.rs`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Added P9-scoped `TABPANEL_COVERING_CSS` (`[role=tabpanel]:has(>[data-route-pane][inert]):not(:has(>[data-route-pane]:not([inert]))){pointer-events:none}`) in `web/src/output.rs` only for plans containing `role="tabpanel"`, covered by `bare_hr_emits_layout_default_rule_and_tabpanel_covering_css_is_scoped`.
**Severity:** P1

### Summary
In any multi-tab Contract app following the `for tab in nav.tabs` / `column role="tabpanel" position="absolute" inset=0:` pattern (e.g., `dogfood/round3/apps/r3-03-flight-board`), the static-web emitter places `data-route-pane inert` on the inner screen (`column navigationKey=...`) and emits:
```css
[data-route-pane][inert]{visibility:hidden}
```
However, the outer `<div role="tabpanel" style="position:absolute;top:0;right:0;bottom:0;left:0;">` for the **second (inactive)** tab sits *on top of* the first (active) tab in DOM stacking order and has `visibility: visible; pointer-events: auto;`!
As a result, clicking any button in the first tab is intercepted by `<div role="tabpanel" id="panel-gates">` in Chromium/Playwright (`intercepts pointer events`) and clicks never reach the active tab!

### Suggested fix
Add `[role="tabpanel"]:has(>[data-route-pane][inert]){pointer-events:none}` (or mark inactive `role="tabpanel"` wrappers `inert`/`pointer-events:none` directly) in `web/src/output.rs::COVERING_CSS` so inactive tabpanel wrappers never intercept pointer events over active tabs.
