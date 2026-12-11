# Contract static-data JSON parser panics on `\` followed by multi-byte UTF-8 (and debug-asserts on symlink extension mismatch)

**Status:** Closed
**Systems:** Contract static data parser and CLI source loader (`contract/types/src/static_data.rs`, `contract/cli/src/sources/static_data.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Guarded multi-byte UTF-8 escapes and made `JsonParser::line_col` char-boundary-safe in `contract/types/src/static_data.rs`, and replaced `debug_assert_eq!(format, canonical_format)` with a structured `data-unsupported-format` error (including on cache hits) in `contract/cli/src/sources/static_data.rs`, covered by `static_data_json_invalid_escape_before_utf8_returns_structured_error` and `static_data_symlink_changing_format_category_returns_unsupported_format`.
**Severity:** P1
**Related:** LLP 1184 (Unicode slicing, Boundaries), LLP 1234 D2, P13

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

In `contract/types/src/static_data.rs:697-710, 882-886, 940-945`, `JsonParser::parse_string` reads `esc = bytes[self.pos]` (`0xC3`, the lead byte of `'é'`), advances `self.pos += 1` onto the UTF-8 continuation byte `0xA9`, and then calls `self.err(...)` -> `self.line_col()` -> `&self.src[..self.pos]`, slicing inside a multi-byte UTF-8 character.

Sibling panic (also verified by running, `exit 101`): `contract/cli/src/sources/static_data.rs:190` runs `debug_assert_eq!(format, canonical_format)` when an in-root symlink changes extension category (e.g. `./link.json -> ./real.txt`), even though the comment on line 175 explicitly expects this case.

### Reachable trigger
1. Author `data s: string from "./bad.json"` where `bad.json` contains an invalid escape before a multi-byte UTF-8 character, such as `"\\é"`, and run `contract check` / `exact check`.
2. In a debug build, author `data x from "./link.json"` where `./link.json` is an in-root symlink to `./real.txt`.

### Actual vs. expected
- **Actual:**
  1. Panics (`exit 101`) with `end byte index 3 is not a char boundary; it is inside 'é'`.
  2. Panics (`exit 101`) on `debug_assert_eq!(format, canonical_format)`.
- **Expected:** Advance over multi-byte UTF-8 sequences cleanly (or use char-boundary-safe slicing in `line_col`) and emit a structured `data-invalid-json` diagnostic; return a structured `data-unsupported-format` error instead of `debug_assert_eq!` when a symlink's canonical extension category differs.
