#[path = "support/add_collisions.rs"]
mod add_collisions;
#[path = "support/packet_reader.rs"]
mod packet_reader;
mod support;

use exact_sync_api::{CallError, Limits, NotInstalled, NotKept, NotSaved, Poll, Write};

use support::{
    ClientOwner, INCARNATION, INSTALLATION, LIMITS, Memory, OTHER_INSTALLATION, Response, Store,
    add, add_with_key, append, chain, edit, handle, operation, remove, replace, request, row, view,
};

#[test]
fn certify_a_new_store_commits_its_installation_id_strictly() {
    let mut opened =
        ClientOwner::open(Memory::default(), INCARNATION, INSTALLATION, LIMITS).unwrap();
    assert_eq!(opened.poll(handle(0)), Err(CallError::Uncertified));
    assert!(opened.first_view().unwrap().is_empty());
    assert_eq!(opened.certify(), Ok(0));
    assert_eq!(opened.poll(handle(0)), Ok(Poll::NotSaved));
    assert_eq!(opened.certify(), Ok(0));

    let image = opened.into_port();
    assert_eq!(image.commits, 1);
    assert_eq!(image.last_strict, Some(true));
    assert_eq!(
        image.stored.head.as_ref().unwrap().installation,
        INSTALLATION
    );
    let mut reopened = ClientOwner::open(image, INCARNATION, OTHER_INSTALLATION, LIMITS).unwrap();
    assert_eq!(reopened.certify(), Ok(0));
    assert_eq!(reopened.into_port().commits, 1);
}

#[test]
fn reopening_before_the_first_commit_uses_the_new_installation_id() {
    let mut image = Memory::default();
    image.unknown = Some(false);
    let mut opened = ClientOwner::open(image, INCARNATION, INSTALLATION, LIMITS).unwrap();
    assert_eq!(
        opened.certify(),
        Err(CallError::Unknown {
            number: None,
            key: None,
        })
    );
    let image = opened.into_port();
    assert!(image.stored.head.is_none());

    let mut reopened = ClientOwner::open(image, INCARNATION, OTHER_INSTALLATION, LIMITS).unwrap();
    assert_eq!(reopened.poll(handle(0)), Err(CallError::Uncertified));
    assert!(reopened.first_view().unwrap().is_empty());
    assert_eq!(reopened.certify(), Ok(0));
    let image = reopened.into_port();
    assert_eq!(image.last_strict, Some(true));
    assert_eq!(
        image.stored.head.as_ref().unwrap().installation,
        OTHER_INSTALLATION
    );
    let mut persisted = ClientOwner::open(image, INCARNATION, INSTALLATION, LIMITS).unwrap();
    assert_eq!(persisted.certify(), Ok(0));
    assert_eq!(persisted.poll(handle(1)), Ok(Poll::NotThisStores));
}

#[test]
fn certify_an_existing_durable_image_commits_nothing() {
    let mut store = Store::new(LIMITS);
    let saved = store.save(add(b"saved"));
    let memory = store.image();
    let commits = memory.commits;
    let mut reopened = store.open(memory, true);
    assert_eq!(reopened.first_view(), store.owner.window());
    assert_eq!(reopened.certify(), Ok(saved.number));
    assert!(reopened.writes().is_ok());
    assert_eq!(reopened.poll(saved), Ok(Poll::Pending));
    assert_eq!(reopened.into_port().commits, commits);
}

#[test]
fn open_and_certify_resolve_an_unknown_action_from_the_image() {
    let store = Store::new(LIMITS);
    for applied in [false, true] {
        let mut image = store.image();
        image.unknown = Some(applied);
        let mut owner = store.open(image, true);
        assert_eq!(owner.certify(), Ok(0));
        assert_eq!(
            owner.act(&add(b"first"), &[edit(b"draft", Some(b"one"))]),
            Err(CallError::Unknown {
                number: Some(1),
                key: Some(b"note".to_vec()),
            })
        );
        assert_eq!(owner.window(), Err(CallError::LostAuthority));
        assert_eq!(owner.writes(), Err(CallError::LostAuthority));
        let image = owner.into_port();
        assert_eq!(
            image.device_only().get(b"draft".as_slice()).is_some(),
            applied
        );
        let expected = u64::from(applied);

        let durable = image.durable;
        let commits = image.commits;
        let mut reopened = store.open(image, durable);
        let first_view = reopened.first_view().unwrap();
        assert_eq!(first_view.len(), usize::from(applied));
        assert_eq!(reopened.certify(), Ok(expected));
        assert_eq!(reopened.window(), Ok(first_view));
        assert_eq!(
            reopened.poll(handle(1)),
            Ok(if applied {
                Poll::Pending
            } else {
                Poll::NotSaved
            })
        );
        assert_eq!(reopened.certify(), Ok(expected));
        assert_eq!(
            reopened.into_port().commits,
            commits + usize::from(!durable)
        );
    }
}

#[test]
fn uncertified_calls_leave_the_port_as_opened() {
    let mut owner =
        ClientOwner::open(Memory::default(), INCARNATION, INSTALLATION, LIMITS).unwrap();
    let edits = [edit(b"draft", Some(b"x"))];
    assert_eq!(owner.first_view(), Ok(vec![]));
    assert_eq!(owner.install(&[]), Err(CallError::Uncertified));
    assert_eq!(
        owner.act(&add(b"title"), &edits),
        Err(CallError::Uncertified)
    );
    assert_eq!(
        owner.dismiss(handle(1), &edits),
        Err(CallError::Uncertified)
    );
    assert_eq!(owner.poll(handle(1)), Err(CallError::Uncertified));
    assert_eq!(owner.writes(), Err(CallError::Uncertified));
    assert_eq!(owner.window(), Err(CallError::Uncertified));
    assert_eq!(owner.request(), Err(CallError::Uncertified));
    assert_eq!(owner.edit(&edits), Err(CallError::Uncertified));
    assert_eq!(owner.into_port().commits, 0);
}

#[test]
fn add_saves_and_returns_the_key_given() {
    for key in [b"a1".as_slice(), b"0123456789abcdef0123456789abcdef"] {
        let mut store = Store::new(LIMITS);
        let op = operation(0, key, Some(b"title"));
        assert_eq!(
            store.owner.act(&add_with_key(key, b"title"), &[]),
            Ok((handle(1), Some(key.to_vec())))
        );
        assert_eq!(
            store.owner.request().unwrap(),
            request(0, 0, 1, chain(&[&op]), &[&op])
        );
        store.install(
            &Response {
                images: &[(key, Some((b"title", b"")))],
                outcomes: &[(1, None)],
                ..Response::at(1, &[&op])
            }
            .packet(),
            false,
        );
        assert_eq!(
            store.image().confirmed(),
            &[(key.to_vec(), row(b"title", b""))].into()
        );
    }
}

#[test]
fn add_preserves_every_key_byte_for_later_writes() {
    let key = b"A\0\xc3\xa9Z";
    let mut store = Store::new(LIMITS);
    let op = operation(0, key, Some(b"first"));
    assert_eq!(
        store.owner.act(&add_with_key(key, b"first"), &[]),
        Ok((handle(1), Some(key.to_vec())))
    );
    assert_eq!(store.image().stored.pending[&1], op, "saved operation");
    assert_eq!(
        store.owner.request().unwrap(),
        request(0, 0, 1, chain(&[&op]), &[&op])
    );
    assert_eq!(
        store.owner.window().unwrap(),
        [view(key, b"first", b"", true)]
    );

    store.save(replace(key, b"second"));
    assert_eq!(
        store.owner.window().unwrap(),
        [view(key, b"second", b"", true)]
    );
    store.save(remove(key));
    assert!(store.owner.window().unwrap().is_empty());
}

#[test]
fn add_and_replace_refuse_the_same_unwritable_keys() {
    let mut store = Store::new(LIMITS);
    let before = store.image();
    for key in [b"".as_slice(), &[b'k'; 129], &[0xff]] {
        for intent in [add_with_key(key, b"title"), replace(key, b"title")] {
            assert_eq!(
                store.owner.act(&intent, &[edit(b"draft", Some(b"text"))]),
                Err(CallError::Refused(NotSaved::NotAnOperation))
            );
        }
    }
    let after = store.image();
    assert_eq!(after.commits, before.commits);
    assert_eq!(after.stored, before.stored);
    assert_eq!(after.device_only(), before.device_only());
}

#[test]
fn act_checks_the_codec_and_joint_capacity() {
    let mut store = Store::new(Limits {
        pending: 2,
        ..LIMITS
    });
    let invalid = [
        add(&[0xff]),
        add(&[b't'; 4097]),
        replace(b"", b"valid"),
        replace(b"x", &[0xff]),
        remove(&[0xff]),
        remove(&[b'x'; 129]),
        append(b"x", &[b'a'; 4097]),
    ];
    let edits = [
        edit(b"", Some(&[0xff])),
        edit(b"same", Some(b"last")),
        edit(b"absent", None),
    ];
    for intent in &invalid {
        assert_eq!(
            store.owner.act(intent, &edits),
            Err(CallError::Refused(NotSaved::NotAnOperation))
        );
    }
    assert_eq!(store.owner.certify(), Ok(0));

    // LLP 1203.000 §5.3 allows the codec to write this; the rule refuses it.
    let long = vec![b'x'; 4096];
    let step = store.owner.act(&add(&long), &edits);
    assert_eq!(store.applied(step, true).0, handle(1));
    assert!(store.owner.window().unwrap().is_empty());
    assert_eq!(store.image().device_only().len(), 2);
    assert_eq!(store.image().device_only()[b"".as_slice()], [0xff]);
    assert_eq!(store.image().device_only()[b"same".as_slice()], b"last");

    let longest = operation(3, &[b'k'; 128], Some(&long));
    assert_eq!(longest.len(), 4229);
    assert_eq!(store.save(append(&[b'k'; 128], &long)), handle(2));
    assert_eq!(store.writes()[1].operation, longest);
    assert_eq!(
        store.owner.act(&add(b"full"), &edits),
        Err(CallError::Refused(NotSaved::Full))
    );
    let first = store.writes()[0].operation.clone();
    store.install(
        &Response {
            outcomes: &[(1, Some(1))],
            ..Response::at(1, &[&first])
        }
        .packet(),
        true,
    );
    assert_eq!(
        store.owner.act(&add(b"joint limit"), &[]),
        Err(CallError::Refused(NotSaved::Full))
    );

    let step = store.owner.dismiss(handle(1), &[edit(b"", None)]);
    store.applied(step, true);
    assert!(!store.image().device_only().contains_key(b"".as_slice()));
    assert_eq!(store.save(add(b"space again")), handle(3));
}

#[test]
fn codec_failure_takes_precedence_when_the_log_is_full() {
    let mut store = Store::new(Limits {
        pending: 1,
        ..LIMITS
    });
    let saved = store.save(remove(b"absent"));
    let edits = [edit(b"draft", Some(b"untouched"))];
    assert_eq!(
        store.owner.act(&add(b"encodable"), &edits),
        Err(CallError::Refused(NotSaved::Full))
    );
    for invalid in [add(&[0xff]), append(&[b'k'; 128], &[b'x'; 4097])] {
        assert_eq!(
            store.owner.act(&invalid, &edits),
            Err(CallError::Refused(NotSaved::NotAnOperation))
        );
    }
    assert_eq!(store.image().last_saved(), saved.number);
    assert!(store.image().device_only().is_empty());
}

#[test]
fn two_edits_of_one_key_apply_in_order_in_act_and_dismiss() {
    let mut store = Store::new(LIMITS);
    let key = b"draft";
    let intent = replace(b"missing", b"title");
    let op = operation(1, b"missing", Some(b"title"));
    let step = store.owner.act(
        &intent,
        &[edit(key, Some(b"first")), edit(key, Some(b"last"))],
    );
    assert_eq!(store.applied(step, true).0, handle(1));
    assert_eq!(store.image().device_only()[key.as_slice()], b"last");

    store.install(
        &Response {
            outcomes: &[(1, Some(4))],
            ..Response::at(1, &[&op])
        }
        .packet(),
        true,
    );
    let step = store.owner.dismiss(
        handle(1),
        &[edit(key, Some(b"before deletion")), edit(key, None)],
    );
    store.applied(step, true);
    assert!(!store.image().device_only().contains_key(key.as_slice()));
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Settled));
}

#[test]
fn dismiss_answers_not_kept_for_generated_unkept_numbers() {
    let mut store = Store::new(LIMITS);
    for _ in 0..5 {
        store.save(remove(b"absent"));
    }
    let op = operation(2, b"absent", None);
    store.install(
        &Response {
            outcomes: &[(1, Some(4)), (2, None)],
            ..Response::at(2, &[&op, &op])
        }
        .packet(),
        true,
    );
    store.install(
        &Response {
            base: 2,
            acknowledged: 2,
            outcomes: &[(3, Some(2)), (4, None)],
            ..Response::at(4, &[&op, &op, &op, &op])
        }
        .packet(),
        true,
    );

    let before = store.image();
    assert_eq!(
        before.stored.kept.keys().copied().collect::<Vec<_>>(),
        [1, 3]
    );
    let last = before.last_saved();
    let boundaries = [
        0,
        1,
        last - 1,
        last,
        last + 1,
        u64::MAX - 2,
        u64::MAX - 1,
        u64::MAX,
    ];
    let mut seed = 0x52ca_9b43_430f_62e1_u64;
    let generated = (0..10_240).map(|i| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // Sample both the saved range and the full handle space.
        if i % 64 == 0 { seed % (last + 2) } else { seed }
    });
    let edits = [edit(b"decision", Some(b"closed"))];
    for number in boundaries.into_iter().chain(generated) {
        let mut owner = store.owner.fork();
        let answer = owner.dismiss(handle(number), &edits);
        let after = owner.into_port();
        if before.stored.kept.contains_key(&number) {
            assert_eq!(answer, Ok(()), "dismiss {number}");
            assert_eq!(after.commits, before.commits + 1, "dismiss {number}");
            assert!(!after.stored.kept.contains_key(&number), "dismiss {number}");
        } else {
            assert_eq!(answer, Err(CallError::Refused(NotKept)), "dismiss {number}");
            assert_eq!(after.commits, before.commits, "dismiss {number}");
            assert_eq!(after.stored, before.stored, "dismiss {number}");
            assert_eq!(
                after.device_only(),
                before.device_only(),
                "dismiss {number}"
            );
        }
    }
}

#[test]
fn poll_and_writes_cover_the_full_state_and_dismissal() {
    let mut store = Store::new(LIMITS);
    let foreign = |number| exact_sync_api::Handle {
        installation: OTHER_INSTALLATION,
        number,
    };
    assert_eq!(store.owner.poll(foreign(0)), Ok(Poll::NotThisStores));
    assert_eq!(store.owner.poll(handle(0)), Ok(Poll::NotSaved));
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::NotSaved));
    assert!(store.writes().is_empty());

    let first = [0xff, 0x00];
    let second = operation(2, b"absent", None);
    let third = operation(3, b"absent", Some(b"text"));
    assert_eq!(store.seed_pending(first.to_vec()), handle(1));
    assert_eq!(store.save(remove(b"absent")), handle(2));
    assert_eq!(store.save(append(b"absent", b"text")), handle(3));
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Pending));
    assert_eq!(store.owner.poll(handle(3)), Ok(Poll::Pending));
    assert_eq!(store.owner.poll(handle(u64::MAX)), Ok(Poll::NotSaved));
    assert_eq!(
        store.owner.dismiss(handle(1), &[]),
        Err(CallError::Refused(NotKept))
    );

    store.install(
        &Response {
            outcomes: &[(1, Some(4)), (2, None)],
            ..Response::at(2, &[&first, &second])
        }
        .packet(),
        true,
    );
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Refused(4)));
    assert_eq!(store.owner.poll(handle(2)), Ok(Poll::Settled));
    assert_eq!(store.owner.poll(handle(3)), Ok(Poll::Pending));
    assert_eq!(store.owner.poll(foreign(1)), Ok(Poll::NotThisStores));
    assert_eq!(
        store.writes(),
        [
            Write {
                handle: handle(1),
                refused: Some(4),
                operation: first.to_vec()
            },
            Write {
                handle: handle(3),
                refused: None,
                operation: third.clone()
            },
        ]
    );

    let before = store.image();
    let edits = [edit(b"decision", Some(b"closed"))];
    for target in [
        foreign(1),
        handle(0),
        handle(2),
        handle(3),
        handle(u64::MAX),
    ] {
        assert_eq!(
            store.owner.dismiss(target, &edits),
            Err(CallError::Refused(NotKept))
        );
    }
    assert!(store.image().device_only().is_empty());

    let step = store.owner.dismiss(handle(1), &edits);
    store.applied(step, true);
    let after = store.image();
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Settled));
    assert_eq!(
        store.writes(),
        [Write {
            handle: handle(3),
            refused: None,
            operation: third
        }]
    );
    assert_eq!(
        store.owner.dismiss(handle(1), &edits),
        Err(CallError::Refused(NotKept))
    );

    let mut reopened = store.open(before.clone(), true);
    assert_eq!(reopened.certify(), Ok(3));
    assert_eq!(reopened.poll(handle(1)), Ok(Poll::Refused(4)));
    assert!(before.device_only().is_empty());

    store.owner = store.open(after, false);
    let certified = store.owner.certify();
    store.applied(certified, true);
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Settled));
    assert_eq!(
        store.image().device_only()[b"decision".as_slice()],
        b"closed"
    );
}

#[test]
fn unknown_refusal_retires_the_run_and_can_be_dismissed() {
    let mut store = Store::new(LIMITS);
    let first = store.save(replace(b"absent", b"reserved"));
    let saved = store.owner.act(&add(b"kept title"), &[]);
    let (second, key) = store.applied(saved, true);
    let key = key.unwrap();
    let before = store.image();
    let first_op = before.stored.pending[&first.number].as_slice();
    let second_op = before.stored.pending[&second.number].as_slice();
    let reply = Response {
        outcomes: &[(first.number, Some(9)), (second.number, None)],
        images: &[(&key, Some((b"kept title", b"")))],
        ..Response::at(2, &[first_op, second_op])
    }
    .packet();

    let answer = store.owner.install(&reply);
    assert_eq!((answer, store.image().stored.pending.len()), (Ok(()), 0));
    let after = store.image();
    assert_eq!(after.commits, before.commits + 1);
    assert_eq!(after.last_strict, Some(true));
    assert_eq!(store.owner.poll(first), Ok(Poll::Refused(9)));
    assert_eq!(store.owner.poll(second), Ok(Poll::Settled));
    assert_eq!(
        store.writes(),
        [Write {
            handle: first,
            refused: Some(9),
            operation: first_op.to_vec()
        }]
    );
    assert_eq!(
        store.owner.window().unwrap(),
        [view(&key, b"kept title", b"", false)]
    );
    assert_eq!(store.owner.dismiss(first, &[]), Ok(()));
    assert!(store.writes().is_empty());
}

#[test]
fn every_outcome_reason_byte_is_kept() {
    use exact_sync_client::notes::{UNKNOWN_REASON_CODE, is_known_reason};

    assert_eq!(UNKNOWN_REASON_CODE, "unknown");
    let op = operation(2, b"a", None);
    for reason in u8::MIN..=u8::MAX {
        assert_eq!(
            is_known_reason(reason),
            [1, 2, 3, 4, 6, 7].contains(&reason)
        );
        let mut store = Store::new(LIMITS);
        let handle = store.save(remove(b"a"));
        let reply = Response {
            outcomes: &[(handle.number, Some(reason))],
            ..Response::at(1, &[&op])
        }
        .packet();
        assert_eq!(store.owner.install(&reply), Ok(()), "reason {reason}");
        assert_eq!(store.owner.poll(handle), Ok(Poll::Refused(reason)));
        assert_eq!(store.image().stored.kept[&handle.number].reason, reason);
        assert_eq!(store.writes()[0].refused, Some(reason));
    }
}

#[test]
fn fold_uses_pending_number_order_and_marks_only_byte_differences() {
    let mut store = Store::new(Limits {
        kept: 20,
        pending: 20,
        ..LIMITS
    });
    store.install(
        &Response {
            images: &[
                (b"a", Some((b"original", b"body"))),
                (b"z", Some((b"keep", b""))),
            ],
            ..Response::at(2, &[])
        }
        .packet(),
        false,
    );
    let unchanged = [
        view(b"a", b"original", b"body", false),
        view(b"z", b"keep", b"", false),
    ];

    store.save(replace(b"a", b"original"));
    assert_eq!(store.owner.window().unwrap(), unchanged);

    store.seed_pending(operation(0, b"a", Some(b"duplicate")));
    store.save(add(b"full"));
    store.save(replace(b"a", &[b't'; 65]));
    store.save(append(b"a", &[b'b'; 253]));
    store.save(append(b"a", b""));
    store.save(remove(b"missing"));
    store.save(append(b"missing", b"text"));
    store.seed_pending(vec![2, 0, 1, b'a', 0]);
    assert_eq!(store.owner.window().unwrap(), unchanged);
    assert!(store.writes().iter().all(|write| write.refused.is_none()));

    store.save(replace(b"a", b"change"));
    assert_eq!(
        store.owner.window().unwrap()[0],
        view(b"a", b"change", b"body", true)
    );
    store.save(replace(b"a", b"original"));
    assert_eq!(store.owner.window().unwrap(), unchanged);

    store.save(append(b"a", b"!"));
    assert_eq!(
        store.owner.window().unwrap()[0],
        view(b"a", b"original", b"body!", true)
    );
    let removal = store.save(remove(b"z"));
    assert_eq!(
        store.owner.window().unwrap(),
        [view(b"a", b"original", b"body!", true)]
    );
    assert_eq!(store.owner.poll(removal), Ok(Poll::Pending));
    assert_eq!(
        store.writes().last().unwrap().operation,
        operation(2, b"z", None)
    );

    let key = b"fresh";
    store.save(add_with_key(key, b"fresh"));
    assert_eq!(
        store.owner.window().unwrap()[1],
        view(key, b"fresh", b"", true)
    );
    store.save(append(key, b"text"));
    store.save(replace(key, "é".repeat(32).as_bytes()));
    let title = "é".repeat(32);
    assert_eq!(
        store.owner.window().unwrap()[1],
        view(key, title.as_bytes(), b"text", true)
    );
    store.save(append(key, &[b'x'; 252]));
    let mut body = b"text".to_vec();
    body.extend([b'x'; 252]);
    assert_eq!(
        store.owner.window().unwrap()[1],
        view(key, title.as_bytes(), &body, true)
    );
    store.save(append(key, b"x"));
    assert_eq!(
        store.owner.window().unwrap()[1],
        view(key, title.as_bytes(), &body, true)
    );
    assert_eq!(
        store.image().confirmed()[b"a".as_slice()],
        row(b"original", b"body")
    );
    assert_eq!(
        store.image().confirmed()[b"z".as_slice()],
        row(b"keep", b"")
    );
}

#[test]
fn fold_adds_a_key_removed_earlier_in_the_pending_run() {
    let key = b"k";
    for (title, pending) in [(b"B", true), (b"A", false)] {
        let mut store = Store::new(LIMITS);
        let first = operation(0, key, Some(b"A"));
        store.save(add_with_key(key, b"A"));
        store.install(
            &Response {
                images: &[(key, Some((b"A", b"")))],
                outcomes: &[(1, None)],
                ..Response::at(1, &[&first])
            }
            .packet(),
            false,
        );
        assert_eq!(store.owner.window().unwrap(), [view(key, b"A", b"", false)]);

        let removed = store.save(remove(key));
        // The unmarked confirmed row is gone from the view and has no mark.
        assert!(store.owner.window().unwrap().is_empty());
        assert_eq!(store.owner.poll(removed), Ok(Poll::Pending));
        let added = store.save(add_with_key(key, title));
        // The row returns marked only if its bytes differ from the confirmed row.
        assert_eq!(
            store.owner.window().unwrap(),
            [view(key, title, b"", pending)],
            "folded row after the add"
        );
        assert_eq!(store.owner.poll(added), Ok(Poll::Pending));

        let remove_op = operation(2, key, None);
        let add_op = operation(0, key, Some(title));
        let digest = chain(&[&first, &remove_op, &add_op]);
        assert_eq!(
            store.owner.request().unwrap(),
            request(1, 1, 2, digest, &[&remove_op, &add_op])
        );
        store.install(
            &Response {
                base: 1,
                acknowledged: 1,
                images: &[(key, Some((title, b"")))],
                outcomes: &[(2, None), (3, None)],
                ..Response::at(2, &[&first, &remove_op, &add_op])
            }
            .packet(),
            false,
        );
        // Both writes settled, so the row now matches the installed image.
        assert_eq!(
            store.owner.window().unwrap(),
            [view(key, title, b"", false)]
        );
        assert!(store.writes().is_empty());
    }
}

#[test]
fn install_uses_the_first_matching_row_of_the_table() {
    use NotInstalled::*;

    let mut store = Store::new(LIMITS);
    let op = operation(2, b"missing", None);
    for number in 1..=3 {
        assert_eq!(store.save(remove(b"missing")), handle(number));
    }
    store.install(
        &Response {
            outcomes: &[(1, None)],
            ..Response::at(3, &[&op])
        }
        .packet(),
        false,
    );
    assert_eq!(store.image().frontier(), 1);

    let advances = Response {
        outcomes: &[(2, None)],
        ..Response::at(4, &[&op, &op])
    };
    let rejects = |store: &mut Store, reply: Response<'_>, reason| {
        assert_eq!(
            store.owner.install(&reply.packet()),
            Err(CallError::Refused(reason))
        );
    };

    // Row 1, including wrong-peer as a refusal rather than a response.
    for reason in 1..=5 {
        assert_eq!(
            store.owner.install(&[3, reason]),
            Err(CallError::Refused(RefusedByServer(reason)))
        );
    }

    // Row 2 precedes a wrong incarnation, copied-store signals and old position.
    rejects(
        &mut store,
        Response {
            installation: OTHER_INSTALLATION,
            incarnation: 0,
            kind: 1,
            position: 0,
            ..advances
        },
        NotAReply,
    );
    rejects(
        &mut store,
        Response {
            kind: 5,
            ..advances
        },
        NotAReply,
    );

    // Row 3 precedes copied-store signals and old position.
    rejects(
        &mut store,
        Response {
            incarnation: 0,
            kind: 2,
            position: 0,
            ..advances
        },
        WrongPeer,
    );

    // Row 4 precedes the position and stale checks, even with a gap payload.
    rejects(
        &mut store,
        Response {
            kind: 1,
            position: 0,
            images: &[(b"gap-key", None)],
            ..advances
        },
        CopiedStore,
    );
    rejects(
        &mut store,
        Response {
            kind: 2,
            position: 0,
            ..advances
        },
        CopiedStore,
    );
    rejects(
        &mut store,
        Response {
            frontier: 4,
            position: 0,
            ..advances
        },
        CopiedStore,
    );
    rejects(
        &mut store,
        Response {
            acknowledged: 2,
            position: 0,
            ..advances
        },
        CopiedStore,
    );
    rejects(
        &mut store,
        Response {
            kind: 4,
            frontier: 2,
            acknowledged: 2,
            outcomes: &[],
            ..advances
        },
        CopiedStore,
    );

    // Row 5. The implemented row 4 check is against the client's frontier.
    for acknowledged in 0..=1 {
        rejects(
            &mut store,
            Response {
                kind: 4,
                acknowledged,
                outcomes: &[],
                ..advances
            },
            NothingNew,
        );
    }
    rejects(
        &mut store,
        Response {
            kind: 4,
            frontier: 0,
            acknowledged: 1,
            outcomes: &[],
            ..advances
        },
        NothingNew,
    );
    for position in [0, 3] {
        rejects(
            &mut store,
            Response {
                base: 99,
                position,
                chain: [0; 32],
                ..advances
            },
            NothingNew,
        );
    }

    // Row 6 also ignores outcomes outside the required interval.
    rejects(
        &mut store,
        Response {
            base: 4,
            ..advances
        },
        NotAReply,
    );
    rejects(&mut store, Response::at(4, &[]), NotAReply);
    rejects(
        &mut store,
        Response {
            chain: [0; 32],
            ..advances
        },
        NotAReply,
    );
    rejects(
        &mut store,
        Response {
            outcomes: &[],
            ..advances
        },
        NotAReply,
    );
    rejects(
        &mut store,
        Response {
            outcomes: &[(0, Some(4)), (1, None), (3, None)],
            ..advances
        },
        NotAReply,
    );

    assert_eq!(store.image().frontier(), 1);
    assert_eq!(store.image().position(), 3);
    assert_eq!(store.owner.poll(handle(2)), Ok(Poll::Pending));
    assert_eq!(store.owner.poll(handle(3)), Ok(Poll::Pending));

    // Row 7 may install an answer to an older base.
    store.install(&advances.packet(), false);
    assert_eq!(store.image().frontier(), 2);
    assert_eq!(store.image().position(), 4);
    assert_eq!(store.owner.poll(handle(2)), Ok(Poll::Settled));
    assert_eq!(store.owner.poll(handle(3)), Ok(Poll::Pending));
    assert_eq!(
        store.owner.install(&advances.packet()),
        Err(CallError::Refused(NothingNew))
    );
}

#[test]
fn repeated_refusals_do_not_set_strictness_or_undo_dismissal() {
    let mut store = Store::new(LIMITS);
    let op = operation(2, b"missing", None);
    let malformed = [0xfe];
    store.seed_pending(malformed.to_vec());
    store.save(remove(b"missing"));
    store.save(remove(b"missing"));

    store.install(
        &Response {
            outcomes: &[(1, Some(4))],
            ..Response::at(1, &[&malformed])
        }
        .packet(),
        true,
    );
    assert_eq!(
        store.owner.request().unwrap(),
        request(1, 1, 2, chain(&[&malformed, &op, &op]), &[&op, &op])
    );

    store.install(
        &Response {
            outcomes: &[(1, Some(4)), (2, None)],
            ..Response::at(2, &[&malformed, &op])
        }
        .packet(),
        false,
    );
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Refused(4)));
    assert_eq!(store.writes()[0].operation, malformed);
    assert_eq!(
        store.owner.request().unwrap(),
        request(2, 1, 3, chain(&[&malformed, &op, &op]), &[&op])
    );

    let before_dismiss = store.owner.dismiss(handle(1), &[]);
    store.applied(before_dismiss, true);
    assert_eq!(
        store.owner.request().unwrap(),
        request(2, 2, 3, chain(&[&malformed, &op, &op]), &[&op])
    );

    store.install(
        &Response {
            outcomes: &[(1, Some(4)), (2, None), (3, None)],
            ..Response::at(3, &[&malformed, &op, &op])
        }
        .packet(),
        false,
    );
    assert!(store.writes().is_empty());
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Settled));
    assert_eq!(
        store.owner.request().unwrap(),
        request(3, 2, 4, chain(&[&malformed, &op, &op]), &[])
    );

    let step = store.owner.act(&remove(b"missing"), &[]);
    store.applied(step, true);
    assert_eq!(
        store.owner.request().unwrap(),
        request(3, 3, 4, chain(&[&malformed, &op, &op, &op]), &[&op])
    );
}

#[test]
fn changes_reject_a_merge_over_rows_before_retiring_actions() {
    let mut store = Store::new(LIMITS);
    store.install(
        &Response {
            images: &[(b"b", Some((b"b", b""))), (b"c", Some((b"c", b"")))],
            ..Response::at(2, &[])
        }
        .packet(),
        false,
    );

    let operation = operation(2, b"missing", None);
    let saved = store.save(remove(b"missing"));
    let merge = Response {
        base: 2,
        images: &[(b"a", Some((b"a", b"new")))],
        outcomes: &[(saved.number, Some(2))],
        ..Response::at(4, &[&operation])
    };
    assert_eq!(
        store.owner.install(&merge.packet()),
        Err(CallError::Refused(NotInstalled::NotAReply))
    );
    assert_eq!(store.image().position(), 2);
    assert_eq!(store.image().frontier(), 0);
    assert_eq!(store.owner.poll(saved), Ok(Poll::Pending));
    assert_eq!(store.image().confirmed().len(), usize::from(LIMITS.rows));

    store.install(
        &Response {
            images: &[(b"a", Some((b"a", b"new"))), (b"b", None)],
            ..merge
        }
        .packet(),
        true,
    );
    assert_eq!(store.owner.poll(saved), Ok(Poll::Refused(2)));
    assert_eq!(
        store.owner.window().unwrap(),
        [
            view(b"a", b"a", b"new", false),
            view(b"c", b"c", b"", false)
        ]
    );
}

#[test]
fn whole_replaces_rows() {
    let mut store = Store::new(LIMITS);
    store.install(
        &Response {
            images: &[(b"a", Some((b"a", b""))), (b"c", Some((b"c", b"")))],
            ..Response::at(2, &[])
        }
        .packet(),
        false,
    );
    let snapshot = Response {
        kind: 3,
        base: 5,
        images: &[(b"d", Some((b"snapshot", b"")))],
        ..Response::at(5, &[])
    };
    store.install(&snapshot.packet(), false);
    assert_eq!(
        store.owner.window().unwrap(),
        [view(b"d", b"snapshot", b"", false)]
    );
    assert_eq!(store.image().confirmed().len(), 1);

    store.install(
        &Response {
            kind: 3,
            ..Response::at(6, &[])
        }
        .packet(),
        false,
    );
    assert!(store.owner.window().unwrap().is_empty());
    assert!(store.image().confirmed().is_empty());
}

#[test]
fn request_bytes_cover_empty_one_and_more_than_run_then_replay() {
    let mut store = Store::new(LIMITS);
    assert_eq!(
        store.owner.request().unwrap(),
        request(0, 0, 1, chain(&[]), &[])
    );

    let key = b"note-9bb208cc89aa1cd674591e7c5f275519";
    let first = operation(0, key, Some(b"first"));
    let second = operation(3, key, Some(b"body"));
    let third = operation(1, key, Some(b"last"));

    store.save(add_with_key(key, b"first"));
    assert_eq!(store.writes()[0].operation, first);
    assert_eq!(
        store.owner.request().unwrap(),
        request(0, 0, 1, chain(&[&first]), &[&first])
    );
    store.save(append(key, b"body"));
    store.save(replace(key, b"last"));
    let first_run = store.owner.request().unwrap();
    assert_eq!(
        first_run,
        request(0, 0, 1, chain(&[&first, &second]), &[&first, &second])
    );
    assert_eq!(store.owner.request().unwrap(), first_run);

    let before = store.image();
    let run_answer = Response {
        images: &[(key, Some((b"first", b"body")))],
        outcomes: &[(1, None), (2, None)],
        ..Response::at(2, &[&first, &second])
    };
    store.install(&run_answer.packet(), false);
    assert_eq!(
        store.owner.window().unwrap(),
        [view(key, b"last", b"body", true)]
    );
    assert_eq!(
        store.owner.request().unwrap(),
        request(2, 0, 3, chain(&[&first, &second, &third]), &[&third])
    );

    let after = store.image();
    store.owner = store.open(before, true);
    assert_eq!(store.owner.certify(), Ok(3));
    assert_eq!(store.owner.request().unwrap(), first_run);
    store.install(&run_answer.packet(), false);

    store.owner = store.open(after, false);
    assert_eq!(
        store.owner.first_view().unwrap(),
        [view(key, b"last", b"body", true)]
    );
    let certified = store.owner.certify();
    store.applied(certified, true);
    assert_eq!(
        store.owner.request().unwrap(),
        request(2, 2, 3, chain(&[&first, &second, &third]), &[&third])
    );

    store.install(
        &Response {
            base: 2,
            acknowledged: 2,
            images: &[(key, Some((b"last", b"body")))],
            outcomes: &[(3, None)],
            ..Response::at(3, &[&first, &second, &third])
        }
        .packet(),
        false,
    );
    assert!(store.writes().is_empty());
    assert_eq!(
        store.owner.window().unwrap(),
        [view(key, b"last", b"body", false)]
    );
    assert_eq!(
        store.owner.request().unwrap(),
        request(3, 2, 4, chain(&[&first, &second, &third]), &[])
    );
}

#[test]
fn request_sends_the_remaining_run_after_relaxed_installs() {
    let mut store = Store::new(Limits {
        run: 3,
        kept: 4,
        pending: 4,
        ..LIMITS
    });
    let op = operation(2, b"absent", None);
    for _ in 0..4 {
        store.save(remove(b"absent"));
    }
    assert_eq!(
        store.owner.request().unwrap(),
        request(0, 0, 1, chain(&[&op, &op, &op]), &[&op, &op, &op])
    );

    store.install(
        &Response {
            outcomes: &[(1, None)],
            ..Response::at(1, &[&op])
        }
        .packet(),
        false,
    );
    assert_eq!(
        store.owner.request().unwrap(),
        request(1, 0, 2, chain(&[&op, &op, &op, &op]), &[&op, &op, &op])
    );

    store.install(
        &Response {
            outcomes: &[(1, None), (2, None)],
            ..Response::at(2, &[&op, &op])
        }
        .packet(),
        false,
    );
    assert_eq!(
        store.owner.request().unwrap(),
        request(2, 0, 3, chain(&[&op, &op, &op, &op]), &[&op, &op])
    );
}

#[test]
fn one_hundred_thousand_fixed_seed_byte_strings_do_not_panic() {
    let mut store = Store::new(LIMITS);
    let op = operation(2, b"absent", None);
    store.save(remove(b"absent"));
    let valid = Response {
        outcomes: &[(1, None)],
        images: &[(b"a", Some((b"t", b"b")))],
        ..Response::at(2, &[&op])
    }
    .packet();

    let mut seed = 0x52ca9b43_u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    for _ in 0..100_000 {
        let length = next() % 512;
        let bytes: Vec<_> = (0..length).map(|_| next() as u8).collect();
        let _ = store.owner.fork().install(&bytes);
    }
    // Reach the nested fields often as well as testing uniform byte strings.
    let mut accepted = 0;
    for index in 0..valid.len() {
        for byte in 0..=255 {
            let mut mutated = valid.clone();
            mutated[index] = byte;
            accepted += usize::from(store.owner.fork().install(&mutated).is_ok());
        }
    }
    assert!(
        accepted >= valid.len(),
        "accepted {accepted} generated replies"
    );
    assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Pending));
}

#[test]
fn owner_port_work_depends_on_batch_edits() {
    // A public call loads no records after open. Each successful writing call
    // attempts one batch; that batch carries only that call's touched entries.
    fn check(
        owner: &ClientOwner,
        before: &Memory,
        commits: usize,
        effects: support::Effects,
    ) -> Result<(), String> {
        let after = owner.fork().into_port();
        let observed = after.commits - before.commits;
        if after.loads != before.loads || observed != commits {
            return Err(format!(
                "expected {commits} commits and no loads, saw {observed} commits and {} loads",
                after.loads - before.loads
            ));
        }
        if commits != 0 && after.effects != effects {
            return Err(format!("expected {effects:?}, saw {:?}", after.effects));
        }
        Ok(())
    }

    use support::Effects;
    let zero = Effects::default();
    for retained in [1usize, 8] {
        let limits = Limits {
            kept: 16,
            pending: 16,
            ..LIMITS
        };
        let mut store = Store::new(limits);
        let absent = operation(2, b"absent", None);
        for _ in 0..retained {
            store.save(remove(b"absent"));
        }
        let start = std::time::Instant::now();
        let before = store.image();
        assert_eq!(before.loads, 1);
        assert_eq!(store.owner.certify(), Ok(retained as u64));
        assert_eq!(store.owner.writes().unwrap().len(), retained);
        assert_eq!(store.owner.poll(handle(1)), Ok(Poll::Pending));
        assert!(store.owner.window().unwrap().is_empty());
        assert!(store.owner.first_view().unwrap().is_empty());
        let run = retained.min(usize::from(limits.run));
        let sent = vec![absent.as_slice(); run];
        assert_eq!(
            store.owner.request().unwrap(),
            request(0, 0, 1, chain(&sent), &sent)
        );
        check(&store.owner, &before, 0, zero).unwrap();

        let edits = [edit(b"draft", Some(b"one"))];
        assert_eq!(store.owner.edit(&edits), Ok(()));
        check(
            &store.owner,
            &before,
            1,
            Effects {
                device_only: 1,
                ..zero
            },
        )
        .unwrap();

        let before = store.image();
        let saved = store.owner.act(&remove(b"absent"), &edits).unwrap();
        assert_eq!(saved.0, handle(retained as u64 + 1));
        check(
            &store.owner,
            &before,
            1,
            Effects {
                head: 1,
                pending: 1,
                device_only: 1,
                ..zero
            },
        )
        .unwrap();
        let mut excess = store.owner.fork();
        assert_eq!(excess.edit(&edits), Ok(()));
        assert!(
            check(&excess, &before, 1, zero)
                .unwrap_err()
                .contains("saw 2 commits")
        );

        let before = store.image();
        let reply = Response {
            outcomes: &[(1, Some(2))],
            images: &[(b"row", Some((b"t", b"")))],
            ..Response::at(1, &[&absent])
        };
        assert_eq!(store.owner.install(&reply.packet()), Ok(()));
        check(
            &store.owner,
            &before,
            1,
            Effects {
                head: 1,
                position: 1,
                pending: 1,
                kept: 1,
                confirmed: 1,
                ..zero
            },
        )
        .unwrap();

        let before = store.image();
        assert_eq!(store.owner.dismiss(handle(1), &edits), Ok(()));
        check(
            &store.owner,
            &before,
            1,
            Effects {
                kept: 1,
                device_only: 1,
                ..zero
            },
        )
        .unwrap();

        let image = store.image();
        let mut reopened = store.open(image, false);
        let before = reopened.fork().into_port();
        assert_eq!(before.loads, 2);
        assert_eq!(reopened.certify(), Ok(retained as u64 + 1));
        check(&reopened, &before, 1, zero).unwrap();
        assert_eq!(reopened.edit(&[]), Ok(()));
        check(&reopened, &before, 1, zero).unwrap();
        println!(
            "retained pending {retained}, request operations {run}, elapsed {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn certification_and_install_report_too_large_without_changing_the_owner() {
    use exact_sync_api::{Batch, Commit, Owner, Port, Stored};
    use std::convert::Infallible;

    #[derive(Clone, Debug)]
    struct Bounded {
        memory: Memory,
        refuses: fn(&Batch) -> bool,
    }

    impl exact_sync_api::Fork for Bounded {
        fn fork(&self) -> Self {
            self.clone()
        }
    }

    impl Port for Bounded {
        type Error = Infallible;

        fn load(&mut self) -> Result<(Stored, bool), Self::Error> {
            self.memory.load()
        }

        fn commit(&mut self, batch: &Batch) -> Commit<Self::Error> {
            if (self.refuses)(batch) {
                Commit::Refused
            } else {
                self.memory.commit(batch)
            }
        }
    }

    let open = |port| {
        Owner::<exact_sync_client::ReferenceClient, _>::open(
            port,
            INCARNATION,
            INSTALLATION,
            LIMITS,
        )
        .unwrap()
    };
    let mut fresh = open(Bounded {
        memory: Memory::default(),
        refuses: |batch| batch.head.is_some(),
    });
    let before = fresh.identity();
    for _ in 0..2 {
        assert_eq!(fresh.certify(), Err(CallError::TooLarge));
        assert_eq!(fresh.identity(), before);
        assert_eq!(fresh.first_view().unwrap(), []);
    }
    assert_eq!(fresh.into_port().memory.commits, 0);

    let mut live = open(Bounded {
        memory: Store::new(LIMITS).image(),
        refuses: |batch| batch.position == Some((0, 1)),
    });
    assert_eq!(live.certify(), Ok(0));
    let before = live.identity();
    let reply = Response::at(1, &[]).packet();
    for _ in 0..2 {
        assert_eq!(live.install(&reply), Err(CallError::TooLarge));
        assert_eq!(live.identity(), before);
        assert_eq!(live.writes().unwrap(), []);
    }
    let before_port = live.fork().into_port().memory;
    assert_eq!(before_port.commits, 1);
    assert_eq!(before_port.stored.position, 0);
    assert_eq!(live.install(&Response::at(2, &[]).packet()), Ok(()));
    assert_eq!(live.into_port().memory.stored.position, 2);
}
