//! Retained school storage preserves answers, selection, and refusal arguments.
#![cfg(debug_assertions)]

use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_spatial::{self as spatial, Extent, Filter, Grid, Layers};
use exact_game_steer::{
    school_each, school_each_buffered, seek, Fault, Limits, Plane, SchoolRule, SchoolScratch, Steer,
};
use std::panic::{catch_unwind, AssertUnwindSafe};

struct Four;
impl Grid for Four {
    const CELL: f32 = 4.0;
    const COARSE: u32 = 64;
}

struct Poses;
impl Game for Poses {
    type Args = Vec<Pose>;
    fn registration() -> Registration {
        spatial::register::<Four>(Registration::new())
    }
    fn setup(world: &mut World, poses: &Vec<Pose>) {
        for &pose in poses {
            world.spawn((Transform(pose), Extent { half: Vec3::ZERO }));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &Vec<Pose>) {}
}

struct PoseConsumption;
impl Game for PoseConsumption {
    type Args = ();
    fn registration() -> Registration {
        spatial::register::<Four>(Registration::new())
    }
    fn setup(world: &mut World, _: &()) {
        world.spawn((Transform(at(0.0, 0.0, 0.0)), Extent { half: Vec3::ZERO }));
        world.spawn((Transform(at(1.0, 0.5, 0.0)), Extent { half: Vec3::ZERO }));
        world.spawn((Transform(at(12.0, 0.0, 0.0)),));
        world.spawn((Transform(at(3.0, 0.0, 0.0)), Extent { half: Vec3::ZERO }));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

fn at(x: f32, y: f32, z: f32) -> Pose {
    Pose {
        translation: Vec3::new(x, y, z),
        ..Pose::IDENTITY
    }
}

fn bad_rotation(mut pose: Pose) -> Pose {
    pose.rotation = Quat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 2.0,
    };
    pose
}

fn entities(sim: &Sim) -> Vec<Entity> {
    sim.world()
        .query::<&Transform>()
        .iter()
        .map(|(entity, _)| entity)
        .collect()
}

fn bits(steer: Steer) -> [u32; 7] {
    [
        steer.velocity.x,
        steer.velocity.y,
        steer.velocity.z,
        steer.facing.x,
        steer.facing.y,
        steer.facing.z,
        steer.facing.w,
    ]
    .map(f32::to_bits)
}

fn panic_message(f: impl FnOnce()) -> Option<String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(()) => None,
        Err(payload) => payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .or_else(|| Some("<non-string panic>".to_owned())),
    }
}

fn rule(max: usize, plane: Plane, fault: Fault) -> SchoolRule {
    SchoolRule::new(
        20.0,
        max,
        Limits::new(6.0, 100.0, 60).in_plane(plane).seeded(fault),
    )
    .with_separation(1.5, 2.0)
    .with_weights(2.0, 1.0, 1.0)
}

fn one(sim: &mut Sim, mover: Entity, rule: &SchoolRule) -> Result<Steer, String> {
    let mut out = [Steer::ZERO];
    sim.edit(|world| {
        let view = spatial::of(world);
        match panic_message(|| school_each(&view, &[mover], rule, &mut out)) {
            Some(message) => Err(message),
            None => Ok(out[0]),
        }
    })
}

fn check_pose_consumption(fault: Fault) -> Result<(), String> {
    let mut unrelated = Sim::new::<PoseConsumption>((), 1, Identity::default()).unwrap();
    let ue = entities(&unrelated);
    let zero = rule(0, Plane::Xy, fault);
    let before = one(&mut unrelated, ue[0], &zero)?;
    unrelated.edit(|world| {
        world.require_mut::<Transform>(ue[2]).0.translation.x = f32::NAN;
    });
    let after = one(&mut unrelated, ue[0], &zero)?;
    if bits(after) != bits(before) {
        return Err("an unrelated bad pose changed the mover bits".to_owned());
    }

    let mut cut = Sim::new::<PoseConsumption>((), 1, Identity::default()).unwrap();
    let ce = entities(&cut);
    let nearest = rule(1, Plane::Xy, fault);
    let before = one(&mut cut, ce[0], &nearest)?;
    cut.edit(|world| world.require_mut::<Transform>(ce[3]).0 = bad_rotation(at(3.0, 0.0, 0.0)));
    let after = one(&mut cut, ce[0], &nearest)?;
    if bits(after) != bits(before) {
        return Err("a bad pose beyond the neighbour cut changed the mover bits".to_owned());
    }

    let mover_sentence = "steer: `mover WorldPose.rotation` is not a unit quaternion (Quat { x: 0.0, y: 0.0, z: 0.0, w: 2.0 }, tolerance 0.0001); normalize the rotation before steering";
    let mut bad_mover = Sim::new::<PoseConsumption>((), 1, Identity::default()).unwrap();
    bad_mover.inject_hier(HierFault::CopyAsGiven);
    let me = entities(&bad_mover);
    bad_mover
        .edit(|world| world.require_mut::<Transform>(me[0]).0 = bad_rotation(at(0.0, 0.0, 0.0)));
    let got = one(&mut bad_mover, me[0], &nearest).expect_err("bad mover pose succeeded");
    if got != mover_sentence {
        return Err(format!("bad mover refusal was {got:?}"));
    }

    let neighbour_sentence = "steer: `neighbour WorldPose.rotation` is not a unit quaternion (Quat { x: 0.0, y: 0.0, z: 0.0, w: 2.0 }, tolerance 0.0001); normalize the rotation before steering";
    let mut bad_neighbour = Sim::new::<PoseConsumption>((), 1, Identity::default()).unwrap();
    bad_neighbour.inject_hier(HierFault::CopyAsGiven);
    let ne = entities(&bad_neighbour);
    bad_neighbour
        .edit(|world| world.require_mut::<Transform>(ne[1]).0 = bad_rotation(at(1.0, 0.5, 0.0)));
    let got =
        one(&mut bad_neighbour, ne[0], &nearest).expect_err("bad kept-neighbour pose succeeded");
    if got != neighbour_sentence {
        return Err(format!("bad neighbour refusal was {got:?}"));
    }
    Ok(())
}

#[test]
fn only_consumed_school_poses_are_checked_under_their_old_names() {
    check_pose_consumption(Fault::None).unwrap();
}

#[test]
fn seeded_scan_wide_pose_check_is_refused() {
    let why =
        check_pose_consumption(Fault::CheckAllSchoolPoses).expect_err("the seeded failure passed");
    assert!(
        why.contains("school WorldPose") || why.contains("refusal"),
        "{why}"
    );
}

fn compare_buffered(
    sim: &mut Sim,
    movers: &[Entity],
    rule: &SchoolRule,
    scratch: &mut SchoolScratch,
) -> Result<(), String> {
    let mut buffered = vec![Steer::ZERO; movers.len()];
    let mut allocating = vec![Steer::ZERO; movers.len()];
    sim.edit(|world| {
        let view = spatial::of(world);
        school_each_buffered(&view, movers, rule, scratch, &mut buffered);
        school_each(&view, movers, rule, &mut allocating);
    });
    for (i, (&kept, &fresh)) in buffered.iter().zip(&allocating).enumerate() {
        if bits(kept) != bits(fresh) {
            return Err(format!(
                "mover {i} retained {:?}, fresh {:?}",
                bits(kept),
                bits(fresh)
            ));
        }
    }
    Ok(())
}

fn compare_missing_mover(
    sim: &mut Sim,
    mover: Entity,
    rule: &SchoolRule,
    scratch: &mut SchoolScratch,
) -> Result<(), String> {
    sim.edit(|world| {
        let view = spatial::of(world);
        let mut buffered = [Steer::ZERO];
        let mut allocating = [Steer::ZERO];
        let kept =
            panic_message(|| school_each_buffered(&view, &[mover], rule, scratch, &mut buffered));
        let fresh = panic_message(|| school_each(&view, &[mover], rule, &mut allocating));
        match (kept, fresh) {
            (Some(a), Some(b)) if a == b => Ok(()),
            pair => Err(format!("removed mover refusals differed: {pair:?}")),
        }
    })
}

fn check_scratch_reuse(fault: Fault) -> Result<(), String> {
    let poses = vec![
        at(0.0, 0.0, 0.0),
        at(1.0, 2.0, 3.0),
        at(-2.0, 1.0, 4.0),
        at(3.0, -1.0, 2.0),
    ];
    let mut sim = Sim::new::<Poses>(poses, 1, Identity::default()).unwrap();
    sim.hold_confirmation();
    let checkpoint = sim.checkpoint();
    let original = entities(&sim);
    let xy = rule(3, Plane::Xy, fault);
    let xz = rule(3, Plane::Xz, fault);
    let mut scratch = SchoolScratch::new();
    compare_buffered(&mut sim, &original, &xy, &mut scratch)?;

    sim.edit(|world| {
        world.remove::<Transform>(original[3]);
    });
    compare_buffered(&mut sim, &original[..3], &xy, &mut scratch)?;
    compare_missing_mover(&mut sim, original[3], &xy, &mut scratch)?;

    let reused = sim.edit(|world| {
        world.despawn(original[2]);
        world.spawn((Transform(at(7.0, 2.0, -4.0)), Extent { half: Vec3::ZERO }))
    });
    if reused.index != original[2].index || reused.generation == original[2].generation {
        return Err("the despawn fixture did not reuse its entity index".to_owned());
    }
    compare_buffered(
        &mut sim,
        &[original[0], original[1], reused],
        &xy,
        &mut scratch,
    )?;

    sim.restore(&checkpoint)
        .map_err(|error| error.to_string())?;
    compare_buffered(&mut sim, &original, &xy, &mut scratch)?;

    let mut other = Sim::new::<Poses>(
        vec![at(9.0, 1.0, 2.0), at(8.0, -3.0, 5.0), at(7.0, 4.0, -6.0)],
        2,
        Identity::default(),
    )
    .unwrap();
    let other_movers = entities(&other);
    compare_buffered(&mut other, &other_movers, &xy, &mut scratch)?;
    compare_buffered(&mut other, &other_movers, &xz, &mut scratch)?;
    Ok(())
}

#[test]
fn one_scratch_matches_fresh_storage_across_every_lifetime_change() {
    check_scratch_reuse(Fault::None).unwrap();
}

#[test]
fn seeded_projection_that_is_not_cleared_is_refused() {
    let why =
        check_scratch_reuse(Fault::KeepSchoolProjection).expect_err("the seeded failure passed");
    assert!(why.contains("removed mover refusals differed"), "{why}");
}

struct ReferenceScene;
impl Game for ReferenceScene {
    type Args = ();
    fn registration() -> Registration {
        spatial::register::<Four>(Registration::new())
    }
    fn setup(world: &mut World, _: &()) {
        world.spawn((
            Transform(Pose::IDENTITY),
            Extent { half: Vec3::ZERO },
            Layers(1),
        ));
        let tied = [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::new(0.0, -1.0, 0.0),
        ];
        for i in 0..38 {
            let point = tied
                .get(i)
                .copied()
                .unwrap_or_else(|| Vec3::new(i as f32 - 1.0, (i % 3) as f32 - 1.0, 0.0));
            let layer = if matches!(i, 5 | 17 | 29) { 2 } else { 1 };
            world.spawn((
                Transform(Pose {
                    translation: point,
                    ..Pose::IDENTITY
                }),
                Extent { half: Vec3::ZERO },
                Layers(layer),
            ));
        }
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
}

fn reference(view: &spatial::View<'_>, mover: Entity, rule: &SchoolRule) -> Steer {
    let reader = view.reader();
    let from = reader.get::<WorldPose>(mover).unwrap().0;
    let mut candidates = Vec::new();
    reader
        .query::<&WorldPose>()
        .for_each_entity(|entity, pose| {
            if entity == mover || reader.get::<Extent>(entity).is_none() {
                return;
            }
            if reader
                .get::<Layers>(entity)
                .is_some_and(|layers| layers.0 & 1 == 0)
            {
                return;
            }
            let d = pose.0.translation - from.translation;
            let distance2 = f64::from(d.x) * f64::from(d.x)
                + f64::from(d.y) * f64::from(d.y)
                + f64::from(d.z) * f64::from(d.z);
            if distance2 <= f64::from(rule.radius) * f64::from(rule.radius) {
                candidates.push((distance2, entity, pose.0));
            }
        });
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.index.cmp(&b.1.index)));
    candidates.truncate(rule.max_neighbours);
    candidates.sort_by_key(|candidate| candidate.1.index);

    let mut centre = [0.0f64; 2];
    for (_, _, pose) in candidates {
        centre[0] += f64::from(pose.translation.x - from.translation.x);
        centre[1] += f64::from(pose.translation.y - from.translation.y);
    }
    let length = (centre[0] * centre[0] + centre[1] * centre[1]).sqrt();
    let mut want = [1.0f64, 0.0f64];
    if length > 0.0 {
        want[0] += centre[0] / length;
        want[1] += centre[1] / length;
    }
    let length = (want[0] * want[0] + want[1] * want[1]).sqrt();
    let direction = if length > 1e-6 {
        Vec3::new((want[0] / length) as f32, (want[1] / length) as f32, 0.0)
    } else {
        Vec3::X
    };
    seek(Pose::IDENTITY, direction * 64.0, 0.0, rule.limits)
}

#[test]
fn buffered_school_matches_sort_all_reference_at_the_ordering_boundaries() {
    let mut sim = Sim::new::<ReferenceScene>((), 1, Identity::default()).unwrap();
    let mover = entities(&sim)[0];
    let mut scratch = SchoolScratch::new();
    for max in [0, 32, 33] {
        let rule = SchoolRule::new(100.0, max, Limits::new(6.0, 100.0, 60).in_plane(Plane::Xy))
            .with_weights(0.0, 0.0, 1.0)
            .with_filter(Filter::layers(1));
        let mut got = [Steer::ZERO];
        sim.edit(|world| {
            let view = spatial::of(world);
            school_each_buffered(&view, &[mover], &rule, &mut scratch, &mut got);
            let expected = reference(&view, mover, &rule);
            assert_eq!(bits(got[0]), bits(expected), "max_neighbours={max}");
        });
    }
}

fn check_scratch_cost_docs(source: &str) -> Result<(), String> {
    let blocks = [
        (
            "SchoolScratch",
            source
                .split_once("/// Caller-owned school storage")
                .and_then(|(_, rest)| rest.split_once("#[derive(Default)]"))
                .map(|(docs, _)| docs),
        ),
        (
            "school_each_buffered",
            source
                .split_once("/// [`school_each`] with storage")
                .and_then(|(_, rest)| rest.split_once("pub fn school_each_buffered"))
                .map(|(docs, _)| docs),
        ),
    ];
    for (item, docs) in blocks {
        let docs = docs.ok_or_else(|| format!("{item} has no checked cost documentation"))?;
        for statement in [
            "across restores and worlds",
            "whole `WorldPose` column",
            "highest seen index",
            "current extent",
        ] {
            if !docs.contains(statement) {
                return Err(format!("{item} does not state {statement:?}"));
            }
        }
    }
    Ok(())
}

#[test]
fn scratch_docs_state_the_column_scan_capacity_and_clear_bound() {
    check_scratch_cost_docs(include_str!("../src/school.rs")).unwrap();
}

#[test]
fn seeded_incomplete_scratch_cost_docs_are_refused() {
    let seeded =
        include_str!("../src/school.rs").replace("whole `WorldPose` column", "pose column");
    let why = check_scratch_cost_docs(&seeded).expect_err("the seeded failure passed");
    assert!(why.contains("whole `WorldPose` column"), "{why}");
}

fn school_pose(rotation: Quat, child: bool, raw: bool) -> Result<([u32; 7], u64), String> {
    let mut sim = Sim::new::<PoseConsumption>((), 1, Identity::default()).unwrap();
    let e = entities(&sim)[0];
    if raw {
        sim.inject_hier(HierFault::CopyAsGiven);
    }
    sim.edit(|w| {
        let p = w.spawn(Transform(Pose::IDENTITY));
        if child {
            w.set_parent(e, Some(p)).unwrap();
        }
        let mut t = w.require_mut::<Transform>(e);
        t.0.rotation = rotation;
        t.0.translation.x = -0.0;
    });
    let output = bits(one(&mut sim, e, &rule(2, Plane::Xy, Fault::None))?);
    sim.edit(|w| w.set_parent(e, None).unwrap());
    Ok((output, sim.hash()))
}

#[test]
fn schooling_reads_the_admitted_mover_and_neighbours() {
    for q in [
        Quat::default(),
        Quat {
            z: 1.0,
            w: 1.75,
            ..Quat::default()
        },
        Quat::IDENTITY,
    ] {
        assert_eq!(
            school_pose(q, false, false).unwrap(),
            school_pose(q, true, false).unwrap()
        );
    }
}

#[test]
fn seeded_an_unadmitted_school_mover_fails_its_rotation_check() {
    assert!(school_pose(Quat::default(), false, true)
        .unwrap_err()
        .contains("mover WorldPose.rotation"));
}
