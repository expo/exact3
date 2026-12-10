//! What a device holds, by Metal's own accounting: each resource's
//! `allocatedSize` and the device's `currentAllocatedSize`. Development only.
use super::*;

/// Bytes a device holds, by kind. Pipelines, libraries, queues and events
/// have no size of their own; they are in `device` and in no other field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetalMemory {
    /// `currentAllocatedSize`: everything allocated on the device.
    pub device: u64,
    /// Live application textures (a view shares its texture's storage).
    pub textures: u64,
    /// Live application buffers.
    pub buffers: u64,
    /// Upload chunks the belt keeps idle for reuse.
    pub belt_idle: u64,
    /// Upload chunks and readback buffers submissions in flight hold.
    pub in_flight: u64,
    /// Destroyed objects awaiting the completion they wait on.
    pub retired: u64,
    /// Present snapshots of attached surfaces.
    pub snapshots: u64,
    /// The zero buffer textures are cleared from.
    pub zeros: u64,
}

pub(super) fn size<T: MTLResource + ?Sized>(r: &ProtocolObject<T>) -> u64
where
    ProtocolObject<T>: MTLResource,
{
    MTLResource::allocatedSize(r) as u64
}

fn object(o: &Object) -> (u64, u64) {
    match o {
        Object::Buffer(b) => (0, size(&**b)),
        Object::Texture(t) => (size(&*t.raw), 0),
        _ => (0, 0),
    }
}

impl MetalDevice {
    /// Read what this device holds now (development builds).
    pub fn memory(&self) -> MetalMemory {
        let (mut textures, mut buffers) = (0, 0);
        for o in self.resources.values() {
            let (t, b) = object(o);
            textures += t;
            buffers += b;
        }
        MetalMemory {
            device: self.raw.currentAllocatedSize() as u64,
            textures,
            buffers,
            belt_idle: self.belt.idle_bytes() + self.indirect.idle_bytes(),
            in_flight: self.flight.iter().map(|f| f.transfers.held_bytes()).sum(),
            retired: self
                .retired
                .iter()
                .map(|(_, o)| object(o).0 + object(o).1)
                .sum(),
            snapshots: self
                .layers
                .values()
                .filter_map(|l| l.snapshot.as_deref())
                .map(size)
                .sum(),
            zeros: size(&*self.zeros),
        }
    }
}
