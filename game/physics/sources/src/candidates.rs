use super::*;
use exact_game_collide::{Collider, Shape};
use exact_game_physics_sources::rigid::SourceMotion;
use exact_game_physics_sources::{rigid::Endpoint, windows, Attempt, Refusal, SourceKind};
use exact_game_spatial::{Aabb, OverlapGrid};
use source_geometry as geo;

#[path = "prescribed.rs"]
mod prescribed;
use prescribed::{Prescribed, SurfacePair};
fn lowest(
    other: &Proxy,
    motion: SourceMotion,
    d: &Derived,
    dt: f32,
) -> Result<[[f64; 3]; 2], StepError> {
    let mut end = other.body;
    if !matches!(motion, SourceMotion::Jump { .. }) {
        end.accelerate(geo::acceleration(d), dt);
        end.drift(dt)?;
    }
    Ok(
        [(Endpoint::Start, &other.body), (Endpoint::End, &end)].map(|(endpoint, body)| {
            let up = motion
                .placement(endpoint)
                .or_else(|| motion.placement(Endpoint::End))
                .unwrap()
                .rotation
                .rotate(Vec3::Y);
            let axis = geo::direction(up);
            let height = (0..other.parts.len())
                .map(|i| other.support_plane(i, body, Vec3::ZERO, axis))
                .fold(f64::INFINITY, f64::min);
            [up.x, up.y, up.z].map(|v| f64::from(v) * height)
        }),
    )
}
struct Region {
    patch: exact_game_physics_sources::rigid::Patch,
    platform: bool,
    slot: u32,
    patch_slot: u32,
    proxy: Proxy,
    names: geo::Names,
}
struct Candidate {
    pair: Pair,
    source: usize,
    regions: Vec<Region>,
    keys: Vec<(usize, usize)>,
}
#[derive(Default)]
pub(super) struct Candidates {
    bases: Vec<Proxy>,
    pub scratch: exact_game_physics_sources::Scratch,
    advanced: OverlapGrid<Grid>,
    advances: bool,
    extra: Vec<(u32, Aabb)>,
    grew: bool,
    pairs: Vec<Candidate>,
    prescribed: Prescribed,
}
impl Candidates {
    pub fn prepare(
        &mut self,
        w: &World,
        d: &Derived,
        attempt: &Attempt<impl SourceKind>,
    ) -> Result<(), StepError> {
        self.bases.clear();
        self.advanced = OverlapGrid::default();
        self.advances = false;
        let limit = w.resource::<Limits>().max_entity_slots;
        let limits = *w.resource::<Limits>();
        self.scratch.reset(limits);
        self.scratch.add(
            (attempt.revisions.len() + attempt.removed.len()) as u64,
            256,
        )?;
        for r in &attempt.revisions {
            self.scratch.add(r.changes.len() as u64, 256)?;
        }
        let mut implicit = 0u64;
        let mut extra_roots = Vec::new();
        for r in &attempt.revisions {
            let s = &r.kept;
            let b = s.binding;
            let root = EntityKey::from_entity(b.root.unwrap_or(b.collider));
            capacity(
                "max_entity_slots",
                u64::from(b.collider.index.max(root.index)) + 1,
                limit,
            )?;
            implicit += u64::from(
                d.body(EntityKey::from_entity(b.collider))
                    .is_none_or(|p| p.collider.is_none()),
            );
            if d.body(root).is_none() {
                extra_roots.push(root);
            }
            let body = d.body(root).map_or_else(
                || {
                    let mut body = Body {
                        id: root,
                        pose: Pose::IDENTITY,
                        ..Default::default()
                    };
                    body.sync();
                    body
                },
                |p| p.body,
            );
            let mut p = geo::empty(w, b.collider, body)?;
            let mut collider = Collider::new(Shape::Box { half: Vec3::ONE });
            collider.on = b.on;
            collider.touches = b.touches;
            p.collider = Some(collider);
            p.material = Material {
                friction: b.friction,
                restitution: b.restitution,
            };
            p.body.rigid.ccd_mode = CcdMode::SWEPT;
            if let Some(extent) = s.receipt.extent() {
                let mut bound = None;
                windows(extent, s.motion, SOURCE_PLANAR, |b| {
                    bound = Some(bound.map_or(b, |a| exact_game_physics_sources::union(a, b)))
                });
                p.bound = bound.unwrap();
            }
            match s.motion {
                SourceMotion::Advance { previous, current }
                    if previous != current && s.receipt.extent().is_some() =>
                {
                    self.advanced.update(w, b.collider, p.bound, Vec3::ZERO);
                    self.advances = true;
                }
                SourceMotion::Jump { .. } => {
                    if let Some(extent) = s.receipt.extent() {
                        p.bound =
                            exact_game_physics_sources::at_end(extent, s.motion, SOURCE_PLANAR);
                    }
                }
                _ => {}
            }
            self.bases.push(p);
        }
        sort_unique(&mut extra_roots);
        capacity(
            "max_bodies",
            d.bodies as u64 + extra_roots.len() as u64,
            limits.max_bodies,
        )?;
        capacity(
            "max_colliders",
            d.colliders as u64 + implicit,
            limits.max_colliders,
        )?;
        Ok(())
    }
    fn bound(&self, id: u32, p: &Proxy) -> Aabb {
        self.extra
            .binary_search_by_key(&id, |x| x.0)
            .ok()
            .map_or(p.bound, |i| {
                exact_game_physics_sources::union(p.bound, self.extra[i].1)
            })
    }
    pub fn paths(&mut self, d: &Derived, paths: &[(u32, Aabb)]) {
        for &(id, path) in paths {
            let Some(p) = d.get(id) else { continue };
            if self.bound(id, p).contains(&path)
                || !self
                    .bases
                    .iter()
                    .any(|s| s.allows(p) && s.bound.intersects(&path))
            {
                continue;
            }
            match self.extra.binary_search_by_key(&id, |x| x.0) {
                Ok(i) => self.extra[i].1 = exact_game_physics_sources::union(self.extra[i].1, path),
                Err(i) => self.extra.insert(i, (id, path)),
            }
            self.grew = true;
        }
    }
    pub fn retry(&mut self) -> bool {
        std::mem::take(&mut self.grew)
    }
    pub fn root(&self, id: u32) -> Option<&Proxy> {
        self.bases.iter().find(|p| p.body.id.index == id)
    }
    pub fn base(&self, id: EntityKey) -> Option<&Proxy> {
        let i = self.bases.binary_search_by_key(&id, |p| p.id).ok()?;
        Some(&self.bases[i])
    }
    fn pair(&self, p: Pair) -> Option<&Candidate> {
        self.pairs
            .binary_search_by_key(&p, |r| r.pair)
            .ok()
            .map(|i| &self.pairs[i])
    }
    pub fn region(&self, k: ManifoldKey) -> Option<(usize, &Proxy, &geo::Names, bool)> {
        let p = self.pair(boundary::pair(k))?;
        let slot = [k.low_subshape, k.high_subshape][p.source];
        let r = p
            .regions
            .binary_search_by_key(&slot, |r| r.slot)
            .ok()
            .map(|i| &p.regions[i])?;
        Some((p.source, &r.proxy, &r.names, r.platform))
    }
    pub fn patch(
        &self,
        k: ManifoldKey,
    ) -> Option<(usize, exact_game_physics_sources::rigid::Patch)> {
        let p = self.pair(boundary::pair(k))?;
        let slot = [k.low_subshape, k.high_subshape][p.source];
        let i = p.regions.binary_search_by_key(&slot, |r| r.slot).ok()?;
        Some((p.source, p.regions[i].patch))
    }
    pub fn logical(&self, k: ManifoldKey) -> ManifoldKey {
        let Some(p) = self.pair(boundary::pair(k)) else {
            return k;
        };
        let slot = [k.low_subshape, k.high_subshape][p.source];
        let Ok(i) = p.regions.binary_search_by_key(&slot, |r| r.slot) else {
            return k;
        };
        let patch = p.regions[i].patch_slot;
        if p.source == 0 {
            ManifoldKey {
                low_subshape: patch,
                ..k
            }
        } else {
            ManifoldKey {
                high_subshape: patch,
                ..k
            }
        }
    }
    pub fn merge(&self, d: &Derived, k: ManifoldKey, last: V, shift: V, patch: &mut Patch) -> bool {
        let Some(pair) = self.pair(boundary::pair(k)) else {
            return true;
        };
        if self.logical(k) != k {
            return false;
        }
        let slot = [k.low_subshape, k.high_subshape][pair.source];
        let (body, part) = if pair.source == 0 {
            (k.high, k.high_subshape)
        } else {
            (k.low, k.low_subshape)
        };
        let other = d.body(body).unwrap();
        let peers = pair
            .regions
            .iter()
            .filter(|r| r.patch_slot == slot && r.slot != slot)
            .map(|r| (&r.proxy, &r.names));
        geo::merge(patch, peers, pair.source, other, part as usize, last, shift);
        true
    }
    pub(super) fn surface_pair(&self, k: ManifoldKey) -> Option<&SurfacePair> {
        self.prescribed.part(k)
    }
    pub fn keys(&self, p: Pair) -> Option<&[(usize, usize)]> {
        if let Some(keys) = self.prescribed.keys(p) {
            return Some(keys);
        }
        if self.base(p.low).or_else(|| self.base(p.high)).is_some() {
            Some(self.pair(p).map_or(&[], |r| r.keys.as_slice()))
        } else {
            None
        }
    }
    pub fn list(
        &mut self,
        w: &World,
        d: &Derived,
        attempt: &mut Attempt<impl SourceKind>,
        active: &dyn Fn(u32) -> bool,
        required: &mut Vec<u32>,
        tested: &mut Vec<Pair>,
    ) -> Result<(), Refusal> {
        self.pairs.clear();
        self.prescribed.clear();
        for r in &mut attempt.revisions {
            r.names = Default::default();
        }
        let mut movers: Vec<u32> = required
            .iter()
            .filter_map(|&i| d.get(i))
            .flat_map(|p| d.family(p.body.id.index))
            .filter(|&i| active(i))
            .collect();
        sort_unique(&mut movers);
        let c = d.settings.unwrap().0;
        let mut swept = Vec::new();
        if self.advances {
            for &id in &movers {
                if let Some(p) = d.get(id) {
                    self.advanced
                        .query(w, self.bound(id, p), |e| swept.push((e, id)));
                }
            }
            swept.sort_unstable();
        }
        let mut candidates = Vec::new();
        for (src, r) in self.bases.iter().zip(&mut attempt.revisions) {
            candidates.clear();
            let advance = matches!(r.kept.motion,SourceMotion::Advance{previous,current} if previous!=current);
            let owner = src.id.to_entity();
            if advance {
                let start = swept.partition_point(|(e, _)| *e < owner);
                candidates.extend(
                    swept[start..]
                        .iter()
                        .take_while(|(e, _)| *e == owner)
                        .map(|p| p.1),
                );
            } else {
                candidates.extend_from_slice(&movers);
            }
            if advance || matches!(r.kept.motion, SourceMotion::Jump { .. }) {
                // A fixed or held prescribed partner need not be on the awake
                // frontier. A moving source is itself a broadphase mover.
                geo::query(w, d, src.bound, |i| candidates.push(i));
                sort_unique(&mut candidates);
            }
            for &id in &candidates {
                let Some(other) = d.get(id) else { continue };
                let bound = self.bound(id, other);
                if !src.allows(other)
                    || other.parts.len() == 0
                    || self.base(other.id).is_some()
                    || other.body.id == src.body.id
                    || !src.bound.intersects(&bound)
                {
                    continue;
                }
                if geo::terrain(other) {
                    self.prescribed.native(
                        src,
                        r,
                        other,
                        bound,
                        d,
                        c,
                        &mut self.scratch,
                        &mut attempt.budget,
                    )?;
                    continue;
                }
                let p = Pair::new(src.id, other.id)?;
                let low = p.low == src.id;
                let pair_key = |slot, k| {
                    if low {
                        boundary::key(p, slot, k)
                    } else {
                        boundary::key(p, k, slot)
                    }
                };
                let lowest = lowest(other, r.kept.motion, d, c.dt)?;
                let continuous = !r.replaced;
                #[cfg(test)]
                let continuous = continuous
                    && !(matches!(r.kept.motion, SourceMotion::Jump { .. })
                        && sources::mutations::Fault::DropHeld.active(w));
                let held = |slot| {
                    continuous
                        && (0..other.parts.len()).any(|j| {
                            let k = pair_key(slot, j as u32);
                            geo::held(w, k)
                        })
                };
                let faces = r.query_faces::<SOURCE_PLANAR>(
                    exact_game_physics_sources::FaceQuery {
                        bounds: bound,
                        lowest,
                        slop: c.slop,
                        solid_volumes: false,
                    },
                    &mut attempt.budget,
                    &mut self.scratch,
                    held,
                    |b, _| {
                        if !other.collider.is_some_and(|c| c.sensor)
                            && geo::embedded(b, src, other, c.slop)?
                        {
                            return Err(Refusal::Embedded {
                                owner,
                                body: other.body.id.to_entity(),
                            });
                        }
                        Ok(())
                    },
                )?;
                if faces.is_empty() {
                    continue;
                }
                let mut candidate = Candidate {
                    pair: p,
                    source: usize::from(!low),
                    keys: Vec::new(),
                    regions: Vec::new(),
                };
                let mut slots = Vec::with_capacity(faces.len());
                for f in &faces {
                    slots.push(r.names.patch(&r.kept.slots, owner, f.patch)?);
                }
                let mut next = None;
                for (face, patch_slot) in faces.into_iter().zip(slots) {
                    let patch = face.patch;
                    let platform = face.platform;
                    for (i, (g, names)) in geo::surface(face)?.into_iter().enumerate() {
                        let slot = if i == 0 {
                            patch_slot
                        } else {
                            let n =
                                next.get_or_insert_with(|| r.names.after_patches(&r.kept.slots));
                            if *n >= u32::MAX - 1 {
                                return Err(Refusal::PatchSlots { owner });
                            }
                            let slot = *n;
                            *n += 1;
                            slot
                        };
                        self.scratch.add(1, 256)?;
                        let mut proxy = src.clone();
                        geo::geometry(&mut proxy, g);
                        candidate.regions.push(Region {
                            patch,
                            platform,
                            slot,
                            patch_slot,
                            proxy,
                            names,
                        });
                        candidate.keys.extend((0..other.placed.len()).map(|j| {
                            if low {
                                (slot as usize, j)
                            } else {
                                (j, slot as usize)
                            }
                        }));
                    }
                }
                candidate.regions.sort_unstable_by_key(|r| r.slot);
                candidate.keys.sort_unstable();
                self.pairs.push(candidate);
                tested.push(p);
                required.extend([src.body.id.index, other.body.id.index]);
            }
        }
        self.prescribed
            .sources(&self.bases, attempt, d, c, &mut self.scratch)?;
        self.prescribed.publish(required, tested);
        self.pairs.sort_unstable_by_key(|p| p.pair);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/terrain/listed.rs"]
mod listed;
