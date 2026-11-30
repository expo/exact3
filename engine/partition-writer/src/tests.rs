//! Notes over a writer of a real directory: the hostless engine's collection work is posted
//! to a [`Writer`] over SQLite in a canonicalized temporary directory, and every launch is
//! a new engine and a new writer over the same directory.

use super::*;
use exact_collection_api::{Collection, Holding, Projection};
use exact_collection_door::{collection_id, Collections};
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Event, Metrics, Node, Platform, Question, Verdict, Viewport,
};
use exact_engine_interim::Links;
use exact_engine_origin::{Collecting, CollectionCapability, Origin};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_plan::{TypeKind, Value as PlanValue};
use exact_runner::runner::Draws;
use exact_store_api::{Batch, Bound, Durability, Range, Store, Value};
use exact_store_file_host::NativeDirectory;
use exact_store_sqlite::{Sqlite, SqliteDirectory};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

pub const APP: &str = "dev.exact.notes";
pub const NAME: &str = "notes";
/// `contract/corpus/origin-collection.contract` with test identities on its controls.
pub const NOTES: &str = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state draft = ""
  action typeTitle(v: string)
    draft = v
  action add
    write notes.add(Note(title=draft))
  action save(n: Note)
    write notes.put(Note(id=n.id, title=draft))
  action remove(k: string)
    write notes.remove(k)
  view
    column
      input value=draft input=typeTitle aria-label="New or replacement title" testId="draft"
      button "Add note" press=add testId="add"
      if failed(notes)
        text "Notes are unavailable." role="status"
      list virtualized=true height=384 estimated-item-height=48
        for n in notes
          row height=48 testId=`row-${n.id}`
            text n.title
            button "Save edit" press=save(n) aria-label=`Replace title of ${n.title}` testId=`save-${n.title}`
            button "Remove" press=remove(n.id) aria-label=`Remove ${n.title}` testId=`remove-${n.title}`
"#;

const VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 384.,
    font: 16.,
};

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

/// Lower `source` for a target with the collection port.
pub fn envelope(source: &str) -> Vec<u8> {
    let file = contract_syntax::parse(source).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    match contract_lower::lower_with_collection_port(&checked, &analysis, None).unwrap() {
        contract_lower::LoweredPlan::Collection(_, bytes) => bytes,
        contract_lower::LoweredPlan::Ordinary(_) => panic!("a collection selects an envelope"),
    }
}

/// The partition's catalog as the lowered source declares it, not as the engine reads it.
pub fn partition(bytes: &[u8]) -> Partition<'static> {
    let opened = CollectionPlan::decode(bytes, Admission::Open).unwrap();
    let (plan, declaration) = (opened.plan(), opened.declaration());
    let fields: Vec<_> = (plan.type_(declaration.shape).fields.iter())
        .enumerate()
        .map(|(number, id)| exact_collection_api::Field {
            number: number as u32,
            scalar: match plan.type_(plan.field(id).ty).kind {
                TypeKind::Number => exact_collection_api::Scalar::Number,
                TypeKind::Bool => exact_collection_api::Scalar::Boolean,
                _ => exact_collection_api::Scalar::Text,
            },
            nullable: false,
            apart: None,
        })
        .collect();
    let collections: &'static [_] = Box::leak(Box::new([Collection {
        id: collection_id(APP, NAME).unwrap(),
        holding: Holding::Windowed,
        shape: declaration.shape.0,
        version: 1,
        fields: Box::leak(fields.into_boxed_slice()),
        primary: &[0],
        order: &[Projection {
            field: 0,
            descending: false,
        }],
        prefix_len: 0,
    }]));
    let schema = Box::leak(Box::new(Descriptor {
        sources: &[],
        collections,
    }));
    Partition {
        schema,
        app_id: APP,
        name: NAME,
    }
}

/// Store calls through a directory's handles, counted at the store interface: every
/// method of [`Store`], every open and every take of the next epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub opens: usize,
    pub nexts: usize,
    pub gets: usize,
    pub gathers: usize,
    pub gathered: usize,
    pub ranges: usize,
    pub entries: usize,
    pub strict: usize,
    pub relaxed: usize,
    pub maintains: usize,
    pub spaces: usize,
}

impl std::ops::Sub for Counts {
    type Output = Self;

    fn sub(self, before: Self) -> Self {
        Self {
            opens: self.opens - before.opens,
            nexts: self.nexts - before.nexts,
            gets: self.gets - before.gets,
            gathers: self.gathers - before.gathers,
            gathered: self.gathered - before.gathered,
            ranges: self.ranges - before.ranges,
            entries: self.entries - before.entries,
            strict: self.strict - before.strict,
            relaxed: self.relaxed - before.relaxed,
            maintains: self.maintains - before.maintains,
            spaces: self.spaces - before.spaces,
        }
    }
}

/// A fault the directory's handles inject at their next call of its kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fault {
    #[default]
    None,
    /// Commit, then report a host failure: the handle refuses every commit after it.
    FailAfterCommit,
    /// Refuse the commit as full, writing nothing; maintenance still succeeds.
    Full,
    /// Report the commit and write nothing: a barrier that returns before the batch is
    /// durable, as a cut would find it.
    Unwritten,
    /// The next `get` reports a host failure.
    GetFails,
    /// The next `get_many` reports a host failure.
    GatherFails,
    /// The next maintenance slice is refused busy, doing nothing.
    MaintainBusy,
    /// The next maintenance slice is refused as superseded, doing nothing.
    MaintainSuperseded,
    /// The next commit reports a host failure and writes nothing.
    LostCommit,
    /// The next open, or take of the next epoch, reports a host failure.
    OpenFails,
}

/// A mutation of the directory or its handles, for a seed. It holds until cleared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mutation {
    #[default]
    None,
    /// An open at an epoch this directory already opened opens at the next.
    OpenAdvances,
    /// An open at a later epoch than one refused as superseded opens at the recorded one.
    Steals,
    /// After each commit the handle reads the whole store back.
    ReadsAll,
    /// Each maintenance slice also reads one key and the store's space.
    MaintainReads,
}

#[derive(Default)]
pub struct Meter {
    pub counts: Counts,
    pub fault: Fault,
    pub mutation: Mutation,
    fenced: bool,
    /// Commit strict batches as relaxed, to fill a store quickly before a measurement.
    pub relax: bool,
    /// Every epoch an open was accepted at.
    opened: Vec<Epoch>,
}

impl Meter {
    /// Take the armed fault if it is one of `kinds`.
    fn take(&mut self, kinds: &[Fault]) -> Fault {
        match kinds.contains(&self.fault) {
            true => std::mem::take(&mut self.fault),
            false => Fault::None,
        }
    }
}

/// Every entry of a store, ascending.
pub const ALL: Range<'static> = Range {
    lo: Bound::Unbounded,
    hi: Bound::Unbounded,
    limit: usize::MAX,
    reverse: false,
};

/// A store directory under the double: SQLite or the native file directory.
pub trait Backing: Default + 'static {
    type Inner: Store;
    /// Whether an open after a handle was dropped without a close rewrites the log.
    const RECOVERS_AT_OPEN: bool;
    /// The last epoch an open records; `open_next` refuses past it.
    const LAST: Epoch;
    fn directory(&self) -> &dyn StoreDirectory<Handle = Self::Inner>;
}

/// SQLite.
#[derive(Default)]
pub struct Lite;

impl Backing for Lite {
    type Inner = Sqlite;
    const RECOVERS_AT_OPEN: bool = false;
    const LAST: Epoch = Epoch::MAX;

    fn directory(&self) -> &dyn StoreDirectory<Handle = Sqlite> {
        &SqliteDirectory
    }
}

/// The native file directory.
pub struct Native(NativeDirectory);

impl Default for Native {
    fn default() -> Self {
        Self(NativeDirectory::new(1, Default::default()))
    }
}

impl Backing for Native {
    type Inner = exact_store_file_host::Handle;
    const RECOVERS_AT_OPEN: bool = true;
    const LAST: Epoch = Epoch::MAX - 1;

    fn directory(&self) -> &dyn StoreDirectory<Handle = Self::Inner> {
        &self.0
    }
}

/// Work run once, after the directory next gives out the next epoch or closes a handle.
pub type Hook = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

/// A store directory with its calls counted.
pub struct Dir<B = Lite> {
    pub meter: Rc<RefCell<Meter>>,
    pub backing: Rc<B>,
    pub between: Hook,
}

impl<B: Backing> Default for Dir<B> {
    fn default() -> Self {
        Self {
            meter: Default::default(),
            backing: Default::default(),
            between: Default::default(),
        }
    }
}

impl<B> Clone for Dir<B> {
    fn clone(&self) -> Self {
        Self {
            meter: self.meter.clone(),
            backing: self.backing.clone(),
            between: self.between.clone(),
        }
    }
}

impl<B> Dir<B> {
    pub fn counts(&self) -> Counts {
        self.meter.borrow().counts
    }

    pub fn arm(&self, fault: Fault) {
        self.meter.borrow_mut().fault = fault;
    }

    pub fn mutate(&self, mutation: Mutation) {
        self.meter.borrow_mut().mutation = mutation;
    }

    fn between(&self) {
        let hook = self.between.borrow_mut().take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

pub struct Handle<H> {
    inner: H,
    meter: Rc<RefCell<Meter>>,
}

impl<B: Backing> StoreDirectory for Dir<B> {
    type Handle = Handle<B::Inner>;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        let mut meter = self.meter.borrow_mut();
        meter.counts.opens += 1;
        // A fence belongs to the handle that failed; a reopened one starts clean.
        meter.fenced = false;
        let mutation = meter.mutation;
        let seen = meter.opened.contains(&epoch);
        if meter.take(&[Fault::OpenFails]) == Fault::OpenFails {
            return Err(Refusal::HostFailure("injected at an open".into()));
        }
        drop(meter);
        let epoch = epoch + u64::from(mutation == Mutation::OpenAdvances && seen);
        let directory = self.backing.directory();
        let inner = match directory.open(dir, epoch) {
            Err(Refusal::Superseded { recorded, .. }) if mutation == Mutation::Steals => {
                directory.open(dir, recorded)
            }
            inner => inner,
        }?;
        self.meter.borrow_mut().opened.push(epoch);
        Ok(Handle {
            inner,
            meter: self.meter.clone(),
        })
    }

    fn open_next(&self, dir: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        let mut meter = self.meter.borrow_mut();
        meter.counts.nexts += 1;
        meter.fenced = false;
        if meter.take(&[Fault::OpenFails]) == Fault::OpenFails {
            return Err(Refusal::HostFailure("injected at an open".into()));
        }
        drop(meter);
        let (inner, epoch) = self.backing.directory().open_next(dir)?;
        self.meter.borrow_mut().opened.push(epoch);
        let meter = self.meter.clone();
        self.between();
        Ok((Handle { inner, meter }, epoch))
    }

    fn close(&self, store: Self::Handle) -> Result<(), Refusal> {
        let closed = self.backing.directory().close(store.inner);
        self.between();
        closed
    }

    fn destroy(&self, _: &Path) -> Result<(), Refusal> {
        unreachable!("the writer destroys nothing")
    }
}

impl<H: Store> Store for Handle<H> {
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        let mut meter = self.meter.borrow_mut();
        meter.counts.gets += 1;
        if meter.take(&[Fault::GetFails]) == Fault::GetFails {
            return Err(Refusal::HostFailure("injected at a get".into()));
        }
        drop(meter);
        self.inner.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        let mut meter = self.meter.borrow_mut();
        meter.counts.gathers += 1;
        meter.counts.gathered += keys.len();
        if meter.take(&[Fault::GatherFails]) == Fault::GatherFails {
            return Err(Refusal::HostFailure("injected at a gather".into()));
        }
        drop(meter);
        self.inner.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.meter.borrow_mut().counts.ranges += 1;
        let entries = Cell::new(0);
        let result = self.inner.range(range, &mut |key, value| {
            entries.set(entries.get() + 1);
            visit(key, value)
        });
        self.meter.borrow_mut().counts.entries += entries.get();
        result
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let mut meter = self.meter.borrow_mut();
        match durability {
            Durability::Strict => meter.counts.strict += 1,
            Durability::Relaxed => meter.counts.relaxed += 1,
        }
        let failure = || Refusal::HostFailure("injected after the commit".into());
        if meter.fenced {
            return Err(failure());
        }
        let durability = if meter.relax {
            Durability::Relaxed
        } else {
            durability
        };
        let reads_all = meter.mutation == Mutation::ReadsAll;
        let commits = [
            Fault::FailAfterCommit,
            Fault::Full,
            Fault::Unwritten,
            Fault::LostCommit,
        ];
        let result = match meter.take(&commits) {
            Fault::Full => return Err(Refusal::Full),
            Fault::LostCommit => return Err(Refusal::HostFailure("injected, unwritten".into())),
            Fault::Unwritten => return Ok(()),
            Fault::FailAfterCommit => {
                self.inner.commit(batch, durability)?;
                meter.fenced = true;
                return Err(failure());
            }
            _ => self.inner.commit(batch, durability),
        };
        drop(meter);
        if reads_all && result.is_ok() {
            self.range(ALL, &mut |_, _| true)?;
        }
        result
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        let mut meter = self.meter.borrow_mut();
        meter.counts.maintains += 1;
        let reads = meter.mutation == Mutation::MaintainReads;
        match meter.take(&[Fault::MaintainBusy, Fault::MaintainSuperseded]) {
            Fault::MaintainBusy => return Err(Refusal::Busy),
            Fault::MaintainSuperseded => {
                let superseded = Refusal::Superseded {
                    requested: 1,
                    recorded: 2,
                };
                return Err(superseded);
            }
            _ => {}
        }
        drop(meter);
        if reads {
            self.get(b"probe")?;
            self.space()?;
        }
        self.inner.maintain()
    }

    fn space(&self) -> Result<exact_store_api::Space, Refusal> {
        self.meter.borrow_mut().counts.spaces += 1;
        self.inner.space()
    }
}

/// A mutation of the writer, for a seed: the two that no directory or handle double can
/// express, because each is a decision the writer makes before or after the store's call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seed {
    #[default]
    None,
    /// A refused edit is answered committed when a maintenance slice then succeeds.
    MaintenanceAnswers,
    /// The partition is not admitted before the directory is opened.
    Unchecked,
}

/// The reply a seeded writer gives instead of `reply`.
pub fn seeded_reply<S: Store>(
    seed: Seed,
    engine: Option<&mut exact_collection::Engine<'_, S>>,
    reply: CollectionReply,
) -> CollectionReply {
    use exact_collection_door::{EditDelivery, EditReply, OriginHead, OriginPort};
    let (Seed::MaintenanceAnswers, Some(engine)) = (seed, engine) else {
        return reply;
    };
    let CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { op, .. })) = reply else {
        return reply;
    };
    match (engine.maintain(), OriginPort::head(engine)) {
        (Ok(_), Ok(head)) => CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed {
            op,
            head: OriginHead {
                seq: head.seq + 1,
                last_op: Some(op),
            },
        })),
        _ => reply,
    }
}

/// Draws that count up across every launch, so keys sort in issue order and never repeat.
pub fn counting(next: Rc<Cell<u8>>) -> Draws {
    Draws::Live(Box::new(move || {
        let mut bytes = [0u8; 16];
        bytes[0] = next.get();
        next.set(next.get() + 1);
        bytes
    }))
}

/// The lowercase hexadecimal key a draw of `n` makes.
pub fn drawn(n: u8) -> String {
    let mut bytes = [0u8; 16];
    bytes[0] = n;
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The epoch the store at `path` records: an open at epoch 0 is refused as superseded by it.
pub fn recorded<B: Backing>(path: &Path) -> Epoch {
    match B::default().directory().open(path, 0) {
        Err(Refusal::Superseded { recorded, .. }) => recorded,
        other => panic!("an open at epoch 0 is refused: {:?}", other.err()),
    }
}

/// A canonicalized temporary directory and the partition directory inside it.
pub fn directory() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap().join("partition");
    (root, path)
}

/// One launch: a new engine and a new writer over the same directory.
pub struct Launch<B: Backing = Lite> {
    pub engine: Collecting,
    pub writer: Writer<'static, Dir<B>, CollectionCapability>,
    /// Every reply the writer gave, in order.
    pub replies: Vec<CollectionReply>,
}

impl<B: Backing> Launch<B> {
    /// Launch a writer over `path`, then open a Notes session at the writer's epoch.
    pub fn new(dir: &Dir<B>, path: &Path, bytes: &[u8], draws: Draws) -> Self {
        Self::seeded(dir, path, bytes, draws, Seed::None)
    }

    pub fn seeded(dir: &Dir<B>, path: &Path, bytes: &[u8], draws: Draws, seed: Seed) -> Self {
        let writer = Writer::seeded(dir.clone(), path, partition(bytes), seed).unwrap();
        let origin = Origin {
            app_id: APP.into(),
            epoch: writer.epoch(),
            draws,
        };
        let engine =
            Collecting::new(bytes, 7, Box::new(Fixed), VIEWPORT, Links::ALL, origin).unwrap();
        let mut launch = Self {
            engine,
            writer,
            replies: Vec::new(),
        };
        launch.engine.open("/").unwrap();
        launch.present();
        launch
    }

    pub fn present(&mut self) {
        while let Some(revision) = self.engine.take_revision().unwrap() {
            let h = revision.header;
            let shown = Acknowledgement::new(h.session, h.revision, h.generation);
            assert_eq!(self.engine.acknowledge(shown), Verdict::Accepted);
        }
    }

    /// Post every released item, step the writer and deliver each answer, until no work
    /// is released.
    pub fn serve(&mut self) -> Vec<Verdict> {
        let mut verdicts = Vec::new();
        loop {
            let work = self.engine.take_collection_work();
            if work.is_empty() {
                return verdicts;
            }
            for item in work {
                self.writer.post(Posted::Origin(item)).unwrap();
            }
            while let Some(Answer::Origin { capability, reply }) = self.writer.step() {
                self.replies.push(reply.clone());
                verdicts.push(self.engine.deliver_collection(&capability, reply));
                self.present();
            }
        }
    }

    pub fn node(&mut self, id: &str) -> Option<Node> {
        match self.engine.sync(Question::Find { test_id: id.into() }) {
            Ok(Answered::Node(node)) => node,
            other => panic!("find {id}: {other:?}"),
        }
    }

    pub fn press(&mut self, id: &str) -> Verdict {
        let node = self.node(id).unwrap_or_else(|| panic!("no node {id}"));
        assert_eq!(self.engine.post(Event::Press { node }), Verdict::Queued);
        let verdict = self.engine.run();
        self.present();
        verdict
    }

    pub fn type_draft(&mut self, text: &str) {
        let node = self.node("draft").expect("draft field");
        let event = Event::Text {
            node,
            text: text.into(),
        };
        assert_eq!(self.engine.post(event), Verdict::Queued);
        assert_eq!(self.engine.run(), Verdict::Accepted);
        self.present();
    }

    /// The presented window, as (key, title) pairs in order.
    pub fn window(&self) -> Vec<(String, String)> {
        let runner = self.engine.runner().expect("open");
        let Some(PlanValue::List(rows)) = runner.slot(NAME) else {
            panic!("the window is a list");
        };
        rows.iter()
            .map(|row| {
                let PlanValue::Record(fields) = row else {
                    panic!("a row")
                };
                (
                    fields[0].as_str().unwrap().to_owned(),
                    fields[1].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    pub fn seq(&self) -> Option<u64> {
        self.engine.head().map(|head| head.seq)
    }
}

/// The independent model: titles by key, ascending, from the draws and the typed text.
pub fn ordered(model: &BTreeMap<String, String>) -> Vec<(String, String)> {
    model.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// The directory's durable bytes, by file under it, to show that an open wrote nothing:
/// every nonempty file except SQLite's wal-index (`-shm`), which each open rebuilds from
/// the log. Closing the last handle checkpoints the log away, and the next open makes it
/// empty.
pub fn files(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![path.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap().path();
            if entry.is_dir() {
                pending.push(entry);
                continue;
            }
            let name = entry.strip_prefix(path).unwrap().display().to_string();
            let bytes = std::fs::read(&entry).unwrap();
            if !name.ends_with("-shm") && !bytes.is_empty() {
                found.insert(name, bytes);
            }
        }
    }
    found
}

/// Type `title`, press `id` and serve the edit and the window read it causes.
pub fn edit<B: Backing>(launch: &mut Launch<B>, title: Option<&str>, id: &str) -> Vec<Verdict> {
    if let Some(title) = title {
        launch.type_draft(title);
    }
    assert_eq!(launch.press(id), Verdict::Accepted);
    launch.serve()
}

#[test]
fn notes_origin_relaunches_on_native_store() {
    relaunches::<Lite>();
}

#[test]
fn notes_origin_relaunches_on_the_native_file_store() {
    relaunches::<Native>();
}

fn relaunches<B: Backing>() {
    let (_root, path) = directory();
    let dir = Dir::<B>::default();
    let bytes = envelope(NOTES);
    let next = Rc::new(Cell::new(1));
    let mut model = BTreeMap::new();
    let mut edits = 0;
    let launch = || {
        let mut launch = Launch::new(&dir, &path, &bytes, counting(next.clone()));
        assert_eq!(launch.serve(), [Verdict::Accepted, Verdict::Accepted]);
        launch
    };
    // The same launch's window (in place) and the next launch's (rebuilt) both equal the
    // model, and the head counts every committed edit.
    let check = |launch: &Launch<B>, model: &BTreeMap<String, String>, edits: u64, when: &str| {
        assert_eq!(launch.window(), ordered(model), "{when}");
        assert_eq!(launch.seq(), Some(edits), "{when}: the head");
    };
    let mut session = launch();
    check(&session, &model, 0, "a new directory");
    let steps: [(Option<&str>, &str, u8, Option<&str>); 4] = [
        (Some("alpha"), "add", 1, Some("alpha")),
        (Some("beta"), "add", 2, Some("beta")),
        (Some("alpha two"), "save-alpha", 1, Some("alpha two")),
        (None, "remove-beta", 2, None),
    ];
    for (typed, pressed, key, title) in steps {
        if let Some(typed) = typed {
            session.type_draft(typed);
        }
        assert_eq!(session.press(pressed), Verdict::Accepted);
        assert_eq!(session.serve(), [Verdict::Accepted, Verdict::Accepted]);
        match title {
            Some(title) => model.insert(drawn(key), title.to_owned()),
            None => model.remove(&drawn(key)),
        };
        edits += 1;
        check(
            &session,
            &model,
            edits,
            &format!("in place after {pressed}"),
        );
        drop(session);
        session = launch();
        check(
            &session,
            &model,
            edits,
            &format!("relaunched after {pressed}"),
        );
    }
    let Counts { opens, nexts, .. } = dir.counts();
    assert_eq!(
        (opens, nexts),
        (0, 5),
        "each launch takes its epoch in one call"
    );
}
