//! Boundary operations shared by the planar and spatial commits.
use crate::{capacity, Limits, ManifoldKey, Pair, StepError};
use exact_game_core::{Resource, World};

#[inline]
pub fn key(pair: Pair, low_subshape: u32, high_subshape: u32) -> ManifoldKey {
    let Pair { low, high } = pair;
    ManifoldKey {
        low,
        high,
        low_subshape,
        high_subshape,
    }
}
#[inline]
pub fn pair(k: ManifoldKey) -> Pair {
    Pair {
        low: k.low,
        high: k.high,
    }
}
#[inline]
pub fn publish<R: Resource + PartialEq>(w: &mut World, r: R) {
    if *w.resource::<R>() != r {
        w.insert_resource(r);
    }
}

#[inline]
pub fn touching(p: Pair) -> ManifoldKey {
    key(p, u32::MAX, 0)
}

pub fn check_saved_pair(k: ManifoldKey, limits: Limits) -> Result<(), StepError> {
    if k.low >= k.high {
        return Err(StepError::Invalid("saved pair endpoints"));
    }
    capacity(
        "saved pair endpoint slots",
        u64::from(k.low.index.max(k.high.index)) + 1,
        limits.max_entity_slots,
    )
}

/// The map roots represented by a derived incidence index.
#[derive(Clone)]
pub struct SavedPairs<M: exact_game_core::Data + Copy + 'static> {
    touching: exact_game_core::PagedMap<Pair, ()>,
    metas: exact_game_core::PagedMap<ManifoldKey, M>,
    baseline: exact_game_core::PagedMap<Pair, ()>,
}

impl<M: exact_game_core::Data + Copy + 'static> SavedPairs<M> {
    pub fn capture(w: &World, metas: &exact_game_core::PagedMap<ManifoldKey, M>) -> Self {
        Self {
            touching: w.resource::<crate::TouchingSet>().0.clone(),
            metas: metas.clone(),
            baseline: w.resource::<crate::BaselineTouchingSet>().0.clone(),
        }
    }

    pub fn refresh(
        &self,
        before: Option<&Self>,
        limits: Limits,
        reduced_limit: bool,
        mut incidence: impl FnMut(ManifoldKey, bool),
    ) -> Result<(), StepError> {
        use exact_game_core::{Data, PagedMap};

        fn collect<K: Data + Copy + Ord + 'static, V: Data + Copy + 'static>(
            now: &PagedMap<K, V>,
            before: Option<&PagedMap<K, V>>,
            key: impl Fn(K) -> ManifoldKey,
            limits: Limits,
            reduced_limit: bool,
            mut include: impl FnMut(ManifoldKey, bool),
        ) -> Result<(), StepError> {
            if let Some(before) = before {
                if reduced_limit {
                    for (k, _) in now.iter() {
                        check_saved_pair(key(*k), limits)?;
                    }
                }
                let mut result = Ok(());
                now.changes(before, |k| {
                    let live = now.get(&k).is_some();
                    let k = key(k);
                    if live && result.is_ok() {
                        result = check_saved_pair(k, limits);
                    }
                    include(k, live);
                });
                result
            } else {
                for (k, _) in now.iter() {
                    let k = key(*k);
                    check_saved_pair(k, limits)?;
                    include(k, true);
                }
                Ok(())
            }
        }

        let mut edits = Vec::new();
        let mut record = |k, live| edits.push((k, live));
        collect(
            &self.touching,
            before.map(|p| &p.touching),
            touching,
            limits,
            reduced_limit,
            &mut record,
        )?;
        collect(
            &self.metas,
            before.map(|p| &p.metas),
            |k| k,
            limits,
            reduced_limit,
            &mut record,
        )?;
        collect(
            &self.baseline,
            before.map(|p| &p.baseline),
            touching,
            limits,
            reduced_limit,
            |_, _| {},
        )?;
        for (key, live) in edits {
            incidence(key, live);
        }
        Ok(())
    }
}

#[inline]
pub fn sort_unique<T: Ord>(items: &mut Vec<T>) {
    if !items.is_sorted() {
        items.sort_unstable();
    }
    items.dedup();
}
