//! A served collection's partition, with the origin engine that asks its source (W1, W10).
//!
//! The law, per reply of n rows, counted at the store interface by the operation that
//! caused it, and at the engine's window. The replace: one strict commit (none for a
//! refused reply), reading at most 2n + 16 store entries (per row written, its prior
//! record and its place, as the store's page law states; and a fixed few for the source's
//! head and its page). The window that shows the rows presents k = min(n, limit) rows,
//! the limit at most 256; the store's lease behind it reads a run of at most 256 rows
//! (LLP 1172.026.006 §5), so at most 2 min(n, 256) + 16 entries (an order entry and a
//! primary record per row, the head and the lease), whatever n is above 256. A second, identical reply is one strict commit too.
//! Seeds: a door that posts a replace per row, and a store handle that reads the whole
//! store back after each commit.

use crate::tests::*;
use crate::*;
use exact_collection_door::{CollectionKind, Collections};
use exact_core_origin::{
    descriptor, Capability, Collecting, CollectionCapability, CollectionLinks, Draws, Origin,
};
use exact_engine_api::{Engine, Reply, Verdict, Work};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_plan::Value as PlanValue;
use std::path::Path;
use std::time::Instant;

const APP_ID: &str = "dev.exact.products";

pub(super) const PRODUCTS: &str = r#"shape Product
  id: number
  title: string
source products() as shape Product[]
  url "https://products.example/items"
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

#[test]
fn a_served_partition_refuses_surplus_origin_links_before_taking_the_lease() {
    let bytes = envelope(PRODUCTS);
    let plan = CollectionPlan::decode(&bytes, Admission::Open).unwrap();
    let schema = descriptor(&plan, APP_ID).unwrap();
    let dir = Dir::<Lite>::default();
    let partition = Partition {
        origin_links: ProjectedOrigin::LINKS,
        schema: &schema,
        app_id: APP_ID,
        name: "items",
    };
    let before = dir.counts();
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("data");
    let refused = Writer::<_, ()>::launch(dir.clone(), &path, partition)
        .err()
        .expect("surplus origin links must refuse a served partition");
    assert_eq!(
        refused.to_string(),
        "collection \"items\": regenerate its product links from the admitted plan"
    );
    assert_eq!(dir.counts(), before, "the refused launch touched the store");
    assert!(!path.exists());

    let flat = Partition {
        origin_links: None,
        ..partition
    };
    let writer = Writer::<_, ()>::launch(dir.clone(), &path, flat).unwrap();
    assert_eq!(writer.epoch(), 1);
    assert_eq!(dir.counts().nexts, before.nexts + 1);
}

/// How the door between the engine and the writer behaves.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Door {
    Posts,
    /// The seed: each replace is posted as one replace per row.
    ReplacePerRow,
}

pub(super) struct Served {
    pub(super) engine: Collecting,
    pub(super) writer: Writer<'static, Dir, CollectionCapability>,
    door: Door,
    dir: Dir,
    /// Store entries read (range entries and gathered keys) by each kind of operation.
    pub(super) read_by_reads: usize,
    pub(super) read_by_replaces: usize,
}

pub(super) fn launch(dir: &Dir, path: &Path, door: Door) -> Served {
    launch_source(dir, path, door, PRODUCTS)
}

/// [`launch`] of the app `source`.
pub(super) fn launch_source(dir: &Dir, path: &Path, door: Door, source: &str) -> Served {
    let mut served = launch_held(dir, path, door, source);
    served.serve();
    served
}

/// [`launch_source`] before its first work is served.
pub(super) fn launch_held(dir: &Dir, path: &Path, door: Door, source: &str) -> Served {
    try_launch_held(dir, path, door, source).unwrap()
}

/// [`launch_source`] of an app whose collection needs the entries `collection` selects.
pub(super) fn launch_selected(
    dir: &Dir,
    path: &Path,
    source: &str,
    collection: CollectionLinks,
) -> Served {
    let mut served = try_launch_with(dir, path, Door::Posts, source, collection).unwrap();
    served.serve();
    served
}

/// [`launch_held`], or why the writer's launch was refused.
pub(super) fn try_launch_held(
    dir: &Dir,
    path: &Path,
    door: Door,
    source: &str,
) -> Result<Served, Refused> {
    try_launch_with(dir, path, door, source, CollectionLinks::FLAT)
}

fn try_launch_with(
    dir: &Dir,
    path: &Path,
    door: Door,
    source: &str,
    collection: CollectionLinks,
) -> Result<Served, Refused> {
    let bytes = envelope(source);
    let opened = CollectionPlan::decode_extended(&bytes, Admission::Open).unwrap();
    let schema = Box::leak(Box::new(descriptor(&opened, APP_ID).unwrap()));
    let partition = Partition {
        origin_links: None,
        schema,
        app_id: APP_ID,
        name: "items",
    };
    let writer = Writer::launch(dir.clone(), path, partition)?;
    let origin = Origin {
        app_id: APP_ID.into(),
        epoch: writer.epoch(),
        draws: Draws::Live(Box::new(|| [1; 16])),
    };
    let selection = collection
        .select(collection.decode(&bytes, Admission::Open).unwrap())
        .unwrap();
    let mut engine =
        Collecting::new_selected(selection, 7, Box::new(Fixed), VIEWPORT, origin).unwrap();
    engine.open("/").unwrap();
    present(&mut engine);
    Ok(Served {
        engine,
        writer,
        door,
        dir: dir.clone(),
        read_by_reads: 0,
        read_by_replaces: 0,
    })
}

impl Served {
    /// Post what the engine releases, step the writer and deliver each answer, until
    /// nothing is released.
    pub(super) fn serve(&mut self) {
        loop {
            let work = self.engine.take_collection_work();
            if work.is_empty() {
                return;
            }
            for item in work {
                let items = match (self.door, item.op) {
                    (Door::ReplacePerRow, CollectionOp::Replace { rows }) => (rows.into_iter())
                        .map(|row| CollectionWork {
                            capability: item.capability.clone(),
                            op: CollectionOp::Replace { rows: vec![row] },
                        })
                        .collect(),
                    (_, op) => vec![CollectionWork {
                        capability: item.capability,
                        op,
                    }],
                };
                for item in items {
                    let kind = item.op.kind();
                    let before = self.dir.counts();
                    assert!(self.writer.post(Posted::Origin(item)).unwrap().is_none());
                    let answered = answer(&mut self.writer);
                    let used = self.dir.counts() - before;
                    let entries = used.entries + used.gathered;
                    match kind {
                        CollectionKind::Read => self.read_by_reads += entries,
                        CollectionKind::Replace => self.read_by_replaces += entries,
                        _ => {}
                    }
                    if let Some(Answer::Origin { capability, reply }) = answered {
                        self.engine.deliver_collection(&capability, reply);
                        present(&mut self.engine);
                    }
                }
            }
        }
    }

    pub(super) fn request(&mut self) -> Work<Capability> {
        let [work] = <[_; 1]>::try_from(self.engine.take_work()).expect("one request");
        work
    }

    /// Answer the request with `body` and serve what it releases.
    pub(super) fn answer(&mut self, body: &[u8]) -> Verdict {
        let work = self.request();
        let reply = Reply::Response {
            status: 200,
            headers: vec![],
            body: body.to_vec(),
        };
        let verdict = self.engine.deliver(&work.capability, reply);
        present(&mut self.engine);
        self.serve();
        verdict
    }

    /// The presented rows' keys and titles, in order.
    pub(super) fn shown_rows(&self) -> Vec<(f64, String)> {
        let Some(PlanValue::List(rows)) = self.engine.slot("items") else {
            panic!("the window is a list");
        };
        (rows.iter())
            .map(|row| match row {
                PlanValue::Record(fields) => match (&fields[0], &fields[1]) {
                    (PlanValue::Number(key), title) => (*key, title.as_str().unwrap().to_owned()),
                    other => panic!("a key and a title: {other:?}"),
                },
                _ => panic!("a row"),
            })
            .collect()
    }

    /// The presented rows' titles, in order.
    pub(super) fn shown(&self) -> Vec<String> {
        let Some(PlanValue::List(rows)) = self.engine.slot("items") else {
            panic!("the window is a list");
        };
        (rows.iter())
            .map(|row| match row {
                PlanValue::Record(fields) => fields[1].as_str().unwrap().to_owned(),
                _ => panic!("a row"),
            })
            .collect()
    }
}

/// `n` rows in descending key order.
pub(super) fn reply(n: usize) -> Vec<u8> {
    let rows: Vec<String> = (1..=n)
        .rev()
        .map(|i| format!(r#"{{"title":"Product {i:05}","id":{i}}}"#))
        .collect();
    format!("[{}]", rows.join(",")).into_bytes()
}

/// What one reply cost.
#[derive(Debug)]
struct Reading {
    commits: usize,
    window: usize,
    replace_entries: usize,
    window_entries: usize,
}

/// The check: one reply of `n` rows, committed once, its window read at the limit, the
/// store's reads bounded by the window. A second, identical reply commits once more.
fn law(n: usize, door: Door, mutation: Mutation) -> Result<Reading, String> {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = launch(&dir, &path, door);
    let limit = served.engine.window_limit().expect("open");
    let k = n.min(limit);
    dir.mutate(mutation);
    let (before, rows_before) = (dir.counts(), served.engine.counts().read_rows);
    let (reads_before, replaces_before) = (served.read_by_reads, served.read_by_replaces);
    let started = Instant::now();
    let verdict = served.answer(&reply(n));
    let elapsed = started.elapsed();
    let used = dir.counts() - before;
    let reading = Reading {
        commits: used.strict,
        window: served.engine.counts().read_rows - rows_before,
        replace_entries: served.read_by_replaces - replaces_before,
        window_entries: served.read_by_reads - reads_before,
    };
    println!("n={n} limit={limit} {reading:?} {used:?} {elapsed:?}");
    if reading.commits != 1 {
        return Err(format!("{reading:?}: commits, not one"));
    }
    let shown = served.shown();
    let first: Vec<_> = (1..=k).map(|i| format!("Product {i:05}")).collect();
    if verdict != Verdict::Accepted || shown != first {
        return Err(format!(
            "{verdict:?}: shown {} rows, not 1..={k}",
            shown.len()
        ));
    }
    let run = n.min(256);
    if reading.window > k || reading.window_entries > 2 * run + 16 {
        return Err(format!(
            "{reading:?}: window over {k} rows or {} entries",
            2 * run + 16
        ));
    }
    if reading.replace_entries > 2 * n + 16 {
        return Err(format!("{reading:?}: replace over {} entries", 2 * n + 16));
    }
    // The same reply again: one more commit, the rows as they were. The request was asked
    // once; a second launch asks again.
    drop(served);
    let mut again = launch(&dir, &path, door);
    let before = dir.counts();
    again.answer(&reply(n));
    let used = dir.counts() - before;
    if used.strict != 1 || again.shown() != first {
        return Err(format!("a second reply: {} commits", used.strict));
    }
    Ok(reading)
}

#[test]
fn a_served_reply_is_one_commit_and_its_window_reads_at_most_the_limit() {
    for n in [32, 256, 2048] {
        let reading = law(n, Door::Posts, Mutation::None).unwrap();
        assert!(reading.window <= n.min(256), "{reading:?}");
    }
}

#[test]
fn seeded_replace_per_row_fails_the_law() {
    // A strict commit per row on a real store: the smallest size shows the refusal.
    let refused = law(32, Door::ReplacePerRow, Mutation::None).unwrap_err();
    assert!(refused.contains("commits, not one"), "{refused}");
}

#[test]
fn seeded_reading_the_whole_collection_back_fails_the_law() {
    for n in [32, 256, 2048] {
        let refused = law(n, Door::Posts, Mutation::ReadsAll).unwrap_err();
        assert!(refused.contains("entries"), "{refused}");
    }
}

/// A refused reply commits nothing and keeps what the window shows.
#[test]
fn a_refused_reply_commits_nothing() {
    let (dir, (_root, path)) = (Dir::default(), directory());
    let mut served = launch(&dir, &path, Door::Posts);
    served.answer(&reply(3));
    drop(served);
    let mut again = launch(&dir, &path, Door::Posts);
    let shown = again.shown();
    let before = dir.counts();
    again.answer(br#"[{"id":7,"title":"Product 7"},{"id":8}]"#);
    let used = dir.counts() - before;
    assert_eq!(used.strict, 0, "{used:?}");
    assert_eq!(again.shown(), shown);
    assert_eq!(shown.len(), 3);
}

impl Served {
    /// The collection's failure, as `failure(items)` reads it.
    pub(super) fn failure(&self) -> Option<String> {
        match self.engine.slot("#collection:failure:items") {
            Some(PlanValue::Option(Some(failure))) => Some(format!("{failure:?}")),
            _ => None,
        }
    }
}

/// The largest reply of the fixture's rows one strict commit holds (4 MiB of submitted
/// bytes, the store's batch limit), found by halving, and one row more refused whole by
/// name, the rows shown before it kept.
#[test]
#[ignore = "replaces tens of thousands of rows at each halving: run by hand"]
fn the_largest_reply_one_commit_holds() {
    let attempt = |n: usize| {
        let (dir, (_root, path)) = (Dir::default(), directory());
        let mut first = launch(&dir, &path, Door::Posts);
        first.answer(&reply(1));
        drop(first);
        let mut served = launch(&dir, &path, Door::Posts);
        let commits = dir.counts().strict;
        let body = reply(n);
        served.answer(&body);
        let committed = dir.counts().strict > commits;
        (
            committed,
            body.len(),
            served.failure(),
            served.shown().len(),
        )
    };
    let (mut fits, mut over) = (1, 200_000);
    while over - fits > 1 {
        let mid = (fits + over) / 2;
        match attempt(mid).0 {
            true => fits = mid,
            false => over = mid,
        }
    }
    let (committed, bytes, failure, _) = attempt(fits);
    assert!(committed && failure.is_none(), "{failure:?}");
    println!("largest reply: {fits} rows, {bytes} body bytes");
    let (committed, bytes, failure, shown) = attempt(over);
    println!("one row more: {over} rows, {bytes} body bytes: {failure:?}");
    let failure = failure.expect("refused");
    assert!(
        !committed && failure.contains("a reply too large for one commit"),
        "{failure}"
    );
    assert_eq!(shown, 1, "the rows shown before it stay");
}

#[test]
fn composite_key_nested_pointers_and_served_order_commit_and_keep_prior_rows_on_refusal() {
    let base = |order: &str| {
        format!(
            r#"shape Issue
  org: string
  id: number
  author: string
  tag: option<string>
source issues() as shape Issue[]
  url "https://issues.example/feed"
  pointer "/data/0/items"
collection items: Issue key (org, id) from issues()
  {order}
  author from "/author/name"
  tag from "/labels/0"
component Issues
  view
    column
      list virtualized=true height=384 estimated-item-height=48 testId="items"
        for item in items
          row height=48 testId=`row-${{item.org}}-${{item.id}}`
            text item.author
"#
        )
    };
    let rows_of = |served: &Served| -> Vec<(String, f64, String, Option<String>)> {
        let Some(PlanValue::List(rows)) = served.engine.slot("items") else {
            panic!("window list");
        };
        rows.iter()
            .map(|row| match row {
                PlanValue::Record(f) => {
                    assert_eq!(
                        f.len(),
                        4,
                        "no hidden served-position field in presented row"
                    );
                    let tag = match &f[3] {
                        PlanValue::Option(Some(v)) => Some(v.as_str().unwrap().to_owned()),
                        PlanValue::Option(None) => None,
                        other => panic!("option<string>: {other:?}"),
                    };
                    (
                        f[0].as_str().unwrap().to_owned(),
                        f[1].as_number().unwrap(),
                        f[2].as_str().unwrap().to_owned(),
                        tag,
                    )
                }
                _ => panic!("record"),
            })
            .collect()
    };
    let body = br#"{"data":[{"items":[{"org":"b","id":2,"author":{"name":"author-4"},"labels":["p0"]},{"org":"a","id":2,"author":{"name":"author-3"},"labels":[]},{"org":"a","id":1,"author":{"name":"author-1"},"labels":["bug"]}]}]}"#;

    // 1. Composite ascending order `(org, id)` commits in 1 strict batch and orders by (org, id).
    let (dir, (_root, path)) = (Dir::default(), directory());
    let src_asc = base("order (org, id)");
    let composite = CollectionLinks::FLAT
        .with_mapped_fields()
        .with_composite_window();
    let mut asc = launch_selected(&dir, &path, &src_asc, composite);
    let before = dir.counts();
    assert_eq!(asc.answer(body), Verdict::Accepted);
    assert_eq!((dir.counts() - before).strict, 1);
    assert_eq!(
        rows_of(&asc),
        vec![
            ("a".into(), 1.0, "author-1".into(), Some("bug".into())),
            ("a".into(), 2.0, "author-3".into(), None),
            ("b".into(), 2.0, "author-4".into(), Some("p0".into())),
        ]
    );

    // 2. `order served` preserves exact reply order through real store + relaunch.
    let (dir, (_root, path)) = (Dir::default(), directory());
    let src_served = base("order served");
    let in_order = CollectionLinks::FLAT
        .with_mapped_fields()
        .with_served_order();
    let mut srv = launch_selected(&dir, &path, &src_served, in_order);
    let before = dir.counts();
    assert_eq!(srv.answer(body), Verdict::Accepted);
    assert_eq!((dir.counts() - before).strict, 1);
    let expected_served = vec![
        ("b".into(), 2.0, "author-4".into(), Some("p0".into())),
        ("a".into(), 2.0, "author-3".into(), None),
        ("a".into(), 1.0, "author-1".into(), Some("bug".into())),
    ];
    assert_eq!(rows_of(&srv), expected_served);
    drop(srv);

    // 3. Relaunch sees the stored served-order rows; refused replies (duplicate composite key
    //    or 2^53+1 integer) commit 0 strict batches and leave stored rows unchanged.
    for refused_body in [
        br#"{"data":[{"items":[{"org":"x","id":1,"author":{"name":"author-new"}},{"org":"x","id":1,"author":{"name":"author-duplicate"}}]}]}"#.as_slice(),
        br#"{"data":[{"items":[{"org":"x","id":9007199254740993,"author":{"name":"author-inexact"}}]}]}"#.as_slice(),
    ] {
        let mut again = launch_selected(&dir, &path, &src_served, in_order);
        assert_eq!(rows_of(&again), expected_served);
        let before = dir.counts();
        again.answer(refused_body);
        assert_eq!((dir.counts() - before).strict, 0);
        assert_eq!(rows_of(&again), expected_served);
        assert!(again.failure().is_some());
    }
}
