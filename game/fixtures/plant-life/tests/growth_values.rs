//! The picture's values at growth boundaries against the former float definition.
#![cfg(debug_assertions)]
mod support;
use exact_game_3d::{ModelLook, Solid};
use exact_game_core::math::{sin_cos, sqrt, Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_plant_life::{balance, garden, gardener, look, picture, *};
use exact_game_render_core::Place;
use support::Garden;

struct Still<const STALE: bool, const SHIFT: i64 = 0>;
impl<const STALE: bool, const SHIFT: i64> Game for Still<STALE, SHIFT> {
    type Args = Args;
    fn registration() -> Registration {
        Drawn::registration()
    }
    fn setup(w: &mut World, args: &Args) {
        Drawn::setup(w, args);
    }
    fn tick(_: &mut World, _: &Input, _: &Args) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        if STALE {
            picture::seed_stale_growth(w, p);
        } else if SHIFT != 0 {
            picture::seed_shifted_growth(w, p, SHIFT);
        } else {
            picture::present(w, p);
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Data)]
struct PartOf {
    owner: Entity,
    part: u8,
}
fn stepped(at: u64, since: u64, span: u64) -> f32 {
    ((at.saturating_sub(since) as f32 / span as f32).clamp(0.0, 1.0) * 32.0).floor() / 32.0
}
fn values(s: &Sim, entity: Entity, frame: Pose, pieces: &[look::Piece]) -> bool {
    pieces.iter().enumerate().all(|(part, piece)| {
        let owner = Owner::Instance {
            scope: (0, entity.index),
            key: data::encode(&PartOf {
                owner: entity,
                part: part as u8,
            })
            .into(),
        };
        s.looks().row::<Place>(&owner).map(|(v, _)| v) == Some(&Place(frame.compose(piece.pose())))
            && match piece {
                look::Piece::Model(_, m) => {
                    s.looks().row::<ModelLook>(&owner).map(|(v, _)| v) == Some(m)
                }
                look::Piece::Part(p) => {
                    s.looks().row::<Solid>(&owner).map(|(v, _)| v) == Some(&p.solid())
                }
            }
    })
}
fn first_tick(span: u64, step: u64) -> u64 {
    let (mut low, mut high) = (0, span);
    while low < high {
        let at = low + (high - low) / 2;
        if stepped(at, 0, span) < step as f32 / 32.0 {
            low = at + 1;
        } else {
            high = at;
        }
    }
    low
}

fn crop_values(g: &Garden, plant: Entity, fruit: Entity) -> [bool; 2] {
    let r = g.r();
    let now = g.sim.tick().0 + r.resource::<GardenClock>().away;
    let p = r.require::<Plant>(plant);
    let frame = look::plant_frame(garden::plant_anchor(p.tile), p.tile);
    let progress = if p.stage == garden::MATURE {
        0.0
    } else {
        stepped(now, p.planted, p.grow) * 4.0 - f32::from(p.stage)
    };
    let plant_matches = values(
        &g.sim,
        plant,
        frame,
        &look::plant(p.kind, p.stage, progress, p.watered),
    );
    let f = r.require::<Fruit>(fruit);
    let fruit_frame = Pose {
        translation: frame
            .compose(Pose {
                translation: look::fruit_offset(f.kind, f.slot),
                ..Pose::IDENTITY
            })
            .translation,
        ..Pose::IDENTITY
    };
    let piece = look::fruit(
        f.kind,
        f.ripe,
        f.muts,
        sqrt(f.weight / balance::crop(f.kind).weight),
        stepped(now, f.set_at, f.ripe_at - f.set_at),
        0.0,
    );
    [plant_matches, values(&g.sim, fruit, fruit_frame, &[piece])]
}

fn boundaries(seed: bool, gesture: gardener::Gesture, long_span: Option<u64>) -> [bool; 3] {
    let mut matching = [true; 3];
    let args = Args::default();
    let sim = if seed {
        Sim::new::<Still<true>>(args, 7, IDENTITY)
    } else {
        Sim::new::<Still<false>>(args, 7, IDENTITY)
    }
    .unwrap();
    let mut g = Garden::of(sim);
    g.sim.step(10_000);
    let mut ids = None;
    g.sim.edit(|w| {
        let plant = garden::plant(w, 1, [0, 0], 0);
        let fruit = garden::bear(w, Seeded::None, plant, 0, 0);
        ids = Some((plant, fruit, farm::gardener_entity(w)));
    });
    let (plant, fruit, gardener) = ids.unwrap();
    let tick = g.sim.tick().0;
    for watered in [false, true] {
        for boundary in 1u64..=32 {
            for side in [-1i64, 0, 1] {
                // Changing away on an already-presented world must replace its wake.
                for shift in [0, 517] {
                    let away = long_span.unwrap_or(0) + shift;
                    let growth = balance::seconds(u64::from(balance::crop(1).grow_s))
                        * if watered { 3 } else { 4 }
                        / 4;
                    let ripening = balance::seconds(u64::from(balance::crop(1).fruit_s))
                        * if watered { 3 } else { 4 }
                        / 4;
                    let growth = long_span.unwrap_or(growth);
                    let ripening = long_span.unwrap_or(ripening);
                    let elapsed = |span| first_tick(span, boundary).saturating_add_signed(side);
                    g.sim.edit(|w| {
                        w.resource_mut::<GardenClock>().away = away;
                        let p = &mut *w.require_mut::<Plant>(plant);
                        p.planted = tick + away - elapsed(growth);
                        p.grow = growth;
                        p.stage = (elapsed(growth) * 4 / growth).min(3) as u8;
                        p.watered = watered;
                        let f = &mut *w.require_mut::<Fruit>(fruit);
                        f.set_at = tick + away - elapsed(ripening);
                        f.ripe_at = f.set_at + ripening;
                        f.ripe = false;
                        f.watered = watered;
                        let who = &mut *w.require_mut::<Gardener>(gardener);
                        who.gesture = gesture;
                        who.began = Tick(tick - elapsed(who.gesture.ticks()));
                        w.require_mut::<Transform>(gardener).0.translation =
                            Vec3::new(-40.0, 0.0, 0.0);
                    });
                    g.sim.present(&Settings::default());
                    let r = g.r();
                    let [p, f] = crop_values(&g, plant, fruit);
                    matching[0] &= p;
                    matching[1] &= f;
                    let who = r.require::<Gardener>(gardener);
                    let t = stepped(tick, who.began.0, who.gesture.ticks());
                    let reach = sin_cos(t * core::f32::consts::PI).0;
                    let frame = Pose {
                        translation: r.require::<Transform>(gardener).0.translation,
                        rotation: Quat::from_axis_angle(Vec3::Y, who.heading),
                        ..Pose::IDENTITY
                    };
                    matching[2] &= values(
                        &g.sim,
                        gardener,
                        frame,
                        &look::gardener(
                            who.stride,
                            who.pace,
                            reach,
                            match gesture {
                                gardener::Gesture::Plant => look::Held::Seed,
                                gardener::Gesture::Water | gardener::Gesture::Refill => {
                                    look::Held::Can
                                }
                                gardener::Gesture::Feed => look::Held::Pouch,
                                _ => look::Held::Nothing,
                            },
                        ),
                    );
                }
            }
        }
    }
    matching
}
#[test]
fn every_boundary_draws_the_float_definition() {
    for gesture in [
        gardener::Gesture::Plant,
        gardener::Gesture::Water,
        gardener::Gesture::Harvest,
        gardener::Gesture::Feed,
        gardener::Gesture::Refill,
    ] {
        assert_eq!(boundaries(false, gesture, None), [true; 3], "{gesture:?}");
    }
}
#[test]
fn seeded_stale_step_with_correct_wake_is_refused() {
    for gesture in [gardener::Gesture::Water, gardener::Gesture::Harvest] {
        assert_eq!(boundaries(true, gesture, None), [false; 3]);
    }
}

#[test]
fn long_spans_draw_the_float_definition_at_each_threshold() {
    assert_eq!(
        boundaries(false, gardener::Gesture::Water, Some(1 << 27)),
        [true; 3]
    );
}

fn crops<const SHIFT: i64>() -> (Garden, Entity, Entity) {
    let sim = Sim::new::<Still<false, SHIFT>>(Args::default(), 7, IDENTITY).unwrap();
    let mut g = Garden::of(sim);
    let (plant, fruit) = g.sim.edit(|w| {
        let plant = garden::plant(w, 1, [0, 0], 0);
        (plant, garden::bear(w, Seeded::None, plant, 0, 0))
    });
    (g, plant, fruit)
}

fn set_span(w: &mut World, plant: Entity, fruit: Entity, start: u64, span: u64, stage: u8) {
    {
        let mut p = w.require_mut::<Plant>(plant);
        p.planted = start;
        p.grow = span;
        p.stage = stage;
    }
    let mut f = w.require_mut::<Fruit>(fruit);
    f.set_at = start;
    f.ripe_at = start + span;
}

fn crossing<const SHIFT: i64>(
    miss: bool,
    spans: &[u64],
    steps: &[u64],
) -> Option<(u64, u64, i32, [bool; 2])> {
    let (mut g, plant, fruit) = crops::<SHIFT>();
    if miss {
        g.sim.inject_present(PresentFault::MissTick);
    }
    for &span in spans {
        for &step in steps {
            let edge = first_tick(span, step);
            g.sim.edit(|w| {
                let away = span + 10;
                w.resource_mut::<GardenClock>().away = away;
                set_span(
                    w,
                    plant,
                    fruit,
                    w.tick().0 + away + 2 - edge,
                    span,
                    ((step - 1) / 8) as u8,
                );
            });
            for side in [-2, -1, 0] {
                if side != -2 {
                    g.sim.step(1);
                }
                let report = g.sim.present(&Settings::default());
                let matches = crop_values(&g, plant, fruit);
                if side == -1 && matches == [true; 2] && !miss {
                    assert_eq!(report.scopes_rerun, 1, "only the sky reads every tick");
                }
                if matches != [true; 2] {
                    return Some((span, step, side, matches));
                }
            }
        }
    }
    None
}

#[test]
fn plant_and_fruit_wake_at_the_first_tick_of_the_drawn_step() {
    assert_eq!(
        crossing::<0>(false, &[1024, 1 << 20, 1 << 24, 1 << 27], &[1, 16, 32]),
        None
    );
}

#[test]
fn missing_early_and_late_growth_wakes_are_refused() {
    let span = 1 << 27;
    let failed = |side| Some((span, 16, side, [false; 2]));
    assert_eq!(crossing::<0>(true, &[span], &[16]), failed(0));
    assert_eq!(crossing::<-1>(false, &[span], &[16]), failed(0));
    assert_eq!(crossing::<1>(false, &[span], &[16]), failed(-1));
}

#[test]
fn watering_and_away_time_move_the_next_growth_wake() {
    for miss_replacement in [false, true] {
        for (water, fruit_only, edge) in [(true, false, 27), (true, true, 27), (false, false, 25)] {
            let (mut g, plant, fruit) = crops::<0>();
            g.sim.edit(|w| {
                set_span(
                    w,
                    plant,
                    fruit,
                    0,
                    1024,
                    if fruit_only { garden::MATURE } else { 0 },
                )
            });
            g.sim.step(12);
            g.sim.present(&Settings::default());
            if miss_replacement {
                g.sim.inject_present(PresentFault::MissTick);
            }
            g.sim.edit(|w| {
                if water {
                    garden::water(w, plant, w.tick().0);
                } else {
                    farm::away(w, Seeded::None, 7).unwrap();
                }
            });
            let r = g.r();
            let away = r.resource::<GardenClock>().away;
            let (start, span) = if fruit_only {
                let f = r.require::<Fruit>(fruit);
                (f.set_at, f.ripe_at - f.set_at)
            } else {
                let p = r.require::<Plant>(plant);
                (p.planted, p.grow)
            };
            assert_eq!(start + first_tick(span, 1) - away, edge);
            for tick in [12, edge - 1, edge] {
                g.sim.step(tick - g.sim.tick().0);
                g.sim.present(&Settings::default());
                let expected = if miss_replacement && tick == edge {
                    [water && fruit_only, water && !fruit_only]
                } else {
                    [true; 2]
                };
                assert_eq!(
                    crop_values(&g, plant, fruit),
                    expected,
                    "water={water}, fruit_only={fruit_only}, tick={tick}"
                );
            }
        }
    }
}
