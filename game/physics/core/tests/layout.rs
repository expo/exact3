use core::mem::size_of;
use exact_game_core::{Entity, PagedMap};
use exact_game_data::{decode, encode, Data, Named, SavedField};
use exact_game_physics_core::*;

fn roundtrip<T: Data + PartialEq + std::fmt::Debug>(value: T) {
    let bytes = encode(&value);
    let restored = decode::<T>(&bytes).unwrap();
    assert_eq!(value, restored);
    assert_eq!(encode(&restored), bytes);
}

fn layout<T: SavedField + Named + Copy + Default + PartialEq + std::fmt::Debug>(bytes: usize) {
    assert_eq!(size_of::<T>(), bytes, "{}", T::NAME);
    assert!(T::INLINE && T::NAME.starts_with("exact.physics."));
    roundtrip(T::default());
}

#[test]
fn saved_row_widths_and_inline_encodings() {
    layout::<MotionKind>(1);
    layout::<CcdMode>(1);
    layout::<EntityKey>(8);
    layout::<RigidBody2D>(16);
    layout::<RigidBody3D>(16);
    layout::<Velocity2D>(16);
    layout::<Velocity3D>(28);
    layout::<Forces2D>(12);
    layout::<Forces3D>(24);
    layout::<MassProps2D>(16);
    layout::<MassProps3D>(40);
    layout::<Material>(8);
    layout::<ShapeRef>(8);
    layout::<KinematicTarget>(44);
    layout::<Gravity2D>(8);
    layout::<Gravity3D>(12);
    layout::<PhysicsConfig>(48);
    layout::<Limits>(64);
    layout::<ManifoldKey>(24);
    layout::<ManifoldMeta2D>(28);
    layout::<ManifoldImpulse2D>(16);
    layout::<ManifoldMeta3D>(48);
    layout::<ManifoldImpulse3D>(48);
    layout::<Joint2D>(44);
    layout::<Joint3D>(52);
    layout::<JointImpulse2D>(4);
    layout::<JointImpulse3D>(4);
    layout::<Pair>(16);
    layout::<Impact>(48);
    layout::<RebuildState>(36);
    layout::<AcceptedSettings>(60);
    layout::<SolverDiagnostics>(96);
}

#[test]
fn generations_sort_numerically_and_survive_conversion() {
    let e = Entity {
        index: 1,
        generation: u32::MAX,
    };
    let old = EntityKey::from_entity(e);
    assert_eq!(old.to_entity(), e);
    let next = EntityKey {
        index: 2,
        generation: 0,
    };
    let new_generation = EntityKey {
        generation: 1,
        ..next
    };
    assert!(old < next && next < new_generation);
    let pair = Pair::new(next, old).unwrap();
    assert_eq!(
        pair,
        Pair {
            low: old,
            high: next
        }
    );
    assert!(Pair::new(next, next).is_err());
    roundtrip(pair);
    roundtrip(ManifoldImpulse3D {
        jn: [1., 2., 3., 4.],
        jt1: [-0.5, 0.25, -1., 0.125],
        jt2: [3., -2., 0.75, -1.5],
    });
    roundtrip(SolverDiagnostics {
        accepted_shape_table: Some(0x1234),
        degraded_narrowphase: u64::MAX,
        clamped_ccd: 1 << 40,
        accepted_settings: Some(AcceptedSettings {
            config: PhysicsConfig::default(),
            gravity: [0., -10., 0.],
        }),
    });
}

fn key(low_subshape: u32) -> ManifoldKey {
    ManifoldKey {
        high: EntityKey {
            index: 1,
            generation: 0,
        },
        low_subshape,
        ..Default::default()
    }
}

fn map_stride<V: Data + Copy + 'static>(value: V) -> usize {
    let mut map = PagedMap::new();
    map.insert(key(0), value);
    map.insert(key(1), value);
    // Consecutive live slots in the same leaf expose the actual private entry stride.
    let address = |slot| map.get(&key(slot)).unwrap() as *const V as usize;
    address(1) - address(0)
}

#[test]
fn actual_manifold_map_entries_include_the_key_and_fit_512_row_pages() {
    let strides = [
        map_stride(ManifoldMeta2D::default()),
        map_stride(ManifoldImpulse2D::default()),
        map_stride(ManifoldMeta3D::default()),
        map_stride(ManifoldImpulse3D::default()),
    ];
    assert_eq!(strides, [52, 40, 72, 72]);
    assert!(strides.iter().all(|size| *size <= 128));
}

#[test]
fn map_entry_page_class_boundary_counts_the_key() {
    assert_eq!(map_stride([0u8; 104]), 128);
    assert!(map_stride([0u8; 105]) > 128);
}

#[cfg(debug_assertions)]
fn copies<V: Data + Default + Copy + 'static>(rows: u32, changed: V) {
    let mut map = PagedMap::<ManifoldKey, V>::new();
    for slot in 0..rows {
        map.insert(key(slot), V::default());
    }
    let snapshot = map.clone();
    let work = map.work();
    let before = work.counters().pages_copied();
    map.insert(key(0), changed);
    map.insert(key(511), changed);
    assert_eq!(work.counters().pages_copied() - before, 1);
    map.insert(key(512), changed);
    assert_eq!(work.counters().pages_copied() - before, 2);
    assert_eq!(
        encode(snapshot.get(&key(511)).unwrap()),
        encode(&V::default())
    );
}

#[cfg(debug_assertions)]
#[test]
fn shared_manifold_pages_copy_once_for_each_512_slots() {
    for rows in [513, 4104] {
        copies(
            rows,
            ManifoldMeta2D {
                count: 1,
                ..Default::default()
            },
        );
        copies(
            rows,
            ManifoldMeta3D {
                count: 1,
                ..Default::default()
            },
        );
        copies(
            rows,
            ManifoldImpulse2D {
                jn: [1.; 2],
                ..Default::default()
            },
        );
        copies(
            rows,
            ManifoldImpulse3D {
                jn: [1.; 4],
                ..Default::default()
            },
        );
    }
}
