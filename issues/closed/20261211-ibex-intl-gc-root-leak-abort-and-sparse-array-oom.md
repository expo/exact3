# `js/ibex/src/intl.rs`: GC root leak aborts host (`SIGABRT`), sparse-array host OOM DoS, and unrooted `HeapPtr32` across GC calls

**Status:** Closed
**Systems:** Ibex `Intl` host bindings (`js/ibex/src/intl.rs`, `js/ibex/src/web_events.rs`, `js/ibex/src/host.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Migrated temporary GC roots in `intl.rs`, `web_events.rs`, and `host.rs` to RAII `RootScope` and rooted every `HeapPtr32`/`Value` across allocating VM calls; replaced `ListFormat.format` with fuel- and `charge_aux`-bounded ECMA-402 `StringListFromIterable` (enforcing `[Symbol.iterator]`, string-element checks, and `IteratorClose`); added eager `DateTimeFormat` IANA `timeZone` validation; and used ECMA-262 `to_number` / `to_string_val` coercions across `Intl` formatters.
**Severity:** P1
**Related:** LLP 1184 (Memory safety, GC rooting, Unbounded allocation, Containment), LLP 1208 D5 Bar 3

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`, GC root-leak `SIGABRT` and ECMA-402 edge cases verified by running; OOM and unrooted `HeapPtr32` bugs verified by reading).

`js/ibex/src/intl.rs` violates moving-GC rooting and memory-containment invariants, with sibling GC rooting bugs in `web_events.rs` and `host.rs`:
1. **GC root leaks (`SIGABRT`):** `DateTimeFormat`, `PluralRules`, `ListFormat`, and `RelativeTimeFormat` constructors (`js/ibex/src/intl.rs:322-332, 381-390, 411-430, 463-485`) leak `r_opts` on early `?` error returns, and `make_formatter_obj` (`intl.rs:214-223`) leaks `r_obj` on `?` while leaving `fn_val` unrooted across `put_own_prop_unchecked`.
2. **Sparse-array host OOM & unrooted pointer (`js/ibex/src/intl.rs:442-447`):** `ListFormat.format` calls `Vec::with_capacity(array_len(vm, ptr))` on guest arrays (bypassing `max_heap_bytes`) and holds `ptr` unrooted across `vm.format_value(item)` (which can trigger moving GC).
3. **Sibling unrooted handles / root leaks:** `js/ibex/src/web_events.rs:124-128, 149-168` leaves `getter`, `pair`, `tag_s`, and `fn_ptr` unrooted across allocating VM calls and leaks `r_protos` on `?` in `install_web_events`; `js/ibex/src/host.rs:479-481` leaves `ab_live` unrooted before `settle_promise`.
4. **ECMA-402 validation bugs in `intl.rs` (verified by running):** `new Intl.DateTimeFormat("en-US", { timeZone: "Bogus/Zone" })` succeeds instead of throwing `RangeError` eagerly; `new Intl.NumberFormat("en-US").format("42")` and `.format(null)` both return `"NaN"` (missing `ToNumber`); `new Intl.ListFormat("en-US").format({ 0: "a", length: 1 })` returns `""` instead of enforcing the iterable protocol / `TypeError`.

### Reachable trigger
1. Evaluate guest JS: `try { new Intl.DateTimeFormat("en-US", { dateStyle: "bad" }); } catch (e) {}`.
2. Evaluate guest JS: `const a = []; a.length = 4_000_000_000; new Intl.ListFormat("en-US").format(a)`.

### Actual vs. expected
- **Actual:**
  1. Host process aborts immediately (`rc = -6`, `SIGABRT`) inside `ibex-vm/src/host.rs:1259`: `assertion left == right failed: dispatch_native(InvokeHostCap) leaked GC roots (before=7, after=8)`.
  2. `ListFormat.format` attempts `Vec::with_capacity(4_000_000_000)` (~96 GB host allocation outside `max_heap_bytes`) and uses an unrooted `HeapPtr32` across allocating `vm.format_value(item)` calls.
- **Expected:** Unroot every temporary root via RAII/cleanup on all error paths, root all `HeapPtr32` values across VM allocations, bound `ListFormat.format` iteration/allocation to actual elements within containment budgets, and enforce ECMA-402 `timeZone`, `ToNumber`, and iterable semantics.
