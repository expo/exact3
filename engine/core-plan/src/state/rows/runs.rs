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

    /// Install a run-based structural patch into `self.kept` and `self.at`.
    pub(super) fn install_runs(
        &mut self,
        run_patch: RunPatch,
        kept_updates: Vec<(String, Option<Kept>)>,
    ) {
        let mut fresh: BTreeMap<String, Option<Kept>> = kept_updates.into_iter().collect();
        // Fast path: pure tail append.
        if run_patch.runs.len() == 1 && run_patch.runs[0] == (0, 0, self.kept.len()) {
            let mut inserted = run_patch.inserted;
            inserted.sort_unstable_by_key(|&(idx, _)| idx);
            for (idx, id) in inserted {
                debug_assert_eq!(idx, self.kept.len());
                let kept = fresh.remove(&id).flatten().expect("inserted occurrence");
                self.at.insert(id, idx);
                self.kept.push(kept);
            }
            for (id, kept) in fresh {
                if let (Some(&i), Some(kept)) = (self.at.get(&id), kept) {
                    self.kept[i] = kept;
                }
            }
            if self.kept.is_empty() {
                self.width = None;
            }
            return;
        }
        // Fast path: pure tail truncate.
        if run_patch.inserted.is_empty()
            && run_patch.runs.len() == 1
            && run_patch.runs[0] == (0, 0, run_patch.len)
            && run_patch.len <= self.kept.len()
        {
            for k in self.kept.drain(run_patch.len..) {
                self.at.remove(&k.identity);
                fresh.remove(&k.identity);
            }
            for (id, kept) in fresh {
                if let (Some(&i), Some(kept)) = (self.at.get(&id), kept) {
                    self.kept[i] = kept;
                }
            }
            if self.kept.is_empty() {
                self.width = None;
            }
            return;
        }
        // General run-based reconstruction: update `self.at` only for removed, inserted or shifted rows.
        let mut old: Vec<Option<Kept>> = core::mem::take(&mut self.kept)
            .into_iter()
            .map(Some)
            .collect();
        let mut deleted = Vec::new();
        for (id, v) in &fresh {
            if v.is_none() {
                deleted.push(id.clone());
            }
        }
        for id in deleted {
            fresh.remove(&id);
            self.at.remove(&id);
        }
        let mut next: Vec<Option<Kept>> = (0..run_patch.len).map(|_| None).collect();
        for &(os, ns, l) in &run_patch.runs {
            for k in 0..l {
                let kept = old[os + k].take().expect("surviving occurrence");
                let kept = match fresh.remove(&kept.identity) {
                    Some(Some(updated)) => updated,
                    _ => kept,
                };
                if os + k != ns + k {
                    *self.at.get_mut(&kept.identity).expect("indexed survivor") = ns + k;
                }
                next[ns + k] = Some(kept);
            }
        }
        for (idx, id) in run_patch.inserted {
            let kept = fresh.remove(&id).flatten().expect("inserted occurrence");
            self.at.insert(id, idx);
            next[idx] = Some(kept);
        }
        self.kept = next
            .into_iter()
            .map(|o| o.expect("complete kept order"))
            .collect();
        if self.kept.is_empty() {
            self.width = None;
        }
    }
}
