use super::*;
pub(super) struct PassContext<'a> {
    pub no_depth: Option<&'a ProtocolObject<dyn MTLDepthStencilState>>,
    pub sample: Option<(&'a ProtocolObject<dyn MTLCounterSampleBuffer>, usize, usize)>,
    pub indirect: Option<indirect::PassIndirect<'a>>,
}

pub(super) fn render(
    scope: &ffi::EncoderScope<'_>,
    pass: &PassDesc,
    commands: &[Command],
    r: &Resources,
    ctx: PassContext<'_>,
    count: &mut MetalCounters,
) -> Result<(), String> {
    let PassContext {
        no_depth,
        sample,
        indirect,
    } = ctx;
    let d = ffi::pass_descriptor()?;
    for (index, a) in pass.colors.iter().enumerate() {
        let c = ffi::pass_color(&d, index)?;
        c.setTexture(Some(r.view(a.view.index)));
        match a.load {
            ColorLoad::Clear(values) => {
                let [red, green, blue, alpha] = values.map(|x| f64::from(x.value()));
                c.setClearColor(MTLClearColor {
                    red,
                    green,
                    blue,
                    alpha,
                });
                c.setLoadAction(MTLLoadAction::Clear);
            }
            ColorLoad::Load => c.setLoadAction(MTLLoadAction::Load),
        }
        if let Some(h) = a.resolve {
            c.setResolveTexture(Some(r.view(h.index)));
            c.setStoreAction(if a.store == Store::Store {
                MTLStoreAction::StoreAndMultisampleResolve
            } else {
                MTLStoreAction::MultisampleResolve
            });
        } else {
            c.setStoreAction(store(a.store));
        }
    }
    if let Some(a) = &pass.depth {
        let depth = ffi::pass_depth(&d)?;
        depth.setTexture(Some(r.view(a.view.index)));
        match a.load {
            DepthLoad::Clear(v) => {
                depth.setClearDepth(v.value().into());
                depth.setLoadAction(MTLLoadAction::Clear);
            }
            DepthLoad::Load => depth.setLoadAction(MTLLoadAction::Load),
        }
        depth.setStoreAction(store(a.store));
    }
    if let Some((buf, start, end)) = sample {
        ffi::attach_pass_timestamps(&d, buf, start, end);
    }
    let enc = scope.open(
        scope
            .cmd
            .renderCommandEncoderWithDescriptor(&d)
            .ok_or("Metal render encoder allocation failed")?,
    );
    count.encoders_opened(1);
    let first = pass
        .colors
        .first()
        .map(|a| a.view)
        .or_else(|| pass.depth.as_ref().map(|a| a.view))
        .expect("pass has attachments");
    let tex = r.view(first.index);
    let (width, height) = (tex.width(), tex.height());
    enc.setViewport(MTLViewport {
        originX: 0.,
        originY: 0.,
        width: width as f64,
        height: height as f64,
        znear: 0.,
        zfar: 1.,
    });
    enc.setScissorRect(MTLScissorRect {
        x: 0,
        y: 0,
        width,
        height,
    });
    let mut pipeline_dirty = true;
    let mut dirty_groups = 0u8;
    let mut dirty_vertices = 0u16;
    let mut pipeline = None;
    let mut last_group = None;
    let mut groups: [Option<&[(u32, Bound)]>; 8] = [None; 8];
    type VertexSlot<'a> = (&'a ProtocolObject<dyn MTLBuffer>, usize, u64);
    let mut vertices: [Option<VertexSlot<'_>>; 16] = [None; 16];
    let mut stage_lengths = [[0u64; BUFFER_LIMIT as usize]; 2];
    let mut stage_sizes_valid = [false; 2];
    let mut index_buffer = None;
    let mut indirect_index: usize = 0;
    for c in commands {
        match c {
            Command::SetPipeline(h) => {
                if pipeline.is_some_and(|(index, _, _)| index == h.index) {
                    continue;
                }
                let p = r.pipeline(h.index);
                enc.setRenderPipelineState(&p.state);
                count.pipeline_sets(1);
                enc.setFrontFacingWinding(match p.desc.front {
                    FrontFace::Ccw => MTLWinding::CounterClockwise,
                    FrontFace::Cw => MTLWinding::Clockwise,
                });
                enc.setCullMode(match p.desc.cull {
                    Cull::None => MTLCullMode::None,
                    Cull::Front => MTLCullMode::Front,
                    Cull::Back => MTLCullMode::Back,
                });
                enc.setDepthStencilState(p.depth.as_deref().or(no_depth));
                let (bias, slope) = p
                    .desc
                    .depth
                    .as_ref()
                    .map_or((0., 0.), |d| (d.bias_constant as f32, d.bias_slope.value()));
                enc.setDepthBias_slopeScale_clamp(bias, slope, 0.);
                pipeline = Some((h.index, p, primitive(p.desc.topology)));
                pipeline_dirty = true;
                stage_sizes_valid = [false; 2];
            }
            Command::SetBindGroup(i, h) => {
                if last_group.replace((*i, h.index)) == Some((*i, h.index)) {
                    continue;
                }
                count.bind_group_lookups(1);
                let group = &**r.group(h.index);
                let slot = *i as usize;
                let changed =
                    groups[slot].is_none_or(|old| !std::ptr::eq(old.as_ptr(), group.as_ptr()));
                if changed {
                    groups[slot] = Some(group);
                    dirty_groups |= 1u8 << slot;
                }
            }
            Command::SetVertexBuffer(i, h, o, s) => {
                let buf = &**r.buffer(h.index);
                let next = (buf, *o as usize, *s);
                let slot = *i as usize;
                let changed = vertices[slot].is_none_or(|(old, oo, os)| {
                    !std::ptr::eq(old, buf) || oo != next.1 || os != next.2
                });
                if changed {
                    vertices[slot] = Some(next);
                    dirty_vertices |= 1u16 << slot;
                }
            }
            Command::SetIndexBuffer(h, f, o, _) => {
                index_buffer = Some((&**r.buffer(h.index), *f, *o as usize));
            }
            Command::SetViewport(v) => enc.setViewport(MTLViewport {
                originX: v.x.value().into(),
                originY: v.y.value().into(),
                width: v.width.value().into(),
                height: v.height.value().into(),
                znear: v.min_depth.value().into(),
                zfar: v.max_depth.value().into(),
            }),
            Command::SetBlendConstant(k) => enc.setBlendColorRed_green_blue_alpha(
                k.red.value(),
                k.green.value(),
                k.blue.value(),
                k.alpha.value(),
            ),
            Command::SetScissor(v) => {
                let x = width.min(v.x as usize);
                let y = height.min(v.y as usize);
                enc.setScissorRect(MTLScissorRect {
                    x,
                    y,
                    width: (v.width as usize).min(width - x),
                    height: (v.height as usize).min(height - y),
                });
            }
            Command::Draw(..)
            | Command::DrawIndexed(..)
            | Command::DrawIndirect(..)
            | Command::DrawIndexedIndirect(..) => {
                let (_, p, topology) = pipeline.expect("validated pipeline");
                if pipeline_dirty || dirty_groups != 0 || dirty_vertices != 0 {
                    for s in &p.stages {
                        let vertex = s.stage == Stages::Vertex;
                        let si = usize::from(!vertex);
                        let lengths = &mut stage_lengths[si];
                        let mut sizes_changed = !stage_sizes_valid[si];
                        for b in &s.bindings {
                            if !pipeline_dirty && (dirty_groups & (1u8 << b.group)) == 0 {
                                continue;
                            }
                            let entries = groups[b.group as usize].expect("validated group");
                            let bound = find_binding(entries, b.binding);
                            let slot = b
                                .buffer
                                .or(b.texture)
                                .or(b.sampler)
                                .expect("verified namespace");
                            if let Bound::Buffer(_, _, size) = bound
                                && lengths[slot as usize] != *size
                            {
                                lengths[slot as usize] = *size;
                                sizes_changed = true;
                            }
                            ffi::bind(&enc, vertex, slot, bound);
                            count.resource_binds(1);
                        }
                        for (i, slot) in s.vertex_buffer_slots.iter().enumerate() {
                            if !pipeline_dirty && (dirty_vertices & (1u16 << i)) == 0 {
                                continue;
                            }
                            let (buf, off, size) = vertices[i].expect("validated vertex buffer");
                            if lengths[*slot as usize] != size {
                                lengths[*slot as usize] = size;
                                sizes_changed = true;
                            }
                            ffi::bind_buffer(&enc, vertex, *slot, buf, off);
                            count.resource_binds(1);
                        }
                        if let Some(slot) = s.sizes_buffer_slot
                            && sizes_changed
                        {
                            ffi::sizes(
                                &enc,
                                vertex,
                                slot,
                                &s.pack_sizes_buffer(|s| lengths[s as usize]),
                            );
                            count.size_uploads(1);
                            stage_sizes_valid[si] = true;
                        }
                    }
                    pipeline_dirty = false;
                    dirty_groups = 0;
                    dirty_vertices = 0;
                }
                let clamped = if matches!(c, Command::DrawIndexedIndirect(..)) {
                    let slot = indirect.as_ref().map(|p| {
                        debug_assert!(indirect_index < p.count);
                        (
                            p.buffer,
                            p.base_offset + indirect_index * indirect::INDIRECT_ARGS_BYTES,
                        )
                    });
                    indirect_index += 1;
                    slot
                } else {
                    None
                };
                ffi::draw(&enc, topology, c, index_buffer, clamped, r);
                count.draws(1);
            }
            _ => unreachable!("validated pass"),
        }
    }
    enc.end();
    Ok(())
}
#[inline]
fn find_binding(entries: &[(u32, Bound)], binding: u32) -> &Bound {
    for (id, bound) in entries {
        if *id == binding {
            return bound;
        }
    }
    unreachable!("validated binding")
}
fn store(s: Store) -> MTLStoreAction {
    match s {
        Store::Store => MTLStoreAction::Store,
        Store::Discard => MTLStoreAction::DontCare,
    }
}
