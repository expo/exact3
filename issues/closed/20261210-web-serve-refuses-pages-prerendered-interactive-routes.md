# `web/serve/static-publication.mjs` refuses to serve `pages=` prerendered routes with interactive state

**Status:** Closed
**Systems:** Static web server (`web/serve/static-publication.mjs`)
**Author:** dogfood
**Date:** 2026-12-10
**Resolution:** Matched concrete `pages=` prerendered route URLs directly against their declared route pattern in `web/serve/static-publication.mjs::servesPattern`, covered by `static_publication_serves_interactive_pages_prerendered_routes`.
**Severity:** P1

### Summary
When an app declares a parameterized `render=build pages=<expr>` route (LLP 1235) AND has interactive client-side state (so `exact --static-web build` emits a region boot script and `routes.json` with concrete `{"document": "recipes/berry-overnight-oats/index.html", "url": "/recipes/berry-overnight-oats"}` entries), `bun web/serve/serve.mjs --publication <dist>` refuses to start with exit 2:
```
serve: The route table serves recipes/berry-overnight-oats/index.html for a route other than recipe; rebuild the publication with --json > ...
```

### Root cause
In `web/serve/static-publication.mjs:105-110`:
```js
function servesPattern(row, pattern, shapes) {
  if (row.notfound) return true;
  if (typeof row.pattern === 'string') return canonical(row.pattern) === canonical(pattern);
  const selected = selectRow(shapes, decodedPath(canonical(row.url).split('?', 1)[0]));
  return selected ? canonical(selected.pattern) === canonical(pattern) : pattern === '';
}
```
For a `pages=` prerendered route, `routes.json` has concrete `url` rows (`{"document":"recipes/miso-ramen/index.html","url":"/recipes/miso-ramen"}`) and NO `pattern` row for `/recipes/:slug` in `shapes`. Therefore `selectRow(shapes, ...)` returns `undefined`, and `servesPattern` compares `pattern === ''`, which is `false` because `patterns[entry.route]` is `"/recipes/:slug"`.

### Suggested fix
When `row.url` is present and no pattern row in `shapes` matches, check whether `row.url`'s path matches `pattern` directly using the same segment-matching logic as `selectRow` (converting `pattern` to a shape array of literals and `null` for `:param` segments). Add a regression test in `web/serve/` covering a `pages=` route with interactive state.
