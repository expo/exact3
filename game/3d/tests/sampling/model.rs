//! The registered model shader sampled at independently specified mip edges.
use super::{desc, frame, h};
use exact_game_3d::{ModelAssets, Solids};
use exact_game_asset::{Cells, Entry, Kind, Place, Sampling, Shelf};
use exact_game_render_core::Renderer;
use exact_gpu_device::*;

pub const CASES: usize = 72;

fn registered_shader() -> String {
    let catalogue = exact_game_asset::catalogue::write(
        256,
        [0; 2],
        &[Entry {
            handle: 1,
            digest: 0,
            group: 0,
            bytes: 349540,
            kind: Kind::ModelPicture,
            place: Place::Unplaced,
            sampling: Sampling::Linear,
            border: 1,
            layer: 0,
            origin: [0; 2],
            size: [256; 2],
            cells: Cells::Grid([9, 1]),
            keepers: 0,
        }],
        &[],
    );
    let mut solids = Solids::new();
    solids.models(ModelAssets::new(Shelf::default(), &catalogue).unwrap());
    let mut renderer = Renderer::new(Default::default(), 1, 1);
    renderer.add(solids);
    renderer.write_layer("models.colour.256", 0, [0, 0, 1, 1], &[0; 4]);
    let frame = renderer.upload();
    frame
        .commands
        .iter()
        .find_map(|c| match c {
            Command::CreateShaderModule(_, source, _) => Some(
                String::from_utf8(
                    frame.bytes[source.offset as usize..(source.offset + source.length) as usize]
                        .to_vec(),
                )
                .unwrap(),
            ),
            _ => None,
        })
        .expect("registered model shader")
}

pub fn model_frame(seed: u8) -> Frame {
    let mut shader = registered_shader();
    if seed == 1 {
        // The former model path: address once at the base level and then repeat.
        let from =
            "return model_texel(in.uv, p.x * 4096.0 + p.y * 16.0 + p.z, dpdx(in.uv), dpdy(in.uv));";
        assert!(shader.contains(from));
        shader = shader.replace(from, "let address = u32(p.z); let uv = model_uv(in.uv, address, 256.0); return textureSampleGrad(model_pic_0, model_repeat, uv, 0, dpdx(in.uv), dpdy(in.uv));");
    }
    if seed == 3 {
        let from = "if (wrap == 1u) { return fract(v); }";
        assert!(shader.contains(from));
        shader = shader.replace(from, "if (wrap != 0u) { return fract(v); }");
    }
    shader.push_str(r#"
@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
@fragment fn f(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let cell = u32(p.y) / 4u;
    let kind = cell % 6u;
    let level = array<f32, 4>(0.0, 1.0, 3.0, 1.5)[(cell / 6u) % 4u];
    var edge = array<vec2f, 6>(vec2f(1.0, 2.25), vec2f(2.25, 1.0), vec2f(1.0, 2.25), vec2f(2.25, 1.0), vec2f(1.0), vec2f(1.0))[kind];
    if (cell >= 24u && cell < 48u) {
        edge = array<vec2f, 6>(vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(0.0), vec2f(0.0))[kind];
    }
    if (cell >= 48u) {
        edge = array<vec2f, 6>(vec2f(-1.0, -0.25), vec2f(-0.25, -1.0), vec2f(-1.0, -0.25), vec2f(-0.25, -1.0), vec2f(-1.0), vec2f(-0.25))[kind];
    }
    var input: LitOut;
    input.material = kind;
    input.uv = edge + (p.xy - vec2f(2.5, f32(cell * 4u) + 2.5)) * exp2(level) / 256.0;
    return model_picture(input);
}
"#);
    let mut out = frame(1, 0, &shader);
    let mut sampled = desc(1, TextureUsage::COPY_DST | TextureUsage::TEXTURE_BINDING);
    sampled.size = Size {
        width: 256,
        height: 256,
    };
    out.commands[0] = Command::CreateMipTexture(h(0), sampled, 9);
    if let Command::CreateTexture(_, d) = &mut out.commands[1] {
        d.size = Size {
            width: 4,
            height: CASES as u32 * 4,
        };
    }
    let mut payload = vec![0u8; 6 * 128];
    for (i, address) in [4u32, 1, 6, 9, 0, 5].into_iter().enumerate() {
        payload[i * 128 + 48..i * 128 + 52].copy_from_slice(&1.0f32.to_le_bytes());
        payload[i * 128 + 56..i * 128 + 60].copy_from_slice(&(address as f32).to_le_bytes());
    }
    let offset = out.bytes.len() as u32;
    out.bytes.extend(&payload);
    out.commands.insert(
        0,
        Command::CreateBuffer(
            h(0),
            BufferDesc {
                size: payload.len() as u64,
                usage: BufferUsage::STORAGE | BufferUsage::COPY_DST,
            },
        ),
    );
    out.commands.insert(
        1,
        Command::WriteBuffer {
            buffer: h(0),
            offset: 0,
            bytes: ByteRange {
                offset,
                length: payload.len() as u32,
            },
        },
    );
    for c in &mut out.commands {
        match c {
            Command::CreateSampler(_, d) => {
                d.mag = Filter::Linear;
                d.min = Filter::Linear;
                d.mipmap = Filter::Linear;
                d.address = AddressMode::Repeat;
            }
            Command::CreateBindGroupLayout(_, entries) => {
                *entries = vec![
                    BindingLayout {
                        binding: 0,
                        visibility: Stages::Fragment,
                        kind: BindingKind::StorageRead,
                    },
                    BindingLayout {
                        binding: 8,
                        visibility: Stages::Fragment,
                        kind: BindingKind::Sampler,
                    },
                    BindingLayout {
                        binding: 9,
                        visibility: Stages::Fragment,
                        kind: BindingKind::Sampler,
                    },
                ];
                entries.extend((2..8).map(|binding| BindingLayout {
                    binding,
                    visibility: Stages::Fragment,
                    kind: BindingKind::TextureArray,
                }));
            }
            Command::CreateBindGroup(_, _, entries) => {
                *entries = vec![
                    Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(h(0), 0, payload.len() as u64),
                    },
                    Binding {
                        binding: 8,
                        resource: BindingResource::Sampler(h(0)),
                    },
                    Binding {
                        binding: 9,
                        resource: BindingResource::Sampler(h(1)),
                    },
                ];
                entries.extend((2..8).map(|binding| Binding {
                    binding,
                    resource: BindingResource::Texture(h(0)),
                }));
            }
            Command::CreatePipelineLayout(_, groups) => *groups = vec![h(1), h(0)],
            Command::SetBindGroup(slot, _) => *slot = 1,
            _ => (),
        }
    }
    let at = out
        .commands
        .iter()
        .position(|c| matches!(c, Command::CreateBindGroup(..)))
        .unwrap();
    out.commands.insert(
        at,
        Command::CreateSampler(
            h(1),
            SamplerDesc {
                address: AddressMode::ClampToEdge,
                mag: Filter::Linear,
                min: Filter::Linear,
                mipmap: Filter::Linear,
                compare: None,
            },
        ),
    );
    out.commands
        .insert(at, Command::CreateBindGroupLayout(h(1), vec![]));
    let at = out
        .commands
        .iter()
        .position(|c| matches!(c, Command::CreatePipelineLayout(..)))
        .unwrap();
    out.commands
        .insert(at, Command::CreateBindGroup(h(1), h(1), vec![]));
    let at = out
        .commands
        .iter()
        .position(|c| matches!(c, Command::SetBindGroup(..)))
        .unwrap();
    out.commands.insert(at, Command::SetBindGroup(0, h(1)));
    out.commands
        .retain(|c| !matches!(c, Command::WriteTexture(..)));
    let at = out
        .commands
        .iter()
        .position(|c| matches!(c, Command::BeginRenderPass(..)))
        .unwrap();
    for level in 0..9 {
        let side = 256 >> level;
        let offset = out.bytes.len() as u32;
        for y in 0..side {
            for x in 0..side {
                out.bytes.extend([
                    if x >= side / 2 { 255 } else { 0 },
                    if y >= side / 2 { 255 } else { 0 },
                    if level % 2 == 1 { 255 } else { 0 },
                    255,
                ]);
            }
        }
        out.commands.insert(
            at,
            Command::WriteTextureMip(
                h(0),
                Rect {
                    x: 0,
                    y: 0,
                    width: side,
                    height: side,
                },
                ByteRange {
                    offset,
                    length: side * side * 4,
                },
                side * 4,
                0,
                if seed == 2 { 0 } else { level },
            ),
        );
    }
    out
}

pub fn accepted(pixels: &[u8]) -> bool {
    (0..CASES).all(|cell| {
        let at = ((cell * 4 + 2) * 4 + 2) * 4;
        let blue = [0, 255, 255, 128][(cell / 6) % 4];
        let edges = [
            [
                [255, 0],
                [0, 255],
                [255, 0],
                [0, 255],
                [255, 255],
                [128, 128],
            ],
            [[0, 128], [128, 0], [0, 128], [128, 0], [0, 0], [128, 128]],
            [
                [0, 255],
                [255, 0],
                [255, 255],
                [255, 255],
                [0, 0],
                [255, 255],
            ],
        ];
        let [r, g] = edges[cell / 24][cell % 6];
        pixels[at..at + 4]
            .iter()
            .zip([r, g, blue, 255])
            .all(|(&a, b)| a.abs_diff(b) <= 2)
    })
}
