# Unmemoized and unbounded recursion in `resolve_one_style` causes super-linear compile times and stack growth

**Status:** Closed
**Systems:** Contract syntax normalization (`contract/syntax/src/normalize_vnext.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Memoized resolved styles and inheritance depths in `resolve_one_style` in `contract/syntax/src/normalize_vnext.rs` and enforced a 64-level `syntax-style-depth` cap, covered by `style_inheritance_is_memoized_and_enforces_depth_cap`.
**Severity:** P2
**Related:** LLP 1184 (Quadratic/cubic work, Stack depth)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, timing measured across N = 50, 150, 300; unbounded stack depth verified by reading).

`resolve_one_style` in `contract/syntax/src/normalize_vnext.rs:458-502` recurses over the raw `&map` on every lookup instead of consulting the already-computed `resolved` map, and enforces no recursion depth cap.

### Reachable trigger
Compile a Contract file containing a chain of `N` derived styles (`style S{k} = S{k-1} with:`).

### Actual vs. expected
- **Actual:** Performs `O(N^2)` recursive calls and `O(N^3)` attribute clones (measured: `N=50` takes 9.5 ms, `N=150` takes 23.8 ms, `N=300` takes 86.4 ms), and deep chains risk overflowing the native stack.
- **Expected:** Memoize resolved styles by reading from `resolved` during recursion (achieving linear traversal) and enforce a bounded inheritance depth limit.
