# Contract lacks a declarative paginated/cursor resource primitive, forcing authors to unroll static `resource p0..pN` slots

**Status:** Open
**Systems:** contract/syntax, contract/types, contract/lower, engine/core-engine, web
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1262, LLP 1172 (P1, P9, P11, P17), LLP 1248

Verification: verified by running at `7736324c1`.

When building paginated feeds or catalogs (e.g. "load 40 products per page, click Load More to append the next 40"), Contract's declarative `resource` has no cursor/page-accumulation primitive. Authors routinely unroll 10–13 separate `resource p0..p12` declarations and chain `p0.items.concat(p1.items)...`. Worse, authors sometimes guard `p1..p12` with `when p0.hasMore` instead of `when pages > N`, causing eager boot-time fetching of all 500 items (8,444 DOM nodes / 12.9 MB Web heap and 594 iOS HTTP hits).

### Scope & next step
Per five-seat blind panel consensus (92–96% confidence), do **not** rush an ad-hoc hack: design a dedicated LLP RFC for a single general paginated/cursor resource form (`P17`) with demand-driven `P1`/`P9` appends, reset-on-query-change semantics, keyed list / virtualized window integration, and identical Web + native `CoreEngine` semantics (`P11`).

### RFC status
Drafted and panel-reviewed as `llp/1262-declarative-paginated-and-cursor-resources.rfc.md` (with Pass 1 reviews under `llp/reviews/rfc-2026-12-11-1262-r1.seat-{a..e}.md`). Keep this ticket open until Slices 1–3 of LLP 1262 are implemented.
