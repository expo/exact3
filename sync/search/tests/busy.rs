use exact_sync_api::{CallError, Owner};
use exact_sync_client::ReferenceClient;
use exact_sync_search::{
    plain::Plain,
    search::search,
    store::ModelPort,
    world::{Fate, Menu},
};

#[test]
fn busy_menu_preserves_the_promises() {
    for outcome in [
        search::<ReferenceClient>(&Menu::busy(), 8, None),
        search::<Plain<0>>(&Menu::busy(), 8, None),
    ] {
        println!("{outcome}");
        assert!(outcome.found.is_none(), "{outcome}");
        assert_eq!(
            (outcome.depth, outcome.states, outcome.steps),
            (8, 2_351, 18_682)
        );
    }
}

#[test]
fn busy_write_reuses_the_first_action_number() {
    let menu = Menu::busy();
    let setup = &menu.setup;
    let port = ModelPort::new(setup.limits, usize::MAX);
    let mut owner = Owner::<ReferenceClient, _>::open(
        port.clone(),
        setup.incarnation,
        setup.installation,
        setup.limits,
    )
    .map_err(|(_, error)| error)
    .unwrap();
    assert_eq!(owner.certify(), Ok(0));
    let (intent, edits) = &menu.intents[0];
    port.choose_fate(Fate::Busy);
    assert_eq!(owner.act(intent, edits), Err(CallError::Busy));
    port.choose_fate(Fate::Returned);
    let (saved, _) = owner.act(intent, edits).unwrap();
    assert_eq!(saved.number, 1);
}
