use super::*;

// A half-unit descent records a topple. Vibration on one support must
// not renew the clock. The absolute horizon also catches an unending fall.
const AFTER_TOPPLE: u32 = 2400;
const ASLEEP_BY: u32 = 14_400;
const HOLD: u32 = 600;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Miss {
    Unsupported,
    Deadline,
    Solver,
    BrokenHold,
}

pub(super) struct Sleep {
    marks: Vec<Vec3>,
    pub(super) last_topple: u32,
    last_drive: u32,
    since: Option<(u32, Vec<Pose>)>,
    result: Option<Result<(), &'static str>>,
}

impl Sleep {
    pub(super) fn new(poses: &[Pose]) -> Self {
        Self {
            marks: poses.iter().map(|p| p.translation).collect(),
            last_topple: 0,
            last_drive: 0,
            since: None,
            result: None,
        }
    }

    fn observe(&mut self, tick: u32, poses: &[Pose], at_rest: bool, driven: bool, inclined: bool) {
        if self.result.is_some() {
            return;
        }
        for (mark, pose) in self.marks.iter_mut().zip(poses) {
            let at = pose.translation;
            mark.y = mark.y.max(at.y);
            // Once a ball rolls down the incline, its progress toward the
            // stop can span many radii while losing less than one in height.
            if mark.y - at.y >= 0.5 || (inclined && mark.x - at.x >= 0.5) {
                *mark = at;
                self.last_topple = tick;
            }
        }
        if driven {
            self.last_drive = tick;
            return;
        }
        if let Some((start, held)) = &self.since {
            if !at_rest || poses != held.as_slice() {
                self.result = Some(Err("woke or moved during hold"));
            } else if tick - start == HOLD {
                self.result = Some(Ok(()));
            }
        } else if at_rest {
            self.since = Some((tick, poses.to_vec()));
        } else if tick - self.last_topple.max(self.last_drive) >= AFTER_TOPPLE {
            self.result = Some(Err("awake after last topple"));
        } else if tick >= ASLEEP_BY {
            self.result = Some(Err("never settled"));
        }
    }

    pub(super) fn read(&mut self, stack: &Stack, sim: &Sim, tick: u32, poses: &[Pose]) {
        let at_rest = stack.bodies.iter().all(|&(e, _)| {
            let v = sim.world().require::<Velocity>(e);
            v.flags == FLAG_ASLEEP && speeds(&v) == (0., 0.)
        });
        self.observe(
            tick,
            poses,
            at_rest,
            stack.moving && tick <= 20,
            stack.ground.len() == 2,
        );
    }

    pub(super) fn first_sleep(&self) -> Option<u32> {
        self.since.as_ref().map(|p| p.0)
    }

    pub(super) fn finish(
        &mut self,
        stack: &Stack,
        sim: &mut Sim,
        mut tick: u32,
        column: &mut Option<Column>,
        seed: u32,
    ) -> Option<Miss> {
        let support = stack.ground[0].0;
        let mut start = Vec::new();
        let mut clamps = 0;
        let mut peak_energy = 0f64;
        let mut max_travel = 0f32;
        loop {
            if self.result == Some(Ok(())) {
                return None;
            }
            if let Some(Err(reason)) = self.result {
                if reason == "woke or moved during hold" {
                    println!("{DIMENSION}D seed={seed} broke the 600-tick hold at {tick}");
                    return Some(Miss::BrokenHold);
                }
                if tick >= ASLEEP_BY {
                    break;
                }
            }
            tick += 1;
            stack.advance(sim, tick);
            let poses = stack.poses(sim);
            if let Some(c) = column {
                c.read(tick, &poses, sim.world().require::<Transform>(support).0);
            }
            if self.result.is_some()
                && stack.bodies.iter().all(|&(e, _)| {
                    let v = sim.world().require::<Velocity>(e);
                    v.flags == FLAG_ASLEEP && speeds(&v) == (0., 0.)
                })
            {
                println!(
                    "{DIMENSION}D seed={seed} slept after the witness deadline at tick {tick}"
                );
                return Some(Miss::Deadline);
            }
            self.read(stack, sim, tick, &poses);
            if tick == ASLEEP_BY - HOLD {
                start = poses;
                clamps = sim.world().resource::<SolverDiagnostics>().clamped_ccd;
            } else if (ASLEEP_BY - HOLD + 1..=ASLEEP_BY).contains(&tick) {
                let energy = stack
                    .bodies
                    .iter()
                    .map(|&(e, _)| {
                        f64::from(kinetic(sim.world(), e))
                            / f64::from(sim.world().require::<Mass>(e).inv_mass)
                    })
                    .sum::<f64>();
                assert!(energy.is_finite());
                peak_energy = peak_energy.max(energy);
                for (pose, from) in poses.iter().zip(&start) {
                    max_travel = max_travel.max((pose.translation - from.translation).length());
                }
            }
        }
        let ground = sim.world().require::<Transform>(support).0;
        let Shape::Box { half } = stack.ground[0].1 else {
            unreachable!("drawn floor")
        };
        let off_edge = stack.poses(sim).iter().any(|pose| {
            let at = ground
                .rotation
                .inverse()
                .rotate(pose.translation - ground.translation);
            at.y < -1. && (at.x.abs() > half.x || at.z.abs() > half.z)
        });
        let cause = if off_edge {
            Miss::Unsupported
        } else {
            Miss::Solver
        };
        let added_clamps = sim.world().resource::<SolverDiagnostics>().clamped_ccd - clamps;
        println!("{DIMENSION}D seed={seed} sleep miss={cause:?} tick={tick} last_600_peak_ke={peak_energy:.9e} max_travel={max_travel:.9e} sweep_clamps={added_clamps}");
        Some(cause)
    }
}

// Replay the same draw and time limits. Only the contact mode changes.
pub(super) fn check_discrete_control(seed: u32) {
    let mut sim = scene();
    let stack = sim.edit(|w| {
        let stack = Stack::draw(w, seed);
        for &(e, _) in &stack.bodies {
            let mut rigid = *w.require::<Rigid>(e);
            assert_eq!(rigid.ccd_mode, CcdMode::SWEPT);
            rigid.ccd_mode = CcdMode::SPECULATIVE;
            set(w, e, rigid);
        }
        stack
    });
    let mut sleep = Sleep::new(&stack.poses(&sim));
    let miss = sleep.finish(&stack, &mut sim, 0, &mut None, seed);
    assert_eq!(
        miss, None,
        "{DIMENSION}D seed={seed}: discrete sleep control"
    );
    println!(
        "{DIMENSION}D seed={seed} discrete control slept at {} and held for {HOLD} ticks",
        sleep.first_sleep().unwrap()
    );
}

#[test]
fn persistent_normal_bias_misses_the_sleep_deadline() {
    for residual in [None, Some(0.1)] {
        let mut sim = scene();
        let stack = sim.edit(|w| {
            let stack = Stack::draw(w, 0);
            w.capability_mut::<Tier>().state.2.probe.residual_bias = residual;
            stack
        });
        let mut sleep = Sleep::new(&stack.poses(&sim));
        for tick in 1..=AFTER_TOPPLE {
            stack.advance(&mut sim, tick);
            sleep.read(&stack, &sim, tick, &stack.poses(&sim));
            if sleep.result.is_some() {
                break;
            }
        }
        let result = sleep
            .result
            .expect("the control has a verdict by the deadline");
        let expected = if residual.is_none() {
            Ok(())
        } else {
            Err("awake after last topple")
        };
        assert_eq!(result, expected);
    }
}

#[test]
fn a_new_topple_renews_the_deadline_and_a_wake_breaks_the_hold() {
    let high = [Pose::IDENTITY];
    let mut low = high;
    low[0].translation.y -= 0.5;
    let mut sleep = Sleep::new(&high);
    sleep.observe(AFTER_TOPPLE - 1, &low, false, false, false);
    sleep.observe(AFTER_TOPPLE, &low, false, false, false);
    assert_eq!(sleep.result, None);
    sleep.observe(2 * AFTER_TOPPLE - 1, &low, true, false, false);
    sleep.observe(2 * AFTER_TOPPLE, &low, false, false, false);
    assert_eq!(sleep.result, Some(Err("woke or moved during hold")));
}

// A level frictionless floor translating along its face supplies no work.
// Its prescribed motion nevertheless keeps the touching island awake.
#[test]
fn piles_on_continuously_translating_support_gain_no_energy() {
    for seed in 0..4 {
        let mut draw = Draw(1747 + seed * 7919);
        let count = 2 + seed as usize;
        let ratio = 1. + draw.next(5) as f32;
        let travel = if seed % 2 == 0 { 1. / 64. } else { -1. / 64. };
        let mut sim = scene();
        let (floor, bodies) = sim.edit(|w| {
            let (floor, bodies) = stack(w, 1, count, false);
            let mut k = *w.require::<Rigid>(floor);
            k.motion_kind = MotionKind::KINEMATIC;
            set(w, floor, k);
            for &e in std::iter::once(&floor).chain(&bodies) {
                w.insert(
                    e,
                    Material {
                        friction: 0.,
                        restitution: 0.,
                    },
                );
            }
            if seed % 2 == 1 {
                for &e in &bodies {
                    w.insert(e, Collider::new(circle(0.5)));
                }
            }
            column_load(w, bodies[count - 1], ratio, 3.5);
            (floor, bodies)
        });
        // Initially every adjacent surface just touches. Gravity can release
        // energy as the stack compresses or topples; charge its height change.
        let heights: Vec<_> = bodies
            .iter()
            .map(|&e| sim.world().require::<Transform>(e).0.translation.y)
            .collect();
        let gained = |s: &Sim| -> f64 {
            bodies
                .iter()
                .enumerate()
                .map(|(i, &e)| {
                    let mass = if i + 1 == count { ratio } else { 1. };
                    let y = s.world().require::<Transform>(e).0.translation.y;
                    f64::from(mass)
                        * (f64::from(kinetic(s.world(), e))
                            + 3.5 * (f64::from(y) - f64::from(heights[i])))
                })
                .sum()
        };
        let mut peak = f64::NEG_INFINITY;
        for tick in 1..=600 {
            sim.edit(|w| {
                let mut pose = w.require::<Transform>(floor).0;
                pose.translation.x = tick as f32 * travel;
                w.insert(floor, KinematicTarget { active: 1, pose });
            });
            sim.step(1);
            assert_eq!(
                sim.world().require::<Transform>(floor).0.translation.x,
                tick as f32 * travel
            );
            assert!(bodies
                .iter()
                .all(|&e| sim.world().require::<Velocity>(e).flags != FLAG_ASLEEP));
            let energy = gained(&sim);
            assert!(energy.is_finite());
            peak = peak.max(energy);
        }
        let total_mass = f64::from((count - 1) as f32 + ratio);
        println!(
            "{DIMENSION}D moving seed={seed} bodies={count} load={ratio} peak specific energy change={}",
            peak / total_mass
        );
        assert!(peak <= 1e-6 * total_mass);
        sim.edit(|w| velocity(w, bodies[0], 0., 10.));
        assert!(
            gained(&sim) > 1e-6 * total_mass,
            "a spurious launch must fail"
        );
    }
}
