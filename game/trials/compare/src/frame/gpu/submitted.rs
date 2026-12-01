//! Follows the indexed draw through group zero as the core vertex shader does.
//! Only diagnostic processes retain submitted writes across frames.
use crate::frame::paired::{pose, snapshot, triangle, word};
use exact_gpu_device::{
    Binding, BindingResource, Command, Cull, Format, Frame, FrontFace, IndexFormat, Store,
    TextureUsage,
};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Inputs {
    buffers: HashMap<u32, Vec<u8>>,
    groups: HashMap<u32, Vec<Binding>>,
    pipelines: HashMap<u32, (usize, Cull, FrontFace)>,
    lit: bool,
    views: HashMap<u32, u32>,
    pub depth: Option<u32>,
}

impl Inputs {
    pub fn new(lit: bool) -> Self {
        Self {
            lit,
            ..Self::default()
        }
    }

    /// Preserve the lit cube pass's depth at the one coverage tick, where lit
    /// fragments can quantize to exactly the same colour as the sky.
    pub fn prepare_coverage(&mut self, tick: u64, frame: &mut Frame) {
        if !self.lit || tick > 100 {
            return;
        }
        let mut pass_depth = None;
        for command in &mut frame.commands {
            match command {
                Command::CreateTexture(_, desc) if desc.format == Format::Depth32Float => {
                    desc.usage = desc.usage | TextureUsage::COPY_SRC;
                }
                Command::CreateTextureView(view, tex) => {
                    self.views.insert(view.index, tex.index);
                }
                Command::BeginRenderPass(pass) if tick == 100 => {
                    pass_depth = pass.depth.as_mut().map(|d| {
                        d.store = Store::Store;
                        self.views[&d.view.index]
                    });
                }
                Command::DrawIndexed(..) if tick == 100 => {
                    self.depth = Some(pass_depth.expect("cube pass has a depth attachment"));
                }
                _ => {}
            }
        }
    }

    fn binding(&self, group: u32, at: u32) -> &[u8] {
        let binding = self.groups[&group]
            .iter()
            .find(|b| b.binding == at)
            .unwrap();
        let BindingResource::Buffer(handle, offset, size) = binding.resource else {
            panic!("cube shader binding {at} must be a buffer")
        };
        &self.buffers[&handle.index][offset as usize..(offset + size) as usize]
    }

    pub fn observe(&mut self, tick: u64, frame: &Frame) {
        let mut core = None;
        let mut own = None;
        let mut pipeline = None;
        let mut vertex = None;
        let mut index = None;
        let mut geometry = None;
        for command in &frame.commands {
            match command {
                Command::CreateBuffer(h, desc) => {
                    self.buffers.insert(h.index, vec![0; desc.size as usize]);
                }
                Command::WriteBuffer {
                    buffer,
                    offset,
                    bytes,
                } => {
                    let n = bytes.length as usize;
                    let src = bytes.offset as usize;
                    self.buffers.get_mut(&buffer.index).unwrap()[*offset as usize..][..n]
                        .copy_from_slice(&frame.bytes[src..src + n]);
                }
                Command::CreateBindGroup(h, _, bindings) => {
                    self.groups.insert(h.index, bindings.clone());
                }
                Command::CreateRenderPipeline(h, desc) => {
                    let stride = desc.vertices.first().map_or(0, |v| v.stride as usize);
                    self.pipelines
                        .insert(h.index, (stride, desc.cull, desc.front));
                }
                Command::SetBindGroup(0, h) => core = Some(h.index),
                Command::SetBindGroup(1, h) => own = Some(h.index),
                Command::SetPipeline(h) => pipeline = Some(h.index),
                Command::SetVertexBuffer(0, h, offset, _) => {
                    vertex = Some((h.index, *offset as usize))
                }
                Command::SetIndexBuffer(h, IndexFormat::Uint32, offset, _) => {
                    index = Some((h.index, *offset as usize))
                }
                Command::DrawIndexed(indices, base, instances) if snapshot(tick) => {
                    let core = core.unwrap();
                    let poses = self.binding(core, 2);
                    let records = self.binding(core, 3);
                    let order = self.binding(core, 4);
                    for i in instances.start..instances.end {
                        let record = word(order, i as usize) as usize * 5;
                        let slot = word(records, record);
                        assert!(slot < 0x80000000, "each cube uses its entity pose");
                        if !self.lit {
                            let material = self.binding(own.unwrap(), 0);
                            let start = word(records, record + 1) as usize * 12;
                            let part: [f32; 10] = [0, 1, 2, 4, 5, 6, 7, 8, 9, 10]
                                .map(|k| f32::from_bits(word(material, start + k)));
                            assert_eq!(
                                part,
                                [0., 0., 0., 0., 0., 0., 1., 1., 1., 1.],
                                "the mesh part adds no transform"
                            );
                        }
                        pose(
                            tick,
                            slot,
                            std::array::from_fn(|k| {
                                f32::from_bits(word(poses, slot as usize * 10 + k))
                            }),
                        );
                    }
                    let key = (
                        vertex.unwrap(),
                        index.unwrap(),
                        pipeline.unwrap(),
                        indices.start,
                        indices.end,
                        *base,
                    );
                    if let Some(previous) = geometry {
                        assert_eq!(previous, key, "every cube span uses the same indexed mesh");
                        continue;
                    }
                    geometry = Some(key);
                    let ((v, vo), (ix, io), pipeline, first, end, base) = key;
                    let (stride, cull, front) = &self.pipelines[&pipeline];
                    assert_eq!(front, &FrontFace::Ccw);
                    assert_eq!(cull, if self.lit { &Cull::Back } else { &Cull::None });
                    for i in (first..end).step_by(3) {
                        triangle(
                            tick,
                            std::array::from_fn(|k| {
                                let idx = word(&self.buffers[&ix], io / 4 + i as usize + k);
                                let offset = vo
                                    + usize::try_from(i64::from(base) + i64::from(idx)).unwrap()
                                        * stride;
                                std::array::from_fn(|axis| {
                                    f32::from_bits(word(&self.buffers[&v], offset / 4 + axis))
                                })
                            }),
                        );
                    }
                }
                _ => {}
            }
        }
    }
}
