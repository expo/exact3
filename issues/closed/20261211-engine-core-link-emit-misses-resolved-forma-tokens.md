# `exact_core_link::emit` matches raw Forma token names while `core-plan` resolves fixed tokens before calling `parse`

**Status:** Closed
**Systems:** Core link product codegen and core plan style resolution (`engine/core-link/src/lib.rs`, `engine/core-plan/src/paint.rs`, `engine/core-plan/src/translate.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `style_guard_for` in `engine/core-link/src/lib.rs` to match both the raw Forma token name and its `theme_fixed_literal` resolved value (`matches!(v.as_str(), Some(raw | resolved))`), so product admission and `paint::prepare` match resolved fixed Forma tokens.
**Severity:** P1
**Related:** LLP 1184 (Asymmetric pairs, Two sources of truth), LLP 1095

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, emitted Rust code verified by running; product admission/runtime path verified by reading).

`style_entries` in `engine/core-link/src/lib.rs:1219-1231` emits match arms keyed only on raw Forma token names for paint and linked-literal styles. At product admission and runtime, however, `translate::binding_in` (`engine/core-plan/src/translate.rs:125-138, 193-194`) and `paint::prepare` (`engine/core-plan/src/paint.rs:822-829`) resolve fixed Forma tokens to their underlying literal values before invoking the generated `parse` closure. (Existing `product_native.rs` tests exercise dynamic `admit_ios` rather than `emit_native` plus product admission.)

### Reachable trigger
1. Compile a Contract app using fixed Forma tokens on paint properties, e.g. `border-radius="sample.radius" background-color="sample.accent"` where `sample.accent = #2563eb` (`scheme=fixed`) and `sample.radius = 12px`.
2. Run `exact_core_link::emit(&plan)` (as used by Apple and Android product builds) and boot/admit the emitted product links.

### Actual vs. expected
- **Actual:** `emit(&plan)` emits match arms checking only raw token names (`raw_accent=true`, `resolved_accent=false`, `raw_radius=true`, `resolved_radius=false`). When `translate::binding_in` and `paint::prepare` pass resolved values (`"#2563eb"`, `"12px"`) into `parse`, the generated arms fail to match, causing product admission to fail with `style.value-unlinked` or silently dropping paint styles.
- **Expected:** Emit match guards for the resolved fixed Forma token values (or both raw and resolved values, matching `engine/core-plan/src/baked.rs:283-293`), consistent with commit `320fe99fc5`.
