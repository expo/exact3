//! A solid whose scale changes handedness between two ticks: only its scale
//! takes the later tick's value, so between the ticks it is drawn, in colour
//! and in the cascade, reported, and ordered among panes where its mixed
//! translation puts it, front out. Drawn on this machine's adapter.
#![cfg(not(target_arch = "wasm32"))]
use crate::stage;

use exact_game_3d::SolidsFault;
use exact_game_core::math::Vec3;
use exact_game_core::Settings;
use stage::*;

const PHASES: [f32; 3] = [0.25, 0.5, 0.75];

/// The ground, and a red cube from x = -3 that moves two metres along x and
/// flips each tick, under a slanting sun through one cascade. Between the two
/// ticks drawn its centre is at x = -1 + 2 phase, and the later tick's at 1.
fn cube_stage() -> Stage {
    let mut cube = Item::new(CUBE, RED, [-3.0, 0.5, 0.0]);
    (cube.flips, cube.moves) = (true, [2.0, 0.0, 0.0]);
    Stage {
        items: [
            Item::new(GROUND, WHITE, [0.0; 3]),
            cube,
            Item::default(),
            Item::default(),
        ],
        count: 2,
        height: 10.0,
        sun: [0.6, -1.0, 0.3],
        lux: 1000.0,
        cascades: 1,
        size: 512,
        distance: 20.0,
        ..Stage::default()
    }
}

fn mixed(phase: f32) -> f32 {
    -1.0 + 2.0 * phase
}

/// At each phase: red over green where the cube's top is, and the ground's
/// light where its shadow falls (a share of the lit ground's); then the same
/// where the later tick puts them, at the phases where that is a metre away.
fn flipping(faults: &[SolidsFault]) -> Option<Vec<[f32; 4]>> {
    let scenes = scenes(cube_stage(), faults, &[], 1, &PHASES)?.split_off(3);
    let side = SIDE as usize;
    let read = scenes.iter().zip(PHASES).map(|(scene, phase)| {
        let lit = scene[side * side - 1][0];
        let at = |x: f32, z: f32| {
            let (column, row) = pixel(Vec3::new(x, 0.0, z), 0.0);
            scene[row * side + column]
        };
        let red = |x: f32| at(x, 0.0)[0] / at(x, 0.0)[1].max(1e-3);
        // The top's shadow is the top moved (0.6, 0.3) along the ground.
        let shade = |x: f32| at(x + 0.6, 0.65)[0] / lit;
        let x = mixed(phase);
        match phase < 0.6 {
            true => [red(x), shade(x), red(1.0), shade(1.0)],
            false => [red(x), shade(x), 0.0, 1.0],
        }
    });
    let read: Vec<_> = read.collect();
    eprintln!("red and shadow where drawn, then where the later tick is: {read:?}");
    Some(read)
}

/// Red where its mixed translation puts it and shadow there; neither where the
/// later tick puts it.
fn where_mixed(read: &[[f32; 4]]) -> bool {
    read.iter()
        .all(|[red, shade, later, lit]| *red > 4.0 && *shade < 0.1 && *later < 2.0 && *lit > 0.9)
}

#[test]
fn a_flipping_solid_is_drawn_where_its_mixed_translation_puts_it() {
    let Some(read) = flipping(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert!(where_mixed(&read), "{read:?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_flip_whole_later_pose_is_refused() {
    if let Some(read) = flipping(&[SolidsFault::FlipWhole]) {
        assert!(!where_mixed(&read), "{read:?}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_flip_interpolated_is_refused() {
    if let Some(read) = flipping(&[SolidsFault::FlipInterpolated]) {
        assert!(!where_mixed(&read), "{read:?}");
    }
}

/// The cube's rectangle in the look report at each phase, as its left and right
/// in pixels, and where its mixed translation and whole scale put them.
fn reported(faults: &[SolidsFault]) -> Vec<([f32; 2], [f32; 2])> {
    let (mut sim, mut view, mut renderer) = prepare(cube_stage(), faults, &[]);
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    let per = METRES / SIDE as f32;
    PHASES
        .iter()
        .map(|&phase| {
            let report = renderer.report(&sim, &view, phase);
            let cube = report.seen.iter().map(|seen| seen.placed.rect);
            let cube = cube.min_by(|a, b| (a[2] - a[0]).total_cmp(&(b[2] - b[0])));
            let [left, _, right, _] = cube.expect("the cube is reported");
            let edge = |x: f32| (x + METRES * 0.5) / per;
            let x = mixed(phase);
            ([left, right], [edge(x - 0.5), edge(x + 0.5)])
        })
        .collect()
}

fn reported_where_drawn(read: &[([f32; 2], [f32; 2])]) -> bool {
    read.iter()
        .all(|(at, want)| (0..2).all(|n| (at[n] - want[n]).abs() < 0.01))
}

#[test]
fn a_flipping_solid_is_reported_where_it_is_drawn() {
    let read = reported(&[]);
    eprintln!("reported and drawn: {read:?}");
    assert!(reported_where_drawn(&read), "{read:?}");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_report_at_the_whole_later_pose_is_refused() {
    let read = reported(&[SolidsFault::FlipWhole]);
    assert!(!reported_where_drawn(&read), "{read:?}");
}

/// A blue pane two metres up over x in -1..1, and a red one that flips and moves
/// three metres along x and four down each tick: between the two ticks drawn it
/// passes from (-1.5, 4) to (1.5, 0), through the blue one. Red and blue at two
/// points of the middle row, at phases a quarter and three quarters.
fn passing(faults: &[SolidsFault]) -> Option<Vec<[[f32; 2]; 2]>> {
    let mut red = Item::new(PANE, RED_PANE, [-4.5, 8.0, 0.0]);
    (red.flips, red.moves) = (true, [3.0, -4.0, 0.0]);
    let stage = Stage {
        items: [
            Item::new(PANE, BLUE_PANE, [0.0, 2.0, 0.0]),
            red,
            Item::default(),
            Item::default(),
        ],
        count: 2,
        height: 10.0,
        ..Stage::default()
    };
    let phases = [0.25, 0.75];
    let scenes = scenes(stage, faults, &[], 1, &phases)?.split_off(2);
    let side = SIDE as usize;
    let points = [[-0.5, 0.75], [-0.75, 0.5]];
    let read = scenes.iter().zip(points).map(|(scene, xs)| {
        xs.map(|x| {
            let (column, row) = pixel(Vec3::new(x, 0.0, 0.0), 0.0);
            let [r, _, b] = scene[row * side + column];
            [r, b]
        })
    });
    let read: Vec<_> = read.collect();
    eprintln!("red and blue at each point: {read:?}");
    Some(read)
}

/// At a quarter the red pane is at (-0.75, 3), above the blue: over it at -0.5,
/// and not at 0.75. At three quarters it is at (0.75, 1), below: under the blue
/// at 0.5, and not at -0.75. A pane over another reads 500 and the one under
/// 250; one alone 500.
const PASSING: [[[f32; 2]; 2]; 2] = [
    [[500.0, 250.0], [0.0, 500.0]],
    [[0.0, 500.0], [250.0, 500.0]],
];

#[test]
fn a_flipping_pane_is_ordered_where_it_is_drawn() {
    let Some(read) = passing(&[]) else {
        return eprintln!("not run: no adapter");
    };
    assert_eq!(read, PASSING);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_flipping_pane_drawn_at_the_later_pose_is_refused() {
    if let Some(read) = passing(&[SolidsFault::FlipWhole]) {
        assert_ne!(read, PASSING);
    }
}
