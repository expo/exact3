use super::*;
use exact_engine_interim::{Answering, Calling, Capability, Clockless, Declared, TicketHistory};
use exact_plan::{Plan, Value};
use exact_runner::{DataError, DataSource, Outcome, RequestOut, Runner};
use std::cell::Cell;

const SMALL: &str = r#"component App
  state n = 0
  action add
    n = n + 1
  view
    button testId="add" press=add
      text `${n}`
"#;

const APPEND: &str = r#"component App
  state items = range(ROWS)
  action add
    items = items.concat([3])
  view
    button testId="add" press=add
      text `${items.length}`
"#;

#[derive(Clone, Copy, Debug)]
enum Kind {
    Press,
    Character,
    Window,
    Append(usize),
}

const KINDS: [Kind; 5] = [
    Kind::Press,
    Kind::Character,
    Kind::Window,
    Kind::Append(100),
    Kind::Append(10_000),
];

// The normal release build specializes these two encoding paths to an
// observer that holds its counts on the runner's data source.
#[derive(Default)]
struct Counted(Cell<[usize; 2]>);

impl DataSource for Counted {
    fn query(&mut self, name: &str, args: &[Value]) -> Result<Value, DataError> {
        Declared.query(name, args)
    }
}

impl TicketHistory for Counted {
    fn finished_ticket(&mut self, _: Ticket, _: Verdict) {}
    fn ticket_verdict(&self, _: Ticket) -> Option<Verdict> {
        None
    }
}

impl Answering for Counted {
    const CALLS: bool = false;
    const LEGACY_CLOCK: bool = false;
    type Clock = Clockless;

    fn fresh() -> Self {
        Self::default()
    }
    fn issued(&mut self, _: &RequestOut, _: &Capability) -> bool {
        false
    }
    fn released(&mut self) -> Vec<Call<Capability>> {
        Vec::new()
    }
    fn land(&mut self, _: &Plan, _: Ticket, reply: Reply) -> Result<Outcome, String> {
        exact_engine_interim::http(reply)
    }
    fn wrote(_: &mut Runner<Self>, _: &mut Vec<Write>) {}

    fn slot_encoding_counts(&self) -> Option<&Cell<[usize; 2]>> {
        Some(&self.0)
    }
}

struct Drive {
    engine: Calling<Counted>,
    snapshot: Snapshot,
    node: u32,
    kind: Kind,
    first: u64,
}

impl Drive {
    fn new(kind: Kind) -> Self {
        let plan = match kind {
            Kind::Character => notes(),
            Kind::Window => contract::compile(&wide_tests::wide_source(true))
                .unwrap()
                .encode(),
            Kind::Press => contract::compile(SMALL).unwrap().encode(),
            Kind::Append(rows) => contract::compile(&APPEND.replace("ROWS", &rows.to_string()))
                .unwrap()
                .encode(),
        };
        let mut engine =
            Calling::new(&plan, 1, Box::new(Font), DEFAULT_VIEWPORT, Links::ALL).unwrap();
        engine.open("/").unwrap();
        let mut snapshot = Snapshot::default();
        if matches!(kind, Kind::Character | Kind::Window) {
            let ticket = work(&mut engine, "GET", "/notes");
            accepted(engine.deliver(&ticket, response(&bodies(100, false))));
        }
        publish(&mut engine, &mut snapshot);
        let id = match kind {
            Kind::Character => {
                press(&mut engine, "row-1");
                let ticket = work(&mut engine, "GET", "/notes/1");
                accepted(engine.deliver(&ticket, response(br#"{"id":1,"title":"Note 1"}"#)));
                publish(&mut engine, &mut snapshot);
                "title"
            }
            Kind::Window => "window",
            Kind::Press | Kind::Append(_) => "add",
        };
        let node = find(&mut engine, id);
        let mut drive = Self {
            engine,
            snapshot,
            node,
            kind,
            first: 0,
        };
        if matches!(kind, Kind::Window) {
            let first = drive.scroll(3);
            drive.step(first, false);
        }
        drive.first = drive.engine.next_turn_index();
        drive
    }

    fn scroll(&self, row: usize) -> Event {
        let node = self.node;
        let value = (row * 32).to_string().into_bytes();
        Event::Observed {
            record: exact_scene::Observation {
                session: self.snapshot.header.session,
                revision: self.snapshot.header.revision,
                generation: self.snapshot.header.generation,
                node,
                node_generation: self.snapshot.item(node).unwrap().node.generation,
                interaction: 0,
                kind: exact_scene::Observed::Scroll as u32,
                phase: exact_scene::Phase::Changed as u32,
                value_offset: 0,
                value_count: value.len() as u32,
            },
            value,
        }
    }

    fn event(&self, index: u64) -> Event {
        let parity = ((index - self.first) % 2) as usize;
        let node = self.node;
        match self.kind {
            Kind::Character => Event::Text {
                node,
                text: ["a", "b"][parity].into(),
            },
            Kind::Window => self.scroll(3 + parity),
            Kind::Press | Kind::Append(_) => Event::Press { node },
        }
    }

    fn step(&mut self, input: Event, forget: bool) {
        assert_eq!(self.engine.post(input), Verdict::Queued);
        accepted(self.engine.run());
        publish(&mut self.engine, &mut self.snapshot);
        if forget {
            self.engine.forget_turns(self.engine.next_turn_index() - 1);
        }
    }

    fn rows(&self) -> std::collections::BTreeSet<usize> {
        self.snapshot
            .tables()
            .sides
            .texts
            .into_values()
            .filter_map(|(_, text)| {
                let (id, _) = text.strip_prefix("Note ")?.split_once(' ')?;
                Some(id.parse().unwrap())
            })
            .collect()
    }
}

fn publish(engine: &mut impl Engine, snapshot: &mut Snapshot) {
    for _ in 0..64 {
        let Some(revision) = engine.take_revision().unwrap() else {
            return;
        };
        snapshot.apply(&revision).unwrap();
        let h = revision.header;
        accepted(engine.acknowledge(Acknowledgement::new(h.session, h.revision, h.generation)));
    }
    panic!("turn publication must settle");
}

fn check_kept_count(kind: Kind, forget: bool) -> Result<(), [usize; 2]> {
    let mut drive = Drive::new(kind);
    let kept = [10, 100].map(|size| {
        for index in drive.engine.next_turn_index()..size {
            drive.step(drive.event(index + 1), forget);
        }
        assert_eq!(drive.engine.next_turn_index(), size);
        drive.engine.call_turn_heads(0).count()
    });
    if kept == [1; 2] {
        Ok(())
    } else {
        Err(kept)
    }
}

#[test]
fn the_forward_cursor_keeps_one_record_in_each_workload() {
    for kind in KINDS {
        assert_eq!(check_kept_count(kind, true), Ok(()), "{kind:?}");
    }
    let kept = check_kept_count(Kind::Press, false);
    assert_eq!(kept, Err([10, 100]));
    println!("retention seed refused at both sizes: {kept:?}");
}

struct Reading {
    index: u64,
    kept: usize,
    journal_bytes: usize,
    pins: usize,
    ns: u128,
    json: usize,
}

// The seed forces immediate export on a turn so it encodes its writes while
// the instrument is measuring them. A single index can be an unsampled turn.
fn trace(kind: Kind, forget: bool, sizes: &[u64], eager: impl Fn(u64) -> bool) -> Vec<Reading> {
    let mut drive = Drive::new(kind);
    let mut readings = Vec::new();
    let mut json = 0;
    drive.engine.take_slot_work();
    for index in drive.first..*sizes.last().unwrap() {
        let input = drive.event(index + 1);
        let reading = sizes.contains(&(index + 1));
        let previous = (reading && matches!(kind, Kind::Window)).then(|| drive.rows());
        let started = Instant::now();
        drive.step(input, forget);
        if eager(index) {
            let turn = drive.engine.latest_turn().unwrap();
            assert_eq!(turn.index, index);
            assert!(!turn.writes.is_empty());
            std::hint::black_box(turn);
        }
        let ns = started.elapsed().as_nanos();
        assert_eq!(drive.engine.next_turn_index(), index + 1);
        if reading {
            if let Some(previous) = previous {
                let rows = drive.rows();
                assert_eq!(previous.difference(&rows).count(), 1);
                assert_eq!(rows.difference(&previous).count(), 1);
            }
            let [kept, turn_bytes, detail_bytes, pins] = drive.engine.retained_record_storage();
            assert_eq!(detail_bytes, 0);
            json += drive.engine.take_slot_work()[0];
            let journal_bytes = turn_bytes + detail_bytes;
            println!(
                "{kind:?} | {forget} | {} | {kept} | {journal_bytes} | {pins} | {json} | {ns} ns",
                index + 1
            );
            readings.push(Reading {
                index: index + 1,
                kept,
                journal_bytes,
                pins,
                ns,
                json,
            });
        }
    }
    assert_eq!(readings.len(), sizes.len());
    readings
}

fn check(kind: Kind, readings: &[Reading]) -> Vec<String> {
    // One recorded turn and one publication drain per offered input. The journal
    // has at most one record after the host advances. Its newest shared value may
    // grow as the app changes, but the history holds no older copy of it.
    let mut errors = Vec::new();
    for reading in readings {
        let Reading {
            index,
            kept,
            journal_bytes,
            pins,
            ns,
            json,
        } = *reading;
        let pin_bound = match kind {
            Kind::Append(rows) => (rows + index as usize) * size_of::<exact_plan::Value>() + 16,
            _ => 0,
        };
        if kept != 1
            || journal_bytes > 2048
            || journal_bytes > readings[0].journal_bytes
            || pins > pin_bound
            || json != 0
        {
            errors.push(format!("{kind:?} at {index}: kept {kept}, journal {journal_bytes} B, pinned {pins} B, encoded {json}, {ns} ns"));
        }
    }
    errors
}

#[test]
fn a_forward_turn_cursor_bounds_release_journal_storage() {
    let errors: Vec<_> = [Kind::Press, Kind::Append(100)]
        .into_iter()
        .flat_map(|kind| check(kind, &trace(kind, true, &[10, 100], |_| false)))
        .collect();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn seeded_retention_fails_the_journal_storage_law() {
    let errors = check(
        Kind::Press,
        &trace(Kind::Press, false, &[10, 100], |_| false),
    );
    assert_eq!(errors.len(), 2);
    assert!(
        errors[0].contains("kept 10") && errors[1].contains("kept 100"),
        "{errors:?}"
    );
    println!("retention seed refused: {}", errors.join("\n"));
}

#[test]
#[ignore = "reads the five workloads through 10,000 turns"]
pub(super) fn five_turn_workloads_keep_one_record_and_encode_no_json() {
    let sizes = [100, 1_000, 10_000];
    let mut errors = Vec::new();
    for kind in KINDS {
        errors.extend(check(kind, &trace(kind, true, &sizes, |_| false)));
        let history = trace(kind, false, &sizes, |_| false);
        assert!(history
            .iter()
            .all(|r| r.json == 0 && r.kept as u64 == r.index));
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn seeded_eager_encoding_fails_the_turn_law() {
    let kind = Kind::Press;
    let sizes = [10, 100];
    let always: fn(u64) -> bool = |_| true;
    let unsampled: fn(u64) -> bool = |index| index == 2;
    assert!(!sizes.contains(&3));
    for (eager, expected) in [(always, [9, 99]), (unsampled, [1, 1])] {
        let readings = trace(kind, true, &sizes, eager);
        let counts: Vec<_> = readings.iter().map(|reading| reading.json).collect();
        assert_eq!(counts, expected);
        let errors = check(kind, &readings);
        assert_eq!(errors.len(), 2, "{errors:?}");
        println!("eager seed refused: {}", errors.join("\n"));
    }
}
