use super::world_after;

use crate::judge::recovery::{judge_load, LOAD_IMAGE};
use crate::store::Fate;
use crate::world::{Event, Menu};
use exact_sync_api::{Edit, Port};

const OPEN: Event = Event::Open { durable: false };
const CERT: Event = Event::Certify(Fate::Returned);
const ACT: Event = Event::Act {
    intent: 0,
    fate: Fate::Returned,
};

#[test]
fn seeded_load_reports_coordinates_above_the_stored_image() {
    let menu = Menu::small();
    let world = world_after(&menu, &[OPEN, CERT, ACT, Event::Stop]);
    let mut port = world.port();
    port.load().unwrap();
    let load = port.loaded.unwrap();
    let stored = &port.contents().stored;
    judge_load(load, stored, &world.ledger).unwrap();

    for changed in [
        crate::store::Load {
            last: u64::MAX,
            ..load
        },
        crate::store::Load {
            frontier: u64::MAX,
            ..load
        },
        crate::store::Load {
            position: u64::MAX,
            ..load
        },
    ] {
        let refusal = judge_load(changed, stored, &world.ledger).unwrap_err();
        assert_eq!(refusal.sentence, LOAD_IMAGE);
        assert!(refusal
            .detail
            .contains("the stored form holds L = 1, F = 0, position 0"));
    }
}

#[test]
fn seeded_power_cut_truncates_a_binary_device_value() {
    let mut menu = Menu::small();
    menu.intents[0].1 = vec![Edit {
        key: b"d".to_vec(),
        value: Some(vec![65, 0, 66]),
    }];
    let world = world_after(&menu, &[OPEN, CERT, ACT]);
    let good = world
        .step(&menu, Event::PowerCut(0), &mut None)
        .unwrap()
        .unwrap();
    assert_eq!(
        good.port().contents().device_only[b"d".as_slice()],
        [65, 0, 66]
    );

    let mut changed = world;
    let error = changed
        .recover(
            0,
            |port, keep| {
                assert!(port.power_cut(keep));
                for value in port.history.edit().base.edit().device_only.values_mut() {
                    if let Some(nul) = value.iter().position(|&byte| byte == 0) {
                        value.truncate(nul);
                    }
                }
                true
            },
            &mut None,
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(error.promise, "P3");
    assert!(error.detail.contains("device-only records differ"));
    println!(
        "small at depth 4 refused by {}: {}",
        error.promise, error.detail
    );
}

const TAKE: Event = Event::Take;
const DELIVER: Event = Event::Deliver(0);
const INSTALL: Event = Event::Install {
    reply: 0,
    fate: Fate::Returned,
};

#[test]
fn seeded_power_cut_rolls_back_a_returned_strict_position() {
    let menu = Menu::small();
    let mut world = world_after(
        &menu,
        &[
            OPEN,
            CERT,
            Event::Other(0),
            TAKE,
            DELIVER,
            INSTALL,
            Event::Edit(Fate::Returned),
        ],
    );
    assert!(world
        .step(&menu, Event::PowerCut(0), &mut None)
        .unwrap()
        .is_ok());
    let error = world
        .recover(
            0,
            |port, keep| {
                assert!(port.power_cut(keep));
                let mut history = port.history.edit();
                let mut base = history.base.edit();
                assert_eq!(base.stored.last_saved(), 0);
                assert_eq!(base.stored.position, 1);
                base.stored.confirmed.clear();
                base.stored.position = 0;
                true
            },
            &mut None,
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(error.promise, "P8");
    assert!(error
        .detail
        .contains("strict returned floor is L = 0, F = 0, position 1"));
    println!(
        "small at depth 8 refused by {}: {}",
        error.promise, error.detail
    );
}

#[test]
fn seeded_power_cut_keeps_a_suffix_instead_of_a_prefix() {
    let menu = Menu::small();
    let mut world = world_after(
        &menu,
        &[
            OPEN,
            CERT,
            Event::Other(0),
            TAKE,
            DELIVER,
            INSTALL,
            Event::Other(1),
            TAKE,
            Event::Deliver(1),
            Event::Install {
                reply: 1,
                fate: Fate::Returned,
            },
        ],
    );
    let good = world
        .step(&menu, Event::PowerCut(1), &mut None)
        .unwrap()
        .unwrap();
    assert_eq!(good.port().contents().stored.position, 1);
    let error = world
        .recover(
            1,
            |port, keep| {
                let mut history = port.history.edit();
                let discard = history.tail.len() - keep;
                history.tail.drain(..discard);
                true
            },
            &mut None,
        )
        .unwrap()
        .unwrap_err();
    assert_eq!(error.promise, "P3");
    assert!(
        error.detail.contains("position 2")
            && error
                .detail
                .contains("selected prefix gives F = 0, position 1"),
        "{error:?}"
    );
    println!(
        "small at depth 11 refused by {}: {}",
        error.promise, error.detail
    );
}
