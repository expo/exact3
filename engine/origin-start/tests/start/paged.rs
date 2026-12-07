//! A paged served collection's durable start: the normal start runs the paged writer for
//! a plan that pages, over an empty directory and over one holding a complete load. An
//! engine that names no paged worker is refused such a plan by name, and a page refused
//! while the end drains counts as a reply not stored.
use super::support::{directory, open, waker, Engine, Signal, BOUND, STALL};
use exact_collection_api::{Row, Scalar, Value};
use exact_collection_door::{CollectionOp, CollectionReply, CollectionWork, PageRefused};
use exact_engine_api::{Acknowledgement, Engine as _, Reply, Verdict};
use exact_engine_origin::{CollectionCapability, CollectionLinks, SelectedCollection};
use exact_origin_start::{
    Collection, Door, Launched, ProductLinks, Progress, StartRefused, Started, Why,
};
use exact_partition_writer::{paged::PagedWriter, Answer, NotPosted, Partition, Posted};
use exact_partition_writer::{Refused, Report};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_store_api::MAX_BATCH_BYTES;
use exact_store_file_host::{collection_partition, NativeDirectory};
use std::{
    path::Path,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

/// A served collection paged by a body cursor, as the origin engine's
/// `tests/fixtures/paged_served.contract` declares it.
const PAGED: &str = r#"shape Product
  id: number
  title: string
source products() as shape Product[]
  url "https://products.example/items"
  pointer "/items"
  next from "/next" query "cursor"
  max-pages 4
collection items: Product key id from products()
  order (id)
component Products
  view
    column
      list virtualized=true height=384 estimated-item-height=48 testId="items"
        for item in items
          row height=48 testId=`row-${item.id}`
            text item.title
"#;

/// The paged fixture's envelope, compiled beside a manifest that names its app.
fn envelope() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    std::fs::write(&path, PAGED).unwrap();
    let manifest = r#"{"name": "Pages", "app": {"id": "dev.exact.pages", "name": "Pages"}}"#;
    std::fs::write(dir.path().join("app.json"), manifest).unwrap();
    contract::compile_path_collection_mapped(&path)
        .unwrap()
        .envelope
}

fn read(
    bytes: &[u8],
    admission: Admission,
) -> Result<CollectionPlan, exact_plan::collection::Error> {
    CollectionPlan::decode_paged(bytes, admission).map(|(plan, _)| plan)
}

/// Load two pages of `plan`'s collection into the directory at `path` with the paged writer.
fn load(plan: &CollectionPlan, path: &Path) {
    let (app_id, name) = (&plan.plan().app_id, &plan.declaration().name);
    let schema = exact_engine_origin::descriptor(plan, app_id).unwrap();
    let collection = &schema.collections[0];
    let row = |id: u64| Row {
        shape: collection.shape,
        version: collection.version,
        fields: (collection.fields.iter())
            .map(|field| match field.scalar {
                Scalar::Number => Value::Number(id as f64),
                Scalar::Unsigned => Value::Unsigned(id),
                Scalar::Signed => Value::Signed(id as i64),
                _ => Value::Text(format!("item {id}")),
            })
            .collect(),
    };
    let partition = Partition {
        schema: &schema,
        app_id,
        name,
        origin_links: None,
    };
    let dir = NativeDirectory::new(collection_partition(app_id, name), Default::default());
    let mut writer = PagedWriter::launch(dir, path, partition, MAX_BATCH_BYTES).unwrap();
    let page = |load_id, page, final_page: bool, ids: std::ops::Range<u64>| {
        exact_partition_writer::paged::PageCommit {
            load_id,
            page,
            final_page,
            rows: ids.map(row).collect(),
            next_token: (!final_page).then(|| "a/b".into()),
        }
    };
    let first = writer.post_page(page(None, 1, false, 0..3)).unwrap();
    let last = writer.post_page(page(Some(first.load_id), 2, true, 3..5));
    assert_eq!(
        last.map(|ack| (ack.head.seq, ack.final_page)),
        Ok((2, true))
    );
    writer.close().unwrap();
}

/// The origin engine with no paged worker: the default of [`Collection::paged_worker`].
struct Unpaged(Engine);

impl Collection for Unpaged {
    type Capability = CollectionCapability;
    fn opening(&mut self) -> Option<CollectionWork<CollectionCapability>> {
        self.0.opening()
    }
    fn take_collection_work(&mut self) -> Vec<CollectionWork<CollectionCapability>> {
        self.0.take_collection_work()
    }
    fn deliver_collection(&mut self, c: &CollectionCapability, reply: CollectionReply) -> Verdict {
        self.0.deliver_collection(c, reply)
    }
    fn close_served(&mut self) {
        self.0.close_served()
    }
    fn unsaved(&self) -> usize {
        self.0.unsaved()
    }
    fn unconfirmed(&self) -> usize {
        self.0.unconfirmed()
    }
    fn rollbacks_owed(&self) -> usize {
        self.0.rollbacks_owed()
    }
    fn unstored_replies(&self) -> usize {
        self.0.unstored_replies()
    }
    fn unshown_refusals(&self) -> usize {
        self.0.unshown_refusals()
    }
}

fn links(_: &exact_plan::collection::Declaration) -> ProductLinks<CollectionLinks> {
    ProductLinks {
        collection: CollectionLinks::FLAT.with_paging(),
        writer: None,
    }
}

fn native(plan: &CollectionPlan) -> impl Fn() -> NativeDirectory + Clone + Send + 'static {
    let (app_id, name) = (plan.plan().app_id.clone(), plan.declaration().name.clone());
    move || NativeDirectory::new(collection_partition(&app_id, &name), Default::default())
}

/// The normal start of the paged envelope over `path`, driven to its end.
fn start<E: Collection>(
    bytes: &[u8],
    path: &Path,
    signal: &Arc<Signal>,
    open: impl FnOnce(Launched, SelectedCollection) -> Result<E, String> + 'static,
) -> Result<Progress<E>, StartRefused> {
    let plan = read(bytes, Admission::Open).unwrap();
    let starting = exact_origin_start::start_reading(
        read,
        links,
        bytes,
        path.to_owned(),
        native(&plan),
        exact_engine_origin::descriptor,
        BOUND,
        waker(signal),
        open,
    );
    Ok(super::support::drive(starting?, signal).0)
}

fn ready(progress: Progress<Engine>) -> Started<Engine> {
    match progress {
        Progress::Ready(started) => started,
        Progress::Refused(refused) => panic!("the start was refused: {:?}", refused.why),
        Progress::Waiting(_) => unreachable!("driven to its end"),
    }
}

/// Acknowledge every revision, post what the engine released, and pump on each wake
/// until nothing posted is unanswered. The host is first marked pumped: a wake the
/// start's last answer spent would otherwise leave the next answer without one.
fn settle<D: Door<CollectionCapability>>(started: &mut Started<Engine, D>, signal: &Signal) {
    started.door().pumped();
    let engine = &mut started.engine.0;
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
    let mut seen = signal.wakes();
    started.post_released();
    while started.outstanding != 0 {
        let next = signal.after(seen, Instant::now() + STALL);
        assert!(next > seen, "a posted unit must wake the host");
        seen = next;
        started.pump();
    }
}

/// Answer the one request out with a page of `ids`, naming a next page when `next`.
fn page<D: Door<CollectionCapability>>(
    started: &mut Started<Engine, D>,
    ids: std::ops::Range<u64>,
    next: bool,
) -> String {
    let work = started.engine.0.take_work();
    assert_eq!(work.len(), 1, "one request is out");
    let items: Vec<String> = ids
        .map(|id| format!("{{\"id\":{id},\"title\":\"item {id}\"}}"))
        .collect();
    let next = if next { "\"a/b\"" } else { "null" };
    let body = format!("{{\"items\":[{}],\"next\":{next}}}", items.join(","));
    let reply = Reply::Response {
        status: 200,
        headers: Vec::new(),
        body: body.into_bytes(),
    };
    let verdict = started.engine.0.deliver(&work[0].capability, reply);
    assert_eq!(verdict, Verdict::Accepted);
    work[0].url.clone()
}

/// The ids the window shows.
fn shown<D>(started: &Started<Engine, D>) -> Vec<u64> {
    let runner = started.engine.0.runner().unwrap();
    let Some(exact_plan::Value::List(rows)) = runner.slot("items") else {
        panic!("the window is a list");
    };
    (rows.iter())
        .map(|row| match row {
            exact_plan::Value::Record(fields) => match fields[0] {
                exact_plan::Value::Number(id) => id as u64,
                ref other => panic!("an id: {other:?}"),
            },
            other => panic!("a row: {other:?}"),
        })
        .collect()
}

fn opened(bytes: &[u8], path: &Path) -> (Started<Engine>, Arc<Signal>) {
    let signal = Arc::new(Signal::default());
    let mut started = ready(start(bytes, path, &signal, open).unwrap());
    started.engine.0.open("/").unwrap();
    settle(&mut started, &signal);
    (started, signal)
}

#[test]
fn the_normal_start_carries_two_pages_over_an_empty_directory_to_a_read() {
    let bytes = envelope();
    let (_root, path) = directory();
    let (mut started, signal) = opened(&bytes, &path);
    assert_eq!(shown(&started), Vec::<u64>::new());
    let first = page(&mut started, 0..3, true);
    settle(&mut started, &signal);
    assert_eq!(shown(&started), [0, 1, 2]);
    let second = page(&mut started, 3..5, false);
    settle(&mut started, &signal);
    assert_eq!(first, "https://products.example/items");
    assert_eq!(second, "https://products.example/items?cursor=a%2Fb");
    assert_eq!(shown(&started), [0, 1, 2, 3, 4]);
    assert!(started.engine.0.take_work().is_empty(), "the load ended");
    let ended = started.end(BOUND);
    let said = (ended.unsaved, ended.unstored_replies, ended.store_close);
    assert_eq!(said, (0, 0, None));
    drop(started);
    // A relaunch reads the two pages back from the directory.
    let (started, _signal) = opened(&bytes, &path);
    assert_eq!(shown(&started), [0, 1, 2, 3, 4]);
}

#[test]
fn a_paged_start_runs_the_paged_writer_over_a_complete_load() {
    let bytes = envelope();
    let plan = read(&bytes, Admission::Open).unwrap();
    let (_root, path) = directory();
    load(&plan, &path);
    // An engine with no paged worker is refused before any thread starts.
    let signal = Arc::new(Signal::default());
    let unpaged = start(&bytes, &path, &signal, |launched, selection| {
        open(launched, selection).map(Unpaged)
    });
    let unpaged = unpaged
        .map(|_| ())
        .map_err(|refused| format!("{:?}", refused.why));
    let name = plan.declaration().name.as_str();
    assert_eq!(unpaged, Err(format!("{:?}", Why::product_links(name))));
    assert_eq!(signal.wakes(), 0, "no writer was launched");
    let (started, _signal) = opened(&bytes, &path);
    assert_eq!(shown(&started), [0, 1, 2, 3, 4]);
}

/// The writer, with each page's commit answered by a refusal the host holds until the
/// end drains it.
struct Refusing<D> {
    inner: D,
    answers: mpsc::Sender<Report<CollectionCapability>>,
}

impl<D: Door<CollectionCapability>> Door<CollectionCapability> for Refusing<D> {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        let Posted::Origin(CollectionWork {
            capability,
            op: CollectionOp::CommitPage(_),
        }) = work
        else {
            return self.inner.post(work);
        };
        let reply = CollectionReply::Paged(Box::new(Err(PageRefused::DifferentRows)));
        let answer = Answer::Origin { capability, reply };
        self.answers.send(Report::Answered(answer)).unwrap();
        Ok(())
    }
    fn pumped(&self) {
        self.inner.pumped()
    }
    fn close(&self) -> Result<usize, Refused> {
        self.inner.close()
    }
}

#[test]
fn a_page_refused_while_the_end_drains_is_a_reply_not_stored() {
    let bytes = envelope();
    let (_root, path) = directory();
    let (started, _signal) = opened(&bytes, &path);
    let answers = started.answers();
    let mut started = started.with_door(|inner| Refusing { inner, answers });
    page(&mut started, 0..3, true);
    let engine = &mut started.engine.0;
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
    started.post_released();
    assert_eq!(started.outstanding, 1, "the page's commit is held");
    let ended = started.end(Duration::from_secs(20));
    let said = (ended.unsaved, ended.unstored_replies, ended.store_close);
    assert_eq!(said, (0, 1, None), "the refused page is not stored");
}
