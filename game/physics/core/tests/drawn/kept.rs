//! Seeded failures (LLP 1177.010 W1): each law keeps a step as it was run
//! and refuses the same step altered to break it. And the scenes found by
//! reading the sweep, as the lines that rebuild them.
use super::laws::{judge, run, Law, Trace};
use super::scene::Scene;
use crate::tier::SPATIAL;

const REST: &str = "turn 0.0 0 v 0.0 0.0 0.0 spin 0.0";
const FLOOR: &str = "fixed plain box 4.0 0.25 4.0 at 0.0 -0.25 0.0";
const PLATE: &str = "fixed plain box 2.0 0.001 2.0 at 0.0 0.0 0.0";

/// A subject over a solid at rest, run for one tick in this tier.
fn ran(subject: &str, under: &str) -> (Scene, Trace) {
    ran_with(16, [0.; 3], subject, &format!("{under} {REST}"))
}

/// A subject and a solid, both given whole, run for one tick in this tier
/// with this advance budget about this origin.
fn ran_with(advances: u32, origin: [f32; 3], subject: &str, under: &str) -> (Scene, Trace) {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    let [x, y, z] = origin;
    let head =
        format!("substeps 1 advances {advances} origin {x:?} {y:?} {z:?} friction 0.0 ticks 1");
    let scene = Scene::parse(&format!("{tier} {head}\n{subject} spin 0.0\n{under}\n"));
    let trace = run(&scene).unwrap();
    (scene, trace)
}

/// The note of the scene's finding under a law, if it has one.
fn found(scene: &Scene, trace: &Trace, law: Law) -> Option<String> {
    judge(scene, trace)
        .into_iter()
        .find(|f| f.law == law)
        .map(|f| f.note)
}

/// The step as run keeps the law; altered, it breaks it with this note.
fn seeded(subject: &str, law: Law, note: &str, alter: impl Fn(&mut Trace)) {
    let (scene, mut trace) = ran(subject, FLOOR);
    assert_eq!(found(&scene, &trace, law), None, "{law:?} as run");
    alter(&mut trace);
    assert_eq!(
        found(&scene, &trace, law).as_deref(),
        Some(note),
        "{law:?} seeded"
    );
}

/// The first tick answered as a refusal that names both bodies and moves nothing.
fn refuse(trace: &mut Trace, code: u32) {
    let (a, b) = (
        trace.ids[0].min(trace.ids[1]),
        trace.ids[0].max(trace.ids[1]),
    );
    trace.shots[1] = trace.shots[0].clone();
    trace.shots[1].refusal = [code, a, b, 0, 0];
}

const FALLS: &str = "dynamic swept round 0.25 at 0.0 1.0 0.0 turn 0.0 0 v 0.0 -60.0 0.0";
const PRESSES: &str = "dynamic swept round 0.25 at 0.0 0.25 0.0 turn 0.0 0 v 0.0 -3.0 0.0";
const FLIES: &str = "dynamic swept round 0.25 at 0.0 1.0 0.0 turn 0.0 0 v 3.0 0.0 0.0";
const SLIDES: &str = "prescribed swept box 0.25 0.25 0.25 at 0.0 0.27 0.0 turn 0.0 0 v 3.0 0.0 0.0";
const DRIVES: &str =
    "prescribed swept box 0.25 0.25 0.25 at 0.0 0.27 0.0 turn 0.0 0 v 0.0 -3.0 0.0";

#[test]
fn seeded_a_published_step_too_deep() {
    seeded(FALLS, Law::Depth, "", |t| t.shots[1].frames[0].c[1] = 0.23);
}

/// At 2^19, whose coordinate spacing is 2^-4, a placement may rest one
/// spacing inside a surface and no deeper (D4: coarse coordinates).
#[test]
fn seeded_a_far_step_deeper_than_one_spacing() {
    let far = [super::scene::FAR, 0., 0.];
    let (scene, mut trace) = ran_with(16, far, FALLS, &format!("{FLOOR} {REST}"));
    for (deep, note) in [(0.06, None), (0.07, Some(""))] {
        trace.shots[1].frames[0].c[1] = 0.25 - deep;
        assert_eq!(found(&scene, &trace, Law::Depth).as_deref(), note, "{deep}");
    }
}

#[test]
fn seeded_a_flight_through_a_fixed_solid() {
    seeded(FALLS, Law::Through, "", |t| {
        t.shots[0].rates[0].0 = [0., -150., 0.];
        t.shots[1].frames[0].c[1] = -1.5;
    });
}

#[test]
fn seeded_energy_gained_at_a_clamp() {
    seeded(FALLS, Law::Energy, "", |t| {
        t.shots[1].clamps = t.shots[0].clamps + 1;
        t.shots[1].rates[0].0 = [0., 70., 0.];
    });
}

#[test]
fn seeded_a_clear_path_refused() {
    seeded(SLIDES, Law::RefusedWithin, "the path stays apart", |t| {
        refuse(t, 1)
    });
}

/// At 2^19 a refused path is in breach only where it stays clear of the
/// resting depth by more than one coordinate spacing (D4: coarse coordinates).
#[test]
fn seeded_a_far_clear_path_refused() {
    let far = [super::scene::FAR, 0., 0.];
    let lifted = SLIDES.replace("0.27", "0.35");
    for (subject, note) in [
        (SLIDES, None),
        (lifted.as_str(), Some("the path stays apart")),
    ] {
        let (scene, mut trace) = ran_with(16, far, subject, &format!("{FLOOR} {REST}"));
        refuse(&mut trace, 1);
        let law = Law::RefusedWithin;
        assert_eq!(found(&scene, &trace, law).as_deref(), note, "{subject}");
    }
}

#[test]
fn seeded_a_driven_path_accepted() {
    seeded(DRIVES, Law::AcceptedThrough, "", |t| {
        t.shots[1].refusal = [0; 5]
    });
}

#[test]
fn seeded_a_squeeze_with_no_carrier() {
    seeded(PRESSES, Law::Squeezed, "carried onto no surface", |t| {
        refuse(t, 2)
    });
}

/// A plate a rising box carries into a fixed ball is squeezed: the ball is
/// a surface it meets in the step. Without the ball the same refusal is in
/// breach: carried along with the box, the plate meets nothing.
#[test]
fn seeded_a_squeeze_met_when_carried() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    let head = "substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1";
    let plate = "dynamic swept box 0.5 0.001 0.5 at 0.0 0.75 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0";
    let lift = "prescribed plain box 0.5 0.5 0.5 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 60.0 0.0 spin 0.0";
    let ball = "fixed plain round 0.25 at 0.0 1.25 0.0";
    for (above, note) in [(true, None), (false, Some("carried onto no surface"))] {
        let mut text = format!("{tier} {head}\n{plate}\n{lift}\n");
        if above {
            text += &format!("{ball} {REST}\n");
        }
        let scene = Scene::parse(&text);
        let mut trace = run(&scene).unwrap();
        let (a, b) = (trace.ids[0], trace.ids[1]);
        trace.shots[1] = trace.shots[0].clone();
        trace.shots[1].refusal = [2, a.min(b), a.max(b), b, b];
        assert_eq!(
            found(&scene, &trace, Law::Squeezed).as_deref(),
            note,
            "{above}"
        );
    }
}

/// A ball a box drives along the line of centres into a fixed ball is
/// squeezed: the box carries it onto the fixed ball.
#[test]
fn a_ball_driven_into_a_fixed_ball_is_squeezed() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    let scene = Scene::parse(&format!(
        "{tier} substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 2
         dynamic swept round 0.25 at 1.0 0.0 0.0 {REST}
         fixed plain round 0.25 at 0.0 0.0 0.0 {REST}
         prescribed plain box 0.5 0.5 0.5 at 2.5 0.0 0.0 turn 0.0 0 v -48.0 0.0 0.0 spin 0.0"
    ));
    let mut trace = run(&scene).unwrap();
    let (a, b) = (trace.ids[0], trace.ids[1]);
    trace.shots[2].refusal = [2, a.min(b), a.max(b), b, trace.ids[2]];
    assert_eq!(found(&scene, &trace, Law::Squeezed), None);
}

#[test]
fn seeded_a_free_body_held() {
    seeded(FLIES, Law::Held, "short of a free flight", |t| {
        t.shots[1].frames[0] = t.shots[0].frames[0];
    });
    seeded(FLIES, Law::Held, "slowed in a free flight", |t| {
        t.shots[1].rates[0].0 = [0.; 3];
    });
}

/// A ball touching a leaning floor may be held where one substep's travel
/// rounds by more than their resting depth, above about 3.1e5 along the
/// floor's normal-weighted components here, and not below (D4: extreme
/// speed).
#[test]
fn seeded_a_touching_body_held_below_the_extreme_speed() {
    let floor =
        "fixed plain box 4.0 0.25 4.0 at -0.225 -0.3 0.0 turn -0.6435011 0 v 0.0 0.0 0.0 spin 0.0";
    for (speed, note) in [
        (16_384.5f32, Some("short along one surface")),
        (1_310_720., None),
    ] {
        let (vx, vy) = (-0.8 * speed, 0.6 * speed);
        let ball =
            format!("dynamic swept round 0.125 at 0.0 0.0 0.0 turn 0.0 0 v {vx:?} {vy:?} 0.0");
        let (scene, mut trace) = ran_with(16, [0.; 3], &ball, floor);
        trace.shots[1].frames[0] = trace.shots[0].frames[0];
        trace.shots[1].rates[0] = ([0.; 3], [0.; 3]);
        assert_eq!(found(&scene, &trace, Law::Held).as_deref(), note, "{speed}");
    }
}

/// A prescribed box driven into the floor may be accepted only where its
/// budget ended first and the step reports the pair uncertified (D4: an
/// exhausted advance budget). At a budget of 16 a larger budget decides it.
#[test]
fn seeded_an_unreported_pass_at_an_exhausted_budget() {
    for (advances, reported, note) in [(0, 1, None), (0, 0, Some("")), (16, 1, Some("uncertified"))]
    {
        let (scene, mut trace) = ran_with(advances, [0.; 3], DRIVES, &format!("{FLOOR} {REST}"));
        trace.shots[1].refusal = [0; 5];
        trace.shots[1].uncertified = reported;
        let law = Law::AcceptedThrough;
        assert_eq!(
            found(&scene, &trace, law).as_deref(),
            note,
            "{advances} {reported}"
        );
    }
}

#[test]
fn seeded_other_bytes_after_a_load_or_a_rerun() {
    seeded(FALLS, Law::Reload, "a loaded save saves other bytes", |t| {
        t.reloads = false
    });
    seeded(
        FALLS,
        Law::Reload,
        "a loaded save continues to other bytes",
        |t| t.continues = false,
    );
    seeded(FALLS, Law::Rerun, "", |t| t.reruns = false);
    seeded(
        FALLS,
        Law::Sound,
        "refused for capacity or an invalid row",
        |t| refuse(t, 3),
    );
}

/// A refusal for the swept domain names a body and a value beyond its
/// bound; one that names a value within it, or no body, breaks the law.
#[test]
fn seeded_a_domain_refusal_within_the_domain() {
    let beyond = (2. * super::scene::MOST_RATE).to_bits();
    let within = super::scene::MOST_RATE.to_bits();
    for (bits, body, note) in [
        (beyond, 0, None),
        (within, 0, Some("names a value within its bound")),
        (beyond, 9, Some("names no body of the scene")),
    ] {
        let (scene, mut trace) = ran(FALLS, FLOOR);
        assert_eq!(found(&scene, &trace, Law::Domain), None, "as run");
        let id = if body == 0 { trace.ids[0] } else { 99 };
        trace.shots[1] = trace.shots[0].clone();
        trace.shots[1].refusal = [5, id, 0, (bits >> 32) as u32, bits as u32];
        assert_eq!(found(&scene, &trace, Law::Domain).as_deref(), note);
        assert_eq!(found(&scene, &trace, Law::Sound), None);
    }
}

/// A question is asked of a refusal alone, and of the depth it names.
#[test]
fn seeded_questions() {
    let thin = "prescribed swept box 0.25 0.001 0.25 at 0.0 0.0005 0.0 turn 0.0 0 v 1.0 0.0 0.0";
    let deep = "prescribed swept box 0.25 0.25 0.25 at 0.0 0.23 0.0 turn 0.0 0 v 1.0 0.0 0.0";
    for (subject, under, law) in [
        (thin, PLATE, Law::ThinOrSlop),
        (deep, FLOOR, Law::DeepStart),
    ] {
        let (scene, mut trace) = ran(subject, under);
        trace.shots[1].refusal = [0; 5];
        assert_eq!(found(&scene, &trace, law), None, "{law:?} accepted");
        refuse(&mut trace, 1);
        assert_eq!(
            found(&scene, &trace, law).as_deref(),
            Some(""),
            "{law:?} refused"
        );
        for other in [Law::RefusedWithin, Law::AcceptedThrough] {
            assert_eq!(found(&scene, &trace, other), None, "{law:?} is a question");
        }
    }
}

/// A prescribed solid on a thin plate rests at the larger of their inscribed
/// radii (D4): a path within the slop over the plate is refused in breach.
#[test]
fn seeded_a_thick_solid_refused_within_the_slop_on_a_plate() {
    let thick = "prescribed swept box 0.25 0.25 0.25 at 0.0 0.2495 0.0 turn 0.0 0 v 1.0 0.0 0.0";
    let (scene, mut trace) = ran(thick, PLATE);
    trace.shots[1].refusal = [0; 5];
    assert_eq!(found(&scene, &trace, Law::RefusedWithin), None, "accepted");
    refuse(&mut trace, 1);
    assert_eq!(
        found(&scene, &trace, Law::RefusedWithin).as_deref(),
        Some("the path touches and goes no deeper")
    );
    assert_eq!(found(&scene, &trace, Law::ThinOrSlop), None);
}

/// Scenes found by reading the sweep, each with the law it was read to break.
const READ: [(&str, Law, &str); 5] = [
    (
        "a rider slid along a rising platform through a chain",
        Law::Through,
        "planar substeps 1 advances 0 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         dynamic swept round 0.25 at 0.0 0.25 0.0 turn 0.0 0 v 60.0 -3.0 0.0 spin 0.0
         prescribed plain box 2.0 0.25 2.0 at 0.0 -0.25 0.0 turn 0.0 0 v 0.0 0.05 0.0 spin 0.0
         fixed plain terrain 4 0.5 0.01 0.0 0.5 0.05 0.0 0.5 2.0 0.0 0.5 2.5 0.0 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0",
    ),
    (
        "a prescribed box slid along a chain it touches",
        Law::RefusedWithin,
        "planar substeps 4 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         prescribed swept box 0.5 0.25 0.5 at 1.0 0.25 0.0 turn 0.0 0 v 18.0 0.0 0.0 spin 0.0
         fixed plain terrain 4 -4.0 0.0 0.0 -2.0 0.0 0.0 4.0 0.0 0.0 6.0 0.0 0.0 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0",
    ),
    (
        "a very fast slide between three walls of a leaning corridor",
        Law::Held,
        "either substeps 1 advances 0 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         dynamic swept round 0.125 at 0.0 0.0 0.0 turn 0.0 0 v -1048576.0 786431.875 0.0 spin 0.0
         fixed plain box 4.0 0.25 4.0 at -0.225 -0.3 0.0 turn -0.6435011 0 v 0.0 0.0 0.0 spin 0.0
         fixed plain box 2.0 0.25 2.0 at 1.825 -0.9 0.0 turn -0.6435011 0 v 0.0 0.0 0.0 spin 0.0
         fixed plain box 2.0 0.25 2.0 at -1.375 1.5 0.0 turn -0.6435011 0 v 0.0 0.0 0.0 spin 0.0",
    ),
    (
        "a ball pressed on a floor and met by a prescribed wedge",
        Law::Squeezed,
        "either substeps 1 advances 0 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         dynamic swept round 0.25 at 0.0 0.25 0.0 turn 0.0 0 v 0.0 -3.0 0.0 spin 0.0
         fixed plain box 4.0 0.25 4.0 at 0.0 -0.25 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0
         prescribed plain box 0.5 0.5 0.5 at 0.5317 0.7817 0.0 turn 0.7853982 0 v -3.0 0.0 0.0 spin 0.0",
    ),
    (
        "a prescribed box slid along a thin plate it stands in by less than the slop",
        Law::ThinOrSlop,
        "spatial substeps 4 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 2
         prescribed swept box 0.25 0.25 0.25 at 0.0 0.2495 0.0 turn 0.0 0 v 1.0 0.0 0.0 spin 0.0
         fixed plain box 2.0 0.001 2.0 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0",
    ),
];

/// Reduced scenes that broke their law until a repair of the sweep or of
/// the law, in the tier each names, or in both.
const REPAIRED: [(&str, Law, &str); 8] = [
    (
        "a ball meeting a floor at 1.3 million units a second slides on",
        Law::Held,
        "either substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 2
         dynamic swept round 0.25 at 0.0 0.0 0.0 turn 0.0 0 v 1048576.0 -786432.0 0.0 spin 0.0
         fixed plain box 4.0 0.25 4.0 at 0.0 -0.53033024 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0",
    ),
    (
        "a ball meeting a leaning floor at 1.3 million units a second slides on",
        Law::Held,
        "either substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 2
         dynamic swept round 0.25 at 0.0 0.0 0.0 turn 0.0 0 v 1048576.0 -786432.0 0.0 spin 0.0
         fixed plain box 4.0 0.25 4.0 at 0.53033024 -0.53033024 0.0 turn 0.7853982 0 v 0.0 0.0 0.0 spin 0.0",
    ),
    (
        "a prescribed plate slides along a chain behind its end",
        Law::RefusedWithin,
        "planar substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         fixed plain terrain 4 -3.075 3.15 0.0 -2.275 2.55 0.0 0.925 0.15 0.0 1.725 -0.45 0.0 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0
         prescribed swept box 0.5 0.001 0.5 at 1.3244 -0.1508 0.0 turn -0.6435011 0 v -2.0 0.0 -0.0 spin 0.0",
    ),
    (
        "a prescribed box behind a chain moves away from it",
        Law::RefusedWithin,
        "planar substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         fixed plain terrain 4 -2.2703688 -3.550699 0.0 -1.563262 -2.8435922 0.0 4.093592 2.813262 0.0 4.8006988 3.5203688 0.0 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0
         prescribed swept box 2.0 0.25 2.0 at 2.1490486 0.515165 0.0 turn 0.7853982 0 v 0.0 -2.0 0.0 spin 0.0",
    ),
    (
        "a prescribed capsule slides behind a chain",
        Law::RefusedWithin,
        "planar substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         fixed plain terrain 4 0.60426044 -2.0 0.0 0.60426044 -1.0 0.0 0.60426044 1.5 0.0 0.60426044 2.5 0.0 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0
         prescribed swept capsule 0.125 0.25 at 0.8031405 0.0 0.0 turn 0.3 0 v 0.0 60.0 0.0 spin 0.0",
    ),
    (
        "a prescribed box slides along a chain it stands in within its resting depth",
        Law::RefusedWithin,
        "planar substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         prescribed swept box 0.25 0.125 0.25 at 1.0 0.25 0.0 turn 0.0 0 v 60.0 -0.0 0.0 spin 0.0
         fixed plain terrain 5 -0.5 0.1265 0.0 0.5 0.1265 0.0 1.25 0.1265 0.0 3.0 0.1265 0.0 4.0 0.1265 0.0 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0",
    ),
    (
        "a compound landing on a moving plate is carried onto a fixed box",
        Law::Squeezed,
        "planar substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         dynamic swept compound 0.25 at 0.3 0.75 0.0 turn 0.3 0 v -0.0 -60.0 -0.0 spin 0.0
         prescribed plain box 4.0 0.001 4.0 at 0.0 0.5 0.0 turn -0.0 0 v 3.0 -0.0 0.0 spin 0.0
         fixed plain box 0.25 0.125 0.25 at 1.0 0.7 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0",
    ),
    (
        "a capsule at rest on a chain at 2^19 gains no energy",
        Law::Energy,
        "planar substeps 1 advances 16 origin 524288.0 524288.0 0.0 friction 0.0 ticks 1
         dynamic swept capsule 0.125 0.25 at 1.0 0.25 0.0 turn -0.48539817 0 v 0.0 0.0 0.0 spin 0.0
         fixed plain terrain 4 -0.6714831 1.4069439 0.0 0.035623662 0.6998372 0.0 0.74273044 -0.0072695687 0.0 1.4498372 -0.71437633 0.0 at 0.0 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0",
    ),
];

#[test]
fn repaired_scenes_keep_their_law() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    for (name, law, lines) in REPAIRED {
        let scene = Scene::parse(&lines.replacen("either", tier, 1));
        if scene.spatial != SPATIAL {
            continue;
        }
        let trace = run(&scene).unwrap();
        assert_eq!(found(&scene, &trace, law), None, "{name}");
    }
}

/// Awaited (`game/physics/awaited.toml`, `[drawn]`, `energy_warm_start`):
/// the next step's warm start applies again the impulse a swept pair's row
/// spent stopping a body. A ball meeting, at 2.6 million units a second, a
/// capsule that rests against a wall stops on the first tick and leaves at
/// 284,057 units a second in the plane, and 384,019 in space, on the second.
/// LLP 1188 D2 states the repair and what it moves.
#[test]
#[ignore]
fn awaited_a_stopped_ball_gains_no_speed_from_the_warm_start() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    let lines = "either substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 2
         dynamic swept round 0.25 at 0.0 0.0 0.0 turn 0.0 0 v 2621440.0 -0.0 0.0 spin 0.0
         fixed plain box 0.5 0.25 0.5 at 0.75 0.0 0.0 turn 1.5707964 0 v 0.0 0.0 0.0 spin 0.0
         dynamic swept capsule 0.125 0.25 at 0.375 0.0 0.0 turn 0.0 0 v 0.0 0.0 0.0 spin 0.0";
    let scene = Scene::parse(&lines.replacen("either", tier, 1));
    let trace = run(&scene).unwrap();
    let speed = |s: usize| super::solid::len(trace.shots[s].rates[0].0);
    assert!(
        speed(2) <= speed(1) + 1e-3,
        "{} after {}",
        speed(2),
        speed(1)
    );
}

/// Each scene found by reading, with whether this head still breaks its law.
#[test]
#[ignore]
fn read() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    for (name, law, lines) in READ {
        let scene = Scene::parse(&lines.replacen("either", tier, 1));
        if scene.spatial != SPATIAL {
            continue;
        }
        let trace = run(&scene).unwrap();
        let all = judge(&scene, &trace);
        match all.iter().find(|f| f.law == law) {
            Some(f) => println!(
                "{name}: breaks {law:?} ({}) {:e} against {:e}",
                f.note, f.value, f.bound
            ),
            None => println!("{name}: keeps {law:?}"),
        }
        for f in all.iter().filter(|f| f.law != law) {
            println!(
                "  and {:?} ({}) {:e} against {:e}",
                f.law, f.note, f.value, f.bound
            );
        }
    }
}

/// Place a body's published pose and frame together.
fn put(trace: &mut Trace, s: usize, i: usize, c: [f64; 3]) {
    let t = &mut trace.shots[s].poses[i].translation;
    (t.x, t.y, t.z) = (c[0] as f32, c[1] as f32, c[2] as f32);
    trace.shots[s].frames[i] = super::laws::frame(&trace.shots[s].poses[i]);
}

/// The laws a scene's findings name, with their notes, in order.
fn verdicts(scene: &Scene, trace: &Trace) -> Vec<(Law, String)> {
    let mut all: Vec<(Law, String)> = judge(scene, trace)
        .into_iter()
        .map(|f| (f.law, f.note))
        .collect();
    all.sort();
    all
}

/// A report excuses the pairs it counts in its own step and no others: a
/// prescribed ball driven through two walls with one pair reported breaks
/// Through and AcceptedThrough for the other, and one driven into two walls
/// breaks Depth for the other (D4: an exhausted advance budget).
#[test]
fn seeded_one_report_for_two_prescribed_pairs() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    let ball = "prescribed swept round 0.125 at -1.0 0.0 0.0 turn 0.0 0 v 180.0 0.0 0.0 spin 0.0";
    for (walls, laws) in [
        ([0., 1.], vec![Law::Through, Law::AcceptedThrough]),
        ([1.9, 2.1], vec![Law::Depth]),
    ] {
        let mut text = format!(
            "{tier} substeps 1 advances 0 origin 0.0 0.0 0.0 friction 0.0 ticks 1\n{ball}\n"
        );
        for x in walls {
            text += &format!("fixed plain box 0.05 1.0 1.0 at {x:?} 0.0 0.0 {REST}\n");
        }
        let scene = Scene::parse(&text);
        let mut trace = run(&scene).unwrap();
        trace.shots[1].refusal = [0; 5];
        put(&mut trace, 1, 0, [2., 0., 0.]);
        for (reported, broken) in [(2, false), (1, true)] {
            trace.shots[1].uncertified = reported;
            for law in &laws {
                let found = judge(&scene, &trace).into_iter().find(|f| f.law == *law);
                assert_eq!(found.is_some(), broken, "{walls:?} {law:?} {reported}");
                if let Some(f) = found {
                    assert_eq!(f.pair, (0, 2), "{law:?}");
                }
            }
        }
        // A report in an earlier step excuses nothing in a later one.
        let late = Scene::parse(&text.replace("ticks 1", "ticks 2").replace("180.0", "0.0"));
        let mut trace = run(&late).unwrap();
        trace.shots[1].uncertified = 2;
        trace.shots[2].refusal = [0; 5];
        put(&mut trace, 2, 0, [2., 0., 0.]);
        let found = verdicts(&late, &trace);
        assert!(
            found.iter().any(|(l, _)| laws.contains(l)),
            "{walls:?} late {found:?}"
        );
    }
}

/// One world written about two origins is placed at the same coordinates
/// and gets one verdict: a frictionless ball sliding on a floor at the
/// world's origin, left 0.04 inside it and short of its travel, breaks
/// Depth and Held however the scene names its origin (D4: coarse
/// coordinates are of the placed coordinates).
#[test]
fn seeded_one_world_about_two_origins() {
    let mut seen = Vec::new();
    for origin in [0f32, super::scene::FAR] {
        let x = -origin;
        let ball = format!("dynamic swept round 0.25 at {x:?} 0.25 0.0 turn 0.0 0 v 3.0 0.0 0.0");
        let floor = format!("fixed plain box 4.0 0.25 4.0 at {x:?} -0.25 0.0 {REST}");
        let (scene, mut trace) = ran_with(16, [origin, 0., 0.], &ball, &floor);
        put(&mut trace, 1, 0, [0., 0.21, 0.]);
        let found = verdicts(&scene, &trace);
        assert!(
            found.iter().any(|(l, _)| *l == Law::Depth),
            "{origin} {found:?}"
        );
        assert!(
            found.iter().any(|(l, _)| *l == Law::Held),
            "{origin} {found:?}"
        );
        seen.push(found);
    }
    assert_eq!(seen[0], seen[1]);
}

/// A centre that passes wholly through a solid breaks Through whatever the
/// pair's resting depth: a ball of radius 1/2048 placed beyond a fixed ball
/// of the same radius that stood in its path.
#[test]
fn seeded_a_small_ball_wholly_through_a_small_ball() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    let r = 1. / 2048.;
    let scene = Scene::parse(&format!(
        "{tier} substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         dynamic swept round {r:?} at 0.0 0.0 0.0 turn 0.0 0 v 120.0 0.0 0.0 spin 0.0
         fixed plain round {r:?} at 1.001953125 0.0 0.0 {REST}"
    ));
    let mut trace = run(&scene).unwrap();
    trace.shots[0].rates[0].0 = [120., 0., 0.];
    put(&mut trace, 1, 0, [2., 0., 0.]);
    assert_eq!(found(&scene, &trace, Law::Through).as_deref(), Some(""));
}

/// The step counts an uncertified pair once, however many substeps leave
/// it so: a prescribed ball driven into a fixed box over four substeps at a
/// budget of zero is one pair (D4: an exhausted advance budget).
#[test]
fn one_uncertified_pair_is_counted_once_a_step() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    let scene = Scene::parse(&format!(
        "{tier} substeps 4 advances 0 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         prescribed swept round 0.125 at 0.875 0.0 0.0 turn 0.0 0 v 60.0 0.0 0.0 spin 0.0
         fixed plain box 1.0 1.0 1.0 at 2.0 0.0 0.0 {REST}"
    ));
    let trace = run(&scene).unwrap();
    assert_eq!(trace.shots[1].refusal, [0; 5]);
    assert_eq!(trace.shots[1].uncertified, 1);
}

/// A swept ball of a radius at most the slop, driven at a fixed ball of the
/// same radius 1 + 1/512 ahead, ends short of passing it, near the origin
/// and at 6,144 and 2^19: the pair rests no deeper than the lesser of the
/// slop and its inscribed radii, by one coordinate spacing where that is
/// larger (D4).
#[test]
fn a_small_swept_ball_stops_at_a_small_ball() {
    let tier = if SPATIAL { "spatial" } else { "planar" };
    let mut wrong = Vec::new();
    for x in [0f32, 6144., super::scene::FAR] {
        for r in [
            1. / 4096.,
            1. / 2048.,
            1. / 1024.,
            1. / 512.,
            1. / 256.,
            0.005f32,
        ] {
            let ahead = x + (1. + 1. / 512.);
            let scene = Scene::parse(&format!(
                "{tier} substeps 1 advances 16 origin {x:?} 0.0 0.0 friction 0.0 ticks 1
                 dynamic swept round {r:?} at 0.0 0.0 0.0 turn 0.0 0 v 120.0 0.0 0.0 spin 0.0
                 fixed plain round {r:?} at {:?} 0.0 0.0 {REST}",
                ahead - x
            ));
            let trace = run(&scene).unwrap();
            let end = trace.shots[1].poses[0].translation.x;
            let spacing = (x.max(1.).next_up() - x.max(1.)) as f64;
            let rest = (r as f64).min(super::laws::SLOP).max(spacing);
            let depth = 2. * r as f64 - (ahead as f64 - end as f64);
            if end > ahead || depth > rest + spacing {
                wrong.push(format!("at {x} radius {r}: ends at {end} against {ahead}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Awaited (`game/physics/awaited.toml`, `[drawn]`, `through_beside_a_face`):
/// a ball whose centre passes beside a chain's end while the ball crosses
/// the chain's front, and that ends with its centre behind the chain, is
/// seen by neither Depth nor Through: the centre's chord meets the chain's
/// line beyond its end, and a centre behind a one-sided face gives no depth.
#[test]
#[ignore]
fn awaited_a_ball_crossing_beside_a_chain_end_is_seen() {
    if SPATIAL {
        return;
    }
    let scene = Scene::parse(&format!(
        "planar substeps 1 advances 16 origin 0.0 0.0 0.0 friction 0.0 ticks 1
         dynamic swept round 0.25 at 1.6 0.5 0.0 turn 0.0 0 v -60.0 -60.0 0.0 spin 0.0
         fixed plain terrain 4 -2.0 0.0 0.0 -1.0 0.0 0.0 0.0 0.0 0.0 1.0 0.0 0.0 at 0.0 0.0 0.0 {REST}"
    ));
    let mut trace = run(&scene).unwrap();
    put(&mut trace, 1, 0, [0.6, -0.5, 0.]);
    let found = verdicts(&scene, &trace);
    let seen = found
        .iter()
        .any(|(l, _)| matches!(l, Law::Depth | Law::Through));
    assert!(seen, "{found:?}");
}
