//! Static scenery owes no row write or page copy on a settled tick, at either size.
#![cfg(debug_assertions)]
use exact_game_core::{Sim, Transform};
use exact_game_lantern_isle::{LanternIsle, Piece, IDENTITY};

#[test]
fn seeded_rewriting_a_rock_is_visible_in_the_idle_work_bound() {
    for rocks in [8, 64] {
        let mut sim = Sim::new::<LanternIsle>(Default::default(), 7, IDENTITY).unwrap();
        let rock = sim.edit(|w| {
            let rock = w.spawn((Piece::Rock, Transform::default()));
            for _ in 1..rocks {
                w.spawn((Piece::Rock, Transform::default()));
            }
            rock
        });
        sim.step(60);
        sim.reset_counters();
        sim.step(1);
        let counters = sim.counters();
        assert_eq!((counters.rows_written(), counters.pages_copied()), (0, 0));
        sim.edit(|w| w.insert(rock, Piece::Rock));
        assert!(sim.counters().rows_written() > 0);
    }
}
