use super::*;
pub(super) fn render(
    scope: &ffi::EncoderScope<'_>,
    pass: &PassDesc,
    commands: &[Command],
    r: &Resources,
    count: &mut MetalCounters,
) -> Result<(), String> {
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
    let mut bindings_dirty = true;
    let mut pipeline = None;
    let mut last_group = None;
    let mut groups = BTreeMap::new();
    let mut vertices = BTreeMap::new();
    let mut index_buffer = None;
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
                enc.setDepthStencilState(p.depth.as_deref());
                let (bias, slope) = p
                    .desc
                    .depth
                    .as_ref()
                    .map_or((0., 0.), |d| (d.bias_constant as f32, d.bias_slope.value()));
                enc.setDepthBias_slopeScale_clamp(bias, slope, 0.);
                pipeline = Some((h.index, p, primitive(p.desc.topology)));
                bindings_dirty = true;
            }
            Command::SetBindGroup(i, h) => {
                if last_group.replace((*i, h.index)) == Some((*i, h.index)) {
                    continue;
                }
                count.bind_group_lookups(1);
                let group = r.group(h.index);
                bindings_dirty |= groups
                    .insert(*i, group)
                    .is_none_or(|old| !std::ptr::eq(old, group));
            }
            Command::SetVertexBuffer(i, h, o, s) => {
                bindings_dirty = true;
                vertices.insert(
                    *i,
                    Bound::Buffer(r.buffer(h.index).clone(), *o as usize, *s),
                );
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
            Command::Draw(..) | Command::DrawIndexed(..) | Command::DrawIndirect(..) => {
                let (_, p, topology) = pipeline.expect("validated pipeline");
                if bindings_dirty {
                    for s in &p.stages {
                        let vertex = s.stage == Stages::Vertex;
                        let mut lengths = [0; BUFFER_LIMIT as usize];
                        let mut bind = |slot: u8, b: &Bound| {
                            if let Bound::Buffer(_, _, size) = b {
                                lengths[slot as usize] = *size;
                            }
                            ffi::bind(&enc, vertex, slot, b);
                            count.resource_binds(1);
                        };
                        for b in &s.bindings {
                            let bound = &groups[&b.group][&b.binding];
                            bind(
                                b.buffer
                                    .or(b.texture)
                                    .or(b.sampler)
                                    .expect("verified namespace"),
                                bound,
                            );
                        }
                        for (i, slot) in s.vertex_buffer_slots.iter().enumerate() {
                            bind(*slot, &vertices[&(i as u32)]);
                        }
                        if let Some(slot) = s.sizes_buffer_slot {
                            ffi::sizes(
                                &enc,
                                vertex,
                                slot,
                                &s.pack_sizes_buffer(|s| lengths[s as usize]),
                            );
                            count.size_uploads(1);
                        }
                    }
                    bindings_dirty = false;
                }
                ffi::draw(&enc, topology, c, index_buffer, r);
                count.draws(1);
            }
            _ => unreachable!("validated pass"),
        }
    }
    enc.end();
    Ok(())
}
fn store(s: Store) -> MTLStoreAction {
    match s {
        Store::Store => MTLStoreAction::Store,
        Store::Discard => MTLStoreAction::DontCare,
    }
}
