//! The pose every drawn thing has (LLP 1183.000 F4): a saved [`Transform`], and the
//! [`WorldPose`] derived from it after each tick. These, the relation between
//! parents and children, and what a chain that shears derives, are the core's own
//! list.

use crate::hier::{InHierarchy, Links, WorldMatrix};
use crate::math::Pose;
use crate::{components, Data};

/// Where an entity is: a translation, a rotation and a scale, relative to its
/// parent, or to the world for an entity with none. Saved, and written by `tick`.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Transform(pub Pose);

/// Where an entity is in the world: what a renderer reads. For an entity with a
/// parent it is derived after each tick from the chain above it; for a root it
/// reads [`Transform`] as written. [`Pose::admitted`] gives the root's admitted
/// world pose (LLP 1183.005 P2). A game reads this engine-owned component
/// through the store ([`crate::Writable`]).
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(debug_assertions, derive(Data))]
pub struct WorldPose(pub Pose);

impl crate::World {
    /// Number of fallback rows admitted by simulation readers in this world.
    #[cfg(debug_assertions)]
    pub fn pose_admissions(&self) -> u64 {
        self.pose_admissions.get()
    }

    /// Interprets a world pose row read at `index`. A stored row already holds the
    /// composed pose, including while a change of parent awaits the pose step.
    #[inline]
    pub fn admit_world_pose(&self, index: u32, row: &WorldPose) -> Pose {
        #[cfg(debug_assertions)]
        if self.hier.fault(crate::HierFault::CopyAsGiven) {
            return row.0;
        }
        let slot = self.store.slot::<WorldPose>();
        if self.store.columns()[slot].pages() != 0 && self.store.own_has_slot(slot, index) {
            row.0
        } else {
            #[cfg(debug_assertions)]
            self.pose_admissions.set(self.pose_admissions.get() + 1);
            row.0.admitted()
        }
    }
}

impl crate::Read<'_> {
    /// Admits a world pose read by index from a page of the pose column.
    #[inline]
    pub fn admit_pose_slot(&self, index: u32, row: &WorldPose) -> Pose {
        self.column::<WorldPose>();
        self.world.admit_world_pose(index, row)
    }

    /// Interprets the world pose row read for `entity`, admitting a fallback row.
    #[inline]
    pub fn admit_world_pose(&self, entity: crate::Entity, row: &WorldPose) -> Pose {
        self.row::<WorldPose>(entity);
        self.world.admit_world_pose(entity.index, row)
    }
}

/// Binds `WorldPose` to read from `Transform` for entities with no own `WorldPose` row.
#[allow(unsafe_code)]
pub(crate) fn bind_fallback(store: &mut exact_game_store::Store) {
    // SAFETY: `Transform` and `WorldPose` are both `#[repr(transparent)]` over `Pose`,
    // so every initialized `Transform` has the exact layout and validity of a `WorldPose`.
    unsafe { store.set_fallback::<Transform, WorldPose>() };
}

components! {
    saved: [Transform],
    engine_saved: [Links],
    engine: [WorldPose, WorldMatrix, InHierarchy],
}
