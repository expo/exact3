use std::hash::{Hash, Hasher};

use exact_sync_client::ReferenceClient;

use crate::search::identity::{Identity, Interner};
use crate::store::Fate;
use crate::world::{Event, Menu, World};

#[test]
fn a_lawful_coarse_hash_keeps_unequal_values_distinct() {
    #[derive(PartialEq, Eq)]
    struct Coarse(u64);

    impl Hash for Coarse {
        fn hash<H: Hasher>(&self, state: &mut H) {
            0.hash(state);
        }
    }

    let mut interner = Interner::default();
    let first = interner.id(Coarse(1));
    let second = interner.id(Coarse(2));
    assert_ne!(first, second);
    assert_eq!(interner.id(Coarse(1)), first);
    assert_eq!(interner.id(Coarse(2)), second);
}

#[test]
fn search_identity_includes_the_store_word_at_open() {
    let menu = Menu::small();
    let mut world = World::<ReferenceClient>::new(&menu);
    for event in [
        Event::Open { durable: false },
        Event::Certify(Fate::Returned),
        Event::Other(0),
        Event::Take,
        Event::Deliver(0),
        Event::Install {
            reply: 0,
            fate: Fate::Returned,
        },
        Event::Stop,
    ] {
        world = world.step(&menu, event, &mut None).unwrap().unwrap();
    }
    let reopened = |world: &World<ReferenceClient>, durable| {
        world
            .step(&menu, Event::Open { durable }, &mut None)
            .unwrap()
            .unwrap()
    };
    let relaxed = reopened(&world, false);
    let flushed = world.step(&menu, Event::Flush, &mut None).unwrap().unwrap();
    assert!(flushed
        .events(&menu)
        .contains(&Event::Open { durable: true }));
    assert!(!flushed
        .events(&menu)
        .contains(&Event::Open { durable: false }));
    assert!(flushed
        .transition(&menu, Event::Open { durable: false }, &mut None)
        .is_none());
    let durable = reopened(&flushed, true);
    assert_eq!(durable.port().contents(), relaxed.port().contents());
    assert_ne!(durable.owner_identity(), relaxed.owner_identity());

    let mut identity = Identity::default();
    assert_ne!(identity.key(&durable), identity.key(&relaxed));
    assert_eq!(
        identity.key(&durable),
        identity.key(&reopened(&flushed, true))
    );
}
