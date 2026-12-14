# LLP 1235: Data-driven static route prerendering (`pages=`) on `--static-web`

**Type:** RFC
**Status:** Implemented (owner waiver in `rules/DEFERRED.md`, 2026-12-09)
**Systems:** `contract/syntax/`, `contract/types/`, `contract/lower/`, `contract/cli/`, `web/`, `host/web-js/`, `engine/core-route/`, `route/`, `runner/`, `plan/`
**Governs:** `contract/syntax/src/scope.rs`, `contract/types/src/routes_pages.rs`, `contract/lower/src/routes.rs`, `contract/cli/src/route_pages.rs`, `plan/tables/format.json`, `route/src/lib.rs`, `route/src/table.rs`, `engine/core-route/src/lib.rs`, `web/src/routes.rs`, `web/src/static_pages.rs`, `web/src/route_codec.rs`, `web/src/native_route.rs`, `web/src/markup.rs`, `web/src/build_record.rs`, `web/src/lib.rs`, `web/AUTHORING.md`
**Related:** LLP 0000, LLP 1038, LLP 1048, LLP 1172 (P1, P9, P10, P11, P13, P15, P17, P18), LLP 1172.007 (E10), LLP 1172.011 (E1, E3, E6), LLP 1177.010, LLP 1206, LLP 1209.008, LLP 1212, LLP 1212.002, LLP 1230, LLP 1234
**Scope:** Extend Contract's existing route `pages=` clause to accept pure compile-time expressions (including `LLP 1234` static `data` projections such as `pages=articles.map(a => a.slug)`) alongside existing `pages=source(...)`, enforce closed-domain membership uniformly across `exact_route::Table`, `web/src/route_codec.rs`, and static web files (`P10`/`P11`), enforce published URL continuity on recorded `--previous` builds (`web/src/build_record.rs`), and implement static build-time page enumeration and zero-script HTML publication (with settled per-page Markdown) for pure-static `render=build` parameterized routes in `exact-static-web` (`web/`). Recorded owner waiver in `rules/DEFERRED.md` (2026-12-09). Zero new Plan opcodes, zero `FORMAT_DIGEST` / `EXTENDED_FORMAT_DIGEST` / `COMPONENTS_FORMAT_DIGEST` churn, and `0 B` cost on apps without `pages=` (`P9`). Implementer: `contract` + `route` + `web` lanes; in-tree verification: `contract/cli/tests/it/static_data_pages.rs` and `web/tests/static_data_pages.rs`.

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1235/pure-pages-expression` | A single-parameter `render=build` route admits pure compile-time `pages=<expr>` of type `string[]` (over literals, `fn`, and `LLP 1234` `data` bindings), evaluated once at compile time through canonical `exact-core-eval` (`P11`), refusing impure/stateful expressions, empty/invalid path segments, duplicates, collisions, and typed-param mismatches loudly (D1, D2, P13, P18). | `cargo test --locked -p contract --test it -- static_data_pages::seeded_pure_pages_validation` | holds |
| `1235/closed-route-domain-parity` | A `render=build` route with static `pages=` (including `pages=[]`) defines a closed parameter domain enforced during route matching in `exact_route::Table` (used by `CoreEngine`, `Runner`, and `web/src/plan.rs`), `web/src/route_codec.rs`, and static web files/`routes.json` so unenumerated slugs fall through cleanly to `notfound` / `404.html` identically on every host, and recorded static-web builds with `--previous` refuse any dropped enumerated URL lacking a declared `redirect` (D2, D3, P10, P11). | `cargo test --locked -p exact-static-web --test static_data_pages` | holds |
| `1235/static-web-prerendered-pages` | `exact --static-web build` enumerates every declared static `pages=` parameter value into its own canonical static document (`<prefix>/<value>/index.html`), emits exact-path-compatible outputs (supporting `"web_host": "exact-path"`), and delivers `0 B` of JavaScript on pure-static sites including per-page settled Markdown prose (D3, D4, P9, P10). | `cargo test --locked -p exact-static-web --test static_data_pages seeded_static_blog` | holds |
| `1235/zero-unused-cost-and-compat` | Apps without `pages=` retain bit-identical Plan digests, `apps/hello == 442 B`, and unchanged `web/ratchets/` ceilings, while legacy `pages=source(...)` declarations retain their existing plan encoding and behavior (D2, D5, P9). | `cargo test --locked -p exact-plan --test digest` | holds |

## Summary

Publishing a multi-article blog, documentation site, or static product catalog with `0 B` JavaScript on `exact --static-web build` currently hits two walls:

1. **Contract's `pages=` only accepts an external data-module `source(...)` call** (`contract/types/src/routes.rs:1249-1258`), requiring `app.ts` / Rust data-crate wiring even when the list of slugs is static build-time data.
2. **`exact-static-web` unconditionally refuses every route with `pages=`** (`web/src/routes.rs:344, 373, 416`), and `web/src/markup.rs:134` refuses per-page Markdown strings that settle from data instead of bytecode string literals.

Consequently, authors of static content sites duplicate a literal route and a dedicated component per article instead of writing one template component (`ArticlePage(slug)`) driven by a typed data array.

This RFC closes both halves cleanly — reusing Contract's existing `routes` (`pages` / `pages_args`), unifying closed-domain matching in `exact_route::Table` and `web/src/route_codec.rs`, wiring URL continuity into recorded `--previous` publication (`web/src/build_record.rs`), and using `exact-core-eval` + `web/`'s static document projection — with **zero new Plan opcodes**, **zero format-digest breaks**, and **0 B runtime JS** for stateless prerendered pages.

## 1. Decisions (D1–D5)

### D1. Pure compile-time `pages=<expr>` in Contract (`P11`, `P17`, `P18`)

Extend the route `pages=` clause on a single-parameter route (`:param`) to admit **both**:

1. **Static compile-time expression (new, preferred for pure-Contract sites):**
   ```contract
   data articles: Article[] from "./articles.json"

   routes nav {
     home "/" render=build HomePage
     article "/articles/:slug" render=build pages=articles.map(a => a.slug) ArticlePage
     notfound render=build NotFoundPage
   }
   ```
   Also works with `pages=["intro", "layout", "routing"]`, `pages=articleSlugs()`, or `pages=articles.filter(a => a.published).map(a => a.slug)`.

2. **Existing external `source(...)` form (preserved for compatibility):**
   - `pages=posts("public", 50)` remains valid when `posts` is an external data source (not a `fn`, `data` binding, stdlib function, or shape/enum in scope) with literal scalar arguments, preserving `contract/cli/tests/it/document.rs:371` and `scope_review.rs:804`.

**Type & disambiguation rules (`P13`, `P17`):**
- Keep `pages=` single-parameter (1 `:param` segment) and **`string[]` only** (`P17`: one canonical type; for `:id: uint`, write `items.map(i => i.id.toString())`). Multi-parameter record lists remain cleanly additive later.
- In `scope.rs` and `contract/types/src/routes.rs`:
  - If `pages=<expr>` is a bare `Expr::Call(name, args, _)` where `name` is **not** a declared `fn`, `data` binding, stdlib function, or shape/enum in scope, treat it as the existing external `pages=source(lit...)` form.
  - Otherwise, typecheck `<expr>` in the **top-level pure scope** (`data` bindings, `fn`s, `shape`s, `enum`s, stdlib — **no** component `state`, `derive`, `resource`, `mutation`, `nav`, or clock) and require type `string[]` (unifying string-vocab `enum` elements cleanly with `string`). Any reference to component state/resources/`nav` fails loudly (`type-route-pages-impure`).

**Compile-time evaluation via canonical `exact-core-eval` (`P11`, `P18`):**
- Evaluate pure `pages=<expr>` at compile time through canonical `contract_lower` + `exact-core-eval` (`PureAssertScope`, zero second AST interpreter).
- Enforce strict build-time validation on every enumerated parameter value:
  - Must be a non-empty string with no `/`, `\`, `?`, `#`, `.`, or `..` (matching `EncodeRouteSegment` and `exact_location`; refused with `route-pages-invalid-segment`).
  - Must satisfy any declared typed path parameter constraint on `:param` (`:id: uint`, `:id: int`, `:kind: EnumName`, `:flag: bool`; refused with `route-pages-param-type`).
  - Must not contain duplicates (after canonical URL encoding and NFD case-folding matching `web/src/output.rs::folded`; refused with `route-pages-duplicate`).
  - Check declaration order against the evaluated lists so a closed pattern shadows only its listed paths.
  - Each output path belongs to one route. A collision with a literal route, a literal redirect, or another enumerated page is refused with `route-pages-collision`.
  - Must fit within the build page budget (`MAX_STATIC_PAGES = 4_096` per route, `16_384` total per app; refused with `route-pages-limit`).

Open route patterns in the same app must remain disjoint under their declared parameter types, including when an enumerated route emits zero pages. A conflict identifies the later open route.

### D2. Zero-break Plan representation, true closed-domain matching, and `--previous` URL continuity (`P9`, `P10`, `P11`, `P15`)

1. **Single-source Plan encoding (`P9`, `P15`):**
   - Document `STATIC_PAGES = "@static"` directly in `plan/tables/format.json`'s `routes.pages` comment and export `pub const STATIC_PAGES: &str = "@static";` plus `Plan::route_static_pages(&self, route: &RoutesRow) -> Option<Vec<String>>` from `exact_plan` (`plan/src/lib.rs`) so every reader (`contract/lower`, `engine/core-route/`, `runner/`, `web/`, `host/web-js/`) reads one helper and one constant.
   - Store `route.pages = exact_plan::STATIC_PAGES` (`"@static"`) and `route.pages_args = Value::List(slugs).to_bytes()` in `Plan.data` (works identically for `pages=[]` because `Value::List(vec![]).to_bytes()` is non-empty `[5, 0, 0, 0, 0]`, satisfying `plan/src/lib.rs:496`!).
   - Zero `sources` row is emitted (`has_app_sources == false`), and `FORMAT_DIGEST`, `EXTENDED_FORMAT_DIGEST`, and `COMPONENTS_FORMAT_DIGEST` stay bit-identical.
   - Update `host/web-js/src/pages.rs` so `plan.route_static_pages(r)` expands concrete `{ "location": ..., "notfound": false }` entries instead of treating `"@static"` as an external data source.

2. **True closed-domain matching with `notfound` fallthrough across every router (`P10`, `P11`):**
   - Why `RouteParamKind::Enum` alone does *not* work: `exact_location`'s `Kind::Enum` runs *after* route matching and rejects mismatches with `Reason::Type` instead of falling through to `notfound` (`location/src/declared.rs:216`), rejects empty `Kind::Enum([])` (`location/src/model.rs:511`), and is not even consulted by `exact_route::Table` (`route/src/table.rs:214`), which is what `CoreEngine`, `Runner`, and `plan.boot(url)` actually use to open URLs!
   - Instead, enforce closed-domain membership **directly at pattern match time** via one optional `allowed_values: Option<Vec<String>>` field on `exact_route::Route` (`#[serde(default, skip_serializing_if = "Option::is_none")]`, `None` for open patterns, `Some(slugs)` for `route.pages == STATIC_PAGES`, including `Some(vec![])` for `pages=[]`):
     - **In `exact_route::Table` (`route/src/table.rs`):** when matching a `:param` segment on a route with `allowed_values: Some(allowed)`, match **if and only if** the decoded segment is in `allowed` (matching nothing when `allowed.is_empty()`!). An unenumerated slug simply does not match that route and falls through cleanly to any later matching route or `notfound`!
     - **In `engine/core-route/src/lib.rs`, `runner/src/runner/router.rs`, and `web/src/plan.rs`:** populate `Route.allowed_values = plan.route_static_pages(r)` from the one `exact_plan` helper.
     - **In `web/src/route_codec.rs` (`routeURL` JS matcher):** emit `"pages": [...]` on a route row **only** when `plan.route_static_pages(r)` is `Some(slugs)` (`0 B` when unused, `P9`), and gate the `:param` segment match on `(!r.pages||r.pages.includes(segments[i]))` so unenumerated slugs (including `pages: []`) fall through cleanly to `notfound` identically to `exact_route::Table` and static `404.html`!
     - The shared location table carries the evaluated segments for each static route. Core startup, URL admission, redirect validation, window identity and the web publisher match those segments in declaration order. An unlisted segment falls through to the next matching route or to `notfound`.
   - Result: **100% `P10` parity** across Web static files (`404.html`), Web client SPA router (`route_codec.rs`), `CoreEngine` (`exact-core-route`), and `Runner`, including `pages=[]`!

3. **Enforced URL continuity on `--previous` recorded builds (`web/src/build_record.rs`, `P10`, `LLP 1172.007` E10):**
   - Extend `web/src/build_record.rs::Receipt` with `#[serde(default, skip_serializing_if = "Vec::is_empty")] enumerated_urls: Vec<String>` (sorted concrete URLs produced by `pages="@static"` routes, and exposed in the build envelope `result["enumerated_urls"]` when non-empty).
   - Inside `web/src/lib.rs` (when `recording.previous` is supplied — i.e., `exact --static-web build APP --out DIR --previous PREV_DIR`, the recorded incremental/deploy publication boundary): compare `previous.enumerated_urls` against the new build's `enumerated_urls` + `plan.redirects`.
   - If any previously published enumerated URL is absent from the new `enumerated_urls` and not matched by a declared `redirect` row in `plan.redirects` (or a literal route in `plan.routes`), **refuse publication loudly** (`web.url-continuity`: naming the vanished URL and suggesting a `redirect "<old>" -> <route>` row).
   - When no `--previous` baseline is passed (fresh standalone build), record `enumerated_urls` into the receipt so subsequent builds against `--previous` enforce continuity automatically.

### D3. Static web enumeration, exact-path hosting, and honest mixed-site scope (`web/src/routes.rs`, `web/src/lib.rs`)

Note on `LLP 1230` sequencing: all new `LLP 1235` code in `web/` goes strictly through `plan.boot(url)` and `exact_plan::Plan` (adding zero new direct `exact_runner` coupling), so when `LLP 1230` Wave 5 swaps `plan.boot(url)` onto `CoreEngine`'s SSR read-model, `pages=` enumeration migrates automatically.

1. **Concrete document generation:**
   - For every route with `render == RenderPolicy::Build` and `plan.route_static_pages(r) == Some(slugs)`:
     - Substitute `:param` with each `encode_route_segment(value)` to produce canonical URLs (e.g. `/articles/layout-solvers`) and exact-path output files (`articles/layout-solvers/index.html`).
     - Validate every path through `output::folded` (case-insensitive collision detection) and `output::check_document_assets`.
   - **Exact-path static hosting (`"web_host": "exact-path"`):**
     - Fully build-enumerated `render=build pages="@static"` routes emit concrete `<path>/index.html` files and **no** wildcard pattern shell (`routes/N.html`).
     - `"web_host": "exact-path"` admits them cleanly; unknown slugs fall through to `404.html` with HTTP 404.
     - When `routes.json` is emitted, emit concrete exact-URL rows (`{"url": "/articles/layout-solvers", "document": "articles/layout-solvers/index.html"}`) and **omit** any wildcard pattern row for that route.
   - **Pure-static site fast path (`literal_documents`):**
     - Update `web/src/routes.rs::enabled(&plan)` so a route with `render == RenderPolicy::Build && plan.route_static_pages(r).is_some()` does **not** by itself trigger the pattern-shell runtime.
     - When an app has only literal `render=build` routes, `notfound render=build`, and static `render=build pages="@static"` routes — with no client state, handlers, timers, resources, or URL query inputs — the entire multi-article site compiles through `literal_documents`, emitting `index.html`, `articles/<slug>/index.html`, and `404.html` with **0 B of JavaScript on every page**.

2. **Mixed static + interactive sites (honest scoping):**
   - **Wave 1 (this RFC):**
     - Full 0-JS delivery for pure-static sites (all routes `render=build` literal, `notfound render=build`, or `render=build pages="@static"`, no mutable state/effects).
     - Full 0-JS delivery on enumerated `render=build pages="@static"` routes inside mixed apps that satisfy existing `native_route::prove` (apps with root scalar state/handlers on other routes and no plan-wide `resource`/`mutation`/`persist`/owned-slot disqualifier), by updating `native_route::is_candidate` to admit concrete enumerated `render=build pages="@static"` URLs, and updating `head.rs::cold_documents` so already-enumerated `pages="@static"` URLs are neither double-emitted nor counted against `head.rs`'s 64-URL `LIMIT`.
   - **Follow-on (deferred past this RFC):** Route-scoped static proof for mixed apps where *another* route owns a `resource`, `mutation`, `persist` slot, or component-owned `state` (`web/src/native_route.rs:235-255` currently rejects those plan-wide).

3. **Unresolved external `pages=source(...)`:**
   - Continue refusing unspecialized external `pages=source(...)` loudly on `--static-web` (`web.static-required`).

### D4. Per-page static Markdown and settled projection (`P1`, `P9`)

On a blog/docs site driven by `LLP 1234` + `LLP 1235`, each article's Markdown body settles to a fixed string for that concrete enumerated URL:

```contract
data articles: Article[] from "./articles.json"

component ArticlePage(slug: string) {
  derive article = articles.find(a => a.slug == slug)
  view {
    match article {
      case some(a) {
        article {
          head(title=a.title, description=a.summary)
          h1(a.title)
          text(a.body, markup="markdown")
        }
      }
      case none {
        h1("Not found")
      }
    }
  }
}
```

- **Decision:**
  - On any settled **non-live (`!live`) static document** (including literal `render=build` routes and enumerated `render=build pages="@static"` routes), allow `web/src/projection.rs` to parse `markup="markdown"` directly from the settled `node.props.str(PropId::Text)` value produced by `plan.boot(url)` for that concrete URL — passing through the exact same `exact_markdown::pieces` + safe-link sanitizer in `web/src/markup.rs` (0 B JS!).
  - On **live (`live == true`)** documents, retain strict constant/row-Markdown admission so client re-renders never silently lose Markdown formatting (`P13`). This includes text the publisher can evaluate from fixed root state and its derives. Persisted state and state that can change after boot remain live inputs.
  - Gate `web/src/markup-row.rs::Readers::inspect` so a non-constant `markup="markdown"` site is refused only when a live document actually reaches it (allowing `!live` static pages to project settled Markdown cleanly).

### D5. Declarative `routes` (`outlet`) zero-JS support and docs

When an app declares routes using `LLP 1212` declarative `routes` + `outlet`:
```contract
routes nav {
  home "/" render=build HomePage
  article "/articles/:slug" render=build pages=articles.map(a => a.slug) ArticlePage
  notfound render=build NotFoundPage
}
component App {
  view {
    main {
      outlet
    }
  }
}
```
- Verify that a pure-static `routes` + `outlet` app (no client `state`, no `action`/`handler` beyond plain `<link href=path(...)>`, no `resource`/`mutation`/`timer`) settles cleanly on each enumerated URL, projects `<a href="/articles/...">` links, and emits **0 B JavaScript**.
- Update `web/AUTHORING.md` to document `data ... from "./..."` and `render=build pages=...` (replacing the outdated refusal note).

## 2. W1 Seeded-Failure Gates

1. **Pure `pages=` validation seeds:** Impure expression referencing `state`/`nav`/`resource` refused (`type-route-pages-impure`); non-`string[]` type refused (`type-route-pages`); invalid segment (`""`, `"a/b"`, `".."`, `"a?b"`) refused (`route-pages-invalid-segment`); duplicate segment (including NFD case-folded collision `"Guide"` vs. `"guide"`) refused (`route-pages-duplicate`); collision with literal route refused (`route-pages-collision`); `:id: uint` with `"abc"` refused (`route-pages-param-type`); empty `pages=[]` emits zero pages without crashing.
2. **Closed-domain `P10` parity seed (non-empty and `pages=[]`):** Opening `/articles/missing` on `pages=["intro", "guide"]`, and opening `/articles/anything` on `pages=[]`, resolves to `notfound` (never `article`) identically in `exact_route::Table`, `exact-core-route`, `Runner`, `web/src/route_codec.rs`, and static web `routes.json`/`404.html`.
3. **Enforced `--previous` URL continuity seed:** Building v2 with `--previous v1` after removing `"intro"` from `articles.json` fails publication with `web.url-continuity` (and leaves `out` absent); adding `redirect "/articles/intro" -> home` makes `--previous v1` succeed.
4. **0-JS multi-article blog end-to-end seed (`apps/web-fixture/pages`):** One template component (`ArticlePage(slug)`) + `data articles: Article[] from "./articles.json"` + `article "/articles/:slug" render=build pages=articles.map(a => a.slug)` + `text(a.body, markup="markdown")` + `head(title=a.title)` builds under `exact --static-web build` with `"web_host": "exact-path"`, emits `index.html`, `articles/<slug>/index.html`, and `404.html`, with **0 `<script>` tags** and **0 B JS** on every page, rendered Markdown HTML, and per-page `<title>`.
5. **Mixed root-scalar interactive + static `pages=` seed:** An app with static `render=build pages=...` articles plus a root-state interactive `/counter` route emits **0 B JS** on `/` and `/articles/<slug>/index.html` while keeping `/counter` interactive, and omits wildcard `/articles/:slug` from `routes.json`.
6. **Legacy `pages=source(...)` & zero-bloat seeds:** Existing `contract/cli/tests/it/document.rs`, `scope_review.rs`, `apps/hello` (`442 B` Plan + static-web ratchets), and all three format digests remain green and bit-identical.
