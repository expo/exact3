# Contract lacks a declarative paginated/cursor resource primitive, forcing authors to unroll static `resource p0..pN` slots

**Status:** Closed
**Resolution:** [LLP 1262](../../llp/1262-declarative-paginated-and-cursor-resources.rfc.md) gives each Shop feed one bounded cursor resource. CoreEngine and Static Web dispatch the next page on demand, cancel obsolete requests and keep prior results through failures.
**Systems:** contract/syntax, contract/types, contract/lower, engine/core-engine, web
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1262, LLP 1172 (P1, P9, P11, P17), LLP 1248

## Reproduction at `7736324c1`

The catalog had no resource that could accumulate pages. Authors had to unroll 10–13 separate `resource p0..p12` declarations and chain `p0.items.concat(p1.items)...`. Guarding `p1..p12` with `when p0.hasMore` instead of `when pages > N` caused eager boot-time fetching of all 500 items (8,444 DOM nodes / 12.9 MB Web heap and 594 iOS HTTP hits).

## Verification

- `cargo test -p exact-core-plan --lib page_tests` measures the work to append a page.
- `cargo test -p exact-static-web --test sources-requests paginated_requests_match_core_engine` compares requests, aborts and visible state after every step.
- `python3 apps/shop/generate_data.py --check && bun test apps/shop/shop.test.mjs` exercises collection and search through the last page.
