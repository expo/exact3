use super::*;
use crate::batch::CheckedBatch;
use crate::{Changes, Draw, Pass, Pipeline, Producer, Records, Registrar, Reported, ViewMath};
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::{Entity, Owner};

struct Panes;
impl Producer for Panes {
    fn register(&mut self, r: &mut Registrar<'_>) {
        r.name("panes");
        r.pose_order(|key, _| key);
        r.pipeline(Pipeline::new(Role::Color, "pane", &[]).fragment("colour"));
    }
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {}
}

fn signed_zero_order(admit: bool) -> Vec<(u32, u32)> {
    let mut r = Renderer::new(Default::default(), 1, 0);
    r.add(Panes);
    for (index, z) in [0.0, -0.0].into_iter().enumerate() {
        let index = index as u32;
        let pose = Pose {
            translation: Vec3::new(0.0, 0.0, z),
            ..Pose::IDENTITY
        };
        let pose = if admit { pose.admitted() } else { pose };
        r.poses.write(index, &pose, true);
        let owner = Owner::Entity(Entity {
            index,
            generation: 1,
        });
        r.slots[0].store.set(
            (None, owner, 0),
            &Draw::new(0).ordered_by_pose(true),
            &mut r.poses.instances,
            false,
        );
    }
    let batch = CheckedBatch {
        pipeline: 0,
        geometry: 0,
        indexed: false,
        range: (0, 3, 0),
        spans: r.slots[0].store.spans(None, &(0..1)),
        scope: None,
        deferred: true,
    };
    let mut kept = Kept {
        deferred: vec![(0, 0)],
        ..Default::default()
    };
    // All three other terms of clip Z are negative zero.
    let mut matrix = [-0.0; 16];
    matrix[10] = 1.0;
    matrix[15] = 1.0;
    kept.order(
        &mut r,
        (0, 0, &matrix, 1.0, 0),
        &[Plan {
            producer: 0,
            batches: vec![batch],
        }],
    )
    .drawn
}

#[test]
fn deferred_negative_zero_precedes_positive_zero() {
    assert_eq!(signed_zero_order(false), [(0, 1), (0, 0)]);
}

#[test]
#[cfg(debug_assertions)]
fn seeded_admitted_depth_ties_by_instance() {
    assert_eq!(signed_zero_order(true), [(0, 0), (0, 1)]);
}
