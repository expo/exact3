# `Plan::check_code` panics on `c.offset + c.len` overflow or out-of-bounds `Code`

**Status:** Closed
**Systems:** Plan bytecode verifier (`plan/build/check_code.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated generated `Plan::check_code` in `plan/build/check_code.rs` to compute `c.offset.checked_add(c.len)` and slice via `self.code.get(...)`, returning `Err(CodeError::Truncated { pc: 0 })` on overflow or out-of-bounds ranges.
**Severity:** P3
**Related:** LLP 1184 (Integer overflow, Boundaries)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`Plan::check_code` (`plan/build/check_code.rs:17`) adds `c.offset + c.len` without checked arithmetic and slices without bounds validation.

### Reachable trigger
Call public `plan.check_code(Code { offset: u32::MAX, len: 1 })` (or any `Code` whose `offset + len` exceeds the bytecode buffer).

### Actual vs. expected
- **Actual:** Panics with `attempt to add with overflow` in debug builds (or slice index out of bounds in release).
- **Expected:** Use `checked_add` and slice bounds checks, returning `Err(CodeError::Truncated { pc: 0 })` cleanly.
