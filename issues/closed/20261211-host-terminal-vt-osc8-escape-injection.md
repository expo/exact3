# `host/terminal` permits VT and OSC 8 escape-sequence injection via URLs, field text, and reload overlays

**Status:** Closed
**Systems:** host/terminal (`src/grid.rs`, `src/paint.rs`, `src/host.rs`, `src/reload.rs`, `src/measure.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Rejected URLs containing C0/C1 control characters in `Grid::link` and `Grid::link_to`, sanitized control characters in `paint_field`, `handle_paste`, `handle_field_key`, and `render_overlay_grid`, and rejected any grapheme cluster containing a control character in `cluster_cols` (`measure.rs`). Added unit and integration regressions in `grid.rs`, `measure.rs`, `paint.rs`, and `tests/regressions.rs`.
**Severity:** P1
**Related:** LLP 1184 (trust boundaries; Unicode escaping), LLP 1101 D7

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Despite `host/terminal/src/grid.rs:4-5` (`LLP 1101 D7`) and `raster.rs:163-176` (`sanitize_scalar`), three output paths emit raw C0/C1 control characters and escape bytes straight to stdout:

1. **OSC 8 hyperlink URL injection (`grid.rs:234-244`, `paint.rs:571-574, 689-694`):** `Grid::link_to` interpolates `url` verbatim into `"\x1b]8;;{url}\x1b\\"`. Any `<link href=...>` or Markdown `[text](url)` containing ``, ``, or C0/C1 control bytes terminates the OSC 8 sequence and injects arbitrary terminal escape sequences (such as `OSC 52` clipboard writes).
2. **Field paste and bound text control injection (`host.rs:1458-1476`, `paint.rs:811-945`):** `handle_paste` strips only `` and `
`; `paint_field` (`paint.rs:826, 900, 918, 939`) computes `UnicodeWidthStr::width("\x1b").clamp(1, 2)` as `1` and writes raw `` into grid cells, which `Grid::diff`/`row_sgr` writes verbatim to stdout. Bound `value` and `placeholder` strings carrying control bytes do the same.
3. **Reload overlay diagnostics (`reload.rs:394-402`):** `render_overlay_grid` writes `headline` and `details` raw into `grid.put(...)` without stripping control characters.

### Reachable trigger
1. Render a terminal app with a `<link href=...>` or Markdown link containing `]52;...`, paste text containing `` into a focused input field, bind a field value/placeholder containing ESC/C0/C1 characters, or trigger a dev-reload error whose message contains terminal escape bytes.

### Actual vs. expected
- **Actual:** Unsanitized ESC/OSC/CSI sequences are written to stdout and interpreted by the user's terminal emulator.
- **Expected:** Reject or strip C0/C1 control characters (`< 0x20`, `0x7F..=0x9F`) in `Grid::link`, `paint_field`, `handle_paste`, `render_overlay_grid`, and check `.any(|c| c.is_control())` in `measure.rs:54` (matching `raster.rs:163-176`).
