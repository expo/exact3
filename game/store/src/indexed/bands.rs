//! The ordered key ranges of a slot index. Only ranges with an edit have a spare to settle.
use crate::PreparedMap;
use exact_game_data::KeyMap;

struct Band<K> {
    rows: PreparedMap<K, usize>,
    listed: bool,
}

pub(super) struct Bands<K> {
    pub key: fn(&K) -> u64,
    pages: KeyMap<u64, Band<K>>,
    edited: Vec<u64>,
    pub len: usize,
    #[cfg(debug_assertions)]
    replayed: u64,
    #[cfg(debug_assertions)]
    pub visits: u64,
}

impl<K: Ord + Clone> Bands<K> {
    pub fn new(key: fn(&K) -> u64) -> Self {
        Self {
            key,
            pages: KeyMap::new(),
            edited: Vec::new(),
            len: 0,
            #[cfg(debug_assertions)]
            replayed: 0,
            #[cfg(debug_assertions)]
            visits: 0,
        }
    }

    #[cfg(debug_assertions)]
    pub fn comparisons(&self) -> u64 {
        self.pages.comparisons()
    }

    pub fn read(&self, key: &K) -> Option<&PreparedMap<K, usize>> {
        Some(&self.pages.get((self.key)(key))?.rows)
    }

    pub fn edit(&mut self, id: u64) -> &mut PreparedMap<K, usize> {
        if !self.pages.contains_key(id) {
            self.pages.set(
                id,
                Band {
                    rows: PreparedMap::default(),
                    listed: false,
                },
            );
        }
        let band = self.pages.get_mut(id).unwrap();
        if !band.listed {
            self.edited.push(id);
            band.listed = true;
        }
        &mut band.rows
    }

    pub fn following(&self, key: &K) -> Option<(&K, &usize)> {
        let mut next = (self.key)(key).checked_add(1)?;
        loop {
            let (id, band) = self.pages.lower_bound(next)?;
            if let Some(pair) = band.rows.first_key_value() {
                return Some(pair);
            }
            next = id.checked_add(1)?;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &usize)> {
        self.pages.iter().flat_map(|(_, band)| band.rows.iter())
    }

    pub fn commit(&mut self, epoch: u64) {
        for &id in &self.edited {
            let rows = &mut self.pages.get_mut(id).unwrap().rows;
            let before = rows.len();
            #[cfg(debug_assertions)]
            {
                self.visits += 1;
                self.replayed += rows.take_replayed();
            }
            rows.commit(epoch);
            self.len = self.len - before + rows.len();
        }
    }

    pub fn settle(&mut self) {
        while let Some(&id) = self.edited.last() {
            let page = self.pages.get_mut(id).unwrap();
            page.rows.settle();
            #[cfg(debug_assertions)]
            {
                self.replayed += page.rows.take_replayed();
            }
            page.listed = false;
            self.edited.pop();
            if page.rows.is_empty() {
                self.pages.erase(id);
            }
        }
        crate::contract(&mut self.edited, self.pages.len());
    }

    pub fn take_replayed(&mut self) -> u64 {
        #[cfg(debug_assertions)]
        return std::mem::take(&mut self.replayed);
        #[cfg(not(debug_assertions))]
        0
    }
}

impl<K: Ord + Clone> Clone for Bands<K> {
    fn clone(&self) -> Self {
        let mut copy = Self::new(self.key);
        for (id, page) in self.pages.iter().filter(|(_, p)| !p.rows.is_empty()) {
            copy.pages.set(
                id,
                Band {
                    rows: page.rows.clone(),
                    listed: false,
                },
            );
        }
        copy.len = self.len;
        copy
    }
}
