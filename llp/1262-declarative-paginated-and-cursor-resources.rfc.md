# LLP 1262: Declarative Paginated & Cursor Resources

**Type:** RFC
**Status:** Compiler, Format-7 and CoreEngine, 2026-12-12
**Scope:** Replace static `resource p0..pN` slot unrolling and manual multi-slot `mutation ... then` pagination plumbing (`apps/shop/app.contract:135-289`) with one general, demand-driven, generation-safe declarative paginated `resource` form (`P1`, `P9`, `P11`, `P12`, `P13`, `P14`, `P17`, `P18`).
**Systems:** `contract/syntax/`, `contract/types/`, `contract/analyze/`, `contract/lower/`, `plan/`, `engine/core-data/`, `engine/core-engine/`, `web/`
**Related:** LLP 0000, LLP 1016.001, LLP 1017.000, LLP 1054.000.006, LLP 1161.001, LLP 1161.002, LLP 1172 (P1, P9, P11, P12, P13, P14, P17, P18), LLP 1248, LLP 1259.002
**Governs:** `contract/syntax/src/ast.rs`, `contract/types/src/pages.rs`, `contract/lower/src/pages.rs`, `plan/tables/format.json`, `engine/core-data/src/lib.rs`, `web/src/sources.rs`

## Properties

| Id | Statement | Check | Status |
|---|---|---|---|
| `1262/demand-driven-first-page-only` | Launching or changing the compiled non-cursor query identity of a paginated resource fetches only page 0; subsequent pages are dispatched exclusively on `more <name>` when the tail is idle and `hasMore(<name>)` holds (`P1`, `P9`). | `cargo test -p exact-core-engine --test pages_engine` | holds |
| `1262/compile-time-query-identity-and-cancel` | The compiler extracts the non-cursor reactive input tuple at build time (`P18`); changing any query input or `when` becoming false increments the generation (`P14`), aborts in-flight requests where the transport supports cancellation, drops stale replies, and clears committed pages immediately (`P12`, `P14`). | `cargo test -p exact-core-engine --test pages_engine` | holds |
| `1262/exact-page-bound-and-unambiguous-cursor` | Every paginated resource yields `Page[maxPages]` bounded at build time in whole pages (`P13`, `P18`), enforces a non-optional continuation token type `C` (eliminating `Option<Option<C>>` stop-vs-initial ambiguity), and fails loudly if `next` repeats the cursor just requested (`P13`). | `cargo test -p exact-core-engine --test pages_engine` | holds |
| `1262/orthogonal-head-and-tail-status` | Existing `pending(r)`, `failed(r)`, `failure(r)`, and `current(r)` track the head lifecycle (page 0 / `refresh r`) without wiping committed pages on tail load or failure; tail loading, failure, exhaustion, and page-cap status are surfaced explicitly without conflating exhaustion and cap (`P11`, `P13`). | `cargo test -p exact-core-engine --test pages_engine` | holds |
| `1262/safe-reachend-and-explicit-retry` | `more r` advances only from a healthy idle tail (no-op while pending, failed, exhausted, or capped, making `reachend` safe against retry storms by construction); retrying a failed head or tail request uses an explicit `retry r` statement (`P13`, `P17`). | `cargo test -p exact-core-engine --test pages_engine` | holds |
| `1262/zero-cost-when-unused` | Plans without paginated resources omit the sparse `resource_pages` Format-7 extension table and link zero pagination runtime code on Web and native hosts (`0 B` delta on `apps/hello`, `P9`). | — | unmeasured |

## 1. Problem

Contract provides single-answer reactive queries (`resource r = src(args) as shape T`) and parallel fan-out over a known key list (`resource r = src(x) for x in list`). Neither models **sequential cursor or offset pagination**, where page `k+1`'s request depends on page `k`'s reply (`endCursor` / `hasNextPage` / `offset + limit`).

Today authors hit two failure modes:

1. **Static slot unrolling:** Declaring `resource p0 = fetch(0, ...)` through `resource p12 = fetch(480, ...)` and concatenating `p0.items.concat(p1.items)...`. Guarding `p1..p12` with `when p0.hasMore` instead of explicit user demand eagerly fetches every page at boot (hundreds of items, thousands of DOM nodes, and hundreds of off-screen image fetches).
2. **Imperative `mutation ... then` plumbing (`apps/shop/app.contract:135-289`):** Paginating two feeds (`collection` and `search`) requires 8 manual state slots (`extraCollection`, `collectionAfter`, `collectionMore`, `nextCollectionKey`, and the 4 `search` counterparts), 2 `mutation ... then` declarations, 2 stringified staleness keys, and 8 actions (~90 lines of manual reset synchronization that still cannot cancel an in-flight `nextCollection` request on query change). Note: generation-scoped cancellation for general `mutation ... then` continuations is an orthogonal gap tracked separately; `LLP 1262` addresses sequential pagination on `resource` where query-identity ownership (`P12`) and `P14` generation tracking already live.

## 2. Design

### 2.1 Value Shape: `Page[maxPages]` (No Embedded `items` or `key=` Projection)

A paginated resource owns raw typed server replies and **nothing else** (`P12`, `P17`):

- Its value has static type `Page[maxPages]`, where `Page` is the declared `as shape Page` type (or inferred from `source`) and `maxPages` is a compile-time positive integer literal (`limit <N>`).
- This matches the exact shape convention of Contract's existing resource forms (`resource -> Page`, `resource ... for -> Page[]`, `resource ... pages -> Page[maxPages]`, `P11`, `P17`).
- Page-level metadata (`totalCount`, `collection.title`, facets, `pageInfo`) stays directly readable via `first(r)` / `last(r)` without bespoke escape hatches (`latest(r)`) or synthetic wrapper records.
- Bounding in **pages** rather than items guarantees exact compile-time capacity (`P18`): `more r` checks `pages.length < maxPages` *before* dispatch (`P13`), so a 40-item page never overflows a 500-item cap or silently truncates, and empty/filtered server pages cannot bypass the bound into an infinite request loop.
- Flattening, card mapping, and cross-page deduplication remain ordinary `derive` expressions (`r.map(p => p.items).flat()`), keeping first-wins vs. last-wins deduplication as an explicit view policy (`P12`, `P17`).
- **Incremental `P1` requirement:** Because `Page[maxPages]` only ever appends a single page at the tail or resets whole-chain, `engine/core-data` retains pages as an append-only chunk vector and Slice 2/3 must lower `r.map(p => p.items).flat()` (or direct chunked `list virtualized=true`) with append-aware delta propagation so landing page `k` does `O(|page_k|)` work rather than `O(total)` re-flattening (`P1`).

### 2.2 Authored Syntax & Unambiguous Continuation Typing

Extend `resource` with a minimal `pages` clause:

```contract
# Cursor API (apps/shop GraphQL):
resource collPages = shopApi.collection(
    "CollectionProducts",
    collectionProductsDocument(),
    CollectionVariables(
      handle=collectionHandle,
      first=24,
      after=cursor,
      sortKey=sortKey,
      reverse=sort == "price-desc",
    ),
  )
  pages cursor: string
  next page => collectionHasNext(page) ? collectionCursor(page) : none
  limit 16
  when collectionHandle != ""

# Offset API (catalog):
resource productPages = fetchProducts(cursor ?? 0, category, query, sort)
  pages cursor: number
  next (page, prev) => page.hasMore ? some((prev ?? 0) + page.items.length) : none
  limit 13
  as shape ProductPage
```

Key rules (`P13`, `P17`, `P18`):

1. **Private cursor scope (`P12`):** `pages <ident>: <C>` binds `<ident>` *only* inside `source(args...)` and optionally as the second parameter of `next (page, prev) => ...`. It is **not** in scope in `when`, other resources, derives, or the view — so advancing a page never perturbs unrelated reactive graphs (`P1`).
2. **Non-optional token type `C` (`P13`):** The declared cursor type `C` MUST be a non-optional scalar/record type (refusing `pages c: string?` at compile time). Inside `source(args...)` and `next`'s second parameter, `<ident>` has type `option<C>` — `none` on page 0 and `some(token)` on page `k > 0`. `next` MUST return `option<C>`: `none` means the server is exhausted, `some(nextToken)` means another page exists. This eliminates `Option<Option<C>>` ambiguity completely.
3. **Progress guard (`P13`):** On page `k > 0`, if `next` returns `some(t)` where `t == prev` (the cursor just dispatched for page `k`), the runtime refuses to advance and marks the tail failed (`non-advancing pagination cursor`), preventing runaway loops against buggy servers.
4. **Refused combinations (`P13`):** `pages` cannot be combined with `for x in list` (`syntax-resource-pages-for`), `else` (`syntax-resource-pages-else` — an unloaded paginated resource is `[]`), `with` (`syntax-resource-pages-with` — request context is outside the query identity in LLP 1027.005), or `keep` in Slice 1 (`syntax-resource-pages-keep`; Slice 2+ may enable page-0-only persistence once dual-generation staging is proven).

### 2.3 Compile-Time Query Identity & Dual-Generation State Machine (`P12`, `P14`, `P18`)

Because the cursor variable may appear nested inside a record constructor (such as `CollectionVariables(..., after=cursor)`), query identity cannot be defined as "source args excluding one top-level arg."

Instead, at compile time (`P18`), lowering extracts the **query-identity tuple** of every non-cursor reactive input read by `source(args...)`, `when`, and any reactive captures inside `next` (or refuses non-pure `next` captures in Slice 1). Lowering emits each distinct reactive read once, in first-use order across the request, gate and continuation. A derive contributes its value. The key has no parameters. The request reads the optional cursor as parameter 0. The continuation reads the page and the optional cursor as parameters 0 and 1. Both hosts compare the tuple structurally and distinguish positive and negative zero, since a request expression can distinguish them by division (`P11`). The cursor progress check uses ordinary Contract equality.

Each paginated resource maintains a small **dual-generation state machine**:

- `committed: { gen: u64, pages: Page[], nextCursor: Option<C> }` — the visible snapshot returned when reading `r`.
- `headOp: { gen: u64, status: Idle | Pending | Failed(Failure) }` — tracks page 0 (initial load or `refresh r`).
- `tailOp: { gen: u64, pageIndex: u32, cursor: C, status: Idle | Pending | Failed(Failure) | Exhausted | Capped }` — tracks page `k > 0` (`more r`).

Transitions:

1. **Query-identity change or `when` -> `false`:** Increment `gen`, cancel/abort any in-flight `headOp` and `tailOp` request (`P14`), clear `committed.pages` to `[]`, reset `tailOp` to `Idle`, and if `when` holds start `headOp` for page 0 with `cursor = none`. Any late reply from an older `gen` is dropped.
2. **Page 0 lands (matching `headOp.gen`):** Atomically replace `committed` with `{ gen: headOp.gen, pages: [page0], nextCursor: eval_next(page0, none) }`, set `headOp = Idle`, and set `tailOp` to `Exhausted` if `nextCursor == none`, `Capped` if `maxPages == 1`, else `Idle`.
3. **`more r` (action statement):**
   - Only acts when `when` holds, `committed.pages` is non-empty, `headOp` is `Idle`, and `tailOp` is `Idle` (with `committed.nextCursor == some(c)` and `committed.pages.len() < maxPages`).
   - Dispatches page `k = committed.pages.len()` with `cursor = some(c)` tagged with `(resource, committed.gen, k, c)` (`P14`).
   - If `headOp` or `tailOp` is `Pending`, `Failed`, `Exhausted`, or `Capped`: deterministic no-op (`P1`). Consequently, wiring `list virtualized=true reachend=loadMore:` with `more r` can **never** spin in a retry storm on a failing endpoint (`P13`).
4. **Page `k > 0` lands (matching `committed.gen` and `tailOp.pageIndex`):** Check the aggregate size, then evaluate `next(page_k, some(c))` before committing. A repeated cursor fails the tail and leaves the prefix and retry cursor intact. Otherwise append `page_k` and update `tailOp` to `Exhausted` (`none`), `Capped` (`pages.len() >= maxPages`), or `Idle`.
5. **Page `k > 0` fails:** Keep `committed.pages` (`0..k`) and `committed.nextCursor` intact; set `tailOp.status = Failed(err)`.
6. **`refresh r` (existing general resource action statement):** Re-fetches page 0 for the *same* query identity under `gen + 1` in `headOp`, **keeping `committed.pages` visible until the new page 0 lands** (preventing pull-to-refresh flicker and preserving cached pages if the refresh fails offline). In-flight `tailOp` for the old generation is cancelled, and `more r` is a no-op while `headOp` is `Pending`. When the new page 0 lands, `committed` swaps atomically.
7. **`retry r` (general resource action statement across all resource forms):**
   - On a single-shot resource, the compiler emits a `refresh` guarded by `failed(r)` so the plan requires no pagination opcodes.
   - On a paginated resource: if `headOp` is `Failed`, retries page 0 (preserving `committed` if a refresh failed); else if `tailOp` is `Failed`, retries page `k` with the same `committed.nextCursor` keeping `0..k` intact; else no-op.

### 2.4 Status Predicates (`P11`, `P17`)

- **Head predicates (unchanged semantics across all resources):**
  - `pending(r)` -> `headOp` is `Pending` (initial load or `refresh r`).
  - `failed(r)` / `failure(r)` -> `headOp` is `Failed`.
  - `current(r)` -> `committed.pages` matches the active query identity.
- **Tail predicates** use the same intrinsic name resolution as head predicates. The compiler requires a paginated resource.
  - `hasMore(r) -> bool`: true iff `committed.pages` is non-empty, `committed.nextCursor` is `some(_)`, and `committed.pages.len() < maxPages` (stays true when `tailOp` is `Failed` so retry UI knows more pages exist, and false when `Exhausted` or `Capped`).
  - `capped(r) -> bool`: true iff `tailOp` is `Capped` (`committed.pages.len() == maxPages` while `committed.nextCursor` was `some(_)`), letting UI distinguish *"reached local limit"* from *"end of server results"*.
  - `pendingMore(r) -> bool`: true iff `tailOp` is `Pending`.
  - `failedMore(r) -> bool` / `failureMore(r) -> option<Failure>`: reflects `tailOp` failure for an inline footer retry control without touching the mounted list.

### 2.5 Format-7 Plan & Host Lowering (`P9`, `P11`, `P18`)

- **Format-7 (`plan/tables/format.json`):** Add one sparse optional extension table `resource_pages` (`format_extension: true`, omitted when empty -> `0 B` on `apps/hello`):
  - `resource: idx:resources`
  - `cursor_ty: idx:types`
  - `query_key_expr: code` (compiled non-cursor identity tuple bytecode)
  - `next_expr: code` (bytecode `(page, prev_cursor_opt) -> option<cursor>`)
  - `max_pages: u32`
- **Opcodes:** `Opcode::MoreResource(u32)`, `Opcode::RetryResource(u32)`, `Opcode::HasMoreResource(u32)`, `Opcode::CappedResource(u32)`, `Opcode::PendingMoreResource(u32)`, `Opcode::FailedMoreResource(u32)`, `Opcode::FailureMoreResource(u32)`.
- **Native Engine (`engine/core-data/src/pages.rs`):** Follows `members::Family`'s pay-for-use `Box<dyn Any>` + `PAGINATED` const-generic bit so plans without paginated resources link zero pagination code (`P9`). Propagates request abort on generation bump when the host carrier supports cancellation (`P14`).
- Native HTTP and module decoders subtract the retained pages from the aggregate node and string byte limits. The HTTP reader checks the index of each list item against the declared maximum before projecting it. It reserves every selected record field, including absent optional fields. The module reader reserves the child count in each encoded container before decoding its contents. A replacement head starts with the empty chain. An oversized reply refuses settlement and keeps the previous pages available for retry.
- Both hosts check the aggregate before evaluating the continuation. A repeated cursor discards the reply before any derived list projects its rows. A step limit in that projection therefore cannot mask the cursor failure.
- **Static Web (`web/src/sources-pages.js`):** Opt-in runtime helper (0 B when unused) implementing the identical dual-generation state machine with `AbortController` cancellation and verified by a cross-host differential test against `CoreEngine` (`P11`).

## 3. Staged Implementation Slices

1. **Slice 1 (Compiler & Format-7):** Syntax (`pages`, `next`, `limit`, `more`, `retry`), type checking (non-optional `C`, `Page[maxPages]` bounded-list inference, `lower-termination-bound` integration), compile-time query-identity extraction, and sparse `resource_pages` table + opcodes (`0 B` on `apps/hello`).
2. **Slice 2 (`CoreEngine` + Incremental Append + Difftest):** `engine/core-data/src/pages.rs` dual-generation state machine, `Abort`/generation cancellation, `O(|page_k|)` append-aware list delta propagation, and hostless schedule tests (concurrent query change, page-k failure + `retry r`, non-advancing cursor refusal, `refresh r` rollback on failure).
3. **Slice 3 (Web + `apps/shop` Dogfood):** `web/src/sources-pages.js` emitter, Web vs. `CoreEngine` differential test suite, and dogfood migration of `apps/shop/app.contract` removing its 8 manual pagination state slots, 2 pagination mutations, and 8 actions.

## 4. Measurement

The core keeps one chunk per committed page. A direct keyed list over pages or the complete `map(p => p.items).flat()` expression consumes just the appended chunk. The fast path accepts unique, straight-line keys that read only their own item and position. Duplicate keys take the ordinary numbering path. A reader asking for the entire list materializes it lazily, once for the draft. A refused turn discards its draft.

For a settled projection named `rows`, the core reads `rows.length` directly from the staged field counts in root bindings and derives. A count beside a virtualized list therefore leaves the prefix untouched. Nested region bodies and forward references that must wait for a derive use ordinary evaluation.

`engine/core-plan/src/state/list/work_tests/page_tests.rs` compares a ten-page feed with a forced full-list slice. It checks visits, key comparisons, mounted row identity and the window position, including an empty page and a refresh.

1. **Zero-cost gate (`P9`):** `apps/hello` executable bytes (Apple) and gzip/Brotli bytes (Web) change by `0 B`.
2. **Authoring simplification:** `apps/shop/app.contract` pagination code drops from ~90 lines / 8 state slots / 2 mutations / 8 actions to two `resource ... pages` declarations + `more`/`retry`/`refresh` calls, passing `apps/shop/shop.test.mjs` and `cargo test -p exact-core-engine` with zero regressions.
3. **Incremental append cost (`P1`):** Appending page `k` in a 10-page `list virtualized=true` feed touches `O(|page_k|)` rows with zero tear-down of pages `0..k-1`.
