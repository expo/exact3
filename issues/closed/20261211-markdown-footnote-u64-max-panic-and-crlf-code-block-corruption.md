# `markdown`: `Command::Footnote` panics on `u64::MAX` label and CRLF input corrupts `Command::CodeBlock` unwrap and `plain()`

**Status:** Closed
**Systems:** markdown (`markdown/src/edit.rs`, `markdown/src/segment.rs`, `markdown/src/block.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Selected the next footnote number without `u64` overflow in `markdown/src/edit.rs::footnote` (picking the smallest unused positive integer when `u64::MAX` is present) and consumed full `\r\n` or `\n` line endings symmetrically in `markdown/src/edit.rs::code_block` and `markdown/src/segment.rs::plain_in`, covered by `footnote_u64_max_and_crlf_fenced_code_block_boundaries`.
**Severity:** P2
**Related:** LLP 1184 (boundaries, integer overflow, asymmetric line-ending handling)

Verification: verified by running at `72b1785593` (audited at `6de1dc0c0c`).

Two boundary defects exist in `exact_markdown`:

1. **`u64::MAX` footnote overflow (`markdown/src/edit.rs:535`):** `footnote` computes `|n| n + 1` unchecked when selecting the next numeric footnote label.
2. **CRLF fence splitting (`markdown/src/edit.rs:412-416`, `markdown/src/segment.rs:491-498`):** Because `block::scan` (`markdown/src/block.rs:238-242`) strips both `\n` and `\r`, removing `b.range.end + 1` and `b.range.start.saturating_sub(1)` in `code_block` and `block.range.end + 1` in `plain_in` deletes only one byte of a `\r\n` separator, leaving stray `\n` and `\r` bytes.

### Reachable trigger
1. `exact_markdown::edit("[^18446744073709551615]", Range::new(0, 0), Command::Footnote)`
2. `exact_markdown::edit("```\r\nhi\r\n```", Range::new(5, 7), Command::CodeBlock).apply(...)`
3. `exact_markdown::plain("```\r\nhi\r\n```")`

### Actual vs. expected
- **Actual:** `Command::Footnote` panics at `markdown/src/edit.rs:535:76` (`attempt to add with overflow`, wrapping to `[^0]` in release); `Command::CodeBlock` unwrap produces `"\nhi\r"`; `plain()` produces `"\nhi\r\n"`.
- **Expected:** Avoid overflow on `u64::MAX` footnote labels (skipping `u64::MAX` or saturating/picking an unused integer), and consume full `\r\n` line endings symmetrically in `code_block` unwrap and `plain_in`.
