use super::*;

impl<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static> PagedMap<K, V> {
    /// Streams ascending distinct probes with a bounded scan before seeking past a gap.
    /// The returned row hint can be passed to `insert_hinted` even after structural edits.
    pub fn sorted_reader(&self) -> impl FnMut(&K) -> Option<(V, u32)> + '_ {
        self.check();
        let mut entries = self.index.range(None, false).peekable();
        move |key| {
            for _ in 0..4 {
                let &(stored, _) = entries.peek()?;
                if stored >= key {
                    break;
                }
                entries.next();
            }
            if entries.peek().is_some_and(|(k, _)| *k < key) {
                entries = self.index.range(Some(key), false).peekable();
            }
            entries
                .next_if(|(k, _)| *k == key)
                .map(|(k, &slot)| (*self.at(k, slot).1, slot))
        }
    }
    /// Applies changed rows in delivery order. A run of valid hints needs one page guard.
    /// Structural edits, stale hints and sets take the ordinary keyed insertion path.
    pub fn insert_hinted(&mut self, edits: impl Iterator<Item = (K, V, u32)>) {
        self.check();
        self.poisoned = true;
        let mut edits = edits.peekable();
        while let Some(&(key, value, start)) = edits.peek() {
            if let Some(rows) = self
                .rows
                .as_mut()
                .filter(|r| r.get(start).is_some_and(|v| v.key == key))
            {
                let mut page = rows.write_page(start).unwrap();
                while let Some(&(k, v, hint)) = edits.peek() {
                    let Some(row) = hint
                        .checked_sub(start)
                        .and_then(|i| page.get_mut(i as usize))
                    else {
                        break;
                    };
                    if row.key != k {
                        break;
                    }
                    row.value = v;
                    edits.next();
                }
            } else {
                self.insert_row(key, value);
                edits.next();
            }
        }
        self.poisoned = false;
    }
}
