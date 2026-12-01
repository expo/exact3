//! Searches of the plain core and the changed versions of it.

mod support;

use exact_sync_search::{
    plain::{Plain, SEEDED},
    search::search,
    world::Menu,
};

support::fixed_menus! {
    Plain<0>;
    plain_small: "small", 7;
    plain_lean: "lean", 6;
    plain_altered: "altered", 6;
    plain_unknown_reason: "unknown_reason", 8;
    plain_unregistered: "unregistered", 6;
    plain_copied: "copied", 6;
    plain_tight: "tight", 6;
    plain_third: "third", 6;
    plain_third_wide: "third_wide", 6;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_plain_small_9: "small", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_plain_lean_9: "lean", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_plain_altered_9: "altered", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_plain_unregistered_9: "unregistered", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_plain_copied_9: "copied", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_plain_tight_9: "tight", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_plain_third_9: "third", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_plain_third_wide_9: "third_wide", 9;
    #[ignore = "exhaustive release check at depth 11"]
    hourly_plain_small_11: "small", 11;
    #[ignore = "exhaustive release check at depth 10"]
    hourly_plain_repeated_add_key: "repeated_add_key", 10;
}

fn assert_seed<const BUG: u32>(menu: &str, depth: usize, states: usize, steps: usize) {
    let (_, promise, change) = SEEDED.iter().find(|(id, _, _)| *id == BUG).unwrap();
    let outcome = search::<Plain<BUG>>(&Menu::named(menu), depth, None);
    println!("Seed {BUG} ({promise}), {change}\n{outcome}");
    let found = outcome
        .found
        .as_ref()
        .unwrap_or_else(|| panic!("seed {BUG} escaped on {menu}\n{outcome}"));
    assert_eq!(
        (found.depth, found.refusal.promise),
        (depth, *promise),
        "{outcome}"
    );
    assert_eq!(
        (outcome.states, outcome.steps),
        (states, steps),
        "{outcome}"
    );
}

macro_rules! seeds {
    ($($(#[$attr:meta])* $test:ident: $id:literal, $menu:literal, $depth:literal, $states:literal, $steps:literal;)*) => {
        $(
            #[test]
            $(#[$attr])*
            fn $test() {
                assert_seed::<$id>($menu, $depth, $states, $steps);
            }
        )*

        #[test]
        fn seed_table_covers_every_wrong_version() {
            let mut ids = vec![23, 26, 27, 53, 55, $($id),*];
            ids.sort_unstable();
            assert!(SEEDED.iter().map(|s| s.0).eq(ids));
        }
    };
}

seeds! {
    seeded_01: 1, "small", 3, 17, 63;
    seeded_02: 2, "small", 3, 17, 63;
    seeded_03: 3, "small", 3, 17, 63;
    seeded_04: 4, "small", 5, 519, 2_150;
    seeded_05: 5, "small", 3, 21, 67;
    #[ignore = "exhaustive seeded search at depth 7"]
    seeded_06: 6, "small", 7, 14_961, 80_427;
    seeded_07: 7, "small", 3, 17, 63;
    seeded_08: 8, "small", 2, 4, 23;
    seeded_09: 9, "small", 6, 3_339, 17_072;
    seeded_10: 10, "small", 6, 3_339, 17_072;
    #[ignore = "exhaustive seeded search at depth 10"]
    seeded_11: 11, "small", 10, 1_571_063, 8_577_710;
    #[ignore = "exhaustive seeded search at depth 7"]
    seeded_12: 12, "small", 7, 20_725, 117_066;
    #[ignore = "exhaustive seeded search at depth 7"]
    seeded_13: 13, "small", 7, 23_062, 130_758;
    seeded_14: 14, "small", 7, 10_694, 54_055;
    #[ignore = "exhaustive seeded search at depth 9"]
    seeded_15: 15, "small", 9, 201_341, 1_058_502;
    #[ignore = "exhaustive seeded search at depth 7"]
    seeded_16: 16, "small", 7, 14_958, 80_423;
    seeded_17: 17, "small", 7, 10_065, 50_954;
    seeded_18: 18, "small", 3, 17, 63;
    #[ignore = "exhaustive seeded search at depth 6"]
    seeded_19: 19, "small", 6, 2_365, 11_013;
    seeded_20: 20, "small", 5, 1_166, 5_356;
    #[ignore = "exhaustive seeded search at depth 12"]
    seeded_21: 21, "lean", 12, 1_856_591, 12_597_959;
    #[ignore = "exhaustive seeded search at depth 11"]
    seeded_22: 22, "small", 11, 7_836_917, 43_402_517;
    seeded_24: 24, "small", 6, 3_339, 17_072;
    seeded_25: 25, "small", 4, 97, 343;
    seeded_28: 28, "altered", 6, 2_329, 11_245;
    seeded_29: 29, "altered", 6, 2_341, 11_418;
    seeded_30: 30, "small", 4, 236, 909;
    #[ignore = "exhaustive seeded search at depth 12"]
    seeded_31: 31, "lean", 12, 1_371_277, 9_255_437;
    #[ignore = "exhaustive seeded search at depth 8"]
    seeded_32: 32, "small", 8, 62_723, 339_455;
    seeded_33: 33, "small", 3, 17, 63;
    seeded_34: 34, "small", 2, 4, 23;
    seeded_35: 35, "small", 6, 2_039, 9_177;
    #[ignore = "exhaustive seeded search at depth 12"]
    seeded_36: 36, "lean", 12, 1_879_180, 12_758_417;
    #[ignore = "exhaustive seeded search at depth 10"]
    seeded_37: 37, "altered", 10, 813_294, 4_166_252;
    seeded_38: 38, "altered", 7, 4_039, 19_674;
    #[ignore = "exhaustive seeded search at depth 8"]
    seeded_39: 39, "small", 8, 40_091, 207_125;
    seeded_40: 40, "altered", 6, 2_335, 11_316;
    seeded_41: 41, "altered", 7, 4_023, 19_398;
    #[ignore = "exhaustive seeded search at depth 11"]
    seeded_42: 42, "altered", 11, 4_348_067, 24_490_232;
    seeded_43: 43, "altered", 7, 4_049, 19_833;
    seeded_44: 44, "altered", 7, 4_051, 19_872;
    seeded_45: 45, "altered", 6, 2_355, 11_656;
    seeded_46: 46, "altered", 6, 2_355, 11_656;
    #[ignore = "exhaustive seeded search at depth 10"]
    seeded_47: 47, "copied", 10, 1_329_222, 7_552_817;
    #[ignore = "exhaustive seeded search at depth 10"]
    seeded_48: 48, "copied", 10, 1_329_222, 7_552_817;
    #[ignore = "exhaustive seeded search at depth 7"]
    seeded_49: 49, "tight", 7, 2_296, 13_891;
    seeded_50: 50, "tight", 5, 151, 759;
    seeded_51: 51, "unregistered", 1, 2, 2;
    seeded_52: 52, "unregistered", 1, 2, 2;
    seeded_54: 54, "small", 1, 2, 2;
    seeded_installation_precedes_incarnation: 60, "altered", 6, 2_359, 11_724;
    seeded_incarnation_precedes_copied_store: 61, "altered", 6, 2_361, 11_758;
    seeded_unknown_reason_is_unreadable: 62, "unknown_reason", 3, 5, 23;
    seeded_add_derives_its_own_key: 63, "repeated_add_key", 3, 5, 23;
    seeded_add_saves_a_different_title: 64, "small", 3, 17, 63;
}

/// The altered fields are unreadable under LLP 1203.000 §5.2, except the gap with no
/// images or outcomes and the refusal packet.
#[test]
fn new_alterations_are_unreadable() {
    use exact_sync_search::wire::{decode_reply, Reply, GAP};
    use exact_sync_search::world::{Event, Fate, World, ALTERATIONS};
    let menu = Menu::altered();
    let mut w: World<Plain<0>> = World::new(&menu);
    let two_adds = [
        Event::Open { durable: false },
        Event::Certify(Fate::Returned),
        Event::Act {
            intent: 0,
            fate: Fate::Returned,
        },
        Event::Act {
            intent: 0,
            fate: Fate::Returned,
        },
        Event::Take,
        Event::Deliver(0),
    ];
    for ev in two_adds {
        w = w
            .step(&menu, ev, &mut None)
            .expect("enabled")
            .expect("judged");
    }
    let l = menu.setup.limits;
    let Reply::Response(r) = decode_reply(w.reply(0).unwrap(), l.rows, l.kept) else {
        panic!("no response")
    };
    assert_eq!((r.images.len(), r.outcomes.len()), (2, 2), "{r:?}");
    for how in 15..=24 {
        let w2 = w
            .step(&menu, Event::Alter { reply: 0, how }, &mut None)
            .expect("enabled")
            .expect("judged");
        let got = decode_reply(w2.reply(1).unwrap(), l.rows, l.kept);
        if how == 23 {
            assert!(
                matches!(got, Reply::Response(ref g) if g.kind == GAP && g.images.is_empty() && g.outcomes.is_empty()),
                "{}: {got:?}",
                ALTERATIONS[how as usize]
            );
        } else if how == 24 {
            assert_eq!(got, Reply::Refusal(3));
        } else {
            assert_eq!(got, Reply::Unreadable, "{}", ALTERATIONS[how as usize]);
        }
    }
}

#[test]
fn seeded_unwritable_append_key() {
    let outcome = search::<Plain<56>>(&Menu::small(), 3, None);
    let found = outcome
        .found
        .as_ref()
        .expect("the judge accepted the unwritable append");
    assert_eq!(
        (found.depth, found.refusal.promise),
        (3, "§3.3"),
        "{outcome}"
    );
    assert!(found
        .refusal
        .detail
        .contains("first refusal is Some(NotAnOperation)"));
    assert_eq!((outcome.states, outcome.steps), (27, 79));
    println!("{outcome}");
}

#[test]
fn seeded_poll_pending_beyond_the_sampled_handles() {
    let outcome = search::<Plain<57>>(&Menu::small(), 2, None);
    let found = outcome
        .found
        .as_ref()
        .expect("the judge accepted Pending above L");
    assert_eq!((found.depth, found.refusal.promise), (2, "P4"), "{outcome}");
    assert!(found.refusal.detail.contains("poll(3) returned Pending"));
    assert_eq!((outcome.states, outcome.steps), (4, 23));
    println!("{outcome}");
}

#[test]
fn seeded_progress_duplicates_a_settled_row() {
    let outcome = search::<Plain<58>>(&Menu::small(), 3, None);
    let found = outcome
        .found
        .as_ref()
        .expect("the judge accepted a duplicate row");
    assert_eq!((found.depth, found.refusal.promise), (3, "P9"), "{outcome}");
    assert!(found.refusal.detail.contains("settled window differs"));
    assert_eq!((outcome.states, outcome.steps), (17, 63));
    println!("{outcome}");
}

#[test]
fn seeded_certify_commits_after_a_durable_open() {
    let outcome = search::<Plain<59>>(&Menu::small(), 5, None);
    let found = outcome
        .found
        .as_ref()
        .expect("the judge accepted an extra attempt");
    assert_eq!(
        (found.depth, found.refusal.promise),
        (5, "§3.1"),
        "{outcome}"
    );
    assert!(found
        .refusal
        .detail
        .contains("attempted Some(true) after open reported durable = true"));
    assert_eq!((outcome.states, outcome.steps), (536, 2252));
    println!("{outcome}");
}
