//! The engine's door: what a capability reaches and a game's tick does not. Every
//! function here takes an [`EngineKey`], which has no public constructor: the
//! simulation makes one for each capability as it makes the capability
//! ([`crate::Registration::capability`]), and holds one for the core's own steps.
//! A tick is given a world and no key.
//!
//! A game that writes a capability of its own is given a key with it, and takes
//! on the obligation [`marks`] states. That is a choice made by writing a
//! capability, not one a tick can make by accident. A capability keeps its key
//! private: a key a game can reach is history a tick can read.
//!
//! A tick's world has no history. What a world's marks record (its revision, the
//! rows marked since one, the changed subtrees) and which page slots its columns
//! hold are no function of saved state: a load marks every row once, a continuous
//! run marks each write, and a page emptied by removals stays where a load has
//! none. A tick that kept any of it would hash differently after a load, so
//! `World` has none of it. Presentation reads it through [`crate::Read`]:
//!
//! ```compile_fail,E0599
//! fn tick(w: &mut exact_game_core::World) {
//!     let _ = w.revision();
//! }
//! ```
//!
//! ```
//! fn present(w: &exact_game_core::Read) {
//!     let _ = w.revision();
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use exact_game_core::*;
//! fn tick(w: &mut World) {
//!     let _ = w.changed::<Transform>(Revision(0)).count();
//! }
//! ```
//!
//! ```
//! use exact_game_core::*;
//! fn present(w: &Read) {
//!     let _ = w.changed::<Transform>(Revision(0)).count();
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use exact_game_core::*;
//! fn tick(w: &mut World) {
//!     let _ = w.changed_subtrees(Revision(0));
//! }
//! ```
//!
//! ```
//! use exact_game_core::*;
//! fn present(w: &Read) {
//!     let _ = w.changed_subtrees(Revision(0));
//! }
//! ```
//!
//! ```compile_fail,E0599
//! use exact_game_core::*;
//! fn tick(w: &mut World) {
//!     let _ = w.pages::<Transform>().len();
//! }
//! ```
//!
//! ```
//! use exact_game_core::*;
//! fn present(w: &Read) {
//!     let _ = w.pages::<Transform>().len();
//! }
//! ```
//!
//! A tick is given no key, so the door is shut to it:
//!
//! ```compile_fail,E0061
//! use exact_game_core::*;
//! fn tick(w: &mut World) {
//!     let _ = engine::marks(w).changed_subtrees(Revision(0)).len();
//! }
//! ```
//!
//! ```
//! use exact_game_core::*;
//! struct Follow {
//!     key: engine::EngineKey,
//! }
//! impl Follow {
//!     fn step(&self, w: &World) -> usize {
//!         engine::marks(w, &self.key).changed_subtrees(Revision(0)).len()
//!     }
//! }
//! ```

use crate::hier::{self, HierFault};
use crate::registry::Owner;
use crate::world::World;
use exact_game_store::{Entity, ListId, Mut, Pages, Revision, Stored};
use std::any::type_name;
use std::ops::Range;

/// What opens the engine's door: held by one capability, or by the simulation for
/// the core's steps. Any key reads a world's [`marks`]. A key writes the
/// components of one list, the one its capability registered
/// ([`crate::Registration::capability`]), and nothing else; the simulation's key
/// writes the core's list.
///
/// A game cannot make one:
///
/// ```compile_fail,E0451
/// let _ = exact_game_core::engine::EngineKey { list: None };
/// ```
///
/// ```
/// use exact_game_core::{engine::EngineKey, *};
/// struct Follow {
///     key: EngineKey,
/// }
/// impl Capability for Follow {
///     fn name(&self) -> &'static str {
///         "follow"
///     }
///     fn checkpoint(&self) -> Box<dyn std::any::Any> {
///         Box::new(())
///     }
///     fn restore(&mut self, _: &dyn std::any::Any) {}
///     fn save(&self, _: &mut data::Writer) {}
///     fn load(&mut self, _: &mut data::Reader) -> Result<(), data::DecodeError> {
///         Ok(())
///     }
///     fn checkpoint_cost(&self) -> Cost {
///         Cost::Bytes(0)
///     }
///     fn as_any(&self) -> &dyn std::any::Any {
///         self
///     }
///     fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
///         self
///     }
/// }
/// let _ = Registration::new().capability(None, |key| Box::new(Follow { key }));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineKey {
    list: Option<ListId>,
}

impl EngineKey {
    /// The key of a capability that registered `list`, or none.
    pub(crate) const fn of(list: Option<ListId>) -> EngineKey {
        EngineKey { list }
    }
}

/// A world's marks and pages, for a capability whose step follows change.
///
/// The obligation: an answer a capability computes with marks, where a tick may
/// read it, equals the answer recomputed from saved state alone, and the
/// capability keeps a test that rebuilds its derived state and compares at every
/// tick across a load, a rollback and a fork. A capability has no step of its
/// own: its step runs in the game's tick, before anything there reads what it
/// derives. The hierarchy's step reads its marks here and keeps that test.
///
/// What a revision it keeps bounds after a `restore` depends on where the
/// derived state is kept:
/// - In the pages or in the capability's checkpoint, a restore brings it back as
///   the checkpoint held it, unmarked; and a checkpoint is taken between ticks,
///   when that state may still be the tick before's. So the capability computes
///   it all again after its `restore`.
/// - Outside the pages and outside the checkpoint, nothing brings it back. The
///   restore marks every row of each page it replaced, at a revision newer than
///   any read before it, and a page it did not replace keeps its marks. So the
///   kept revision still bounds what changed, and the capability refreshes from
///   the marks as it does after any write.
///
/// A fork and a load make each capability anew, over a store that counts
/// revisions of its own: no revision kept before them bounds anything there.
pub fn marks<'w>(w: &'w World, _key: &EngineKey) -> Marks<'w> {
    Marks { world: w }
}

/// The canonical digest of a saved resource, including whether it is set.
pub fn resource_digest<R: crate::Resource>(w: &World, _key: &EngineKey) -> u64 {
    w.resources.hash(
        w.resources.slot_index::<R>(),
        &mut crate::data::Writer::new(),
        true,
        &w.store,
    )
}

/// What a world's history records ([`marks`]).
#[derive(Clone, Copy)]
pub struct Marks<'w> {
    world: &'w World,
}

impl<'w> Marks<'w> {
    #[cfg(debug_assertions)]
    pub(crate) fn activity(&self, since: Revision) -> Vec<crate::Marked> {
        use crate::{Fault, Marked};
        let (world, work) = (self.world, self.world.store.work());
        let mut marked = Vec::new();
        let columns = world.store.columns().iter().zip(&world.schema.columns);
        for (column, entry) in columns.filter(|_| !work.fault(Fault::AwakeSkipsMarks)) {
            let (mut rows, mut entities) = (0, Vec::new());
            for (index, _) in column.marked(since.0) {
                rows += 1;
                if entities.len() < 8 {
                    entities.extend(world.store.at(index));
                }
            }
            if rows > 0 {
                let name = entry.name;
                marked.push(Marked {
                    name,
                    rows,
                    entities,
                });
            }
        }
        for (slot, entry) in world.schema.resources.iter().enumerate() {
            if world.resources.marked(slot, since) && !work.fault(Fault::AwakeSkipsMarks) {
                marked.push(Marked {
                    name: entry.name,
                    rows: 1,
                    entities: Vec::new(),
                });
            }
        }
        marked
    }

    /// The world's revision: a counter that advances at every marking write.
    pub fn revision(&self) -> Revision {
        self.world.store.revision()
    }

    /// The current identity at a marked row, if the entity still lives.
    pub fn entity(&self, index: u32) -> Option<Entity> {
        self.world.store.at(index)
    }

    /// The entities whose `C` was marked after `since`, in entity order. Each
    /// consumer keeps the revision it has read up to. Nothing is allocated.
    pub fn changed<C: Stored>(&self, since: Revision) -> impl Iterator<Item = Entity> + 'w {
        self.world.store.changed::<C>(since)
    }

    /// The index of each row of `C` marked after `since`, written or removed, in
    /// index order: what a consumer reads to see a row leave. A page a restore
    /// replaced yields every row it holds. Nothing is allocated.
    pub fn marked<C: Stored>(&self, since: Revision) -> impl Iterator<Item = u32> + 'w {
        self.world.store.marked::<C>(since)
    }

    /// Changed hierarchy links, including edits awaiting propagation.
    pub fn marked_links(&self, since: Revision) -> impl Iterator<Item = u32> + 'w {
        self.marked::<crate::hier::Links>(since)
    }

    /// Allocator marks, including deaths and index reuse, with each current identity.
    pub fn marked_entities(
        &self,
        since: Revision,
    ) -> impl Iterator<Item = (u32, Option<Entity>)> + 'w {
        self.world.store.marked_entities(since)
    }

    /// Each page of `C` with a row marked after `since`: its number, and the rows
    /// from its first marked row to its last, so a consumer can copy one run a
    /// page from [`Marks::pages`].
    pub fn changed_pages<C: Stored>(
        &self,
        since: Revision,
    ) -> impl Iterator<Item = (usize, Range<usize>)> + 'w {
        self.world.store.changed_pages::<C>(since)
    }

    /// The roots of the subtrees the hierarchy's step changed after `since`, in
    /// entity order: each once, and none under another. A change is a pose written
    /// or taken off, or a subtree moved, an entity with no pose among them; after a
    /// restore, every entity a replaced page holds reads as changed. A despawned
    /// entity is not yielded: its handle is stale.
    pub fn changed_subtrees(&self, since: Revision) -> Vec<Entity> {
        hier::changed_subtrees(self.world, since)
    }

    /// `C`'s column, held for reading page by page: the rows of entities
    /// `page * rows..`, in index order, present or not.
    #[track_caller]
    pub fn pages<C: Stored>(&self) -> Pages<'w, C> {
        self.world.store.pages()
    }
}

/// Refuses a write through this door to a component of a list the key's
/// capability did not register, naming the component and the list's owner.
#[track_caller]
fn owned<C: Stored>(w: &World, key: &EngineKey) {
    if key.list == Some(C::LIST) || w.hier.fault(HierFault::DoorIgnoresKey) {
        return;
    }
    let name = type_name::<C>();
    match w.schema.owner(C::LIST) {
        Owner::Core => panic!(
            "`{name}` is the hierarchy's: its step writes it after each tick, and nothing \
             else does; write the transforms and parents it is derived from"
        ),
        Owner::Capability(capability) => panic!(
            "`{name}` is the capability `{capability}`'s: only the key that capability was \
             made with writes it through the engine's door; write it from that capability"
        ),
        Owner::None => panic!(
            "`{name}` is in no list a capability registered, so no key writes it through \
             the engine's door; a game writes its own components through `World`, and a \
             capability registers the list it writes (`Registration::capability`)"
        ),
    }
}

/// Sets a component of the key's list on an entity: an engine-owned one, which a
/// game reads and cannot write, among them ([`crate::Writable`]). Any other list's
/// component is refused before the write, naming it and its owner.
#[track_caller]
pub fn insert<C: Stored>(w: &mut World, key: &EngineKey, e: Entity, value: C) {
    owned::<C>(w, key);
    w.store.insert(e, value);
}

/// Takes a component of the key's list off an entity, as [`insert`] sets one.
#[track_caller]
pub fn remove<C: Stored>(w: &mut World, key: &EngineKey, e: Entity) -> Option<C> {
    owned::<C>(w, key);
    w.store.remove(e)
}

/// A component of the key's list held for writing, as [`insert`] sets one.
#[track_caller]
pub fn get_mut<'w, C: Stored>(w: &'w World, key: &EngineKey, e: Entity) -> Option<Mut<'w, C>> {
    owned::<C>(w, key);
    w.store.get_mut(e)
}

/// A capability whose entire continuation is already in saved columns and resources.
pub trait DerivedCapability: 'static {
    const NAME: &'static str;
    /// Invalidate every derived value that cannot survive a restore or load.
    fn invalidate(&mut self);
}

impl<T: DerivedCapability> crate::Capability for T {
    fn name(&self) -> &'static str {
        Self::NAME
    }
    fn checkpoint(&self) -> Box<dyn std::any::Any> {
        Box::new(())
    }
    fn checkpoint_cost(&self) -> crate::Cost {
        crate::Cost::Bytes(0)
    }
    fn restore(&mut self, _: &dyn std::any::Any) {
        self.invalidate();
    }
    fn save(&self, _: &mut crate::data::Writer) {}
    fn load(&mut self, _: &mut crate::data::Reader) -> Result<(), crate::data::DecodeError> {
        self.invalidate();
        Ok(())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
