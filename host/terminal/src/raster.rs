//! Fast native blitters and certified Ibex TS (`src/raster.ibx.ts`) pixel-to-cell
//! rasterizer bridge for [`SurfaceFrame`] (`LLP 1211.002` D3).
//!
//! Blits packed [`CellFrame`]s (with strict control-character sanitization per
//! `LLP 1101 D7` and zero per-cell heap allocation) and rasterizes resolution-
//! independent [`PixelFrame`]s via the C11 kernel compiled from `src/raster.ibx.ts`
//! into Unicode sextants (`2×3`), half-blocks (`1×2`), quadrants (`2×2`),
//! Braille (`2×4`), or ordered-dithered ASCII.

use std::ffi::c_char;
use std::ptr;

use crate::grid::{CellRect, Grid, Rgb, Style};
use crate::surface::{
    cell_flag, CellFrame, PixelFormat, PixelFrame, RasterMode, ScaleFit, SurfaceFrame, CELL_STRIDE,
};
use unicode_width::UnicodeWidthChar;

const IBX_OK: u32 = 0;

// C11 FFI emitted from `src/raster.ibx.ts` by `build.rs` (`ibex3c --target c --no-main --certify`).
extern "C" {
    fn ibx_sextantCodepoint(
        mask: i32,
        out_result: *mut i32,
        out_trap_msg: *mut *const c_char,
    ) -> u32;

    fn ibx_rasterizePixelsToCells(
        src_ptr: *const u8,
        src_len: u32,
        src_w: i32,
        src_h: i32,
        format: i32,
        sx0: f64,
        sy0: f64,
        sw: f64,
        sh: f64,
        cols: i32,
        rows: i32,
        mode: i32,
        out_ptr: *mut u8,
        out_len: u32,
        out_result: *mut i32,
        out_trap_msg: *mut *const c_char,
    ) -> u32;
}

/// Parameters passed to a pixel-to-cell rasterization kernel (`LLP 1211.002` / `LLP 1211.004`).
#[cfg(feature = "kernel-override")]
#[derive(Clone, Copy, Debug)]
pub struct RasterParams {
    pub src_w: i32,
    pub src_h: i32,
    pub format: i32,
    pub sx0: f64,
    pub sy0: f64,
    pub sw: f64,
    pub sh: f64,
    pub cols: i32,
    pub rows: i32,
    pub mode: i32,
}

/// Optional session-scoped runtime override for the compiled-in `raster.ibx.ts` C11 kernel
/// (`LLP 1211.004` D1). Compiled strictly behind `kernel-override` (0 B in shipping builds,
/// zero `ibex-vm` dependency in `host/terminal`).
#[cfg(feature = "kernel-override")]
pub trait PixelRasterOverride: Send + Sync {
    /// Rasterize `src` into `out` (`cols * rows * 12` bytes), returning cell count on success
    /// or an error diagnostic to fall back to the compiled-in C11 kernel.
    fn rasterize(&self, src: &[u8], params: &RasterParams, out: &mut [u8]) -> Result<i32, String>;
}

/// Invoke the compiled-in certified C11 `ibx_rasterizePixelsToCells` kernel directly
/// (useful for parity verification against VM overrides).
#[cfg(feature = "kernel-override")]
pub fn rasterize_pixels_c11(
    src: &[u8],
    params: &RasterParams,
    out: &mut [u8],
) -> Result<i32, String> {
    let src_len = i32::try_from(src.len())
        .map(|n| n as u32)
        .map_err(|_| "src buffer exceeds i32::MAX".to_string())?;
    let out_len = i32::try_from(out.len())
        .map(|n| n as u32)
        .map_err(|_| "out buffer exceeds i32::MAX".to_string())?;
    let mut written: i32 = 0;
    let mut trap_msg: *const c_char = ptr::null();
    let status = unsafe {
        ibx_rasterizePixelsToCells(
            src.as_ptr(),
            src_len,
            params.src_w,
            params.src_h,
            params.format,
            params.sx0,
            params.sy0,
            params.sw,
            params.sh,
            params.cols,
            params.rows,
            params.mode,
            out.as_mut_ptr(),
            out_len,
            &mut written,
            &mut trap_msg,
        )
    };
    if status != IBX_OK {
        return Err(format!(
            "C11 ibx_rasterizePixelsToCells trapped (status={status})"
        ));
    }
    Ok(written)
}

/// Blit any [`SurfaceFrame`] into `grid` inside inner content `rect`, clipped to `visible`.
pub fn blit_surface(
    grid: &mut Grid,
    rect: CellRect,
    visible: CellRect,
    frame: &SurfaceFrame,
    cell_px: (u16, u16),
) {
    #[cfg(feature = "kernel-override")]
    blit_surface_with_override(grid, rect, visible, frame, cell_px, None);
    #[cfg(not(feature = "kernel-override"))]
    blit_surface_with_override(grid, rect, visible, frame, cell_px);
}

pub(crate) fn blit_surface_with_override(
    grid: &mut Grid,
    rect: CellRect,
    visible: CellRect,
    frame: &SurfaceFrame,
    cell_px: (u16, u16),
    #[cfg(feature = "kernel-override")] raster_override: Option<&dyn PixelRasterOverride>,
) {
    if rect.w <= 0 || rect.h <= 0 || visible.w <= 0 || visible.h <= 0 {
        return;
    }
    match frame {
        SurfaceFrame::Cells(cells) => blit_cells(grid, rect, visible, cells),
        SurfaceFrame::Pixels(pixels) => {
            #[cfg(feature = "kernel-override")]
            blit_pixels_with_override(grid, rect, visible, pixels, cell_px, raster_override);
            #[cfg(not(feature = "kernel-override"))]
            blit_pixels_with_override(grid, rect, visible, pixels, cell_px);
        }
    }
}

#[inline]
fn fast_single_width(cp: u32) -> bool {
    matches!(
        cp,
        0x0020..=0x007E
            | 0x2500..=0x25FF // Box Drawing, Block Elements, Geometric Shapes
            | 0x2800..=0x28FF // Braille Patterns
            | 0x1FB00..=0x1FBFF // Symbols for Legacy Computing (sextants, wedges)
    )
}

#[inline]
fn sanitize_scalar(cp: u32) -> Option<(char, usize)> {
    if cp < 0x20 || (0x7F..=0x9F).contains(&cp) {
        return Some((' ', 1));
    }
    let ch = char::from_u32(cp)?;
    if fast_single_width(cp) {
        return Some((ch, 1));
    }
    let w = ch.width().unwrap_or(0);
    if w == 0 {
        return Some((' ', 1));
    }
    Some((ch, w))
}

/// Blit a 12-byte fixed-stride [`CellFrame`] into `grid` clipped to `visible`.
pub fn blit_cells(grid: &mut Grid, rect: CellRect, visible: CellRect, frame: &CellFrame) {
    blit_cells_raw(grid, rect, visible, frame.cols, frame.rows, &frame.data);
}

fn blit_cells_raw(
    grid: &mut Grid,
    rect: CellRect,
    visible: CellRect,
    frame_cols: usize,
    frame_rows: usize,
    data: &[u8],
) {
    if rect.w <= 0 || rect.h <= 0 || visible.w <= 0 || visible.h <= 0 {
        return;
    }
    let draw_cols = frame_cols.min(rect.w as usize);
    let draw_rows = frame_rows.min(rect.h as usize);
    let mut utf8 = [0u8; 4];

    for row in 0..draw_rows {
        let cy = rect.y + row as i32;
        if cy < visible.y || cy >= visible.y + visible.h {
            continue;
        }
        let row_base = row * frame_cols * CELL_STRIDE;
        let mut col = 0usize;
        while col < draw_cols {
            let cx = rect.x + col as i32;
            let off = row_base + col * CELL_STRIDE;
            if off + CELL_STRIDE > data.len() {
                break;
            }
            let cp = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]);
            let flags = data[off + 7];
            let style = Style {
                fg: (flags & cell_flag::HAS_FG != 0).then_some(Rgb(
                    data[off + 4],
                    data[off + 5],
                    data[off + 6],
                )),
                bg: (flags & cell_flag::HAS_BG != 0).then_some(Rgb(
                    data[off + 8],
                    data[off + 9],
                    data[off + 10],
                )),
                bold: flags & cell_flag::BOLD != 0,
                faint: flags & cell_flag::FAINT != 0,
                italic: flags & cell_flag::ITALIC != 0,
                underline: flags & cell_flag::UNDERLINE != 0,
                reverse: flags & cell_flag::REVERSE != 0,
                ..Style::default()
            };
            let (ch, width) = sanitize_scalar(cp).unwrap_or((' ', 1));
            let s = ch.encode_utf8(&mut utf8);
            if cx >= visible.x && cx + (width as i32) <= visible.x + visible.w {
                grid.put(cx, cy, s, width, style, visible);
            }
            col += width.max(1);
        }
    }
}

/// Compute `(dst_rect, src_x0, src_y0, src_w, src_h)` in source pixel space honoring
/// `ScaleFit` and real terminal cell pixel aspect ratio `(cell_px_w, cell_px_h)`.
fn fit_rect(
    rect: CellRect,
    src_w: u32,
    src_h: u32,
    fit: ScaleFit,
    cell_px: (u16, u16),
) -> (CellRect, f64, f64, f64, f64) {
    let sw = f64::from(src_w);
    let sh = f64::from(src_h);
    let cpx_w = f64::from(cell_px.0.max(1));
    let cpx_h = f64::from(cell_px.1.max(1));
    let box_px_w = f64::from(rect.w) * cpx_w;
    let box_px_h = f64::from(rect.h) * cpx_h;

    match fit {
        ScaleFit::Stretch => (rect, 0.0, 0.0, sw, sh),
        ScaleFit::Contain => {
            let scale = (box_px_w / sw).min(box_px_h / sh);
            let draw_cols = ((sw * scale) / cpx_w).round().clamp(1.0, f64::from(rect.w)) as i32;
            let draw_rows = ((sh * scale) / cpx_h).round().clamp(1.0, f64::from(rect.h)) as i32;
            let ox = (rect.w - draw_cols) / 2;
            let oy = (rect.h - draw_rows) / 2;
            (
                CellRect {
                    x: rect.x + ox,
                    y: rect.y + oy,
                    w: draw_cols,
                    h: draw_rows,
                },
                0.0,
                0.0,
                sw,
                sh,
            )
        }
        ScaleFit::Cover => {
            let box_aspect = box_px_w / box_px_h;
            let src_aspect = sw / sh;
            if src_aspect > box_aspect {
                let crop_w = sh * box_aspect;
                (rect, (sw - crop_w) * 0.5, 0.0, crop_w, sh)
            } else {
                let crop_h = sw / box_aspect;
                (rect, 0.0, (sh - crop_h) * 0.5, sw, crop_h)
            }
        }
    }
}

/// Map a 6-bit 2×3 mask (`bit0=TL, bit1=TR, bit2=ML, bit3=MR, bit4=BL, bit5=BR`)
/// to its exact Unicode Legacy Computing sextant / block scalar via `src/raster.ibx.ts`.
#[inline]
pub fn sextant_char(mask: u8) -> char {
    let mut cp: i32 = 0x20;
    let mut trap_msg: *const c_char = ptr::null();
    let status = unsafe { ibx_sextantCodepoint(i32::from(mask), &mut cp, &mut trap_msg) };
    debug_assert_eq!(status, IBX_OK);
    if status != IBX_OK {
        return ' ';
    }
    char::from_u32(cp as u32).unwrap_or(' ')
}

/// Rasterize a [`PixelFrame`] into `grid` inside `rect`, clipped to `visible`, using the
/// certified `src/raster.ibx.ts` C11 kernel.
pub fn blit_pixels(
    grid: &mut Grid,
    rect: CellRect,
    visible: CellRect,
    frame: &PixelFrame,
    cell_px: (u16, u16),
) {
    #[cfg(feature = "kernel-override")]
    blit_pixels_with_override(grid, rect, visible, frame, cell_px, None);
    #[cfg(not(feature = "kernel-override"))]
    blit_pixels_with_override(grid, rect, visible, frame, cell_px);
}

pub(crate) fn blit_pixels_with_override(
    grid: &mut Grid,
    rect: CellRect,
    visible: CellRect,
    frame: &PixelFrame,
    cell_px: (u16, u16),
    #[cfg(feature = "kernel-override")] raster_override: Option<&dyn PixelRasterOverride>,
) {
    if rect.w <= 0
        || rect.h <= 0
        || visible.w <= 0
        || visible.h <= 0
        || frame.width == 0
        || frame.height == 0
    {
        return;
    }
    let (dst, sx0, sy0, sw, sh) = fit_rect(rect, frame.width, frame.height, frame.fit, cell_px);
    if dst.w <= 0 || dst.h <= 0 || !sw.is_finite() || !sh.is_finite() || sw <= 0.0 || sh <= 0.0 {
        return;
    }
    let cols = dst.w as usize;
    let rows = dst.h as usize;
    let Some(byte_len) = cols
        .checked_mul(rows)
        .and_then(|n| n.checked_mul(CELL_STRIDE))
    else {
        return;
    };
    let (Ok(src_len_i), Ok(out_len_i)) = (i32::try_from(frame.data.len()), i32::try_from(byte_len))
    else {
        return;
    };
    let (src_len, out_len) = (src_len_i as u32, out_len_i as u32);
    let (Ok(src_w), Ok(src_h)) = (i32::try_from(frame.width), i32::try_from(frame.height)) else {
        return;
    };
    let Some(expected_src) = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .and_then(|n| n.checked_mul(frame.format.stride()))
    else {
        return;
    };
    if i32::try_from(expected_src).is_err() || frame.data.len() < expected_src {
        return;
    }

    let format = match frame.format {
        PixelFormat::Rgb24 => 0i32,
        PixelFormat::Rgba32 => 1i32,
    };
    let mode = match frame.mode {
        RasterMode::Sextant => 0i32,
        RasterMode::HalfBlock => 1i32,
        RasterMode::Quadrant => 2i32,
        RasterMode::Braille => 3i32,
        RasterMode::Ascii => 4i32,
        RasterMode::Shape => 5i32,
        RasterMode::Mosaic => 6i32,
    };

    let mut cell_buf = vec![0u8; byte_len];

    #[cfg(feature = "kernel-override")]
    if let Some(ov) = raster_override {
        let params = RasterParams {
            src_w,
            src_h,
            format,
            sx0,
            sy0,
            sw,
            sh,
            cols: dst.w,
            rows: dst.h,
            mode,
        };
        let expected_cells = (cols * rows) as i32;
        if let Ok(written) = ov.rasterize(&frame.data, &params, &mut cell_buf) {
            if written == expected_cells {
                blit_cells_raw(grid, dst, visible, cols, rows, &cell_buf);
                return;
            }
        }
        // Fault or invalid return: fall through cleanly to compiled-in C11 kernel.
        cell_buf.fill(0);
    }

    let mut written: i32 = 0;
    let mut trap_msg: *const c_char = ptr::null();
    let status = unsafe {
        ibx_rasterizePixelsToCells(
            frame.data.as_ptr(),
            src_len,
            src_w,
            src_h,
            format,
            sx0,
            sy0,
            sw,
            sh,
            dst.w,
            dst.h,
            mode,
            cell_buf.as_mut_ptr(),
            out_len,
            &mut written,
            &mut trap_msg,
        )
    };
    debug_assert_eq!(status, IBX_OK);
    if status != IBX_OK || written <= 0 {
        return;
    }

    blit_cells_raw(grid, dst, visible, cols, rows, &cell_buf);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn sextant_table_covers_all_64_patterns() {
        assert_eq!(sextant_char(0), ' ');
        assert_eq!(sextant_char(1), '\u{1FB00}');
        assert_eq!(sextant_char(21), '▌');
        assert_eq!(sextant_char(42), '▐');
        assert_eq!(sextant_char(62), '\u{1FB3B}');
        assert_eq!(sextant_char(63), '█');
        // All 64 patterns must produce distinct characters.
        let set: std::collections::HashSet<char> = (0..64).map(sextant_char).collect();
        assert_eq!(set.len(), 64);
    }

    #[test]
    fn cell_frame_strips_control_chars_and_clips_resize_overlap() {
        let mut raw = vec![0u8; 3 * 2 * CELL_STRIDE];
        let write_cell = |buf: &mut [u8], idx: usize, cp: u32, fg: [u8; 3], flags: u8| {
            let off = idx * CELL_STRIDE;
            buf[off..off + 4].copy_from_slice(&cp.to_le_bytes());
            buf[off + 4..off + 7].copy_from_slice(&fg);
            buf[off + 7] = flags;
        };
        // Cell 0: ESC (0x1B) must be sanitized to space!
        write_cell(&mut raw, 0, 0x1B, [255, 0, 0], cell_flag::HAS_FG);
        // Cell 1: '▀'
        write_cell(&mut raw, 1, '▀' as u32, [0, 255, 0], cell_flag::HAS_FG);
        // Cell 2: out of clipped rect
        write_cell(&mut raw, 2, 'Z' as u32, [0, 0, 255], cell_flag::HAS_FG);

        let frame = CellFrame::new(3, 2, Arc::from(raw)).unwrap();
        let mut grid = Grid::new(4, 3);
        let rect = CellRect {
            x: 1,
            y: 1,
            w: 2,
            h: 1,
        };
        blit_cells(&mut grid, rect, rect, &frame);

        assert_eq!(grid.cell(1, 1).text.as_str(), " ");
        assert_eq!(grid.cell(1, 1).style.fg, Some(Rgb(255, 0, 0)));
        assert_eq!(grid.cell(2, 1).text.as_str(), "▀");
        assert_eq!(grid.cell(2, 1).style.fg, Some(Rgb(0, 255, 0)));
        assert_eq!(grid.cell(3, 1).text.as_str(), " ");
    }

    #[test]
    fn pixel_frame_all_five_modes_rasterize_cleanly() {
        // 4×6 RGB24 frame: left half bright red, right half dark blue.
        let mut rgb = Vec::with_capacity(4 * 6 * 3);
        for _y in 0..6 {
            for x in 0..4 {
                if x < 2 {
                    rgb.extend_from_slice(&[240, 20, 20]);
                } else {
                    rgb.extend_from_slice(&[10, 20, 200]);
                }
            }
        }
        let data: Arc<[u8]> = Arc::from(rgb);
        for mode in [
            RasterMode::Sextant,
            RasterMode::HalfBlock,
            RasterMode::Quadrant,
            RasterMode::Braille,
            RasterMode::Ascii,
            RasterMode::Shape,
            RasterMode::Mosaic,
        ] {
            let frame = PixelFrame::new(
                4,
                6,
                PixelFormat::Rgb24,
                mode,
                ScaleFit::Stretch,
                data.clone(),
            )
            .unwrap();
            let mut grid = Grid::new(2, 2);
            let r = CellRect {
                x: 0,
                y: 0,
                w: 2,
                h: 2,
            };
            blit_pixels(&mut grid, r, r, &frame, (8, 16));
            // Left column should carry red, right column should carry blue.
            let left = grid.cell(0, 0);
            let right = grid.cell(1, 0);
            assert!(left.style.fg.is_some());
            assert!(right.style.fg.is_some());
            assert!(
                left.style.fg.unwrap().0 > 150,
                "mode={mode:?} left={left:?}"
            );
            assert!(
                right.style.fg.unwrap().2 > 150 || right.style.bg.unwrap().2 > 150,
                "mode={mode:?} right={right:?}"
            );
        }
    }

    #[test]
    fn pixel_frame_rgba32_alpha_and_fit_modes() {
        // 8×4 RGBA32 frame: top half semi-transparent green (a=128), bottom half opaque cyan.
        let mut rgba = Vec::with_capacity(8 * 4 * 4);
        for y in 0..4 {
            for _x in 0..8 {
                if y < 2 {
                    rgba.extend_from_slice(&[0, 255, 0, 128]);
                } else {
                    rgba.extend_from_slice(&[0, 200, 240, 255]);
                }
            }
        }
        let data: Arc<[u8]> = Arc::from(rgba);

        // Stretch with HalfBlock verifies RGBA32 alpha compositing (~128 green on top, opaque cyan on bottom).
        let frame = PixelFrame::new(
            8,
            4,
            PixelFormat::Rgba32,
            RasterMode::HalfBlock,
            ScaleFit::Stretch,
            data.clone(),
        )
        .unwrap();
        let mut grid = Grid::new(4, 2);
        let rect = CellRect {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
        };
        blit_pixels(&mut grid, rect, rect, &frame, (8, 16));
        assert_eq!(grid.cell(0, 0).text.as_str(), "▀");
        let top_fg = grid.cell(0, 0).style.fg.unwrap();
        assert_eq!(top_fg.0, 0);
        assert!(
            (126..=130).contains(&top_fg.1),
            "alpha-composited green={top_fg:?}"
        );
        assert_eq!(grid.cell(0, 1).style.bg, Some(Rgb(0, 200, 240)));

        // Contain & Cover must both render non-empty cells cleanly.
        for fit in [ScaleFit::Contain, ScaleFit::Cover] {
            let f = PixelFrame::new(
                8,
                4,
                PixelFormat::Rgba32,
                RasterMode::Sextant,
                fit,
                data.clone(),
            )
            .unwrap();
            let mut g = Grid::new(10, 6);
            let r = CellRect {
                x: 0,
                y: 0,
                w: 10,
                h: 6,
            };
            blit_pixels(&mut g, r, r, &f, (8, 16));
            assert!(
                g.cell(5, 3).style.fg.is_some(),
                "fit={fit:?} center cell unpainted"
            );
        }
    }

    #[test]
    fn blit_cells_and_blit_pixels_ignore_non_positive_rects() {
        let raw = vec![0u8; 2 * 2 * CELL_STRIDE];
        let cells = CellFrame::new(2, 2, Arc::from(raw)).unwrap();
        let pixels = PixelFrame::new(
            2,
            2,
            PixelFormat::Rgb24,
            RasterMode::HalfBlock,
            ScaleFit::Cover,
            Arc::from(vec![128u8; 2 * 2 * 3]),
        )
        .unwrap();
        let mut grid = Grid::new(4, 4);
        let before = grid.clone();
        let vis = grid.bounds();
        for bad in [
            CellRect {
                x: 0,
                y: 0,
                w: 0,
                h: 2,
            },
            CellRect {
                x: 0,
                y: 0,
                w: -3,
                h: 2,
            },
            CellRect {
                x: 0,
                y: 0,
                w: 2,
                h: -1,
            },
        ] {
            blit_cells(&mut grid, bad, vis, &cells);
            blit_pixels(&mut grid, bad, vis, &pixels, (8, 16));
        }
        assert_eq!(grid, before);
    }
}
