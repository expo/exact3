//! Tiled GPU two-pass separable Gaussian blur using dedicated ping-pong textures
//! (`BLUR_TEX_A`, `BLUR_TEX_B`) plus compact seam-halo textures (`BLUR_ROW_HALO`,
//! `BLUR_COL_HALO`) and standard render passes (portable across Metal, Vulkan,
//! wgpu, and WebGPU on both `Bgra8Unorm` and `Rgba8Unorm`).
#![forbid(unsafe_code)]

use crate::{Color, SparseStripMask};
use exact_gpu_device::Rect;
use std::collections::VecDeque;

/// Side length of each dedicated blur ping-pong texture (`128 × 128 × 4 = 64 KiB`,
/// two textures = `128 KiB` total).
/// Supports radii up to `BLUR_MAX_RADIUS = 32` with `64 × 64` seamless tile interiors.
pub const BLUR_TILE_DIM: u32 = 128;
/// Maximum Gaussian tap radius supported by `BLUR_WGSL` (kernel diameter `2 * 32 + 1 = 65`).
pub const BLUR_MAX_RADIUS: u32 = 32;
/// Width of the row-seam halo strip (`1024 × 32 × 4 = 128 KiB`).
pub(crate) const BLUR_ROW_HALO_W: u32 = 1024;
/// Height of the row-seam halo strip (`BLUR_MAX_RADIUS`).
pub(crate) const BLUR_ROW_HALO_H: u32 = BLUR_MAX_RADIUS;
/// Dimensions of the column-seam halo strip (`32 × 128 × 4 = 16 KiB`).
pub(crate) const BLUR_COL_HALO_W: u32 = BLUR_MAX_RADIUS;
pub(crate) const BLUR_COL_HALO_H: u32 = BLUR_TILE_DIM;
/// Dimensions of the stripe-seam halo strip (`32 × 1152 × 4 = 144 KiB`), preserving the
/// unblurred right `r` columns of vertical stripe `k - 1` so stripe `k` (when
/// `width > BLUR_ROW_HALO_W`) reads an unblurred left halo across up to 1152 px of height
/// per horizontal band (covering 1080p in one band while staying inside the 1 MiB reserve
/// even alongside scratch + glyph atlases + blur ping-pong/halos: 1008 KiB <= 1024 KiB).
pub(crate) const BLUR_STRIPE_HALO_W: u32 = BLUR_MAX_RADIUS;
pub(crate) const BLUR_STRIPE_HALO_H: u32 = 1152;
/// 256-byte uniform alignment required by Metal/Vulkan/WebGPU bind group offsets.
pub const BLUR_UNIFORM_STRIDE: u32 = 256;
/// Maximum number of blur tiles batched per submission (`16 × 2 passes = 32` uniform slots
/// per flight slot = `32 × 256 = 8 KiB` per flight slot, `16 KiB` total uniform buffer).
pub(crate) const BLUR_MAX_TILES_PER_SUBMISSION: usize = 16;
pub(crate) const BLUR_UNIFORM_SLOTS_PER_FLIGHT: u32 = (BLUR_MAX_TILES_PER_SUBMISSION as u32) * 2;
pub(crate) const BLUR_UNIFORM_BUFFER_SIZE: u64 =
    (BLUR_UNIFORM_SLOTS_PER_FLIGHT as u64) * 2 * (BLUR_UNIFORM_STRIDE as u64);

/// One GPU blur command validated and clamped to canvas bounds.
#[derive(Clone, Debug)]
pub(crate) struct BlurOp<'a> {
    pub region: Rect,
    pub sigma: f32,
    pub tint: Option<[f32; 4]>,
    pub scissor: Rect,
    pub clip_mask: Option<&'a SparseStripMask>,
}

/// Source texture for one piece of a tile's unblurred input halo assembly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HaloSource {
    /// Live canvas (regions not yet overwritten by earlier tiles).
    Canvas,
    /// Preserved bottom `r` rows from the previous tile row (`BLUR_ROW_HALO`).
    RowHalo,
    /// Preserved right `r` columns from the previous tile in the same row (`BLUR_COL_HALO`).
    ColHalo,
    /// Preserved right `r` columns from the previous vertical stripe (`BLUR_STRIPE_HALO`).
    StripeHalo,
}

/// One texture-to-texture copy that populates a sub-rectangle of `BLUR_TEX_A`.
#[derive(Clone, Debug)]
pub(crate) struct HaloCopy {
    pub source: HaloSource,
    pub src_rect: Rect,
    pub dst_x: u32,
    pub dst_y: u32,
}

/// One copy saving an unblurred edge strip out of `BLUR_TEX_A` into a halo buffer
/// before the tile's vertical pass overwrites the canvas interior.
#[derive(Clone, Debug)]
pub(crate) struct HaloSave {
    pub target: HaloSource,
    pub src_rect: Rect,
    pub dst_x: u32,
    pub dst_y: u32,
}

/// One tiled slice of a `BlurOp` with seam-free halo assembly and edge preservation.
#[derive(Clone, Debug)]
pub(crate) struct BlurTile {
    /// Ordered copies assembling the exact unblurred `[hx0..hx1) × [hy0..hy1)` halo in `BLUR_TEX_A`.
    pub assemble: Vec<HaloCopy>,
    /// Copies saving unblurred edge strips from `BLUR_TEX_A` into `BLUR_ROW_HALO` / `BLUR_COL_HALO`
    /// before the vertical pass writes to the canvas.
    pub saves: Vec<HaloSave>,
    /// Dimensions `(halo_w, halo_h)` populated in `BLUR_TEX_A` starting at `(0, 0)`.
    pub halo_size: [u32; 2],
    /// Interior tile rectangle in canvas coordinates (vertical pass destination).
    pub interior: Rect,
    /// Clipped scissor rectangle in canvas coordinates.
    pub scissor: Rect,
    /// Offset of `interior.x` inside `BLUR_TEX_A`.
    pub halo_left: u32,
    /// Offset of `interior.y` inside `BLUR_TEX_A`.
    pub halo_top: u32,
    /// Clamped tap radius `1..=BLUR_MAX_RADIUS`.
    pub radius: u32,
    /// Normalized symmetric Gaussian weights `w[0..=32]`.
    pub weights: [f32; 36],
    /// Optional premultiplied tint composited over blurred pixels in the vertical pass.
    pub tint: Option<[f32; 4]>,
    /// Optional tile-local row-major R8 clip coverage (`interior.width * interior.height` bytes)
    /// when a nonrectangular or fractional clip mask applies to this tile.
    pub clip_mask: Option<Vec<u8>>,
}

/// Compute normalized symmetric Gaussian tap weights for `sigma > 0`.
/// Returns `(radius, weights)` where `radius = ceil(3 * sigma).clamp(1, 32)`.
pub fn gaussian_weights(sigma: f32) -> (u32, [f32; 36]) {
    let radius = (3.0 * sigma).ceil().clamp(1.0, BLUR_MAX_RADIUS as f32) as u32;
    let mut raw = [0.0f64; 36];
    let inv_two_sigma_sq = 1.0 / (2.0 * f64::from(sigma) * f64::from(sigma));
    raw[0] = 1.0;
    let mut sum = 1.0f64;
    for (k, slot) in raw.iter_mut().enumerate().take(radius as usize + 1).skip(1) {
        let kd = k as f64;
        let w = (-kd * kd * inv_two_sigma_sq).exp();
        *slot = w;
        sum += 2.0 * w;
    }
    let mut out = [0.0f32; 36];
    for k in 0..=radius as usize {
        out[k] = (raw[k] / sum) as f32;
    }
    (radius, out)
}

/// Convert a straight RGBA `Color` into premultiplied `[r, g, b, a]` floats.
pub(crate) fn premul_color(c: Color) -> [f32; 4] {
    let a = f32::from(c.a) / 255.0;
    [
        f32::from(c.r) / 255.0 * a,
        f32::from(c.g) / 255.0 * a,
        f32::from(c.b) / 255.0 * a,
        a,
    ]
}

fn intersect_rect(a: &Rect, b: &Rect) -> Option<Rect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

/// Tight bounding box of non-zero coverage spans inside `mask`, or `None` when empty.
fn mask_bounds(mask: &SparseStripMask) -> Option<Rect> {
    let first = mask.spans.first()?;
    let mut x0 = first.x;
    let mut y0 = first.y;
    let mut x1 = first.end();
    let mut y1 = first.y + 1;
    for s in &mask.spans[1..] {
        x0 = x0.min(s.x);
        y0 = y0.min(s.y);
        x1 = x1.max(s.end());
        y1 = y1.max(s.y + 1);
    }
    Some(Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

/// Extract row-major clip coverage for `interior` from `clip`.
/// Returns `Ok(None)` when every pixel is fully covered (`255`), `Ok(Some(bytes))`
/// when partially covered, or `Err(())` when zero pixels inside `interior` are covered.
fn tile_clip_mask(clip: &SparseStripMask, interior: &Rect) -> Result<Option<Vec<u8>>, ()> {
    let w = interior.width as usize;
    let h = interior.height as usize;
    let x0 = interior.x;
    let y0 = interior.y;
    let x1 = x0 + interior.width;
    let y1 = y0 + interior.height;
    let start = clip.spans.partition_point(|s| s.y < y0);
    let mut bytes = vec![0u8; w * h];
    let mut covered_count = 0usize;
    let mut full_count = 0usize;
    for s in &clip.spans[start..] {
        if s.y >= y1 {
            break;
        }
        let a = s.x.max(x0);
        let b = s.end().min(x1);
        if a >= b {
            continue;
        }
        let row = (s.y - y0) as usize * w;
        if s.bytes.is_empty() {
            let len = (b - a) as usize;
            let dst = row + (a - x0) as usize;
            bytes[dst..dst + len].fill(255);
            covered_count += len;
            full_count += len;
        } else {
            for x in a..b {
                let cov = s.at(x);
                if cov > 0 {
                    bytes[row + (x - x0) as usize] = cov;
                    covered_count += 1;
                    if cov == 255 {
                        full_count += 1;
                    }
                }
            }
        }
    }
    if covered_count == 0 {
        Err(())
    } else if full_count == w * h {
        Ok(None)
    } else {
        Ok(Some(bytes))
    }
}

/// Decompose a `BlurOp` into seamless non-overlapping interior tiles with exact unblurred
/// `r`-pixel halos. Processes horizontal bands of up to `BLUR_ROW_HALO_W` width so every
/// row seam fits cleanly inside `BLUR_ROW_HALO` without overwriting unread neighbors.
pub(crate) fn plan_tiles(op: &BlurOp<'_>, canvas_w: u32, canvas_h: u32) -> VecDeque<BlurTile> {
    if !op.sigma.is_finite() || op.sigma <= 0.0 || canvas_w == 0 || canvas_h == 0 {
        return VecDeque::new();
    }
    let canvas = Rect {
        x: 0,
        y: 0,
        width: canvas_w,
        height: canvas_h,
    };
    let Some(clamped_region) = intersect_rect(&op.region, &canvas) else {
        return VecDeque::new();
    };
    let Some(mut visible) = intersect_rect(&clamped_region, &op.scissor) else {
        return VecDeque::new();
    };
    if let Some(clip) = op.clip_mask {
        let Some(bounds) = mask_bounds(clip) else {
            return VecDeque::new();
        };
        let Some(clipped) = intersect_rect(&visible, &bounds) else {
            return VecDeque::new();
        };
        visible = clipped;
    }

    let (radius, weights) = gaussian_weights(op.sigma);
    let step = BLUR_TILE_DIM.saturating_sub(2 * radius).max(1);
    let mut tiles = VecDeque::new();

    if visible.width <= BLUR_ROW_HALO_W {
        plan_stripe(
            &visible,
            canvas_w,
            canvas_h,
            radius,
            step,
            weights,
            op.tint,
            op.clip_mask,
            false,
            false,
            &mut tiles,
        );
        return tiles;
    }

    // When `visible.width > BLUR_ROW_HALO_W`, split into vertical stripes of width
    // `<= BLUR_ROW_HALO_W` so each stripe's row-seam halo fits in `BLUR_ROW_HALO`.
    // Each stripe's rightmost column saves rows strictly above `ty + th - r` into
    // `BLUR_STRIPE_HALO` (delaying the bottom `r` rows until `row + 1` reloads them from
    // `BLUR_ROW_HALO`), so stripe `k` never overwrites the `>= ty + th - r` rows that
    // `row + 1` of stripe `k` still needs to read from stripe `k - 1`.
    let max_stripe_w = BLUR_ROW_HALO_W;
    let max_band_h = BLUR_STRIPE_HALO_H;
    let mut by = visible.y;
    while by < visible.y + visible.height {
        let bh = max_band_h.min(visible.y + visible.height - by);
        let mut sx = visible.x;
        let mut stripe_idx = 0u32;
        while sx < visible.x + visible.width {
            let sw = max_stripe_w.min(visible.x + visible.width - sx);
            let has_prev_stripe = stripe_idx > 0;
            let has_next_stripe = sx + sw < visible.x + visible.width;
            let stripe = Rect {
                x: sx,
                y: by,
                width: sw,
                height: bh,
            };
            plan_stripe(
                &stripe,
                canvas_w,
                canvas_h,
                radius,
                step,
                weights,
                op.tint,
                op.clip_mask,
                has_prev_stripe,
                has_next_stripe,
                &mut tiles,
            );
            sx += sw;
            stripe_idx += 1;
        }
        by += bh;
    }
    tiles
}

#[allow(clippy::too_many_arguments)]
fn plan_stripe(
    stripe: &Rect,
    canvas_w: u32,
    canvas_h: u32,
    radius: u32,
    step: u32,
    weights: [f32; 36],
    tint: Option<[f32; 4]>,
    clip_mask: Option<&SparseStripMask>,
    has_prev_stripe: bool,
    has_next_stripe: bool,
    out: &mut VecDeque<BlurTile>,
) {
    let x_start = stripe.x;
    let x_end = stripe.x + stripe.width;
    let y_start = stripe.y;
    let y_end = stripe.y + stripe.height;

    let mut ty = y_start;
    let mut row_idx = 0u32;
    while ty < y_end {
        let th = step.min(y_end - ty);
        let has_next_row = ty + th < y_end;

        let mut tx = x_start;
        let mut col_idx = 0u32;
        while tx < x_end {
            let tw = step.min(x_end - tx);
            let has_next_col = tx + tw < x_end;

            let interior = Rect {
                x: tx,
                y: ty,
                width: tw,
                height: th,
            };
            let hx0 = tx.saturating_sub(radius);
            let hy0 = ty.saturating_sub(radius);
            let hx1 = (tx + tw + radius).min(canvas_w);
            let hy1 = (ty + th + radius).min(canvas_h);
            let halo_w = hx1 - hx0;
            let halo_h = hy1 - hy0;
            let halo_left = tx - hx0;
            let halo_top = ty - hy0;

            debug_assert!(halo_w <= BLUR_TILE_DIM && halo_h <= BLUR_TILE_DIM);

            // Step 1: Assemble the full unblurred halo into BLUR_TEX_A.
            // Start by copying the whole halo rect from canvas (handles untouched bottom/right/outer halo).
            let mut assemble = vec![HaloCopy {
                source: HaloSource::Canvas,
                src_rect: Rect {
                    x: hx0,
                    y: hy0,
                    width: halo_w,
                    height: halo_h,
                },
                dst_x: 0,
                dst_y: 0,
            }];

            // Overlay the top `r` rows from BLUR_ROW_HALO where they overlap the previous
            // tile row `[x_start .. x_end) × [ty - r .. ty)`.
            if row_idx > 0 && halo_top > 0 {
                let ov_x0 = hx0.max(x_start);
                let ov_x1 = hx1.min(x_end);
                if ov_x1 > ov_x0 {
                    assemble.push(HaloCopy {
                        source: HaloSource::RowHalo,
                        src_rect: Rect {
                            x: ov_x0 - x_start,
                            y: 0,
                            width: ov_x1 - ov_x0,
                            height: halo_top,
                        },
                        dst_x: ov_x0 - hx0,
                        dst_y: 0,
                    });
                }
            }

            // Overlay the left `r` columns from BLUR_COL_HALO for the previous tile in this row
            // covering `[tx - r .. tx) × [hy0 .. hy1)` (note: BLUR_COL_HALO already holds the
            // unblurred pixels from the previous tile's BLUR_TEX_A, INCLUDING its top row halo!).
            if col_idx > 0 && halo_left > 0 {
                assemble.push(HaloCopy {
                    source: HaloSource::ColHalo,
                    src_rect: Rect {
                        x: 0,
                        y: 0,
                        width: halo_left,
                        height: halo_h,
                    },
                    dst_x: 0,
                    dst_y: 0,
                });
            } else if col_idx == 0 && has_prev_stripe && halo_left > 0 {
                // First column of stripe `k >= 1`: read the unblurred right edge of stripe `k - 1`
                // covering `[y_start..y_end)` from `BLUR_STRIPE_HALO` (rows outside `[y_start..y_end)`
                // were never overwritten by stripe `k - 1` and remain valid on the canvas).
                let ov_y0 = hy0.max(y_start);
                let ov_y1 = hy1.min(y_end);
                if ov_y1 > ov_y0 {
                    assemble.push(HaloCopy {
                        source: HaloSource::StripeHalo,
                        src_rect: Rect {
                            x: 0,
                            y: ov_y0 - y_start,
                            width: halo_left,
                            height: ov_y1 - ov_y0,
                        },
                        dst_x: 0,
                        dst_y: ov_y0 - hy0,
                    });
                }
            }

            // Step 2: Before this tile's vertical pass overwrites `interior` on canvas, save
            // unblurred strips from `BLUR_TEX_A` for future neighbor tiles!
            let mut saves = Vec::new();
            // Save right `r` columns of this tile's interior (full halo height `halo_h`, so
            // the next column gets both its left interior edge AND its top-left corner intact!).
            if has_next_col {
                let save_w = radius.min(tw);
                let src_x = halo_left + tw - save_w;
                saves.push(HaloSave {
                    target: HaloSource::ColHalo,
                    src_rect: Rect {
                        x: src_x,
                        y: 0,
                        width: save_w,
                        height: halo_h,
                    },
                    dst_x: 0,
                    dst_y: 0,
                });
            } else if has_next_stripe {
                // Rightmost tile of stripe `k`: preserve the right `r` columns in `BLUR_STRIPE_HALO`
                // lagged by `r` rows while `has_next_row` is true (`[save_y0 .. save_y1)`).
                // That way row `row` writes only rows `< ty + th - r`, never clobbering the
                // `>= ty + th - r` rows from stripe `k - 1` still needed by `row + 1`'s first tile,
                // while `row + 1` reloads `[ty + th - r .. ty + th)` via `BLUR_ROW_HALO` and saves them.
                let save_w = radius.min(halo_left + tw);
                let src_x = halo_left + tw - save_w;
                let save_y0 = if row_idx == 0 {
                    y_start
                } else {
                    ty.saturating_sub(radius).max(y_start)
                };
                let save_y1 = if has_next_row {
                    (ty + th).saturating_sub(radius).max(save_y0)
                } else {
                    ty + th
                };
                if save_y1 > save_y0 {
                    saves.push(HaloSave {
                        target: HaloSource::StripeHalo,
                        src_rect: Rect {
                            x: src_x,
                            y: save_y0 - hy0,
                            width: save_w,
                            height: save_y1 - save_y0,
                        },
                        dst_x: 0,
                        dst_y: save_y0 - y_start,
                    });
                }
            }
            // Save bottom `r` rows of this tile's interior into BLUR_ROW_HALO at `x = tx - x_start`.
            // Note: because tile `(row, col)` has already read `BLUR_ROW_HALO` for `row - 1`
            // (up to `tx + tw + r`), overwriting `[tx - x_start .. tx - x_start + tw)` would
            // clobber `[tx + tw - r .. tx + tw)` needed by tile `(row, col + 1)`'s top-left
            // overlap UNLESS tile `(row, col + 1)` reads its top-left corner from `BLUR_COL_HALO`!
            // AND IT DOES: notice above that `ColHalo` is overlaid AFTER `RowHalo` and spans
            // full `halo_h` (including `y = 0 .. halo_top`)!
            // Wait: what about tile `(row, col)`'s own `RowHalo` save vs tile `(row, col + 1)`'s
            // `RowHalo` read?
            //   - Tile `col` writes `RowHalo` at `x in [tx - x_start .. tx + tw - x_start)`.
            //   - Tile `col + 1` has `tx' = tx + tw`, so its `hx0' = tx + tw - r`.
            //   - Its `RowHalo` read overlaps `[tx + tw - r .. tx + tw)` which IS inside
            //     `ColHalo` (`[hx0' .. tx')`)!
            //   - And `ColHalo` is copied AFTER `RowHalo` in `assemble`, completely overwriting
            //     `[0 .. halo_left)` of `BLUR_TEX_A` with the true unblurred `row - 1` pixels
            //     preserved in `ColHalo`!
            //   - Meanwhile `[tx' .. hx1')` in `RowHalo` has NOT been written yet by `col`!
            // Therefore EVERY pixel of `BLUR_TEX_A` is 100% exact unblurred original canvas!
            if has_next_row {
                let save_h = radius.min(th);
                let src_y = halo_top + th - save_h;
                saves.push(HaloSave {
                    target: HaloSource::RowHalo,
                    src_rect: Rect {
                        x: halo_left,
                        y: src_y,
                        width: tw,
                        height: save_h,
                    },
                    dst_x: tx - x_start,
                    dst_y: 0,
                });
            }

            let tile_mask = match clip_mask {
                Some(mask) => match tile_clip_mask(mask, &interior) {
                    Ok(opt) => opt,
                    // Empty interior still needs its halo saves if neighbor tiles exist;
                    // a zero-coverage mask keeps the canvas pixels untouched while preserving
                    // exact seam halos for any covered neighbor tiles.
                    Err(()) if has_next_col || has_next_row || has_next_stripe => {
                        Some(vec![0u8; (interior.width * interior.height) as usize])
                    }
                    Err(()) => {
                        tx += tw;
                        col_idx += 1;
                        continue;
                    }
                },
                None => None,
            };

            out.push_back(BlurTile {
                assemble,
                saves,
                halo_size: [halo_w, halo_h],
                interior: interior.clone(),
                scissor: interior,
                halo_left,
                halo_top,
                radius,
                weights,
                tint,
                clip_mask: tile_mask,
            });
            tx += tw;
            col_idx += 1;
        }
        ty += th;
        row_idx += 1;
    }
}

/// Encode the 256-byte aligned uniform block for a single horizontal or vertical blur pass.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_blur_uniform(
    dst_rect: [f32; 4],
    dst_size: [u32; 2],
    src_offset: [i32; 2],
    src_max: [u32; 2],
    radius: u32,
    tint: Option<[f32; 4]>,
    weights: &[f32; 36],
    mask_origin: Option<(u32, u32)>,
) -> [u8; BLUR_UNIFORM_STRIDE as usize] {
    let mut buf = [0u8; BLUR_UNIFORM_STRIDE as usize];
    let mut at = 0usize;
    let mut push_f32 = |v: f32| {
        buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
        at += 4;
    };
    for v in dst_rect {
        push_f32(v);
    }
    push_f32(1.0 / dst_size[0] as f32);
    push_f32(1.0 / dst_size[1] as f32);
    push_f32(src_offset[0] as f32);
    push_f32(src_offset[1] as f32);
    push_f32(src_max[0] as f32);
    push_f32(src_max[1] as f32);
    push_f32(radius as f32);
    push_f32(if tint.is_some() { 1.0 } else { 0.0 });
    let t = tint.unwrap_or([0.0; 4]);
    for v in t {
        push_f32(v);
    }
    let mut packed = *weights;
    if let Some((origin, tile_w)) = mask_origin {
        packed[33] = (origin & 0xffff) as f32;
        packed[34] = (origin >> 16) as f32;
        packed[35] = tile_w as f32;
    }
    for w in packed {
        push_f32(w);
    }
    debug_assert_eq!(at, 208);
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaussian_weights_are_normalized_and_symmetric() {
        for sigma in [0.5f32, 1.0, 2.5, 6.0, 12.0, 40.0] {
            let (r, w) = gaussian_weights(sigma);
            assert!((1..=BLUR_MAX_RADIUS).contains(&r));
            let sum: f32 = w[0] + 2.0 * w[1..=r as usize].iter().sum::<f32>();
            assert!((sum - 1.0).abs() < 1e-5, "sigma={sigma} sum={sum}");
            for k in 1..=r as usize {
                assert!(w[k] <= w[k - 1] + 1e-7);
            }
        }
    }

    #[test]
    fn multi_tile_halo_assembly_reproduces_exact_unblurred_canvas() {
        // Simulate a 200x180 canvas where every pixel has a unique ID (y * 1000 + x).
        // Verify that as tiles write mutated values to the canvas, EVERY tile's
        // assembled BLUR_TEX_A contains 100% original unblurred pixel IDs!
        let (w, h) = (200usize, 180usize);
        let mut canvas = vec![0u32; w * h];
        for y in 0..h {
            for x in 0..w {
                canvas[y * w + x] = (y as u32) * 1000 + (x as u32);
            }
        }
        let op = BlurOp {
            region: Rect {
                x: 8,
                y: 12,
                width: 170,
                height: 150,
            },
            sigma: 6.0, // radius = 18, step = 128 - 36 = 92 -> 2x2 tiles
            tint: None,
            scissor: Rect {
                x: 0,
                y: 0,
                width: w as u32,
                height: h as u32,
            },
            clip_mask: None,
        };
        let tiles = plan_tiles(&op, w as u32, h as u32);
        assert_eq!(tiles.len(), 4);

        let mut row_halo = vec![u32::MAX; (BLUR_ROW_HALO_W * BLUR_ROW_HALO_H) as usize];
        let mut col_halo = vec![u32::MAX; (BLUR_COL_HALO_W * BLUR_COL_HALO_H) as usize];
        let mut stripe_halo = vec![u32::MAX; (BLUR_STRIPE_HALO_W * BLUR_STRIPE_HALO_H) as usize];
        let mut tex_a = vec![u32::MAX; (BLUR_TILE_DIM * BLUR_TILE_DIM) as usize];

        for tile in &tiles {
            tex_a.fill(u32::MAX);
            for c in &tile.assemble {
                let (src, src_w) = match c.source {
                    HaloSource::Canvas => (&canvas[..], w),
                    HaloSource::RowHalo => (&row_halo[..], BLUR_ROW_HALO_W as usize),
                    HaloSource::ColHalo => (&col_halo[..], BLUR_COL_HALO_W as usize),
                    HaloSource::StripeHalo => (&stripe_halo[..], BLUR_STRIPE_HALO_W as usize),
                };
                for dy in 0..c.src_rect.height as usize {
                    for dx in 0..c.src_rect.width as usize {
                        let v = src
                            [(c.src_rect.y as usize + dy) * src_w + (c.src_rect.x as usize + dx)];
                        tex_a[(c.dst_y as usize + dy) * BLUR_TILE_DIM as usize
                            + (c.dst_x as usize + dx)] = v;
                    }
                }
            }
            // Check EVERY texel of tex_a matches the original unblurred canvas!
            let hx0 = tile.interior.x - tile.halo_left;
            let hy0 = tile.interior.y - tile.halo_top;
            for dy in 0..tile.halo_size[1] {
                for dx in 0..tile.halo_size[0] {
                    let got = tex_a[(dy * BLUR_TILE_DIM + dx) as usize];
                    let expected = (hy0 + dy) * 1000 + (hx0 + dx);
                    assert_eq!(
                        got, expected,
                        "contaminated halo at tile {:?} local ({dx},{dy})",
                        tile.interior
                    );
                }
            }
            // Perform halo saves from tex_a before mutating canvas.
            for s in &tile.saves {
                let (dst, dst_w) = match s.target {
                    HaloSource::RowHalo => (&mut row_halo[..], BLUR_ROW_HALO_W as usize),
                    HaloSource::ColHalo => (&mut col_halo[..], BLUR_COL_HALO_W as usize),
                    HaloSource::StripeHalo => (&mut stripe_halo[..], BLUR_STRIPE_HALO_W as usize),
                    HaloSource::Canvas => unreachable!(),
                };
                for dy in 0..s.src_rect.height as usize {
                    for dx in 0..s.src_rect.width as usize {
                        let v = tex_a[(s.src_rect.y as usize + dy) * BLUR_TILE_DIM as usize
                            + (s.src_rect.x as usize + dx)];
                        dst[(s.dst_y as usize + dy) * dst_w + (s.dst_x as usize + dx)] = v;
                    }
                }
            }
            // Simulate vertical pass overwriting canvas interior with blurred sentinel.
            for y in tile.interior.y..tile.interior.y + tile.interior.height {
                for x in tile.interior.x..tile.interior.x + tile.interior.width {
                    canvas[y as usize * w + x as usize] = 0xDEAD_BEEF;
                }
            }
        }
    }

    #[test]
    fn multi_stripe_blur_halo_assembly_has_zero_seam_contamination() {
        // Test width > BLUR_ROW_HALO_W (1024) across multiple vertical stripes (including
        // 3 stripes at 2150 px wide and 2 stripes at 1200 px wide) with radii that produce
        // both full-width and narrow trailing tiles (e.g. `tw < radius`) at stripe edges.
        for (w, h, bx, by, bw, bh, sigma) in [
            (1280usize, 260usize, 16u32, 20u32, 1200u32, 220u32, 11.0f32),
            (2200usize, 180usize, 10u32, 12u32, 2150u32, 150u32, 8.0f32),
            (1280usize, 180usize, 0u32, 0u32, 1280u32, 180u32, 5.0f32),
        ] {
            let mut canvas = vec![0u32; w * h];
            for y in 0..h {
                for x in 0..w {
                    canvas[y * w + x] = (y as u32) * 10000 + (x as u32);
                }
            }
            let op = BlurOp {
                region: Rect {
                    x: bx,
                    y: by,
                    width: bw,
                    height: bh,
                },
                sigma,
                tint: None,
                scissor: Rect {
                    x: 0,
                    y: 0,
                    width: w as u32,
                    height: h as u32,
                },
                clip_mask: None,
            };
            let tiles = plan_tiles(&op, w as u32, h as u32);
            assert!(
                tiles.iter().any(|t| t.interior.x >= bx + BLUR_ROW_HALO_W),
                "case must cross stripe boundary"
            );

            let mut row_halo = vec![u32::MAX; (BLUR_ROW_HALO_W * BLUR_ROW_HALO_H) as usize];
            let mut col_halo = vec![u32::MAX; (BLUR_COL_HALO_W * BLUR_COL_HALO_H) as usize];
            let mut stripe_halo =
                vec![u32::MAX; (BLUR_STRIPE_HALO_W * BLUR_STRIPE_HALO_H) as usize];
            let mut tex_a = vec![u32::MAX; (BLUR_TILE_DIM * BLUR_TILE_DIM) as usize];

            for tile in &tiles {
                tex_a.fill(u32::MAX);
                for c in &tile.assemble {
                    let (src, src_w) = match c.source {
                        HaloSource::Canvas => (&canvas[..], w),
                        HaloSource::RowHalo => (&row_halo[..], BLUR_ROW_HALO_W as usize),
                        HaloSource::ColHalo => (&col_halo[..], BLUR_COL_HALO_W as usize),
                        HaloSource::StripeHalo => (&stripe_halo[..], BLUR_STRIPE_HALO_W as usize),
                    };
                    for dy in 0..c.src_rect.height as usize {
                        for dx in 0..c.src_rect.width as usize {
                            let v = src[(c.src_rect.y as usize + dy) * src_w
                                + (c.src_rect.x as usize + dx)];
                            tex_a[(c.dst_y as usize + dy) * BLUR_TILE_DIM as usize
                                + (c.dst_x as usize + dx)] = v;
                        }
                    }
                }
                let hx0 = tile.interior.x - tile.halo_left;
                let hy0 = tile.interior.y - tile.halo_top;
                for dy in 0..tile.halo_size[1] {
                    for dx in 0..tile.halo_size[0] {
                        let got = tex_a[(dy * BLUR_TILE_DIM + dx) as usize];
                        let expected = (hy0 + dy) * 10000 + (hx0 + dx);
                        assert_eq!(
                            got, expected,
                            "contaminated multi-stripe halo at tile {:?} local ({dx},{dy}) sigma={sigma}",
                            tile.interior
                        );
                    }
                }
                for s in &tile.saves {
                    let (dst, dst_w) = match s.target {
                        HaloSource::RowHalo => (&mut row_halo[..], BLUR_ROW_HALO_W as usize),
                        HaloSource::ColHalo => (&mut col_halo[..], BLUR_COL_HALO_W as usize),
                        HaloSource::StripeHalo => {
                            (&mut stripe_halo[..], BLUR_STRIPE_HALO_W as usize)
                        }
                        HaloSource::Canvas => unreachable!(),
                    };
                    for dy in 0..s.src_rect.height as usize {
                        for dx in 0..s.src_rect.width as usize {
                            let v = tex_a[(s.src_rect.y as usize + dy) * BLUR_TILE_DIM as usize
                                + (s.src_rect.x as usize + dx)];
                            dst[(s.dst_y as usize + dy) * dst_w + (s.dst_x as usize + dx)] = v;
                        }
                    }
                }
                for y in tile.interior.y..tile.interior.y + tile.interior.height {
                    for x in tile.interior.x..tile.interior.x + tile.interior.width {
                        canvas[y as usize * w + x as usize] = 0xDEAD_BEEF;
                    }
                }
            }
        }
    }
}
