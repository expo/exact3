use crate::{
    destination::{ENTRIES, SCRATCH},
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
/// Every pipeline's handle: the blends, then one a destination-reading entry.
pub(crate) const PIPELINES: u32 = BLENDS.len() as u32 + ENTRIES.len() as u32;
/// The scratch texture, view, layout, group and pipeline layout's handles.
pub(crate) const SCRATCH_TEXTURE: u32 = 2;
pub(crate) const SCRATCH_GROUP: u32 = 2;
/// The pipeline that draws blend `i`: the first with the same blend; a
/// destination-reading entry's is its own.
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
        #[cfg(target_arch = "wasm32")]
        let source = append(frame, crate::PAINTER_WGSL.as_bytes());
        let cmds = &mut frame.commands;
        #[cfg(target_arch = "wasm32")]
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
    pub fn create_scratch(self, frame: &mut Frame, key: ShaderKey) {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = key;
            let source = append(frame, crate::DESTINATION_WGSL.as_bytes());
            frame.commands.push(Command::CreateShaderModule(
                self.h(1),
                source,
                Capabilities::default(),
            ));
        }
        #[cfg(not(target_arch = "wasm32"))]
        frame.commands.push(Command::CreateBakedShaderModule(
            self.h(1),
            key,
            Capabilities::default(),
        ));
        frame.commands.extend([
            Command::CreateTexture(
                self.h(SCRATCH_TEXTURE),
                TextureDesc {
                    size: Size {
                        width: SCRATCH,
                        height: SCRATCH,
                    },
                    format: Format::Bgra8Unorm,
                    usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::CreateTextureView(self.h(1), self.h(SCRATCH_TEXTURE)),
            Command::CreateBindGroupLayout(
                self.h(1),
                vec![BindingLayout {
                    binding: 0,
                    visibility: Stages::Fragment,
                    kind: BindingKind::Texture,
                }],
            ),
            Command::CreateBindGroup(
                self.h(SCRATCH_GROUP),
                self.h(1),
                vec![Binding {
                    binding: 0,
                    resource: BindingResource::Texture(self.h(1)),
                }],
            ),
            Command::CreatePipelineLayout(self.h(1), vec![self.h(0), self.h(1)]),
        ]);
    }
    /// Make pipeline `i`, for blend `i` and every blend equal to it; past the
    /// blends, a destination-reading entry, which replaces the destination
    /// with its result, or adds an unbounded operator's term to it.
    pub fn create_pipeline(self, frame: &mut Frame, i: u32) {
        let vertex = append(frame, b"vs_main");
        // A destination-reading entry's module and layout are the scratch's.
        let (entry, layout, blend) = match i.checked_sub(BLENDS.len() as u32) {
            None => ("fs_main", 0, BLENDS[i as usize]),
            Some(e) if e < 14 => (ENTRIES[e as usize], 1, ((One, Zero, Add), (One, Zero, Add))),
            Some(e) => (ENTRIES[e as usize], 1, ((One, One, Add), (One, One, Add))),
        };
        let fragment = append(frame, entry.as_bytes());
        let ((cs, cd, co), (as_, ad, ao)) = blend;
        let component = |src, dst, operation| BlendComponent {
            src,
            dst,
            operation,
        };
        frame.commands.push(Command::CreateRenderPipeline(
            self.h(i),
            PipelineDesc {
                layout: self.h(layout),
                shader: self.h(layout),
                vertex_entry: vertex,
                fragment_entry: Some(fragment),
                vertices: vec![vertex_layout()],
                targets: vec![ColorTarget {
                    format: Format::Bgra8Unorm,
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
    /// Destroy what `setup` made, the scratch if `scratch`, and the
    /// pipelines in `pipelines`, a bit each.
    pub fn destroy(self, pipelines: u32, scratch: bool) -> Frame {
        let mut commands = vec![];
        for i in (0..PIPELINES).filter(|i| pipelines & 1 << i != 0) {
            commands.push(Command::Destroy(Kind::RenderPipeline, self.h(i)))
        }
        if scratch {
            commands.extend([
                Command::Destroy(Kind::PipelineLayout, self.h(1)),
                Command::Destroy(Kind::BindGroup, self.h(SCRATCH_GROUP)),
                Command::Destroy(Kind::BindGroupLayout, self.h(1)),
                Command::Destroy(Kind::TextureView, self.h(1)),
                Command::Destroy(Kind::Texture, self.h(SCRATCH_TEXTURE)),
                Command::Destroy(Kind::ShaderModule, self.h(1)),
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
