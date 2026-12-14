//! Ordered dashboard and inbox turns without an OS event loop or a UI toolkit.
use super::*;
use exact_scene::{Snapshot, Text};
use std::time::{Duration, Instant};

const STREAM: &str = include_str!("../../../../web/tests/workloads/dashboard.contract");
const ALLOCATIONS_PER_EDIT: usize = 70;
const BUDGET: Duration = Duration::from_micros(100);

#[derive(Default)]
struct Stage {
    elapsed: Duration,
    allocations: usize,
}

impl Stage {
    fn measure<T>(&mut self, work: impl FnOnce() -> T) -> T {
        ALLOCATIONS.with(|counter| counter.set(Some(0)));
        let start = Instant::now();
        let result = work();
        self.elapsed += start.elapsed();
        self.allocations += ALLOCATIONS.with(|counter| counter.replace(None)).unwrap();
        result
    }
}

fn present(engine: &mut CoreEngine, scene: &mut Snapshot) {
    let revision = engine.take_revision().unwrap().expect("changed dashboard");
    scene.apply(&revision).unwrap();
    let h = revision.header;
    let shown = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    engine.forget_turns(u64::MAX);
}

fn open(source: &str) -> CoreEngine {
    let plan = contract::compile(source).unwrap();
    let host = HostInputs {
        viewport: Viewport {
            width: 393.,
            height: 800.,
            font: 16.,
        },
        platform: Box::new(Fixed),
        column: exact_kernel_style::style::metrics::Column::Web,
    };
    let mut engine = CoreEngine::new(&plan, 7, host).unwrap();
    engine.open("/").unwrap();
    engine
}

#[test]
fn an_action_can_read_the_displayed_width() {
    for read in ["frame", "measure"] {
        let mut engine = open(&format!(
            r#"component App
  state w = ""
  action go
    w = {read}("box").width.toString()
  view
    column id="box" width=120
      button press=go testId="go"
        text "Read"
      text w testId="width"
"#
        ));
        let mut scene = Snapshot::default();
        present(&mut engine, &mut scene);
        let node = find(&mut engine, "go");
        let width = find(&mut engine, "width");
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        assert_eq!(engine.run(), Verdict::Accepted);
        present(&mut engine, &mut scene);
        assert_eq!(scene.row::<Text>(width).unwrap().1, "120");
    }
}

fn stream(source: &str, count: usize, publish_every: usize) -> (Duration, usize) {
    let mut engine = open(source);
    let mut scene = Snapshot::default();
    present(&mut engine, &mut scene);
    let node = find(&mut engine, "feed");
    let button = find(&mut engine, "mark");
    let receipt = find(&mut engine, "receipt");
    let clicks = find(&mut engine, "clicks");
    let quote = find(&mut engine, "quote-7");
    let mut marks = 0;
    let mut input = Stage::default();
    let mut turns = Stage::default();
    let mut publication = Stage::default();
    let start = Instant::now();
    for n in 1..=count {
        let event = Event::Text {
            node,
            text: n.to_string(),
        };
        assert_eq!(input.measure(|| engine.post(event)), Verdict::Queued);
        assert_eq!(turns.measure(|| engine.run()), Verdict::Accepted);
        if matches!(n, 100 | 3000 | 6000) {
            assert_eq!(engine.post(Event::Press { node: button }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
            marks += 1;
        }
        if n % publish_every == 0 {
            publication.measure(|| present(&mut engine, &mut scene));
        }
        if n % 100 == 0 {
            assert_eq!(scene.row::<Text>(receipt).unwrap().1, format!("{n},{n}"));
            assert_eq!(scene.row::<Text>(clicks).unwrap().1, marks.to_string());
            assert_eq!(scene.row::<Text>(quote).unwrap().1, (n + 7).to_string());
        }
    }
    let elapsed = start.elapsed();
    let micros = |duration: Duration| duration.as_secs_f64() * 1e6 / count as f64;
    println!(
        "edits={count} publish_every={publish_every} us_per_edit={:.3}",
        micros(elapsed)
    );
    let allocations = turns.allocations;
    for (name, stage) in [("post", input), ("turn", turns), ("publish", publication)] {
        println!(
            "{name} us={:.3} allocations={:.3}",
            micros(stage.elapsed),
            stage.allocations as f64 / count as f64
        );
    }
    (elapsed, allocations)
}

#[test]
fn dashboard_keeps_each_edit_and_press() {
    let (_, allocations) = stream(STREAM, 100, 100);
    assert!(
        allocations <= 100 * ALLOCATIONS_PER_EDIT,
        "{allocations} turn allocations"
    );
}

#[test]
fn unchanged_row_styles_reuse_field_storage_between_siblings() {
    let styled = STREAM.replace("testId=`quote-", "height=28 font-size=16 testId=`quote-");
    assert_ne!(styled, STREAM);
    let (_, plain) = stream(STREAM, 100, 100);
    let (_, with_styles) = stream(&styled, 100, 100);
    assert!(with_styles <= plain + 100, "{with_styles} vs {plain}");
}

#[test]
#[cfg_attr(debug_assertions, ignore = "release measurement on an idle host")]
fn dashboard_release_budget() {
    assert!(!cfg!(debug_assertions), "run with --release");
    let (batched, allocations) = stream(STREAM, 10_000, 100);
    stream(STREAM, 10_000, 1);
    assert!(
        allocations <= 10_000 * ALLOCATIONS_PER_EDIT,
        "{allocations} turn allocations"
    );
    assert!(
        batched <= BUDGET * 10_000,
        "100 µs per edit, observed {batched:?} for 10,000"
    );
}

#[test]
fn inbox_shows_the_right_page_after_each_turn() {
    let mut engine = open(include_str!(
        "../../../../web/tests/workloads/inbox.contract"
    ));
    let mut scene = Snapshot::default();
    present(&mut engine, &mut scene);
    let cursor = find(&mut engine, "cursor");
    let count = find(&mut engine, "count");
    for (target, value, selected, len) in [
        ("switch", None, "50000", "200"),
        ("archive", None, "50001", "199"),
        ("undo", None, "50000", "200"),
        ("search", None, "50000", "200"),
        ("query", Some("invoice"), "50000", "40"),
        ("query", Some(""), "50000", "200"),
        ("dismiss", None, "50000", "200"),
        ("next", None, "50200", "200"),
        ("switch", None, "0", "200"),
        ("receive", None, "0", "200"),
        ("thread-100000", None, "100000", "200"),
    ] {
        let node = find(&mut engine, target);
        let event = match value {
            Some(s) => Event::Text {
                node,
                text: s.into(),
            },
            None => Event::Press { node },
        };
        let mut work = Stage::default();
        assert_eq!(engine.post(event), Verdict::Queued);
        assert_eq!(work.measure(|| engine.run()), Verdict::Accepted);
        present(&mut engine, &mut scene);
        println!(
            "inbox {target} turn_us={} allocations={}",
            work.elapsed.as_micros(),
            work.allocations
        );
        assert_eq!(scene.row::<Text>(cursor).unwrap().1, selected, "{target}");
        assert_eq!(scene.row::<Text>(count).unwrap().1, len, "{target}");
    }
}

#[test]
fn numeric_rows_do_not_allocate_a_size_table_per_record() {
    let source = r#"type Row = {
  cells: number[],
}
component App:
  state count = 0
  derive rows = range(count).map(i => Row(cells=range(100).map(j => i * 100 + j)))
  derive last = match rows.at(count - 1) { case some(row) => match row.cells.at(99) { case some(c) => c, case none => 0 }, case none => 0 }
  action load(n: number):
    count = n
  view:
    column:
      button press=load(10) testId="few":
        text "Few"
      button press=load(100) testId="many":
        text "Many"
      text `${rows.length}` testId="count"
      text `${last}` testId="last"
"#;
    let mut engine = open(source);
    let mut scene = Snapshot::default();
    present(&mut engine, &mut scene);
    let count = find(&mut engine, "count");
    let last = find(&mut engine, "last");
    let mut load = |button, rows: usize| {
        let node = find(&mut engine, button);
        assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
        let mut turn = Stage::default();
        turn.measure(|| assert_eq!(engine.run(), Verdict::Accepted));
        present(&mut engine, &mut scene);
        assert_eq!(scene.row::<Text>(count).unwrap().1, rows.to_string());
        assert_eq!(
            scene.row::<Text>(last).unwrap().1,
            (rows * 100 - 1).to_string()
        );
        turn.allocations
    };
    let few = load("few", 10);
    let many = load("many", 100);
    println!("numeric rows allocations ten={few} hundred={many}");
    assert!(many <= few + 6 * 90, "ten rows {few}, one hundred {many}");
}
