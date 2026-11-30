use super::active::{launch, with_partition};
use super::*;
use exact_sync_api::{CallError, Dismissed, Handle, Write as SavedWrite};
use exact_sync_writer::{Answer, Held};

const TITLE: &str = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";
const ATTEMPT: [Call; 2] = [Call::Get, Call::Commit(Durability::Strict)];

pub(super) fn answer<C: std::fmt::Debug>(actual: Option<Stepped<C>>, expected: Dismissed<Error>) {
    let Some(Stepped::Dismissed(actual)) = actual else {
        panic!("expected dismissal answer {expected:?}, got {actual:?}");
    };
    assert_eq!(actual, expected);
}

fn saved_write(number: u64, refused: Option<u8>) -> SavedWrite {
    SavedWrite {
        handle: Handle {
            installation: [1; 16],
            number,
        },
        refused,
        operation: notes::operation(0, b"long", Some(TITLE.as_bytes())).unwrap(),
    }
}

fn keep_refusal<D: StoreDirectory>(door: &mut Door<'_, D, usize>) -> SavedWrite {
    add(door, "long", TITLE);
    door.install(server().request(&door.request().unwrap()));
    installed(door.step(), Installed::Installed);
    let kept = saved_write(1, Some(1));
    assert_eq!(door.writes().as_deref(), Some(std::slice::from_ref(&kept)));
    kept
}

fn dismiss_frees_a_place_and_survives_relaunch<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let mut door = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
        opened(&mut door);
        let kept = keep_refusal(&mut door);
        let head = door.head();
        assert_eq!(read_rows(&mut door, Cut::Low, 10), []);
        assert_eq!(door.revision(), 4);

        door.dismiss(kept.handle);
        assert_eq!(door.writes(), Some(vec![kept]));
        answer(door.step(), Dismissed::Dismissed);
        assert_eq!(
            door.writes(),
            Some(vec![]),
            "dismissal removes the kept write"
        );
        assert_eq!((door.head(), door.revision()), (head, 5));
        assert_eq!(read_rows(&mut door, Cut::Low, 10), []);
        assert!(door.step().is_none());
        drop(door);

        let mut door = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
        opened(&mut door);
        assert_eq!(door.writes(), Some(vec![]));
        assert_eq!(door.head(), OriginHead::default());
        assert_eq!(read_rows(&mut door, Cut::Low, 10), []);
    });
}

fn a_full_partition_can_edit_after_one_dismissal<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let mut door = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
        opened(&mut door);
        assert_eq!(config.limits.pending, 64);
        for _ in 0..64 {
            add(&mut door, "long", TITLE);
        }
        door.install(server().request(&door.request().unwrap()));
        installed(door.step(), Installed::Installed);
        assert_eq!(door.waiting(), Some(0));
        let mut kept: Vec<_> = (1..=64)
            .map(|number| saved_write(number, Some(1)))
            .collect();
        assert_eq!(door.writes().as_ref(), Some(&kept));

        let head = door.head();
        let op = operation(door.epoch(), head.seq + 1);
        let work = edit(op, head, vec![Write::Add(row("room", "made"))]);
        assert_eq!(
            turn(&mut door, 1, work.clone()),
            refused(op, OriginRefusal::Store(StoreWhy::RetryWhenAvailable))
        );
        door.dismiss(kept.remove(0).handle);
        answer(door.step(), Dismissed::Dismissed);
        assert_eq!(door.writes(), Some(kept));
        assert_eq!(turn(&mut door, 2, work), committed(op, head.seq + 1));
        assert_eq!(door.writes().unwrap().len(), 64);
        assert_eq!(door.waiting(), Some(1));
        assert_eq!(
            read_rows(&mut door, Cut::Low, 10),
            [presented("room", "made")]
        );
    });
}

fn dismissal_queues_in_order_and_blocks_reads_while_active<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let kept = keep_refusal(&mut door);

        let op = operation(door.epoch(), 2);
        let work = edit(op, door.head(), vec![Write::Add(row("a", "saved"))]);
        queue(&mut door, 1, work);
        door.dismiss(kept.handle);
        queue(&mut door, 2, read(Cut::Low, 10));
        assert_eq!(answered(door.step(), 1), committed(op, 2));
        let head = door.head();
        let revision = door.revision();
        observed.take_calls();

        start_busy(&mut door, &observed);
        let next = operation(door.epoch(), 3);
        queue(
            &mut door,
            3,
            edit(next, head, vec![Write::Add(row("b", "next"))]),
        );
        assert!(
            door.step().is_none(),
            "the read waits through dismissal maintenance"
        );
        assert_eq!(observed.take_calls(), [Call::Maintain]);
        assert!(door.active());
        answer(door.step(), Dismissed::Dismissed);
        assert_eq!(observed.take_calls(), ATTEMPT);
        assert_eq!((door.head(), door.revision()), (head, revision + 1));
        assert_eq!(
            answered(door.step(), 2),
            CollectionReply::Read(Ok(OriginWindow {
                head,
                rows: vec![presented("a", "saved")],
            }))
        );
        assert_eq!(answered(door.step(), 3), committed(next, 3));
        assert!(door.step().is_none());
    });
}

fn start_busy<D: StoreDirectory>(door: &mut Door<'_, D, usize>, observed: &Observed) {
    observed.refuse_commit.set(Some(StoreRefusal::Busy));
    observed.maintain_replies.replace([false].into());
    assert!(door.step().is_none(), "first busy dismissal has no answer");
    assert!(door.active());
    assert_eq!(door.held(), None);
    assert_eq!(observed.take_calls(), ATTEMPT);
}

fn dismissal_returns_busy_after_the_retry_and_can_be_posted_again<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let kept = keep_refusal(&mut door);
        let head = door.head();
        let revision = door.revision();
        observed.take_calls();

        door.dismiss(kept.handle);
        start_busy(&mut door, &observed);
        assert!(door.step().is_none());
        assert_eq!(observed.take_calls(), [Call::Maintain]);
        observed.refuse_commit.set(Some(StoreRefusal::Busy));
        answer(door.step(), Dismissed::Busy);
        assert_eq!(observed.take_calls(), ATTEMPT);
        assert!(!door.active());
        assert_eq!(door.held(), None);
        assert_eq!((door.head(), door.revision()), (head, revision));
        assert_eq!(door.writes(), Some(vec![kept.clone()]));
        // This store refusal maps to a declined batch at the device port.
        observed.refuse_commit.set(Some(StoreRefusal::ReservedKey));
        door.dismiss(kept.handle);
        answer(door.step(), Dismissed::TooLarge);
        assert_eq!(observed.take_calls(), ATTEMPT);
        assert_eq!(door.writes(), Some(vec![kept.clone()]));
        door.dismiss(kept.handle);
        answer(door.step(), Dismissed::Dismissed);
        assert_eq!(door.writes(), Some(vec![]));
        assert!(door.step().is_none());
    });
}

fn hold_dismissal<D: StoreDirectory>(
    door: &mut Door<'_, D, usize>,
    observed: &Observed,
    handle: Handle,
    applied: bool,
) {
    observed.take_calls();
    lose_save(observed, applied);
    door.dismiss(handle);
    assert!(
        door.step().is_none(),
        "the lost dismissal has no answer yet"
    );
    assert_eq!(door.held(), Some(Held::Dismiss));
    assert!(!door.active());
    assert_eq!(door.availability(), Availability::Unsettled);
    assert_eq!(
        observed.take_calls(),
        [
            Call::Get,
            Call::Commit(Durability::Strict),
            Call::Open(door.epoch())
        ]
    );
    queue(door, 2, read(Cut::Low, 10));
    door.dismiss(handle);
    assert!(
        door.step().is_none(),
        "queued work waits for the held dismissal"
    );
    assert_eq!(observed.take_calls(), []);
}

fn held_dismissal_waits_for_both_possible_recovery_answers<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let kept = keep_refusal(&mut door);
        let head = door.head();
        hold_dismissal(&mut door, &observed, kept.handle, false);
        observed.refuse_open.set(Some(StoreRefusal::Busy));
        assert!(
            door.recover().is_none(),
            "a busy reopen does not settle the dismissal"
        );
        assert!(door.step().is_none());
        answer(door.recover(), Dismissed::NotApplied);
        assert_eq!(door.writes(), Some(vec![kept.clone()]));
        assert_eq!(door.held(), None);
        let empty = CollectionReply::Read(Ok(OriginWindow { head, rows: vec![] }));
        assert_eq!(answered(door.step(), 2), empty);

        // Lose the answer to the queued retry after its save has landed.
        lose_save(&observed, true);
        assert!(door.step().is_none());
        assert_eq!(door.held(), Some(Held::Dismiss));
        queue(&mut door, 3, read(Cut::Low, 10));
        assert!(door.step().is_none());
        answer(door.recover(), Dismissed::Dismissed);
        assert_eq!(door.writes(), Some(vec![]));
        assert_eq!(door.held(), None);
        assert_eq!(answered(door.step(), 3), empty);
        assert!(door.recover().is_none());
        assert!(door.step().is_none());
    });
}

fn held_dismissal_gets_one_unsettled_answer_at_retirement<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    for by_host in [false, true] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            opened(&mut door);
            let kept = keep_refusal(&mut door);
            hold_dismissal(&mut door, &observed, kept.handle, !by_host);
            if by_host {
                door.retire();
                assert!(door.recover().is_none());
                answer(door.step(), Dismissed::Unsettled);
                assert_eq!(observed.take_calls(), []);
            } else {
                let mut next = Door::launch(directory(), path, config, APP_COLLECTION).unwrap();
                assert!(next.epoch() > door.epoch());
                opened(&mut next);
                assert_eq!(next.writes(), Some(vec![]));
                drop(next);
                answer(door.recover(), Dismissed::Unsettled);
                assert_eq!(observed.take_calls(), [Call::Open(door.epoch())]);
            }
            assert!(door.retired());
            assert_eq!(door.held(), Some(Held::Dismiss));
            assert_eq!(
                answered(door.step(), 2),
                CollectionReply::Read(Err(OriginRefusal::RecoveryRequired))
            );
            answer(door.step(), Dismissed::Unavailable(Availability::Unsettled));
            assert!(door.step().is_none());
            assert!(door.recover().is_none());
            assert_eq!(observed.take_calls(), []);
        });
    }
}

fn active_dismissal_distinguishes_writer_and_host_retirement<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    for by_host in [false, true] {
        with_partition(|path, config| {
            let (mut door, observed) = launch(directory(), path, config);
            opened(&mut door);
            let kept = keep_refusal(&mut door);
            observed.take_calls();
            door.dismiss(kept.handle);
            start_busy(&mut door, &observed);
            queue(&mut door, 2, read(Cut::Low, 10));
            door.dismiss(kept.handle);
            if by_host {
                door.retire();
                answer(door.step(), Dismissed::Unavailable(door.availability()));
                assert_eq!(observed.take_calls(), []);
            } else {
                let epoch = door.epoch();
                observed
                    .refuse_maintain
                    .set(Some(StoreRefusal::HostFailure("slice failed".into())));
                observed.refuse_open.set(Some(StoreRefusal::Superseded {
                    requested: epoch,
                    recorded: epoch + 1,
                }));
                answer(
                    door.step(),
                    Dismissed::StoreFailed(Failure::Commit(CallError::Store(Error::Collection(
                        exact_collection_api::Refusal::HostFailure,
                    )))),
                );
                assert_eq!(observed.take_calls(), [Call::Maintain, Call::Open(epoch)]);
            }
            assert!(door.retired());
            assert!(!door.active());
            assert_eq!(door.held(), None);
            assert_eq!(
                answered(door.step(), 2),
                CollectionReply::Read(Err(OriginRefusal::RecoveryRequired))
            );
            answer(door.step(), Dismissed::Unavailable(door.availability()));
            assert!(door.step().is_none());
            assert!(door.recover().is_none());
            assert_eq!(observed.take_calls(), []);
        });
    }
}

fn dismissal_of_a_handle_that_is_not_kept_calls_no_store<D: StoreDirectory>(
    directory: impl Fn() -> D,
) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        opened(&mut door);
        let kept = keep_refusal(&mut door);
        door.dismiss(kept.handle);
        answer(door.step(), Dismissed::Dismissed);
        add(&mut door, "waiting", "pending");
        let pending = door.writes().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].refused, None);
        assert_eq!(pending[0].handle.number, 2);
        let revision = door.revision();
        let head = door.head();
        observed.take_calls();
        for handle in [
            pending[0].handle,
            kept.handle,
            Handle {
                number: 3,
                ..kept.handle
            },
        ] {
            door.dismiss(handle);
            answer(door.step(), Dismissed::NotKept);
            assert_eq!(observed.take_calls(), []);
        }
        assert_eq!(door.writes(), Some(pending));
        assert_eq!((door.head(), door.revision()), (head, revision));
    });
}

fn dismissal_requires_an_open_and_live_door<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, observed) = launch(directory(), path, config);
        let handle = saved_write(1, None).handle;
        door.dismiss(handle);
        answer(door.step(), Dismissed::Unavailable(Availability::Opened));
        assert_eq!(observed.take_calls(), []);

        observed.lose_commit.set(Some(true));
        assert_eq!(
            turn(&mut door, 1, open()),
            CollectionReply::Opened(Err(OriginRefusal::Store(StoreWhy::ReopenStore)))
        );
        assert!(door.recover().is_none());
        assert_eq!(door.availability(), Availability::Ready);
        observed.take_calls();
        door.dismiss(handle);
        answer(door.step(), Dismissed::Unavailable(Availability::Opened));
        assert_eq!(observed.take_calls(), []);

        opened(&mut door);
        observed.take_calls();
        door.retire();
        door.dismiss(handle);
        answer(
            door.step(),
            Dismissed::Unavailable(Availability::Failed(
                Failure::Load(Error::Collection(
                    exact_collection_api::Refusal::LostAuthority,
                ))
                .into(),
            )),
        );
        assert!(door.step().is_none());
        assert_eq!(observed.take_calls(), []);
    });
}

fn dismissal_has_the_writers_calls_and_revision<D: StoreDirectory>(directory: impl Fn() -> D) {
    with_partition(|path, config| {
        let (mut door, door_store) = launch(directory(), path, config);
        let writer_store = Rc::new(Observed::default());
        let mut writer = Writer::launch(
            writer_store.directory(directory()),
            &path.with_file_name("writer"),
            config,
        )
        .unwrap();
        opened(&mut door);
        let mut run_writer = |work| {
            writer.post(Posted {
                capability: 1,
                work,
            });
            let Answer {
                capability, reply, ..
            } = writer.step().unwrap();
            assert_eq!(capability, 1);
            reply
        };
        assert!(matches!(
            run_writer(Work::Certify),
            Reply::Certified(Availability::Ready)
        ));
        let handle = saved_write(1, None).handle;
        add(&mut door, "long", TITLE);
        assert!(matches!(run_writer(Work::Write {
            intent: Intent::Add { key: b"long".to_vec(), title: TITLE.as_bytes().to_vec() },
            edits: vec![],
        }), Reply::Written(Written::Saved { handle: actual, .. }) if actual == handle));
        let reply = server().request(&door.request().unwrap());
        door.install(reply.clone());
        installed(door.step(), Installed::Installed);
        assert!(matches!(
            run_writer(Work::Install(reply)),
            Reply::Installed(Installed::Installed)
        ));
        door_store.take_calls();
        writer_store.take_calls();

        door.dismiss(handle);
        answer(door.step(), Dismissed::Dismissed);
        assert!(matches!(
            run_writer(Work::Dismiss {
                handle,
                edits: vec![]
            }),
            Reply::Dismissed(Dismissed::Dismissed)
        ));
        let calls = writer_store.take_calls();
        assert_eq!(door_store.take_calls(), calls);
        assert_eq!(calls, ATTEMPT);
        assert_eq!(door.revision(), writer.revision());
        assert_eq!(door.writes(), writer.writes());
        assert_eq!(door.writes(), Some(vec![]));
    });
}

mod cases {
    use super::*;

    directory_cases![
        dismiss_frees_a_place_and_survives_relaunch,
        a_full_partition_can_edit_after_one_dismissal,
        dismissal_queues_in_order_and_blocks_reads_while_active,
        dismissal_returns_busy_after_the_retry_and_can_be_posted_again,
        held_dismissal_waits_for_both_possible_recovery_answers,
        held_dismissal_gets_one_unsettled_answer_at_retirement,
        active_dismissal_distinguishes_writer_and_host_retirement,
        dismissal_of_a_handle_that_is_not_kept_calls_no_store,
        dismissal_requires_an_open_and_live_door,
        dismissal_has_the_writers_calls_and_revision,
    ];
}
