use super::*;
use crate::tests::Mutation;
use exact_collection::PagedCollection;
use exact_store_api::OpenDecision;
use std::{collections::BTreeMap, fs, path::PathBuf};

impl Backing for exact_store_memory::Directories {
    type Inner = exact_store_memory::Memory;
    const RECOVERS_AT_OPEN: bool = false;
    const LAST: Epoch = Epoch::MAX;

    fn directory(&self) -> &dyn StoreDirectory<Handle = Self::Inner> {
        self
    }
}

fn assert_recorded_epoch<B: Backing>(dir: &Dir<B>, path: &Path, epoch: Epoch) {
    assert_eq!(
        dir.backing.directory().open(path, 0).err(),
        Some(StoreRefusal::Superseded {
            requested: 0,
            recorded: epoch,
        }),
        "a definite launch refusal changed the directory epoch"
    );
}

fn files(path: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut snapshot = BTreeMap::new();
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            snapshot.extend(files(&path));
            snapshot.insert(path, None);
        } else {
            let bytes = fs::read(&path).unwrap();
            snapshot.insert(path, Some(bytes));
        }
    }
    snapshot
}

fn assert_unchanged(path: &Path, before: BTreeMap<PathBuf, Option<Vec<u8>>>) {
    assert!(files(path) == before, "directory names or bytes changed");
}

fn incompatible_launches_leave_paged_writer_current<B: Backing>(dir: Dir<B>) {
    let a = collection(KEY_ORDER);
    let b = Collection {
        id: collection_id(APP, "other").unwrap(),
        ..a
    };
    let fields = [
        Field { ..KEY.fields[0] },
        Field {
            apart: exact_collection_api::APART,
            ..KEY.fields[1]
        },
        Field { ..KEY.fields[2] },
    ];
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: &[a],
    };
    let foreign = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[b.id],
        }],
        collections: &[b],
    };
    let changed = Descriptor {
        collections: &[Collection {
            fields: &fields,
            ..collection(KEY_ORDER)
        }],
        ..schema
    };
    let (temp, path) = directory();
    let mut writer = launch(&dir, &path, &schema);
    let epoch = writer.epoch;
    dir.arm(Fault::FailAfterCommit);
    assert_eq!(
        writer.post_page(request(None, 1, false, rows(0..3, false))),
        Err(PageRefusal::Store(Refusal::HostFailure))
    );
    assert!(writer.pages.is_none());
    assert_eq!(writer.attempted_first, Some((1, 1)));
    let other = Partition {
        name: "other",
        ..partition(&foreign)
    };
    let before = files(temp.path());
    assert_eq!(
        Writer::<_, ()>::launch(dir.clone(), &path, other).err(),
        Some(Refused::SourceMigrationRequired(SOURCE))
    );
    assert_unchanged(temp.path(), before);
    assert_recorded_epoch(&dir, &path, epoch);
    for partition in [other, partition(&changed)] {
        let before = files(temp.path());
        assert_eq!(
            PagedWriter::launch(dir.clone(), &path, partition, MAX_BATCH_BYTES).err(),
            Some(Refused::MigrationRequired)
        );
        assert_unchanged(temp.path(), before);
        assert_recorded_epoch(&dir, &path, epoch);
    }
    let ack = writer
        .post_page(request(Some(1), 2, true, rows(3..5, false)))
        .unwrap();
    assert_eq!((ack.head.seq, ack.page, ack.final_page), (2, 2, true));
    assert_eq!(visible(&mut writer), rows(0..5, false));
    writer.close().unwrap();
    assert_recorded_epoch(&dir, &path, epoch);
}

#[test]
fn incompatible_paged_declaration_is_refused_before_claiming_the_epoch() {
    let a = collection(KEY_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let (temp, path) = directory();
    let dir = Dir::<Native>::default();
    let mut writer = launch(&dir, &path, &schema);
    let epoch = writer.epoch;
    let input = rows(0..3, false);
    writer
        .post_page(request(None, 1, true, input.clone()))
        .unwrap();
    let before = stored(&writer);
    writer.close().unwrap();
    for collection in [
        Collection {
            holding: Holding::Resident,
            ..a
        },
        Collection { version: 2, ..a },
        Collection {
            order: SERVED_ORDER,
            ..a
        },
    ] {
        let changed = Descriptor {
            collections: &[collection],
            ..schema
        };
        let before = files(temp.path());
        assert_eq!(
            PagedWriter::launch(dir.clone(), &path, partition(&changed), MAX_BATCH_BYTES).err(),
            Some(Refused::MigrationRequired)
        );
        assert_unchanged(temp.path(), before);
        assert_recorded_epoch(&dir, &path, epoch);
    }
    let writer = launch(&dir, &path, &schema);
    assert_eq!(stored(&writer), before);
}

#[test]
fn removing_the_source_cannot_fence_the_paged_writer() {
    let a = collection(KEY_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let origin = Descriptor {
        sources: &[],
        ..schema
    };
    let (_temp, path) = directory();
    let dir = Dir::<Native>::default();
    let mut writer = launch(&dir, &path, &schema);
    assert_eq!(writer.epoch, 1);
    writer
        .post_page(request(None, 1, false, rows(0..3, false)))
        .unwrap();
    let before = stored(&writer);
    let pages = writer.pages.take().unwrap();
    dir.close(pages.into_store()).unwrap();

    let refused = Writer::<_, ()>::launch(dir.clone(), &path, partition(&origin)).err();
    let window = writer
        .read(3)
        .expect("the paged writer must still open at epoch 1");
    assert_eq!(window.head.seq, 1);
    assert_eq!(stored(&writer), before);
    assert_eq!(refused, Some(Refused::MigrationRequired));
    assert_eq!(
        Refused::MigrationRequired.to_string(),
        "migrate the collection before changing its declaration or switching between flat \
         and paged writes"
    );
    writer.close().unwrap();
}

#[test]
fn a_declared_source_with_no_collections_still_owns_its_paged_head() {
    let a = collection(KEY_ORDER);
    let b = Collection {
        id: collection_id(APP, "other").unwrap(),
        ..a
    };
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let changed = Descriptor {
        sources: &[
            Source {
                id: SOURCE,
                collections: &[],
            },
            Source {
                id: SOURCE + 1,
                collections: &[b.id],
            },
        ],
        collections: std::slice::from_ref(&b),
    };
    let (_temp, path) = directory();
    let dir = Dir::<Native>::default();
    let mut writer = launch(&dir, &path, &schema);
    writer
        .post_page(request(None, 1, true, rows(0..3, false)))
        .unwrap();
    writer.close().unwrap();

    let other = Partition {
        name: "other",
        ..partition(&changed)
    };
    assert_eq!(
        Writer::<_, ()>::launch(dir.clone(), &path, other).err(),
        Some(Refused::SourceMigrationRequired(SOURCE))
    );
    let store = dir.backing.directory().open(&path, 1).unwrap();
    let error = exact_collection::Engine::new(&changed, store)
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        format!("migrate source {SOURCE} before changing its paged ownership")
    );
}

#[test]
fn direct_flat_engine_open_checks_the_source_head_owner() {
    let a = collection(KEY_ORDER);
    let b = Collection {
        id: collection_id(APP, "other").unwrap(),
        ..a
    };
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let changed = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[b.id],
        }],
        collections: std::slice::from_ref(&b),
    };
    let (_temp, path) = directory();
    let dir = Dir::<Native>::default();
    let mut writer = launch(&dir, &path, &schema);
    let epoch = writer.epoch;
    writer
        .post_page(request(None, 1, true, rows(0..3, false)))
        .unwrap();
    let before = stored(&writer);
    writer.close().unwrap();

    let store = dir.backing.directory().open(&path, epoch).unwrap();
    assert_eq!(store.get(&layout_key(b.id)).unwrap(), None);
    assert_eq!(
        exact_collection::Engine::new(&changed, store).err(),
        Some(exact_collection_api::DescriptorError::PagedSourceOwnershipChanged(SOURCE))
    );
    let store = dir.backing.directory().open(&path, epoch).unwrap();
    assert_eq!(records(&store), before);
}

#[test]
fn paged_launch_cannot_adopt_an_initialized_empty_origin() {
    let a = collection(KEY_ORDER);
    let origin = Descriptor {
        sources: &[],
        collections: std::slice::from_ref(&a),
    };
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let (_temp, path) = directory();
    let dir = Dir::<Native>::default();
    let mut writer = Writer::launch(dir.clone(), &path, partition(&origin)).unwrap();
    let epoch = writer.epoch();
    let opened = flat(
        &mut writer,
        CollectionOp::Open {
            app_id: APP.into(),
            name: NAME.into(),
        },
    );
    assert!(matches!(opened, CollectionReply::Opened(Ok(_))));
    writer.close().unwrap();

    let store = dir.backing.directory().open(&path, epoch).unwrap();
    let before = records(&store);
    assert!(before.iter().any(|(key, _)| family(key) == Some(8)));
    assert!(!before
        .iter()
        .any(|(key, _)| matches!(family(key), Some(1..=6))));
    dir.backing.directory().close(store).unwrap();
    assert_eq!(
        PagedWriter::launch(dir.clone(), &path, partition(&schema), MAX_BATCH_BYTES).err(),
        Some(Refused::MigrationRequired)
    );
    let store = dir.backing.directory().open(&path, epoch).unwrap();
    assert_eq!(records(&store), before);
    let mut engine = exact_collection::Engine::new_origin(&origin, store, APP, NAME).unwrap();
    assert_eq!(
        exact_collection_api::origin::OriginPort::open(&mut engine, APP, NAME)
            .unwrap()
            .seq,
        0
    );
}

#[test]
fn paged_inline_launch_preserves_a_legacy_apart_field_layout() {
    let a = collection(KEY_ORDER);
    let fields = [
        Field { ..KEY.fields[0] },
        Field {
            apart: exact_collection_api::APART,
            ..KEY.fields[1]
        },
        Field { ..KEY.fields[2] },
    ];
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let apart = Descriptor {
        collections: &[Collection {
            fields: &fields,
            ..a
        }],
        ..schema
    };
    let (_temp, path) = directory();
    let dir = Dir::<Native>::default();
    let writer = Writer::<_, ()>::launch(dir.clone(), &path, partition(&apart)).unwrap();
    let epoch = writer.epoch();
    writer.close().unwrap();
    assert_eq!(
        PagedWriter::launch(dir.clone(), &path, partition(&schema), MAX_BATCH_BYTES).err(),
        Some(Refused::Partition(OriginRefusal::Descriptor))
    );
    let store = dir.backing.directory().open(&path, epoch).unwrap();
    assert_eq!(
        store.get(&layout_key(a.id)).unwrap(),
        Some(2_u32.to_be_bytes().to_vec())
    );
}

fn damaged_paged_record(key: Vec<u8>, corrupt: impl FnOnce(&mut Vec<u8>)) {
    let a = collection(KEY_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let (temp, path) = directory();
    let dir = Dir::<Native>::default();
    let mut writer = launch(&dir, &path, &schema);
    let epoch = writer.epoch;
    writer
        .post_page(request(None, 1, true, rows(0..3, false)))
        .unwrap();
    writer.close().unwrap();
    let mut store = dir.backing.directory().open(&path, epoch).unwrap();
    let head = key == head_key(SOURCE);
    let mut bytes = store.get(&key).unwrap().unwrap();
    corrupt(&mut bytes);
    store
        .commit(
            &Batch::new([Operation::Put(key, bytes)]).unwrap(),
            Durability::Strict,
        )
        .unwrap();
    let admitted = PagedCollection::admit(&schema, SOURCE, APP, NAME).unwrap();
    assert_eq!(
        admitted.prepare_open(&store).err(),
        Some(exact_collection_api::DescriptorError::OpenStore(
            a.id,
            Refusal::DamagedStore
        ))
    );
    let before = records(&store);
    dir.backing.directory().close(store).unwrap();
    let before_files = files(temp.path());
    assert_eq!(
        PagedWriter::launch(dir.clone(), &path, partition(&schema), MAX_BATCH_BYTES).err(),
        Some(Refused::Origin(OriginRefusal::Damaged))
    );
    assert_unchanged(temp.path(), before_files.clone());
    if head {
        // A flat launch reads the same framing: damage, not a paged owner to migrate.
        assert_eq!(
            Writer::<_, ()>::launch(dir.clone(), &path, partition(&schema)).err(),
            Some(Refused::Origin(OriginRefusal::Damaged))
        );
        assert_unchanged(temp.path(), before_files);
        let store = dir.backing.directory().open(&path, epoch).unwrap();
        assert_eq!(
            exact_collection::Engine::new(&schema, store).err(),
            Some(exact_collection_api::DescriptorError::OpenStore(
                a.id,
                Refusal::DamagedStore
            ))
        );
    }
    assert_recorded_epoch(&dir, &path, epoch);
    let store = dir.backing.directory().open(&path, epoch).unwrap();
    assert_eq!(records(&store), before);
}

#[test]
fn damaged_checkpoint_is_reported_as_stored_damage() {
    damaged_paged_record(layout_key(collection(KEY_ORDER).id), |layout| {
        let version = layout.len() - 50;
        assert_eq!(layout[version], 2);
        layout[version] = 0xff;
    });
}

#[test]
fn truncated_paged_layout_is_reported_as_stored_damage() {
    damaged_paged_record(layout_key(collection(KEY_ORDER).id), |layout| {
        assert_eq!(layout.len(), 54);
        layout.truncate(52);
    });
}

#[test]
fn malformed_paged_head_is_reported_as_stored_damage() {
    damaged_paged_record(head_key(SOURCE), |head| {
        assert_eq!(head[8], 2);
        head.truncate(9);
    });
    damaged_paged_record(head_key(SOURCE), |head| {
        assert_eq!(&head[13..13 + APP.len()], APP.as_bytes());
        head[13] = 0xff;
    });
    damaged_paged_record(head_key(SOURCE), |head| {
        assert_eq!(&head[13..13 + APP.len()], APP.as_bytes());
        head[13] = b'x';
        head.pop().unwrap();
    });
}

#[test]
fn a_head_neither_flat_nor_paged_is_reported_as_stored_damage() {
    // Without the paged marker, only a flat writer's eight-byte sequence is a head.
    damaged_paged_record(head_key(SOURCE), |head| {
        assert_eq!(head[8], 2);
        head[8] = 3;
    });
    damaged_paged_record(head_key(SOURCE), |head| {
        head.truncate(8);
        head.push(0);
    });
    damaged_paged_record(head_key(SOURCE), |head| head.truncate(5));
    // A stored head of no bytes is not an absent one.
    damaged_paged_record(head_key(SOURCE), Vec::clear);
}

fn check_full_flat_layout_commit(mutation: Mutation) {
    let a = collection(KEY_ORDER);
    let fields = [
        Field { ..KEY.fields[0] },
        Field {
            apart: exact_collection_api::APART,
            ..KEY.fields[1]
        },
        Field { ..KEY.fields[2] },
    ];
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let apart = Descriptor {
        collections: &[Collection {
            fields: &fields,
            ..a
        }],
        ..schema
    };
    let (_temp, path) = directory();
    let dir = Dir::<Native>::default();
    let mut previous = Writer::<_, ()>::launch(dir.clone(), &path, partition(&schema)).unwrap();
    let epoch = previous.epoch();
    dir.arm(Fault::MaintainLost);
    assert_eq!(previous.step(), Step::Idle);
    assert!(previous.fenced());

    dir.arm(Fault::Full);
    dir.mutate(mutation);
    assert!(matches!(
        Writer::<_, ()>::launch(dir.clone(), &path, partition(&apart)).err(),
        Some(Refused::Store(StoreRefusal::Full))
            | Some(Refused::Origin(OriginRefusal::Store(
                exact_collection_api::origin::StoreWhy::FreeSpaceAndRetry
            )))
    ));
    assert_eq!(
        dir.backing.refused_as_full(),
        1,
        "the store never admitted the layout batch"
    );
    previous
        .reopen()
        .expect("the prior epoch survives a full layout commit");
    previous.close().unwrap();
    let store = dir.backing.directory().open(&path, epoch).unwrap();
    assert_eq!(store.get(&layout_key(a.id)).unwrap(), None);
    dir.backing.directory().close(store).unwrap();

    let accepted = Writer::<_, ()>::launch(dir.clone(), &path, partition(&apart)).unwrap();
    assert_eq!(accepted.epoch(), epoch + 1);
    accepted.close().unwrap();
    let store = dir.backing.directory().open(&path, epoch + 1).unwrap();
    assert_eq!(
        store.get(&layout_key(a.id)).unwrap(),
        Some(2_u32.to_be_bytes().to_vec())
    );
}

#[test]
fn full_flat_layout_commit_leaves_the_previous_writer_current() {
    check_full_flat_layout_commit(Mutation::None);
}

#[test]
#[should_panic(expected = "the prior epoch survives a full layout commit: Store(Superseded")]
fn seeded_full_layout_commit_fences_the_previous_writer() {
    check_full_flat_layout_commit(Mutation::PublishesBeforeAdmission);
}

#[test]
fn flat_writer_launches_on_numbered_files() {
    let a = collection(KEY_ORDER);
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[a.id],
        }],
        collections: std::slice::from_ref(&a),
    };
    let (_temp, path) = directory();
    let mut writer = Writer::launch(
        exact_store_file_host::Directory::default(),
        &path,
        partition(&schema),
    )
    .unwrap();
    assert_eq!(writer.epoch(), 1);
    replace(&mut writer, rows(0..2, false));
    writer.close().unwrap();
    let mut writer = Writer::launch(
        exact_store_file_host::Directory::default(),
        &path,
        partition(&schema),
    )
    .unwrap();
    assert_eq!(writer.epoch(), 2);
    assert!(matches!(
        flat(
            &mut writer,
            CollectionOp::Open {
                app_id: APP.into(),
                name: NAME.into()
            }
        ),
        CollectionReply::Opened(Ok(_))
    ));
    let CollectionReply::Read(Ok(window)) = flat(
        &mut writer,
        CollectionOp::Read {
            from: exact_collection_api::Cut::Low,
            limit: 3,
        },
    ) else {
        panic!("the numbered store must reopen the committed rows");
    };
    assert_eq!(
        window
            .rows
            .into_iter()
            .map(|row| row.row)
            .collect::<Vec<_>>(),
        rows(0..2, false)
    );
}

fn paged_launch_cannot_fence_flat_writer<B: Backing>() {
    let a = collection(KEY_ORDER);
    let id = a.id;
    let schema = Descriptor {
        sources: &[Source {
            id: SOURCE,
            collections: &[id],
        }],
        collections: &[a],
    };
    let unbound = Descriptor {
        sources: &[Source {
            id: SOURCE + 1,
            collections: &[id],
        }],
        ..schema
    };
    let (temp, path) = directory();
    let dir = Dir::<B>::default();
    let mut writer = Writer::launch(dir.clone(), &path, partition(&schema)).unwrap();
    let epoch = writer.epoch();
    replace(&mut writer, rows(0..3, false));
    dir.arm(Fault::MaintainLost);
    assert_eq!(writer.step(), Step::Idle);
    assert!(writer.fenced());
    for schema in [&schema, &unbound] {
        let before = files(temp.path());
        assert_eq!(
            PagedWriter::launch(dir.clone(), &path, partition(schema), MAX_BATCH_BYTES).err(),
            Some(Refused::MigrationRequired)
        );
        assert_unchanged(temp.path(), before);
        assert_recorded_epoch(&dir, &path, epoch);
    }
    writer.reopen().unwrap();
    replace(&mut writer, rows(5..8, true));
    let CollectionReply::Read(Ok(window)) = flat(
        &mut writer,
        CollectionOp::Read {
            from: exact_collection_api::Cut::Low,
            limit: 3,
        },
    ) else {
        panic!("the flat writer must still read its replacement");
    };
    assert_eq!(window.head.seq, 2);
    assert_eq!(
        window
            .rows
            .into_iter()
            .map(|row| row.row)
            .collect::<Vec<_>>(),
        rows(5..8, true)
    );
    writer.close().unwrap();
    assert_recorded_epoch(&dir, &path, epoch);
}

#[test]
fn regression_refused_launch_preserves_paged_epoch_on_memory() {
    incompatible_launches_leave_paged_writer_current(
        Dir::<exact_store_memory::Directories>::default(),
    );
}

#[test]
fn regression_refused_launch_preserves_flat_epoch_on_memory() {
    paged_launch_cannot_fence_flat_writer::<exact_store_memory::Directories>();
}

#[test]
fn regression_refused_launch_preserves_paged_epoch_on_native() {
    incompatible_launches_leave_paged_writer_current(Dir::<Native>::default());
}

#[test]
fn regression_refused_launch_preserves_flat_epoch_on_native() {
    paged_launch_cannot_fence_flat_writer::<Native>();
}

#[test]
fn regression_refused_launch_preserves_paged_epoch_on_sqlite() {
    incompatible_launches_leave_paged_writer_current(Dir::<Lite>::default());
}

#[test]
fn regression_refused_launch_preserves_flat_epoch_on_sqlite() {
    paged_launch_cannot_fence_flat_writer::<Lite>();
}

#[test]
#[should_panic(expected = "a definite launch refusal changed the directory epoch")]
fn seeded_launch_publishes_before_admission() {
    let dir = Dir::<exact_store_memory::Directories>::default();
    dir.mutate(Mutation::PublishesBeforeAdmission);
    incompatible_launches_leave_paged_writer_current(dir);
}

fn check_abort<B: Backing>() {
    let (temp, path) = directory();
    let dir = Dir::<B>::default();
    let store = dir.backing.directory();
    let mut calls = 0;
    let before = files(temp.path());
    assert!(store
        .open_next_when(&path, &mut |read| {
            calls += 1;
            assert_eq!(read.read(b"key"), Ok(None));
            OpenDecision::Reject
        })
        .unwrap()
        .is_none());
    assert_eq!(calls, 1);
    assert_unchanged(temp.path(), before);

    let (handle, epoch) = store.open_next(&path).unwrap();
    store.close(handle).unwrap();
    assert_eq!(epoch, 1);
    let before = files(temp.path());
    let aborted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = store.open_next_when(&path, &mut |_| {
            assert_eq!(store.open_next(&path).err(), Some(StoreRefusal::Busy));
            std::panic::panic_any("admission aborted");
        });
    }))
    .unwrap_err();
    assert_eq!(aborted.downcast_ref::<&str>(), Some(&"admission aborted"));
    assert_unchanged(temp.path(), before);
    let (handle, next) = store
        .open_next_when(&path, &mut |_| OpenDecision::Accept)
        .unwrap()
        .unwrap();
    assert_eq!(next, epoch + 1);
    store.close(handle).unwrap();
}

#[test]
fn checked_admission_releases_the_lease_without_writes_on_refusal_or_abort() {
    check_abort::<exact_store_memory::Directories>();
    check_abort::<Native>();
    check_abort::<Lite>();
}
