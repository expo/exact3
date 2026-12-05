use exact_scene_schema::dom::{IdMap, NodeKey};
use exact_style_api::css::paint_order as po;

pub(super) type Paint = (po::Own, bool, bool, usize);

#[derive(Debug)]
pub(crate) struct Slot {
    pub id: u32,
    key: NodeKey,
    pub parent: Option<u32>,
    pub ordinal: usize,
    pub paint: Option<Paint>,
    pub potentials: Option<po::Potentials>,
}

/// Held allocations, including paint-only nodes, resolve in either direction.
/// A receipt for a freed allocation must still find that published generation.
#[derive(Debug, Default)]
pub(crate) struct Slots {
    by_index: IdMap<u32, u32>,
    rows: IdMap<u32, Slot>,
}

impl Slots {
    #[cfg(test)]
    pub(super) fn storage(&self) -> (usize, usize, usize) {
        (self.rows.len(), self.rows.capacity(), std::mem::size_of::<(u32, Slot)>())
    }

    /// The number of held rows, for the canonical projection.
    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn by_key(&self, key: NodeKey) -> Option<&Slot> {
        self.get(*self.by_index.get(&key.index)?).filter(|row| row.key == key)
    }

    pub fn get(&self, id: u32) -> Option<&Slot> {
        self.rows.get(&id)
    }

    pub fn potentials(&self, id: u32, key: NodeKey) -> Option<po::Potentials> {
        self.get(id).filter(|row| row.key == key)?.potentials
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Slot> {
        self.rows.get_mut(&id)
    }

    pub fn remove(&mut self, id: u32) {
        if let Some(row) = self.rows.remove(&id) {
            self.by_index.remove(&row.key.index);
            if self.rows.is_empty() {
                *self = Self::default();
            }
        }
    }

    pub fn put(&mut self, id: u32, key: NodeKey) -> &mut Slot {
        if self.rows.get(&id).is_none_or(|row| row.key != key) {
            self.remove(id);
            if let Some(previous) = self.by_index.insert(key.index, id) {
                self.rows.remove(&previous);
            }
        }
        self.rows.entry(id).or_insert(Slot {
            id,
            key,
            parent: None,
            ordinal: 0,
            paint: None,
            potentials: None,
        })
    }
}
