use super::*;
use exact_game_collide::Collider;
use exact_game_spatial::Aabb;
pub(crate) const MARGIN: Vec3 = Vec3::new(0.1, 0.1, 0.);
pub(crate) fn space(v: V) -> Vec3 {
    Vec3::new(norm_zero(v.x), norm_zero(v.y), 0.)
}
pub(crate) fn bounds(points: &[V], radius: f32) -> Aabb {
    let mut lo = V::splat(f32::INFINITY);
    let mut hi = -lo;
    for &p in points {
        lo = V::new(det_min(lo.x, p.x), det_min(lo.y, p.y));
        hi = V::new(det_max(hi.x, p.x), det_max(hi.y, p.y));
    }
    Aabb {
        min: space(lo - V::splat(radius)),
        max: space(hi + V::splat(radius)),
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
    pub source: Option<Box<Geometry>>,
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
        (root, local): (Entity, Pose),
        c: PhysicsConfig,
        automatic: Option<MassProps2D>,
        tables: &mut Option<Shapes2D>,
        rolling: bool,
    ) -> Result<Self, StepError> {
        let mut body = Body::read(w, root, c.dt, automatic)?;
        check_vec2(body.p)?;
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
        let mut parts = Geometry::read(collider, w, e, tables)?;
        // Terrain is static (LLP 1188 D1); the typed calls refuse a moving chain by this name.
        let fixed = body.rigid.motion_kind == MotionKind::STATIC;
        valid(fixed || !parts.chain, "static terrain body")?;
        let source = (e != root).then(|| Box::new(parts.clone()));
        if e != root {
            // A compound child moves with its root alone (LLP 1188 D1).
            let target = w.get::<KinematicTarget>(e).is_some_and(|t| t.active != 0);
            valid(!target, "compound child motion")?;
            parts.attach(local);
        }
        body.radius = check_finite(parts.reach(vec2(body.mass.local_centre)))?;
        if body.rigid.ccd_mode & !NO_SLEEP == CcdMode::SWEPT {
            body.check_sweep_domain(c.dt / c.substeps as f32, parts.solid_radius())?;
        }
        let placed = parts.placed(&body);
        Ok(Self {
            id: EntityKey::from_entity(e),
            body,
            placed,
            collider,
            material,
            rolling,
            parts,
            source,
            bound: bounds(&[body.p], 0.),
            inputs: inputs::Inputs::read(w, e, root, local),
        })
    }
    pub fn resting_bound(&self, slop: f32) -> Aabb {
        self.collider
            .map_or_else(|| bounds(&[self.body.p], 0.), |_| self.placed.bounds(slop))
    }
    fn predict(&self, c: PhysicsConfig, g: V) -> Result<Aabb, StepError> {
        let b = &self.body;
        let mut bounds = self.resting_bound(c.slop);
        if b.awake() || b.wake {
            // Nonnegative damping can only shorten each contribution to travel.
            let force = if b.dynamic() {
                g * b.rigid.gravity_scale + vec2(b.force.force) * b.mass.inv_mass
            } else {
                V::ZERO
            };
            let accel = check_vec2(force * (c.dt * c.dt))?;
            let (linear, radius) = b.sweep_motion(b.radius);
            let v = check_vec2(linear * c.dt)?;
            let angle = (b.spin.abs() + b.force.torque.abs() * b.mass.inv_inertia * c.dt) * c.dt;
            let r = V::splat(radius * angle.min(2.));
            let extrema = |f: fn(f32, f32) -> f32| {
                V::new(f(v.x, 0.) + f(accel.x, 0.), f(v.y, 0.) + f(accel.y, 0.))
            };
            bounds.min += space(extrema(det_min) - r);
            bounds.max += space(extrema(det_max) + r);
        }
        check_vec3(bounds.min)?;
        check_vec3(bounds.max)?;
        Ok(bounds)
    }
}
type Joints = Vec<(Entity, Joint2D)>;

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
    pub settings: Option<(PhysicsConfig, Gravity2D)>,
    pub shape_digest: u64,
    /// A collider's proxy was removed since the last step: the cold walk's
    /// retained list may name it.
    pub removed: bool,
    pub shape_changed: bool,
    pub tables: Option<Shapes2D>,
    pub slots: Vec<Option<Proxy>>,
    pub bodies: usize,
    pub grid: exact_game_spatial::OverlapGrid<Grid>,
    pub movers: Vec<u32>,
    children: Vec<Vec<u32>>,
    walk: Vec<u32>,
    mass_walk: Vec<assembly::Walk>,
    mass_solids: Vec<assembly::Solid>,
    automatic: Vec<(u32, MassProps2D)>,
    pub adjacent: Vec<Vec<ManifoldKey>>,
    pub saved_pairs: Option<SavedPairs<ManifoldMeta2D>>,
    pub colliders: usize,
    pub swept_colliders: usize,
    pub collider_keys: exact_game_core::PagedMap<EntityKey, ()>,
    pub joints: Joints,
    /// The joints as they were last read, whose endpoints a marked joint had
    /// before its edit; kept through a refusal and read from the rows on reopen.
    pub known: Joints,
    pub target_only: Vec<u32>,
    /// Edits carried from a save, a checkpoint or a refused step, which the next
    /// refresh treats as marked ([`Owed`]).
    pub retry: Vec<u32>,
    /// The revision through which `retry` holds every row changed since
    /// `since`: the boundary's or the step's classification, kept through a
    /// refusal so the marks it compared with the accepted index are not read
    /// again without that index (LLP 1188 D3).
    pub classified: Option<Revision>,
    pub retry_targets: Vec<u32>,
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
            + bytes(&self.target_only)
            + bytes(&self.retry)
            + bytes(&self.retry_targets)
            + bytes(&self.mass_walk)
            + bytes(&self.mass_solids)
            + bytes(&self.automatic)
            + self.children.iter().map(bytes).sum::<usize>()
            + self.adjacent.iter().map(bytes).sum::<usize>()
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
    /// Expand marked descendants to the roots they left or joined and then
    /// to each affected root's current children.
    fn expand(
        &self,
        w: &World,
        marks: engine::Marks<'_>,
        old: &mut Vec<u32>,
    ) -> Result<(), StepError> {
        let mut refused = Ok(());
        for i in 0..old.len() {
            let index = old[i];
            if let Some(p) = self.get(index).filter(|p| p.id != p.body.id) {
                old.push(p.body.id.index);
            }
            if let Some(e) = marks
                .entity(index)
                .filter(|&e| w.has::<Collider>(e) && !w.has::<RigidBody2D>(e))
            {
                match assembly::owner(w, e) {
                    Ok(root) => old.extend(root.map(|(root, _)| root.index)),
                    Err(err) => refused = refused.and(Err(err)),
                }
            }
        }
        sort_unique(old);
        let mut walk = Vec::new();
        for i in 0..old.len() {
            let id = old[i];
            old.extend_from_slice(self.children(id));
            if let Some(e) = marks.entity(id).filter(|&e| w.has::<RigidBody2D>(e)) {
                walk.extend(w.children(e));
                while let Some(child) = walk.pop() {
                    if !w.has::<RigidBody2D>(child) {
                        old.push(child.index);
                        walk.extend(w.children(child));
                    }
                }
            }
        }
        sort_unique(old);
        refused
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
        if w.has::<RigidBody2D>(e) || w.has::<Collider>(e) {
            return false;
        }
        let mut walk = vec![e];
        while let Some(x) = walk.pop() {
            for c in w.children(x) {
                if w.has::<RigidBody2D>(c) {
                    return false;
                }
                if w.has::<Collider>(c) {
                    let key = EntityKey::from_entity(c);
                    let read = self.get(c.index).filter(|p| p.id == key);
                    let placed = read.zip(assembly::owner(w, c).ok().flatten()).is_some_and(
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
        marks.entity(id) == Some(e) && w.get::<Joint2D>(e).is_some_and(|now| *now == row)
    }
    /// The indices a refresh since `since` treats as edited, into `old`, and
    /// those whose only write is a target, into `targets`, both sorted: the carried
    /// edits, the rows marked since `since`, a reparented entity, and the
    /// endpoints a marked joint had when last read (`known`) and has now; with no
    /// `since`, every body. Returns the
    /// joints, where they were read. The boundary hook records what this finds
    /// ([`Owed`]), so a load continues as the uninterrupted world does.
    pub fn edited(
        &self,
        w: &World,
        key: &EngineKey,
        since: Option<Revision>,
        old: &mut Vec<u32>,
        targets: &mut Vec<u32>,
        walk: &mut Vec<u32>,
    ) -> (JointRead<Joint2D>, Result<(), StepError>) {
        let marks = engine::marks(w, key);
        let Some(since) = since else {
            w.query::<&RigidBody2D>()
                .for_each_entity(|e, _| old.push(e.index));
            w.query::<&Collider>()
                .for_each_entity(|e, _| old.push(e.index));
            sort_unique(old);
            return (JointRead::all(w), self.expand(w, marks, old));
        };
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
            changed!(RigidBody2D, Velocity2D, MassProps2D, Forces2D);
            changed!(Collider, Material, ShapeRef);
            if self.rolling {
                changed!(RollingResistance);
            }
            let joints = marks.marked::<Joint2D>(since);
            old.extend(joints.filter(|&id| !self.same_joint(w, &marks, id)));
            targets.extend(marks.marked::<KinematicTarget>(since));
            while let Some(id) = walk.pop() {
                old.push(id);
                if let Some(e) = marks.entity(id) {
                    walk.extend(w.children(e).map(|e| e.index));
                }
            }
        }
        // A joint whose row is edited owes the endpoints it had when last read
        // and those it has now: each marked joint is read, and every joint only
        // where a reduced limit is checked against the whole index.
        let slots = w.resource::<Limits>().max_entity_slots as usize;
        let read = if self.adjacent.len() > slots {
            JointRead::all(w)
        } else if marks.marked::<Joint2D>(since).next().is_some() {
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
                if let Some(j) = marks.entity(id).and_then(|e| w.get::<Joint2D>(e)) {
                    old.extend(j.endpoints.map(|k| k.index));
                }
            }
        }
        sort_unique(old);
        sort_unique(targets);
        let expanded = self.expand(w, marks, old);
        targets.retain(|id| old.binary_search(id).is_err());
        (read, expanded)
    }
    pub fn refresh(
        &mut self,
        w: &World,
        key: &EngineKey,
        old: &mut Vec<u32>,
        repair: bool,
    ) -> Result<(), StepError> {
        let (c, g) = (*w.resource::<PhysicsConfig>(), *w.resource::<Gravity2D>());
        let l = *w.resource::<Limits>();
        old.clear();
        let mut targets = Vec::new();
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
        let mut walk = std::mem::take(&mut self.walk);
        let (joints, refused) = self.edited(w, key, self.since, old, &mut targets, &mut walk);
        self.walk = walk;
        joints.apply(&mut self.known, |_, _, _| Ok(()))?;
        if !rebuild {
            self.retry.clone_from(old);
            self.classified = Some(marks.revision());
            self.retry_targets.clone_from(&targets);
        }
        self.target_only = targets;
        refused?;
        let pairs = SavedPairs::capture(w, &w.resource::<ManifoldMetas2D>().0);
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
        let rows: Vec<&Joint2D> = match &joints {
            JointRead::All(now) => now.iter().map(|(_, j)| j).collect(),
            JointRead::Marked(changes) => changes
                .iter()
                .filter_map(|c| c.1.as_ref().map(|r| &r.1))
                .collect(),
            JointRead::Unread => Vec::new(),
        };
        for j in rows {
            let [a, b] = j.endpoints;
            let slots = 1 + u64::from(a.index.max(b.index));
            capacity("max_entity_slots", slots, l.max_entity_slots)?;
            Pair::new(a, b)?;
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
        let shape_digest = engine::resource_digest::<Shapes2D>(w, key);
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
        if self.shape_changed || refresh_shapes {
            self.tables = None;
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
        old.extend_from_slice(&self.target_only);
        self.expand(w, marks, old)?;
        let entity = |id| {
            marks
                .entity(id)
                .filter(|&e| w.has::<RigidBody2D>(e) || w.has::<Collider>(e))
        };
        old.retain(|&id| {
            self.get(id).is_some() || entity(id).is_some() || self.incident(id).next().is_some()
        });
        self.movers.retain(|i| old.binary_search(i).is_err());
        self.automatic.clear();
        for &id in old.iter() {
            let Some(root) = entity(id).filter(|&e| {
                !w.has::<MassProps2D>(e)
                    && w.get::<RigidBody2D>(e)
                        .is_some_and(|body| body.motion_kind == MotionKind::DYNAMIC)
            }) else {
                continue;
            };
            let buffers = (&mut self.mass_walk, &mut self.mass_solids);
            let mass = assembly::mass(
                w,
                root,
                &mut self.tables,
                buffers,
                #[cfg(test)]
                false,
            )?;
            if let Some(mass) = mass {
                self.automatic.push((id, mass));
            }
        }
        #[cfg(test)]
        if drop == 1 {
            // The first marked proxy whose body's rows changed.
            let stale = |p: &Proxy| {
                let e = p.body.id.to_entity();
                w.get::<Transform>(e).is_some_and(|t| t.0 != p.body.pose)
                    || w.get::<Velocity2D>(e).is_some_and(|v| *v != p.body.saved)
            };
            if let Some(at) = old.iter().position(|&i| self.get(i).is_some_and(stale)) {
                old.remove(at);
            }
        }
        let rolling = self.rolling;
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
                    self.bodies -= 1;
                } else {
                    self.children[p.body.id.index as usize].retain(|&child| child != id);
                }
                if p.collider.is_some() {
                    prior_collider = Some(p.id);
                    self.colliders -= 1;
                    self.swept_colliders -=
                        usize::from(p.body.rigid.ccd_mode & !NO_SLEEP == CcdMode::SWEPT);
                }
            }
            let Some((e, root, local)) = entity(id)
                .map(|e| {
                    assembly::owner(w, e).map(|owner| owner.map(|(root, local)| (e, root, local)))
                })
                .transpose()?
                .flatten()
            else {
                if let Some(prior) = prior_collider {
                    self.collider_keys.remove(&prior);
                    self.removed = true;
                }
                self.grid.remove(id);
                continue;
            };
            capacity(
                "max_entity_slots",
                u64::from(id.max(root.index)) + 1,
                l.max_entity_slots,
            )?;
            let mass = self
                .automatic
                .binary_search_by_key(&root.index, |(id, _)| *id)
                .ok()
                .map(|at| self.automatic[at].1);
            let mut p = Proxy::read(w, e, (root, local), c, mass, &mut self.tables, rolling)?;
            p.body.wake = !repair && !rebuild && !self.held(&p.body);
            if e == root {
                self.bodies += 1;
            } else {
                let root = root.index as usize;
                if self.children.len() <= root {
                    self.children.resize_with(root + 1, Vec::new);
                }
                self.children[root].push(id);
            }
            if p.body.awake() {
                self.movers.push(id);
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
        old.retain(|&id| self.get(id).is_some() || self.incident(id).next().is_some());
        if self.slots.len() > l.max_entity_slots as usize {
            let required = self
                .slots
                .iter()
                .rposition(Option::is_some)
                .map_or(0, |i| i + 1);
            capacity("max_entity_slots", required as u64, l.max_entity_slots)?;
            self.slots.truncate(required);
            let len = self.slots.len().max(self.adjacent.len());
            old.retain(|&id| (id as usize) < len);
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
        let (mut old, mut targets, mut walk) = (Vec::new(), Vec::new(), Vec::new());
        let since = self.since.filter(|_| current);
        let empty = Self::default();
        let from = if since.is_some() { self } else { &empty };
        from.edited(w, key, since, &mut old, &mut targets, &mut walk)
            .1?;
        // A target row is validated as the step validates it.
        old.append(&mut targets);
        if since.is_some() && engine::resource_digest::<Shapes2D>(w, key) != self.shape_digest {
            w.query::<&ShapeRef>()
                .for_each_entity(|e, _| old.push(e.index));
        }
        sort_unique(&mut old);
        from.expand(w, marks, &mut old)?;
        let (mut tables, mut mass_walk, mut solids) = (None, Vec::new(), Vec::new());
        let mut read = Vec::new();
        let rolling = self.rolling;
        for &id in &old {
            let Some(e) = marks
                .entity(id)
                .filter(|&e| w.has::<RigidBody2D>(e) || w.has::<Collider>(e))
            else {
                continue;
            };
            let Some((root, local)) = assembly::owner(w, e)? else {
                continue;
            };
            let automatic = match !w.has::<MassProps2D>(root)
                && w.get::<RigidBody2D>(root)
                    .is_some_and(|body| body.motion_kind == MotionKind::DYNAMIC)
            {
                true => assembly::mass(
                    w,
                    root,
                    &mut tables,
                    (&mut mass_walk, &mut solids),
                    #[cfg(test)]
                    false,
                )?,
                false => None,
            };
            read.push(Proxy::read(
                w,
                e,
                (root, local),
                c,
                automatic,
                &mut tables,
                rolling,
            )?);
        }
        Ok((old, read))
    }
    /// A target-only write that prescribes no motion, active or not, wakes
    /// nothing: a sleeping dynamic body stays asleep, an awake one moves on.
    pub fn held(&self, b: &Body) -> bool {
        (!b.dynamic() || !b.awake())
            && !b.moving_prescription()
            && self.target_only.binary_search(&b.id.index).is_ok()
    }
    pub fn update_bound(&mut self, w: &World, id: u32, wake: bool) -> Result<(), StepError> {
        #[cfg(test)]
        self.visit(1);
        let (c, gravity) = self.settings.unwrap();
        if let Some(p) = self.get_mut(id) {
            p.body.wake |= wake && p.body.saved.flags & FLAG_ASLEEP != 0;
            p.bound = p.predict(c, vec2(gravity.acceleration))?;
            let (e, b) = (p.id.to_entity(), p.bound);
            self.grid.update(w, e, b, MARGIN);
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
            #[cfg(test)]
            self.visit(self.grid.neighbors(id).len() as u64);
            for &j in self.grid.neighbors(id).iter().filter(|&&j| include(j)) {
                out.extend(self.candidate(p, j, p.bound));
            }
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
                ids.extend_from_slice(self.grid.neighbors(start.low.index));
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
