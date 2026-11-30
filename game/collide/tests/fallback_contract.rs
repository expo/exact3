//! What a root's world pose falling back to its `Transform` (LLP 1183.005 P2)
//! does to the saved state collision derives from world poses: a collider's
//! `Extent` is saved and hashed, and is written from the world pose.

use exact_game_collide::{self as collide, Collider, Filter, Ray, Shape};
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use exact_game_spatial::{Extent, Grid};
use std::panic::{catch_unwind, AssertUnwindSafe};

struct Metres;
impl Grid for Metres {
    const CELL: f32 = 4.0;
    const COARSE: u32 = 64;
}

/// A rotation's bits, and whether its entity has a parent whose transform is
/// the identity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Setup {
    pub rotation: [u32; 4],
    pub parented: u32,
}

/// One box collider, turned by the setup's rotation, as a root or under an
/// identity parent; each tick refreshes the extents.
struct Boxed;
impl Game for Boxed {
    type Args = Setup;
    fn registration() -> Registration {
        collide::register::<Metres>(Registration::new())
    }
    fn setup(w: &mut World, s: &Setup) {
        let [x, y, z, q] = s.rotation.map(f32::from_bits);
        let pose = Pose {
            translation: Vec3::new(5.0, 1.0, 0.0),
            rotation: Quat { x, y, z, w: q },
            scale: Vec3::ONE,
        };
        let half = Vec3::new(1.0, 0.5, 0.25);
        let e = w.spawn((Transform(pose), Collider::new(Shape::Box { half })));
        if s.parented != 0 {
            let parent = w.spawn(Transform(Pose::IDENTITY));
            w.set_parent(e, Some(parent)).unwrap();
        }
    }
    fn tick(w: &mut World, _: &Input, _: &Setup) {
        collide::refresh(w);
    }
}

const PAST: [u32; 4] = [0x3ec4_7177, 0x3f61_8408, 0x3d96_1c19, 0x3e88_d136];
const UNIT: [u32; 4] = [0, 0, 0x3e7d_5777, 0x3f78_0aa5];
const LENGTH_TWO: [u32; 4] = [0, 0, 0x3efd_5777, 0x3ff8_0aa5];
const ZERO: [u32; 4] = [0; 4];

/// The collider's saved extent, its world pose and the world's hash, after two
/// ticks.
fn run(rotation: [u32; 4], parented: bool) -> ([u32; 3], [u32; 10], u64) {
    let parented = u32::from(parented);
    let setup = Setup { rotation, parented };
    let mut sim = Sim::new::<Boxed>(setup, 1, Identity::default()).unwrap();
    sim.step(2);
    let w = sim.world();
    let mut found = None;
    w.query::<(&Collider, &Extent, &WorldPose)>()
        .for_each(|(_, extent, pose)| found = Some((*extent, pose.0)));
    let (extent, pose) = found.unwrap();
    let (t, r, s) = (pose.translation, pose.rotation, pose.scale);
    let pose = [t.x, t.y, t.z, r.x, r.y, r.z, r.w, s.x, s.y, s.z].map(f32::to_bits);
    let half = [extent.half.x, extent.half.y, extent.half.z].map(f32::to_bits);
    (half, pose, sim.hash())
}

#[test]
fn the_rotations_are_what_their_names_say() {
    let off = |q: [u32; 4]| {
        let [x, y, z, w] = q.map(f32::from_bits);
        let q = Quat { x, y, z, w };
        q.dot(q)
    };
    assert!((off(UNIT) - 1.0).abs() <= 1e-5);
    assert!((off(PAST) - 1.0).abs() > 1e-5);
    assert!((off(LENGTH_TWO) - 4.0).abs() < 1e-4);
}

/// The hashes this file's worlds had on the tree before the fallback, each
/// read there by this file's `print_the_hashes`.
const BEFORE: [([u32; 4], bool, u64); 6] = [
    (UNIT, false, 0x4ac8_30af_90bf_8c5b),
    (UNIT, true, 0x93db_fe1f_228d_3306),
    (PAST, false, 0x160a_656e_1016_271e),
    (PAST, true, 0xcb4f_7925_1b48_a175),
    (LENGTH_TWO, false, 0xdbdc_65f8_619f_f465),
    (LENGTH_TWO, true, 0xd1ed_1f82_f11a_10ca),
];

#[test]
#[ignore = "prints this file's hashes, for the table read on another tree"]
fn print_the_hashes() {
    for rotation in [UNIT, PAST, LENGTH_TWO] {
        for parented in [false, true] {
            let (half, _, hash) = run(rotation, parented);
            println!("{rotation:x?} parented {parented}: extent {half:x?} hash {hash:#018x}");
        }
    }
}

/// Evidence: where a root's rotation is of unit length, its world's hash is
/// what it was before the fallback; under an identity parent every world's is.
#[test]
fn a_unit_root_and_every_child_hash_as_before() {
    for (rotation, parented, before) in BEFORE {
        if rotation == UNIT || parented {
            let (_, _, hash) = run(rotation, parented);
            assert_eq!(hash, before, "{rotation:x?} parented {parented}");
        }
    }
}

#[test]
fn finding_a_root_whose_rotation_is_not_unit_hashes_as_before() {
    let mut moved = Vec::new();
    for (rotation, parented, before) in BEFORE {
        let (half, _, hash) = run(rotation, parented);
        if hash != before {
            moved.push((rotation, parented, half, hash));
        }
    }
    assert!(moved.is_empty(), "hashes moved: {moved:x?}");
}

#[test]
fn finding_an_identity_parent_leaves_a_saved_extent_as_it_is() {
    for rotation in [UNIT, PAST, LENGTH_TWO] {
        let (root, root_pose, _) = run(rotation, false);
        let (child, child_pose, _) = run(rotation, true);
        assert_eq!(
            root, child,
            "{rotation:x?}: extents {root:x?} and {child:x?}, world poses {root_pose:x?} \
             and {child_pose:x?}"
        );
    }
}

fn refused(rotation: [u32; 4], parented: bool) -> Option<String> {
    let caught = catch_unwind(AssertUnwindSafe(|| run(rotation, parented)));
    caught.err().map(|panic| {
        let text = panic.downcast_ref::<String>().cloned();
        text.or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

/// Evidence: a collider under an identity parent whose transform's rotation has
/// no length is placed, its world pose turned by the identity.
#[test]
fn a_child_whose_rotation_has_no_length_is_placed() {
    assert_eq!(refused(ZERO, true), None);
}

#[test]
fn finding_a_root_whose_rotation_has_no_length_is_placed_as_before() {
    let found = refused(ZERO, false);
    assert_eq!(found, None);
}

/// Whether a ray straight down onto a point of the box, nine tenths of the way
/// from its centre along its own x axis, hits it.
fn hit(rotation: [u32; 4], parented: bool) -> bool {
    let parented = u32::from(parented);
    let setup = Setup { rotation, parented };
    let mut sim = Sim::new::<Boxed>(setup, 1, Identity::default()).unwrap();
    sim.step(2);
    let (s, c) = (0.5f32.sin(), 0.5f32.cos());
    let at = Vec3::new(5.0 + 0.9 * c, 1.0 + 0.9 * s, 5.0);
    sim.edit(|w| {
        let ray = Ray {
            origin: at,
            direction: Vec3::new(0.0, 0.0, -1.0),
            max: 10.0,
            filter: Filter::ALL,
        };
        collide::of(w).raycast(&ray).is_some()
    })
}

/// Evidence: the ray hits the box turned half a radian about z, at unit length
/// and at length two, as a root and as a child.
#[test]
fn a_ray_onto_the_box_hits_it() {
    for rotation in [UNIT, LENGTH_TWO] {
        assert!(hit(rotation, false) && hit(rotation, true), "{rotation:x?}");
    }
}

/// Compare the actual placed shape, ray, index and saved extent. Remove the
/// identity-parent edge after observing them so both hashes cover identical links.
fn observations(
    rotation: [u32; 4],
    child: bool,
    raw: bool,
) -> (
    Extent,
    exact_game_spatial::Aabb,
    exact_game_collide::Placed,
    bool,
    u64,
) {
    let mut sim = Sim::new::<Boxed>(
        Setup {
            rotation: UNIT,
            parented: 0,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    let e = sim.world().query::<&Collider>().iter().next().unwrap().0;
    #[cfg(debug_assertions)]
    if raw {
        sim.inject_hier(HierFault::CopyAsGiven);
    }
    let _ = raw;
    let [x, y, z, w] = rotation.map(f32::from_bits);
    sim.edit(|world| {
        let p = world.spawn(Transform(Pose::IDENTITY));
        if child {
            world.set_parent(e, Some(p)).unwrap();
        }
        let mut t = world.require_mut::<Transform>(e);
        t.0.rotation = Quat { x, y, z, w };
        t.0.translation.z = -0.0;
    });
    sim.step(1);
    let extent = *sim.world().require::<Extent>(e);
    let (bounds, placed, hit) = sim.edit(|world| {
        let bounds = exact_game_spatial::of(world).bounds(e).unwrap();
        let c = collide::of(world);
        let placed = c.placed(e).unwrap();
        let ray = Ray {
            origin: Vec3::new(5.0, 1.0, 4.0),
            direction: -Vec3::Z,
            max: 10.0,
            filter: Filter::ALL,
        };
        (bounds, placed, c.raycast(&ray).is_some())
    });
    sim.edit(|world| world.set_parent(e, None).unwrap());
    (extent, bounds, placed, hit, sim.hash())
}

#[test]
fn collision_answers_and_hash_match_after_the_identity_edge_is_removed() {
    for rotation in [UNIT, LENGTH_TWO, ZERO] {
        assert_eq!(
            observations(rotation, false, false),
            observations(rotation, true, false)
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_raw_collision_changes_the_saved_extent_and_hash() {
    let raw = observations(LENGTH_TWO, false, true);
    let expected = observations(LENGTH_TWO, true, false);
    assert_ne!(raw.0, expected.0);
    assert_ne!(raw.4, expected.4);
}

/// Give the grid an independently authored extent, then read its incremental
/// result and its rebuild without collision deriving any geometry for this row.
fn indexed(rotation: [u32; 4], child: bool, raw: bool) -> (exact_game_spatial::Aabb, u64) {
    let mut sim = Sim::new::<Boxed>(
        Setup {
            rotation: UNIT,
            parented: 0,
        },
        1,
        Identity::default(),
    )
    .unwrap();
    #[cfg(debug_assertions)]
    if raw {
        sim.inject_hier(HierFault::CopyAsGiven);
    }
    let _ = raw;
    let e = sim.edit(|w| {
        let p = w.spawn(Transform(Pose::IDENTITY));
        let e = w.spawn((
            Transform(Pose::IDENTITY),
            Extent {
                half: Vec3::new(1.0, 0.5, 0.25),
            },
        ));
        if child {
            w.set_parent(e, Some(p)).unwrap();
        }
        e
    });
    sim.edit(|w| assert!(exact_game_spatial::of(w).bounds(e).is_some()));
    sim.edit(|w| {
        let [x, y, z, wq] = rotation.map(f32::from_bits);
        let mut t = w.require_mut::<Transform>(e);
        t.0.rotation = Quat { x, y, z, w: wq };
        t.0.translation.z = -0.0;
    });
    let bounds = sim.edit(|w| {
        assert!(exact_game_spatial::Spatial::rebuilt_equals(w));
        exact_game_spatial::of(w).bounds(e).unwrap()
    });
    sim.edit(|w| w.set_parent(e, None).unwrap());
    (bounds, sim.hash())
}

#[test]
fn incremental_and_rebuilt_grid_bounds_match_the_identity_parent() {
    for q in [UNIT, LENGTH_TWO, ZERO] {
        assert_eq!(indexed(q, false, false), indexed(q, true, false));
    }
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_raw_grid_rotation_changes_its_indexed_bounds() {
    assert_ne!(
        indexed(LENGTH_TWO, false, true).0,
        indexed(LENGTH_TWO, true, false).0
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_raw_queries_refuse_a_previously_placed_zero_rotation() {
    for ray in [false, true] {
        let mut sim = Sim::new::<Boxed>(
            Setup {
                rotation: ZERO,
                parented: 0,
            },
            1,
            Identity::default(),
        )
        .unwrap();
        sim.step(2);
        let e = sim.world().query::<&Collider>().iter().next().unwrap().0;
        let query = |w: &mut World| {
            let c = collide::of(w);
            if ray {
                c.raycast(&Ray {
                    origin: Vec3::new(5.0, 1.0, 4.0),
                    direction: -Vec3::Z,
                    max: 10.0,
                    filter: Filter::ALL,
                })
                .is_some()
            } else {
                c.placed(e).is_some()
            }
        };
        assert!(sim.edit(query));
        sim.inject_hier(HierFault::CopyAsGiven);
        assert!(catch_unwind(AssertUnwindSafe(|| sim.edit(query))).is_err());
    }
}
