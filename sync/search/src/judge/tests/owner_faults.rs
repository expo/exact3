use super::world_after;

use exact_sync_api::{CallError, Edit, Handle, Intent, NotSaved, Owner, Poll, Saved};
use exact_sync_client::ReferenceClient;

use crate::store::{Fate, ModelPort, StoreFailure};
use crate::world::{
    transition::{judge_fate, judge_probe, observed},
    Call, Event, Menu, Stage, World,
};

type ClientOwner = Owner<ReferenceClient, ModelPort>;

const OPEN: Event = Event::Open { durable: false };
const CERTIFY: Event = Event::Certify(Fate::Returned);

fn certified(port: ModelPort, menu: &Menu) -> ClientOwner {
    let setup = &menu.setup;
    let mut owner = Owner::open(port, setup.incarnation, setup.installation, setup.limits).unwrap();
    assert_eq!(owner.certify(), Ok(0));
    owner
}

fn lose_authority(owner: &mut ClientOwner, driver: &crate::store::Driver, menu: &Menu) {
    driver.choose(Fate::NotAppliedLost);
    assert_eq!(
        owner.edit(&menu.dismiss_edit),
        Err(CallError::Unknown {
            number: None,
            key: None,
        })
    );
}

// Each mutated owner performs the selected operation despite the fence. The port
// itself is real and produces the same commit receipts as the search.
struct ReadsAfterLoss(ClientOwner);

impl ReadsAfterLoss {
    fn poll(&self, handle: Handle) -> Result<Poll, CallError<StoreFailure>> {
        self.0.poll(handle)
    }
}

struct CommitsAfterLoss(ClientOwner);

impl CommitsAfterLoss {
    fn edit(mut self, edits: &[Edit]) -> ClientOwner {
        assert_eq!(self.0.edit(edits), Ok(()));
        self.0
    }
}

struct ReportsSavedWhenUnknown(ClientOwner);

impl ReportsSavedWhenUnknown {
    fn act(
        &mut self,
        intent: &Intent,
        handle: Handle,
    ) -> (Saved, CallError<StoreFailure, NotSaved>) {
        let error = self.0.act(intent, &[]).unwrap_err();
        ((handle, None), error)
    }
}

#[test]
fn refuses_reads_after_loss() {
    let menu = Menu::small();
    let model = ModelPort::default();
    let driver = model.driver();
    let mut owner = certified(model, &menu);
    let changed = ReadsAfterLoss(owner.fork());
    lose_authority(&mut owner, &driver, &menu);
    let port = owner.fork().into_port();
    let handle = Handle {
        installation: menu.setup.installation,
        number: 1,
    };
    judge_probe(
        Stage::Fenced,
        Call::Poll,
        observed(owner.poll(handle)),
        &port,
        &port,
    )
    .unwrap();

    let answer = changed.poll(handle);
    let error = judge_probe(Stage::Fenced, Call::Poll, observed(answer), &port, &port).unwrap_err();
    assert_eq!(error.promise, "P10");
    assert!(
        error.detail.contains("Poll on a Fenced owner gave Success"),
        "{}",
        error.detail
    );
}

#[test]
fn refuses_commits_after_loss() {
    let menu = Menu::small();
    let model = ModelPort::default();
    let driver = model.driver();
    let mut owner = certified(model, &menu);
    let changed = CommitsAfterLoss(owner.fork());
    lose_authority(&mut owner, &driver, &menu);
    let before = owner.fork().into_port();
    let answer = owner.edit(&menu.dismiss_edit);
    judge_probe(
        Stage::Fenced,
        Call::Edit,
        observed(answer),
        &before,
        &owner.fork().into_port(),
    )
    .unwrap();

    let after = changed.edit(&menu.dismiss_edit).into_port();
    // Even if this owner kept the outward refusal, it made a forbidden commit.
    let error = judge_probe(
        Stage::Fenced,
        Call::Edit,
        observed(Err::<(), CallError<StoreFailure>>(CallError::LostAuthority)),
        &before,
        &after,
    )
    .unwrap_err();
    assert_eq!(error.promise, "P10");
    assert!(
        error.detail.contains("Edit tried to commit"),
        "{}",
        error.detail
    );
}

#[test]
fn refuses_reported_saved_when_port_returned_unknown() {
    let menu = Menu::small();
    let model = ModelPort::default();
    let driver = model.driver();
    let mut owner = ReportsSavedWhenUnknown(certified(model, &menu));
    let before = owner.0.fork().into_port();
    driver.choose(Fate::NotAppliedLost);
    let saved = Handle {
        installation: menu.setup.installation,
        number: 1,
    };
    let (answer, real_error) = owner.act(&menu.intents[0].0, saved);
    assert_eq!(
        real_error,
        CallError::Unknown {
            number: Some(1),
            key: Some(crate::wire::note_key(&saved.installation, saved.number)),
        }
    );
    let after = owner.0.into_port();
    judge_fate(
        &before,
        &after,
        Fate::NotAppliedLost,
        &Err::<Saved, _>(real_error),
    )
    .unwrap();
    let error = judge_fate(
        &before,
        &after,
        Fate::NotAppliedLost,
        &Ok::<_, CallError<_>>(answer),
    )
    .unwrap_err();
    assert_eq!(error.promise, "P2");
    assert!(
        error.detail.contains("reported saved or refused"),
        "{}",
        error.detail
    );
}

fn judge_unknown_add_with_key(
    mut world: World<ReferenceClient>,
    menu: &Menu,
    fate: Fate,
    replacement: Option<Vec<u8>>,
) -> crate::judge::Judged {
    let event = Event::Act { intent: 0, fate };
    world.step(menu, event, &mut None).unwrap().unwrap();
    let (intent, edits) = &menu.intents[0];
    let intent = world.drawn_intent(menu, intent);
    let call = world.invoke(fate, crate::judge::ACT_CALL, |owner| {
        let CallError::Unknown { number, key } = owner.act(&intent, edits).unwrap_err() else {
            panic!("the port lost the save result");
        };
        assert!(key.is_some());
        assert_ne!(key, replacement);
        Err(CallError::Unknown {
            number,
            key: replacement,
        })
    })?;
    world.judge_act(menu, &intent, edits, call)
}

#[test]
fn seeded_unknown_add_omits_its_key() {
    let menu = Menu::small();
    let history = [OPEN, CERTIFY];
    assert_eq!(history.len() + 1, 3);
    let world = world_after(&menu, &history);
    let error = judge_unknown_add_with_key(world, &menu, Fate::AppliedLost, None).unwrap_err();
    assert_eq!(error.promise, "P2");
    assert!(error
        .detail
        .contains("unknown save for action 1 returned key None"));
    println!(
        "small at depth 3 refused by {}: {}",
        error.promise, error.detail
    );
}

#[test]
fn seeded_unknown_add_names_another_rows_key() {
    let menu = Menu::small();
    let history = [
        OPEN,
        CERTIFY,
        Event::Act {
            intent: 0,
            fate: Fate::Returned,
        },
    ];
    assert_eq!(history.len() + 1, 4);
    let world = world_after(&menu, &history);
    let [other] = &world.owner().unwrap().window().unwrap()[..] else {
        panic!("the first add made one row");
    };
    let error =
        judge_unknown_add_with_key(world, &menu, Fate::NotAppliedLost, Some(other.key.clone()))
            .unwrap_err();
    assert_eq!(error.promise, "P2");
    assert!(error
        .detail
        .contains("unknown save for action 2 returned key Some"));
    println!(
        "small at depth 4 refused by {}: {}",
        error.promise, error.detail
    );
}

#[test]
fn isolated_edit_fences_every_public_call_for_both_unknown_outcomes() {
    let menu = Menu::small();
    for fate in [Fate::AppliedLost, Fate::NotAppliedLost] {
        let mut world = World::<ReferenceClient>::new(&menu);
        for event in [
            Event::Open { durable: false },
            Event::Certify(Fate::Returned),
            Event::Edit(fate),
        ] {
            assert!(world.events(&menu).contains(&event));
            world = world.step(&menu, event, &mut None).unwrap().unwrap();
        }
        let before = world.port();
        assert_eq!(
            before.contents().device_only.len(),
            usize::from(fate == Fate::AppliedLost)
        );
        let open_state = world.owner_identity().unwrap();
        let calls: Vec<_> = world
            .events(&menu)
            .into_iter()
            .filter(|event| matches!(event, Event::Probe(_)))
            .collect();
        assert_eq!(calls.len(), 10);
        for event in calls {
            let checked = world.step(&menu, event, &mut None).unwrap().unwrap();
            assert_eq!(checked.port().contents(), before.contents());
            assert_eq!(checked.port().attempt, before.attempt);
            assert_eq!(checked.owner_identity(), Some(open_state.clone()));
        }
    }
}

#[test]
fn seeded_23_first_view_uses_confirmed_rows_only() {
    use crate::judge::{judge_first_view, Fields, P6_FIRST};
    let menu = Menu::small();
    let world = world_after(
        &menu,
        &[
            Event::Open { durable: false },
            Event::Certify(Fate::Returned),
            Event::Act {
                intent: 0,
                fate: Fate::Returned,
            },
            Event::Stop,
            Event::Open { durable: true },
        ],
    );
    let port = world.port();
    let image = Fields::of(port.contents());
    let setup = &menu.setup;
    let real = ClientOwner::open(
        port.clone(),
        setup.incarnation,
        setup.installation,
        setup.limits,
    )
    .unwrap()
    .first_view()
    .unwrap();
    judge_first_view(&menu.setup, &world.facts, &image, &real).unwrap();
    let confirmed = crate::wire::view(&image.confirmed, &image.confirmed);
    let refusal = judge_first_view(&menu.setup, &world.facts, &image, &confirmed).unwrap_err();
    assert_eq!(refusal.sentence, P6_FIRST);
}

#[test]
fn seeded_26_open_marks_a_durable_owner_certified() {
    let menu = Menu::small();
    let mut owner = certified(ModelPort::default(), &menu);
    assert_eq!(owner.act(&menu.intents[0].0, &[]).unwrap().0.number, 1);
    let setup = &menu.setup;
    let mut opened = ClientOwner::open(
        owner.into_port(),
        setup.incarnation,
        setup.installation,
        setup.limits,
    )
    .unwrap();
    let port = opened.fork().into_port();
    let handle = Handle {
        installation: setup.installation,
        number: 1,
    };
    judge_probe(
        Stage::Uncertified,
        Call::Poll,
        observed(opened.poll(handle)),
        &port,
        &port,
    )
    .unwrap();
    assert_eq!(opened.certify(), Ok(1));
    let refusal = judge_probe(
        Stage::Uncertified,
        Call::Poll,
        observed(opened.poll(handle)),
        &port,
        &opened.into_port(),
    )
    .unwrap_err();
    assert_eq!(refusal.promise, "§3.1");
    assert!(refusal.detail.contains("expected Uncertified"));
}

#[test]
fn seeded_27_dismiss_keeps_the_record_in_the_port() {
    use crate::judge::{judge_records, P5_WAYS};
    use exact_sync_api::{Batch, Commit, Port};
    let menu = Menu::small();
    let mut world = World::<ReferenceClient>::new(&menu);
    world.import_pending(&menu, vec![0xff]);
    for event in [
        Event::Open { durable: true },
        Event::Certify(Fate::Returned),
        Event::Take,
        Event::Deliver(0),
        Event::Install {
            reply: 0,
            fate: Fate::Returned,
        },
    ] {
        world = world.step(&menu, event, &mut None).unwrap().unwrap();
    }
    assert_eq!(world.port().contents().stored.kept[&1].reason, 4);
    let dismissed = world
        .step(
            &menu,
            Event::Dismiss {
                number: 1,
                edit: true,
                fate: Fate::Returned,
            },
            &mut None,
        )
        .unwrap()
        .unwrap();
    assert!(dismissed.port().contents().stored.kept.is_empty());
    let mut changed_port = world.port();
    assert_eq!(
        changed_port.commit(&Batch {
            strict: true,
            device_only: menu.dismiss_edit.clone(),
            ..Batch::default()
        }),
        Commit::Applied
    );
    assert_eq!(
        changed_port.contents().device_only,
        dismissed.port().contents().device_only
    );
    let refusal = judge_records(
        &dismissed.facts,
        changed_port.contents(),
        dismissed.ledger.current(),
    )
    .unwrap_err();
    assert_eq!(refusal.sentence, P5_WAYS);
}

#[test]
fn seeded_53_recertification_commits() {
    use crate::world::transition::judge_recertify;
    use exact_sync_api::{Batch, Commit, Port};
    let menu = Menu::small();
    let mut owner = certified(ModelPort::default(), &menu);
    let before = owner.fork().into_port();
    let answer = owner.certify();
    let mut after = owner.into_port();
    assert_eq!(before.attempt, after.attempt);
    judge_recertify(&before, None, &answer).unwrap();
    assert_eq!(
        after.commit(&Batch {
            strict: true,
            ..Batch::default()
        }),
        Commit::Applied
    );
    let refusal = judge_recertify(&before, after.attempt, &answer).unwrap_err();
    assert_eq!(refusal.sentence, crate::judge::RECERTIFY);
}

#[test]
fn seeded_55_recertification_returns_the_frontier() {
    use crate::world::transition::judge_recertify;
    let menu = Menu::small();
    let mut owner = certified(ModelPort::default(), &menu);
    owner.act(&menu.intents[0].0, &[]).unwrap();
    let before = owner.fork().into_port();
    let answer = owner.certify();
    judge_recertify(&before, None, &answer).unwrap();
    let refusal =
        judge_recertify(&before, None, &Ok(before.contents().stored.frontier())).unwrap_err();
    assert_eq!(refusal.sentence, crate::judge::RECERTIFY);
}

#[test]
fn seeded_wrong_peer_open_rebinds_the_store() {
    use crate::world::transition::judge_open_other;
    use exact_sync_api::{Batch, Commit, Port, WrongPeer};

    let menu = Menu::small();
    let setup = &menu.setup;
    let world = world_after(
        &menu,
        &[
            Event::Open { durable: false },
            Event::Certify(Fate::Returned),
            Event::Stop,
        ],
    );
    let before = world.port();

    let changed_open = |mut port: ModelPort| {
        let mut head = port.contents().stored.head.clone().unwrap();
        assert_ne!(head.incarnation, setup.incarnation + 1);
        head.incarnation = setup.incarnation + 1;
        assert_eq!(
            port.commit(&Batch {
                head: Some(head),
                strict: true,
                ..Batch::default()
            }),
            Commit::Applied
        );
        Err((port, CallError::Refused(WrongPeer)))
    };

    let good = world
        .step(&menu, Event::OpenOther, &mut None)
        .unwrap()
        .unwrap();
    assert_eq!(good.port().contents(), before.contents());
    let reopened = good
        .step(&menu, Event::Open { durable: true }, &mut None)
        .unwrap()
        .unwrap();
    assert_eq!(reopened.port().loads, before.loads + 2);

    let error =
        judge_open_other::<ReferenceClient>(&before, changed_open(before.clone()), &mut None)
            .unwrap_err();
    assert_eq!(error.promise, "P2");
    assert!(error.detail.contains("wrong-peer open changed the store"));
    println!(
        "small at depth 4 refused by {}: {}",
        error.promise, error.detail
    );
}
