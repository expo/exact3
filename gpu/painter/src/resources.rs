use crate::{
    destination::{ENTRIES, SCRATCH},
    gpu_blur::{
        BLUR_COL_HALO_H, BLUR_COL_HALO_W, BLUR_MAX_TILES_PER_SUBMISSION, BLUR_ROW_HALO_H,
        BLUR_ROW_HALO_W, BLUR_STRIPE_HALO_H, BLUR_STRIPE_HALO_W, BLUR_TILE_DIM,
        BLUR_UNIFORM_BUFFER_SIZE, BLUR_UNIFORM_SLOTS_PER_FLIGHT, BLUR_UNIFORM_STRIDE,
    },
    vertex_layout,
};
use exact_gpu_device::*;
pub(crate) const MIB: u32 = 1 << 20;
use BlendFactor::*;
use BlendOp::{Add, ReverseSubtract};
use exact_gpu_device::BlendFactor::Constant;

/// One channel group's blend: source factor, destination factor, operation.
type Part = (BlendFactor, BlendFactor, BlendOp);
/// Each `CompositeOp`'s premultiplied blend, in its order, colour then
/// alpha; then the two draws of a floored source-over (`Ink::Floored`).
/// `Copy` adds after its erase; the unbounded four draw the shape's pixels
/// only. A pipeline is made the first time a draw needs its blend, one for
/// each distinct blend.
pub(crate) const BLENDS: [(Part, Part); 14] = [
    ((One, OneMinusSrcAlpha, Add), (One, OneMinusSrcAlpha, Add)),
    ((Zero, OneMinusSrcAlpha, Add), (Zero, OneMinusSrcAlpha, Add)),
    ((One, One, Add), (One, One, Add)),
    (
        (DstAlpha, OneMinusSrcAlpha, Add),
        (DstAlpha, OneMinusSrcAlpha, Add),
    ),
    ((OneMinusDstAlpha, One, Add), (OneMinusDstAlpha, One, Add)),
    ((One, One, Add), (One, One, Add)),
    (
        (OneMinusDstAlpha, OneMinusSrcAlpha, Add),
        (OneMinusDstAlpha, OneMinusSrcAlpha, Add),
    ),
    // Screen: c = s + d × (1 − s) for each colour channel.
    ((One, OneMinusSrc, Add), (One, OneMinusSrcAlpha, Add)),
    ((DstAlpha, Zero, Add), (DstAlpha, Zero, Add)),
    ((OneMinusDstAlpha, Zero, Add), (OneMinusDstAlpha, Zero, Add)),
    ((Zero, SrcAlpha, Add), (Zero, SrcAlpha, Add)),
    (
        (OneMinusDstAlpha, SrcAlpha, Add),
        (OneMinusDstAlpha, SrcAlpha, Add),
    ),
    // Diminish: c = d × (1 − k) − e in every channel; alpha's e is k times
    // the blend constant, so coverage scales it as it scales the source.
    (
        (One, OneMinusSrcAlpha, ReverseSubtract),
        (Constant, OneMinusSrcAlpha, ReverseSubtract),
    ),
    // Add the colour: c = d + s in every channel.
    ((One, One, Add), (One, One, Add)),
];
pub(crate) const DIMINISH: u32 = 12;
pub(crate) const ADD_COLOUR: u32 = 13;

/// Extra pipeline indices past blends + destination entries (fit in `u64` bitmask).
pub(crate) const GLYPH_ALPHA_PIPELINE: u32 = BLENDS.len() as u32 + ENTRIES.len() as u32;
pub(crate) const GLYPH_COLOR_PIPELINE: u32 = GLYPH_ALPHA_PIPELINE + 1;
pub(crate) const BLUR_H_PIPELINE: u32 = GLYPH_COLOR_PIPELINE + 1;
pub(crate) const BLUR_V_PIPELINE: u32 = BLUR_H_PIPELINE + 1;
pub(crate) const BLUR_V_MASKED_PIPELINE: u32 = BLUR_V_PIPELINE + 1;
/// Every pipeline's handle count: blends, destination-reading entries, glyph and blur pipelines.
pub(crate) const PIPELINES: u32 = BLUR_V_MASKED_PIPELINE + 1;

/// Handle stride reserved per trim cycle across all handle kinds.
/// Covers the 37 pipelines and 69 bind groups (2 core + 1 scratch + 2 glyph + 64 blur).
pub(crate) const HANDLE_STRIDE: u32 = BLUR_GROUP_BASE + BLUR_UNIFORM_SLOTS_PER_FLIGHT * 2;

/// Resource handle offsets (relative to `Resources::base`) by kind.
/// Destination scratch:
pub(crate) const SCRATCH_SHADER: u32 = 1;
pub(crate) const SCRATCH_TEXTURE: u32 = 2;
pub(crate) const SCRATCH_VIEW: u32 = 1;
pub(crate) const SCRATCH_BGL: u32 = 1;
pub(crate) const SCRATCH_GROUP: u32 = 2;
pub(crate) const SCRATCH_PL: u32 = 1;

/// Dual glyph atlas (opt-in):
pub(crate) const GLYPH_SHADER: u32 = 2;
pub(crate) const GLYPH_ALPHA_TEXTURE: u32 = 3;
pub(crate) const GLYPH_COLOR_TEXTURE: u32 = 4;
pub(crate) const GLYPH_ALPHA_VIEW: u32 = 2;
pub(crate) const GLYPH_COLOR_VIEW: u32 = 3;
pub(crate) const GLYPH_BGL: u32 = 2;
pub(crate) const GLYPH_GROUP_BASE: u32 = 3; // 2 bind groups: 3 (slot 0), 4 (slot 1)
pub(crate) const GLYPH_PL: u32 = 2;

/// Dedicated GPU separable Gaussian blur ping-pong resources (opt-in):
pub(crate) const BLUR_SHADER: u32 = 3;
pub(crate) const BLUR_TEX_A: u32 = 5;
pub(crate) const BLUR_TEX_B: u32 = 6;
pub(crate) const BLUR_ROW_HALO: u32 = 7;
pub(crate) const BLUR_COL_HALO: u32 = 8;
pub(crate) const BLUR_STRIPE_HALO: u32 = 9;
pub(crate) const BLUR_VIEW_A: u32 = 4;
pub(crate) const BLUR_VIEW_B: u32 = 5;
pub(crate) const BLUR_UNIFORM_BUFFER: u32 = 2;
pub(crate) const BLUR_BGL: u32 = 3;
pub(crate) const BLUR_MASKED_BGL: u32 = 4;
pub(crate) const BLUR_PL: u32 = 3;
pub(crate) const BLUR_MASKED_PL: u32 = 4;
/// 64 persistent blur bind groups:
/// `[flight_slot * 32 + tile_idx * 2 + 0]` reads `BLUR_VIEW_A` (horizontal pass)
/// `[flight_slot * 32 + tile_idx * 2 + 1]` reads `BLUR_VIEW_B` + `BLUR_VIEW_A` + coverage atlas (vertical pass)
pub(crate) const BLUR_GROUP_BASE: u32 = 5;

pub(crate) fn blur_group_offset(flight_slot: u32, tile_idx: u32, vertical: bool) -> u32 {
    debug_assert!((tile_idx as usize) < BLUR_MAX_TILES_PER_SUBMISSION);
    BLUR_GROUP_BASE
        + flight_slot * BLUR_UNIFORM_SLOTS_PER_FLIGHT
        + tile_idx * 2
        + u32::from(vertical)
}

pub(crate) fn blur_uniform_offset(flight_slot: u32, tile_idx: u32, vertical: bool) -> u64 {
    let idx = flight_slot * BLUR_UNIFORM_SLOTS_PER_FLIGHT + tile_idx * 2 + u32::from(vertical);
    u64::from(idx) * u64::from(BLUR_UNIFORM_STRIDE)
}

/// The pipeline that draws blend `i`: the first with the same blend; a
/// destination-reading, glyph, or blur entry's is its own.
pub(crate) fn pipeline(i: u32) -> u32 {
    if i >= BLENDS.len() as u32 {
        return i;
    }
    let same = |j: &usize| {
        let (a, b) = (BLENDS[*j], BLENDS[i as usize]);
        let key = |(c, a): (Part, Part)| {
            [
                c.0 as u32, c.1 as u32, c.2 as u32, a.0 as u32, a.1 as u32, a.2 as u32,
            ]
        };
        key(a) == key(b)
    };
    (0..BLENDS.len()).find(same).expect("blend i itself") as u32
}

#[derive(Clone, Copy)]
pub(crate) struct Resources {
    pub base: u32,
    pub generation: u32,
}

impl Resources {
    pub fn h<K>(self, offset: u32) -> Handle<K> {
        let index = self
            .base
            .checked_add(offset)
            .expect("painter handle index overflow");
        Handle::new(index, self.generation)
    }

    pub fn setup(self, frame: &mut Frame, key: ShaderKey, dim: u32) {
        #[cfg(all(target_arch = "wasm32", not(exact_baked_shaders)))]
        let source = append(frame, crate::PAINTER_WGSL.as_bytes());
        let cmds = &mut frame.commands;
        #[cfg(all(target_arch = "wasm32", not(exact_baked_shaders)))]
        {
            let _ = key;
            cmds.push(Command::CreateShaderModule(
                self.h(0),
                source,
                Capabilities::default(),
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        cmds.push(Command::CreateBakedShaderModule(
            self.h(0),
            key,
            Capabilities::default(),
        ));
        #[cfg(all(target_arch = "wasm32", exact_baked_shaders))]
        {
            let _ = key;
            unreachable!("wasm32 requires WGSL source shaders");
        }
        for (offset, size, format, usage) in [
            (
                0,
                dim,
                Format::R8Unorm,
                TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
            ),
            (1, 1, Format::R8Unorm, TextureUsage::COPY_SRC),
        ] {
            cmds.push(Command::CreateTexture(
                self.h(offset),
                TextureDesc {
                    size: Size {
                        width: size,
                        height: size,
                    },
                    format,
                    usage,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ));
        }
        cmds.push(Command::CreateTextureView(self.h(0), self.h(0)));
        cmds.push(Command::CreateBuffer(
            self.h(0),
            BufferDesc {
                size: u64::from(MIB),
                usage: BufferUsage::VERTEX | BufferUsage::COPY_DST,
            },
        ));
        cmds.push(Command::CreateBuffer(
            self.h(1),
            BufferDesc {
                size: 512,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
        cmds.push(Command::CreateBindGroupLayout(
            self.h(0),
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Vertex,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Fragment,
                    kind: BindingKind::Texture,
                },
            ],
        ));
        for slot in 0..2 {
            cmds.push(Command::CreateBindGroup(
                self.h(slot),
                self.h(0),
                vec![
                    Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(self.h(1), u64::from(slot) * 256, 16),
                    },
                    Binding {
                        binding: 1,
                        resource: BindingResource::Texture(self.h(0)),
                    },
                ],
            ));
        }
        cmds.push(Command::CreatePipelineLayout(self.h(0), vec![self.h(0)]));
    }

    /// Make the scratch a destination-reading draw samples: the module with
    /// its entries, a 256 x 256 canvas-format texture, its view, the bind
    /// group layout and group of group 1 and the pipeline layout of both.
    pub fn create_scratch(self, frame: &mut Frame, key: ShaderKey, target_format: Format) {
        #[cfg(all(target_arch = "wasm32", not(exact_baked_shaders)))]
        {
            let _ = key;
            let source = append(frame, crate::DESTINATION_WGSL.as_bytes());
            frame.commands.push(Command::CreateShaderModule(
                self.h(SCRATCH_SHADER),
                source,
                Capabilities::default(),
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        frame.commands.push(Command::CreateBakedShaderModule(
            self.h(SCRATCH_SHADER),
            key,
            Capabilities::default(),
        ));
        #[cfg(all(target_arch = "wasm32", exact_baked_shaders))]
        {
            let _ = key;
            unreachable!("wasm32 requires WGSL source shaders");
        }
        frame.commands.extend([
            Command::CreateTexture(
                self.h(SCRATCH_TEXTURE),
                TextureDesc {
                    size: Size {
                        width: SCRATCH,
                        height: SCRATCH,
                    },
                    format: target_format,
                    usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::CreateTextureView(self.h(SCRATCH_VIEW), self.h(SCRATCH_TEXTURE)),
            Command::CreateBindGroupLayout(
                self.h(SCRATCH_BGL),
                vec![BindingLayout {
                    binding: 0,
                    visibility: Stages::Fragment,
                    kind: BindingKind::Texture,
                }],
            ),
            Command::CreateBindGroup(
                self.h(SCRATCH_GROUP),
                self.h(SCRATCH_BGL),
                vec![Binding {
                    binding: 0,
                    resource: BindingResource::Texture(self.h(SCRATCH_VIEW)),
                }],
            ),
            Command::CreatePipelineLayout(self.h(SCRATCH_PL), vec![self.h(0), self.h(SCRATCH_BGL)]),
        ]);
    }

    /// Create dual-atlas glyph resources (opt-in): glyph shader module, R8 alpha atlas,
    /// RGBA8 color atlas, views, bind group layout, per-slot bind groups, and pipeline layout.
    pub fn create_glyph_resources(self, frame: &mut Frame, key: ShaderKey, dim: u32) {
        #[cfg(all(target_arch = "wasm32", not(exact_baked_shaders)))]
        {
            let _ = key;
            let source = append(frame, crate::GLYPH_WGSL.as_bytes());
            frame.commands.push(Command::CreateShaderModule(
                self.h(GLYPH_SHADER),
                source,
                Capabilities::default(),
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        frame.commands.push(Command::CreateBakedShaderModule(
            self.h(GLYPH_SHADER),
            key,
            Capabilities::default(),
        ));
        #[cfg(all(target_arch = "wasm32", exact_baked_shaders))]
        {
            let _ = key;
            unreachable!("wasm32 requires WGSL source shaders");
        }
        frame.commands.extend([
            Command::CreateTexture(
                self.h(GLYPH_ALPHA_TEXTURE),
                TextureDesc {
                    size: Size {
                        width: dim,
                        height: dim,
                    },
                    format: Format::R8Unorm,
                    usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::CreateTexture(
                self.h(GLYPH_COLOR_TEXTURE),
                TextureDesc {
                    size: Size {
                        width: dim,
                        height: dim,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::CreateTextureView(self.h(GLYPH_ALPHA_VIEW), self.h(GLYPH_ALPHA_TEXTURE)),
            Command::CreateTextureView(self.h(GLYPH_COLOR_VIEW), self.h(GLYPH_COLOR_TEXTURE)),
            Command::CreateBindGroupLayout(
                self.h(GLYPH_BGL),
                vec![
                    BindingLayout {
                        binding: 0,
                        visibility: Stages::Vertex,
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
                        kind: BindingKind::Texture,
                    },
                ],
            ),
        ]);
        for slot in 0..2 {
            frame.commands.push(Command::CreateBindGroup(
                self.h(GLYPH_GROUP_BASE + slot),
                self.h(GLYPH_BGL),
                vec![
                    Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(self.h(1), u64::from(slot) * 256, 16),
                    },
                    Binding {
                        binding: 1,
                        resource: BindingResource::Texture(self.h(GLYPH_ALPHA_VIEW)),
                    },
                    Binding {
                        binding: 2,
                        resource: BindingResource::Texture(self.h(GLYPH_COLOR_VIEW)),
                    },
                ],
            ));
        }
        frame.commands.push(Command::CreatePipelineLayout(
            self.h(GLYPH_PL),
            vec![self.h(GLYPH_BGL)],
        ));
    }

    /// Create dedicated GPU separable blur resources (opt-in): blur shader module,
    /// two ping-pong `128 × 128` textures in `target_format`, views, 16 KiB uniform buffer,
    /// bind group layout, persistent per-slot/per-tile bind groups, and pipeline layout.
    pub fn create_blur_resources(self, frame: &mut Frame, key: ShaderKey, target_format: Format) {
        #[cfg(all(target_arch = "wasm32", not(exact_baked_shaders)))]
        {
            let _ = key;
            let source = append(frame, crate::BLUR_WGSL.as_bytes());
            frame.commands.push(Command::CreateShaderModule(
                self.h(BLUR_SHADER),
                source,
                Capabilities::default(),
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        frame.commands.push(Command::CreateBakedShaderModule(
            self.h(BLUR_SHADER),
            key,
            Capabilities::default(),
        ));
        #[cfg(all(target_arch = "wasm32", exact_baked_shaders))]
        {
            let _ = key;
            unreachable!("wasm32 requires WGSL source shaders");
        }
        let usage_a = TextureUsage::TEXTURE_BINDING
            | TextureUsage::RENDER_ATTACHMENT
            | TextureUsage::COPY_DST
            | TextureUsage::COPY_SRC;
        let usage_b = TextureUsage::TEXTURE_BINDING
            | TextureUsage::RENDER_ATTACHMENT
            | TextureUsage::COPY_DST;
        let usage_halo = TextureUsage::COPY_SRC | TextureUsage::COPY_DST;
        let desc_a = TextureDesc {
            size: Size {
                width: BLUR_TILE_DIM,
                height: BLUR_TILE_DIM,
            },
            format: target_format,
            usage: usage_a,
            samples: SampleCount::One,
            layers: 0,
        };
        let desc_b = TextureDesc {
            usage: usage_b,
            ..desc_a.clone()
        };
        let desc_row_halo = TextureDesc {
            size: Size {
                width: BLUR_ROW_HALO_W,
                height: BLUR_ROW_HALO_H,
            },
            format: target_format,
            usage: usage_halo,
            samples: SampleCount::One,
            layers: 0,
        };
        let desc_col_halo = TextureDesc {
            size: Size {
                width: BLUR_COL_HALO_W,
                height: BLUR_COL_HALO_H,
            },
            format: target_format,
            usage: usage_halo,
            samples: SampleCount::One,
            layers: 0,
        };
        let desc_stripe_halo = TextureDesc {
            size: Size {
                width: BLUR_STRIPE_HALO_W,
                height: BLUR_STRIPE_HALO_H,
            },
            format: target_format,
            usage: usage_halo,
            samples: SampleCount::One,
            layers: 0,
        };
        frame.commands.extend([
            Command::CreateTexture(self.h(BLUR_TEX_A), desc_a),
            Command::CreateTexture(self.h(BLUR_TEX_B), desc_b),
            Command::CreateTexture(self.h(BLUR_ROW_HALO), desc_row_halo),
            Command::CreateTexture(self.h(BLUR_COL_HALO), desc_col_halo),
            Command::CreateTexture(self.h(BLUR_STRIPE_HALO), desc_stripe_halo),
            Command::CreateTextureView(self.h(BLUR_VIEW_A), self.h(BLUR_TEX_A)),
            Command::CreateTextureView(self.h(BLUR_VIEW_B), self.h(BLUR_TEX_B)),
            Command::CreateBuffer(
                self.h(BLUR_UNIFORM_BUFFER),
                BufferDesc {
                    size: BLUR_UNIFORM_BUFFER_SIZE,
                    usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
                },
            ),
            Command::CreateBindGroupLayout(
                self.h(BLUR_BGL),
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
                ],
            ),
            Command::CreateBindGroupLayout(
                self.h(BLUR_MASKED_BGL),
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
                        kind: BindingKind::Texture,
                    },
                    BindingLayout {
                        binding: 3,
                        visibility: Stages::Fragment,
                        kind: BindingKind::Texture,
                    },
                ],
            ),
            Command::CreatePipelineLayout(self.h(BLUR_PL), vec![self.h(BLUR_BGL)]),
            Command::CreatePipelineLayout(self.h(BLUR_MASKED_PL), vec![self.h(BLUR_MASKED_BGL)]),
        ]);
        for flight in 0..2 {
            for tile in 0..BLUR_MAX_TILES_PER_SUBMISSION as u32 {
                frame.commands.push(Command::CreateBindGroup(
                    self.h(blur_group_offset(flight, tile, false)),
                    self.h(BLUR_BGL),
                    vec![
                        Binding {
                            binding: 0,
                            resource: BindingResource::Buffer(
                                self.h(BLUR_UNIFORM_BUFFER),
                                blur_uniform_offset(flight, tile, false),
                                u64::from(BLUR_UNIFORM_STRIDE),
                            ),
                        },
                        Binding {
                            binding: 1,
                            resource: BindingResource::Texture(self.h(BLUR_VIEW_A)),
                        },
                    ],
                ));
                frame.commands.push(Command::CreateBindGroup(
                    self.h(blur_group_offset(flight, tile, true)),
                    self.h(BLUR_MASKED_BGL),
                    vec![
                        Binding {
                            binding: 0,
                            resource: BindingResource::Buffer(
                                self.h(BLUR_UNIFORM_BUFFER),
                                blur_uniform_offset(flight, tile, true),
                                u64::from(BLUR_UNIFORM_STRIDE),
                            ),
                        },
                        Binding {
                            binding: 1,
                            resource: BindingResource::Texture(self.h(BLUR_VIEW_B)),
                        },
                        Binding {
                            binding: 2,
                            resource: BindingResource::Texture(self.h(BLUR_VIEW_A)),
                        },
                        Binding {
                            binding: 3,
                            resource: BindingResource::Texture(self.h(0)),
                        },
                    ],
                ));
            }
        }
    }

    /// Make pipeline `i` for `target_format`.
    pub fn create_pipeline(self, frame: &mut Frame, i: u32, target_format: Format) {
        let component = |src, dst, operation| BlendComponent {
            src,
            dst,
            operation,
        };
        if i == GLYPH_ALPHA_PIPELINE || i == GLYPH_COLOR_PIPELINE {
            let vertex = append(frame, b"vs_glyph");
            let entry = if i == GLYPH_ALPHA_PIPELINE {
                "fs_glyph_alpha"
            } else {
                "fs_glyph_color"
            };
            let fragment = append(frame, entry.as_bytes());
            frame.commands.push(Command::CreateRenderPipeline(
                self.h(i),
                PipelineDesc {
                    layout: self.h(GLYPH_PL),
                    shader: self.h(GLYPH_SHADER),
                    vertex_entry: vertex,
                    fragment_entry: Some(fragment),
                    vertices: vec![vertex_layout()],
                    targets: vec![ColorTarget {
                        format: target_format,
                        blend: Some(BlendState {
                            color: component(One, OneMinusSrcAlpha, Add),
                            alpha: component(One, OneMinusSrcAlpha, Add),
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
            ));
            return;
        }
        if i == BLUR_H_PIPELINE || i == BLUR_V_PIPELINE || i == BLUR_V_MASKED_PIPELINE {
            let vertex = append(frame, b"vs_blur");
            let (entry, layout) = if i == BLUR_H_PIPELINE {
                ("fs_blur_h", BLUR_PL)
            } else if i == BLUR_V_PIPELINE {
                ("fs_blur_v", BLUR_MASKED_PL)
            } else {
                ("fs_blur_v_masked", BLUR_MASKED_PL)
            };
            let fragment = append(frame, entry.as_bytes());
            frame.commands.push(Command::CreateRenderPipeline(
                self.h(i),
                PipelineDesc {
                    layout: self.h(layout),
                    shader: self.h(BLUR_SHADER),
                    vertex_entry: vertex,
                    fragment_entry: Some(fragment),
                    vertices: vec![],
                    targets: vec![ColorTarget {
                        format: target_format,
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
            ));
            return;
        }

        let vertex = append(frame, b"vs_main");
        // A destination-reading entry's module and layout are the scratch's.
        let (entry, layout, blend) = match i.checked_sub(BLENDS.len() as u32) {
            None => ("fs_main", 0, BLENDS[i as usize]),
            Some(e) if e < 14 => (
                ENTRIES[e as usize],
                SCRATCH_PL,
                ((One, Zero, Add), (One, Zero, Add)),
            ),
            Some(e) => (
                ENTRIES[e as usize],
                SCRATCH_PL,
                ((One, One, Add), (One, One, Add)),
            ),
        };
        let fragment = append(frame, entry.as_bytes());
        let ((cs, cd, co), (as_, ad, ao)) = blend;
        frame.commands.push(Command::CreateRenderPipeline(
            self.h(i),
            PipelineDesc {
                layout: self.h(layout),
                shader: self.h(layout),
                vertex_entry: vertex,
                fragment_entry: Some(fragment),
                vertices: vec![vertex_layout()],
                targets: vec![ColorTarget {
                    format: target_format,
                    blend: Some(BlendState {
                        color: component(cs, cd, co),
                        alpha: component(as_, ad, ao),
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
        ));
    }

    /// Destroy what `setup` made, any opt-in subsystems (`scratch`, `glyph`, `blur`),
    /// and the pipelines in `pipelines`, a bit each.
    pub fn destroy(self, pipelines: u64, scratch: bool, glyph: bool, blur: bool) -> Frame {
        let mut commands = vec![];
        for i in (0..PIPELINES).filter(|i| pipelines & (1u64 << i) != 0) {
            commands.push(Command::Destroy(Kind::RenderPipeline, self.h(i)))
        }
        if blur {
            commands.push(Command::Destroy(
                Kind::PipelineLayout,
                self.h(BLUR_MASKED_PL),
            ));
            commands.push(Command::Destroy(Kind::PipelineLayout, self.h(BLUR_PL)));
            for flight in 0..2 {
                for tile in 0..BLUR_MAX_TILES_PER_SUBMISSION as u32 {
                    commands.push(Command::Destroy(
                        Kind::BindGroup,
                        self.h(blur_group_offset(flight, tile, false)),
                    ));
                    commands.push(Command::Destroy(
                        Kind::BindGroup,
                        self.h(blur_group_offset(flight, tile, true)),
                    ));
                }
            }
            commands.extend([
                Command::Destroy(Kind::BindGroupLayout, self.h(BLUR_MASKED_BGL)),
                Command::Destroy(Kind::BindGroupLayout, self.h(BLUR_BGL)),
                Command::Destroy(Kind::Buffer, self.h(BLUR_UNIFORM_BUFFER)),
                Command::Destroy(Kind::TextureView, self.h(BLUR_VIEW_A)),
                Command::Destroy(Kind::TextureView, self.h(BLUR_VIEW_B)),
                Command::Destroy(Kind::Texture, self.h(BLUR_STRIPE_HALO)),
                Command::Destroy(Kind::Texture, self.h(BLUR_COL_HALO)),
                Command::Destroy(Kind::Texture, self.h(BLUR_ROW_HALO)),
                Command::Destroy(Kind::Texture, self.h(BLUR_TEX_A)),
                Command::Destroy(Kind::Texture, self.h(BLUR_TEX_B)),
                Command::Destroy(Kind::ShaderModule, self.h(BLUR_SHADER)),
            ]);
        }
        if glyph {
            commands.extend([
                Command::Destroy(Kind::PipelineLayout, self.h(GLYPH_PL)),
                Command::Destroy(Kind::BindGroup, self.h(GLYPH_GROUP_BASE)),
                Command::Destroy(Kind::BindGroup, self.h(GLYPH_GROUP_BASE + 1)),
                Command::Destroy(Kind::BindGroupLayout, self.h(GLYPH_BGL)),
                Command::Destroy(Kind::TextureView, self.h(GLYPH_ALPHA_VIEW)),
                Command::Destroy(Kind::TextureView, self.h(GLYPH_COLOR_VIEW)),
                Command::Destroy(Kind::Texture, self.h(GLYPH_ALPHA_TEXTURE)),
                Command::Destroy(Kind::Texture, self.h(GLYPH_COLOR_TEXTURE)),
                Command::Destroy(Kind::ShaderModule, self.h(GLYPH_SHADER)),
            ]);
        }
        if scratch {
            commands.extend([
                Command::Destroy(Kind::PipelineLayout, self.h(SCRATCH_PL)),
                Command::Destroy(Kind::BindGroup, self.h(SCRATCH_GROUP)),
                Command::Destroy(Kind::BindGroupLayout, self.h(SCRATCH_BGL)),
                Command::Destroy(Kind::TextureView, self.h(SCRATCH_VIEW)),
                Command::Destroy(Kind::Texture, self.h(SCRATCH_TEXTURE)),
                Command::Destroy(Kind::ShaderModule, self.h(SCRATCH_SHADER)),
            ]);
        }
        for (kind, count) in [
            (Kind::BindGroup, 2),
            (Kind::PipelineLayout, 1),
            (Kind::BindGroupLayout, 1),
            (Kind::ShaderModule, 1),
            (Kind::TextureView, 1),
            (Kind::Texture, 2),
            (Kind::Buffer, 2),
        ] {
            for i in 0..count {
                commands.push(Command::Destroy(kind, self.h(i)))
            }
        }
        Frame {
            commands,
            bytes: vec![],
        }
    }
}

pub(crate) fn append(frame: &mut Frame, b: &[u8]) -> ByteRange {
    let offset = frame.bytes.len() as u32;
    frame.bytes.extend_from_slice(b);
    ByteRange {
        offset,
        length: b.len() as u32,
    }
}
