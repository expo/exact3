//! Geometry-backed `Rgba8Unorm` + `Depth32Float` + `ReadTexture` GPU ID-buffer
//! picking and exact rasterized-coverage occlusion (LLP 1226.000 D2).
//!
//! Operates strictly on real indexed triangle geometry, transforms, reversed-Z
//! depth testing, and optional alpha-cutout masks (never `LookReport` bounding
//! rectangles). Emits portable `exact-gpu-device` commands executable on Metal,
//! Vulkan, and `wgpu` without compute or storage textures.

use crate::buffer::{ExactVisibility, IdBuffer, OwnerRef};
use crate::encoding::{decode_id, encode_id, IdError};
use crate::table::ProducerIdTable;
use exact_game_core::Owner;
use exact_game_data::{shared_sort_by, OrderedMap};
use exact_game_render_core::Selection;
use exact_gpu_device::{
    AddressMode, BindGroup, BindGroupLayout, Binding, BindingKind, BindingLayout, BindingResource,
    Buffer, BufferDesc, BufferUsage, ByteRange, Capabilities, ColorAttachment, ColorLoad,
    ColorTarget, Command, Compare, Cull, DepthAttachment, DepthLoad, DepthState, Filter, Format,
    Frame, FrontFace, Handle, IndexFormat, PassDesc, PipelineDesc, PipelineLayout, ReadbackId,
    Rect, RenderPipeline, SampleCount, Sampler, SamplerDesc, Scalar, ShaderKey, ShaderModule, Size,
    Span, Stages, StencilState, Store, Texture, TextureDesc, TextureUsage, TextureView, Topology,
    VertexAttribute, VertexFormat, VertexLayout, VertexStep, Viewport,
};

/// One vertex of a geometry-backed ID draw item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
}

/// Optional per-texel alpha coverage mask (`0..=255`) for alpha-cutout geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdAlphaMask {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
    /// Fragments with `alpha < cutoff` are discarded (`0` discards nothing).
    pub cutoff: u8,
}

impl IdAlphaMask {
    fn validate(&self) -> Result<(), IdError> {
        if self.width == 0 || self.height == 0 {
            return Err(IdError::InvalidGeometry(
                "alpha mask dimensions must be positive",
            ));
        }
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)
            .ok_or(IdError::InvalidGeometry("alpha mask dimensions overflow"))?;
        if self.alpha.len() != expected {
            return Err(IdError::InvalidGeometry("alpha mask byte length mismatch"));
        }
        Ok(())
    }

    fn passes(&self, u: f32, v: f32) -> bool {
        if self.cutoff == 0 {
            return true;
        }
        let u = u.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        let tx = ((u * self.width as f32).floor() as i64).clamp(0, self.width as i64 - 1) as usize;
        let ty =
            ((v * self.height as f32).floor() as i64).clamp(0, self.height as i64 - 1) as usize;
        self.alpha[ty * self.width as usize + tx] >= self.cutoff
    }
}

/// One indexed mesh item drawn into a geometry-backed ID pass.
#[derive(Clone, Debug, PartialEq)]
pub struct IdDrawItem {
    pub id: u32,
    /// Column-major 4x4 clip transform (`mvp * vec4(pos, 1.0)`), reversed-Z depth `[0, 1]`.
    pub mvp: [[f32; 4]; 4],
    pub vertices: Vec<IdVertex>,
    pub indices: Vec<u32>,
    pub alpha_mask: Option<IdAlphaMask>,
}

/// Complete geometry scene for an offscreen `Rgba8Unorm` + `Depth32Float` ID pass.
#[derive(Clone, Debug, PartialEq)]
pub struct IdScene {
    pub width: u32,
    pub height: u32,
    pub items: Vec<IdDrawItem>,
}

impl IdScene {
    /// Validates viewport dimensions, IDs, index bounds, and alpha masks before any GPU/CPU work.
    pub fn validate(&self) -> Result<(), IdError> {
        if self.width == 0 || self.height == 0 {
            return Err(IdError::InvalidDimensions {
                width: self.width,
                height: self.height,
            });
        }
        for item in &self.items {
            encode_id(item.id)?;
            if !item.indices.len().is_multiple_of(3) {
                return Err(IdError::InvalidGeometry(
                    "triangle index count must be a multiple of 3",
                ));
            }
            let vlen = item.vertices.len();
            if item.indices.iter().any(|&i| (i as usize) >= vlen) {
                return Err(IdError::InvalidGeometry(
                    "triangle index out of vertex bounds",
                ));
            }
            for v in &item.vertices {
                if !v.position.iter().all(|c| c.is_finite()) || !v.uv.iter().all(|c| c.is_finite())
                {
                    return Err(IdError::InvalidGeometry(
                        "vertex coordinates must be finite",
                    ));
                }
            }
            if !item.mvp.iter().flatten().all(|c| c.is_finite()) {
                return Err(IdError::InvalidGeometry(
                    "MVP matrix entries must be finite",
                ));
            }
            if let Some(mask) = &item.alpha_mask {
                mask.validate()?;
            }
        }
        Ok(())
    }
}

/// Portable WGSL shader for geometry-backed `Rgba8Unorm` + reversed-Z `Depth32Float` ID passes.
/// Empty under `--cfg exact_baked_shaders` (`LLP 1233.000` D1.5).
#[cfg(exact_baked_shaders)]
pub const ID_GEOMETRY_WGSL: &str = "";

/// Portable WGSL shader for geometry-backed `Rgba8Unorm` + reversed-Z `Depth32Float` ID passes.
#[cfg(not(exact_baked_shaders))]
pub const ID_GEOMETRY_WGSL: &str = r#"
struct Uniforms {
    mvp: mat4x4<f32>,
    id_color: vec4<f32>,
    alpha_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var mask_tex: texture_2d<f32>;
@group(0) @binding(2) var mask_samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(v: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = u.mvp * vec4<f32>(v.pos, 1.0);
    out.uv = v.uv;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let a = textureSample(mask_tex, mask_samp, in.uv).r;
    if (u.alpha_params.x > 0.5 && a < u.alpha_params.y) {
        discard;
    }
    return u.id_color;
}
"#;

fn push_bytes(arena: &mut Vec<u8>, data: &[u8]) -> ByteRange {
    let offset = arena.len() as u32;
    arena.extend_from_slice(data);
    ByteRange {
        offset,
        length: data.len() as u32,
    }
}

/// Deterministic `EXGSKEY1` selection identifying the geometry ID shader (`LLP 1233.000` D1.5).
pub fn geometry_id_selection() -> Selection {
    Selection {
        name: "id-pass-geometry".into(),
        words: vec![1, 1, 1],
    }
}

/// Vertex layout closure used by the geometry ID render pipeline (`LLP 1233.000` D1.5).
pub fn geometry_id_vertex_layouts() -> Vec<Vec<VertexLayout>> {
    vec![vec![VertexLayout {
        stride: 20,
        step: VertexStep::Vertex,
        attributes: vec![
            VertexAttribute {
                format: VertexFormat::Float32x3,
                offset: 0,
                location: 0,
            },
            VertexAttribute {
                format: VertexFormat::Float32x2,
                offset: 12,
                location: 1,
            },
        ],
    }]]
}

/// Builds a complete, portable `exact-gpu-device::Frame` that renders every
/// indexed triangle item in `scene` with reversed-Z `Depth32Float` testing and
/// optional `R8Unorm` alpha-cutout masks into `Rgba8Unorm`, then reads it back
/// via `Command::ReadTexture`.
pub fn build_geometry_id_frame(
    scene: &IdScene,
    base_handle: u32,
    generation: u32,
    readback_id: ReadbackId,
) -> Result<Frame, IdError> {
    build_geometry_id_frame_with_shader(scene, base_handle, generation, readback_id, None)
}

/// Like [`build_geometry_id_frame`], emitting `Command::CreateBakedShaderModule`
/// when `baked_shader` is `Some(key)`. Under `--cfg exact_baked_shaders`, `None`
/// refuses with [`IdError::BakedShaderRequired`] (`P13`, `LLP 1233.000` D1.5).
pub fn build_geometry_id_frame_with_shader(
    scene: &IdScene,
    base_handle: u32,
    generation: u32,
    readback_id: ReadbackId,
    baked_shader: Option<ShaderKey>,
) -> Result<Frame, IdError> {
    scene.validate()?;
    #[cfg(exact_baked_shaders)]
    if baked_shader.is_none() {
        return Err(IdError::BakedShaderRequired);
    }
    let mut commands = Vec::new();
    let mut bytes = Vec::new();
    let mut next_idx = base_handle;
    let mut alloc = || {
        let i = next_idx;
        next_idx = next_idx.wrapping_add(1);
        i
    };

    let color_tex = Handle::<Texture>::new(alloc(), generation);
    let color_view = Handle::<TextureView>::new(alloc(), generation);
    let depth_tex = Handle::<Texture>::new(alloc(), generation);
    let depth_view = Handle::<TextureView>::new(alloc(), generation);
    let fallback_mask_tex = Handle::<Texture>::new(alloc(), generation);
    let fallback_mask_view = Handle::<TextureView>::new(alloc(), generation);
    let sampler = Handle::<Sampler>::new(alloc(), generation);
    let shader = Handle::<ShaderModule>::new(alloc(), generation);
    let bgl = Handle::<BindGroupLayout>::new(alloc(), generation);
    let pl = Handle::<PipelineLayout>::new(alloc(), generation);
    let pipeline = Handle::<RenderPipeline>::new(alloc(), generation);

    let size = Size {
        width: scene.width,
        height: scene.height,
    };
    commands.push(Command::CreateTexture(
        color_tex,
        TextureDesc {
            size,
            format: Format::Rgba8Unorm,
            usage: TextureUsage::RENDER_ATTACHMENT
                | TextureUsage::COPY_SRC
                | TextureUsage::COPY_DST,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    commands.push(Command::CreateTextureView(color_view, color_tex));
    commands.push(Command::CreateTexture(
        depth_tex,
        TextureDesc {
            size,
            format: Format::Depth32Float,
            usage: TextureUsage::RENDER_ATTACHMENT,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    commands.push(Command::CreateTextureView(depth_view, depth_tex));
    commands.push(Command::CreateTexture(
        fallback_mask_tex,
        TextureDesc {
            size: Size {
                width: 1,
                height: 1,
            },
            format: Format::R8Unorm,
            usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    let opaque_px = push_bytes(&mut bytes, &[255u8]);
    commands.push(Command::WriteTexture(
        fallback_mask_tex,
        Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        opaque_px,
        1,
        0,
    ));
    commands.push(Command::CreateTextureView(
        fallback_mask_view,
        fallback_mask_tex,
    ));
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

    let vs_entry = push_bytes(&mut bytes, b"vs_main");
    let fs_entry = push_bytes(&mut bytes, b"fs_main");
    match baked_shader {
        Some(key) => {
            commands.push(Command::CreateBakedShaderModule(
                shader,
                key,
                Capabilities::default(),
            ));
        }
        None => {
            #[cfg(not(exact_baked_shaders))]
            {
                let wgsl_range = push_bytes(&mut bytes, ID_GEOMETRY_WGSL.as_bytes());
                commands.push(Command::CreateShaderModule(
                    shader,
                    wgsl_range,
                    Capabilities::default(),
                ));
            }
            #[cfg(exact_baked_shaders)]
            return Err(IdError::BakedShaderRequired);
        }
    }
    commands.push(Command::CreateBindGroupLayout(
        bgl,
        vec![
            BindingLayout {
                binding: 0,
                visibility: Stages::VertexFragment,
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
        pipeline,
        PipelineDesc {
            layout: pl,
            shader,
            vertex_entry: vs_entry,
            fragment_entry: Some(fs_entry),
            vertices: geometry_id_vertex_layouts().remove(0),
            targets: vec![ColorTarget {
                format: Format::Rgba8Unorm,
                blend: None,
                write_mask: 0xF,
            }],
            depth: Some(DepthState {
                format: Format::Depth32Float,
                write: true,
                compare: Compare::GreaterEqual,
                stencil: StencilState::default(),
                bias_constant: 0,
                bias_slope: Scalar::new(0.0),
            }),
            topology: Topology::TriangleList,
            strip_index: None,
            samples: SampleCount::One,
            cull: Cull::None,
            front: FrontFace::Ccw,
        },
    ));

    let mut prepared = Vec::with_capacity(scene.items.len());
    let mut read_textures = vec![fallback_mask_tex];
    for item in &scene.items {
        if item.indices.is_empty() {
            continue;
        }
        let rgba = encode_id(item.id)?;
        let mut uniform_bytes = Vec::with_capacity(96);
        for col in &item.mvp {
            for &c in col {
                uniform_bytes.extend_from_slice(&c.to_le_bytes());
            }
        }
        for &c in &rgba {
            uniform_bytes.extend_from_slice(&(f32::from(c) / 255.0).to_le_bytes());
        }
        let (use_mask, cutoff_f) = match &item.alpha_mask {
            Some(m) if m.cutoff > 0 => (1.0f32, f32::from(m.cutoff) / 255.0),
            _ => (0.0f32, 0.0f32),
        };
        for f in [use_mask, cutoff_f, 0.0f32, 0.0f32] {
            uniform_bytes.extend_from_slice(&f.to_le_bytes());
        }
        let ub = Handle::<Buffer>::new(alloc(), generation);
        commands.push(Command::CreateBuffer(
            ub,
            BufferDesc {
                size: uniform_bytes.len() as u64,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
        let u_range = push_bytes(&mut bytes, &uniform_bytes);
        commands.push(Command::WriteBuffer {
            buffer: ub,
            offset: 0,
            bytes: u_range,
        });

        let mut vbytes = Vec::with_capacity(item.vertices.len() * 20);
        for v in &item.vertices {
            for c in v.position {
                vbytes.extend_from_slice(&c.to_le_bytes());
            }
            for c in v.uv {
                vbytes.extend_from_slice(&c.to_le_bytes());
            }
        }
        let vb = Handle::<Buffer>::new(alloc(), generation);
        commands.push(Command::CreateBuffer(
            vb,
            BufferDesc {
                size: vbytes.len() as u64,
                usage: BufferUsage::VERTEX | BufferUsage::COPY_DST,
            },
        ));
        let v_range = push_bytes(&mut bytes, &vbytes);
        commands.push(Command::WriteBuffer {
            buffer: vb,
            offset: 0,
            bytes: v_range,
        });

        let mut ibytes = Vec::with_capacity(item.indices.len() * 4);
        for &idx in &item.indices {
            ibytes.extend_from_slice(&idx.to_le_bytes());
        }
        let ib = Handle::<Buffer>::new(alloc(), generation);
        commands.push(Command::CreateBuffer(
            ib,
            BufferDesc {
                size: ibytes.len() as u64,
                usage: BufferUsage::INDEX | BufferUsage::COPY_DST,
            },
        ));
        let i_range = push_bytes(&mut bytes, &ibytes);
        commands.push(Command::WriteBuffer {
            buffer: ib,
            offset: 0,
            bytes: i_range,
        });

        let mask_view = if let Some(mask) = &item.alpha_mask {
            let mtex = Handle::<Texture>::new(alloc(), generation);
            let mview = Handle::<TextureView>::new(alloc(), generation);
            commands.push(Command::CreateTexture(
                mtex,
                TextureDesc {
                    size: Size {
                        width: mask.width,
                        height: mask.height,
                    },
                    format: Format::R8Unorm,
                    usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ));
            let m_range = push_bytes(&mut bytes, &mask.alpha);
            commands.push(Command::WriteTexture(
                mtex,
                Rect {
                    x: 0,
                    y: 0,
                    width: mask.width,
                    height: mask.height,
                },
                m_range,
                mask.width,
                0,
            ));
            commands.push(Command::CreateTextureView(mview, mtex));
            read_textures.push(mtex);
            mview
        } else {
            fallback_mask_view
        };

        let bg = Handle::<BindGroup>::new(alloc(), generation);
        commands.push(Command::CreateBindGroup(
            bg,
            bgl,
            vec![
                Binding {
                    binding: 0,
                    resource: BindingResource::Buffer(ub, 0, uniform_bytes.len() as u64),
                },
                Binding {
                    binding: 1,
                    resource: BindingResource::Texture(mask_view),
                },
                Binding {
                    binding: 2,
                    resource: BindingResource::Sampler(sampler),
                },
            ],
        ));
        prepared.push((
            vb,
            vbytes.len() as u64,
            ib,
            ibytes.len() as u64,
            bg,
            item.indices.len() as u32,
        ));
    }

    commands.push(Command::BeginRenderPass(PassDesc {
        pass: 0,
        colors: vec![ColorAttachment {
            view: color_view,
            resolve: None,
            load: ColorLoad::Clear([Scalar::new(0.0); 4]),
            store: Store::Store,
        }],
        depth: Some(DepthAttachment {
            view: depth_view,
            load: DepthLoad::Clear(Scalar::new(0.0)),
            store: Store::Discard,
        }),
        reads: read_textures,
    }));
    commands.push(Command::SetViewport(Viewport {
        x: Scalar::new(0.0),
        y: Scalar::new(0.0),
        width: Scalar::new(scene.width as f32),
        height: Scalar::new(scene.height as f32),
        min_depth: Scalar::new(0.0),
        max_depth: Scalar::new(1.0),
    }));
    commands.push(Command::SetScissor(Rect {
        x: 0,
        y: 0,
        width: scene.width,
        height: scene.height,
    }));
    commands.push(Command::SetPipeline(pipeline));
    for (vb, vlen, ib, ilen, bg, count) in prepared {
        commands.push(Command::SetBindGroup(0, bg));
        commands.push(Command::SetVertexBuffer(0, vb, 0, vlen));
        commands.push(Command::SetIndexBuffer(ib, IndexFormat::Uint32, 0, ilen));
        commands.push(Command::DrawIndexed(
            Span {
                start: 0,
                end: count,
            },
            0,
            Span { start: 0, end: 1 },
        ));
    }
    commands.push(Command::EndRenderPass);
    commands.push(Command::ReadTexture {
        texture: color_tex,
        into: readback_id,
    });

    Ok(Frame { commands, bytes })
}

fn transform_point(mvp: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 4] {
    [
        mvp[0][0] * p[0] + mvp[1][0] * p[1] + mvp[2][0] * p[2] + mvp[3][0],
        mvp[0][1] * p[0] + mvp[1][1] * p[1] + mvp[2][1] * p[2] + mvp[3][1],
        mvp[0][2] * p[0] + mvp[1][2] * p[1] + mvp[2][2] * p[2] + mvp[3][2],
        mvp[0][3] * p[0] + mvp[1][3] * p[1] + mvp[2][3] * p[2] + mvp[3][3],
    ]
}

fn rasterize_items(
    width: u32,
    height: u32,
    items: &[&IdDrawItem],
    reversed_z: bool,
) -> Result<IdBuffer, IdError> {
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or(IdError::InvalidDimensions { width, height })?;
    let mut rgba = vec![0u8; pixel_count * 4];
    let mut depth = vec![if reversed_z { 0.0f32 } else { 1.0f32 }; pixel_count];

    for item in items {
        let encoded = encode_id(item.id)?;
        for tri in item.indices.chunks_exact(3) {
            let verts = [
                item.vertices[tri[0] as usize],
                item.vertices[tri[1] as usize],
                item.vertices[tri[2] as usize],
            ];
            let clips = verts.map(|v| transform_point(&item.mvp, v.position));
            if clips.iter().any(|c| c[3] <= 0.0) {
                continue;
            }
            let screen = clips.map(|c| {
                let inv_w = 1.0 / c[3];
                let sx = (c[0] * inv_w * 0.5 + 0.5) * width as f32;
                let sy = (0.5 - c[1] * inv_w * 0.5) * height as f32;
                let sz = c[2] * inv_w;
                [sx, sy, sz, inv_w]
            });
            if !screen.iter().flatten().all(|v| v.is_finite()) {
                continue;
            }
            let area = (screen[1][0] - screen[0][0]) * (screen[2][1] - screen[0][1])
                - (screen[2][0] - screen[0][0]) * (screen[1][1] - screen[0][1]);
            if !(area.is_finite() && area.abs() >= 1e-12) {
                continue;
            }
            let sign = if area > 0.0 { 1.0 } else { -1.0 };
            let min_x = screen
                .iter()
                .map(|s| s[0])
                .fold(f32::INFINITY, f32::min)
                .floor()
                .max(0.0) as u32;
            let max_x = screen
                .iter()
                .map(|s| s[0])
                .fold(f32::NEG_INFINITY, f32::max)
                .ceil()
                .min(width as f32) as u32;
            let min_y = screen
                .iter()
                .map(|s| s[1])
                .fold(f32::INFINITY, f32::min)
                .floor()
                .max(0.0) as u32;
            let max_y = screen
                .iter()
                .map(|s| s[1])
                .fold(f32::NEG_INFINITY, f32::max)
                .ceil()
                .min(height as f32) as u32;

            for py in min_y..max_y {
                for px in min_x..max_x {
                    let cx = px as f32 + 0.5;
                    let cy = py as f32 + 0.5;
                    let e0 = ((screen[2][0] - screen[1][0]) * (cy - screen[1][1])
                        - (screen[2][1] - screen[1][1]) * (cx - screen[1][0]))
                        * sign;
                    let e1 = ((screen[0][0] - screen[2][0]) * (cy - screen[2][1])
                        - (screen[0][1] - screen[2][1]) * (cx - screen[2][0]))
                        * sign;
                    let e2 = ((screen[1][0] - screen[0][0]) * (cy - screen[0][1])
                        - (screen[1][1] - screen[0][1]) * (cx - screen[0][0]))
                        * sign;
                    if e0 < 0.0 || e1 < 0.0 || e2 < 0.0 {
                        continue;
                    }
                    let inv_area = 1.0 / area.abs();
                    let w0 = e0 * inv_area;
                    let w1 = e1 * inv_area;
                    let w2 = e2 * inv_area;
                    let z = w0 * screen[0][2] + w1 * screen[1][2] + w2 * screen[2][2];
                    if !(0.0..=1.0).contains(&z) {
                        continue;
                    }
                    if let Some(mask) = &item.alpha_mask {
                        let w_inv = w0 * screen[0][3] + w1 * screen[1][3] + w2 * screen[2][3];
                        let u = (w0 * verts[0].uv[0] * screen[0][3]
                            + w1 * verts[1].uv[0] * screen[1][3]
                            + w2 * verts[2].uv[0] * screen[2][3])
                            / w_inv;
                        let v = (w0 * verts[0].uv[1] * screen[0][3]
                            + w1 * verts[1].uv[1] * screen[1][3]
                            + w2 * verts[2].uv[1] * screen[2][3])
                            / w_inv;
                        if !mask.passes(u, v) {
                            continue;
                        }
                    }
                    let idx = py as usize * width as usize + px as usize;
                    let nearer = if reversed_z {
                        z >= depth[idx]
                    } else {
                        z <= depth[idx]
                    };
                    if nearer {
                        depth[idx] = z;
                        rgba[idx * 4..idx * 4 + 4].copy_from_slice(&encoded);
                    }
                }
            }
        }
    }
    IdBuffer::from_rgba8(width, height, rgba)
}

/// Deterministic CPU reference rasterization of `scene` matching reversed-Z
/// `build_geometry_id_frame` semantics (`Compare::GreaterEqual`).
pub fn rasterize_geometry_id(scene: &IdScene) -> Result<IdBuffer, IdError> {
    scene.validate()?;
    let refs: Vec<&IdDrawItem> = scene.items.iter().collect();
    rasterize_items(scene.width, scene.height, &refs, true)
}

/// Exact visibility and occlusion audit comparing the combined frontmost
/// `frontmost` [`IdBuffer`] strictly against `target`'s own unoccluded
/// rasterized pixel coverage from `scene` (never bounding rectangles).
pub fn audit_geometry_visibility(
    scene: &IdScene,
    frontmost: &IdBuffer,
    table: &ProducerIdTable,
    target: OwnerRef<'_>,
) -> Result<ExactVisibility, IdError> {
    scene.validate()?;
    let [fw, fh] = frontmost.dimensions();
    if fw != scene.width || fh != scene.height {
        return Err(IdError::ViewportMismatch {
            buffer: [fw, fh],
            report: [scene.width, scene.height],
        });
    }
    let target_items: Vec<&IdDrawItem> = scene
        .items
        .iter()
        .filter(|item| {
            table
                .get(item.id)
                .is_some_and(|rec| target.matches(&rec.owner))
        })
        .collect();
    if target_items.is_empty() {
        return Ok(ExactVisibility::AbsentFromReport);
    }

    let target_mask = rasterize_items(scene.width, scene.height, &target_items, true)?;
    let mut target_pixels = 0u64;
    let mut visible_pixels = 0u64;
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut occluder_counts: OrderedMap<Owner, u64> = OrderedMap::new();

    for y in 0..scene.height {
        for x in 0..scene.width {
            let Some(_) = decode_id(target_mask.pixel_rgba(x, y))? else {
                continue;
            };
            target_pixels += 1;
            let Some(front_id) = decode_id(frontmost.pixel_rgba(x, y))? else {
                continue;
            };
            let rec = table
                .get(front_id)
                .ok_or(IdError::UnregisteredId(front_id))?;
            if !rec.opaque {
                return Err(IdError::TranslucentAttributed { id: front_id });
            }
            if target.matches(&rec.owner) {
                visible_pixels += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            } else {
                if let Some(c) = occluder_counts.get_mut(&rec.owner) {
                    *c += 1;
                } else {
                    occluder_counts.insert(rec.owner.clone(), 1);
                }
            }
        }
    }

    if target_pixels == 0 {
        return Ok(ExactVisibility::OffScreen);
    }
    if visible_pixels > 0 {
        return Ok(ExactVisibility::Visible {
            visible_pixels,
            total_pixels: target_pixels,
            bounds: [min_x, min_y, max_x, max_y],
            has_translucent_parts: false,
        });
    }
    let mut occluders: Vec<(Owner, u64)> = occluder_counts
        .iter()
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    shared_sort_by(&mut occluders, |a, b| {
        b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
    });
    Ok(ExactVisibility::OccludedBy { occluders })
}
