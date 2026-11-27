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
        c: PhysicsConfig,
        tables: &mut Option<Shapes2D>,
    ) -> Result<Self, StepError> {
        let mut body = Body::read(w, e, c.dt)?;
        check_vec2(body.p)?;
        let collider = w.get::<Collider>(e).map(|v| *v);
        let material = read::<Material>(w, e);
        valid(
            check_finite(material.friction)? >= 0. && (0.0..=1.).contains(&material.restitution),
            "material",
        )?;
        let parts = Geometry::read(collider, w, e, tables)?;
        body.radius = check_finite(parts.reach(vec2(body.mass.local_centre)))?;
        let placed = parts.placed(&body);
        Ok(Self {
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
                g * b.rigid.gravity_scale + vec2(b.force.force) * b.mass.inv_mass
            } else {
                V::ZERO
            };
            let accel = check_vec2(force * (c.dt * c.dt))?;
            let v = check_vec2(b.v * c.dt)?;
            let angle = (b.spin.abs() + b.force.torque.abs() * b.mass.inv_inertia * c.dt) * c.dt;
            let r = V::splat(b.radius * angle.min(2.));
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
#[derive(Clone, Default)]
pub(crate) struct Derived {
    pub since: Option<Revision>,
    pub settings: Option<(PhysicsConfig, Gravity2D)>,
    pub shape_digest: u64,
    pub shape_changed: bool,
    pub tables: Option<Shapes2D>,
    pub slots: Vec<Option<Proxy>>,
    pub bodies: usize,
    pub grid: exact_game_spatial::OverlapGrid<Grid>,
    pub movers: Vec<u32>,
    pub adjacent: Vec<Vec<ManifoldKey>>,
    pub saved_pairs: Option<SavedPairs<ManifoldMeta2D>>,
    pub colliders: usize,
    pub joints: Vec<(Entity, Joint2D)>,
    pub target_only: Vec<u32>,
}
impl Derived {
    pub fn get(&self, i: u32) -> Option<&Proxy> {
        self.slots.get(i as usize)?.as_ref()
    }
    pub fn body(&self, k: EntityKey) -> Option<&Proxy> {
        self.get(k.index).filter(|p| p.body.id == k)
    }
    pub fn get_mut(&mut self, i: u32) -> Option<&mut Proxy> {
        self.slots.get_mut(i as usize)?.as_mut()
    }
    pub fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.slots.iter().flatten().map(|p| p.body.id.index)
    }
    pub fn refresh(&mut self, w: &World, old: &mut Vec<u32>) -> Result<(), StepError> {
        let key = &w.capability::<Physics2D>().key;
        let (c, g) = (*w.resource::<PhysicsConfig>(), *w.resource::<Gravity2D>());
        let l = *w.resource::<Limits>();
        old.clear();
        self.target_only.clear();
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
                changed!(Transform, RigidBody2D, Velocity2D, MassProps2D, Forces2D);
                changed!(Collider, Material, ShapeRef, Joint2D);
            }
        } else {
            w.query::<&RigidBody2D>()
                .for_each_entity(|e, _| old.push(e.index));
        }
        let pairs = SavedPairs::capture(w, &w.resource::<ManifoldMetas2D>().0);
        let before = self.saved_pairs.take();
        pairs.refresh(before.as_ref(), l, check_retained_incidence, |key, live| {
            self.incidence(key, live);
        })?;
        self.saved_pairs = Some(pairs);
        if check_retained_incidence
            || self
                .since
                .is_none_or(|r| marks.marked::<Joint2D>(r).next().is_some())
        {
            let now: Vec<_> = w.query::<&Joint2D>().iter().map(|(e, j)| (e, *j)).collect();
            for (_, j) in &now {
                let [a, b] = j.endpoints;
                let slots = 1 + u64::from(a.index.max(b.index));
                capacity("joint endpoint slots", slots, l.max_entity_slots)?;
                Pair::new(a, b)?;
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
            self.joints = now;
        }
        if check_retained_incidence {
            self.adjacent.truncate(l.max_entity_slots as usize);
        }
        self.shape_digest = engine::resource_digest::<Shapes2D>(w, key);
        self.shape_changed = w
            .resource::<SolverDiagnostics>()
            .accepted_shape_table
            .is_some_and(|before| before != self.shape_digest);
        if !rebuild && self.shape_changed {
            w.query::<&ShapeRef>()
                .for_each_entity(|e, _| old.push(e.index));
        }
        if self.shape_changed {
            self.tables = None;
        }
        sort_unique(old);
        if let Some(since) = self.since {
            self.target_only.extend(
                marks
                    .marked::<KinematicTarget>(since)
                    .filter(|id| old.binary_search(id).is_err()),
            );
            if !self.target_only.is_empty() {
                old.extend_from_slice(&self.target_only);
                sort_unique(old);
            }
        }
        self.movers.retain(|i| old.binary_search(i).is_err());
        let rigid = |id| marks.entity(id).filter(|&e| w.has::<RigidBody2D>(e));
        old.retain(|&id| {
            self.get(id).is_some() || rigid(id).is_some() || self.incident(id).next().is_some()
        });
        for &id in old.iter() {
            let i = id as usize;
            if let Some(p) = self.slots.get_mut(i).and_then(Option::take) {
                self.bodies -= 1;
                self.colliders -= usize::from(p.collider.is_some());
            }
            let Some(e) = rigid(id) else {
                self.grid.remove(id);
                continue;
            };
            capacity("entity slots", u64::from(id) + 1, l.max_entity_slots)?;
            let mut p = Proxy::read(w, e, c, &mut self.tables)?;
            p.body.wake = self.since.is_some() && !self.held(&p.body);
            if p.body.awake() {
                self.movers.push(id);
            }
            self.colliders += usize::from(p.collider.is_some());
            if i >= self.slots.len() {
                self.slots.resize_with(i + 1, Default::default);
            }
            self.slots[i] = Some(p);
            self.bodies += 1;
        }
        if self.slots.len() > l.max_entity_slots as usize {
            let required = self
                .slots
                .iter()
                .rposition(Option::is_some)
                .map_or(0, |i| i + 1);
            capacity("entity slots", required as u64, l.max_entity_slots)?;
            self.slots.truncate(required);
            let len = self.slots.len().max(self.adjacent.len());
            old.retain(|&id| (id as usize) < len);
        }
        self.settings = Some((c, g));
        Ok(())
    }
    /// A target-only write that prescribes no motion, active or not, wakes nothing.
    pub fn held(&self, b: &Body) -> bool {
        !b.dynamic()
            && !b.moving_prescription()
            && self.target_only.binary_search(&b.id.index).is_ok()
    }
    pub fn update_bound(&mut self, w: &World, id: u32, wake: bool) -> Result<(), StepError> {
        let (c, gravity) = self.settings.unwrap();
        if let Some(p) = self.get_mut(id) {
            p.body.wake |= wake && p.body.saved.flags & FLAG_ASLEEP != 0;
            p.bound = p.predict(c, vec2(gravity.acceleration))?;
            let (e, b) = (p.body.id.to_entity(), p.bound);
            self.grid.update(w, e, b, MARGIN);
        }
        Ok(())
    }
    pub fn candidate(&self, p: &Proxy, j: u32, bound: Aabb) -> Option<Pair> {
        let q = self.get(j)?;
        (p.body.id != q.body.id && bound.intersects(&q.bound) && p.allows(q))
            .then(|| Pair::new(p.body.id, q.body.id).unwrap())
    }
    pub fn neighbors(&self, id: u32, include: impl Fn(u32) -> bool, out: &mut Vec<Pair>) {
        if let Some(p) = self.get(id) {
            for &j in self.grid.neighbors(id).iter().filter(|&&j| include(j)) {
                out.extend(self.candidate(p, j, p.bound));
            }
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
                    w.resource_mut::<ManifoldMetas2D>().0.insert(
                        ManifoldKey {
                            low,
                            high,
                            ..Default::default()
                        },
                        ManifoldMeta2D::default(),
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
