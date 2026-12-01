//! A patch: the surface of one source a solver keeps one normal for.

use crate::exact::Dyadic;
use crate::Part;
use exact_game_core::Data;

/// The identity of a plane of one source, facing one way. Faces of adjoining
/// parts that continue one another flat carry the same patch, and a part
/// folded along an edge carries one for each side of the fold. A patch is a
/// function of the face's own plane: no edit elsewhere, no window and no
/// save changes it, and it orders as its two words do.
///
/// A tile's face is its direction and the grid line it lies on, which is the
/// coordinate handed over. A height facet is the plane through the three
/// vertices handed over, `y = c + gx * x + gz * z`, where `gx`, `gz` and `c`
/// are exactly binary32 numbers reached within 128 bits; any other facet is
/// a patch alone, named by its part and its piece. Two facets with one patch
/// are therefore exactly coplanar as a solver reads them, and two that are
/// coplanar without one are still solved as one normal each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
#[data(name = "exact.collide.rigid_patch")]
pub struct Patch {
    kind: u64,
    plane: u64,
}

const TILE: u64 = 1 << 56;
const PLANE: u64 = 2 << 56;
const FACET: u64 = 3 << 56;

/// A rise in height over a run between two grid lines: each a pair, from
/// and to.
pub(crate) type Slope = [[f32; 2]; 2];

impl Patch {
    /// The two words, most significant first.
    pub fn words(self) -> [u64; 2] {
        [self.kind, self.plane]
    }

    /// A tile's face (-X, +X, -Y, +Y, -Z, +Z) on its grid line.
    pub(crate) fn tile(face: u8, line: i64) -> Patch {
        Patch {
            kind: TILE | u64::from(face),
            plane: line as u64 ^ (1 << 63),
        }
    }

    /// A facet as a patch alone.
    pub(crate) fn alone(part: Part, piece: u8) -> Patch {
        Patch {
            kind: FACET | u64::from(piece),
            plane: part.bits(),
        }
    }

    /// The facet `piece` of `part`, whose plane passes through `from` with
    /// the slope `x` along X and `z` along Z.
    pub(crate) fn facet(part: Part, piece: u8, from: [f32; 3], x: Slope, z: Slope) -> Patch {
        let step = |v: [f32; 2]| Dyadic::of(v[1]).minus(Dyadic::of(v[0]));
        let slope = |[rise, run]: Slope| step(rise)?.over(step(run)?);
        let plane = || {
            let (gx, gz) = (slope(x)?, slope(z)?);
            let c = Dyadic::of(from[1])
                .minus(gx.times(Dyadic::of(from[0]))?)?
                .minus(gz.times(Dyadic::of(from[2]))?)?;
            Some([gx.narrow()?, gz.narrow()?, c.narrow()?].map(f32::to_bits))
        };
        match plane() {
            Some([gx, gz, c]) => Patch {
                kind: PLANE | u64::from(gx),
                plane: u64::from(gz) << 32 | u64::from(c),
            },
            None => Patch::alone(part, piece),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coplanar_facets_share_a_patch_wherever_they_are_read() {
        // Lines half a unit apart from 3 and from -7, under one plane.
        let (x, z) = (|i: i32| 3. + 0.5 * i as f32, |j: i32| 0.5 * j as f32 - 7.);
        let h = |i: i32, j: i32| 0.25 * x(i) - 1.5 * z(j) + 3.;
        let at = |i: i32, j: i32, piece: u8| {
            let part = Part::cell([i, j]);
            let (a, b, c, d) = (h(i, j), h(i + 1, j), h(i + 1, j + 1), h(i, j + 1));
            let (from, run_x, run_z) = ([x(i), a, z(j)], [x(i), x(i + 1)], [z(j), z(j + 1)]);
            match piece {
                0 => Patch::facet(part, 0, from, [[d, c], run_x], [[a, d], run_z]),
                _ => Patch::facet(part, 1, from, [[a, b], run_x], [[b, c], run_z]),
            }
        };
        let first = at(0, 0, 0);
        let plane = [0.25f32, -1.5, 3.].map(|v| u64::from(v.to_bits()));
        assert_eq!(
            first.words(),
            [2 << 56 | plane[0], plane[1] << 32 | plane[2]],
            "the plane itself"
        );
        for (i, j, piece) in [(0, 0, 1), (7, -3, 0), (-40, 9, 1), (1 << 12, -(1 << 12), 0)] {
            assert_eq!(at(i, j, piece), first, "{i} {j} {piece}");
        }
    }

    #[test]
    fn a_plane_binary32_cannot_hold_is_a_patch_alone() {
        let part = Part::cell([3, 4]);
        let (unit, level) = ([0., 1.], [0., 0.]);
        // A slope of a third, and an intercept that needs more than 24 bits.
        let third = Patch::facet(part, 1, [0.; 3], [[0., 1.], [0., 3.]], [level, unit]);
        assert_eq!(third.words(), [3 << 56 | 1, part.bits()]);
        let from = [16_777_216., 0.5, 0.];
        let wide = Patch::facet(part, 0, from, [[0., 1.], unit], [level, unit]);
        assert_eq!(wide.words(), [3 << 56, part.bits()]);
        assert_ne!(Patch::tile(3, 1), Patch::tile(2, 1));
        assert!(Patch::tile(3, -1) < Patch::tile(3, 0));
    }
}
