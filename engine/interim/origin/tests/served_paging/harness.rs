//! A paged served collection driven end to end: the origin engine over a feed of pages,
//! its page commits carried to the paged partition writer over a store in memory, and the
//! window read back. Shared by `tests/served_paging.rs`, which runs each check on the
//! product, and the engine's unit tests, which run them again on seeded engines and show
//! each refuses its seed. A check answers `Err` with what it found instead of panicking.
#![allow(dead_code)]

use super::engine::{Collecting, CollectionCapability, CollectionLinks, Origin, PageCounts};
use exact_collection_api::Descriptor;
use exact_collection_door::{CollectionOp, CollectionWork, Collections};
use exact_engine_api::{Acknowledgement, Engine, Metrics, Platform, Reply, Verdict, Work};
use exact_engine_interim::{DEFAULT_VIEWPORT, LISTS_WITHOUT_SEEK};
use exact_partition_writer::{paged::PagedWriter, Partition};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_plan::Value;
use exact_runner::runner::{Draws, OriginCounts, RequestLinks};
use exact_runner::RunnerLinks;
use exact_store_api::{Admission as StoreAdmission, Epoch, Refusal, StoreDirectory};
use exact_store_memory::{Directories, Memory};
use std::path::Path;
use std::rc::Rc;

pub const APP: &str = "dev.example.feed";
pub const FIRST: &str = "https://feed.example/items";

/// How a page names the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// A cursor at `/next` in the body, sent as the `cursor` query field.
    Cursor,
    /// A `Link` header with `rel="next"`.
    Link,
}

/// A feed's declaration, compiled: its plan, envelope, catalog and emitted links.
pub struct Feed {
    pub next: Next,
    /// The source's URL as declared: page 1's request.
    pub first: String,
    /// Whether the title is read from `/name`.
    pub mapped: bool,
    pub envelope: Vec<u8>,
    pub schema: &'static Descriptor<'static>,
    pub links: CollectionLinks,
    pub emitted: String,
}

impl Feed {
    pub fn new(next: Next, max_pages: u16, served_order: bool) -> Self {
        Self::declared(next, max_pages, served_order, false, FIRST)
    }

    /// A feed whose title is read from each row's `/name`.
    pub fn mapped(next: Next) -> Self {
        Self::declared(next, 50, false, true, FIRST)
    }

    /// A feed declared at `url`, spelled as written.
    pub fn at(next: Next, url: &str) -> Self {
        Self::declared(next, 50, false, false, url)
    }

    fn declared(next: Next, max_pages: u16, served_order: bool, mapped: bool, url: &str) -> Self {
        let next_line = match next {
            Next::Cursor => "  next from \"/next\" query \"cursor\"\n",
            Next::Link => "  next link\n",
        };
        let order = if served_order {
            "  order served\n"
        } else {
            "  order (id)\n"
        };
        let order = match mapped {
            true => format!("{order}  title from \"/name\"\n"),
            false => order.to_owned(),
        };
        let source = format!(
            "shape Item\n  id: number\n  title: string\nsource feed() as shape Item[]\n  url \
             \"{url}\"\n  pointer \"/items\"\n{next_line}  max-pages {max_pages}\ncollection \
             items: Item key id from feed()\n{order}component Feed\n  view\n    column\n      \
             list virtualized=true height=384 estimated-item-height=48 testId=\"items\"\n        \
             for item in items\n          row height=48 testId=`row-${{item.id}}`\n            \
             text item.title\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.contract");
        std::fs::write(&path, &source).unwrap();
        let compiled = contract::compile_path_collection_mapped(&path).unwrap();
        let emitted = exact_core_link::emit_collection(&compiled.plan);
        let links = match (served_order, mapped) {
            (true, _) => CollectionLinks::FLAT.with_served_order().with_paging(),
            (false, true) => CollectionLinks::FLAT.with_mapped_fields().with_paging(),
            (false, false) => CollectionLinks::FLAT.with_paging(),
        };
        let (plan, _) = CollectionPlan::decode_paged(&compiled.envelope, Admission::Open).unwrap();
        let schema = super::engine::descriptor(&plan, APP).unwrap();
        Self {
            next,
            first: url.into(),
            mapped,
            envelope: compiled.envelope,
            schema: Box::leak(Box::new(schema)),
            links,
            emitted,
        }
    }

    fn partition(&self) -> Partition<'static> {
        Partition {
            schema: self.schema,
            app_id: APP,
            name: "items",
            origin_links: None,
        }
    }

    /// The URL of page `page` (from 1): what the engine asks when the page before names it.
    pub fn url(&self, page: u32) -> String {
        let first = &self.first;
        match (page, self.next) {
            (1, _) => first.clone(),
            (_, Next::Cursor) => format!("{first}?cursor=c{page}"),
            (_, Next::Link) => format!("{first}?page={page}"),
        }
    }

    /// The page of the URL asked, if the feed serves it.
    pub fn page_of(&self, url: &str) -> Option<u32> {
        let first = &self.first;
        if url == first {
            return Some(1);
        }
        let tail = match self.next {
            Next::Cursor => url.strip_prefix(&format!("{first}?cursor=c"))?,
            Next::Link => url.strip_prefix(&format!("{first}?page="))?,
        };
        tail.parse().ok()
    }

    /// A page's reply holding `rows` and naming `next` (a page number, or a URL as sent).
    pub fn reply(&self, rows: &[(u64, String)], next: Option<Place>) -> Reply {
        let items: Vec<String> = (rows.iter())
            .map(|(id, title)| match self.mapped {
                true => format!("{{\"id\":{id},\"title\":\"x\",\"name\":{title:?}}}"),
                false => format!("{{\"id\":{id},\"title\":{title:?}}}"),
            })
            .collect();
        let mut headers = Vec::new();
        let next_field = match (self.next, &next) {
            (Next::Cursor, Some(Place::Page(page))) => format!("\"c{page}\""),
            (Next::Cursor, Some(Place::Raw(token))) => format!("{token:?}"),
            (Next::Cursor, None) => "null".into(),
            (Next::Link, place) => {
                let target = match place {
                    Some(Place::Page(page)) => Some(self.url(*page)),
                    Some(Place::Raw(url)) => Some(url.clone()),
                    None => None,
                };
                if let Some(target) = target {
                    headers.push(("Link".into(), format!("<{target}>; rel=\"next\"")));
                }
                "null".into()
            }
        };
        let body = format!("{{\"items\":[{}],\"next\":{next_field}}}", items.join(","));
        Reply::Response {
            status: 200,
            headers,
            body: body.into_bytes(),
        }
    }
}

/// Where a page says the next one is.
#[derive(Clone, Debug)]
pub enum Place {
    Page(u32),
    /// A cursor or a URL, sent as written.
    Raw(String),
}

/// One store registry, shared by every launch of a test.
#[derive(Clone, Default)]
pub struct Shared(Rc<Directories>);

impl StoreDirectory for Shared {
    type Handle = Memory;
    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Memory, Refusal> {
        self.0.open(dir, epoch)
    }
    fn open_next(&self, dir: &Path) -> Result<(Memory, Epoch), Refusal> {
        self.0.open_next(dir)
    }
    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut StoreAdmission<'_>,
    ) -> Result<Option<(Memory, Epoch)>, Refusal> {
        self.0.open_next_when(dir, admit)
    }
    fn close(&self, store: Memory) -> Result<(), Refusal> {
        self.0.close(store)
    }
    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        self.0.destroy(dir)
    }
}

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

fn links() -> RunnerLinks {
    RunnerLinks {
        requests: Some(&RequestLinks::LINKED),
        lists: Some(&LISTS_WITHOUT_SEEK),
        ..RunnerLinks::CORE
    }
}

const PATH: &str = "/feed/partition";

/// The engine, the paged writer it posts to, and the work out between them.
pub struct Host {
    pub engine: Collecting,
    pub writer: PagedWriter<'static, Shared>,
    /// Requests asked and not yet answered.
    pub requests: Vec<Work<super::engine::Capability>>,
    /// Page commits released and not yet answered.
    pub commits: Vec<exact_collection_door::CollectionWork<super::engine::CollectionCapability>>,
    /// The most requests and commits out at once.
    pub most_out: usize,
    /// Every URL asked, in order.
    pub asked: Vec<String>,
    /// Each page commit's next-page token, as released to the writer, in order.
    pub tokens: Vec<Option<String>>,
    /// Every verdict that was not `Accepted`.
    pub refused: Vec<String>,
}

impl Host {
    /// Open the feed's engine over the writer launched on `dir`, `prepare` it, and serve
    /// its open and first read.
    pub fn open(feed: &Feed, dir: &Shared, prepare: &dyn Fn(&mut Collecting)) -> Self {
        let origin = Origin {
            app_id: APP.into(),
            epoch: 1,
            draws: Draws::Live(Box::new(|| [7; 16])),
        };
        let engine = Collecting::new_selected(
            &feed.envelope,
            7,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            links().into(),
            feed.links,
            origin,
        )
        .unwrap();
        let writer =
            PagedWriter::launch(dir.clone(), Path::new(PATH), feed.partition(), 1 << 20).unwrap();
        let mut host = Self {
            engine,
            writer,
            requests: Vec::new(),
            commits: Vec::new(),
            most_out: 0,
            asked: Vec::new(),
            tokens: Vec::new(),
            refused: Vec::new(),
        };
        prepare(&mut host.engine);
        host.engine.open("/").unwrap();
        host.present();
        host.serve();
        host
    }

    fn present(&mut self) {
        while let Some(revision) = self.engine.take_revision().unwrap() {
            let header = revision.header;
            let ack = Acknowledgement::new(header.session, header.revision, header.generation);
            assert_eq!(self.engine.acknowledge(ack), Verdict::Accepted);
        }
    }

    /// Take the work the engine released: requests, page commits and other collection
    /// work, answered at once by the writer.
    fn poll(&mut self) {
        let mut other = Vec::new();
        for item in self.engine.take_collection_work() {
            match item.op {
                CollectionOp::CommitPage(ref page) => {
                    self.tokens.push(page.next_token.clone());
                    self.commits.push(item)
                }
                _ => other.push(item),
            }
        }
        for work in self.engine.take_work() {
            self.asked.push(work.url.clone());
            self.requests.push(work);
        }
        self.most_out = self.most_out.max(self.requests.len() + self.commits.len());
        for item in other {
            let reply = self.writer.answer(item.op);
            let verdict = self.engine.deliver_collection(&item.capability, reply);
            self.note(verdict);
            self.present();
        }
    }

    fn note(&mut self, verdict: Verdict) {
        if verdict != Verdict::Accepted {
            self.refused.push(format!("{verdict:?}"));
        }
    }

    /// Answer page commits and other collection work until none is out.
    pub fn serve(&mut self) {
        loop {
            self.poll();
            if self.commits.is_empty() {
                self.poll();
                if self.commits.is_empty() {
                    return;
                }
            }
            let item = self.commits.remove(0);
            let reply = self.writer.answer(item.op);
            let verdict = self.engine.deliver_collection(&item.capability, reply);
            self.note(verdict);
            self.present();
        }
    }

    /// Answer the one request out with `reply`, then serve what it released.
    pub fn answer(&mut self, reply: Reply) -> Result<Verdict, String> {
        self.poll();
        if self.requests.len() != 1 {
            return Err(format!("{} requests out, not one", self.requests.len()));
        }
        let work = self.requests.remove(0);
        let verdict = self.engine.deliver(&work.capability, reply);
        self.present();
        self.serve();
        Ok(verdict)
    }

    /// Answer the one request out with `reply` and answer the page commits it releases,
    /// holding every window read asked meanwhile: the reads held.
    pub fn answer_holding_reads(
        &mut self,
        reply: Reply,
    ) -> Result<Vec<CollectionWork<CollectionCapability>>, String> {
        self.poll();
        if self.requests.len() != 1 {
            return Err(format!("{} requests out, not one", self.requests.len()));
        }
        let work = self.requests.remove(0);
        let verdict = self.engine.deliver(&work.capability, reply);
        self.note(verdict);
        self.present();
        let mut held = Vec::new();
        loop {
            let released = self.engine.take_collection_work();
            if released.is_empty() {
                return Ok(held);
            }
            for CollectionWork { capability, op } in released {
                if matches!(op, CollectionOp::Read { .. }) {
                    held.push(CollectionWork { capability, op });
                    continue;
                }
                let reply = self.writer.answer(op);
                let verdict = self.engine.deliver_collection(&capability, reply);
                self.note(verdict);
                self.present();
            }
        }
    }

    /// Answer reads [`Host::answer_holding_reads`] held, then serve what they released.
    pub fn answer_held(&mut self, held: Vec<CollectionWork<CollectionCapability>>) {
        for CollectionWork { capability, op } in held {
            let reply = self.writer.answer(op);
            let verdict = self.engine.deliver_collection(&capability, reply);
            self.note(verdict);
            self.present();
        }
        self.serve();
    }

    /// Serve the feed's pages, `page(n)` answering page `n`'s request, until no request
    /// is out or `limit` requests were answered.
    pub fn run(
        &mut self,
        feed: &Feed,
        limit: usize,
        page: &dyn Fn(u32) -> Reply,
    ) -> Result<(), String> {
        for _ in 0..limit {
            self.poll();
            let Some(work) = self.requests.first() else {
                return Ok(());
            };
            let number = feed
                .page_of(&work.url)
                .ok_or_else(|| format!("asked {} which the feed does not serve", work.url))?;
            let verdict = self.answer(page(number))?;
            self.note(verdict);
        }
        Ok(())
    }

    /// The rows the window shows, as (id, title).
    pub fn shown(&self) -> Vec<(u64, String)> {
        let runner = self.engine.runner().expect("open");
        let Some(Value::List(rows)) = runner.slot("items") else {
            return Vec::new();
        };
        (rows.iter())
            .map(|row| match row {
                Value::Record(fields) => (
                    match &fields[0] {
                        Value::Number(id) => *id as u64,
                        other => panic!("an id: {other:?}"),
                    },
                    fields[1].as_str().unwrap_or_default().to_owned(),
                ),
                other => panic!("a row: {other:?}"),
            })
            .collect()
    }

    /// The ids the store holds, in its order, read as a fresh read would.
    pub fn stored(&mut self) -> Vec<u64> {
        let window = self.writer.read(256).unwrap();
        (window.rows.iter())
            .map(|presented| match &presented.row.fields[0] {
                exact_collection_api::Value::Signed(id) => *id as u64,
                exact_collection_api::Value::Number(n) => *n as u64,
                other => panic!("an id: {other:?}"),
            })
            .collect()
    }

    /// The rows a cold read of the store shows in a window of the engine's limit, as
    /// (id, title): what a fresh launch would show.
    pub fn cold(&mut self) -> Vec<(u64, String)> {
        let limit = self.engine.window_limit().expect("a window");
        let window = self.writer.read(limit).unwrap();
        (window.rows.iter())
            .map(|presented| {
                let fields = &presented.row.fields;
                let id = match &fields[0] {
                    exact_collection_api::Value::Signed(id) => *id as u64,
                    exact_collection_api::Value::Number(n) => *n as u64,
                    other => panic!("an id: {other:?}"),
                };
                let title = match &fields[1] {
                    exact_collection_api::Value::Text(text) => text.clone(),
                    other => panic!("a title: {other:?}"),
                };
                (id, title)
            })
            .collect()
    }

    /// `failure(items)`'s reason, if set.
    pub fn failure(&self) -> Option<String> {
        let runner = self.engine.runner().expect("open");
        match runner.slot("#collection:failure:items") {
            Some(Value::Option(Some(record))) => match &**record {
                Value::Record(fields) => Some(fields[2].as_str().unwrap_or_default().to_owned()),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn flag(&self, name: &str) -> bool {
        let runner = self.engine.runner().expect("open");
        matches!(
            runner.slot(&format!("#collection:{name}:items")),
            Some(Value::Bool(true))
        )
    }

    pub fn counts(&self) -> OriginCounts {
        self.engine.counts()
    }

    pub fn page_counts(&self) -> PageCounts {
        self.engine.page_counts().expect("a paged collection")
    }
}

/// Rows `ids` titled by `title`.
pub fn rows(ids: impl Iterator<Item = u64>, title: &str) -> Vec<(u64, String)> {
    ids.map(|id| (id, format!("{title} {id}"))).collect()
}

/// A feed of `pages` pages of `size` rows each, page `p` holding ids `p, p + pages, ...`,
/// each naming the next.
pub fn interleaved(feed: &Feed, pages: u32, size: u64) -> impl Fn(u32) -> Reply + '_ {
    move |page| {
        let ids = (0..size).map(|i| u64::from(page) + i * u64::from(pages));
        let next = (page < pages).then_some(Place::Page(page + 1));
        feed.reply(&rows(ids, "a"), next)
    }
}

/// Check: a feed of five pages loads one page at a time, each asked once, after its
/// predecessor committed, and the window and the store hold every row.
pub fn five_pages(
    next: Next,
    served: bool,
    prepare: &dyn Fn(&mut Collecting),
) -> Result<(), String> {
    five_pages_of(Feed::new(next, 50, served), served, prepare)
}

/// [`five_pages`] over `feed`.
pub fn five_pages_of(
    feed: Feed,
    served: bool,
    prepare: &dyn Fn(&mut Collecting),
) -> Result<(), String> {
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    host.run(&feed, 20, &interleaved(&feed, 5, 20))?;
    if host.most_out != 1 {
        return Err(format!(
            "{} requests and commits were out at once",
            host.most_out
        ));
    }
    let expected: Vec<String> = (1..=5).map(|page| feed.url(page)).collect();
    if host.asked != expected {
        return Err(format!("asked {:?}, not {expected:?}", host.asked));
    }
    let counts = host.page_counts();
    if (counts.requests, counts.commits, counts.answered) != (5, 5, 5) {
        return Err(format!("page counts {counts:?}"));
    }
    // Each title is the served one, read at its pointer when the feed maps it.
    if let Some((id, title)) = (host.shown().iter()).find(|(id, title)| *title != format!("a {id}"))
    {
        return Err(format!("row {id} shows {title:?}"));
    }
    let mut ids: Vec<u64> = host.shown().iter().map(|(id, _)| *id).collect();
    if !served {
        let sorted: Vec<u64> = (1..=100).collect();
        if ids != sorted {
            return Err(format!("the window shows {ids:?}"));
        }
    } else {
        // Served order is the order of arrival: page by page.
        let arrival: Vec<u64> = (1..=5)
            .flat_map(|page| (0..20).map(move |i| page + i * 5))
            .collect();
        if ids != arrival {
            return Err(format!("the window shows {ids:?}, not the order served"));
        }
    }
    ids.sort();
    let mut stored = host.stored();
    stored.sort();
    if stored != ids || ids.len() != 100 {
        return Err(format!("the store holds {} rows", stored.len()));
    }
    if host.failure().is_some() || host.flag("pending") || !host.flag("current") {
        return Err(format!("settled as {:?}", host.failure()));
    }
    if host.shown() != host.cold() {
        return Err("the window shown differs from a cold read of the store".into());
    }
    if !host.refused.is_empty() {
        return Err(format!("refused {:?}", host.refused));
    }
    Ok(())
}

/// Check: a page whose reply is refused at page 3 (`third`) leaves pages 1 and 2 committed,
/// asks nothing after it, and names `reason`.
pub fn refused_at_third(
    next: Next,
    max_pages: u16,
    third: &dyn Fn(&Feed) -> Reply,
    reason: &str,
    prepare: &dyn Fn(&mut Collecting),
) -> Result<(), String> {
    let feed = Feed::new(next, max_pages, false);
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    let pages = interleaved(&feed, 5, 20);
    host.run(&feed, 20, &|page| match page {
        3 => third(&feed),
        page => pages(page),
    })?;
    let mut stored = host.stored();
    stored.sort();
    let expected: Vec<u64> = (0..20).flat_map(|i| [1 + i * 5, 2 + i * 5]).collect();
    let mut expected = expected;
    expected.sort();
    if stored != expected {
        return Err(format!("the store holds {stored:?}, not pages 1 and 2"));
    }
    if host.asked.len() != 3 {
        return Err(format!("asked {:?}", host.asked));
    }
    match host.failure() {
        Some(found) if reason.is_empty() || found == reason => {}
        other => return Err(format!("failed with {other:?}, not {reason:?}")),
    }
    let shown: Vec<u64> = host.shown().iter().map(|(id, _)| *id).collect();
    if shown != expected {
        return Err(format!("the window shows {shown:?}"));
    }
    Ok(())
}

/// Check: a next place repeated on page 3 is refused before page 3 commits.
pub fn repeated_place(next: Next, prepare: &dyn Fn(&mut Collecting)) -> Result<(), String> {
    let back = |feed: &Feed| {
        let ids = (0..20).map(|i| 3 + i * 5);
        let place = match feed.next {
            Next::Cursor => Place::Page(2),
            Next::Link => Place::Raw(FIRST.into()),
        };
        feed.reply(&rows(ids, "a"), Some(place))
    };
    refused_at_third(next, 50, &back, "RepeatedNextCursor", prepare)
}

/// Check: a page past `max-pages` that names a next page is refused before it commits.
pub fn page_cap(next: Next, prepare: &dyn Fn(&mut Collecting)) -> Result<(), String> {
    let pages = |feed: &Feed| interleaved(feed, 5, 20)(3);
    refused_at_third(next, 3, &pages, "PageCapExceeded", prepare)
}

/// Check: off-window pages read nothing and visit each of their rows once; the work of a
/// page does not grow with the rows loaded before it. Returns the last page's counts.
pub fn off_window_law(
    pages: u32,
    size: u64,
    (next, served): (Next, bool),
    prepare: &dyn Fn(&mut Collecting),
) -> Result<OriginCounts, String> {
    let feed = Feed::new(next, 50, served);
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    let limit = host.engine.window_limit().expect("a window");
    if size < limit as u64 {
        return Err(format!(
            "a page of {size} rows does not fill a window of {limit}"
        ));
    }
    // Page p holds ids after every earlier page's: each page past the first is off the
    // window the first fills.
    let page = |page: u32| {
        let start = u64::from(page - 1) * size;
        let next = (page < pages).then_some(Place::Page(page + 1));
        feed.reply(&rows(start + 1..start + size + 1, "a"), next)
    };
    let mut last = host.counts();
    for number in 1..=pages {
        let before = host.counts();
        let verdict = host.answer(page(number))?;
        if verdict != Verdict::Accepted {
            return Err(format!("page {number}: {verdict:?}"));
        }
        let after = host.counts();
        if number > 1 {
            let (reads, diffed) = (after.reads - before.reads, after.diffed - before.diffed);
            if reads != 0 || after.read_rows != before.read_rows || diffed != size as usize {
                return Err(format!(
                    "page {number} of {pages}: {reads} reads, {} rows read, {diffed} rows \
                     visited, for {size} rows off the window",
                    after.read_rows - before.read_rows
                ));
            }
        }
        last = OriginCounts {
            reads: after.reads - before.reads,
            diffed: after.diffed - before.diffed,
            ..after
        };
    }
    let first: Vec<u64> = host.shown().iter().map(|(id, _)| *id).collect();
    if first != (1..=limit as u64).collect::<Vec<_>>() {
        return Err(format!("the window shows {} rows", first.len()));
    }
    if host.flag("pending") || !host.flag("current") || host.failure().is_some() {
        return Err("the load did not settle at its last page".into());
    }
    if host.shown() != host.cold() {
        return Err("the window shown differs from a cold read of the store".into());
    }
    Ok(last)
}

/// Check: a page that fails at page 3 (an HTTP error, a body cut short, a next page on
/// another origin) leaves pages 1 and 2 as they were committed.
pub fn failed_third(prepare: &dyn Fn(&mut Collecting)) -> Result<(), String> {
    let status = |_: &Feed| Reply::Response {
        status: 500,
        headers: Vec::new(),
        body: b"unavailable".to_vec(),
    };
    refused_at_third(Next::Cursor, 50, &status, "", prepare).map_err(|e| format!("500: {e}"))?;
    let cut = |_: &Feed| Reply::Response {
        status: 200,
        headers: Vec::new(),
        body: br#"{"items":[{"id":3,"title":"#.to_vec(),
    };
    refused_at_third(Next::Cursor, 50, &cut, "", prepare).map_err(|e| format!("cut: {e}"))?;
    let away = |feed: &Feed| {
        let ids = (0..20).map(|i| 3 + i * 5);
        let place = Place::Raw("https://elsewhere.example/items?page=4".into());
        feed.reply(&rows(ids, "a"), Some(place))
    };
    refused_at_third(Next::Link, 50, &away, "CrossOriginNext", prepare)
        .map_err(|e| format!("cross-origin: {e}"))
}

/// Check: in served order, a key a later page repeats keeps the place its first page
/// gave it, with the later page's fields.
pub fn repeated_key_in_place(prepare: &dyn Fn(&mut Collecting)) -> Result<(), String> {
    let feed = Feed::new(Next::Cursor, 50, true);
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    let first = rows(1..21, "a");
    let mut second = vec![(5, "b 5".to_owned())];
    second.extend(rows(21..40, "a"));
    host.answer(feed.reply(&first, Some(Place::Page(2))))?;
    let before = host.counts();
    host.answer(feed.reply(&second, None))?;
    let after = host.counts();
    // In the window: one row edited in place, nineteen added, each visited once, no read.
    let work = (
        after.reads - before.reads,
        after.diffed - before.diffed,
        after.changed - before.changed,
        after.entering - before.entering,
    );
    if work != (0, 20, 1, 19) {
        return Err(format!(
            "page 2 did (reads, visits, edits, entries) {work:?}"
        ));
    }
    let mut expected = rows(1..40, "a");
    expected[4].1 = "b 5".into();
    if host.shown() != expected {
        return Err(format!("the window shows {:?}", host.shown()));
    }
    let stored = host.stored();
    if stored != (1..40).collect::<Vec<_>>() {
        return Err(format!("the store holds {stored:?} in its order"));
    }
    if host.shown() != host.cold() {
        return Err("the window shown differs from a cold read of the store".into());
    }
    Ok(())
}

/// Check: a close cancels the page asked and the next page a commit out would name; the
/// pages committed stay, and nothing more is asked.
pub fn close_cancels(prepare: &dyn Fn(&mut Collecting)) -> Result<(), String> {
    let feed = Feed::new(Next::Cursor, 50, false);
    let pages = interleaved(&feed, 5, 20);
    // A request out at close.
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    host.answer(pages(1))?;
    host.poll();
    let work = host.requests.pop().ok_or("page 2 is not asked")?;
    host.engine.close_served();
    let verdict = host.engine.deliver(&work.capability, pages(2));
    if verdict != Verdict::Cancelled {
        return Err(format!("page 2 after close: {verdict:?}"));
    }
    host.serve();
    if !host.requests.is_empty() || !host.commits.is_empty() || host.asked.len() != 2 {
        return Err(format!("after close: asked {:?}", host.asked));
    }
    // A commit out at close: it is answered, and names nothing more.
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    host.poll();
    let work = host.requests.pop().ok_or("page 1 is not asked")?;
    let verdict = host.engine.deliver(&work.capability, pages(1));
    if verdict != Verdict::Accepted {
        return Err(format!("page 1: {verdict:?}"));
    }
    host.poll();
    if host.commits.len() != 1 {
        return Err(format!("{} commits out", host.commits.len()));
    }
    host.engine.close_served();
    host.serve();
    host.poll();
    if !host.requests.is_empty() || host.asked.len() != 1 || !host.refused.is_empty() {
        return Err(format!(
            "after close: asked {:?}, {:?}",
            host.asked, host.refused
        ));
    }
    if host.stored().len() != 20 {
        return Err("the page committed at close is not stored".into());
    }
    Ok(())
}

/// Check: a later launch asks the source again and reloads it. The complete load stays
/// shown and stored, page by page, until the reload's final page; a reload that fails at
/// its page 3 leaves it whole, across a relaunch; a reload that reaches its final page
/// shows and stores exactly its own rows: an edited row, a new row, and no omitted row.
pub fn reload_replaces_rows(prepare: &dyn Fn(&mut Collecting)) -> Result<(), String> {
    let feed = Feed::new(Next::Cursor, 50, false);
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    host.run(&feed, 10, &interleaved(&feed, 2, 20))?;
    let loaded = host.shown();
    if loaded.len() != 40 {
        return Err(format!("the first load shows {} rows", loaded.len()));
    }
    let ids: Vec<u64> = (1..=40).collect();
    // Row 2 edited, row 40 omitted, row 41 new, over three pages. The source has edited
    // row 2 again by the second reload, whose page 1 restarts the staging.
    let reloaded = |title: &str| {
        let mut rows = rows(1..40, "a");
        rows[1].1 = format!("{title} 2");
        rows.push((41, "a 41".into()));
        rows
    };
    let (failing, reloaded) = (reloaded("c"), reloaded("b"));
    let page_of = |rows: &[(u64, String)], page: u32| -> Reply {
        let range = (page as usize - 1) * 14..(page as usize * 14).min(rows.len());
        let next = (page < 3).then_some(Place::Page(page + 1));
        feed.reply(&rows[range], next)
    };
    let unchanged = |host: &mut Host, when: &str| -> Result<(), String> {
        if host.shown() != loaded {
            return Err(format!("{when} changed the rows shown"));
        }
        if host.stored() != ids {
            return Err(format!("{when} changed the rows stored"));
        }
        Ok(())
    };
    // A reload that fails at its page 3.
    host.writer.close().map_err(|e| e.to_string())?;
    let mut host = Host::open(&feed, &dir, prepare);
    unchanged(&mut host, "the relaunch")?;
    for page in 1..=2 {
        let verdict = host.answer(page_of(&failing, page))?;
        if verdict != Verdict::Accepted {
            return Err(format!("the reload's page {page}: {verdict:?}"));
        }
        unchanged(&mut host, &format!("the reload's page {page}"))?;
    }
    let failed = Reply::Response {
        status: 500,
        headers: Vec::new(),
        body: b"unavailable".to_vec(),
    };
    host.answer(failed)?;
    if host.failure().is_none() || host.asked.len() != 3 {
        return Err(format!("the failed reload asked {:?}", host.asked));
    }
    unchanged(&mut host, "a reload failed at page 3")?;
    host.writer.close().map_err(|e| e.to_string())?;
    let mut host = Host::open(&feed, &dir, prepare);
    unchanged(&mut host, "the relaunch after a failed reload")?;
    // A reload that reaches its final page.
    for page in 1..=2 {
        host.answer(page_of(&reloaded, page))?;
        unchanged(&mut host, &format!("the second reload's page {page}"))?;
    }
    let held = host
        .answer_holding_reads(page_of(&reloaded, 3))
        .map_err(|e| format!("the reload's page 3: {e}, refused {:?}", host.refused))?;
    if held.len() != 1 {
        return Err(format!(
            "the reload's final page asked {} reads",
            held.len()
        ));
    }
    // The final page is committed and its read is out: the window shown is the complete
    // load's, which is not the store's.
    if host.flag("current") {
        return Err("current is true while the reload's read is out".into());
    }
    host.answer_held(held);
    if host.shown() != reloaded {
        return Err(format!("the reload's final page shows {:?}", host.shown()));
    }
    let stored: Vec<u64> = reloaded.iter().map(|(id, _)| *id).collect();
    if host.stored() != stored {
        return Err(format!("the reload stored {:?}", host.stored()));
    }
    if host.failure().is_some() || host.flag("pending") || !host.flag("current") {
        return Err(format!("the reload settled as {:?}", host.failure()));
    }
    if host.shown() != host.cold() || !host.refused.is_empty() {
        return Err(format!("the reload's window: refused {:?}", host.refused));
    }
    Ok(())
}

/// Check: a body cursor is opaque: the writer keeps it as the source wrote it (`a/b`), and
/// the next page is asked with it encoded as one query field.
pub fn opaque_cursor(prepare: &dyn Fn(&mut Collecting)) -> Result<(), String> {
    let feed = Feed::new(Next::Cursor, 50, false);
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    host.answer(feed.reply(&rows(1..4, "a"), Some(Place::Raw("a/b".into()))))?;
    host.poll();
    let asked = format!("{FIRST}?cursor=a%2Fb");
    if host.asked != [FIRST.to_owned(), asked.clone()] {
        return Err(format!("asked {:?}, not {asked}", host.asked));
    }
    host.answer(feed.reply(&rows(4..6, "a"), None))?;
    if host.tokens != [Some("a/b".to_owned()), None] {
        return Err(format!("the writer was given tokens {:?}", host.tokens));
    }
    if host.stored() != (1..6).collect::<Vec<_>>() || host.failure().is_some() {
        return Err(format!("the load ended as {:?}", host.failure()));
    }
    Ok(())
}

/// Check: a first URL spelled otherwise than a `Link` resolves it is still the place
/// followed: page 1 naming it again by `Link` is refused before page 1 commits.
pub fn respelled_first_link(prepare: &dyn Fn(&mut Collecting)) -> Result<(), String> {
    let feed = Feed::at(Next::Link, "https://FEED.example:443/items");
    let dir = Shared::default();
    let mut host = Host::open(&feed, &dir, prepare);
    host.answer(feed.reply(&rows(1..4, "a"), Some(Place::Raw("/items".into()))))?;
    host.poll();
    if host.asked != [feed.first.clone()] {
        return Err(format!("asked {:?} after page 1", host.asked));
    }
    if !host.tokens.is_empty() || !host.stored().is_empty() {
        return Err(format!("page 1 was committed: {:?}", host.stored()));
    }
    match host.failure() {
        Some(reason) if reason == "RepeatedNextCursor" => Ok(()),
        other => Err(format!("page 1 failed with {other:?}")),
    }
}
