//! A source that moves: what of it a body can reach during a tick, how a
//! platform that moves is approached, and what a save holds of both.
use exact_game_core::{
    components, data,
    math::{Pose, Quat, Vec3},
    Data, Entity, Game, Identity, Input, Registration, Sim, World,
};
use exact_game_rigid_source::{
    Accepted, Binding, Budget, Change, Endpoint, Fault, Faults, Part, Reach, RigidSource,
    RigidTiles, SourceError, SourceMotion, TileEdits, TileReceipt, TileWatch, Window,
};
use exact_game_tiles::{Cell, Layer, Rect, ONE_WAY, SOLID};

const STONE: Cell = Cell {
    tile: 1,
    flags: SOLID,
};
const OWNER: Entity = Entity {
    index: 7,
    generation: 1,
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

fn ample() -> Budget {
    Budget::new(1 << 40, 1 << 40)
}

fn at(x: f32, y: f32) -> Pose {
    Pose {
        translation: Vec3::new(x, y, 0.),
        ..Pose::IDENTITY
    }
}

fn turned(degrees: f32) -> Pose {
    Pose {
        rotation: Quat::from_axis_angle(Vec3::Z, degrees.to_radians()),
        ..Pose::IDENTITY
    }
}

fn binding() -> Binding {
    Binding {
        collider: OWNER,
        root: Some(Entity {
            index: 8,
            generation: 0,
        }),
        on: 1,
        touches: !0,
        friction: 0.5,
        restitution: 0.,
    }
}

fn body(centre: [f32; 2], half: f32) -> Window {
    Window {
        min: Vec3::new(centre[0] - half, centre[1] - half, -half),
        max: Vec3::new(centre[0] + half, centre[1] + half, half),
    }
}

fn receipt(layer: &Layer, motion: SourceMotion) -> TileReceipt {
    let (mut edits, mut watch) = (TileEdits::of(layer), TileWatch::default());
    watch.observe(OWNER, layer, &mut edits).unwrap();
    let source = RigidTiles {
        layer,
        edits: &edits,
        watch: &watch,
        binding: binding(),
        motion,
    };
    let mut seen = None;
    source.revise(&mut seen, &mut ample(), &mut |_| {}).unwrap();
    seen.unwrap()
}

/// The parts of a layer a body can meet during a tick of the layer's motion.
fn met(layer: &Layer, motion: SourceMotion, body: Window, faults: Faults) -> Vec<Part> {
    let receipt = receipt(layer, motion);
    let windows = match motion.reach_with(OWNER, body, faults).unwrap() {
        Reach::Path(window) => vec![window],
        Reach::Ends { old, new } => old.into_iter().chain([new]).collect(),
    };
    let ranges: Vec<_> = windows.iter().map(|w| receipt.cells(*w).unwrap()).collect();
    let mut parts = Vec::new();
    receipt
        .list(&ranges, &mut ample(), &mut |part, _| parts.push(part))
        .unwrap();
    parts
}

fn wall() -> Layer {
    let mut layer = Layer::default();
    layer.fill(
        Rect {
            min: [0, 0],
            max: [1, 4],
        },
        STONE,
    );
    layer
}

/// A wall carried past a still body between the ends of a tick reaches it,
/// though it is clear of the body at both.
fn crossing(faults: Faults) -> bool {
    let sleeper = body([0., 1.25], 0.25);
    let carried = SourceMotion::Advance {
        previous: at(-6., 0.),
        current: at(6., 0.),
    };
    for end in [Endpoint::Start, Endpoint::End] {
        let jump = SourceMotion::Jump {
            previous: None,
            current: carried.placement(end).unwrap(),
        };
        ensure!(met(&wall(), jump, sleeper, Faults::NONE).is_empty());
    }
    let reached = met(&wall(), carried, sleeper, faults);
    ensure!(reached == [Part::cell([0, 0]), Part::cell([0, 1])]);
    true
}

#[test]
fn a_wall_carried_past_a_sleeper_between_the_ends_of_a_tick_reaches_it() {
    assert!(crossing(Faults::NONE));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_reach_of_the_end_alone_misses_the_sleeper_a_wall_crosses() {
    assert!(!crossing(Faults::of(&[Fault::EndpointsOnly])));
}

/// A layer that turns reaches a body at the middle of its turn that it is
/// clear of at both ends, and the reach holds the body wherever on the path
/// the layer is.
fn turning(faults: Faults) -> bool {
    let mut layer = Layer::default();
    layer.set([9, 0], STONE);
    layer.set([9, -1], STONE);
    let sleeper = body([10., 0.], 0.125);
    let turn = SourceMotion::Advance {
        previous: turned(-45.),
        current: turned(45.),
    };
    for end in [Endpoint::Start, Endpoint::End] {
        let jump = SourceMotion::Jump {
            previous: None,
            current: turn.placement(end).unwrap(),
        };
        ensure!(met(&layer, jump, sleeper, Faults::NONE).is_empty());
    }
    ensure!(met(&layer, turn, sleeper, faults) == [Part::cell([9, -1]), Part::cell([9, 0])]);
    // Wherever the layer is on its turn and on its way, every corner of the
    // body is inside the reach.
    let moving = SourceMotion::Advance {
        previous: Pose {
            translation: Vec3::new(-3., 0.5, 2.),
            ..turned(-80.)
        },
        current: Pose {
            translation: Vec3::new(4., -1.5, 2.),
            ..turned(70.)
        },
    };
    let Ok(Reach::Path(reach)) = moving.reach_with(OWNER, sleeper, faults) else {
        return false;
    };
    for (turn, way) in (0..=16).flat_map(|turn| (0..=16).map(move |way| (turn, way))) {
        let (turn, way) = (f64::from(turn) / 16., f64::from(way) / 16.);
        let angle = (-80. + 150. * turn).to_radians();
        let shift = [-3. + 7. * way, 0.5 - 2. * way, 2.];
        for corner in 0..8 {
            let p = [0, 1, 2].map(|a| {
                let (lo, hi) = (
                    [sleeper.min.x, sleeper.min.y, sleeper.min.z][a],
                    [sleeper.max.x, sleeper.max.y, sleeper.max.z][a],
                );
                f64::from(if corner >> a & 1 == 0 { lo } else { hi }) - shift[a]
            });
            // The turn undone.
            let local = [
                p[0] * angle.cos() + p[1] * angle.sin(),
                -p[0] * angle.sin() + p[1] * angle.cos(),
                p[2],
            ];
            let (lo, hi) = (reach.min, reach.max);
            let inside = (0..3).all(|a| {
                f64::from([lo.x, lo.y, lo.z][a]) <= local[a]
                    && local[a] <= f64::from([hi.x, hi.y, hi.z][a])
            });
            ensure!(inside);
        }
    }
    true
}

#[test]
fn a_layer_that_turns_reaches_a_sleeper_it_is_clear_of_at_both_ends() {
    assert!(turning(Faults::NONE));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_reach_of_the_chord_misses_the_middle_of_a_turn() {
    assert!(!turning(Faults::of(&[Fault::ChordOnly])));
}

/// A reach is rounded outward: the body is inside it in exact arithmetic.
fn outward(faults: Faults) -> bool {
    for step in 0..200 {
        let x = 0.1 + step as f32 * 0.37;
        let carried = SourceMotion::Advance {
            previous: at(x, 0.3),
            current: at(x, 0.3),
        };
        let sleeper = body([x * 3.1, 0.7], 0.05);
        let Ok(Reach::Path(reach)) = carried.reach_with(OWNER, sleeper, faults) else {
            return false;
        };
        let exact = |v: f32, shift: f32| f64::from(v) - f64::from(shift);
        ensure!(f64::from(reach.min.x) <= exact(sleeper.min.x, x));
        ensure!(f64::from(reach.max.x) >= exact(sleeper.max.x, x));
        ensure!(f64::from(reach.min.y) <= exact(sleeper.min.y, 0.3));
        ensure!(f64::from(reach.max.y) >= exact(sleeper.max.y, 0.3));
        // And no wider than a body's own size again.
        ensure!(reach.max.x - reach.min.x < 0.2);
    }
    true
}

#[test]
fn a_reach_is_rounded_outward() {
    assert!(outward(Faults::NONE));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_reach_rounded_to_nearest_leaves_a_body_outside() {
    assert!(!outward(Faults::of(&[Fault::WindowInward])));
}

/// A jump gives the body's window at each end and nothing between; a first
/// appearance has one end.
fn jumped(faults: Faults) -> bool {
    let sleeper = body([0., 1.25], 0.25);
    let window = |x: [f32; 2]| Window {
        min: Vec3::new(x[0], 1., -0.25),
        max: Vec3::new(x[1], 1.5, 0.25),
    };
    let holds = |outer: Window, inner: Window| {
        let within = |a: Vec3, b: Vec3| a.x <= b.x && a.y <= b.y && a.z <= b.z;
        let slack = (outer.max.x - outer.min.x) - (inner.max.x - inner.min.x);
        within(outer.min, inner.min) && within(inner.max, outer.max) && slack < 0.001
    };
    let jump = SourceMotion::Jump {
        previous: Some(at(-6., 0.)),
        current: at(6., 0.),
    };
    // No part between the ends is met: there is no transit.
    ensure!(met(&wall(), jump, sleeper, faults).is_empty());
    let Ok(Reach::Ends {
        old: Some(old),
        new,
    }) = jump.reach_with(OWNER, sleeper, faults)
    else {
        eprintln!("not held: a jump has two ends");
        return false;
    };
    ensure!(holds(old, window([5.75, 6.25])) && holds(new, window([-6.25, -5.75])));
    let first = SourceMotion::Jump {
        previous: None,
        current: at(6., 0.),
    };
    let appeared = first.reach_with(OWNER, sleeper, faults).unwrap();
    ensure!(matches!(appeared, Reach::Ends { old: None, new: there } if there == new));
    ensure!(SourceMotion::Fixed.reach(OWNER, sleeper) == Ok(Reach::Path(sleeper)));
    ensure!(first.placement(Endpoint::Start).is_none());
    ensure!(first.relative(Endpoint::End, [6.5, 2., 0.]) == Some([0.5, 2., 0.]));
    ensure!(first.relative(Endpoint::Start, [6.5, 2., 0.]).is_none());
    true
}

#[test]
fn a_jump_gives_its_two_ends_apart_and_a_first_appearance_one() {
    assert!(jumped(Faults::NONE));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_jump_swept_between_its_ends_meets_what_it_passed_over() {
    assert!(!jumped(Faults::of(&[Fault::JumpSwept])));
}

/// A motion that is no rigid path at unit scale is refused by its check, by
/// its reach and by a revision, before anything is kept.
fn no_path(faults: &[Fault]) -> bool {
    let refusal = Err(SourceError::Trajectory { owner: OWNER });
    let grown = Pose {
        scale: Vec3::new(2., 2., 2.),
        ..Pose::IDENTITY
    };
    let lost = at(f32::NAN, 0.);
    let slack = Pose {
        rotation: Quat {
            x: 0.,
            y: 0.,
            z: 0.,
            w: 0.5,
        },
        ..Pose::IDENTITY
    };
    for bad in [grown, lost, slack] {
        for motion in [
            SourceMotion::Advance {
                previous: Pose::IDENTITY,
                current: bad,
            },
            SourceMotion::Advance {
                previous: bad,
                current: Pose::IDENTITY,
            },
            SourceMotion::Jump {
                previous: Some(bad),
                current: Pose::IDENTITY,
            },
        ] {
            ensure!(motion.check(OWNER) == refusal);
            ensure!(motion.reach(OWNER, body([0., 0.], 1.)).map(|_| ()) == refusal);
            let layer = wall();
            let (mut edits, mut watch) = (TileEdits::of(&layer), TileWatch::default());
            watch.observe(OWNER, &layer, &mut edits).unwrap();
            let source = RigidTiles {
                layer: &layer,
                edits: &edits,
                watch: &watch,
                binding: binding(),
                motion,
            };
            let (mut seen, mut budget) = (None, ample().seeded(faults));
            let refused = source.revise(&mut seen, &mut budget, &mut |_| {});
            ensure!(refused.map(|_| ()) == refusal);
            ensure!(seen.is_none() && budget == ample().seeded(faults));
        }
    }
    let far = at(f32::MAX, 0.);
    let away = SourceMotion::Advance {
        previous: at(-f32::MAX, 0.),
        current: far,
    };
    ensure!(away.check(OWNER) == Ok(()));
    ensure!(away.reach(OWNER, body([-f32::MAX, 0.], 1.)).map(|_| ()) == refusal);
    let unordered = Window {
        min: Vec3::ONE,
        max: Vec3::ZERO,
    };
    ensure!(
        SourceMotion::Fixed.reach(OWNER, unordered) == Err(SourceError::Window { owner: OWNER })
    );
    true
}

#[test]
fn a_motion_that_is_no_rigid_path_is_refused_before_anything_is_kept() {
    assert!(no_path(&[]));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_motion_taken_unchecked_is_kept_by_a_revision() {
    assert!(!no_path(&[Fault::PathUnchecked]));
}

/// A platform that rises under a still body is met from above, as one a
/// body falls onto is; a body it overtakes from below is not held.
fn carried_platform(faults: Faults) -> bool {
    let mut layer = Layer::default();
    layer.set(
        [0, 0],
        Cell {
            tile: 2,
            flags: ONE_WAY,
        },
    );
    let rising = SourceMotion::Advance {
        previous: at(0., 0.),
        current: at(0., 0.125),
    };
    let receipt = receipt(&layer, rising);
    let plank = receipt
        .part(Part::cell([0, 0]), &mut ample())
        .unwrap()
        .unwrap();
    let meets = |motion: SourceMotion, from: f64, to: f64, held: bool| {
        let lowest = [[0.5, from, 0.], [0.5, to, 0.]];
        let approach = motion.approach_with(lowest, held, 0.005, faults).unwrap();
        plank.supports(3, approach)
    };
    // Still in the world, a hair over the top: the platform comes up to it.
    ensure!(meets(rising, 1.0625, 1.0625, false));
    // Rising with the platform, and faster: nothing comes down onto it.
    ensure!(!meets(rising, 1.0625, 1.1875, false) && !meets(rising, 1.0625, 1.5, false));
    // Under the top, the platform passes it by; resting on it, it is held.
    ensure!(!meets(rising, 0.5, 0.5, false) && meets(rising, 0.9975, 1.125, true));
    ensure!(
        meets(SourceMotion::Fixed, 1.5, 1.25, false)
            && !meets(SourceMotion::Fixed, 1.25, 1.5, false)
    );
    // Across a jump nothing descends: only what rested is held.
    let jump = SourceMotion::Jump {
        previous: Some(at(0., 3.)),
        current: at(0., 0.),
    };
    ensure!(!meets(jump, 4.5, 1.0625, false) && meets(jump, 4., 0.9975, true));
    true
}

#[test]
fn a_platform_that_rises_under_a_still_body_is_met_from_above() {
    assert!(carried_platform(Faults::NONE));
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_approach_measured_in_the_world_misses_a_rising_platform() {
    assert!(!carried_platform(Faults::of(&[Fault::WorldApproach])));
}

/// What a game saves of a moving layer a step reads: its motion over the
/// tick, the record of its writes, and the receipt the step accepted.
#[derive(Clone, PartialEq, Data)]
struct Stage {
    tick: u32,
    motion: SourceMotion,
    edits: TileEdits,
    receipt: Option<TileReceipt>,
}
components! { resources: [Stage] }

struct Play;
impl Game for Play {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_tiles::list())
            .list(list())
            .paged::<Layer>()
    }
    fn setup(w: &mut World, _: &()) {
        let mut layer = Layer::default();
        layer.fill(
            Rect {
                min: [0, 0],
                max: [6, 1],
            },
            STONE,
        );
        w.insert_resource(Stage {
            tick: 0,
            motion: SourceMotion::Jump {
                previous: None,
                current: at(3., 0.),
            },
            edits: TileEdits::of(&layer),
            receipt: None,
        });
        w.insert_resource(layer);
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        let tick = {
            let mut stage = w.resource_mut::<Stage>();
            let previous = stage.motion.placement(Endpoint::End).unwrap();
            let current = at(previous.translation.x - 0.125, 0.);
            stage.motion = SourceMotion::Advance { previous, current };
            stage.tick += 1;
            stage.tick
        };
        if tick == 4 {
            w.resource_mut::<Layer>().set([2, 0], Cell::EMPTY);
        }
    }
}

/// The boundary of a tick as an adapter runs it: observe, revise, keep.
fn boundary(sim: &mut Sim, watch: &mut TileWatch) -> (SourceMotion, bool, Vec<Change>) {
    sim.edit(|w| {
        let layer = w.resource::<Layer>().clone();
        let mut stage = w.resource_mut::<Stage>();
        watch.observe(OWNER, &layer, &mut stage.edits).unwrap();
        let source = RigidTiles {
            layer: &layer,
            edits: &stage.edits,
            watch: &*watch,
            binding: binding(),
            motion: stage.motion,
        };
        let (mut seen, mut changes) = (stage.receipt.clone(), Vec::new());
        let known = source
            .revise(&mut seen, &mut ample(), &mut |c| changes.push(c))
            .unwrap();
        let motion = source.motion();
        stage.edits.settle(seen.as_ref().unwrap());
        stage.receipt = seen;
        (motion, known, changes)
    })
}

/// A loaded game gives a step what the game that saved gives it.
fn reopened(lose_the_start: bool) -> bool {
    let mut sim = Sim::new::<Play>((), 23, Identity::default()).unwrap();
    let mut watch = TileWatch::default();
    sim.step(3);
    let (appeared, known, changes) = boundary(&mut sim, &mut watch);
    ensure!(!known && changes.is_empty());
    ensure!(
        appeared
            == SourceMotion::Advance {
                previous: at(2.75, 0.),
                current: at(2.625, 0.)
            }
    );
    // A tick removes a tile; the game observes it and saves before its step.
    sim.step(1);
    sim.edit(|w| {
        let layer = w.resource::<Layer>().clone();
        let mut stage = w.resource_mut::<Stage>();
        watch.observe(OWNER, &layer, &mut stage.edits).unwrap();
        if lose_the_start {
            let current = stage.motion.placement(Endpoint::End).unwrap();
            stage.motion = SourceMotion::Jump {
                previous: None,
                current,
            };
        }
    });
    ensure!(sim.world().resource::<Stage>().edits.pending() == 1);
    let saved = sim.save();
    let mut loaded = Sim::load::<Play>(&saved).unwrap();
    ensure!(loaded.save() == saved);
    let mut results = Vec::new();
    for (game, mut watch) in [(&mut sim, watch), (&mut loaded, TileWatch::default())] {
        let (motion, known, changes) = boundary(game, &mut watch);
        // The advance of the tick is still pending in both.
        ensure!(
            motion
                == SourceMotion::Advance {
                    previous: at(2.625, 0.),
                    current: at(2.5, 0.)
                }
        );
        ensure!(
            known
                && changes.iter().map(|c| c.part.as_cell()).collect::<Vec<_>>()
                    == [[1, 0], [2, 0], [3, 0]]
        );
        ensure!(game.world().resource::<Stage>().edits.pending() == 0);
        results.push((changes, data::encode(&*game.world().resource::<Stage>())));
        game.step(2);
        ensure!(boundary(game, &mut watch).2.is_empty());
    }
    ensure!(results[0] == results[1]);
    ensure!(sim.save() == loaded.save());
    true
}

#[test]
fn a_loaded_game_gives_a_step_the_motion_the_record_and_the_receipt_it_saved() {
    assert!(reopened(false));
}

#[test]
fn seeded_a_start_placement_not_saved_is_seen() {
    assert!(!reopened(true));
}
