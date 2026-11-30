//! An independent edit under a stationary root reaches the sleeping contact.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Edit {
    Shape,
    Material,
    Pose,
    Table,
}

fn check(edit: Edit) {
    let mut sim = scene();
    let (root, child, sleeper) = sim.edit(|w| {
        no_gravity(w);
        let mut slab = BodyShape::new(block(1., 0.5));
        slab.pose.translation.x = 4.;
        if edit == Edit::Table {
            hull_table(w, Vec3::new(1., 0.5, 0.5));
            slab.source = ShapeRef {
                table_kind: 1,
                ordinal: 0,
            }
            .into();
        }
        let root = spawn_body(
            w,
            BodyDef::new(Motion::Kinematic, Pose::IDENTITY),
            &[slab, BodyShape::new(circle(0.25))],
        )
        .unwrap();
        w.insert(root, KinematicTarget::default());
        let child = body_parts(w, root).next().unwrap();
        let y = if edit == Edit::Material { -1. } else { -1.125 };
        let sleeper = body(w, 4., y, MotionKind::DYNAMIC, circle(0.5));
        (root, child, sleeper)
    });
    sim.step(120);
    assert_eq!(sim.world().require::<Velocity>(sleeper).flags, FLAG_ASLEEP);
    let mut control = Sim::load::<Scene>(&sim.save()).unwrap();
    for (world, hold) in [(&mut control, false), (&mut sim, true)] {
        world.edit(|w| {
            match edit {
                Edit::Shape => {
                    let mut collider = *w.require::<Collider>(child);
                    collider.shape = block(1., 0.64);
                    w.insert(child, collider);
                }
                Edit::Material => {
                    let mut material = *w.require::<Material>(child);
                    material.friction += 0.25;
                    w.insert(child, material);
                }
                Edit::Pose => {
                    let mut pose = *w.require::<Transform>(child);
                    pose.0.translation.y -= 0.14;
                    w.insert(child, pose);
                }
                Edit::Table => hull_table(w, Vec3::new(1., 0.64, 0.5)),
            }
            if hold {
                move_kinematic(w, root, KinematicMotion::Pose(Pose::IDENTITY)).unwrap();
            }
        });
        world.step(1);
        let v = *world.world().require::<Velocity>(sleeper);
        let report = tool_report(world).report;
        assert_eq!(
            (v.flags, v.quiet_ticks),
            (0, 0),
            "hold={hold}, {} points",
            report.points
        );
        assert!(
            report.manifolds == 1 && report.points > 0,
            "hold={hold}, {report:?}"
        );
    }
    assert_eq!(sim.hash(), control.hash());
}

#[test]
fn child_shape() {
    check(Edit::Shape);
}
#[test]
fn child_material() {
    check(Edit::Material);
}
#[test]
fn child_pose() {
    check(Edit::Pose);
}
#[test]
fn shape_table() {
    check(Edit::Table);
}
