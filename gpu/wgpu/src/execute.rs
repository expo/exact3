use crate::{WgpuDevice, convert as cv};
use exact_gpu_device::*;
use std::num::NonZeroU64;
impl WgpuDevice {
    pub(crate) fn command(&mut self, frame: &Frame, index: usize) {
        use Command::*;
        match &frame.commands[index] {
            CreateBuffer(h, d) => {
                self.resources.buffers.insert(
                    h.index,
                    self.raw.create_buffer(&wgpu::BufferDescriptor {
                        label: None,
                        size: d.size,
                        usage: cv::buffer_usage(d.usage),
                        mapped_at_creation: false,
                    }),
                );
            }
            CreateTexture(h, d) | CreateMipTexture(h, d, _) => {
                let t = self.raw.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: d.size.width,
                        height: d.size.height,
                        depth_or_array_layers: d.layers.max(1),
                    },
                    mip_level_count: match &frame.commands[index] {
                        CreateMipTexture(_, _, levels) => *levels,
                        _ => 1,
                    },
                    sample_count: cv::samples(d.samples),
                    dimension: wgpu::TextureDimension::D2,
                    format: cv::format(d.format),
                    usage: cv::texture_usage(d.usage),
                    view_formats: &[],
                });
                self.resources.textures.insert(h.index, (t, d.clone()));
            }
            CreateTextureView(h, t) => {
                let (texture, d) = &self.resources.textures[&t.index];
                // A view of an array is an array view, whatever its layer count.
                let dimension = (d.layers > 0).then_some(wgpu::TextureViewDimension::D2Array);
                #[cfg(debug_assertions)]
                let dimension = dimension.filter(|_| self.seed_layers != 2);
                let view = texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension,
                    ..Default::default()
                });
                self.resources.views.insert(h.index, view);
            }
            CreateSampler(h, d) => {
                self.resources.samplers.insert(
                    h.index,
                    self.raw.create_sampler(&wgpu::SamplerDescriptor {
                        address_mode_u: cv::address(d.address),
                        address_mode_v: cv::address(d.address),
                        address_mode_w: cv::address(d.address),
                        mag_filter: cv::filter(d.mag),
                        min_filter: cv::filter(d.min),
                        mipmap_filter: cv::mipmap(d.mipmap),
                        compare: d.compare.map(cv::compare),
                        ..Default::default()
                    }),
                );
            }
            CreateShaderModule(h, r, _) => {
                self.resources.shaders.insert(
                    h.index,
                    self.raw.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: None,
                        source: wgpu::ShaderSource::Wgsl(
                            std::str::from_utf8(arena(frame, *r).expect("validated range"))
                                .expect("validated text")
                                .into(),
                        ),
                    }),
                );
            }
            #[cfg(not(target_arch = "wasm32"))]
            CreateBakedShaderModule(h, key, _) => {
                self.resources.shaders.insert(
                    h.index,
                    self.raw.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: None,
                        source: wgpu::ShaderSource::Wgsl(
                            self.shader_sources
                                .as_ref()
                                .expect("validated native comparison")[key]
                                .as_str()
                                .into(),
                        ),
                    }),
                );
            }
            CreateBindGroupLayout(h, entries) => {
                self.resources.layouts.insert(
                    h.index,
                    self.raw
                        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                            label: None,
                            entries: &entries.iter().map(cv::binding).collect::<Vec<_>>(),
                        }),
                );
            }
            CreateBindGroup(h, layout, entries) => {
                let entries: Vec<_> = entries
                    .iter()
                    .map(|e| wgpu::BindGroupEntry {
                        binding: e.binding,
                        resource: match &e.resource {
                            BindingResource::Buffer(h, offset, size) => {
                                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                    buffer: &self.resources.buffers[&h.index],
                                    offset: *offset,
                                    size: NonZeroU64::new(*size),
                                })
                            }
                            BindingResource::Texture(h) => {
                                wgpu::BindingResource::TextureView(&self.resources.views[&h.index])
                            }
                            BindingResource::Sampler(h) => {
                                wgpu::BindingResource::Sampler(&self.resources.samplers[&h.index])
                            }
                        },
                    })
                    .collect();
                self.resources.groups.insert(
                    h.index,
                    self.raw.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: None,
                        layout: &self.resources.layouts[&layout.index],
                        entries: &entries,
                    }),
                );
            }
            CreatePipelineLayout(h, groups) => {
                let groups: Vec<_> = groups
                    .iter()
                    .map(|g| Some(&self.resources.layouts[&g.index]))
                    .collect();
                self.resources.pipeline_layouts.insert(
                    h.index,
                    self.raw
                        .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                            label: None,
                            bind_group_layouts: &groups,
                            immediate_size: 0,
                        }),
                );
            }
            CreateRenderPipeline(h, d) => {
                self.pipeline(frame, *h, d);
            }
            Destroy(kind, h) => self.resources.remove(*kind, h.index),
            WriteBuffer { .. } => unreachable!("buffer writes are batched together"),
            WriteTexture(h, r, bytes, pitch, layer)
            | WriteTextureMip(h, r, bytes, pitch, layer, _) => {
                #[cfg(debug_assertions)]
                let layer = if self.seed_layers == 1 { &0 } else { layer };
                let (texture, d) = &self.resources.textures[&h.index];
                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: match &frame.commands[index] {
                            WriteTextureMip(_, _, _, _, _, mip) => *mip,
                            _ => 0,
                        },
                        origin: wgpu::Origin3d {
                            x: r.x,
                            y: r.y,
                            z: *layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    arena(frame, *bytes).expect("validated range"),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(*pitch),
                        rows_per_image: Some(r.height),
                    },
                    wgpu::Extent3d {
                        width: r.width,
                        height: r.height,
                        depth_or_array_layers: 1,
                    },
                );
                #[cfg(debug_assertions)]
                {
                    self.uploaded +=
                        r.width as u64 * r.height as u64 * d.format.bytes_per_pixel() as u64;
                }
                let _ = d;
            }
            ReadTexture {
                texture: h,
                into: id,
            } => {
                let (texture, desc) = &self.resources.textures[&h.index];
                self.copy_out(texture, desc, *id, index);
            }
            Present { target } => match target {
                PresentTarget::Surface { surface, texture } => {
                    self.present_surface(*surface, *texture);
                    self.presented = Some(*texture);
                }
                PresentTarget::SharedTexture(_) | PresentTarget::CompletedImage(_) => {}
            },
            BeginRenderPass(_)
            | SetPipeline(_)
            | SetBindGroup(..)
            | SetVertexBuffer(..)
            | SetIndexBuffer(..)
            | SetViewport(_)
            | SetScissor(_)
            | Draw(..)
            | DrawIndexed(..)
            | DrawIndirect(..)
            | DrawIndexedIndirect(..)
            | EndRenderPass => unreachable!("pass commands are executed together"),
        }
    }
    fn pipeline(&mut self, frame: &Frame, h: Handle<RenderPipeline>, d: &PipelineDesc) {
        let attributes: Vec<Vec<_>> = d
            .vertices
            .iter()
            .map(|v| {
                v.attributes
                    .iter()
                    .map(|a| wgpu::VertexAttribute {
                        format: cv::vertex(a.format),
                        offset: a.offset,
                        shader_location: a.location,
                    })
                    .collect()
            })
            .collect();
        let buffers: Vec<_> = d
            .vertices
            .iter()
            .zip(&attributes)
            .map(|(v, attributes)| {
                Some(wgpu::VertexBufferLayout {
                    array_stride: v.stride,
                    step_mode: cv::step(v.step),
                    attributes,
                })
            })
            .collect();
        let targets: Vec<_> = d
            .targets
            .iter()
            .map(|t| {
                Some(wgpu::ColorTargetState {
                    format: cv::format(t.format),
                    blend: t.blend.as_ref().map(|b| wgpu::BlendState {
                        color: cv::blend(&b.color),
                        alpha: cv::blend(&b.alpha),
                    }),
                    write_mask: wgpu::ColorWrites::from_bits_truncate(t.write_mask),
                })
            })
            .collect();
        let entry = |r| {
            std::str::from_utf8(arena(frame, r).expect("validated range"))
                .expect("validated entry point")
        };
        let p = self
            .raw
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: None,
                layout: Some(&self.resources.pipeline_layouts[&d.layout.index]),
                vertex: wgpu::VertexState {
                    module: &self.resources.shaders[&d.shader.index],
                    entry_point: Some(entry(d.vertex_entry)),
                    compilation_options: Default::default(),
                    buffers: &buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology: cv::topology(d.topology),
                    strip_index_format: d.strip_index.map(cv::index),
                    front_face: cv::front(d.front),
                    cull_mode: match d.cull {
                        Cull::None => None,
                        Cull::Front => Some(wgpu::Face::Front),
                        Cull::Back => Some(wgpu::Face::Back),
                    },
                    ..Default::default()
                },
                depth_stencil: d.depth.as_ref().map(|s| wgpu::DepthStencilState {
                    format: cv::format(s.format),
                    depth_write_enabled: Some(s.write),
                    depth_compare: Some(cv::compare(s.compare)),
                    stencil: wgpu::StencilState {
                        front: cv::stencil(&s.stencil.front),
                        back: cv::stencil(&s.stencil.back),
                        read_mask: s.stencil.read_mask,
                        write_mask: s.stencil.write_mask,
                    },
                    bias: wgpu::DepthBiasState {
                        constant: self.bias_constant(s),
                        slope_scale: self.bias_slope(s),
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState {
                    count: cv::samples(d.samples),
                    ..Default::default()
                },
                fragment: d.fragment_entry.map(|entry_range| wgpu::FragmentState {
                    module: &self.resources.shaders[&d.shader.index],
                    entry_point: Some(entry(entry_range)),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
                multiview_mask: None,
                cache: None,
            });
        self.resources.pipelines.insert(h.index, p);
    }
    pub(crate) fn render(&mut self, d: &PassDesc, commands: &[Command]) {
        let mut encoder = self
            .raw
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let colors: Vec<_> = d
            .colors
            .iter()
            .map(|a| {
                Some(wgpu::RenderPassColorAttachment {
                    view: &self.resources.views[&a.view.index],
                    depth_slice: None,
                    resolve_target: a.resolve.map(|h| &self.resources.views[&h.index]),
                    ops: wgpu::Operations {
                        load: match a.load {
                            ColorLoad::Load => wgpu::LoadOp::Load,
                            ColorLoad::Clear(c) => wgpu::LoadOp::Clear(wgpu::Color {
                                r: c[0].value() as f64,
                                g: c[1].value() as f64,
                                b: c[2].value() as f64,
                                a: c[3].value() as f64,
                            }),
                        },
                        store: cv::store(a.store),
                    },
                })
            })
            .collect();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &colors,
                depth_stencil_attachment: d.depth.as_ref().map(|a| {
                    wgpu::RenderPassDepthStencilAttachment {
                        view: &self.resources.views[&a.view.index],
                        depth_ops: Some(wgpu::Operations {
                            load: match a.load {
                                DepthLoad::Load => wgpu::LoadOp::Load,
                                DepthLoad::Clear(v) => wgpu::LoadOp::Clear(v.value()),
                            },
                            store: cv::store(a.store),
                        }),
                        stencil_ops: None,
                    }
                }),
                ..Default::default()
            });
            for command in commands {
                match command {
                    Command::SetPipeline(h) => {
                        pass.set_pipeline(&self.resources.pipelines[&h.index])
                    }
                    Command::SetBindGroup(slot, h) => {
                        pass.set_bind_group(*slot, &self.resources.groups[&h.index], &[])
                    }
                    Command::SetVertexBuffer(slot, h, offset, size) => pass.set_vertex_buffer(
                        *slot,
                        self.resources.buffers[&h.index].slice(*offset..offset + size),
                    ),
                    Command::SetIndexBuffer(h, f, offset, size) => pass.set_index_buffer(
                        self.resources.buffers[&h.index].slice(*offset..offset + size),
                        cv::index(*f),
                    ),
                    Command::SetViewport(v) => pass.set_viewport(
                        v.x.value(),
                        v.y.value(),
                        v.width.value(),
                        v.height.value(),
                        v.min_depth.value(),
                        v.max_depth.value(),
                    ),
                    Command::SetScissor(r) => pass.set_scissor_rect(r.x, r.y, r.width, r.height),
                    Command::Draw(v, i) => pass.draw(v.start..v.end, i.start..i.end),
                    Command::DrawIndexed(v, base, i) => {
                        pass.draw_indexed(v.start..v.end, *base, i.start..i.end)
                    }
                    Command::DrawIndirect(h, o) => {
                        pass.draw_indirect(&self.resources.buffers[&h.index], *o)
                    }
                    Command::DrawIndexedIndirect(h, o) => {
                        pass.draw_indexed_indirect(&self.resources.buffers[&h.index], *o)
                    }
                    _ => unreachable!("validated pass commands"),
                }
            }
        }
        self.queue.submit([encoder.finish()]);
        self.reply(ReplyBody::PassTime {
            pass: d.pass,
            nanos: None,
        });
    }
    /// Copies `texture`, as `d` describes it, to a buffer and replies its bytes as `id`.
    pub(crate) fn copy_out(
        &self,
        texture: &wgpu::Texture,
        d: &TextureDesc,
        id: ReadbackId,
        index: usize,
    ) {
        let row = d.size.width * d.format.bytes_per_pixel();
        let pitch = row.div_ceil(256) * 256;
        let buffer = self.raw.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: pitch as u64 * d.size.height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .raw
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: if d.format == Format::Depth32Float {
                    wgpu::TextureAspect::DepthOnly
                } else {
                    wgpu::TextureAspect::All
                },
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: Some(d.size.height),
                },
            },
            wgpu::Extent3d {
                width: d.size.width,
                height: d.size.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([encoder.finish()]);
        let tx = self.tx.clone();
        let generation = self.generation();
        let submission = self.current;
        let desc = d.clone();
        let mapped = buffer.clone();
        let pending = self.readbacks.clone();
        pending.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            pending.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            let reply = match result {
                Ok(()) => {
                    let data = mapped
                        .get_mapped_range(..)
                        .expect("completed mapping owns the whole buffer");
                    let bytes = data
                        .chunks_exact(pitch as usize)
                        .flat_map(|r| r[..row as usize].iter().copied())
                        .collect();
                    drop(data);
                    mapped.unmap();
                    ReplyBody::Readback {
                        id,
                        width: desc.size.width,
                        height: desc.size.height,
                        format: desc.format,
                        bytes,
                    }
                }
                Err(e) => ReplyBody::Fault {
                    command_index: Some(index as u32),
                    reason: format!("readback mapping: {e}; fix: resubmit after device recovery"),
                },
            };
            let _ = tx.send(Reply {
                submission,
                generation,
                body: reply,
            });
        });
    }
}

impl crate::Resources {
    pub(crate) fn remove(&mut self, kind: Kind, index: u32) {
        match kind {
            Kind::Buffer => {
                self.buffers.remove(&index);
            }
            Kind::Texture => {
                self.textures.remove(&index);
            }
            Kind::TextureView => {
                self.views.remove(&index);
            }
            Kind::Sampler => {
                self.samplers.remove(&index);
            }
            Kind::ShaderModule => {
                self.shaders.remove(&index);
            }
            Kind::BindGroupLayout => {
                self.layouts.remove(&index);
            }
            Kind::BindGroup => {
                self.groups.remove(&index);
            }
            Kind::PipelineLayout => {
                self.pipeline_layouts.remove(&index);
            }
            Kind::RenderPipeline => {
                self.pipelines.remove(&index);
            }
        }
    }
}

impl WgpuDevice {
    fn bias_constant(&self, state: &DepthState) -> i32 {
        #[cfg(debug_assertions)]
        if self.seed_bias {
            return 0;
        }
        state.bias_constant
    }
    fn bias_slope(&self, state: &DepthState) -> f32 {
        #[cfg(debug_assertions)]
        if self.seed_bias {
            return 0.0;
        }
        state.bias_slope.value()
    }
}
