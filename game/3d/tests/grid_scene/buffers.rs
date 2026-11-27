//! The device's storage after applying every command, including partial writes.
use exact_gpu_device::{BindingResource, Buffer, Command, Frame, Handle};
#[derive(Clone, Default)]
pub struct Storage {
    rows: Vec<(Handle<Buffer>, Vec<u8>)>,
    pub bound: Vec<(u32, Handle<Buffer>)>,
}
impl Storage {
    pub fn apply(&mut self, frame: &Frame) {
        for c in &frame.commands {
            match c {
                Command::CreateBuffer(h, d) => self.rows.push((*h, vec![0; d.size as usize])),
                Command::CreateBindGroup(_, _, bindings) => {
                    if bindings.iter().any(|b| b.binding == 10) {
                        self.bound = bindings
                            .iter()
                            .filter_map(|b| match b.resource {
                                BindingResource::Buffer(h, _, _) if b.binding >= 10 => {
                                    Some((b.binding, h))
                                }
                                _ => None,
                            })
                            .collect();
                    }
                }
                Command::WriteBuffer {
                    buffer,
                    offset,
                    bytes,
                } => {
                    let data = &mut self
                        .rows
                        .iter_mut()
                        .find(|r| r.0 == *buffer)
                        .expect("created buffer")
                        .1;
                    data[*offset as usize..*offset as usize + bytes.length as usize]
                        .copy_from_slice(
                            &frame.bytes
                                [bytes.offset as usize..(bytes.offset + bytes.length) as usize],
                        );
                }
                _ => {}
            }
        }
    }
    pub fn get(&self, binding: u32) -> &[u8] {
        let h = self
            .bound
            .iter()
            .find(|r| r.0 == binding)
            .expect("bound storage")
            .1;
        &self
            .rows
            .iter()
            .find(|r| r.0 == h)
            .expect("created storage")
            .1
    }
}
