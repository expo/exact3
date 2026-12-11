# `RouteIndex` clobbers enum-disjoint capture routes and fails to backtrack from literal branch to `Text` capture

**Status:** Closed
**Systems:** Location route index (`location/src/model.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Changed `PatternNode` to retain all candidate rows (`rows: Vec<usize>`) and updated `RouteIndex::find` to verify capture kinds (`row_path_captures_match`) before committing, backtracking across literal and capture branches while preserving the first candidate as fallback for `Reason::Type` diagnostics; added regression test in `location/src/model.rs`.
**Severity:** P1
**Related:** LLP 1184 (Data-structure invariant, Route matching soundness), LLP 1212 D1

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`RouteIndex` in `location/src/model.rs:344-380, 592-613` breaks reachability for disjoint typed routes that `Routes::new` admits:
1. `index.insert` stores a single `node.row: Option<usize>` per capture slot, so a second route with a disjoint `Enum` capture at the same position overwrites the first route's row.
2. `RouteIndex::find` commits to a matching literal branch without backtracking to a sibling `Text` capture when the literal branch's typed capture fails to parse.

### Reachable trigger
1. Construct a `Routes` table with Route 0 `/items/:status` (`Enum(&["open", "closed"])`) and Route 1 `/items/:kind` (`Enum(&["book", "pen"])`), then call `table.open("/items/open")`.
2. Construct a `Routes` table with Route 0 `/:a/x` (`Text`) and Route 1 `/foo/:b` (`Bool`), then call `table.open("/foo/x")`.

### Actual vs. expected
- **Actual:**
  1. `Routes::new` accepts both routes, `index.insert` overwrites `node.row = Some(1)`, and `table.open("/items/open")` fails with `Reason::Type("kind")`.
  2. `Routes::new` accepts both routes, `RouteIndex::find` takes literal `"foo"` into Route 1 without backtracking, and `table.open("/foo/x")` fails with `Reason::Type("b")`.
- **Expected:** Preserve all disjoint capture candidates in `RouteIndex` and backtrack across literal/typed branches on capture type mismatch so every route admitted by `Routes::new` is reachable and round-trips (`table.open("/items/open")` matches Route 0; `table.open("/foo/x")` matches Route 0 with `a = "foo"`).
