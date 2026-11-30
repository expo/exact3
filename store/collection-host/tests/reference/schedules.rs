//! Browser inputs and expected answers from the native collection reference.
#![allow(dead_code)]

#[path = "../../../collection/tests/model/consumer.rs"]
mod consumer;
#[path = "../../../collection/tests/model/drive.rs"]
mod drive;
#[path = "../../../collection/tests/model/fixture.rs"]
mod fixture;
#[path = "../../../collection/tests/model/generate.rs"]
mod generate;
#[path = "../../../collection/tests/model/order.rs"]
mod order;
#[path = "../../../collection/tests/model/price.rs"]
mod price;
#[path = "../../../collection/tests/model/reference.rs"]
mod reference;
#[path = "../../src/schema.rs"]
mod schema;
#[path = "../../../collection/tests/model/window.rs"]
mod window;

use consumer::Consumer;
use exact_collection_api::*;
use reference::Reference;
use schema::SCHEMA;

const SOURCE: u32 = 1;
const COLLECTION: u32 = 1;
const GRANT: u64 = 17;

fn wire(value: &impl Wire) -> Vec<u8> {
    let mut bytes = Vec::new();
    value.write(&mut bytes).unwrap();
    bytes
}

fn record(value: &impl Record) -> Vec<u8> {
    encode(&SCHEMA, value).unwrap()
}

fn row(id: u64, body: u8) -> Row {
    Row {
        shape: 1,
        version: 1,
        fields: vec![Value::Unsigned(id), Value::Bytes(vec![body, 0])],
    }
}

fn key(id: u64) -> Key {
    vec![Value::Unsigned(id)]
}

fn at(id: u64) -> Located {
    order::attach(SCHEMA.collection(COLLECTION).unwrap(), row(id, 0))
        .unwrap()
        .at
}

fn span(lo: Cut, hi: Cut) -> Span {
    Span {
        prefix: vec![],
        lo,
        hi,
    }
}

fn delta(edit: DeltaEdit) -> Delta {
    Delta {
        collection: COLLECTION,
        edit,
    }
}

struct Schedule {
    reference: Reference<'static>,
    cuts: Vec<Cut>,
    ids: Vec<u64>,
    steps: Vec<String>,
    accepted: usize,
}

impl Schedule {
    fn new(ids: &[u64], cuts: &[Cut]) -> Self {
        Self {
            reference: Reference::new(&SCHEMA, GRANT),
            cuts: cuts.to_vec(),
            ids: ids.to_vec(),
            steps: vec![],
            accepted: 0,
        }
    }

    fn request(&mut self, op: &str, input: Vec<u8>, answer: Option<Vec<u8>>) {
        self.steps.push(format!(
            "[{op:?},{input:?},{}]",
            answer.map_or("null".into(), |bytes| format!("{bytes:?}"))
        ));
    }

    fn inspect(&mut self) {
        self.request(
            "resume",
            vec![],
            Some(record(self.reference.resume(SOURCE).unwrap())),
        );
        for id in self.ids.clone() {
            let key = key(id);
            let row = self
                .reference
                .lookup(COLLECTION, key.clone())
                .unwrap()
                .map(|row| row.row.clone());
            self.request("lookup", wire(&key), Some(wire(&row)));
        }
        let collection = SCHEMA.collection(COLLECTION).unwrap();
        for cut in self.cuts.clone() {
            for before in [true, false] {
                let loaded = self.reference.state.collections[&COLLECTION]
                    .intervals
                    .iter()
                    .any(|span| {
                        let left = order::cut_cmp(collection, &span.lo, &cut);
                        let right = order::cut_cmp(collection, &cut, &span.hi);
                        if before {
                            left.is_lt() && right.is_le()
                        } else {
                            left.is_le() && right.is_lt()
                        }
                    });
                let coverage = if loaded {
                    Coverage::Loaded
                } else {
                    Coverage::Hole
                };
                let mut input = wire(&Vec::<Value>::new());
                cut.write(&mut input).unwrap();
                before.write(&mut input).unwrap();
                self.request("coverage", input, Some(wire(&coverage)));
            }
        }
    }

    fn begin(&mut self, span: Span) -> Ticket {
        let ticket = self.reference.begin(COLLECTION, span.clone()).unwrap();
        self.request("begin_page", wire(&span), Some(record(&ticket)));
        self.inspect();
        ticket
    }

    fn cancel(&mut self, ticket: &Ticket) {
        self.reference.cancel(ticket).unwrap();
        self.request("cancel_page", record(ticket), None);
        self.inspect();
    }

    fn apply(
        &mut self,
        seq: u64,
        state: SourceState,
        edits: Vec<DeltaEdit>,
        refused: Option<Refusal>,
    ) {
        let batch = Batch {
            source: SOURCE,
            seq,
            state,
            durability: Durability::Strict,
            deltas: edits.into_iter().map(delta).collect(),
        };
        let input = record(&batch);
        let reply = self.reference.apply(batch);
        if let Some(error) = refused {
            assert_eq!(reply, ApplyReply::Refused(error));
        } else {
            assert!(matches!(reply, ApplyReply::Accepted(_)), "{reply:?}");
            self.accepted += 1;
        }
        self.request("apply", input, Some(record(&reply)));
        self.inspect();
    }

    fn submit(&mut self, edits: Vec<DeltaEdit>) {
        let next = self.reference.resume(SOURCE).unwrap().head + 1;
        self.apply(next, SourceState::Keep, edits, None);
    }

    fn json(self, name: &str, floor: usize) -> String {
        assert!(
            self.accepted >= floor,
            "{name}: accepted batches below {floor}"
        );
        format!("[{name:?},{},[{}]]", self.accepted, self.steps.join(","))
    }
}

fn descriptor() -> Schedule {
    let mut run = Schedule::new(&[1, 256], &[Cut::Low, Cut::High]);
    run.inspect();
    let (_, steps) = generate::descriptor_steps(&SCHEMA);
    for step in steps {
        match step {
            drive::Step::Apply(batch, reference::Commit::Accept, kind) => {
                let input = record(&batch);
                let reply = run.reference.apply(batch);
                match kind {
                    drive::ApplyReplyKind::Accepted => {
                        assert!(matches!(reply, ApplyReply::Accepted(_)));
                        run.accepted += 1;
                    }
                    drive::ApplyReplyKind::Repeated => {
                        assert!(matches!(reply, ApplyReply::Repeated(_)));
                    }
                    _ => panic!("unexpected descriptor outcome"),
                }
                run.request("apply", input, Some(record(&reply)));
                run.inspect();
            }
            drive::Step::Apply(_, reference::Commit::Abort | reference::Commit::Busy, _)
            | drive::Step::Resume(..)
            | drive::Step::Lookup(..) => {}
            _ => panic!("unexpected descriptor step"),
        }
    }
    run
}

fn pages() -> Schedule {
    let split = Cut::Before(at(5).position);
    let cuts = [
        Cut::Low,
        Cut::After(at(2).position),
        split.clone(),
        Cut::High,
    ];
    let mut run = Schedule::new(&[1, 2, 3, 4, 5, 6, 7], &cuts);
    run.inspect();
    let left = span(Cut::Low, split.clone());
    let right = span(split, Cut::High);
    let whole = span(Cut::Low, Cut::High);
    run.submit(vec![
        DeltaEdit::Mark(Mark {
            span: whole.clone(),
            coverage: Coverage::Loaded,
        }),
        DeltaEdit::Put(row(1, 1)),
        DeltaEdit::Put(row(2, 2)),
        DeltaEdit::Put(row(6, 6)),
    ]);
    let a = run.begin(left.clone());
    let b = run.begin(right.clone());

    // The server serves both captures after this local suffix. Its later answer
    // contains an unseen row and omits a tail, while the local edit and remove win.
    run.apply(
        2,
        SourceState::Advance(Advance {
            expected: vec![],
            next: vec![0, 9],
        }),
        vec![
            DeltaEdit::Put(row(1, 9)),
            DeltaEdit::Remove(key(2)),
            DeltaEdit::Remove(key(7)),
            DeltaEdit::Put(row(6, 6)),
        ],
        None,
    );
    let page = |ticket, rows| {
        DeltaEdit::Replace(Page {
            ticket,
            served_position: Some(vec![0, 3]),
            rows,
        })
    };
    run.submit(vec![page(a.clone(), vec![row(1, 1), row(2, 2), row(3, 4)])]);
    run.submit(vec![page(b, vec![row(5, 8), row(7, 7)])]);
    run.apply(
        5,
        SourceState::Keep,
        vec![page(a, vec![])],
        Some(Refusal::StaleTicket),
    );

    let canceled = run.begin(right);
    run.cancel(&canceled);
    run.apply(
        5,
        SourceState::Keep,
        vec![page(canceled, vec![])],
        Some(Refusal::StaleTicket),
    );

    let displaced = run.begin(left.clone());
    run.submit(vec![DeltaEdit::Mark(Mark {
        span: left.clone(),
        coverage: Coverage::Hole,
    })]);
    run.apply(
        6,
        SourceState::Keep,
        vec![page(displaced, vec![])],
        Some(Refusal::StaleTicket),
    );
    run.submit(vec![
        DeltaEdit::Mark(Mark {
            span: left,
            coverage: Coverage::Loaded,
        }),
        DeltaEdit::Put(row(4, 7)),
        DeltaEdit::Put(row(4, 8)),
        DeltaEdit::Remove(key(3)),
    ]);
    let end = run.begin(whole);
    run.request("regrant", vec![], None);
    run.reference.regrant(GRANT + 1);
    run.inspect();
    run.apply(
        7,
        SourceState::Keep,
        vec![page(end, vec![])],
        Some(Refusal::StaleTicket),
    );
    run.submit(vec![DeltaEdit::Put(row(3, 9))]);
    run
}

struct Window {
    demand: Demand,
    lease: u64,
    generation: u64,
    revision: u64,
    consumer: Consumer,
}

impl Window {
    fn new(anchor: Anchor, velocity: f64, lease: u64) -> Self {
        Self {
            demand: Demand {
                collection: COLLECTION,
                prefix: vec![],
                anchor,
                before: 1,
                after: 2,
                velocity_rows_per_second: velocity,
            },
            lease,
            generation: 1,
            revision: 0,
            consumer: Consumer::default(),
        }
    }

    fn delivery(&mut self, schedule: &Schedule) -> Vec<u8> {
        let reference = &schedule.reference;
        let answer = reference.window(&self.demand, [false; 2]).unwrap();
        let mut receipt = reference.delivery(
            &self.demand,
            &answer,
            self.consumer.answer(),
            (self.lease, self.generation, self.consumer.base()),
        );
        self.revision += 1;
        receipt.next = self.revision;
        self.consumer
            .apply(
                receipt.clone(),
                (reference.grant, self.lease, self.generation),
                &self.demand,
                self.revision,
            )
            .unwrap();
        assert_eq!(self.consumer.answer(), Some(&answer));
        record(&receipt)
    }

    fn open(&mut self, run: &mut Schedule) {
        let answer = self.delivery(run);
        run.request("view-open", record(&self.demand), Some(answer));
        self.current(run);
        run.inspect();
    }

    fn move_to(&mut self, run: &mut Schedule, anchor: Anchor, velocity: f64, ready: bool) {
        self.demand.anchor = anchor;
        self.demand.velocity_rows_per_second = velocity;
        self.generation += 1;
        let answer = ready.then(|| self.delivery(run));
        run.request("view-move", record(&self.demand), answer);
        if ready {
            self.current(run);
        }
        run.inspect();
    }

    fn arrives(&mut self, run: &mut Schedule) {
        let answer = self.delivery(run);
        run.request("view-arrival", vec![], Some(answer));
        self.current(run);
    }

    fn credit(&mut self, run: &mut Schedule, ready: bool) {
        let base = self.consumer.base();
        let answer = ready.then(|| self.delivery(run));
        run.request("view-credit", wire(&base), answer);
        if ready {
            self.current(run);
        }
        run.inspect();
    }

    fn repair(&mut self, run: &mut Schedule, missing: u64) {
        let reference = &run.reference;
        let answer = reference.window(&self.demand, [false; 2]).unwrap();
        let owner = (reference.grant, self.lease, self.generation);
        let mut receipt = reference.delivery(
            &self.demand,
            &answer,
            None,
            (self.lease, self.generation, missing),
        );
        let mut displayed = receipt.clone();
        displayed.base = 0;
        displayed.next = missing;
        self.consumer = Consumer::default();
        self.consumer
            .apply(displayed, owner, &self.demand, missing)
            .unwrap();
        self.revision += 1;
        receipt.next = self.revision;
        self.consumer
            .apply(receipt.clone(), owner, &self.demand, self.revision)
            .unwrap();
        assert_eq!(self.consumer.answer(), Some(&answer));
        run.request("view-credit", wire(&missing), Some(record(&receipt)));
        self.current(run);
    }

    fn current(&self, run: &mut Schedule) {
        let answer = self.consumer.answer().unwrap();
        let mut bytes = wire(&answer.head);
        answer.anchor.write(&mut bytes).unwrap();
        answer.low.write(&mut bytes).unwrap();
        answer.high.write(&mut bytes).unwrap();
        answer.rows.write(&mut bytes).unwrap();
        run.request("view-current", vec![], Some(bytes));
    }

    fn oversized(&self, run: &mut Schedule) {
        let mut demand = self.demand.clone();
        demand.anchor = Anchor::At(at(131));
        demand.before = 130;
        demand.after = 129;
        let refusal = run.reference.window(&demand, [false; 2]).unwrap_err();
        assert!(matches!(refusal, Refusal::OversizeDemand(_)));
        run.request("view-refusal", record(&demand), Some(record(&refusal)));
        self.current(run);
    }
}

fn windows(total: u64) -> Schedule {
    let outside = total + 40;
    let mut run = Schedule::new(
        &[1, 3, 5, 126, total, outside, outside + 1],
        &[Cut::Low, Cut::High],
    );
    run.inspect();
    run.submit(
        std::iter::once(DeltaEdit::Mark(Mark {
            span: span(Cut::Low, Cut::High),
            coverage: Coverage::Loaded,
        }))
        .chain((1..=total).map(|id| DeltaEdit::Put(row(id, 0))))
        .collect(),
    );
    let mut view = Window::new(Anchor::Start, 12.0, 1);
    view.open(&mut run);
    view.credit(&mut run, false);
    view.oversized(&mut run);
    run.request("view-quiet", vec![], None);
    run.submit(vec![DeltaEdit::Put(row(outside, 1))]);
    run.request("view-fence", record(&view.demand), None);

    run.submit(vec![DeltaEdit::Put(row(3, 8)), DeltaEdit::Remove(key(5))]);
    view.arrives(&mut run);
    run.submit(vec![DeltaEdit::Put(row(1, 9))]);
    view.credit(&mut run, true);
    view.credit(&mut run, false);

    view.move_to(&mut run, Anchor::At(at(126)), 18.0, true);
    view.credit(&mut run, false);
    view.move_to(&mut run, Anchor::At(at(126)), -30.0, true);
    view.credit(&mut run, false);

    let presented = view.consumer.clone();
    view.move_to(&mut run, Anchor::Start, 40.0, true);
    view.consumer = presented;
    view.move_to(&mut run, Anchor::At(at(3)), 60.0, false);
    view.move_to(&mut run, Anchor::End, -60.0, false);
    view.credit(&mut run, true);
    view.credit(&mut run, false);
    run.request("view-newest", record(&view.demand), None);
    run.submit(vec![DeltaEdit::Remove(key(outside))]);
    view.arrives(&mut run);
    view.repair(&mut run, 1);
    view.credit(&mut run, false);
    run.submit(vec![DeltaEdit::Put(row(outside + 1, 2))]);
    view.arrives(&mut run);
    view.credit(&mut run, false);
    run.request("view-close", vec![], None);

    let mut view = Window::new(Anchor::End, -60.0, 2);
    view.open(&mut run);
    view.credit(&mut run, false);
    run.request("view-close", vec![], None);
    run
}

fn ticket_handover() -> Schedule {
    let mut run = Schedule::new(&[1], &[Cut::Low, Cut::High]);
    run.inspect();
    let ticket = run.begin(span(Cut::Low, Cut::High));
    run.request("regrant", vec![], None);
    run.reference.regrant(GRANT + 1);
    run.inspect();
    let mut view = Window::new(Anchor::Start, 0.0, 1);
    view.open(&mut run);
    view.credit(&mut run, false);
    run.request("view-close", vec![], None);
    run.apply(
        1,
        SourceState::Keep,
        vec![DeltaEdit::Replace(Page {
            ticket,
            served_position: None,
            rows: vec![],
        })],
        Some(Refusal::StaleTicket),
    );
    run
}

fn view_handover() -> Schedule {
    let mut run = Schedule::new(&[1], &[Cut::Low, Cut::High]);
    run.inspect();
    run.submit(vec![DeltaEdit::Put(row(1, 0))]);
    let mut view = Window::new(Anchor::At(at(1)), 0.0, 1);
    view.open(&mut run);
    run.request("view-close", vec![], None);
    run.request("regrant", vec![], None);
    run.reference.regrant(GRANT + 1);
    run.inspect();
    let mut view = Window::new(Anchor::At(at(1)), 0.0, 2);
    view.open(&mut run);
    run.request("view-isolated", record(&view.demand), None);
    view.credit(&mut run, false);
    run.request("view-close", vec![], None);
    run
}

fn main() {
    println!(
        "[{},{},{},{},{},{}]",
        descriptor().json("generated descriptor edits", 4),
        pages().json("pages and marks", 7),
        windows(260).json("window and credit 260", 6),
        windows(2080).json("window and credit 2080", 6),
        ticket_handover().json("ticket handover", 0),
        view_handover().json("view handover", 1),
    );
}
