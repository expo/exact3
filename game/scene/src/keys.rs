//! Keys found through a derived index (LLP 1183.004 K24), and rolled as their
//! paths (K26).
//!
//! The index from key to entity is this crate's capability's state: never saved,
//! hashed or put in a checkpoint. A lookup first brings it up to the world's
//! revision from the rows of [`Key`] marked since it last looked, written or
//! removed, so a spawn or a despawn costs the next lookup the rows it changed. A
//! restore, a load and a fork start it over, and it is built whole from the
//! column when next asked: their stores' revisions bound nothing it read. So its
//! answers are a function of the `Key` column alone.

use crate::Key;
use exact_game_core::data::{fnv1a, KeyMap};
use exact_game_core::engine::{self, EngineKey};
use exact_game_core::{Capability, Entity, Revision, RollKey, World};

/// A key rolls as its path (K4): `w.roll(key, p)` is `w.roll("west/light", p)`.
impl RollKey for Key {
    fn words(&self) -> [u64; 2] {
        [3, self.0]
    }
}

pub(crate) fn made(key: EngineKey) -> Box<dyn Capability> {
    Box::new(Keyed {
        key,
        index: Index::default(),
    })
}

/// The capability: the key it writes [`Key`] with, and the index.
pub(crate) struct Keyed {
    pub key: EngineKey,
    pub index: Index,
}

/// Each key's entity, and each keyed entity's key, read up to `since`.
#[derive(Default)]
pub(crate) struct Index {
    entities: KeyMap<u64, Entity>,
    keys: KeyMap<u32, u64>,
    since: Option<Revision>,
    #[cfg(debug_assertions)]
    pub work: std::cell::Cell<SpawnWork>,
    #[cfg(debug_assertions)]
    seeds: u32,
}

/// The work a spawn and the index count in a development build (LLP 1177.010
/// W10); zero in a release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpawnWork {
    /// Entities a spawn made.
    pub entities: u64,
    /// Rows a spawn decoded into staging.
    pub rows: u64,
    /// Bytes a spawn assembled: literals, spliced parameters, references.
    pub assembled: u64,
    /// Parameter records a spawn encoded, and bytes it converted.
    pub encoded: u64,
    pub converted: u64,
    /// Key bytes a spawn hashed.
    pub hashed: u64,
    /// Rows of `Key` the index read, and keys it added.
    pub visited: u64,
    pub inserts: u64,
    /// Times the index was built whole.
    pub rebuilds: u64,
}

/// A spawn's or the index's behaviour broken on purpose, for the check that
/// must refuse it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnSeed {
    /// The second node's rows left out.
    NodeSkipped,
    /// Each reference written as the entity of index and generation zero.
    ReferenceUnfilled,
    /// Each parameter hole filled with the next field's value.
    ParameterMisplaced,
    /// Entities taken in reverse node order.
    NodesReversed,
    /// Only the first half of the nodes made, rounded up.
    HalfSpawned,
    /// A child below a prefab's root keyed by its relative path alone.
    SuffixKeyed,
    /// Every row of the part assembled again for each node.
    PartPerNode,
    /// Each row converted again from its carried schema.
    ConvertsPart,
    /// The parameters encoded again for each row.
    ParamsPerRow,
    /// The index built whole at every lookup.
    RebuildEveryLookup,
}

impl Index {
    pub(crate) fn seeded(&self, _seed: SpawnSeed) -> bool {
        #[cfg(debug_assertions)]
        return self.seeds & 1 << _seed as u32 != 0;
        #[cfg(not(debug_assertions))]
        false
    }

    pub(crate) fn count(&self, _count: impl FnOnce(&mut SpawnWork)) {
        #[cfg(debug_assertions)]
        {
            let mut work = self.work.get();
            _count(&mut work);
            self.work.set(work);
        }
    }

    pub(crate) fn has(&self, id: u64) -> bool {
        self.entities.contains_key(id)
    }

    fn insert(&mut self, e: Entity, key: u64) {
        self.count(|w| w.inserts += 1);
        self.entities.insert(key, e);
        self.keys.insert(e.index, key);
    }

    /// Brings the index up to the world's revision: the rows of `Key` marked
    /// since it last looked, or the whole column where it has not looked since
    /// it was started over.
    fn refresh(&mut self, w: &World, key: &EngineKey) {
        let marks = engine::marks(w, key);
        let now = marks.revision();
        match self.since {
            Some(since) if !self.seeded(SpawnSeed::RebuildEveryLookup) => {
                for index in marks.marked::<Key>(since) {
                    self.count(|w| w.visited += 1);
                    if let Some(old) = self.keys.remove(index) {
                        self.entities.remove(old);
                    }
                }
                for e in marks.changed::<Key>(since) {
                    self.insert(e, w.require::<Key>(e).0);
                }
            }
            _ => {
                (self.entities, self.keys) = (KeyMap::new(), KeyMap::new());
                self.count(|w| w.rebuilds += 1);
                let mut found = Vec::new();
                w.query::<&Key>()
                    .for_each_entity(|e, k| found.push((e, k.0)));
                self.count(|w| w.visited += found.len() as u64);
                found.into_iter().for_each(|(e, k)| self.insert(e, k));
            }
        }
        self.since = Some(now);
    }
}

/// The index brought up to the world's revision, and the key it writes with.
pub(crate) fn refreshed(w: &mut World) -> EngineKey {
    let keyed = w.capability_mut::<Keyed>();
    let (key, mut index) = (keyed.key, std::mem::take(&mut keyed.index));
    index.refresh(w, &key);
    w.capability_mut::<Keyed>().index = index;
    key
}

/// The entities of a world by key path, brought up to date first (K24): what a
/// tick asks, never `present` or `view`, which reach no capability.
///
/// # Panics
/// When the scene capability is not registered ([`crate::register`]).
pub fn of(w: &mut World) -> Keys<'_> {
    refreshed(w);
    Keys {
        index: &w.capability::<Keyed>().index,
    }
}

/// A world's keyed entities ([`of`]).
pub struct Keys<'w> {
    index: &'w Index,
}

impl Keys<'_> {
    /// The entity whose key path is `path` (`"wall.west/light"`), if one is alive.
    pub fn keyed(&self, path: &str) -> Option<Entity> {
        self.key(Key(fnv1a(path.as_bytes())))
    }

    /// The entity that holds `key`, if one is alive.
    pub fn key(&self, key: Key) -> Option<Entity> {
        self.index.entities.get(key.0).copied()
    }

    /// How many entities have a key.
    pub fn len(&self) -> usize {
        self.index.entities.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.entities.is_empty()
    }
}

/// What spawns and the index counted: a development build's alone.
#[cfg(debug_assertions)]
pub fn work(w: &World) -> SpawnWork {
    w.capability::<Keyed>().index.work.get()
}

/// Breaks a spawn or the index on purpose: a development build's alone.
#[cfg(debug_assertions)]
pub fn inject(w: &mut World, seed: SpawnSeed) {
    w.capability_mut::<Keyed>().index.seeds |= 1 << seed as u32;
}

impl engine::DerivedCapability for Keyed {
    const NAME: &'static str = "scene";
    fn invalidate(&mut self) {
        self.index.since = None;
    }
}
