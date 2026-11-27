use crate::vertex_layout;
use exact_gpu_device::*;
pub(crate) const MIB: u32 = 1 << 20;
#[derive(Clone, Copy)]
pub(crate) struct Resources {
    pub base: u32,
    pub generation: u32,
}
impl Resources {
    pub fn h<K>(self, offset: u32) -> Handle<K> {
        Handle::new(self.base + offset, self.generation)
    }
    pub fn setup(self, frame: &mut Frame, key: ShaderKey, dim: u32) {
        let vertex = append(frame, b"vs_main");
        let fragment = append(frame, b"fs_main");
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
        for (i, (src, dst)) in [
            (BlendFactor::One, BlendFactor::OneMinusSrcAlpha),
            (BlendFactor::Zero, BlendFactor::OneMinusSrcAlpha),
            (BlendFactor::One, BlendFactor::One),
        ]
        .into_iter()
        .enumerate()
        {
            let blend = BlendComponent {
                src,
                dst,
                operation: BlendOp::Add,
            };
            cmds.push(Command::CreateRenderPipeline(
                self.h(i as u32),
                PipelineDesc {
                    layout: self.h(0),
                    shader: self.h(0),
                    vertex_entry: vertex,
                    fragment_entry: Some(fragment),
                    vertices: vec![vertex_layout()],
                    targets: vec![ColorTarget {
                        format: Format::Bgra8Unorm,
                        blend: Some(BlendState {
                            color: blend.clone(),
                            alpha: blend,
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
    }
    pub fn destroy(self) -> Frame {
        let mut commands = vec![];
        for (kind, count) in [
            (Kind::RenderPipeline, 3),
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
