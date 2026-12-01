//! A tile layer's faces at a rigid step's boundary: seams, corners, names,
//! platforms and the outline.
#[macro_use]
mod common {
    #[macro_use]
    pub mod bed;
}
use common::bed::*;
use exact_game_core::{data, math::Vec3};
use exact_game_rigid_source::{
    Accepted, Approach, Cells, Fault, Faults, Feature, Part, PartFeature, PartGeometry, Segment,
    Sided, TileReceipt, Window,
};
use exact_game_tiles::{Cell, Layer};

fn exposed(g: &PartGeometry, feature: Feature) -> bool {
    g.feature(0, feature).unwrap().exposed
}

/// A box resting across the seam of two tiles meets one patch and no feature
/// of the seam.
fn flat_seam(faults: &[Fault]) -> bool {
    let receipt = Bed::new(floor(3, 1)).accepted(faults);
    let across = listed(
        &receipt,
        &[window([0.75, 1.25], [1., 1.5])],
        &mut ample(faults),
    );
    ensure!(across.iter().map(|p| p.0.as_cell()).collect::<Vec<_>>() == [[0, 0], [1, 0]]);
    let top = across[0].1.patch(0, 3);
    ensure!(top.is_some() && across[1].1.patch(0, 3) == top);
    for (i, (_, g)) in across.iter().enumerate() {
        // The side on the seam: +X of the first, -X of the second.
        let side = 1 - i as u8;
        ensure!(g.sided() == Sided::Solid && g.pieces() == 1);
        ensure!(g.patch(0, side).is_none() && !exposed(g, Feature::Face(side)));
        for v in (0..8).filter(|v| v & 1 == side) {
            ensure!(g.vertex(0, v).unwrap()[0] == 1.);
            ensure!(!exposed(g, Feature::Vertex(v)));
        }
        for edge in [4 + side, 6 + side, 8 + side, 10 + side] {
            ensure!(!exposed(g, Feature::Edge(edge)));
        }
        // The top, and its rims toward the two caps, are met.
        ensure!(
            exposed(g, Feature::Face(3))
                && exposed(g, Feature::Edge(1))
                && exposed(g, Feature::Edge(3))
        );
        let over: Vec<Segment> = g.outline().filter(|s| s.face == 3).collect();
        ensure!(over.len() == 1 && over[0].patch == top.unwrap());
        // The outline runs on flat over the seam.
        let on = [Some([2., 1.]), Some([0., 1.])][i];
        ensure!(over[0].ghosts[1 - i] == on);
    }
    true
}

#[test]
fn a_box_across_a_flat_seam_meets_one_patch_and_no_feature_of_the_seam() {
    assert!(flat_seam(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_exposure_ignored_gives_the_seam_features() {
    assert!(!flat_seam(&[Fault::ExposureIgnored]));
}

/// Every face has one ordinal, so a face contact is one feature wherever on
/// a patch it falls. A feature that keeps no normal has that ordinal too.
/// One that keeps a normal has a name: the same from each tile that holds
/// it, and no other's.
fn names(faults: &[Fault]) -> bool {
    let (mut layer, mut state) = (Layer::default(), 0x2545_f491_4f6c_dd1du64);
    for cell in (0..12).flat_map(|x| (0..12).map(move |y| [x, y])) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        layer.set(
            cell,
            [STONE, STONE, STONE, PLANK, Cell::EMPTY][(state % 5) as usize],
        );
    }
    let receipt = Bed::new(layer).accepted(faults);
    let around = window([-1., 13.], [-1., 13.]);
    let parts = listed(&receipt, &[around], &mut ample(faults));
    ensure!(parts.len() > 80);
    let one = PartFeature::FACE;
    let mut named: Vec<(u32, Vec<[u32; 3]>)> = Vec::new();
    for (_, g) in &parts {
        let face = |f: u8| g.feature(0, Feature::Face(f)).unwrap().ordinal;
        ensure!((0..6).all(|f| face(f) == one));
        // A side's ends are the tile's edges along Z at its two corners.
        for side in g.outline() {
            let corner = |end: [f32; 2]| {
                let (lo, _) = (g.vertex(0, 0).unwrap(), 0);
                let at = u8::from(end[0] != lo[0]) | u8::from(end[1] != lo[1]) << 1;
                g.feature(0, Feature::Edge(8 + at)).unwrap()
            };
            ensure!(side.ordinal == one && side.corners == side.ends.map(corner));
        }
        let v = |n: u8| g.vertex(0, n).unwrap().map(f32::to_bits);
        let corners = (0..8).map(|n| (Feature::Vertex(n), vec![v(n)]));
        // An edge along an axis joins the two vertices that differ on it.
        let edges = (0..12u8).map(|e| {
            let (axis, low, high) = (e / 4, e & 1, e >> 1 & 1);
            let from = match axis {
                0 => low << 1 | high << 2,
                1 => low | high << 2,
                _ => low | high << 1,
            };
            (Feature::Edge(e), vec![v(from), v(from | 1 << axis)])
        });
        for (feature, at) in corners.chain(edges) {
            let feature = g.feature(0, feature).unwrap();
            ensure!(feature.exposed || feature.ordinal == one);
            if feature.exposed {
                named.push((feature.ordinal, at));
            }
        }
    }
    named.sort_unstable();
    named.dedup();
    ensure!(named.len() > 200 && named.iter().all(|n| n.0 != one));
    ensure!(named.windows(2).all(|w| w[0].0 != w[1].0));
    let mut places: Vec<&Vec<[u32; 3]>> = named.iter().map(|n| &n.1).collect();
    places.sort_unstable();
    ensure!(places.windows(2).all(|w| w[0] != w[1]));
    // A name holds 13 bits of each grid coordinate: it comes again 8,192
    // grid lines on, and a range says whether its cells reach that far.
    let mut far = Layer::default();
    for cell in [[0, 0], [8_190, 0], [8_191, 0]] {
        far.set(cell, STONE);
    }
    let receipt = Bed::new(far).accepted(faults);
    let corner = |cell: [i32; 2], v: u8| {
        let g = part(&receipt, cell, faults).unwrap();
        g.feature(0, Feature::Vertex(v)).unwrap()
    };
    ensure!(corner([0, 0], 0).exposed && corner([8_190, 0], 0) != corner([0, 0], 0));
    ensure!(corner([8_191, 0], 1) == corner([0, 0], 0));
    let range = |last: i32| Cells {
        first: [0, -5],
        last: [last, 5],
    };
    ensure!(range(8_190).names_apart() && !range(8_191).names_apart());
    true
}

#[test]
fn a_face_is_one_feature_and_a_feature_that_keeps_a_normal_has_its_own_name() {
    assert!(names(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_features_named_within_their_tile_alone_share_names_across_a_patch() {
    assert!(!names(&[Fault::NamesByPart]));
}

/// A part's ordinals, patches and vertices are its own: the same whatever
/// window lists it, after an edit three chunks away and after a load.
fn own_features(faults: &[Fault]) -> bool {
    let mut bed = Bed::new(floor(5, 1));
    let mut seen = Some(bed.accepted(faults));
    let at = |receipt: &TileReceipt, w: Window| {
        let parts = listed(receipt, &[w], &mut ample(faults));
        parts
            .into_iter()
            .find(|p| p.0 == Part::cell([2, 0]))
            .unwrap()
            .1
    };
    let narrow = at(seen.as_ref().unwrap(), window([2.25, 2.75], [0.25, 0.5]));
    let wide = at(seen.as_ref().unwrap(), window([0.5, 4.5], [0.25, 0.5]));
    ensure!(narrow == wide);
    // A face, and a corner and an edge the next tile covers, have the face's
    // ordinal; the rims of the top and the bottom at the two ends of the
    // depth have names: the edge's bit, the kind, and the grid corner.
    for (feature, ordinal) in [
        (Feature::Face(3), PartFeature::FACE),
        (Feature::Vertex(5), PartFeature::FACE),
        (Feature::Edge(11), PartFeature::FACE),
        (Feature::Edge(1), 0x4000_0000 | 2 << 13 | 1),
        (Feature::Edge(2), 0x4000_0000 | 1 << 26 | 2 << 13),
    ] {
        ensure!(narrow.feature(0, feature).unwrap().ordinal == ordinal);
    }
    let end = part(seen.as_ref().unwrap(), [4, 0], faults).unwrap();
    let corner = end.feature(0, Feature::Vertex(7)).unwrap();
    ensure!(corner.exposed && corner.ordinal == 1 << 26 | 5 << 13 | 1);
    ensure!(narrow.vertex(0, 5) == Some([3., 0., 1024.]));
    ensure!(narrow.vertex(0, 8).is_none() && narrow.feature(0, Feature::Edge(12)).is_none());
    bed.set([26, 0], STONE);
    let (known, changes) = bed.revise(&mut seen, &mut ample(faults)).unwrap();
    ensure!(known && changes.iter().map(|c| c.part.as_cell()).collect::<Vec<_>>() == [[26, 0]]);
    ensure!(at(seen.as_ref().unwrap(), window([1.5, 3.5], [0.25, 0.5])) == narrow);
    let reopened: TileReceipt = data::decode(&data::encode(seen.as_ref().unwrap())).unwrap();
    ensure!(at(&reopened, window([2.25, 2.75], [0.25, 0.5])) == narrow);
    true
}

#[test]
fn a_parts_features_are_its_own_whatever_window_edit_or_load() {
    assert!(own_features(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_ordinals_from_visit_order_move_with_the_window() {
    assert!(!own_features(&[Fault::VisitOrdinals]));
}

/// One tile removed reports that cell and the neighbours it opens, with what
/// each was and is, and nothing else; the same after a load between the
/// write and the revision; and once.
fn one_removed(faults: &[Fault]) -> bool {
    let mut bed = Bed::new(floor(5, 1));
    let receipt = bed.accepted(faults);
    bed.set([2, 0], Cell::EMPTY);
    let kept: TileReceipt = data::decode(&data::encode(&receipt)).unwrap();
    for (bed, receipt) in [(bed.loaded(), kept), (bed, receipt)] {
        let mut seen = Some(receipt);
        let (known, changes) = bed.revise(&mut seen, &mut ample(faults)).unwrap();
        ensure!(known);
        ensure!(
            changes.iter().map(|c| c.part.as_cell()).collect::<Vec<_>>()
                == [[1, 0], [2, 0], [3, 0]]
        );
        ensure!(changes[1].old.is_some() && changes[1].new.is_none());
        ensure!(changes[1].old.as_ref().unwrap().bounds().max == Vec3::new(3., 1., 1024.));
        for (change, side) in [(&changes[0], 1), (&changes[2], 0)] {
            let (old, new) = (change.old.as_ref().unwrap(), change.new.as_ref().unwrap());
            ensure!(old.patch(0, side).is_none() && new.patch(0, side).is_some());
            ensure!(old.bounds() == new.bounds());
            // The corners the removal bares, and the outline round them.
            ensure!(
                !exposed(old, Feature::Edge(10 + side)) && exposed(new, Feature::Edge(10 + side))
            );
            let top = |g: &PartGeometry| g.outline().find(|s| s.face == 3).unwrap();
            let end = usize::from(side);
            ensure!(top(old).ghosts[end] != top(new).ghosts[end]);
        }
        let (known, again) = bed.revise(&mut seen, &mut ample(faults)).unwrap();
        ensure!(known && again.is_empty());
    }
    true
}

#[test]
fn one_tile_removed_reports_it_and_the_sides_it_opens_also_after_a_load() {
    assert!(one_removed(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_chunk_reported_for_a_cell_grows_the_report() {
    assert!(!one_removed(&[Fault::ChunkForCell]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_receipt_not_advanced_reports_the_change_again() {
    assert!(!one_removed(&[Fault::ReceiptStale]));
}

/// A solid diagonally beyond a corner covers the corner's edge, and its
/// removal is reported at the cell it bared. A platform beside a solid
/// carries the solid's top on.
fn corners(faults: &[Fault]) -> bool {
    let mut layer = Layer::default();
    layer.set([0, 0], STONE);
    layer.set([1, 1], STONE);
    let mut bed = Bed::new(layer);
    let mut seen = Some(bed.accepted(faults));
    let low = part(seen.as_ref().unwrap(), [0, 0], faults).unwrap();
    ensure!(low.patch(0, 1).is_some() && low.patch(0, 3).is_some());
    ensure!(!exposed(&low, Feature::Edge(11)));
    ensure!(!exposed(&low, Feature::Vertex(3)) && !exposed(&low, Feature::Vertex(7)));
    ensure!(exposed(&low, Feature::Edge(8)) && exposed(&low, Feature::Vertex(0)));
    let top = low.outline().find(|s| s.face == 3).unwrap();
    ensure!(top.ends == [[0., 1.], [1., 1.]] && top.ghosts == [Some([0., 0.]), Some([1., 2.])]);
    bed.set([1, 1], Cell::EMPTY);
    let (_, changes) = bed.revise(&mut seen, &mut ample(faults)).unwrap();
    ensure!(changes.iter().map(|c| c.part.as_cell()).collect::<Vec<_>>() == [[0, 0], [1, 1]]);
    let bared = changes[0].new.as_ref().unwrap();
    ensure!(exposed(bared, Feature::Edge(11)) && exposed(bared, Feature::Vertex(3)));
    ensure!(bared.outline().find(|s| s.face == 3).unwrap().ghosts[1] == Some([1., 0.]));

    bed.set([1, 0], PLANK);
    bed.revise(&mut seen, &mut ample(faults)).unwrap();
    let receipt = seen.as_ref().unwrap();
    let (stone, plank) = (
        part(receipt, [0, 0], faults).unwrap(),
        part(receipt, [1, 0], faults).unwrap(),
    );
    // The solid keeps its side under the platform, and loses the corner.
    ensure!(stone.patch(0, 1).is_some() && !exposed(&stone, Feature::Edge(11)));
    ensure!(stone.outline().find(|s| s.face == 3).unwrap().ghosts[1] == Some([2., 1.]));
    ensure!(plank.sided() == Sided::OneWay);
    ensure!(
        (0..6)
            .filter(|f| plank.patch(0, *f).is_some())
            .collect::<Vec<_>>()
            == [3]
    );
    ensure!(plank.patch(0, 3) == stone.patch(0, 3));
    // The platform's top runs from the solid's and ends free.
    ensure!(!exposed(&plank, Feature::Edge(10)) && exposed(&plank, Feature::Edge(11)));
    ensure!(!exposed(&plank, Feature::Edge(9)) && !exposed(&plank, Feature::Face(1)));
    let over: Vec<Segment> = plank.outline().collect();
    ensure!(over.len() == 1 && over[0].ghosts == [Some([0., 1.]), None]);
    true
}

#[test]
fn a_diagonal_solid_covers_a_corner_and_a_platform_carries_a_top_on() {
    assert!(corners(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_edit_that_reaches_four_neighbours_misses_the_corner_it_bares() {
    assert!(!corners(&[Fault::FourNeighbours]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_exposure_ignored_gives_the_covered_corner_a_normal() {
    assert!(!corners(&[Fault::ExposureIgnored]));
}

/// A platform holds a body that comes down onto its top and one that rests
/// on it within the slop, and no body that comes from below.
fn platform(faults: Faults) -> bool {
    let mut layer = Layer::default();
    layer.set([0, 0], PLANK);
    layer.set([1, 0], STONE);
    let receipt = Bed::new(layer).accepted(&[]);
    let plank = part(&receipt, [0, 0], &[]).unwrap();
    let meets = |bottom: f64, descent: f64, held: bool| {
        let approach = Approach {
            bottom,
            descent,
            held,
            slop: 0.005,
        };
        plank.supports_with(3, approach, faults)
    };
    ensure!(meets(1.5, -1., false) && meets(1., -0.01, false) && meets(0.999995, -0.01, false));
    ensure!(!meets(0.99998, -0.01, false) && !meets(1.5, 0., false) && !meets(1.5, 0.25, false));
    // Resting: held inside the slop whichever way it drifts, and not past it.
    ensure!(meets(0.996, 0., true) && meets(0.996, 0.001, true) && !meets(0.994, 0., true));
    // A fresh body inside the slop came from below.
    ensure!(!meets(0.996, 0.25, false) && !meets(0.996, -0.25, false));
    let stone = part(&receipt, [1, 0], &[]).unwrap();
    let rising = Approach {
        bottom: 0.,
        descent: 1.,
        held: false,
        slop: 0.005,
    };
    // A solid's faces hold a body from below; a face that is no surface
    // holds none.
    ensure!((0..6).all(|face| stone.supports(face, rising)) && !stone.supports(6, rising));
    ensure!((0..6).all(|face| !plank.supports(face, rising)));
    true
}

#[test]
fn a_platform_holds_what_comes_down_onto_it_and_what_rests_within_the_slop() {
    assert!(platform(Faults::NONE));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_platform_that_takes_a_fresh_body_inside_the_slop_takes_one_from_below() {
    assert!(!platform(Faults::of(&[Fault::FreshFromBelow])));
}

/// Every open side of a layer of solids, as its outline gives it.
/// The face of a tile's box a body is pushed out through: of the faces that
/// hold it, the one it has passed least.
fn least(g: &PartGeometry, body: Window, approach: Approach, faults: Faults) -> Option<u8> {
    let tile = g.bounds();
    let depth = [
        body.max.x - tile.min.x,
        tile.max.x - body.min.x,
        body.max.y - tile.min.y,
        tile.max.y - body.min.y,
    ];
    let holds = |face: u8| g.supports_with(face, approach, faults);
    let met = depth.iter().all(|d| *d > 0.);
    let faces = (0..4u8).filter(|f| met && holds(*f));
    faces.min_by(|a, b| depth[usize::from(*a)].total_cmp(&depth[usize::from(*b)]))
}

/// A box slides off a plank onto the stone beside it, resting 0.003 deep in
/// the top the two share, from either side. The stone's side under the
/// plank's end does not hold it: where the box has just crossed that side it
/// is the face passed least, and would push the box back the way it came.
/// Below the shared top that side is a wall as any other.
fn slide(faults: &[Fault]) -> bool {
    let (seeded, slop, top) = (Faults::of(faults), 0.005f32, 1f32);
    for (beside, side) in [(1, 1u8), (-1, 0)] {
        let mut layer = Layer::default();
        layer.set([0, 0], STONE);
        layer.set([beside, 0], PLANK);
        let receipt = Bed::new(layer).accepted(faults);
        let stone = part(&receipt, [0, 0], faults).unwrap();
        let plank = part(&receipt, [beside, 0], faults).unwrap();
        let resting = Approach {
            bottom: f64::from(top - 0.003),
            descent: 0.,
            held: true,
            slop,
        };
        for step in 0..=120 {
            // The box's leading side goes from 0.02 short of the stone's
            // side to 0.1 past it.
            let lead = 0.02 - step as f32 * 0.001;
            let x = match side {
                1 => [1. + lead, 1.5 + lead],
                _ => [-0.5 - lead, -lead],
            };
            let body = Window {
                min: Vec3::new(x[0], top - 0.003, -0.25),
                max: Vec3::new(x[1], top + 0.497, 0.25),
            };
            let held = least(&stone, body, resting, seeded);
            if held.is_some_and(|face| face != 3) {
                let past = -lead;
                eprintln!("not held: {past} past the side, the stone holds by face {held:?}");
                return false;
            }
            ensure!(least(&plank, body, resting, seeded) == Some(3));
        }
        // In the plane that side does not round the corner it shares with
        // the plank's top: at its top end the outline runs straight on.
        let wall = stone.outline().find(|s| s.face == side).unwrap();
        let x = wall.ends[0][0];
        ensure!(wall.ends.map(|e| e[0]) == [x, x] && x == f32::from(side));
        let above = usize::from(side == 0);
        ensure!(wall.ends[above][1] == top && wall.ghosts[above] == Some([x, 2.]));
        // A body that starts within the slop of the shared top is not held
        // by the side either; one that starts lower meets a wall, as does
        // any body at the stone's other side.
        let fresh = |bottom: f64| Approach {
            bottom,
            held: false,
            ..resting
        };
        ensure!(!stone.supports(side, fresh(0.996)) && !stone.supports(side, fresh(1.25)));
        ensure!(stone.supports(side, fresh(0.994)) && stone.supports(side, fresh(0.25)));
        ensure!(stone.supports(1 - side, resting) && stone.supports(3, fresh(0.25)));
    }
    true
}

#[test]
fn a_box_sliding_off_a_platform_onto_the_solid_beside_it_is_not_caught_by_its_side() {
    assert!(slide(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_side_beside_a_platform_that_holds_as_any_other_pushes_the_box_back() {
    assert!(!slide(&[Fault::LedgeCatches]));
}

fn outline(layer: &Layer, faults: &[Fault]) -> Vec<Segment> {
    let receipt = Bed::new(layer.clone()).accepted(&[]);
    let all = Cells {
        first: [-2, -2],
        last: [14, 14],
    };
    let mut segments = Vec::new();
    receipt
        .list(&[all], &mut ample(faults), &mut |_, g| {
            segments.extend(g.outline())
        })
        .unwrap();
    segments
}

/// An outline is a chain: each side's ghosts are the far ends of the sides
/// before and after it, which name it back.
fn chained(faults: &[Fault]) -> bool {
    // A stair: the top of the low step climbs the side of the high one.
    let mut stair = floor(2, 1);
    stair.set([1, 1], STONE);
    let segments = outline(&stair, faults);
    let at = |ends: [[f32; 2]; 2]| segments.iter().find(|s| s.ends == ends).unwrap();
    let tread = at([[0., 1.], [1., 1.]]);
    ensure!((tread.face, tread.ordinal) == (3, PartFeature::FACE));
    ensure!(tread.ghosts == [Some([0., 0.]), Some([1., 2.])]);
    ensure!(tread.patch != at([[1., 2.], [2., 2.]]).patch);
    let riser = at([[1., 1.], [1., 2.]]);
    ensure!((riser.face, riser.ghosts) == (0, [Some([0., 1.]), Some([2., 2.])]));
    let under = at([[2., 0.], [1., 0.]]);
    ensure!(under.ghosts == [Some([2., 1.]), Some([0., 0.])]);
    // One line, one patch.
    ensure!(under.patch == at([[1., 0.], [0., 0.]]).patch);

    // Any layer of solids: every side's ghosts are the far ends of the sides
    // that meet it, which name it back.
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut scattered = Layer::default();
    for cell in (0..12).flat_map(|x| (0..12).map(move |y| [x, y])) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        if state % 5 < 3 {
            scattered.set(cell, STONE);
        }
    }
    let segments = outline(&scattered, faults);
    ensure!(segments.len() > 60);
    for s in &segments {
        // A solid's side goes on.
        let after = s.ghosts[1];
        let next = segments
            .iter()
            .filter(|t| Some(t.ends) == after.map(|a| [s.ends[1], a]));
        let next: Vec<&Segment> = next.collect();
        let named_back = next.len() == 1 && next[0].ghosts[0] == Some(s.ends[0]);
        // The front is on the left: the side turns left of its direction to
        // leave its tile.
        let (d, mid) = (
            [s.ends[1][0] - s.ends[0][0], s.ends[1][1] - s.ends[0][1]],
            [
                (s.ends[0][0] + s.ends[1][0]) / 2.,
                (s.ends[0][1] + s.ends[1][1]) / 2.,
            ],
        );
        let outside = [
            (mid[0] - d[1] * 0.5).floor() as i32,
            (mid[1] + d[0] * 0.5).floor() as i32,
        ];
        if !named_back || scattered.solid_at(outside) {
            eprintln!("not held at {s:?}");
            return false;
        }
    }
    true
}

#[test]
fn an_outline_is_a_chain_each_side_naming_the_one_before_and_after() {
    assert!(chained(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_sides_that_name_no_neighbour_leave_a_stair_unchained() {
    assert!(!chained(&[Fault::OutlineOpen]));
}
