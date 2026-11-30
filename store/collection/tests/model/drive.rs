use crate::{
    consumer::Consumer,
    fixture::*,
    order::{attach, contains, LogicalKey},
    reference::{Commit, Reference},
};
use exact_collection_api::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    Delete,
    Move,
    Update,
}

impl EditKind {
    pub const ALL: [Self; 4] = [Self::Insert, Self::Delete, Self::Move, Self::Update];
    fn of(edit: &Edit) -> Self {
        match edit {
            Edit::Insert(Insert { index: _, row: _ }) => Self::Insert,
            Edit::Delete(Delete {
                index: _,
                identity: _,
            }) => Self::Delete,
            Edit::Move(Move {
                from: _,
                to: _,
                at: _,
            }) => Self::Move,
            Edit::Update(Update { index: _, row: _ }) => Self::Update,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Loaded,
    Filling,
    Loading,
    Hole,
    End,
}

impl EdgeKind {
    pub const ALL: [Self; 5] = [
        Self::Loaded,
        Self::Filling,
        Self::Loading,
        Self::Hole,
        Self::End,
    ];
    fn of(edge: &Edge) -> Self {
        let Edge { state, cut: _ } = edge;
        match state {
            EdgeState::Loaded => Self::Loaded,
            EdgeState::Filling => Self::Filling,
            EdgeState::Loading => Self::Loading,
            EdgeState::Hole => Self::Hole,
            EdgeState::End => Self::End,
        }
    }
}

#[derive(Debug, Default)]
pub struct Observed {
    pub batches: usize,
    pub edits: [usize; 4],
    pub edges: [[usize; 5]; 2],
    pub at_anchors: usize,
    pub gap: usize,
    pub stale_ticket: usize,
    pub oversize_demand: usize,
}

impl Observed {
    fn receipt(&mut self, receipt: &Receipt) {
        if let Changes::Edit(edits) = &receipt.changes {
            for edit in edits {
                self.edits[EditKind::of(edit) as usize] += 1;
            }
        }
        for (side, edge) in [&receipt.low, &receipt.high].into_iter().enumerate() {
            self.edges[side][EdgeKind::of(edge) as usize] += 1;
        }
    }

    pub fn floors(&self) -> Result<(), Vec<String>> {
        let mut missing = Vec::new();
        if self.batches < 1 {
            missing.push("accepted batches below floor 1".into());
        }
        for kind in EditKind::ALL {
            if self.edits[kind as usize] < 1 {
                missing.push(format!("{kind:?} receipt edits below floor 1"));
            }
        }
        for kind in EdgeKind::ALL {
            for (index, side) in ["low", "high"].into_iter().enumerate() {
                if self.edges[index][kind as usize] < 1 {
                    missing.push(format!("{side} {kind:?} edges below floor 1"));
                }
            }
        }
        for (name, count) in [
            ("At anchors", self.at_anchors),
            ("Gap refusals", self.gap),
            ("StaleTicket refusals", self.stale_ticket),
            ("OversizeDemand refusals", self.oversize_demand),
        ] {
            if count == 0 {
                missing.push(format!("{name} below floor 1"));
            }
        }
        if missing.is_empty() {
            Ok(())
        } else {
            Err(missing)
        }
    }
}

pub enum Step {
    Apply(Batch, Commit, ApplyReplyKind),
    Resume(SourceId, Resume),
    Lookup(CollectionId, Key, Option<Row>),
    Counts(Counts),
    Probe(Demand, Refusal),
    Begin(CollectionId, Span),
    Cancel,
    Open(Demand),
    Move(Demand),
    Current,
    Publish([bool; 2]),
    Deliver,
    Close,
}

#[derive(Clone, Debug)]
pub enum ApplyReplyKind {
    Accepted,
    Repeated,
    Aborted,
    Busy,
    Refused(Refusal),
}

struct Lease {
    id: u64,
    generation: u64,
    demand: Demand,
    presented: Consumer,
    selection: Option<(CollectionId, Key)>,
    outstanding: Option<Receipt>,
}

pub struct Drive {
    pub reference: Reference<'static>,
    pub observed: Observed,
    lease: Option<Lease>,
    last_lease: u64,
    ticket: Option<Ticket>,
    issued: BTreeMap<(CollectionId, LogicalKey), Option<Row>>,
    last_counts: Option<Counts>,
}

impl Drive {
    pub fn new() -> Self {
        Self::with_schema(&SCHEMA)
    }

    pub fn with_schema(schema: &'static Descriptor<'static>) -> Self {
        Self {
            reference: Reference::new(schema, 1),
            observed: Observed::default(),
            lease: None,
            last_lease: 0,
            ticket: None,
            issued: BTreeMap::new(),
            last_counts: None,
        }
    }

    pub fn ticket(&self) -> &Ticket {
        self.ticket.as_ref().unwrap()
    }

    pub fn head(&self) -> u64 {
        self.reference.resume(CHAT).unwrap().head
    }

    pub fn presented_anchor(&self) -> &Located {
        self.lease
            .as_ref()
            .unwrap()
            .presented
            .answer()
            .unwrap()
            .anchor
            .as_ref()
            .unwrap()
    }

    pub fn run(&mut self, steps: impl IntoIterator<Item = Step>) {
        for step in steps {
            self.step(step);
        }
    }

    pub fn step(&mut self, step: Step) {
        match step {
            Step::Apply(batch, commit, expected) => {
                let original = self.reference.state.clone();
                let schema = self.reference.schema;
                self.last_counts = None;
                let response = roundtrip_with(
                    schema,
                    &self
                        .reference
                        .apply_with(roundtrip_with(schema, &batch), commit),
                );
                match (response, expected) {
                    (ApplyReply::Accepted(ack), ApplyReplyKind::Accepted) => {
                        self.observed.batches += 1;
                        assert_eq!(ack.seq, batch.seq);
                        assert_eq!(ack.durability, batch.durability);
                        self.last_counts = Some(ack.counts);
                        self.record_issued(&batch);
                        if let Some(lease) = self.lease.as_mut() {
                            track_anchor(&self.reference, &mut lease.demand);
                        }
                    }
                    (ApplyReply::Repeated(head), ApplyReplyKind::Repeated) => {
                        assert_eq!(head, original.heads[&batch.source].head);
                        assert_eq!(self.reference.state, original);
                    }
                    (ApplyReply::Refused(Refusal::Aborted), ApplyReplyKind::Aborted) => {
                        assert_eq!(self.reference.state, original);
                    }
                    (ApplyReply::Refused(Refusal::Busy), ApplyReplyKind::Busy) => {
                        let mut expected = original;
                        for head in expected.heads.values_mut() {
                            head.durable = false;
                        }
                        assert_eq!(self.reference.state, expected);
                    }
                    (ApplyReply::Refused(actual), ApplyReplyKind::Refused(expected)) => {
                        assert_eq!(actual, expected);
                        assert_eq!(self.reference.state, original);
                        match actual {
                            Refusal::Gap(_) => self.observed.gap += 1,
                            Refusal::StaleTicket => self.observed.stale_ticket += 1,
                            _ => {}
                        }
                    }
                    (reply, expected) => {
                        panic!("source replied {reply:?} for expected {expected:?}")
                    }
                }
                let committed = self.reference.resume(batch.source).unwrap();
                assert_eq!(roundtrip_with(schema, committed), *committed);
                self.check_lookups(|id, key| self.reference.lookup(id, key))
                    .unwrap();
            }
            Step::Resume(source, expected) => {
                assert_eq!(roundtrip(self.reference.resume(source).unwrap()), expected)
            }
            Step::Lookup(collection, key, expected) => {
                let actual = self
                    .reference
                    .lookup(collection, key.clone())
                    .unwrap()
                    .map(|p| p.row.clone());
                assert_eq!(actual, expected);
                self.issued.insert((collection, LogicalKey(key)), expected);
            }
            Step::Counts(expected) => assert_eq!(self.last_counts.take(), Some(expected)),
            Step::Probe(demand, expected) => {
                let original = self.reference.state.clone();
                let actual = self
                    .reference
                    .window(&roundtrip(&demand), [false; 2])
                    .unwrap_err();
                assert_eq!(roundtrip(&actual), expected);
                assert_eq!(self.reference.state, original);
                if matches!(actual, Refusal::OversizeDemand(_)) {
                    self.observed.oversize_demand += 1;
                }
            }
            Step::Begin(collection, span) => {
                self.ticket = Some(roundtrip(&self.reference.begin(collection, span).unwrap()))
            }
            Step::Cancel => self.reference.cancel(&self.ticket.take().unwrap()).unwrap(),
            Step::Open(demand) => self.open(demand).unwrap(),
            Step::Move(demand) => {
                let lease = self.lease.as_mut().unwrap();
                lease.generation += 1;
                lease.demand = roundtrip(&demand);
                track_anchor(&self.reference, &mut lease.demand);
            }
            Step::Current => {
                let lease = self.lease.as_ref().unwrap();
                assert!(lease.outstanding.is_none());
                let ready = lease.presented.answer().expect("presented run");
                let cold = self.reference.window(&lease.demand, [false; 2]).unwrap();
                assert_eq!((&ready.rows, &ready.anchor), (&cold.rows, &cold.anchor));
            }
            Step::Publish(filling) => self.publish(filling),
            Step::Deliver => self.deliver(),
            Step::Close => {
                assert!(self.lease.take().is_some());
            }
        }
    }

    fn record_issued(&mut self, batch: &Batch) {
        let mut holes = Vec::new();
        for delta in &batch.deltas {
            let collection = self.reference.schema.collection(delta.collection).unwrap();
            match &delta.edit {
                DeltaEdit::Put(row) => {
                    let key = attach(collection, row.clone()).unwrap().at.identity.key;
                    self.issued
                        .insert((collection.id, LogicalKey(key)), Some(row.clone()));
                }
                DeltaEdit::Remove(key) => {
                    self.issued
                        .insert((collection.id, LogicalKey(key.clone())), None);
                }
                DeltaEdit::Mark(Mark {
                    span,
                    coverage: Coverage::Hole,
                }) => holes.push((collection, span)),
                DeltaEdit::Mark(Mark {
                    coverage: Coverage::Loaded,
                    ..
                }) => {}
                // Page schedules supply their own settled lookup expectations.
                DeltaEdit::Replace(_) => self.issued.retain(|(id, _), _| *id != collection.id),
            }
        }
        for (collection, span) in holes {
            for ((id, _), expected) in &mut self.issued {
                if *id == collection.id
                    && expected.as_ref().is_some_and(|row| {
                        let at = attach(collection, row.clone()).unwrap().at;
                        contains(collection, span, &at.position)
                    })
                {
                    *expected = None;
                }
            }
        }
    }

    fn check_lookups<'a>(
        &'a self,
        lookup: impl Fn(CollectionId, Key) -> Result<Option<&'a Presented>, Refusal>,
    ) -> Result<(), &'static str> {
        for ((id, key), expected) in &self.issued {
            let actual = lookup(*id, key.0.clone()).map_err(|_| "lookup refused an issued key")?;
            match (actual, expected) {
                (Some(_), None) => return Err("lookup exposed a hidden or absent row"),
                (actual, expected) if actual.map(|p| &p.row) != expected.as_ref() => {
                    return Err("lookup differs from the issued row");
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn open(&mut self, demand: Demand) -> Result<(), Refusal> {
        if self.lease.is_some() {
            return Err(Refusal::LeaseExists);
        }
        self.last_lease += 1;
        let mut demand = roundtrip(&demand);
        track_anchor(&self.reference, &mut demand);
        if matches!(demand.anchor, Anchor::At(_)) {
            self.observed.at_anchors += 1;
        }
        self.lease = Some(Lease {
            id: self.last_lease,
            generation: 1,
            demand,
            presented: Consumer::default(),
            selection: None,
            outstanding: None,
        });
        Ok(())
    }

    fn publish(&mut self, filling: [bool; 2]) {
        let lease = self.lease.as_mut().unwrap();
        if lease.outstanding.is_some() {
            return;
        }
        let answer = self.reference.window(&lease.demand, filling).unwrap();
        let selection = (lease.demand.collection, lease.demand.prefix.clone());
        let recognized = lease
            .presented
            .answer()
            .filter(|_| lease.selection.as_ref() == Some(&selection));
        if recognized.is_some_and(|prior| {
            (&prior.rows, &prior.anchor, &prior.low, &prior.high)
                == (&answer.rows, &answer.anchor, &answer.low, &answer.high)
        }) {
            return;
        }
        let base = lease.presented.base();
        let view = (lease.id, lease.generation, base);
        let receipt = roundtrip(
            &self
                .reference
                .delivery(&lease.demand, &answer, recognized, view),
        );
        let mut consumer = lease.presented.clone();
        consumer
            .apply(
                receipt.clone(),
                (self.reference.grant, lease.id, lease.generation),
                &lease.demand,
                base + 1,
            )
            .unwrap();
        let mut cold = Consumer::default();
        let cold_answer = self.reference.window(&lease.demand, filling).unwrap();
        let cold_receipt = self.reference.delivery(
            &lease.demand,
            &cold_answer,
            None,
            (lease.id, lease.generation, 0),
        );
        cold.apply(
            roundtrip(&cold_receipt),
            (self.reference.grant, lease.id, lease.generation),
            &lease.demand,
            1,
        )
        .unwrap();
        assert_eq!(consumer.answer(), cold.answer());
        assert_eq!(consumer.answer(), Some(&answer));
        lease.outstanding = Some(receipt);
    }

    fn deliver(&mut self) {
        let lease = self.lease.as_mut().unwrap();
        let Some(receipt) = lease.outstanding.take() else {
            return;
        };
        let before = lease.presented.clone();
        let expected_next = lease.presented.base() + 1;
        let apply = lease.presented.apply(
            receipt.clone(),
            (self.reference.grant, lease.id, lease.generation),
            &lease.demand,
            expected_next,
        );
        if receipt.generation != lease.generation {
            assert_eq!(apply, Err("receipt is superseded"));
            assert_eq!(lease.presented, before);
        } else {
            apply.unwrap();
            self.observed.receipt(&receipt);
            lease.selection = Some((receipt.collection, receipt.prefix));
        }
    }
}

fn track_anchor(reference: &Reference<'_>, demand: &mut Demand) {
    if let Anchor::At(anchor) = &mut demand.anchor {
        if let Ok(Some(row)) = reference.lookup(demand.collection, anchor.identity.key.clone()) {
            if row.at.position.order.starts_with(&demand.prefix) {
                anchor.position = row.at.position.clone();
            }
        }
    }
}

pub fn apply(seq: u64, edits: impl IntoIterator<Item = Delta>) -> Step {
    Step::Apply(batch(seq, edits), Commit::Accept, ApplyReplyKind::Accepted)
}

pub fn present() -> [Step; 2] {
    [Step::Publish([false; 2]), Step::Deliver]
}

#[test]
fn superseded_credit_reversal_and_close_keep_the_presented_base() {
    let mut run = Drive::new();
    let initial = batch(
        1,
        [
            delta(DeltaEdit::Mark(Mark {
                span: all(),
                coverage: Coverage::Loaded,
            })),
            delta(DeltaEdit::Put(message("x\0", 1.0))),
            delta(DeltaEdit::Put(message("y", 2.0))),
        ],
    );
    run.run([
        Step::Apply(initial, Commit::Accept, ApplyReplyKind::Accepted),
        Step::Open(demand(Anchor::Start)),
    ]);
    assert_eq!(run.open(demand(Anchor::Start)), Err(Refusal::LeaseExists));
    run.run(present());
    let original = run.lease.as_ref().unwrap().presented.clone();
    let mut end = demand(Anchor::End);
    end.velocity_rows_per_second = -100.0;
    run.step(Step::Move(end.clone()));
    run.step(Step::Publish([false; 2]));
    let obsolete = run.lease.as_ref().unwrap().outstanding.clone().unwrap();
    run.step(apply(2, [delta(DeltaEdit::Remove(key("y")))]));
    let mut start = demand(Anchor::Start);
    start.velocity_rows_per_second = 100.0;
    run.step(Step::Move(start.clone()));
    run.step(Step::Publish([false; 2]));
    assert_eq!(
        run.lease.as_ref().unwrap().outstanding,
        Some(obsolete.clone())
    );
    run.step(Step::Deliver);
    assert_eq!(run.lease.as_ref().unwrap().presented, original);
    run.run(present());
    let presented = &run.lease.as_ref().unwrap().presented;
    assert_eq!(presented.base(), original.base() + 1);
    assert_eq!(
        presented.answer().unwrap().rows[0].at.identity.key,
        key("x\0")
    );
    run.step(Step::Current);

    run.step(Step::Publish([false; 2]));
    assert!(run.lease.as_ref().unwrap().outstanding.is_none());
    run.step(Step::Close);
    run.step(Step::Open(start));
    let active = run.lease.as_mut().unwrap();
    assert_eq!(
        active.presented.apply(
            obsolete,
            (run.reference.grant, active.id, active.generation),
            &active.demand,
            1
        ),
        Err("receipt is superseded")
    );
    run.run(present());
    assert_eq!(run.lease.as_ref().unwrap().presented.base(), 1);
}

#[test]
fn a_consumer_rejects_the_wrong_base_then_accepts_one_cold_repair() {
    let (reference, demand) = crate::generate::tied();
    let answer = reference.window(&demand, [false; 2]).unwrap();
    let mut consumer = Consumer::default();
    let missing = reference.receipt(&demand, &answer, Some(&answer), 1);
    assert_eq!(
        consumer.apply(roundtrip(&missing), (1, 1, 1), &demand, 1),
        Err("receipt base differs")
    );
    assert_eq!(consumer, Consumer::default());
    let repair = reference.receipt(&demand, &answer, None, consumer.base());
    consumer
        .apply(roundtrip(&repair), (1, 1, 1), &demand, 1)
        .unwrap();
    assert_eq!(consumer.answer(), Some(&answer));
}

#[test]
fn seeded_foreign_receipt_is_refused() {
    let (reference, demand) = crate::generate::tied();
    // Both empty resets validate on the wire.
    let another_collection = Demand {
        collection: ARCHIVE,
        ..demand.clone()
    };
    let another_prefix = Demand {
        prefix: key("different room"),
        ..demand.clone()
    };
    for other in [another_collection, another_prefix] {
        let answer = reference.window(&other, [false; 2]).unwrap();
        let receipt = roundtrip(&reference.receipt(&other, &answer, None, 0));
        let mut consumer = Consumer::default();
        assert_eq!(
            consumer.apply(receipt, (1, 1, 1), &demand, 1),
            Err("receipt selection differs")
        );
        assert_eq!(consumer, Consumer::default());
    }
}

#[test]
fn seeded_receipt_revision_jump_is_refused() {
    let (reference, demand) = crate::generate::tied();
    let answer = reference.window(&demand, [false; 2]).unwrap();
    let mut receipt = reference.receipt(&demand, &answer, None, 0);
    receipt.next += 1;
    let mut consumer = Consumer::default();
    assert_eq!(
        consumer.apply(roundtrip(&receipt), (1, 1, 1), &demand, 1),
        Err("receipt revision differs")
    );
    assert_eq!(consumer, Consumer::default());
}

#[test]
fn seeded_lookup_returns_a_hidden_row() {
    let mut run = Drive::new();
    let row = message("hidden", 0.0);
    let hidden = crate::order::attach(SCHEMA.collection(MESSAGES).unwrap(), row.clone()).unwrap();
    run.run([
        apply(1, [delta(DeltaEdit::Put(row))]),
        apply(
            2,
            [delta(DeltaEdit::Mark(Mark {
                span: all(),
                coverage: Coverage::Hole,
            }))],
        ),
    ]);
    assert_eq!(
        run.check_lookups(|collection, key| {
            if collection == MESSAGES && key == hidden.at.identity.key {
                Ok(Some(&hidden))
            } else {
                run.reference.lookup(collection, key)
            }
        }),
        Err("lookup exposed a hidden or absent row")
    );
}

#[test]
fn seeded_lookup_returns_a_stale_body() {
    let mut run = Drive::new();
    let row = message("stale", 0.0);
    let mut newer = row.clone();
    newer.fields[4] = Value::Text("changed".into());
    run.run([
        apply(1, [delta(DeltaEdit::Put(row.clone()))]),
        apply(2, [delta(DeltaEdit::Put(newer))]),
    ]);
    run.reference
        .state
        .collections
        .get_mut(&MESSAGES)
        .unwrap()
        .live
        .get_mut(&LogicalKey(key("stale")))
        .unwrap()
        .0
        .row = row;
    assert_eq!(
        run.check_lookups(|id, key| run.reference.lookup(id, key)),
        Err("lookup differs from the issued row")
    );
}

#[test]
fn drive_checks_all_six_counts_on_point_page_and_hole_edits() {
    let mut run = Drive::new();
    let a = message("a", 1.0);
    let b = message("b", 2.0);
    let old = message("omitted", 3.0);
    run.run([
        apply(
            1,
            [a.clone(), b.clone(), old.clone()].map(|row| delta(DeltaEdit::Put(row))),
        ),
        Step::Counts(Counts {
            inserted: 3,
            edited: 0,
            moved: 0,
            identical: 0,
            absent: 0,
            removed: 0,
        }),
        apply(2, [delta(DeltaEdit::Remove(key("a")))]),
        Step::Counts(Counts {
            inserted: 0,
            edited: 0,
            moved: 0,
            identical: 0,
            absent: 0,
            removed: 1,
        }),
        apply(3, [delta(DeltaEdit::Remove(key("a")))]),
        Step::Counts(Counts {
            inserted: 0,
            edited: 0,
            moved: 0,
            identical: 0,
            absent: 1,
            removed: 0,
        }),
        Step::Begin(MESSAGES, all()),
        apply(4, [delta(DeltaEdit::Put(b.clone()))]),
        Step::Counts(Counts {
            inserted: 0,
            edited: 0,
            moved: 0,
            identical: 1,
            absent: 0,
            removed: 0,
        }),
    ]);
    let mut offered = b.clone();
    offered.fields[4] = Value::Text("server body protected by later local change".into());
    let page = Page {
        ticket: run.ticket().clone(),
        served_position: None,
        rows: vec![offered],
    };
    run.run([
        apply(5, [delta(DeltaEdit::Replace(page))]),
        Step::Counts(Counts {
            inserted: 0,
            edited: 0,
            moved: 0,
            identical: 0,
            absent: 0,
            removed: 1,
        }),
        Step::Lookup(MESSAGES, key("b"), Some(b)),
        Step::Lookup(MESSAGES, key("omitted"), None),
    ]);
    let mut moved = message("b", 0.0);
    moved.fields[4] = Value::Text("moved and edited".into());
    run.run([
        apply(6, [delta(DeltaEdit::Put(moved))]),
        Step::Counts(Counts {
            inserted: 0,
            edited: 0,
            moved: 1,
            identical: 0,
            absent: 0,
            removed: 0,
        }),
        apply(
            7,
            [
                delta(DeltaEdit::Put(a)),
                delta(DeltaEdit::Mark(Mark {
                    span: all(),
                    coverage: Coverage::Hole,
                })),
                delta(DeltaEdit::Remove(key("b"))),
            ],
        ),
        Step::Counts(Counts {
            inserted: 0,
            edited: 0,
            moved: 0,
            identical: 0,
            absent: 0,
            removed: 1,
        }),
        Step::Lookup(MESSAGES, key("a"), None),
        Step::Lookup(MESSAGES, key("b"), None),
        Step::Begin(MESSAGES, all()),
    ]);
    let page = Page {
        ticket: run.ticket().clone(),
        served_position: None,
        rows: vec![message("page-hidden", 4.0)],
    };
    run.run([
        apply(
            8,
            [
                delta(DeltaEdit::Replace(page)),
                delta(DeltaEdit::Mark(Mark {
                    span: all(),
                    coverage: Coverage::Hole,
                })),
            ],
        ),
        Step::Counts(Counts::default()),
        Step::Lookup(MESSAGES, key("page-hidden"), None),
    ]);
}
