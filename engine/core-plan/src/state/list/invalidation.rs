use super::*;

impl List {
    /// Invalidate only the mounted rows that read a changed cell when a strict subset
    /// of mounted rows depend on `changed` and no offscreen measured row reads `changed`
    /// (e.g. a streaming tail message or inline widget cell), avoiding O(N) whole-index
    /// invalidation (`LLP 1210.000` D6.3, S1).
    pub(super) fn invalidate_for_changes(
        &mut self,
        old: &List,
        index: &mut SizeIndex,
        changed: &BTreeSet<usize>,
    ) -> Result<(), IndexError> {
        let mut mounted_rows = 0usize;
        let mut dirty_indices = Vec::new();
        for m in &old.mounted {
            if let Child::Row(i) = m.child {
                mounted_rows += 1;
                if !m.reads.is_disjoint(changed) {
                    dirty_indices.push(i);
                }
            }
        }
        let offscreen_depends = changed.iter().any(|&cell| {
            let total = old
                .measured_reads
                .cells
                .get(cell as u64)
                .copied()
                .unwrap_or(0);
            if total == 0 {
                return false;
            }
            let mounted_measured = old
                .mounted
                .iter()
                .filter(|m| {
                    matches!(m.child, Child::Row(i) if old
                        .measured_reads
                        .rows
                        .get(i as u64)
                        .is_some_and(|r| r.contains(&cell)))
                })
                .count();
            total > mounted_measured
        });
        if mounted_rows > 1
            && !offscreen_depends
            && !dirty_indices.is_empty()
            && dirty_indices.len() < mounted_rows
        {
            for i in dirty_indices {
                let id = &old.row(i).identity;
                if self.zeroes.borrow().contains(id) {
                    self.zeroes.borrow_mut().remove(id);
                    self.revive(index, id)?;
                }
                self.measured_reads.forget(i);
                index.invalidate_row(id)?;
            }
            Ok(())
        } else {
            self.invalidate(index)
        }
    }
}
