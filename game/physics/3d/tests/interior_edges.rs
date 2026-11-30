//! Bodies of every convex kind sliding, rolling, landing and resting across
//! the interior edges and vertices of tessellated surfaces, with and without
//! sweep, from rest to tunnelling speed.
//!
//! On a flat surface each run is compared tick by tick with the same body on
//! one slab: its position along its path, the lowest point of its support,
//! its velocity, its contact normals and the tick it stops. On a gently
//! curved valley each run is compared with a binary64 reference of the
//! faceted surface: its support's separation from it, its position against a
//! point sliding on the same facets, its energy against the bounds the facet
//! turns allow, and the normal velocity it gains at each crossing.
//!
//! Every failure is named by its run and its cause. A run that may keep a
//! failure is pinned in `PINNED` with its measure; a failure not pinned, or
//! larger than its pin, fails the check.
mod common;
use common::*;

#[path = "slide/cases.rs"]
mod cases;
use cases::*;

/// One failure: the surface, the run's index in its generated list, the
/// cause and how far past its tolerance the run went (a ratio above one).
#[derive(Clone, Debug)]
struct Failure {
    surface: &'static str,
    index: usize,
    case: Case,
    cause: &'static str,
    measure: f64,
    tick: usize,
}

#[derive(Default)]
struct Failures(Vec<Failure>);
impl Failures {
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        surface: &'static str,
        index: usize,
        case: &Case,
        cause: &'static str,
        error: f64,
        tolerance: f64,
        tick: usize,
    ) {
        if error > tolerance {
            self.0.push(Failure {
                surface,
                index,
                case: *case,
                cause,
                measure: error / tolerance,
                tick,
            });
        }
    }
    fn causes(&self) -> Vec<&'static str> {
        self.0.iter().map(|f| f.cause).collect()
    }
    /// The failures by body kind, sweep and cause, and each one.
    fn report(&self, accepted: usize) -> String {
        let mut by = std::collections::BTreeMap::<String, usize>::new();
        for f in &self.0 {
            let swept = if f.case.swept { "swept" } else { "unswept" };
            let key = format!("{} {} {} {}", f.surface, f.case.kind.name(), swept, f.cause);
            *by.entry(key).or_default() += 1;
        }
        let mut out = format!("{accepted} runs compared, {} failures\n", self.0.len());
        for (key, n) in by {
            out += &format!("  {key}: {n}\n");
        }
        for f in &self.0 {
            out += &format!(
                "  ({:?}, {}, {:?}, {:.3}) tick {} {:?}\n",
                f.surface, f.index, f.cause, f.measure, f.tick, f.case
            );
        }
        out
    }
}

/// The worst error of one cause over a run, and the tick it was reached.
#[derive(Default, Clone, Copy)]
struct Worst(f64, usize);
impl Worst {
    fn see(&mut self, error: f64, tick: usize) {
        if error > self.0 {
            *self = Worst(error, tick);
        }
    }
}

/// The flat comparison: each run on a tessellated mesh against the same run
/// on one slab, tick by tick. Where the motion is known in closed form (a
/// frictionless slide or landing, a sphere rolling without slip) both runs
/// are also held to it: horizontal travel at the starting velocity.
fn flat(cases: &[Case], failures: &mut Failures) -> usize {
    flat_surface(cases, failures, false)
}
fn flat_surface(cases: &[Case], failures: &mut Failures, field: bool) -> usize {
    for (index, case) in cases.iter().enumerate() {
        let mut mesh = Run::on_surface(case, Surface::Flat(case.seed), field);
        let mut slab = Run::new(case, Surface::Slab);
        let scale = f64::from(1. + case.speed);
        let start = mesh.state();
        let known = case.motion != Travel::Roll || case.kind == BodyKind::Sphere;
        let [mut lag, mut sink, mut lift, mut thrown, mut velocity] = [Worst::default(); 5];
        let [mut late, mut slab_late] = [Worst::default(); 2];
        // The upward speeds each run reaches: a resting body chatters within
        // the slop on one surface as on many, and is thrown only where it
        // gains upward speed the slab never gives it.
        let (mut rise, mut slab_rise) = ((0f32, 0), 0f32);
        let (mut stopped, mut spurious) = (None, 0usize);
        for tick in 0..case.ticks {
            mesh.step();
            slab.step();
            let (a, b) = (mesh.state(), slab.state());
            let t = (tick + 1) as f64 / 60.;
            // Position along the path: what a velocity error inside its
            // tolerance can move a body by this tick.
            let along = f64::from(horizontal(a.p - b.p));
            let tolerance = 1e-3 + VELOCITY_TOLERANCE as f64 * scale * t;
            lag.see(along / tolerance, tick);
            if known {
                let at = start.p + start.v * t as f32;
                late.see(f64::from(horizontal(a.p - at)) / tolerance, tick);
                slab_late.see(f64::from(horizontal(b.p - at)) / tolerance, tick);
            }
            let (low, slab_low) = (mesh.support(), slab.support());
            sink.see(f64::from(slab_low - low) / HEIGHT_TOLERANCE as f64, tick);
            lift.see(f64::from(low - slab_low) / HEIGHT_TOLERANCE as f64, tick);
            let tol = VELOCITY_TOLERANCE as f64 * scale;
            if a.v.y > rise.0 {
                rise = (a.v.y, tick);
            }
            slab_rise = slab_rise.max(b.v.y);
            velocity.see(f64::from(horizontal(a.v - b.v)) / tol, tick);
            spurious += mesh.spurious_normals(Vec3::Y);
            let (sa, sb) = (horizontal(a.v), horizontal(b.v));
            if stopped.is_none() && sb > 0.1 && sa < 0.5 * sb {
                stopped = Some(tick);
            }
        }
        let mut add = |cause, w: Worst| failures.add("flat", index, case, cause, w.0, 1., w.1);
        let tol = VELOCITY_TOLERANCE as f64 * scale;
        thrown.see(f64::from(rise.0 - slab_rise) / tol, rise.1);
        add("lag", lag);
        add("late", late);
        add("sink", sink);
        add("lift", lift);
        add("thrown", thrown);
        add("velocity", velocity);
        if let Some(tick) = stopped {
            add("stop", Worst(2., tick));
        }
        if spurious > 0 {
            add("normal", Worst(1. + spurious as f64, 0));
        }
        failures.add("slab", index, case, "late", slab_late.0, 1., slab_late.1);
    }
    cases.len()
}

/// The curved comparison against the binary64 reference of the faceted valley.
#[allow(clippy::needless_range_loop)]
fn curved(cases: &[Case], failures: &mut Failures) -> usize {
    curved_surface(cases, failures, false)
}
fn curved_surface(cases: &[Case], failures: &mut Failures, field: bool) -> usize {
    for (index, case) in cases.iter().enumerate() {
        let valley = Valley::new(case.seed);
        let mut run = Run::on_surface(case, Surface::Valley(valley), field);
        let energy = |run: &Run| run.energy() + GRAVITY * f64::from(run.state().p.y);
        let e0 = energy(&run);
        // What the run can spend sliding to the valley's floor.
        let available = e0 - GRAVITY * f64::from(case.kind.rest());
        let start = run.state();
        let velocity = [f64::from(start.v.x), f64::from(start.v.y)];
        let reference = valley.slide(f64::from(start.p.x), velocity, case.ticks);
        let mut loss_bound = 0.;
        let mut facet = valley.facet(f64::from(start.p.x));
        let mut previous = start;
        let [mut deep, mut high, mut gain, mut up, mut down, mut lag] = [Worst::default(); 6];
        let mut stuck = None;
        for tick in 0..case.ticks {
            run.step();
            let s = run.state();
            let separation = run.separation(&valley);
            deep.see(-separation / f64::from(DEPTH_TOLERANCE), tick);
            high.see(separation / f64::from(LIFT_TOLERANCE), tick);
            let now = valley.facet(f64::from(s.p.x));
            // A concave crossing removes at most the normal share of the
            // velocity, sin^2 of the facet turn, of the kinetic energy.
            let turn = valley.turn() * f64::from(now.abs_diff(facet));
            facet = now;
            loss_bound += f64::from(previous.v.length_squared()) * turn.sin().powi(2);
            let normal = valley.normal(f64::from(s.p.x));
            let vn = |s: &State| f64::from(s.v.x) * normal[0] + f64::from(s.v.y) * normal[1];
            gain.see(
                (vn(&s) - vn(&previous).max(0.)) / f64::from(GAIN_TOLERANCE),
                tick,
            );
            let e = energy(&run);
            up.see((e - e0) / ENERGY_GAIN, tick);
            down.see((e0 - loss_bound - e) / (ENERGY_LOSS * available), tick);
            // Position along the path against the sliding point.
            let travelled = (reference[tick] - f64::from(start.p.x)).abs();
            let off = (f64::from(s.p.x) - reference[tick]).abs();
            lag.see(
                off / (POSITION_TOLERANCE + POSITION_SHARE * travelled),
                tick,
            );
            let moved = (s.p - previous.p).length();
            if stuck.is_none()
                && previous.v.length() > 0.5
                && moved < 0.25 * previous.v.length() / 60.
            {
                stuck = Some(tick);
            }
            previous = s;
        }
        let mut add = |cause, w: Worst| failures.add("valley", index, case, cause, w.0, 1., w.1);
        add("sink", deep);
        add("lift", high);
        add("thrown", gain);
        add("energy gain", up);
        add("energy loss", down);
        add("lag", lag);
        if let Some(tick) = stuck {
            add("stop", Worst(2., tick));
        }
    }
    cases.len()
}

fn horizontal(v: Vec3) -> f32 {
    (v.x * v.x + v.z * v.z).sqrt()
}

/// The valley's runs: frictionless sliding inside its rim.
fn curved_cases() -> Vec<Case> {
    generate(CURVED_CASES, 0xcafe)
        .into_iter()
        .map(|c| Case {
            motion: Travel::Slide,
            speed: c.speed.min(6.),
            ..c
        })
        .collect()
}

/// The full generated matrix; the hourly row runs it in release.
#[test]
#[ignore = "hourly: the generated sliding matrix"]
fn bodies_cross_interior_edges_as_on_one_surface() {
    let mut failures = Failures::default();
    let compared =
        flat(&generate(FLAT_CASES, 0x5eed), &mut failures) + curved(&curved_cases(), &mut failures);
    assert_eq!(compared, FLAT_CASES + CURVED_CASES);
    let report = failures.report(compared);
    println!("{report}");
    let unpinned: Vec<&Failure> = failures
        .0
        .iter()
        .filter(|f| {
            !PINNED.iter().any(|&(surface, index, cause, bound)| {
                (surface, index, cause) == (f.surface, f.index, f.cause) && f.measure <= bound
            })
        })
        .collect();
    assert!(
        unpinned.is_empty(),
        "failures not pinned, or larger than their pins: {unpinned:#?}\n{report}"
    );
}

/// Runs allowed to keep a failure: surface, index in the generated list,
/// cause, and the largest ratio of error to tolerance measured. A run not
/// here, or past its bound, fails.
const PINNED: &[(&str, usize, &str, f64)] = &[];

/// The recorded slider: a swept sphere at 6 units/s across an 8 by 4 cell
/// mesh keeps the motion of the same sphere on one slab and reaches x = 7.9.
#[test]
fn a_swept_slider_crosses_interior_edges() {
    let case = Case::slider(true);
    let mut failures = Failures::default();
    flat(&[case], &mut failures);
    assert!(failures.0.is_empty(), "{}", failures.report(1));
    let mut run = Run::new(&case, Surface::Flat(0));
    for _ in 0..case.ticks {
        run.step();
    }
    let x = run.state().p.x;
    assert!((x - 7.9).abs() < 0.01, "the slider ends at x = {x}");
}

/// Seed: the slider put back where it was each tick for twenty ticks with its
/// velocity kept, as a clamped sweep would leave it, is refused as a lag.
#[test]
fn a_held_slider_is_refused() {
    let case = Case {
        hold: true,
        ..Case::slider(true)
    };
    let mut failures = Failures::default();
    flat(&[case], &mut failures);
    assert!(
        failures.causes().contains(&"lag"),
        "the comparison accepted a held slider: {}",
        failures.report(1)
    );
}

/// Seed: a mesh with one interior edge raised by a twentieth of a unit is a
/// rim, not a coplanar edge; the comparison must refuse the slider on it.
#[test]
fn a_raised_interior_edge_is_refused() {
    let mut case = Case::slider(false);
    case.raised = true;
    let mut failures = Failures::default();
    flat(&[case], &mut failures);
    assert!(
        failures.causes().contains(&"lift"),
        "the comparison accepted a raised edge: {}",
        failures.report(1)
    );
}

/// Seed: a body lowered three hundredths of a unit a tick sinks, on the flat
/// comparison and on the valley.
#[test]
fn a_sinking_body_is_refused() {
    for kind in [BodyKind::Box, BodyKind::Capsule] {
        let case = Case {
            kind,
            sink: 0.03,
            ..Case::slider(false)
        };
        let mut failures = Failures::default();
        flat(&[case], &mut failures);
        curved(&[case], &mut failures);
        let sinks = failures.0.iter().filter(|f| f.cause == "sink").count();
        assert_eq!(sinks, 2, "{}", failures.report(2));
    }
}

/// Seed: a body kicked upward at tick 10 is refused as thrown on the flat
/// comparison and as an energy gain on the valley.
#[test]
fn a_thrown_body_is_refused() {
    let mut case = Case::slider(false);
    case.kick = 2.;
    let mut failures = Failures::default();
    flat(&[case], &mut failures);
    assert!(
        failures.causes().contains(&"thrown"),
        "the comparison accepted a kicked body: {}",
        failures.report(1)
    );
    let mut failures = Failures::default();
    curved(&[case], &mut failures);
    assert!(
        failures.causes().contains(&"energy gain"),
        "the comparison accepted a kicked body: {}",
        failures.report(1)
    );
}

/// Seed: the valley's position check refuses a body held for twenty ticks.
#[test]
fn a_held_body_on_the_valley_is_refused() {
    let case = Case {
        hold: true,
        ..Case::slider(false)
    };
    let mut failures = Failures::default();
    curved(&[case], &mut failures);
    assert!(failures.causes().contains(&"lag"), "{}", failures.report(1));
}

#[test]
#[ignore = "hourly: heightfield sliding families"]
fn bodies_cross_sampled_fields_as_on_the_reference_surface() {
    let mut failures = Failures::default();
    let n = flat_surface(&generate(FLAT_CASES, 0x5eed), &mut failures, true)
        + curved_surface(&curved_cases(), &mut failures, true);
    assert_eq!(n, FLAT_CASES + CURVED_CASES);
    assert!(failures.0.is_empty(), "{}", failures.report(n));
}
