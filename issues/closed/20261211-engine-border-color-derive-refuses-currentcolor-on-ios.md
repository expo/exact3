# iOS Format-7 admission refuses `border="1px solid" border-color=<derive>` with `paint.border-current-colour`

**Status:** Closed
**Resolution:** Unwrapped bounded Opcode::LoadDerive chains in engine/core-plan/src/code.rs::domain::values and tracked PaintValue::Current per border side in declaration order in engine/core-plan/src/{translate,lib}.rs. Verified by exact-core-link --test product_native closed_explicit_border_color_admits_without_current_color_and_seed_refuses.
**Systems:** engine/core-plan (`lib.rs`, `code.rs`, `translate.rs`), engine/core-link
**Author:** audit
**Date:** 2026-12-11
**Severity:** P2
**Related:** LLP 1190, LLP 1248

Verification: verified by running at `7736324c1`.

When an author writes a static border shorthand combined with a dynamic `derive`-backed border color (for example `derive line = darkMode ? "#334155" : "#e2e8f0"` and `column border="1px solid" border-color=line:`), `contract` compiles the plan cleanly, but `exact-apple-tool build simulator` refuses it at Format-7 admission with:

`iOS core engine cannot admit plan: implement missing format-7 constructs: {"paint.border-current-colour": N}`

### Root cause
Two bugs combine in `engine/core-plan/src/{translate.rs,code.rs,lib.rs}`:
1. `border="1px solid"` expands to a literal `BorderColor* = "currentcolor"` binding followed by the explicit `border-color=line` binding (`Opcode::LoadDerive`).
2. `code::domain::values` only inspects direct `Opcode::LoadSlot` or inline `JumpIfFalse` bytecodes in `b.expr`; when `b.expr` is a direct `Opcode::LoadDerive` pointing to a closed-arm derive (`darkMode ? "#334155" : "#e2e8f0"`), `code::guarded_values` returns `None`, so `box_style.fixed_border_colours` stays unset for those sides. Meanwhile `translate.rs:137` does not distinguish `PaintValue::Current` from explicit fixed colors if an earlier binding had literal `currentcolor`, and a later computed `LoadDerive` with closed explicit color arms fails to mark `fixed_border_colours`.

### Reachable trigger
```contract
component App:
  state dark = false
  derive line = dark ? "#334155" : "#e2e8f0"
  view:
    column border-width=1 border-style="solid" border-color=line:
      text "Hi"
```
and
```contract
component App:
  state dark = false
  derive line = dark ? "#334155" : "#e2e8f0"
  view:
    column border="1px solid" border-color=line:
      text "Hi"
```

### Expected
1. `code::domain::values` follows direct `Opcode::LoadDerive` chains (bounded against cycles) so closed-arm derives like `derive line = dark ? "#334155" : "#e2e8f0"` are recognized as finite explicit color choices.
2. In `engine/core-plan/src/lib.rs`, `fixed_border_colours` tracks the final effective border color binding per side in declaration order: an explicit color sets the side's bit, while `PaintValue::Current` (`currentcolor`) clears it rather than setting it — so `border="1px solid"` alone still triggers `paint.border-current-colour` (preserving the W1 refusal), while `border="1px solid" border-color=line` (and `border-width=1 border-style="solid" border-color=line`) admits cleanly on iOS.
