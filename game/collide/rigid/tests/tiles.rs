//! A tile layer at a rigid step's boundary: exact changes from a saved
//! record, windows, refusals, and what each costs.
#[macro_use]
mod common {
    #[macro_use]
    pub mod bed;
}
use common::bed::*;
use exact_game_core::{data, math::Vec3, Entity};
use exact_game_rigid_source::{
    Accepted, Budget, Cells, Change, Charge, Fault, Faults, Moved, Part, Patch, RigidSource,
    RigidTiles, SourceError, SourceMotion, TileEdits, TileReceipt, TileWatch, Window,
};
use exact_game_tiles::{Cell, Layer, Rect};

/// A write no observation recorded is refused and leaves the receipt as it
/// was; observed, a direct write to the layer is reported, once.
fn provenance(faults: &[Fault]) -> bool {
    let mut bed = Bed::new(floor(5, 1));
    let mut seen = Some(bed.accepted(faults));
    let before = seen.clone();
    bed.layer.set([2, 0], Cell::EMPTY);
    let mut budget = ample(faults);
    let refused = bed.revise(&mut seen, &mut budget);
    let mut reported = refused.clone().map_or(0, |r| r.1.len());
    if !faults.contains(&Fault::UnprovenAccepted) {
        ensure!(refused == Err(SourceError::Provenance { owner: OWNER }));
        ensure!(seen == before && budget == ample(faults));
    }
    bed.watch
        .observe_with(OWNER, &bed.layer, &mut bed.edits, Faults::of(faults))
        .unwrap();
    ensure!(bed.edits.pending() == 1);
    let (_, changes) = bed.revise(&mut seen, &mut ample(faults)).unwrap();
    reported += changes.len();
    // The removal reaches the step: the cell and the two it opens.
    ensure!(reported == 3);
    true
}

#[test]
fn an_unobserved_write_is_refused_and_an_observed_direct_write_is_reported() {
    assert!(provenance(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_edits_followed_without_proof_seal_a_write_unreported() {
    assert!(!provenance(&[Fault::UnprovenAccepted]));
}

/// A record trimmed past a receipt no longer leads from it, and a restored
/// record is taken only where it leads to its layer.
fn trimmed(faults: &[Fault]) -> bool {
    let refusal = Err(SourceError::Provenance { owner: OWNER });
    let mut bed = Bed::new(floor(5, 1));
    let old = bed.accepted(&[]);
    bed.set([2, 0], Cell::EMPTY);
    let mut newer = Some(old.clone());
    bed.revise(&mut newer, &mut ample(&[])).unwrap();
    // Trimmed to the newer receipt, the record no longer leads from the old.
    bed.edits.settle(newer.as_ref().unwrap());
    ensure!(bed.edits.pending() == 0);
    let mut stale = Some(old.clone());
    ensure!(bed.revise(&mut stale, &mut ample(faults)) == refusal);
    ensure!(stale == Some(old));
    ensure!(bed.revise(&mut newer, &mut ample(&[])) == Ok((true, Vec::new())));
    // A restored record that does not lead to the layer is refused where
    // the watch has pages to compare.
    let earlier = bed.edits.clone();
    bed.set([3, 0], Cell::EMPTY);
    bed.edits = earlier;
    let refused = bed.watch.observe(OWNER, &bed.layer, &mut bed.edits);
    ensure!(refused == Err(SourceError::Provenance { owner: OWNER }));
    // A restored record that does lead to its restored layer is taken.
    bed.layer.set([3, 0], STONE);
    bed.observe();
    ensure!(bed.revise(&mut newer, &mut ample(&[])) == Ok((true, Vec::new())));
    true
}

#[test]
fn a_record_trimmed_past_a_receipt_or_behind_its_layer_is_refused() {
    assert!(trimmed(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_trimmed_record_followed_without_proof_loses_a_write() {
    assert!(!trimmed(&[Fault::UnprovenAccepted]));
}

/// A save loaded apart from the process that wrote it, and a tile removed
/// before anything observed the layer: the first observation of a watch
/// refuses the record, in every build, and neither the watch nor a receipt
/// moves. The step hears of the removal once the record leads to the layer.
fn behind(faults: &[Fault]) -> bool {
    let bed = Bed::new(floor(5, 1));
    let receipt = bed.accepted(&[]);
    let (mut layer, mut edits, kept): (Layer, TileEdits, TileReceipt) = (
        data::decode(&data::encode(&bed.layer)).unwrap(),
        data::decode(&data::encode(&bed.edits)).unwrap(),
        data::decode(&data::encode(&receipt)).unwrap(),
    );
    ensure!(edits.pending() == 0);
    layer.set([2, 0], Cell::EMPTY);
    let mut watch = TileWatch::default();
    let refusal = SourceError::Provenance { owner: OWNER };
    let revise = |layer: &Layer, watch: &TileWatch, edits: &TileEdits| {
        let source = RigidTiles {
            layer,
            edits,
            watch,
            binding: binding(OWNER),
            motion: SourceMotion::Fixed,
        };
        let (mut seen, mut budget, mut changes) = (Some(kept.clone()), ample(faults), Vec::new());
        let known = source.revise(&mut seen, &mut budget, &mut |c| changes.push(c));
        (known, seen, budget, changes)
    };
    // Twice: a refused observation leaves the watch with nothing observed.
    for _ in 0..2 {
        let first = watch.observe_with(OWNER, &layer, &mut edits, Faults::of(faults));
        ensure!(first == Err(refusal) && edits.pending() == 0);
        let (known, seen, budget, changes) = revise(&layer, &watch, &edits);
        ensure!(known == Err(refusal) && seen.as_ref() == Some(&kept));
        ensure!(budget == ample(faults) && changes.is_empty());
    }
    // The layer as its record has it is taken, and the removal, observed, is
    // reported: the cell and the two it opens.
    layer.set([2, 0], STONE);
    ensure!(watch.observe(OWNER, &layer, &mut edits) == Ok(()));
    layer.set([2, 0], Cell::EMPTY);
    ensure!(watch.observe(OWNER, &layer, &mut edits) == Ok(()) && edits.pending() == 1);
    let (known, _, _, changes) = revise(&layer, &watch, &edits);
    ensure!(known == Ok(true));
    ensure!(
        changes.iter().map(|c| c.part.as_cell()).collect::<Vec<_>>() == [[1, 0], [2, 0], [3, 0]]
    );
    true
}

#[test]
fn a_save_whose_record_is_behind_its_layer_is_refused_on_first_sight_in_every_build() {
    assert!(behind(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_save_taken_without_proof_seals_a_layer_its_record_does_not_lead_to() {
    assert!(!behind(&[Fault::UnprovenAccepted]));
}

/// A tally tells kinds apart from places: a platform taken out and a solid
/// put in the cell above it is not the layer the record leads to.
#[test]
fn a_tally_tells_a_kind_from_a_place() {
    let mut layer = floor(5, 1);
    layer.set([2, 1], PLANK);
    let bed = Bed::new(layer);
    let (mut layer, mut edits): (Layer, TileEdits) = (
        data::decode(&data::encode(&bed.layer)).unwrap(),
        data::decode(&data::encode(&bed.edits)).unwrap(),
    );
    layer.set([2, 1], Cell::EMPTY);
    layer.set([2, 2], STONE);
    let first = TileWatch::default().observe(OWNER, &layer, &mut edits);
    assert_eq!(first, Err(SourceError::Provenance { owner: OWNER }));
}

/// A record that does not lead from a receipt, though its count of writes
/// says it could, is refused in every build and the receipt stays: a record
/// begun again over a layer that changed, and the record of another run of
/// the same length.
fn another_history(faults: &[Fault]) -> bool {
    let refusal = Err(SourceError::Provenance { owner: OWNER });
    let mut first = Bed::new(floor(5, 1));
    let start = first.accepted(&[]);
    // The record is lost and begun again from the layer as it then is.
    let mut changed = first.layer.clone();
    changed.set([2, 0], Cell::EMPTY);
    let begun = Bed::new(changed);
    let mut seen = Some(start.clone());
    ensure!(begun.revise(&mut seen, &mut ample(faults)) == refusal);
    ensure!(seen.as_ref() == Some(&start));
    // The receipt dropped, the layer is accepted whole and the step lists it.
    ensure!(begun.revise(&mut None, &mut ample(faults)) == Ok((false, Vec::new())));
    // Two runs from one save, a write each: the receipt of one is not the
    // other's, though both records count one write.
    let mut second = first.loaded();
    first.set([1, 0], Cell::EMPTY);
    second.set([3, 0], Cell::EMPTY);
    let mut seen = Some(start.clone());
    ensure!(first
        .revise(&mut seen, &mut ample(&[]))
        .is_ok_and(|r| r.1.len() == 3));
    let kept = seen.clone();
    ensure!(second.revise(&mut seen, &mut ample(faults)) == refusal && seen == kept);
    ensure!(first.revise(&mut seen, &mut ample(faults)) == Ok((true, Vec::new())));
    true
}

#[test]
fn a_record_of_another_history_is_refused_whatever_its_count() {
    assert!(another_history(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_record_of_another_history_followed_without_proof_loses_what_differs() {
    assert!(!another_history(&[Fault::UnprovenAccepted]));
}

/// What one removed tile costs after a load: the visits it is charged, the
/// chunks its observation compares, the changes it reports, the chunks a
/// watch tallies once the game is loaded, and (in a development build, where
/// the store counts them) the rows the store probes for it.
fn cold_removal(side: i32, faults: &[Fault]) -> [u64; 5] {
    let mut bed = Bed::new(floor(side, side)).loaded();
    // A watch is born with the load, and tallies the layer once.
    assert_eq!(bed.watch.tallied(), bed.layer.chunks() as u64);
    let mut seen: Option<TileReceipt> = None;
    bed.revise(&mut seen, &mut ample(&[])).unwrap();
    let mut seen = Some(data::decode(&data::encode(seen.as_ref().unwrap())).unwrap());
    #[cfg(debug_assertions)]
    let probes = |bed: &Bed| bed.layer.chunk_map().work().counters().row_marks_probed();
    #[cfg(not(debug_assertions))]
    let probes = |_: &Bed| 0;
    let (compared, tallied, probed) = (bed.watch.compared(), bed.watch.tallied(), probes(&bed));
    bed.layer.set([side / 2, side / 2], Cell::EMPTY);
    bed.watch
        .observe_with(OWNER, &bed.layer, &mut bed.edits, Faults::of(faults))
        .unwrap();
    let mut budget = ample(faults);
    let (known, changes) = bed.revise(&mut seen, &mut budget).unwrap();
    assert!(known);
    [
        budget.used(Charge::Visits),
        bed.watch.compared() - compared,
        changes.len() as u64,
        bed.watch.tallied() - tallied,
        probes(&bed) - probed,
    ]
}

#[test]
fn one_tile_removed_after_a_load_costs_the_same_in_a_layer_eightfold_or_more_larger() {
    // The store probes the rows of the one page written, and the one chunk
    // that differs: a page of sixteen chunks, then of sixty-four.
    let probed = |rows: u64| if cfg!(debug_assertions) { rows } else { 0 };
    assert_eq!(
        cold_removal(32, &[]),
        [9, 1, 5, 0, probed(17)],
        "1,024 cells"
    );
    let (middle, large) = (cold_removal(128, &[]), cold_removal(512, &[]));
    assert_eq!(middle, [9, 1, 5, 0, probed(65)], "16,384 cells");
    assert_eq!(large, middle, "262,144 cells, sixteen times as many");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_revision_that_compares_the_layer_costs_with_its_size() {
    let (small, large) = (
        cold_removal(32, &[Fault::RescanOnRevise]),
        cold_removal(256, &[Fault::RescanOnRevise]),
    );
    assert_eq!((small[0], large[0]), (9 + 1024, 9 + 65_536));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_observation_that_compares_every_chunk_costs_with_its_size() {
    let (small, large) = (
        cold_removal(32, &[Fault::ObserveAll]),
        cold_removal(256, &[Fault::ObserveAll]),
    );
    assert_eq!((small[1], large[1]), (16, 1024));
}

/// A window's faces are closed, overlapping windows list each part once in
/// part order, and the charge is the cells asked for.
fn windows(faults: &[Fault]) -> bool {
    let mut layer = floor(4, 1);
    layer.set([1, 1], STONE);
    let receipt = Bed::new(layer).accepted(&[]);
    let on_lines = window([1., 2.], [0.25, 0.5]);
    let cells = receipt.cells_with(on_lines, Faults::of(faults)).unwrap();
    ensure!(
        cells
            == Cells {
                first: [0, 0],
                last: [2, 0]
            }
    );
    ensure!(receipt.cells(window([1.5, 1.5], [1., 1.])).unwrap().count() == 2);
    let mut budget = ample(faults);
    let overlapping = [
        window([1.5, 3.5], [0.5, 0.5]),
        window([0.5, 1.5], [0.5, 1.5]),
        window([1.25, 1.75], [0.25, 1.25]),
    ];
    let parts = listed(&receipt, &overlapping, &mut budget);
    let order: Vec<[i32; 2]> = parts.iter().map(|p| p.0.as_cell()).collect();
    ensure!(order == [[0, 0], [1, 0], [1, 1], [2, 0], [3, 0]]);
    ensure!(parts.windows(2).all(|p| p[0].0 < p[1].0));
    ensure!(budget.used(Charge::Visits) == 3 + 4 + 2);
    true
}

#[test]
fn windows_are_closed_and_merged_and_list_in_part_order() {
    assert!(windows(&[]));
    let receipt = Bed::new(floor(4, 1)).accepted(&[]);
    let mut far = window([0., 1.], [0., 1.]);
    (far.min.z, far.max.z) = (1024.5, 1030.);
    assert_eq!(receipt.cells(far), Ok(Cells::EMPTY));
    far.min.z = 1024.;
    assert_eq!(receipt.cells(far).unwrap().count(), 9);
    for bad in [window([f32::NAN, 1.], [0., 1.]), window([2., 1.], [0., 1.])] {
        assert_eq!(
            receipt.cells(bad),
            Err(SourceError::Window { owner: OWNER })
        );
    }
    assert_eq!(receipt.planar(), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_open_window_faces_miss_the_cell_on_a_grid_line() {
    assert!(!windows(&[Fault::OpenFaces]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_unmerged_windows_list_a_part_twice() {
    assert!(!windows(&[Fault::Unmerged]));
}

/// The visits a window two cells high and `width` wider than a cell is
/// charged in a layer of sixty-four columns and `rows` rows, and the parts
/// it lists.
fn window_visits(rows: i32, width: f32, faults: &[Fault]) -> (u64, u64) {
    let receipt = Bed::new(floor(64, rows)).accepted(&[]);
    let mut budget = ample(faults);
    let parts = listed(
        &receipt,
        &[window([8.5, 8.5 + width], [8.5, 9.5])],
        &mut budget,
    );
    (budget.used(Charge::Visits), parts.len() as u64)
}

#[test]
fn a_window_costs_its_cells_whatever_the_layer_holds() {
    assert_eq!(window_visits(16, 1., &[]), (4, 4));
    assert_eq!(
        window_visits(128, 1., &[]),
        (4, 4),
        "a layer eightfold larger"
    );
    assert_eq!(
        window_visits(16, 15., &[]),
        (32, 32),
        "a window eightfold larger"
    );
    assert_eq!(window_visits(128, 15., &[]), (32, 32));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_listing_that_reads_its_layer_costs_with_its_size() {
    let read = [Fault::LayerListed];
    let (small, large) = (window_visits(16, 1., &read), window_visits(128, 1., &read));
    assert_eq!((small, large), ((4 + 1024, 4), (4 + 8192, 4)));
}

/// A cell is held where binary32 keeps apart, on each axis, its two sides and
/// the lines one cell beyond them, which its outline names. Any other is
/// refused by name before anything is kept.
fn collapse(faults: &[Fault]) -> bool {
    const EDGE: i32 = 1 << 24;
    // Blocks of four at the four outermost corners binary32 holds.
    let (low, high) = (-EDGE + 1, EDGE - 2);
    let mut layer = floor(2, 1);
    for (x, y) in [
        (low, low),
        (low, high - 1),
        (high - 1, low),
        (high - 1, high - 1),
    ] {
        layer.fill(
            Rect {
                min: [x, y],
                max: [x + 2, y + 2],
            },
            STONE,
        );
    }
    let mut bed = Bed::new(layer);
    let mut seen = Some(bed.accepted(faults));
    let receipt = seen.as_ref().unwrap();
    let last = part(receipt, [high, high], faults).unwrap();
    ensure!(last.vertex(0, 0).unwrap()[0] == 16_777_214.);
    ensure!(last.vertex(0, 3).unwrap()[..2] == [16_777_215., 16_777_215.]);
    let first = part(receipt, [low, low], faults).unwrap();
    ensure!(first.vertex(0, 0).unwrap()[..2] == [-16_777_215., -16_777_215.]);
    // A face's patch is the line it is handed over on: one along a row,
    // another a row down.
    let (beside, under) = (
        part(receipt, [high - 1, high], faults).unwrap(),
        part(receipt, [high, high - 1], faults).unwrap(),
    );
    ensure!(last.patch(0, 3) == beside.patch(0, 3) && last.patch(0, 1) == under.patch(0, 1));
    ensure!(under.patch(0, 3).is_none() && last.patch(0, 2).is_none());
    ensure!(last.patch(0, 3) != first.patch(0, 3));
    // Every side there is a unit long, and names a point off itself at
    // each end: a unit along it, or a unit to one side.
    let everywhere = Cells {
        first: [low, low],
        last: [high, high],
    };
    let ranges: Vec<Cells> = [(low, low), (low, high), (high, low), (high, high)]
        .iter()
        .map(|(x, y)| Cells {
            first: [x - 1, y - 1],
            last: [x + 1, y + 1],
        })
        .collect();
    ensure!(everywhere.count() > 1 << 49);
    let mut sides = Vec::new();
    receipt
        .list(&ranges, &mut ample(faults), &mut |_, g| {
            sides.extend(g.outline())
        })
        .unwrap();
    ensure!(sides.len() == 32);
    let apart = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() + (a[1] - b[1]).abs();
    for side in &sides {
        ensure!(apart(side.ends[0], side.ends[1]) == 1.);
        for (end, ghost) in side.ends.iter().zip(side.ghosts) {
            ensure!(ghost.is_some_and(|g| apart(*end, g) == 1.));
        }
    }
    // A window past the last cell reaches no cell beyond it.
    let past = receipt.cells(window([16_777_000., 16_777_216.], [0., 0.5]));
    ensure!(past.is_ok_and(|c| c.last[0] == high));
    for cell in [
        [EDGE - 1, 0],
        [-EDGE, 0],
        [0, EDGE - 1],
        [0, -EDGE],
        [EDGE, 0],
        [i32::MAX, 0],
        [0, i32::MIN],
    ] {
        bed.set(cell, STONE);
        let (before, mut budget) = (seen.clone(), ample(faults));
        let refused = bed.revise(&mut seen, &mut budget);
        let part = Part::cell(cell);
        ensure!(refused == Err(SourceError::Unrepresentable { owner: OWNER, part }));
        ensure!(seen == before && budget == ample(faults));
        // No first receipt takes it either.
        let mut first = None;
        ensure!(bed.revise(&mut first, &mut budget).is_err() && first.is_none());
        // Repaired, the same revision is a clean one.
        bed.set(cell, Cell::EMPTY);
        ensure!(bed.revise(&mut seen, &mut ample(faults)) == Ok((true, Vec::new())));
    }
    true
}

#[test]
fn a_cell_binary32_cannot_hold_with_the_lines_about_it_is_refused_by_name() {
    assert!(collapse(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_collapsed_cell_admitted_has_two_lines_at_one_number() {
    assert!(!collapse(&[Fault::CollapseAdmitted]));
    // The cell whose far line rounds onto its own side, and the one whose
    // two sides round together.
    for (x, ends) in [
        (1 << 24, [16_777_216.; 2]),
        ((1 << 24) - 1, [16_777_215., 16_777_216.]),
    ] {
        let mut layer = Layer::default();
        layer.fill(
            Rect {
                min: [x - 1, 0],
                max: [x + 1, 1],
            },
            STONE,
        );
        let receipt = Bed::new(layer).accepted(&[Fault::CollapseAdmitted]);
        let flat = part(&receipt, [x - 1, 0], &[]).unwrap();
        let top = flat.outline().find(|s| s.face == 3).unwrap();
        // The point its top runs on to is the top's own end.
        assert_eq!(top.ghosts[1], Some([ends[1], 1.]), "{x}");
        assert_eq!(top.ends[1], [ends[0], 1.], "{x}");
    }
}

/// The budget is one tick's: a listing that would pass what is left is
/// refused whole, naming the limit, what it needs and what is left.
fn spent(faults: &[Fault]) -> bool {
    let receipt = Bed::new(floor(8, 1)).accepted(&[]);
    let mut budget = Budget::new(20, 0).seeded(faults);
    let range = receipt.cells(window([0.5, 5.5], [0.5, 1.5])).unwrap();
    ensure!(range.count() == 12);
    let mut delivered = 0;
    ensure!(receipt
        .list(&[range], &mut budget, &mut |_, _| delivered += 1)
        .is_ok());
    ensure!(delivered == 6 && budget.used(Charge::Visits) == 12);
    let refused = receipt.list(&[range], &mut budget, &mut |_, _| delivered += 1);
    let capacity = SourceError::Capacity {
        owner: OWNER,
        charge: Charge::Visits,
        limit: 20,
        needed: 12,
        available: 8,
    };
    ensure!(refused == Err(capacity));
    ensure!(delivered == 6 && budget.used(Charge::Visits) == 12);
    // Halved, a range the tick still holds is listed; the same range is
    // never asked for again.
    let [low, high] = range.halves().unwrap();
    ensure!((low.count(), high.count()) == (6, 6));
    ensure!(receipt
        .list(&[low], &mut budget, &mut |_, _| delivered += 1)
        .is_ok());
    ensure!(receipt
        .list(&[high], &mut budget, &mut |_, _| delivered += 1)
        .is_err());
    ensure!(receipt.part(Part::cell([0, 0]), &mut budget).is_ok());
    ensure!(budget.used(Charge::Visits) == 19);
    true
}

#[test]
fn the_budget_is_the_ticks_and_a_refusal_names_what_it_lacks() {
    assert!(spent(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_budget_tested_a_call_at_a_time_never_runs_out() {
    assert!(!spent(&[Fault::BudgetPerCall]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_listing_that_delivers_before_it_is_charged_leaves_parts_behind_a_refusal() {
    assert!(!spent(&[Fault::DeliverThenFail]));
}

/// Edits pending through a refused tick and a load give, once the tick is
/// repaired, what a clean run gives.
fn refused_then_repaired(faults: &[Fault]) -> bool {
    let clean = {
        let mut bed = Bed::new(floor(6, 1));
        let mut seen = Some(bed.accepted(&[]));
        bed.set([2, 0], Cell::EMPTY);
        let changes = bed.revise(&mut seen, &mut ample(&[])).unwrap().1;
        (changes, data::encode(seen.as_ref().unwrap()))
    };
    let mut bed = Bed::new(floor(6, 1));
    let mut seen = Some(bed.accepted(&[]));
    bed.set([2, 0], Cell::EMPTY);
    let (entry, record) = (seen.clone(), bed.edits.clone());
    let mut budget = Budget::new(8, 1 << 20).seeded(faults);
    let refused = bed.revise(&mut seen, &mut budget);
    let capacity = SourceError::Capacity {
        owner: OWNER,
        charge: Charge::Visits,
        limit: 8,
        needed: 9,
        available: 8,
    };
    ensure!(refused == Err(capacity));
    ensure!(seen == entry && bed.edits == record && bed.edits.pending() == 1);
    ensure!(budget.used(Charge::Visits) == 0 && budget.used(Charge::Retained) == 0);
    // The game saves with the write still pending, and a later process
    // gives the tick what it needs.
    let (bed, kept) = (bed.loaded(), data::decode(&data::encode(&seen)).unwrap());
    ensure!(bed.edits == record);
    let mut seen: Option<TileReceipt> = kept;
    let mut budget = Budget::new(9, 1 << 20).seeded(faults);
    let (known, changes) = bed.revise(&mut seen, &mut budget).unwrap();
    ensure!(known && (changes, data::encode(seen.as_ref().unwrap())) == clean);
    let mut bed = bed;
    bed.edits.settle(seen.as_ref().unwrap());
    ensure!(bed.edits.pending() == 0);
    bed.observe();
    ensure!(bed.revise(&mut seen, &mut ample(&[])) == Ok((true, Vec::new())));
    true
}

#[test]
fn edits_pending_through_a_refused_tick_and_a_load_give_what_a_clean_run_gives() {
    assert!(refused_then_repaired(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_refusal_that_keeps_its_charge_is_seen() {
    assert!(!refused_then_repaired(&[Fault::RefusalMutates]));
}

/// Whether a box holds another.
fn inside(outer: Window, inner: Window) -> bool {
    let (lo, hi) = (inner.min - outer.min, outer.max - inner.max);
    [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z]
        .iter()
        .all(|d| *d >= 0.)
}

/// A receipt's extent holds every part it lists. It is exact when the
/// receipt is taken whole; an edit grows it to hold a cell that becomes a
/// part and none shrinks it; it is saved with the receipt.
fn extent(faults: &[Fault]) -> bool {
    let boxed = |lo: [f32; 2], hi: [f32; 2]| {
        Some(Window {
            min: Vec3::new(lo[0], lo[1], -1024.),
            max: Vec3::new(hi[0], hi[1], 1024.),
        })
    };
    let around = window([-40., 40.], [-40., 40.]);
    let holds = |receipt: &TileReceipt| {
        let parts = listed(receipt, &[around], &mut ample(&[]));
        match receipt.extent() {
            Some(extent) => parts.iter().all(|(_, g)| inside(extent, g.bounds())),
            None => parts.is_empty(),
        }
    };
    let mut bed = Bed::new(Layer::default());
    let mut seen = None;
    ensure!(bed.revise(&mut seen, &mut ample(faults)).is_ok());
    ensure!(seen.as_ref().unwrap().extent().is_none());
    // A cell that becomes a part grows it, in the revision that reports it.
    bed.set([3, 4], STONE);
    ensure!(bed.revise(&mut seen, &mut ample(faults)).is_ok());
    ensure!(seen.as_ref().unwrap().extent() == boxed([3., 4.], [4., 5.]));
    bed.set([-6, 9], PLANK);
    ensure!(bed.revise(&mut seen, &mut ample(faults)).is_ok());
    ensure!(seen.as_ref().unwrap().extent() == boxed([-6., 4.], [4., 10.]));
    // A cell removed leaves it; the receipt taken whole has it exact.
    bed.set([3, 4], Cell::EMPTY);
    ensure!(bed.revise(&mut seen, &mut ample(faults)).is_ok());
    ensure!(seen.as_ref().unwrap().extent() == boxed([-6., 4.], [4., 10.]));
    ensure!(bed.accepted(faults).extent() == boxed([-6., 9.], [-5., 10.]));
    // It is saved, and a loaded receipt grows from what it held.
    let reopened: TileReceipt = data::decode(&data::encode(seen.as_ref().unwrap())).unwrap();
    ensure!(reopened.extent() == seen.as_ref().unwrap().extent());
    let (mut loaded, mut held) = (bed.loaded(), Some(reopened));
    loaded.set([5, -2], STONE);
    ensure!(loaded.revise(&mut held, &mut ample(faults)).is_ok());
    ensure!(held.unwrap().extent() == boxed([-6., -2.], [6., 10.]));
    // Through a scatter of writes it holds every part listed.
    let mut state = 7u32;
    for _ in 0..160 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let cell = [(state >> 8) as i32 % 23, (state >> 20) as i32 % 17];
        let to = [Cell::EMPTY, PLANK, STONE, STONE][(state >> 4 & 3) as usize];
        bed.set(cell, to);
        ensure!(bed.revise(&mut seen, &mut ample(faults)).is_ok());
        ensure!(holds(seen.as_ref().unwrap()));
    }
    ensure!(holds(&bed.accepted(faults)));
    true
}

#[test]
fn an_extent_holds_every_part_listed_and_an_edit_grows_it() {
    assert!(extent(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_extent_an_edit_leaves_as_it_was_misses_the_part_written() {
    assert!(!extent(&[Fault::ExtentStale]));
}

/// The retained charge is in bytes: what the receipt accepted is when it is
/// saved, and 8 for each write the record still holds. A record no step
/// settles is charged more each tick, until a tick is refused for it;
/// settled, the same tick is taken.
fn retained(faults: &[Fault]) -> bool {
    for side in [8u64, 64] {
        let mut bed = Bed::new(floor(side as i32, side as i32));
        let (mut seen, mut budget) = (None, ample(faults));
        ensure!(bed.revise(&mut seen, &mut budget).is_ok());
        let saved = data::encode(seen.as_ref().unwrap()).len() as u64;
        ensure!(budget.used(Charge::Retained) == saved);
        ensure!(saved == 44 + 200 * (side / 8).pow(2));
        for writes in 1..=3u64 {
            bed.set([writes as i32, 0], Cell::EMPTY);
            let mut budget = ample(faults);
            ensure!(bed.revise(&mut seen, &mut budget).is_ok());
            ensure!(data::encode(seen.as_ref().unwrap()).len() as u64 == saved);
            ensure!(data::encode(&bed.edits).len() as u64 == 20 + 8 * writes);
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
        ensure!(bed.revise(&mut seen, &mut tight) == Err(refusal) && seen == kept);
        bed.edits.settle(seen.as_ref().unwrap());
        bed.observe();
        ensure!(bed.revise(&mut seen, &mut tight) == Ok((true, Vec::new())));
        ensure!(tight.used(Charge::Retained) == saved);
    }
    true
}

#[test]
fn the_retained_charge_is_the_saved_bytes_and_an_unsettled_record_adds_to_it() {
    assert!(retained(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_retained_charge_that_counts_rows_is_not_the_saved_size() {
    assert!(!retained(&[Fault::RetainedRows]));
}

/// One write reports at most nine parts, the cell and the eight around it,
/// and they are every part that differs. It says how far each reaches. The
/// cell written changed shape. A cell whose face toward it closed or opened
/// kept its shape, and that face lies on the bounds of the cell written.
/// The rest changed in what they say of their neighbours alone.
fn reach(faults: &[Fault]) -> bool {
    let marks = |changes: &[Change]| {
        let marks = changes.iter().map(|c| (c.part.as_cell(), c.moved()));
        marks.collect::<Vec<_>>()
    };
    let (near, face, shape) = (Moved::Adjacency, Moved::Faces, Moved::Shape);
    // A solid set among solids above and at the corners and platforms
    // beside and below.
    let mut layer = Layer::default();
    for cell in [[0, 1], [-1, 1], [1, 1], [-1, -1], [1, -1]] {
        layer.set(cell, STONE);
    }
    for cell in [[-1, 0], [1, 0], [0, -1]] {
        layer.set(cell, PLANK);
    }
    let mut bed = Bed::new(layer);
    let mut seen = Some(bed.accepted(faults));
    bed.set([0, 0], STONE);
    let (_, changes) = bed.revise(&mut seen, &mut ample(faults)).unwrap();
    let all = [
        ([-1, -1], near),
        ([-1, 1], near),
        ([0, -1], face),
        ([0, 0], shape),
        ([0, 1], face),
        ([1, -1], near),
        ([1, 1], near),
    ];
    ensure!(marks(&changes) == all);
    // A solid taken out of a floor: itself and the four whose sides it bares.
    let mut bed = Bed::new(floor(5, 3));
    let mut seen = Some(bed.accepted(faults));
    bed.set([2, 1], Cell::EMPTY);
    let (_, changes) = bed.revise(&mut seen, &mut ample(faults)).unwrap();
    let bared = [
        ([1, 1], face),
        ([2, 0], face),
        ([2, 1], shape),
        ([2, 2], face),
        ([3, 1], face),
    ];
    ensure!(marks(&changes) == bared);
    // Write after write, anywhere in a scatter of solids and platforms.
    let around = window([-2., 12.], [-2., 12.]);
    let mut state = 5u32;
    for _ in 0..200 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let cell = [(state >> 8) as i32 % 10, (state >> 16) as i32 % 10];
        let to = [Cell::EMPTY, PLANK, STONE, STONE][(state >> 28 & 3) as usize];
        let before = seen.clone().unwrap();
        bed.set(cell, to);
        let (_, changes) = bed.revise(&mut seen, &mut ample(faults)).unwrap();
        // Every part that differs, found by reading both receipts whole.
        let read = |receipt: &TileReceipt, cell: [i32; 2]| {
            let found = receipt.part(Part::cell(cell), &mut ample(faults));
            found.unwrap()
        };
        let cells = (-1..11).flat_map(|x| (-1..11).map(move |y| [x, y]));
        let after = seen.as_ref().unwrap();
        let differ = cells.filter(|c| read(&before, *c) != read(after, *c));
        let differ: Vec<[i32; 2]> = differ.collect();
        ensure!(changes.iter().map(|c| c.part.as_cell()).collect::<Vec<_>>() == differ);
        ensure!(changes.len() <= 9 && listed(after, &[around], &mut ample(faults)).len() < 100);
        let shaped = changes.iter().filter(|c| c.moved() == shape);
        ensure!(shaped.clone().count() <= 1 && shaped.clone().all(|c| c.part.as_cell() == cell));
        for change in changes.iter().filter(|c| c.moved() == face) {
            let (old, new) = (change.old.as_ref().unwrap(), change.new.as_ref().unwrap());
            let written = Window {
                min: Vec3::new(cell[0] as f32, cell[1] as f32, -1024.),
                max: Vec3::new(cell[0] as f32 + 1., cell[1] as f32 + 1., 1024.),
            };
            let turned = |f: &u8| old.patch(0, *f).is_some() != new.patch(0, *f).is_some();
            for f in (0..6u8).filter(turned) {
                // The face: the part's box, flat on that side.
                let mut flat = new.bounds();
                match f {
                    0 => flat.max.x = flat.min.x,
                    1 => flat.min.x = flat.max.x,
                    2 => flat.max.y = flat.min.y,
                    3 => flat.min.y = flat.max.y,
                    _ => return false,
                }
                ensure!(shaped.clone().count() == 1 && inside(written, flat));
            }
        }
    }
    true
}

#[test]
fn a_write_reports_the_parts_that_differ_and_the_cell_written_alone_changed_shape() {
    assert!(reach(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_part_marked_as_changed_in_adjacency_whatever_moved_is_seen() {
    assert!(!reach(&[Fault::MovedNothing]));
}

/// A first receipt the tick cannot hold is refused whole, naming the charge
/// it lacks; one it can hold is charged its chunks and their cells.
fn first_over(faults: &[Fault]) -> bool {
    let bed = Bed::new(floor(32, 32));
    let refused_whole = |budget: Budget, charge: Charge, needed: u64| {
        let (mut seen, mut spent) = (None, budget);
        let limit = [1000, 3243][charge as usize];
        let capacity = SourceError::Capacity {
            owner: OWNER,
            charge,
            limit,
            needed,
            available: limit,
        };
        bed.revise(&mut seen, &mut spent) == Err(capacity) && seen.is_none() && spent == budget
    };
    let budget = |visits, retained| Budget::new(visits, retained).seeded(faults);
    ensure!(refused_whole(budget(1 << 20, 3243), Charge::Retained, 3244));
    ensure!(refused_whole(budget(1000, 3244), Charge::Visits, 1024));
    let (mut seen, mut budget) = (None, budget(1024, 3244));
    ensure!(bed.revise(&mut seen, &mut budget) == Ok((false, Vec::new())));
    ensure!((budget.used(Charge::Visits), budget.used(Charge::Retained)) == (1024, 3244));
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

#[test]
fn a_part_is_its_cell_through_removal_and_another_generation_is_listed_whole() {
    let mut bed = Bed::new(floor(3, 1));
    let mut seen = Some(bed.accepted(&[]));
    let first = part(seen.as_ref().unwrap(), [1, 0], &[]).unwrap();
    bed.set([1, 0], Cell::EMPTY);
    let removed = bed.revise(&mut seen, &mut ample(&[])).unwrap().1;
    bed.set([1, 0], STONE);
    let restored = bed.revise(&mut seen, &mut ample(&[])).unwrap().1;
    let named = |changes: &[Change]| changes.iter().map(|c| c.part).collect::<Vec<_>>();
    assert_eq!(named(&removed), named(&restored));
    assert_eq!(removed[1].part, Part::cell([1, 0]));
    assert_eq!(removed[1].old, restored[1].new);
    assert_eq!(restored[1].new.as_ref(), Some(&first));
    assert_eq!(
        part(seen.as_ref().unwrap(), [1, 0], &[]),
        Some(first.clone())
    );
    assert_ne!(
        Patch::words(first.patch(0, 3).unwrap()),
        Patch::words(first.patch(0, 2).unwrap())
    );
    assert!(next_generation(&[]));
}

/// The next generation of an owner is another source: its receipt is taken
/// whole, and the step is told to list it.
fn next_generation(faults: &[Fault]) -> bool {
    let bed = Bed::new(floor(3, 1));
    let mut seen = Some(bed.accepted(&[]));
    let next = Entity {
        generation: OWNER.generation + 1,
        ..OWNER
    };
    let mut changes = Vec::new();
    let known = bed
        .source(next)
        .revise(&mut seen, &mut ample(faults), &mut |c| changes.push(c));
    ensure!(known == Ok(false) && changes.is_empty());
    ensure!(seen.as_ref().unwrap().owner() == next);
    let source = bed.source(next);
    ensure!((source.binding().collider, source.motion()) == (next, SourceMotion::Fixed));
    ensure!(source.binding().meets(1, 1) && !source.binding().meets(2, 2));
    true
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_receipt_of_another_generation_kept_as_this_ones_is_seen() {
    assert!(!next_generation(&[Fault::ForeignKept]));
}
