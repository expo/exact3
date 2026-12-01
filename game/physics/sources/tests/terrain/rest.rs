//! Support after a revision, with the old manifold accepted before the change.
use super::*;

include!("rest_cases.rs");

#[derive(Default)]
struct Counts(BTreeMap<String, (usize, usize)>);
impl Counts {
    fn check(
        &mut self,
        seed: usize,
        law: &str,
        scene: impl std::fmt::Debug,
        result: Result<(), String>,
    ) {
        let count = self.0.entry(law.to_owned()).or_default();
        count.0 += 1;
        if let Err(why) = result {
            count.1 += 1;
            eprintln!("seed={seed} law={law} {scene:?} {why}");
        }
    }
    fn finish(self) {
        let mut failed = 0;
        for (law, (cases, failures)) in self.0 {
            eprintln!("law={law} cases={cases} failures={failures}");
            failed += failures;
        }
        assert_eq!(failed, 0);
    }
}
#[test]
#[ignore = "the full terrain draw runs hourly"]
fn wide() {
    let mut counts = Counts::default();
    for (i, seed) in [17, 103, 811, 212, 42].into_iter().enumerate() {
        for (field, flags) in [(false, ONE_WAY), (false, SOLID), (true, 0)] {
            if field && !SPATIAL {
                continue;
            }
            for change in [
                Change::Jump,
                Change::Neighbor,
                Change::Shared,
                Change::Adjacency,
                Change::Sample,
                Change::Friction,
                Change::Restitution,
                Change::On,
                Change::Touches,
            ] {
                if change == Change::Sample && !field
                    || field
                        && matches!(
                            change,
                            Change::Neighbor | Change::Shared | Change::Adjacency
                        )
                {
                    continue;
                }
                for n in [1, if seed == 811 { 4 } else { 2 + (seed + i) % 3 }] {
                    counts.check(
                        seed,
                        &format!("{change:?}"),
                        (field, flags, n),
                        rest(sim(), seed, field, flags, n, change, false),
                    );
                }
            }
        }
        for field in [false, true] {
            if !field || SPATIAL {
                counts.check(seed, "Travel", field, travel(sim, field, i % 4));
            }
        }
    }
    slides::successive_seams_and_lateral_hits(&mut counts);
    counts.finish();
}

#[test]
fn resting_ground_survives_revision_and_travel() {
    for change in [
        Change::Jump,
        Change::Shared,
        Change::Friction,
        Change::Adjacency,
    ] {
        let stack = if change == Change::Adjacency { 4 } else { 1 };
        rest(sim(), 17, false, ONE_WAY, stack, change, false).unwrap();
    }
    travel(sim, false, 0).unwrap();
}

#[path = "slides.rs"]
mod slides;

#[test]
fn seeded_removal_of_the_resting_support() {
    for change in [
        Change::Jump,
        Change::Shared,
        Change::Adjacency,
        Change::Neighbor,
        Change::Friction,
        Change::Restitution,
        Change::On,
        Change::Touches,
    ] {
        assert!(rest(sim(), 17, false, ONE_WAY, 1, change, true).is_err());
    }
    if SPATIAL {
        assert!(rest(sim(), 17, true, 0, 1, Change::Sample, true).is_err());
    }
}

#[test]
fn cleared_manifolds_release_the_saved_names() {
    let mut s = sim();
    let (owner, mover) = s.edit(|w| (w.spawn(()), body(w, -2.5, 1.2, 2, circle(0.2))));
    let mut f = Floor::new(&draw(-3, 3, ONE_WAY), owner);
    let fixed = src::SourceMotion::Fixed;
    let tick =
        |s: &mut Sim, f: &mut Floor| s.edit(|w| f.step(w, false, fixed, &mut ample())).unwrap();
    tick(&mut s, &mut f);
    let rows = |s: &Sim| {
        s.world()
            .resource::<SavedGround>()
            .iter()
            .next()
            .unwrap()
            .slots
            .rows()
    };
    assert_eq!(rows(&s), 2);
    s.edit(|w| {
        begin_cold_rebuild(w);
        let mut p = w.require::<Transform>(mover).0;
        p.translation.y = 5.;
        w.insert(mover, Transform(p));
    });
    tick(&mut s, &mut f);
    assert_eq!(rows(&s), 0);
}

#[test]
fn a_replaced_receipt_or_released_slot_takes_a_fresh_approach() {
    use src::rigid::{Change as PartChange, RigidSource, RigidTiles, SourceError, TileReceipt};
    struct Replaced<'a>(RigidTiles<'a>);
    impl RigidSource for Replaced<'_> {
        type Receipt = TileReceipt;
        fn binding(&self) -> src::Binding {
            self.0.binding()
        }
        fn motion(&self) -> src::SourceMotion {
            self.0.motion()
        }
        fn revise(
            &self,
            seen: &mut Option<TileReceipt>,
            budget: &mut src::Budget,
            each: &mut dyn FnMut(PartChange),
        ) -> Result<bool, SourceError> {
            *seen = None;
            self.0.revise(seen, budget, each)
        }
    }
    for replace in [false, true] {
        let mut s = sim();
        let (owner, mover) = s.edit(|w| (w.spawn(()), body(w, -2.5, 1.2, 2, circle(0.2))));
        let mut f = Floor::new(&draw(-3, 3, ONE_WAY), owner);
        let motion = src::SourceMotion::Fixed;
        let binding = src::Binding {
            collider: owner,
            root: None,
            on: 1,
            touches: !0,
            friction: 0.,
            restitution: 0.,
        };
        s.edit(|w| f.bound_step(w, false, binding, motion, &mut ample()))
            .unwrap();
        assert_eq!(
            s.world()
                .resource::<SavedGround>()
                .iter()
                .next()
                .unwrap()
                .slots
                .rows(),
            2
        );
        if !replace {
            s.edit(|w| {
                f.bound_step(
                    w,
                    false,
                    src::Binding { on: 0, ..binding },
                    motion,
                    &mut ample(),
                )
            })
            .unwrap();
            assert_eq!(
                s.world()
                    .resource::<SavedGround>()
                    .iter()
                    .next()
                    .unwrap()
                    .slots
                    .rows(),
                0
            );
        }
        s.edit(|w| {
            let mut p = w.require::<Transform>(mover).0;
            p.translation.y = 1.198;
            w.insert(mover, Transform(p));
            velocity(w, mover, 0., 0.);
            if replace {
                let fresh = Replaced(RigidTiles {
                    binding,
                    motion,
                    layer: &f.layer,
                    edits: &f.edits,
                    watch: &f.watch,
                });
                sources::step(w, &mut [src::Input::TileSource(&fresh)], &mut ample())
            } else {
                f.bound_step(w, false, binding, motion, &mut ample())
            }
        })
        .unwrap();
        assert!(s.world().resource::<Metas>().0.is_empty());
        assert_eq!(
            s.world()
                .resource::<SavedGround>()
                .iter()
                .next()
                .unwrap()
                .slots
                .rows(),
            0
        );
    }
}

#[path = "corners.rs"]
mod corners;
