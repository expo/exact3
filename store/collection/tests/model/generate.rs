use crate::{drive::*, fixture::*, reference::Commit};
use exact_collection_api::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Seed {
    None,
    RefuseBatches,
    NeverMove,
    NoHoleEdges,
    SkipBodyEdit,
}

pub fn schedule(seed: Seed) -> Drive {
    let mut run = Drive::new();
    if seed == Seed::RefuseBatches {
        let batch = batch(
            1,
            [loaded(), delta(DeltaEdit::Put(message("refused", 0.0)))],
        );
        run.run([
            Step::Apply(batch.clone(), Commit::Abort, ApplyReplyKind::Aborted),
            Step::Apply(batch, Commit::Busy, ApplyReplyKind::Busy),
        ]);
        return run;
    }
    run.reference.seed_no_hole = seed == Seed::NoHoleEdges;
    for kind in EditKind::ALL {
        edit_case(&mut run, kind, seed);
        clear(&mut run);
    }
    for kind in EdgeKind::ALL {
        edge_case(&mut run, kind);
    }
    refusal_cases(&mut run);
    run
}

fn submit(run: &mut Drive, edits: impl IntoIterator<Item = Delta>) {
    run.step(apply(run.head() + 1, edits));
}

fn clear(run: &mut Drive) {
    submit(
        run,
        [delta(DeltaEdit::Mark(Mark {
            span: all(),
            coverage: Coverage::Hole,
        }))],
    );
}

fn loaded() -> Delta {
    delta(DeltaEdit::Mark(Mark {
        span: all(),
        coverage: Coverage::Loaded,
    }))
}

fn edit_case(run: &mut Drive, kind: EditKind, seed: Seed) {
    let a = message("a", 0.0);
    let b = message("b\0", 0.0);
    let initial = if kind == EditKind::Insert {
        vec![loaded()]
    } else {
        vec![
            loaded(),
            delta(DeltaEdit::Put(a.clone())),
            delta(DeltaEdit::Put(b)),
        ]
    };
    submit(run, initial);
    run.step(Step::Open(demand(Anchor::Start)));
    run.run(present());
    let edit = match kind {
        EditKind::Insert => DeltaEdit::Put(a),
        EditKind::Delete => DeltaEdit::Remove(key("b\0")),
        EditKind::Move if seed != Seed::NeverMove => DeltaEdit::Put(message("a", 4.0)),
        EditKind::Update if seed != Seed::SkipBodyEdit => {
            let mut changed = Message::from_row(a);
            changed.text.push('\0');
            DeltaEdit::Put(changed.row())
        }
        EditKind::Move | EditKind::Update => DeltaEdit::Put(a),
    };
    submit(run, [delta(edit)]);
    run.run(present());
    run.run([Step::Current, Step::Close]);
}

fn edge_case(run: &mut Drive, kind: EdgeKind) {
    match kind {
        EdgeKind::Hole => {
            clear(run);
            run.step(Step::Open(demand(Anchor::Start)));
            run.run(present());
            run.step(Step::Close);
        }
        EdgeKind::Loading => {
            clear(run);
            run.step(Step::Begin(MESSAGES, all()));
            run.step(Step::Open(demand(Anchor::End)));
            run.run(present());
            run.run([Step::Close, Step::Cancel]);
        }
        EdgeKind::End => {
            clear(run);
            submit(run, [loaded()]);
            run.step(Step::Open(demand(Anchor::Start)));
            run.run(present());
            run.step(Step::Close);
        }
        EdgeKind::Loaded | EdgeKind::Filling => {
            submit(
                run,
                std::iter::once(loaded()).chain(
                    (0..132).map(|n| delta(DeltaEdit::Put(message(&n.to_string(), f64::from(n))))),
                ),
            );
            for (anchor, velocity) in [(Anchor::Start, 8.0), (Anchor::End, -8.0)] {
                let mut demand = demand(anchor);
                demand.velocity_rows_per_second = velocity;
                run.step(Step::Open(demand));
                run.step(Step::Publish([kind == EdgeKind::Filling; 2]));
                run.run([Step::Deliver, Step::Close]);
            }
        }
    }
}

fn refusal_cases(run: &mut Drive) {
    let seq = run.head() + 1;
    run.step(Step::Apply(
        batch(seq + 1, []),
        Commit::Accept,
        ApplyReplyKind::Refused(Refusal::Gap(seq)),
    ));
    run.step(Step::Begin(MESSAGES, all()));
    let ticket = run.ticket().clone();
    run.step(Step::Cancel);
    run.step(Step::Apply(
        batch(
            seq,
            [delta(DeltaEdit::Replace(Page {
                ticket,
                served_position: None,
                rows: vec![],
            }))],
        ),
        Commit::Accept,
        ApplyReplyKind::Refused(Refusal::StaleTicket),
    ));
    submit(
        run,
        (0..260).map(|n| delta(DeltaEdit::Put(message(&n.to_string(), f64::from(n))))),
    );
    let collection = SCHEMA.collection(MESSAGES).unwrap();
    let at = crate::order::attach(collection, message("130", 130.0))
        .unwrap()
        .at;
    let mut center = demand(Anchor::At(at));
    run.step(Step::Open(center.clone()));
    run.run(present());
    run.step(Step::Close);
    center.before = 130;
    center.after = 129;
    run.step(Step::Probe(
        center,
        Refusal::OversizeDemand(DemandSize {
            size: Size {
                actual: 260,
                limit: 256,
            },
            before: 126,
            after: 129,
        }),
    ));
}

pub struct DescriptorCases {
    pub fields: usize,
    pub scalars: [usize; 6],
    pub keys: [usize; 6],
    pub order_by_direction: [[usize; 6]; 2],
}

pub fn descriptor_steps(schema: &Descriptor<'_>) -> (DescriptorCases, Vec<Step>) {
    let mut steps = Vec::new();
    let mut coverage = DescriptorCases {
        fields: 0,
        scalars: [0; 6],
        keys: [0; 6],
        order_by_direction: [[0; 6]; 2],
    };
    for &Source {
        id: source,
        collections,
    } in schema.sources
    {
        let mut head = 0;
        let mut tokens = vec![];
        for &id in collections {
            let Collection {
                id: _,
                holding,
                shape,
                version,
                fields,
                primary,
                order,
                prefix_len,
            } = schema.collection(id).unwrap();
            assert_eq!(*holding, Holding::Windowed);
            assert!(*prefix_len <= order.len());
            let row = Row {
                shape: *shape,
                version: *version,
                fields: fields.iter().map(|f| sample(f.scalar, false)).collect(),
            };
            let extract = |row: &Row| {
                primary
                    .iter()
                    .map(|field| {
                        let index = fields.iter().position(|f| f.number == *field).unwrap();
                        row.fields[index].clone()
                    })
                    .collect::<Key>()
            };
            for (
                slot,
                Field {
                    number,
                    scalar,
                    nullable,
                    ..
                },
            ) in fields.iter().enumerate()
            {
                let mut changed = row.clone();
                changed.fields[slot] = if *nullable {
                    Value::Null
                } else {
                    sample(*scalar, true)
                };
                coverage.fields += 1;
                coverage.scalars[*scalar as usize] += 1;
                if primary.contains(number) {
                    coverage.keys[*scalar as usize] += 1;
                }
                for component in order.iter().filter(|p| p.field == *number) {
                    coverage.order_by_direction[usize::from(component.descending)]
                        [*scalar as usize] += 1;
                }
                head += 1;
                let next = vec![(head & 255) as u8, 0, 255];
                let batch = Batch {
                    source,
                    seq: head,
                    state: SourceState::Advance(Advance {
                        expected: tokens,
                        next: next.clone(),
                    }),
                    durability: Durability::Relaxed,
                    deltas: vec![
                        Delta {
                            collection: id,
                            edit: DeltaEdit::Put(row.clone()),
                        },
                        Delta {
                            collection: id,
                            edit: DeltaEdit::Put(changed.clone()),
                        },
                    ],
                };
                tokens = next;
                for (commit, outcome) in [
                    (Commit::Abort, ApplyReplyKind::Aborted),
                    (Commit::Busy, ApplyReplyKind::Busy),
                    (Commit::Accept, ApplyReplyKind::Accepted),
                    (Commit::Accept, ApplyReplyKind::Repeated),
                ] {
                    steps.push(Step::Apply(batch.clone(), commit, outcome));
                }
                steps.push(Step::Resume(
                    source,
                    Resume {
                        head,
                        tokens: tokens.clone(),
                        durable: false,
                    },
                ));
                let key = extract(&changed);
                steps.push(Step::Lookup(id, key.clone(), Some(changed)));
                head += 1;
                let remove = Delta {
                    collection: id,
                    edit: DeltaEdit::Remove(key.clone()),
                };
                steps.push(Step::Apply(
                    Batch {
                        source,
                        seq: head,
                        state: SourceState::Keep,
                        durability: Durability::Strict,
                        deltas: vec![remove.clone(), remove],
                    },
                    Commit::Accept,
                    ApplyReplyKind::Accepted,
                ));
                steps.push(Step::Lookup(id, key, None));
            }
        }
    }
    (coverage, steps)
}

fn sample(scalar: Scalar, changed: bool) -> Value {
    match scalar {
        Scalar::Unsigned => Value::Unsigned(if changed { 256 } else { 1 }),
        Scalar::Signed => Value::Signed(if changed { -1024 } else { 256 }),
        Scalar::Number => Value::Number(if changed { -10.0 } else { 0.5 }),
        Scalar::Boolean => Value::Boolean(changed),
        Scalar::Text => Value::Text(if changed { "field\0é" } else { "field\0" }.into()),
        Scalar::Bytes => Value::Bytes(if changed {
            vec![0, 255, 1]
        } else {
            vec![0, 255]
        }),
    }
}

pub fn tied() -> (ReferenceFixture, Demand) {
    let mut reference = crate::reference::Reference::new(&SCHEMA, 1);
    let batch = roundtrip(&batch(
        1,
        [
            loaded(),
            delta(DeltaEdit::Put(message("a\0", 1.0))),
            delta(DeltaEdit::Put(message("a", 1.0))),
        ],
    ));
    assert!(
        matches!(reference.apply(batch), ApplyReply::Accepted(_)),
        "accepted batches below floor 1"
    );
    (reference, roundtrip(&demand(Anchor::Start)))
}

type ReferenceFixture = crate::reference::Reference<'static>;

#[derive(Debug)]
pub enum WindowStep {
    Demand(u32),
    Reverse,
    Body(u32),
    Insert(u32),
    Remove(u32),
    Relocate(u32),
    DropAnchor,
    Mark(u32, Coverage),
    Capture(u32),
    LatePage,
    Cancel,
    Reclaim,
    Take,
    Credit,
    Reopen(u32),
}

pub fn window_steps(seed: u64, count: usize) -> impl Iterator<Item = WindowStep> {
    let mut state = seed.wrapping_add(1).wrapping_mul(0x9e3779b97f4a7c15);
    (0..count).map(move |_| {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let bits = state.wrapping_mul(0x2545f4914f6cdd1d);
        let pick = (bits >> 32) as u32;
        match bits % 32 {
            0..=7 => WindowStep::Demand(pick),
            8 => WindowStep::Reverse,
            9..=11 => WindowStep::Body(pick),
            12..=13 => WindowStep::Insert(pick),
            14 => WindowStep::Remove(pick),
            15..=16 => WindowStep::Relocate(pick),
            17 => WindowStep::DropAnchor,
            18 => WindowStep::Mark(pick, Coverage::Hole),
            19 => WindowStep::Mark(pick, Coverage::Loaded),
            20 => WindowStep::Capture(pick),
            21 => WindowStep::LatePage,
            22 => WindowStep::Cancel,
            23 => WindowStep::Reclaim,
            24..=26 => WindowStep::Take,
            27..=30 => WindowStep::Credit,
            _ => WindowStep::Reopen(pick),
        }
    })
}
