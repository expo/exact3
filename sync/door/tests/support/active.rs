use super::*;
use exact_sync_api::CallError;
use exact_sync_writer::Held;

const ZERO: OriginHead = OriginHead {
    seq: 0,
    last_op: None,
};
const WRITE_ATTEMPT: [Call; 2] = [Call::Get, Call::Commit(Durability::Strict)];
const RETRY: OriginRefusal = OriginRefusal::Store(StoreWhy::RetryWhenAvailable);
const REOPEN: OriginRefusal = OriginRefusal::Store(StoreWhy::ReopenStore);

type ObservedDoor<'a, D> = Door<'a, observed::Directory<D>, usize>;

pub(super) fn with_partition(test: impl FnOnce(&Path, Partition<'_>)) {
    let root = root();
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    test(&root.path().join("notes"), partition(&descriptor, 1));
}

pub(super) fn launch<'a, D: StoreDirectory>(
    directory: D,
    path: &Path,
    config: Partition<'a>,
) -> (ObservedDoor<'a, D>, Rc<Observed>) {
    let observed = Rc::new(Observed::default());
    let door = Door::launch(observed.directory(directory), path, config, APP_COLLECTION).unwrap();
    observed.take_calls();
    (door, observed)
}

fn busy(observed: &Observed, slices: &[bool]) {
    observed.refuse_commit.set(Some(StoreRefusal::Busy));
    observed
        .maintain_replies
        .replace(slices.iter().copied().collect());
}

fn add_work<D: StoreDirectory>(
    door: &Door<'_, D, usize>,
    capability: usize,
    counter: u64,
    key: &str,
) -> (OperationId, CollectionWork<usize>) {
    let op = operation(door.epoch(), counter);
    (
        op,
        CollectionWork {
            capability,
            op: edit(op, door.head(), vec![Write::Add(row(key, "added"))]),
        },
    )
}

fn starts_busy<D: StoreDirectory>(door: &mut Door<'_, D, usize>) {
    assert!(door.step().is_none(), "the first busy attempt waits");
    assert!(door.active(), "the busy call stays active");
    assert_eq!(door.held(), None);
    assert_eq!(door.head(), ZERO);
}

fn slice<D: StoreDirectory>(door: &mut Door<'_, D, usize>, observed: &Observed) {
    assert!(door.step().is_none(), "a maintenance slice has no answer");
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(door.active());
    assert_eq!(door.held(), None);
    assert_eq!(door.head(), ZERO);
}

fn read_step<D: StoreDirectory>(
    door: &mut Door<'_, D, usize>,
    capability: usize,
    head: OriginHead,
    rows: Vec<Presented>,
) {
    assert_eq!(
        answered(door.step(), capability),
        CollectionReply::Read(Ok(OriginWindow { head, rows }))
    );
}

pub(super) fn remote_reply<D: StoreDirectory>(door: &Door<'_, D, usize>) -> Vec<u8> {
    let mut server = server();
    remote_add(&mut server, "remote", "confirmed");
    server.request(&door.request().unwrap())
}

fn edit_attempt_slices_and_retry_are_separate<D: StoreDirectory>(directory: impl Fn() -> D) {
    for slices in [0, 1, 3] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            opened(&mut door);
            observed.take_calls();
            let expected = if slices == 0 {
                // A busy commit always leaves debt. Busy from the read that
                // prepares the commit can reach the retry with no slice owed.
                observed.maintain_replies.replace([false].into());
                assert!(door.step().is_none());
                assert_eq!(observed.take_calls(), [Call::Maintain]);
                assert!(!door.owed());
                observed.refuse_get.set(Some(StoreRefusal::Busy));
                &[Call::Get][..]
            } else {
                let mut more = vec![true; slices - 1];
                more.push(false);
                busy(&observed, &more);
                &WRITE_ATTEMPT
            };

            let (op, work) = add_work(&door, 1, 1, "local");
            door.post(work).unwrap();
            starts_busy(&mut door);
            assert_eq!(observed.take_calls(), expected);
            let (_, next) = add_work(&door, 2, 2, "next");
            assert_eq!(door.post(next.clone()), Err(next));
            for _ in 0..slices {
                slice(&mut door, &observed);
            }
            assert!(!door.owed());
            assert_eq!(answered(door.step(), 1), committed(op, 1));
            assert_eq!(observed.take_calls(), WRITE_ATTEMPT);
            assert_eq!(
                door.head(),
                OriginHead {
                    seq: 1,
                    last_op: Some(op)
                }
            );
            assert!(!door.active());
            assert_eq!(door.held(), None);
            assert_eq!(door.waiting(), Some(1));
            drop(door);

            let mut door = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
            opened(&mut door);
            assert_eq!(
                read_rows(&mut door, Cut::Low, 10),
                [presented("local", "added")]
            );
        });
    }
}

fn retry_busy<D: StoreDirectory>(directory: impl Fn() -> D, more: bool) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        observed.take_calls();
        let revision = door.revision();
        let (op, work) = add_work(&door, 1, 1, "local");
        door.post(work).unwrap();
        if more {
            busy(&observed, &[true; 28]);
        } else {
            busy(&observed, &[false]);
        }
        starts_busy(&mut door);
        assert_eq!(observed.take_calls(), WRITE_ATTEMPT);
        let last_calls = if more {
            for _ in 1..28 {
                slice(&mut door, &observed);
            }
            &[Call::Maintain][..]
        } else {
            slice(&mut door, &observed);
            observed.refuse_commit.set(Some(StoreRefusal::Busy));
            &WRITE_ATTEMPT
        };
        assert_eq!(answered(door.step(), 1), refused(op, RETRY));
        assert_eq!(observed.take_calls(), last_calls);
        assert!(!door.active());
        assert_eq!(door.held(), None);
        assert_eq!(door.head(), ZERO);
        assert_eq!(door.revision(), revision);
        assert_eq!(door.waiting(), Some(0));
        assert_eq!(door.availability(), Availability::Ready);
        assert!(read_rows(&mut door, Cut::Low, 10).is_empty());
        assert_eq!(observed.take_calls(), []);

        let (next, work) = add_work(&door, 2, 2, "next");
        door.post(work).unwrap();
        assert_eq!(answered(door.step(), 2), committed(next, 1));
        assert_eq!(observed.take_calls(), WRITE_ATTEMPT);
        assert!(door.step().is_none());
        assert!(door.recover().is_none());
        drop(door);

        let mut door = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
        opened(&mut door);
        assert_eq!(
            read_rows(&mut door, Cut::Low, 10),
            [presented("next", "added")]
        );
    });
}

fn second_busy_attempt_refuses_once<D: StoreDirectory>(directory: impl Fn() -> D) {
    retry_busy(directory, false);
}

fn twenty_eighth_slice_refuses_when_debt_remains<D: StoreDirectory>(directory: impl Fn() -> D) {
    retry_busy(directory, true);
}

fn only_one_read_passes_an_active_edit<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let reply = remote_reply(&door);
        let (op, work) = add_work(&door, 1, 1, "local");
        door.post(work).unwrap();
        busy(&observed, &[true, false]);
        starts_busy(&mut door);
        observed.take_calls();

        queue(&mut door, 2, read(Cut::Low, 10));
        queue(&mut door, 3, read(Cut::Low, 10));
        queue(&mut door, 4, open());
        door.install(reply);
        read_step(&mut door, 2, ZERO, vec![]);
        assert_eq!(observed.take_calls(), []);
        assert!(door.active());
        slice(&mut door, &observed);
        slice(&mut door, &observed);
        assert_eq!(answered(door.step(), 1), committed(op, 1));
        let head = door.head();
        read_step(&mut door, 3, head, vec![presented("local", "added")]);
        assert_eq!(answered(door.step(), 4), CollectionReply::Opened(Ok(head)));
        installed(door.step(), Installed::Installed);
        assert!(door.step().is_none());
    });
}

fn read_waits_behind_an_install_queued_during_an_edit<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let reply = remote_reply(&door);
        let (op, work) = add_work(&door, 1, 1, "local");
        door.post(work).unwrap();
        busy(&observed, &[false]);
        starts_busy(&mut door);
        observed.take_calls();

        door.install(reply);
        queue(&mut door, 2, read(Cut::Low, 10));
        slice(&mut door, &observed);
        assert_eq!(answered(door.step(), 1), committed(op, 1));
        installed(door.step(), Installed::Installed);
        let head = door.head();
        read_step(
            &mut door,
            2,
            head,
            vec![
                presented("local", "added"),
                presented("remote", "confirmed"),
            ],
        );
    });
}

fn reads_and_edits_wait_for_open<D: StoreDirectory>(directory: impl Fn() -> D) {
    for retry_busy in [false, true] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            queue(&mut door, 1, open());
            busy(&observed, &[false]);
            starts_busy(&mut door);
            let first = observed.take_calls();
            assert!(first.contains(&Call::Commit(Durability::Strict)));

            queue(&mut door, 2, read(Cut::Low, 10));
            let (op, work) = add_work(&door, 3, 1, "local");
            door.post(work).unwrap();
            slice(&mut door, &observed);
            if retry_busy {
                observed.refuse_commit.set(Some(StoreRefusal::Busy));
            }
            let expected = if retry_busy { Err(RETRY) } else { Ok(ZERO) };
            assert_eq!(answered(door.step(), 1), CollectionReply::Opened(expected));
            assert!(observed
                .take_calls()
                .contains(&Call::Commit(Durability::Strict)));
            assert!(!door.active());
            assert_eq!(door.held(), None);

            if retry_busy {
                assert_eq!(
                    answered(door.step(), 2),
                    CollectionReply::Read(Err(OriginRefusal::NotOpen))
                );
                assert_eq!(
                    answered(door.step(), 3),
                    refused(op, OriginRefusal::NotOpen)
                );
                assert_eq!(observed.take_calls(), []);
                opened(&mut door);
                assert!(observed
                    .take_calls()
                    .contains(&Call::Commit(Durability::Strict)));
                assert!(read_rows(&mut door, Cut::Low, 10).is_empty());
            } else {
                read_step(&mut door, 2, ZERO, vec![]);
                assert_eq!(answered(door.step(), 3), committed(op, 1));
            }
        });
    }
}

fn reads_wait_for_install<D: StoreDirectory>(directory: impl Fn() -> D) {
    for retry_busy in [false, true] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            opened(&mut door);
            add(&mut door, "local", "previously confirmed");
            let mut server = server();
            let mut reply = server.request(&door.request().unwrap());
            door.install(reply);
            installed(door.step(), Installed::Installed);
            remote_add(&mut server, "remote", "confirmed");
            reply = server.request(&door.request().unwrap());
            observed.take_calls();
            let head = door.head();

            door.install(reply);
            busy(&observed, &[false]);
            assert!(door.step().is_none(), "the first busy install waits");
            assert!(door.active());
            assert_eq!(door.held(), None);
            assert_eq!(door.head(), head);
            assert!(observed
                .take_calls()
                .iter()
                .any(|call| matches!(call, Call::Commit(_))));
            queue(&mut door, 2, read(Cut::Low, 10));
            assert!(door.step().is_none(), "the read waits for the install");
            assert_eq!(observed.take_calls(), [Call::Maintain]);
            assert!(door.active());
            if retry_busy {
                observed.refuse_commit.set(Some(StoreRefusal::Busy));
            }
            let expected = if retry_busy {
                Installed::Busy
            } else {
                Installed::Installed
            };
            installed(door.step(), expected);
            assert!(!door.active());
            assert_eq!(door.held(), None);
            assert_eq!(door.head(), head);
            let mut rows = vec![presented("local", "previously confirmed")];
            if !retry_busy {
                rows.push(presented("remote", "confirmed"));
            }
            read_step(&mut door, 2, head, rows);
        });
    }
}

fn fail_slice(observed: &Observed) {
    observed
        .refuse_maintain
        .set(Some(StoreRefusal::HostFailure("slice failed".into())));
}

fn supersede(observed: &Observed, epoch: Epoch) {
    observed.refuse_open.set(Some(StoreRefusal::Superseded {
        requested: epoch,
        recorded: epoch + 1,
    }));
}

fn check_retired<D: StoreDirectory>(door: &Door<'_, D, usize>) {
    assert!(door.retired());
    assert!(!door.active());
    assert!(!door.owed());
    assert_eq!(door.head(), ZERO);
    assert_eq!(
        door.failure(),
        Some(Failure::Load(Error::Collection(
            exact_collection_api::Refusal::LostAuthority
        )))
    );
}

fn failed_slice_refuses_the_edit_without_reconciling<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let (op, work) = add_work(&door, 1, 1, "local");
        door.post(work).unwrap();
        busy(&observed, &[false]);
        starts_busy(&mut door);
        observed.take_calls();
        fail_slice(&observed);

        assert_eq!(answered(door.step(), 1), refused(op, REOPEN));
        let calls = observed.take_calls();
        assert_eq!(
            calls.get(..2),
            Some([Call::Maintain, Call::Open(door.epoch())].as_slice())
        );
        assert!(!door.retired());
        assert!(!door.active());
        assert_eq!(door.held(), None);
        assert_eq!(door.head(), ZERO);
        assert_eq!(door.waiting(), Some(0));
        assert!(door.step().is_none());
        assert!(door.recover().is_none());
        assert!(read_rows(&mut door, Cut::Low, 10).is_empty());
        add(&mut door, "next", "saved after the refusal");
    });
}

fn retiring_slice_refuses_the_edit_before_draining_the_queue<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let (op, work) = add_work(&door, 1, 1, "local");
        door.post(work).unwrap();
        busy(&observed, &[false]);
        starts_busy(&mut door);
        observed.take_calls();
        // The queued open stays ahead of the read during the busy edit.
        queue(&mut door, 2, open());
        queue(&mut door, 3, read(Cut::Low, 10));
        door.install(vec![]);
        fail_slice(&observed);
        supersede(&observed, door.epoch());

        assert_eq!(answered(door.step(), 1), refused(op, REOPEN));
        check_retired(&door);
        assert_eq!(door.held(), None);
        assert_eq!(
            observed.take_calls(),
            [Call::Maintain, Call::Open(door.epoch())]
        );

        let why = OriginRefusal::RecoveryRequired;
        for capability in [2, 6] {
            if capability == 6 {
                queue(&mut door, 6, open());
                queue(&mut door, 7, read(Cut::Low, 10));
                door.install(vec![]);
            }
            let (next, work) = add_work(&door, capability + 2, 2, "next");
            door.post(work).unwrap();
            assert_eq!(
                answered(door.step(), capability),
                CollectionReply::Opened(Err(why.clone()))
            );
            assert_eq!(
                answered(door.step(), capability + 1),
                CollectionReply::Read(Err(why.clone()))
            );
            installed(door.step(), Installed::Unavailable(door.availability()));
            assert_eq!(
                answered(door.step(), capability + 2),
                refused(next, why.clone())
            );
            assert!(door.step().is_none());
            assert!(door.recover().is_none());
        }
        assert_eq!(observed.take_calls(), []);
    });
}

fn retirement_answers_an_active_open_with_the_certification_failure<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        queue(&mut door, 1, open());
        busy(&observed, &[false]);
        starts_busy(&mut door);
        observed.take_calls();
        queue(&mut door, 2, read(Cut::Low, 10));
        fail_slice(&observed);
        supersede(&observed, door.epoch());

        assert_eq!(
            answered(door.step(), 1),
            CollectionReply::Opened(Err(REOPEN))
        );
        check_retired(&door);
        assert_eq!(door.held(), None);
        assert_eq!(
            observed.take_calls(),
            [Call::Maintain, Call::Open(door.epoch())]
        );
        assert_eq!(
            answered(door.step(), 2),
            CollectionReply::Read(Err(OriginRefusal::RecoveryRequired))
        );
        assert!(door.step().is_none());
        assert!(door.recover().is_none());
        assert_eq!(observed.take_calls(), []);
    });
}

fn retirement_distinguishes_active_and_held_installs<D: StoreDirectory>(directory: impl Fn() -> D) {
    for held in [false, true] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            opened(&mut door);
            door.install(remote_reply(&door));
            if held {
                observed.lose_commit.set(Some(true));
                observed
                    .refuse_open
                    .set(Some(StoreRefusal::HostFailure("reopen failed".into())));
                assert!(door.step().is_none());
                assert!(!door.active());
                assert_eq!(door.held(), Some(Held::Install));
            } else {
                busy(&observed, &[false]);
                starts_busy(&mut door);
                fail_slice(&observed);
            }
            queue(&mut door, 1, read(Cut::Low, 10));
            observed.take_calls();
            supersede(&observed, door.epoch());

            if held {
                assert!(door.step().is_none());
                assert_eq!(observed.take_calls(), []);
                installed(door.recover(), Installed::Unsettled);
                assert_eq!(observed.take_calls(), [Call::Open(door.epoch())]);
                assert_eq!(door.held(), Some(Held::Install));
            } else {
                installed(
                    door.step(),
                    Installed::StoreFailed(Failure::Commit(CallError::Store(Error::Collection(
                        exact_collection_api::Refusal::HostFailure,
                    )))),
                );
                assert_eq!(door.held(), None);
                assert_eq!(
                    observed.take_calls(),
                    [Call::Maintain, Call::Open(door.epoch())]
                );
            }
            check_retired(&door);
            assert_eq!(
                answered(door.step(), 1),
                CollectionReply::Read(Err(OriginRefusal::RecoveryRequired))
            );
            assert!(door.step().is_none());
            assert!(door.recover().is_none());
            assert_eq!(observed.take_calls(), []);
        });
    }
}

fn lost_retry<D: StoreDirectory>(directory: impl Fn() -> D, retire: bool) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let (op, work) = add_work(&door, 1, 1, "local");
        door.post(work).unwrap();
        busy(&observed, &[false]);
        starts_busy(&mut door);
        observed.take_calls();
        queue(&mut door, 2, read(Cut::Low, 10));
        read_step(&mut door, 2, ZERO, vec![]);
        assert_eq!(observed.take_calls(), []);
        queue(&mut door, 3, read(Cut::Low, 10));
        slice(&mut door, &observed);

        observed.lose_commit.set(Some(true));
        observed
            .refuse_open
            .set(Some(StoreRefusal::HostFailure("reopen failed".into())));
        assert!(door.step().is_none(), "the lost retry has no answer yet");
        assert!(!door.active());
        assert!(matches!(door.held(), Some(Held::Write { handle, .. }) if handle.number == 1));
        assert_eq!(door.head(), ZERO);
        assert_eq!(
            observed.take_calls(),
            [
                Call::Get,
                Call::Commit(Durability::Strict),
                Call::Open(door.epoch())
            ]
        );
        assert!(
            door.step().is_none(),
            "the read waits behind the held retry"
        );
        assert_eq!(observed.take_calls(), []);

        if retire {
            supersede(&observed, door.epoch());
            assert_eq!(
                answered(door.recover(), 1),
                CollectionReply::Edited(EditDelivery::Reconcile { op })
            );
            check_retired(&door);
            assert!(matches!(door.held(), Some(Held::Write { .. })));
            assert_eq!(
                answered(door.step(), 3),
                CollectionReply::Read(Err(OriginRefusal::RecoveryRequired))
            );
        } else {
            assert_eq!(answered(door.recover(), 1), committed(op, 1));
            assert_eq!(door.held(), None);
            let head = door.head();
            read_step(&mut door, 3, head, vec![presented("local", "added")]);
        }
        assert!(door.recover().is_none(), "the edit is answered once");
        assert!(door.step().is_none());
    });
}

fn lost_retry_holds_the_edit_until_recovery<D: StoreDirectory>(directory: impl Fn() -> D) {
    lost_retry(directory, false);
}

fn lost_retry_reconciles_at_retirement<D: StoreDirectory>(directory: impl Fn() -> D) {
    lost_retry(directory, true);
}

fn recover_leaves_the_active_edit_to_step<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let (op, work) = add_work(&door, 1, 1, "local");
        door.post(work).unwrap();
        busy(&observed, &[true, false]);
        starts_busy(&mut door);
        observed.take_calls();
        for owed in [true, false] {
            slice(&mut door, &observed);
            assert_eq!(door.owed(), owed);
            assert!(door.recover().is_none());
            assert_eq!(observed.take_calls(), []);
            assert!(door.active());
            assert_eq!(door.held(), None);
            assert_eq!(door.head(), ZERO);
        }
        assert_eq!(answered(door.step(), 1), committed(op, 1));
        assert_eq!(observed.take_calls(), WRITE_ATTEMPT);
    });
}

mod cases {
    use super::*;

    directory_cases![
        edit_attempt_slices_and_retry_are_separate,
        second_busy_attempt_refuses_once,
        twenty_eighth_slice_refuses_when_debt_remains,
        only_one_read_passes_an_active_edit,
        read_waits_behind_an_install_queued_during_an_edit,
        reads_and_edits_wait_for_open,
        reads_wait_for_install,
        failed_slice_refuses_the_edit_without_reconciling,
        retiring_slice_refuses_the_edit_before_draining_the_queue,
        retirement_answers_an_active_open_with_the_certification_failure,
        retirement_distinguishes_active_and_held_installs,
        lost_retry_holds_the_edit_until_recovery,
        lost_retry_reconciles_at_retirement,
        recover_leaves_the_active_edit_to_step,
    ];
}
