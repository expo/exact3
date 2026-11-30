use super::*;

#[test]
fn review_replay_failure() {
    for first in [Fate::AppliedLost, Fate::NotAppliedLost] {
        let port = DrivenPort::default();
        let mut host = open(&port);
        let edits = ordered_edits(17);
        let mut steps =
            VecDeque::from([EditStep::Edit(first), EditStep::Load(Reopening::Succeeds)]);
        if first == Fate::AppliedLost {
            steps.push_back(EditStep::Certify(Fate::Returned));
        }
        steps.extend([
            EditStep::Edit(Fate::Failed),
            EditStep::Load(Reopening::Succeeds),
            EditStep::Edit(Fate::Returned),
        ]);
        port.0.borrow_mut().edit_trace = Some(EditTrace {
            steps,
            edits: edits.clone(),
        });
        assert_eq!(host.edit(&edits), Edited::Unsettled);
        assert_eq!(host.availability(), Availability::Unsettled);
        assert_eq!(host.failure(), Some(&COMMIT_FAILURE));
        assert!(host.settled().is_none());
        assert_eq!(
            port.contents().device_only.get(b"draft".as_slice()),
            (first == Fate::AppliedLost).then_some(&vec![17])
        );
        assert_eq!(host.recover(), Availability::Ready);
        assert_eq!(host.settled(), Some(&Settlement::Edit(Edited::Edited)));
        assert_eq!(port.contents().device_only, fold_edits(Rows::new(), &edits));
        assert!(port
            .0
            .borrow()
            .edit_trace
            .as_ref()
            .unwrap()
            .steps
            .is_empty());
    }
}

#[test]
fn review_replay_yield() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    let edits = ordered_edits(7);
    let (loads, commits) = port.counts();
    let mut steps = VecDeque::from([EditStep::Edit(Fate::NotAppliedLost)]);
    for _ in 0..3 {
        steps.extend([
            EditStep::Load(Reopening::Succeeds),
            EditStep::Edit(Fate::NotAppliedLost),
        ]);
    }
    steps.extend([
        EditStep::Load(Reopening::Succeeds),
        EditStep::Edit(Fate::Returned),
    ]);
    port.0.borrow_mut().edit_trace = Some(EditTrace {
        steps,
        edits: edits.clone(),
    });
    assert_eq!(host.edit(&edits), Edited::Unsettled);
    assert_eq!(port.counts(), (loads + 1, commits + 2));
    for round in 2..=3 {
        assert_eq!(host.recover(), Availability::Unsettled);
        assert_eq!(port.counts(), (loads + round, commits + round + 1));
        assert!(host.settled().is_none());
    }
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(port.counts(), (loads + 4, commits + 5));
    assert_eq!(host.settled(), Some(&Settlement::Edit(Edited::Edited)));
    assert_eq!(port.contents().device_only, fold_edits(Rows::new(), &edits));
}

struct OneSlot(DrivenPort, Rc<std::cell::Cell<bool>>);

impl Port for OneSlot {
    type Error = StoreFailure;

    fn load(&mut self) -> Result<(Stored, bool), StoreFailure> {
        self.0.load()
    }

    fn commit(&mut self, batch: &Batch) -> Commit<StoreFailure> {
        if !batch.device_only.is_empty()
            && !self.1.get()
            && !self.0.contents().device_only.is_empty()
        {
            return Commit::Refused;
        }
        self.0.commit(batch)
    }
}

#[test]
fn review_replay_capacity_refusal() {
    let port = DrivenPort::default();
    let has_space = Rc::new(std::cell::Cell::new(false));
    let mut host = Session::<ReferenceClient, _>::open(
        OneSlot(port.clone(), has_space.clone()),
        INCARNATION,
        INSTALLATION,
        LIMITS,
    );
    assert_eq!(host.certify(), Availability::Ready);
    port.choose(Fate::AppliedLost, Reopening::Succeeds);
    assert_eq!(host.edit(&[draft(21)]), Edited::Unsettled);
    assert_eq!(host.availability(), Availability::Unsettled);
    assert_eq!(host.failure(), Some(&Failure::Commit(CallError::TooLarge)));
    assert!(host.settled().is_none());
    assert!(port.0.borrow().model.durable());
    assert_eq!(
        port.contents().device_only.get(b"draft".as_slice()),
        Some(&vec![21])
    );
    let blocked = port.counts();
    assert_eq!(
        host.write(&add(), &[]),
        Written::Unavailable(Availability::Unsettled)
    );
    assert_eq!(port.counts(), blocked);
    assert_eq!(host.recover(), Availability::Unsettled);
    assert_eq!(host.failure(), Some(&Failure::Commit(CallError::TooLarge)));
    assert_eq!(host.settled(), None);
    has_space.set(true);
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(host.settled(), Some(&Settlement::Edit(Edited::Edited)));
    assert_eq!(
        port.contents().device_only,
        fold_edits(Rows::new(), &[draft(21)])
    );
}

#[test]
fn review_first_view_and_failure_codes() {
    let port = DrivenPort::default();
    let mut writer = open(&port);
    port.choose(Fate::AppliedLost, Reopening::LoadFails);
    assert_eq!(writer.write(&add(), &[]), Written::Unsettled { number: 1 });
    drop(writer);
    let key = wire::note_key(&INSTALLATION, 1);
    let expected = vec![exact_sync_api::ViewRow {
        key,
        row: wire::encode_row(b"first", b""),
        pending: true,
    }];

    let (loads, commits) = port.counts();
    port.choose(Fate::Returned, Reopening::CertResultLost);
    let mut host = Host::open(port.clone(), INCARNATION, INSTALLATION, LIMITS);
    assert_eq!(port.counts(), (loads + 1, commits));
    assert_eq!(host.availability(), Availability::Opened);
    assert_eq!(host.window(), Some(expected.clone()));
    assert_eq!(host.poll(handle(1)), Some(Err(CallError::Uncertified)));
    assert_eq!(
        host.write(&add(), &[]),
        Written::Unavailable(Availability::Opened)
    );
    assert_eq!(
        host.edit(&[draft(1)]),
        Edited::Unavailable(Availability::Opened)
    );
    assert_eq!(
        host.dismiss(handle(1), &[]),
        Dismissed::Unavailable(Availability::Opened)
    );
    assert_eq!(
        host.install(&[]),
        Installed::Unavailable(Availability::Opened)
    );
    assert_eq!(host.request(), None);
    assert_eq!(port.counts(), (loads + 1, commits));

    let revision = host.revision();
    assert_eq!(host.certify(), failed_opening(Reopening::CertResultLost));
    assert!(host.revision() > revision);
    assert_eq!(port.counts(), (loads + 1, commits + 1));
    assert_eq!(host.window(), None);
    port.choose(Fate::Returned, Reopening::LoadFails);
    assert_eq!(host.recover(), failed_opening(Reopening::LoadFails));
    assert_eq!(host.recover(), Availability::Ready);
    assert_eq!(host.window(), Some(expected));
    drop(host);
    let wrong = Host::open(port, INCARNATION + 1, INSTALLATION, LIMITS);
    assert_eq!(
        wrong.availability(),
        Availability::Failed(Failure::WrongPeer.into())
    );
}

fn handoff(port: &DrivenPort, drive: impl FnOnce(&mut Host, &DrivenPort)) {
    port.0.borrow_mut().model.handoff(|model| {
        let next = DrivenPort::fork(&model);
        let mut host = open(&next);
        drive(&mut host, &next);
        drop(host);
        let image = next.0.borrow().model.clone();
        image
    });
}

fn assert_superseded(host: &mut Host, port: &DrivenPort) {
    let (loads, commits) = port.counts();
    for additional_load in 1..=2 {
        assert_eq!(host.recover(), Availability::Unsettled);
        assert_eq!(
            host.failure(),
            Some(&Failure::Load(StoreFailure::Superseded))
        );
        assert_eq!(host.settled(), None);
        assert_eq!(host.window(), None);
        assert_eq!(host.request(), None);
        assert_eq!(
            host.write(&add(), &[]),
            Written::Unavailable(Availability::Unsettled)
        );
        assert_eq!(port.counts(), (loads + additional_load, commits));
    }
}

#[test]
fn review_same_store_handoff_write() {
    let port = DrivenPort::default();
    let mut first = open(&port);
    port.choose(Fate::NotAppliedLost, Reopening::LoadFails);
    assert_eq!(
        first.write(&add(), &[draft(1)]),
        Written::Unsettled { number: 1 }
    );
    let key = wire::note_key(&INSTALLATION, 1);
    handoff(&port, |second, _| {
        let intent = Intent::Add {
            key: key.clone(),
            title: b"another".to_vec(),
        };
        assert_eq!(
            second.write(&intent, &[draft(2)]),
            Written::Saved {
                handle: handle(1),
                key: Some(key.clone()),
            }
        );
    });
    let before = port.contents();
    assert_eq!(
        before.stored.pending[&1],
        wire::encode_op(0, &key, Some(b"another")).unwrap()
    );
    assert_eq!(before.device_only, fold_edits(Rows::new(), &[draft(2)]));
    let status = first.recover();
    assert_eq!(
        first.settled(),
        None,
        "the first write must not get credit for the second"
    );
    assert_eq!(status, Availability::Unsettled);
    assert_superseded(&mut first, &port);
    assert_eq!(port.contents(), before);
}

#[test]
fn review_same_store_handoff_dismiss() {
    let (model, _) = matrix_fixture();
    let port = DrivenPort::fork(&model);
    let mut first = open(&port);
    port.choose(Fate::NotAppliedLost, Reopening::LoadFails);
    assert_eq!(first.dismiss(handle(1), &[draft(1)]), Dismissed::Unsettled);
    let mut expected = port.contents();
    expected.stored.kept.remove(&1).unwrap();
    expected.device_only = fold_edits(expected.device_only, &[draft(2)]);
    handoff(&port, |second, _| {
        assert_eq!(second.dismiss(handle(1), &[draft(2)]), Dismissed::Dismissed);
    });
    let status = first.recover();
    assert_eq!(
        first.settled(),
        None,
        "the first dismissal must not get credit for the second"
    );
    assert_eq!(status, Availability::Unsettled);
    assert_superseded(&mut first, &port);
    assert_eq!(port.contents(), expected);
}

#[test]
fn review_same_store_handoff_edit() {
    let port = DrivenPort::default();
    let mut first = open(&port);
    port.choose(Fate::AppliedLost, Reopening::LoadFails);
    assert_eq!(first.edit(&[draft(1)]), Edited::Unsettled);
    handoff(&port, |second, port| {
        assert_eq!(
            port.contents().device_only,
            fold_edits(Rows::new(), &[draft(1)])
        );
        assert_eq!(second.edit(&[draft(2)]), Edited::Edited);
    });
    let status = first.recover();
    assert_eq!(
        port.contents().device_only,
        fold_edits(Rows::new(), &[draft(2)])
    );
    assert_eq!(first.settled(), None);
    assert_eq!(status, Availability::Unsettled);
    assert_superseded(&mut first, &port);
}

// M01: discard a pending number when the next recovery also fails.
#[test]
fn review_numbered_write_matrix() {
    for fate in [Fate::AppliedLost, Fate::NotAppliedLost] {
        let port = DrivenPort::default();
        let mut host = open(&port);
        let intent = add();
        let edits = two_edits(0);
        port.choose(fate, Reopening::LoadFails);
        assert_eq!(
            host.write(&intent, &edits),
            Written::Unsettled { number: 1 }
        );
        for fault in [
            Reopening::LoadFails,
            Reopening::CertResultLost,
            Reopening::LoadFails,
        ] {
            port.choose(Fate::Returned, fault);
            assert_eq!(
                host.recover(),
                Availability::Unsettled,
                "{fate:?} {fault:?}"
            );
            assert_eq!(host.failure(), Some(&reopening_failure(fault)));
            let counts = port.counts();
            assert_eq!(
                host.write(&intent, &[]),
                Written::Unavailable(Availability::Unsettled)
            );
            assert_eq!(host.settled(), None);
            assert_eq!(port.counts(), counts);
        }
        assert_eq!(host.recover(), Availability::Ready);
        let saved = fate == Fate::AppliedLost;
        let (key, bytes) = caller_operation(&intent);
        let expected = if saved {
            Written::Saved {
                handle: handle(1),
                key,
            }
        } else {
            Written::NotApplied
        };
        assert_eq!(host.settled(), Some(&Settlement::Write(expected)));
        let contents = port.contents();
        assert_eq!(contents.stored.last_saved(), u64::from(saved));
        assert_eq!(contents.stored.pending.get(&1), saved.then_some(&bytes));
        let edits = if saved { edits.as_slice() } else { &[] };
        assert_eq!(contents.device_only, fold_edits(Rows::new(), edits));
        let next = 1 + u64::from(saved);
        let next_key = wire::note_key(&INSTALLATION, next);
        assert_eq!(
            host.write(&add_at(INSTALLATION, next), &[]),
            Written::Saved {
                handle: handle(next),
                key: Some(next_key)
            }
        );
    }
}

// M02: report that an applied replacement or removal was absent.
#[test]
fn review_saved_replace_or_remove() {
    for kind in [WriteKind::Replace, WriteKind::Remove] {
        let port = DrivenPort::default();
        let mut host = open(&port);
        let intent = kind.intent(0);
        port.choose(Fate::AppliedLost, Reopening::Succeeds);
        let answer = host.write(&intent, &[]);
        assert_eq!(port.contents().stored.last_saved(), 1);
        assert_eq!(
            answer,
            Written::Saved {
                handle: handle(1),
                key: None
            }
        );
    }
}

// M03: submit just the first attached edit.
#[test]
fn review_attached_edits() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    let edits = two_edits(0);
    let expected = fold_edits(port.contents().device_only, &edits);
    assert!(matches!(host.write(&add(), &edits), Written::Saved { .. }));
    assert_eq!(port.contents().device_only, expected);
}

// M04: submit an empty replacement title.
#[test]
fn review_replacement_title() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    let intent = WriteKind::Replace.intent(0);
    let (_, expected) = caller_operation(&intent);
    assert_eq!(
        host.write(&intent, &[]),
        Written::Saved {
            handle: handle(1),
            key: None
        }
    );
    assert_eq!(port.contents().stored.pending[&1], expected);
}

// M05: dismiss a foreign handle using its number alone.
#[test]
fn review_foreign_dismiss() {
    let (model, _) = matrix_fixture();
    let port = DrivenPort::fork(&model);
    let mut host = open(&port);
    check_foreign_dismiss(&mut host, &port, 0);
    let edits = two_edits(0);
    let mut expected = port.contents();
    expected.stored.kept.remove(&1).unwrap();
    expected.device_only = fold_edits(expected.device_only, &edits);
    assert_eq!(host.dismiss(handle(1), &edits), Dismissed::Dismissed);
    assert_eq!(port.contents(), expected);
}

// M06: report a local unsaved number as settled.
#[test]
fn review_unsaved_poll() {
    let port = DrivenPort::default();
    let host = open(&port);
    for n in [0, 1] {
        assert_eq!(host.poll(handle(n)), Some(Ok(Poll::NotSaved)));
    }
}

fn carried_reply() -> (DrivenPort, Host, Vec<u8>, Response) {
    let port = DrivenPort::default();
    let mut host = open(&port);
    assert!(matches!(host.write(&add(), &[]), Written::Saved { .. }));
    let reply = server().request(&host.request().unwrap());
    let Reply::Response(response) = wire::decode_reply(&reply, LIMITS.rows, LIMITS.kept) else {
        panic!("the reference server must answer with a readable response");
    };
    (port, host, reply, response)
}

// M07: suppress a previously carried reply after an exchange stop.
#[test]
fn review_carried_after_stop() {
    for reason in [Stopped::WrongPeer, Stopped::CopiedStore] {
        let (port, mut host, reply, mut response) = carried_reply();
        match reason {
            Stopped::WrongPeer => assert_eq!(host.install(&[3, 2]), Installed::RefusedByServer(2)),
            Stopped::CopiedStore => {
                response.kind = wire::GAP;
                assert_eq!(
                    host.install(&wire::encode_response(&response)),
                    Installed::CopiedStore
                );
            }
            Stopped::No => unreachable!(),
        }
        assert_eq!(host.stopped(), reason);
        assert_eq!(host.request(), None);
        assert_eq!(host.install(&reply), Installed::Installed);
        let stored = port.contents().stored;
        assert_eq!(stored.position, response.position);
        assert_eq!(stored.frontier(), 1);
        assert_eq!(host.waiting(), Some(0));
        assert_eq!(host.request(), None);
    }
}

// M08: report a duplicate at a positive position as newly installed.
#[test]
fn review_duplicate_reply() {
    let (port, mut host, reply, response) = carried_reply();
    assert!(response.position > 0);
    assert_eq!(host.install(&reply), Installed::Installed);
    assert_eq!(port.contents().stored.position, response.position);
    let counts = port.counts();
    let revision = host.revision();
    assert_eq!(host.install(&reply), Installed::NothingNew);
    assert_eq!(port.counts(), counts);
    assert_eq!(host.revision(), revision);
}

// M09: omit a newer position when the rows and frontier are unchanged.
#[test]
fn review_position_only_refresh() {
    let port = DrivenPort::default();
    let mut host = open(&port);
    let mut peer = server();
    for operation in [
        wire::encode_op(0, b"short-lived", Some(b"visible")),
        wire::encode_op(2, b"short-lived", None),
    ] {
        assert_eq!(peer.other(&operation.unwrap()), [1]);
    }
    let packet = peer.request(&host.request().unwrap());
    let Reply::Response(answer) = wire::decode_reply(&packet, LIMITS.rows, LIMITS.kept) else {
        panic!("the reference server must answer with a readable response");
    };
    let mut expected = port.contents();
    assert_eq!(answer.position, 2);
    assert_eq!(answer.frontier, expected.stored.frontier());
    assert_eq!(
        rows_after(&expected.stored.confirmed, &answer),
        expected.stored.confirmed
    );
    expected.stored.position = answer.position;
    assert_eq!(host.install(&packet), Installed::Installed);
    assert_eq!(port.contents(), expected);
}
