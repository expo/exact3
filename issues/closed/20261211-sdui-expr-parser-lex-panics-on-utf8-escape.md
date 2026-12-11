# SDUI `expr_parser::lex` panics on `\` followed by multi-byte UTF-8

**Status:** Closed
**Systems:** SDUI server expression lexer (`sdui/server/src/expr_parser.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Decoded the escaped character in `expr_parser::lex` via `input[i..].chars().next()` and advanced `i` by `ch.len_utf8()` (and rendered unexpected non-ASCII characters via `chars().next()`); added regression test in `sdui/server/tests/widgets.rs`.
**Severity:** P1
**Related:** LLP 1184 (Unicode slicing, Boundaries), LLP 1210.000 D4.2, P13

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

`expr_parser::lex` in `sdui/server/src/expr_parser.rs:153-165` advances by a single byte after `\` inside a string literal and then slices `&src[i..]` at line 162, landing in the middle of a multi-byte UTF-8 code point.

### Reachable trigger
Call:

```rust
JsonlCompiler::new().feed_line(
    r#"{"op":"node","id":"n","parent":"root","kind":"text","text":"{\"\\é\"}"}"#,
)
```

### Actual vs. expected
- **Actual:** Panics at `sdui/server/src/expr_parser.rs:162:39`: `start byte index 3 is not a char boundary; it is inside 'é'`.
- **Expected:** Advance by the full `char::len_utf8()` after `\` and return a normal parse result or structured diagnostic error without panicking.
