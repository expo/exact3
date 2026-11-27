use exact_game_core::{Data, PagedResource};
use exact_game_data::{decode, encode};
use exact_game_physics_core::*;

fn key(index: u32, generation: u32) -> EntityKey {
    EntityKey { index, generation }
}

fn hit(substep: u32, time: f32, high: u32) -> Impact {
    Impact {
        substep,
        toi_bits: time.to_bits(),
        low: key(0, 1),
        high: key(high, 1),
        normal: [0., 1., 0.],
        impulse: 1.,
        ..Default::default()
    }
}

#[test]
fn impact_bytes_sort_by_absolute_time_then_manifold_and_coalesce_in_solver_order() {
    let a = hit(1, 0., 2);
    let b = hit(0, 1., 2);
    let c = hit(0, 0.25, 4);
    let d = Impact {
        low_subshape: 1,
        ..c
    };
    let e = Impact {
        high_subshape: 2,
        ..c
    };
    let same = Impact {
        toi_bits: (-0.0f32).to_bits(),
        normal: [-0., 1., 0.],
        ..a
    };
    let sorted = Impacts::new(vec![d, same, e, b, c, a]).unwrap();
    assert_eq!(
        sorted.as_slice(),
        &[c, e, d, b, Impact { impulse: 2., ..a }]
    );
    let permuted = Impacts::new(vec![a, b, c, same, e, d]).unwrap();
    assert_eq!(encode(&sorted), encode(&permuted));
    assert_eq!(decode::<Impacts>(&encode(&sorted)).unwrap(), sorted);
    assert_eq!(sorted.as_slice()[3].normal[0].to_bits(), 0);
    let large = Impact {
        impulse: 16777216.,
        ..a
    };
    let stable = Impacts::new(vec![a, b, a, large]).unwrap();
    assert_eq!(stable.as_slice()[1].impulse, 16777218.);
    let stable = Impacts::new(vec![large, b, a, a]).unwrap();
    assert_eq!(stable.as_slice()[1].impulse, 16777216.);
    assert_eq!(
        encode(&Impacts::new(vec![]).unwrap()),
        encode(&Impacts::default())
    );
}

#[test]
fn seeded_invalid_impact_data_fails_at_build_and_load() {
    #[derive(Clone, Data)]
    struct Wire(#[data(owned)] Vec<Impact>);
    let valid = hit(0, 0.25, 1);
    let invalid = [
        Impact {
            toi_bits: f32::NAN.to_bits(),
            ..valid
        },
        Impact {
            toi_bits: 1.1f32.to_bits(),
            ..valid
        },
        Impact {
            toi_bits: (-0.01f32).to_bits(),
            ..valid
        },
        Impact {
            impulse: 0.,
            ..valid
        },
        Impact {
            impulse: -0.,
            ..valid
        },
        Impact {
            impulse: f32::INFINITY,
            ..valid
        },
        Impact {
            high: valid.low,
            ..valid
        },
        Impact {
            normal: [f32::NAN, 0., 0.],
            ..valid
        },
    ];
    assert_eq!(
        encode(&Wire(vec![valid])),
        encode(&Impacts::new(vec![valid]).unwrap())
    );
    for e in invalid {
        assert!(Impacts::new(vec![e]).is_err());
        assert!(decode::<Impacts>(&encode(&Wire(vec![e]))).is_err());
    }
    assert!(decode::<Impact>(&encode(&Impact {
        impulse: -0.,
        ..valid
    }))
    .is_err());
    for events in [
        vec![valid, valid],
        vec![hit(1, 0., 2), valid],
        vec![hit(0, -0., 1)],
        vec![Impact {
            normal: [-0., 1., 0.],
            ..valid
        }],
    ] {
        assert!(decode::<Impacts>(&encode(&Wire(events))).is_err());
    }
    assert!(Impacts::new(vec![
        Impact {
            impulse: f32::MAX,
            ..valid
        };
        2
    ])
    .is_err());
}

#[test]
fn reconciliation_diffs_only_changed_pairs_including_reused_generations() {
    let old_pair = Pair::new(key(0, 1), key(2, 1)).unwrap();
    let new_pair = Pair::new(key(0, 2), key(2, 1)).unwrap();
    let stay = Pair::new(key(1, 1), key(3, 1)).unwrap();
    let mut current = TouchingSet::default();
    current.0.insert(stay, ());
    current.0.insert(old_pair, ());
    let baseline = BaselineTouchingSet(current.0.clone());
    current.0.remove(&old_pair);
    current.0.insert(new_pair, ());
    let diff = contacts(&baseline.0, &current.0);
    assert_eq!(
        diff.iter().copied().collect::<Vec<_>>(),
        [
            Contact::new(
                old_pair.low.to_entity(),
                old_pair.high.to_entity(),
                Phase::Ended
            ),
            Contact::new(
                new_pair.low.to_entity(),
                new_pair.high.to_entity(),
                Phase::Began
            )
        ]
    );
    assert!(contacts(&current.0, &current.0).is_empty());
    assert_eq!(baseline.0.len(), 2);
    assert_eq!(current.paged_hash(true), current.paged_hash(false));
    let loaded = decode::<TouchingSet>(&encode(&current)).unwrap();
    assert!(current.paged_difference(&loaded).is_none());
    assert!(current.paged_difference(&TouchingSet(baseline.0)).is_some());
}

#[test]
fn published_contact_bytes_preserve_pair_order_and_phase() {
    let (a, b, c) = (
        key(1, 1).to_entity(),
        key(2, 1).to_entity(),
        key(3, 1).to_entity(),
    );
    let first = Contact::new(b, a, Phase::Ended);
    let second = Contact::new(a, c, Phase::Began);
    let events = PublishedContacts(Contacts::new(vec![second, first]));
    assert_eq!(
        decode::<PublishedContacts>(&encode(&events)).unwrap(),
        events
    );
    assert_eq!(encode(&events.0), encode(&vec![first, second]));
    assert!(decode::<Contacts>(&encode(&vec![second, first])).is_err());
    assert!(decode::<Contacts>(&encode(&vec![first, first])).is_err());
    assert!(decode::<Contacts>(&encode(&vec![Contact {
        low: b,
        high: a,
        ..first
    }]))
    .is_err());
}
