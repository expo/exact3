use super::*;
use exact_game_physics_sources::rigid::{Endpoint, SourceMotion, Window};
use exact_game_physics_sources::{windows, Attempt, Refusal, SourceKind};

#[derive(Clone, Copy)]
enum Clear {
    None,
    All,
    Slots([Option<u32>; 6]),
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Invalid {
    pair: Pair,
    owner: EntityKey,
    slot: Option<u32>,
}
impl Invalid {
    fn holds(self, k: ManifoldKey) -> bool {
        self.pair == boundary::pair(k)
            && self.slot.is_none_or(|n| {
                n == if self.owner == k.low {
                    k.low_subshape
                } else {
                    k.high_subshape
                }
            })
    }
}
fn invalid(entries: &[Invalid], key: ManifoldKey) -> bool {
    let pair = boundary::pair(key);
    let at = entries.partition_point(|v| v.pair < pair);
    entries[at..]
        .iter()
        .take_while(|v| v.pair == pair)
        .any(|v| v.holds(key))
}
pub(super) struct Terrain<'a, R: SourceKind> {
    pub attempt: &'a mut Attempt<R>,
    candidates: Candidates,
    invalid: Vec<Invalid>,
    pub error: Option<Refusal>,
}
impl<'a, R: SourceKind> Terrain<'a, R> {
    pub fn new(attempt: &'a mut Attempt<R>) -> Self {
        Self {
            attempt,
            candidates: Default::default(),
            invalid: Vec::new(),
            error: None,
        }
    }
}
impl<R: SourceKind> ground::Ground for Terrain<'_, R> {
    fn wake(
        &mut self,
        w: &World,
        d: &mut Derived,
        frontier: &mut Vec<u32>,
    ) -> Result<(), StepError> {
        // The cold boundary drops accepted manifolds before rebuilding observations.
        if w.resource::<RebuildState>().pending != 0
            && w.resource::<source_geometry::Metas>().0.is_empty()
        {
            for r in &mut self.attempt.revisions {
                if r.kept.slots.rows() != 0 {
                    r.kept.slots = Default::default();
                    self.attempt.dirty = true;
                }
            }
        }
        self.candidates.prepare(w, d, self.attempt)?;
        let mut wakes = Vec::new();
        self.invalid.clear();
        // Reopening first reads rows. Some tight bounds are installed by the
        // first frontier walk, so consider those pending leaves as well.
        let mut mark =
            |owner: Entity, on: u32, touches: u32, b: Window, wake: bool, clear: Clear| {
                let mut visit = |i| {
                    let Some(p) = d.get(i) else {
                        return;
                    };
                    if p.id.to_entity() == owner
                        || !p.body.dynamic()
                        || p.collider
                            .is_none_or(|c| c.on & touches == 0 || c.touches & on == 0)
                        || !b.intersects(&p.resting_bound(d.settings.unwrap().0.slop))
                    {
                        return;
                    }
                    let key = EntityKey::from_entity(owner);
                    let mut invalidate = |slot| {
                        self.invalid.push(Invalid {
                            pair: Pair::new(key, p.id).unwrap(),
                            owner: key,
                            slot,
                        })
                    };
                    match clear {
                        Clear::All => invalidate(None),
                        Clear::Slots(slots) => {
                            for slot in slots.into_iter().flatten() {
                                invalidate(Some(slot));
                            }
                        }
                        Clear::None => {}
                    }
                    if wake {
                        wakes.extend(d.family(p.body.id.index));
                    }
                };
                source_geometry::query(w, d, b, &mut visit);
                if d.since.is_none() {
                    for &i in frontier.iter() {
                        visit(i);
                    }
                }
            };
        for s in &self.attempt.removed {
            if let Some(b) = s.receipt.extent() {
                let old = s.motion.placement(Endpoint::End);
                windows(
                    b,
                    SourceMotion::Jump {
                        previous: None,
                        current: old.unwrap(),
                    },
                    SOURCE_PLANAR,
                    |b| {
                        mark(
                            s.binding.collider,
                            s.binding.on,
                            s.binding.touches,
                            b,
                            true,
                            Clear::All,
                        )
                    },
                );
            }
        }
        for r in &mut self.attempt.revisions {
            let s = &mut r.kept;
            let bind = s.binding;
            if r.replaced || r.material_changed || matches!(s.motion, SourceMotion::Jump { .. }) {
                if let Some((Some(old), motion, last)) = r.previous {
                    windows(
                        old,
                        SourceMotion::Jump {
                            previous: None,
                            current: motion.placement(Endpoint::End).unwrap(),
                        },
                        SOURCE_PLANAR,
                        |b| {
                            mark(
                                last.collider,
                                last.on,
                                last.touches,
                                b,
                                true,
                                if r.material_changed {
                                    Clear::None
                                } else {
                                    Clear::All
                                },
                            )
                        },
                    );
                }
            }
            let mut bounds = |local, mo, wake, invalid| {
                windows(local, mo, SOURCE_PLANAR, |b| {
                    mark(bind.collider, bind.on, bind.touches, b, wake, invalid)
                })
            };
            if r.replaced
                || r.material_changed
                || matches!(s.motion, SourceMotion::Jump { .. })
                || matches!(s.motion,SourceMotion::Advance{previous,current} if previous!=current)
            {
                if let Some(extent) = s.receipt.extent() {
                    bounds(
                        extent,
                        s.motion,
                        true,
                        if r.replaced || matches!(s.motion, SourceMotion::Jump { .. }) {
                            Clear::All
                        } else {
                            Clear::None
                        },
                    );
                }
            }
            for change in &r.changes {
                for (b, slots) in change.bounds.into_iter().flatten() {
                    bounds(b, s.motion, change.wake, Clear::Slots(slots));
                }
            }
        }
        sort_unique(&mut self.invalid);
        sort_unique(&mut wakes);
        for &i in &wakes {
            if let Some(p) = d.get_mut(i) {
                p.body.wake = true;
            }
        }
        frontier.extend(wakes);
        Ok(())
    }
    fn reopened(&self, frontier: &[u32], before: usize, required: &mut Vec<u32>) {
        required.extend_from_slice(&frontier[before..]);
    }
    fn pending(&self) -> bool {
        !self.invalid.is_empty()
            || self.attempt.revisions.iter().any(|r| match r.kept.motion {
                SourceMotion::Advance { previous, current } => previous != current,
                SourceMotion::Jump { .. } => true,
                SourceMotion::Fixed => false,
            })
    }
    fn root(&self, id: u32) -> Option<&Proxy> {
        self.candidates.root(id)
    }
    fn base<'b>(&'b self, d: &'b Derived, id: EntityKey) -> Option<&'b Proxy> {
        self.candidates.base(id).or_else(|| d.body(id))
    }
    fn select(&self, p: Pair) -> Option<&[(usize, usize)]> {
        self.candidates.keys(p)
    }
    fn parts<'b, I: Iterator<Item = (usize, usize)> + 'b>(
        &'b self,
        selected: Option<&'b [(usize, usize)]>,
        ordinary: I,
    ) -> impl Iterator<Item = (usize, usize)> + 'b {
        selected
            .is_none()
            .then_some(ordinary)
            .into_iter()
            .flatten()
            .chain(selected.unwrap_or(&[]).iter().copied())
    }
    fn discover(
        &mut self,
        w: &World,
        d: &Derived,
        active: &dyn Fn(u32) -> bool,
        required: &mut Vec<u32>,
        tested: &mut Vec<Pair>,
    ) -> Result<(), StepError> {
        self.candidates
            .list(w, d, self.attempt, active, required, tested)
            .map_err(|e| {
                self.error = Some(e);
                StepError::Invalid("source candidate refused")
            })
    }
    fn resolve<'b>(
        &'b self,
        mut ends: [&'b Proxy; 2],
        mut k: ManifoldKey,
    ) -> ([&'b Proxy; 2], ManifoldKey) {
        if let Some(p) = self.candidates.surface_pair(k) {
            k.low_subshape = p.subshapes[0];
            k.high_subshape = p.subshapes[1];
            return ([&p.ends[0], &p.ends[1]], k);
        }
        if let Some((end, proxy, _, _)) = self.candidates.region(k) {
            ends[end] = proxy;
            if end == 0 {
                k.low_subshape = 0;
            } else {
                k.high_subshape = 0;
            }
        }
        (ends, k)
    }
    fn reserve_roots(&self, slots: &mut Vec<usize>, required: &[u32]) {
        if let Some(&last) = required.last() {
            if slots.len() <= last as usize {
                slots.resize(last as usize + 1, 0);
            }
        }
    }
    fn logical(&self, k: ManifoldKey) -> ManifoldKey {
        self.candidates.logical(k)
    }
    fn merge(&self, d: &Derived, k: ManifoldKey, last: V, shift: V, p: &mut Patch) -> bool {
        self.candidates.merge(d, k, last, shift, p)
    }
    fn name(&self, k: ManifoldKey, p: &mut Patch) {
        if let Some((end, _, names, _)) = self.candidates.region(k) {
            for w in &mut p.points[..p.count] {
                w.feature[end] = source_geometry::feature(names, w.feature[end]);
            }
        }
    }
    fn depth(&self, k: ManifoldKey, depth: f32) -> f32 {
        if self.candidates.region(k).is_some_and(|r| r.3) {
            0.
        } else {
            depth
        }
    }
    fn persistent(&self, k: ManifoldKey) -> bool {
        self.candidates.surface_pair(k).is_none()
    }
    fn surface_end(&self, k: ManifoldKey) -> Option<usize> {
        if let Some(p) = self.candidates.surface_pair(k) {
            return p.surface;
        }
        self.candidates.region(k).map(|r| r.0)
    }
    fn map_rows(
        &mut self,
        w: &World,
        removed: &[ManifoldKey],
        maps: &[MapRow],
        manifolds: u64,
    ) -> Result<u64, StepError> {
        let attempt = &mut self.attempt;
        let owner_at = |revs: &[exact_game_physics_sources::Revision<R>], e: EntityKey| {
            revs.binary_search_by_key(&e.to_entity(), |r| r.kept.binding.collider)
                .ok()
        };
        for &k in removed {
            for e in [k.low, k.high] {
                if let Some(i) = owner_at(&attempt.revisions, e) {
                    attempt.dirty |= attempt.revisions[i].kept.slots.retire_contact(k);
                }
            }
        }
        let metas = w.resource::<source_geometry::Metas>();
        for (k, m, ..) in maps {
            if let Some((end, patch)) = self.candidates.patch(*k) {
                let owner = [k.low, k.high][end];
                let i = owner_at(&attempt.revisions, owner).unwrap();
                let meta = m
                    .as_ref()
                    .or_else(|| metas.0.get(k))
                    .ok_or(StepError::Invalid("source manifold absent"))?;
                let r = &mut attempt.revisions[i];
                attempt.dirty |= r.kept.slots.contact(
                    *k,
                    patch,
                    &r.names,
                    &meta.features[..usize::from(meta.count)],
                    end,
                );
            }
        }
        #[cfg(test)]
        if sources::mutations::Fault::RetainListed.active(w) {
            self.candidates.retain_listed(attempt, maps);
        }
        self.attempt
            .revisions
            .iter()
            .try_fold(manifolds, |total, r| {
                total
                    .checked_add(r.kept.slots.rows())
                    .ok_or(StepError::Overflow("source map rows"))
            })
    }
    fn scratch(&self) -> u64 {
        self.candidates.scratch.used()
    }
    fn swept(&self) -> bool {
        !self.attempt.revisions.is_empty()
    }
    fn paths(&mut self, d: &Derived, paths: &[(u32, exact_game_spatial::Aabb)]) {
        self.candidates.paths(d, paths);
    }
    fn retry(&mut self) -> bool {
        self.candidates.retry()
    }
    fn discontinuous(&self, pair: Pair) -> bool {
        [pair.low, pair.high].into_iter().any(|id| {
            self.attempt
                .revisions
                .binary_search_by_key(&id.to_entity(), |r| r.kept.binding.collider)
                .ok()
                .is_some_and(|i| {
                    matches!(
                        self.attempt.revisions[i].kept.motion,
                        SourceMotion::Jump { .. }
                    )
                })
        })
    }
    fn retire(&self, d: &Derived, previous: &mut Vec<ManifoldKey>) {
        for &v in &self.invalid {
            let other = if v.pair.low == v.owner {
                v.pair.high
            } else {
                v.pair.low
            };
            previous.extend(
                d.incident(other.index)
                    .into_iter()
                    .filter(|&&k| k.low_subshape < u32::MAX - 1 && v.holds(k))
                    .copied(),
            );
        }
    }
    fn invalid(&self, k: ManifoldKey) -> bool {
        invalid(&self.invalid, k)
    }
}

#[path = "candidates.rs"]
mod candidates;
use candidates::Candidates;
