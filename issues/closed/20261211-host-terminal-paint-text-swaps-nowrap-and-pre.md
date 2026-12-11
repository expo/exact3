# `host/terminal` `paint_text` swaps `white-space` wire codes for `nowrap` (`1`) and `pre` (`2`)

**Status:** Closed
**Systems:** host/terminal (`src/paint.rs`, `src/measure.rs`), engine/core (`src/style_ir/typography.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Fixed `preserve_ws` in `host/terminal/src/paint.rs` (`paint_text`) to `ws == 2 || ws == 3` (`pre` and `pre-wrap`), matching `CellPlatform::measure` and `engine/core/src/style_ir/typography.rs`. Added regression coverage in `paint.rs`.
**Severity:** P1
**Related:** LLP 1184 (closed vocabularies; copy-paste drift; two sources of truth), RULES.md P11

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`engine/core/src/style_ir/typography.rs:29-38` defines `white-space` wire values as `0=normal, 1=nowrap, 2=pre, 3=pre-wrap, 4=pre-line`. `host/terminal/src/paint.rs:566-568` computes `let preserve_ws = ws == 1 || ws == 3;`, which preserves whitespace for `nowrap` (`1`) and collapses whitespace for `pre` (`2`), contradicting `CellPlatform::measure` (`host/terminal/src/measure.rs:166-169`) and `host/linux/src/paint.rs:404-410`.

### Reachable trigger
1. Render any terminal app using `white-space="pre"` (for example `apps/vim`, `apps/llp`, or `apps/harness`) with multiple spaces or indentation, or using `white-space="nowrap"` (`apps/llp`) with collapsible spaces.

### Actual vs. expected
- **Actual:** `white-space="pre"` collapses spaces and mismatches measured widths, while `white-space="nowrap"` preserves raw spaces instead of collapsing them.
- **Expected:** Set `let preserve_ws = ws == 2 || ws == 3;` in `host/terminal/src/paint.rs:567`.
