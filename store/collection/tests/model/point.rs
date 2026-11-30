use crate::{
    drive::{ApplyReplyKind, Step},
    durable::{audit_order, Fault, FaultStore},
    fixture::*,
    generate::descriptor_steps,
    order::attach,
    reference::{Commit, Reference},
};
use exact_collection::Engine;
use exact_collection_api::*;
use exact_store_api::{Store, StoreDirectory};
use exact_store_memory::Directories;
use std::path::Path;

pub fn compare_backends() {
    for (shape, schema) in [
        ("messages", &SCHEMA),
        ("mixed", &MIXED_SCHEMA),
        ("messages apart", &APART_SCHEMA),
        ("mixed apart", &MIXED_APART_SCHEMA),
    ] {
        let directories = Directories::default();
        let path = Path::new(shape);
        compare(
            "map",
            shape,
            schema,
            || directories.open(path, 1).unwrap(),
            |store| directories.close(store).unwrap(),
        );
        #[cfg(not(target_arch = "wasm32"))]
        {
            use exact_store_sqlite::SqliteDirectory;
            let dir = tempfile::tempdir().unwrap();
            compare(
                "SQLite",
                shape,
                schema,
                || SqliteDirectory::open_exclusive(dir.path(), 1).unwrap(),
                |store| SqliteDirectory.close(store).unwrap(),
            );
        }
    }
}

fn compare<S: Store>(
    backend: &str,
    shape: &str,
    schema: &Descriptor<'_>,
    open: impl Fn() -> S,
    close: impl Fn(S),
) {
    let (cases, mut steps) = descriptor_steps(schema);
    let fields = cases.fields;
    if std::ptr::eq(schema, &SCHEMA) {
        append_numbering_cases(&mut steps);
    }
    let mut reference = Reference::new(schema, 1);
    let mut candidate = Engine::new(schema, FaultStore::new(open())).unwrap();
    let mut accepted = 0;
    let mut repeated = 0;
    let mut refused = 0;
    let mut aborted = 0;
    let mut counts = [0; 6];
    let reopen_at = steps.len() / 2;
    for (index, step) in steps.into_iter().enumerate() {
        match step {
            Step::Apply(batch, commit, _) => {
                // Encode/decode valid inputs. Keep typed invalid inputs for the core's own refusal.
                let batch = match encode(schema, &batch) {
                    Ok(bytes) => decode(schema, &bytes).unwrap(),
                    Err(_) => batch,
                };
                let expected = reference.apply_with(batch.clone(), commit);
                let actual = match commit {
                    Commit::Accept => candidate.source_grant(0).apply(&batch),
                    // A host that aborts before posting leaves the engine untouched.
                    Commit::Abort => ApplyReply::Refused(Refusal::Aborted),
                    Commit::Busy => {
                        candidate.store().fault.set(Fault::Busy);
                        candidate.source_grant(0).apply(&batch)
                    }
                    Commit::LoseReply { .. } | Commit::HostFailure { .. } => {
                        unreachable!("point schedule has no lost reply")
                    }
                };
                assert_eq!(
                    roundtrip_with(schema, &actual),
                    expected,
                    "{backend} step {index}"
                );
                match actual {
                    ApplyReply::Accepted(Ack { counts: c, .. }) => {
                        accepted += 1;
                        for (sum, n) in counts.iter_mut().zip([
                            c.inserted,
                            c.edited,
                            c.moved,
                            c.identical,
                            c.absent,
                            c.removed,
                        ]) {
                            *sum += n;
                        }
                    }
                    ApplyReply::Repeated(_) => repeated += 1,
                    ApplyReply::Refused(Refusal::Aborted) => aborted += 1,
                    ApplyReply::Refused(_) => refused += 1,
                }
                for Delta { collection, edit } in batch.deltas {
                    let key = match edit {
                        DeltaEdit::Put(row) => schema
                            .collection(collection)
                            .ok()
                            .and_then(|c| attach(c, row).ok())
                            .map(|p| p.at.position.key),
                        DeltaEdit::Remove(key) => Some(key),
                        DeltaEdit::Replace(_) | DeltaEdit::Mark(_) => unreachable!("future slices"),
                    };
                    if let Some(key) = key {
                        compare_lookup(&candidate, &reference, collection, &key);
                    }
                }
            }
            Step::Resume(source, expected) => {
                assert_eq!(candidate.resume(source).unwrap(), expected);
            }
            Step::Lookup(collection, key, expected) => {
                assert_eq!(candidate.lookup(collection, &key).unwrap(), expected);
            }
            Step::Counts(_)
            | Step::Probe(..)
            | Step::Begin(..)
            | Step::Cancel
            | Step::Open(_)
            | Step::Move(_)
            | Step::Current
            | Step::Publish(_)
            | Step::Deliver
            | Step::Close => unreachable!("future slices"),
        }
        if index == reopen_at {
            while candidate.maintain().unwrap() {}
            close(candidate.into_store().into_inner());
            candidate = Engine::new(schema, FaultStore::new(open())).unwrap();
            reference.reopen(0);
            for (&collection, rows) in &reference.state.collections {
                for key in rows.live.keys() {
                    compare_lookup(&candidate, &reference, collection, &key.0);
                }
            }
        }
        for source in schema.sources {
            assert_eq!(
                candidate.resume(source.id).as_ref(),
                reference.resume(source.id).as_ref().copied(),
                "{backend} step {index}"
            );
        }
        audit_order(schema, candidate.store()).unwrap();
    }
    assert!(accepted >= 2 * fields && repeated >= fields && refused >= fields && aborted == fields);
    assert!(counts.into_iter().all(|count| count > 0));
    println!("{backend} {shape}: {fields} field changes, {accepted} accepted, {repeated} repeated, {refused} refused, {aborted} unposted aborts; ack totals {counts:?}");
    if std::ptr::eq(schema, &SCHEMA) {
        crate::bounds::compare_limit_cases(backend, &mut candidate, &mut reference);
    }
    close(candidate.into_store().into_inner());
}

fn compare_lookup<S: Store>(
    candidate: &Engine<'_, S>,
    reference: &Reference<'_>,
    collection: CollectionId,
    key: &[Value],
) {
    assert_eq!(
        candidate.lookup(collection, key),
        reference
            .lookup(collection, key.to_vec())
            .map(|value| value.map(|p| p.row.clone())),
    );
}

fn append_numbering_cases(steps: &mut Vec<Step>) {
    // The descriptor schedule leaves CHAT at 20 with tokens from its last Advance at 19.
    let valid = batch(
        21,
        [
            delta(DeltaEdit::Put(message("tie\0", 0.0))),
            delta(DeltaEdit::Put(message("tie", 0.0))),
            delta(DeltaEdit::Put(message("tie\0", -0.0))),
            delta(DeltaEdit::Remove(key("tie"))),
            delta(DeltaEdit::Remove(key("tie"))),
        ],
    );
    let mut shape = message("wrong", 0.0);
    shape.version += 1;
    let mut fields = message("wrong", 0.0);
    fields.fields.pop();
    let mut kind = message("wrong", 0.0);
    kind.fields[4] = Value::Boolean(false);
    let mut inputs = vec![
        Batch {
            source: 99,
            ..valid.clone()
        },
        Batch {
            seq: 22,
            ..valid.clone()
        },
        Batch {
            seq: 0,
            ..valid.clone()
        },
        Batch {
            state: SourceState::Advance(Advance {
                expected: vec![],
                next: vec![42],
            }),
            ..valid.clone()
        },
    ];
    for invalid in [
        Delta {
            collection: OTHER_MESSAGES,
            edit: DeltaEdit::Put(message("wrong", 0.0)),
        },
        Delta {
            collection: 99,
            edit: DeltaEdit::Remove(key("wrong")),
        },
        delta(DeltaEdit::Put(shape)),
        delta(DeltaEdit::Put(fields)),
        delta(DeltaEdit::Put(kind)),
        delta(DeltaEdit::Put(message("wrong", f64::INFINITY))),
        delta(DeltaEdit::Remove(vec![Value::Boolean(true)])),
    ] {
        let mut input = valid.clone();
        input.deltas.push(invalid);
        inputs.push(input);
    }
    inputs.push(valid.clone());
    inputs.push(Batch {
        deltas: vec![],
        ..valid
    });
    steps.extend(
        inputs
            .into_iter()
            .map(|input| Step::Apply(input, Commit::Accept, ApplyReplyKind::Accepted)),
    );
}
