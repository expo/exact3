use crate::fixture::*;
use exact_collection::{
    storage::{collection_prefix, field_key, order_key, primary_key, PrimaryRecord},
    Engine,
};
use exact_collection_api::*;
use exact_store_api::{
    Batch as WriteBatch, Bound, Durability as Flush, Operation, Range, Refusal as StoreError,
    Space, Store, StoreDirectory,
};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

pub enum Fault {
    None,
    Busy,
    Refuse(StoreError),
    Partial,
    Bind,
    LeaveOrder,
    RewriteOrder,
    ScanPrimary,
    ScanPagePrefix,
    Unknown(bool),
    ReadGet,
    ReadMany,
    ReadRange,
    Maintain,
    SkipMaintenance,
    DrainBeforeCommit,
    WalkHole,
    ReadRetiredPrimary,
    SameMarkGeneration,
    SkipInteriorCut,
    ConsumePolicySuccessor,
    SkipOpenJob,
}

pub struct FaultStore<S> {
    inner: S,
    pub fault: Cell<Fault>,
    pub read_refusal: Cell<Option<StoreError>>,
}

#[test]
fn resume_durability_is_shared_across_sources() {
    use std::path::Path;
    let directories = exact_store_memory::Directories::default().with_opened_durable(true);
    let store = directories.open(Path::new("shared-resume"), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, store).unwrap();
    for source in [CHAT, OTHER] {
        assert!(
            engine.resume(source).unwrap().durable,
            "opened source {source}"
        );
    }

    let relaxed = Batch {
        source: OTHER,
        durability: Durability::Relaxed,
        state: SourceState::Advance(Advance {
            expected: vec![],
            next: vec![0, 255],
        }),
        ..batch(1, [])
    };
    assert!(matches!(
        engine.source_grant_for(OTHER, 0).apply(&relaxed),
        ApplyReply::Accepted(_)
    ));
    for source in [CHAT, OTHER] {
        assert!(
            !engine.resume(source).unwrap().durable,
            "relaxed source {source}"
        );
    }

    assert!(matches!(
        engine.source_grant_for(CHAT, 0).apply(&batch(1, [])),
        ApplyReply::Accepted(_)
    ));
    assert!(engine.source_read_grant(CHAT, 0).resume().unwrap().durable);
    assert_eq!(
        engine.source_read_grant(OTHER, 0).resume().unwrap(),
        Resume {
            head: 1,
            tokens: vec![0, 255],
            durable: true,
        }
    );
}

#[test]
fn resume_durability_and_repeats_do_not_change_the_answer() {
    use crate::counted::Counted;
    use std::path::Path;

    let directories = exact_store_memory::Directories::default().with_opened_durable(true);
    let store = directories.open(Path::new("repeat-resume"), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, Counted::new(store)).unwrap();
    assert!(engine.resume(CHAT).unwrap().durable);
    for (seq, durability, repeated_durability, durable) in [
        (1, Durability::Strict, Durability::Relaxed, true),
        (2, Durability::Relaxed, Durability::Strict, false),
    ] {
        let input = Batch {
            durability,
            ..batch(seq, [])
        };
        assert!(matches!(
            engine.source_grant(0).apply(&input),
            ApplyReply::Accepted(_)
        ));
        engine.store().take();
        let resumed = engine.resume(CHAT).unwrap();
        assert_eq!(resumed.durable, durable);
        assert_eq!(resumed, engine.resume(CHAT).unwrap());
        let counts = engine.store().take();
        assert_eq!(
            (
                counts.gets,
                counts.gathers,
                counts.ranges,
                counts.commits,
                counts.maintenance,
                counts.space,
                counts.open_answers,
            ),
            (0, 2, 0, 0, 0, 0, 0)
        );
        let repeated = Batch {
            durability: repeated_durability,
            ..input
        };
        assert_eq!(
            engine.source_grant(0).apply(&repeated),
            ApplyReply::Repeated(seq)
        );
        assert_eq!(resumed, engine.resume(CHAT).unwrap());
    }
}

#[test]
fn resume_durability_of_a_fenced_engine_comes_from_the_next_open() {
    use std::path::Path;
    for durable in [false, true] {
        let path = Path::new("fenced-resume");
        let directories = exact_store_memory::Directories::default();
        let store = directories.open(path, 1).unwrap();
        let mut engine = Engine::new(&SCHEMA, store).unwrap();
        assert!(matches!(
            engine.source_grant(0).apply(&batch(1, [])),
            ApplyReply::Accepted(_)
        ));
        engine.lose_reply();
        assert_eq!(engine.resume(CHAT), Err(Refusal::LostAuthority));
        directories.close(engine.into_store()).unwrap();

        let directories = directories.with_opened_durable(durable);
        let store = directories.open(path, 2).unwrap();
        let reopened = Engine::new(&SCHEMA, store).unwrap();
        assert_eq!(
            reopened.resume(CHAT).unwrap(),
            Resume {
                head: 1,
                tokens: vec![],
                durable,
            }
        );
    }
}

#[test]
fn resume_durability_is_unknown_behind_a_wrapper_with_the_default() {
    use std::path::Path;
    let directories = exact_store_memory::Directories::default().with_opened_durable(true);
    let store = directories.open(Path::new("wrapped-resume"), 1).unwrap();
    assert!(store.opened_durable());
    let wrapper = FaultStore::new(store);
    assert!(!wrapper.opened_durable());
    let mut engine = Engine::new(&SCHEMA, wrapper).unwrap();
    assert!(!engine.resume(CHAT).unwrap().durable);
    assert!(matches!(
        engine.source_grant(0).apply(&batch(1, [])),
        ApplyReply::Accepted(_)
    ));
    assert!(engine.resume(OTHER).unwrap().durable);
    engine.store().fault.set(Fault::Busy);
    assert_eq!(
        engine.source_grant(0).apply(&batch(2, [])),
        ApplyReply::Refused(Refusal::Busy)
    );
    assert!(!engine.resume(OTHER).unwrap().durable);
    assert_eq!(engine.resume(CHAT).unwrap().head, 1);
}

impl<S> FaultStore<S> {
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            fault: Cell::new(Fault::None),
            read_refusal: Cell::new(None),
        }
    }
    fn fail_once(&self, matches: impl FnOnce(&Fault) -> bool) -> Result<(), StoreError> {
        let fault = self.fault.replace(Fault::None);
        if matches(&fault) {
            return Err(StoreError::HostFailure("injected I/O failure".into()));
        }
        self.fault.set(fault);
        Ok(())
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }
    pub fn into_inner(self) -> S {
        self.inner
    }
}

fn visit_family(
    store: &impl Store,
    prefix: &[u8],
    limit: usize,
    visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
) -> Result<(), StoreError> {
    let mut end = prefix.to_vec();
    *end.last_mut().unwrap() += 1;
    store.range(
        Range {
            lo: Bound::Included(prefix),
            hi: Bound::Excluded(&end),
            limit,
            reverse: false,
        },
        visit,
    )
}

pub fn is_order(key: &[u8]) -> bool {
    key.starts_with(b"C\x01") && key.get(6) == Some(&2)
}

impl<S: Store> Store for FaultStore<S> {
    fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        self.read_refusal.take().map_or(Ok(()), Err)?;
        self.fail_once(|fault| matches!(fault, Fault::ReadGet))?;
        self.inner.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, StoreError> {
        self.read_refusal.take().map_or(Ok(()), Err)?;
        self.fail_once(|fault| matches!(fault, Fault::ReadMany))?;
        let fault = self.fault.replace(Fault::None);
        let scan = matches!(fault, Fault::ScanPrimary);
        self.fault.set(fault);
        if let Some(primary) = keys.iter().find(|key| scan && key.starts_with(b"C\x01")) {
            // The store wrapper retains the scan's cost in the same counters.
            let mut found = None;
            visit_family(&self.inner, &primary[..7], usize::MAX, &mut |key, bytes| {
                if key == *primary {
                    found = Some(bytes.to_vec());
                }
                true
            })?;
            return keys
                .iter()
                .map(|key| {
                    if key == primary {
                        Ok(found.clone())
                    } else {
                        self.inner.get(key)
                    }
                })
                .collect();
        }
        self.inner.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StoreError> {
        self.read_refusal.take().map_or(Ok(()), Err)?;
        self.fail_once(|fault| matches!(fault, Fault::ReadRange))?;
        let fault = self.fault.replace(Fault::None);
        if matches!(fault, Fault::WalkHole) && range.reverse {
            // The actual predecessor query still runs after the gratuitous span walk.
            let mut prefix = collection_prefix(MESSAGES).to_vec();
            prefix.push(3);
            visit_family(&self.inner, &prefix, usize::MAX, &mut |_, _| true)?;
        }
        if matches!(fault, Fault::ReadRetiredPrimary)
            && matches!(range.lo, Bound::Included(key) | Bound::Excluded(key) if is_order(key))
        {
            let primary = primary_key(SCHEMA.collection(MESSAGES).unwrap(), &key("0")).unwrap();
            self.inner.get(&primary)?;
        }
        if matches!(fault, Fault::ScanPagePrefix) && !range.reverse {
            if let Bound::Included(key) = range.lo {
                if is_order(key) {
                    visit_family(&self.inner, &key[..7], usize::MAX, &mut |_, _| true)?;
                }
            }
        }
        let skip = matches!(fault, Fault::SkipOpenJob);
        self.fault.set(fault);
        self.inner.range(range, &mut |key, value| {
            if skip && key.starts_with(b"C\x01") && key.get(6) == Some(&4) {
                true
            } else {
                visit(key, value)
            }
        })
    }

    fn commit(&mut self, batch: &WriteBatch, durability: Flush) -> Result<(), StoreError> {
        type Keep<'a> = dyn Fn(&[u8], Option<&[u8]>) -> bool + 'a;
        let select = |keep: &Keep<'_>| {
            WriteBatch::new(
                batch
                    .entries()
                    .filter(|(key, value)| keep(key, *value))
                    .map(|(key, value)| match value {
                        Some(value) => Operation::Put(key.to_vec(), value.to_vec()),
                        None => Operation::Delete(key.to_vec()),
                    }),
            )
            .unwrap()
        };
        match self.fault.replace(Fault::None) {
            Fault::None
            | Fault::ReadGet
            | Fault::ReadMany
            | Fault::ReadRange
            | Fault::Maintain
            | Fault::ScanPrimary
            | Fault::ScanPagePrefix
            | Fault::WalkHole
            | Fault::ReadRetiredPrimary
            | Fault::SkipOpenJob => self.inner.commit(batch, durability),
            Fault::SameMarkGeneration => {
                let head = exact_collection::storage::head_key(CHAT);
                let seq = batch
                    .entries()
                    .find(|(key, _)| *key == head)
                    .unwrap()
                    .1
                    .unwrap();
                let mut rewritten = 0;
                let seeded = WriteBatch::new(batch.entries().map(|(key, value)| {
                    let mut key = key.to_vec();
                    if key.starts_with(b"C\x01") && key.get(6) == Some(&4) {
                        rewritten += 1;
                        key[7..].copy_from_slice(seq);
                    }
                    Operation::Put(key, value.unwrap().to_vec())
                }))?;
                assert_eq!(rewritten, 2);
                self.inner.commit(&seeded, durability)
            }
            Fault::SkipInteriorCut => {
                let cuts: Vec<_> = batch
                    .entries()
                    .filter(|(key, _)| key.get(6) == Some(&3))
                    .collect();
                assert!(cuts.len() > 2, "the refill needs an interior cut");
                let seeded = select(&|key, _| key <= cuts[0].0 || key >= cuts.last().unwrap().0);
                self.inner.commit(&seeded, durability)
            }
            Fault::ConsumePolicySuccessor => {
                let head = exact_collection::storage::head_key(CHAT);
                let number = self
                    .inner
                    .get(&head)?
                    .map_or(0, |bytes| u64::from_be_bytes(bytes.try_into().unwrap()));
                let seeded = WriteBatch::new(
                    batch
                        .entries()
                        .map(|(key, value)| Operation::Put(key.to_vec(), value.unwrap().to_vec()))
                        .chain([Operation::Put(head, (number + 1).to_be_bytes().into())]),
                )?;
                self.inner.commit(&seeded, durability)
            }
            Fault::SkipMaintenance => {
                self.fault.set(Fault::SkipMaintenance);
                self.inner.commit(batch, durability)
            }
            Fault::DrainBeforeCommit => {
                while self.inner.maintain()? {}
                self.inner.commit(batch, durability)
            }
            Fault::Busy => Err(StoreError::Busy),
            Fault::Refuse(error) => Err(error),
            Fault::Partial => {
                let rows = select(&|key, _| key.starts_with(b"C\x01"));
                assert_eq!(rows.entries().count(), 2);
                self.inner.commit(&rows, durability)?;
                Err(StoreError::HostFailure(
                    "cut before the source commit".into(),
                ))
            }
            Fault::Bind => {
                let head = select(&|key, _| key.starts_with(b"S\x01") && key.ends_with(b"head"));
                assert_eq!(head.entries().count(), 1);
                self.inner.commit(&head, durability)?;
                Err(StoreError::Busy)
            }
            Fault::LeaveOrder => {
                assert_eq!(
                    batch
                        .entries()
                        .filter(|(key, v)| is_order(key) && v.is_none())
                        .count(),
                    1
                );
                self.inner.commit(
                    &select(&|key, value| !is_order(key) || value.is_some()),
                    durability,
                )
            }
            Fault::RewriteOrder => {
                let mut old_order = None;
                let mut prefix = collection_prefix(MESSAGES).to_vec();
                prefix.push(2);
                visit_family(&self.inner, &prefix, 1, &mut |key, value| {
                    assert!(is_order(key));
                    old_order = Some(Operation::Put(key.to_vec(), value.to_vec()));
                    false
                })?;
                let operations = batch
                    .entries()
                    .map(|(key, value)| Operation::Put(key.to_vec(), value.unwrap().to_vec()));
                let seeded = WriteBatch::new(operations.chain([old_order.unwrap()])).unwrap();
                self.inner.commit(&seeded, durability)
            }
            Fault::Unknown(installed) => {
                if installed {
                    self.inner.commit(batch, durability)?;
                }
                Err(StoreError::HostFailure("lost the commit result".into()))
            }
        }
    }

    fn maintain(&mut self) -> Result<bool, StoreError> {
        self.fail_once(|fault| matches!(fault, Fault::Maintain))?;
        if matches!(*self.fault.get_mut(), Fault::SkipMaintenance) {
            return Ok(false);
        }
        self.inner.maintain()
    }

    fn space(&self) -> Result<Space, StoreError> {
        self.inner.space()
    }
}

/// Checks physical ownership in both directions, independent of visibility and generation.
pub fn audit_order(schema: &Descriptor<'_>, store: &impl Store) -> Result<(), &'static str> {
    for collection in schema.collections {
        let mut primary = collection_prefix(collection.id).to_vec();
        primary.push(1);
        let mut named = BTreeSet::new();
        let mut fields = BTreeMap::new();
        let mut invalid = false;
        visit_family(store, &primary, usize::MAX, &mut |key, bytes| {
            let mark = exact_collection::storage::marker(collection);
            let record = PrimaryRecord::decode(bytes, mark).unwrap();
            assert_eq!(record.identity.collection, collection.id);
            assert_eq!(primary_key(collection, &record.position.key).unwrap(), key);
            invalid |=
                !named.insert(order_key(collection, &record.position, record.generation).unwrap());
            for summary in &record.apart {
                let field = &collection.fields[summary.slot as usize];
                fields.insert(field_key(key, field.number), (field, *summary));
            }
            true
        })
        .unwrap();
        if invalid {
            return Err("two primaries name one order entry");
        }
        let mut apart = primary.clone();
        apart[6] = 6;
        let mut damaged = false;
        visit_family(store, &apart, usize::MAX, &mut |key, bytes| {
            damaged |= fields.remove(key).is_none_or(|(field, summary)| {
                let fill = field.apart.unwrap().fill;
                fill(field.scalar, &summary, bytes.to_vec()).is_none()
            });
            true
        })
        .unwrap();
        if damaged {
            return Err("a field key is unnamed or differs from its record's summary");
        }
        if !fields.is_empty() {
            return Err("a record's summary names a missing field key");
        }
        let mut order = primary;
        order[6] = 2;
        let mut unexpected = false;
        visit_family(store, &order, usize::MAX, &mut |key, value| {
            assert!(
                value.is_empty(),
                "the order record must have an empty value"
            );
            unexpected |= !named.remove(key);
            true
        })
        .unwrap();
        if unexpected {
            return Err("order entry has no naming primary record");
        }
        if !named.is_empty() {
            return Err("primary record names a missing order entry");
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn check_atomic(fault: Fault, installed: bool) -> Result<(), &'static str> {
    use exact_store_sqlite::SqliteDirectory;
    let dir = tempfile::tempdir().unwrap();
    let open = || SqliteDirectory::open_exclusive(dir.path(), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, FaultStore::new(open())).unwrap();
    let mut input = batch(1, [delta(DeltaEdit::Put(message("a\0", 1.0)))]);
    input.state = SourceState::Advance(Advance {
        expected: vec![],
        next: vec![0, 255],
    });
    let uncertain = !matches!(fault, Fault::None);
    engine.store().fault.set(fault);
    let reply = engine.source_grant(0).apply(&input);
    if uncertain {
        assert_eq!(reply, ApplyReply::Refused(Refusal::HostFailure));
        assert_eq!(engine.resume(CHAT), Err(Refusal::LostAuthority));
        assert_eq!(
            engine.source_grant(0).apply(&input),
            ApplyReply::Refused(Refusal::LostAuthority)
        );
    } else {
        assert!(matches!(reply, ApplyReply::Accepted(_)));
    }
    SqliteDirectory
        .close(engine.into_store().into_inner())
        .unwrap();
    let mut engine = Engine::new(&SCHEMA, open()).unwrap();
    audit_order(&SCHEMA, engine.store()).unwrap();
    let recovered = engine.resume(CHAT).unwrap();
    let row = engine.lookup(MESSAGES, &key("a\0")).unwrap();
    let complete = Resume {
        head: 1,
        tokens: vec![0, 255],
        durable: false,
    };
    let empty = Resume {
        head: 0,
        tokens: vec![],
        durable: false,
    };
    if (row.is_some() && recovered != complete) || (row.is_none() && recovered != empty) {
        return Err("reopened a partial source commit");
    }
    assert_eq!(row, installed.then(|| message("a\0", 1.0)));
    if installed {
        assert_eq!(
            engine.source_grant(0).apply(&input),
            ApplyReply::Repeated(1)
        );
    } else {
        input.deltas = vec![delta(DeltaEdit::Put(message("corrected", 0.0)))];
        assert!(matches!(
            engine.source_grant(0).apply(&input),
            ApplyReply::Accepted(_)
        ));
    }
    SqliteDirectory.close(engine.into_store()).unwrap();
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn source_commit_is_whole_after_reopen() {
    check_atomic(Fault::None, true).unwrap();
    check_atomic(Fault::Unknown(true), true).unwrap();
    check_atomic(Fault::Unknown(false), false).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn seeded_partial_source_commit() {
    let refusal = check_atomic(Fault::Partial, false).unwrap_err();
    assert_eq!(refusal, "reopened a partial source commit");
    println!("{refusal}");
}

fn check_refused_successor(fault: Fault, refusal: Refusal) -> Result<(), &'static str> {
    let dir = exact_store_memory::Directories::default();
    let store = dir.open(std::path::Path::new("refused"), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, FaultStore::new(store)).unwrap();
    let accepted = batch(1, [delta(DeltaEdit::Put(message("old", 0.0)))]);
    assert!(matches!(
        engine.source_grant(0).apply(&accepted),
        ApplyReply::Accepted(_)
    ));
    audit_order(&SCHEMA, engine.store()).unwrap();
    engine.store().fault.set(fault);
    let mut rejected = batch(
        2,
        [
            delta(DeltaEdit::Remove(key("old"))),
            delta(DeltaEdit::Put(message("refused", 0.0))),
        ],
    );
    rejected.state = SourceState::Advance(Advance {
        expected: vec![],
        next: vec![1],
    });
    assert_eq!(
        engine.source_grant(0).apply(&rejected),
        ApplyReply::Refused(refusal)
    );
    audit_order(&SCHEMA, engine.store()).unwrap();
    assert_eq!(
        engine.lookup(MESSAGES, &key("old")).unwrap(),
        Some(message("old", 0.0))
    );
    assert_eq!(engine.lookup(MESSAGES, &key("refused")).unwrap(), None);
    let unchanged = engine.resume(CHAT).unwrap();
    let corrected = batch(2, [delta(DeltaEdit::Put(message("corrected", 0.0)))]);
    if !matches!(
        engine.source_grant(0).apply(&corrected),
        ApplyReply::Accepted(_)
    ) {
        return Err("corrected successor did not commit");
    }
    assert_eq!(
        unchanged,
        Resume {
            head: 1,
            tokens: vec![],
            durable: false,
        }
    );
    assert_eq!(
        engine.source_grant(0).apply(&corrected),
        ApplyReply::Repeated(2)
    );
    assert_eq!(
        engine.lookup(MESSAGES, &key("corrected")).unwrap(),
        Some(message("corrected", 0.0))
    );
    audit_order(&SCHEMA, engine.store()).unwrap();
    Ok(())
}

#[test]
fn definite_store_refusals_preserve_the_successor_and_their_remedies() {
    for (store, refusal) in [
        (StoreError::Busy, Refusal::Busy),
        (StoreError::Full, Refusal::Full),
        (
            StoreError::Superseded {
                requested: 1,
                recorded: 2,
            },
            Refusal::LostAuthority,
        ),
        (StoreError::NotAByteStore, Refusal::IncompatibleStore),
        (
            StoreError::UnsupportedFormat { version: 20 },
            Refusal::IncompatibleStore,
        ),
        (
            StoreError::CannotRecover("test damage".into()),
            Refusal::IncompatibleStore,
        ),
    ] {
        assert!(!refusal.remedy().is_empty());
        check_refused_successor(Fault::Refuse(store), refusal).unwrap();
    }
}

#[test]
fn seeded_refusal_binds_successor() {
    let refusal = check_refused_successor(Fault::Bind, Refusal::Busy).unwrap_err();
    assert_eq!(refusal, "corrected successor did not commit");
    println!("{refusal}");
}

#[test]
fn seeded_move_leaves_old_order_entry() {
    let dir = exact_store_memory::Directories::default();
    let store = dir.open(std::path::Path::new("moved"), 1).unwrap();
    let mut engine = Engine::new(&SCHEMA, FaultStore::new(store)).unwrap();
    assert!(matches!(
        engine
            .source_grant(0)
            .apply(&batch(1, [delta(DeltaEdit::Put(message("a", 0.0)))])),
        ApplyReply::Accepted(_)
    ));
    audit_order(&SCHEMA, engine.store()).unwrap();
    engine.store().fault.set(Fault::LeaveOrder);
    assert!(matches!(
        engine
            .source_grant(0)
            .apply(&batch(2, [delta(DeltaEdit::Put(message("a", 1.0)))])),
        ApplyReply::Accepted(_)
    ));
    let refusal = audit_order(&SCHEMA, engine.store()).unwrap_err();
    assert_eq!(refusal, "order entry has no naming primary record");
    println!("{refusal}");
}

#[test]
fn a_superseded_map_writer_cannot_change_its_prepared_rows() {
    let directory = exact_store_memory::Directories::default();
    let path = std::path::Path::new("superseded");
    let mut old = Engine::new(&SCHEMA, directory.open(path, 1).unwrap()).unwrap();
    let original = batch(
        1,
        [
            delta(DeltaEdit::Put(message("move", 0.0))),
            delta(DeltaEdit::Put(message("remove", 0.0))),
        ],
    );
    assert!(matches!(
        old.source_grant(0).apply(&original),
        ApplyReply::Accepted(_)
    ));
    let mut current = Engine::new(&SCHEMA, directory.open(path, 2).unwrap()).unwrap();
    let mut rejected = batch(
        2,
        [
            delta(DeltaEdit::Put(message("move", 1.0))),
            delta(DeltaEdit::Remove(key("remove"))),
            delta(DeltaEdit::Put(message("new", 0.0))),
        ],
    );
    rejected.state = SourceState::Advance(Advance {
        expected: vec![],
        next: vec![0, 255],
    });
    assert_eq!(
        old.source_grant(0).apply(&rejected),
        ApplyReply::Refused(Refusal::LostAuthority)
    );
    assert_eq!(
        current.resume(CHAT).unwrap(),
        Resume {
            head: 1,
            tokens: vec![],
            durable: false,
        }
    );
    assert_eq!(
        current.lookup(MESSAGES, &key("move")).unwrap(),
        Some(message("move", 0.0))
    );
    assert_eq!(
        current.lookup(MESSAGES, &key("remove")).unwrap(),
        Some(message("remove", 0.0))
    );
    assert_eq!(current.lookup(MESSAGES, &key("new")).unwrap(), None);
    audit_order(&SCHEMA, current.store()).unwrap();
    assert!(matches!(
        current.source_grant(0).apply(&rejected),
        ApplyReply::Accepted(_)
    ));
    audit_order(&SCHEMA, current.store()).unwrap();
}

#[test]
fn host_failures_from_every_read_and_maintenance_fence_the_partition() {
    for fault in [
        Fault::ReadGet,
        Fault::ReadMany,
        Fault::ReadRange,
        Fault::Maintain,
    ] {
        let directory = exact_store_memory::Directories::default();
        let path = std::path::Path::new("host failure");
        let store = directory.open(path, 1).unwrap();
        let mut engine = Engine::new(&SCHEMA, FaultStore::new(store)).unwrap();
        let ticket = engine.source_grant(1).begin_page(MESSAGES, all()).unwrap();
        let peer = engine.source_grant(2).begin_page(ARCHIVE, all()).unwrap();
        let input = batch(1, [delta(DeltaEdit::Put(message("kept", 0.0)))]);
        assert!(matches!(
            engine.source_grant(1).apply(&input),
            ApplyReply::Accepted(_)
        ));
        let operation: fn(&mut Engine<'_, _>) -> Result<(), Refusal> = match fault {
            Fault::ReadGet => {
                |engine: &mut Engine<'_, _>| engine.lookup(MESSAGES, &key("kept")).map(drop)
            }
            Fault::ReadMany => |engine: &mut Engine<'_, _>| engine.resume(CHAT).map(drop),
            Fault::ReadRange => |engine: &mut Engine<'_, _>| {
                engine
                    .coverage(MESSAGES, &all().prefix, &Cut::Low, false)
                    .map(drop)
            },
            Fault::Maintain => |engine: &mut Engine<'_, _>| engine.maintain().map(drop),
            _ => unreachable!(),
        };
        engine.store().fault.set(fault);
        assert_eq!(operation(&mut engine), Err(Refusal::HostFailure));
        assert_eq!(engine.resume(CHAT), Err(Refusal::LostAuthority));
        assert_eq!(
            engine.lookup(MESSAGES, &key("kept")),
            Err(Refusal::LostAuthority)
        );
        assert_eq!(
            engine.source_grant(1).fits_packet(&input, 4096),
            Err(Refusal::LostAuthority)
        );
        assert_eq!(
            engine.source_grant(1).cancel_page(&ticket),
            Err(Refusal::StaleTicket)
        );
        assert_eq!(
            engine.source_grant(2).cancel_page(&peer),
            Err(Refusal::StaleTicket)
        );
        directory.close(engine.into_store().into_inner()).unwrap();
        let reopened = Engine::new(&SCHEMA, directory.open(path, 2).unwrap()).unwrap();
        assert_eq!(reopened.resume(CHAT).unwrap().head, 1);
    }
}
