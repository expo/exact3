use crate::{
    counted::Counted,
    fixture::{self, CHAT, MESSAGES, SCHEMA},
};
use exact_collection::Engine;
use exact_collection_api::{
    ApplyReply, Batch, Collection, Delta, DeltaEdit, Descriptor, DescriptorError, Holding,
    RecordEdit, Refusal, Source,
};
use exact_store_api::{Store, StoreDirectory};
use exact_store_memory::{Directories, Memory};
use std::path::Path;

const LOCAL: u32 = 10;
const ROW: &str = "local";
static SCHEMA_WITH_LOCAL: Descriptor<'static> = Descriptor {
    sources: &[Source {
        id: CHAT,
        collections: &[MESSAGES],
    }],
    collections: &[
        Collection {
            ..SCHEMA.collections[0]
        },
        Collection {
            id: LOCAL,
            holding: Holding::Resident,
            ..SCHEMA.collections[0]
        },
    ],
};
static SOURCED: Descriptor<'static> = Descriptor {
    collections: SCHEMA_WITH_LOCAL.collections,
    sources: &[Source {
        id: CHAT,
        collections: &[MESSAGES, LOCAL],
    }],
};

type Partition = Engine<'static, Counted<Memory>>;

fn open(dirs: &Directories) -> Result<Partition, &'static str> {
    let store = dirs.open(Path::new("local-points"), 1).unwrap();
    Engine::new_with_local_collections(&SCHEMA_WITH_LOCAL, Counted::new(store))
        .map_err(|_| "cannot open a local collection alongside a sourced collection")
}

fn remove_local() -> Delta {
    Delta {
        collection: LOCAL,
        edit: DeltaEdit::Remove(fixture::key(ROW)),
    }
}

fn check_mixed(
    apply: impl FnOnce(&mut Partition, &Batch, &[RecordEdit<'_>], &[Delta]) -> ApplyReply,
) -> Result<(), &'static str> {
    let dirs = Directories::default();
    let mut engine = open(&dirs)?;
    let local = Delta {
        collection: LOCAL,
        edit: DeltaEdit::Put(fixture::message(ROW, 0.0)),
    };
    let mut source = fixture::batch(1, [local.clone()]);
    assert_eq!(
        engine.source_grant_for(CHAT, 0).apply(&source),
        ApplyReply::Refused(Refusal::WrongCollection)
    );
    let before = engine.store().counts();
    seed_local(&mut engine, local)?;
    let after = engine.store().counts();
    assert_eq!(after.commits - before.commits, 1);
    assert_eq!(engine.resume(CHAT).unwrap().head, 0);
    source.deltas = vec![fixture::delta(DeltaEdit::Put(fixture::message(
        "source", 0.0,
    )))];
    let records = [RecordEdit::Put {
        name: b"entry",
        value: &[1],
    }];
    assert_eq!(
        engine.apply_local(&source.deltas),
        Err(Refusal::WrongCollection)
    );
    let before = engine.store().counts();
    assert_eq!(
        engine
            .source_grant_for(CHAT, 0)
            .apply_with_local(&source, &records, &source.deltas),
        ApplyReply::Refused(Refusal::WrongCollection)
    );
    assert_eq!(engine.store().counts().commits, before.commits);
    if !matches!(
        apply(&mut engine, &source, &records, &[remove_local()]),
        ApplyReply::Accepted(_)
    ) {
        return Err("mixed turn must succeed");
    }
    let after = engine.store().counts();
    assert_eq!(after.commits - before.commits, 1);
    assert_eq!(
        engine
            .source_grant_for(CHAT, 0)
            .apply_with_local(&source, &records, &source.deltas),
        ApplyReply::Repeated(1)
    );
    assert_eq!(engine.store().counts().commits, after.commits);
    drop(engine);

    let engine = open(&dirs)?;
    assert_eq!(engine.resume(CHAT).unwrap().head, 1);
    assert!(engine
        .lookup(MESSAGES, &fixture::key("source"))
        .unwrap()
        .is_some());
    assert_eq!(
        engine.source_read_grant(CHAT, 0).record(b"entry").unwrap(),
        Some(vec![1])
    );
    if engine.lookup(LOCAL, &fixture::key(ROW)).unwrap().is_some() {
        return Err("atomic batch omitted the local edit");
    }
    Ok(())
}

fn seed_local(engine: &mut Partition, delta: Delta) -> Result<(), &'static str> {
    engine
        .apply_local(&[delta])
        .map_err(|_| "local typing failed")
}

#[test]
fn local_points_reopen_with_source_rows_and_records_in_one_commit() {
    check_mixed(|engine, source, records, local| {
        engine
            .source_grant_for(CHAT, 0)
            .apply_with_local(source, records, local)
    })
    .unwrap();
}

#[test]
fn seeded_mixed_batch_omits_local_edits() {
    assert_eq!(
        check_mixed(|engine, source, records, _| engine
            .source_grant_for(CHAT, 0)
            .apply_with_records(source, records)),
        Err("atomic batch omitted the local edit")
    );
}

#[test]
fn road_port_relaxed_mixed_turn_is_refused() {
    let dirs = Directories::default();
    let mut engine = open(&dirs).unwrap();
    let mut input = fixture::batch(1, []);
    input.durability = exact_collection_api::Durability::Relaxed;
    let local = Delta {
        collection: LOCAL,
        edit: DeltaEdit::Put(fixture::message(ROW, 0.0)),
    };
    let reply = engine
        .source_grant_for(CHAT, 0)
        .apply_with_local(&input, &[], &[local]);
    assert_eq!(reply, ApplyReply::Refused(Refusal::StrictRequired));
    assert_eq!(engine.resume(CHAT).unwrap().head, 0);
    assert_eq!(engine.lookup(LOCAL, &fixture::key(ROW)).unwrap(), None);
}

#[test]
fn road_port_sourced_resident_open_stages_nothing() {
    let dirs = Directories::default();
    let store = dirs.open(Path::new("ordinary"), 1).unwrap();
    let engine = Engine::new(&SOURCED, Counted::new(store)).unwrap();
    let counts = engine.store().counts();
    assert_eq!((counts.commits, counts.submitted), (0, 0));
}

#[test]
fn road_port_local_capable_open_without_locals_stages_nothing() {
    let dirs = Directories::default();
    let store = dirs.open(Path::new("no-locals"), 1).unwrap();
    let engine = Engine::new_with_local_collections(&SCHEMA, Counted::new(store)).unwrap();
    let counts = engine.store().counts();
    assert_eq!((counts.commits, counts.submitted), (0, 0));
}

#[test]
fn road_port_populated_sourced_collection_cannot_be_adopted_as_local() {
    let dirs = Directories::default();
    let store = || dirs.open(Path::new("sourced-rows"), 1).unwrap();
    let row = fixture::message("source", 0.0);
    let mut engine = Engine::new(&SCHEMA, store()).unwrap();
    assert!(matches!(
        engine.source_grant(0).apply(&fixture::batch(
            1,
            [fixture::delta(DeltaEdit::Put(row.clone()))]
        )),
        ApplyReply::Accepted(_)
    ));
    drop(engine);
    let layout = exact_collection::layout::layout_key(MESSAGES);
    assert_eq!(store().get(&layout), Ok(None));

    let local = Descriptor {
        sources: &[],
        collections: &[Collection {
            holding: Holding::Resident,
            ..SCHEMA.collections[0]
        }],
    };
    let refusal = Engine::new_with_local_collections(&local, store()).err();
    assert_eq!(refusal, Some(DescriptorError::OwnershipChanged(MESSAGES)));
    assert_eq!(store().get(&layout), Ok(None));
    let engine = Engine::new(&SCHEMA, store()).unwrap();
    assert_eq!(
        engine.lookup(MESSAGES, &fixture::key("source")).unwrap(),
        Some(row)
    );
}

#[test]
fn road_port_coverage_or_a_different_layout_prevents_local_adoption() {
    use exact_collection::layout::layout_key;
    use exact_collection::storage::collection_prefix;
    use exact_store_api::{Batch, Durability, Operation};

    let mut coverage = collection_prefix(LOCAL).to_vec();
    coverage.push(3);
    for (key, value) in [(coverage, vec![0]), (layout_key(LOCAL), vec![0, 0, 0, 50])] {
        let dirs = Directories::default();
        let store = || dirs.open(Path::new("existing-collection"), 1).unwrap();
        store()
            .commit(
                &Batch::new([Operation::Put(key.clone(), value.clone())]).unwrap(),
                Durability::Strict,
            )
            .unwrap();
        let error = Engine::new_with_local_collections(&SCHEMA_WITH_LOCAL, store()).err();
        assert_eq!(error, Some(DescriptorError::OwnershipChanged(LOCAL)));
        assert_eq!(store().get(&key), Ok(Some(value)));
    }
}

#[test]
fn road_port_fresh_local_collection_can_store_a_field_apart() {
    let dirs = Directories::default();
    let store = dirs.open(Path::new("local-apart"), 1).unwrap();
    let schema = Descriptor {
        sources: &[],
        collections: &[Collection {
            holding: Holding::Resident,
            ..fixture::APART_SCHEMA.collections[0]
        }],
    };
    let mut engine = Engine::new_with_local_collections(&schema, Counted::new(store)).unwrap();
    let counts = engine.store().counts();
    assert_eq!((counts.commits, counts.submitted), (1, 1));
    let row = fixture::message(ROW, 0.0);
    engine
        .apply_local(&[fixture::delta(DeltaEdit::Put(row.clone()))])
        .unwrap();
    assert_eq!(engine.lookup(MESSAGES, &fixture::key(ROW)), Ok(Some(row)));
}

#[test]
fn road_port_present_empty_layout_prevents_local_adoption() {
    use exact_collection::layout::layout_key;
    use exact_store_api::{Batch, Durability, Operation};

    let dirs = Directories::default();
    let open = || dirs.open(Path::new("empty-sourced-layout"), 1).unwrap();
    let layout = layout_key(MESSAGES);
    open()
        .commit(
            &Batch::new([Operation::Put(layout.clone(), vec![])]).unwrap(),
            Durability::Strict,
        )
        .unwrap();
    let before = crate::apart::raw_scan(&open()).unwrap();
    assert_eq!(before, vec![(layout, vec![])]);
    for collection in [
        &fixture::APART_SCHEMA.collections[0],
        &SCHEMA.collections[0],
    ] {
        let schema = Descriptor {
            sources: &[],
            collections: &[Collection {
                holding: Holding::Resident,
                ..*collection
            }],
        };

        let refusal = Engine::new_with_local_collections(&schema, open()).err();
        let after = crate::apart::raw_scan(&open()).unwrap();
        assert_eq!(
            (refusal, &after),
            (Some(DescriptorError::OwnershipChanged(MESSAGES)), &before)
        );
    }
}

#[test]
fn road_port_binary_remove_and_apply_refuse_the_same_key_width() {
    use exact_collection_api::{decode, encode, Invalid, Wire};

    let dirs = Directories::default();
    let store = dirs.open(Path::new("binary-remove-width"), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, store).unwrap();
    let remove =
        |text: &str| fixture::batch(1, [fixture::delta(DeltaEdit::Remove(fixture::key(text)))]);
    let at_limit = remove(&("\0".repeat(507) + "a"));
    assert_eq!(
        decode::<Batch>(&SCHEMA, &encode(&SCHEMA, &at_limit).unwrap()),
        Ok(at_limit.clone())
    );

    let too_wide = remove(&"\0".repeat(508));
    let mut packet = vec![1, 1];
    too_wide.write(&mut packet).unwrap();
    assert_eq!(
        engine.source_grant_for(CHAT, 1).apply(&too_wide),
        ApplyReply::Refused(Refusal::WrongKey)
    );
    assert_eq!(
        decode::<Batch>(&SCHEMA, &packet).map(drop),
        Err(Invalid::Length)
    );
    assert_eq!(encode(&SCHEMA, &too_wide), Err(Invalid::Length));
    assert!(matches!(
        engine.source_grant_for(CHAT, 1).apply(&at_limit),
        ApplyReply::Accepted(_)
    ));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn road_port_local_first_open_survives_a_stop_before_the_first_batch() {
    use exact_collection::layout::layout_key;
    use exact_store_sqlite::SqliteDirectory;
    use std::{env, process::Command};

    const CHILD_PATH: &str = "EXACT_COLLECTION_LOCAL_OPEN_STOP";
    if let Some(path) = env::var_os(CHILD_PATH) {
        let store = Counted::new(SqliteDirectory::open_exclusive(Path::new(&path), 1).unwrap());
        let engine = Engine::new_with_local_collections(&SCHEMA_WITH_LOCAL, store).unwrap();
        let counts = engine.store().counts();
        assert_eq!(
            (counts.commits, counts.submitted, counts.seeks),
            (1, 1, 5 + SCHEMA_WITH_LOCAL.sources.len())
        );
        std::process::exit(72);
    }

    let dir = tempfile::tempdir().unwrap();
    let outcome = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "local_points::road_port_local_first_open_survives_a_stop_before_the_first_batch",
        ])
        .env(CHILD_PATH, dir.path())
        .output()
        .unwrap();
    assert_eq!(outcome.status.code(), Some(72), "{outcome:?}");
    let open = || Counted::new(SqliteDirectory::open_exclusive(dir.path(), 1).unwrap());
    let mut engine = Engine::new_with_local_collections(&SCHEMA_WITH_LOCAL, open()).unwrap();
    let counts = engine.store().counts();
    assert_eq!(
        (counts.commits, counts.submitted, counts.seeks),
        (0, 0, 4 + SCHEMA_WITH_LOCAL.sources.len())
    );
    assert_eq!(engine.store().get(&layout_key(LOCAL)), Ok(Some(vec![0])));
    assert_eq!(engine.store().get(&layout_key(MESSAGES)), Ok(None));
    let delta = Delta {
        collection: LOCAL,
        edit: DeltaEdit::Put(fixture::message(ROW, 0.0)),
    };
    engine.apply_local(&[delta]).unwrap();
    assert!(engine.lookup(LOCAL, &fixture::key(ROW)).unwrap().is_some());
}

#[test]
fn road_port_ownership_refusal_points_to_the_declaration() {
    let dirs = Directories::default();
    drop(open(&dirs).unwrap());
    let store = dirs.open(Path::new("local-points"), 1).unwrap();
    let result = Engine::new(&SOURCED, store).err().unwrap().to_string();
    assert!(result.contains("Change the declaration"), "{result}");
    assert!(result.contains("Nothing was written"), "{result}");
}

#[test]
fn road_port_ownership_survives_reopen() {
    use exact_collection_api::Page;
    let dirs = Directories::default();
    let mut engine = open(&dirs).unwrap();
    let local = Delta {
        collection: LOCAL,
        edit: DeltaEdit::Put(fixture::message(ROW, 0.0)),
    };
    let input = fixture::batch(1, []);
    assert!(matches!(
        engine
            .source_grant_for(CHAT, 0)
            .apply_with_local(&input, &[], &[local]),
        ApplyReply::Accepted(_)
    ));
    drop(engine);

    let reopen = || dirs.open(Path::new("local-points"), 1).unwrap();
    match Engine::new(&SOURCED, reopen()) {
        Err(DescriptorError::OwnershipChanged(LOCAL)) => {}
        Err(error) => panic!("unexpected open refusal: {error}"),
        Ok(mut engine) => {
            let ticket = engine
                .source_grant_for(CHAT, 0)
                .begin_page(LOCAL, fixture::all())
                .unwrap();
            let replace = Delta {
                collection: LOCAL,
                edit: DeltaEdit::Replace(Page {
                    ticket,
                    served_position: None,
                    rows: vec![],
                }),
            };
            let reply = engine
                .source_grant_for(CHAT, 0)
                .apply(&fixture::batch(2, [replace]));
            panic!(
                "sourced reopen succeeded; page {reply:?}; draft = {:?}",
                engine.lookup(LOCAL, &fixture::key(ROW))
            );
        }
    }
    let engine = open(&dirs).unwrap();
    assert!(engine.lookup(LOCAL, &fixture::key(ROW)).unwrap().is_some());
}

#[test]
fn road_port_unknown_mixed_commit_fences_both_images() {
    use crate::durable::{Fault, FaultStore};
    use exact_collection_api::{Advance, SourceState};
    let mut reads = Vec::new();
    for installed in [false, true] {
        let dirs = Directories::default();
        let open = || {
            let store = dirs.open(Path::new("unknown-mixed"), 1).unwrap();
            Engine::new_with_local_collections(&SCHEMA_WITH_LOCAL, FaultStore::new(store)).unwrap()
        };
        let mut engine = open();
        let local = Delta {
            collection: LOCAL,
            edit: DeltaEdit::Put(fixture::message(ROW, 0.0)),
        };
        let mut input = fixture::batch(
            1,
            [fixture::delta(DeltaEdit::Put(fixture::message(
                "remote", 0.0,
            )))],
        );
        input.state = SourceState::Advance(Advance {
            expected: vec![],
            next: vec![1],
        });
        let records = [RecordEdit::Put {
            name: b"entry",
            value: &[1],
        }];
        engine.store().fault.set(Fault::Unknown(installed));
        assert_eq!(
            engine
                .source_grant_for(CHAT, 0)
                .apply_with_local(&input, &records, &[local]),
            ApplyReply::Refused(Refusal::HostFailure)
        );
        assert_eq!(
            engine.source_grant_for(CHAT, 0).resume(),
            Err(Refusal::LostAuthority)
        );
        assert_eq!(
            engine.lookup(LOCAL, &fixture::key(ROW)),
            Err(Refusal::LostAuthority)
        );
        assert_eq!(
            engine.source_grant_for(CHAT, 0).apply(&input),
            ApplyReply::Refused(Refusal::LostAuthority)
        );
        let grant = engine.source_read_grant(CHAT, 0);
        assert_eq!(grant.resume(), Err(Refusal::LostAuthority));
        reads.push(grant.record(b"entry"));
        assert_eq!(
            grant.records(b"", None, 1, &mut |_, _| panic!(
                "fenced read visited a record"
            )),
            Err(Refusal::LostAuthority)
        );
        assert_eq!(
            engine
                .source_grant_for(CHAT, 0)
                .apply_with_local(&input, &records, &[]),
            ApplyReply::Refused(Refusal::LostAuthority)
        );
        assert_eq!(
            engine.apply_local(&[remove_local()]),
            Err(Refusal::LostAuthority)
        );
        drop(engine);

        let engine = open();
        let resume = engine.source_read_grant(CHAT, 0).resume().unwrap();
        assert_eq!(resume.head, u64::from(installed));
        assert_eq!(resume.tokens, if installed { vec![1] } else { vec![] });
        assert_eq!(
            engine
                .lookup(MESSAGES, &fixture::key("remote"))
                .unwrap()
                .is_some(),
            installed
        );
        assert_eq!(
            engine.lookup(LOCAL, &fixture::key(ROW)).unwrap().is_some(),
            installed
        );
        assert_eq!(
            engine.source_read_grant(CHAT, 0).record(b"entry").unwrap(),
            installed.then_some(vec![1])
        );
    }
    assert_eq!(reads, vec![Err(Refusal::LostAuthority); 2]);
}

#[test]
fn road_port_local_page_and_mark_are_wrong_edit_shapes() {
    use exact_collection_api::{Coverage, Mark, Page};
    let dirs = Directories::default();
    let mut engine = open(&dirs).unwrap();
    let ticket = engine
        .source_grant_for(CHAT, 0)
        .begin_page(MESSAGES, fixture::all())
        .unwrap();
    for edit in [
        DeltaEdit::Mark(Mark {
            coverage: Coverage::Hole,
            span: fixture::all(),
        }),
        DeltaEdit::Replace(Page {
            ticket,
            served_position: None,
            rows: vec![],
        }),
    ] {
        let local = Delta {
            collection: LOCAL,
            edit,
        };
        assert_eq!(engine.apply_local(&[local]), Err(Refusal::WrongShape));
    }
}

fn check_number_freezes_turn(seed: bool) -> Result<(), &'static str> {
    let dirs = Directories::default();
    let mut engine = open(&dirs)?;
    let local = Delta {
        collection: LOCAL,
        edit: DeltaEdit::Put(fixture::message(ROW, 0.0)),
    };
    let mut input = fixture::batch(1, []);
    let first = [RecordEdit::Put {
        name: b"entry",
        value: &[1],
    }];
    let second = [RecordEdit::Put {
        name: b"entry",
        value: &[2],
    }];
    let reply = engine
        .source_grant_for(CHAT, 0)
        .apply_with_local(&input, &first, &[local]);
    assert!(matches!(reply, ApplyReply::Accepted(ack) if ack.counts == Default::default()));
    input
        .deltas
        .push(fixture::delta(DeltaEdit::Put(fixture::message(
            "changed", 0.0,
        ))));
    if seed {
        input.seq += 1;
    } else {
        input.durability = exact_collection_api::Durability::Relaxed;
    }
    let reply =
        engine
            .source_grant_for(CHAT, 0)
            .apply_with_local(&input, &second, &[remove_local()]);
    let value = engine.source_read_grant(CHAT, 0).record(b"entry").unwrap();
    let draft = engine.lookup(LOCAL, &fixture::key(ROW)).unwrap();
    let sourced = engine.lookup(MESSAGES, &fixture::key("changed")).unwrap();
    if reply != ApplyReply::Repeated(1)
        || value != Some(vec![1])
        || draft.is_none()
        || sourced.is_some()
    {
        return Err("resubmission changed the frozen turn");
    }
    Ok(())
}

#[test]
fn road_port_number_freezes_turn() {
    check_number_freezes_turn(false).unwrap();
}

#[test]
fn seeded_road_port_repeat_as_successor() {
    assert_eq!(
        check_number_freezes_turn(true),
        Err("resubmission changed the frozen turn")
    );
}

#[test]
fn road_port_packet_probe_prices_local_visits_and_payload() {
    let dirs = Directories::default();
    let mut engine = open(&dirs).unwrap();
    let input = fixture::batch(1, []);
    let grant = engine.source_grant_for(CHAT, 0);
    assert_eq!(
        grant.fits_packet_with_local(&input, &[], &vec![remove_local(); 512], 4096),
        Ok(true)
    );
    assert_eq!(
        grant.fits_packet_with_local(&input, &[], &vec![remove_local(); 513], 4096),
        Ok(false)
    );

    let mut row = fixture::message(ROW, 0.0);
    row.fields[4] = exact_collection_api::Value::Text("x".repeat(4097));
    let local = Delta {
        collection: LOCAL,
        edit: DeltaEdit::Put(row),
    };
    assert_eq!(
        grant.fits_packet_with_local(&input, &[], &[local], 4096),
        Ok(false)
    );
    let before = engine.store().counts().submitted;
    assert!(matches!(
        engine
            .source_grant_for(CHAT, 0)
            .apply_with_local(&input, &[], &vec![remove_local(); 513]),
        ApplyReply::Accepted(_)
    ));
    assert_eq!(engine.store().counts().submitted - before, 1);
}
