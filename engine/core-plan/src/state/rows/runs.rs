//! Run-based structural matching and installation for order-changing replies (LLP 1190 C9.2).
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;

/// Compact structural order change carried in [`Patch`]: surviving runs `(old, new, len)`,
/// the final length, and the newly inserted occurrences by `(new_index, identity)`.
pub(super) struct RunPatch {
    pub runs: Vec<(usize, usize, usize)>,
    pub len: usize,
    pub inserted: Vec<(usize, String)>,
}

impl RunPatch {
    /// Map a surviving old index to its new index, or `None` if it was removed.
    pub(super) fn map_old(&self, old_idx: usize) -> Option<usize> {
        self.runs
            .iter()
            .find(|&&(o, _, l)| old_idx >= o && old_idx < o + l)
            .map(|&(o, n, _)| n + (old_idx - o))
    }

    /// Position of `id` after this patch, in O(runs + inserted).
    pub(super) fn index_of(&self, id: &str, old_at: &index::PositionMap) -> Option<usize> {
        if let Some((idx, _)) = self.inserted.iter().find(|(_, i)| i == id) {
            return Some(*idx);
        }
        let &old_idx = old_at.get(id)?;
        self.map_old(old_idx)
    }

    /// Every identity in order after this patch.
    pub(super) fn identities<'a>(&'a self, kept: &'a [Kept]) -> Vec<&'a str> {
        let mut out = vec![""; self.len];
        for &(o, n, l) in &self.runs {
            for k in 0..l {
                out[n + k] = kept[o + k].identity.as_str();
            }
        }
        for (idx, id) in &self.inserted {
            out[*idx] = id.as_str();
        }
        out
    }
}

/// Weighted longest strictly increasing subsequence of runs (ordered by `new_start`),
/// maximizing the number of surviving rows that stay in place without moving.
fn steady_runs(runs: &[(usize, usize, usize)]) -> Vec<bool> {
    let m = runs.len();
    if m == 0 {
        return Vec::new();
    }
    let mut weight = vec![0usize; m];
    let mut prev = vec![usize::MAX; m];
    let mut best = 0usize;
    for i in 0..m {
        let (oi, _, li) = runs[i];
        weight[i] = li;
        for j in 0..i {
            if runs[j].0 < oi && weight[j] + li > weight[i] {
                weight[i] = weight[j] + li;
                prev[i] = j;
            }
        }
        if weight[i] > weight[best] {
            best = i;
        }
    }
    let mut on = vec![false; m];
    let mut cur = best;
    loop {
        on[cur] = true;
        if prev[cur] == usize::MAX {
            break;
        }
        cur = prev[cur];
    }
    on
}

impl Rows {
    /// Emit order edits from surviving runs without visiting unchanged survivors.
    #[allow(clippy::type_complexity)]
    pub(super) fn structure_runs(
        &self,
        turn: &Turn<'_>,
        runs: &[(usize, usize, usize)],
        new_len: usize,
        keyed: &[(usize, Keyed)],
        kept_tracker: &Recurring<'_>,
        patch: &mut Patch,
    ) -> (Vec<Placed<Value>>, Vec<(usize, Placed<Value>)>) {
        // Combine unchanged surviving runs with any updated rows whose identity already
        // stands in `self.at`, coalescing adjacent runs so tail edits stay O(1).
        let mut raw_runs = runs.to_vec();
        let mut inserted = Vec::new();
        for (idx, k) in keyed {
            match self.at.get(&k.identity) {
                Some(&old_idx) => {
                    kept_tracker.visit();
                    raw_runs.push((old_idx, *idx, 1));
                }
                None => inserted.push((*idx, k.identity.clone())),
            }
        }
        raw_runs.sort_unstable_by_key(|&(_, n, _)| n);
        let mut all_runs: Vec<(usize, usize, usize)> = Vec::with_capacity(raw_runs.len());
        for (o, n, l) in raw_runs {
            if let Some(last) = all_runs.last_mut() {
                if last.0 + last.2 == o && last.1 + last.2 == n {
                    last.2 += l;
                    continue;
                }
            }
            all_runs.push((o, n, l));
        }

        let mut by_old = all_runs.clone();
        by_old.sort_unstable_by_key(|&(o, _, _)| o);
        let (mut edits, mut placed) = (Vec::new(), Vec::new());
        let mut len = self.kept.len();
        let mut remove_old = |j: usize| {
            kept_tracker.visit();
            let k = &self.kept[j];
            for &slot in &k.slots {
                subtree(turn, slot, &mut patch.dropped);
                edits.push(Placed::Delete(slot));
            }
            len -= 1;
            patch.replaced.push(prefix(&self.path, &k.identity));
            patch.kept.push((k.identity.clone(), None));
        };
        let mut cursor = 0usize;
        for &(o, _, l) in &by_old {
            for j in cursor..o {
                remove_old(j);
            }
            cursor = o + l;
        }
        for j in cursor..self.kept.len() {
            remove_old(j);
        }
        let steady = steady_runs(&all_runs);
        for (i, &(o, _, l)) in all_runs.iter().enumerate() {
            if !steady[i] {
                for k in 0..l {
                    kept_tracker.visit();
                    edits.push(Placed::Move {
                        id: self.kept[o + k].slots[0],
                        to: len as u32 - 1,
                    });
                }
            }
        }
        for (i, &(o, n, l)) in all_runs.iter().enumerate() {
            if !steady[i] {
                for k in 0..l {
                    placed.push((
                        n + k,
                        Placed::Move {
                            id: self.kept[o + k].slots[0],
                            to: (n + k) as u32,
                        },
                    ));
                }
            }
        }
        patch.runs = Some(RunPatch {
            runs: all_runs,
            len: new_len,
            inserted,
        });
        (edits, placed)
    }
}

impl exact_core_regions::template::Kept for Recurring<'_> {
    /// Reads the occurrence `stands` read at the same index, so it counts no visit.
    fn identity(&self, index: usize, key: &Value) -> Option<String> {
        let k = self.0.kept.get(index)?;
        equivalent(&k.key, key).then(|| k.identity.clone())
    }
    fn stands(&self, index: usize, item: &Value) -> Option<usize> {
        let k = self.0.kept.get(index)?;
        self.visit();
        (k.own && identical(&k.item, item)).then_some(k.key_bytes)
    }
    fn at(&self, index: usize) -> &str {
        self.visit();
        &self.0.kept[index].identity
    }
    fn unique_len(&self, appending: bool) -> Option<usize> {
        (!self.0.duplicates && self.0.width == Some(1) && (appending || !self.0.positions))
            .then_some(self.0.kept.len())
    }
    fn identity_index(&self, id: &str) -> Option<usize> {
        self.0.at.get(id).copied()
    }
}

impl Rows {
    /// The order edits that take the kept order to `items`' (one row per occurrence): the
    /// removals and the moved rows taken to the end, which apply first, then each moved row
    /// with the index it is placed at. Rows on a longest increasing run of old positions
    /// stay where they are.
    #[allow(clippy::type_complexity)]
    pub(super) fn structure(
        &self,
        turn: &Turn<'_>,
        items: &[Keyed],
        patch: &mut Patch,
    ) -> (Vec<Placed<Value>>, Vec<(usize, Placed<Value>)>) {
        let survivors: Vec<Option<usize>> = items
            .iter()
            .map(|k| self.at.get(k.identity.as_str()).copied())
            .collect();
        let mut kept_old = vec![false; self.kept.len()];
        for &j in survivors.iter().flatten() {
            kept_old[j] = true;
        }
        let (mut edits, mut placed) = (Vec::new(), Vec::new());
        let mut len = self.kept.len();
        for (j, kept) in self.kept.iter().enumerate() {
            if !kept_old[j] {
                let id = &kept.identity;
                for &slot in &kept.slots {
                    subtree(turn, slot, &mut patch.dropped);
                    edits.push(Placed::Delete(slot));
                }
                len -= 1;
                patch.replaced.push(prefix(&self.path, id));
                patch.kept.push((id.clone(), None));
            }
        }
        let steady = increasing(&survivors);
        let slot = |j: usize| self.kept[j].slots[0];
        for (i, s) in survivors.iter().enumerate() {
            if let (Some(j), false) = (s, steady[i]) {
                edits.push(Placed::Move {
                    id: slot(*j),
                    to: len as u32 - 1,
                });
            }
        }
        for (i, s) in survivors.iter().enumerate() {
            if let (Some(j), false) = (s, steady[i]) {
                placed.push((
                    i,
                    Placed::Move {
                        id: slot(*j),
                        to: i as u32,
                    },
                ));
            }
        }
        patch.order = Some(items.iter().map(|k| k.identity.clone()).collect());
        (edits, placed)
    }
}

/// For each entry, whether it lies on one longest strictly increasing run of the present
/// values, found by patience sorting.
fn increasing(values: &[Option<usize>]) -> Vec<bool> {
    let mut tails: Vec<usize> = Vec::new();
    let mut back = vec![usize::MAX; values.len()];
    for (i, v) in values.iter().enumerate() {
        let Some(v) = *v else { continue };
        let at = tails.partition_point(|&t| values[t].unwrap() < v);
        if at > 0 {
            back[i] = tails[at - 1];
        }
        if at == tails.len() {
            tails.push(i);
        } else {
            tails[at] = i;
        }
    }
    let mut on = vec![false; values.len()];
    let mut at = tails.last().copied();
    while let Some(i) = at {
        on[i] = true;
        at = (back[i] != usize::MAX).then_some(back[i]);
    }
    on
}
