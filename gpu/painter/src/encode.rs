//! Frame encoder for `Painter` submissions: span draws, destination-reading copies,
//! dual-atlas glyph quads, and tiled GPU two-pass separable Gaussian blur passes.
#![forbid(unsafe_code)]

use crate::{
    destination::SCRATCH,
    glyph::{CacheOutcome, GlyphAtlasCache, GlyphFormat},
    gpu::{Replay, SOLID, atlas_capacity, fits},
    gpu_blur::{
        BLUR_MAX_TILES_PER_SUBMISSION, BLUR_TILE_DIM, BlurTile, HaloSource, encode_blur_uniform,
    },
    resources::{
        BLENDS, BLUR_COL_HALO, BLUR_H_PIPELINE, BLUR_ROW_HALO, BLUR_STRIPE_HALO, BLUR_TEX_A,
        BLUR_TEX_B, BLUR_UNIFORM_BUFFER, BLUR_V_MASKED_PIPELINE, BLUR_V_PIPELINE, BLUR_VIEW_B,
        GLYPH_ALPHA_PIPELINE, GLYPH_ALPHA_TEXTURE, GLYPH_COLOR_PIPELINE, GLYPH_COLOR_TEXTURE,
        GLYPH_GROUP_BASE, MIB, Resources, SCRATCH_GROUP, SCRATCH_TEXTURE, append,
        blur_group_offset, blur_uniform_offset,
    },
    shaders::STRIDE,
    *,
};
use exact_gpu_device::{self as d, Command, Frame};

/// A submission's work in order: destination copies, span/glyph draws, or a GPU blur tile.
enum Step {
    Copy(d::Rect),
    /// `(pipeline, scissor, blend_constant, instance_count, uses_glyph_bind_group)`
    Draw(u32, d::Rect, Option<[f32; 4]>, u32, bool),
    /// Index into `blur_tiles` encoded in this submission.
    Blur(usize),
}

pub(crate) struct EncodeState<'a> {
    pub frame: &'a mut Frame,
    pub r: Resources,
    pub dim: u32,
    pub slot: u32,
    pub submission: u64,
    pub in_flight: &'a [u64],
    pub target_format: d::Format,
    pub pipelines: &'a mut u64,
    pub scratch: bool,
    pub glyph_ready: bool,
    pub glyph_cache: &'a mut GlyphAtlasCache,
}

/// Queue wrapper for batch consumption with constant-time front removal.
/// In test builds, records descriptor moves/steps per consumption (`1` for
/// `VecDeque::pop_front`, vs `remaining` for `Vec::remove(0)`) so regressions
/// verify linear O(N) consumption independently of wall time.
pub(crate) struct BatchQueue<T> {
    items: std::collections::VecDeque<T>,
    #[cfg(test)]
    moves: u64,
}

impl<T> BatchQueue<T> {
    pub(crate) fn new(items: std::collections::VecDeque<T>) -> Self {
        Self {
            items,
            #[cfg(test)]
            moves: 0,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(crate) fn front(&self) -> Option<&T> {
        self.items.front()
    }

    pub(crate) fn pop_front(&mut self) -> Option<T> {
        let item = self.items.pop_front()?;
        #[cfg(test)]
        {
            self.moves += 1;
        }
        Some(item)
    }

    #[cfg(test)]
    pub(crate) fn consumed_moves(&self) -> u64 {
        self.moves
    }
}

/// Encode up to one submission's worth of work from `replay` into `state.frame`.
/// Returns `true` if any work was encoded, or `false` if blocked (e.g. glyph atlas shelves
/// are all pinned by in-flight submissions so the caller should return `Pending`).
pub(crate) fn encode(state: &mut EncodeState<'_>, replay: &mut Replay) -> bool {
    let mut atlas = Vec::new();
    let mut instances = Vec::new();
    let mut steps = Vec::<Step>::new();
    let mut blur_tiles = Vec::<(BlurTile, Option<u32>)>::new();
    let mut glyph_upload_bytes = 0u32;
    let dim = state.dim;
    let atlas_base = state.slot * dim * dim / 2;
    let instance_base = state.slot * MIB / 2;

    // Drain batches in strict submission order.
    while let Some(batch) = replay.batches.front_mut() {
        if batch.is_empty() {
            #[cfg(test)]
            {
                if let Some(glyphs) = batch.glyphs.as_ref() {
                    replay.glyph_moves += glyphs.consumed_moves();
                }
                if let Some(tiles) = batch.blur_tiles.as_ref() {
                    replay.blur_moves += tiles.consumed_moves();
                }
            }
            replay.batches.pop_front();
            continue;
        }
        // 1. Span batch (existing solid, masked, shaded, floored, and destination-reading path).
        if let Some(s) = batch.spans.as_slice().first() {
            let used = instances.len() as u32 + STRIDE;
            if used > MIB / 2 {
                break;
            }
            let staging_used = used.saturating_add(glyph_upload_bytes);
            if staging_used
                .checked_add(16)
                .and_then(|v| v.checked_next_multiple_of(16384))
                .is_none_or(|r| r > MIB)
            {
                break;
            }
            let capacity = atlas_capacity(staging_used);
            let free = capacity.saturating_sub(atlas.len() as u32);
            if atlas.len() as u32 > capacity || (!s.bytes.is_empty() && free == 0) {
                break;
            }
            // A group starts where all of it fits, so its copies are made once
            // and every batch of it draws in this submission.
            if let Some((i, a)) = batch.group {
                let group_instances = (instances.len() as u32).saturating_add(i);
                let group_staging = group_instances.saturating_add(glyph_upload_bytes);
                let group_atlas = (atlas.len() as u32).saturating_add(a);
                if !steps.is_empty()
                    && (group_staging
                        .checked_add(16)
                        .and_then(|v| v.checked_next_multiple_of(16384))
                        .is_none_or(|r| r > MIB)
                        || !fits(group_instances, group_atlas)
                        || group_atlas > atlas_capacity(group_staging))
                {
                    break;
                }
                batch.group = None;
                steps.extend(
                    std::mem::take(&mut batch.copies)
                        .into_iter()
                        .map(Step::Copy),
                );
            }
            let left = s.width - batch.leading;
            // A shaded draw samples its colour once a pixel, one instance each.
            let width = match batch.ink {
                Ink::Shaded(_) => 1,
                _ if s.bytes.is_empty() => left,
                _ => left.min(free),
            };
            let x = s.x + batch.leading;
            let origin = if s.bytes.is_empty() {
                SOLID
            } else {
                let start = atlas_base + atlas.len() as u32;
                atlas.extend_from_slice(
                    &s.bytes[batch.leading as usize..(batch.leading + width) as usize],
                );
                start
            };
            instances.extend(
                [x as f32, s.y as f32, width as f32, 1.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes),
            );
            instances.extend(origin.to_le_bytes());
            instances.extend(
                batch
                    .ink
                    .sample(x, s.y)
                    .into_iter()
                    .flat_map(f32::to_le_bytes),
            );
            if let Some(Step::Draw(pipe, scissor, constant, n, false)) = steps.last_mut()
                && *pipe == batch.pipeline
                && *scissor == batch.scissor
                && *constant == batch.constant
            {
                *n += 1;
            } else {
                steps.push(Step::Draw(
                    batch.pipeline,
                    batch.scissor.clone(),
                    batch.constant,
                    1,
                    false,
                ));
            }
            if width == left {
                batch.spans.next();
                batch.leading = 0;
            } else {
                batch.leading += width;
            }
            continue;
        }

        // 2. Glyph batch (EXGL dual-atlas quads).
        if let Some(glyphs) = batch.glyphs.as_mut() {
            let Some(next_glyph) = glyphs.front() else {
                #[cfg(test)]
                {
                    replay.glyph_moves += glyphs.consumed_moves();
                }
                batch.glyphs = None;
                continue;
            };
            let used = instances.len() as u32 + STRIDE;
            if used > MIB / 2 {
                break;
            }
            let est_upload = state
                .glyph_cache
                .planned_upload_bytes(next_glyph.key, &next_glyph.bitmap);
            if !steps.is_empty()
                && used + glyph_upload_bytes + est_upload + atlas.len() as u32 > MIB - 32768
            {
                break;
            }
            match state.glyph_cache.place(
                next_glyph.key,
                &next_glyph.bitmap,
                state.submission,
                state.in_flight,
            ) {
                CacheOutcome::Hit {
                    cached,
                    upload_bytes,
                } => {
                    let g = glyphs.pop_front().expect("checked front");
                    let pipe = match cached.format {
                        GlyphFormat::Alpha8 => GLYPH_ALPHA_PIPELINE,
                        GlyphFormat::Rgba8 => GLYPH_COLOR_PIPELINE,
                    };
                    let origin = u32::from(cached.atlas_x) | (u32::from(cached.atlas_y) << 16);
                    instances.extend(
                        [
                            g.screen_x,
                            g.screen_y,
                            f32::from(cached.width),
                            f32::from(cached.height),
                        ]
                        .into_iter()
                        .flat_map(f32::to_le_bytes),
                    );
                    instances.extend(origin.to_le_bytes());
                    instances.extend(g.color.into_iter().flat_map(f32::to_le_bytes));
                    if let Some(Step::Draw(p, sc, k, n, true)) = steps.last_mut()
                        && *p == pipe
                        && *sc == batch.scissor
                        && k.is_none()
                    {
                        *n += 1;
                    } else {
                        steps.push(Step::Draw(pipe, batch.scissor.clone(), None, 1, true));
                    }
                    glyph_upload_bytes = glyph_upload_bytes.saturating_add(upload_bytes);
                }
                CacheOutcome::TooLarge => {
                    glyphs.pop_front();
                }
                CacheOutcome::Busy => {
                    break;
                }
            }
            continue;
        }

        // 3. GPU two-pass separable Gaussian blur tile batch.
        if let Some(tiles) = batch.blur_tiles.as_mut() {
            let Some(next_tile) = tiles.front() else {
                #[cfg(test)]
                {
                    replay.blur_moves += tiles.consumed_moves();
                }
                batch.blur_tiles = None;
                continue;
            };
            if blur_tiles.len() >= BLUR_MAX_TILES_PER_SUBMISSION {
                break;
            }
            let mask_origin = if let Some(mask_bytes) = next_tile.clip_mask.as_deref() {
                let staging_used = (instances.len() as u32).saturating_add(glyph_upload_bytes);
                let capacity = atlas_capacity(staging_used);
                let needed = mask_bytes.len() as u32;
                if (atlas.len() as u32).saturating_add(needed) > capacity {
                    break;
                }
                let origin = atlas_base + atlas.len() as u32;
                atlas.extend_from_slice(mask_bytes);
                Some(origin)
            } else {
                None
            };
            let tile = tiles.pop_front().expect("checked front");
            let idx = blur_tiles.len();
            blur_tiles.push((tile, mask_origin));
            steps.push(Step::Blur(idx));
            continue;
        }
    }

    if steps.is_empty() {
        return false;
    }

    let f = &mut *state.frame;
    let r = state.r;

    // Upload coverage atlas slices.
    let rows = atlas.len() as u32 / dim;
    let (body, tail) = atlas.split_at((rows * dim) as usize);
    for (data, y, width, height) in [
        (body, atlas_base / dim, dim, rows),
        (tail, atlas_base / dim + rows, tail.len() as u32, 1),
    ] {
        if !data.is_empty() {
            let bytes = append(f, data);
            f.commands.push(Command::WriteTexture(
                r.h(0),
                d::Rect {
                    x: 0,
                    y,
                    width,
                    height,
                },
                bytes,
                width,
                0,
            ));
        }
    }

    // Upload newly rasterized glyphs into the R8 alpha or RGBA8 color atlas.
    for upload in state.glyph_cache.take_uploads() {
        let (tex_off, bpp) = match upload.format {
            GlyphFormat::Alpha8 => (GLYPH_ALPHA_TEXTURE, 1u32),
            GlyphFormat::Rgba8 => (GLYPH_COLOR_TEXTURE, 4u32),
        };
        let bytes = append(f, &upload.bytes);
        f.commands.push(Command::WriteTexture(
            r.h(tex_off),
            d::Rect {
                x: upload.x,
                y: upload.y,
                width: upload.width,
                height: upload.height,
            },
            bytes,
            upload.width * bpp,
            0,
        ));
    }

    // Upload vertex instance buffer if any span or glyph draws were encoded.
    if !instances.is_empty() {
        let bytes = append(f, &instances);
        f.commands.push(Command::WriteBuffer {
            buffer: r.h(0),
            offset: u64::from(instance_base),
            bytes,
        });
    }

    // Upload per-slot viewport uniform.
    let mut viewport = Vec::with_capacity(16);
    viewport.extend(
        [replay.size.width as f32, replay.size.height as f32, 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    let bytes = append(f, &viewport);
    f.commands.push(Command::WriteBuffer {
        buffer: r.h(1),
        offset: u64::from(state.slot) * 256,
        bytes,
    });

    // Upload per-tile blur uniform pairs into this flight slot's region of BLUR_UNIFORM_BUFFER.
    if !blur_tiles.is_empty() {
        let mut uniform_blob = Vec::with_capacity(
            blur_tiles.len() * 2 * crate::gpu_blur::BLUR_UNIFORM_STRIDE as usize,
        );
        for (tile, mask_origin) in &blur_tiles {
            let [hw, hh] = tile.halo_size;
            // Horizontal pass: BLUR_TEX_A -> BLUR_TEX_B over `(0, 0, hw, hh)`.
            let h_u = encode_blur_uniform(
                [0.0, 0.0, hw as f32, hh as f32],
                [BLUR_TILE_DIM, BLUR_TILE_DIM],
                [0, 0],
                [hw - 1, hh - 1],
                tile.radius,
                None,
                &tile.weights,
                None,
            );
            uniform_blob.extend_from_slice(&h_u);
            // Vertical pass: BLUR_TEX_B -> canvas over `tile.interior`.
            let v_off_x = tile.halo_left as i32 - tile.interior.x as i32;
            let v_off_y = tile.halo_top as i32 - tile.interior.y as i32;
            let v_u = encode_blur_uniform(
                [
                    tile.interior.x as f32,
                    tile.interior.y as f32,
                    tile.interior.width as f32,
                    tile.interior.height as f32,
                ],
                [replay.size.width, replay.size.height],
                [v_off_x, v_off_y],
                [hw - 1, hh - 1],
                tile.radius,
                tile.tint,
                &tile.weights,
                mask_origin.map(|origin| (origin, tile.interior.width)),
            );
            uniform_blob.extend_from_slice(&v_u);
        }
        let bytes = append(f, &uniform_blob);
        f.commands.push(Command::WriteBuffer {
            buffer: r.h(BLUR_UNIFORM_BUFFER),
            offset: blur_uniform_offset(state.slot, 0, false),
            bytes,
        });
    }

    // Lazily create every required pipeline on first use.
    for step in &steps {
        match step {
            Step::Draw(blend, ..) => {
                let p = crate::resources::pipeline(*blend);
                if *state.pipelines & (1u64 << p) == 0 {
                    r.create_pipeline(f, p, state.target_format);
                    *state.pipelines |= 1u64 << p;
                }
            }
            Step::Blur(tile_idx) => {
                let v_pipe = if blur_tiles[*tile_idx].1.is_some() {
                    BLUR_V_MASKED_PIPELINE
                } else {
                    BLUR_V_PIPELINE
                };
                for p in [BLUR_H_PIPELINE, v_pipe] {
                    if *state.pipelines & (1u64 << p) == 0 {
                        r.create_pipeline(f, p, state.target_format);
                        *state.pipelines |= 1u64 << p;
                    }
                }
            }
            Step::Copy(_) => {}
        }
    }

    let mut reads = vec![r.h(0)];
    if state.scratch {
        reads.push(r.h(SCRATCH_TEXTURE));
    }
    if state.glyph_ready {
        reads.push(r.h(GLYPH_ALPHA_TEXTURE));
        reads.push(r.h(GLYPH_COLOR_TEXTURE));
    }
    let begin_canvas_pass = |f: &mut Frame, use_glyph: bool| {
        f.commands.push(Command::BeginRenderPass(d::PassDesc {
            colors: vec![d::ColorAttachment {
                view: replay.view,
                resolve: None,
                load: d::ColorLoad::Load,
                store: d::Store::Store,
            }],
            depth: None,
            reads: reads.clone(),
            pass: 0,
        }));
        let group0 = if use_glyph {
            r.h(GLYPH_GROUP_BASE + state.slot)
        } else {
            r.h(state.slot)
        };
        f.commands.push(Command::SetBindGroup(0, group0));
    };

    let mut offset = instance_base;
    let (mut open, mut bound_scratch, mut bound_glyph, mut constant) = (false, false, false, None);
    for step in steps {
        match step {
            Step::Copy(region) => {
                if std::mem::take(&mut open) {
                    f.commands.push(Command::EndRenderPass);
                }
                f.commands.push(Command::CopyTexture {
                    source: replay.canvas,
                    x: region.x % SCRATCH,
                    y: region.y % SCRATCH,
                    region,
                    target: r.h(SCRATCH_TEXTURE),
                });
            }
            Step::Blur(tile_idx) => {
                if std::mem::take(&mut open) {
                    f.commands.push(Command::EndRenderPass);
                }
                let (tile, mask_origin) = &blur_tiles[tile_idx];
                let idx = tile_idx as u32;
                let [hw, hh] = tile.halo_size;
                // 1. Assemble the exact unblurred halo into BLUR_TEX_A.
                for copy in &tile.assemble {
                    let source = match copy.source {
                        HaloSource::Canvas => replay.canvas,
                        HaloSource::RowHalo => r.h(BLUR_ROW_HALO),
                        HaloSource::ColHalo => r.h(BLUR_COL_HALO),
                        HaloSource::StripeHalo => r.h(BLUR_STRIPE_HALO),
                    };
                    f.commands.push(Command::CopyTexture {
                        source,
                        region: copy.src_rect.clone(),
                        target: r.h(BLUR_TEX_A),
                        x: copy.dst_x,
                        y: copy.dst_y,
                    });
                }
                // 2. Preserve unblurred right/bottom strips out of BLUR_TEX_A for future tiles.
                for save in &tile.saves {
                    let target = match save.target {
                        HaloSource::RowHalo => r.h(BLUR_ROW_HALO),
                        HaloSource::ColHalo => r.h(BLUR_COL_HALO),
                        HaloSource::StripeHalo => r.h(BLUR_STRIPE_HALO),
                        HaloSource::Canvas => unreachable!(),
                    };
                    f.commands.push(Command::CopyTexture {
                        source: r.h(BLUR_TEX_A),
                        region: save.src_rect.clone(),
                        target,
                        x: save.dst_x,
                        y: save.dst_y,
                    });
                }
                // 3. Horizontal Gaussian pass: BLUR_TEX_A -> BLUR_TEX_B.
                f.commands.push(Command::BeginRenderPass(d::PassDesc {
                    colors: vec![d::ColorAttachment {
                        view: r.h(BLUR_VIEW_B),
                        resolve: None,
                        load: d::ColorLoad::Load,
                        store: d::Store::Store,
                    }],
                    depth: None,
                    reads: vec![r.h(BLUR_TEX_A)],
                    pass: 0,
                }));
                f.commands.extend([
                    Command::SetPipeline(r.h(BLUR_H_PIPELINE)),
                    Command::SetBindGroup(0, r.h(blur_group_offset(state.slot, idx, false))),
                    Command::SetScissor(d::Rect {
                        x: 0,
                        y: 0,
                        width: hw,
                        height: hh,
                    }),
                    Command::Draw(d::Span { start: 0, end: 6 }, d::Span { start: 0, end: 1 }),
                    Command::EndRenderPass,
                ]);
                // 4. Vertical Gaussian pass: BLUR_TEX_B -> canvas, scissored to exact interior
                //    (and modulated by the active clip mask when present).
                let v_pipe = if mask_origin.is_some() {
                    BLUR_V_MASKED_PIPELINE
                } else {
                    BLUR_V_PIPELINE
                };
                f.commands.push(Command::BeginRenderPass(d::PassDesc {
                    colors: vec![d::ColorAttachment {
                        view: replay.view,
                        resolve: None,
                        load: d::ColorLoad::Load,
                        store: d::Store::Store,
                    }],
                    depth: None,
                    reads: vec![r.h(BLUR_TEX_B), r.h(BLUR_TEX_A), r.h(0)],
                    pass: 0,
                }));
                f.commands.extend([
                    Command::SetPipeline(r.h(v_pipe)),
                    Command::SetBindGroup(0, r.h(blur_group_offset(state.slot, idx, true))),
                    Command::SetScissor(tile.scissor.clone()),
                    Command::Draw(d::Span { start: 0, end: 6 }, d::Span { start: 0, end: 1 }),
                    Command::EndRenderPass,
                ]);
            }
            Step::Draw(pipe, scissor, k, n, use_glyph) => {
                if !open {
                    begin_canvas_pass(f, use_glyph);
                    open = true;
                    bound_scratch = false;
                    bound_glyph = use_glyph;
                    constant = None;
                } else if bound_glyph != use_glyph {
                    let group0 = if use_glyph {
                        r.h(GLYPH_GROUP_BASE + state.slot)
                    } else {
                        r.h(state.slot)
                    };
                    f.commands.push(Command::SetBindGroup(0, group0));
                    bound_glyph = use_glyph;
                }
                if !use_glyph && pipe >= BLENDS.len() as u32 && !bound_scratch {
                    f.commands
                        .push(Command::SetBindGroup(1, r.h(SCRATCH_GROUP)));
                    bound_scratch = true;
                }
                let size = n * STRIDE;
                if let Some([red, green, blue, alpha]) = k
                    && constant != k
                {
                    constant = k;
                    f.commands.push(Command::SetBlendConstant(d::BlendConstant {
                        red: d::Scalar::new(red),
                        green: d::Scalar::new(green),
                        blue: d::Scalar::new(blue),
                        alpha: d::Scalar::new(alpha),
                    }));
                }
                f.commands.extend([
                    Command::SetPipeline(r.h(crate::resources::pipeline(pipe))),
                    Command::SetScissor(scissor),
                    Command::SetVertexBuffer(0, r.h(0), offset.into(), size.into()),
                    Command::Draw(d::Span { start: 0, end: 6 }, d::Span { start: 0, end: n }),
                ]);
                offset += size;
            }
        }
    }
    if open {
        f.commands.push(Command::EndRenderPass);
    }
    true
}
