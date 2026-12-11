# Contract lowerer & type checker omit actionable hints for `click`/`tap`, `select=` on `<select>`, computed `border` shorthands, and `option<T> == T`

**Status:** Closed
**Resolution:** Added press/padding/margin/word-break/decoding diagnostic hints in contract/lower/src/{tags,lint}.rs, side-matched longhand and literal-choice hints in contract/lower/src/shorthands.rs, select= refusal on <select> in contract/types/src/component.rs and contract/lower/src/controls.rs, and meaning-preserving option<T> == T hints in contract/types/src/lib.rs. Verified by contract-lower --test authoring_diagnostics.
**Systems:** contract/lower (`tags.rs`, `lint.rs`, `shorthands.rs`, `controls.rs`), contract/types (`component.rs`, `lib.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1116.014, LLP 1248, LLP 1254

Verification: verified by running at `7736324c1`.

Multi-screen authoring audits across 24 Contract builds surfaced four recurring diagnostic gaps that violate P13 ("fail loudly with an actionable fix") and LLP 1116.014 D1 ("every diagnostic a builder's mistake can reach leads with the edit"):

1. **`click` / `on-click` / `tap` / `onTap` / `on-tap` (`contract/lower/src/tags.rs::renamed`):** `tags::renamed` hints `"onClick" | "onPress" => "press"`, but omits `"click"`, `"on-click"`, `"tap"`, `"onTap"`, and `"on-tap"`. Writing `button click=go` produces a bare `` `button` has no attribute `click` `` with no pointer to `press`, causing builders to spend multiple repair turns guessing `on-click` and `tap` before exhausting repair budgets. Likewise `padding-x` / `padding-y` / `margin-x` / `margin-y`, `word-break`, and `decoding` produce bare unknown-attribute refusals without explaining the admitted spelling or why the CSS/HTML attribute is omitted.
2. **`select=` event on `<select>` (`contract/types/src/component.rs`, `contract/lower/src/controls.rs`):** Writing `select value=region select=setRegion` passes element/event admission because `select` is in `HANDLERS` for text/Markdown selection (`MarkdownSelection`). Type checking then tells the author to declare `v: MarkdownSelection` on `setRegion`, sending them into a dead end instead of refusing `select=` on `<select>` and pointing to `change=`.
3. **Computed `border` shorthands (`contract/lower/src/shorthands.rs`):** Writing `` border=`1px solid ${line}` `` or `border=cardBorder` hits `lower-css-shorthand: computed strings cannot be split into longhands` without naming the three longhand attributes (`border-width`, `border-style`, `border-color`, or side-specific `border-bottom-*`) or the literal-choice form `border=(cond ? "1px solid #..." : "1px solid #...")`.
4. **`option<T> == T` comparison (`contract/types/src/lib.rs`):** Comparing `option<string>` with `string` emits only `` cannot compare `option<string>` with `string` `` without suggesting a meaning-preserving rewrite (`x == some(y)` or `match x:` / `case some(v): v == y` / `case none: false`).

### Reachable trigger
1. `button click=go "Go"` -> bare `` `button` has no attribute `click` ``.
2. `select value=v select=setV aria-label="Region": option "US" value="us"` -> demands `MarkdownSelection`.
3. `column border=cardBorder:` -> refuses without naming `border-width`/`border-style`/`border-color`.
4. `if maybeStr == "ok":` where `maybeStr: string?` -> refuses without suggesting `some(...)` or `match`.

### Expected
1. Hint `"click" | "on-click" | "tap" | "onTap" | "on-tap" => "press"`, `"padding-x" => "padding-inline"`, `"padding-y" => "padding-block"`, `"margin-x" => "margin-inline"`, `"margin-y" => "margin-block"`, plus honest refusal explanations for `word-break` (explaining `overflow-wrap` and how `break-all` differs) and `decoding` (hosts decode off-main-thread automatically).
2. Refuse `select=` on `<select>` before payload inference with an explicit hint to use `change=`.
3. Include the exact side-matched longhands (`border-width`/`border-style`/`border-color` or `border-<side>-*`) and literal-choice alternative in `lower-css-shorthand`.
4. Hint `x == some(y)` or `match x:` when `==`/`!=` compares `option<T>` with `T` (preserving `none` semantics).
