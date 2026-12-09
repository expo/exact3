#[cfg(debug_assertions)]
use super::update;
use super::{
    after, ancestors, attach, detach, finite, frame_now, links, HierFault, Links, ParentRefused,
    ROOT,
};
use crate::pose::Transform;
use crate::read::Read;
use crate::world::World;
use exact_game_store::{Entity, Revision};
use std::iter::successors;

impl World {
    /// Makes `parent` the parent of `child`, last among its children, or makes
    /// `child` a root with `None`. The child keeps its [`Transform`], which is
    /// now relative to its new parent, so its world pose moves: a break of its
    /// subtree. Giving the parent it has changes nothing.
    ///
    /// The relation is changed only by this call: no guard reaches it, because
    /// its row's type is the core's own.
    ///
    /// ```compile_fail,E0603
    /// fn tick(w: &mut exact_game_core::World, e: exact_game_core::Entity) {
    ///     let _ = w.get_mut::<exact_game_core::hier::Links>(e);
    /// }
    /// ```
    ///
    /// ```
    /// fn tick(w: &mut exact_game_core::World, e: exact_game_core::Entity) {
    ///     let _ = w.set_parent(e, None);
    /// }
    /// ```
    ///
    /// # Errors
    /// A dead child or parent, an entity given itself, and a parent under the
    /// child, each naming the entities. A refused call changes nothing.
    pub fn set_parent(
        &mut self,
        child: Entity,
        parent: Option<Entity>,
    ) -> Result<(), ParentRefused> {
        self.reparent(child, parent, false)
    }

    /// As [`World::set_parent`], writing the child's [`Transform`] so that its
    /// world pose stays where it is: the nearest pose, when keeping it exactly
    /// would need a shear. It is a break too.
    ///
    /// # Errors
    /// As [`World::set_parent`]; a parent whose world has no finite inverse (a
    /// zero scale on an axis): [`ParentRefused::Singular`]; and a child whose
    /// world pose no finite transform keeps there, with a parent or with none:
    /// [`ParentRefused::NotFinite`]. A refused call changes nothing.
    pub fn set_parent_keep_world(
        &mut self,
        child: Entity,
        parent: Option<Entity>,
    ) -> Result<(), ParentRefused> {
        self.reparent(child, parent, true)
    }

    fn reparent(
        &mut self,
        child: Entity,
        parent: Option<Entity>,
        keep: bool,
    ) -> Result<(), ParentRefused> {
        let mut named = [Some(child), parent].into_iter().flatten();
        if let Some(dead) = named.find(|e| !self.alive(*e)) {
            return Err(ParentRefused::Dead(dead));
        }
        if parent == Some(child) {
            return Err(ParentRefused::ItsOwnParent(child));
        }
        if let Some(p) = parent.filter(|_| !self.hier.fault(HierFault::NoCycleCheck)) {
            if ancestors(self, p).any(|a| a == child) {
                return Err(ParentRefused::Cycle { child, parent: p });
            }
        }
        if links(self, child).parent == parent {
            return Ok(());
        }
        if keep {
            let chain = &mut Vec::new();
            let above = parent.map_or(ROOT, |p| frame_now(self, p, chain)).affine();
            let world = frame_now(self, child, chain).affine();
            let inverse = above.inverse(&self.hier);
            let local = inverse.mul(world).nearest(&self.hier);
            let unchecked = self.hier.fault(HierFault::FiniteUnderParentOnly) && parent.is_none();
            let refused = match parent {
                Some(p) if !above.invertible(&self.hier) || !inverse.finite() => {
                    Some(ParentRefused::Singular { parent: p })
                }
                _ if finite(local) || unchecked => None,
                _ => Some(ParentRefused::NotFinite { child }),
            };
            if let Some(refused) = refused.filter(|_| !self.hier.fault(HierFault::NoSingularCheck))
            {
                return Err(refused);
            }
            self.store.insert(child, Transform(local));
        }
        detach(self, child);
        if let Some(p) = parent {
            attach(self, child, p);
        }
        if !self.hier.fault(HierFault::ReparentUnmarked) {
            self.hier.reparented.push(child);
        }
        self.hier.breaks.get_mut().push(child);
        Ok(())
    }

    /// An entity's parent; `None` for a root and a stale handle.
    pub fn parent(&self, e: Entity) -> Option<Entity> {
        links(self, e).parent
    }

    /// An entity's children, in the order they were attached.
    pub fn children(&self, e: Entity) -> Children<'_> {
        let l = links(self, e);
        let (front, back) = (l.first, l.last);
        Children {
            world: self,
            front,
            back,
        }
    }

    /// Everything under an entity, depth first, children in the order they were
    /// attached. The entity itself is not yielded.
    pub fn descendants(&self, e: Entity) -> impl Iterator<Item = Entity> + '_ {
        successors(after(self, e, e), move |x| after(self, *x, e))
    }

    /// Writes an entity's relation row as given, for a check that a load refuses
    /// a broken one: its parent, prev, next, first and last.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn forge_links(&mut self, e: Entity, l: [Option<Entity>; 5]) {
        let [parent, prev, next, first, last] = l;
        update(self, e, |row| {
            *row = Links {
                parent,
                prev,
                next,
                first,
                last,
            }
        });
    }
}

/// Hierarchy and pose epochs, recorded by the presentation reader.
impl<'w> Read<'w> {
    pub fn parent(&self, e: Entity) -> Option<Entity> {
        self.row::<Links>(e);
        self.world.parent(e)
    }
    pub fn children(&self, e: Entity) -> Children<'w> {
        self.column::<Links>();
        self.world.children(e)
    }
    pub fn descendants(&self, e: Entity) -> impl Iterator<Item = Entity> + 'w {
        self.column::<Links>();
        self.world.descendants(e)
    }

    /// The serial of the latest break of an entity's pose (LLP 1183.000 F4): a
    /// spawn, a reused index, a teleport of it or of an ancestor, or a change of
    /// its parent. Zero for a stale handle, and for an entity with no break since
    /// the epochs started over. A consumer that sees it differ from the epoch it
    /// drew sets both generations equal; one for which
    /// [`Read::epochs_start_over`] takes every pose as a break.
    ///
    /// It is presentation's: no function of saved state, and given to nothing a
    /// tick reads. A tick's world has no `pose_epoch`, and no way to a `Read`:
    ///
    /// ```compile_fail,E0599
    /// fn tick(w: &mut exact_game_core::World, e: exact_game_core::Entity) {
    ///     let _ = w.pose_epoch(e);
    /// }
    /// ```
    ///
    /// ```compile_fail,E0599
    /// fn tick(w: &mut exact_game_core::World, e: exact_game_core::Entity) {
    ///     let _ = w.read().pose_epoch(e);
    /// }
    /// ```
    ///
    /// ```
    /// fn present(w: &exact_game_core::Read, e: exact_game_core::Entity) {
    ///     let _ = w.pose_epoch(e);
    /// }
    /// ```
    pub fn pose_epoch(&self, e: Entity) -> u32 {
        self.record(crate::read::Dependency::Epoch(e.index));
        self.record(crate::read::Dependency::Life(e.index));
        let epoch = self.epochs.at.get(e.index as usize).copied();
        epoch.filter(|_| self.world.alive(e)).unwrap_or(0)
    }

    /// Whether a consumer that read up to `since` takes every pose as a break:
    /// the epochs started over after it, at a restore, a load or an open.
    pub fn epochs_start_over(&self, since: Revision) -> bool {
        self.record(crate::read::Dependency::Reset);
        since < self.epochs.started
    }
}
/// An entity's children, in the order they were attached; `rev` reads them from
/// the last.
pub struct Children<'w> {
    world: &'w World,
    /// The first and the last not yet read.
    front: Option<Entity>,
    back: Option<Entity>,
}

impl Iterator for Children<'_> {
    type Item = Entity;
    fn next(&mut self) -> Option<Entity> {
        let front = self.front?;
        match Some(front) == self.back {
            true => (self.front, self.back) = (None, None),
            false => self.front = links(self.world, front).next,
        }
        Some(front)
    }
}

impl DoubleEndedIterator for Children<'_> {
    fn next_back(&mut self) -> Option<Entity> {
        let back = self.back?;
        match Some(back) == self.front {
            true => (self.front, self.back) = (None, None),
            false => self.back = links(self.world, back).prev,
        }
        Some(back)
    }
}
