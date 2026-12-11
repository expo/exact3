# Pre-existing `main` gate failures (`apple-session-lib` and `static-web-events-subset`) block `scripts/queue submit` for `engine/core`, `contract`, and `web` fixes

**Status:** Open
**Systems:** `apple/src/tests.rs` (`apple-session-lib`), `web/ratchets/reach.toml` (`static-web-events-subset`)
**Author:** dogfood
**Date:** 2026-12-10
**Severity:** P1

### Summary
On pure `main` (`7d3744c2f`), two blocking gate units already fail before any new changes are applied:
1. `cargo test -p exact-apple-session --lib styled_selected_with_lists_registry_emits_row_pairs_while_without_lists_emits_none` fails with:
   `boot_styled_selected without select_lists must emit 0 pairs`
2. `cargo test -p exact-static-web --test events reach_fixture_and_helper_cost` fails with:
   `REACH_DOCUMENT=27076 raw, 8119 Brotli; script 26464 raw, 7949 Brotli` vs `web/ratchets/reach.toml` (`raw = 26609, brotli = 7942`).

Because `scripts/queue submit` selects `static-web-events-subset` and/or `apple-session-lib` on changes to `web/`, `contract/`, and `engine/core/`, clean verified fixes on those paths cannot land on `main` via the merge queue until those two `main` regressions are resolved.
