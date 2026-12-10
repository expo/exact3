//! Shipping-scene GPU qualification under `LLP 1187 D6` and `LLP 1226.004 D1`.
//!
//! Two explicit qualification classes (`P11`):
//! - `ParityClass::ByteExact`: `max_channel_delta == 0` for geometry-backed
//!   `Rgba8Unorm` ID-pass readback, `LLP 1187.001 V5` asymmetric four-quadrant
//!   rotations (`0°/90°/180°/270°`), and solid-block `ASTC 4x4` GPU decode.
//! - `ParityClass::NumericBound { max_channel_delta }`: explicit advance
//!   per-channel bound (`<= 2/255`, non-blank, zero structural failures) for lit
//!   derivative/`pow` frames (`RenderScale::Medium` scaled render view and
//!   packaged `Plant Life` textured / scaled / `ASTC 4x4` scenes driven from the
//!   actual release-baked `AssetBakeSpec` shader bundle).

use exact_game_asset_bake::astc::encode_image_4x4;
use exact_game_bake::{RenderShaderDecl, TargetKind, bake_captured, capture_render_decls};
use exact_game_core::{Owner, Sim, View, ViewId};
use exact_game_host::{RenderScale, ViewFacts};
use exact_game_id_pass::{
    ExactVisibility, ID_GEOMETRY_WGSL, IdAlphaMask, IdBuffer, IdDrawItem, IdScene, IdVertex,
    OwnerRef, ProducerIdTable, audit_geometry_visibility, build_geometry_id_frame,
    build_geometry_id_frame_with_shader, encode_id, geometry_id_selection,
    geometry_id_vertex_layouts, rasterize_geometry_id,
};
use exact_game_render_core::ShaderKeys;
use exact_gpu_bake::{GameShaderLedger, GameTarget, ShaderRequest, bake_game, shader_key};
use exact_gpu_device::{
    AddressMode, Binding, BindingKind, BindingLayout, BindingResource, Buffer, BufferDesc,
    BufferUsage, ByteRange, Capabilities, ColorAttachment, ColorLoad, ColorTarget, Command, Cull,
    Device, Filter, Format, Frame, FrontFace, Handle, PassDesc, PipelineDesc, PresentTarget, Rect,
    SampleCount, SamplerDesc, Scalar, Size, Span, Stages, Store, Texture, TextureDesc,
    TextureUsage, Topology, VertexLayout,
};
use exact_gpu_manifest::sha256;
use exact_gpu_wgpu::WgpuDevice;

const IDENTITY_MVP: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

pub type SubmitFn = fn(&mut dyn Device, &Frame, u64) -> Result<Vec<Vec<u8>>, String>;

/// Explicit `LLP 1187 D6` qualification class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParityClass {
    /// Zero per-channel delta allowed across every pixel.
    ByteExact,
    /// Declared advance maximum per-channel delta (in `0..=255` UNORM steps).
    NumericBound { max_channel_delta: u8 },
}

/// Summary produced by [`compare_pictures`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParityReport {
    pub pixels: usize,
    pub differing_pixels: usize,
    pub max_channel_delta: u8,
}

/// Compares two RGBA8/BGRA8 frames strictly under `LLP 1187 D6`.
pub fn compare_pictures(
    name: &str,
    class: ParityClass,
    reference: &[u8],
    native: &[u8],
) -> Result<ParityReport, String> {
    if reference.len() != native.len() || !reference.len().is_multiple_of(4) || reference.is_empty()
    {
        return Err(format!(
            "{name}: picture byte-length mismatch (reference={}, native={})",
            reference.len(),
            native.len()
        ));
    }
    let blank_ref = reference.chunks_exact(4).all(|p| p == &reference[..4]);
    let blank_nat = native.chunks_exact(4).all(|p| p == &native[..4]);
    if blank_ref || blank_nat {
        return Err(format!(
            "{name}: picture is blank (ref_blank={blank_ref}, native_blank={blank_nat}, first={:?})",
            &native[..4]
        ));
    }
    let mut differing_pixels = 0usize;
    let mut max_channel_delta = 0u8;
    for (p, q) in reference.chunks_exact(4).zip(native.chunks_exact(4)) {
        let mut px_diff = false;
        for c in 0..4 {
            let d = p[c].abs_diff(q[c]);
            if d > 0 {
                px_diff = true;
                max_channel_delta = max_channel_delta.max(d);
            }
        }
        if px_diff {
            differing_pixels += 1;
        }
    }
    let limit = match class {
        ParityClass::ByteExact => 0,
        ParityClass::NumericBound { max_channel_delta } => max_channel_delta,
    };
    if max_channel_delta > limit {
        return Err(format!(
            "{name}: max channel delta {max_channel_delta} exceeds {:?} bound ({differing_pixels} of {} pixels differ)",
            class,
            reference.len() / 4
        ));
    }
    Ok(ParityReport {
        pixels: reference.len() / 4,
        differing_pixels,
        max_channel_delta,
    })
}

fn push_bytes(bytes: &mut Vec<u8>, data: &[u8]) -> ByteRange {
    let offset = bytes.len() as u32;
    bytes.extend_from_slice(data);
    ByteRange {
        offset,
        length: data.len() as u32,
    }
}

/// Converts a single-shader text [`Frame`] into a baked native [`Frame`] + manifest.
fn bake_frame_shaders(frame: &Frame, target: &GameTarget) -> Result<(Frame, Vec<u8>), String> {
    let mut modules: Vec<(String, Vec<Vec<VertexLayout>>)> = Vec::new();
    let mut handle_to_idx = std::collections::BTreeMap::new();
    for cmd in &frame.commands {
        match cmd {
            Command::CreateShaderModule(h, code, _) => {
                let text = String::from_utf8(
                    frame.bytes[code.offset as usize..][..code.length as usize].to_vec(),
                )
                .map_err(|e| format!("invalid UTF-8 WGSL: {e}"))?;
                handle_to_idx.insert(h.index, modules.len());
                modules.push((text, Vec::new()));
            }
            Command::CreateRenderPipeline(_, desc) => {
                if let Some(&idx) = handle_to_idx.get(&desc.shader.index) {
                    let layouts = &mut modules[idx].1;
                    if !layouts.contains(&desc.vertices) {
                        layouts.push(desc.vertices.clone());
                    }
                }
            }
            _ => {}
        }
    }
    let mut requests = Vec::new();
    for (wgsl, layouts) in &modules {
        for layout in layouts {
            requests.push(ShaderRequest {
                source_sha256: sha256(wgsl.as_bytes()),
                wgsl,
                vertices: layout,
            });
        }
    }
    let ledger: GameShaderLedger<'_> = [("shipping", requests)].into();
    let manifest = bake_game(&ledger, "shipping", target)?;

    let mut keyed = frame.clone();
    for cmd in &mut keyed.commands {
        if let Command::CreateShaderModule(h, code, caps) = *cmd {
            let text =
                std::str::from_utf8(&frame.bytes[code.offset as usize..][..code.length as usize])
                    .map_err(|e| format!("invalid UTF-8 WGSL: {e}"))?;
            let key = shader_key(text)?;
            *cmd = Command::CreateBakedShaderModule(h, key, caps);
        }
    }
    Ok((keyed, manifest))
}

#[cfg(target_os = "macos")]
fn open_native_with_caps(manifest: &[u8], caps: Capabilities) -> Result<Box<dyn Device>, String> {
    let mut metal = exact_gpu_metal::MetalDevice::new(caps)?;
    metal.register_shaders(exact_gpu_manifest::decode_metal_manifest(manifest)?)?;
    Ok(Box::new(metal))
}

#[cfg(target_os = "linux")]
fn open_native_with_caps(manifest: &[u8], caps: Capabilities) -> Result<Box<dyn Device>, String> {
    let mut vk = exact_gpu_vulkan::VulkanDevice::new(caps)?;
    let entries = exact_gpu_manifest::decode_vulkan_manifest(manifest)?;
    // SAFETY: entries were produced in this run by `bake_game` with the pinned validator.
    unsafe { vk.register_shaders(entries)? };
    Ok(Box::new(vk))
}

/// 1. Byte-exact geometry-backed `Rgba8Unorm` GPU ID-pass (`LLP 1226.000 D2`, `1226.004 D1`).
pub fn qualify_id_pass_geometry(target: &GameTarget, submit_fn: SubmitFn) -> Result<(), String> {
    let mut table = ProducerIdTable::new();
    table
        .reserve_producer("shipping", 1, 16)
        .map_err(|e| format!("{e:?}"))?;
    let owner_far = Owner::Instance {
        scope: (1, 0),
        key: b"far".as_slice().into(),
    };
    let owner_near = Owner::Instance {
        scope: (1, 0),
        key: b"near".as_slice().into(),
    };
    let owner_cutout = Owner::Instance {
        scope: (1, 0),
        key: b"cutout".as_slice().into(),
    };
    let id_far = table
        .register("shipping", owner_far, true)
        .map_err(|e| format!("{e:?}"))?;
    let id_near = table
        .register("shipping", owner_near, true)
        .map_err(|e| format!("{e:?}"))?;
    let id_cutout = table
        .register("shipping", owner_cutout, true)
        .map_err(|e| format!("{e:?}"))?;

    let quad = |x0: f32, y0: f32, x1: f32, y1: f32, z: f32| -> (Vec<IdVertex>, Vec<u32>) {
        (
            vec![
                IdVertex {
                    position: [x0, y0, z],
                    uv: [0.0, 1.0],
                },
                IdVertex {
                    position: [x1, y0, z],
                    uv: [1.0, 1.0],
                },
                IdVertex {
                    position: [x1, y1, z],
                    uv: [1.0, 0.0],
                },
                IdVertex {
                    position: [x0, y1, z],
                    uv: [0.0, 0.0],
                },
            ],
            vec![0, 1, 2, 0, 2, 3],
        )
    };
    let (v_far, i_far) = quad(-0.75, -0.75, 0.75, 0.75, 0.25);
    let (v_near, i_near) = quad(-0.25, -0.25, 0.5, 0.5, 0.75);
    let (v_cut, i_cut) = quad(-0.75, 0.25, -0.25, 0.75, 0.85);
    // 2x2 alpha mask: left column opaque, right column discarded.
    let mask = IdAlphaMask {
        width: 2,
        height: 2,
        alpha: vec![255, 0, 255, 0],
        cutoff: 128,
    };
    let scene = IdScene {
        width: 32,
        height: 32,
        items: vec![
            IdDrawItem {
                id: id_far,
                mvp: IDENTITY_MVP,
                vertices: v_far,
                indices: i_far,
                alpha_mask: None,
            },
            IdDrawItem {
                id: id_near,
                mvp: IDENTITY_MVP,
                vertices: v_near,
                indices: i_near,
                alpha_mask: None,
            },
            IdDrawItem {
                id: id_cutout,
                mvp: IDENTITY_MVP,
                vertices: v_cut,
                indices: i_cut,
                alpha_mask: Some(mask),
            },
        ],
    };
    let cpu_buf = rasterize_geometry_id(&scene).map_err(|e| format!("{e:?}"))?;
    let text_frame = build_geometry_id_frame(&scene, 1, 1, 1).map_err(|e| format!("{e:?}"))?;
    let sel = geometry_id_selection();
    let decl = RenderShaderDecl {
        name: sel.name.clone(),
        words: sel.words.clone(),
        wgsl: ID_GEOMETRY_WGSL.into(),
        layouts: geometry_id_vertex_layouts(),
    };
    let captured = capture_render_decls("id-pass-geometry", &[decl])?;
    #[cfg(target_os = "macos")]
    let target_kind = TargetKind::MetalMacOs;
    #[cfg(target_os = "linux")]
    let target_kind = TargetKind::Vulkan;
    let baked = bake_captured("id-pass-geometry", &captured, target_kind, target)?;
    let (keys, manifest) = ShaderKeys::decode(&baked.bundle)?;
    let shader_key = keys
        .0
        .get(&sel)
        .ok_or_else(|| "baked id-pass bundle missing geometry_id_selection key".to_string())?
        .key;
    let keyed_frame = build_geometry_id_frame_with_shader(&scene, 1, 1, 1, Some(shader_key))
        .map_err(|e| format!("{e:?}"))?;

    let mut reference = pollster::block_on(WgpuDevice::new(Capabilities::default()))?;
    let mut native = open_native_with_caps(manifest, Capabilities::BASE_INSTANCE)?;

    let ref_px = submit_fn(&mut reference, &text_frame, 1)?.pop().unwrap();
    let nat_px = submit_fn(&mut *native, &keyed_frame, 1)?.pop().unwrap();
    let report = compare_pictures("id-pass-geometry", ParityClass::ByteExact, &ref_px, &nat_px)?;

    // Verify GPU pixels match CPU geometry rasterizer at interior sample centers and visibility.
    let gpu_buf = IdBuffer::from_rgba8(32, 32, nat_px).map_err(|e| format!("{e:?}"))?;
    for (x, y, expected_id) in [
        (2, 2, None),
        (16, 16, Some(id_near)),
        (6, 20, Some(id_far)),
        (5, 6, Some(id_cutout)),
        (10, 6, Some(id_far)),
    ] {
        let gpu_hit = gpu_buf
            .pick(x, y, &table)
            .map_err(|e| format!("{e:?}"))?
            .map(|h| h.id);
        let cpu_hit = cpu_buf
            .pick(x, y, &table)
            .map_err(|e| format!("{e:?}"))?
            .map(|h| h.id);
        if gpu_hit != expected_id || cpu_hit != expected_id {
            return Err(format!(
                "id-pass-geometry pick({x},{y}): expected={expected_id:?} gpu={gpu_hit:?} cpu={cpu_hit:?}"
            ));
        }
    }
    let vis_far = audit_geometry_visibility(
        &scene,
        &gpu_buf,
        &table,
        OwnerRef::Instance {
            scope: (1, 0),
            key: b"far",
        },
    )
    .map_err(|e| format!("{e:?}"))?;
    let vis_near = audit_geometry_visibility(
        &scene,
        &gpu_buf,
        &table,
        OwnerRef::Instance {
            scope: (1, 0),
            key: b"near",
        },
    )
    .map_err(|e| format!("{e:?}"))?;
    match vis_far {
        ExactVisibility::Visible {
            visible_pixels,
            total_pixels,
            ..
        } if visible_pixels > 0 && visible_pixels < total_pixels => {}
        other => {
            return Err(format!(
                "expected partially occluded far quad, got {other:?}"
            ));
        }
    }
    match vis_near {
        ExactVisibility::Visible {
            visible_pixels,
            total_pixels,
            ..
        } if visible_pixels > 0 && visible_pixels == total_pixels => {}
        other => return Err(format!("expected fully visible near quad, got {other:?}")),
    }
    let _ = encode_id(id_near).map_err(|e| format!("{e:?}"))?;
    println!(
        "id-pass-geometry [ByteExact]: {} pixels, max_delta={}, vis_far={:?}, vis_near={:?}",
        report.pixels, report.max_channel_delta, vis_far, vis_near
    );
    Ok(())
}

const SAMPLE_QUAD_WGSL: &str = r#"
struct Params {
    rot: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var src_samp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 3.0, -1.0),
        vec2<f32>(-1.0,  3.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(pos[idx], 0.0, 1.0);
    out.uv = vec2<f32>((pos[idx].x + 1.0) * 0.5, (1.0 - pos[idx].y) * 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var uv = in.uv;
    if (params.rot == 1u) {
        uv = vec2<f32>(in.uv.y, 1.0 - in.uv.x);
    } else if (params.rot == 2u) {
        uv = vec2<f32>(1.0 - in.uv.x, 1.0 - in.uv.y);
    } else if (params.rot == 3u) {
        uv = vec2<f32>(1.0 - in.uv.y, in.uv.x);
    }
    return textureSample(src_tex, src_samp, uv);
}
"#;

#[allow(clippy::too_many_arguments)]
fn build_sample_quad_frame(
    src_format: Format,
    src_width: u32,
    src_height: u32,
    src_bytes: &[u8],
    src_bytes_per_row: u32,
    dst_width: u32,
    dst_height: u32,
    rot_code: u32,
    shader_caps: Capabilities,
    base_handle: u32,
) -> Frame {
    let mut commands = Vec::new();
    let mut bytes = Vec::new();
    let h = |off: u32| base_handle + off;
    let src_tex = Handle::<Texture>::new(h(0), 1);
    let src_view = Handle::new(h(1), 1);
    let dst_tex = Handle::<Texture>::new(h(2), 1);
    let dst_view = Handle::new(h(3), 1);
    let sampler = Handle::new(h(4), 1);
    let ubo = Handle::<Buffer>::new(h(5), 1);
    let shader = Handle::new(h(6), 1);
    let bgl = Handle::new(h(7), 1);
    let pl = Handle::new(h(8), 1);
    let pipe = Handle::new(h(9), 1);
    let bg = Handle::new(h(10), 1);

    commands.push(Command::CreateTexture(
        src_tex,
        TextureDesc {
            size: Size {
                width: src_width,
                height: src_height,
            },
            format: src_format,
            usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    let src_range = push_bytes(&mut bytes, src_bytes);
    commands.push(Command::WriteTexture(
        src_tex,
        Rect {
            x: 0,
            y: 0,
            width: src_width,
            height: src_height,
        },
        src_range,
        src_bytes_per_row,
        0,
    ));
    commands.push(Command::CreateTextureView(src_view, src_tex));
    commands.push(Command::CreateTexture(
        dst_tex,
        TextureDesc {
            size: Size {
                width: dst_width,
                height: dst_height,
            },
            format: Format::Rgba8Unorm,
            usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    commands.push(Command::CreateTextureView(dst_view, dst_tex));
    commands.push(Command::CreateSampler(
        sampler,
        SamplerDesc {
            address: AddressMode::ClampToEdge,
            mag: Filter::Nearest,
            min: Filter::Nearest,
            mipmap: Filter::Nearest,
            compare: None,
        },
    ));
    commands.push(Command::CreateBuffer(
        ubo,
        BufferDesc {
            size: 16,
            usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
        },
    ));
    let mut ubo_bytes = [0u8; 16];
    ubo_bytes[0..4].copy_from_slice(&rot_code.to_le_bytes());
    let ubo_range = push_bytes(&mut bytes, &ubo_bytes);
    commands.push(Command::WriteBuffer {
        buffer: ubo,
        offset: 0,
        bytes: ubo_range,
    });

    let wgsl = push_bytes(&mut bytes, SAMPLE_QUAD_WGSL.as_bytes());
    let vs = push_bytes(&mut bytes, b"vs_main");
    let fs = push_bytes(&mut bytes, b"fs_main");
    commands.push(Command::CreateShaderModule(shader, wgsl, shader_caps));
    commands.push(Command::CreateBindGroupLayout(
        bgl,
        vec![
            BindingLayout {
                binding: 0,
                visibility: Stages::Fragment,
                kind: BindingKind::Uniform,
            },
            BindingLayout {
                binding: 1,
                visibility: Stages::Fragment,
                kind: BindingKind::Texture,
            },
            BindingLayout {
                binding: 2,
                visibility: Stages::Fragment,
                kind: BindingKind::Sampler,
            },
        ],
    ));
    commands.push(Command::CreatePipelineLayout(pl, vec![bgl]));
    commands.push(Command::CreateRenderPipeline(
        pipe,
        PipelineDesc {
            layout: pl,
            shader,
            vertex_entry: vs,
            fragment_entry: Some(fs),
            vertices: Vec::new(),
            targets: vec![ColorTarget {
                format: Format::Rgba8Unorm,
                blend: None,
                write_mask: 0xF,
            }],
            depth: None,
            topology: Topology::TriangleList,
            strip_index: None,
            samples: SampleCount::One,
            cull: Cull::None,
            front: FrontFace::Ccw,
        },
    ));
    commands.push(Command::CreateBindGroup(
        bg,
        bgl,
        vec![
            Binding {
                binding: 0,
                resource: BindingResource::Buffer(ubo, 0, 16),
            },
            Binding {
                binding: 1,
                resource: BindingResource::Texture(src_view),
            },
            Binding {
                binding: 2,
                resource: BindingResource::Sampler(sampler),
            },
        ],
    ));
    commands.push(Command::BeginRenderPass(PassDesc {
        pass: 0,
        colors: vec![ColorAttachment {
            view: dst_view,
            resolve: None,
            load: ColorLoad::Clear([Scalar::new(0.0); 4]),
            store: Store::Store,
        }],
        depth: None,
        reads: vec![src_tex],
    }));
    commands.push(Command::SetPipeline(pipe));
    commands.push(Command::SetBindGroup(0, bg));
    commands.push(Command::Draw(
        Span { start: 0, end: 3 },
        Span { start: 0, end: 1 },
    ));
    commands.push(Command::EndRenderPass);
    commands.push(Command::ReadTexture {
        texture: dst_tex,
        into: 1,
    });
    Frame { commands, bytes }
}

fn asymmetric_quadrant_rgba(side: u32) -> Vec<u8> {
    let half = side / 2;
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let px: [u8; 4] = match (x < half, y < half) {
                (true, true) => [255, 0, 0, 255],
                (false, true) => [0, 255, 0, 255],
                (true, false) => [0, 0, 255, 255],
                (false, false) => [255, 255, 0, 255],
            };
            out.extend_from_slice(&px);
        }
    }
    out
}

fn expected_rotated_quadrants(side: u32, rot_code: u32) -> Vec<u8> {
    let src = asymmetric_quadrant_rgba(side);
    let mut out = vec![0u8; (side * side * 4) as usize];
    for y in 0..side {
        for x in 0..side {
            let (sx, sy) = match rot_code {
                0 => (x, y),
                1 => (y, side - 1 - x),
                2 => (side - 1 - x, side - 1 - y),
                3 => (side - 1 - y, x),
                _ => unreachable!(),
            };
            let si = ((sy * side + sx) * 4) as usize;
            let di = ((y * side + x) * 4) as usize;
            out[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    out
}

/// 2. Byte-exact `LLP 1187.001 V5` asymmetric four-quadrant rotation check (`0°/90°/180°/270°`).
pub fn qualify_v5_rotation_pixels(target: &GameTarget, submit_fn: SubmitFn) -> Result<(), String> {
    let side = 16u32;
    let src = asymmetric_quadrant_rgba(side);
    let sample_frame = build_sample_quad_frame(
        Format::Rgba8Unorm,
        side,
        side,
        &src,
        side * 4,
        side,
        side,
        0,
        Capabilities::default(),
        1,
    );
    let (_, manifest) = bake_frame_shaders(&sample_frame, target)?;
    let mut reference = pollster::block_on(WgpuDevice::new(Capabilities::default()))?;
    let mut native = open_native_with_caps(&manifest, Capabilities::BASE_INSTANCE)?;

    for (rot_code, label) in [(0u32, "0deg"), (1, "90deg"), (2, "180deg"), (3, "270deg")] {
        let base_handle = 1 + rot_code * 16;
        let text_frame = build_sample_quad_frame(
            Format::Rgba8Unorm,
            side,
            side,
            &src,
            side * 4,
            side,
            side,
            rot_code,
            Capabilities::default(),
            base_handle,
        );
        let (keyed_frame, _) = bake_frame_shaders(&text_frame, target)?;
        let ref_px = submit_fn(&mut reference, &text_frame, u64::from(rot_code) + 1)?
            .pop()
            .unwrap();
        let nat_px = submit_fn(&mut *native, &keyed_frame, u64::from(rot_code) + 1)?
            .pop()
            .unwrap();
        let expected = expected_rotated_quadrants(side, rot_code);
        compare_pictures(
            &format!("v5-rotation-{label}-ref-vs-native"),
            ParityClass::ByteExact,
            &ref_px,
            &nat_px,
        )?;
        compare_pictures(
            &format!("v5-rotation-{label}-vs-analytic"),
            ParityClass::ByteExact,
            &expected,
            &nat_px,
        )?;
    }
    println!("v5-rotation-pixels [ByteExact]: 0deg/90deg/180deg/270deg verified byte-exact");
    Ok(())
}

/// 3. Byte-exact solid-block `ASTC 4x4` GPU decode (`NOT RUN` cleanly when ASTC is ungranted).
pub fn qualify_astc_solid_decode(target: &GameTarget, submit_fn: SubmitFn) -> Result<(), String> {
    let side = 16u32;
    let src_rgba = asymmetric_quadrant_rgba(side);
    let astc_bytes = encode_image_4x4(&src_rgba, side, side);
    let caps = Capabilities::BASE_INSTANCE | Capabilities::TEXTURE_COMPRESSION_ASTC;
    let text_frame = build_sample_quad_frame(
        Format::Astc4x4Unorm,
        side,
        side,
        &astc_bytes,
        (side / 4) * 16,
        side,
        side,
        0,
        Capabilities::default(),
        1,
    );
    let (keyed_frame, manifest) = bake_frame_shaders(&text_frame, target)?;
    let mut native = match open_native_with_caps(&manifest, caps) {
        Ok(dev) => dev,
        Err(why) => {
            println!(
                "astc-solid-decode: NOT RUN (native adapter lacks TEXTURE_COMPRESSION_ASTC: {why})"
            );
            return Ok(());
        }
    };
    let mut reference = match pollster::block_on(WgpuDevice::new(Capabilities(
        caps.0 & !Capabilities::BASE_INSTANCE.0,
    ))) {
        Ok(dev) => dev,
        Err(why) => {
            println!(
                "astc-solid-decode: NOT RUN (wgpu adapter lacks TEXTURE_COMPRESSION_ASTC: {why})"
            );
            return Ok(());
        }
    };
    let ref_px = submit_fn(&mut reference, &text_frame, 1)?.pop().unwrap();
    let nat_px = submit_fn(&mut *native, &keyed_frame, 1)?.pop().unwrap();
    let report = compare_pictures(
        "astc-solid-decode",
        ParityClass::ByteExact,
        &ref_px,
        &nat_px,
    )?;
    compare_pictures(
        "astc-solid-decode-vs-rgba",
        ParityClass::ByteExact,
        &src_rgba,
        &nat_px,
    )?;
    println!(
        "astc-solid-decode [ByteExact]: {} pixels decoded byte-exact from ASTC 4x4 ({} compressed bytes)",
        report.pixels,
        astc_bytes.len()
    );
    Ok(())
}

/// 4. Internal `RenderScale::Medium` (`0.75x`) qualification on both executors (`LLP 1187 D6`).
pub fn qualify_scaled_render_view(submit_fn: SubmitFn) -> Result<(), String> {
    let surface = ViewFacts {
        points: [64.0, 64.0],
        scale: 1.0,
        safe: [0.0; 4],
    };
    let (_, internal_px) = RenderScale::Medium
        .scale_view_facts(surface)
        .map_err(|r| r.0)?;
    if internal_px != [48, 48] {
        return Err(format!(
            "expected Medium scale [48, 48], got {internal_px:?}"
        ));
    }
    let build_scaled = || -> (Sim, View, exact_game_render_core::Renderer) {
        let (sim, _, renderer) = (super::scenes::spatial().make)();
        let view = View::new(
            ViewId(0),
            exact_game_core::Size {
                width: internal_px[0] as f32,
                height: internal_px[1] as f32,
            },
            1.0,
        )
        .lit();
        (sim, view, renderer)
    };
    let run_one = |device: &mut dyn Device,
                   keys: Option<&exact_game_render_core::ShaderKeys>|
     -> Result<(Vec<u8>, Frame), String> {
        let (mut sim, mut view, mut renderer) = build_scaled();
        if let Some(keys) = keys {
            renderer.install_shader_keys(keys.clone())?;
        }
        for _ in 0..10 {
            super::scenes::advance(&mut sim, &mut view, &mut renderer);
        }
        let target_h = Handle::new(0, 1);
        let mut frame = renderer.frame(&sim, &view, 1.0, PresentTarget::SharedTexture(target_h));
        frame.commands.insert(
            0,
            Command::CreateTexture(
                target_h,
                TextureDesc {
                    size: Size {
                        width: internal_px[0],
                        height: internal_px[1],
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT
                        | TextureUsage::COPY_SRC
                        | TextureUsage::TEXTURE_BINDING,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
        );
        frame.commands.push(Command::ReadTexture {
            texture: target_h,
            into: 1,
        });
        let px = submit_fn(device, &frame, 1)?.pop().unwrap();
        Ok((px, frame))
    };

    let mut reference = pollster::block_on(WgpuDevice::new(Capabilities::default()))?;
    let (ref_px, text_frame) = run_one(&mut reference, None)?;
    let (_, _, renderer) = build_scaled();
    let reqs = super::requests(&renderer, &text_frame);
    let (keys, manifest) = super::bundle(&renderer, &reqs)?;
    let mut native = open_native_with_caps(&manifest, Capabilities::BASE_INSTANCE)?;
    let (nat_px, _) = run_one(&mut *native, Some(&keys))?;
    let report = compare_pictures(
        "scaled-render-view-0.75x",
        ParityClass::NumericBound {
            max_channel_delta: 2,
        },
        &ref_px,
        &nat_px,
    )?;
    println!(
        "scaled-render-view [NumericBound<=2]: internal={internal_px:?}, pixels={}, differing={}, max_delta={}",
        report.pixels, report.differing_pixels, report.max_channel_delta
    );
    Ok(())
}

/// 5. Packaged shipping `Plant Life` textured, `RenderScale::Medium`, and `ASTC 4x4` frames
///    using the actual release-baked `AssetBakeSpec` shader bundle (`LLP 1226.001 D3`, `1226.004 D1`).
#[cfg(target_os = "macos")]
pub fn qualify_plant_life_packaged_shipping(submit_fn: SubmitFn) -> Result<(), String> {
    use exact_game_asset::AssetBundle;
    use exact_game_asset_bake::model_picture::build_dual_family_bundle;
    use exact_game_bake::{
        AssetBakeSpec, ComputeShaderDecl, ProbeStep, RenderShaderDecl, RendererKind, TargetKind,
        bake_asset_spec, verify_asset_bundle,
    };
    use exact_game_host::{FrameClock, HostTime, World};
    use exact_game_plant_life::Args;
    use exact_game_plant_life::contract_hud::{
        contract_producers_with_assets, hosted_with_assets_for,
    };
    use exact_game_plant_life::indirect_ambient::{
        AMBIENT_MOTE_WGSL, CULL_AMBIENT_WGSL, ambient_cull_selection, ambient_mote_selection,
        ambient_mote_vertex_layout,
    };

    let described = exact_game_core::authoring::describe::<
        exact_game_plant_life::Drawn,
        exact_game_plant_life::tuning::Tuning,
    >()
    .map_err(|e| format!("plant-life describe failed: {e}"))?;
    let assets_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/plant-life/assets");
    let no_memo = assets_dir.join(".no-memo");
    let prepared = exact_game_asset_bake::prepare_dir(
        &assets_dir,
        &no_memo,
        described.assets.clone(),
        Vec::new(),
        described.hz,
        exact_game_asset_bake::Seeds::default(),
    )
    .map_err(|e| format!("plant-life asset bake failed: {e:?}"))?;
    let dual = build_dual_family_bundle(&prepared.baked).map_err(|e| format!("{e:?}"))?;
    let asset_wire = dual.encode().map_err(|e| format!("{e:?}"))?;
    let decoded = AssetBundle::decode(&asset_wire).map_err(|e| format!("{e:?}"))?;
    if decoded.families.len() < 2 {
        return Err("expected dual-family EXASBND1 asset bundle (Rgba8 + Astc4x4)".into());
    }

    const PROBES: &[ProbeStep] = &[
        ProbeStep {
            frame: 1,
            post: "act",
        },
        ProbeStep {
            frame: 2,
            post: "water",
        },
    ];
    let producers = |r: &mut exact_game_render_core::Renderer, caps: Capabilities| {
        contract_producers_with_assets(Some(&asset_wire), caps, r)
    };
    let make_world = |caps: Capabilities, eager: bool| {
        hosted_with_assets_for(Args::default(), None, Some(&asset_wire), caps, eager)
    };
    let bake_spec = AssetBakeSpec {
        name: "plant-life",
        renderer: RendererKind::ForPost,
        producers: &producers,
        make_world: &make_world,
        view: ViewFacts {
            points: [160.0, 160.0],
            scale: 1.0,
            safe: [0.0; 4],
        },
        frames: 4,
        period_ns: 33_333_334,
        probes: PROBES,
        compute_shaders: Some(|_| {
            let sel = ambient_cull_selection();
            vec![ComputeShaderDecl {
                name: sel.name,
                words: sel.words,
                wgsl: CULL_AMBIENT_WGSL.into(),
            }]
        }),
        render_shaders: Some(|_| {
            let sel = ambient_mote_selection();
            vec![RenderShaderDecl {
                name: sel.name,
                words: sel.words,
                wgsl: AMBIENT_MOTE_WGSL.into(),
                layouts: vec![vec![ambient_mote_vertex_layout()]],
            }]
        }),
    };
    let baked = bake_asset_spec(&bake_spec, TargetKind::MetalMacOs)?;
    verify_asset_bundle(&bake_spec, &baked.bundle, TargetKind::MetalMacOs)?;

    let render_variant = |label: &str,
                          scale: RenderScale,
                          caps: Capabilities|
     -> Result<(), String> {
        let view = ViewFacts {
            points: [160.0, 160.0],
            scale: 1.0,
            safe: [0.0; 4],
        };
        let (_, expected_internal) = scale.scale_view_facts(view).map_err(|r| r.0)?;
        let run_world = |device: &mut dyn Device,
                         bundle: Option<&[u8]>|
         -> Result<(Vec<u8>, usize, usize), String> {
            let mut world =
                hosted_with_assets_for(Args::default(), bundle, Some(&asset_wire), caps, false)
                    .map_err(|r| r.0)?;
            world.set_render_scale(scale);
            world
                .shaders(Format::Bgra8Unorm, 1, &mut |_| Ok(()))
                .map_err(|r| r.0)?;
            let surface_px = world.view(view).map_err(|r| r.0)?;
            if surface_px != [160, 160] {
                return Err(format!("{label}: host view changed to {surface_px:?}"));
            }
            if world.internal_pixels() != Some(expected_internal) {
                return Err(format!(
                    "{label}: expected internal pixels {expected_internal:?}, got {:?}",
                    world.internal_pixels()
                ));
            }
            let period = 33_333_334u64;
            let mut last_readback = None;
            let mut text_modules = 0usize;
            let mut baked_modules = 0usize;
            for step in 0..4u64 {
                let mut frame = Frame {
                    commands: Vec::new(),
                    bytes: Vec::new(),
                };
                let t = step * period;
                let answer = world
                    .frame(
                        FrameClock {
                            began: HostTime(t),
                            target: HostTime(t),
                            period,
                        },
                        &mut frame,
                    )
                    .map_err(|f| f.why.0)?;
                if frame.commands.is_empty() {
                    continue;
                }
                for cmd in &mut frame.commands {
                    match cmd {
                        Command::CreateShaderModule(..) => text_modules += 1,
                        Command::CreateBakedShaderModule(..) => baked_modules += 1,
                        Command::CreateTexture(h, desc) if answer.picture == Some(*h) => {
                            desc.usage = desc.usage | TextureUsage::COPY_SRC;
                        }
                        _ => {}
                    }
                }
                if step == 3 {
                    if let Some(tex) = answer.picture {
                        frame.commands.push(Command::ReadTexture {
                            texture: tex,
                            into: 1,
                        });
                        let mut reads = submit_fn(device, &frame, step + 1)?;
                        last_readback = reads.pop();
                    }
                } else {
                    let _ = submit_fn(device, &frame, step + 1)?;
                }
            }
            let px = last_readback.ok_or_else(|| format!("{label}: missing final readback"))?;
            Ok((px, text_modules, baked_modules))
        };

        let (_, manifest) = exact_game_render_core::ShaderKeys::decode(&baked.bundle)?;
        let mut native = match open_native_with_caps(manifest, caps) {
            Ok(dev) => dev,
            Err(why) if caps.contains(Capabilities::TEXTURE_COMPRESSION_ASTC) => {
                println!("{label}: NOT RUN (Metal adapter lacks TEXTURE_COMPRESSION_ASTC: {why})");
                return Ok(());
            }
            Err(why) => return Err(why),
        };
        let mut reference = match pollster::block_on(WgpuDevice::new(Capabilities(
            caps.0 & !Capabilities::BASE_INSTANCE.0,
        ))) {
            Ok(dev) => dev,
            Err(why) if caps.contains(Capabilities::TEXTURE_COMPRESSION_ASTC) => {
                println!("{label}: NOT RUN (wgpu adapter lacks TEXTURE_COMPRESSION_ASTC: {why})");
                return Ok(());
            }
            Err(why) => return Err(why),
        };
        let (ref_px, ref_text, _) = run_world(&mut reference, None)?;
        let (nat_px, nat_text, nat_baked) = run_world(&mut *native, Some(&baked.bundle))?;
        if nat_text != 0 || nat_baked == 0 {
            return Err(format!(
                "{label}: native shipping frame must use 0 text shaders and >0 baked keys (got text={nat_text}, baked={nat_baked})"
            ));
        }
        let report = compare_pictures(
            label,
            ParityClass::NumericBound {
                max_channel_delta: 2,
            },
            &ref_px,
            &nat_px,
        )?;
        println!(
            "{label} [NumericBound<=2]: internal={expected_internal:?}, ref_text={ref_text}, native_baked={nat_baked}, pixels={}, differing={}, max_delta={}",
            report.pixels, report.differing_pixels, report.max_channel_delta
        );
        Ok(())
    };

    render_variant(
        "plant-life-textured",
        RenderScale::Full,
        Capabilities::BASE_INSTANCE,
    )?;
    render_variant(
        "plant-life-scaled",
        RenderScale::Medium,
        Capabilities::BASE_INSTANCE,
    )?;
    render_variant(
        "plant-life-astc",
        RenderScale::Full,
        Capabilities::BASE_INSTANCE | Capabilities::TEXTURE_COMPRESSION_ASTC,
    )?;

    // W1 seeded check: stale/truncated release shader bundle is refused by verify_asset_bundle.
    let (mut bad_keys, manifest) = exact_game_render_core::ShaderKeys::decode(&baked.bundle)?;
    if let Some(first_key) = bad_keys.0.keys().next().cloned() {
        bad_keys.0.remove(&first_key);
    }
    let mut stale = bad_keys.encode();
    stale.extend_from_slice(manifest);
    if verify_asset_bundle(&bake_spec, &stale, TargetKind::MetalMacOs).is_ok() {
        return Err("seeded stale Plant Life release shader bundle was not refused".into());
    }
    Ok(())
}

/// W1 seeded refusals for `LLP 1226.004 D1`: swapped quadrant orientation, wrong channel order,
/// and corrupted scale mismatch are all refused loudly.
pub fn seeded_d6_qualification_refusals() -> Result<(), String> {
    let side = 16u32;
    let rot90 = expected_rotated_quadrants(side, 1);
    let rot270 = expected_rotated_quadrants(side, 3);
    let err_rot = compare_pictures(
        "seed-swapped-quadrant",
        ParityClass::ByteExact,
        &rot90,
        &rot270,
    )
    .expect_err("swapped quadrant orientation must be refused");
    if !err_rot.contains("exceeds ByteExact") {
        return Err(format!("unexpected quadrant refusal: {err_rot}"));
    }

    let mut swapped_rb = rot90.clone();
    for px in swapped_rb.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let err_ch = compare_pictures(
        "seed-swapped-rb",
        ParityClass::ByteExact,
        &rot90,
        &swapped_rb,
    )
    .expect_err("wrong channel order must be refused");
    if !err_ch.contains("exceeds ByteExact") {
        return Err(format!("unexpected channel refusal: {err_ch}"));
    }

    let small = vec![128u8; 48 * 48 * 4];
    let full = vec![128u8; 64 * 64 * 4];
    let err_scale = compare_pictures(
        "seed-corrupted-scale",
        ParityClass::NumericBound {
            max_channel_delta: 2,
        },
        &full,
        &small,
    )
    .expect_err("corrupted scale dimensions must be refused");
    if !err_scale.contains("byte-length mismatch") {
        return Err(format!("unexpected scale refusal: {err_scale}"));
    }
    Ok(())
}
