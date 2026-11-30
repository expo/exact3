use super::world_after;

use exact_sync_api::CallError;
use exact_sync_client::ReferenceClient;

use crate::store::Fate;
use crate::world::transition::observed;
use crate::world::{Call, Event, Menu};

const OPEN: Event = Event::Open { durable: false };
const CERT: Event = Event::Certify(Fate::Returned);
const TAKE: Event = Event::Take;
const DELIVER: Event = Event::Deliver(0);

#[test]
fn seeded_empty_edit_bypasses_certification_and_the_fence() {
    let menu = Menu::small();
    let mut opened = world_after(&menu, &[OPEN]);
    let mut fenced = world_after(&menu, &[OPEN, CERT, Event::Edit(Fate::Failed)]);
    for (world, depth, promise) in [(&mut opened, 2, "§3.1"), (&mut fenced, 4, "P10")] {
        assert!(world
            .step(&menu, Event::EditEmpty, &mut None)
            .unwrap()
            .is_ok());
        let changed_edit = |edits: &[exact_sync_api::Edit]| {
            assert!(edits.is_empty());
            Ok::<(), CallError<crate::store::StoreFailure>>(())
        };
        let error = world
            .check_probe(Call::EditEmpty, |_| observed(changed_edit(&[])), &mut None)
            .unwrap_err();
        assert_eq!(error.promise, promise);
        assert!(error.detail.contains("EditEmpty"));
        println!(
            "small at depth {depth} refused by {}: {}",
            error.promise, error.detail
        );
    }
}

#[test]
fn seeded_first_view_reads_logic_after_losing_authority() {
    let menu = Menu::small();
    let world = world_after(&menu, &[OPEN, CERT]);
    let cached = world.owner().unwrap().fork();
    let mut fenced = world
        .step(&menu, Event::Edit(Fate::Failed), &mut None)
        .unwrap()
        .unwrap();
    assert!(fenced
        .step(&menu, Event::Probe(Call::FirstView), &mut None)
        .unwrap()
        .is_ok());
    let error = fenced
        .check_probe(
            Call::FirstView,
            |owner| {
                // The cached form when the port failed is exactly this unchanged form.
                assert!(cached.first_view().is_ok());
                observed(owner.first_view())
            },
            &mut None,
        )
        .unwrap_err();
    assert_eq!(error.promise, "P10");
    assert!(error.detail.contains("after 1 calls into the logic"));
    println!(
        "small at depth 4 refused by {}: {}",
        error.promise, error.detail
    );
}

#[test]
fn seeded_recertification_forgets_certification() {
    let menu = Menu::small();
    let opened = world_after(
        &menu,
        &[OPEN, CERT, Event::Stop, Event::Open { durable: true }],
    );
    let original = opened.owner().unwrap().fork();
    let mut world = opened.step(&menu, CERT, &mut None).unwrap().unwrap();
    assert!(world
        .step(&menu, Event::Recertify, &mut None)
        .unwrap()
        .is_ok());
    world
        .recertify_with(
            |owner| {
                let result = owner.certify();
                // On a durable open the first certification commits nothing.
                *owner = original;
                result
            },
            &mut None,
        )
        .unwrap();
    let error = world.judge_state(&menu).unwrap_err();
    assert_eq!(error.promise, "§3.3");
    assert!(error.detail.contains("Uncertified"));
    println!(
        "small at depth 6 refused by {}: {}",
        error.promise, error.detail
    );
}

#[test]
fn seeded_install_skips_the_position_only_commit() {
    let menu = Menu::altered();
    let mut world = world_after(
        &menu,
        &[OPEN, CERT, TAKE, DELIVER, Event::Alter { reply: 0, how: 1 }],
    );
    let reply = world.reply(1).unwrap().to_vec();
    let install = Event::Install {
        reply: 1,
        fate: Fate::Returned,
    };
    assert!(world.step(&menu, install, &mut None).unwrap().is_ok());
    let call = world
        .invoke(Fate::Returned, super::super::INSTALL_TABLE, |owner| {
            let before = owner.fork().into_port();
            let setup = &menu.setup;
            let batch = <ReferenceClient as exact_sync_api::Core>::install(
                &before.contents().stored,
                &reply,
                setup.limits,
            )
            .unwrap();
            assert_eq!(batch.position, Some((0, 1)));
            assert!(batch.pending.is_empty() && batch.kept.is_empty());
            assert_eq!(batch.confirmed, exact_sync_api::RowChanges::default());
            Ok(())
        })
        .unwrap();
    let error = world.judge_install(&menu, &reply, true, call).unwrap_err();
    assert_eq!(error.promise, "P11");
    assert!(error.detail.contains("without applying a batch"));
    println!(
        "altered at depth 6 refused by {}: {}",
        error.promise, error.detail
    );
}
