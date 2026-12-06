//! The simulator probe counts at the byte-store boundary, including teardown.
use crate::{attempt::Attempt, directory::Directory, presentation::Presentation};
use exact_collection_door::CollectionOp;
use exact_engine_origin::CollectionCapability;
use exact_origin_start::{AsyncClose, Door, Writer};
use exact_partition_writer::{replaced_read, Answer, NotPosted, Posted, Refused, Report};
use exact_store_api::{
    Admission, Batch, Durability, Epoch, Range, Refusal, Space, Store, StoreDirectory, StoreRead,
    Value,
};
use exact_store_file_host::NativeDirectory;
use std::{
    collections::VecDeque,
    ffi::{c_char, c_int, c_void, CStr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc, Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Probe {
    writer: AtomicU64,
    main: AtomicU64,
    notifications: AtomicU64,
    settled: AtomicU64,
    certifications: AtomicU64,
    opened_ns: AtomicU64,
    began: Mutex<Option<Instant>>,
    blocked: AtomicU64,
    epoch: AtomicU64,
    strict: AtomicU64,
    hold_edit: Mutex<bool>,
    blocked_edit: AtomicBool,
    edit_changed: Condvar,
    held: Mutex<bool>,
    changed: Condvar,
}

pub(crate) type ProbeWake = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct EditDoor {
    writer: Writer<CollectionCapability>,
    answers: mpsc::Sender<Report<CollectionCapability>>,
    wake: ProbeWake,
    covering: Mutex<CoveringReads>,
    #[cfg(test)]
    posts: AtomicU64,
}

#[derive(Default)]
struct CoveringReads {
    withhold: bool,
    opening_read: bool,
    in_flight: bool,
    work: VecDeque<Posted<CollectionCapability>>,
}

impl EditDoor {
    pub(crate) fn new(
        writer: Writer<CollectionCapability>,
        answers: mpsc::Sender<Report<CollectionCapability>>,
        wake: ProbeWake,
    ) -> Self {
        Self {
            writer,
            answers,
            wake,
            covering: Mutex::new(CoveringReads::default()),
            #[cfg(test)]
            posts: AtomicU64::new(0),
        }
    }

    fn return_next_read(&self, reads: &mut CoveringReads) -> bool {
        let mut queued = false;
        while !reads.withhold {
            let Some(work) = reads.work.pop_front() else {
                break;
            };
            if self.return_read(work) {
                reads.in_flight = true;
                break;
            }
            queued = true;
        }
        queued
    }

    fn return_read(&self, work: Posted<CollectionCapability>) -> bool {
        let Err(refused) = self.writer.post(work) else {
            return true;
        };
        assert_eq!(
            refused.why,
            Refused::Ended,
            "return a withheld covering read"
        );
        let Posted::Origin(work) = refused.work else {
            unreachable!("the probe only withholds origin covering reads")
        };
        let _ = self.answers.send(Report::Answered(Answer::Origin {
            capability: work.capability,
            reply: replaced_read(),
        }));
        false
    }

    fn drain_reads(&self) {
        let mut reads = self.covering.lock().unwrap();
        reads.withhold = false;
        for work in reads.work.drain(..) {
            self.return_read(work);
        }
    }

    #[cfg(test)]
    pub(crate) fn posts(&self) -> u64 {
        self.posts.load(Relaxed)
    }
}

impl AsyncClose for EditDoor {
    fn detach_on_drop(&mut self) {
        self.drain_reads();
        self.writer.detach_on_drop();
    }

    fn worker_ended(&self) -> bool {
        self.writer.worker_ended()
    }

    fn begin_close(&mut self, closed: impl FnOnce(Result<usize, Refused>) + Send + 'static) {
        self.drain_reads();
        self.writer.begin_close(closed);
    }
}

impl Door<CollectionCapability> for EditDoor {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        if matches!(&work, Posted::Origin(origin) if matches!(origin.op, CollectionOp::Read { .. }))
        {
            let mut reads = self.covering.lock().unwrap();
            if reads.withhold && reads.opening_read {
                reads.work.push_back(work);
                return Ok(());
            }
            reads.opening_read = true;
        }
        let result = self.writer.post(work);
        #[cfg(test)]
        if result.is_ok() {
            self.posts.fetch_add(1, Relaxed);
        }
        result
    }

    fn pumped(&self) {
        self.writer.pumped();
        let mut reads = self.covering.lock().unwrap();
        if reads.in_flight {
            reads.in_flight = false;
            self.return_next_read(&mut reads);
        }
    }

    fn close(&self) -> Result<usize, Refused> {
        self.writer.close()
    }
}

#[repr(C)]
pub(crate) struct Stats {
    writer: u64,
    main: u64,
    notifications: u64,
    settled: u64,
    certifications: u64,
    opened_ns: u64,
    blocked: u64,
    epoch: u64,
    strict: u64,
    head: u64,
    waiting: u64,
    blocked_edit: u64,
    held_reads: u64,
}

extern "C" {
    fn pthread_main_np() -> c_int;
}

impl Probe {
    fn enter(&self) {
        let count = if unsafe { pthread_main_np() } == 0 {
            &self.writer
        } else {
            &self.main
        };
        count.fetch_add(1, Relaxed);
    }
    #[cfg(test)]
    pub(crate) fn byte_calls(&self) -> u64 {
        self.writer.load(Relaxed) + self.main.load(Relaxed)
    }

    pub(crate) fn begin(&self) {
        *self.began.lock().unwrap() = Some(Instant::now());
    }
    pub(crate) fn notification(&self) {
        if self.notifications.fetch_add(1, Relaxed) == 0 {
            // The worker's first notification follows its Launched report.
            let began = self
                .began
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(began) = began {
                self.opened_ns
                    .store(began.elapsed().as_nanos() as u64, Relaxed);
            }
        }
    }
    pub(crate) fn certify(&self) {
        self.certifications.fetch_add(1, Relaxed);
        self.settle(2); // The launch and the certification each reported before Ready.
    }
    pub(crate) fn settle(&self, reports: usize) {
        self.settled.fetch_add(reports as u64, Relaxed);
    }
    pub(crate) fn hold(&self, hold: bool) {
        *self.held.lock().unwrap() = hold;
        self.changed.notify_one();
    }
    fn certification_read(&self) {
        let held = self.held.lock().unwrap();
        if *held {
            self.blocked.store(1, Relaxed);
        }
        let (_guard, elapsed) = self
            .changed
            .wait_timeout_while(held, Duration::from_secs(4), |held| *held)
            .unwrap();
        self.blocked.store(0, Relaxed);
        assert!(
            !elapsed.timed_out(),
            "the fixture did not release its certification read"
        );
    }
    fn strict_commit(&self) {
        let held = self.hold_edit.lock().unwrap();
        if !*held {
            return;
        }
        self.blocked_edit.store(true, Relaxed);
        let (guard, _) = self
            .edit_changed
            .wait_timeout_while(held, Duration::from_secs(30), |held| *held)
            .unwrap();
        self.blocked_edit.store(false, Relaxed);
        assert!(
            !*guard,
            "the fixture did not release the held edit before its deadline"
        );
    }
    pub(crate) fn read(&self) -> Stats {
        Stats {
            writer: self.writer.load(Relaxed),
            main: self.main.load(Relaxed),
            notifications: self.notifications.load(Relaxed),
            settled: self.settled.load(Relaxed),
            certifications: self.certifications.load(Relaxed),
            opened_ns: self.opened_ns.load(Relaxed),
            blocked: self.blocked.load(Relaxed),
            epoch: self.epoch.load(Relaxed),
            strict: self.strict.load(Relaxed),
            head: 0,
            waiting: 0,
            blocked_edit: u64::from(self.blocked_edit.load(Relaxed)),
            held_reads: 0,
        }
    }
}

pub(crate) struct MeasuredDirectory(pub NativeDirectory, pub Arc<Probe>);
pub(crate) struct MeasuredStore<H>(H, Arc<Probe>);

impl StoreDirectory for MeasuredDirectory {
    type Handle = MeasuredStore<<NativeDirectory as StoreDirectory>::Handle>;

    fn open_next(&self, path: &Path) -> Result<(Self::Handle, Epoch), Refusal> {
        self.1.enter();
        let (handle, epoch) = self.0.open_next(path)?;
        self.1.epoch.store(epoch, Relaxed);
        Ok((MeasuredStore(handle, self.1.clone()), epoch))
    }

    fn open_next_when(
        &self,
        path: &Path,
        admit: &mut Admission<'_>,
    ) -> Result<Option<(Self::Handle, Epoch)>, Refusal> {
        self.1.enter();
        let Some((handle, epoch)) = self
            .0
            .open_next_when(path, &mut |store| admit(&MeasuredRead(store, &self.1)))?
        else {
            return Ok(None);
        };
        self.1.epoch.store(epoch, Relaxed);
        Ok(Some((MeasuredStore(handle, self.1.clone()), epoch)))
    }

    fn open(&self, path: &Path, epoch: Epoch) -> Result<Self::Handle, Refusal> {
        self.1.enter();
        Ok(MeasuredStore(self.0.open(path, epoch)?, self.1.clone()))
    }

    fn close(&self, store: Self::Handle) -> Result<(), Refusal> {
        self.1.enter();
        self.0.close(store.0)
    }

    fn destroy(&self, path: &Path) -> Result<(), Refusal> {
        self.1.enter();
        self.0.destroy(path)
    }
}

struct MeasuredRead<'a>(&'a dyn StoreRead, &'a Probe);

impl StoreRead for MeasuredRead<'_> {
    fn read(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.1.enter();
        self.0.read(key)
    }

    fn read_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.1.enter();
        self.0.read_many(keys)
    }

    fn visit(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.1.enter();
        self.0.visit(range, visit)
    }
}

impl<H: Store> Store for MeasuredStore<H> {
    fn opened_durable(&self) -> bool {
        self.1.enter();
        self.0.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.1.enter();
        self.0.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.1.certification_read();
        self.1.enter();
        self.0.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.1.enter();
        self.0.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        self.1.enter();
        if durability == Durability::Strict {
            self.1.strict_commit();
        }
        self.0.commit(batch, durability)?;
        if durability == Durability::Strict {
            self.1.strict.fetch_add(1, Relaxed);
        }
        Ok(())
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.1.enter();
        self.0.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.1.enter();
        self.0.space()
    }
}

#[no_mangle]
unsafe extern "C" fn exact_origin_probe_attempt(raw: *const Attempt, out: *mut Stats) {
    *out = (*raw).probe.read();
}

#[no_mangle]
unsafe extern "C" fn exact_origin_probe_live(raw: *mut c_void, out: *mut Stats) {
    let session = &*raw.cast::<Presentation>();
    *out = session.probe.read();
    let engine = session.probe_engine();
    (*out).head = engine.head().map_or(0, |head| head.seq);
    (*out).waiting = engine.unsaved() as u64;
    let reads = session.probe_door().covering.lock().unwrap();
    (*out).held_reads = reads.work.len() as u64 + u64::from(reads.in_flight);
}

// The witness keeps the counters past the session without keeping the writer or its engine.
#[no_mangle]
unsafe extern "C" fn exact_origin_probe_keep(raw: *mut c_void) -> *mut Arc<Probe> {
    Box::into_raw(Box::new((*raw.cast::<Presentation>()).probe.clone()))
}

#[no_mangle]
unsafe extern "C" fn exact_origin_probe_finish(probe: *mut Arc<Probe>, out: *mut Stats) {
    *out = Box::from_raw(probe).read();
}

#[no_mangle]
unsafe extern "C" fn exact_origin_probe_hold_open(raw: *const Attempt, hold: bool) {
    (*raw).probe.hold(hold);
}

#[no_mangle]
unsafe extern "C" fn exact_origin_probe_hold_covering_reads(raw: *mut c_void, hold: bool) {
    let door = (*raw.cast::<Presentation>()).probe_door();
    let mut reads = door.covering.lock().unwrap();
    if reads.withhold == hold {
        return;
    }
    reads.withhold = hold;
    if hold {
        return;
    }
    assert!(
        !reads.work.is_empty(),
        "withhold a covering read before returning it"
    );
    let queued = door.return_next_read(&mut reads);
    drop(reads);
    if queued {
        (door.wake)();
    }
}

#[no_mangle]
unsafe extern "C" fn exact_origin_probe_hold_edit(raw: *mut c_void, hold: bool) {
    let probe = &(*raw.cast::<Presentation>()).probe;
    *probe.hold_edit.lock().unwrap() = hold;
    probe.edit_changed.notify_all();
}

// This fixture deliberately opens a real partition on the main thread.
#[no_mangle]
unsafe extern "C" fn exact_origin_probe_open_main(raw: *const Attempt, path: *const c_char) {
    probe_main_store(&(*raw).probe, path);
}

#[no_mangle]
unsafe extern "C" fn exact_origin_probe_store_on_edit(raw: *mut c_void, path: *const c_char) {
    probe_main_store(&(*raw.cast::<Presentation>()).probe, path);
}

unsafe fn probe_main_store(probe: &Arc<Probe>, path: *const c_char) {
    let path =
        PathBuf::from(CStr::from_ptr(path).to_string_lossy().into_owned()).with_extension("probe");
    let measured = MeasuredDirectory(NativeDirectory::new(1, Default::default()), probe.clone());
    let directory = Directory(measured);
    let (store, _) = directory
        .open_next(&path)
        .expect("open the probe partition");
    directory.close(store).expect("close the probe partition");
}
