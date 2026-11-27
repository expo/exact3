use exact_gpu_device::*;
fn add(bytes: &mut Vec<u8>, text: &[u8]) -> ByteRange {
    let r = ByteRange {
        offset: bytes.len() as u32,
        length: text.len() as u32,
    };
    bytes.extend(text);
    r
}
pub fn frame(samples: SampleCount, depth_only: bool, strip: bool) -> Frame {
    let mut bytes = vec![];
    let src = add(
        &mut bytes,
        br#"
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3));
    return vec4f(p[i], 0.25, 1);
}
@vertex fn near(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3));
    return vec4f(p[i], 0.75, 1);
}
@vertex fn strip(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array(vec2f(-1,-1), vec2f(1,-1), vec2f(-1,1), vec2f(1,1));
    return vec4f(p[i], 0.25, 1);
}
@fragment fn fs() -> @location(0) vec4f { return vec4f(1,0,0,1); }
"#,
    );
    let vs = add(&mut bytes, if strip { b"strip" } else { b"vs" });
    let near = add(&mut bytes, b"near");
    let fs = add(&mut bytes, b"fs");
    let desc = |format, samples| TextureDesc {
        size: Size {
            width: 8,
            height: 8,
        },
        format,
        samples,
        usage: TextureUsage::RENDER_ATTACHMENT
            | if samples == SampleCount::One {
                TextureUsage::COPY_SRC
            } else {
                TextureUsage(0)
            },
        layers: 0,
    };
    let mut commands = vec![
        Command::CreateTexture(Handle::new(0, 1), desc(Format::Rgba8Unorm, samples)),
        Command::CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
        Command::CreateShaderModule(Handle::new(0, 1), src, Capabilities::default()),
        Command::CreatePipelineLayout(Handle::new(0, 1), vec![]),
    ];
    let pipeline = PipelineDesc {
        layout: Handle::new(0, 1),
        shader: Handle::new(0, 1),
        vertex_entry: vs,
        fragment_entry: Some(fs),
        vertices: vec![],
        targets: vec![ColorTarget {
            format: Format::Rgba8Unorm,
            blend: None,
            write_mask: 15,
        }],
        depth: depth_only.then_some(DepthState {
            format: Format::Depth32Float,
            write: true,
            compare: Compare::GreaterEqual,
            stencil: StencilState::default(),
            bias_constant: 0,
            bias_slope: Scalar::new(0.0),
        }),
        topology: if strip {
            Topology::TriangleStrip
        } else {
            Topology::TriangleList
        },
        strip_index: strip.then_some(IndexFormat::Uint16),
        samples,
        cull: Cull::None,
        front: FrontFace::Ccw,
    };
    commands.push(Command::CreateRenderPipeline(
        Handle::new(0, 1),
        pipeline.clone(),
    ));
    if samples != SampleCount::One {
        commands.extend([
            Command::CreateTexture(
                Handle::new(1, 1),
                desc(Format::Rgba8Unorm, SampleCount::One),
            ),
            Command::CreateTextureView(Handle::new(1, 1), Handle::new(1, 1)),
        ]);
    }
    if depth_only {
        let mut depth_pipeline = pipeline;
        depth_pipeline.vertex_entry = near;
        depth_pipeline.fragment_entry = None;
        depth_pipeline.targets.clear();
        commands.extend([
            Command::CreateTexture(
                Handle::new(2, 1),
                desc(Format::Depth32Float, SampleCount::One),
            ),
            Command::CreateTextureView(Handle::new(2, 1), Handle::new(2, 1)),
            Command::CreateRenderPipeline(Handle::new(1, 1), depth_pipeline),
            Command::BeginRenderPass(PassDesc {
                colors: vec![],
                depth: Some(DepthAttachment {
                    view: Handle::new(2, 1),
                    load: DepthLoad::Clear(Scalar::new(0.)),
                    store: Store::Store,
                }),
                reads: vec![],
                pass: 1,
            }),
            Command::SetPipeline(Handle::new(1, 1)),
            Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
            Command::EndRenderPass,
        ]);
    }
    if strip {
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        let indices: Vec<_> = [0u16, 1, 2, 3]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let r = add(&mut bytes, &indices);
        commands.extend([
            Command::CreateBuffer(
                Handle::new(0, 1),
                BufferDesc {
                    size: 8,
                    usage: BufferUsage::COPY_DST | BufferUsage::INDEX,
                },
            ),
            Command::WriteBuffer {
                buffer: Handle::new(0, 1),
                offset: 0,
                bytes: r,
            },
        ]);
    }
    commands.extend([
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view: Handle::new(0, 1),
                resolve: (samples != SampleCount::One).then_some(Handle::new(1, 1)),
                load: ColorLoad::Clear([
                    Scalar::new(0.),
                    Scalar::new(0.),
                    Scalar::new(1.),
                    Scalar::new(1.),
                ]),
                store: Store::Store,
            }],
            depth: depth_only.then_some(DepthAttachment {
                view: Handle::new(2, 1),
                load: DepthLoad::Load,
                store: Store::Store,
            }),
            reads: vec![],
            pass: 2,
        }),
        Command::SetPipeline(Handle::new(0, 1)),
    ]);
    if strip {
        commands.extend([
            Command::SetIndexBuffer(Handle::new(0, 1), IndexFormat::Uint16, 0, 8),
            Command::DrawIndexed(Span { start: 0, end: 4 }, 0, Span { start: 0, end: 1 }),
        ]);
    } else {
        commands.push(Command::Draw(
            Span { start: 0, end: 3 },
            Span { start: 0, end: 1 },
        ));
    }
    commands.extend([
        Command::EndRenderPass,
        Command::ReadTexture {
            texture: Handle::new(u32::from(samples != SampleCount::One), 1),
            into: 0,
        },
    ]);
    Frame { commands, bytes }
}
pub fn biased(constant: i32, slope: f32) -> Frame {
    let mut f = frame(SampleCount::One, true, false);
    let shader = String::from_utf8(f.bytes.clone()).unwrap();
    let at = shader.find("return vec4f(p[i], 0.25, 1);").unwrap();
    // The same-length expression gives dz/dx = 1/4 in an eight-pixel target.
    f.bytes[at..at + 28].copy_from_slice(b"return vec4f(p[i],p[i].x,1);");
    for command in &mut f.commands {
        if let Command::CreateRenderPipeline(h, d) = command
            && h.index == 0
        {
            set_bias(d.depth.as_mut().unwrap(), constant, slope);
        }
    }
    f
}
pub fn set_bias(depth: &mut DepthState, constant: i32, slope: f32) {
    depth.bias_constant = constant;
    depth.bias_slope = Scalar::new(slope);
}
