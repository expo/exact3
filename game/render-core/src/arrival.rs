//! Fixed geometry and shared payload records written when an asset arrives.

use crate::poses::{Scope, ScopeKey};
use crate::producer::{GeometryId, PayloadId, Registrar};
use crate::records::Geometry;
use crate::{Renderer, VertexFormat};
use exact_game_core::data::KeyMap;
use std::any::Any;
use std::rc::Rc;

impl Registrar<'_> {
    /// Reserves a shared payload before synchronization. Its index is stable
    /// across instances and device rebuilds; arrival may fill it later.
    pub fn payload_record(&mut self, bytes: &[u8]) -> PayloadId {
        let r = &mut self.registered;
        if bytes.len() != r.payload || r.payload == 0 {
            crate::refusal::payload_size(r.name, bytes.len(), r.payload);
        }
        r.arrival = true;
        let payloads = r
            .initial
            .get_or_insert_with(Default::default)
            .payloads
            .get_or_insert_with(|| crate::records::Payloads::new(r.payload));
        payloads.take(bytes, r.owner, r.renderer).0
    }

    /// Reserves geometry from catalogue counts. Indices stay 32 bits wide so
    /// arrivals keep their offsets. Only written ranges upload or replay.
    /// Refuses empty geometry and lengths outside u32 bytes.
    pub fn geometry_capacity(
        &mut self,
        layout: &[VertexFormat],
        vertices: u32,
        indices: u32,
    ) -> GeometryId {
        let stride: u64 = layout.iter().map(|f| crate::records::bytes_of(*f)).sum();
        let size = stride * u64::from(vertices);
        if size > u64::from(u32::MAX) || indices > u32::MAX / 4 || indices == 0 {
            crate::refusal::geometry_empty_indices(self.registered.name);
        }
        let id = self.geometry(layout, vec![0; size as usize], None);
        let g = &mut self.registered.geometry[id.0 as usize];
        self.registered.arrival = true;
        g.arrival = Some(Box::default());
        g.elements = indices;
        g.indices = Some(crate::mirror::Mirror::of(4, vec![0; indices as usize * 4]));
        id
    }
}

pub(crate) type Pending =
    fn(&mut dyn crate::Producer, exact_game_core::Tick, &mut crate::Records<'_>);
impl Registrar<'_> {
    /// Requests a sync when a registered shelf wait is ready. The sync carries
    /// no changed looks, poses or restart; it resolves only pending frames.
    pub fn pending_pictures(&mut self) {
        self.registered.pending = Some(sync_pending);
    }
}
fn sync_pending(
    producer: &mut dyn crate::Producer,
    tick: exact_game_core::Tick,
    out: &mut crate::Records<'_>,
) {
    let looks = exact_game_core::Looks::default();
    producer.sync(
        &crate::Changes {
            looks: &looks,
            rows: &[],
            gone: false,
            search: false,
            moved: &[],
            pose: None,
            tick,
            previous_tick: Some(tick),
            starts_over: false,
            restart: crate::producer::RestartRead::default(),
        },
        out,
    );
}

// A producer waits for its shelf's readiness, not a write to its own picture.
// Ready waits visit only that producer's pending frames, without reading a world.
// An empty waiting list costs one check and visits no producer.
// A wait only causes a sync; every sync resolves a ready shelf's pending frames.
pub(crate) trait Waits {
    fn scopes(&self) -> &KeyMap<ScopeKey, Vec<Waiting>>;
    fn retire(self: Box<Self>, scope: Scope) -> Option<Box<dyn Waits>>;
    fn contains(&self, owner: u32, scope: Scope, shelf: &Rc<dyn Any>) -> bool;
    fn push(&mut self, wait: Waiting);
    fn sync(self: Box<Self>, renderer: &mut Renderer);
    fn forget(&mut self, owner: Option<u32>, scope: Scope, shelf: Option<&Rc<dyn Any>>) -> bool;
    #[cfg(debug_assertions)]
    fn ready(&self) -> bool;
}
pub(crate) struct Waiting {
    owner: u32,
    scope: crate::poses::Scope,
    shelf: Rc<dyn Any>,
    ready: Box<dyn Fn() -> bool>,
}
#[derive(Default)]
struct Shelves {
    scopes: KeyMap<ScopeKey, Vec<Waiting>>,
    #[cfg(debug_assertions)]
    inspected: std::cell::Cell<u64>,
    #[cfg(all(test, debug_assertions))]
    scan: u8,
}
impl Shelves {
    fn inspect(&self) {
        #[cfg(debug_assertions)]
        self.inspected.set(self.inspected.get() + 1);
    }
}
impl crate::Records<'_> {
    /// Walks this scope's retained records for a seeded picture resolver.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inspect_picture_records(&self, mut inspect: impl FnMut(&crate::Record)) {
        for (_, record) in self.store.drawn(self.scope) {
            inspect(record);
        }
    }

    /// Cancels this scope's wait after its last pending picture is removed.
    pub fn cancel_wait<T: 'static>(&mut self, shelf: &Rc<T>) {
        let shelf: Rc<dyn Any> = shelf.clone();
        if self
            .waiting
            .as_mut()
            .is_some_and(|w| w.forget(Some(self.owner), self.scope, Some(&shelf)))
        {
            *self.waiting = None;
        }
    }
    /// Waits for a shelf binding. Its stable token is shared by repeated asks;
    /// only asks with the same producer, scope and token coalesce.
    pub fn wait_for_ready<T: 'static>(
        &mut self,
        shelf: &Rc<T>,
        ready: impl Fn() -> bool + 'static,
    ) {
        let shelf: Rc<dyn Any> = shelf.clone();
        let waits = self
            .waiting
            .get_or_insert_with(|| Box::<Shelves>::default());
        if !waits.contains(self.owner, self.scope, &shelf) {
            waits.push(Waiting {
                owner: self.owner,
                scope: self.scope,
                shelf: shelf.clone(),
                ready: Box::new(ready),
            });
        }
    }
}
impl Waits for Shelves {
    fn scopes(&self) -> &KeyMap<ScopeKey, Vec<Waiting>> {
        &self.scopes
    }

    fn retire(mut self: Box<Self>, scope: Scope) -> Option<Box<dyn Waits>> {
        if self.forget(None, scope, None) {
            None
        } else {
            Some(self)
        }
    }
    fn contains(&self, owner: u32, scope: Scope, shelf: &Rc<dyn Any>) -> bool {
        #[cfg(all(test, debug_assertions))]
        if self.scan == 1 {
            return self.scopes.iter().any(|(key, waits)| {
                key == ScopeKey(scope)
                    && waits
                        .iter()
                        .any(|w| w.owner == owner && Rc::ptr_eq(&w.shelf, shelf))
            });
        }
        self.scopes.get(ScopeKey(scope)).is_some_and(|waits| {
            self.inspect();
            waits
                .iter()
                .any(|w| w.owner == owner && Rc::ptr_eq(&w.shelf, shelf))
        })
    }
    fn push(&mut self, wait: Waiting) {
        let key = ScopeKey(wait.scope);
        self.inspect();
        if let Some(waits) = self.scopes.get_mut(key) {
            waits.push(wait);
        } else {
            self.scopes.set(key, vec![wait]);
        }
    }
    fn forget(&mut self, owner: Option<u32>, scope: Scope, shelf: Option<&Rc<dyn Any>>) -> bool {
        let key = ScopeKey(scope);
        #[cfg(all(test, debug_assertions))]
        let key = if self.scan == 2 {
            self.scopes
                .iter()
                .find_map(|(candidate, _)| (candidate == key).then_some(candidate))
                .unwrap_or(key)
        } else {
            key
        };
        self.inspect();
        if let Some(waits) = self.scopes.get_mut(key) {
            waits.retain(|w| {
                owner.is_some_and(|owner| owner != w.owner)
                    || shelf.is_some_and(|s| !Rc::ptr_eq(&w.shelf, s))
            });
            if waits.is_empty() {
                self.scopes.erase(key);
            }
        }
        self.scopes.is_empty()
    }
    #[cfg(debug_assertions)]
    fn ready(&self) -> bool {
        self.scopes.values().flatten().any(|w| (w.ready)())
    }
    fn sync(mut self: Box<Self>, renderer: &mut Renderer) {
        self.scopes.retain(|key, waits| {
            let mut ready = exact_game_core::data::KeySet::new();
            waits.retain(|wait| {
                #[cfg(debug_assertions)]
                {
                    renderer.arrival_work[1] += 1;
                }
                if !(wait.ready)() {
                    return true;
                }
                let owner = wait.owner;
                #[cfg(debug_assertions)]
                if renderer.fault(crate::RenderFault::ArrivalOwnProducerOnly)
                    && renderer.last_picture_writer != Some(owner)
                {
                    return false;
                }
                ready.insert(owner);
                renderer.fault(crate::RenderFault::ArrivalWaitRetained)
            });
            while let Some(owner) = ready.pop_first() {
                let scope = key.0;
                #[cfg(debug_assertions)]
                {
                    renderer.arrival_work[2] += 1;
                }
                let slot = &mut renderer.slots[owner as usize];
                let mut shared = exact_game_core::data::KeySet::new();
                let mut records = crate::Records {
                    waiting: &mut renderer.waiting,
                    store: &mut slot.store,
                    scope,
                    poses: &mut renderer.poses.instances,
                    geometry: &mut slot.registered.geometry,
                    counters: &mut renderer.counters,
                    producer: slot.registered.name,
                    owner,
                    renderer: renderer.identity,
                    payload: slot.registered.payload,
                    faults: [false; 4],
                    shared: &mut shared,
                    world_views: renderer.world_views.as_deref(),
                };
                let pending = slot
                    .registered
                    .pending
                    .expect("register pending pictures before waiting");
                pending(slot.producer.as_mut(), renderer.tick, &mut records);
                renderer.state.update(
                    owner as usize,
                    &mut slot.store,
                    &renderer.poses,
                    &mut renderer.counters,
                );
                renderer.epoch += 1;
            }
            !waits.is_empty()
        });
        if let Some(waits) = &mut renderer.waiting {
            self.scopes.for_each_mut(|_, retained| {
                for wait in retained.drain(..) {
                    if !waits.contains(wait.owner, wait.scope, &wait.shelf) {
                        waits.push(wait);
                    }
                }
            });
        } else if !self.scopes.is_empty() {
            renderer.waiting = Some(self);
        }
    }
}

impl Renderer {
    /// Wakes views after an arrival changes which registered batches are drawn.
    /// This writes no instance record or payload.
    pub fn asset_ready(&mut self) {
        self.epoch += 1;
    }

    fn asset_geometry(&mut self, id: GeometryId) -> &mut Geometry {
        if id.2 != self.identity {
            crate::refusal::foreign_renderer();
        }
        &mut self.slots[id.1 as usize].registered.geometry[id.0 as usize]
    }

    /// Writes complete vertices at the registered place, refusing a foreign
    /// handle, wrong stride or a range outside the capacity.
    pub fn write_vertices(&mut self, id: GeometryId, first: u32, bytes: &[u8]) {
        let g = self.asset_geometry(id);
        let m = &mut g.vertices;
        let stride = m.stride();
        if !bytes.len().is_multiple_of(stride)
            || u64::from(first) + (bytes.len() / stride) as u64 > u64::from(m.len())
        {
            crate::refusal::vertices_range("asset", bytes.len(), first, m.len());
        }
        let marked = m.set_slice(first, bytes);
        g.remember(0, first, (bytes.len() / stride) as u32);
        self.counters.bytes_uploaded += marked;
        self.gpu.external = true;
        self.epoch += 1;
    }

    /// Writes indices into their fixed capacity and invalidates cached bounds.
    /// The first index above 65,535 widens a compact list and uploads it in full.
    pub fn write_indices(&mut self, id: GeometryId, first: u32, values: &[u32]) {
        let g = self.asset_geometry(id);
        let marked = g.write_indices(first, values);
        g.remember(1, first, values.len() as u32);
        self.counters.bytes_uploaded += marked;
        self.gpu.external = true;
        self.epoch += 1;
    }

    /// Fills a shared payload allocated at registration, with no instance
    /// allocation. Refuses a foreign or freed handle or a different row size.
    pub fn write_payload(&mut self, id: PayloadId, bytes: &[u8]) {
        if id.renderer != self.identity {
            crate::refusal::foreign_renderer();
        }
        let s = &mut self.slots[id.owner as usize];
        if bytes.len() != s.registered.payload {
            crate::refusal::payload_size(s.registered.name, bytes.len(), s.registered.payload);
        }
        if s.store.payloads.named(id).is_none() {
            crate::refusal::unheld_payload(s.registered.name, id.index);
        }
        self.counters.bytes_uploaded += s.store.payloads.mirror.set(id.index, bytes);
        self.counters.payloads_written += 1;
        self.gpu.external = true;
        self.epoch += 1;
    }
}

/// One retained draw and its logical pose pair, in drawing order.
pub type RetainedDraw = (
    exact_game_core::Owner,
    crate::Record,
    (exact_game_core::math::Pose, exact_game_core::math::Pose),
);

impl Renderer {
    /// Reads registered waiting scopes without synchronizing a producer.
    #[doc(hidden)]
    pub fn pending_scopes(&self, producer: u32) -> Vec<Option<exact_game_core::ViewId>> {
        self.waiting.as_ref().map_or_else(Vec::new, |w| {
            w.scopes()
                .values()
                .flatten()
                .filter(|w| w.owner == producer)
                .map(|w| w.scope)
                .collect()
        })
    }
    /// Reads retained draw records and payload bytes without a sync.
    /// This optional inspection is linked only by its caller.
    #[doc(hidden)]
    pub fn pending_buffers(
        &self,
        producer: usize,
        scope: Option<exact_game_core::ViewId>,
    ) -> (Vec<RetainedDraw>, Vec<u8>) {
        let store = &self.slots[producer].store;
        let payloads = &store.payloads.mirror;
        (
            store
                .drawn(scope)
                .map(|(owner, record)| (owner.clone(), *record, self.poses.pair(record.pose)))
                .collect(),
            payloads.bytes(0, payloads.len()).to_vec(),
        )
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;
    fn scope_work(seed: u8) -> Result<(), &'static str> {
        // Keyed registration and cancellation use neither index retain nor lower-bound walks.
        for count in [16_u64, 128] {
            let mut waits = Shelves::default();
            let shelf: Rc<dyn Any> = Rc::new(());
            let make = |scope| Waiting {
                owner: 0,
                scope: Some(exact_game_core::ViewId(scope)),
                shelf: shelf.clone(),
                ready: Box::new(|| false),
            };
            for scope in 0..count {
                waits.push(make(scope as u32));
            }
            waits.scopes.reset_comparisons();
            waits.scopes.reset_visited();
            waits.inspected.set(0);
            waits.scan = seed;
            let scope = Some(exact_game_core::ViewId(count as u32));
            if !waits.contains(0, scope, &shelf) {
                waits.push(make(count as u32));
            }
            assert!(waits.contains(0, scope, &shelf));
            waits.forget(None, scope, None);
            let comparisons = waits.scopes.comparisons();
            let entries = waits.inspected.get() + waits.scopes.visited();
            let bound = 16 * (1 + count.ilog2() as u64);
            eprintln!("{count} scopes, seed {seed}: registration and cancellation inspect {entries} scope entries + {comparisons} index comparisons <= {bound}");
            if comparisons + entries > bound {
                return Err("scope lookup scans other scopes");
            }
            assert_eq!(waits.scopes.len(), count as usize);
        }
        Ok(())
    }
    #[test]
    fn registration_and_cancellation_visit_only_the_named_scope() {
        scope_work(0).unwrap();
    }
    #[test]
    fn seeded_scope_scan_is_refused() {
        for seed in [1, 2] {
            assert_eq!(scope_work(seed), Err("scope lookup scans other scopes"));
        }
    }
    #[test]
    fn cancellation_keeps_the_other_shelf() {
        let mut waits = Shelves::default();
        let keys: [Rc<dyn Any>; 2] = [Rc::new(()), Rc::new(())];
        for shelf in &keys {
            waits.push(Waiting {
                owner: 0,
                scope: None,
                shelf: shelf.clone(),
                ready: Box::new(|| false),
            });
        }
        assert!(!waits.forget(Some(0), None, Some(&keys[0])));
        assert!(!waits.contains(0, None, &keys[0]));
        assert!(waits.contains(0, None, &keys[1]));
    }
}

#[cfg(debug_assertions)]
impl Renderer {
    /// Seeds a retained wait-time pose or order into records for a law check.
    #[doc(hidden)]
    pub fn seed_wait_snapshot(
        &mut self,
        producer: usize,
        scope: Scope,
        saved: &[RetainedDraw],
        pose: bool,
    ) {
        let slot = &mut self.slots[producer];
        for key in slot.store.keys(scope) {
            let record = slot.store.get(&key).expect("retained record");
            let Some((_, before, pair)) = saved.iter().find(|(owner, _, _)| owner == &key.1) else {
                continue;
            };
            if pose {
                self.poses.write(record.pose, &pair.1, true);
            } else {
                let mut draw = crate::Draw::new(before.sort)
                    .words(record.words)
                    .ordered_by_pose(true);
                if let Some(payload) = record.payload {
                    draw = draw.payload(payload);
                }
                if let Some(count) = record.count {
                    draw = draw.count(count);
                }
                slot.store.set(key, &draw, &mut self.poses.instances, false);
            }
        }
        self.poses.finish(false, false);
    }
}
