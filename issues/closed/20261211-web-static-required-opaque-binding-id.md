# `web.static-required` diagnostic reports opaque `binding:<id>` instead of the authored style/prop name

**Status:** Closed
**Resolution:** Resolved binding:<id> sites in web/src/census.rs::diagnostics to authored kebab-case style/prop names and appended a resource-to-derive fix hint when a refused style reads LoadResource. Verified by exact-static-web --lib static_required_binding_names_authored_style_and_hints_resource_move.
**Systems:** web (`census.rs`, `diagnostic.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1172 (P13, P19), LLP 1208

Verification: verified by running at `7736324c1`.

When `exact --static-web build` refuses a dynamic binding with `web.static-required` (for example `value needs finite constant alternatives; replace the unbounded result with literal arms`), the diagnostic prints `actual: binding:970` — an internal Format-7 binding table index — and points `range` at the whole element line. When an element has 6–10 style/prop attributes (e.g., palette fields returned from `app.ts`), the author cannot tell which attribute triggered the refusal or why a TypeScript/resource value was refused by static-web.

### Reachable trigger
Return a CSS color string from an `app.ts` helper `resource` and bind it to `background-color` or `border-color` on a node with several other style attributes, then run `exact --static-web build`.

### Actual vs. expected
- **Actual:** `actual: binding:970` with generic message `value needs finite constant alternatives; replace the unbounded result with literal arms`.
- **Expected:** Resolve `binding:N` in `Census::diagnostics` against `plan.binding(BindingsId(N))` to label the concrete authored attribute (`style background-color (binding:970)` or `prop text (binding:970)`), and when the refused expression reads a `resource`/TS call, note in the message/fix that static-web style values need compile-time literal arms in a Contract `derive` or theme token rather than runtime strings returned from `app.ts`/resources.
