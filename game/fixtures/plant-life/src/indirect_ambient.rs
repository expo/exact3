//! Native-only compute-culled `Command::DrawIndexedIndirect` ambient firefly/pollen
//! `FrameOverlay` for Plant Life (0 B WASM cost, zero impact on `Sim::hash()` or
//! `tests/fixtures/native-grown.sha256`, preserves resting-frame power law).
//!
//! Dispatches `cull_ambient.wgsl` over 96 deterministic garden motes, compacts visible
//! motes into a storage buffer, and renders soft glowing pollen (daytime) / fireflies
//! (twilight/night) via `Command::DrawIndexedIndirect` whenever
//! `Capabilities::INDIRECT_FIRST_INSTANCE` is granted (falling back cleanly to
//! `Command::DrawIndexed` otherwise, e.g. iOS Simulator or Vulkan 1.1 without
//! `drawIndirectFirstInstance`).
//!
//! All WGSL sources live strictly behind `#[cfg(not(exact_baked_shaders))]`.
#![cfg(not(target_arch = "wasm32"))]
#![forbid(unsafe_code)]

use crate::balance;
use crate::schedule::GardenClock;
use exact_game_core::Sim;
use exact_game_host::{Format, Frame, Handle, Refusal, Texture};
use exact_game_hosted::FrameOverlay;
use exact_game_render_core::{Selection, ShaderKeys};
use exact_gpu_device::{
    self as d, Binding, BindingKind, BindingLayout, BindingResource, BlendComponent, BlendFactor,
    BlendOp, BlendState, Buffer, BufferDesc, BufferUsage, ByteRange, Capabilities, ColorAttachment,
    ColorLoad, ColorTarget, Command, ComputePassDesc, ComputePipelineDesc, Cull, FrontFace,
    IndexFormat, PassDesc, PipelineDesc, PipelineLayout, RenderPipeline, SampleCount, ShaderKey,
    ShaderModule, Span, Stages, Store, TextureView, Topology, VertexAttribute, VertexFormat,
    VertexLayout, VertexStep,
};

#[cfg(not(exact_baked_shaders))]
pub const CULL_AMBIENT_WGSL: &str = include_str!("cull_ambient.wgsl");
#[cfg(not(exact_baked_shaders))]
pub const AMBIENT_MOTE_WGSL: &str = include_str!("ambient_mote.wgsl");

/// Total deterministic ambient motes evaluated by the compute cull shader.
pub const AMBIENT_MOTE_COUNT: u32 = 96;
/// Two-triangle quad (4 vertices, 6 uint16 indices) per mote.
pub const AMBIENT_INDEX_COUNT: u32 = 6;
const AMBIENT_VERTEX_STRIDE: u64 = 8; // (x: f32, y: f32)
/// Disjoint handle base well above `exact-game-render-core::HANDLE_BASE` (`1 << 20`).
const AMBIENT_HANDLE_BASE: u32 = 0x2400_0000;

pub fn ambient_cull_selection() -> Selection {
    Selection {
        name: "plant-life.ambient-cull".into(),
        words: vec![AMBIENT_MOTE_COUNT],
    }
}

pub fn ambient_mote_selection() -> Selection {
    Selection {
        name: "plant-life.ambient-mote".into(),
        words: vec![AMBIENT_INDEX_COUNT],
    }
}

/// Vertex layout for `ambient_mote.wgsl` (`@location(0) vec2f`).
pub fn ambient_mote_vertex_layout() -> VertexLayout {
    VertexLayout {
        stride: AMBIENT_VERTEX_STRIDE,
        step: VertexStep::Vertex,
        attributes: vec![VertexAttribute {
            location: 0,
            offset: 0,
            format: VertexFormat::Float32x2,
        }],
    }
}

#[derive(Clone, Copy, Debug)]
struct AmbientShaderKeys {
    cull: ShaderKey,
    mote: ShaderKey,
}

impl AmbientShaderKeys {
    fn from_table(keys: &ShaderKeys) -> Option<Self> {
        let cull = keys.0.get(&ambient_cull_selection())?.key;
        let mote = keys.0.get(&ambient_mote_selection())?.key;
        Some(Self { cull, mote })
    }
}

struct AmbientGpuHandles {
    generation: u32,
    vb: Handle<Buffer>,
    ib: Handle<Buffer>,
    cull_params: Handle<Buffer>,
    view_params: Handle<Buffer>,
    seed_motes: Handle<Buffer>,
    visible_motes: Handle<Buffer>,
    indirect_args: Handle<Buffer>,
    cull_shader: Handle<ShaderModule>,
    mote_shader: Handle<ShaderModule>,
    cull_bgl: Handle<d::BindGroupLayout>,
    cull_bg: Handle<d::BindGroup>,
    cull_pl: Handle<PipelineLayout>,
    cull_pipe: Handle<d::ComputePipeline>,
    mote_bgl: Handle<d::BindGroupLayout>,
    mote_bg: Handle<d::BindGroup>,
    mote_pl: Handle<PipelineLayout>,
    mote_pipe: Handle<RenderPipeline>,
}

impl AmbientGpuHandles {
    fn for_generation(generation: u32) -> Self {
        Self {
            generation,
            vb: Handle::new(AMBIENT_HANDLE_BASE, generation),
            ib: Handle::new(AMBIENT_HANDLE_BASE + 1, generation),
            cull_params: Handle::new(AMBIENT_HANDLE_BASE + 2, generation),
            view_params: Handle::new(AMBIENT_HANDLE_BASE + 3, generation),
            seed_motes: Handle::new(AMBIENT_HANDLE_BASE + 4, generation),
            visible_motes: Handle::new(AMBIENT_HANDLE_BASE + 5, generation),
            indirect_args: Handle::new(AMBIENT_HANDLE_BASE + 6, generation),
            cull_shader: Handle::new(AMBIENT_HANDLE_BASE, generation),
            mote_shader: Handle::new(AMBIENT_HANDLE_BASE + 1, generation),
            cull_bgl: Handle::new(AMBIENT_HANDLE_BASE, generation),
            cull_bg: Handle::new(AMBIENT_HANDLE_BASE, generation),
            cull_pl: Handle::new(AMBIENT_HANDLE_BASE, generation),
            cull_pipe: Handle::new(AMBIENT_HANDLE_BASE, generation),
            mote_bgl: Handle::new(AMBIENT_HANDLE_BASE + 1, generation),
            mote_bg: Handle::new(AMBIENT_HANDLE_BASE + 1, generation),
            mote_pl: Handle::new(AMBIENT_HANDLE_BASE + 1, generation),
            mote_pipe: Handle::new(AMBIENT_HANDLE_BASE + 1, generation),
        }
    }
}

/// Native-only compute-culled ambient firefly/pollen `FrameOverlay` for Plant Life.
pub struct AmbientMoteOverlay {
    capabilities: Capabilities,
    keys: Option<AmbientShaderKeys>,
    /// True when a baked bundle was supplied without ambient overlay keys (legacy
    /// untextured tests / bundles); in that case the overlay stays a safe no-op.
    disabled_for_bundle: bool,
    gpu: Option<AmbientGpuHandles>,
    picture_view: Option<(Handle<Texture>, Handle<TextureView>)>,
    next_view_index: u32,
}

impl AmbientMoteOverlay {
    pub fn new(capabilities: Capabilities) -> Self {
        Self {
            capabilities,
            keys: None,
            disabled_for_bundle: false,
            gpu: None,
            picture_view: None,
            next_view_index: AMBIENT_HANDLE_BASE + 128,
        }
    }

    pub fn uses_indirect(&self) -> bool {
        self.capabilities
            .contains(Capabilities::INDIRECT_FIRST_INSTANCE)
    }

    fn ensure_picture_view(
        &mut self,
        picture: Handle<Texture>,
        frame: &mut Frame,
    ) -> Handle<TextureView> {
        if let Some((prev_tex, prev_view)) = self.picture_view {
            if prev_tex == picture {
                return prev_view;
            }
            if prev_tex.generation == picture.generation {
                frame.commands.push(Command::Destroy(
                    d::Kind::TextureView,
                    Handle::new(prev_view.index, prev_view.generation),
                ));
            }
        }
        let view = Handle::new(self.next_view_index, picture.generation);
        self.next_view_index = self.next_view_index.saturating_add(1);
        frame
            .commands
            .push(Command::CreateTextureView(view, picture));
        self.picture_view = Some((picture, view));
        view
    }

    fn ensure_gpu_resources(
        &mut self,
        generation: u32,
        format: Format,
        frame: &mut Frame,
    ) -> Result<&AmbientGpuHandles, Refusal> {
        if self
            .gpu
            .as_ref()
            .is_some_and(|g| g.generation == generation)
        {
            return Ok(self.gpu.as_ref().unwrap());
        }
        let g = AmbientGpuHandles::for_generation(generation);
        let (vb_bytes, ib_bytes) = quad_mesh_bytes();
        let seed_bytes = mote_seed_bytes();
        let vb_range = push_bytes(frame, &vb_bytes);
        let ib_range = push_bytes(frame, &ib_bytes);
        let seed_range = push_bytes(frame, &seed_bytes);
        let cull_entry = push_bytes(frame, b"cull_ambient_main");
        let vs_entry = push_bytes(frame, b"vs_ambient_mote");
        let fs_entry = push_bytes(frame, b"fs_ambient_mote");

        let (cull_shader_cmd, mote_shader_cmd) = match self.keys {
            Some(keys) => (
                Command::CreateBakedShaderModule(g.cull_shader, keys.cull, Capabilities::default()),
                Command::CreateBakedShaderModule(g.mote_shader, keys.mote, Capabilities::default()),
            ),
            None => {
                #[cfg(not(exact_baked_shaders))]
                {
                    let c_src = push_bytes(frame, CULL_AMBIENT_WGSL.as_bytes());
                    let m_src = push_bytes(frame, AMBIENT_MOTE_WGSL.as_bytes());
                    (
                        Command::CreateShaderModule(g.cull_shader, c_src, Capabilities::default()),
                        Command::CreateShaderModule(g.mote_shader, m_src, Capabilities::default()),
                    )
                }
                #[cfg(exact_baked_shaders)]
                {
                    return Err(Refusal(
                        "plant-life ambient overlay requires baked shader keys under exact_baked_shaders"
                            .into(),
                    ));
                }
            }
        };

        let seed_buf_size = u64::from(AMBIENT_MOTE_COUNT) * 32;
        let vis_buf_size = u64::from(AMBIENT_MOTE_COUNT) * 32;

        frame.commands.extend([
            Command::CreateBuffer(
                g.vb,
                BufferDesc {
                    size: vb_bytes.len() as u64,
                    usage: BufferUsage::VERTEX | BufferUsage::COPY_DST,
                },
            ),
            Command::WriteBuffer {
                buffer: g.vb,
                offset: 0,
                bytes: vb_range,
            },
            Command::CreateBuffer(
                g.ib,
                BufferDesc {
                    size: ib_bytes.len() as u64,
                    usage: BufferUsage::INDEX | BufferUsage::COPY_DST,
                },
            ),
            Command::WriteBuffer {
                buffer: g.ib,
                offset: 0,
                bytes: ib_range,
            },
            Command::CreateBuffer(
                g.cull_params,
                BufferDesc {
                    size: 16,
                    usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
                },
            ),
            Command::CreateBuffer(
                g.view_params,
                BufferDesc {
                    size: 16,
                    usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
                },
            ),
            Command::CreateBuffer(
                g.seed_motes,
                BufferDesc {
                    size: seed_buf_size,
                    usage: BufferUsage::STORAGE | BufferUsage::COPY_DST,
                },
            ),
            Command::WriteBuffer {
                buffer: g.seed_motes,
                offset: 0,
                bytes: seed_range,
            },
            Command::CreateBuffer(
                g.visible_motes,
                BufferDesc {
                    size: vis_buf_size,
                    usage: BufferUsage::STORAGE | BufferUsage::COPY_DST,
                },
            ),
            Command::CreateBuffer(
                g.indirect_args,
                BufferDesc {
                    size: 20,
                    usage: BufferUsage::STORAGE | BufferUsage::INDIRECT | BufferUsage::COPY_DST,
                },
            ),
            cull_shader_cmd,
            mote_shader_cmd,
            Command::CreateBindGroupLayout(
                g.cull_bgl,
                vec![
                    BindingLayout {
                        binding: 0,
                        visibility: Stages::Compute,
                        kind: BindingKind::Uniform,
                    },
                    BindingLayout {
                        binding: 1,
                        visibility: Stages::Compute,
                        kind: BindingKind::StorageRead,
                    },
                    BindingLayout {
                        binding: 2,
                        visibility: Stages::Compute,
                        kind: BindingKind::StorageReadWrite,
                    },
                    BindingLayout {
                        binding: 3,
                        visibility: Stages::Compute,
                        kind: BindingKind::StorageReadWrite,
                    },
                ],
            ),
            Command::CreateBindGroup(
                g.cull_bg,
                g.cull_bgl,
                vec![
                    Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(g.cull_params, 0, 16),
                    },
                    Binding {
                        binding: 1,
                        resource: BindingResource::Buffer(g.seed_motes, 0, seed_buf_size),
                    },
                    Binding {
                        binding: 2,
                        resource: BindingResource::Buffer(g.visible_motes, 0, vis_buf_size),
                    },
                    Binding {
                        binding: 3,
                        resource: BindingResource::Buffer(g.indirect_args, 0, 20),
                    },
                ],
            ),
            Command::CreatePipelineLayout(g.cull_pl, vec![g.cull_bgl]),
            Command::CreateComputePipeline(
                g.cull_pipe,
                ComputePipelineDesc {
                    layout: g.cull_pl,
                    shader: g.cull_shader,
                    entry: cull_entry,
                },
            ),
            Command::CreateBindGroupLayout(
                g.mote_bgl,
                vec![
                    BindingLayout {
                        binding: 0,
                        visibility: Stages::Vertex,
                        kind: BindingKind::Uniform,
                    },
                    BindingLayout {
                        binding: 1,
                        visibility: Stages::Vertex,
                        kind: BindingKind::StorageRead,
                    },
                ],
            ),
            Command::CreateBindGroup(
                g.mote_bg,
                g.mote_bgl,
                vec![
                    Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(g.view_params, 0, 16),
                    },
                    Binding {
                        binding: 1,
                        resource: BindingResource::Buffer(g.visible_motes, 0, vis_buf_size),
                    },
                ],
            ),
            Command::CreatePipelineLayout(g.mote_pl, vec![g.mote_bgl]),
            Command::CreateRenderPipeline(
                g.mote_pipe,
                PipelineDesc {
                    layout: g.mote_pl,
                    shader: g.mote_shader,
                    vertex_entry: vs_entry,
                    fragment_entry: Some(fs_entry),
                    vertices: vec![ambient_mote_vertex_layout()],
                    targets: vec![ColorTarget {
                        format,
                        blend: Some(BlendState {
                            color: BlendComponent {
                                src: BlendFactor::SrcAlpha,
                                dst: BlendFactor::One,
                                operation: BlendOp::Add,
                            },
                            alpha: BlendComponent {
                                src: BlendFactor::Zero,
                                dst: BlendFactor::One,
                                operation: BlendOp::Add,
                            },
                        }),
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
        ]);
        self.gpu = Some(g);
        Ok(self.gpu.as_ref().unwrap())
    }
}

impl FrameOverlay for AmbientMoteOverlay {
    fn on_shaders(
        &mut self,
        _format: Format,
        generation: u32,
        keys: Option<&ShaderKeys>,
    ) -> Result<(), Refusal> {
        if self
            .gpu
            .as_ref()
            .is_some_and(|g| g.generation != generation)
        {
            self.gpu = None;
            self.picture_view = None;
        }
        match keys {
            Some(table) => match AmbientShaderKeys::from_table(table) {
                Some(resolved) => {
                    self.keys = Some(resolved);
                    self.disabled_for_bundle = false;
                }
                None => {
                    self.keys = None;
                    self.disabled_for_bundle = true;
                }
            },
            None => {
                self.keys = None;
                self.disabled_for_bundle = cfg!(exact_baked_shaders);
            }
        }
        Ok(())
    }

    fn on_frame(
        &mut self,
        sim: &Sim,
        picture: Handle<Texture>,
        pixels: [u32; 2],
        generation: u32,
        format: Format,
        frame: &mut Frame,
    ) -> Result<(), Refusal> {
        if self.disabled_for_bundle {
            return Ok(());
        }
        let use_indirect = self.uses_indirect();
        let picture_view = self.ensure_picture_view(picture, frame);
        let g = self.ensure_gpu_resources(generation, format, frame)?;

        let aspect = (pixels[0].max(1) as f32) / (pixels[1].max(1) as f32);
        let clock = *sim.world().resource::<GardenClock>();
        let now_ticks = sim.tick().0.saturating_add(clock.away);
        let time_s = (now_ticks % (u64::from(balance::HZ) * 3_600)) as f32 / balance::HZ as f32;
        let day_ticks = balance::seconds(balance::DAY_S).max(1);
        let phase = (now_ticks % day_ticks) as f32 / day_ticks as f32;
        // 0.0 around noon, 1.0 around twilight/night.
        let sun_height = exact_game_core::math::sin(phase * core::f32::consts::TAU);
        let twilight = ((0.25 - sun_height) / 0.5).clamp(0.0, 1.0);

        let mut cull_params = [0u8; 16];
        cull_params[0..4].copy_from_slice(&AMBIENT_MOTE_COUNT.to_le_bytes());
        cull_params[4..8].copy_from_slice(&time_s.to_le_bytes());
        cull_params[8..12].copy_from_slice(&twilight.to_le_bytes());
        cull_params[12..16].copy_from_slice(&aspect.to_le_bytes());

        let mut view_params = [0u8; 16];
        view_params[0..4].copy_from_slice(&aspect.to_le_bytes());
        view_params[4..8].copy_from_slice(&twilight.to_le_bytes());
        view_params[8..12].copy_from_slice(&time_s.to_le_bytes());

        // Seed 20-byte DrawIndexedIndirectArgs: indexCount=6, instanceCount=0, ...
        let mut indirect_seed = [0u8; 20];
        indirect_seed[0..4].copy_from_slice(&AMBIENT_INDEX_COUNT.to_le_bytes());

        let (vb, ib, cull_params_buf, view_params_buf, indirect_buf) =
            (g.vb, g.ib, g.cull_params, g.view_params, g.indirect_args);
        let (cull_pipe, cull_bg, mote_pipe, mote_bg) =
            (g.cull_pipe, g.cull_bg, g.mote_pipe, g.mote_bg);
        let vb_size = 4 * AMBIENT_VERTEX_STRIDE;
        let ib_size = u64::from(AMBIENT_INDEX_COUNT) * 2;

        let cull_params_r = push_bytes(frame, &cull_params);
        let view_params_r = push_bytes(frame, &view_params);
        let indirect_r = push_bytes(frame, &indirect_seed);

        frame.commands.extend([
            Command::WriteBuffer {
                buffer: cull_params_buf,
                offset: 0,
                bytes: cull_params_r,
            },
            Command::WriteBuffer {
                buffer: view_params_buf,
                offset: 0,
                bytes: view_params_r,
            },
            Command::WriteBuffer {
                buffer: indirect_buf,
                offset: 0,
                bytes: indirect_r,
            },
            Command::BeginComputePass(ComputePassDesc {
                reads: vec![],
                writes: vec![],
                pass: 0,
            }),
            Command::SetComputePipeline(cull_pipe),
            Command::SetComputeBindGroup(0, cull_bg),
            Command::DispatchWorkgroups(AMBIENT_MOTE_COUNT.div_ceil(64), 1, 1),
            Command::EndComputePass,
            Command::BeginRenderPass(PassDesc {
                colors: vec![ColorAttachment {
                    view: picture_view,
                    resolve: None,
                    load: ColorLoad::Load,
                    store: Store::Store,
                }],
                depth: None,
                reads: vec![],
                pass: 0,
            }),
            Command::SetPipeline(mote_pipe),
            Command::SetBindGroup(0, mote_bg),
            Command::SetVertexBuffer(0, vb, 0, vb_size),
            Command::SetIndexBuffer(ib, IndexFormat::Uint16, 0, ib_size),
        ]);
        if use_indirect {
            frame
                .commands
                .push(Command::DrawIndexedIndirect(indirect_buf, 0));
        } else {
            // Honest direct fallback: draw compacted prefix bounded by a conservative
            // visible subset when `INDIRECT_FIRST_INSTANCE` is absent (e.g. iOS Simulator).
            let fallback_count = fallback_visible_count(time_s, twilight);
            if fallback_count > 0 {
                frame.commands.push(Command::DrawIndexed(
                    Span {
                        start: 0,
                        end: AMBIENT_INDEX_COUNT,
                    },
                    0,
                    Span {
                        start: 0,
                        end: fallback_count,
                    },
                ));
            }
        }
        frame.commands.push(Command::EndRenderPass);
        Ok(())
    }

    fn wants_continuous_frames(&self) -> bool {
        // Preserve Plant Life's resting-frame power law: never force wakeups when idle.
        false
    }
}

fn push_bytes(frame: &mut Frame, data: &[u8]) -> ByteRange {
    let offset = frame.bytes.len() as u32;
    frame.bytes.extend_from_slice(data);
    ByteRange {
        offset,
        length: data.len() as u32,
    }
}

fn quad_mesh_bytes() -> (Vec<u8>, Vec<u8>) {
    let verts: [[f32; 2]; 4] = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let mut vb = Vec::with_capacity(verts.len() * AMBIENT_VERTEX_STRIDE as usize);
    for v in verts {
        vb.extend_from_slice(&v[0].to_le_bytes());
        vb.extend_from_slice(&v[1].to_le_bytes());
    }
    let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
    let mut ib = Vec::with_capacity(indices.len() * 2);
    for idx in indices {
        ib.extend_from_slice(&idx.to_le_bytes());
    }
    (vb, ib)
}

fn mote_seed_params(idx: u32) -> [f32; 8] {
    // Golden-ratio Halton-like deterministic distribution across the garden viewport.
    let f = idx as f32;
    let frac = |v: f32| v - v.floor();
    let x = frac(f * 0.618_034 + 0.13) * 1.84 - 0.92;
    let y = frac(f * 0.754_878 + 0.29) * 1.48 - 0.74;
    let radius = 0.011 + 0.014 * frac(f * 0.381_966);
    let phase = frac(f * 0.430_160) * core::f32::consts::TAU;
    let drift_x = (frac(f * 0.271_828) - 0.5) * 0.04;
    let drift_y = 0.012 + frac(f * 0.141_593) * 0.024;
    let pulse_hz = 1.2 + frac(f * 0.577_216) * 2.2;
    let warm_mix = frac(f * 0.866_025);
    [x, y, radius, phase, drift_x, drift_y, pulse_hz, warm_mix]
}

fn mote_seed_bytes() -> Vec<u8> {
    let mut out = Vec::with_capacity((AMBIENT_MOTE_COUNT * 32) as usize);
    for i in 0..AMBIENT_MOTE_COUNT {
        for v in mote_seed_params(i) {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

fn fallback_visible_count(time_s: f32, twilight: f32) -> u32 {
    let mut count = 0u32;
    for i in 0..AMBIENT_MOTE_COUNT {
        let s = mote_seed_params(i);
        let phase = s[3];
        let raw_x = s[0] + time_s * s[4] + exact_game_core::math::sin(time_s * 0.65 + phase) * 0.06;
        let raw_y =
            s[1] + time_s * s[5] + exact_game_core::math::cos(time_s * 0.52 + phase * 1.3) * 0.05;
        let fx = raw_x * 0.5 + 0.5;
        let fy = raw_y * 0.5 + 0.5;
        let x = (fx - fx.floor()) * 2.0 - 1.0;
        let y = (fy - fy.floor()) * 2.0 - 1.0;
        if x.abs() > 0.94 || !(-0.78..=0.80).contains(&y) {
            continue;
        }
        let twinkle = 0.5 + 0.5 * exact_game_core::math::sin(time_s * s[6] + phase * 2.1);
        let day_a = 0.26 + 0.30 * twinkle;
        let night_a = 0.38 + 0.56 * twinkle * twinkle;
        let alpha = day_a + (night_a - day_a) * twilight;
        if alpha >= 0.14 {
            count += 1;
        }
    }
    count
}
