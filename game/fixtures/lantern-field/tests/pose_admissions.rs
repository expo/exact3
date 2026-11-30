//! Counts fallback admissions at each consumer, with the other readers warmed.
#![cfg(debug_assertions)]

use exact_game_collide::{self as collide, Cast, Collider, Filter, Shape};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::*;
use exact_game_spatial::{self as spatial, Grid, Spatial};
use exact_game_steer::{school_each, Limits, SchoolRule, Steer};

struct Field;

impl Grid for Field {
    const CELL: f32 = 2.0;
    const COARSE: u32 = 64;
}

impl Game for Field {
    type Args = u32;
    fn registration() -> Registration {
        collide::register::<Self>(Registration::new())
    }
    fn setup(w: &mut World, n: &u32) {
        for i in 0..*n {
            let pose = Pose {
                translation: Vec3::X * (2 * i) as f32,
                ..Pose::IDENTITY
            };
            w.spawn((
                Transform(pose),
                Collider::new(Shape::Sphere { radius: 0.25 }),
            ));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &u32) {}
}

fn count(w: &mut World, read: impl FnOnce(&mut World)) -> u64 {
    let before = w.pose_admissions();
    read(w);
    w.pose_admissions() - before
}

#[derive(Debug, PartialEq)]
struct Counts {
    collide: u64,
    spatial: u64,
    rebuild: u64,
    sweep: u64,
    school: u64,
}

fn tick(n: u32, moved: bool, rebuild_every_refresh: bool) -> Counts {
    let mut sim = Sim::new::<Field>(n, 1, Identity::default()).unwrap();
    let movers: Vec<_> = sim
        .world()
        .query::<&Transform>()
        .iter()
        .map(|(e, _)| e)
        .collect();
    sim.edit(|w| {
        collide::refresh(w);
        spatial::of(w);
    });
    sim.step(1);
    sim.edit(|w| {
        if moved {
            w.query::<&mut Transform>()
                .for_each(|mut t| t.0.translation.y += 0.125);
        }
        if rebuild_every_refresh {
            spatial::inject(w, spatial::Seed::RebuildEveryRefresh);
        }
        let collide = count(w, collide::refresh);
        let spatial = count(w, |w| {
            spatial::of(w);
        });
        let rebuild = count(w, |w| assert!(Spatial::rebuilt_equals(w)));
        let cast = Cast {
            shape: Shape::Sphere { radius: 0.25 },
            pose: Pose {
                translation: -Vec3::X,
                ..Pose::IDENTITY
            },
            motion: Vec3::X * (n / 8 * 2) as f32,
            filter: Filter::ALL,
        };
        let sweep = count(w, |w| {
            assert_eq!(collide::of(w).sweep_all(&cast).len(), (n / 8) as usize);
        });
        let rule = SchoolRule::new(2.5, 2, Limits::new(1.0, 1.0, 60));
        let mut out = vec![Steer::ZERO; movers.len()];
        let school = count(w, |w| {
            school_each(&spatial::of(w), &movers, &rule, &mut out)
        });
        Counts {
            collide,
            spatial,
            rebuild,
            sweep,
            school,
        }
    })
}

#[test]
fn admissions_follow_the_rows_each_reader_consumes() {
    for n in [1_000, 8_000] {
        for moved in [false, true] {
            let all = u64::from(n);
            let selected = if moved { all } else { 0 };
            let actual = tick(n, moved, false);
            println!("{n} moved={moved} {actual:?}");
            assert_eq!(
                actual,
                Counts {
                    collide: selected,
                    spatial: selected,
                    rebuild: all,
                    sweep: all / 8,
                    school: all
                }
            );
        }
    }
}

#[test]
fn seeded_full_refresh_exceeds_the_idle_admission_bound() {
    assert_eq!(tick(1_000, false, true).spatial, 1_000);
}
