# `format_slate` (`exact fmt --canonical`) breaks valid `base with { ... }`, `not`/`and`/`or` fields, and nested templates

**Status:** Closed
**Systems:** Contract canonical formatter (`contract/syntax/src/fmt_slate.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `contract/syntax/src/fmt_slate.rs` to skip keyword-to-operator rewrites before `:`, detect arbitrary spacing and parenthesized bases before `with {`, pop `KeepBraced` when closing `})` inside delimiter tracking, and use `lexer::template_literal_end` for nested template scanning, covered by `format_slate_handles_multiline_with_keywords_as_fields_and_nested_templates`.
**Severity:** P2
**Related:** LLP 1184 (Asymmetric pairs, Implicit state machine, Copy-paste drift), LLP 1248 D3, LLP 1249 D1.3

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, all cases reproduced via `exact fmt --canonical` on `contract check`-clean files).

`format_slate` in `contract/syntax/src/fmt_slate.rs:84-118, 170-186, 305-337, 877-880, 937-940, 1023-1026, 1050-1053` corrupts or refuses five classes of valid Contract syntax:
1. Multi-line `(\n p\n ) with {\n x: 3\n }`: line 176 rewrites `) with {` to `) with:`.
2. `item with{\n a: 3\n }` or `item with  {\n a: 3\n }`: line 305 (`ends_with(" with {")`) misses spacing variations and rewrites `{` to `:`.
3. `xs.map((r) => r with {\n x: 2\n })`: pushes `KeepBraced` and sets `paren_depth = 1`; the closing `})` decrements `paren_depth` without popping `KeepBraced`, leaving the rest of the file stuck in `KeepBraced`.
4. `type Flags = { not: bool, and: bool, or: bool }` and `f with { not: false }`: `rewrite_tokens_slate` checks `next_is_eq` (`=`) but not `next_is_colon` (`:`), rewriting field label `not:` to `!:`.
5. Nested template `` text `${`https://example.com`}` ``: `split_line_comment` toggles a single `bool in_tpl` and splits on `//` inside the inner template.

### Reachable trigger
Run `exact fmt --canonical` on any `contract check`-clean file containing one of the five constructs above.

### Actual vs. expected
- **Actual:**
  - Cases 1 and 2 fail with `[syntax-expected-newline]`.
  - Case 3 leaves subsequent `column` / `if true` block headers uncanonicalized (missing `:`) for the remainder of the file.
  - Case 4 fails with `[syntax-expected-name] expected a name, found \`!\``.
  - Case 5 fails with `[fmt-slate-tree-change]`.
- **Expected:** Handle arbitrary spacing and parenthesized bases before `with { ... }`, pop `KeepBraced` cleanly when closing `})`, skip keyword-to-operator rewrites before `:`, and track template literal nesting depth in `split_line_comment`.
