# `exact --static-web build` refuses read-only routed apps using `searchParam(top(nav), ...)` when no action handler is declared

**Status:** Closed
**Resolution:** Admitted read-only single-route plans declaring `query_params` (`searchParam(top(nav), ...)`) and `resources` in `web/src/routes.rs::stateful` without requiring a dummy action handler. Verified by `static_web_surfaces_width_padding_warning_and_admits_readonly_search_param_resource`.
**Systems:** web (`web/src/routes.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1191

Verification: verified by running at `f7adcab36`.

In `web/src/routes.rs:755-766`, static-web refuses any routed plan where `!stateful(plan)` and `!plan.resources.is_empty()` with:

```
error[web.static-required] finding:
  Routed state needs visit-owned history and retirement lowering
  fix Add an action handler or mark the root route `tab` for multi-screen push stacks
```

This fires on a single-route (`home "/" render=build`, `notfound render=build`) app that simply reads a URL query parameter via `derive param = searchParam(top(nav), "runNonce")` to pass into a `resource` header/query, even though there is no multi-screen navigation or router mutation. Adding an unrelated dummy `action` (making `stateful(plan)` true) makes the exact same `searchParam` + `resource` app compile immediately (`pass: Built 5 files`).

### Reachable trigger
1. Author a single-route app with `routes nav: home "/" render=build` and `notfound render=build`, a `derive nonce = searchParam(top(nav), "runNonce")`, and `resource data = fetchData(nonce) as shape Payload else empty()`, with no `action` block.
2. Run `exact --static-web build <app> --out dist`.

### Actual vs. expected
- **Actual:** Refused with `Routed state needs visit-owned history and retirement lowering` and fix text suggesting adding an action handler or marking the root route `tab`.
- **Expected:** Single-route apps reading `searchParam(top(nav), ...)` into a `resource` should compile cleanly without requiring a dummy action handler.
