mod common;
use common::*;
fn cube() -> ConvexHull3D {
    let v = (0..8)
        .map(|i| {
            Vec3::new(
                (i & 1) as f32 - 0.5,
                ((i >> 1) & 1) as f32 - 0.5,
                ((i >> 2) & 1) as f32 - 0.5,
            )
        })
        .collect();
    ConvexHull3D::seal(
        v,
        vec![
            vec![0, 4, 6, 2],
            vec![1, 3, 7, 5],
            vec![0, 1, 5, 4],
            vec![2, 6, 7, 3],
            vec![0, 2, 3, 1],
            vec![4, 5, 7, 6],
        ],
    )
    .unwrap()
}
fn populate(w: &mut World, hulls: Vec<ConvexHull3D>, meshes: Vec<TriMesh3D>) {
    w.insert_resource(Shapes3D::seal(hulls, meshes).unwrap());
}
fn reference(w: &mut World, e: Entity, kind: u32) {
    w.insert(
        e,
        ShapeRef {
            table_kind: kind,
            ordinal: 0,
        },
    );
}
#[test]
fn hull_faces_support_a_sleeping_stack() {
    let mut s = scene();
    let boxes = s.edit(|w| {
        populate(w, vec![cube()], vec![]);
        let (_, boxes) = stack(w, 1, 4, false);
        for &e in &boxes {
            reference(w, e, 1)
        }
        boxes
    });
    s.step(240);
    let w = s.world();
    for e in boxes {
        assert_eq!(w.get::<Velocity3D>(e).unwrap().flags, FLAG_ASLEEP)
    }
    let m = w.resource::<ManifoldMetas3D>();
    assert_eq!(m.0.len(), 4);
    assert!(m.0.iter().all(|(_, p)| p.count == 4));
}
#[test]
fn rounded_hull_gap_and_deep_overlap_advance() {
    let mut s = scene();
    let ball = s.edit(|w| {
        no_gravity(w);
        populate(w, vec![cube()], vec![]);
        let a = body(w, 0., 0., 0, circle(1.));
        reference(w, a, 1);
        let b = body(w, 0.6, 0., 2, circle(0.1));
        velocity(w, b, -2., 0.);
        b
    });
    s.step(1);
    assert!(s.world().get::<Velocity3D>(ball).unwrap().linear[0] >= -0.01);
    s.edit(|w| {
        w.insert(ball, Transform(Pose::IDENTITY));
    });
    s.step(2);
    assert!(
        s.world()
            .resource::<SolverDiagnostics>()
            .degraded_narrowphase
            > 0
    );
    assert!(
        s.world()
            .get::<Transform>(ball)
            .unwrap()
            .0
            .translation
            .length()
            > 0.
    );
}
fn terrain(corner: bool) -> TriMesh3D {
    let mut v = Vec::new();
    for x in -3..=3 {
        v.extend([Vec3::new(x as f32, 0., -2.), Vec3::new(x as f32, 0., 2.)]);
    }
    let mut tri = Vec::new();
    for i in (0..12).step_by(2) {
        tri.extend([[i, i + 1, i + 2], [i + 2, i + 1, i + 3]]);
    }
    if corner {
        v.extend([Vec3::new(3., 2., -2.), Vec3::new(3., 2., 2.)]);
        tri.extend([[12, 13, 14], [14, 13, 15]])
    }
    TriMesh3D::seal(v, tri).unwrap()
}
#[test]
fn strip_has_one_patch_and_no_lateral_seam_impulse() {
    let mut s = scene();
    let e = s.edit(|w| {
        populate(w, vec![], vec![terrain(false)]);
        let floor = body(w, 0., 0., 0, circle(1.));
        reference(w, floor, 2);
        let e = body(w, -2., 0.5, 2, block(0.5, 0.5));
        w.insert(e, Material::default());
        velocity(w, e, 2., 0.);
        e
    });
    for _ in 0..100 {
        s.step(1);
        let w = s.world();
        let v = w.get::<Velocity3D>(e).unwrap();
        assert!((v.linear[0] - 2.).abs() <= 0.001 && v.linear[2].abs() <= 0.001);
        let m = w.resource::<ManifoldMetas3D>();
        assert_eq!(m.0.len(), 1);
        assert_eq!(m.0.iter().next().unwrap().1.count, 4);
    }
}
#[test]
fn mesh_corner_preserves_clusters_and_rejects_back_faces() {
    for (pos, expected) in [((2.5, 0.5), 2), ((0., -0.4), 0)] {
        let mut s = scene();
        s.edit(|w| {
            populate(w, vec![], vec![terrain(true)]);
            let floor = body(w, 0., 0., 0, circle(1.));
            reference(w, floor, 2);
            body(w, pos.0, pos.1, 2, block(0.5, 0.5));
        });
        s.step(1);
        assert_eq!(s.world().resource::<ManifoldMetas3D>().0.len(), expected);
    }
}

#[test]
fn cold_mesh_rebuild_splits_clusters_and_reconciles_once() {
    let mut sim = scene();
    let ball = sim.edit(|w| {
        populate(w, vec![], vec![terrain(true)]);
        let mesh = body(w, 0., 0., 0, circle(1.));
        reference(w, mesh, 2);
        let e = body(w, 2.5, 0.5, 0, block(0.5, 0.5));
        w.insert(e, Collider::sensor(block(0.5, 0.5)));
        e
    });
    sim.step(1);
    assert_eq!(sim.world().resource::<TouchingSet>().0.len(), 1);
    sim.edit(begin_cold_rebuild);
    sim.step(1);
    assert_eq!(sim.world().resource::<RebuildState>().pending, 1);
    assert!(sim.world().resource::<PublishedContacts>().0.is_empty());
    let mut twin = Sim::load::<Scene>(&sim.save()).unwrap();
    for s in [&mut sim, &mut twin] {
        s.edit(|w| {
            let mut pose = w.require::<Transform>(ball).0;
            pose.translation = Vec3::new(-10., 10., 0.);
            w.insert(ball, Transform(pose));
        });
        s.step(1);
        assert_eq!(s.world().resource::<RebuildState>().pending, 0);
        let events = s.world().resource::<PublishedContacts>();
        assert_eq!(events.0.len(), 1);
        assert_eq!(events.0.iter().next().unwrap().phase, Phase::Ended);
    }
    assert_eq!(sim.save(), twin.save());
}

#[test]
fn rounded_cores_use_segment_endpoints_and_sides_in_three_dimensions() {
    let capsule = Shape::Capsule {
        radius: 0.25,
        half_height: 0.5,
    };
    for (first, offset) in [
        (circle(0.25), Vec3::new(0., 1., 0.)),
        (circle(0.25), Vec3::new(0., 0., 0.5)),
        (capsule, Vec3::new(0., 1.5, 0.)),
        (capsule, Vec3::new(0., 0., 0.5)),
    ] {
        let mut sim = scene();
        let moving = sim.edit(|w| {
            no_gravity(w);
            body(w, 0., 0., 0, capsule);
            let e = body(w, 0., 0., 0, first);
            w.insert(e, Collider::sensor(first));
            w.insert(
                e,
                Transform(Pose {
                    translation: offset,
                    ..Pose::IDENTITY
                }),
            );
            e
        });
        sim.step(1);
        assert_eq!(sim.world().resource::<TouchingSet>().0.len(), 1);
        sim.edit(|w| {
            w.insert(
                moving,
                Transform(Pose {
                    translation: offset + offset.normalize_or_zero() * 0.001,
                    ..Pose::IDENTITY
                }),
            );
        });
        sim.step(1);
        assert!(sim.world().resource::<TouchingSet>().0.is_empty());
    }
}
