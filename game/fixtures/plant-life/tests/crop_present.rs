//! The stepped crop's logical rows and picture share their entity's turn.
#![cfg(debug_assertions)]
mod support;

use exact_game_core::*;
use exact_game_plant_life::*;
use support::Garden;

/// The two independent presentations of the garden's published rows.
struct Separate;
impl Game for Separate {
    type Args = Args;

    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }
    fn tick(w: &mut World, input: &Input, args: &Args) {
        Drawn::tick(w, input, args);
    }
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        present::garden(w, p);
        picture::present(w, p);
        published::present(w, p);
    }
}

fn garden<G: Game<Args = Args>>(n: u32) -> Garden {
    let mut garden = Garden::of(Sim::new::<G>(Args::default(), 7, IDENTITY).unwrap());
    garden.press("smooth");
    garden.develop(Development::DevFill(n));
    garden.sim.step(2699);
    garden.sim.present(&Settings::default());
    garden
}

#[test]
fn the_growth_tick_publishes_the_reference_rows_in_one_scope_per_changed_entity() {
    for n in [14, 112] {
        let mut reference = garden::<Separate>(n);
        let mut drawn = garden::<Drawn>(n);
        assert!(drawn.sim.looks() == reference.sim.looks());
        drawn.sim.step(1);
        reference.sim.step(1);
        let current = drawn.sim.present(&Settings::default());
        let separate = reference.sim.present(&Settings::default());
        assert!(
            drawn.sim.looks() == reference.sim.looks(),
            "a growth row differs"
        );
        let advanced = n / 14 * 4;
        let bound = 2 * u64::from(advanced) + 6;
        assert!(
            separate.scopes_rerun > bound,
            "separate logical scopes passed"
        );
        drawn.sim.step(1);
        reference.sim.step(1);
        drawn.sim.present(&Settings::default());
        reference.sim.present(&Settings::default());
        assert!(
            drawn.sim.looks() == reference.sim.looks(),
            "a row after growth differs"
        );
        assert!(
            current.scopes_rerun <= bound,
            "{n} plants ran {} scopes, bound {bound}",
            current.scopes_rerun
        );
    }
}

#[path = "crop_present/rows.rs"]
mod rows;

#[test]
fn each_published_growth_row_matches_its_recorded_key_and_values() {
    let recorded = [
        include_str!("fixtures/growth-rows.hex"),
        include_str!("fixtures/after-growth-rows.hex"),
    ];
    for (changed_tile, stale_before) in [(false, false), (true, false), (false, true)] {
        let mut g = garden::<Drawn>(14);
        g.sim.present(&Settings::default());
        g.sim.present(&Settings::default());
        if changed_tile {
            g.edit(|world| {
                let entity = world.query::<&Plant>().iter().next().unwrap().0;
                world.require_mut::<Plant>(entity).tile[0] += 1;
            });
        }
        let mut growth = None;
        for (offset, text) in recorded.into_iter().enumerate() {
            g.sim.step(1);
            g.sim.present(&Settings::default());
            // Filling takes one tick before the crop's own clock starts.
            assert_eq!(g.sim.tick().0 - 1, 2700 + offset as u64);
            let expected: Vec<_> = text
                .lines()
                .flat_map(|line| line.as_bytes().chunks(32))
                .collect();
            let actual = rows::fingerprints(g.sim.looks(), growth.as_ref());
            assert_eq!(actual.len(), expected.len());
            let first = actual
                .iter()
                .zip(&expected)
                .position(|(a, b)| a.as_bytes() != *b);
            assert_eq!(
                first.is_some(),
                changed_tile || (stale_before && offset == 1),
                "crop tick {}, first differing row {first:?}",
                2700 + offset
            );
            if stale_before && offset == 0 {
                growth = Some(g.sim.looks().clone());
            }
        }
    }
}

fn threshold_work<G: Game<Args = Args>>(n: u32) -> (u64, u64, u64) {
    let mut g = Garden::of(Sim::new::<G>(Args::default(), 7, IDENTITY).unwrap());
    g.sim.edit(|w| {
        for i in 0..n {
            garden::plant(w, 0, [i as u16, 0], 0);
        }
    });
    let threshold = balance::seconds(u64::from(balance::crop(0).grow_s)).div_ceil(32);
    g.sim.step(threshold - 1);
    g.sim.present(&Settings::default());
    let stages = |g: &Garden| {
        g.r()
            .query::<&Plant>()
            .iter()
            .map(|(_, p)| p.stage)
            .collect::<Vec<_>>()
    };
    let before = stages(&g);
    assert_eq!(before.len(), n as usize);
    g.sim.reset_counters();
    g.sim.step(1);
    let delta = g.sim.present(&Settings::default());
    assert_eq!(g.sim.tick().0, threshold);
    assert_eq!(stages(&g), before);
    let counts = g.sim.counters();
    let result = (
        counts.look_rows_written(),
        counts.look_rows_published(),
        delta.changed,
    );
    println!(
        "tick {threshold}, {n} plants: staged {} published {} changed {}",
        result.0, result.1, delta.changed
    );
    result
}

#[test]
fn drawn_threshold_stages_the_logical_row_and_writes_only_the_changed_picture() {
    let fixed = threshold_work::<Drawn>(0);
    let separate_fixed = threshold_work::<Separate>(0);
    for n in [1000, 8000] {
        let (staged, writes, changed) = threshold_work::<Drawn>(n);
        let separate = threshold_work::<Separate>(n);
        let n = u64::from(n);
        assert_eq!(
            (staged - fixed.0, writes - fixed.1, changed - fixed.2),
            (5 * n, n, n)
        );
        assert_eq!(separate.0 - separate_fixed.0, 4 * n);
    }
}
