//! Submission-local changes to the image and buffer access records (LLP 1187 D2).
use crate::{Counters, ffi, resources::Texture};
use ash::vk;
use exact_gpu_device::{Stages, TextureUsage};
use std::collections::BTreeMap;

pub(super) type Stage = vk::PipelineStageFlags2;
pub(super) type Access = vk::AccessFlags2;
pub(super) type Layout = vk::ImageLayout;
type Subresource = (u32, u32, u32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Scope(pub Stage, pub Access);

/// The stages an access record distinguishes. Visibility is kept per stage, so a barrier that
/// reached one (stage, access) pair is never taken to cover another.
const STAGES: [Stage; 11] = [
    Stage::VERTEX_ATTRIBUTE_INPUT,
    Stage::INDEX_INPUT,
    Stage::DRAW_INDIRECT,
    Stage::VERTEX_SHADER,
    Stage::FRAGMENT_SHADER,
    Stage::COMPUTE_SHADER,
    Stage::EARLY_FRAGMENT_TESTS,
    Stage::LATE_FRAGMENT_TESTS,
    Stage::COLOR_ATTACHMENT_OUTPUT,
    Stage::ALL_TRANSFER,
    Stage::HOST,
];

/// One subresource or buffer: its layout, its last write, the stages that read it since that
/// write, and what has been made visible to each stage since the last write or transition.
#[derive(Clone, Copy, Debug, Default)]
struct State {
    layout: Layout,
    write: Scope,
    available: bool,
    reads: Stage,
    visible: [Access; STAGES.len()],
    undefined: bool,
}

impl State {
    fn covers(&self, scope: Scope) -> bool {
        let mut stages = scope.0;
        for (i, stage) in STAGES.iter().enumerate() {
            if scope.0.contains(*stage) {
                stages &= !*stage;
                if !self.visible[i].contains(scope.1) {
                    return false;
                }
            }
        }
        debug_assert!(stages.is_empty(), "untracked stage {stages:?}");
        true
    }

    fn reveal(&mut self, scope: Scope) {
        for (i, stage) in STAGES.iter().enumerate() {
            if scope.0.contains(*stage) {
                self.visible[i] |= scope.1;
            }
        }
    }

    /// Records one access and returns the barrier it needs: the old layout and source scope.
    /// A write waits for the last write and every read since; a read waits for the last write
    /// unless that write is already visible to the read's own stage and access.
    fn enter(&mut self, layout: Layout, scope: Scope, write: bool) -> Option<(Layout, Scope)> {
        let old = self.layout;
        let transition = old != layout;
        if !write && !transition && self.covers(scope) {
            self.reads |= scope.0;
            return None;
        }
        // A layout transition made the write available in an earlier barrier call; until then
        // each barrier names it, since barriers in one call are not ordered with each other.
        let source = Scope(
            self.write.0 | self.reads,
            if self.available {
                Access::NONE
            } else {
                self.write.1
            },
        );
        self.layout = layout;
        if write {
            self.write = scope;
            self.available = false;
            self.reads = Stage::NONE;
            self.visible = Default::default();
        } else {
            if transition {
                self.visible = Default::default();
                self.available = true;
            }
            self.reads |= scope.0;
            self.reveal(scope);
        }
        (transition || source != Scope::default()).then_some((old, source))
    }
}

#[derive(Default)]
pub(super) struct Hazards {
    images: BTreeMap<Subresource, State>,
    swap_images: BTreeMap<(u32, u32), State>,
    buffers: BTreeMap<u32, State>,
}

impl Hazards {
    pub fn commit(&mut self, later: Self) {
        self.images.extend(later.images);
        self.swap_images.extend(later.swap_images);
        self.buffers.extend(later.buffers);
    }

    pub fn remove_image(&mut self, index: u32, texture: &Texture) {
        let all = texture.range(0, texture.levels, 0, texture.desc.layers.max(1));
        for (mip, layer) in subresources(all) {
            self.images.remove(&(index, mip, layer));
        }
    }

    pub fn remove_surface(&mut self, id: u32) {
        self.swap_images.retain(|(surface, _), _| *surface != id);
    }

    pub fn remove_buffer(&mut self, index: u32) {
        self.buffers.remove(&index);
    }
}

pub(super) struct Accesses<'a> {
    old: &'a Hazards,
    pub changes: Hazards,
    images: Vec<vk::ImageMemoryBarrier2<'static>>,
    buffers: Vec<vk::BufferMemoryBarrier2<'static>>,
}

fn subresources(range: vk::ImageSubresourceRange) -> impl Iterator<Item = (u32, u32)> {
    let layers = range.base_array_layer..range.base_array_layer + range.layer_count;
    (range.base_mip_level..range.base_mip_level + range.level_count)
        .flat_map(move |mip| layers.clone().map(move |layer| (mip, layer)))
}

impl<'a> Accesses<'a> {
    pub fn new(old: &'a Hazards) -> Self {
        Self {
            old,
            changes: Hazards::default(),
            images: vec![],
            buffers: vec![],
        }
    }

    fn state(&mut self, key: Subresource) -> &mut State {
        entry(&self.old.images, &mut self.changes.images, key)
    }

    pub fn initialize_transient_image(&mut self, id: u32, texture: &Texture) {
        let range = texture.range(0, texture.levels, 0, texture.desc.layers.max(1));
        for (mip, layer) in subresources(range) {
            self.changes
                .images
                .insert((id, mip, layer), State::default());
        }
    }

    pub fn initialize_image(&mut self, id: u32, texture: &Texture, scope: Scope) {
        let range = texture.range(0, texture.levels, 0, texture.desc.layers.max(1));
        for (mip, layer) in subresources(range) {
            self.changes
                .images
                .insert((id, mip, layer), State::default());
        }
        self.image(
            id,
            texture,
            range,
            Layout::TRANSFER_DST_OPTIMAL,
            scope,
            true,
        );
    }

    pub fn swap_image(
        &mut self,
        surface: u32,
        picture: &crate::present::Picture,
        layout: Layout,
        scope: Scope,
        write: bool,
    ) {
        let state = entry(
            &self.old.swap_images,
            &mut self.changes.swap_images,
            (surface, picture.index),
        );
        if let Some((old, source)) = state.enter(layout, scope, write) {
            let range = vk::ImageSubresourceRange::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .level_count(1)
                .layer_count(1);
            // The transition out of WSI ownership starts in the acquire wait's stage,
            // even on the first use when the tracked layout is undefined.
            let source = if matches!(old, Layout::UNDEFINED | Layout::PRESENT_SRC_KHR) {
                Scope(Stage::ALL_TRANSFER, Access::NONE)
            } else {
                source
            };
            self.image_barrier(picture.image, range, old, layout, source, scope);
        }
    }

    fn image_barrier(
        &mut self,
        image: vk::Image,
        range: vk::ImageSubresourceRange,
        old: Layout,
        next: Layout,
        source: Scope,
        destination: Scope,
    ) {
        self.images.push(
            vk::ImageMemoryBarrier2::default()
                .image(image)
                .subresource_range(range)
                .old_layout(old)
                .new_layout(next)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .src_stage_mask(source.0)
                .src_access_mask(source.1)
                .dst_stage_mask(destination.0)
                .dst_access_mask(destination.1),
        );
    }

    pub fn image(
        &mut self,
        id: u32,
        texture: &Texture,
        range: vk::ImageSubresourceRange,
        layout: Layout,
        scope: Scope,
        write: bool,
    ) {
        for (mip, layer) in subresources(range) {
            if let Some((old, source)) = self.state((id, mip, layer)).enter(layout, scope, write) {
                let one = texture.range(mip, 1, layer, 1);
                self.image_barrier(texture.raw.raw(), one, old, layout, source, scope);
            }
        }
    }

    /// Zeroes each subresource of `range` whose contents a discarding store left undefined,
    /// before an access that reads them, as the reference does.
    pub fn define(
        &mut self,
        encoder: &ffi::Encoder,
        count: &mut Counters,
        id: u32,
        texture: &Texture,
        range: vk::ImageSubresourceRange,
    ) {
        if texture.desc.usage.contains(TextureUsage::TRANSIENT) {
            return;
        }
        for (mip, layer) in subresources(range) {
            #[cfg(test)]
            if encoder.cx.trace.borrow().seed == crate::trace::Seed::KeepDiscarded {
                continue;
            }
            if self.state((id, mip, layer)).undefined {
                let one = texture.range(mip, 1, layer, 1);
                self.image(
                    id,
                    texture,
                    one,
                    Layout::TRANSFER_DST_OPTIMAL,
                    TRANSFER_WRITE,
                    true,
                );
                self.flush(encoder, count);
                encoder.zero_image(texture.raw.allocated(), one);
                self.state((id, mip, layer)).undefined = false;
            }
        }
    }

    /// Records whether a pass's store left the attachment's mip level defined.
    pub fn stored(&mut self, id: u32, texture: &Texture, mip: u32, kept: bool) {
        if texture.desc.usage.contains(TextureUsage::TRANSIENT) {
            return;
        }
        for (mip, layer) in subresources(texture.range(mip, 1, 0, 1)) {
            self.state((id, mip, layer)).undefined = !kept;
        }
    }

    pub fn buffer(&mut self, id: u32, buffer: &ffi::Buffer, scope: Scope, write: bool) {
        let state = entry(&self.old.buffers, &mut self.changes.buffers, id);
        if let Some((_, source)) = state.enter(Layout::UNDEFINED, scope, write) {
            self.buffers.push(buffer_barrier(buffer, source, scope));
        }
    }

    /// Makes transfer writes to the staging chunks visible to host reads before completion.
    pub fn host_reads<'b>(&mut self, chunks: impl IntoIterator<Item = &'b ffi::Buffer>) {
        for buffer in chunks {
            self.buffers
                .push(buffer_barrier(buffer, TRANSFER_WRITE, HOST_READ));
        }
    }

    pub fn flush(&mut self, encoder: &ffi::Encoder, count: &mut Counters) {
        if !self.images.is_empty() || !self.buffers.is_empty() {
            count.barrier_calls(encoder.barrier(&self.buffers, &self.images));
            count.image_barriers(self.images.len() as u64);
            count.buffer_barriers(self.buffers.len() as u64);
            self.images.clear();
            self.buffers.clear();
        }
    }
}

/// A record changed in this submission, starting from its committed state.
fn entry<'a, K: Ord + Copy>(
    old: &BTreeMap<K, State>,
    changes: &'a mut BTreeMap<K, State>,
    key: K,
) -> &'a mut State {
    changes
        .entry(key)
        .or_insert_with(|| old.get(&key).copied().unwrap_or_default())
}

pub(super) fn buffer_barrier(
    buffer: &ffi::Buffer,
    source: Scope,
    destination: Scope,
) -> vk::BufferMemoryBarrier2<'static> {
    vk::BufferMemoryBarrier2::default()
        .buffer(buffer.raw())
        .offset(0)
        .size(vk::WHOLE_SIZE)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .src_stage_mask(source.0)
        .src_access_mask(source.1)
        .dst_stage_mask(destination.0)
        .dst_access_mask(destination.1)
}

pub(super) const TRANSFER_WRITE: Scope = Scope(Stage::ALL_TRANSFER, Access::TRANSFER_WRITE);
pub(super) const TRANSFER_READ: Scope = Scope(Stage::ALL_TRANSFER, Access::TRANSFER_READ);
pub(super) const HOST_READ: Scope = Scope(Stage::HOST, Access::HOST_READ);
pub(super) const SHADER_STAGES: Stage =
    Stage::from_raw(Stage::VERTEX_SHADER.as_raw() | Stage::FRAGMENT_SHADER.as_raw());
pub(super) const SAMPLED: Scope = Scope(SHADER_STAGES, Access::SHADER_SAMPLED_READ);
pub(super) const COMPUTE_SAMPLED: Scope = Scope(Stage::COMPUTE_SHADER, Access::SHADER_SAMPLED_READ);
pub(super) const COMPUTE_STORAGE_WRITE: Scope =
    Scope(Stage::COMPUTE_SHADER, Access::SHADER_STORAGE_WRITE);
#[cfg(test)]
pub(super) const COMPUTE_STORAGE_RW: Scope = Scope(
    Stage::COMPUTE_SHADER,
    Access::from_raw(Access::SHADER_STORAGE_READ.as_raw() | Access::SHADER_STORAGE_WRITE.as_raw()),
);

pub(super) fn shader_stages(stages: Stages) -> Stage {
    match stages {
        Stages::Vertex => Stage::VERTEX_SHADER,
        Stages::Fragment => Stage::FRAGMENT_SHADER,
        Stages::VertexFragment => SHADER_STAGES,
        Stages::Compute => Stage::COMPUTE_SHADER,
    }
}
pub(super) const COLOR: Scope = Scope(
    Stage::COLOR_ATTACHMENT_OUTPUT,
    Access::from_raw(
        Access::COLOR_ATTACHMENT_READ.as_raw() | Access::COLOR_ATTACHMENT_WRITE.as_raw(),
    ),
);
pub(super) const DEPTH: Scope = Scope(
    Stage::from_raw(Stage::EARLY_FRAGMENT_TESTS.as_raw() | Stage::LATE_FRAGMENT_TESTS.as_raw()),
    Access::from_raw(
        Access::DEPTH_STENCIL_ATTACHMENT_READ.as_raw()
            | Access::DEPTH_STENCIL_ATTACHMENT_WRITE.as_raw(),
    ),
);

#[cfg(test)]
#[path = "../tests/support/hazard_tests.rs"]
mod tests;
