# `host/terminal` `Grid::put`, `Grid::fill`, and `Grid::blit_rows` leave broken halves of 2-column wide graphemes

**Status:** Closed
**Systems:** host/terminal (`src/grid.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Added `Grid::clear_split_wide` and boundary cleanup in `Grid::put`, `Grid::fill`, and `Grid::blit_rows` so overwriting either half of an existing multi-column grapheme neutralizes the surviving lead or continuation cell to `" "`. Added unit regressions in `host/terminal/src/grid.rs`.
**Severity:** P1
**Related:** LLP 1184 (incomplete reset; Unicode and wide-char boundaries)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`Grid::put`, `Grid::fill`, and `Grid::blit_rows` (`host/terminal/src/grid.rs:147-206`) overwrite target cells without neutralizing the companion half of any previously painted 2-column wide grapheme (`text` at `(x, y)` paired with continuation `""` at `(x + 1, y)`).

### Reachable trigger
1. Paint a 2-column CJK or emoji character at `(x, y)` (occupying `(x, y)` and `(x + 1, y)`).
2. Overwrite either `(x, y)` or `(x + 1, y)` via a modal border, overlay, `Grid::fill`, `Grid::put`, or `Grid::blit_rows` with a 1-column character.

### Actual vs. expected
- **Actual:** Overwriting `(x + 1, y)` leaves the 2-column lead glyph at `(x, y)` immediately followed by the narrow glyph, shifting the terminal cursor right by +1 column for the remainder of the row. Overwriting `(x, y)` leaves an orphaned `""` continuation at `(x + 1, y)`, causing `Grid::diff` to back up and emit 1 column of text for 2 grid cells, shifting the rest of the run left by -1 column.
- **Expected:** Whenever `Grid::put`, `Grid::fill`, or `Grid::blit_rows` overwrites one half of an existing 2-column grapheme, neutralize the surviving lead or continuation cell to `" "`.
