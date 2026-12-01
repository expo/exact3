//! A height grid at a rigid step's boundary: folds and flat runs, heights
//! that reach a tick through their store alone, exact changes from its
//! record, and what each costs.
use exact_game_core::{data, math::Vec3, Entity};
use exact_game_rigid_source::{
    Accepted, Binding, Budget, Cells, Change, Charge, Fault, Faults, Feature, HeightReceipt,
    Heights, Moved, Part, PartFeature, PartGeometry, RigidHeights, RigidSource, Sided, SourceError,
    SourceMotion, Window,
};
use std::cell::Cell;

const OWNER: Entity = Entity {
    index: 5,
    generation: 2,
};

/// Says which condition did not hold, and gives up.
macro_rules! ensure {
    ($held:expr) => {{
        let held: bool = $held;
        if !held {
            eprintln!("not held: {}", stringify!($held));
            return false;
        }
    }};
}

fn ample(faults: &[Fault]) -> Budget {
    Budget::new(1 << 40, 1 << 40).seeded(faults)
}

fn revise(
    heights: &Heights,
    seen: &mut Option<HeightReceipt>,
    budget: &mut Budget,
) -> Result<(bool, Vec<Change>), SourceError> {
    let source = RigidHeights {
        heights,
        binding: Binding {
            collider: OWNER,
            root: None,
            on: 1,
            touches: !0,
            friction: 0.5,
            restitution: 0.,
        },
        motion: SourceMotion::Fixed,
    };
    let mut changes = Vec::new();
    let known = source.revise(seen, budget, &mut |c| changes.push(c))?;
    Ok((known, changes))
}

/// What gives a sample's height.
type Rule = fn(i32, i32) -> f32;

/// A grid's saved heights, read from a rule.
struct Ground {
    heights: Heights,
}

impl Ground {
    fn new(cells: [i32; 2], rule: fn(i32, i32) -> f32) -> Ground {
        Ground::placed(Vec3::ZERO, 1., cells, rule)
    }

    fn placed(origin: Vec3, spacing: f32, cells: [i32; 2], rule: fn(i32, i32) -> f32) -> Ground {
        let heights = Heights::read(origin, spacing, [0, 0], cells, |[x, z]| rule(x, z));
        Ground { heights }
    }

    /// Changes a height: the store records the write.
    fn write(&mut self, sample: [i32; 2], height: f32) {
        assert!(self.heights.set(sample, height));
    }

    fn revise(
        &self,
        seen: &mut Option<HeightReceipt>,
        budget: &mut Budget,
    ) -> Result<(bool, Vec<Change>), SourceError> {
        revise(&self.heights, seen, budget)
    }

    fn accepted(&self, faults: &[Fault]) -> HeightReceipt {
        let mut seen = None;
        self.revise(&mut seen, &mut ample(faults)).unwrap();
        seen.unwrap()
    }
}

fn everything(receipt: &HeightReceipt, faults: &[Fault]) -> Vec<(Part, PartGeometry)> {
    let all = Cells {
        first: [-4, -4],
        last: [300, 300],
    };
    let mut parts = Vec::new();
    receipt
        .list(&[all], &mut ample(faults), &mut |part, g| {
            parts.push((part, g))
        })
        .unwrap();
    parts
}

fn part(receipt: &HeightReceipt, cell: [i32; 2], faults: &[Fault]) -> PartGeometry {
    let found = receipt.part(Part::cell(cell), &mut ample(faults));
    found.unwrap().unwrap()
}

fn exposed(g: &PartGeometry, piece: u8, feature: Feature) -> bool {
    g.feature(piece, feature).unwrap().exposed
}

/// A cell folded down along its diagonal is one part with two patches and no
/// normal at the fold; folded up, the fold keeps one. A ridge between two
/// cells keeps its edge and names the facet beyond it.
fn folds(faults: &[Fault]) -> bool {
    let trough = Ground::new([1, 1], |x, z| if x == z { 0. } else { 1. }).accepted(faults);
    let cell = part(&trough, [0, 0], faults);
    ensure!(cell.pieces() == 2 && cell.sided() == Sided::Front);
    let (first, second) = (cell.patch(0, 0).unwrap(), cell.patch(1, 0).unwrap());
    ensure!(first != second);
    // The diagonal is the first facet's last edge and the second's first.
    let (fold, back) = (
        cell.feature(0, Feature::Edge(2)).unwrap(),
        cell.feature(1, Feature::Edge(0)).unwrap(),
    );
    ensure!(fold == back && fold.ordinal == PartFeature::FACE && !fold.exposed);
    let (over, under) = (cell.across(0, 2).unwrap(), cell.across(1, 0).unwrap());
    ensure!((over.part, over.piece, over.patch) == (Part::cell([0, 0]), 1, second));
    ensure!((under.part, under.piece, under.patch) == (Part::cell([0, 0]), 0, first));
    ensure!((over.edge, under.edge) == (0, 2));
    ensure!(over.ghost == [1., 1., 0.] && under.ghost == [0., 1., 1.]);
    ensure!(cell.vertex(0, 1) == Some([0., 1., 1.]) && cell.vertex(1, 2) == Some([1., 1., 0.]));
    // On the rim every edge is met and nothing lies beyond.
    ensure!((0..2).all(|e| exposed(&cell, 0, Feature::Edge(e)) && cell.across(0, e).is_none()));
    ensure!(cell.outline().next().is_none());

    let peak = Ground::new([1, 1], |x, z| if x == z { 1. } else { 0. }).accepted(faults);
    let cell = part(&peak, [0, 0], faults);
    ensure!(exposed(&cell, 0, Feature::Edge(2)) && exposed(&cell, 1, Feature::Edge(0)));
    ensure!(cell.patch(0, 0) != cell.patch(1, 0));
    // The fold is one edge with one name, from either facet.
    let fold = cell.feature(0, Feature::Edge(2)).unwrap();
    ensure!(cell.feature(1, Feature::Edge(0)) == Some(fold) && fold.ordinal == 0x4800_0000);

    // A ridge along Z at x = 1, three cells long.
    let ridge = Ground::new([2, 3], |x, _| if x == 1 { 1. } else { 0. }).accepted(faults);
    let (west, east) = (part(&ridge, [0, 1], faults), part(&ridge, [1, 1], faults));
    ensure!(exposed(&west, 1, Feature::Edge(1)) && exposed(&east, 0, Feature::Edge(0)));
    let (beyond, back) = (west.across(1, 1).unwrap(), east.across(0, 0).unwrap());
    ensure!((beyond.part, beyond.piece, beyond.ghost) == (Part::cell([1, 1]), 0, [2., 0., 2.]));
    ensure!((back.part, back.piece, back.ghost) == (Part::cell([0, 1]), 1, [0., 0., 1.]));
    ensure!(beyond.patch == east.patch(0, 0).unwrap() && back.patch == west.patch(1, 0).unwrap());
    ensure!(beyond.patch != back.patch);
    // The ridge's own corners keep a normal; the facets' inner diagonals,
    // each within one plane, keep none.
    ensure!(exposed(&west, 1, Feature::Vertex(1)) && exposed(&west, 1, Feature::Vertex(2)));
    ensure!(!exposed(&west, 1, Feature::Edge(0)) && west.patch(0, 0) == west.patch(1, 0));

    // A valley there: two patches meet with no normal between them.
    let valley = Ground::new([2, 3], |x, _| if x == 1 { -1. } else { 0. }).accepted(faults);
    let (west, east) = (part(&valley, [0, 1], faults), part(&valley, [1, 1], faults));
    ensure!(!exposed(&west, 1, Feature::Edge(1)) && !exposed(&east, 0, Feature::Edge(0)));
    ensure!(!exposed(&west, 1, Feature::Vertex(1)) && !exposed(&west, 1, Feature::Vertex(2)));
    ensure!(west.across(1, 1).unwrap().patch != west.patch(1, 0).unwrap());
    true
}

#[test]
fn a_fold_has_two_patches_and_a_ridge_keeps_its_edge_and_names_what_lies_beyond() {
    assert!(folds(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_diagonal_taken_flat_gives_a_trough_one_patch() {
    assert!(!folds(&[Fault::DiagonalFlat]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_edges_met_on_the_rim_alone_cover_a_ridge() {
    assert!(!folds(&[Fault::RimOnly]));
}

/// A patch and a fold are those of the coordinates handed over, not of the
/// cell indices. Where rounding makes one cell wider than the next, equal
/// steps in height are two planes with a ridge between them, and steps that
/// keep to the widths are one plane with nothing between.
fn uneven(faults: &[Fault]) -> bool {
    // From 2^23 at a spacing of 1.5 the lines round to 8,388,608, 8,388,610
    // and 8,388,611: a cell two wide and a cell one wide.
    let across = |heights: fn(i32, i32) -> f32| {
        let ground = Ground::placed(Vec3::new(8_388_608., 0., 0.), 1.5, [2, 3], heights);
        let receipt = ground.accepted(faults);
        (
            part(&receipt, [0, 1], faults),
            part(&receipt, [1, 1], faults),
        )
    };
    let (west, east) = across(|x, _| -x as f32);
    let xs = [west.vertex(1, 0), west.vertex(1, 2), east.vertex(1, 2)].map(|v| v.unwrap()[0]);
    ensure!(xs == [8_388_608., 8_388_610., 8_388_611.]);
    // Slopes of a half and of one: each cell is one plane, and they differ.
    ensure!(west.patch(0, 0) == west.patch(1, 0) && east.patch(0, 0) == east.patch(1, 0));
    ensure!(west.patch(1, 0) != east.patch(0, 0));
    ensure!(west.across(1, 1).unwrap().patch == east.patch(0, 0).unwrap());
    // The edge between them is a ridge, met from both sides, with its ends.
    ensure!(exposed(&west, 1, Feature::Edge(1)) && exposed(&east, 0, Feature::Edge(0)));
    ensure!(exposed(&west, 1, Feature::Vertex(1)) && exposed(&west, 1, Feature::Vertex(2)));
    ensure!(exposed(&east, 0, Feature::Vertex(0)) && exposed(&east, 0, Feature::Vertex(1)));
    // Falling two and then one, the surface is one plane over both cells.
    let (west, east) = across(|x, _| [0., -2., -3.][x as usize]);
    ensure!(west.patch(1, 0) == east.patch(0, 0) && west.patch(0, 0) == east.patch(1, 0));
    ensure!(!exposed(&west, 1, Feature::Edge(1)) && !exposed(&east, 0, Feature::Edge(0)));
    ensure!(!exposed(&west, 1, Feature::Vertex(1)) && !exposed(&east, 0, Feature::Vertex(0)));
    // Rising four and then three is steeper over the narrow cell: a valley,
    // though the steps alone would read as a ridge.
    let (west, east) = across(|x, _| [0., 4., 7.][x as usize]);
    ensure!(west.patch(1, 0) != east.patch(0, 0));
    ensure!(!exposed(&west, 1, Feature::Edge(1)) && !exposed(&east, 0, Feature::Edge(0)));
    true
}

#[test]
fn a_patch_and_a_fold_are_those_of_the_coordinates_handed_over() {
    assert!(uneven(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_planes_read_from_the_cell_indices_hide_a_ridge_between_uneven_cells() {
    assert!(!uneven(&[Fault::IndexPlanes]));
}

/// Cells that continue one another flat are one patch, whichever cell and
/// facet it is read from, with no edge or corner between them met.
fn flat_run(faults: &[Fault]) -> bool {
    let rules: [fn(i32, i32) -> f32; 2] =
        [|_, _| 2.5, |x, z| 0.25 * x as f32 - 1.5 * z as f32 + 3.];
    for rule in rules {
        let mut ground = Ground::new([4, 4], rule);
        let mut seen = Some(ground.accepted(faults));
        let parts = everything(seen.as_ref().unwrap(), faults);
        ensure!(parts.len() == 16);
        let patch = parts[0].1.patch(0, 0).unwrap();
        for (at, g) in &parts {
            ensure!((0..2).all(|piece| g.patch(piece, 0) == Some(patch)));
            let [i, j] = at.as_cell();
            for (piece, edge, rim) in [
                (0, 0, i == 0),
                (0, 1, j == 3),
                (1, 1, i == 3),
                (1, 2, j == 0),
            ] {
                ensure!(exposed(g, piece, Feature::Edge(edge)) == rim);
                ensure!(g.across(piece, edge).map(|a| a.patch) == (!rim).then_some(patch));
            }
            ensure!(!exposed(g, 0, Feature::Edge(2)) && exposed(g, 0, Feature::Face(0)));
            // The corner c is inside the grid unless the cell is on its far rim.
            ensure!(exposed(g, 0, Feature::Vertex(2)) == (i == 3 || j == 3));
        }
        // One sample lifted: the facets that hold it leave the patch, and
        // the rest keep it.
        ground.write([2, 2], 9.);
        ground.revise(&mut seen, &mut ample(faults)).unwrap();
        let lifted = everything(seen.as_ref().unwrap(), faults);
        let kept = |g: &PartGeometry| (0..2).filter(|p| g.patch(*p, 0) == Some(patch)).count();
        ensure!(lifted.iter().map(|p| kept(&p.1)).sum::<usize>() == 32 - 6);
    }
    true
}

#[test]
fn cells_that_run_on_flat_are_one_patch_with_nothing_between_them_met() {
    assert!(flat_run(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_patch_for_each_cell_parts_a_flat_run() {
    assert!(!flat_run(&[Fault::PatchPerCell]));
}

/// Heights reach a tick through their store alone. A game's function is read
/// once, when the store is made, and what it gives afterwards changes nothing
/// a step reads. A height changes by a write to the store, which records
/// it: a receipt already held stays as it was accepted, through a load too,
/// and its revision reports every write.
fn through_the_store(faults: &[Fault]) -> bool {
    let (lifted, reads) = (Cell::new(false), Cell::new(0u64));
    let rule = |[x, z]: [i32; 2]| {
        reads.set(reads.get() + 1);
        match lifted.get() && [x, z] == [6, 6] {
            true => 40.,
            false => (x * 3 + z) as f32 * 0.125,
        }
    };
    let mut heights = Heights::read(Vec3::ZERO, 1., [0, 0], [8, 8], rule);
    ensure!(reads.get() == 81 && heights.version() == 0);
    let mut seen = None;
    ensure!(revise(&heights, &mut seen, &mut ample(faults)) == Ok((false, Vec::new())));
    let first = everything(seen.as_ref().unwrap(), faults);
    // The function now gives another height at [6, 6]. No call reads it:
    // the store, the receipt and a revision are as they were.
    lifted.set(true);
    ensure!(revise(&heights, &mut seen, &mut ample(faults)) == Ok((true, Vec::new())));
    ensure!(everything(seen.as_ref().unwrap(), faults) == first);
    ensure!(reads.get() == 81 && heights.height([6, 6]) == Some(3.));
    // Two heights change, each by a write the store records.
    let seeded = Faults::of(faults);
    ensure!(heights.set_with([4, 4], 1., seeded) && heights.set_with([6, 6], 40., seeded));
    ensure!((heights.version(), heights.pending()) == (2, 2));
    ensure!(!heights.set([9, 0], 1.) && heights.height([9, 0]).is_none());
    ensure!(heights.set([4, 4], 1.) && heights.version() == 2);
    // The receipt held is as it was accepted, and so is its saved copy.
    ensure!(everything(seen.as_ref().unwrap(), faults) == first);
    let reopened: HeightReceipt = data::decode(&data::encode(seen.as_ref().unwrap())).unwrap();
    ensure!(everything(&reopened, faults) == first);
    // Revised, live or loaded, it reports both writes and holds both.
    let loaded: Heights = data::decode(&data::encode(&heights)).unwrap();
    ensure!(loaded == heights);
    for (store, receipt) in [(&loaded, reopened), (&heights, seen.unwrap())] {
        let mut seen = Some(receipt);
        let (known, changes) = match revise(store, &mut seen, &mut ample(faults)) {
            Ok(revised) => revised,
            Err(refusal) => {
                eprintln!("not held: {refusal}");
                return false;
            }
        };
        let named: Vec<[i32; 2]> = changes.iter().map(|c| c.part.as_cell()).collect();
        ensure!(known && named.contains(&[4, 4]) && named.contains(&[6, 6]));
        let receipt = seen.as_ref().unwrap();
        ensure!(part(receipt, [4, 4], faults).vertex(0, 0) == Some([4., 1., 4.]));
        ensure!(part(receipt, [6, 6], faults).vertex(0, 0) == Some([6., 40., 6.]));
        ensure!(revise(store, &mut seen, &mut ample(faults)) == Ok((true, Vec::new())));
    }
    true
}

#[test]
fn heights_reach_a_tick_through_their_store_alone_and_every_write_is_reported() {
    assert!(through_the_store(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_height_changed_with_no_write_recorded_is_refused() {
    assert!(!through_the_store(&[Fault::Unjournaled]));
}

/// Within a patch a face is one feature, wherever on the patch it is read:
/// across a cell's diagonal and from cell to cell. A feature that keeps no
/// normal is met as the face is and has its ordinal. One that keeps a normal
/// has a name: the same from each part that holds it, and no other's.
fn names(faults: &[Fault]) -> bool {
    // A roof: a ridge along Z at x = 2, five cells long, with a flat side.
    let roof = Ground::new([4, 5], |x, _| -((x - 2).max(0) as f32)).accepted(faults);
    let parts = everything(&roof, faults);
    let face = |g: &PartGeometry, piece| g.feature(piece, Feature::Face(0)).unwrap().ordinal;
    let one = PartFeature::FACE;
    ensure!(parts
        .iter()
        .all(|p| face(&p.1, 0) == one && face(&p.1, 1) == one));
    let mut named: Vec<(u32, Vec<[u32; 3]>)> = Vec::new();
    for (_, g) in &parts {
        for piece in 0..2 {
            let v = |n: u8| g.vertex(piece, n % 3).unwrap().map(f32::to_bits);
            for n in 0..3 {
                let corner = g.feature(piece, Feature::Vertex(n)).unwrap();
                let edge = g.feature(piece, Feature::Edge(n)).unwrap();
                let mut ends = vec![v(n), v(n + 1)];
                ends.sort_unstable();
                for (feature, at) in [(corner, vec![v(n)]), (edge, ends)] {
                    ensure!(feature.exposed || feature.ordinal == one);
                    if feature.exposed {
                        named.push((feature.ordinal, at));
                    }
                }
            }
        }
    }
    named.sort_unstable();
    named.dedup();
    // The rim's 18 edges and 18 samples, and the ridge's 5 and 4 inside it.
    ensure!(named.len() == 45 && named.iter().all(|n| n.0 != one));
    ensure!(named.windows(2).all(|w| w[0].0 != w[1].0));
    let mut places: Vec<&Vec<[u32; 3]>> = named.iter().map(|n| &n.1).collect();
    places.sort_unstable();
    ensure!(places.windows(2).all(|w| w[0] != w[1]));
    true
}

#[test]
fn a_face_is_one_feature_a_patch_and_a_feature_that_keeps_a_normal_has_its_own_name() {
    assert!(names(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_features_named_within_their_cell_alone_share_names_along_a_ridge() {
    assert!(!names(&[Fault::NamesByPart]));
}

/// The face over an edge names the edge by its own index: read back over
/// that edge it gives the first facet and its edge, the same two vertices
/// the other way round, and the same feature.
fn across_and_back(faults: &[Fault]) -> bool {
    let rough = |x: i32, z: i32| ((x * 37 + z * 17).rem_euclid(11) / 4) as f32 * 0.25;
    let receipt = Ground::new([5, 4], rough).accepted(faults);
    let mut inner = 0;
    for (at, g) in everything(&receipt, faults) {
        for (piece, edge) in (0..2u8).flat_map(|p| (0..3u8).map(move |e| (p, e))) {
            let Some(over) = g.across(piece, edge) else {
                continue;
            };
            let far = part(&receipt, over.part.as_cell(), faults);
            let back = far.across(over.piece, over.edge);
            ensure!(back.map(|b| (b.part, b.piece, b.edge)) == Some((at, piece, edge)));
            ensure!(far.vertex(over.piece, over.edge) == g.vertex(piece, (edge + 1) % 3));
            ensure!(far.vertex(over.piece, (over.edge + 1) % 3) == g.vertex(piece, edge));
            let (here, there) = (Feature::Edge(edge), Feature::Edge(over.edge));
            ensure!(far.feature(over.piece, there) == g.feature(piece, here));
            ensure!(back.map(|b| b.ghost) == g.vertex(piece, (edge + 2) % 3));
            inner += 1;
        }
    }
    // Each cell's diagonal twice, and each inner side of the grid twice.
    ensure!(inner == 2 * 20 + 2 * (4 * 4 + 5 * 3));
    true
}

#[test]
fn the_face_over_an_edge_names_the_edge_and_leads_back_over_it() {
    assert!(across_and_back(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_adjoining_face_given_the_near_edges_index_does_not_lead_back() {
    assert!(!across_and_back(&[Fault::AcrossNear]));
}

/// One sample written reports exactly the cells whose geometry it changed,
/// each with what it was and is; the same after a load; and once.
fn sample_written(faults: &[Fault]) -> bool {
    let mut ground = Ground::new([8, 8], |_, _| 0.);
    let receipt = ground.accepted(faults);
    let before = everything(&receipt, faults);
    ground.write([4, 4], 1.);
    let kept: HeightReceipt = data::decode(&data::encode(&receipt)).unwrap();
    for receipt in [receipt, kept] {
        let (mut seen, mut budget) = (Some(receipt), ample(faults));
        let (known, changes) = ground.revise(&mut seen, &mut budget).unwrap();
        ensure!(known && budget.used(Charge::Visits) == 15);
        let after = everything(seen.as_ref().unwrap(), faults);
        // The report is the difference of the two listings, no more or less.
        let differing = before.iter().zip(&after).filter(|(a, b)| a != b);
        let differing: Vec<Change> = differing
            .map(|(a, b)| Change {
                part: a.0,
                old: Some(a.1.clone()),
                new: Some(b.1.clone()),
            })
            .collect();
        ensure!(changes == differing);
        let named: Vec<[i32; 2]> = changes.iter().map(|c| c.part.as_cell()).collect();
        ensure!(named.len() == 14 && named.contains(&[2, 2]) && named.contains(&[5, 5]));
        ensure!(!named.contains(&[2, 5]) && !named.contains(&[5, 2]));
        // A cell that holds the sample moves; one beside it folds.
        let held = changes
            .iter()
            .find(|c| c.part == Part::cell([3, 3]))
            .unwrap();
        ensure!(held.old.as_ref().unwrap().bounds().max.y == 0.);
        ensure!(held.new.as_ref().unwrap().bounds().max == Vec3::new(4., 1., 4.));
        let beside = changes
            .iter()
            .find(|c| c.part == Part::cell([2, 3]))
            .unwrap();
        let (old, new) = (beside.old.as_ref().unwrap(), beside.new.as_ref().unwrap());
        ensure!(old.bounds() == new.bounds() && old.across(1, 1) != new.across(1, 1));
        ensure!(ground.revise(&mut seen, &mut ample(faults)) == Ok((true, Vec::new())));
    }
    true
}

#[test]
fn a_sample_written_reports_the_cells_it_changed_and_no_other_also_after_a_load() {
    assert!(sample_written(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_sample_that_reaches_the_cells_that_hold_it_misses_the_folds_beside_them() {
    assert!(!sample_written(&[Fault::FourCells]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_receipt_not_advanced_reports_the_sample_again() {
    assert!(!sample_written(&[Fault::ReceiptStale]));
}

/// A store that does not lead from a receipt, though its version says it
/// could, is refused in every build and the receipt stays: the store of
/// another run of the same length, a store read again, and a record trimmed
/// past the receipt.
fn another_history(faults: &[Fault]) -> bool {
    let refusal = Err(SourceError::Provenance { owner: OWNER });
    let mut first = Ground::new([8, 8], |_, _| 0.);
    let start = first.accepted(&[]);
    // Two runs from one save, a write each.
    let mut second = Ground {
        heights: data::decode(&data::encode(&first.heights)).unwrap(),
    };
    first.write([4, 4], 1.);
    second.write([6, 6], 1.);
    let mut seen = Some(start.clone());
    ensure!(first
        .revise(&mut seen, &mut ample(&[]))
        .is_ok_and(|r| r.1.len() == 14));
    let kept = seen.clone();
    ensure!(second.revise(&mut seen, &mut ample(faults)) == refusal && seen == kept);
    // The heights read again into a new store, which counts no write.
    let again = Ground::new([8, 8], |x, z| if [x, z] == [2, 2] { 5. } else { 0. });
    let mut seen = Some(start.clone());
    ensure!(again.revise(&mut seen, &mut ample(faults)) == refusal);
    ensure!(seen.as_ref() == Some(&start));
    ensure!(again.revise(&mut None, &mut ample(faults)) == Ok((false, Vec::new())));
    // Trimmed past a receipt, the record no longer leads from it.
    first.heights.settle(kept.as_ref().unwrap());
    ensure!(first.heights.pending() == 0);
    let mut seen = Some(start.clone());
    ensure!(first.revise(&mut seen, &mut ample(faults)) == refusal);
    ensure!(seen.as_ref() == Some(&start));
    let mut seen = kept;
    ensure!(first.revise(&mut seen, &mut ample(faults)) == Ok((true, Vec::new())));
    true
}

#[test]
fn a_store_of_another_history_is_refused_whatever_its_version() {
    assert!(another_history(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_store_of_another_history_followed_without_proof_loses_what_differs() {
    assert!(!another_history(&[Fault::UnprovenAccepted]));
}

/// A height that is not finite is refused by the cell that holds it, on a
/// first receipt and on a revision, before anything changes.
fn not_finite(faults: &[Fault]) -> bool {
    let bad = Ground::new([4, 4], |x, z| if [x, z] == [4, 2] { f32::NAN } else { 0. });
    let (mut seen, mut budget) = (None, ample(faults));
    let part = Part::cell([3, 2]);
    let refusal = SourceError::Unrepresentable { owner: OWNER, part };
    ensure!(bad.revise(&mut seen, &mut budget) == Err(refusal));
    ensure!(seen.is_none() && budget == ample(faults));

    let mut ground = Ground::new([4, 4], |_, _| 0.);
    let mut seen = Some(ground.accepted(&[]));
    let entry = seen.clone();
    ground.write([1, 1], 2.);
    ground.write([2, 2], f32::INFINITY);
    let part = Part::cell([2, 2]);
    let refusal = SourceError::Unrepresentable { owner: OWNER, part };
    ensure!(ground.revise(&mut seen, &mut budget) == Err(refusal));
    ensure!(seen == entry && budget == ample(faults));
    // Corrected, the revision is what a clean one would have been.
    ground.write([2, 2], 0.);
    let (_, repaired) = ground.revise(&mut seen, &mut budget).unwrap();
    let mut clean = Ground::new([4, 4], |_, _| 0.);
    let mut other = Some(clean.accepted(&[]));
    clean.write([1, 1], 2.);
    let (_, changes) = clean.revise(&mut other, &mut ample(&[])).unwrap();
    ensure!(repaired == changes);
    ensure!(everything(seen.as_ref().unwrap(), &[]) == everything(other.as_ref().unwrap(), &[]));
    ensure!(part.as_cell() == [2, 2]);
    true
}

#[test]
fn a_height_that_is_not_finite_is_refused_before_anything_changes() {
    assert!(not_finite(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_height_that_is_not_finite_taken_as_level_is_accepted() {
    assert!(!not_finite(&[Fault::NonFiniteLevel]));
}

/// A receipt's extent holds every part it lists: the grid's own first and
/// last lines, and the least and the greatest height. It is exact when the
/// receipt is taken whole; a height written grows it and none shrinks it;
/// it is saved with the receipt.
fn extent(faults: &[Fault]) -> bool {
    let holds = |receipt: &HeightReceipt| {
        let extent = receipt.extent().unwrap();
        everything(receipt, &[]).iter().all(|(_, g)| {
            let (lo, hi) = (g.bounds().min - extent.min, extent.max - g.bounds().max);
            [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z]
                .iter()
                .all(|d| *d >= 0.)
        })
    };
    let origin = Vec3::new(0.3, 7., -0.2);
    let mut ground = Ground::placed(origin, 0.1, [8, 8], |x, z| (x - z) as f32 * 0.3);
    let mut seen = Some(ground.accepted(faults));
    let whole = seen.as_ref().unwrap().extent().unwrap();
    let (least, greatest) = (part(&seen.clone().unwrap(), [0, 0], &[]), [7, 7]);
    let greatest = part(&seen.clone().unwrap(), greatest, &[]);
    ensure!(Some([whole.min.x, whole.min.z]) == least.vertex(0, 0).map(|v| [v[0], v[2]]));
    ensure!(Some([whole.max.x, whole.max.z]) == greatest.vertex(0, 2).map(|v| [v[0], v[2]]));
    ensure!((whole.min.y, whole.max.y) == (-8. * 0.3, 8. * 0.3) && holds(seen.as_ref().unwrap()));
    // A height written above the rest grows it, in the revision that
    // reports the write; written back, it stays.
    ground.write([4, 4], 9.);
    ensure!(ground.revise(&mut seen, &mut ample(faults)).is_ok());
    let raised = seen.as_ref().unwrap().extent().unwrap();
    ensure!((raised.min, raised.max.y) == (whole.min, 9.) && holds(seen.as_ref().unwrap()));
    ground.write([4, 4], -11.);
    ground.write([4, 4], 0.);
    ensure!(ground.revise(&mut seen, &mut ample(faults)).is_ok());
    let kept = seen.as_ref().unwrap().extent().unwrap();
    ensure!((kept.min.y, kept.max.y) == (-8. * 0.3, 9.) && holds(seen.as_ref().unwrap()));
    // Taken whole it is exact again; it is saved.
    ensure!(ground.accepted(faults).extent() == Some(whole));
    let reopened: HeightReceipt = data::decode(&data::encode(seen.as_ref().unwrap())).unwrap();
    ensure!(reopened.extent() == Some(kept));
    // A grid with no cell has none.
    let empty = Ground::new([0, 4], |_, _| 0.);
    ensure!(empty.accepted(faults).extent().is_none());
    true
}

#[test]
fn an_extent_holds_every_part_listed_and_a_height_written_grows_it() {
    assert!(extent(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_extent_an_edit_leaves_as_it_was_misses_the_height_written() {
    assert!(!extent(&[Fault::ExtentStale]));
}

/// The retained charge is in bytes: what the receipt accepted is when it is
/// saved, and 8 for each write the store still holds. A store no step
/// settles is charged more each tick, until a tick is refused for it;
/// settled, the same tick is taken.
fn retained(faults: &[Fault]) -> bool {
    for side in [8u64, 64] {
        let mut ground = Ground::new([side as i32, side as i32], |x, z| (x - z) as f32);
        let (mut seen, mut budget) = (None, ample(faults));
        ensure!(ground.revise(&mut seen, &mut budget).is_ok());
        let saved = data::encode(seen.as_ref().unwrap()).len() as u64;
        ensure!(budget.used(Charge::Retained) == saved);
        ensure!(saved == 68 + 12 * (side + 1).pow(2));
        let store = data::encode(&ground.heights).len() as u64;
        for writes in 1..=3u64 {
            ground.write([writes as i32, 2], 40.);
            let mut budget = ample(faults);
            ensure!(ground.revise(&mut seen, &mut budget).is_ok());
            ensure!(data::encode(seen.as_ref().unwrap()).len() as u64 == saved);
            ensure!(data::encode(&ground.heights).len() as u64 == store + 8 * writes);
            ensure!(budget.used(Charge::Retained) == saved + 8 * writes);
        }
        // A tick that holds the receipt and two writes is refused the third.
        let limit = saved + 16;
        let refusal = SourceError::Capacity {
            owner: OWNER,
            charge: Charge::Retained,
            limit,
            needed: limit + 8,
            available: limit,
        };
        let (kept, mut tight) = (seen.clone(), Budget::new(1 << 40, limit).seeded(faults));
        ensure!(ground.revise(&mut seen, &mut tight) == Err(refusal) && seen == kept);
        ground.heights.settle(seen.as_ref().unwrap());
        ensure!(ground.revise(&mut seen, &mut tight) == Ok((true, Vec::new())));
        ensure!(tight.used(Charge::Retained) == saved);
    }
    true
}

#[test]
fn the_retained_charge_is_the_saved_bytes_and_an_unsettled_store_adds_to_it() {
    assert!(retained(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_retained_charge_that_counts_rows_is_not_the_saved_size() {
    assert!(!retained(&[Fault::RetainedRows]));
}

/// One sample written reports at most fourteen parts, the cells that read
/// it, and they are every part that differs. It says how far each reaches:
/// the cells the sample is a corner of changed shape, and the rest changed
/// in what they say of their neighbours alone.
fn reach(faults: &[Fault]) -> bool {
    let corners = |[x, z]: [i32; 2]| {
        let cells = (x - 1..=x).flat_map(move |i| (z - 1..=z).map(move |j| [i, j]));
        cells.filter(|c| c.iter().all(|v| (0..9).contains(v)))
    };
    // Every part of the grid, read from a receipt.
    let whole = |receipt: &HeightReceipt| {
        let (mut parts, all) = (Vec::new(), [[0, 0], [8, 8]]);
        let all = Cells {
            first: all[0],
            last: all[1],
        };
        let listed = receipt.list(&[all], &mut ample(faults), &mut |part, g| {
            parts.push((part, g))
        });
        listed.map(|_| parts).unwrap()
    };
    let rules: [(Rule, usize); 2] = [
        (|_, _| 0., 14),
        (
            |x, z| ((x * 37 + z * 17).rem_euclid(11) / 4) as f32 * 0.25,
            11,
        ),
    ];
    for (rule, reported) in rules {
        let mut ground = Ground::new([9, 9], rule);
        let mut seen = Some(ground.accepted(faults));
        ground.write([4, 4], 7.);
        let (_, changes) = ground.revise(&mut seen, &mut ample(faults)).unwrap();
        ensure!(changes.len() == reported);
        // Sample after sample, anywhere on the grid.
        let mut state = 11u32;
        for _ in 0..40 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let sample = [(state >> 8) as i32 % 10, (state >> 16) as i32 % 10];
            let before = whole(seen.as_ref().unwrap());
            ground.write(sample, (state >> 24) as f32 * 0.125 + 0.0625);
            let (_, changes) = ground.revise(&mut seen, &mut ample(faults)).unwrap();
            let after = whole(seen.as_ref().unwrap());
            let differ = before.iter().zip(&after).filter(|(old, new)| old != new);
            let differ: Vec<Part> = differ.map(|(old, _)| old.0).collect();
            ensure!(changes.iter().map(|c| c.part).collect::<Vec<_>>() == differ);
            ensure!(changes.len() <= 14);
            let shaped = changes.iter().filter(|c| c.moved() == Moved::Shape);
            let shaped: Vec<[i32; 2]> = shaped.map(|c| c.part.as_cell()).collect();
            ensure!(shaped == corners(sample).collect::<Vec<_>>());
            ensure!(changes.iter().all(|c| c.moved() != Moved::Faces));
        }
    }
    true
}

#[test]
fn a_sample_reports_the_cells_that_read_it_and_those_it_is_a_corner_of_changed_shape() {
    assert!(reach(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_cell_marked_as_changed_in_adjacency_whatever_moved_is_seen() {
    assert!(!reach(&[Fault::MovedNothing]));
}

/// A first receipt the tick cannot hold is refused whole, naming the charge
/// it lacks; one it can hold is charged its samples, each once.
fn first_over(faults: &[Fault]) -> bool {
    let ground = Ground::new([16, 16], |x, z| (x + z) as f32);
    let refused_whole = |budget: Budget, charge: Charge, needed: u64| {
        let (mut seen, mut spent) = (None, budget);
        let capacity = SourceError::Capacity {
            owner: OWNER,
            charge,
            limit: needed - 1,
            needed,
            available: needed - 1,
        };
        ground.revise(&mut seen, &mut spent) == Err(capacity) && seen.is_none() && spent == budget
    };
    let budget = |visits, retained| Budget::new(visits, retained).seeded(faults);
    ensure!(refused_whole(budget(1 << 20, 3535), Charge::Retained, 3536));
    ensure!(refused_whole(budget(288, 1 << 20), Charge::Visits, 289));
    ensure!(ground.heights.pending() == 0);
    let (mut seen, mut budget) = (None, budget(289, 3536));
    ensure!(ground.revise(&mut seen, &mut budget) == Ok((false, Vec::new())));
    ensure!((budget.used(Charge::Visits), budget.used(Charge::Retained)) == (289, 3536));
    ensure!(seen.unwrap().owner() == OWNER);
    true
}

#[test]
fn a_first_receipt_over_the_budget_is_refused_whole() {
    assert!(first_over(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_first_receipt_refused_with_its_charge_kept_is_seen() {
    assert!(!first_over(&[Fault::RefusalMutates]));
}

/// A listing the tick does not hold is refused before a part is delivered.
fn short_listing(faults: &[Fault]) -> bool {
    let receipt = Ground::new([4, 4], |_, _| 0.).accepted(&[]);
    let all = Cells {
        first: [0, 0],
        last: [3, 3],
    };
    let (mut budget, mut delivered) = (Budget::new(15, 0).seeded(faults), 0);
    let refused = receipt.list(&[all], &mut budget, &mut |_, _| delivered += 1);
    let capacity = SourceError::Capacity {
        owner: OWNER,
        charge: Charge::Visits,
        limit: 15,
        needed: 16,
        available: 15,
    };
    ensure!(refused == Err(capacity) && delivered == 0);
    ensure!(budget.used(Charge::Visits) == 0);
    let [low, high] = all.halves().unwrap();
    let listed = receipt.list(&[low], &mut budget, &mut |_, _| delivered += 1);
    ensure!(listed.is_ok() && delivered == 8);
    let refused = receipt.list(&[high], &mut budget, &mut |_, _| delivered += 1);
    ensure!(refused.is_err() && delivered == 8);
    true
}

#[test]
fn a_listing_the_tick_does_not_hold_delivers_no_part() {
    assert!(short_listing(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_listing_that_delivers_before_it_is_charged_hands_over_parts_it_refuses() {
    assert!(!short_listing(&[Fault::DeliverThenFail]));
}

/// A strip binary32 cannot tell the columns of is refused by name, with
/// nothing kept: no window is small enough to list it.
fn far_strip(faults: &[Fault]) -> Option<SourceError> {
    let origin = Vec3::new(1_073_741_824., 0., 0.);
    let ground = Ground::placed(origin, 1. / 1024., [131_072, 1], |_, _| 0.);
    let (mut seen, mut budget) = (None, ample(faults));
    let refused = ground.revise(&mut seen, &mut budget).err();
    assert!(refused.is_none() || (seen.is_none() && budget == ample(faults)));
    refused
}

#[test]
fn a_strip_binary32_cannot_tell_the_columns_of_is_refused_by_name() {
    let part = Part::cell([0, 0]);
    let refusal = SourceError::Unrepresentable { owner: OWNER, part };
    assert_eq!(far_strip(&[]), Some(refusal));
    assert!(refusal
        .to_string()
        .contains("rebase or repartition the grid"));
    // The same strip nearer its origin is taken.
    let near = Ground::placed(Vec3::ZERO, 1. / 1024., [1024, 1], |_, _| 0.);
    assert_eq!(everything(&near.accepted(&[]), &[]).len(), 301);
    // A grid that is not finite, positive and ordered is refused as one.
    for (spacing, cells) in [(0., [4, 4]), (f32::NAN, [4, 4]), (1., [-1, 4])] {
        let bad = Ground::placed(Vec3::ZERO, spacing, cells, |_, _| 0.);
        assert_eq!(
            bad.revise(&mut None, &mut ample(&[])),
            Err(SourceError::Grid { owner: OWNER })
        );
    }
    // A grid with no cell has no sample and no part.
    let reads = Cell::new(0);
    let empty = Heights::read(Vec3::ZERO, 1., [0, 0], [0, 4], |_| {
        reads.set(reads.get() + 1);
        0.
    });
    let mut seen = None;
    assert_eq!(
        revise(&empty, &mut seen, &mut ample(&[])),
        Ok((false, Vec::new()))
    );
    assert_eq!(everything(seen.as_ref().unwrap(), &[]), []);
    assert_eq!(reads.get(), 0);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_collapsed_strip_admitted_is_listed_with_columns_at_one_number() {
    assert_eq!(far_strip(&[Fault::CollapseAdmitted]), None);
}

/// A part reads no grid line and no sample outside its grid: an edge on the
/// rim names nothing beyond, and every point named across an edge is a
/// vertex of the part named with it, off the edge. So a grid is held where
/// its own lines are finite and apart, whatever the next line would be.
fn rim(origin: f32, spacing: f32) -> bool {
    let origin = Vec3::new(origin, 0., 0.);
    let ground = Ground::placed(origin, spacing, [3, 3], |x, z| (x * 2 - z) as f32);
    let receipt = ground.accepted(&[]);
    let parts = everything(&receipt, &[]);
    ensure!(parts.len() == 9);
    for (at, g) in &parts {
        let [i, j] = at.as_cell();
        let on_rim = [
            (0, 0, i == 0),
            (0, 1, j == 2),
            (1, 1, i == 2),
            (1, 2, j == 0),
        ];
        for (piece, edge, rim) in on_rim {
            ensure!(g.across(piece, edge).is_none() == rim);
        }
        for (piece, edge) in (0..2).flat_map(|p| (0..3).map(move |e| (p, e))) {
            let Some(over) = g.across(piece, edge) else {
                continue;
            };
            let ends = [edge, (edge + 1) % 3].map(|v| g.vertex(piece, v).unwrap());
            let far = part(&receipt, over.part.as_cell(), &[]);
            let named = (0..3).filter_map(|v| far.vertex(over.piece, v));
            ensure!(named.clone().any(|v| v == over.ghost) && !ends.contains(&over.ghost));
            ensure!(ends.iter().all(|end| named.clone().any(|v| v == *end)));
        }
    }
    true
}

#[test]
fn a_part_names_no_point_outside_its_grid() {
    // The last line is 2^24, and the next would round onto it.
    assert!(rim(16_777_213., 1.));
    // The last line is the largest binary32 number, and the next is not finite.
    assert!(rim(f32::MAX - 3. * 2f32.powi(104), 2f32.powi(104)));
    // One line further out, the grid's own last line is not finite: refused
    // by the cell that would hold it, before anything is kept.
    let origin = Vec3::new(f32::MAX - 2. * 2f32.powi(104), 0., 0.);
    let ground = Ground::placed(origin, 2f32.powi(104), [3, 3], |_, _| 0.);
    let part = Part::cell([2, 0]);
    let (mut seen, mut budget) = (None, ample(&[]));
    assert_eq!(
        ground.revise(&mut seen, &mut budget),
        Err(SourceError::Unrepresentable { owner: OWNER, part })
    );
    assert!(seen.is_none() && budget == ample(&[]));
}

/// A window takes the cells whose rounded columns it reaches, faces closed,
/// and every coordinate is the grid's own binary64 number rounded once.
fn rounded(faults: &[Fault]) -> bool {
    let origin = Vec3::new(0.3, 7., -0.2);
    let ground = Ground::placed(origin, 0.1, [8, 8], |x, z| (x - z) as f32 * 0.3);
    let receipt = ground.accepted(faults);
    let parts = everything(&receipt, faults);
    let line = |origin: f32, i: i32| (f64::from(i) * f64::from(0.1f32) + f64::from(origin)) as f32;
    for (at, g) in &parts {
        let [i, j] = at.as_cell();
        let a = g.vertex(0, 0).unwrap();
        ensure!(a == [line(0.3, i), (i - j) as f32 * 0.3, line(-0.2, j)]);
        ensure!(g.vertex(1, 1).unwrap()[0] == line(0.3, i + 1));
    }
    // Every window whose faces lie on, just under and just over grid lines.
    let near = |v: f32| {
        [
            f32::from_bits(v.to_bits() - 1),
            v,
            f32::from_bits(v.to_bits() + 1),
        ]
    };
    let xs: Vec<f32> = (0..=8).flat_map(|i| near(line(0.3, i))).collect();
    for (lo, hi) in xs.iter().flat_map(|lo| xs.iter().map(move |hi| (*lo, *hi))) {
        if lo > hi {
            continue;
        }
        let window = Window {
            min: Vec3::new(lo, -50., 0.25),
            max: Vec3::new(hi, 50., 0.25),
        };
        let reached = |g: &PartGeometry| {
            g.bounds().min.x <= hi
                && g.bounds().max.x >= lo
                && g.bounds().min.z <= 0.25
                && g.bounds().max.z >= 0.25
        };
        let want: Vec<Part> = parts
            .iter()
            .filter(|p| reached(&p.1))
            .map(|p| p.0)
            .collect();
        let mut got = Vec::new();
        let range = receipt.cells(window).unwrap();
        receipt
            .list(&[range], &mut ample(faults), &mut |part, _| got.push(part))
            .unwrap();
        ensure!(got == want);
        ensure!(range.count() == want.len() as u128);
    }
    true
}

#[test]
fn a_window_takes_the_columns_it_reaches_and_coordinates_are_rounded_once() {
    assert!(rounded(&[]));
    let receipt = Ground::new([8, 8], |_, _| 0.).accepted(&[]);
    let outside = Window {
        min: Vec3::new(8.5, 0., 0.),
        max: Vec3::new(9., 0., 1.),
    };
    assert_eq!(receipt.cells(outside), Ok(Cells::EMPTY));
    let unordered = Window {
        min: Vec3::new(1., 0., 0.),
        max: Vec3::new(0., 0., 1.),
    };
    assert_eq!(
        receipt.cells(unordered),
        Err(SourceError::Window { owner: OWNER })
    );
    assert_eq!(
        receipt.planar(),
        Err(SourceError::PlanarSection { owner: OWNER })
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_coordinate_cut_toward_zero_is_not_the_grids_rounded_once() {
    assert!(!rounded(&[Fault::Truncated]));
}

/// What one sample written costs: the visits charged and the changes
/// reported.
fn one_sample(cells: i32, faults: &[Fault]) -> [u64; 2] {
    let mut ground = Ground::new([cells, cells], |_, _| 0.);
    let mut seen = Some(ground.accepted(&[]));
    ground.write([cells / 2, cells / 2], 1.);
    let mut budget = ample(faults);
    let (_, changes) = ground.revise(&mut seen, &mut budget).unwrap();
    [budget.used(Charge::Visits), changes.len() as u64]
}

#[test]
fn one_sample_written_costs_the_same_in_a_grid_sixty_four_times_larger() {
    assert_eq!(one_sample(32, &[]), [15, 14], "1,024 cells");
    assert_eq!(one_sample(256, &[]), [15, 14], "65,536 cells");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_revision_that_compares_the_grid_costs_with_its_size() {
    let rescan = [Fault::RescanOnRevise];
    // 121 cells and 1,024: more than eightfold apart.
    let (small, large) = (one_sample(11, &rescan), one_sample(32, &rescan));
    assert_eq!((small[0], large[0]), (15 + 12 * 12, 15 + 33 * 33));
}

/// A grid whose origin, spacing or extent differs is another source: its
/// receipt is taken whole and the step is told to list it. The origin's
/// height is part of the grid, though no vertex reads it.
fn another_grid(faults: &[Fault]) -> bool {
    let rule: fn(i32, i32) -> f32 = |x, _| x as f32;
    let mut seen = Some(Ground::new([4, 4], rule).accepted(&[]));
    let grids = [
        (Vec3::new(3., 0., 0.), 1., [4, 4]),
        (Vec3::new(3., 2., 0.), 1., [4, 4]),
        (Vec3::new(3., 2., 0.), 0.5, [4, 4]),
        (Vec3::new(3., 2., 0.), 0.5, [5, 4]),
    ];
    for (origin, spacing, cells) in grids {
        let ground = Ground::placed(origin, spacing, cells, rule);
        let mut budget = ample(faults);
        ensure!(ground.revise(&mut seen, &mut budget) == Ok((false, Vec::new())));
        let samples = (cells[0] as u64 + 1) * 5;
        ensure!(budget.used(Charge::Retained) == 68 + 12 * samples);
        ensure!(ground.revise(&mut seen, &mut ample(faults)) == Ok((true, Vec::new())));
    }
    ensure!(part(seen.as_ref().unwrap(), [4, 0], &[]).vertex(1, 1) == Some([5.5, 5., 0.5]));
    true
}

#[test]
fn another_grid_is_another_source_and_is_listed_whole() {
    assert!(another_grid(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_receipt_of_another_grid_kept_as_this_ones_is_seen() {
    assert!(!another_grid(&[Fault::ForeignKept]));
}
