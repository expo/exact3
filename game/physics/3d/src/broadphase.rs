use super::*;
use exact_game_collide::Collider;
use exact_game_spatial::Aabb;
pub(crate) fn minv(a: V, b: V) -> V {
    V::new(det_min(a.x, b.x), det_min(a.y, b.y), det_min(a.z, b.z))
}
pub(crate) fn maxv(a: V, b: V) -> V {
    V::new(det_max(a.x, b.x), det_max(a.y, b.y), det_max(a.z, b.z))
}
pub(crate) fn bounds(points: &[V], radius: f32) -> Aabb {
    let lo = points.iter().copied().fold(V::splat(f32::INFINITY), minv);
    let hi = points
        .iter()
        .copied()
        .fold(V::splat(f32::NEG_INFINITY), maxv);
    Aabb {
        min: lo - V::splat(radius),
        max: hi + V::splat(radius),
    }
}
#[derive(Clone)]
pub(crate) struct Proxy {
    pub id: EntityKey,
    pub body: Body,
    pub collider: Option<Collider>,
    pub material: Material,
    /// The part's rolling resistance arm; zero where it has no row.
    pub rolling: f32,
    pub parts: Geometry,
    pub core_reach: f32,
    pub bound: Aabb,
    pub placed: Geometry,
    pub inputs: inputs::Inputs,
}
impl Proxy {
    pub fn allows(&self, q: &Self) -> bool {
        self.collider
            .zip(q.collider)
            .is_some_and(|(a, b)| a.on & b.touches != 0 && b.on & a.touches != 0)
    }

    fn read(
        w: &World,
        e: Entity,
        root: Entity,
        relative: Pose,
        c: PhysicsConfig,
        rolling: bool,
    ) -> Result<Self, StepError> {
        let mut body = Body::read(w, root, c.dt)?;
        check_vec3(body.p)?;
        let collider = w.get::<Collider>(e).map(|v| *v);
        let material = read::<Material>(w, e);
        valid(
            check_finite(material.friction)? >= 0. && (0.0..=1.).contains(&material.restitution),
            "material",
        )?;
        let rolling = match rolling {
            true => {
                let arm = read::<RollingResistance>(w, e).arm;
                // An arm on a root that is no collider would govern no contact.
                let governs = collider.is_some() || arm == 0.;
                valid(governs, "rolling resistance on a root with no collider")?;
                arm
            }
            false => 0.,
        };
        valid(check_finite(rolling)? >= 0., "rolling resistance")?;
        let mut parts = Geometry::read(collider, w, e, root)?;
        let centre = vec3(body.mass.local_centre);
        let (core_reach, radius) = if root != e {
            let reach = parts.child_reach(relative, centre);
            parts.attach(relative);
            reach
        } else {
            (parts.turn(centre), parts.reach(centre))
        };
        body.radius = check_finite(radius)?;
        if body.rigid.ccd_mode & !NO_SLEEP == CcdMode::SWEPT {
            body.check_sweep_domain(c.dt / c.substeps as f32, parts.solid_radius())?;
        }
        let placed = parts.placed(&body);
        let mut proxy = Self {
            id: EntityKey::from_entity(e),
            body,
            placed,
            collider,
            material,
            rolling,
            parts,
            core_reach,
            bound: bounds(&[body.p], 0.),
            inputs: inputs::Inputs::read(w, e, root, relative),
        };
        if let Some(target) = body
            .target
            .filter(|_| collider.is_some() && !body.moving_prescription())
        {
            proxy.body.endpoint_moves = proxy.endpoint_bound(target, 0.) != proxy.placed.bounds(0.);
        }
        Ok(proxy)
    }

    fn endpoint_bound(&self, pose: Pose, slop: f32) -> Aabb {
        let end = Body {
            pose,
            rot: orthonormal(pose.rotation),
            ..self.body
        };
        self.parts.placed(&end).bounds(slop)
    }

    pub fn resting_bound(&self, slop: f32) -> Aabb {
        self.collider
            .map_or_else(|| bounds(&[self.body.p], 0.), |_| self.placed.bounds(slop))
    }
    fn predict(&self, c: PhysicsConfig, g: V) -> Result<Aabb, StepError> {
        let b = &self.body;
        let mut bounds = self.resting_bound(c.slop);
        if let Some(target) = b
            .target
            .filter(|_| b.endpoint_moves && self.collider.is_some())
        {
            let end = self.endpoint_bound(target, c.slop);
            bounds.min = minv(bounds.min, end.min);
            bounds.max = maxv(bounds.max, end.max);
        }
        if b.awake() || b.wake {
            // Nonnegative damping can only shorten each contribution to travel.
            let force = if b.dynamic() {
                g * b.rigid.gravity_scale + vec3(b.force.force) * b.mass.inv_mass
            } else {
                V::ZERO
            };
            let accel = check_vec3(force * (c.dt * c.dt))?;
            let v = if b.target.is_some() {
                b.prescribed_linear
            } else {
                b.v
            };
            let v = check_vec3(v * c.dt)?;
            let angle = (tumble::speed_bound(b)
                + vec3(b.force.torque).length()
                    * b.mass.inv_inertia[..3].iter().sum::<f32>()
                    * c.dt)
                * c.dt;
            let radius = b.radius
                + if b.target.is_some() {
                    vec3(b.mass.local_centre).length()
                } else {
                    0.
                };
            let r = V::splat(radius * angle.min(2.));
            bounds.min += minv(v, V::ZERO) + minv(accel, V::ZERO) - r;
            bounds.max += maxv(v, V::ZERO) + maxv(accel, V::ZERO) + r;
        }
        check_vec3(bounds.min)?;
        check_vec3(bounds.max)?;
        Ok(bounds)
    }
}
#[derive(Clone, Default)]
pub(crate) struct Derived {
    pub since: Option<Revision>,
    /// Every proxy holds the rows as they were at `since`: set by an accepted
    /// step and by the repair of a load or a fork, which compares against the
    /// rows it read; clear after a refusal until a step is accepted.
    pub rows_current: bool,
    /// Whether the registration holds the rolling resistance column: copied
    /// from the capability by each step, boundary and reopen.
    pub rolling: bool,
    /// Seed: every marked row reads as changed (`Some(false)`) or as
    /// unchanged (`Some(true)`).
    #[cfg(test)]
    pub(crate) unchanged_seed: Option<bool>,
    #[cfg(test)]
    pub(crate) broad_visits: std::cell::Cell<u64>,
    #[cfg(test)]
    pub(super) refresh_rows: usize,
    /// Seed, once, on the next mark repair: drop one marked proxy (1), one
    /// marked incidence (2) or one marked joint (3).
    #[cfg(test)]
    pub(crate) drop_seed: u8,
    /// Joints a refresh installed or removed, counted for the restore law.
    #[cfg(test)]
    pub(crate) joint_reads: usize,
    /// Seed: a marked joint reads and reinstalls every joint.
    #[cfg(test)]
    pub(crate) joint_seed: bool,
    /// Seed: the cold walk spends a unit on each indexed neighbour the bounds
    /// reject (1) or keeps its list after a removal (2).
    #[cfg(test)]
    pub(crate) cold_seed: u8,
    pub shape_digest: u64,
    /// A collider's proxy was removed since the last step: the cold walk's
    /// retained list may name it.
    pub removed: bool,
    pub shape_changed: bool,
    /// The sorted indices an incremental refresh read again as edited, carried
    /// edits included, so a save between an edit and its step loses none.
    pub reread: Vec<u32>,
    pub settings: Option<(PhysicsConfig, Gravity3D)>,
    pub slots: Vec<Option<Proxy>>,
    pub bodies: usize,
    pub tree: tree::Tree,
    pub movers: Vec<u32>,
    children: Vec<Vec<u32>>,
    walk: Vec<u32>,
    pub adjacent: Vec<Vec<ManifoldKey>>,
    pub saved_pairs: Option<SavedPairs<ManifoldMeta3D>>,
    pub colliders: usize,
    pub swept_colliders: usize,
    pub collider_keys: exact_game_core::PagedMap<EntityKey, ()>,
    pub joints: Vec<(Entity, Joint3D)>,
    /// The joints as they were last read, whose endpoints a marked joint had
    /// before its edit; kept through a refusal and read from the rows on reopen.
    pub known: Vec<(Entity, Joint3D)>,
    /// Edits carried from a save, a checkpoint or a refused step, which the next
    /// refresh treats as marked ([`Owed`]).
    pub(super) retry: Vec<u32>,
    /// The revision through which `retry` holds every row changed since
    /// `since`: the boundary's or the step's classification, kept through a
    /// refusal so the marks it compared with the accepted index are not read
    /// again without that index (LLP 1188 D3).
    pub(super) classified: Option<Revision>,
    pub(super) retry_targets: Vec<u32>,
    pub target_only: Vec<u32>,
    /// Already placed commands to consume after admission, without gathering their roots.
    pub holds: Vec<Entity>,
    #[cfg(test)]
    pub wake_holds: bool,
}
impl Derived {
    #[cfg(test)]
    pub(crate) fn held_bytes(&self) -> usize {
        use crate::work_laws::bytes;
        bytes(&self.slots)
            + bytes(&self.movers)
            + bytes(&self.children)
            + bytes(&self.walk)
            + bytes(&self.adjacent)
            + bytes(&self.joints)
            + bytes(&self.known)
            + bytes(&self.holds)
            + bytes(&self.target_only)
            + bytes(&self.retry)
            + bytes(&self.retry_targets)
            + bytes(&self.reread)
            + self.children.iter().map(bytes).sum::<usize>()
            + self.adjacent.iter().map(bytes).sum::<usize>()
            + self.tree.held_bytes()
    }
    #[cfg(test)]
    pub(crate) fn visit(&self, n: u64) {
        self.broad_visits.set(self.broad_visits.get() + n);
    }
    /// What a rebuild from the rows must reproduce: every proxy's read state
    /// and bound, the incidence lists, the joints, the children and the
    /// movers, in a form independent of the order they were written in.
    pub fn fingerprint(&self) -> String {
        let mut out = String::new();
        let mut put = |s: String| {
            out.push_str(&s);
            out.push('\n');
        };
        for p in self.slots.iter().flatten() {
            let b = &p.body;
            put(format!(
                "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
                (p.id, b.id, b.pose, b.target, b.rigid, b.mass, b.force),
                b.saved,
                (b.p, b.rot, b.v, b.spin, b.radius),
                p.collider,
                p.material,
                (p.bound.min, p.bound.max),
                p.placed.len(),
                p.parts.len(),
                self.incident(p.id.index).collect::<Vec<_>>(),
                {
                    let mut c = self.children(p.id.index).to_vec();
                    sort(&mut c);
                    c
                },
                self.movers.binary_search(&p.id.index).is_ok(),
                self.collider_keys.get(&p.id).is_some(),
                (self.bodies, self.colliders),
            ));
        }
        for (i, list) in self.adjacent.iter().enumerate() {
            if !list.is_empty() && self.get(i as u32).is_none() {
                put(format!("orphan {i} {list:?}"));
            }
        }
        for (e, j) in &self.joints {
            put(format!("joint {e:?} {j:?}"));
        }
        out
    }
    pub fn get(&self, i: u32) -> Option<&Proxy> {
        self.slots.get(i as usize)?.as_ref()
    }
    pub fn body(&self, k: EntityKey) -> Option<&Proxy> {
        self.get(k.index).filter(|p| p.id == k)
    }
    pub fn get_mut(&mut self, i: u32) -> Option<&mut Proxy> {
        self.slots.get_mut(i as usize)?.as_mut()
    }
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.slots.iter().flatten().map(|p| p.id.index)
    }
    pub fn children(&self, root: u32) -> &[u32] {
        self.children.get(root as usize).map_or(&[], Vec::as_slice)
    }
    pub fn family(&self, root: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::once(root).chain(self.children(root).iter().copied())
    }

    fn owner(w: &World, e: Entity) -> Result<Option<(Entity, Pose)>, StepError> {
        let mut local = Pose::IDENTITY;
        let mut owner = e;
        while !w.has::<RigidBody3D>(owner) {
            let Some(parent) = w.parent(owner) else {
                return Ok(None);
            };
            let p = w.get::<Transform>(owner).map_or(Pose::IDENTITY, |p| p.0);
            local = rigid_pose(p)?.compose(local);
            owner = parent;
        }
        Ok(Some((owner, local)))
    }
    /// Whether the row of column `T` that `id` holds is the one the index read
    /// at `since` ([`inputs::Indexed`]); an index without a proxy for it, or
    /// whose proxies are not those of `since`, counts it changed.
    fn unchanged<T: inputs::Indexed>(&self, w: &World, marks: &engine::Marks<'_>, id: u32) -> bool {
        #[cfg(test)]
        if let Some(seed) = self.unchanged_seed {
            return seed;
        }
        let Some(p) = self.get(id).filter(|_| self.rows_current) else {
            return false;
        };
        let e = p.id.to_entity();
        marks.entity(id) == Some(e) && T::same(p, w.get::<T>(e).map(|row| *row))
    }
    /// Whether `id`, an entity between a rigid root and its colliders with a
    /// pose and no proxy of its own, still places every collider below it
    /// where the index read it.
    fn unchanged_ancestor(&self, w: &World, marks: &engine::Marks<'_>, id: u32) -> bool {
        #[cfg(test)]
        if let Some(seed) = self.unchanged_seed {
            return seed;
        }
        let Some(e) = marks
            .entity(id)
            .filter(|_| self.rows_current && self.get(id).is_none())
        else {
            return false;
        };
        if w.has::<RigidBody3D>(e) || w.has::<Collider>(e) {
            return false;
        }
        let mut walk = vec![e];
        while let Some(x) = walk.pop() {
            for c in w.children(x) {
                if w.has::<RigidBody3D>(c) {
                    return false;
                }
                if w.has::<Collider>(c) {
                    let key = EntityKey::from_entity(c);
                    let read = self.get(c.index).filter(|p| p.id == key);
                    let placed = read.zip(Self::owner(w, c).ok().flatten()).is_some_and(
                        |(p, (root, local))| {
                            p.body.id == EntityKey::from_entity(root) && local == p.inputs.relative
                        },
                    );
                    if !placed {
                        return false;
                    }
                }
                walk.push(c);
            }
        }
        true
    }
    /// Whether the joint `id` holds is the row the index last read.
    fn same_joint(&self, w: &World, marks: &engine::Marks<'_>, id: u32) -> bool {
        #[cfg(test)]
        if let Some(seed) = self.unchanged_seed {
            return seed;
        }
        let at = self.known.binary_search_by_key(&id, |(e, _)| e.index);
        let Some(&(e, row)) = at
            .ok()
            .filter(|_| self.rows_current)
            .map(|at| &self.known[at])
        else {
            return false;
        };
        marks.entity(id) == Some(e) && w.get::<Joint3D>(e).is_some_and(|now| *now == row)
    }
    /// The indices a refresh since `since` treats as edited, into `old`, and the
    /// roots whose only write is a target, into `targets`, both sorted: the
    /// carried edits, the rows marked since `since`, a moved or reparented
    /// entity's subtree, the endpoints a marked joint had when last read
    /// (`known`) and has now (read into `now`), and each collider's root and a
    /// root's children; the two lists are disjoint after the expansion. Returns
    /// whether the joints were read, and the refusal of a child's pose, which
    /// leaves every row collected in `old`. The boundary hook records what this
    /// finds ([`Owed`]), so a load continues as the uninterrupted world does.
    #[allow(clippy::too_many_arguments)]
    pub fn edited(
        &self,
        w: &World,
        key: &EngineKey,
        since: Revision,
        old: &mut Vec<u32>,
        targets: &mut Vec<u32>,
        walk: &mut Vec<u32>,
    ) -> (JointRead<Joint3D>, Result<(), StepError>) {
        let l = *w.resource::<Limits>();
        let marks = engine::marks(w, key);
        old.clone_from(&self.retry);
        targets.clone_from(&self.retry_targets);
        if marks.revision() != since {
            walk.clear();
            walk.extend(marks.marked_links(since));
            // A marked row that holds what the index read at `since` changed
            // nothing: it wakes nothing and is owed nothing.
            macro_rules! changed {
                ($($t:ty),*) => { $(
                    let rows = marks.marked::<$t>(since);
                    old.extend(rows.filter(|&id| !self.unchanged::<$t>(w, &marks, id)));
                )* }
            }
            let poses = old.len();
            let rows = marks.marked::<Transform>(since);
            old.extend(rows.filter(|&id| {
                !self.unchanged::<Transform>(w, &marks, id)
                    && !self.unchanged_ancestor(w, &marks, id)
            }));
            walk.extend_from_slice(&old[poses..]);
            changed!(RigidBody3D, Velocity3D, MassProps3D, Forces3D);
            changed!(Collider, Material, ShapeRef);
            if self.rolling {
                changed!(RollingResistance);
            }
            let joints = marks.marked::<Joint3D>(since);
            old.extend(joints.filter(|&id| !self.same_joint(w, &marks, id)));
            targets.extend(marks.marked::<KinematicTarget>(since));
            while let Some(id) = walk.pop() {
                if let Some(e) = marks.entity(id) {
                    old.push(id);
                    walk.extend(w.children(e).map(|e| e.index));
                }
            }
        }
        // A joint whose row is edited owes the endpoints it had when last read
        // and those it has now: each marked joint is read, and every joint only
        // where a reduced limit is checked against the whole index.
        let read = if self.adjacent.len() > l.max_entity_slots as usize {
            JointRead::all(w)
        } else if marks.marked::<Joint3D>(since).next().is_some() {
            #[cfg(test)]
            if self.joint_seed {
                return (JointRead::all(w), Ok(()));
            }
            JointRead::marked(w, &marks, since)
        } else {
            JointRead::Unread
        };
        if !matches!(read, JointRead::Unread) {
            for i in 0..old.len() {
                let id = old[i];
                if let Ok(at) = self.known.binary_search_by_key(&id, |(e, _)| e.index) {
                    old.extend(self.known[at].1.endpoints.map(|k| k.index));
                }
                if let Some(j) = marks.entity(id).and_then(|e| w.get::<Joint3D>(e)) {
                    old.extend(j.endpoints.map(|k| k.index));
                }
            }
        }
        sort_unique(old);
        sort_unique(targets);
        let expanded = self.expand(w, key, old);
        targets.retain(|id| old.binary_search(id).is_err());
        (read, expanded)
    }
    /// Adds each collider's root and each root's children to `old`, sorted,
    /// each root's children once: those the last refresh composed and those the
    /// hierarchy holds now, so a world whose derived state was dropped by a
    /// refusal owes what one that kept it owes. A child whose pose is refused
    /// names no root; the first such refusal, in index order, is returned after
    /// every other row is added.
    pub(crate) fn expand(
        &self,
        w: &World,
        key: &EngineKey,
        old: &mut Vec<u32>,
    ) -> Result<(), StepError> {
        let marks = engine::marks(w, key);
        let initial = old.len();
        let mut refused = Ok(());
        for i in 0..initial {
            let id = old[i];
            if let Some(p) = self.get(id).filter(|p| p.id != p.body.id) {
                old.push(p.body.id.index);
            }
            if let Some(e) = marks
                .entity(id)
                .filter(|&e| w.has::<Collider>(e) && !w.has::<RigidBody3D>(e))
            {
                match Self::owner(w, e) {
                    Ok(root) => old.extend(root.map(|(root, _)| root.index)),
                    Err(error) => refused = refused.and(Err(error)),
                }
            }
        }
        sort_unique(old);
        let roots = old.len();
        let mut walk = Vec::new();
        for i in 0..roots {
            let root = old[i];
            old.extend_from_slice(self.children(root));
            let Some(e) = marks.entity(root).filter(|&e| w.has::<RigidBody3D>(e)) else {
                continue;
            };
            walk.extend(w.children(e));
            while let Some(child) = walk.pop() {
                if !w.has::<RigidBody3D>(child) {
                    old.push(child.index);
                    walk.extend(w.children(child));
                }
            }
        }
        sort_unique(old);
        refused
    }
    pub fn refresh(
        &mut self,
        w: &World,
        key: &EngineKey,
        old: &mut Vec<u32>,
        repair: bool,
    ) -> Result<(), StepError> {
        let (c, g) = (*w.resource::<PhysicsConfig>(), *w.resource::<Gravity3D>());
        let l = *w.resource::<Limits>();
        old.clear();
        let marks = engine::marks(w, key);
        let rebuild = self.since.is_none();
        #[cfg(test)]
        let drop = match repair && !rebuild {
            true => std::mem::take(&mut self.drop_seed),
            false => 0,
        };
        #[cfg(test)]
        let (mut skip_incidence, mut skip_joint) = (drop == 2, drop == 3);
        let check_retained_incidence = self.adjacent.len() > l.max_entity_slots as usize;
        let mut targets = std::mem::take(&mut self.target_only);
        targets.clear();
        let mut walk = std::mem::take(&mut self.walk);
        let (joints, refused) = match self.since {
            Some(since) => self.edited(w, key, since, old, &mut targets, &mut walk),
            None => {
                old.clone_from(&self.retry);
                w.query::<&RigidBody3D>()
                    .for_each_entity(|e, _| old.push(e.index));
                w.query::<&Collider>()
                    .for_each_entity(|e, _| old.push(e.index));
                // A child's pose is checked before any row is read, as an
                // incremental refresh checks it.
                sort_unique(old);
                (JointRead::all(w), self.expand(w, key, old))
            }
        };
        self.walk = walk;
        joints.apply(&mut self.known, |_, _, _| Ok(()))?;
        if !rebuild {
            self.retry.clone_from(old);
            self.classified = Some(marks.revision());
            self.retry_targets.clone_from(&targets);
        }
        self.target_only = targets;
        refused?;
        let pairs = SavedPairs::capture(w, &w.resource::<ManifoldMetas3D>().0);
        let before = self.saved_pairs.take();
        pairs.refresh(before.as_ref(), l, check_retained_incidence, |key, live| {
            // Seed: drop the first marked incidence edit that changes the index.
            #[cfg(test)]
            if skip_incidence && self.incident(key.low.index).any(|k| *k == key) != live {
                skip_incidence = false;
                return;
            }
            self.incidence(key, live);
        })?;
        self.saved_pairs = Some(pairs);
        // Each joint read is checked before any is installed; the step finds
        // a joint by its index in entity order.
        let rows: Vec<&Joint3D> = match &joints {
            JointRead::All(now) => now.iter().map(|(_, j)| j).collect(),
            JointRead::Marked(changes) => changes
                .iter()
                .filter_map(|c| c.1.as_ref().map(|r| &r.1))
                .collect(),
            JointRead::Unread => Vec::new(),
        };
        for j in rows {
            let [a, b] = j.endpoints;
            Pair::new(a, b)?;
            capacity(
                "max_entity_slots",
                1 + u64::from(a.index.max(b.index)),
                l.max_entity_slots,
            )?;
        }
        let mut list = std::mem::take(&mut self.joints);
        let installed = joints.apply(&mut list, |e, j, add| {
            #[cfg(test)]
            {
                self.joint_reads += 1;
                if add && std::mem::take(&mut skip_joint) {
                    return Ok(());
                }
            }
            let [a, b] = j.endpoints;
            self.incidence(boundary::key(Pair::new(a, b)?, u32::MAX - 1, e.index), add);
            Ok(())
        });
        self.joints = list;
        installed?;
        if check_retained_incidence {
            self.adjacent.truncate(l.max_entity_slots as usize);
        }
        let shape_digest = engine::resource_digest::<Shapes3D>(w, key);
        let refresh_shapes = self.shape_digest != shape_digest;
        self.shape_digest = shape_digest;
        self.shape_changed = w
            .resource::<SolverDiagnostics>()
            .accepted_shape_table
            .is_some_and(|before| before != self.shape_digest);
        if !rebuild && (self.shape_changed || refresh_shapes) {
            w.query::<&ShapeRef>().for_each_entity(|e, _| {
                old.push(e.index);
                // A table edit also changes the referenced part's rigid root.
                if let Some(part) = self.get(e.index) {
                    old.push(part.body.id.index);
                }
            });
        }
        if repair {
            if let Some(since) = self.since {
                old.extend(marks.marked_entities(since).map(|(index, _)| index));
            }
            if let Some((before, _)) = self.settings {
                if before.slop != c.slop {
                    old.extend(self.ids());
                } else if before.dt != c.dt {
                    old.extend_from_slice(&self.movers);
                }
            }
        }
        sort_unique(old);
        self.target_only.retain(|id| old.binary_search(id).is_err());
        self.holds
            .retain(|e| !rebuild && self.target_only.binary_search(&e.index).is_err());
        if !rebuild {
            for &id in &self.target_only {
                let held = self.get(id).filter(|p| {
                    !repair
                        && p.id == p.body.id
                        && p.body.rigid.motion_kind == MotionKind::KINEMATIC
                        && p.body.target.is_none()
                        && !refresh_shapes
                        && w.get::<KinematicTarget>(p.id.to_entity())
                            .is_some_and(|row| {
                                row.active == 1 && check_pose(row.pose) == Ok(p.body.pose)
                            })
                });
                #[cfg(test)]
                let held = held.filter(|_| !self.wake_holds);
                if let Some(p) = held {
                    self.holds.push(p.id.to_entity());
                    continue;
                }
                old.push(id);
            }
            sort_unique(old);
            self.expand(w, key, old)?;
            self.reread.clone_from(old);
        } else {
            self.reread.clear();
        }
        self.holds.retain(|e| old.binary_search(&e.index).is_err());
        self.movers.retain(|i| old.binary_search(i).is_err());
        old.retain(|&id| {
            self.get(id).is_some()
                || self.incident(id).next().is_some()
                || marks
                    .entity(id)
                    .is_some_and(|e| w.has::<RigidBody3D>(e) || w.has::<Collider>(e))
        });
        #[cfg(test)]
        if drop == 1 {
            // The first marked proxy whose body's rows changed.
            let stale = |p: &Proxy| {
                let e = p.body.id.to_entity();
                w.get::<Transform>(e).is_some_and(|t| t.0 != p.body.pose)
                    || w.get::<Velocity3D>(e).is_some_and(|v| *v != p.body.saved)
            };
            if let Some(at) = old.iter().position(|&i| self.get(i).is_some_and(stale)) {
                old.remove(at);
            }
        }
        let rolling = self.rolling;
        self.walk.clear();
        for &id in old.iter() {
            #[cfg(test)]
            {
                self.refresh_rows += 1;
                self.visit(1);
            }
            let i = id as usize;
            let mut prior_collider = None;
            if let Some(p) = self.slots.get_mut(i).and_then(Option::take) {
                if p.id == p.body.id {
                    self.bodies -= 1
                } else {
                    self.children[p.body.id.index as usize].retain(|&k| k != id)
                }
                if p.collider.is_some() {
                    prior_collider = Some(p.id);
                    self.colliders -= 1;
                    self.swept_colliders -=
                        usize::from(p.body.rigid.ccd_mode & !NO_SLEEP == CcdMode::SWEPT);
                }
            }
            let e = marks
                .entity(id)
                .filter(|&e| w.has::<RigidBody3D>(e) || w.has::<Collider>(e));
            let Some((e, root, local)) = e
                .map(|e| Self::owner(w, e).map(|r| r.map(|(root, local)| (e, root, local))))
                .transpose()?
                .flatten()
            else {
                if let Some(prior) = prior_collider {
                    self.collider_keys.remove(&prior);
                    self.removed = true;
                }
                self.tree.remove(id);
                continue;
            };
            capacity(
                "max_entity_slots",
                u64::from(id.max(root.index)) + 1,
                l.max_entity_slots,
            )?;
            let mut p = Proxy::read(w, e, root, local, c, rolling)?;
            if p.body.endpoint_moves {
                self.walk.push(root.index);
            }
            let held = self.held(&p.body);
            p.body.wake = !repair && !rebuild && !held;
            // The index holds the stationary body, and the saved input still
            // needs consuming, including on the first step after a rebuild.
            let hold = p.body.target.is_none()
                && p.body.rigid.motion_kind == MotionKind::KINEMATIC
                && w.get::<KinematicTarget>(root)
                    .is_some_and(|row| row.active == 1);
            if hold && e == root {
                self.holds.push(root);
            }
            if hold && held && !repair && !rebuild {
                p.bound = p.resting_bound(c.slop);
                self.tree.update(id, p.bound);
            }
            if p.body.awake() {
                self.movers.push(id)
            }
            if e == root {
                self.bodies += 1
            } else {
                let r = root.index as usize;
                if self.children.len() <= r {
                    self.children.resize_with(r + 1, Vec::new);
                }
                self.children[r].push(id);
            }
            if p.collider.is_some() {
                self.colliders += 1;
                self.swept_colliders +=
                    usize::from(p.body.rigid.ccd_mode & !NO_SLEEP == CcdMode::SWEPT);
            }
            let collider = p.collider.map(|_| p.id);
            if collider != prior_collider {
                if let Some(prior) = prior_collider {
                    self.collider_keys.remove(&prior);
                }
                if let Some(key) = collider {
                    self.collider_keys.insert(key, ());
                }
            }
            if i >= self.slots.len() {
                self.slots.resize_with(i + 1, Default::default);
            }
            self.slots[i] = Some(p);
        }
        // Wake the whole support, including contacts on another child.
        sort_unique(&mut self.walk);
        for &root in &self.walk {
            let children = self
                .children
                .get(root as usize)
                .map_or(&[][..], Vec::as_slice);
            for &id in std::iter::once(&root).chain(children) {
                if let Some(p) = self.slots[id as usize].as_mut() {
                    p.body.endpoint_moves = true;
                }
            }
        }
        sort_unique(&mut self.holds);
        if !repair && !rebuild && !self.holds.is_empty() {
            old.retain(|&id| {
                self.get(id).is_none_or(|p| {
                    !self.held(&p.body) || self.holds.binary_search(&p.body.id.to_entity()).is_err()
                })
            });
        }
        old.retain(|&id| self.get(id).is_some() || self.incident(id).next().is_some());
        if self.slots.len() > l.max_entity_slots as usize {
            let required = self
                .slots
                .iter()
                .rposition(Option::is_some)
                .map_or(0, |i| i + 1);
            capacity("max_entity_slots", required as u64, l.max_entity_slots)?;
            self.slots.truncate(required);
        }
        self.settings = Some((c, g));
        Ok(())
    }
    /// What a query reads beside the retained index, writing nothing: where
    /// the index is current, the rows edited since its accepted step; where it
    /// is not, every row. Returns those indices, sorted, and the proxies they
    /// hold now, read as a refresh reads them; a removed row holds none.
    pub(crate) fn query_read(
        &self,
        w: &World,
        key: &EngineKey,
        current: bool,
    ) -> Result<(Vec<u32>, Vec<Proxy>), StepError> {
        let c = *w.resource::<PhysicsConfig>();
        let marks = engine::marks(w, key);
        let mut old = Vec::new();
        match self.since.filter(|_| current) {
            Some(since) => {
                let (mut targets, mut walk) = (Vec::new(), Vec::new());
                self.edited(w, key, since, &mut old, &mut targets, &mut walk)
                    .1?;
                // A target row is validated as the step validates it.
                old.append(&mut targets);
                if engine::resource_digest::<Shapes3D>(w, key) != self.shape_digest {
                    w.query::<&ShapeRef>()
                        .for_each_entity(|e, _| old.push(e.index));
                }
                sort_unique(&mut old);
                self.expand(w, key, &mut old)?;
            }
            None => {
                w.query::<&RigidBody3D>()
                    .for_each_entity(|e, _| old.push(e.index));
                w.query::<&Collider>()
                    .for_each_entity(|e, _| old.push(e.index));
                sort_unique(&mut old);
                Self::default().expand(w, key, &mut old)?;
            }
        }
        let mut read = Vec::new();
        let rolling = self.rolling;
        for &id in &old {
            let Some(e) = marks
                .entity(id)
                .filter(|&e| w.has::<RigidBody3D>(e) || w.has::<Collider>(e))
            else {
                continue;
            };
            if let Some((root, local)) = Self::owner(w, e)? {
                read.push(Proxy::read(w, e, root, local, c, rolling)?);
            }
        }
        Ok((old, read))
    }
    pub fn accepted(&mut self, revision: Revision) {
        self.since = Some(revision);
        self.rows_current = true;
        self.retry.clear();
        self.retry_targets.clear();
        self.classified = None;
    }
    /// A target-only write that prescribes no motion, active or not, wakes
    /// nothing: a sleeping dynamic body stays asleep, an awake one moves on.
    pub fn held(&self, b: &Body) -> bool {
        #[cfg(test)]
        if self.wake_holds {
            return false;
        }
        (!b.dynamic() || !b.awake())
            && !b.moving_prescription()
            && self.target_only.binary_search(&b.id.index).is_ok()
    }
    pub fn update_bound(&mut self, id: u32, wake: bool) -> Result<(), StepError> {
        #[cfg(test)]
        self.visit(1);
        let (c, gravity) = self.settings.unwrap();
        if let Some(p) = self.get_mut(id) {
            p.body.wake |= wake && p.body.saved.flags & FLAG_ASLEEP != 0;
            p.bound = p.predict(c, vec3(gravity.acceleration))?;
            let (e, b) = (p.id.to_entity(), p.bound);
            self.tree.update(e.index, b);
        }
        Ok(())
    }
    pub fn candidate(&self, p: &Proxy, j: u32, bound: Aabb) -> Option<Pair> {
        #[cfg(test)]
        self.visit(1);
        let q = self.get(j)?;
        (p.body.id != q.body.id && bound.intersects(&q.bound) && p.allows(q))
            .then(|| Pair::new(p.id, q.id).unwrap_or_else(|_| unreachable!()))
    }
    pub fn neighbors(&self, id: u32, include: impl Fn(u32) -> bool, out: &mut Vec<Pair>) {
        #[cfg(test)]
        self.visit(1);
        if let Some(p) = self.get(id) {
            self.tree.query(p.bound, |j| {
                if include(j) {
                    out.extend(self.candidate(p, j, p.bound))
                }
            });
        }
    }
    /// The bound the cold walk reads: an awake body's prediction, refreshed
    /// this step, and otherwise the resting bound, so the walk is the same
    /// whatever envelope the index retained and after a load or a fork.
    pub fn cold_bound(&self, p: &Proxy) -> Aabb {
        match p.body.awake() {
            true => p.bound,
            false => p.resting_bound(self.settings.map_or(0., |s| s.0.slop)),
        }
    }
    /// The cursor's low collider and its first listed candidate at or after
    /// the saved high key, with that candidate's successor. The list holds
    /// only candidates the canonical bounds admit, so a quota unit is spent on
    /// a pair that is narrowed; enumerating it is counted.
    pub fn cold_candidate(
        &self,
        start: Pair,
        upper: EntityKey,
        neighbors: &mut ColdNeighbors,
        #[cfg(test)] (visits, listed): (&mut usize, &mut usize),
    ) -> Option<(Pair, [usize; 2], Option<u32>)> {
        let low = self.body(start.low)?;
        let bound = self.cold_bound(low);
        let canonical = |j: u32| {
            self.get(j).is_some_and(|q| {
                low.body.id != q.body.id && low.allows(q) && bound.intersects(&self.cold_bound(q))
            })
        };
        // Seed: list every indexed neighbour and spend a unit on each reject.
        #[cfg(test)]
        let admits = |j: u32| self.cold_seed == 1 && self.get(j).is_some() || canonical(j);
        #[cfg(not(test))]
        let admits = canonical;
        let (_listed, found) = neighbors.seek(
            start,
            upper.index,
            |ids| {
                self.tree.query(bound, |i| ids.push(i));
            },
            admits,
        );
        #[cfg(test)]
        {
            *visits += 1;
            *listed += _listed;
        }
        let (high, following) = found?;
        let Some(high) = self.get(high) else {
            // A proxy removed since the list was made: continue within this low.
            let high = EntityKey {
                index: high,
                generation: 0,
            };
            return Some((
                Pair {
                    low: start.low,
                    high,
                },
                [0, 0],
                following,
            ));
        };
        #[cfg(test)]
        {
            *visits += 1;
        }
        let pair = Pair {
            low: start.low,
            high: high.id,
        };
        #[cfg(test)]
        if self.cold_seed == 1 && !canonical(high.id.index) {
            return Some((pair, [0, 0], following));
        }
        Some((pair, [low.placed.len(), high.placed.len()], following))
    }
    pub fn incident(&self, id: u32) -> impl Iterator<Item = &ManifoldKey> {
        self.adjacent.get(id as usize).into_iter().flatten()
    }
    pub fn incidence(&mut self, k: ManifoldKey, live: bool) {
        for i in [k.low.index as usize, k.high.index as usize] {
            if i >= self.adjacent.len() {
                if !live {
                    continue;
                }
                self.adjacent.resize_with(i + 1, Vec::new);
            }
            let v = &mut self.adjacent[i];
            if live {
                if v.last() < Some(&k) {
                    v.push(k);
                } else if let Err(at) = v.binary_search(&k) {
                    v.insert(at, k);
                }
            } else {
                v.retain(|old| *old != k);
            }
        }
    }
}

#[cfg(test)]
use crate::fallback_tests::common;

#[cfg(test)]
#[test]
fn seeded_saved_pair_refusal_leaves_incidence_unallocated() {
    for touching in [true, false] {
        let mut sim = common::scene();
        sim.edit(|w| {
            w.resource_mut::<Limits>().max_entity_slots = 8;
            let low = EntityKey {
                index: 1,
                generation: 0,
            };
            for index in [7, 128] {
                let high = EntityKey {
                    index,
                    generation: 0,
                };
                if touching {
                    w.resource_mut::<TouchingSet>()
                        .0
                        .insert(Pair { low, high }, ());
                } else {
                    w.resource_mut::<ManifoldMetas3D>().0.insert(
                        ManifoldKey {
                            low,
                            high,
                            ..Default::default()
                        },
                        ManifoldMeta3D::default(),
                    );
                }
            }
            let mut derived = Derived::default();
            let before = (derived.adjacent.len(), derived.adjacent.capacity());
            let key = w.capability::<Physics3D>().key;
            let failure = derived
                .refresh(w, &key, &mut Vec::new(), false)
                .unwrap_err();
            assert_eq!(
                failure,
                StepError::Capacity {
                    field: "max_entity_slots",
                    required: 129,
                    limit: 8,
                }
            );
            assert_eq!(
                (derived.adjacent.len(), derived.adjacent.capacity()),
                before,
                "saved pair refusal grew incidence"
            );
        });
    }
}
