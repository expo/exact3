#![allow(dead_code)]
use super::common::*;
#[path = "../../../heightfields/src/field.rs"]
mod heightfields;
pub use heightfields::Heightfield;

pub struct FieldScene;
impl Game for FieldScene {
    type Args = ();
    fn registration() -> Registration {
        heightfields::register(Registration::new())
    }
    fn setup(w: &mut World, _: &()) {
        initialize(w, Some(limits()));
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        step(w).unwrap();
    }
}
pub fn field_scene() -> Sim {
    Sim::new::<FieldScene>((), 0, Identity::default()).unwrap()
}

pub fn on_grid() -> Sim {
    let mut sim = field_scene();
    sim.edit(|w| {
        w.insert_resource(
            Shapes3D::seal(
                vec![],
                vec![
                    TriMesh3D::heightfield([2, 1], [-2.; 2], [2., 4.], &[0., 0., 1., 0., 0., 1.])
                        .unwrap(),
                ],
            )
            .unwrap(),
        );
        let floor = body(w, 0., 0., 0, circle(1.));
        w.insert(
            floor,
            ShapeRef {
                table_kind: 2,
                ordinal: 0,
            },
        );
        let slider = body(w, -1., 0.26, 2, circle(0.25));
        select_sweep(w, slider, true);
        velocity(w, slider, 3., 0.);
    });
    sim.step(8);
    sim
}

pub fn continuation(sim: &mut Sim) -> Vec<u64> {
    (0..40)
        .map(|_| {
            sim.step(1);
            sim.hash()
        })
        .collect()
}

pub fn earlier_save() -> u64 {
    let hex = include_str!("../main-mesh/grid.save.hex").trim();
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let expected: Vec<_> = include_str!("../main-mesh/grid.hashes")
        .lines()
        .map(|s| u64::from_str_radix(s, 16).unwrap())
        .collect();
    let mut sim = Sim::load::<FieldScene>(&bytes).unwrap();
    assert_eq!(sim.save(), bytes);
    assert_eq!(on_grid().save(), bytes);
    assert_eq!(continuation(&mut sim), expected);
    sim.hash()
}
