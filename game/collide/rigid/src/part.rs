//! One part as a solver reads it: binary32 vertices in its source's frame,
//! the patch of each face, and which features keep a normal of their own.

use crate::{Fault, Faults, Moved, Part, Patch, Window};
use exact_game_core::math::Vec3;

/// A local feature of one convex piece. A box's vertex is its sign bits (X
/// lowest); its faces are -X, +X, -Y, +Y, -Z, +Z; its edge `4 * a + i` runs
/// along axis `a`, and `i` packs the sign bits of the other two axes in axis
/// order. A facet's vertices are in winding order, counterclockwise seen from
/// above, its edge `i` runs from vertex `i` to the next, and it has one face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Vertex(u8),
    Edge(u8),
    Face(u8),
}

/// A feature's ordinal within its patch, and whether it keeps a contact
/// normal of its own.
///
/// Every face has one ordinal, [`PartFeature::FACE`]: a contact with a face
/// is the same feature wherever on the patch it falls, from part to part and
/// across a cell's diagonal. A feature that keeps no normal is covered by a
/// neighbour, lies inside its patch, or is the bottom of a fold: a body
/// meets it as it meets the faces around it, and it has the face's ordinal.
///
/// A feature that keeps a normal has a name: a function of where it stands
/// on its grid and of nothing else, so the same from each part that holds
/// it, whatever is listed, edited or loaded. A name holds the low 13 bits of
/// each grid coordinate, so two features have one name only where they are
/// alike and a multiple of 8,192 grid lines apart on each axis: no two in a
/// range [`crate::Cells::names_apart`] accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartFeature {
    pub ordinal: u32,
    pub exposed: bool,
}

impl PartFeature {
    /// The ordinal of every face, and of every feature that keeps no normal
    /// of its own.
    pub const FACE: u32 = 0x8000_0000;
}

/// Set in an edge's name, and in no vertex's.
const EDGE: u32 = 0x4000_0000;

/// The name of the feature of a kind at a place on the grid.
fn name(kind: u32, at: [i64; 2]) -> u32 {
    kind << 26 | ((at[0] & 0x1fff) as u32) << 13 | (at[1] & 0x1fff) as u32
}

/// A feature's name where it keeps a normal, and the face's ordinal where
/// it keeps none.
fn named(name: u32, exposed: bool) -> (u32, bool) {
    match exposed {
        true => (name, true),
        false => (PartFeature::FACE, false),
    }
}

/// Which side of a part's faces holds a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sided {
    /// A closed solid: each open face holds what is outside it.
    Solid,
    /// A surface that supports from above alone.
    Front,
    /// A platform's top, which supports from above an approach
    /// [`PartGeometry::supports`] admits.
    OneWay,
}

/// The face that adjoins a facet over one of its edges: where it is, which
/// of its own edges that edge is, its patch, and its vertex off the edge.
/// With the edge's own two vertices that is the adjoining face, so the
/// edge's normal region is known without another read. The faces around a
/// vertex are reached edge by edge: the far facet's `across` over `edge`
/// gives this facet back, and over its next edge goes on round the vertex.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Across {
    pub part: Part,
    pub piece: u8,
    pub edge: u8,
    pub patch: Patch,
    pub ghost: [f32; 3],
}

/// An open side of a tile in the plane: a directed segment whose front is
/// on its left, with the vertex before it and the vertex after it on the
/// outline it belongs to. A ghost on the segment's own line continues it
/// flat. An end with no ghost is free: a platform's top ends there. Its
/// ordinal is a face's, and `corners` are its two ends as features: the
/// tile's edges along Z there, each with its name where it keeps a normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub face: u8,
    pub ordinal: u32,
    pub ends: [[f32; 2]; 2],
    pub corners: [PartFeature; 2],
    pub ghosts: [Option<[f32; 2]>; 2],
    pub patch: Patch,
}

/// How a body meets a part: its lowest point at the start of the tick and
/// how far that point moves over the tick, both along the source's up and in
/// the source's frame ([`crate::SourceMotion::relative`]), whether the last
/// accepted step left it resting on the patch of the part's top, and the
/// step's slop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Approach {
    pub bottom: f64,
    pub descent: f64,
    pub held: bool,
    pub slop: f32,
}

/// A whole part in its source's frame, each coordinate rounded once to
/// binary32. What a narrowphase needs to make a manifold against it.
#[derive(Clone, Debug, PartialEq)]
pub struct PartGeometry {
    pub(crate) solid: Solid,
    /// Zero but under a seeded fault.
    pub(crate) shift: u32,
    /// The faults it was read under: none but in a seeded test.
    pub(crate) faults: Faults,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Solid {
    Tile(Tile),
    Cell(Facets),
}

/// How a tile's outline goes on past the end of one of its sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Turn {
    /// Nothing continues it.
    Open,
    /// The next tile's side, on the same line.
    Straight,
    /// Round this tile's own corner.
    Convex,
    /// Up the side of the tile diagonally ahead.
    Concave,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tile {
    pub cell: [i32; 2],
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    /// The grid lines one cell beyond: x - 1, x + 2, y - 1, y + 2.
    pub around: [f32; 4],
    /// The faces that are surfaces no solid covers, a bit a face.
    pub open: u8,
    /// The edges along Z that keep a normal of their own, a bit a corner.
    pub corners: u8,
    /// Before and after each side, in face order -X, +X, -Y, +Y.
    pub turns: [[Turn; 2]; 4],
    pub one_way: bool,
    /// The sides -X and +X that stand beside a platform, a bit a side: the
    /// platform's top carries this part's top on over them.
    pub ledge: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Facets {
    pub cell: [i32; 2],
    /// The corners a (least), b (+X), c (greatest), d (+Z).
    pub v: [[f32; 3]; 4],
    pub patch: [Patch; 2],
    /// The perimeter edges on the field's rim: a-d, d-c, c-b, b-a.
    pub rim: u8,
    /// Over each perimeter edge, the adjoining facet's third vertex.
    pub ghost: [[f32; 3]; 4],
    pub beyond: [Patch; 4],
    /// The edges that keep a normal of their own: the perimeter's four,
    /// then the diagonal.
    pub folds: u8,
    /// The corners that are not inside one patch.
    pub creased: u8,
}

/// The corners of the two facets, and the perimeter edge (or 4, the
/// diagonal) of each of their edges.
const CORNERS: [[usize; 3]; 2] = [[0, 3, 2], [0, 2, 1]];
const EDGES: [[usize; 3]; 2] = [[0, 1, 4], [4, 2, 3]];
/// Over each perimeter edge: the step to the adjoining cell, its piece, and
/// which of that piece's edges the edge is.
const BEYOND: [([i32; 2], u8, u8); 4] = [
    ([-1, 0], 1, 1),
    ([0, 1], 1, 2),
    ([1, 0], 0, 0),
    ([0, -1], 0, 1),
];

impl PartGeometry {
    /// How many convex pieces it has: a tile's box is one, a height cell's
    /// facets are two.
    pub fn pieces(&self) -> u8 {
        match &self.solid {
            Solid::Tile(_) => 1,
            Solid::Cell(_) => 2,
        }
    }

    /// Which side of its faces holds a body.
    pub fn sided(&self) -> Sided {
        match &self.solid {
            Solid::Tile(t) if t.one_way => Sided::OneWay,
            Solid::Tile(_) => Sided::Solid,
            Solid::Cell(_) => Sided::Front,
        }
    }

    /// A vertex of a piece, or none past its last.
    pub fn vertex(&self, piece: u8, vertex: u8) -> Option<[f32; 3]> {
        match &self.solid {
            Solid::Tile(t) if piece == 0 && vertex < 8 => Some([0, 1, 2].map(|a| {
                if vertex >> a & 1 == 0 {
                    t.lo[a]
                } else {
                    t.hi[a]
                }
            })),
            Solid::Cell(c) if piece < 2 && vertex < 3 => {
                Some(c.v[CORNERS[usize::from(piece)][usize::from(vertex)]])
            }
            _ => None,
        }
    }

    /// The feature's ordinal and whether it keeps a normal of its own, or
    /// none where the piece has no such feature.
    pub fn feature(&self, piece: u8, feature: Feature) -> Option<PartFeature> {
        let apart = self.faults.has(Fault::NamesByPart);
        let (ordinal, exposed) = match &self.solid {
            Solid::Tile(t) if piece == 0 => t.feature(feature, apart)?,
            Solid::Cell(c) if piece < 2 => c.feature(usize::from(piece), feature, apart)?,
            _ => return None,
        };
        Some(PartFeature {
            ordinal: ordinal.wrapping_add(self.shift),
            exposed,
        })
    }

    /// The patch of an open face, or none where the piece has no such face
    /// or a solid covers it.
    pub fn patch(&self, piece: u8, face: u8) -> Option<Patch> {
        match &self.solid {
            Solid::Tile(t) if piece == 0 && face < 6 && t.open >> face & 1 == 1 => {
                Some(Patch::tile(face, t.line(face)))
            }
            Solid::Cell(c) if piece < 2 && face == 0 => Some(c.patch[usize::from(piece)]),
            _ => None,
        }
    }

    /// The face adjoining a facet over its edge, or none on the field's rim.
    /// A tile has none: its sides' neighbours are its outline's ghosts.
    pub fn across(&self, piece: u8, edge: u8) -> Option<Across> {
        let Solid::Cell(c) = &self.solid else {
            return None;
        };
        let at = *EDGES.get(usize::from(piece))?.get(usize::from(edge))?;
        let near = self.faults.has(Fault::AcrossNear);
        let far = |far: u8| if near { edge } else { far };
        if at == 4 {
            // The diagonal is the first facet's last edge and the second's
            // first.
            let other = 1 - piece;
            return Some(Across {
                part: Part::cell(c.cell),
                piece: other,
                edge: far(2 - 2 * other),
                patch: c.patch[usize::from(other)],
                ghost: c.v[CORNERS[usize::from(other)][2 - usize::from(piece)]],
            });
        }
        let (step, piece, back) = BEYOND[at];
        (c.rim >> at & 1 == 0).then(|| Across {
            part: Part::cell([c.cell[0] + step[0], c.cell[1] + step[1]]),
            piece,
            edge: far(back),
            patch: c.beyond[at],
            ghost: c.ghost[at],
        })
    }

    /// A tile's open sides in the plane, in face order; a height cell has
    /// none, and its source refuses the planar tier by name.
    pub fn outline(&self) -> impl Iterator<Item = Segment> + '_ {
        let tile = match &self.solid {
            Solid::Tile(t) => Some(t),
            Solid::Cell(_) => None,
        };
        let apart = self.faults.has(Fault::NamesByPart);
        tile.into_iter().flat_map(move |t| {
            (0..4)
                .filter(|f| t.open >> f & 1 == 1)
                .map(move |f| t.segment(f, self.shift, apart))
        })
    }

    /// How far it differs from what the same part is after an edit.
    pub(crate) fn moved(&self, new: &PartGeometry) -> Moved {
        let stays = match (&self.solid, &new.solid) {
            (Solid::Tile(a), Solid::Tile(b)) => {
                let same = (a.lo, a.hi, a.one_way) == (b.lo, b.hi, b.one_way);
                same.then_some(a.open == b.open)
            }
            (Solid::Cell(a), Solid::Cell(b)) => (a.v == b.v).then_some(a.patch == b.patch),
            _ => None,
        };
        match stays {
            _ if new.faults.has(Fault::MovedNothing) => Moved::Adjacency,
            Some(true) => Moved::Adjacency,
            Some(false) => Moved::Faces,
            None => Moved::Shape,
        }
    }

    /// The least box holding its vertices.
    pub fn bounds(&self) -> Window {
        let (lo, hi) = match &self.solid {
            Solid::Tile(t) => (t.lo, t.hi),
            Solid::Cell(c) => c.v.iter().fold((c.v[0], c.v[0]), |(lo, hi), p| {
                (
                    [0, 1, 2].map(|a| lo[a].min(p[a])),
                    [0, 1, 2].map(|a| hi[a].max(p[a])),
                )
            }),
        };
        Window {
            min: Vec3::new(lo[0], lo[1], lo[2]),
            max: Vec3::new(hi[0], hi[1], hi[2]),
        }
    }

    /// Whether a face holds a body that meets the part so: a face of a
    /// tile's box, or 0 for a height cell's facets. A face [`Self::patch`]
    /// names none for holds none.
    ///
    /// A platform's top holds a body resting on it while the body's lowest
    /// point stays within the slop below it, and takes a fresh one only
    /// descending onto it from no lower than 0.00001 under it: a body
    /// rising from below is not held inside the slop.
    ///
    /// The side of a solid beside a platform is a wall below the top the two
    /// share and nothing at it: it holds no body that rests on that top, nor
    /// one whose lowest point starts within the slop below the top or above
    /// it. Such a body is on the shared top, which holds it, and the side
    /// would push it back along the top.
    ///
    /// Every other open face holds every approach.
    pub fn supports(&self, face: u8, approach: Approach) -> bool {
        self.supports_with(face, approach, crate::Faults::NONE)
    }

    #[doc(hidden)]
    pub fn supports_with(&self, face: u8, a: Approach, faults: crate::Faults) -> bool {
        let t = match &self.solid {
            Solid::Tile(t) => t,
            Solid::Cell(_) => return face == 0,
        };
        if face >= 6 || t.open >> face & 1 == 0 {
            return false;
        }
        let top = f64::from(t.hi[1]);
        let within = a.bottom >= top - f64::from(a.slop);
        if t.one_way {
            match a.held || faults.has(crate::Fault::FreshFromBelow) {
                true => within,
                false => exact_game_tiles::crosses_top(a.descent < 0., a.bottom, top),
            }
        } else if face < 2 && t.ledge >> face & 1 == 1 {
            !(a.held || within)
        } else {
            true
        }
    }
}

impl Tile {
    /// The grid line a face lies on.
    fn line(&self, face: u8) -> i64 {
        match face {
            0 | 1 => i64::from(self.cell[0]) + i64::from(face),
            2 | 3 => i64::from(self.cell[1]) + i64::from(face - 2),
            _ => 0,
        }
    }

    /// A feature's ordinal and whether it keeps a normal. A vertex is named
    /// by its grid corner and its end of the depth; an edge along Z by its
    /// grid corner; an edge along X or Y by the lesser grid corner of its
    /// two and its end of the depth.
    fn feature(&self, feature: Feature, apart: bool) -> Option<(u32, bool)> {
        let [x, y] = match apart {
            true => [0, 0],
            false => self.cell.map(i64::from),
        };
        let open = |face: u8| self.open >> face & 1 == 1;
        // A corner's edge along Z, and whether it keeps a normal.
        let corner = |x: u8, y: u8| self.corners >> (x | y << 1) & 1 == 1;
        // An edge off the Z axis lies on a cap; a platform's caps are no
        // surface, and its top's rim there is free.
        let rim = |side: u8, cap: u8| match self.one_way {
            true => side == 3 && open(3),
            false => open(side) && open(cap),
        };
        let edge = |e: u8| match e / 4 {
            0 => rim(2 + (e & 1), 4 + (e >> 1 & 1)),
            1 => rim(e & 1, 4 + (e >> 1 & 1)),
            _ => corner(e & 1, e >> 1 & 1),
        };
        Some(match feature {
            Feature::Face(f) if f < 6 => (PartFeature::FACE, open(f)),
            Feature::Edge(e) if e < 12 => {
                let (low, high) = (i64::from(e & 1), i64::from(e >> 1 & 1));
                let at = match e / 4 {
                    0 => name(high as u32, [x, y + low]),
                    1 => name(2 | high as u32, [x + low, y]),
                    _ => name(4, [x + low, y + high]),
                };
                named(EDGE | at, edge(e))
            }
            Feature::Vertex(v) if v < 8 => {
                let (bx, by, bz) = (v & 1, v >> 1 & 1, v >> 2);
                let all =
                    edge(by | bz << 1) && edge(4 + (bx | bz << 1)) && edge(8 + (bx | by << 1));
                let at = [x + i64::from(bx), y + i64::from(by)];
                named(name(u32::from(bz), at), all)
            }
            _ => return None,
        })
    }

    /// The side `face` as a segment with its front on the left.
    fn segment(&self, face: u8, shift: u32, apart: bool) -> Segment {
        // The grid lines x - 1 to x + 2 and y - 1 to y + 2.
        let xs = [self.around[0], self.lo[0], self.hi[0], self.around[1]];
        let ys = [self.around[2], self.lo[1], self.hi[1], self.around[3]];
        // From, direction and front, in cells, with the tile's least corner at (1, 1).
        let (from, d, n): ([i32; 2], [i32; 2], [i32; 2]) = match face {
            0 => ([1, 1], [0, 1], [-1, 0]),
            1 => ([2, 2], [0, -1], [1, 0]),
            2 => ([2, 1], [-1, 0], [0, -1]),
            _ => ([1, 2], [1, 0], [0, 1]),
        };
        let to = [from[0] + d[0], from[1] + d[1]];
        let at = |p: [i32; 2]| [xs[p[0] as usize], ys[p[1] as usize]];
        let step =
            |p: [i32; 2], by: [i32; 2], sign: i32| [p[0] + by[0] * sign, p[1] + by[1] * sign];
        let [before, after] = self.turns[usize::from(face)];
        let ghost = |turn: Turn, end: [i32; 2], along: i32| match turn {
            Turn::Open => None,
            Turn::Straight => Some(at(step(end, d, along))),
            Turn::Convex => Some(at(step(end, n, -1))),
            Turn::Concave => Some(at(step(end, n, 1))),
        };
        // An end is the tile's edge along Z at that corner of it.
        let corner = |p: [i32; 2]| {
            let (right, top) = (p[0] - 1, p[1] - 1);
            let edge = Feature::Edge(8 + (right + 2 * top) as u8);
            let (ordinal, exposed) = self.feature(edge, apart).expect("an edge along Z");
            PartFeature {
                ordinal: ordinal.wrapping_add(shift),
                exposed,
            }
        };
        Segment {
            face,
            ordinal: PartFeature::FACE.wrapping_add(shift),
            ends: [at(from), at(to)],
            corners: [corner(from), corner(to)],
            ghosts: [ghost(before, from, -1), ghost(after, to, 1)],
            patch: Patch::tile(face, self.line(face)),
        }
    }
}

impl Facets {
    /// A feature's ordinal and whether it keeps a normal. A vertex is named
    /// by its sample; an edge by the lesser sample of its two and the way it
    /// runs from there: along X, along Z, or along the diagonal.
    fn feature(&self, piece: usize, feature: Feature, apart: bool) -> Option<(u32, bool)> {
        let [i, j] = match apart {
            true => [0, 0],
            false => self.cell.map(i64::from),
        };
        // The sample each corner stands at.
        let sample = |corner: usize| [i + [0, 1, 1, 0][corner], j + [0, 0, 1, 1][corner]];
        Some(match feature {
            Feature::Vertex(n) if n < 3 => {
                let corner = CORNERS[piece][usize::from(n)];
                named(name(0, sample(corner)), self.creased >> corner & 1 == 1)
            }
            Feature::Edge(n) if n < 3 => {
                let edge = EDGES[piece][usize::from(n)];
                let at = match edge {
                    0 => name(1, sample(0)),
                    1 => name(0, sample(3)),
                    2 => name(1, sample(1)),
                    3 => name(0, sample(0)),
                    _ => name(2, sample(0)),
                };
                named(EDGE | at, self.folds >> edge & 1 == 1)
            }
            Feature::Face(0) => (PartFeature::FACE, true),
            _ => return None,
        })
    }
}
