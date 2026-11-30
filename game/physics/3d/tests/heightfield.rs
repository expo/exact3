//! An earlier spatial save holds the grid as authored triangles. The field
//! registration must recover the same subshape ordinals and warm contacts.
mod common;
#[path = "common/field.rs"]
mod field;
use common::*;
use field::*;

fn ground() -> TriMesh3D {
    let v = vec![
        Vec3::new(-2., 0., -2.),
        Vec3::new(0., 0., -2.),
        Vec3::new(2., 1., -2.),
        Vec3::new(-2., 0., 2.),
        Vec3::new(0., 0., 2.),
        Vec3::new(2., 1., 2.),
    ];
    TriMesh3D::seal(v, vec![[0, 3, 4], [0, 4, 1], [1, 4, 5], [1, 5, 2]]).unwrap()
}
#[test]
fn an_earlier_grid_save_keeps_its_warm_contacts() {
    earlier_save();
    let bytes = on_grid().save();
    let expected = continuation(&mut on_grid());
    let mut changed = Sim::load::<FieldScene>(&bytes).unwrap();
    changed.edit(|w| {
        let mut floor = None;
        w.query::<&ShapeRef>()
            .for_each_entity(|e, _| floor = Some(e));
        let floor = floor.unwrap();
        let mut t = *w.require::<Transform>(floor);
        t.0.translation.y -= 0.125;
        w.insert(floor, t);
    });
    assert_ne!(continuation(&mut changed), expected);
}

#[test]
fn grid_samples_seal_the_authored_diagonal_and_zero_bits() {
    let expected = ground();
    for zero in [0., -0.] {
        let got = TriMesh3D::heightfield(
            [2, 1],
            [-2., -2.],
            [2., 4.],
            &[zero, zero, 1., zero, zero, 1.],
        )
        .unwrap();
        assert_eq!(
            exact_game_data::encode(&got),
            exact_game_data::encode(&expected)
        );
    }
    let v = vec![Vec3::ZERO, Vec3::X, Vec3::Z, Vec3::new(1., 1., 1.)];
    let seal = |faces| exact_game_data::encode(&TriMesh3D::seal(v.clone(), faces).unwrap());
    let actual = TriMesh3D::heightfield([1, 1], [0.; 2], [1.; 2], &[0., 0., 0., 1.]).unwrap();
    let bytes = exact_game_data::encode(&actual);
    assert_eq!(bytes, seal(vec![[0, 2, 3], [0, 3, 1]]));
    assert_ne!(bytes, seal(vec![[0, 2, 1], [1, 2, 3]]));
}

#[test]
fn invalid_grids_refuse_before_publication_with_a_repair() {
    let samples = [0.; 4];
    let refuse = |cells, origin, step, samples: &[f32], diagnostic| {
        let error = TriMesh3D::heightfield(cells, origin, step, samples).unwrap_err();
        assert!(
            matches!(error, StepError::Invalid(s) if s.contains(diagnostic) && s.contains(". ")),
            "{error:?}"
        );
    };
    refuse([0, 1], [0.; 2], [1.; 2], &[], "cells");
    refuse([u32::MAX; 2], [0.; 2], [1.; 2], &[], "65536");
    refuse([1; 2], [0.; 2], [1.; 2], &samples[..3], "samples");
    refuse([1; 2], [0.; 2], [1.; 2], &[0., 0., 0., f32::NAN], "height");
    refuse([1; 2], [0.; 2], [1.; 2], &[0., 0., 0., 1048577.], "height");
    for step in [0., -1., f32::INFINITY] {
        refuse([1; 2], [0.; 2], [step, 1.], &samples, "spacing");
    }
    refuse([1; 2], [f32::NAN, 0.], [1.; 2], &samples, "origin");
    refuse([1; 2], [1048576., 0.], [1.; 2], &samples, "extent");
    refuse([1; 2], [1048575., 0.], [1.015625, 1.], &samples, "extent");
    refuse([1; 2], [65536., 0.], [0.00001, 1.], &samples, "collapse");
    assert!(TriMesh3D::heightfield([1; 2], [0.; 2], [1.; 2], &samples).is_ok());
}

#[test]
fn a_fast_fall_at_the_height_limit_resolves_to_the_placed_spacing() {
    let height = 1_048_576_f32;
    let radius = 0.25;
    let speed = 240.;
    let mut sim = field_scene();
    let (dt, slop) = sim.edit(|w| {
        no_gravity(w);
        let mut cfg = w.resource_mut::<PhysicsConfig>();
        cfg.substeps = 1;
        cfg.contact_hertz = 12.;
        let settings = (cfg.dt, cfg.slop);
        drop(cfg);
        let mesh = TriMesh3D::heightfield([1; 2], [-2.; 2], [4.; 2], &[height; 4]).unwrap();
        w.insert_resource(Shapes3D::seal(vec![], vec![mesh]).unwrap());
        let floor = body(w, 0., 0., 0, circle(1.));
        w.insert(
            floor,
            ShapeRef {
                table_kind: 2,
                ordinal: 0,
            },
        );
        let ball = body(w, 0., height + 2., 2, circle(radius));
        select_sweep(w, ball, true);
        velocity(w, ball, 0., -speed);
        settings
    });
    sim.step(1);
    let impacts = sim.world().resource::<Impacts>();
    let strike = impacts.as_slice().first().expect("missing terrain strike");
    let travel = f32::from_bits(strike.toi_bits) * dt * speed;
    let gap = 2. - radius;
    let placed_y = height + radius;
    let spacing = placed_y.next_up() - placed_y;
    assert_eq!(spacing, 0.125);
    assert!(
        (travel - gap).abs() <= slop + spacing,
        "strike after {travel} units"
    );
}

/// A joint redirects a stationary sphere across a cell boundary into a ramp.
/// Its pre-solve bound covers only flat cells. The high plateau beyond the ramp
/// makes both colliders broadphase candidates before the redirection.
#[test]
fn a_redirected_sweep_reaches_a_cell_outside_its_first_window() {
    fn run(swept: bool) -> Vec3 {
        let mut sim = field_scene();
        let ball = sim.edit(|w| {
            no_gravity(w);
            let mut cfg = w.resource_mut::<PhysicsConfig>();
            cfg.substeps = 1;
            cfg.max_push_out_speed = 240.;
            cfg.contact_hertz = 12.;
            drop(cfg);
            let row = [0., 0., 0., 1., 1.];
            let mesh =
                TriMesh3D::heightfield([4, 1], [-2., -1.], [1., 2.], &row.repeat(2)).unwrap();
            w.insert_resource(Shapes3D::seal(vec![], vec![mesh]).unwrap());
            let ground = body(w, 0., 0., 0, circle(1.));
            w.insert(
                ground,
                ShapeRef {
                    table_kind: 2,
                    ordinal: 0,
                },
            );
            select_sweep(w, ground, swept);
            let ball = body(w, -0.75, 0.375, 2, circle(0.125));
            let anchor = body(w, 3., 0.375, 0, circle(0.05));
            let joint = w.spawn(());
            set(
                w,
                joint,
                Joint3D {
                    endpoints: [anchor, ball].map(EntityKey::from_entity),
                    rest_length: 0.5,
                    damping_ratio: 1.,
                    ..Default::default()
                },
            );
            ball
        });
        sim.step(1);
        let p = sim.world().require::<Transform>(ball).0.translation;
        p
    }
    let gap = |p: Vec3| p.y - p.x.clamp(0., 1.);
    let hit = run(true);
    assert!(hit.x > 0. && gap(hit) > 0.11, "{hit:?}");
    let through = run(false);
    assert!(gap(through) < 0., "{through:?}");
}

/// A ray at each side and on the diagonal distinguishes the two ways to
/// triangulate a nonplanar cell. Height is the smaller local coordinate.
#[test]
fn rays_find_both_halves_of_a_nonplanar_cell() {
    let mut sim = field_scene();
    sim.edit(|w| {
        let mesh = TriMesh3D::heightfield([1; 2], [0.; 2], [1.; 2], &[0., 0., 0., 1.]).unwrap();
        w.insert_resource(Shapes3D::seal(vec![], vec![mesh]).unwrap());
        let ground = body(w, 65536., 0., 0, circle(1.));
        w.insert(
            ground,
            ShapeRef {
                table_kind: 2,
                ordinal: 0,
            },
        );
        for (x, z) in [(0.25f32, 0.75f32), (0.75, 0.25), (0.5, 0.5), (1., 1.)] {
            let hit = ray_first(
                w,
                Vec3::new(65536. + x, 2., z),
                -Vec3::Y,
                3.,
                QueryFilter::ALL,
            )
            .unwrap()
            .unwrap();
            assert_eq!(hit.distance, 2. - x.min(z));
        }
    });
}

/// Rotate and offset the terrain collider in a compound. The index must use
/// the collider's placed axes and centre for a moving body's entire window.
#[test]
fn a_rotated_child_grid_keeps_the_full_mesh_trajectory() {
    use exact_game_math::Quat;
    for shift in [0., 65536.] {
        let mut indexed = field_scene();
        let mut full = scene();
        let install = |w: &mut World| {
            let origin = Vec3::new(shift, 0., -shift);
            let rotation =
                Quat::from_axis_angle(Vec3::Z, 0.19) * Quat::from_axis_angle(Vec3::Y, 0.7);
            let child = Pose {
                translation: Vec3::new(1., 0.375, -1.),
                rotation,
                ..Pose::IDENTITY
            };
            let heights: Vec<_> = (0..81)
                .map(|i| ((i * 17 + i / 9) % 7) as f32 * 0.0625)
                .collect();
            let mesh = TriMesh3D::heightfield([8; 2], [-4.; 2], [1.; 2], &heights).unwrap();
            w.insert_resource(Shapes3D::seal(vec![], vec![mesh]).unwrap());
            let mut terrain = BodyShape::new(ShapeSource::terrain(0));
            terrain.pose = child;
            let mut def = BodyDef::new(Motion::Static, Pose::IDENTITY);
            def.pose.translation = origin;
            spawn_body(w, def, &[terrain]).unwrap();
            let drop = origin + child.translation + rotation.rotate(Vec3::new(0.75, 1., -0.625));
            let e = body(w, drop.x, drop.y, 2, circle(0.25));
            let mut pose = w.require::<Transform>(e).0;
            pose.translation.z = drop.z;
            w.insert(e, Transform(pose));
            select_sweep(w, e, true);
            velocity(w, e, 5., -90.);
            e
        };
        let ball = indexed.edit(install);
        full.edit(install);
        for tick in 0..24 {
            indexed.step(1);
            full.step(1);
            assert_eq!(indexed.hash(), full.hash(), "{shift} tick {tick}");
        }
        assert!(indexed.world().require::<Transform>(ball).0.translation.y > -0.2);
    }
}
