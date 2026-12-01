//! Geometry for one candidate, grouped by the receipt's exact patch.
use super::*;
use exact_game_core::math::Vec3;
use rigid::{Endpoint, Feature, Part, PartFeature, PartGeometry, Patch, Segment, Sided, Window};
/// Portable gather charges. Listing borrows its cell buffer for one mover.
/// Geometry retained for that mover stays charged alongside the solver.
#[derive(Default)]
pub struct Scratch {
    limits: exact_game_physics_core::Limits,
    used: u64,
}
impl Scratch {
    pub fn reset(&mut self, limits: exact_game_physics_core::Limits) {
        self.limits = limits;
        self.used = 0;
    }
    pub fn used(&self) -> u64 {
        self.used
    }
    pub fn add(&mut self, count: u64, stride: u64) -> Result<(), StepError> {
        self.used = self.limits.scratch_bytes(self.used, count, stride)?;
        Ok(())
    }
}
#[derive(Clone)]
pub struct Triangle {
    pub points: [[f32; 3]; 3],
    pub features: [PartFeature; 7],
    /// For an edge, the point across it. For a vertex, the off-vertex
    /// points of its whole fan. Each constrains its admissible normal.
    pub neighbors: [Option<[f32; 3]>; 3],
    pub fans: [Vec<[f32; 3]>; 3],
}
pub struct Faces {
    pub platform: bool,
    pub patch: Patch,
    pub segments: Vec<Segment>,
    pub triangles: Vec<Triangle>,
}
const FACE: PartFeature = PartFeature {
    ordinal: PartFeature::FACE,
    exposed: false,
};
const SIDES: [[u8; 4]; 6] = [
    [0, 4, 6, 2],
    [1, 3, 7, 5],
    [0, 1, 5, 4],
    [2, 6, 7, 3],
    [0, 2, 3, 1],
    [4, 5, 7, 6],
];

fn tile(g: &PartGeometry, face: u8, bag: &mut Vec<Triangle>) {
    let quad = SIDES[face as usize];
    for corners in [[quad[0], quad[1], quad[2]], [quad[0], quad[2], quad[3]]] {
        let point = |i| g.vertex(0, i).unwrap();
        let mut tri = Triangle {
            points: corners.map(point),
            features: [FACE; 7],
            neighbors: [None; 3],
            fans: Default::default(),
        };
        for i in 0..3 {
            let a = corners[i];
            let b = corners[(i + 1) % 3];
            tri.features[i] = g.feature(0, Feature::Vertex(a)).unwrap();
            let axis = (a ^ b).trailing_zeros() as u8;
            if (a ^ b).count_ones() == 1 {
                let bits = (a & ((1 << axis) - 1)) | ((a >> (axis + 1)) << axis);
                tri.features[i + 3] = g.feature(0, Feature::Edge(4 * axis + bits)).unwrap();
                tri.neighbors[i] = Some(point(a ^ (1 << (face / 2))));
            }
            if tri.features[i].exposed {
                tri.fans[i].extend((0..3).map(|d| point(a ^ (1 << d))));
            }
        }
        bag.push(tri);
    }
}
/// Follow both ways around a vertex. The opposite edge of a triangle
/// never enters its fan. A grid vertex has at most six incident facets.
fn fan(
    r: &impl rigid::Accepted,
    budget: &mut Budget,
    part: Part,
    g: &PartGeometry,
    piece: u8,
    v: u8,
) -> Result<Vec<[f32; 3]>, Refusal> {
    let mut points = Vec::new();
    for forward in [true, false] {
        let mut here = g.clone();
        let mut facet = piece;
        let mut edge = if forward { v } else { (v + 2) % 3 };
        for _ in 0..6 {
            let Some(across) = here.across(facet, edge) else {
                break;
            };
            points.push(across.ghost);
            if (across.part, across.piece) == (part, piece) {
                return Ok(points);
            }
            here = r
                .part(across.part, budget)?
                .ok_or(SourceError::Provenance { owner: r.owner() })?;
            facet = across.piece;
            edge = (across.edge + if forward { 1 } else { 2 }) % 3;
        }
    }
    Ok(points)
}
fn facet(
    r: &impl rigid::Accepted,
    budget: &mut Budget,
    part: Part,
    g: &PartGeometry,
    piece: u8,
) -> Result<Triangle, Refusal> {
    if g.pieces() != 2 {
        return Err(SourceError::Provenance { owner: r.owner() }.into());
    }
    let points = [0, 1, 2].map(|i| g.vertex(piece, i).unwrap());
    let mut tri = Triangle {
        points,
        features: [FACE; 7],
        neighbors: [None; 3],
        fans: Default::default(),
    };
    for (i, f) in tri.features[..6].iter_mut().enumerate() {
        let v = (i % 3) as u8;
        let feature = if i < 3 {
            Feature::Vertex(v)
        } else {
            Feature::Edge(v)
        };
        *f = g.feature(piece, feature).unwrap();
    }
    for i in 0..3 {
        let v = i as u8;
        tri.neighbors[i] = g.across(piece, v).map(|a| a.ghost);
        if tri.features[i].exposed {
            tri.fans[i] = fan(r, budget, part, g, piece, v)?;
        }
    }
    Ok(tri)
}
pub fn group(faces: &mut Vec<Faces>, patch: Patch) -> &mut Faces {
    let i = faces
        .binary_search_by_key(&patch, |f| f.patch)
        .unwrap_or_else(|i| {
            faces.insert(
                i,
                Faces {
                    platform: false,
                    patch,
                    segments: Vec::new(),
                    triangles: Vec::new(),
                },
            );
            i
        });
    &mut faces[i]
}
impl<R: SourceKind> Kept<R> {
    fn window(&self, world: Window, planar: bool) -> Result<Option<Window>, Refusal> {
        let s = self;
        let owner = s.binding.collider;
        let mut window = match super::windows::section(s.motion, planar).reach(owner, world)? {
            rigid::Reach::Path(p) => p,
            rigid::Reach::Ends { new, .. } => new,
        };
        // At a coarse root translation the solver rounds its world
        // placement too. Include that spacing before closing the range.
        if s.motion != SourceMotion::Fixed {
            let at = [Endpoint::Start, Endpoint::End]
                .into_iter()
                .filter_map(|e| s.motion.placement(e))
                .map(|p| p.translation)
                .map(|v| v.x.abs().max(v.y.abs()).max(v.z.abs()))
                .fold(0., f32::max);
            let pad = Vec3::splat(at * (16. * f32::EPSILON));
            window.min -= pad;
            window.max += pad;
        }
        if !s.receipt.extent().is_some_and(|b| b.intersects(&window)) {
            return Ok(None);
        }
        Ok(Some(window))
    }
    /// Finite material of a prescribed source when its partner is also
    /// terrain. Empty cells and unexposed internal tiles need no sweep.
    pub fn materials<const PLANAR: bool>(
        &self,
        world: Window,
        budget: &mut Budget,
        scratch: &mut Scratch,
    ) -> Result<Vec<MaterialPiece>, Refusal> {
        let Some(window) = self.window(world, PLANAR)? else {
            return Ok(Vec::new());
        };
        let mut pieces = Vec::new();
        let mut refused = None;
        self.receipt
            .list(&[self.receipt.cells(window)?], budget, &mut |_, g| {
                if refused.is_some() || !window.intersects(&g.bounds()) {
                    return;
                }
                let mut add = |solid, gate| match scratch.add(1, 1024) {
                    Ok(()) => pieces.push(MaterialPiece { solid, gate }),
                    Err(e) => refused = Some(e),
                };
                match g.sided() {
                    Sided::Solid
                        if R::TILES
                            && (matches!(self.motion, SourceMotion::Jump { .. })
                                || (0..6).any(|f| g.patch(0, f).is_some())) =>
                    {
                        add(MaterialShape::Box(g.bounds()), None)
                    }
                    Sided::Solid => {}
                    Sided::OneWay if R::TILES && PLANAR => {
                        for s in g.outline().filter(|s| s.face == 3) {
                            add(MaterialShape::Line(s.ends), Some(g.clone()));
                        }
                    }
                    Sided::OneWay if R::TILES => {
                        let quad = SIDES[3];
                        for vs in [[quad[0], quad[1], quad[2]], [quad[0], quad[2], quad[3]]] {
                            add(
                                MaterialShape::Facet(vs.map(|i| g.vertex(0, i).unwrap())),
                                Some(g.clone()),
                            );
                        }
                    }
                    Sided::OneWay => {}
                    Sided::Front if !R::HEIGHTS => {}
                    Sided::Front => {
                        for i in 0..g.pieces() {
                            if g.patch(i, 0).is_some() {
                                add(
                                    MaterialShape::Facet(
                                        [0, 1, 2].map(|j| g.vertex(i, j).unwrap()),
                                    ),
                                    None,
                                );
                            }
                        }
                    }
                }
            })?;
        if let Some(e) = refused {
            return Err(e.into());
        }
        Ok(pieces)
    }
}
pub enum MaterialShape {
    Box(Window),
    Line([[f32; 2]; 2]),
    Facet([[f32; 3]; 3]),
}
pub struct MaterialPiece {
    pub solid: MaterialShape,
    pub gate: Option<PartGeometry>,
}
/// The candidate's world bounds, lowest points at the two ends of its motion
/// and contact band. A solid-volume query visits closed cells as boxes.
pub struct FaceQuery {
    pub bounds: Window,
    pub lowest: [[f64; 3]; 2],
    pub slop: f32,
    pub solid_volumes: bool,
}

impl<R: SourceKind> Revision<R> {
    /// Reads only the candidate's closed range, then adjacent parts where
    /// an exposed height vertex needs the rest of its normal region.
    pub fn query_faces<const PLANAR: bool>(
        &mut self,
        query: FaceQuery,
        budget: &mut Budget,
        scratch: &mut Scratch,
        held: impl Fn(u32) -> bool,
        mut closed: impl FnMut(Window, &mut Scratch) -> Result<(), Refusal>,
    ) -> Result<Vec<Faces>, Refusal> {
        let FaceQuery {
            bounds: world,
            lowest,
            slop,
            solid_volumes,
        } = query;
        let s = &mut self.kept;
        let owner = s.binding.collider;
        let Some(window) = s.window(world, PLANAR)? else {
            return Ok(Vec::new());
        };
        let mut listed = Vec::new();
        let mut refused = None;
        s.receipt
            .list(&[s.receipt.cells(window)?], budget, &mut |part, g| {
                if refused.is_some() || !window.intersects(&g.bounds()) {
                    return;
                }
                if R::TILES
                    && (solid_volumes || matches!(s.motion, SourceMotion::Jump { .. }))
                    && g.sided() == Sided::Solid
                {
                    if let Err(e) = closed(g.bounds(), scratch) {
                        refused = Some(e);
                        return;
                    }
                    if solid_volumes {
                        return;
                    }
                }
                if (0..g.pieces()).any(|i| (0..6).any(|f| g.patch(i, f).is_some())) {
                    match scratch.add(1, 512) {
                        Ok(()) => listed.push((part, g)),
                        Err(e) => refused = Some(e.into()),
                    }
                }
            })?;
        if let Some(e) = refused {
            return Err(e);
        }
        let borrowed = listed.len() as u64 * 512;
        let mut faces = Vec::new();
        for (part, g) in listed {
            let approach = || {
                let top = g.patch(0, 3).and_then(|p| s.slots.get(p));
                s.motion
                    .approach(lowest, top.is_some_and(&held), slop)
                    .ok_or(SourceError::Trajectory { owner })
            };
            if R::TILES && PLANAR {
                let approach = approach()?;
                for mut seg in g.outline().filter(|seg| g.supports(seg.face, approach)) {
                    scratch.add(1, 128)?;
                    for f in &mut seg.corners {
                        self.names.feature(&s.slots, owner, part, f)?;
                    }
                    let face = group(&mut faces, seg.patch);
                    face.platform |= g.sided() == Sided::OneWay;
                    face.segments.push(seg);
                }
            } else if R::HEIGHTS && (!R::TILES || g.sided() == Sided::Front) {
                for piece in 0..g.pieces() {
                    if let Some(patch) = g.patch(piece, 0) {
                        scratch.add(1, 2048)?;
                        let mut t = facet(&s.receipt, budget, part, &g, piece)?;
                        for f in &mut t.features {
                            self.names.feature(&s.slots, owner, part, f)?;
                        }
                        group(&mut faces, patch).triangles.push(t);
                    }
                }
            } else if R::TILES {
                let approach = approach()?;
                for f in 0..6 {
                    if let Some(patch) = g.patch(0, f).filter(|_| g.supports(f, approach)) {
                        scratch.add(2, 2048)?;
                        let face = group(&mut faces, patch);
                        face.platform |= g.sided() == Sided::OneWay;
                        let triangles = &mut face.triangles;
                        let start = triangles.len();
                        tile(&g, f, triangles);
                        for tri in &mut triangles[start..] {
                            for f in &mut tri.features {
                                self.names.feature(&s.slots, owner, part, f)?;
                            }
                        }
                    }
                }
            }
        }
        scratch.used -= borrowed;
        Ok(faces)
    }
}
