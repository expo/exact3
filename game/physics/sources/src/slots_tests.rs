use super::*;
use exact_game_physics_core::EntityKey;
use rigid::{Accepted, RigidSource};

#[test]
fn only_accepted_part_pairs_own_names_and_the_last_one_releases_them() {
    let owner = Entity {
        index: 5,
        generation: 2,
    };
    let heights = rigid::Heights::read(
        exact_game_core::math::Vec3::ZERO,
        1.,
        [0, 0],
        [1, 1],
        |_| 0.,
    );
    let binding = Binding {
        collider: owner,
        root: None,
        on: 1,
        touches: 1,
        friction: 0.,
        restitution: 0.,
    };
    let source = rigid::RigidHeights {
        binding,
        motion: SourceMotion::Fixed,
        heights: &heights,
    };
    let mut budget = Budget::new(1000, 1 << 20);
    let mut seen = None;
    source.revise(&mut seen, &mut budget, &mut |_| {}).unwrap();
    let receipt = seen.unwrap();
    let g = receipt
        .part(Part::cell([0, 0]), &mut budget)
        .unwrap()
        .unwrap();
    let patch = g.patch(0, 0).unwrap();
    let mut slots = Slots::default();
    let mut names = Names::default();
    names.patches.next = u64::from(u32::MAX - 1);
    assert_eq!(
        names.patch(&slots, owner, patch),
        Err(Refusal::PatchSlots { owner })
    );
    names = Names::default();
    let id = names.patch(&slots, owner, patch).unwrap();
    let mut near = PartFeature {
        ordinal: 8191 << 13,
        exposed: true,
    };
    names
        .feature(&slots, owner, Part::cell([-1, 0]), &mut near)
        .unwrap();
    assert_eq!(near.ordinal, 8191 << 13);
    let mut f = near;
    names
        .feature(&slots, owner, Part::cell([-8193, 0]), &mut f)
        .unwrap();
    assert!(f.ordinal > PartFeature::FACE);
    assert_eq!(slots.rows(), 0);
    let key = |i| ManifoldKey {
        low: EntityKey::from_entity(owner),
        high: EntityKey {
            index: i,
            generation: 0,
        },
        low_subshape: id,
        high_subshape: 0,
    };
    for i in [9, 10] {
        slots.contact(key(i), patch, &names, &[[f.ordinal, 0]; 2], 0);
    }
    assert_eq!(slots.rows(), 4);
    let kept = Kept {
        receipt: Receipt::Heights { receipt },
        binding: binding.into(),
        motion: SourceMotion::Fixed,
        slots: slots.clone(),
    };
    let load = |rows| {
        exact_game_data::decode::<Obstacles>(&exact_game_data::encode(&Obstacles::new(rows)))
    };
    assert!(load(vec![kept.clone()]).is_ok());
    assert!(load(vec![kept.clone(), kept.clone()]).is_err());
    let mut wrong = kept;
    wrong.slots.assigned.insert(
        patch,
        Slot {
            index: id,
            users: 1,
        },
    );
    assert!(load(vec![wrong]).is_err());
    slots.retire_contact(key(9));
    assert_eq!(slots.rows(), 3);
    slots.retire_contact(key(10));
    assert!(slots.valid(owner));
    assert_eq!(slots.rows(), 0);
    assert_eq!(Names::default().patch(&slots, owner, patch), Ok(id));
}
