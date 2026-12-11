# `host/terminal` `render_overlay_grid` puts whole lines into cell `(0, y)`, wrapping narrow terminals and breaking `Inline` cursor tracking

**Status:** Closed
**Systems:** host/terminal (`src/reload.rs`, `src/grid.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Updated `render_overlay_grid` in `host/terminal/src/reload.rs` to place one sanitized grapheme cluster per cell clipped to `cols`, leaving trailing columns as filled background spaces. Added regression coverage in `host/terminal/tests/regressions.rs`.
**Severity:** P1
**Related:** LLP 1184 (asymmetric pairs; boundaries)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

`render_overlay_grid` (`host/terminal/src/reload.rs:394-402`) passes an entire string into a single `grid.put(0, y, text, cols, style, clip)` call (`host/terminal/src/grid.rs:190-206`). `Grid::put` stores the entire untruncated string in `(0, y).text` and marks `(1..cols, y).text = ""`.

### Reachable trigger
1. Trigger any reload error, banner, or toast via `DevReloadDriver::overlay` on an 80-column terminal (for example a 90+-character reload error headline) in inline or fullscreen mode.

### Actual vs. expected
- **Actual:** Strings wider than `cols` overflow past the terminal right margin and wrap onto extra rows, scrolling the terminal and desynchronizing `Inline`'s tracked `live` height and `cursor_row` for all subsequent relative `[NA` redraws; strings shorter than `cols` leave `(1..cols, y)` as empty continuations rather than spaces, leaving the banner background unpainted across the rest of the row.
- **Expected:** Place one sanitized grapheme per cell clipped to `cols`, leaving remaining columns as spaces initialized by `grid.fill`.
