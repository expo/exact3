//! Dirty-set collection for the pose step (LLP 1183.005 P2): entities with no
//! parent keep no stored `WorldPose` row and fall back to `Transform`, so only
//! marked transforms in a relation (or with a stale derived row) enter the walk.

use super::{links, HierFault, InHierarchy, Links, WorldMatrix};
use crate::pose::{Transform, WorldPose};
use crate::world::World;
use exact_game_store::{Entity, Revision};

/// Appends, in ascending entity order, the indices whose `Transform` was marked
/// after `since` and that participate in a hierarchy relation (or carry a stored
/// `WorldPose`/`WorldMatrix`). With `all`, appends every marked `Transform` row
/// (used by seeded faults that force walking parentless entities).
pub(super) fn collect(w: &World, since: Revision, all: bool, out: &mut Vec<u32>) {
    out.clear();
    let cols = w.store.columns();
    let t_col = &cols[w.store.slot::<Transform>()];
    let l_col = &cols[w.store.slot::<Links>()];
    let wp_col = &cols[w.store.slot::<WorldPose>()];
    let wm_col = &cols[w.store.slot::<WorldMatrix>()];
    let max_rel = l_col.pages().max(wp_col.pages()).max(wm_col.pages());
    let rows = t_col.page_rows();
    let n_words = rows / 64;
    for (page, words, _) in t_col.marked_words(since.0) {
        if !all && page >= max_rel {
            break;
        }
        let base = (page * rows) as u32;
        for (i, &word) in words[..n_words].iter().enumerate() {
            let mut bits = word;
            if !all {
                bits &= l_col.page_word(page, i)
                    | wp_col.page_word(page, i)
                    | wm_col.page_word(page, i);
            }
            let start = base + i as u32 * 64;
            while bits != 0 {
                out.push(start + bits.trailing_zeros());
                bits &= bits - 1;
            }
        }
    }
}

/// What a seeded parentless exit does instead of nothing: scans each marked
/// `Transform` page, or derives a world pose row from each marked transform.
#[cfg(debug_assertions)]
pub(super) fn seeded_exit(w: &mut World, since: Revision) {
    if w.hier.fault(HierFault::ScanBeforeExit) {
        let t = &w.store.columns()[w.store.slot::<Transform>()];
        t.marked_words(since.0).for_each(drop);
    }
    if w.hier.fault(HierFault::CopyParentless) {
        let all = |_: &exact_game_store::Store, _: usize, _: &mut [u64]| {};
        w.store
            .derive_marked::<Transform, WorldPose>(since, all, |t| WorldPose(t.0));
    }
}

/// Writes [`InHierarchy`] where a parented entity comes into the hierarchy or
/// leaves it, and on each root of change whose parent changed, since what
/// [`super::changed_subtrees`] reads of a moved subtree with no pose is that mark.
pub(super) fn place(w: &mut World, set: &[u32], roots: &[(Entity, Option<Entity>)], moved: &[u32]) {
    let (search, mut r, mut m) = (w.hier.fault(HierFault::SearchRoots), 0, 0);
    let rewrite = w.hier.fault(HierFault::RewriteMembership);
    for &index in set {
        let root = match search {
            true => {
                w.hier.count(|c| c.searches += 1);
                roots.binary_search_by_key(&index, |(r, _)| r.index).is_ok()
            }
            false => {
                let before = |(e, _): &(Entity, _)| e.index < index;
                while roots
                    .get(r)
                    .inspect(|_| w.hier.count(|c| c.merged += 1))
                    .is_some_and(before)
                {
                    r += 1;
                }
                roots.get(r).is_some_and(|(e, _)| e.index == index)
            }
        };
        m += moved[m..].iter().take_while(|x| **x < index).count();
        let reparented = moved.get(m) == Some(&index);
        let Some(e) = w.store.at(index) else {
            continue;
        };
        let placed = links(w, e).parent.is_some();
        let changed = placed != w.store.has::<InHierarchy>(e);
        let roots_only = w.hier.fault(HierFault::PlaceRootsOnly);
        if root && (reparented || rewrite) || changed && (root || !roots_only) {
            match placed {
                true => w.store.insert(e, InHierarchy),
                false if rewrite => w.store.insert(e, InHierarchy),
                false if w.store.remove::<InHierarchy>(e).is_none() => continue,
                false => {}
            }
            w.hier.count(|c| c.placed += 1);
        }
    }
}

/// The sorted union of two sorted lists, without repeats, into `out`. Returns the
/// comparisons it made: at most the two lengths.
pub(crate) fn union(a: &[u32], b: &[u32], out: &mut Vec<u32>) -> u64 {
    let (mut i, mut j, mut compared) = (0, 0, 0);
    out.clear();
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        compared += 1;
        out.push(*x.min(y));
        (i, j) = (i + (x <= y) as usize, j + (y <= x) as usize);
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    compared
}

impl World {
    /// The admitted world pose from the chain's current transforms, including writes
    /// made during this tick. Walks the ancestors. Returns `None` without a transform.
    #[inline]
    pub fn pose_now(&self, e: Entity) -> Option<crate::math::Pose> {
        super::local(self, e)?;
        Some(super::frame_now(self, e, &mut Vec::new()).pose)
    }
}

impl<'w> crate::read::Read<'w> {
    /// Each row whose world pose the step wrote or took off after `since`, in
    /// entity order: the entity alive at its index now, if one is, and whether
    /// it holds a world pose. The rows of [`Read::marked`](crate::read::Read::marked),
    /// named. Nothing is allocated.
    #[inline]
    pub fn poses_marked(
        &self,
        since: Revision,
    ) -> impl Iterator<Item = (Option<exact_game_store::Entity>, bool)> + 'w {
        self.column::<WorldPose>();
        self.record(crate::read::Dependency::Lives);
        let store = &self.world.store;
        let marked = store.marked_presence::<WorldPose>(since);
        marked.map(move |(index, present)| (store.at(index), present))
    }
}
