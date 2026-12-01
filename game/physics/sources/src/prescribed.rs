//! Two prescribed terrains enter the same sweep schedule as a prescribed
//! convex body. One offers front faces. The other offers finite material.
use super::*;
use exact_game_physics_sources::{rigid::PartGeometry, Budget, MaterialPiece, Revision, Scratch};

pub(in super::super) struct SurfacePair {
    pub ends: [Proxy; 2],
    pub subshapes: [u32; 2],
    pub surface: Option<usize>,
}
struct Meeting {
    pair: Pair,
    parts: Vec<SurfacePair>,
    keys: Vec<(usize, usize)>,
}
impl Meeting {
    fn new(a: &Proxy, b: &Proxy) -> Result<Self, StepError> {
        Ok(Self {
            pair: Pair::new(a.id, b.id)?,
            parts: Vec::new(),
            keys: Vec::new(),
        })
    }
    fn add(
        &mut self,
        a: &Proxy,
        i: u32,
        b: &Proxy,
        j: u32,
        source: bool,
        scratch: &mut Scratch,
    ) -> Result<(), Refusal> {
        scratch.add(1, 1024)?;
        let n =
            u32::try_from(self.parts.len()).map_err(|_| StepError::Overflow("source polygons"))?;
        let low = a.id == self.pair.low;
        self.keys.push((n as usize, 0));
        self.parts.push(SurfacePair {
            ends: if low {
                [a.clone(), b.clone()]
            } else {
                [b.clone(), a.clone()]
            },
            subshapes: if low { [i, j] } else { [j, i] },
            surface: source.then_some(usize::from(!low)),
        });
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct Prescribed(Vec<Meeting>);
fn moving(m: SourceMotion) -> bool {
    match m {
        SourceMotion::Fixed => false,
        SourceMotion::Advance { previous, current } => previous != current,
        SourceMotion::Jump { .. } => true,
    }
}
fn material(
    base: &Proxy,
    piece: MaterialPiece,
    motion: SourceMotion,
) -> Result<(Proxy, Option<PartGeometry>), StepError> {
    let mut p = base.clone();
    let g = Geometry::source_material(piece.solid)?;
    let local = g.bounds(0.);
    let mut area = None;
    windows(local, motion, SOURCE_PLANAR, |b| {
        area = Some(area.map_or(b, |a| exact_game_physics_sources::union(a, b)))
    });
    geo::geometry(&mut p, g);
    p.bound = area.unwrap();
    Ok((p, piece.gate))
}
fn holds(
    g: Option<&PartGeometry>,
    m: SourceMotion,
    other: &Proxy,
    d: &Derived,
    c: PhysicsConfig,
) -> Result<bool, Refusal> {
    let Some(g) = g else { return Ok(true) };
    let approach = m
        .approach(lowest(other, m, d, c.dt)?, false, c.slop)
        .ok_or(exact_game_physics_sources::SourceError::Trajectory {
            owner: other.id.to_entity(),
        })?;
    Ok(g.supports(3, approach))
}
impl Prescribed {
    pub fn clear(&mut self) {
        self.0.clear();
    }
    fn pair(&self, p: Pair) -> Option<&Meeting> {
        self.0
            .binary_search_by_key(&p, |m| m.pair)
            .ok()
            .map(|i| &self.0[i])
    }
    pub fn part(&self, k: ManifoldKey) -> Option<&SurfacePair> {
        self.pair(boundary::pair(k))?
            .parts
            .get(k.low_subshape as usize)
    }
    pub fn keys(&self, p: Pair) -> Option<&[(usize, usize)]> {
        self.pair(p).map(|p| p.keys.as_slice())
    }
    pub fn publish(&mut self, required: &mut Vec<u32>, tested: &mut Vec<Pair>) {
        self.0.sort_unstable_by_key(|m| m.pair);
        for m in &self.0 {
            tested.push(m.pair);
            required.extend(m.parts[0].ends.each_ref().map(|p| p.body.id.index));
        }
    }
    pub fn native(
        &mut self,
        src: &Proxy,
        r: &Revision<impl SourceKind>,
        other: &Proxy,
        bound: Aabb,
        d: &Derived,
        c: PhysicsConfig,
        scratch: &mut Scratch,
        budget: &mut Budget,
    ) -> Result<(), Refusal> {
        let motion = r.kept.motion;
        let mut meeting = Meeting::new(src, other)?;
        for piece in r.kept.materials::<SOURCE_PLANAR>(bound, budget, scratch)? {
            if let exact_game_physics_sources::MaterialShape::Box(b) = &piece.solid {
                if matches!(motion, SourceMotion::Jump { .. })
                    && !other.collider.is_some_and(|c| c.sensor)
                    && geo::embedded(*b, src, other, c.slop)?
                {
                    return Err(Refusal::Embedded {
                        owner: src.id.to_entity(),
                        body: other.body.id.to_entity(),
                    });
                }
            }
            let (p, gate) = material(src, piece, motion)?;
            if !holds(gate.as_ref(), motion, other, d, c)? {
                continue;
            }
            for i in 0..other.placed.len() {
                if geo::intersects(other, i, p.bound, c.slop) {
                    meeting.add(other, i as u32, &p, 0, false, scratch)?;
                }
            }
        }
        if !meeting.parts.is_empty() {
            self.0.push(meeting);
        }
        Ok(())
    }
    pub fn sources(
        &mut self,
        bases: &[Proxy],
        attempt: &mut Attempt<impl SourceKind>,
        d: &Derived,
        c: PhysicsConfig,
        scratch: &mut Scratch,
    ) -> Result<(), Refusal> {
        for (i, p) in bases.iter().enumerate() {
            if !moving(attempt.revisions[i].kept.motion) {
                continue;
            }
            for (j, q) in bases.iter().enumerate() {
                if i == j
                    || p.body.id == q.body.id
                    || !p.allows(q)
                    || !p.bound.intersects(&q.bound)
                    || j < i && moving(attempt.revisions[j].kept.motion)
                {
                    continue;
                }
                let mut meeting = Meeting::new(p, q)?;
                // Either front can be crossed by finite material on the other
                // terrain. Two sheets can face the same way, and neither
                // collider's creation order chooses the blocking face.
                for (primary, second) in [(i, j), (j, i)] {
                    let (src, other) = (&bases[primary], &bases[second]);
                    let m = attempt.revisions[second].kept.motion;
                    let mats = attempt.revisions[second].kept.materials::<SOURCE_PLANAR>(
                        src.bound,
                        &mut attempt.budget,
                        scratch,
                    )?;
                    let r = &mut attempt.revisions[primary];
                    for piece in mats {
                        let volume = matches!(
                            piece.solid,
                            exact_game_physics_sources::MaterialShape::Box(_)
                        );
                        let jump = matches!(r.kept.motion, SourceMotion::Jump { .. });
                        let (p, gate) = material(other, piece, m)?;
                        let faces = r.query_faces::<SOURCE_PLANAR>(
                            exact_game_physics_sources::FaceQuery {
                                bounds: p.bound,
                                lowest: lowest(&p, r.kept.motion, d, c.dt)?,
                                slop: c.slop,
                                solid_volumes: volume,
                            },
                            &mut attempt.budget,
                            scratch,
                            |_| false,
                            |b, scratch| {
                                if (jump || volume && matches!(m, SourceMotion::Jump { .. }))
                                    && geo::embedded(b, src, &p, c.slop)?
                                {
                                    return Err(Refusal::Embedded {
                                        owner: if jump { src.id } else { p.id }.to_entity(),
                                        body: if jump { p.body.id } else { src.body.id }
                                            .to_entity(),
                                    });
                                }
                                if volume && primary < second {
                                    let mut a = src.clone();
                                    geo::geometry(
                                        &mut a,
                                        Geometry::source_material(
                                            exact_game_physics_sources::MaterialShape::Box(b),
                                        )?,
                                    );
                                    meeting.add(&a, 0, &p, 0, false, scratch)?;
                                }
                                Ok(())
                            },
                        )?;
                        for face in faces {
                            for (g, _) in geo::surface(face)? {
                                let mut a = src.clone();
                                geo::geometry(&mut a, g);
                                if holds(gate.as_ref(), m, &a, d, c)? {
                                    meeting.add(&a, 0, &p, 0, true, scratch)?;
                                }
                            }
                        }
                    }
                }
                if !meeting.parts.is_empty() {
                    self.0.push(meeting);
                }
            }
        }
        Ok(())
    }
}
