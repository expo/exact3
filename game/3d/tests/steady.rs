//! A steady frame does no 3D work (LLP 1183.007 law 2), and an override changes
//! one solid and no other. Counts at 1,000 and 8,000 solids; no device.
#![cfg(not(target_arch = "wasm32"))]
use crate::scene;

use exact_game_3d::SolidsFault;
use exact_game_core::{Entity, Owner, Settings, Sim, Transform, View};
use exact_game_render_core::{RenderCounters, Renderer, Seen};
use scene::{draw, prepare_with, solids, Args, Team};

/// What one tick and its frames cost: the counters' growth over an advance of one
/// tick and two frames at phases one half and one, and the bytes the second frame
/// wrote, after which the view settles or not.
struct Cost {
    records: u64,
    payloads: u64,
    uploaded: u64,
    poses: u64,
    phase_only: u64,
    settled: bool,
}

fn tick(count: u32, moving: bool, faults: &[SolidsFault]) -> Cost {
    let mut producer = solids();
    for fault in faults {
        producer.inject(*fault);
    }
    let (mut sim, mut view, mut renderer) = prepare_with(Args { count, moving }, producer);
    draw(&sim, &view, &mut renderer, 1.0, true);
    let before = renderer.counters();
    renderer.advance(&mut sim, &mut [&mut view], 1, &Settings::default());
    draw(&sim, &view, &mut renderer, 0.5, false);
    let frame = renderer.counters().frame_bytes;
    draw(&sim, &view, &mut renderer, 1.0, false);
    let after: RenderCounters = renderer.counters();
    Cost {
        records: after.records_written + after.records_removed
            - before.records_written
            - before.records_removed,
        payloads: after.payloads_written - before.payloads_written,
        uploaded: after.bytes_uploaded - before.bytes_uploaded,
        poses: after.poses_written - before.poses_written,
        phase_only: after.frame_bytes - frame,
        settled: !renderer.wants_frame(&sim, &view),
    }
}

/// With nothing changed and the camera still: no record, no payload, no byte,
/// whatever the count; the frame writes only the passes' uniforms, the same at
/// both sizes; and the view settles.
#[test]
fn a_steady_frame_writes_nothing() {
    let (small, large) = (tick(1_000, false, &[]), tick(8_000, false, &[]));
    for cost in [&small, &large] {
        assert_eq!(
            (cost.records, cost.payloads, cost.uploaded, cost.poses),
            (0, 0, 0, 0)
        );
        assert!(cost.settled, "a still view settles");
    }
    assert_eq!(small.phase_only, large.phase_only, "uniforms alone");
}

/// Every solid moving: the core writes each moved pose and nothing else, and the
/// crate writes no record and no payload; a frame whose only change is its phase
/// writes the passes' uniforms alone, the same at both sizes.
fn moving(faults: &[SolidsFault]) -> Result<(), String> {
    let (small, large) = (tick(1_000, true, faults), tick(8_000, true, faults));
    for (count, cost) in [(1_000, &small), (8_000, &large)] {
        // The example's six solids and its sprite move too.
        let moved = count + 7;
        if (cost.records, cost.payloads) != (0, 0) || cost.poses != moved {
            return Err(format!(
                "{count}: {} records, {} payloads, {} poses",
                cost.records, cost.payloads, cost.poses
            ));
        }
        if cost.uploaded != cost.poses * POSE_BYTES {
            return Err(format!(
                "{count}: {} bytes for {} poses",
                cost.uploaded, cost.poses
            ));
        }
    }
    match small.phase_only == large.phase_only {
        true => Ok(()),
        false => Err(format!(
            "phase alone: {} and {}",
            small.phase_only, large.phase_only
        )),
    }
}

/// A pose slot's bytes in the generation a sync writes.
const POSE_BYTES: u64 = 40;

#[test]
fn moving_solids_cost_their_poses_and_nothing_of_this_crate() {
    moving(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_material_rewritten_each_sync_is_refused() {
    let refused = moving(&[SolidsFault::RewriteEachSync]).unwrap_err();
    eprintln!("seeded: {refused}");
    assert!(refused.contains("payloads"), "{refused}");
}

/// A team's colour given to one cube, changed, and taken away: one record and its
/// own payload; then its payload alone; then one record, back to the material's.
/// No other solid's record or report changes.
fn override_one(faults: &[SolidsFault]) -> Result<(), String> {
    let mut producer = solids();
    for fault in faults {
        producer.inject(*fault);
    }
    let args = Args::default();
    let (mut sim, mut view, mut renderer) = prepare_with(args, producer);
    let cube = Entity {
        index: 1,
        generation: 0,
    };
    let before = report(&renderer, &sim, &view);
    let steps: [(Option<[u8; 3]>, u64, u64); 3] = [
        (Some([200, 20, 20]), 1, 1),
        (Some([20, 200, 20]), 0, 1),
        (None, 1, 0),
    ];
    for (team, records, payloads) in steps {
        let was = renderer.counters();
        sim.edit(|w| match team {
            Some(colour) => w.insert(cube, Team { colour }),
            None => drop(w.remove::<Team>(cube)),
        });
        renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let now = renderer.counters();
        let wrote = (
            now.records_written - was.records_written,
            now.payloads_written - was.payloads_written,
        );
        if wrote != (records, payloads) {
            return Err(format!(
                "{team:?}: wrote {wrote:?}, not ({records}, {payloads})"
            ));
        }
        let after = report(&renderer, &sim, &view);
        let changed: Vec<_> = (0..before.len())
            .filter(|n| before[*n] != after[*n])
            .map(|n| after[n].owner.clone())
            .collect();
        let expected = match team {
            Some(_) => vec![exact_game_core::Owner::Entity(cube)],
            None => Vec::new(),
        };
        if changed != expected {
            return Err(format!("{team:?} changed {changed:?}"));
        }
    }
    Ok(())
}

fn report(renderer: &Renderer, sim: &Sim, view: &View) -> Vec<Seen> {
    let mut seen = renderer.report(sim, view, 1.0).seen;
    seen.retain(|seen| seen.producer == "solids");
    seen
}

#[test]
fn an_override_changes_one_solid_and_writes_one_record() {
    override_one(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_override_into_the_shared_material_is_refused() {
    let refused = override_one(&[SolidsFault::OverrideShared]).unwrap_err();
    eprintln!("seeded: {refused}");
}

/// The class a solid's record is drawn in, from its sort key's top byte; bit 2
/// is a mirrored owner's.
fn mirrored(renderer: &Renderer, sim: &Sim, view: &View, owner: Entity) -> bool {
    let seen = report(renderer, sim, view);
    let seen = seen.iter().find(|seen| seen.owner == Owner::Entity(owner));
    seen.expect("the cube is seen").record.sort >> 56 & 4 != 0
}

/// A cube whose owner's scale turns to mirror it, with no look changed, is drawn
/// as mirrored, and as it was when the scale turns back: its handedness follows
/// its pose, not only its look.
fn mirror_by_pose(faults: &[SolidsFault]) -> Result<(), String> {
    let mut producer = solids();
    for fault in faults {
        producer.inject(*fault);
    }
    let args = Args::default();
    let (mut sim, mut view, mut renderer) = prepare_with(args, producer);
    let cube = Entity {
        index: 1,
        generation: 0,
    };
    for (x, expected) in [(-1.0, true), (1.0, false)] {
        sim.edit(|w| w.get_mut::<Transform>(cube).unwrap().0.scale.x = x);
        renderer.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        let drawn = mirrored(&renderer, &sim, &view, cube);
        eprintln!("scale x {x}: drawn mirrored {drawn}");
        if drawn != expected {
            return Err(format!("scale x {x}: drawn mirrored {drawn}"));
        }
    }
    Ok(())
}

#[test]
fn a_solid_s_handedness_follows_its_pose() {
    mirror_by_pose(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_handedness_ignored_by_pose_is_refused() {
    let refused = mirror_by_pose(&[SolidsFault::HandednessIgnored]).unwrap_err();
    eprintln!("seeded: {refused}");
}
