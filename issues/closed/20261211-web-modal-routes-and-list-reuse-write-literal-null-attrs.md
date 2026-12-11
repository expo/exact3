# Non-split modal routes and virtualized list row reuse write literal `"null"` attributes instead of removing them

**Status:** Closed
**Resolution:** Linked `if(value===null)node.removeAttribute(name);` in `web/src/nodes.rs` whenever `PropId::NavigationPresentation` is bound on a route modal pane (`crate::routes::split::has_route_modal`), and added `if(value===null){node.removeAttribute(name);continue;}` to `windowReuse` in `web/src/list-window-reuse.js`. Verified by `cargo test -p exact-static-web --test llp1184_web_p1 p1_modal_routes_and_list_window_reuse_remove_null_attributes`.
**Systems:** web (`web/src/resource.rs`, `web/src/nodes.rs`, `web/src/route_split.rs`, `web/src/list-window-reuse.js`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (copy-paste drift, two sources of truth), LLP 1245

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`web/src/props.rs:645` relies on `null` attribute values removing DOM attributes, but two patching paths stringify `null` and call `setAttribute(name, "null")`:

- **Non-split conditional modal routes (`web/src/resource.rs:418-425`, `web/src/nodes.rs:440-464`, `web/src/route_split.rs:148`):** `resource.rs:421-424` emits `'data-route-modal': is_modal ? '' : null, role: is_modal ? 'dialog' : null, 'aria-modal': is_modal ? 'true' : null`. `nodes.rs:440-448` only emits `if (value === null) node.removeAttribute(name)` when a `PropId::is_presence` prop is dynamic, which omits `PropId::NavigationPresentation`.
- **Virtualized list row reuse (`web/src/list-window-reuse.js:9-12`):** `windowReuse` unconditionally runs `node.setAttribute(name, String(value))` without checking `value === null`.

### Reachable trigger
1. Build the conditional modal app from `web/tests/static_data_pages.rs:790-808` (single-root push stack with `navigationPresentation=(entry.name == "composer" ? "modal" : "")` and no other dynamic presence prop) and inspect the emitted `index.html`.
2. Recycle a virtualized list row containing a dynamic presence attribute such as `disabled=r.locked` transitioning from `true` to `false`.

### Actual vs. expected
- **Actual:** Emitted `patch()` sets `data-route-modal="null" role="null" aria-modal="null"` on the non-modal `home` pane, causing `MODAL_ESCAPE_JS` (`r.querySelector('[data-route-modal]:not([inert])')`) to treat `home` as an open modal and hijack Escape. In virtualized lists, recycled buttons receive `disabled="null"`, which disables the HTML button.
- **Expected:** Both `nodes.rs` (including `PropId::NavigationPresentation` and any nullable attribute emitter) and `list-window-reuse.js` must remove the attribute when `value === null`.
