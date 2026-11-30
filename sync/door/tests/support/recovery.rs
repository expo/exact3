use super::active::{launch, remote_reply, with_partition};
use super::*;
use exact_sync_writer::Held;

const RETIRED: OriginRefusal = OriginRefusal::RecoveryRequired;
const REOPEN: OriginRefusal = OriginRefusal::Store(StoreWhy::ReopenStore);

fn give_up_while_successor_holds_lease<D: StoreDirectory>(directory: impl Fn() -> D) {
    for applied in [false, true] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            assert_eq!(door.epoch(), 1);
            opened(&mut door);
            let op = hold_save(&mut door, &observed, applied);
            queue(&mut door, 2, read(Cut::Low, 10));
            queue(&mut door, 3, open());
            door.install(vec![]);

            let successor = Partition {
                installation: [2; 16],
                ..config
            };
            let mut successor = Door::launch(directory(), path, successor, APP_COLLECTION).unwrap();
            assert_eq!(successor.epoch(), 2);
            opened(&mut successor);
            let rows = if applied {
                vec![presented("a", "uncertain")]
            } else {
                vec![]
            };
            assert_eq!(read_rows(&mut successor, Cut::Low, 10), rows);
            observed.take_calls();

            // Three rounds reach the host's limit while the successor still holds the lease.
            for round in 1..=3 {
                assert!(door.recover().is_none(), "recovery round {round}");
                assert_eq!(
                    door.failure(),
                    Some(Failure::Load(Error::Collection(
                        exact_collection_api::Refusal::Busy
                    )))
                );
                assert!(!door.retired(), "the epoch check has not run");
                assert!(door.step().is_none(), "step after round {round}");
            }
            assert_eq!(observed.take_calls(), [Call::Open(1); 3]);

            door.retire();
            assert!(door.retired());
            assert!(door.recover().is_none(), "step drains a host-retired door");
            assert_eq!(
                answered(door.step(), 1),
                CollectionReply::Edited(EditDelivery::Reconcile { op })
            );
            assert_eq!(
                answered(door.step(), 2),
                CollectionReply::Read(Err(RETIRED))
            );
            assert_eq!(
                answered(door.step(), 3),
                CollectionReply::Opened(Err(RETIRED))
            );
            installed(door.step(), Installed::Unavailable(Availability::Unsettled));
            assert!(
                door.step().is_none(),
                "each queued capability was answered once"
            );
            assert_eq!(observed.take_calls(), []);
            assert_eq!(read_rows(&mut successor, Cut::Low, 10), rows);
        });
    }
}

fn give_up_with_no_call_in_hand<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        observed.take_calls();
        door.retire();
        assert!(door.retired());
        assert!(door.step().is_none());
        door.retire();
        assert!(!door.owed());
        assert_eq!(door.tending(), None);
        assert_eq!(door.request(), None);
        assert_eq!(door.writes(), None);
        assert_eq!(door.waiting(), None);

        let unavailable = Availability::Failed(
            Failure::Load(Error::Collection(
                exact_collection_api::Refusal::LostAuthority,
            ))
            .into(),
        );
        assert_eq!(door.availability(), unavailable);
        queue(&mut door, 1, open());
        queue(&mut door, 2, read(Cut::Low, 10));
        let op = operation(door.epoch(), 1);
        let work = edit(op, door.head(), vec![Write::Add(row("a", "late"))]);
        queue(&mut door, 3, work);
        door.install(vec![]);
        assert_eq!(
            answered(door.step(), 1),
            CollectionReply::Opened(Err(RETIRED))
        );
        assert_eq!(
            answered(door.step(), 2),
            CollectionReply::Read(Err(RETIRED))
        );
        assert_eq!(answered(door.step(), 3), refused(op, RETIRED));
        installed(door.step(), Installed::Unavailable(unavailable));
        assert!(door.step().is_none());
        assert!(door.recover().is_none());
        assert_eq!(observed.take_calls(), []);
        assert!(matches!(
            directory().open_next(path),
            Err(StoreRefusal::Busy)
        ));
        drop(door);
        let mut next = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
        opened(&mut next);
        assert!(read_rows(&mut next, Cut::Low, 10).is_empty());
    });
}

fn give_up_with_active_calls<D: StoreDirectory>(directory: impl Fn() -> D) {
    #[derive(PartialEq, Eq)]
    enum CallKind {
        Open,
        Edit,
        Install,
    }
    for kind in [CallKind::Open, CallKind::Edit, CallKind::Install] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            let op = operation(door.epoch(), 1);
            if kind != CallKind::Open {
                opened(&mut door);
            }
            match kind {
                CallKind::Open => queue(&mut door, 1, open()),
                CallKind::Edit => {
                    let work = edit(op, door.head(), vec![Write::Add(row("a", "busy"))]);
                    queue(&mut door, 1, work);
                }
                CallKind::Install => door.install(remote_reply(&door)),
            }
            observed.refuse_commit.set(Some(StoreRefusal::Busy));
            assert!(door.step().is_none());
            assert!(door.active());
            assert_eq!(door.held(), None);
            queue(&mut door, 2, read(Cut::Low, 10));
            observed.take_calls();

            door.retire();
            assert!(door.retired());
            assert!(!door.active());
            assert!(door.recover().is_none());
            match kind {
                CallKind::Open => assert_eq!(
                    answered(door.step(), 1),
                    CollectionReply::Opened(Err(RETIRED))
                ),
                CallKind::Edit => assert_eq!(answered(door.step(), 1), refused(op, RETIRED)),
                CallKind::Install => {
                    installed(door.step(), Installed::Unavailable(door.availability()))
                }
            }
            assert_eq!(
                answered(door.step(), 2),
                CollectionReply::Read(Err(RETIRED))
            );
            assert!(door.step().is_none());
            assert_eq!(door.head(), OriginHead::default());
            assert_eq!(observed.take_calls(), []);
            drop(door);
            let mut next = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
            opened(&mut next);
            assert!(read_rows(&mut next, Cut::Low, 10).is_empty());
        });
    }
}

fn held_install_gets_one_retirement_answer<D: StoreDirectory>(directory: impl Fn() -> D) {
    for by_host in [false, true] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            opened(&mut door);
            door.install(remote_reply(&door));
            lose_save(&observed, true);
            assert!(door.step().is_none());
            assert_eq!(door.held(), Some(Held::Install));
            queue(&mut door, 1, read(Cut::Low, 10));

            let successor = Partition {
                installation: [2; 16],
                ..config
            };
            let mut successor = Door::launch(directory(), path, successor, APP_COLLECTION).unwrap();
            opened(&mut successor);
            assert_eq!(
                read_rows(&mut successor, Cut::Low, 10),
                [presented("remote", "confirmed")]
            );
            assert!(successor.epoch() > door.epoch());
            observed.take_calls();
            if by_host {
                door.retire();
                installed(door.step(), Installed::Unsettled);
                assert_eq!(observed.take_calls(), []);
            } else {
                drop(successor);
                installed(door.recover(), Installed::Unsettled);
                assert_eq!(observed.take_calls(), [Call::Open(door.epoch())]);
            }
            assert!(door.retired());
            assert_eq!(
                answered(door.step(), 1),
                CollectionReply::Read(Err(RETIRED))
            );
            assert!(door.step().is_none());
            assert!(door.recover().is_none());
            assert_eq!(observed.take_calls(), []);
        });
    }
}

fn certification_loss_keeps_the_door_closed<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let mut saved = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
        opened(&mut saved);
        add(&mut saved, "a", "saved earlier");
        drop(saved);

        let observed = Rc::new(Observed::default());
        observed.opened_durable.set(Some(false));
        let mut door = Door::launch(
            observed.directory(directory()),
            path,
            config,
            APP_COLLECTION,
        )
        .unwrap();
        observed.take_calls();
        observed.lose_commit.set(Some(true));
        let expected = CollectionReply::Opened(Err(REOPEN));
        assert_eq!(turn(&mut door, 1, open()), expected, "first open's remedy");
        assert!(observed
            .take_calls()
            .contains(&Call::Commit(Durability::Strict)));
        assert_eq!(turn(&mut door, 2, open()), expected, "second open's remedy");
        assert_eq!(
            turn(&mut door, 3, read(Cut::Low, 10)),
            CollectionReply::Read(Err(OriginRefusal::NotOpen))
        );
        let op = operation(door.epoch(), 1);
        let work = edit(op, door.head(), vec![Write::Add(row("b", "refused"))]);
        assert_eq!(
            turn(&mut door, 4, work),
            refused(op, OriginRefusal::NotOpen)
        );
        assert_eq!(observed.take_calls(), []);

        assert!(door.recover().is_none(), "certification left no held call");
        assert_eq!(door.availability(), Availability::Ready);
        opened(&mut door);
        assert_eq!(
            read_rows(&mut door, Cut::Low, 10),
            [presented("a", "saved earlier")]
        );
    });
}

fn wrong_peer_open_keeps_its_remedy<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, mut config| {
        let mut saved = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
        opened(&mut saved);
        drop(saved);

        config.incarnation += 1;
        let (mut door, observed) = launch(directory(), path, config);
        assert_eq!(door.failure(), Some(Failure::WrongPeer));
        let expected =
            CollectionReply::Opened(Err(OriginRefusal::Store(StoreWhy::UseCompatibleBuild)));
        for capability in 1..=3 {
            assert_eq!(turn(&mut door, capability, open()), expected);
        }
        assert_eq!(
            turn(&mut door, 4, read(Cut::Low, 10)),
            CollectionReply::Read(Err(OriginRefusal::NotOpen))
        );
        assert_eq!(observed.take_calls(), []);
        assert!(door.recover().is_none());
        assert_eq!(door.failure(), Some(Failure::WrongPeer));
        assert_eq!(turn(&mut door, 5, open()), expected);
    });
}

fn replayed_install_changes_no_revision<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let reply = remote_reply(&door);
        door.install(reply.clone());
        installed(door.step(), Installed::Installed);
        let revision = door.revision();
        observed.take_calls();
        door.install(reply);
        installed(door.step(), Installed::NothingNew);
        assert_eq!(door.revision(), revision);
        assert_eq!(observed.take_calls(), []);
    });
}

fn settling_a_held_edit_frees_the_slot<D: StoreDirectory>(directory: impl Fn() -> D) {
    for applied in [false, true] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            opened(&mut door);
            let first = hold_save(&mut door, &observed, applied);
            let expected = if applied {
                committed(first, 1)
            } else {
                refused(first, OriginRefusal::Store(StoreWhy::RetryWhenAvailable))
            };
            assert_eq!(answered(door.recover(), 1), expected);
            let seq = door.head().seq;
            let next = operation(door.epoch(), 2);
            let work = CollectionWork {
                capability: 2,
                op: edit(next, door.head(), vec![Write::Add(row("b", "next"))]),
            };
            assert_eq!(
                door.post(work),
                Ok(()),
                "the settled edit released its slot"
            );
            assert_eq!(answered(door.step(), 2), committed(next, seq + 1));
        });
    }
}

fn retirement_keeps_the_last_saved_operation<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let first = operation(door.epoch(), 1);
        add(&mut door, "a", "saved");
        let second = operation(door.epoch(), 2);
        let work = edit(second, door.head(), vec![Write::Add(row("b", "unknown"))]);
        queue(&mut door, 2, work);
        lose_save(&observed, true);
        assert!(door.step().is_none());
        door.retire();
        assert_eq!(
            answered(door.step(), 2),
            CollectionReply::Edited(EditDelivery::Reconcile { op: second })
        );
        assert_eq!(
            door.head(),
            OriginHead {
                seq: 1,
                last_op: Some(first)
            }
        );
        assert!(door.step().is_none());
    });
}

fn busy_and_full_saves_give_distinct_remedies<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let head = door.head();
        let busy = operation(door.epoch(), 1);
        let busy_edit = edit(busy, head, vec![Write::Add(row("a", "declined"))]);
        let retry = OriginRefusal::Store(StoreWhy::RetryWhenAvailable);
        let free_space = OriginRefusal::Store(StoreWhy::FreeSpaceAndRetry);

        observed.refuse_commit.set(Some(StoreRefusal::Busy));
        queue(&mut door, 1, busy_edit);
        assert!(door.step().is_none());
        observed.maintain_replies.replace([false].into());
        assert!(door.step().is_none());
        observed.refuse_commit.set(Some(StoreRefusal::Busy));
        assert_eq!(
            answered(door.step(), 1),
            refused(busy, retry),
            "busy save remedy"
        );
        assert_eq!(door.head(), head);
        assert!(read_rows(&mut door, Cut::Low, 10).is_empty());
        add(&mut door, "a", "saved after busy");

        let head = door.head();
        let full = operation(door.epoch(), 2);
        let full_edit = edit(full, head, vec![Write::Add(row("b", "declined"))]);
        observed.refuse_commit.set(Some(StoreRefusal::Full));
        assert_eq!(
            turn(&mut door, 2, full_edit),
            refused(full, free_space),
            "full save remedy"
        );
        assert_eq!(door.head(), head);
        assert_eq!(
            read_rows(&mut door, Cut::Low, 10),
            [presented("a", "saved after busy")]
        );
        add(&mut door, "b", "saved after full");
    });
}

mod cases {
    use super::*;

    directory_cases![
        give_up_while_successor_holds_lease,
        give_up_with_no_call_in_hand,
        give_up_with_active_calls,
        held_install_gets_one_retirement_answer,
        certification_loss_keeps_the_door_closed,
        wrong_peer_open_keeps_its_remedy,
        replayed_install_changes_no_revision,
        settling_a_held_edit_frees_the_slot,
        retirement_keeps_the_last_saved_operation,
        busy_and_full_saves_give_distinct_remedies,
    ];
}
