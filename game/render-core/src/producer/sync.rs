//! Producer synchronization inputs ([`Changes`], [`OrderedChange`]) and
//! record/resource write handle ([`Draw`], [`Records`]).

use super::{GeometryId, PayloadId, PoseRange};
use crate::poses::{Instances, Scope, ScopeKey};
use crate::records::{Geometry, Record, Store};
use crate::rows::LookRow;
use exact_game_core::data::KeySet;
use exact_game_core::math::Pose;
use exact_game_core::{Look, Looks, Owner};

pub(crate) trait RestartCursor {
    fn since(&self, lifetime: &exact_game_core::Lifetime) -> Option<u64>;
    fn record(&mut self, lifetime: &exact_game_core::Lifetime, serial: u64);
}
#[derive(Default)]
struct Cursor(Option<(exact_game_core::Lifetime, u64)>);
impl RestartCursor for Cursor {
    fn since(&self, lifetime: &exact_game_core::Lifetime) -> Option<u64> {
        self.0
            .as_ref()
            .filter(|(life, _)| life == lifetime)
            .map(|(_, serial)| *serial)
    }
    fn record(&mut self, lifetime: &exact_game_core::Lifetime, serial: u64) {
        self.0 = Some((lifetime.clone(), serial));
    }
}
#[derive(Clone, Copy)]
pub(crate) struct WorldRestart<'a> {
    pub looks: &'a Looks,
    pub lifetime: &'a exact_game_core::Lifetime,
    pub cursor: &'a std::cell::RefCell<Option<Box<dyn RestartCursor>>>,
}
impl WorldRestart<'_> {
    fn read(&self) -> Option<exact_game_core::Restart> {
        let since = self
            .cursor
            .borrow_mut()
            .get_or_insert_with(|| Box::<Cursor>::default())
            .since(self.lifetime);
        self.looks.restart(since)
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RestartRead<'a> {
    pub world: Option<WorldRestart<'a>>,
    pub since: Option<u64>,
}

/// The looks of one producer that changed since it last read them.
///
/// It exposes only declared looks and scoped poses. An opted-in producer also
/// receives its record owners' logical poses, retained per scope until consumed.
/// An entity’s logical pose is its admitted root or its stored child composition.
/// Buffer rotation never changes the value returned by `pose`.
pub struct Changes<'a> {
    pub(crate) looks: &'a Looks,
    pub(crate) rows: &'a [LookRow<'a>],
    /// Every row is gone: the view they were declared in is.
    pub(crate) gone: bool,
    pub(crate) search: bool,
    pub(crate) moved: &'a [(Owner, Pose)],
    pub(crate) pose: Option<&'a PoseRead<'a>>,
    pub(crate) tick: exact_game_core::Tick,
    pub(crate) previous_tick: Option<exact_game_core::Tick>,
    pub(crate) starts_over: bool,
    pub(crate) restart: RestartRead<'a>,
}

impl<'a> Changes<'a> {
    /// This sync was requested only by shelf readiness; it has no world changes.
    pub fn arrival(&self) -> bool {
        self.pose.is_none()
    }
    /// The presented tick whose view declarations are being synchronized.
    pub fn tick(&self) -> exact_game_core::Tick {
        self.tick
    }
    /// The tick this scope's renderer read before this presentation, if any.
    pub fn previous_tick(&self) -> Option<exact_game_core::Tick> {
        self.previous_tick
    }
    /// The presentation store was restored, loaded or otherwise rebuilt.
    pub fn starts_over(&self) -> bool {
        self.starts_over
    }
    /// The earliest restored tick since this read, or another history.
    pub fn restart(&self) -> Option<exact_game_core::Restart> {
        if self.gone {
            return Some(exact_game_core::Restart::AnotherHistory);
        }
        let own = self.looks.restart(self.restart.since);
        self.restart.world.and_then(|world| world.read()).or(own)
    }
    /// Entities whose pose broke since the preceding presentation.
    pub fn breaks(&self) -> &[exact_game_core::Entity] {
        self.looks.breaks()
    }
    /// Owners with records of this producer whose pose changed, once per owner.
    pub fn changed_poses(&self) -> impl Iterator<Item = (&Owner, &Pose)> {
        self.moved.iter().map(|(owner, pose)| (owner, pose))
    }
    /// Reads the current scoped pose lazily, including while creating the first
    /// subscribed record. Reading does not subscribe to notifications.
    pub fn pose(&self, owner: &Owner) -> Pose {
        self.pose_reader().get(owner)
    }

    /// The translation uploaded for this owner. Sorting by one coordinate reads
    /// that coordinate independently, even when another axis is non-finite.
    pub fn translation(&self, owner: &Owner) -> exact_game_core::math::Vec3 {
        self.pose_reader().raw(owner).translation
    }

    fn pose_reader(&self) -> &PoseRead<'_> {
        self.pose.unwrap_or_else(|| crate::refusal::pose_access())
    }

    /// Each changed row of the look `L`: its owner, and its value now, or `None`
    /// when the row is gone. A row may be yielded more than once, and after a
    /// restore every row the producer was given is yielded again.
    pub fn of<L: Look>(&self) -> impl Iterator<Item = (&'a Owner, Option<&'a L>)> + '_ {
        let rows = self.rows.iter().filter(|row| row.key().1 == L::ID);
        let value =
            |row: &'a LookRow<'a>| row.value(self.looks, self.search).filter(|_| !self.gone);
        rows.map(move |row| (row.key().0, value(row)))
    }

    /// Changed look rows in declaration order. Capability code uses this when
    /// order itself is the interface, as it is for a view's post effects.
    pub fn ordered(&'a self) -> impl Iterator<Item = OrderedChange<'a>> + 'a {
        self.rows.iter().map(move |row| OrderedChange {
            row,
            gone: self.gone,
        })
    }
}

/// One changed look row in its declaration order.
pub struct OrderedChange<'a> {
    row: &'a LookRow<'a>,
    gone: bool,
}

impl<'a> OrderedChange<'a> {
    /// The changed declaration's owner and look id.
    pub fn key(&self) -> (&'a Owner, u64) {
        self.row.key()
    }

    /// Its value now and at the preceding presented tick.
    pub fn pair<L: Look>(&self) -> Option<(&'a L, Option<&'a L>)> {
        if self.gone {
            return None;
        }
        match *self.row {
            LookRow::Changed(change) => change.value::<L>(),
            LookRow::Known(..) => None,
        }
    }
}

pub(crate) struct PoseRead<'a> {
    pub state: &'a crate::renderer::PoseMap,
    pub poses: &'a crate::poses::Generations,
    pub world: Option<&'a exact_game_core::Read<'a>>,
    pub looks: &'a Looks,
    pub gone: bool,
    pub cached: bool,
    pub stale_owner: bool,
    #[cfg(debug_assertions)]
    pub stale: &'a [(u32, Pose)],
}
impl PoseRead<'_> {
    pub fn get(&self, owner: &Owner) -> Pose {
        let pose = self.raw(owner);
        match (owner, self.world) {
            (Owner::Entity(e), Some(world)) => {
                world.admit_world_pose(*e, &exact_game_core::WorldPose(pose))
            }
            _ => pose.admitted(),
        }
    }

    fn raw(&self, owner: &Owner) -> Pose {
        match owner {
            Owner::Entity(e)
                if !self.stale_owner && !self.world.is_some_and(|world| world.alive(*e)) =>
            {
                Pose::IDENTITY
            }
            Owner::Entity(e) => {
                #[cfg(debug_assertions)]
                if let Some((_, pose)) = self.stale.iter().find(|s| s.0 == e.index) {
                    return *pose;
                }
                if self.cached || self.state.used(e.index) {
                    self.state.get(e.index)
                } else {
                    self.poses.latest(e.index)
                }
            }
            Owner::Instance { .. } => self
                .looks
                .row::<crate::looks::Place>(owner)
                .filter(|_| !self.gone)
                .map_or(Pose::IDENTITY, |(place, _)| place.0),
        }
    }
}

/// What a producer says of a record. It is made by [`Draw::new`] and its methods;
/// the core adds the record's pose slot from its owner.
///
/// It is not made field by field, so it can gain a field without breaking a
/// producer:
///
/// ```compile_fail,E0639
/// use exact_game_render_core::*;
///
/// let draw = Draw { sort: 0, payload: None, words: [7, 0], poses: None, clip: 0 };
/// ```
///
/// ```no_run
/// use exact_game_render_core::*;
///
/// let draw = Draw::new(0).words([7, 0]);
/// assert_eq!((draw.words, draw.payload), ([7, 0], None));
/// ```
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Draw {
    /// As [`Record::sort`]. `u64::MAX` is not a key.
    pub sort: u64,
    /// As [`Record::payload`].
    pub payload: Option<PayloadId>,
    /// As [`Record::words`].
    pub words: [u32; 2],
    /// As [`Record::poses`].
    pub poses: Option<PoseRange>,
    /// As [`Record::clip`].
    pub clip: u32,
    pub(crate) clip_id: Option<crate::ClipId>,
    /// Whether this record uses the registered pose order rule.
    pub ordered_by_pose: bool,
    /// Whether this record asks for pose notifications; [`Draw::told_pose`] alone sets it.
    pub(crate) told_pose: bool,
    pub(crate) install: Option<fn(&mut Store)>,
    /// Repetitions through the counted pipeline, or none; [`Draw::count`] alone sets it.
    pub(crate) count: Option<u32>,
}

impl PartialEq for Draw {
    fn eq(&self, other: &Self) -> bool {
        (
            self.sort,
            self.payload,
            self.words,
            self.poses,
            self.clip,
            self.clip_id,
            self.ordered_by_pose,
            self.told_pose,
            self.count,
        ) == (
            other.sort,
            other.payload,
            other.words,
            other.poses,
            other.clip,
            other.clip_id,
            other.ordered_by_pose,
            other.told_pose,
            other.count,
        )
    }
}
impl Eq for Draw {}

impl Draw {
    /// A record drawn in the order of `sort`, with no payload, zero words, no
    /// poses of its own and no clip.
    pub fn new(sort: u64) -> Draw {
        Draw {
            sort,
            payload: None,
            words: [0; 2],
            poses: None,
            clip: 0,
            clip_id: None,
            ordered_by_pose: false,
            told_pose: false,
            install: None,
            count: None,
        }
    }

    /// Requests pose notifications for this record's owner alone.
    pub fn told_pose(mut self) -> Draw {
        self.told_pose = true;
        self.install = Some(crate::records::install_seams);
        self
    }

    /// Draws `n` repetitions through the batch's counted pipeline. Zero is legal:
    /// a stream with nothing alive keeps its record and draws no vertices.
    /// Zero draws no vertices; a product past `u32::MAX` is refused by the pass.
    pub fn count(mut self, n: u32) -> Draw {
        self.count = Some(n);
        self.install = Some(crate::records::install_seams);
        self
    }

    /// Subscribes this record alone to the registered pose order rule.
    /// `Records::set` refuses it unless a pose order rule was registered.
    pub fn ordered_by_pose(mut self, ordered: bool) -> Draw {
        self.ordered_by_pose = ordered;
        self
    }

    pub fn payload(mut self, payload: PayloadId) -> Draw {
        self.payload = Some(payload);
        self
    }

    pub fn words(mut self, words: [u32; 2]) -> Draw {
        self.words = words;
        self
    }

    pub fn poses(mut self, poses: PoseRange) -> Draw {
        self.poses = Some(poses);
        self
    }

    pub fn clip(mut self, clip: u32) -> Draw {
        self.clip = clip;
        self.clip_id = None;
        self
    }

    /// Clips this record to a live clip rectangle from [`Records::alloc_clip`].
    pub fn clip_id(mut self, clip: crate::ClipId) -> Draw {
        self.clip = u32::from(clip.slot);
        self.clip_id = Some(clip);
        self
    }
}

/// Where a producer writes its records, its payloads and its poses.
///
/// A producer names an owner and a part of it, never a record's index or an
/// owner's pose slot: the core gives a record its slot from its owner, so a
/// producer cannot draw at another owner's pose, and it reaches no record, payload
/// or geometry but its own.
pub struct Records<'a> {
    pub(crate) waiting: &'a mut Option<Box<dyn crate::arrival::Waits>>,
    pub(crate) store: &'a mut Store,
    pub(crate) scope: Scope,
    pub(crate) poses: &'a mut Instances,
    pub(crate) geometry: &'a mut [Geometry],
    pub(crate) counters: &'a mut crate::RenderCounters,
    pub(crate) producer: &'static str,
    pub(crate) owner: u32,
    pub(crate) renderer: u64,
    /// The size of a payload record, as registered.
    pub(crate) payload: usize,
    /// Scopes whose referenced allocations changed.
    /// Bounded by the world's scope plus the renderer's attached views.
    pub(crate) shared: &'a mut KeySet<ScopeKey>,
    /// Which views draw each world geometry, once a host tracks them.
    pub(crate) world_views: Option<&'a dyn crate::records::GeometryViews>,
    /// Seeded faults: records drawn in the order made; an order rewritten to its
    /// end; a producer's poses written as breaks; a free taken unchecked.
    pub(crate) faults: [bool; 4],
}

impl Records<'_> {
    /// The view whose overlay is being synchronized, or `None` for world looks.
    pub fn view(&self) -> Option<exact_game_core::ViewId> {
        self.scope
    }

    fn sized(&self, bytes: &[u8]) {
        if bytes.len() != self.payload || self.payload == 0 {
            crate::refusal::payload_size(self.producer, bytes.len(), self.payload);
        }
    }

    /// Refuses a token from any other renderer lifetime.
    fn renderer(&self, identity: u64) {
        if !self.faults[3] && identity != self.renderer {
            crate::refusal::foreign_renderer();
        }
    }

    /// Counts references to a live payload; refuses a freed allocation.
    fn held(&mut self, payload: PayloadId) -> u32 {
        self.renderer(payload.renderer);
        if self.faults[3] {
            return 0;
        }
        if payload.owner != self.owner {
            crate::refusal::foreign_payload();
        }
        let named = self
            .store
            .payloads
            .named(payload)
            .map(|named| named.values().sum());
        match named {
            Some(named) => named,
            None => crate::refusal::unheld_payload(self.producer, payload.index),
        }
    }

    /// As [`Records::held`], of a run of poses.
    fn run(&mut self, range: PoseRange) -> u32 {
        self.renderer(range.renderer);
        if self.faults[3] {
            return 0;
        }
        if range.owner != self.owner {
            crate::refusal::foreign_poses();
        }
        let named = self.poses.named(range).map(|named| named.values().sum());
        match named {
            Some(named) => named,
            None => crate::refusal::unheld_poses(self.producer, range.first),
        }
    }

    /// Allocates a payload record, the lowest free, and writes it. The producer
    /// holds it until it frees it; any number of its records may name it.
    ///
    /// # Panics
    /// When `bytes` is not the size the producer registered.
    pub fn payload(&mut self, bytes: &[u8]) -> PayloadId {
        self.sized(bytes);
        let (payload, marked) = self.store.payloads.take(bytes, self.owner, self.renderer);
        self.counters.bytes_uploaded += marked;
        self.counters.payloads_written += 1;
        #[cfg(debug_assertions)]
        {
            self.counters.payloads_live += 1;
        }
        payload
    }

    /// Allocates the lowest run of `len` contiguous, zeroed payload records.
    /// Refuses zero length or a producer that declared no payload size.
    pub fn payloads(&mut self, len: u32) -> PayloadId {
        if len == 0 || self.payload == 0 {
            crate::refusal::payload_run();
        }
        let run = self.store.payloads.allocate(len, self.owner, self.renderer);
        self.counters.bytes_uploaded +=
            self.store
                .payloads
                .mirror
                .write_run(run.index, len, |dst| dst.fill(0));
        self.counters.payloads_written += u64::from(len);
        #[cfg(debug_assertions)]
        {
            self.counters.payloads_live += 1;
        }
        run
    }

    /// Writes one record of a held run; refuses an offset outside it.
    pub fn payload_at(&mut self, run: PayloadId, at: u32, bytes: &[u8]) {
        self.sized(bytes);
        self.held(run);
        if at >= run.len {
            crate::refusal::payload_offset(at, run.len);
        }
        self.counters.bytes_uploaded += self.store.payloads.mirror.set(run.index + at, bytes);
        self.counters.payloads_written += 1;
        if let Some(users) = self.store.payloads.named(run) {
            self.shared.extend(users.keys());
        }
    }

    /// Rewrites a payload record: every record that names it is drawn with it,
    /// in every view.
    ///
    /// # Panics
    /// When the payload was freed.
    pub fn update_payload(&mut self, payload: PayloadId, bytes: &[u8]) {
        self.sized(bytes);
        self.held(payload);
        self.counters.bytes_uploaded += self.store.payloads.mirror.set(payload.index, bytes);
        self.counters.payloads_written += 1;
        if let Some(users) = self.store.payloads.named(payload) {
            self.shared.extend(users.keys());
        }
    }

    /// Frees a whole payload allocation, once the records that named it are removed or
    /// name another.
    ///
    /// # Panics
    /// When a record still names it, or it was freed already; nothing changes.
    pub fn free_payload(&mut self, payload: PayloadId) {
        if !self.faults[3] {
            let named = self.held(payload);
            if named != 0 {
                crate::refusal::live_payload(self.producer, payload.index, named);
            }
        }
        #[cfg(debug_assertions)]
        let live = self.store.payloads.named(payload).is_some();
        self.store.payloads.give(payload);
        #[cfg(debug_assertions)]
        {
            self.counters.payloads_live -= u64::from(live);
        }
    }

    /// The record of `part` of `owner`, if it has one.
    pub fn record(&self, owner: &Owner, part: u32) -> Option<Record> {
        self.store.get(&(self.scope, owner.clone(), part))
    }

    /// Makes the record of `part` of `owner` what `draw` says, adding it when the
    /// owner has none.
    ///
    /// # Panics
    /// When `draw` names a payload or a run of poses the producer does not hold,
    /// a clip, or the sort key `u64::MAX`.
    pub fn set(&mut self, owner: &Owner, part: u32, mut draw: Draw) {
        if u16::try_from(part).is_err() {
            crate::refusal::part_limit();
        }
        if let Some(payload) = draw.payload {
            self.held(payload);
        }
        if let Some(run) = draw.poses {
            self.run(run);
        }
        if let Some(clips) = self.store.clips.as_deref() {
            if let Some(id) = draw.clip_id {
                clips.validate(id, self.producer, self.owner, self.renderer);
                if draw.clip != u32::from(id.slot) {
                    crate::refusal::clip_invalid(self.producer);
                }
            } else if draw.clip != 0 {
                crate::refusal::clip_invalid(self.producer);
            }
        } else if draw.clip != 0 || draw.clip_id.is_some() {
            crate::refusal::clip_unsupported(self.producer);
        }
        if draw.sort == u64::MAX {
            crate::refusal::sort_max(self.producer);
        }
        if self.faults[0] {
            draw.sort = 0;
        }
        if draw.ordered_by_pose && !self.store.has_pose_order {
            crate::refusal::pose_rule();
        }
        let key = (self.scope, owner.clone(), part);
        let marked = self.store.set(key, &draw, self.poses, self.faults[1]);
        self.counters.bytes_uploaded += marked;
        self.counters.records_written += 1;
    }

    /// Removes the record of `part` of `owner`, and returns it, so its producer
    /// can free what it named.
    pub fn remove(&mut self, owner: &Owner, part: u32) -> Option<Record> {
        let key = (self.scope, owner.clone(), part);
        let (record, marked) = self.store.remove(&key, self.poses, self.faults[1])?;
        self.counters.bytes_uploaded += marked;
        self.counters.records_removed += 1;
        Some(record)
    }

    /// Allocates a run of `len` pose slots, the lowest that fits. Each holds the
    /// identity until it is written.
    pub fn poses(&mut self, len: u32) -> PoseRange {
        if len == 0 {
            crate::refusal::empty_poses(self.producer);
        }
        self.poses.take_run(len, self.owner, self.renderer)
    }

    /// Writes slot `at` of a run at the tick now. The slot's pose at the tick
    /// before stays, so a frame mixes the two; its first pose is in both.
    ///
    /// # Panics
    /// When `at` is past the run, or the run was freed.
    pub fn pose(&mut self, range: PoseRange, at: u32, pose: &Pose) {
        self.run(range);
        if at >= range.len {
            crate::refusal::pose_slot(self.producer, at, range.len);
        }
        let marked = self.poses.write(range.first + at, pose, self.faults[2]);
        self.counters.bytes_uploaded += marked;
        if let Some(users) = self.poses.named(range) {
            self.shared.extend(users.keys());
        }
    }

    /// Frees a run, once the records that named it ([`Draw::poses`]) are removed
    /// or name another.
    ///
    /// # Panics
    /// When a record still names it, or it was freed already; nothing changes.
    pub fn free_poses(&mut self, range: PoseRange) {
        if !self.faults[3] {
            let named = self.run(range);
            if named != 0 {
                crate::refusal::live_poses(self.producer, range.first, named);
            }
        }
        self.poses.give_run(range);
    }

    /// Rewrites vertices of a geometry, from vertex `first`.
    ///
    /// # Panics
    /// When `bytes` is not whole vertices, or runs past the geometry's end.
    pub fn vertices(&mut self, geometry: GeometryId, first: u32, bytes: &[u8]) {
        self.renderer(geometry.2);
        if !self.faults[3] && geometry.1 != self.owner {
            crate::refusal::foreign_geometry();
        }
        let vertices = &mut self.geometry[geometry.0 as usize].vertices;
        let stride = vertices.stride();
        let count = (bytes.len() / stride) as u32;
        if !bytes.len().is_multiple_of(stride) || first + count > vertices.len() {
            crate::refusal::vertices_range(self.producer, bytes.len(), first, vertices.len());
        }
        for (at, vertex) in bytes.chunks_exact(stride).enumerate() {
            self.counters.bytes_uploaded += vertices.set(first + at as u32, vertex);
        }
        // Each view whose last frame drew the geometry from the world scope
        // wakes, as an overlay that drew it does; a view that never drew it sleeps.
        let drawn = |scope| self.store.len(scope) > 0;
        if drawn(None) {
            crate::records::wake_world(self.world_views, (self.owner, geometry.0), self.shared);
        }
        let geometry = &self.geometry[geometry.0 as usize];
        let overlays = geometry.scopes.iter().filter(|scope| drawn(scope.0));
        self.shared.extend(overlays);
    }
}
