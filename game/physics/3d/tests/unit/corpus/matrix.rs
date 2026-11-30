//! Generated one-step scenes over every ordered pair of shape kinds, judged by
//! the harness from authored geometry. The same file serves both tiers; each
//! tier supplies its kinds, its world rows and its readings.
use super::harness::*;
use super::*;
use std::collections::BTreeMap;

pub(crate) const ADVANCES: u32 = 16;
const SPIN: f32 = 72.;
pub(crate) const H: f32 = 1. / 60.;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Motion {
    Approach,
    Grazing,
    Resting,
    SeparatingSpin,
    Tunnel,
    Diagonal,
    Corner,
}
pub(crate) const MOTIONS: [Motion; 7] = [
    Motion::Approach,
    Motion::Grazing,
    Motion::Resting,
    Motion::SeparatingSpin,
    Motion::Tunnel,
    Motion::Diagonal,
    Motion::Corner,
];

/// A deliberately wrong step, applied through the same acceptance path.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Seed {
    None,
    /// The swept pair is left speculative: a step without sweeps.
    SkipSweep,
    DistantRedirect,
    /// The moving body ends where the other is.
    Overlap,
    /// Both bodies end where their free paths take them: no response at all.
    Unanswered,
    /// The moving body ends 0.1 into a surface, off its centre.
    OffCentre,
    /// The moving body ends turned a quarter about X, resting on its old extent.
    Tilted,
    /// The bystander's quiet counter changes and nothing else.
    QuietCounter,
    /// The reversed delivery takes a different step.
    DeliveryOrder,
    /// Treat the nearest clipped point as a certified support gap.
    ClippedGap,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Check {
    Penetration,
    Crossing,
    Response,
    Clamps,
    Island,
    Delivery,
}
pub(crate) const CHECKS: [Check; 6] = [
    Check::Penetration,
    Check::Crossing,
    Check::Response,
    Check::Clamps,
    Check::Island,
    Check::Delivery,
];

#[derive(Clone, Copy)]
pub(crate) struct Case {
    pub kinds: [Kind; 2],
    pub motion: Motion,
    pub seed: u32,
}

pub(crate) struct Launch {
    pub kind: Kind,
    pub size: f32,
    pub at: Vec3,
    pub linear: Vec3,
    pub angular: f32,
    pub offset: f32,
    pub active: bool,
    pub swept: bool,
    pub child: Option<Entity>,
    pub asleep: bool,
}
impl Launch {
    pub(crate) fn other() -> Self {
        Self {
            kind: BALL,
            size: 1.,
            at: Vec3::new(12.831_21, 17.31, 0.2),
            linear: Vec3::new(1.729_01, -3.173, 0.03),
            angular: 39.83,
            offset: 0.061,
            active: true,
            swept: false,
            child: None,
            asleep: false,
        }
    }
    fn sleeper() -> Self {
        Self {
            at: Vec3::new(-14.5, 21.25, -0.4),
            linear: Vec3::ZERO,
            angular: 0.,
            asleep: true,
            ..Self::other()
        }
    }
}

pub(crate) struct Sample {
    pub hash: u64,
    pub rows: Vec<Vec<u8>>,
    pub verdict: Verdict,
    pub clamps: u64,
    pub later_meetings: u64,
    pub impacts: usize,
}

pub(crate) fn configure(w: &mut World) {
    no_gravity(w);
    w.resource_mut::<Limits>().max_ccd_advances = ADVANCES;
    let mut config = w.resource_mut::<PhysicsConfig>();
    config.substeps = 1;
    config.contact_hertz = 12.;
    config.slop = SLOP;
}

/// One case's launches, in the order of its two ends.
fn launches(case: Case, seed: Seed) -> [(Vec3, Vec3, f32, f32, bool); 2] {
    let [a, b] = case.kinds;
    let both_terrain = a.surface() && b.surface();
    let mut state = case.seed ^ 0x7e37_79b9;
    let mut roll = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 16) as f32 / 65_536.
    };
    let size = size_of(case);
    if case.seed != 0 {
        let _ = roll();
    }
    let spin = (roll() - 0.5) * 26.;
    let offset = if case.seed == 0 {
        0.
    } else {
        (roll() - 0.5) * 0.08
    };
    let speed = 45. + 25. * roll();
    let lean = (roll() - 0.5) * 20.;
    let ratio = roll();
    let moving = usize::from(!b.surface());
    let flip = Pose {
        rotation: exact_game_math::Quat {
            x: 0.,
            y: 0.,
            z: 1.,
            w: 0.,
        },
        ..Pose::IDENTITY
    };
    let still = 1 - moving;
    let extent = case.kinds[moving].down(Pose::IDENTITY, size) + case.kinds[still].down(flip, size);
    let beside = case.kinds[moving].side(size)
        + if case.kinds[still].surface() {
            1.5
        } else {
            case.kinds[still].side(size)
        };
    let (start, movement, angular) = match case.motion {
        Motion::Approach => (
            Vec3::new(0., extent + 0.3, 0.),
            Vec3::new(lean, -speed, 0.),
            spin,
        ),
        Motion::Grazing => (
            Vec3::new(-0.65, extent + 0.05, 0.),
            Vec3::new(speed, -1., lean * 0.1),
            spin,
        ),
        Motion::Resting => (Vec3::Y * extent, Vec3::ZERO, 0.),
        Motion::SeparatingSpin => (Vec3::Y * extent, Vec3::Y * 0.25, SPIN),
        Motion::Tunnel => (
            Vec3::new(0., extent + 1.05, 0.),
            Vec3::new(lean, -5. / H, 0.),
            spin,
        ),
        Motion::Diagonal => (
            Vec3::new(-3., extent + 2., 0.),
            Vec3::new(5. / H, -(3.5 + ratio) / H, 0.),
            spin,
        ),
        // The sideways gap exceeds the gap to the face it reaches first.
        Motion::Corner => (
            Vec3::new(-beside - 0.3, extent + 0.08, 0.),
            Vec3::new((1.2 + 0.5 * ratio) / H, -(0.15 + 0.15 * ratio) / H, 0.),
            spin * 0.25,
        ),
    };
    let active = |i: usize| {
        !case.kinds[i].surface() && (i == moving || matches!(case.motion, Motion::Tunnel))
    };
    std::array::from_fn(|i| {
        let speed = if i == moving {
            movement
        } else {
            -movement * 0.25
        };
        let at = if i == moving && !both_terrain {
            start
        } else {
            Vec3::ZERO
        };
        let live = active(i);
        let _ = seed;
        (
            at,
            if live { speed } else { Vec3::ZERO },
            if live { angular } else { 0. },
            if live { offset } else { 0. },
            live,
        )
    })
}

fn size_of(case: Case) -> f32 {
    let mut state = case.seed ^ 0x7e37_79b9;
    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    if case.seed == 0 {
        1.
    } else {
        0.55 + (state >> 16) as f32 / 65_536.
    }
}

pub(crate) fn sample(case: Case, reverse: bool, seed: Seed) -> Sample {
    let mut sim = scene();
    let size = size_of(case);
    let specs = launches(case, seed);
    let moving = usize::from(!case.kinds[1].surface());
    let (ends, bystanders) = sim.edit(|w| {
        configure(w);
        install_shapes(w, size, case.kinds);
        let ends = [w.spawn(()), w.spawn(())];
        let bystanders = [w.spawn(()), w.spawn(())];
        let children = case.kinds.map(|kind| kind.child().then(|| w.spawn(())));
        for i in if reverse { [1, 0] } else { [0, 1] } {
            let (at, linear, angular, offset, active) = specs[i];
            populate(
                w,
                ends[i],
                Launch {
                    kind: case.kinds[i],
                    size,
                    at,
                    linear,
                    angular,
                    offset,
                    active,
                    swept: !matches!(seed, Seed::SkipSweep | Seed::DistantRedirect),
                    child: children[i],
                    asleep: false,
                },
            );
        }
        populate(w, bystanders[0], Launch::other());
        populate(w, bystanders[1], Launch::sleeper());
        if seed == Seed::ClippedGap {
            w.capability_mut::<Physics3D>()
                .state
                .2
                .ccd
                .geometry
                .clipped_gap_seed = true;
        }
        if seed == Seed::DeliveryOrder && reverse {
            order_dependent_step(w);
        }
        (ends, bystanders)
    });
    let tracked: Vec<Tracked> = (0..2)
        .map(|i| Tracked::new(ends[i], case.kinds[i].solid(size), specs[i].4))
        .collect();
    let before: Vec<_> = ends.iter().map(|&e| free_of(&sim, e)).collect();
    sim.step(1);
    if seed == Seed::QuietCounter {
        sim.edit(|w| bump_quiet(w, bystanders[0]));
    }
    let mut after: Vec<Pose> = ends.iter().map(|&e| end_pose(&sim, e)).collect();
    match seed {
        Seed::Overlap => after[moving] = after[1 - moving],
        Seed::Unanswered => {
            for (end, free) in after.iter_mut().zip(&before) {
                *end = free.at(H, H);
            }
        }
        Seed::OffCentre => {
            let down = case.kinds[moving].down(Pose::IDENTITY, size);
            after[moving] = Pose {
                translation: Vec3::new(OFF_CENTRE.x, down - 0.1, OFF_CENTRE.z),
                ..Pose::IDENTITY
            };
        }
        Seed::Tilted => {
            let down = case.kinds[moving].down(Pose::IDENTITY, size);
            after[moving] = Pose {
                translation: Vec3::new(0., down + 0.001, 0.),
                rotation: exact_game_math::Quat::from_axis_angle(TILT, 1.570_796_4),
                ..Pose::IDENTITY
            };
        }
        _ => {}
    }
    let mut hits = hits_of(&mut sim);
    if seed == Seed::DistantRedirect {
        hits.push(Hit {
            low: ends[0],
            high: ends[1],
            toi: 0.,
            redirected: true,
        });
    }
    let clamps = clamps_of(&sim);
    let later_meetings = sim.edit(|w| {
        let audit = &w.capability::<Physics3D>().state.2.ccd.audit;
        assert_eq!(audit.clamps.len() as u64, clamps);
        audit.later_meetings()
    });
    let verdict = judge(&tracked, &before, &after, &hits, PLANAR, H);
    Sample {
        hash: sim.hash(),
        rows: bystanders.iter().map(|&e| rows_of(&sim, e)).collect(),
        verdict,
        clamps,
        later_meetings,
        impacts: hits.len(),
    }
}

/// The bystanders alone, under the same entity identities as in a case.
pub(crate) fn isolated() -> Vec<Vec<u8>> {
    let mut sim = scene();
    let bystanders = sim.edit(|w| {
        configure(w);
        let _ends = [w.spawn(()), w.spawn(())];
        let bystanders = [w.spawn(()), w.spawn(())];
        populate(w, bystanders[0], Launch::other());
        populate(w, bystanders[1], Launch::sleeper());
        bystanders
    });
    sim.step(1);
    bystanders.iter().map(|&e| rows_of(&sim, e)).collect()
}

/// The eight tetrahedron shots against one triangle, in either part order.
/// Each triple is redirect fraction, finite separation, first sampled meeting.
fn corner_pin(case: Case) -> Option<[f32; 3]> {
    const PINS: [[f32; 3]; 8] = [
        [0.58215415, 0.012189567, 0.609375],
        [0.5723771, 0.009479523, 0.59375],
        [0.52141875, 0.012509763, 0.546875],
        [0.47940287, 0.01674056, 0.5078125],
        [0.4505433, 0.024499059, 0.484375],
        [0.58168614, 0.013770342, 0.609375],
        [0.5286763, 0.016245008, 0.5625],
        [0.48680225, 0.020966351, 0.515625],
    ];
    match (case.kinds, case.motion) {
        ([Kind::Mesh, Kind::PointHull] | [Kind::PointHull, Kind::Mesh], Motion::Corner) => {
            PINS.get(case.seed as usize).copied()
        }
        _ => None,
    }
}

fn response_changed(verdict: &Verdict, pin: Option<[f32; 3]>) -> bool {
    match pin {
        Some(reading) => verdict.unanswered.len() != 1 || verdict.early_redirects != [reading],
        None => !verdict.unanswered.is_empty(),
    }
}

#[test]
fn corner_pins_detect_a_changed_or_missing_redirect() {
    let pin = corner_pin(Case {
        kinds: [Kind::Mesh, Kind::PointHull],
        motion: Motion::Corner,
        seed: 0,
    });
    let mut reading = Verdict::default();
    assert!(response_changed(&reading, pin));
    reading.unanswered.push("meeting".into());
    reading.early_redirects.push(pin.unwrap());
    assert!(!response_changed(&reading, pin));
    assert!(response_changed(&reading, None));
    reading.early_redirects[0][1] = reading.early_redirects[0][1].next_up();
    assert!(response_changed(&reading, pin));
}

pub(crate) fn violations(case: Case, seed: Seed, alone: &[Vec<u8>]) -> [bool; 6] {
    let got = sample(case, false, seed);
    let permuted = sample(case, true, seed);
    let pin = if seed == Seed::None {
        corner_pin(case)
    } else {
        None
    };
    let affected = if case.kinds.iter().any(|k| k.surface()) {
        1
    } else {
        2
    };
    [
        got.verdict.penetration > SLOP + 1e-5,
        !got.verdict.crossing.is_empty(),
        response_changed(&got.verdict, pin) || response_changed(&permuted.verdict, pin),
        got.clamps > affected + got.later_meetings,
        got.rows != alone,
        got.hash != permuted.hash,
    ]
}

pub(crate) fn kinds_of(left: &[Kind], right: &[Kind], seed_count: u32) -> Vec<Case> {
    let mut cases = vec![];
    for &a in left {
        for &b in right {
            for motion in MOTIONS {
                for seed in 0..seed_count {
                    cases.push(Case {
                        kinds: [a, b],
                        motion,
                        seed,
                    });
                }
            }
        }
    }
    cases
}

#[test]
fn small_generated_case() {
    let case = Case {
        kinds: [BALL; 2],
        motion: Motion::Tunnel,
        seed: 0,
    };
    assert_eq!(violations(case, Seed::None, &isolated()), [false; 6]);
}

#[test]
#[ignore = "the generated geometry corpus runs hourly"]
fn generated_pairs() {
    let alone = isolated();
    let mut failures = BTreeMap::new();
    let mut by_check = BTreeMap::new();
    let cases = kinds_of(&KINDS, &KINDS, 8);
    assert_eq!(
        cases.iter().filter(|c| corner_pin(**c).is_some()).count(),
        16
    );
    let mut known = 0;
    for &case in &cases {
        let got = sample(case, false, Seed::None);
        known += got.verdict.known;
        for (check, failed) in CHECKS.into_iter().zip(violations(case, Seed::None, &alone)) {
            if failed {
                let [a, b] = case.kinds;
                *failures
                    .entry(format!("{check:?}/{a:?}/{b:?}/{:?}", case.motion))
                    .or_insert(0) += 1;
                *by_check.entry(format!("{check:?}")).or_insert(0) += 1;
            }
        }
    }
    assert_eq!(cases.len(), KINDS.len().pow(2) * MOTIONS.len() * 8);
    println!(
        "{} generated cases, each delivered twice; {known} launches known to meet",
        cases.len()
    );
    for (key, count) in &failures {
        println!("{key} {count}");
    }
    for check in CHECKS {
        let name = format!("{check:?}");
        println!("total {name} {}", by_check.get(&name).copied().unwrap_or(0));
    }
    // A corpus whose launches never meet checks nothing.
    assert!(known * 4 >= cases.len(), "only {known} launches meet");
    assert!(
        failures.is_empty(),
        "{} failing property/pair cells",
        failures.len()
    );
}

#[test]
#[ignore = "negative controls for the hourly corpus"]
fn seeded_properties() {
    let alone = isolated();
    let case = |kinds, motion| Case {
        kinds,
        motion,
        seed: 0,
    };
    let solid = case([BALL; 2], Motion::Resting);
    let head_on = case([BALL; 2], Motion::Tunnel);
    let surface = case([SURFACE, BALL], Motion::Resting);
    let tilted = case([SURFACE, Kind::Box], Motion::Resting);
    let refused = |c: Case, seed, check: Check| {
        let got = violations(c, seed, &alone);
        assert!(
            got[check as usize],
            "{check:?} passes a wrong step: {got:?}"
        );
    };
    refused(solid, Seed::Overlap, Check::Penetration);
    refused(head_on, Seed::Unanswered, Check::Crossing);
    refused(head_on, Seed::SkipSweep, Check::Response);
    refused(head_on, Seed::DistantRedirect, Check::Response);
    refused(surface, Seed::OffCentre, Check::Penetration);
    refused(tilted, Seed::Tilted, Check::Penetration);
    refused(solid, Seed::QuietCounter, Check::Island);
    refused(head_on, Seed::DeliveryOrder, Check::Delivery);
}

fn candidate_pairs(candidate: crate::candidate_shape::Candidate) -> Result<Vec<Case>, StepError> {
    let kind = match candidate {
        crate::candidate_shape::Candidate::Prism => Kind::Prism,
        crate::candidate_shape::Candidate::PointHull => Kind::PointHull,
    };
    let mut sim = scene();
    sim.edit(|w| install_shapes(w, 1., [kind; 2]));
    let with_table = sim.save();
    let result = sim.edit(|w| {
        spawn_body(
            w,
            BodyDef::new(crate::Motion::Static, Pose::IDENTITY),
            &[BodyShape::new(candidate.source())],
        )
    });
    if let Err(reason) = result {
        assert_eq!(sim.save(), with_table);
        return Err(reason);
    }
    let mut cases = kinds_of(&[kind], &KINDS, 8);
    cases.extend(
        KINDS
            .into_iter()
            .filter(|other| *other != kind)
            .flat_map(|other| kinds_of(&[other], &[kind], 8)),
    );
    Ok(cases)
}

#[test]
#[ignore = "the shape corpus runs hourly"]
fn shape_candidates_report_admission_or_a_named_refusal() {
    for shape in crate::candidate_shape::Candidate::ALL {
        match candidate_pairs(shape) {
            Err(reason) => panic!("{shape:?}: {reason:?}"),
            Ok(cases) => {
                assert_eq!(cases.len(), (2 * KINDS.len() - 1) * MOTIONS.len() * 8);
                println!(
                    "{shape:?}: {} cases (included in generated_pairs)",
                    cases.len()
                );
            }
        }
    }
}

/// Every kind swept against the prism and the point hull, in every motion
/// (grazing, tunnelling, diagonal and corner shots at high speed among them),
/// judged against its binary64 free trajectory; the seed advances hull sweeps
/// on the clipped gap alone, as before every hull's gap was capped by its
/// support planes.
#[test]
#[ignore = "the added hull sweep corpus runs hourly"]
fn added_hulls_are_never_crossed_on_generated_sweeps() {
    let fixtures = isolated();
    let cases: Vec<Case> = kinds_of(&KINDS, &KINDS, 8)
        .into_iter()
        .filter(|case| {
            case.kinds
                .iter()
                .any(|k| matches!(k, Kind::Prism | Kind::PointHull))
        })
        .collect();
    assert_eq!(
        cases.iter().filter(|c| corner_pin(**c).is_some()).count(),
        16
    );
    let (mut failures, mut seeded, mut known) = (Vec::new(), 0, 0);
    for &case in &cases {
        known += sample(case, false, Seed::None).verdict.known;
        let found = violations(case, Seed::None, &fixtures);
        if found.into_iter().any(|failed| failed) {
            failures.push(format!(
                "{:?} {:?} seed {}: {found:?}",
                case.kinds, case.motion, case.seed
            ));
        }
        seeded += usize::from(violations(case, Seed::ClippedGap, &fixtures)[1]);
    }
    println!(
        "{} cases with an added hull, {known} launches known to meet; \
         {} failing; the clipped-gap seed crosses {seeded} times",
        cases.len(),
        failures.len()
    );
    assert!(known * 4 >= cases.len(), "only {known} launches meet");
    assert!(failures.is_empty(), "{failures:#?}");
    assert!(seeded > 0, "the seed crosses nothing");
}
