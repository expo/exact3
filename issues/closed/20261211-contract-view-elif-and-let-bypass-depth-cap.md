# Contract view `elif` chains and `view` `let` sequences bypass the 256-site `syntax-view-depth` cap

**Status:** Closed
**Systems:** Contract view parser (`contract/syntax/src/parser/view.rs`, `contract/syntax/src/parser/vnext.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Converted `node_if` in `contract/syntax/src/parser/view.rs` to loop over `elif` chains while enforcing the 256-site `syntax-view-depth` cap and added `view_depth` tracking to `view_rest_let` in `contract/syntax/src/parser/vnext.rs`, covered by `view_elif_chains_and_view_let_sequences_enforce_depth_cap`.
**Severity:** P2
**Related:** LLP 1184 (Stack depth, Copy-paste drift)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Unlike `stmt_if_kw` in `contract/syntax/src/parser/blocks.rs:255-263` (which enforces `stmt_depth`), two recursive view-parsing paths omit `self.view_depth` checks:
- `node_if` (`contract/syntax/src/parser/view.rs:60-72`) recurses directly on `elif` without incrementing/checking `self.view_depth`.
- `view_rest_let` (`contract/syntax/src/parser/vnext.rs:101-111`) recurses from `view_rest` across `let` bindings without checking `self.view_depth`.

### Reachable trigger
Pass a Contract file containing 400 chained `elif` branches or 300 sequential `let` bindings inside a `view:` block (or several thousand to exhaust the native stack) to `parse()` / `exact fmt` / `exact check`.

### Actual vs. expected
- **Actual:** 400 `elif` branches or 300 `let` bindings succeed in `parse()` and `exact fmt`, building a 300-400-deep `Node::When` / `Node::Let` AST (whereas 260 nested `if` blocks are rejected with `syntax-view-depth`), and deeper inputs overflow the native stack.
- **Expected:** Enforce the 256-site `syntax-view-depth` cap (or flatten `elif`/`let` iteratively) so neither construct can bypass the depth limit or overflow the stack.
