//! Zero-`first_instance` fallback for GPUs that do not grant
//! `Capabilities::BASE_INSTANCE` (such as Xcode's iOS Simulator Apple1/Apple2
//! Metal device, LLP 1221.000 D4.2).
//!
//! When disabled (every physical Apple GPU, Vulkan, and WebGPU device), this
//! module does zero work and emits zero commands. When enabled, each nonzero
//! instance span `(start, end)` is copied to a 256-byte-aligned slice of a
//! scratch `exact_order` buffer before the render passes begin and bound as
//! group 0 for that span so every draw uses `first_instance = 0`.

use crate::frame::{whole, Plan, Writer};
use crate::poses;
use crate::records;
use crate::renderer::Slot;
use exact_gpu_device::{
    BindGroup, Binding, BindingResource, Buffer, BufferUsage, Command, Handle, Kind,
};

const ALIGN: usize = 256;

#[derive(Default)]
pub(crate) struct ZeroBase {
    pub(crate) enabled: bool,
    scratch: Option<(Handle<Buffer>, u64)>,
    groups: Vec<((usize, u32, u32), Handle<BindGroup>)>,
}

impl ZeroBase {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            scratch: None,
            groups: Vec::new(),
        }
    }

    pub(crate) fn find(&self, producer: usize, start: u32, end: u32) -> Option<Handle<BindGroup>> {
        if !self.enabled {
            return None;
        }
        self.groups
            .iter()
            .find(|((p, s, e), _)| *p == producer && *s == start && *e == end)
            .map(|(_, g)| *g)
    }

    pub(crate) fn release_groups(&mut self, w: &mut Writer) {
        for (_, group) in self.groups.drain(..) {
            w.destroy(Kind::BindGroup, group);
        }
    }
}

impl super::Gpu {
    /// Copies nonzero-start instance spans into 256-byte-aligned scratch
    /// slices of `exact_order` and builds temporary group-0 bind groups before
    /// the frame's render passes begin.
    pub(crate) fn prepare_zero_base(
        &mut self,
        w: &mut Writer,
        slots: &[Slot],
        planned: &[Vec<Plan>],
        now: usize,
    ) {
        self.zero_base.release_groups(w);
        if !self.zero_base.enabled {
            return;
        }
        let mut needed: Vec<(usize, u32, u32)> = Vec::new();
        for pass in planned {
            for plan in pass {
                for batch in &plan.batches {
                    for &(start, end) in &batch.spans {
                        if start > 0 && start < end {
                            let key = (plan.producer, start, end);
                            if !needed.contains(&key) {
                                needed.push(key);
                            }
                        }
                    }
                }
            }
        }
        if needed.is_empty() {
            return;
        }
        let mut data: Vec<u8> = Vec::new();
        let mut ranges: Vec<((usize, u32, u32), u64, u64)> = Vec::with_capacity(needed.len());
        for (producer, start, end) in needed {
            let offset = (data.len() + (ALIGN - 1)) & !(ALIGN - 1);
            data.resize(offset, 0);
            let bytes = slots[producer].store.order.bytes(start, end);
            data.extend_from_slice(bytes);
            ranges.push(((producer, start, end), offset as u64, bytes.len() as u64));
        }
        let want_bytes = (data.len().max(ALIGN)).next_power_of_two() as u64;
        let scratch = match self.zero_base.scratch {
            Some((buf, cap)) if cap >= want_bytes => buf,
            old => {
                if let Some((buf, _)) = old {
                    w.destroy(Kind::Buffer, buf);
                }
                let buf = self.buffer(w, want_bytes, BufferUsage::STORAGE);
                self.zero_base.scratch = Some((buf, want_bytes));
                buf
            }
        };
        w.write(scratch, 0, &data);
        let (layout, globals, pose, pose_bytes) = {
            let base = self.base.as_ref().expect("prepared");
            let pose = base.pose.expect("prepared");
            let pose_bytes = (base.capacity.0 + base.capacity.1) as u64 * poses::POSE_BYTES as u64;
            (base.layout, base.globals, pose, pose_bytes)
        };
        for (key, offset, len) in ranges {
            let b0 = self.made[key.0].buffers[0].expect("prepared");
            let records_bytes = records::RECORD_BYTES as u64 * b0.1 as u64;
            let group = self.handle();
            let entries = vec![
                whole(0, globals, self.globals_bytes),
                whole(1, pose[now ^ 1], pose_bytes),
                whole(2, pose[now], pose_bytes),
                whole(3, b0.0, records_bytes),
                Binding {
                    binding: 4,
                    resource: BindingResource::Buffer(scratch, offset, len),
                },
            ];
            w.push(Command::CreateBindGroup(group, layout, entries));
            self.zero_base.groups.push((key, group));
        }
    }
}
