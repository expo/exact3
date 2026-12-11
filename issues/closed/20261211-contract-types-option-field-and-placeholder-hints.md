# Contract compiler omits actionable diagnostics for `placeholder` (`has no empty value`) and `option<T>` field access on mutation replies

**Status:** Closed
**Resolution:** Added actionable `match` unwrap hints when field access targets `option<Record>` in `contract/types/src/lib.rs` and named the offending field/type in `contract/types/src/placeholder.rs::missing_zero_detail`. Verified by `option_record_field_access_and_placeholder_zero_give_actionable_hints`.
**Systems:** contract/types (`placeholder.rs`, `checks.rs`), contract/lower
**Author:** audit
**Date:** 2026-12-11
**Severity:** P3
**Related:** LLP 1248, LLP 1054.000.002

Verification: verified by running at `f7adcab36`.

When authoring multi-screen apps with `resource ... else empty()` and `mutation m as shape Reply`, two type errors currently emit terse messages without telling the author the Contract spelling to fix them:

1. **`contract/types/src/placeholder.rs:80`:** When a resource's declared shape has an unresolved/unknown field type (or cascades from an earlier type error), `build()` emits only `` `<name>` has no empty value `` without naming which field or type lacked a zero value (for example, an action field or an unknown type name inside the record).
2. **Mutation reply access (`option<Reply>` has no fields):** Because a `mutation m as shape Reply` evaluates to `option<Reply>` (`none` before the mutation has succeeded), authors naturally write `if m.orderId != ""` or `text m.orderId`, which fails with `` `option<CheckoutReply>` has no fields `` without hinting that mutation values are `option<T>` and must be unwrapped with `match m:` / `case some(r):` / `case none:`.

### Reachable trigger
1. Declare `mutation checkout as shape CheckoutReply` and read `checkout.orderId` in `view:`.
2. Declare a record type with an unknown/uninstantiable field type and use `resource r = load() as shape BadType else empty()`.

### Actual vs. expected
- **Actual:** Emits `` `option<CheckoutReply>` has no fields `` and `` `r` has no empty value `` with no remediation hint.
- **Expected:**
  1. When field access targets `option<Record>` where `Record` *does* have that field, suggest unwrapping with `match x:` / `case some(v): v.<field>` (or `when` / `some`).
  2. When `placeholder::zero` returns `None`, name the offending field path and type (e.g., `field \`x\` of type \`...\``) so the author can repair it directly.
