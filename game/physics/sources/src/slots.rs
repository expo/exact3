//! Candidate numbers live for a solve. Only accepted manifolds retain a name.
use super::*;
use exact_game_core::{Data, PagedMap};
use exact_game_physics_core::ManifoldKey;
use rigid::{Part, PartFeature, PartGeometry, Patch};

#[derive(Clone, Copy, PartialEq, Data)]
#[data(name = "exact.physics.obstacle_slot")]
struct Slot {
    index: u32,
    users: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Data)]
#[data(name = "exact.physics.obstacle_feature")]
struct FarFeature {
    block: [i64; 2],
    ordinal: u32,
}
impl FarFeature {
    fn of(part: Part, ordinal: u32) -> Option<Self> {
        if ordinal == PartFeature::FACE {
            return None;
        }
        let low = [(ordinal >> 13) & 8191, ordinal & 8191];
        let block = std::array::from_fn(|i| {
            let cell = i64::from(part.as_cell()[i]);
            let coord = cell + (i64::from(low[i]) - cell).rem_euclid(8192);
            (coord + 4096).div_euclid(8192)
        });
        (block != [0, 0]).then_some(Self { block, ordinal })
    }
}
/// A body part can meet several source planes. Each accepted part-pair and
/// patch keeps one row, independent of how many cells supplied the face.
#[derive(Clone, Copy, PartialEq, Data)]
#[data(name = "exact.physics.obstacle_contact_names")]
struct Contact {
    patch: Patch,
    far: [Option<FarFeature>; 4],
}
#[derive(Clone, Default, PartialEq, Data)]
#[data(name = "exact.physics.obstacle_slots")]
pub struct Slots {
    assigned: PagedMap<Patch, Slot>,
    far: PagedMap<FarFeature, Slot>,
    parts: PagedMap<ManifoldKey, Contact>,
}
impl Slots {
    pub fn rows(&self) -> u64 {
        self.parts.len() as u64 + self.assigned.len() as u64 + self.far.len() as u64
    }
    pub fn get(&self, patch: Patch) -> Option<u32> {
        self.assigned.get(&patch).map(|s| s.index)
    }
    pub(crate) fn patches(g: &PartGeometry) -> [Option<Patch>; 6] {
        let mut next = [None; 6];
        let mut n = 0;
        for piece in 0..g.pieces() {
            for f in 0..6 {
                if let Some(patch) = g.patch(piece, f) {
                    if !next.contains(&Some(patch)) {
                        next[n] = Some(patch);
                        n += 1;
                    }
                }
            }
        }
        next
    }
    pub(crate) fn valid(&self, owner: Entity) -> bool {
        let mut patches = Vec::new();
        let mut features = Vec::new();
        for (k, c) in self.parts.iter() {
            let Some(source) = end(owner, *k) else {
                return false;
            };
            if k.low >= k.high
                || self.get(c.patch) != Some([k.low_subshape, k.high_subshape][source])
            {
                return false;
            }
            patches.push(c.patch);
            for (i, &f) in c.far.iter().enumerate() {
                if let Some(f) = f {
                    if c.far[..i].contains(&None) || c.far[..i].contains(&Some(f)) {
                        return false;
                    }
                    features.push(f);
                }
            }
        }
        counts(&self.assigned, patches, 0, u32::MAX - 2)
            && counts(&self.far, features, PartFeature::FACE + 1, u32::MAX)
            && self
                .far
                .iter()
                .all(|(f, _)| f.block != [0, 0] && f.ordinal < PartFeature::FACE)
    }
}
fn end(owner: Entity, k: ManifoldKey) -> Option<usize> {
    [k.low, k.high].iter().position(|e| e.to_entity() == owner)
}
fn counts<K: Data + Copy + Ord>(
    map: &PagedMap<K, Slot>,
    mut users: Vec<K>,
    lo: u32,
    hi: u32,
) -> bool {
    users.sort_unstable();
    let mut groups = users.chunk_by(|a, b| a == b);
    let mut occupied = Vec::new();
    for (&name, slot) in map.iter() {
        if !(lo..=hi).contains(&slot.index)
            || groups
                .next()
                .is_none_or(|g| g[0] != name || g.len() as u64 != slot.users)
        {
            return false;
        }
        occupied.push(slot.index);
    }
    occupied.sort_unstable();
    groups.next().is_none() && occupied.windows(2).all(|p| p[0] != p[1])
}
/// Look up live names directly. Build the occupied-number list only when a
/// candidate needs a new number. All passes share this allocation.
struct Numbers<K> {
    added: Vec<(K, u32)>,
    occupied: Option<Vec<u32>>,
    next: u64,
    high: u64,
}
impl<K> Numbers<K> {
    fn new(first: u32) -> Self {
        Self {
            added: Vec::new(),
            occupied: None,
            next: first.into(),
            high: first.into(),
        }
    }
}
impl<K: Data + Ord + Copy> Numbers<K> {
    fn assign(
        &mut self,
        live: &PagedMap<K, Slot>,
        key: K,
        last: u32,
        owner: Entity,
    ) -> Result<u32, Refusal> {
        if let Some(s) = live.get(&key) {
            return Ok(s.index);
        }
        let at = match self.added.binary_search_by_key(&key, |p| p.0) {
            Ok(i) => return Ok(self.added[i].1),
            Err(i) => i,
        };
        let occupied = self.occupied.get_or_insert_with(|| {
            let mut ids: Vec<_> = live.iter().map(|(_, s)| s.index).collect();
            ids.sort_unstable();
            ids
        });
        while self.next <= u64::from(last) && occupied.binary_search(&(self.next as u32)).is_ok() {
            self.next += 1;
        }
        if self.next > u64::from(last) {
            return Err(Refusal::PatchSlots { owner });
        }
        let id = self.next as u32;
        self.next += 1;
        self.high = self
            .next
            .max(occupied.last().map_or(0, |i| u64::from(*i) + 1));
        self.added.insert(at, (key, id));
        Ok(id)
    }
}
pub struct Names {
    patches: Numbers<Patch>,
    features: Numbers<FarFeature>,
    named: Vec<(u32, FarFeature)>,
}
impl Default for Names {
    fn default() -> Self {
        Self {
            patches: Numbers::new(0),
            features: Numbers::new(PartFeature::FACE + 1),
            named: Vec::new(),
        }
    }
}
impl Names {
    pub fn after_patches(&self, slots: &Slots) -> u32 {
        if self.patches.occupied.is_some() {
            self.patches.high as u32
        } else {
            slots
                .assigned
                .iter()
                .map(|(_, s)| s.index + 1)
                .max()
                .unwrap_or(0)
        }
    }
    pub fn patch(&mut self, slots: &Slots, owner: Entity, p: Patch) -> Result<u32, Refusal> {
        self.patches.assign(&slots.assigned, p, u32::MAX - 2, owner)
    }
    pub fn feature(
        &mut self,
        slots: &Slots,
        owner: Entity,
        part: Part,
        f: &mut PartFeature,
    ) -> Result<(), Refusal> {
        if let Some(key) = FarFeature::of(part, f.ordinal) {
            let id = self.features.assign(&slots.far, key, u32::MAX, owner)?;
            if let Err(i) = self.named.binary_search_by_key(&id, |p| p.0) {
                self.named.insert(i, (id, key));
            }
            f.ordinal = id;
        }
        Ok(())
    }
}
fn release<K: Data + Ord + Copy>(map: &mut PagedMap<K, Slot>, key: K) {
    let mut s = *map.get(&key).unwrap();
    if s.users == 1 {
        map.remove(&key);
    } else {
        s.users -= 1;
        map.insert(key, s);
    }
}
fn retain<K: Data + Ord + Copy>(map: &mut PagedMap<K, Slot>, key: K, index: u32) {
    let users = map.get(&key).map_or(1, |s| s.users + 1);
    map.insert(key, Slot { index, users });
}
impl Slots {
    pub fn retire_contact(&mut self, k: ManifoldKey) -> bool {
        let slots = self;
        let Some(old) = slots.parts.get(&k).copied() else {
            return false;
        };
        slots.parts.remove(&k);
        release(&mut slots.assigned, old.patch);
        for f in old.far.into_iter().flatten() {
            release(&mut slots.far, f);
        }
        true
    }
    pub fn contact(
        &mut self,
        k: ManifoldKey,
        patch: Patch,
        names: &Names,
        features: &[[u32; 2]],
        end: usize,
    ) -> bool {
        let mut contact = Contact {
            patch,
            far: [None; 4],
        };
        let mut ids = [0; 4];
        let mut n = 0;
        for f in features {
            let id = f[end];
            if id <= PartFeature::FACE || ids[..n].contains(&id) {
                continue;
            }
            let at = names.named.binary_search_by_key(&id, |p| p.0).unwrap();
            contact.far[n] = Some(names.named[at].1);
            ids[n] = id;
            n += 1;
        }
        if self.parts.get(&k) == Some(&contact) {
            return false;
        }
        self.retire_contact(k);
        let slots = self;
        let index = [k.low_subshape, k.high_subshape][end];
        retain(&mut slots.assigned, patch, index);
        for (key, id) in contact.far.into_iter().flatten().zip(ids) {
            retain(&mut slots.far, key, id);
        }
        slots.parts.insert(k, contact);
        true
    }
}

#[cfg(test)]
#[path = "slots_tests.rs"]
mod tests;
