//! The world, as a tick sees it.

use crate::chance::{self, RollKey};
use crate::data::{self, Data};
use crate::engine::EngineKey;
use crate::hier::{self, Hier};
use crate::outbox::{CueKey, CueKind, Message, Outbox};
use crate::registry::{Capability, GameBundle, GameQuery, Resource, Schema, Writable};
use crate::resources::{Res, ResMut, Resources};
use crate::Tick;
use exact_game_store::{Count, Entity, Fault, Mut, Query, Ref, Revision, Store, Stored};
use std::any::type_name;
use std::cell::RefCell;
use std::rc::Rc;

/// Entities, their saved and derived components, resources, the tick, chance, and
/// what leaves a tick.
///
/// Reads and writes of rows go through `&self` and are checked as they are made, so
/// a loop over one query may read other rows. What changes which entities and
/// components exist takes `&mut self`. `present` and `view` are given a
/// [`crate::Read`], which has no way to write.
///
/// Everything it reads is a function of saved state, so a tick reads the same
/// after a load as in a continuous run: it has no marks and no pages
/// ([`crate::engine`]). It writes saved components and the derived ones a game
/// keeps ([`Writable`]); an engine-owned component is written by its step alone.
pub struct World {
    pub(crate) scratch: crate::scratch::Scratches,
    pub(crate) store: Store,
    pub(crate) schema: Rc<Schema>,
    pub(crate) resources: Resources,
    pub(crate) tick: u64,
    pub(crate) seed: u64,
    pub(crate) outbox: RefCell<Outbox>,
    /// Entities whose pose broke since the last present: spawned, teleported, or
    /// under one that was, or reparented.
    pub(crate) breaks: RefCell<Vec<Entity>>,
    pub(crate) hier: Hier,
    pub(crate) capabilities: Vec<Box<dyn Capability>>,
    /// The simulation's key, for the core's own steps.
    pub(crate) key: EngineKey,
    /// The revision up to which world poses follow transforms and parents.
    pub(crate) posed: Revision,
    #[cfg(debug_assertions)]
    pub(crate) pose_admissions: std::cell::Cell<u64>,
}

impl World {
    pub(crate) fn new(schema: Rc<Schema>, mut store: Store, seed: u64) -> World {
        crate::pose::bind_fallback(&mut store);
        World {
            scratch: Default::default(),
            resources: Resources::new(&schema),
            capabilities: schema
                .registration
                .capabilities
                .iter()
                .map(|(list, make, _)| make(EngineKey::of(*list)))
                .collect(),
            key: EngineKey::of(Some(crate::pose::list().id)),
            store,
            schema,
            tick: 0,
            seed,
            outbox: RefCell::default(),
            breaks: RefCell::default(),
            hier: Hier::default(),
            posed: Revision(0),
            #[cfg(debug_assertions)]
            pose_admissions: Default::default(),
        }
    }

    /// Calls the boundary hooks, where a capability registered one. Kept out of
    /// line: a game that registers none pays one call and one test per boundary.
    #[inline(never)]
    pub(crate) fn boundary(&mut self) {
        if let Some(boundary) = self.schema.registration.boundary {
            boundary(self);
        }
    }

    /// Calls each capability's boundary hook, in registration order
    /// ([`crate::Registration::capability_with_boundary`]), with the store
    /// read-only: a hook that writes the world panics. The capabilities are
    /// put back before a panic unwinds past them, so none is dropped by it.
    pub(crate) fn boundaries(w: &mut World) {
        struct Taken<'w> {
            world: &'w mut World,
            capabilities: Vec<Box<dyn Capability>>,
        }
        impl Drop for Taken<'_> {
            fn drop(&mut self) {
                self.world.capabilities = std::mem::take(&mut self.capabilities);
            }
        }
        let schema = w.schema.clone();
        let capabilities = std::mem::take(&mut w.capabilities);
        let taken = &mut Taken {
            world: w,
            capabilities,
        };
        let world = &*taken.world;
        let _read_only = (!world.store.frozen()).then(|| world.store.read_only());
        for (at, (_, _, hook)) in schema.registration.capabilities.iter().enumerate() {
            if let Some(hook) = hook {
                hook(&mut *taken.capabilities[at], world);
            }
        }
    }

    /// A resource, read, or `None` where it is not set.
    pub fn try_resource<R: Resource>(&self) -> Option<Res<'_, R>> {
        self.resources.try_get()
    }

    /// Brings every world pose up to the transforms and parents written so far:
    /// the pose step, for what changed since it last ran. It runs after every tick;
    /// a tick calls it to read a pose it has just moved, or to ask a capability
    /// that reads world poses about it.
    pub fn propagate(&mut self) {
        let read = self.store.revision();
        hier::propagate(self, self.posed);
        self.posed = read;
    }

    /// A new entity with a bundle's components: one component, or a tuple. It takes
    /// the lowest free index, and its pose is a break.
    ///
    /// A bundle is one of the engine's: a game cannot write one, so nothing it
    /// writes is handed the store, where it could change the hierarchy past its
    /// operations.
    ///
    /// ```compile_fail,E0277
    /// struct Rogue;
    /// impl exact_game_core::Bundle for Rogue {
    ///     fn insert(self, store: &mut exact_game_store::Store, e: exact_game_core::Entity) {
    ///         store.despawn(e);
    ///     }
    /// }
    /// ```
    ///
    /// ```
    /// use exact_game_core::{math::Pose, Transform, World};
    /// fn tick(w: &mut World) {
    ///     w.spawn((Transform(Pose::IDENTITY),));
    /// }
    /// ```
    pub fn spawn(&mut self, bundle: impl GameBundle) -> Entity {
        let entity = self.store.spawn(bundle);
        self.hier.breaks.get_mut().push(entity);
        entity
    }

    /// Removes an entity, its components and its descendants, each after its own
    /// descendants ([`World::descendants`] reversed). False when the handle is
    /// stale.
    #[track_caller]
    pub fn despawn(&mut self, entity: Entity) -> bool {
        hier::despawn(self, entity)
    }

    /// Sets a component on an entity, replacing the one it had.
    #[track_caller]
    pub fn insert<C: Writable>(&mut self, entity: Entity, value: C) {
        self.store.insert(entity, value);
    }

    /// Takes a component off an entity.
    #[track_caller]
    pub fn remove<C: Writable>(&mut self, entity: Entity) -> Option<C> {
        self.store.remove(entity)
    }

    /// Whether the handle names an entity that is alive.
    pub fn alive(&self, entity: Entity) -> bool {
        self.store.alive(entity)
    }

    /// Whether an entity has a component.
    pub fn has<C: Stored>(&self, entity: Entity) -> bool {
        self.store.has::<C>(entity)
    }

    /// How many entities are alive.
    pub fn len(&self) -> usize {
        self.store.len()
    }

    pub fn is_empty(&self) -> bool {
        self.store.is_empty()
    }

    /// An entity's component, read. `None` when the entity is stale or lacks it.
    #[track_caller]
    pub fn get<C: Stored>(&self, entity: Entity) -> Option<Ref<'_, C>> {
        self.store.get(entity)
    }

    /// An entity's component, held for writing. Its first mutable dereference
    /// marks the row; `set_if_neq` marks only on a difference.
    #[track_caller]
    pub fn get_mut<C: Writable>(&self, entity: Entity) -> Option<Mut<'_, C>> {
        self.store.get_mut(entity)
    }

    /// As [`World::get`], failing by naming the entity and the component.
    #[track_caller]
    pub fn require<C: Stored>(&self, entity: Entity) -> Ref<'_, C> {
        self.store.require(entity)
    }

    /// As [`World::get_mut`], failing by naming the entity and the component.
    #[track_caller]
    pub fn require_mut<C: Writable>(&self, entity: Entity) -> Mut<'_, C> {
        self.store.require_mut(entity)
    }

    /// A query over a tuple of `&C`, `&mut C` and `Option<&C>`, in entity order.
    /// Iterate it with `.iter()`; each row comes with its entity.
    #[track_caller]
    pub fn query<Q: GameQuery>(&self) -> Query<'_, Q> {
        self.store.query()
    }

    /// A resource, read.
    #[track_caller]
    pub fn resource<R: Resource>(&self) -> Res<'_, R> {
        self.resources.get()
    }

    /// A resource, held for writing.
    #[track_caller]
    pub fn resource_mut<R: Resource>(&self) -> ResMut<'_, R> {
        self.resources.get_mut(&self.store)
    }

    /// Sets a resource.
    #[track_caller]
    pub fn insert_resource<R: Resource>(&mut self, value: R) {
        let revision = self.store.mark();
        self.resources.insert(value, revision, self.store.work());
    }

    /// The tick being run: the number of ticks before it.
    pub fn tick(&self) -> Tick {
        Tick(self.tick)
    }

    /// Ticks a second.
    pub fn hz(&self) -> u32 {
        self.schema.registration.hz
    }

    /// One fixed step, in seconds.
    pub fn dt(&self) -> f32 {
        1.0 / self.hz() as f32
    }

    /// A roll addressed by a key and a purpose in this tick: the same address gives
    /// the same value, and no other roll moves it. A key is an [`Entity`], a `u64`
    /// or a `&str`. A game that wants a sequence stores a counter.
    pub fn roll(&self, key: impl RollKey, purpose: &str) -> u64 {
        self.roll_n(key, purpose, 0)
    }

    /// The `i`th roll at an address.
    pub fn roll_n(&self, key: impl RollKey, purpose: &str, i: u32) -> u64 {
        chance::roll(self.seed, purpose, key.words(), self.tick, i)
    }

    #[track_caller]
    fn leaving(&self, what: &str) {
        assert!(
            !self.store.frozen(),
            "{what} is emitted in `tick`; `present` and `view` only read the world"
        );
    }

    /// Appends a message to the app. It leaves once its tick is confirmed.
    #[track_caller]
    pub fn emit(&self, topic: &str, value: impl Data) {
        self.leaving("a message");
        self.store.work().add(Count::Messages, 1);
        let message = Message {
            tick: self.tick(),
            topic: topic.to_owned(),
            payload: data::encode(&value),
        };
        self.outbox.borrow_mut().message(message);
    }

    /// Appends a cue: a one-shot effect of a declared kind, from a source. It
    /// leaves once its tick is confirmed, once, by the key returned.
    #[track_caller]
    pub fn cue(&self, kind: CueKind, source: Option<Entity>, payload: impl Data) -> CueKey {
        self.leaving("a cue");
        assert!(
            self.schema.has_cue(kind),
            "the cue kind `{}` is in no registered list; add it to `cues:` in its crate's \
             `components!`",
            kind.name
        );
        let (work, mut steps) = (self.store.work(), 0);
        work.add(Count::Cues, 1);
        let seeds = (
            work.fault(Fault::CountEveryCue),
            work.fault(Fault::SearchCueHistory),
        );
        let key = self.outbox.borrow_mut().cue(
            (self.tick(), kind.id, source),
            data::encode(&payload),
            (seeds, &mut steps),
        );
        work.add(Count::CueSteps, steps);
        key
    }

    /// Marks a break on an entity's pose and on its subtree's: presentation does
    /// not interpolate across this tick's write. A spawn and a change of parent are
    /// breaks without being asked. The epoch advances after the tick, where
    /// presentation reads it ([`crate::Read::pose_epoch`]).
    pub fn teleport(&self, entity: Entity) {
        self.leaving("a break");
        self.hier.breaks.borrow_mut().push(entity);
    }

    fn capability_at<T: Capability>(&self) -> usize {
        let found = self.capabilities.iter().position(|c| c.as_any().is::<T>());
        found.unwrap_or_else(|| {
            panic!(
                "the capability `{}` is not registered; add it to the game's registration",
                type_name::<T>()
            )
        })
    }

    /// A registered capability's state.
    pub fn capability<T: Capability>(&self) -> &T {
        let at = self.capability_at::<T>();
        self.capabilities[at]
            .as_any()
            .downcast_ref()
            .expect("found by its type")
    }

    /// A registered capability's state, for writing.
    pub fn capability_mut<T: Capability>(&mut self) -> &mut T {
        let at = self.capability_at::<T>();
        self.capabilities[at]
            .as_any_mut()
            .downcast_mut()
            .expect("found by its type")
    }
}

impl World {
    /// Lends one writer and a reader copying the other rows of a `Copy` component.
    /// Read the current row through the writer; non-`Copy` rows use guarded access.
    pub fn for_each_with<C: Writable + Copy>(
        &self,
        each: impl for<'a> FnMut(Entity, Mut<'a, C>, exact_game_store::OtherRows<'a, C>),
    ) {
        self.store.for_each_with(each);
    }

    /// The roll [`World::roll`] makes at tick `at`, whatever tick this is: what a
    /// game that processes an event late (a garden brought forward after time
    /// away) draws for it, so it draws what the event's own tick would have.
    pub fn roll_at(&self, at: Tick, key: impl RollKey, purpose: &str) -> u64 {
        self.roll_n_at(at, key, purpose, 0)
    }

    /// The `i`th roll at an address at tick `at` ([`World::roll_at`]).
    pub fn roll_n_at(&self, at: Tick, key: impl RollKey, purpose: &str, i: u32) -> u64 {
        let at = match self.store.work().fault(Fault::RollAtWorldTick) {
            true => self.tick,
            false => at.0,
        };
        chance::roll(self.seed, purpose, key.words(), at, i)
    }
}
