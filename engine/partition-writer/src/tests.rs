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
use exact_engine_origin::{field_number, Collecting, CollectionCapability, Origin};
use exact_plan::collection::{Admission, CollectionPlan};
use exact_plan::{TypeKind, Value as PlanValue};
use exact_runner::runner::Draws;
use exact_store_api::{Admission as StoreAdmission, Batch, Bound, Durability, Range, Store, Value};
use exact_store_file_host::NativeDirectory;
use exact_store_sqlite::{Sqlite, SqliteDirectory};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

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

pub const VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 384.,
    font: 16.,
};

pub struct Fixed;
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
    Partition {
        origin_links: None,
        schema: Box::leak(Box::new(descriptor(bytes))),
        app_id: APP,
        name: NAME,
    }
}

/// The catalog alone, by value, for a launch that owns it.
pub fn descriptor(bytes: &[u8]) -> Descriptor<'static> {
    let opened = CollectionPlan::decode(bytes, Admission::Open).unwrap();
    let (plan, declaration) = (opened.plan(), opened.declaration());
    let shape = plan.type_(declaration.shape).fields;
    let key = field_number(declaration.key.0 - shape.start);
    let fields: Vec<_> = (0..)
        .zip(shape.iter())
        .map(|(place, id)| exact_collection_api::Field {
            number: field_number(place),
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
        shape: exact_engine_origin::shape_id(&opened).unwrap(),
        version: 1,
        fields: Box::leak(fields.into_boxed_slice()),
        primary: Box::leak(Box::new([key])),
        order: Box::leak(Box::new([Projection {
            field: key,
            descending: false,
        }])),
        prefix_len: 0,
    }]));
    Descriptor {
        sources: &[],
        collections,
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
    /// Calls of `opened_durable`, which an engine makes once at its construction.
    pub durables: usize,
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
            durables: self.durables - before.durables,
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
    /// The next maintenance slice reports a host failure, doing nothing.
    MaintainLost,
    /// The next commit reports a host failure and writes nothing.
    LostCommit,
    /// The next close reports a host failure and drops the handle without closing it.
    CloseFails,
}

/// A mutation of the directory or its handles, for a seed. It holds until cleared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mutation {
    #[default]
    None,
    /// An open at an epoch this directory already opened opens at the next.
    OpenAdvances,
    /// Publishes the epoch before asking the launch to admit the store.
    PublishesBeforeAdmission,
    /// An open at a later epoch than one refused as superseded opens at the recorded one.
    Steals,
    /// After each commit the handle reads the whole store back.
    ReadsAll,
    /// Each maintenance slice also reads one key and the store's space.
    MaintainReads,
    /// A range that returned an entry is followed by one more seek.
    ExtraSeek,
    /// A handle is kept open when it is dropped, holding the lease: a fence that keeps it.
    KeepsHandle,
    /// The directory is opened by its path relative to the working directory at the take
    /// of the next epoch: a writer that kept a relative path.
    Relative,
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
    /// Under [`Mutation::Relative`], the path the take of the next epoch was given,
    /// relative to the working directory then.
    relative: Option<PathBuf>,
    /// One letter per store call, in order: get `g`, gather `G`, range `r`, commit `c`,
    /// maintenance `m`, the take of the next epoch `n`; `b` after a commit refused busy, and
    /// `x` when a handle is released.
    pub log: String,
    /// The next call of this letter waits at the gate.
    pub hold: Option<(char, Arc<Gate>)>,
    /// The next this many commits are refused busy, writing nothing.
    pub busy: usize,
    /// The next this many maintenance slices report more owed.
    pub owe: usize,
    /// The name of the thread each open and take of the next epoch ran on.
    pub threads: Vec<String>,
    /// Faults by the index of the store call they answer, counted from [`Dir::schedule`]
    /// over every open, read, commit and slice of every handle: each answers one call.
    schedule: Vec<(usize, Injected)>,
    /// Store calls since the schedule was set, and their letters (an open is `o`).
    pub calls: usize,
    pub trace: String,
    /// Strict commits that wrote since the schedule was set.
    pub landed: usize,
    /// A [`Injected::Superseded`] was injected: the next open first lets another writer
    /// take the directory at the next epoch.
    pub superseded: bool,
    /// One was injected since the schedule was set.
    pub taken: bool,
    /// Closes of a handle, refused ones included.
    pub closes: usize,
}

/// A fault the schedule injects at one store call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Injected {
    /// Refused busy, doing nothing.
    Busy,
    /// A host failure, doing nothing.
    Lost,
    /// A commit's alone: written, then a host failure; the handle refuses every commit
    /// after it.
    Written,
    /// Another writer took the directory: the call is refused as superseded, and the next
    /// open first takes the directory at the next epoch, so the store itself refuses it.
    Superseded,
    /// `opened_durable` answers false.
    NotDurable,
    /// A commit refused as full, writing nothing.
    Full,
}

impl Injected {
    fn refusal(self) -> Refusal {
        match self {
            Self::Busy => Refusal::Busy,
            Self::Full => Refusal::Full,
            Self::Lost | Self::Written | Self::NotDurable => {
                Refusal::HostFailure("injected by the schedule".into())
            }
            Self::Superseded => Refusal::Superseded {
                requested: 1,
                recorded: 2,
            },
        }
    }
}

/// A store call held until the test opens the gate; the caller is inside it meanwhile.
#[derive(Default)]
pub struct Gate {
    /// Whether a call reached the gate, and whether it is open.
    state: Mutex<(bool, bool)>,
    changed: std::sync::Condvar,
}

impl Gate {
    fn pass(&self) {
        let mut state = self.state.lock().unwrap();
        state.0 = true;
        self.changed.notify_all();
        while !state.1 {
            state = self.changed.wait(state).unwrap();
        }
    }

    /// Wait until a call reaches the gate; false after a bound that only ends a test that
    /// would otherwise hang.
    pub fn entered(&self) -> bool {
        let state = self.state.lock().unwrap();
        let bound = crate::session_tests::BOUND;
        let wait = self.changed.wait_timeout_while(state, bound, |s| !s.0);
        wait.unwrap().0 .0
    }

    pub fn open(&self) {
        self.state.lock().unwrap().1 = true;
        self.changed.notify_all();
    }
}

/// A held gate, opened when the guard is dropped on any exit path, so a thread parked at
/// it is never left behind a test that returned early.
pub struct Held(pub Arc<Gate>);

impl std::ops::Deref for Held {
    type Target = Gate;
    fn deref(&self) -> &Gate {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.0.open();
    }
}

impl Meter {
    /// The fault the schedule holds for this call, of letter `kind`, if it holds one.
    fn injected(&mut self, kind: char) -> Option<Injected> {
        let at = self.calls;
        self.calls += 1;
        self.trace.push(kind);
        let i = self.schedule.iter().position(|(n, _)| *n == at)?;
        let fault = self.schedule.remove(i).1;
        self.superseded |= fault == Injected::Superseded;
        self.taken |= self.superseded;
        Some(fault)
    }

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
    /// Refuses the next batch the store admits as full, writing nothing.
    fn exhaust(&self) {
        unimplemented!("this backing cannot refuse a batch as full")
    }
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

/// The native file directory, the admissions it is still to refuse as full, and the
/// count armed.
pub struct Native(NativeDirectory, Arc<AtomicU32>, AtomicU32);

impl Default for Native {
    fn default() -> Self {
        let exhausted = Arc::default();
        let directory = NativeDirectory::new(1, Default::default());
        let directory = directory.with_exhaustion(Arc::clone(&exhausted));
        Self(directory, exhausted, AtomicU32::new(0))
    }
}

impl Backing for Native {
    type Inner = exact_store_file_host::Handle;
    const RECOVERS_AT_OPEN: bool = true;
    const LAST: Epoch = Epoch::MAX - 1;

    fn directory(&self) -> &dyn StoreDirectory<Handle = Self::Inner> {
        &self.0
    }

    fn exhaust(&self) {
        self.1.fetch_add(1, Relaxed);
        self.2.fetch_add(1, Relaxed);
    }
}

impl Native {
    /// The batches the store's own admission refused as full.
    pub fn refused_as_full(&self) -> u32 {
        self.2.load(Relaxed) - self.1.load(Relaxed)
    }
}

/// Work run once, after the directory next gives out the next epoch or closes a handle.
pub type Hook = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// A store directory with its calls counted.
pub struct Dir<B = Lite> {
    pub meter: Arc<Mutex<Meter>>,
    pub backing: Arc<B>,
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

impl<B: Backing> Dir<B> {
    /// A directory over a backing of its own, built where it is called, which shares this
    /// one's counts, log, gates and hook: the worker builds it on its thread.
    pub fn fresh(&self) -> impl FnOnce() -> Dir<B> + Send + 'static {
        let (meter, between) = (self.meter.clone(), self.between.clone());
        move || Dir {
            meter,
            backing: Default::default(),
            between,
        }
    }
}

impl<B> Dir<B> {
    pub fn counts(&self) -> Counts {
        self.meter.lock().unwrap().counts
    }

    pub fn arm(&self, fault: Fault) {
        self.meter.lock().unwrap().fault = fault;
    }

    /// Answer the store calls from now by `faults`, each at the index of its call (the
    /// first call from now is 0); the count of calls, their letters and the strict
    /// commits that wrote start again.
    pub fn schedule(&self, faults: &[(usize, Injected)]) {
        let mut meter = self.meter.lock().unwrap();
        meter.schedule = faults.to_vec();
        (meter.calls, meter.landed, meter.taken) = (0, 0, false);
        meter.trace.clear();
    }

    pub fn mutate(&self, mutation: Mutation) {
        self.meter.lock().unwrap().mutation = mutation;
    }

    /// Hold the next call of `kind` (a letter of the log) until the gate opens.
    pub fn hold(&self, kind: char) -> Held {
        let gate = Arc::new(Gate::default());
        self.meter.lock().unwrap().hold = Some((kind, gate.clone()));
        Held(gate)
    }

    /// Append `mark` to the log: an event of the test's, ordered among the store's calls.
    pub fn mark(&self, mark: char) {
        self.meter.lock().unwrap().log.push(mark);
    }

    pub fn log(&self) -> String {
        self.meter.lock().unwrap().log.clone()
    }

    fn between(&self) {
        let hook = self.between.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

pub struct Handle<H> {
    /// Keep the native handle off the stack of the instrumented writer. None once closed.
    inner: Option<Box<H>>,
    meter: Arc<Mutex<Meter>>,
    _release: Release,
}

impl<H> Handle<H> {
    fn call(&self, kind: char) {
        call(&self.meter, kind);
    }

    fn inner(&self) -> &H {
        self.inner.as_deref().expect("an open handle")
    }
}

impl<H> Drop for Handle<H> {
    fn drop(&mut self) {
        if self.meter.lock().unwrap().mutation == Mutation::KeepsHandle {
            std::mem::forget(self.inner.take());
        }
    }
}

/// Logs `x` when its handle is released, after the handle's store is dropped or closed.
pub struct Release(Arc<Mutex<Meter>>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.lock().unwrap().log.push('x');
    }
}

/// Log a call of `kind`, and wait at the gate if it is held.
fn call(meter: &Mutex<Meter>, kind: char) {
    let mut meter = meter.lock().unwrap();
    meter.log.push(kind);
    let gate = match &meter.hold {
        Some((held, _)) if *held == kind => meter.hold.take().map(|(_, gate)| gate),
        _ => None,
    };
    drop(meter);
    if let Some(gate) = gate {
        gate.pass();
    }
}

fn thread_name() -> String {
    std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_owned()
}

impl<B: Backing> StoreDirectory for Dir<B> {
    type Handle = Handle<B::Inner>;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        let mut meter = self.meter.lock().unwrap();
        match meter.injected('o') {
            Some(Injected::Superseded) | None => {}
            Some(fault) => return Err(fault.refusal()),
        }
        if std::mem::take(&mut meter.superseded) {
            drop(meter);
            let directory = self.backing.directory();
            let (other, _) = directory.open_next(dir)?;
            directory.close(other)?;
            meter = self.meter.lock().unwrap();
        }
        meter.counts.opens += 1;
        meter.threads.push(thread_name());
        // A fence belongs to the handle that failed; a reopened one starts clean.
        meter.fenced = false;
        let mutation = meter.mutation;
        let seen = meter.opened.contains(&epoch);
        drop(meter);
        let epoch = epoch + u64::from(mutation == Mutation::OpenAdvances && seen);
        let relative = self.meter.lock().unwrap().relative.clone();
        let dir = match (mutation, &relative) {
            (Mutation::Relative, Some(relative)) => relative.as_path(),
            _ => dir,
        };
        let directory = self.backing.directory();
        let inner = match directory.open(dir, epoch) {
            Err(Refusal::Superseded { recorded, .. }) if mutation == Mutation::Steals => {
                directory.open(dir, recorded)
            }
            inner => inner,
        }?;
        self.meter.lock().unwrap().opened.push(epoch);
        Ok(Handle {
            inner: Some(Box::new(inner)),
            meter: self.meter.clone(),
            _release: Release(self.meter.clone()),
        })
    }

    fn open_next(&self, dir: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        self.before_next(dir)?;
        match self.backing.directory().open_next(dir) {
            Ok((inner, epoch)) => Ok((self.next_handle(inner, epoch), epoch)),
            Err(why) => Err(why),
        }
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut StoreAdmission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        let mutation = self.before_next(dir)?;
        // An armed `Full` reaches the backing store's own admission of the batch.
        let mut checked = |store: &dyn exact_store_api::StoreRead| {
            let decision = admit(store);
            if matches!(decision, exact_store_api::OpenDecision::Commit(_))
                && self.meter.lock().unwrap().take(&[Fault::Full]) == Fault::Full
            {
                self.backing.exhaust();
            }
            decision
        };
        if mutation == Mutation::PublishesBeforeAdmission {
            self.seeded_admission(dir, &mut checked)
        } else {
            self.backing
                .directory()
                .open_next_when(dir, &mut checked)
                .map(|opened| opened.map(|(inner, epoch)| (self.next_handle(inner, epoch), epoch)))
        }
    }

    fn close(&self, mut store: Self::Handle) -> Result<(), Refusal> {
        let inner = store.inner.take().expect("an open handle");
        let mut meter = self.meter.lock().unwrap();
        meter.closes += 1;
        let fails = meter.take(&[Fault::CloseFails]) == Fault::CloseFails;
        drop(meter);
        let closed = match fails {
            true => {
                drop(inner);
                Err(Refusal::HostFailure("injected at a close".into()))
            }
            false => self.backing.directory().close(*inner),
        };
        drop(store);
        self.between();
        closed
    }

    fn destroy(&self, _: &Path) -> Result<(), Refusal> {
        unreachable!("the writer destroys nothing")
    }
}

impl<B: Backing> Dir<B> {
    fn before_next(&self, dir: &Path) -> Result<Mutation, Refusal> {
        call(&self.meter, 'n');
        let mut meter = self.meter.lock().unwrap();
        if let Some(fault) = meter.injected('n') {
            return Err(fault.refusal());
        }
        meter.counts.nexts += 1;
        meter.threads.push(thread_name());
        meter.fenced = false;
        let mutation = meter.mutation;
        if mutation == Mutation::Relative {
            let here = std::env::current_dir().unwrap();
            meter.relative = dir.strip_prefix(here).ok().map(Path::to_owned);
        }
        Ok(mutation)
    }

    fn seeded_admission(
        &self,
        dir: &Path,
        admit: &mut StoreAdmission<'_>,
    ) -> Result<Option<(Handle<B::Inner>, Epoch)>, Refusal> {
        use exact_store_api::OpenDecision;

        let (mut inner, epoch) = self.backing.directory().open_next(dir)?;
        match admit(&inner) {
            OpenDecision::Reject => return Ok(None),
            OpenDecision::Accept => {}
            OpenDecision::Commit(batch) => inner.commit(&batch, Durability::Strict)?,
        }
        Ok(Some((self.next_handle(inner, epoch), epoch)))
    }

    fn next_handle(&self, inner: B::Inner, epoch: Epoch) -> Handle<B::Inner> {
        self.meter.lock().unwrap().opened.push(epoch);
        let meter = self.meter.clone();
        self.between();
        let _release = Release(meter.clone());
        Handle {
            inner: Some(Box::new(inner)),
            meter,
            _release,
        }
    }
}

impl<H: Store> Store for Handle<H> {
    fn opened_durable(&self) -> bool {
        let mut meter = self.meter.lock().unwrap();
        meter.counts.durables += 1;
        if meter.injected('d').is_some() {
            return false;
        }
        drop(meter);
        self.inner().opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.call('g');
        let mut meter = self.meter.lock().unwrap();
        meter.counts.gets += 1;
        if meter.take(&[Fault::GetFails]) == Fault::GetFails {
            return Err(Refusal::HostFailure("injected at a get".into()));
        }
        if let Some(fault) = meter.injected('g') {
            return Err(fault.refusal());
        }
        drop(meter);
        self.inner().get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.call('G');
        let mut meter = self.meter.lock().unwrap();
        meter.counts.gathers += 1;
        meter.counts.gathered += keys.len();
        if meter.take(&[Fault::GatherFails]) == Fault::GatherFails {
            return Err(Refusal::HostFailure("injected at a gather".into()));
        }
        if let Some(fault) = meter.injected('G') {
            return Err(fault.refusal());
        }
        drop(meter);
        self.inner().get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.call('r');
        let mut meter = self.meter.lock().unwrap();
        meter.counts.ranges += 1;
        if let Some(fault) = meter.injected('r') {
            return Err(fault.refusal());
        }
        drop(meter);
        let entries = Cell::new(0);
        let result = self.inner().range(range, &mut |key, value| {
            entries.set(entries.get() + 1);
            visit(key, value)
        });
        let mut meter = self.meter.lock().unwrap();
        meter.counts.entries += entries.get();
        if meter.mutation == Mutation::ExtraSeek && entries.get() > 0 {
            meter.counts.ranges += 1;
            drop(meter);
            self.inner()
                .range(Range { limit: 1, ..ALL }, &mut |_, _| false)?;
        }
        result
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.call('c');
        let mut meter = self.meter.lock().unwrap();
        match durability {
            Durability::Strict => meter.counts.strict += 1,
            Durability::Relaxed => meter.counts.relaxed += 1,
        }
        if meter.busy > 0 {
            meter.busy -= 1;
            meter.log.push('b');
            return Err(Refusal::Busy);
        }
        let failure = || Refusal::HostFailure("injected after the commit".into());
        if meter.fenced {
            return Err(failure());
        }
        match meter.injected('c') {
            Some(Injected::Written) => {
                let inner = self.inner.as_mut().expect("an open handle");
                inner.commit(batch, durability)?;
                meter.landed += usize::from(durability == Durability::Strict);
                meter.fenced = true;
                return Err(failure());
            }
            Some(fault) => return Err(fault.refusal()),
            None => {}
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
                self.inner
                    .as_mut()
                    .expect("an open handle")
                    .commit(batch, durability)?;
                meter.fenced = true;
                return Err(failure());
            }
            _ => self
                .inner
                .as_mut()
                .expect("an open handle")
                .commit(batch, durability),
        };
        if result == Err(Refusal::Busy) {
            meter.log.push('b');
        }
        meter.landed += usize::from(result.is_ok() && durability == Durability::Strict);
        drop(meter);
        if reads_all && result.is_ok() {
            self.range(ALL, &mut |_, _| true)?;
        }
        result
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.call('m');
        let mut meter = self.meter.lock().unwrap();
        meter.counts.maintains += 1;
        let more = meter.owe > 0;
        meter.owe = meter.owe.saturating_sub(1);
        let reads = meter.mutation == Mutation::MaintainReads;
        let slices = [
            Fault::MaintainBusy,
            Fault::MaintainSuperseded,
            Fault::MaintainLost,
        ];
        if let Some(fault) = meter.injected('m') {
            return Err(fault.refusal());
        }
        match meter.take(&slices) {
            Fault::MaintainBusy => return Err(Refusal::Busy),
            Fault::MaintainLost => return Err(Refusal::HostFailure("injected at a slice".into())),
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
        Ok(self.inner.as_mut().expect("an open handle").maintain()? || more)
    }

    fn space(&self) -> Result<exact_store_api::Space, Refusal> {
        self.meter.lock().unwrap().counts.spaces += 1;
        self.inner().space()
    }
}

/// A mutation of the writer, for a seed: the decisions no double of the store, the
/// directory factory or the reply closure can reach (which work runs next, whether a busy
/// edit is retried, the read limit at post, the join, blocking with slices owed), and a
/// delivery double's altered reply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Seed {
    #[default]
    None,
    /// The test's delivery answers a refused edit committed when a maintenance slice
    /// then succeeds.
    MaintenanceAnswers,
    /// A read waits behind the posted edit.
    OldestFirst,
    /// An edit its store refused busy is answered without the slices and the retry.
    NoRetry,
    /// A read of any length is posted.
    NoReadLimit,
    /// The worker blocks for the next post with maintenance owed, or with a served unit
    /// waiting for its store.
    BlockOwed,
    /// Any number of reads pass a posted edit.
    ReadsPass,
    /// Dropping the worker does not wait for its thread.
    Detach,
    /// The worker's thread ends without closing admission.
    Unguarded,
    /// A slice that reports nothing more owed, a refused one included, spends the busy
    /// edit's whole allowance.
    SpendAll,
    /// The worker never rests between idle slices that report more owed.
    Restless,
    /// A served replace whose head lookup failed holds sequence 0 as unknown: its
    /// recovery answers the unchanged head as the replace's.
    UnattemptedAck,
    /// A served replace whose outcome is unknown, its recovery read refused, is answered
    /// refused.
    SettleUnknown,
    /// A served read the store refused for now is answered with that refusal.
    AnswerFailedRead,
    /// A served partition's open flag survives a later failed open, and a replace is
    /// admitted by the flag when it runs, not when it was posted.
    OpenedSticks,
    /// A served read that waited is run twice when it runs again.
    DoubleAttempt,
    /// A served replace that commits commits the same rows once more.
    CommitTwice,
    /// A served window is delivered with each key one past the key the store holds, its
    /// other fields as they are.
    KeyShifted,
    /// A served open the store refused for now is parked in the replace's slot.
    ParkedInReplace,
    /// A served unit the store refuses for now is never answered with the refusal.
    Unbounded,
    /// A reopen refused as superseded waits, like a busy one, while a replace's outcome is
    /// unknown.
    SupersededWaits,
    /// A served open whose head read the store refused for now is answered with that
    /// refusal.
    AnswerFailedOpen,
    /// A writer whose reopen was refused as superseded answers the next unit as before.
    SupersededOnce,
    /// A served replace's terminal answer keeps the record of an unknown commit, and a
    /// replace not admitted is refused before the head is read.
    KeepsUnknown,
    /// One count of refused attempts serves every unit of a served partition.
    SharedCount,
    /// A post given back as full starts its slot's count again.
    CountedBeforeFull,
    /// A replace posted behind an open is admitted by the open flag at its post alone.
    AheadOfTheOpen,
    /// The worker's orderly close drops the store's handle without closing it.
    NoClose,
    /// The worker's close does not count the work it discarded before the thread took it.
    Uncounted,
    /// A served replace in served order commits without checking that its rows' positions
    /// increase.
    TiedPositions,
}

impl Seed {
    /// Whether an open or a read has passed the posted edit, under this seed.
    pub fn passed(self, passed: bool, edit: bool) -> bool {
        match self {
            Self::ReadsPass => false,
            Self::OldestFirst => edit,
            _ => passed,
        }
    }

    /// The slices still allowed after one that reported `more`, under this seed.
    pub fn spent(self, left: usize, more: bool) -> usize {
        match (self, more) {
            (Self::SpendAll, false) => 0,
            _ => left,
        }
    }

    /// Whether a post of `work` is refused, under this seed.
    pub fn admissible(self, admitted: Result<(), Refused>) -> Result<(), Refused> {
        match self {
            Self::NoReadLimit => Ok(()),
            _ => admitted,
        }
    }
}

/// A writer launched over `dir`, with `seed` armed.
pub fn seeded<'a, D: StoreDirectory, C>(
    dir: D,
    path: &Path,
    partition: Partition<'a>,
    seed: Seed,
) -> Result<Writer<'a, D, C>, Refused> {
    let mut writer = Writer::launch(dir, path, partition)?;
    writer.seed = seed;
    Ok(writer)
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

/// Step until the writer answers, or waits for a post.
pub fn answer<D: StoreDirectory, C>(writer: &mut Writer<'_, D, C>) -> Option<Answer<C>> {
    loop {
        match writer.step() {
            Step::Answered(answer) => return Some(answer),
            Step::Ran | Step::Owed | Step::Waiting => continue,
            Step::Idle => return None,
        }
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
    // The test harness keeps multiple launches on its default stack during a reopen.
    pub engine: Box<Collecting>,
    pub writer: Writer<'static, Dir<B>, CollectionCapability>,
    /// Every reply the writer gave, in order.
    pub replies: Vec<CollectionReply>,
    /// The delivery's seed: [`Seed::MaintenanceAnswers`] alters a reply before it is
    /// delivered.
    seed: Seed,
}

impl<B: Backing> Launch<B> {
    /// Launch a writer over `path`, then open a Notes session at the writer's epoch.
    pub fn new(dir: &Dir<B>, path: &Path, bytes: &[u8], draws: Draws) -> Self {
        Self::seeded(dir, path, bytes, draws, Seed::None)
    }

    pub fn seeded(dir: &Dir<B>, path: &Path, bytes: &[u8], draws: Draws, seed: Seed) -> Self {
        let writer = seeded(dir.clone(), path, partition(bytes), Seed::None).unwrap();
        let origin = Origin {
            app_id: APP.into(),
            epoch: writer.epoch(),
            draws,
        };
        let engine =
            Collecting::new(bytes, 7, Box::new(Fixed), VIEWPORT, Links::ALL, origin).unwrap();
        let mut launch = Self {
            engine: Box::new(engine),
            writer,
            replies: Vec::new(),
            seed,
        };
        launch.engine.open("/").unwrap();
        launch.present();
        launch
    }

    pub fn present(&mut self) {
        present(&mut self.engine);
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
            let mut replaced = Vec::new();
            for item in work {
                replaced.extend(self.writer.post(Posted::Origin(item)).unwrap());
            }
            let mut replaced = replaced.into_iter();
            while let Some(Answer::Origin { capability, reply }) =
                (replaced.next()).or_else(|| answer(&mut self.writer))
            {
                let reply = seeded_reply(self.seed, self.writer.engine.as_mut(), reply);
                self.replies.push(reply.clone());
                verdicts.push(self.engine.deliver_collection(&capability, reply));
                self.present();
            }
        }
    }

    pub fn press(&mut self, id: &str) -> Verdict {
        press(&mut self.engine, id)
    }

    pub fn type_draft(&mut self, text: &str) {
        type_draft(&mut self.engine, text);
    }

    pub fn window(&self) -> Vec<(String, String)> {
        window(&self.engine)
    }

    pub fn seq(&self) -> Option<u64> {
        self.engine.head().map(|head| head.seq)
    }
}

/// Take and acknowledge every revision the engine has.
pub fn present(engine: &mut Collecting) {
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
}

pub fn node(engine: &mut Collecting, id: &str) -> Option<Node> {
    match engine.sync(Question::Find { test_id: id.into() }) {
        Ok(Answered::Node(node)) => node,
        other => panic!("find {id}: {other:?}"),
    }
}

pub fn press(engine: &mut Collecting, id: &str) -> Verdict {
    let node = node(engine, id).unwrap_or_else(|| panic!("no node {id}"));
    assert_eq!(engine.post(Event::Press { node }), Verdict::Queued);
    let verdict = engine.run();
    present(engine);
    verdict
}

pub fn type_draft(engine: &mut Collecting, text: &str) {
    let node = node(engine, "draft").expect("draft field");
    let event = Event::Text {
        node,
        text: text.into(),
    };
    assert_eq!(engine.post(event), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    present(engine);
}

/// The presented window, as (key, title) pairs in order.
pub fn window(engine: &Collecting) -> Vec<(String, String)> {
    let runner = engine.runner().expect("open");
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
