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
    pub parts: Geometry,
    pub bound: Aabb,
    pub placed: Geometry,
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
    ) -> Result<Self, StepError> {
        let mut body = Body::read(w, root, c.dt)?;
        check_vec3(body.p)?;
        let collider = w.get::<Collider>(e).map(|v| *v);
        let material = read::<Material>(w, e);
        valid(
            check_finite(material.friction)? >= 0. && (0.0..=1.).contains(&material.restitution),
            "material",
        )?;
        let mut parts = Geometry::read(collider, w, e, root)?;
        if root != e {
            parts.attach(relative);
        }
        body.radius = check_finite(parts.reach(vec3(body.mass.local_centre)))?;
        let placed = parts.placed(&body);
        Ok(Self {
            id: EntityKey::from_entity(e),
            body,
            placed,
            collider,
            material,
            parts,
            bound: bounds(&[body.p], 0.),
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
            let angle = (b.spin.length()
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
    pub shape_digest: u64,
    pub shape_changed: bool,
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
    pub joints: Vec<(Entity, Joint3D)>,
    joint_buffer: Vec<(Entity, Joint3D)>,
    pub(super) retry: Vec<u32>,
}
impl Derived {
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
    pub fn refresh(&mut self, w: &World, old: &mut Vec<u32>) -> Result<(), StepError> {
        let key = &w.capability::<Physics3D>().key;
        let (c, g) = (*w.resource::<PhysicsConfig>(), *w.resource::<Gravity3D>());
        let l = *w.resource::<Limits>();
        old.clone_from(&self.retry);
        let marks = engine::marks(w, key);
        let rebuild = self.since.is_none();
        let check_retained_incidence = self.adjacent.len() > l.max_entity_slots as usize;
        if let Some(since) = self.since {
            if marks.revision() != since {
                macro_rules! changed {
                    ($($t:ty),*) => { $(
                        old.extend(marks.marked::<$t>(since));
                    )* }
                }
                changed!(Transform, RigidBody3D, Velocity3D, MassProps3D, Forces3D);
                changed!(Collider, Material, ShapeRef, KinematicTarget, Joint3D);
                self.walk.clear();
                self.walk.extend(marks.marked_links(since));
                self.walk.extend(marks.marked::<Transform>(since));
                while let Some(id) = self.walk.pop() {
                    if let Some(e) = marks.entity(id) {
                        old.push(id);
                        self.walk.extend(w.children(e).map(|e| e.index));
                    }
                }
            }
        } else {
            w.query::<&RigidBody3D>()
                .for_each_entity(|e, _| old.push(e.index));
            w.query::<&Collider>()
                .for_each_entity(|e, _| old.push(e.index));
        }
        let pairs = SavedPairs::capture(w, &w.resource::<ManifoldMetas3D>().0);
        let before = self.saved_pairs.take();
        pairs.refresh(before.as_ref(), l, check_retained_incidence, |key, live| {
            self.incidence(key, live);
        })?;
        self.saved_pairs = Some(pairs);
        if check_retained_incidence
            || self
                .since
                .is_none_or(|r| marks.marked::<Joint3D>(r).next().is_some())
        {
            let mut now = std::mem::take(&mut self.joint_buffer);
            now.clear();
            w.query::<&Joint3D>()
                .for_each_entity(|e, j| now.push((e, *j)));
            for (_, j) in &now {
                let [a, b] = j.endpoints;
                Pair::new(a, b)?;
                capacity(
                    "joint endpoint slots",
                    1 + u64::from(a.index.max(b.index)),
                    l.max_entity_slots,
                )?;
            }
            let before = std::mem::take(&mut self.joints);
            for (list, add) in [(&before, false), (&now, true)] {
                for (e, j) in list {
                    let [a, b] = j.endpoints;
                    self.incidence(boundary::key(Pair::new(a, b)?, u32::MAX - 1, e.index), add);
                    if old.contains(&e.index) {
                        old.extend([a.index, b.index]);
                    }
                }
            }
            self.joint_buffer = before;
            self.joints = now;
        }
        if check_retained_incidence {
            self.adjacent.truncate(l.max_entity_slots as usize);
        }
        self.shape_digest = engine::resource_digest::<Shapes3D>(w, key);
        self.shape_changed = w
            .resource::<SolverDiagnostics>()
            .accepted_shape_table
            .is_some_and(|before| before != self.shape_digest);
        if !rebuild && self.shape_changed {
            w.query::<&ShapeRef>()
                .for_each_entity(|e, _| old.push(e.index));
        }
        sort_unique(old);
        if self.since.is_some() {
            let initial = old.len();
            for i in 0..initial {
                let id = old[i];
                if let Some(p) = self.get(id).filter(|p| p.id != p.body.id) {
                    old.push(p.body.id.index);
                }
                if let Some(e) = marks
                    .entity(id)
                    .filter(|&e| w.has::<Collider>(e) && !w.has::<RigidBody3D>(e))
                {
                    if let Some((root, _)) = Self::owner(w, e)? {
                        old.push(root.index);
                    }
                }
            }
            let roots = old.len();
            for i in 0..roots {
                let root = old[i];
                old.extend_from_slice(self.children(root));
            }
            sort_unique(old);
        }
        self.retry.clone_from(old);
        self.movers.retain(|i| old.binary_search(i).is_err());
        old.retain(|&id| {
            self.get(id).is_some()
                || self.incident(id).next().is_some()
                || marks
                    .entity(id)
                    .is_some_and(|e| w.has::<RigidBody3D>(e) || w.has::<Collider>(e))
        });
        for &id in old.iter() {
            let i = id as usize;
            if let Some(p) = self.slots.get_mut(i).and_then(Option::take) {
                if p.id == p.body.id {
                    self.bodies -= 1
                } else {
                    self.children[p.body.id.index as usize].retain(|&k| k != id)
                }
                self.colliders -= usize::from(p.collider.is_some());
            }
            let e = marks
                .entity(id)
                .filter(|&e| w.has::<RigidBody3D>(e) || w.has::<Collider>(e));
            let Some((e, root, local)) = e
                .map(|e| Self::owner(w, e).map(|r| r.map(|(root, local)| (e, root, local))))
                .transpose()?
                .flatten()
            else {
                self.tree.remove(id);
                continue;
            };
            capacity(
                "entity slots",
                u64::from(id.max(root.index)) + 1,
                l.max_entity_slots,
            )?;
            let mut p = Proxy::read(w, e, root, local, c)?;
            p.body.wake = self.since.is_some();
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
            self.colliders += usize::from(p.collider.is_some());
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
            capacity("entity slots", required as u64, l.max_entity_slots)?;
            self.slots.truncate(required);
        }
        self.settings = Some((c, g));
        Ok(())
    }
    pub fn accepted(&mut self, revision: Revision) {
        self.since = Some(revision);
        self.retry.clear();
    }
    pub fn update_bound(&mut self, id: u32, wake: bool) -> Result<(), StepError> {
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
        let q = self.get(j)?;
        (p.body.id != q.body.id && bound.intersects(&q.bound) && p.allows(q))
            .then(|| Pair::new(p.id, q.id).unwrap())
    }
    pub fn neighbors(&self, id: u32, include: impl Fn(u32) -> bool, out: &mut Vec<Pair>) {
        if let Some(p) = self.get(id) {
            self.tree.query(p.bound, |j| {
                if include(j) {
                    out.extend(self.candidate(p, j, p.bound))
                }
            });
        }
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
                if let Err(at) = v.binary_search(&k) {
                    v.insert(at, k);
                }
            } else {
                v.retain(|old| *old != k);
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
// A unit test file loaded from another module reads the same fixtures.
#[allow(clippy::duplicate_mod)]
mod common;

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
            let failure = derived.refresh(w, &mut Vec::new()).unwrap_err();
            assert_eq!(
                failure,
                StepError::Capacity {
                    field: "saved pair endpoint slots",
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
