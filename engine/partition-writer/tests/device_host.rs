//! What a device host does with an origin app, through public entries alone: it holds the
//! envelope its build baked (the session's Notes fixture compiled by
//! `contract::compile_path_ported`, as a device build compiles it), launches the partition's
//! writer over a store directory with the catalog the envelope declares, opens a
//! `Collecting` on the envelope through `Collecting::new` (no source map, no compiler), and
//! pumps. Commit 0 shows the screen with an empty window and releases the collection's
//! open; a row added through the screen is in the window in place and after both relaunch.
//! Notebook (`apps/notebook`), baked the same way, lists the rows a test host seeded through
//! the writer before any engine ran.
//! The seeds: a relaunch over another directory, whose window is empty, an engine opened on
//! the envelope's plan alone, refused by name, and Notebook launched over another directory
//! than the one seeded, which lists none of the rows.

#![cfg(unix)]

use exact_collection_door::{CollectionKind, Collections};
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Event, Metrics, Node, Platform, Question, Verdict,
};
use exact_engine_interim::{Links, DEFAULT_VIEWPORT};
use exact_engine_origin::{Collecting, CollectionCapability, CollectionLinks, Origin};
use exact_partition_writer::{Answer, OriginLinks, Posted, ProjectedOrigin, Report, Start, Worker};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_plan::Value;
use exact_runner::runner::Draws;
use exact_runner::time::{launching_with, Launch, Place, WallTime};
use exact_store_file_host::{collection_partition, NativeDirectory};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// How long the test waits for a report before it fails.
const BOUND: Duration = Duration::from_secs(120);

/// The envelope a device build bakes for the fixture.
fn baked() -> Vec<u8> {
    ported("session/tests/fixtures/origin-notes")
}

/// The envelope a device build bakes for the app at `app`, from the repository's root.
fn ported(app: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(app)
        .join("app.contract");
    match contract::compile_path_ported(&path).unwrap() {
        contract::PortCompiled::Collection(app) => app.envelope,
        contract::PortCompiled::Ordinary(..) => panic!("{app} declares a collection"),
    }
}

/// The host's measure.
struct Fixed;

impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

/// The owner's wake: a count, and a condition variable the pump waits on.
#[derive(Default)]
struct Signal {
    wakes: Mutex<u64>,
    changed: Condvar,
}

impl Signal {
    fn wake(&self) {
        *self.wakes.lock().unwrap() += 1;
        self.changed.notify_all();
    }

    /// Wait until the count passes `seen`; the count.
    fn after(&self, seen: u64) -> u64 {
        let wakes = self.wakes.lock().unwrap();
        let (wakes, _) = (self.changed)
            .wait_timeout_while(wakes, BOUND, |wakes| *wakes == seen)
            .unwrap();
        *wakes
    }
}

/// One launch of a device host: the writer over `path`, then the engine at its epoch.
struct Host {
    engine: Collecting,
    worker: Worker<CollectionCapability>,
    reports: Receiver<Report<CollectionCapability>>,
    signal: Arc<Signal>,
    seen: u64,
    outstanding: usize,
}

/// How a host opens its engine: the envelope's bytes, the session, the origin.
type Open = fn(&[u8], u64, Origin) -> Result<Collecting, String>;

/// The device host opens with the collection links selected from the admitted plan.
fn on_envelope(envelope: &[u8], session: u64, origin: Origin) -> Result<Collecting, String> {
    selected_envelope(
        envelope,
        session,
        origin,
        CollectionLinks::for_admitted_plan,
    )
}

fn unstamped_envelope(envelope: &[u8], session: u64, origin: Origin) -> Result<Collecting, String> {
    selected_envelope(envelope, session, origin, |plan| {
        CollectionLinks::for_plan(plan.declaration())
    })
}

fn selected_envelope(
    envelope: &[u8],
    session: u64,
    origin: Origin,
    select: impl FnOnce(&CollectionPlan) -> CollectionLinks,
) -> Result<Collecting, String> {
    let plan = CollectionPlan::decode(envelope, Admission::Open).map_err(|e| e.to_string())?;
    Collecting::new_selected(
        envelope,
        session,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        Links::ALL.into(),
        select(&plan),
        origin,
    )
}

fn writer_links(plan: &CollectionPlan) -> OriginLinks {
    if CollectionLinks::for_plan(plan.declaration()).has_projected_order() {
        ProjectedOrigin::LINKS
    } else {
        None
    }
}

impl Host {
    fn launch(envelope: &[u8], path: &Path, open: Open, draws: Draws) -> Result<Self, String> {
        let opened = CollectionPlan::decode(envelope, Admission::Open).unwrap();
        let app_id = opened.plan().app_id.clone();
        let name = opened.declaration().name.clone();
        let partition = collection_partition(&app_id, &name);
        let start = Start {
            origin_links: writer_links(&opened),
            directory: move || NativeDirectory::new(partition, Default::default()),
            path: path.to_owned(),
            schema: exact_engine_origin::descriptor(&opened, &app_id)?,
            app_id: app_id.clone(),
            name,
        };
        let (send, reports) = mpsc::channel();
        let signal = Arc::new(Signal::default());
        let waker = signal.clone();
        let reply = move |report| drop(send.send(report));
        let worker = Worker::start(start, reply, move || waker.wake()).unwrap();
        let seen = signal.after(0);
        worker.pumped();
        let epoch = match reports.try_recv() {
            Ok(Report::Launched(Ok(epoch))) => epoch,
            other => panic!("the first report is the launch: {other:?}"),
        };
        let origin = Origin {
            app_id,
            epoch,
            draws,
        };
        let engine = open(envelope, 7, origin)?;
        Ok(Self {
            engine,
            worker,
            reports,
            signal,
            seen,
            outstanding: 0,
        })
    }

    /// Take and acknowledge every revision; how many there were.
    fn present(&mut self) -> usize {
        let mut presented = 0;
        while let Some(revision) = self.engine.take_revision().unwrap() {
            let h = revision.header;
            let shown = Acknowledgement::new(h.session, h.revision, h.generation);
            assert_eq!(self.engine.acknowledge(shown), Verdict::Accepted);
            presented += 1;
        }
        presented
    }

    /// Post the door's released work and pump answers until nothing is outstanding; the
    /// kinds answered, in order.
    fn serve(&mut self) -> Vec<CollectionKind> {
        let mut kinds = Vec::new();
        loop {
            for work in self.engine.take_collection_work() {
                self.worker.post(Posted::Origin(work)).unwrap();
                self.outstanding += 1;
            }
            if self.outstanding == 0 {
                return kinds;
            }
            let wakes = self.signal.after(self.seen);
            assert!(wakes > self.seen, "no wake within {BOUND:?}");
            self.seen = wakes;
            self.worker.pumped();
            while let Ok(report) = self.reports.try_recv() {
                let Report::Answered(Answer::Origin { capability, reply }) = report else {
                    panic!("a second launch report: {report:?}");
                };
                self.outstanding -= 1;
                kinds.push(reply.kind());
                let verdict = self.engine.deliver_collection(&capability, reply);
                assert_eq!(verdict, Verdict::Accepted);
            }
            self.present();
        }
    }

    fn node(&mut self, test_id: &str) -> Option<Node> {
        let find = Question::Find {
            test_id: test_id.into(),
        };
        match self.engine.sync(find) {
            Ok(Answered::Node(node)) => node,
            other => panic!("find {test_id}: {other:?}"),
        }
    }

    fn dispatched(&mut self, event: Event) {
        assert_eq!(self.engine.post(event), Verdict::Queued);
        assert_eq!(self.engine.run(), Verdict::Accepted);
        self.present();
    }

    /// Type `title` into the draft and press add, as a person does.
    fn add(&mut self, title: &str) {
        let node = self.node("draft").expect("the draft field");
        let text = title.into();
        self.dispatched(Event::Text { node, text });
        let node = self.node("add").expect("the add button");
        self.dispatched(Event::Press { node });
    }

    /// The presented window's titles, in order.
    fn window(&self) -> Vec<String> {
        let runner = self.engine.runner().expect("open");
        let Some(Value::List(rows)) = runner.slot("notes") else {
            panic!("the window is a list");
        };
        (rows.iter())
            .map(|row| match row {
                Value::Record(fields) => fields[1].as_str().unwrap().to_owned(),
                other => panic!("a row, not {other:?}"),
            })
            .collect()
    }
}

/// A canonical temporary directory and the partition's directory inside it.
fn directory() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("partition");
    (root, path)
}

fn draws(first: u8) -> Draws {
    let mut next = first;
    Draws::Live(Box::new(move || {
        next += 1;
        [next; 16]
    }))
}

/// A host adds a row over `path`, then relaunches over `again`: the window it relaunches to.
fn added_then_relaunched(path: &Path, again: &Path) -> Vec<String> {
    let envelope = baked();
    let mut host = Host::launch(&envelope, path, on_envelope, draws(0)).unwrap();
    host.engine.open("/").unwrap();
    // Commit 0: the screen, an empty window, the collection not yet current, and the
    // collection's open released to the door.
    assert_eq!(host.present(), 1, "commit 0 is one revision");
    assert!(host.window().is_empty());
    assert_eq!(
        host.node("ready"),
        None,
        "not current before the open's answer"
    );
    assert!(host.node("add").is_some(), "the screen is drawn");
    assert_eq!(host.serve(), [CollectionKind::Open, CollectionKind::Read]);
    assert!(
        host.node("ready").is_some(),
        "current once the window is read"
    );
    host.add("first");
    let kinds = host.serve();
    assert!(kinds.starts_with(&[CollectionKind::Edit]), "{kinds:?}");
    assert_eq!(host.window(), ["first"], "in place");
    let head = host.engine.head().map(|head| head.seq);
    assert_eq!(head, Some(1), "one committed edit");
    drop(host);
    let mut host = Host::launch(&envelope, again, on_envelope, draws(1)).unwrap();
    host.engine.open("/").unwrap();
    host.present();
    assert_eq!(host.serve(), [CollectionKind::Open, CollectionKind::Read]);
    host.window()
}

#[test]
fn a_device_host_opens_the_baked_envelope_and_keeps_a_row() {
    let (_root, path) = directory();
    assert_eq!(added_then_relaunched(&path, &path), ["first"]);
}

/// The seed: a host that relaunches over another directory shows no row.
#[test]
fn a_relaunch_over_another_directory_is_refused() {
    let ((_one, path), (_two, other)) = (directory(), directory());
    assert_eq!(added_then_relaunched(&path, &other), Vec::<String>::new());
}

/// The seed: a host that opens the engine on the envelope's plan, without its collection
/// declaration, is refused before any engine exists.
#[test]
fn an_engine_opened_on_the_plan_alone_is_refused() {
    let envelope = baked();
    let (_root, path) = directory();
    let plan_alone: Open = |envelope, session, origin| {
        let opened = CollectionPlan::decode(envelope, Admission::Open).unwrap();
        on_envelope(&opened.plan().encode(), session, origin)
    };
    let refused = Host::launch(&envelope, &path, plan_alone, draws(0)).err();
    assert_eq!(
        refused.as_deref(),
        Some("BadMagic"),
        "the plan is not an envelope"
    );
}

/// A test host's rows, written through the partition's writer over the store a device host
/// opens, before any engine runs: each `(key, title)` put in one strict commit.
fn seeded(envelope: &[u8], path: &Path, rows: &[(&str, &str)]) {
    let rows: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(i, &(key, title))| (key, title, i as f64 + 1.))
        .collect();
    seeded_with_stamps(envelope, path, &rows);
}

fn seeded_with_stamps(envelope: &[u8], path: &Path, rows: &[(&str, &str, f64)]) {
    use exact_collection_api::{Row, Value as Field};
    use exact_collection_door::{
        collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery,
        EditReply, OperationId, Write,
    };
    use exact_partition_writer::{Partition, Step, Writer};
    let opened = CollectionPlan::decode(envelope, Admission::Open).unwrap();
    let (app_id, name) = (
        opened.plan().app_id.as_str(),
        opened.declaration().name.clone(),
    );
    let schema = exact_engine_origin::descriptor(&opened, app_id).unwrap();
    let partition = Partition {
        origin_links: writer_links(&opened),
        schema: &schema,
        app_id,
        name: &name,
    };
    let directory = NativeDirectory::new(collection_partition(app_id, &name), Default::default());
    let mut writer = Writer::launch(directory, path, partition).unwrap();
    let epoch = writer.epoch();
    let mut run = |op| {
        let posted = writer.post(Posted::Origin(CollectionWork { capability: (), op }));
        if let Some(Answer::Origin { reply, .. }) = posted.unwrap() {
            return reply;
        }
        loop {
            if let Step::Answered(Answer::Origin { reply, .. }) = writer.step() {
                return reply;
            }
        }
    };
    let open = CollectionOp::Open {
        app_id: app_id.into(),
        name: name.clone(),
    };
    let CollectionReply::Opened(Ok(head)) = run(open) else {
        panic!("the seeding writer opens the collection");
    };
    let shape = exact_engine_origin::shape_id(&opened).unwrap();
    let row = |&(key, title, stamp): &(&str, &str, f64)| Row {
        shape,
        version: 1,
        fields: vec![
            Field::Text(key.to_string()),
            Field::Text(title.to_string()),
            Field::Number(stamp),
        ],
    };
    let edit = Edit {
        collection: collection_id(app_id, &name).unwrap(),
        op: OperationId { epoch, counter: 1 },
        expected_head: head,
        writes: rows.iter().map(|r| Write::Put(row(r))).collect(),
    };
    let committed = run(CollectionOp::Edit(edit));
    let CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed { .. })) = committed
    else {
        panic!("seeding: {committed:?}");
    };
}

/// Rows a test host seeded over `path`, then Notebook launched on a device over `again`:
/// the texts its list shows, or why its collection did not open.
fn notebook_over_seeded_rows(path: &Path, again: &Path) -> Result<Vec<String>, String> {
    let envelope = ported("apps/notebook");
    seeded(&envelope, path, &[("a", "seeded one"), ("b", "seeded two")]);
    let mut host = Host::launch(&envelope, again, on_envelope, draws(0))?;
    host.engine.open("/").map_err(|e| format!("{e:?}"))?;
    host.present();
    host.serve();
    if let Some(node) = host.node("unavailable") {
        let texts = host.engine.sync(Question::Text { node });
        return Err(format!("the collection did not open: {texts:?}"));
    }
    let node = host.node("notes").expect("the list");
    match host.engine.sync(Question::Text { node }) {
        Ok(Answered::Texts(texts)) => Ok(texts),
        other => Err(format!("the list's texts: {other:?}")),
    }
}

/// Notebook, compiled as a device build compiles it and opened through `Collecting::new`
/// with a fixed measure, lists the rows a test host seeded, in the collection's order.
#[test]
fn notebook_on_a_device_lists_the_rows_a_host_seeded() {
    let (_root, path) = directory();
    let listed = notebook_over_seeded_rows(&path, &path);
    assert_eq!(listed, Ok(vec!["seeded two".into(), "seeded one".into()]));
}

/// The seed: a device host launched over another directory than the one seeded lists none
/// of the rows.
#[test]
fn rows_seeded_in_another_directory_are_not_listed() {
    let ((_one, path), (_two, other)) = (directory(), directory());
    assert_eq!(notebook_over_seeded_rows(&path, &other), Ok(vec![]));
}

fn clocked_notebook() -> Vec<u8> {
    notebook_with(|source| source)
}

fn notebook_with(edit: impl FnOnce(String) -> String) -> Vec<u8> {
    let copy = tempfile::tempdir().unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notebook");
    std::fs::copy(app.join("app.json"), copy.path().join("app.json")).unwrap();
    let source = std::fs::read_to_string(app.join("app.contract")).unwrap();
    assert_eq!(source.matches("  epochAtZero: number\n").count(), 1);
    assert_eq!(source.matches("  action add\n").count(), 1);
    let source = source
        .replace(
            "  epochAtZero: number\n",
            "  epochAtZero: number\n  utcOffset: number\n  locale: string\n",
        )
        .replace(
            "  action add\n",
            "  state sampled = 0\n  action add\n    sampled = performanceNow()\n",
        );
    let path = copy.path().join("app.contract");
    std::fs::write(&path, edit(source)).unwrap();
    let contract::PortCompiled::Collection(app) = contract::compile_path_ported(&path).unwrap()
    else {
        panic!("Notebook declares one collection");
    };
    app.envelope
}

fn open_at(host: &mut Host, epoch: f64) {
    let launch = Launch {
        time: Some(WallTime {
            epoch_at_zero: epoch,
            utc_offset: 120.,
        }),
        place: Some(Place {
            locale: "fr-FR".into(),
            ..Place::default()
        }),
        ..Launch::NONE
    };
    launching_with(launch, || host.engine.open("/")).unwrap();
    host.present();
    host.serve();
}

fn stamps(host: &Host) -> Vec<f64> {
    let Some(Value::List(rows)) = host.engine.runner().unwrap().slot("notes") else {
        panic!("the window is a list");
    };
    rows.iter()
        .map(|row| {
            let Value::Record(fields) = row else {
                panic!("a row, not {row:?}")
            };
            let Value::Number(stamp) = fields[2] else {
                panic!("a number stamp")
            };
            stamp
        })
        .collect()
}

#[test]
fn collection_open_preserves_the_host_facts_and_seek_clock() {
    let (_root, path) = directory();
    let envelope = clocked_notebook();
    let mut host = Host::launch(&envelope, &path, on_envelope, draws(0)).unwrap();
    open_at(&mut host, 10_000_000.);
    host.add("first");
    host.serve();
    let runner = host.engine.runner().unwrap();
    assert_eq!(
        runner.now_ms(),
        0.,
        "a seek clock stays at zero until input moves it"
    );
    assert_eq!(runner.slot("sampled"), Some(&Value::Number(0.)));
    assert_eq!(stamps(&host), [10_000_000.]);
    host.dispatched(Event::Clock { by_ms: Some(32.) });
    host.add("second");
    host.serve();
    let runner = host.engine.runner().unwrap();
    assert_eq!(runner.slot("sampled"), Some(&Value::Number(32.)));
    assert_eq!(stamps(&host), [10_000_032., 10_000_000.]);
    let wall = runner.resource("wall").expect("exactTime settles at boot");
    assert_eq!(
        wall,
        &Value::record(vec![
            Value::Number(10_000_000.),
            Value::Number(120.),
            Value::str("fr-FR")
        ])
    );
}

#[test]
fn notebook_stamps_advance_on_a_fixed_seek_clock_and_after_a_backward_cold_open() {
    assert!(backward_reopen(true));
}

#[test]
fn a_cold_open_without_the_partition_stamp_floor_leaves_the_edit_last() {
    assert!(!backward_reopen(false));
}

fn backward_reopen(stamped: bool) -> bool {
    let (_root, path) = directory();
    let envelope = ported("apps/notebook");
    let mut host = Host::launch(&envelope, &path, on_envelope, draws(0)).unwrap();
    open_at(&mut host, 10_000_000.);
    for title in ["first", "second"] {
        host.add(title);
        host.serve();
    }
    let before = stamps(&host);
    assert_eq!(host.window(), ["second", "first"]);
    assert_eq!(before[0], before[1].next_up());
    drop(host);

    let (envelope, reopen): (_, Open) = if stamped {
        (envelope, on_envelope)
    } else {
        let ineligible = notebook_with(|source| {
            let anchor = "  action add\n";
            assert_eq!(source.matches(anchor).count(), 1);
            source.replace(
                anchor,
                "  action remove\n    write notes.remove(\"unused\")\n  action add\n",
            )
        });
        (ineligible, unstamped_envelope)
    };
    let mut reopened = Host::launch(&envelope, &path, reopen, draws(2)).unwrap();
    open_at(&mut reopened, 6_400_000.);
    assert_eq!(stamps(&reopened), before);
    let last = reopened.node("open-first").unwrap();
    reopened.dispatched(Event::Press { node: last });
    let title = reopened.node("title").unwrap();
    reopened.dispatched(Event::Text {
        node: title,
        text: "edited".into(),
    });
    let save = reopened.node("save").unwrap();
    reopened.dispatched(Event::Press { node: save });
    reopened.serve();
    let titles = reopened.window();
    let after = stamps(&reopened);
    if titles == ["edited", "second"] {
        assert_eq!(after[0], before[0].next_up());
        assert_eq!(after[1], before[0]);
        true
    } else {
        assert_eq!(titles, ["second", "edited"]);
        assert_eq!(after, [before[0], 6_400_000.]);
        false
    }
}

#[test]
fn a_maximum_stamp_refuses_save_by_name_and_keeps_the_head() {
    let (_root, path) = directory();
    let envelope = ported("apps/notebook");
    seeded_with_stamps(&envelope, &path, &[("at-max", "original", f64::MAX)]);
    let mut host = Host::launch(&envelope, &path, on_envelope, draws(0)).unwrap();
    open_at(&mut host, 10_000_000.);
    let head = host.engine.head().expect("opened with the seeded head");
    assert_eq!(head.seq, 1);
    let original = host.node("open-original").unwrap();
    host.dispatched(Event::Press { node: original });
    let title = host.node("title").unwrap();
    host.dispatched(Event::Text {
        node: title,
        text: "discarded".into(),
    });
    let save = host.node("save").unwrap();
    assert_eq!(
        host.engine.post(Event::Press { node: save }),
        Verdict::Queued
    );
    let verdict = host.engine.run();
    host.present();
    let plan = CollectionPlan::decode(&envelope, Admission::Open).unwrap();
    let result = plan
        .declaration()
        .sites
        .iter()
        .find(|site| site.operation == exact_plan::collection::Operation::Put)
        .and_then(|site| site.result)
        .expect("Save names a result");
    let plan = plan.plan();
    let name = plan.str(plan.slots[result.0 as usize].name);
    assert_eq!(
        host.engine.runner().unwrap().slot(name),
        Some(&Value::some(Value::record(vec![
            Value::str("collection-exhausted"),
            Value::str("a collection with room above its highest write stamp"),
            Value::str("admission"),
        ]))),
    );
    assert_eq!(verdict, Verdict::Accepted);
    assert!(host.node("save-failed").is_some());
    assert!(host.engine.take_collection_work().is_empty());
    assert!(host.engine.head() == Some(head));
    assert_eq!(host.window(), ["original"]);
    assert_eq!(stamps(&host), [f64::MAX]);
    drop(host);
    let mut reopened = Host::launch(&envelope, &path, on_envelope, draws(0)).unwrap();
    open_at(&mut reopened, 10_000_000.);
    assert!(reopened.engine.head() == Some(head));
    assert_eq!(reopened.window(), ["original"]);
    assert_eq!(stamps(&reopened), [f64::MAX]);
}

#[cfg(debug_assertions)]
#[test]
fn one_admitted_write_stamp_reads_only_the_ordered_prefix() {
    let envelope = ported("apps/notebook");
    for count in [1, 8] {
        let (_root, path) = directory();
        let keys: Vec<_> = (0..count).map(|index| format!("seed-{index}")).collect();
        let rows: Vec<_> = keys.iter().map(|key| (key.as_str(), "seeded")).collect();
        seeded(&envelope, &path, &rows);
        let mut host = Host::launch(&envelope, &path, on_envelope, draws(0)).unwrap();
        open_at(&mut host, 1.);
        let before = host.engine.counts();
        let start = std::time::Instant::now();
        host.add("newest");
        host.serve();
        let elapsed = start.elapsed();
        let after = host.engine.counts();
        let work = (
            after.stamp_floor_reads - before.stamp_floor_reads,
            after.stamped_points - before.stamped_points,
        );
        assert_eq!(host.window().first().unwrap(), "newest");
        assert_eq!(stamps(&host)[0], (count as f64).next_up());
        eprintln!("{count} retained rows: {work:?} (floor reads, stamped points), {elapsed:?}");
        assert_eq!(work, (1, 1));
    }
}
