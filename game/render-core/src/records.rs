//! Draw records (LLP 1183 D4, D7): what is drawn, kept by the renderer apart from
//! the entity it is drawn for.
//!
//! Each producer has a store: its records by index, the order each scope's are
//! drawn in, its payload records and its geometry. The world's records and each
//! view's overlay are scopes of one store, in the same buffers, so a view's
//! overlay is kept between frames and costs what changed in it. Changing a record
//! writes that record; adding, removing or moving one also writes a chunk of the
//! order (`order.rs`).

mod geometry;
mod seams;

use crate::mirror::Mirror;
#[path = "spatial/store.rs"]
mod spatial_store;
use crate::order::{Chunks, List, CHUNK};
use crate::poses::{Instances, Scope, ScopeKey};
use crate::producer::{Draw, PayloadId, PoseRange};
use crate::renderer::RenderFault;
use exact_game_core::data::{KeyMap, KeySet, OrderedMap};
use exact_game_core::{math::Pose, Owner};
#[cfg(all(test, debug_assertions))]
use exact_gpu_device::VertexFormat;
pub(crate) use geometry::{bytes_of, wake_world, Geometry, GeometryViews};
pub(crate) use seams::{
    install_seams, OptionalRecords, OrderHooks, PoseOrder, SeamRecords, SPATIAL_ORDER,
};
use seams::{Edits, OwnerChange, PLAIN_ORDER};
use std::ops::Range;

/// One thing drawn. An entity may have none, one or several; so may a look instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Record {
    /// The pose slot it is drawn at: its entity's index, or its instance's slot.
    pub pose: u32,
    /// The payload record it names, which other records may name too.
    pub payload: Option<PayloadId>,
    /// Two words of its producer's own: a cell of an atlas, a tint, the first
    /// slot of a run of poses.
    pub words: [u32; 2],
    /// The run of its producer's poses it is drawn with.
    pub poses: Option<PoseRange>,
    /// Records are drawn in the order of their keys, lowest first.
    pub sort: u64,
    /// Zero: not clipped. Non-zero (`1..=64`): producer-owned clip slot from
    /// [`crate::Records::alloc_clip`] when [`crate::Registrar::clipping`] is installed.
    pub clip: u32,
    /// Counted repetitions, kept on the CPU and never uploaded.
    pub count: Option<u32>,
}

/// The bytes of a record as a shader reads it: `pose`, `payload`, its two words,
/// `clip`.
pub(crate) const RECORD_BYTES: usize = 20;

impl Record {
    fn encode(&self) -> [u8; RECORD_BYTES] {
        let payload = self.payload.map_or(0, |payload| payload.index);
        let words = [self.pose, payload, self.words[0], self.words[1], self.clip];
        let mut out = [0; RECORD_BYTES];
        for (bytes, word) in out.chunks_exact_mut(4).zip(words) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

/// Uses by scope are bounded by the world's scope plus the renderer's attached views.
pub(crate) type Users = KeyMap<ScopeKey, u32>;

/// A producer's payload records: the lowest free one is taken first.
pub(crate) struct Payloads {
    pub mirror: Mirror,
    runs: crate::poses::Slots,
    /// For each index ever taken: its generation, which a free advances, and how
    /// many records name the payload there.
    held: Vec<(u32, u32, Users)>,
}

impl Payloads {
    pub(crate) fn new(stride: usize) -> Payloads {
        Payloads {
            mirror: Mirror::new(&vec![0; stride.max(4)]),
            runs: crate::poses::Slots::default(),
            held: Vec::new(),
        }
    }

    /// How many records name a payload; `None` when the producer does not hold
    /// it: it was freed.
    pub fn named(&mut self, id: PayloadId) -> Option<&mut Users> {
        let held = self.held.get_mut(id.index as usize)?;
        (held.0 == id.generation && held.1 == id.len && held.1 != 0).then_some(&mut held.2)
    }

    /// One more than the highest payload in use.
    pub fn high(&self) -> u32 {
        self.runs.high()
    }

    pub fn allocate(&mut self, len: u32, owner: u32, renderer: u64) -> PayloadId {
        let index = self.runs.run(len);
        self.held
            .resize_with(self.held.len().max((index + len) as usize), || {
                (0, 0, Users::new())
            });
        let held = &mut self.held[index as usize];
        held.1 = len;
        PayloadId {
            index,
            len,
            generation: held.0,
            owner,
            renderer,
        }
    }

    pub fn take(&mut self, bytes: &[u8], owner: u32, renderer: u64) -> (PayloadId, u64) {
        let index = self.runs.single();
        if index as usize == self.held.len() {
            self.held.push((0, 0, Users::new()));
        }
        let held = &mut self.held[index as usize];
        held.1 = 1;
        let id = PayloadId {
            index,
            len: 1,
            generation: held.0,
            owner,
            renderer,
        };
        (id, self.mirror.set(id.index, bytes))
    }

    pub fn give(&mut self, id: PayloadId) {
        let held = &mut self.held[id.index as usize];
        held.0 = match held.0.checked_add(1) {
            Some(next) => next,
            None => crate::refusal::payload_generations(),
        };
        held.1 = 0;
        self.runs.give(id.index, id.len);
        self.mirror.truncate(self.high());
    }
}

pub(crate) struct Row {
    scope: Scope,
    owner: Owner,
    record: Record,
    part: u32,
    ordered_by_pose: bool,
    told_pose: bool,
    pending_view: bool,
    /// Drawn in a blended phase, whose order a move of its pose changes.
    watched: bool,
    born: u64,
    /// The next world record of the same entity index, or `NONE`.
    next: u32,
}

const NONE: u32 = u32::MAX;

/// A record's key: whose it is, its owner, and which part of the owner.
pub(crate) type Key = (Scope, Owner, u32);

/// A record's index, with its entity index when it is found from that.
type Index = (Option<u32>, u32);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PoseUse {
    Sync,
    Break,
    Order(u32),
    Bound(u32),
}

/// One producer's records. What a frame reads is declared first.
pub(crate) struct Store {
    rows: Vec<Option<Row>>,
    pub seams: Option<Box<dyn SeamRecords>>,
    pub(crate) edits: &'static OrderHooks,
    /// Each scope's records, in the order drawn.
    /// Bounded by the world's scope plus the renderer's attached views.
    lists: KeyMap<ScopeKey, List>,
    chunks: Chunks,
    pub records: Mirror,
    pub order: Mirror,
    pub payloads: Payloads,
    pub(crate) clips: Option<Box<crate::clip::ClipTable>>,
    pub(crate) clip_hooks: Option<&'static crate::clip::ClipHooks>,
    pub tie_by_slot: bool,
    pub track_poses: bool,
    pub owner_changes: Vec<OwnerChange>,
    pub has_pose_order: bool,
    /// Advances when a record is written, removed or moved in its list, or a
    /// watched one's pose moves (counted where the move is ordered).
    pub revision: u64,
    #[cfg(debug_assertions)]
    pub order_keys_evaluated: u64,
    serial: u64,
    /// Reusable world-scope pose-move queue; avoids map lookups on the hot path.
    pending_world: Vec<(u32, Pose)>,
    /// One reusable queue per attached view overlay.
    pub pending: KeyMap<ScopeKey, Vec<u32>>,
    /// Records of instances and of views' overlays. A world record of an entity is
    /// found from its entity index instead (`by_entity`, then `Row::next`).
    keys: OrderedMap<Key, u32>,
    free: KeySet<u32>,
    /// One more than the highest entity pose slot a record has named.
    entities: u32,
    #[cfg(debug_assertions)]
    steps: std::cell::Cell<u64>,
    #[cfg(debug_assertions)]
    pub uses_counted: std::cell::Cell<u64>,
    #[cfg(debug_assertions)]
    pub planning_steps: std::cell::Cell<u64>,
    by_entity: Vec<u32>,
    /// The renderer's seeded faults.
    #[cfg(debug_assertions)]
    pub faults: u128,
}

impl<'a> crate::Pass<'a> {
    /// Distinct high 32 bits of this scope's sort keys in ascending order,
    /// before spatial culling. A producer can draw one batch per occupied prefix.
    pub fn sort_key_prefixes(&self) -> impl Iterator<Item = u32> + 'a {
        List::prefixes(self.store.lists.get(ScopeKey(self.scope)))
    }
}

impl Store {
    /// A store whose payload records are `payload` bytes each.
    pub fn new(payload: usize) -> Store {
        Store {
            rows: Vec::new(),
            seams: None,
            edits: &PLAIN_ORDER,
            lists: KeyMap::new(),
            chunks: Chunks::default(),
            records: Mirror::new(&[0; RECORD_BYTES]),
            order: Mirror::new(&[0; 4]),
            payloads: Payloads::new(payload),
            clips: None,
            clip_hooks: None,
            tie_by_slot: false,
            track_poses: false,
            owner_changes: Vec::new(),
            has_pose_order: false,
            revision: 0,
            #[cfg(debug_assertions)]
            order_keys_evaluated: 0,
            serial: 1,
            pending_world: Vec::new(),
            pending: KeyMap::new(),
            keys: OrderedMap::new(),
            free: KeySet::new(),
            entities: 0,
            #[cfg(debug_assertions)]
            steps: Default::default(),
            #[cfg(debug_assertions)]
            uses_counted: Default::default(),
            #[cfg(debug_assertions)]
            planning_steps: Default::default(),
            by_entity: Vec::new(),
            #[cfg(debug_assertions)]
            faults: 0,
        }
    }

    #[cfg(debug_assertions)]
    pub fn key_comparisons(&self) -> u64 {
        self.keys.comparisons() + self.steps.get()
    }

    /// A world record of an entity is in its entity index's chain.
    fn chained(&self, key: &Key) -> Option<u32> {
        match (key.0, &key.1) {
            (None, Owner::Entity(e)) if !self.seeded(RenderFault::RecordKeySearch) => Some(e.index),
            _ => None,
        }
    }

    /// Whether a fault was injected. A release build has none.
    pub(crate) fn seeded(&self, _fault: RenderFault) -> bool {
        #[cfg(debug_assertions)]
        return self.faults >> _fault as u32 & 1 != 0;
        #[cfg(not(debug_assertions))]
        false
    }

    /// What `writes` moves in a list advance the revision by.
    fn revised(&self, writes: u64) -> u64 {
        writes * !self.seeded(RenderFault::RekeyUnrevised) as u64
    }

    /// The index of a key's record.
    pub(crate) fn find(&self, key: &Key) -> Option<u32> {
        let Some(entity) = self.chained(key) else {
            return self.keys.get(key).copied();
        };
        let mut at = *self.by_entity.get(entity as usize)?;
        while at != NONE {
            #[cfg(debug_assertions)]
            self.steps.set(self.steps.get() + 1);
            let row = self.rows[at as usize].as_ref().expect("a chained row");
            if row.part == key.2 && row.owner == key.1 {
                return Some(at);
            }
            at = row.next;
        }
        None
    }

    /// Indexes a new record; returns the next record of its chain.
    fn link(keys: &mut OrderedMap<Key, u32>, by: &mut Vec<u32>, key: &Key, at: Index) -> u32 {
        let (Some(entity), index) = at else {
            keys.insert(key.clone(), at.1);
            return NONE;
        };
        if by.len() <= entity as usize {
            by.resize(entity as usize + 1, NONE);
        }
        std::mem::replace(&mut by[entity as usize], index)
    }

    /// Takes a record out of its index.
    fn unlink(&mut self, key: &Key) -> Option<u32> {
        let Some(entity) = self.chained(key) else {
            return self.keys.remove(key);
        };
        let index = self.find(key)?;
        let next = self.rows[index as usize].as_ref()?.next;
        let mut at = self.by_entity[entity as usize];
        if at == index {
            self.by_entity[entity as usize] = next;
            return Some(index);
        }
        loop {
            let row = self.rows[at as usize].as_mut().expect("a chained row");
            if row.next == index {
                row.next = next;
                return Some(index);
            }
            at = row.next;
        }
    }

    /// How many records a scope has.
    pub fn len(&self, scope: Scope) -> u32 {
        self.lists.get(ScopeKey(scope)).map_or(0, List::len)
    }

    /// How many entity pose slots the records have named.
    pub fn entities(&self) -> u32 {
        self.entities
    }

    /// One more than the highest record index in use.
    pub fn high(&self) -> u32 {
        self.rows.len() as u32
    }

    /// The entries the order buffer holds: whole chunks.
    pub fn ordered(&self) -> u32 {
        self.chunks.high() * CHUNK
    }

    /// A scope's records in the order drawn, each with its owner.
    pub fn drawn(&self, scope: Scope) -> impl Iterator<Item = (&Owner, &Record)> {
        let list = self
            .lists
            .get(ScopeKey(scope))
            .into_iter()
            .flat_map(List::iter);
        list.map(|index| {
            let row = self.rows[index as usize].as_ref().expect("an ordered row");
            (&row.owner, &row.record)
        })
    }

    /// The clip slot encoded on the record at draw-order position `at`.
    pub(crate) fn order_clip(&self, at: u32) -> u32 {
        let index = u32::from_le_bytes(self.order.get(at).try_into().expect("an order entry"));
        self.rows[index as usize]
            .as_ref()
            .expect("an ordered row")
            .record
            .clip
    }

    /// The pose slot of the record instance `at` of the draw order draws, which
    /// is watched from now: a move of its pose advances the revision.
    ///
    /// # Panics
    /// When the record does not follow its pose (`Draw::ordered_by_pose`).
    pub fn watch(&mut self, at: u32) -> u32 {
        let index = u32::from_le_bytes(self.order.get(at).try_into().expect("an order entry"));
        let row = self.rows[index as usize].as_mut().expect("an ordered row");
        assert!(
            row.ordered_by_pose,
            "a record drawn back to front follows its pose: draw it `ordered_by_pose`"
        );
        row.watched = true;
        row.record.pose
    }

    /// The instances that draw a scope's records with keys in `keys`.
    pub fn spans(&self, scope: Scope, keys: &Range<u64>) -> Vec<(u32, u32)> {
        let list = self.lists.get(ScopeKey(scope));
        list.map_or(Vec::new(), |list| list.spans(keys))
    }

    #[cfg(all(test, debug_assertions))]
    pub fn planning_work(&self) -> (u64, u64) {
        (
            self.planning_steps.get(),
            self.lists.comparisons()
                + self
                    .lists
                    .iter()
                    .map(|(_, list)| list.planning_work())
                    .sum::<u64>(),
        )
    }
    #[inline]
    pub fn planning_step(&self) {
        #[cfg(debug_assertions)]
        self.planning_steps.set(self.planning_steps.get() + 1);
    }

    /// Counted records' order positions and repetitions in one scope and key range.
    pub fn counts(&self, scope: Scope, keys: &Range<u64>) -> Vec<(u32, u32)> {
        let Some(list) = self.lists.get(ScopeKey(scope)) else {
            return Vec::new();
        };
        self.seams
            .as_ref()
            .map_or(&[][..], |seams| seams.counts())
            .iter()
            .filter_map(|&index| {
                self.planning_step();
                let row = self.rows[index as usize].as_ref()?;
                if row.scope != scope || !keys.contains(&row.record.sort) {
                    return None;
                }
                let key = (scope, row.owner.clone(), row.part);
                let entry = entry(row.record.sort, &key, index, self.tie_by_slot);
                Some((list.position(&entry), row.record.count.unwrap()))
            })
            .collect()
    }

    pub fn get(&self, key: &Key) -> Option<Record> {
        let index = self.find(key)?;
        Some(self.rows[index as usize].as_ref()?.record)
    }

    /// The keys of a scope's records, in key order, for development checks.
    #[cfg(debug_assertions)]
    pub fn keys(&self, scope: Scope) -> Vec<Key> {
        match scope {
            None => {
                let mut keys = self.chained_keys();
                keys.extend(self.keys.keys().filter(|key| key.0.is_none()).cloned());
                keys
            }
            Some(view) => self.view_keys(view, false, &mut 0),
        }
    }

    /// The keys of a view's overlay, in key order: one range of the index,
    /// counting each key visited. `walk` visits every key (a seeded fault).
    pub fn view_keys(
        &self,
        view: exact_game_core::ViewId,
        walk: bool,
        visits: &mut u64,
    ) -> Vec<Key> {
        let scope = Some(view);
        #[cfg(debug_assertions)]
        if walk {
            *visits += self.keys.len() as u64;
            return self
                .keys
                .keys()
                .filter(|key| key.0 == scope)
                .cloned()
                .collect();
        }
        #[cfg(not(debug_assertions))]
        let _ = walk;
        let mut keys = Vec::new();
        let first = (scope, Owner::Entity(exact_game_core::Entity::default()), 0);
        for (key, _) in self.keys.range_from(&first) {
            *visits += 1;
            if key.0 != scope {
                break;
            }
            keys.push(key.clone());
        }
        keys
    }

    /// The world's records of entities, chained from their entity indexes: they
    /// come before its instances.
    #[cfg(debug_assertions)]
    fn chained_keys(&self) -> Vec<Key> {
        let mut keys = Vec::new();
        let chained = !self.seeded(RenderFault::KeysFromMap);
        for &head in self.by_entity.iter().filter(|_| chained) {
            let (from, mut at) = (keys.len(), head);
            while at != NONE {
                let row = self.rows[at as usize].as_ref().expect("a chained row");
                let key = (None, row.owner.clone(), row.part);
                keys.insert(from + keys[from..].partition_point(|k| *k < key), key);
                at = row.next;
            }
        }
        keys
    }

    /// Counts one record more, or one fewer, that names what a record names: its
    /// payload and its run of poses.
    fn name(&mut self, record: &Record, poses: &mut Instances, scope: Scope, names: bool) {
        let payload = record.payload.and_then(|id| self.payloads.named(id));
        let run = record.poses.and_then(|run| poses.named(run));
        let sk = ScopeKey(scope);
        #[cfg(debug_assertions)]
        self.uses_counted.set(self.uses_counted.get() + 1);
        for named in payload.into_iter().chain(run) {
            if named.get(sk).is_none() {
                named.set(sk, 0);
            }
            let count = named.get_mut(sk).expect("the scope count just inserted");
            *count = if names { *count + 1 } else { *count - 1 };
            if *count == 0 {
                named.erase(sk);
            }
        }
    }

    /// Makes a key's record what `draw` says, adding it when there is none.
    /// Returns the bytes marked. `to_end` is a seeded fault of the order.
    pub fn set(&mut self, key: Key, draw: &Draw, poses: &mut Instances, to_end: bool) -> u64 {
        (self.edits.set)(self, key, draw, poses, to_end)
    }

    fn set_ordered<const SPATIAL: bool>(
        &mut self,
        key: Key,
        draw: &Draw,
        poses: &mut Instances,
        to_end: bool,
    ) -> u64 {
        if let Some(install) = draw.install {
            install(self);
        }
        let mut marked = 0;
        let row = |index: &u32| self.rows[*index as usize].as_ref().expect("a keyed row");
        let was = self.find(&key).map(|index| (index, row(&index).record));
        let chained = self.chained(&key);
        // A record that names what it named counts no use more or fewer.
        let renames = was
            .is_none_or(|(_, record)| (record.payload, record.poses) != (draw.payload, draw.poses))
            || self.seeded(RenderFault::RenameUnchanged);
        if let Some((_, record)) = was.filter(|_| renames) {
            self.name(&record, poses, key.0, false);
        }
        let sk = ScopeKey(key.0);
        if self.lists.get(sk).is_none() {
            self.lists.set(sk, List::default());
        }
        let list = self
            .lists
            .get_mut(sk)
            .expect("the scope list just inserted");
        let (index, pose, placed, next) = match was {
            Some((index, record)) => {
                let placed = record.sort == draw.sort;
                if !placed {
                    let entry = entry(record.sort, &key, index, self.tie_by_slot);
                    marked += list.remove(
                        entry,
                        &mut self.chunks,
                        &mut Edits::<SPATIAL>::new(&mut self.seams),
                        &mut self.order,
                        to_end,
                    );
                }
                let next = self.rows[index as usize].as_ref().map_or(NONE, |r| r.next);
                (index, record.pose, placed, next)
            }
            None => {
                let index = self.free.pop_first().unwrap_or(self.rows.len() as u32);
                let pose = match &key.1 {
                    Owner::Entity(entity) => {
                        self.entities = self.entities.max(entity.index + 1);
                        entity.index
                    }
                    Owner::Instance { .. } => poses.acquire(&(key.0, key.1.clone())),
                };
                if index as usize == self.rows.len() {
                    self.rows.push(None);
                }
                let at = (chained, index);
                let next = Self::link(&mut self.keys, &mut self.by_entity, &key, at);
                (index, pose, false, next)
            }
        };
        let told = self.track_poses;
        let before_told = was.is_some() && self.track_poses;
        if told != before_told {
            self.owner_changes
                .push((key.0, key.1.clone(), pose, PoseUse::Sync, told));
        }
        let ordered = draw.ordered_by_pose && self.has_pose_order;
        let was_ordered = self.rows[index as usize]
            .as_ref()
            .is_some_and(|r| r.ordered_by_pose);
        if ordered != was_ordered {
            self.owner_changes
                .push((key.0, key.1.clone(), pose, PoseUse::Order(index), ordered));
        }
        let record = Record {
            pose,
            payload: draw.payload,
            words: draw.words,
            poses: draw.poses,
            sort: draw.sort,
            clip: draw.clip,
            count: draw.count,
        };
        marked += self.records.set(index, &record.encode());
        if !placed {
            let entry = entry(draw.sort, &key, index, self.tie_by_slot);
            marked += list.insert(
                entry,
                &mut self.chunks,
                &mut Edits::<SPATIAL>::new(&mut self.seams),
                &mut self.order,
                to_end,
            );
        }
        if renames {
            self.name(&record, poses, key.0, true);
        }
        if let Some(hooks) = self.clip_hooks {
            let old_clip = was.map_or(0, |(_, r)| r.clip);
            (hooks.on_change)(self, key.0, old_clip, record.clip);
        }
        if let Some(seams) = &mut self.seams {
            seams.set(
                (index, pose),
                &key,
                self.rows[index as usize].as_ref(),
                draw,
                &mut self.owner_changes,
            );
        }
        let (scope, owner) = (key.0, key.1);
        self.revision = self.revision.wrapping_add(1);
        self.rows[index as usize] = Some(Row {
            scope,
            owner,
            record,
            part: key.2,
            ordered_by_pose: ordered,
            told_pose: draw.told_pose,
            pending_view: false,
            watched: false,
            born: self.serial,
            next,
        });
        marked
    }

    pub fn clear_pending(&mut self) {
        self.pending_world.clear();
        self.pending.for_each_mut(|_, pending| pending.clear());
    }

    /// Queues a subscribed record for pose-order evaluation after look updates.
    /// `eager` evaluates the order rule before look removals and replacements (a seeded fault).
    pub fn moved(&mut self, scope: Scope, index: u32, pose: &Pose, eager: Option<PoseOrder>) {
        if let Some(order) = eager {
            let row = self.rows[index as usize]
                .as_ref()
                .expect("a subscribed record");
            let sort = order(row.record.sort, pose);
            if sort == u64::MAX {
                crate::refusal::pose_key();
            }
        }
        if scope.is_none() {
            self.pending_world.push((index, *pose));
            return;
        }
        let row = self.rows[index as usize]
            .as_mut()
            .expect("a subscribed record");
        if !row.pending_view {
            row.pending_view = true;
            let sk = ScopeKey(scope);
            if self.pending.get(sk).is_none() {
                self.pending.set(sk, Vec::new());
            }
            self.pending.get_mut(sk).unwrap().push(index);
        }
    }

    /// Evaluates pose order for surviving queued subscriptions of `scope`; look
    /// removals and replacements supersede queued moves before this runs.
    fn reorder_with<const SPATIAL: bool>(
        &mut self,
        scope: Scope,
        pose: impl Fn(u32) -> Pose,
        rule: Option<PoseOrder>,
        to_end: bool,
    ) -> (u64, u64) {
        let serial = self.serial;
        self.serial += 1;
        if scope.is_none() {
            if self.pending_world.is_empty() {
                return (0, 0);
            }
            let mut edits = Edits::<SPATIAL>::new(&mut self.seams);
            let pose_order = rule.expect("a registered pose order");
            let (mut bytes, mut writes) = (0, 0);
            let mut list = self.lists.get_mut(ScopeKey(None));
            for (index, current) in self.pending_world.drain(..) {
                let Some(row) = self.rows.get_mut(index as usize).and_then(Option::as_mut) else {
                    continue;
                };
                self.revision = self.revision.wrapping_add(row.watched as u64);
                if row.born == serial || !row.ordered_by_pose {
                    continue;
                }
                #[cfg(debug_assertions)]
                {
                    self.order_keys_evaluated += 1;
                }
                let sort = pose_order(row.record.sort, &current);
                if sort == u64::MAX {
                    crate::refusal::pose_key();
                }
                if sort == row.record.sort {
                    continue;
                }
                let key = (row.scope, row.owner.clone(), row.part);
                let before = entry(row.record.sort, &key, index, self.tie_by_slot);
                let list = list.as_deref_mut().expect("a subscribed scope");
                bytes += list.rekey(
                    before,
                    sort,
                    &mut self.chunks,
                    &mut edits,
                    &mut self.order,
                    to_end,
                );
                row.record.sort = sort;
                writes += 1;
            }
            self.revision = self.revision.wrapping_add(self.revised(writes));
            return (bytes, writes);
        }
        let sk = ScopeKey(scope);
        let Some(pending) = self.pending.get_mut(sk) else {
            return (0, 0);
        };
        if pending.is_empty() {
            return (0, 0);
        }
        let mut edits = Edits::<SPATIAL>::new(&mut self.seams);
        let pose_order = rule.expect("a registered pose order");
        let (mut bytes, mut writes) = (0, 0);
        let mut list = self.lists.get_mut(sk);
        for index in pending.drain(..) {
            let Some(row) = self.rows.get_mut(index as usize).and_then(Option::as_mut) else {
                continue;
            };
            if !row.pending_view {
                continue;
            }
            row.pending_view = false;
            self.revision = self.revision.wrapping_add(row.watched as u64);
            if row.born == serial || !row.ordered_by_pose {
                continue;
            }
            let current = pose(row.record.pose);
            #[cfg(debug_assertions)]
            {
                self.order_keys_evaluated += 1;
            }
            let sort = pose_order(row.record.sort, &current);
            if sort == u64::MAX {
                crate::refusal::pose_key();
            }
            if sort == row.record.sort {
                continue;
            }
            let key = (row.scope, row.owner.clone(), row.part);
            let before = entry(row.record.sort, &key, index, self.tie_by_slot);
            let list = list.as_deref_mut().expect("a subscribed scope");
            bytes += list.rekey(
                before,
                sort,
                &mut self.chunks,
                &mut edits,
                &mut self.order,
                to_end,
            );
            row.record.sort = sort;
            writes += 1;
        }
        self.revision = self.revision.wrapping_add(self.revised(writes));
        (bytes, writes)
    }

    /// Removes a key's record. Returns it and the bytes marked.
    pub fn remove(
        &mut self,
        key: &Key,
        poses: &mut Instances,
        to_end: bool,
    ) -> Option<(Record, u64)> {
        (self.edits.remove)(self, key, poses, to_end)
    }

    fn remove_ordered<const SPATIAL: bool>(
        &mut self,
        key: &Key,
        poses: &mut Instances,
        to_end: bool,
    ) -> Option<(Record, u64)> {
        let index = self.unlink(key)?;
        let row = self.rows[index as usize].take().expect("a keyed row");
        if let Some(seams) = &mut self.seams {
            seams.remove(index, &row, &mut self.owner_changes);
        }
        self.revision = self.revision.wrapping_add(1);
        if self.track_poses {
            self.owner_changes
                .push((key.0, key.1.clone(), row.record.pose, PoseUse::Sync, false));
        }
        if row.ordered_by_pose {
            self.owner_changes.push((
                key.0,
                key.1.clone(),
                row.record.pose,
                PoseUse::Order(index),
                false,
            ));
        }
        self.name(&row.record, poses, key.0, false);
        if let Some(hooks) = self.clip_hooks {
            (hooks.on_change)(self, key.0, row.record.clip, 0);
        }
        if matches!(row.owner, Owner::Instance { .. }) {
            poses.release(&(row.scope, row.owner));
        }
        self.free.insert(index);
        // The highest indexes go when they are free, so the next record reuses the
        // lowest and a store that empties holds nothing.
        while self.rows.last().is_some_and(Option::is_none) {
            self.rows.pop();
            self.free.remove(self.rows.len() as u32);
        }
        let sk = ScopeKey(key.0);
        let list = self.lists.get_mut(sk).expect("a keyed row's list");
        let entry = entry(row.record.sort, key, index, self.tie_by_slot);
        let marked = list.remove(
            entry,
            &mut self.chunks,
            &mut Edits::<SPATIAL>::new(&mut self.seams),
            &mut self.order,
            to_end,
        );
        if list.len() == 0 {
            self.lists.erase(sk);
        }
        Some((row.record, marked))
    }
}

fn entry(sort: u64, key: &Key, slot: u32, tie_by_slot: bool) -> crate::order::Entry {
    let Ok(part) = u16::try_from(key.2) else {
        crate::refusal::part_limit();
    };
    let owner = if tie_by_slot {
        Owner::Entity(exact_game_core::Entity {
            index: slot,
            generation: 0,
        })
    } else {
        key.1.clone()
    };
    crate::order::Entry((sort, owner, if tie_by_slot { 0 } else { part }), slot)
}
#[cfg(test)]
#[path = "../tests/unit/reaches.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/unit/payload_runs.rs"]
mod payload_run_tests;
