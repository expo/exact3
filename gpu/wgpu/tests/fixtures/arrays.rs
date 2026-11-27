use exact_gpu_device::*;
pub const SHADER: &str = "@group(0) @binding(0) var t: texture_2d_array<f32>;
@group(0) @binding(1) var s: sampler;
@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
@fragment fn f(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return textureSampleLevel(t, s, p.xy / 4.0, LAYER, 0.0);
}";

pub fn h<K>(index: u32) -> Handle<K> {
    Handle::new(index, 1)
}

pub fn desc(layers: u32, usage: TextureUsage) -> TextureDesc {
    TextureDesc {
        size: Size {
            width: 4,
            height: 4,
        },
        format: Format::Rgba8Unorm,
        usage,
        samples: SampleCount::One,
        layers,
    }
}

/// Writes a colour into each layer of an array of `layers`, then draws layer
/// `sampled` over a 4 by 4 target and reads it back.
pub fn frame(layers: u32, sampled: u32, shader: &str) -> Frame {
    let colours = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    let mut bytes: Vec<u8> = shader.replace("LAYER", &sampled.to_string()).into();
    let source = ByteRange {
        offset: 0,
        length: bytes.len() as u32,
    };
    let entry = |name: &str, bytes: &mut Vec<u8>| {
        let offset = bytes.len() as u32;
        bytes.extend(name.as_bytes());
        ByteRange {
            offset,
            length: name.len() as u32,
        }
    };
    let (vertex, fragment) = (entry("v", &mut bytes), entry("f", &mut bytes));
    let sampled_usage = TextureUsage::COPY_DST | TextureUsage::TEXTURE_BINDING;
    let target_usage = TextureUsage::COPY_SRC | TextureUsage::RENDER_ATTACHMENT;
    let layout = |binding, kind| BindingLayout {
        binding,
        visibility: Stages::Fragment,
        kind,
    };
    let mut commands = vec![
        Command::CreateTexture(h(0), desc(layers, sampled_usage)),
        Command::CreateTexture(h(1), desc(0, target_usage)),
        Command::CreateTextureView(h(0), h(0)),
        Command::CreateTextureView(h(1), h(1)),
        Command::CreateSampler(
            h(0),
            SamplerDesc {
                address: AddressMode::ClampToEdge,
                mag: Filter::Nearest,
                min: Filter::Nearest,
                mipmap: Filter::Nearest,
                compare: None,
            },
        ),
        Command::CreateBindGroupLayout(
            h(0),
            vec![
                layout(0, BindingKind::TextureArray),
                layout(1, BindingKind::Sampler),
            ],
        ),
        Command::CreateBindGroup(
            h(0),
            h(0),
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Texture(h(0)),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Sampler(h(0)),
                },
            ],
        ),
        Command::CreatePipelineLayout(h(0), vec![h(0)]),
        Command::CreateShaderModule(h(0), source, Capabilities::default()),
        Command::CreateRenderPipeline(
            h(0),
            PipelineDesc {
                layout: h(0),
                shader: h(0),
                vertex_entry: vertex,
                fragment_entry: Some(fragment),
                vertices: vec![],
                targets: vec![ColorTarget {
                    format: Format::Rgba8Unorm,
                    blend: None,
                    write_mask: 15,
                }],
                depth: None,
                topology: Topology::TriangleList,
                strip_index: None,
                samples: SampleCount::One,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ),
    ];
    for layer in 0..layers {
        let offset = bytes.len() as u32;
        for _ in 0..16 {
            bytes.extend(colours[layer as usize]);
        }
        let region = Rect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        };
        let range = ByteRange { offset, length: 64 };
        commands.push(Command::WriteTexture(h(0), region, range, 16, layer));
    }
    commands.extend([
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view: h(1),
                resolve: None,
                load: ColorLoad::Clear([Scalar::new(0.0); 4]),
                store: Store::Store,
            }],
            depth: None,
            reads: vec![h(0)],
            pass: 0,
        }),
        Command::SetPipeline(h(0)),
        Command::SetBindGroup(0, h(0)),
        Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        Command::EndRenderPass,
        Command::ReadTexture {
            texture: h(1),
            into: 1,
        },
    ]);
    Frame { commands, bytes }
}

pub fn mip_frame(seed: u8) -> Frame {
    let shader = SHADER
        .replace("p.xy / 4.0", "vec2f(2.25, 0.25)")
        .replace("LAYER, 0.0", "LAYER, 1.0");
    let mut frame = frame(2, 1, &shader);
    if let Command::CreateTexture(h, d) = &frame.commands[0] {
        frame.commands[0] = Command::CreateMipTexture(*h, d.clone(), 3);
    }
    for c in &mut frame.commands {
        if let Command::CreateSampler(_, d) = c {
            d.address = if seed == 2 {
                AddressMode::ClampToEdge
            } else {
                AddressMode::Repeat
            };
        }
    }
    let offset = frame.bytes.len() as u32;
    frame
        .bytes
        .extend([255, 0, 0, 255, 0, 255, 0, 255].repeat(2));
    let at = frame
        .commands
        .iter()
        .position(|c| matches!(c, Command::BeginRenderPass(_)))
        .unwrap();
    frame.commands.insert(
        at,
        Command::WriteTextureMip(
            h(0),
            Rect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            },
            ByteRange { offset, length: 16 },
            8,
            1,
            if seed == 1 { 0 } else { 1 },
        ),
    );
    frame
}
