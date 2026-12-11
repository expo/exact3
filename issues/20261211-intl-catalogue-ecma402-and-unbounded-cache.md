# `IntlCatalogue` ECMA-402 bugs: `PluralRules.select(NaN)` throws, default `max=3` missing, non-finite drops affixes, unbounded cache

**Status:** Open
**Systems:** JS Intl catalogue (`js/intl/src/catalogue.rs`)
**Author:** audit
**Date:** 2026-12-11
**Severity:** P1
**Related:** LLP 1184 (Boundaries, Unbounded growth, Spec compliance), LLP 1198 D4, LLP 1208 D5, ECMA-402 §15.1.3, ECMA-402 §16.5.2

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`js/intl/src/catalogue.rs:180-185, 236-268, 530, 634-652` has four ECMA-402 and memory-containment bugs (note: ICU4X `CurrencyFormatter` does format USD fractions correctly, e.g. `12.5 -> "$12.50"` and `12.345 -> "$12.35"`, so only the four behaviors below are broken):
1. `select_plural` rejects `NaN` / non-finite inputs instead of returning `"other"`.
2. `format_number` for default decimal formatting lacks the ECMA-402 §15.1.3 default `maximumFractionDigits = 3`.
3. Non-finite inputs short-circuit before locale/option validation and drop currency/percent affixes.
4. `IntlCatalogue` and `CollatorCatalogue` store entries in unbounded, uncanonicalized `HashMap`s across stateless turns on a single `IbexEngine`.

### Reachable trigger
1. `cat.select_plural("en-US", PluralKind::Cardinal, f64::NAN)`
2. `cat.format_number("en-US", &NumberOptions::default(), 1.23456)`
3. `cat.format_number("en-US", &usd_opts, f64::INFINITY)`
4. Guest JS loop: `new Intl.NumberFormat("en-US-x-" + i)` across turns on one `IbexEngine`.

### Actual vs. expected
- **Actual:**
  1. Returns `Err("invalid decimal NaN: ...")` (JS `RangeError`).
  2. Returns `"1.23456"` instead of `"1.235"`.
  3. Returns `"∞"` without the `$` currency affix (and skips locale/option validation).
  4. Host `HashMap` caches grow without bound outside `max_heap_bytes`.
- **Expected:** Return `"other"` for `NaN`/`Infinity` in `select_plural` (ECMA-402 §16.5.2), default `maximumFractionDigits = 3` for decimal formatting (ECMA-402 §15.1.3), preserve currency/percent affixes and validate options before formatting non-finite values, and bound/canonicalize formatter and collator caches.
