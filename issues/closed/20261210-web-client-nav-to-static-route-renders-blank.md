# Client-side navigation from an interactive route to a static route renders blank body (missing static route template in `regionPaths`)

**Status:** Closed
**Systems:** Static web emitter (`web/src/static_pages.rs`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Guarded `static_pages::live_route_arms` against pruning sibling route arms when any action writes the router slot (`active::writable(plan).contains(&router.0)`), so client-side navigation from interactive `pages=` routes to static sibling routes renders their views instead of a blank body.
**Severity:** P1

### Summary
In `dogfood/apps/02-recipe-box`, `/` (`home`), `/about` (`about`), and `/recipes/:slug` (`recipe`, `pages=recipes.map(r => r.slug)`) are all `render=build` routes. `recipe` has interactive state (`scale`, `checked`) and `link href=path("about") press=follow(path("about"))` calls `nav = push(nav, url)`.
When a user navigates to `/recipes/miso-ramen` (an interactive route) and clicks the `About` link:
- `action follow` pushes `/about` in the client-side router.
- The URL changes to `/about`, the `<header>` remains, and the entire page body below the header disappears (blank)!
- Meanwhile, `regions/rQ-...js` only includes `const regionPaths={"recipe":"regions/...js"}` — the `about`, `home`, and `notfound` route branches are omitted from the client-side template/continuation or fail to render when navigated to via `push(nav, url)`.

### Expected behavior
Clicking `link href=path("about") press=follow(path("about"))` from an interactive route must either render the `about` route's view inside the client-side router (by including its template in the region bundle) OR perform a full document navigation to `/about` (which is a prebuilt static HTML page `about/index.html`). It must never render a blank screen.
