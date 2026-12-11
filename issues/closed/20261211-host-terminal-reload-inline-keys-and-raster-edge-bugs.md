# `host/terminal` hot-reload state leaks, `Inline` clipping/query bugs, `Decoder` `F1`-`F4`/paste bugs, and `raster` FFI guards

**Status:** Closed
**Systems:** host/terminal (`src/host.rs`, `src/input.rs`, `src/reload.rs`, `src/inline.rs`, `src/keys.rs`, `src/paint.rs`, `src/raster.rs`)
**Author:** audit
**Date:** 2026-12-11
**Resolution:** Preserved `live://` images in `commit_staged_reload` via `load_companion_with` and updated `reload_plan` to drain old live tickets, refresh `boot_inits`, reset `cursor_override`, and boot via `open_terminal_with_surface`; recorded clipped `visible` image rects in `paint.rs`, bounded `Inline::print_rows` and `Inline::queries`, and disambiguated `CSI 1;2R` via `Decoder::set_expect_cursor_pos`; mapped/swallowed SS3 `F1`-`F4` and unknown SS3 finals, checked `pasting` after advancing VTE in `Decoder::feed`, and capped `paste_buf` at 1 MiB; made `paint_markdown_text` style lookup monotonic `O(glyphs + pieces)` and handled CRLF (`"\r\n"` / `"\r"`) line breaks in multiline field navigation; guarded non-positive rects and `i32::MAX` FFI lengths in `raster.rs`. Added regressions across `keys.rs`, `raster.rs`, and `tests/regressions.rs`.
**Severity:** P2
**Related:** LLP 1184 (copy-paste drift; incomplete reset; boundaries; implicit state machines)

Verification: verified by reading at `72b1785593` (audited at `6de1dc0c0c`).

Five related defects across `host/terminal` reload, inline rendering, input decoding, and cell rasterization:

1. **Hot-reload drift (`host.rs:243-272`, `reload.rs:189`):** `commit_staged_reload` calls `load_companion` instead of `load_companion_with(..., |src| calls.live_image(src))`, clobbering cached `live://` images with `None`; `reload_plan` skips draining old live tickets, leaves `boot_inits` and `cursor_override` stale, and boots with fullscreen defaults even in inline mode.
2. **`Inline` image clipping and unbounded `ESC[6n]` queue (`paint.rs:366`, `inline.rs:338-341, 370-384`, `keys.rs:345-350`):** `paint.rs:366` records unclipped `rect` in `painted.images`; `Inline::print_rows` casts `r.w as usize` (wrapping negative `r.w` to `usize::MAX`) and moves up `r.h - 1` rows across 128-row slice boundaries; `Inline::queries` grows without bound while a modal is open; and `CSI 1;2R` (`Shift+F3`) collides with `TermInput::CursorPos`, corrupting `anchor_row`.
3. **SS3 `F1`-`F4` and bracketed-paste boundary bugs (`keys.rs:196-215, 264-285`):** Unknown SS3 sequences (`OP`..`OS` for `F1`-`F4`) fall through `print()` and insert literal `'P'`/`'Q'`/`'R'`/`'S'` into focused fields; `keys.rs:196-214` checks `!self.state.pasting` before advancing `self.parser`, firing spurious `Escape`/`Alt+Enter` if `[200~` and ``/`` arrive in one `read()`; `paste_buf` is uncapped.
4. **Markdown scan and CRLF multiline editing (`paint.rs:715-719`, `host.rs:1191-1250`):** `paint_markdown_text` linearly scans `byte_styles` per glyph (`O(glyphs * pieces)` per frame), and multiline `handle_key` checks only `"
"`, breaking `ArrowUp`/`ArrowDown`/`Home`/`End` on CRLF `"
"` textarea values.
5. **`raster` negative-rect and 2-4 GiB FFI guards (`raster.rs:179-192, 305-345`, `raster.ibx.ts:821-824`):** `pub blit_cells` and `pub blit_pixels` omit `rect.w <= 0 || rect.h <= 0` guards (wrapping negative `rect.w as usize` or dividing by zero into `NaN` passed to C11 FFI `ibx_rasterizePixelsToCells`), and `raster.rs:338` allows `2-4 GiB` `u32` lengths that wrap signed `i32` in `raster.ibx.ts:821-824`.

### Reachable trigger
1. Hot-reload a terminal app with `live://` images or inline mode; press `F1`-`F4`, `Shift+F3`, or receive a combined bracketed-paste chunk; edit a CRLF textarea; or invoke `blit_cells`/`blit_pixels` with zero/negative `rect` dimensions.

### Actual vs. expected
- **Actual:** `live://` images vanish and reload leaks state; inline images wrap/corrupt cursor positioning; `F1`-`F4` type literal letters and `Shift+F3` corrupts `anchor_row`; CRLF multiline navigation breaks; `blit_cells`/`blit_pixels` wrap negative widths or pass `NaN`/overflowed lengths across FFI.
- **Expected:** Preserve `live://` images and reset reload state cleanly; clip inline images, cap `Inline::queries`, and disambiguate `CSI 1;2R`; swallow unknown SS3 sequences, track paste state inside parser transitions, and cap `paste_buf`; handle CRLF in multiline movement and index `byte_styles` monotonically; guard non-positive dimensions and `i32::MAX` lengths in `raster`.
