//! The login's fences on a partition's writes (LLP 1172.009 E15). A fence passes when the
//! door's generation rises, at every change of login it sees, or when any session over the
//! backing credential store writes the committed login record, through any handle and in any
//! process, whether or not this door has seen it yet ([`Committed`]). [`Fenced`] refuses a
//! post once the door's generation has passed; [`FencedDirectory`] refuses, on the writer's
//! own thread, every commit a store handle makes after either has passed, holding the
//! store's lease through the commit, so an edit already posted to a delayed writer is refused
//! at the durable write boundary too.
use crate::Committed;
use exact_collection_door::{CollectionReply, CollectionWork, Collections};
use exact_engine_api::Verdict;
use exact_engine_origin::CollectionCapability;
use exact_origin_start::{AsyncClose, Collection, Door, Writer};
use exact_partition_writer::{NotPosted, Posted, Refused};
use exact_store_api::{
    Admission, Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory, Value,
};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;

/// The door generation and the committed login revision an engine opened under, and the
/// live ones.
#[derive(Clone)]
pub struct Fence {
    live: Arc<AtomicU64>,
    opened: u64,
    committed: Arc<dyn Committed>,
    revision: u64,
}

impl Fence {
    /// A fence for what opens now, under `live`'s present generation and the committed login
    /// as it was at `revision`.
    pub fn new(live: Arc<AtomicU64>, committed: Arc<dyn Committed>, revision: u64) -> Self {
        let opened = live.load(SeqCst);
        Self {
            live,
            opened,
            committed,
            revision,
        }
    }

    /// Whether the door's generation has passed. Never waits.
    pub fn passed(&self) -> bool {
        self.live.load(SeqCst) != self.opened
    }

    /// Run `then` holding the credential store's lease, while neither the generation nor the
    /// committed login this fence opened under has passed; `None` once either has. A write of
    /// the login waits for a `then` already running.
    pub fn holding<T>(&self, then: impl FnOnce() -> T) -> Option<T> {
        let (mut then, mut out) = (Some(then), None);
        let mut run = || {
            if !self.passed() {
                out = then.take().map(|then| then());
            }
        };
        let held = self.committed.holding(self.revision, true, &mut run);
        held.ok().and(out)
    }
}

/// The origin engine behind the start's trait.
pub struct Engine(pub crate::AccountEngine);

impl Collection for Engine {
    type Capability = CollectionCapability;
    fn opening(&mut self) -> Option<CollectionWork<CollectionCapability>> {
        self.0.opening()
    }
    fn take_collection_work(&mut self) -> Vec<CollectionWork<CollectionCapability>> {
        Collections::take_collection_work(&mut self.0)
    }
    fn deliver_collection(&mut self, c: &CollectionCapability, reply: CollectionReply) -> Verdict {
        Collections::deliver_collection(&mut self.0, c, reply)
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

/// The partition's writer, refusing what an engine posts once its generation has passed.
pub struct Fenced {
    writer: Writer<CollectionCapability>,
    fence: Fence,
}

impl Fenced {
    /// `writer`, refusing every post once `fence` has passed.
    pub fn new(writer: Writer<CollectionCapability>, fence: Fence) -> Self {
        Self { writer, fence }
    }
}

impl Door<CollectionCapability> for Fenced {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        if self.fence.passed() {
            let why = Refused::Ended;
            return Err(Box::new(NotPosted { why, work }));
        }
        self.writer.post(work)
    }
    fn pumped(&self) {
        self.writer.pumped()
    }
    fn close(&self) -> Result<usize, Refused> {
        self.writer.close()
    }
}

impl AsyncClose for Fenced {
    fn detach_on_drop(&mut self) {
        self.writer.detach_on_drop()
    }
    fn worker_ended(&self) -> bool {
        self.writer.worker_ended()
    }
    fn begin_close(&mut self, closed: impl FnOnce(Result<usize, Refused>) + Send + 'static) {
        self.writer.begin_close(closed)
    }
}

/// A store directory whose handles commit nothing once the login they opened under has
/// ended. The writer's thread asks the fence right before each commit: the login's last
/// durable write is the one that began before its generation rose. Reads, maintenance of
/// what is committed and the close pass through.
pub struct FencedDirectory<D> {
    inner: D,
    fence: Fence,
}

impl<D: StoreDirectory> FencedDirectory<D> {
    pub fn new(inner: D, fence: Fence) -> Self {
        Self { inner, fence }
    }

    fn wrap(&self, inner: D::Handle, epoch: Epoch) -> FencedStore<D::Handle> {
        let fence = self.fence.clone();
        FencedStore {
            inner,
            fence,
            epoch,
        }
    }

    /// The refusal of a fence that passed: a later login superseded this writer.
    fn check(&self, epoch: Epoch) -> Result<(), Refusal> {
        self.fence.holding(|| ()).ok_or(superseded(epoch))
    }
}

/// A later login superseded this writer, or its login could not be read under the lease.
fn superseded(epoch: Epoch) -> Refusal {
    Refusal::Superseded {
        requested: epoch,
        recorded: epoch,
    }
}

impl<D: StoreDirectory> StoreDirectory for FencedDirectory<D> {
    type Handle = FencedStore<D::Handle>;

    fn open(&self, dir: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        self.check(epoch)?;
        let handle = self.inner.open(dir, epoch)?;
        Ok(self.wrap(handle, epoch))
    }

    fn open_next(&self, dir: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        self.check(0)?;
        let (handle, epoch) = self.inner.open_next(dir)?;
        Ok((self.wrap(handle, epoch), epoch))
    }

    fn open_next_when(
        &self,
        dir: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        self.check(0)?;
        let opened = self.inner.open_next_when(dir, admit)?;
        Ok(opened.map(|(handle, epoch)| (self.wrap(handle, epoch), epoch)))
    }

    fn close(&self, store: Self::Handle) -> Result<(), Refusal> {
        self.inner.close(store.inner)
    }

    fn destroy(&self, dir: &Path) -> Result<(), Refusal> {
        self.check(0)?;
        self.inner.destroy(dir)
    }
}

/// A handle of a [`FencedDirectory`].
pub struct FencedStore<H> {
    inner: H,
    fence: Fence,
    epoch: Epoch,
}

impl<H: Store> Store for FencedStore<H> {
    fn opened_durable(&self) -> bool {
        self.inner.opened_durable()
    }
    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.inner.get(key)
    }
    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.inner.get_many(keys)
    }
    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.inner.range(range, visit)
    }
    /// Refused before any write once the fence has passed, which leaves the batch absent
    /// and the handle usable (`Store::commit`). The commit runs holding the credential
    /// store's lease, so a write of the login record, through any handle, waits for it.
    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        let (inner, epoch) = (&mut self.inner, self.epoch);
        let committed = self.fence.holding(|| inner.commit(batch, durability));
        committed.ok_or(superseded(epoch))?
    }
    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.inner.maintain()
    }
    fn space(&self) -> Result<Space, Refusal> {
        self.inner.space()
    }
}
