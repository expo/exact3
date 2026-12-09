//! Logical poses and per-slot pose subscriptions kept separate from
//! upload-buffer rotation.

use super::{RenderCounters, RenderFault, Slot};
use crate::poses::{Poses, Scope};
use crate::records::{PoseUse, Store};
use exact_game_core::math::Pose;
use exact_game_core::Owner;

pub(super) type NotifyPose =
    fn(&PoseMap, (u32, bool), &Pose, &mut [Slot], &mut RenderCounters, u128);

type PoseUser = (usize, Scope, Owner, PoseUse, u32);

/// Logical poses and subscriptions kept separate from upload-buffer rotation.
/// A single world-scope pose-ordered record sits inline in `world_sub`.
#[derive(Default)]
pub(crate) struct PoseMap {
    pub(super) logical: [Vec<Pose>; 2],
    pub(super) world_sub: Vec<(u32, u32, u32)>,
    pub(super) extra: [Vec<Vec<PoseUser>>; 2],
    pub(super) sub_count: usize,
}

impl PoseMap {
    pub(crate) fn used(&self, slot: u32) -> bool {
        let (r, i) = ((slot >> 31) as usize, (slot & 0x7fff_ffff) as usize);
        (r == 0 && self.world_sub.get(i).is_some_and(|s| s.2 != 0))
            || self.extra[r].get(i).is_some_and(|users| !users.is_empty())
    }

    pub(super) fn set(&mut self, slot: u32, pose: Pose) {
        let (r, i) = ((slot >> 31) as usize, (slot & 0x7fff_ffff) as usize);
        self.logical[r].resize(self.logical[r].len().max(i + 1), Pose::IDENTITY);
        self.logical[r][i] = pose;
    }

    pub(crate) fn get(&self, slot: u32) -> Pose {
        let (r, i) = ((slot >> 31) as usize, (slot & 0x7fff_ffff) as usize);
        self.logical[r].get(i).copied().unwrap_or(Pose::IDENTITY)
    }

    #[inline]
    pub(crate) fn notify<const SPATIAL: bool>(
        &self,
        (slot, equal): (u32, bool),
        pose: &Pose,
        slots: &mut [Slot],
        counters: &mut RenderCounters,
        faults: u128,
    ) {
        let has = |f: RenderFault| cfg!(debug_assertions) && faults & (1 << f as u32) != 0;
        let equal = equal && !has(RenderFault::BreakNotifiesEveryPose);
        let (scan, eager) = (
            has(RenderFault::PoseScan),
            has(RenderFault::EvaluatePoseBeforeLook),
        );
        let fire = |s: &mut [Slot], c: &mut RenderCounters, p: usize, sc: Scope, r: u32| {
            if equal {
                return;
            }
            if s[p].registered.pose_order_y
                && self.get(slot).translation.y == pose.translation.y
                && !has(RenderFault::PoseOrderEveryMove)
            {
                return;
            }
            if cfg!(debug_assertions) {
                c.producer_pose_probes += 1;
                c.producer_pose_visits += 1 + u64::from(scan) * s[p].store.drawn(sc).count() as u64;
            }
            let rule = s[p].registered.pose_order.filter(|_| eager);
            s[p].store.moved(sc, r, pose, rule);
        };
        let (range, idx) = ((slot >> 31) as usize, (slot & 0x7fff_ffff) as usize);
        if range == 0 && idx < self.world_sub.len() && self.world_sub[idx].2 != 0 {
            let (p, r, _) = self.world_sub[idx];
            fire(slots, counters, p as usize, None, r);
        }
        for (p, scope, owner, rec, _) in self.extra[range].get(idx).into_iter().flatten() {
            if SPATIAL {
                if let PoseUse::Bound(index) = rec {
                    slots[*p]
                        .store
                        .seams
                        .as_mut()
                        .unwrap()
                        .moved_bound(*index, pose);
                    continue;
                }
            }
            if let PoseUse::Order(r) = rec {
                fire(slots, counters, *p, *scope, *r);
            } else {
                if (*rec == PoseUse::Sync && equal)
                    || (*rec == PoseUse::Break && !equal && slots[*p].registered.wants_poses)
                {
                    continue;
                }
                if cfg!(debug_assertions) {
                    counters.producer_pose_probes += 1;
                }
                let key = (*scope, owner.clone());
                if let Err(at) = slots[*p].moved.binary_search(&key) {
                    slots[*p].moved.insert(at, key);
                }
            }
        }
    }

    pub(crate) fn update(
        &mut self,
        producer: usize,
        store: &mut Store,
        poses: &Poses,
        counters: &mut RenderCounters,
    ) {
        for (scope, owner, pose, record, added) in store.owner_changes.drain(..) {
            let (r, i) = ((pose >> 31) as usize, (pose & 0x7fff_ffff) as usize);
            if added && !self.used(pose) {
                self.set(pose, poses.latest(pose));
                if cfg!(debug_assertions) {
                    counters.logical_pose_writes += 1;
                }
            }
            let step = |c: u32| if added { c + 1 } else { c - 1 };
            if let (0, None, PoseUse::Order(rec)) = (r, scope, record) {
                let cur = self.world_sub.get(i).copied().unwrap_or((0, 0, 0));
                let empty = cur.2 == 0 && added && self.extra[0].get(i).is_none_or(Vec::is_empty);
                if empty || (cur.2 > 0 && cur.0 as usize == producer && cur.1 == rec) {
                    self.world_sub
                        .resize(self.world_sub.len().max(i + 1), (0, 0, 0));
                    let next = step(cur.2);
                    self.world_sub[i] = (producer as u32, rec, next);
                    self.sub_count = self.sub_count + usize::from(empty) - usize::from(next == 0);
                    continue;
                }
            }
            self.extra[r].resize_with(self.extra[r].len().max(i + 1), Vec::new);
            let users = &mut self.extra[r][i];
            let found = users
                .iter()
                .position(|u| u.0 == producer && u.1 == scope && u.2 == owner && u.3 == record);
            if let Some(p) = found {
                users[p].4 = step(users[p].4);
                if users[p].4 == 0 {
                    users.remove(p);
                    self.sub_count -= 1;
                }
            } else {
                assert!(added, "add a pose user before removing it");
                users.push((producer, scope, owner, record, 1));
                self.sub_count += 1;
            }
        }
    }
}
