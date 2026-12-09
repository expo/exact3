//! The forest's counted work follows its edits, not its size (LLP 1177.010 W10):
//! each kind of tick writes and propagates the same rows at 1,000 and at 8,000
//! trees, and no more than the bound stated before the run. A tick that writes
//! every tree's transform, unchanged, is refused. Counts exist in development
//! builds only; a release build passes vacuously and says so.

use exact_game_compare::drive::{counts, Cell, Kind};
use exact_game_compare::forest::{Options, Seeded};
use exact_game_core::Counters;

const FEED_WRITTEN: f64 = 64.0;
const FEED_PROPAGATED: f64 = 24.0;

const SIZES: [u32; 2] = [1_000, 8_000];

/// Rows written and propagated a tick (median, largest) for each size.
fn law(kind: Kind, seeded: Seeded) -> Result<(), String> {
    let mut seen = Vec::new();
    for trees in SIZES {
        let options = Options {
            trees,
            seeded,
            ..Options::default()
        };
        let c = counts(Cell::Forest(options, kind), 10, 20);
        let (written, propagated) = (c[0], c[1]);
        if written.1 as f64 > FEED_WRITTEN || propagated.1 as f64 > FEED_PROPAGATED {
            return Err(format!(
                "{kind:?} at {trees} trees: {} rows written and {} propagated in a tick, over \
                 the bound of {FEED_WRITTEN} and {FEED_PROPAGATED}",
                written.1, propagated.1
            ));
        }
        seen.push((written.0, propagated.0));
    }
    match seen.windows(2).all(|w| w[0] == w[1]) {
        true => Ok(()),
        false => Err(format!("{kind:?}: the work grew with the trees: {seen:?}")),
    }
}

#[test]
fn the_forest_works_in_proportion_to_its_edits() {
    if !Counters::COUNTED {
        eprintln!("not run: this build does not count");
        return;
    }
    for kind in [Kind::Day, Kind::Night, Kind::Fell] {
        law(kind, Seeded::None).unwrap();
    }
}

#[test]
fn seeded_writes_to_every_tree_are_refused() {
    if !Counters::COUNTED {
        eprintln!("not run: this build does not count");
        return;
    }
    let refusal = law(Kind::Day, Seeded::WriteTrees).unwrap_err();
    eprintln!("refused: {refusal}");
    assert!(refusal.contains("over the bound"), "{refusal}");
}
