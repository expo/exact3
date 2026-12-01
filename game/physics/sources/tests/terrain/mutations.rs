use crate::ground_fixture::*;
use exact_game_physics_sources::{
    self as src,
    tiles::{Cell, Layer, ONE_WAY, SOLID},
};
include!("scene.rs");
include!("rest_cases.rs");

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    DropHeld,
    RetainListed,
}

impl Fault {
    pub(crate) fn active(self, w: &World) -> bool {
        w.capability::<super::Kernel>().fault == Some(self)
    }
}

fn broken(fault: Fault) -> Sim {
    let mut s = sim();
    s.edit(|w| w.capability_mut::<super::Kernel>().fault = Some(fault));
    s
}

#[test]
fn seeded_jump_loses_the_accepted_support_at_tick_one() {
    let why = rest(
        broken(Fault::DropHeld),
        17,
        false,
        ONE_WAY,
        1,
        Change::Jump,
        false,
    )
    .unwrap_err();
    eprintln!("{why}");
    assert!(
        why.starts_with("tick 1 ")
            && why
                .split(", ")
                .next()
                .unwrap()
                .ends_with("fell=true manifold=false"),
        "{why}"
    );
}

#[test]
fn seeded_listed_faces_without_contacts_fail_the_travel_law() {
    let why = travel(|| broken(Fault::RetainListed), false, 1).unwrap_err();
    eprintln!("{why}");
    assert!(why.starts_with("rows "), "{why}");
}
