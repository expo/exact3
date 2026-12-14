//! Optional producer storage, owned by a view and written at its frame.
use super::*;
use crate::poses::{Poses, ViewKey};
use crate::producer::{FrameAt, Registrar};
use crate::records::Store;
use crate::Renderer;
use exact_game_core::math::Pose;
use exact_game_core::{Owner, ViewId};

// A missing writer retires the view before its id can be reused.
pub(crate) type Step = fn(&mut Renderer, Option<&mut Writer>, ViewId, f32) -> bool;
pub(crate) struct Declaration {
    rows: Vec<(u32, u64, Stages)>,
    pub layout: fn(&Declaration, &mut Vec<BindingLayout>) -> Box<Buffers>,
}
pub(crate) struct Buffers {
    rows: Vec<(u32, u64, Stages)>,
    views: Vec<ViewBuffers>,
    pub pick: fn(&Buffers, u32) -> Handle<BindGroup>,
}
struct ViewBuffers {
    view: Option<u32>,
    buffers: Vec<Handle<Buffer>>,
    group: Handle<BindGroup>,
    payload: Handle<Buffer>,
}

impl Registrar<'_> {
    /// Declares a read-only storage buffer at `binding` of the producer group,
    /// distinct for each view. Its zeroed bytes are written by `Producer::frame`.
    /// Refuses binding zero, duplicates, unaligned sizes and web stage overflow.
    pub fn frame_buffer(&mut self, binding: u32, bytes: u64, stage: Stages) {
        let d = self.registered.buffers.get_or_insert_with(|| {
            Box::new(Declaration {
                rows: Vec::new(),
                layout: |d, layout| {
                    layout.extend(d.rows.iter().map(|&(b, _, s)| storage(b, s)));
                    Box::new(Buffers {
                        rows: d.rows.clone(),
                        views: Vec::new(),
                        pick: |b, v| {
                            b.views
                                .iter()
                                .find(|b| b.view == Some(v))
                                .expect("prepared view")
                                .group
                        },
                    })
                },
            })
        });
        let mut counts = [5, 1]; // Core vertex storage and the producer payload.
        for s in d.rows.iter().map(|r| r.2).chain([stage]) {
            counts[0] += usize::from(s != Stages::Fragment);
            counts[1] += usize::from(s != Stages::Vertex);
        }
        if binding == 0
            || bytes == 0
            || !bytes.is_multiple_of(4)
            || d.rows.iter().any(|r| r.0 == binding)
            || counts.into_iter().any(|n| n > 8)
        {
            crate::refusal::frame_buffer();
        }
        d.rows.push((binding, bytes, stage));
        self.registered.admit[2] = Some(|r, registered| {
            let d = registered.buffers.as_ref().expect("declared buffers");
            if d.rows.iter().any(|(b, _, _)| {
                registered.textures.iter().any(|t| t.binding == *b)
                    || registered.arrays.iter().any(|a| a.binding == *b)
                    || registered.samplers.iter().any(|s| s.0 == *b)
                    || registered.pixel.is_some()
            }) {
                crate::refusal::frame_buffer();
            }
            r.frame_step = Some(step);
        });
    }
}

/// The last two uploaded endpoints and their admitted poses for one frame reader.
#[derive(Default)]
pub struct FramePosePair {
    ends: [Option<([u8; crate::poses::POSE_BYTES], Pose)>; 2],
}

impl FramePosePair {
    fn read(&mut self, poses: &Poses, before: Pose, now: Pose) -> (Pose, Pose) {
        let read = |pose, bits| {
            let found = self.ends.iter().flatten().find(|end| end.0 == bits);
            found.map_or_else(|| poses.admit(pose), |end| end.1)
        };
        let a = crate::poses::encode(&before);
        let b = crate::poses::encode(&now);
        let before = read(before, a);
        let now = if a == b { before } else { read(now, b) };
        self.ends = [Some((a, before)), Some((b, now))];
        (before, now)
    }
}

/// A producer's view-local writes and reads of its own records' pose generations.
/// Records made with `Draw::told_pose` subscribe their owner without drawing it.
pub struct FrameData<'a> {
    store: &'a Store,
    poses: &'a Poses,
    rows: &'a [(u32, u64, Stages)],
    buffers: &'a [Handle<Buffer>],
    writer: &'a mut Writer,
    fresh: bool,
    moving: bool,
    now_only: bool,
    #[cfg(debug_assertions)]
    raw: bool,
}
impl FrameData<'_> {
    /// Record count for development excess-work seeds.
    #[cfg(debug_assertions)]
    pub fn records(&self) -> u32 {
        self.store.len(None)
    }

    /// True on first use or device rebuild: write every retained byte again.
    pub fn fresh(&self) -> bool {
        self.fresh
    }
    /// Reads the two admitted endpoints of a record in the world or an overlay.
    /// An absent record returns `None`, including after its owner is removed.
    pub fn pair(&self, scope: Option<ViewId>, owner: &Owner, part: u32) -> Option<(Pose, Pose)> {
        let record = self.store.get(&(scope, owner.clone(), part))?;
        #[cfg(debug_assertions)]
        if self.raw {
            return Some(self.poses.pair(record.pose));
        }
        let (before, now) = self.poses.drawn_pair(record.pose);
        Some((if self.now_only { now } else { before }, now))
    }
    /// Reads the admitted endpoints, reusing unchanged uploaded values across frames and views.
    pub fn retained_pair(
        &self,
        scope: Option<ViewId>,
        owner: &Owner,
        part: u32,
        cache: &mut FramePosePair,
    ) -> Option<(Pose, Pose)> {
        let record = self.store.get(&(scope, owner.clone(), part))?;
        let (before, now) = self.poses.pair(record.pose);
        Some(cache.read(self.poses, if self.now_only { now } else { before }, now))
    }

    /// Writes an aligned range of a declared buffer. Refuses an unknown binding,
    /// an unaligned range or a range outside the declared size before writing.
    pub fn write(&mut self, binding: u32, offset: u64, bytes: &[u8]) {
        let row = self.rows.iter().position(|r| r.0 == binding);
        let Some(n) = row.filter(|&n| {
            offset.is_multiple_of(4)
                && bytes.len().is_multiple_of(4)
                && offset
                    .checked_add(bytes.len() as u64)
                    .is_some_and(|end| end <= self.rows[n].1)
        }) else {
            crate::refusal::frame_write();
        };
        self.writer.write(self.buffers[n], offset, bytes);
    }
    /// Keeps requesting frames while the producer has motion, even at phase one.
    pub fn moving(&mut self) {
        self.moving = true;
    }
}

fn step(r: &mut Renderer, w: Option<&mut Writer>, view: ViewId, phase: f32) -> bool {
    let Some(w) = w else {
        for b in r.gpu.made.iter_mut().filter_map(|m| m.extra.as_mut()) {
            for v in b.views.iter_mut().filter(|v| v.view == Some(view.0)) {
                v.view = None;
            }
        }
        return false;
    };
    let seat = r.seats.get(ViewKey(view)).expect("synced view");
    let at = FrameAt {
        view,
        tick: r.tick,
        phase,
        pixels: seat.pixels,
        camera: crate::view::camera_at(&seat.camera.expect("camera"), seat.before.as_ref(), phase),
    };
    let shared = r.fault(RenderFault::FrameBufferShared);
    let now_only = r.fault(RenderFault::FramePoseNowOnly);
    #[cfg(debug_assertions)]
    let raw = r.fault(RenderFault::FramePoseRaw);
    let ignored = r.fault(RenderFault::FrameMotionIgnored);
    let mut moving = false;
    for (i, slot) in r.slots.iter_mut().enumerate() {
        let Some(mut held) = r.gpu.made[i].extra.take() else {
            continue;
        };
        // Forgotten views release their buffers on the next submitted frame.
        held.views.retain(|v| {
            let keep = v.view.is_some();
            if !keep {
                w.destroy(Kind::BindGroup, v.group);
                for b in &v.buffers {
                    w.destroy(Kind::Buffer, *b);
                }
            }
            keep
        });
        let key = if shared { 1 } else { view.0 };
        let n = held.views.iter().position(|v| v.view == Some(key));
        let fresh = n.is_none();
        let payload = r.gpu.made[i].buffers[2].expect("prepared");
        let n = n.unwrap_or_else(|| {
            let mut buffers = Vec::with_capacity(held.rows.len());
            for &(_, bytes, _) in &held.rows {
                buffers.push(r.gpu.buffer(w, bytes, BufferUsage::STORAGE));
            }
            held.views.push(ViewBuffers {
                view: Some(key),
                buffers,
                group: Handle::new(0, 0),
                payload: Handle::new(0, 0),
            });
            held.views.len() - 1
        });
        let v = &mut held.views[n];
        if v.payload != payload.0 {
            if !fresh {
                w.destroy(Kind::BindGroup, v.group);
            }
            let bytes = slot.store.payloads.mirror.stride() as u64 * payload.1 as u64;
            let extra = held.rows.len() + usize::from(r.pixel.is_some());
            let mut entries = r.gpu.made[i].bindings(payload.0, bytes, extra);
            for (row, &buffer) in held.rows.iter().zip(&v.buffers) {
                entries.push(whole(row.0, buffer, row.1));
            }
            v.group = r.gpu.group(w, i, entries, r.pixel.as_deref());
            v.payload = payload.0;
        }
        let mut out = FrameData {
            store: &slot.store,
            poses: &r.poses,
            rows: &held.rows,
            buffers: &v.buffers,
            writer: w,
            fresh,
            moving: false,
            now_only,
            #[cfg(debug_assertions)]
            raw,
        };
        slot.producer.frame(&at, &mut out);
        moving |= out.moving && !ignored;
        r.gpu.made[i].extra = Some(held);
    }
    moving
}
