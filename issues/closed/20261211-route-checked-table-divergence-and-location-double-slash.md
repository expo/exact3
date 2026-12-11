# `CheckedTable` diverges from `Table::matches` on multi-param `allowed_values`, `Table::check` false-shadows, and `location_of` emits `"//posts/42"`

**Status:** Closed
**Systems:** Route table matching and location URL normalization (`route/src/table.rs`, `location/src/url.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Stored closed `allowed_values` domains as constrained parameter entries on `PatternNode` in `route/src/table.rs` so `CheckedTable` matches every valid cross-combination identically to `Table::matches`, updated `Table::check` shadow analysis (`is_shadowed`) to account for finite `allowed_values` domains, and avoided doubling a leading slash in `location_of` (and matching JS `locationOf` / `route/tests/corpus.json`); added regression tests in `route/src/table.rs` and `location/src/url.rs`.
**Severity:** P2
**Related:** LLP 1184 (Asymmetric pairs, Index-vs-scan parity)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Three route/location matching and URL-parsing defects:
1. **`route/src/table.rs:84-94, 271-285` (`pattern_index`):** Substitutes the same single candidate value into every `:param` slot simultaneously instead of taking the Cartesian product (or scanning indexed parameters independently), causing `CheckedTable` to miss valid cross-combinations.
2. **`route/src/table.rs` (`Table::check`):** Ignores `allowed_values` during shadow detection, falsely rejecting non-overlapping literal or catch-all routes as `route-shadowed`.
3. **`location/src/url.rs:66` (`location_of`):** Prepends a leading slash onto scheme-relative paths that already begin with `/`, turning custom-scheme paths like `myapp:/posts/42` into protocol-relative double-slash strings.

### Reachable trigger
1. Define route `/:a/:b` with `allowed_values: Some(["x", "y"])`, then compare `table.matches("/x/y")` against `CheckedTable::new(table, true)?.matches("/x/y")`.
2. Call `Table::check` on routes whose parameter `allowed_values` make them disjoint from a following literal or catch-all route.
3. Call `location_of("myapp:/posts/42")` and pass the result to `Routes::open`.

### Actual vs. expected
- **Actual:**
  1. `table.matches("/x/y")` returns `true`, while `CheckedTable::new(table, true)?.matches("/x/y")` returns `false` (only `/x/x` and `/y/y` are indexed).
  2. `Table::check` falsely reports `route-shadowed`.
  3. `location_of("myapp:/posts/42")` returns `"//posts/42"`, which `Routes::open` rejects.
- **Expected:** Keep `CheckedTable::matches` strictly equivalent to `Table::matches` across multi-param `allowed_values`, account for `allowed_values` in `Table::check` shadow analysis, and have `location_of("myapp:/posts/42")` return `"/posts/42"`.
