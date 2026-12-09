//! Optional per-record seams (counted repetitions, pose-break tracking, spatial
//! culling) and order-hook dispatch tables for [`Store`].

use super::{Key, PoseUse, Record, Row, Store, NONE};
use crate::order::Observer;
use crate::poses::{Instances, Scope};
use crate::producer::Draw;
use exact_game_core::{math::Pose, Owner};
use std::ops::Range;

pub(super) type OwnerChange = (Scope, Owner, u32, PoseUse, bool);

pub(crate) struct OrderHooks {
    pub(super) set: fn(&mut Store, Key, &Draw, &mut Instances, bool) -> u64,
    pub(super) remove: RemoveRecord,
    pub(crate) reorder: ReorderScope,
}

type RemoveRecord = fn(&mut Store, &Key, &mut Instances, bool) -> Option<(Record, u64)>;
pub(crate) type PoseOrder = fn(u64, &Pose) -> u64;
type ReorderScope =
    fn(&mut crate::renderer::Slot, Scope, &crate::renderer::PoseMap, bool) -> (u64, u64);

impl OrderHooks {
    const fn for_store<const SPATIAL: bool>() -> Self {
        Self {
            set: Store::set_ordered::<SPATIAL>,
            remove: Store::remove_ordered::<SPATIAL>,
            reorder: |slot, scope, poses, end| {
                slot.store.reorder_with::<SPATIAL>(
                    scope,
                    |i| poses.get(i),
                    slot.registered.pose_order,
                    end,
                )
            },
        }
    }
}

pub(super) const PLAIN_ORDER: OrderHooks = OrderHooks::for_store::<false>();
pub(crate) const SPATIAL_ORDER: OrderHooks = OrderHooks::for_store::<true>();

pub(super) struct Edits<'a, const SPATIAL: bool>(Option<&'a mut crate::spatial::Spatial>);

impl<'a, const SPATIAL: bool> Edits<'a, SPATIAL> {
    pub(super) fn new(seams: &'a mut Option<Box<dyn SeamRecords>>) -> Self {
        Self(if SPATIAL {
            seams.as_mut().and_then(|s| s.spatial_mut())
        } else {
            None
        })
    }
}

impl<const SPATIAL: bool> Observer for Edits<'_, SPATIAL> {
    fn touch(&mut self, id: u32, entries: &[crate::order::Entry]) {
        if SPATIAL {
            self.0.as_deref_mut().unwrap().touch(id, entries);
        }
    }
}

pub(crate) trait SeamRecords {
    fn install(&self, renderer: &mut crate::Renderer, store: &mut Store);
    fn spatial(&self) -> Option<&crate::spatial::Spatial>;
    fn spatial_mut(&mut self) -> Option<&mut crate::spatial::Spatial>;
    fn set(
        &mut self,
        at: (u32, u32),
        key: &Key,
        before: Option<&Row>,
        draw: &Draw,
        changes: &mut Vec<OwnerChange>,
    );
    fn remove(&mut self, index: u32, row: &Row, changes: &mut Vec<OwnerChange>);
    fn moved_bound(&mut self, index: u32, pose: &Pose);
    fn counts(&self) -> &[u32];
    fn check(&self, store: &Store, scope: Scope, keys: &Range<u64>);
}

#[derive(Default)]
pub(crate) struct OptionalRecords<T = ()> {
    pub observer: T,
    pub counted: Vec<u32>,
}

pub(crate) fn install_seams(store: &mut Store) {
    if store.seams.is_none() {
        store.seams = Some(Box::<OptionalRecords>::default());
    }
}

impl<T: Observer> SeamRecords for OptionalRecords<T> {
    fn install(&self, renderer: &mut crate::Renderer, store: &mut Store) {
        self.observer.install(renderer, store);
    }
    fn spatial(&self) -> Option<&crate::spatial::Spatial> {
        self.observer.spatial()
    }
    fn spatial_mut(&mut self) -> Option<&mut crate::spatial::Spatial> {
        self.observer.spatial_mut()
    }
    fn set(
        &mut self,
        (index, pose): (u32, u32),
        key: &Key,
        before: Option<&Row>,
        draw: &Draw,
        changes: &mut Vec<OwnerChange>,
    ) {
        self.observer.changed(index, before.is_none());
        if draw.told_pose != before.is_some_and(|r| r.told_pose) {
            changes.push((key.0, key.1.clone(), pose, PoseUse::Break, draw.told_pose));
        }
        if draw.count.is_some() != before.is_some_and(|r| r.record.count.is_some()) {
            if draw.count.is_some() {
                self.counted.push(index);
            } else {
                self.counted.retain(|&i| i != index);
            }
        }
    }
    fn remove(&mut self, index: u32, row: &Row, changes: &mut Vec<OwnerChange>) {
        if let Some(s) = self.observer.spatial_mut() {
            if s.ids[index as usize] != NONE {
                changes.push((
                    row.scope,
                    row.owner.clone(),
                    row.record.pose,
                    PoseUse::Bound(index),
                    false,
                ));
            }
        }
        if row.record.count.is_some() {
            self.counted.retain(|&i| i != index);
        }
        if row.told_pose {
            changes.push((
                row.scope,
                row.owner.clone(),
                row.record.pose,
                PoseUse::Break,
                false,
            ));
        }
    }
    fn moved_bound(&mut self, index: u32, pose: &Pose) {
        self.observer.moved(index, pose);
    }
    fn counts(&self) -> &[u32] {
        &self.counted
    }
    fn check(&self, store: &Store, scope: Scope, keys: &Range<u64>) {
        if self.counted.iter().any(|&i| {
            store.rows[i as usize]
                .as_ref()
                .is_some_and(|r| r.scope == scope && keys.contains(&r.record.sort))
        }) {
            crate::refusal::counted_range();
        }
    }
}
