//! Send frozen snapshots, off-thread save compaction, and an ordered background
//! durable saver (LLP 1183.018).

use super::{lz, LoadError, Parsed, COMPACT, CONTENT, MAGIC, PACKED, VERSION};
use crate::chance::CHANCE_ID;
use crate::data::{Data, Writer};
use crate::{Content, Game, Identity, Sim, Tick};
#[cfg(not(target_arch = "wasm32"))]
use exact_game_durable::{Refusal, Store as DurableStore};
#[cfg(not(target_arch = "wasm32"))]
use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Condvar, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::thread::JoinHandle;

/// Compresses every eligible `PACKED` column and resource section in a portable
/// `EXACT3GS` v5 save using the exact same LZ4 block codec and threshold as
/// [`Sim::save`], preserving `CONTENT` entries, conditional `content_args`,
/// allocator bytes, input, outbox, and capabilities byte-for-byte (LLP 1183.018 F1).
pub fn compact_save(bytes: &[u8]) -> Result<Vec<u8>, LoadError> {
    let p = Parsed::read(bytes)?;
    let mut col_sections: Vec<(u8, Vec<u8>)> = Vec::with_capacity(p.columns.len());
    for raw in &p.column_rows {
        if let Some(packed) = lz::compress(raw) {
            col_sections.push((COMPACT, packed));
        } else {
            col_sections.push((PACKED, raw.to_vec()));
        }
    }
    let mut res_sections: Vec<(u8, Vec<u8>)> = Vec::with_capacity(p.resources.len());
    for (entry, raw) in p.resources.iter().zip(&p.resource_values) {
        if entry.digest.is_some() {
            res_sections.push((CONTENT, Vec::new()));
        } else if let Some(packed) = lz::compress(raw) {
            res_sections.push((COMPACT, packed));
        } else {
            res_sections.push((PACKED, raw.to_vec()));
        }
    }
    let mut w = Writer::new();
    w.raw(MAGIC);
    w.u32(VERSION);
    p.identity.encode(&mut w);
    w.u32(p.hz);
    w.u64(CHANCE_ID);
    p.args_shape.encode(&mut w);
    w.len(p.columns.len());
    for (entry, (storage, _)) in p.columns.iter().zip(&col_sections) {
        w.u64(entry.id);
        w.u8(*storage);
        entry.shape().encode(&mut w);
    }
    w.len(p.resources.len());
    for (entry, (storage, _)) in p.resources.iter().zip(&res_sections) {
        w.u64(entry.id);
        if *storage == CONTENT {
            w.u8(CONTENT);
            w.u64(entry.digest.expect("content digest"));
        } else {
            w.u8(*storage);
            entry.shape().encode(&mut w);
        }
    }
    w.u64(p.tick);
    w.u64(p.seed);
    w.bytes(p.args);
    if p.resources.iter().any(|entry| entry.digest.is_some()) {
        w.bytes(p.content_args);
    }
    w.bytes(p.allocator);
    for (_, bytes) in &col_sections {
        w.bytes(bytes);
    }
    for (_, bytes) in &res_sections {
        w.bytes(bytes);
    }
    w.bytes(p.input);
    w.bytes(p.messages);
    w.bytes(p.cues);
    w.u64(p.digest);
    w.len(p.capabilities.len());
    for (name, bytes) in &p.capabilities {
        w.str(name);
        w.bytes(bytes);
    }
    Ok(w.into_bytes())
}

/// An owned, immutable, `Send + Sync + Clone` canonical world snapshot
/// (LLP 1183.018 F1).
///
/// Captures uncompressed `EXACT3GS` v5 bytes on the frame thread without running
/// LZ4 or disk I/O, and carries optional supplied-content bundles by digest so
/// worker threads can reconstruct independent single-threaded [`Sim`] instances
/// without sharing any `!Send` `Rc` state across threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrozenSnapshot {
    bytes: Vec<u8>,
    identity: Identity,
    tick: Tick,
    supplied_content: Vec<(u64, Vec<u8>)>,
}

impl FrozenSnapshot {
    pub fn identity(&self) -> Identity {
        self.identity
    }

    pub fn tick(&self) -> Tick {
        self.tick
    }

    /// The uncompressed all-`PACKED` `EXACT3GS` v5 bytes (with `CONTENT` entries preserved).
    pub fn uncompressed_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Optional supplied-content bundle bytes `(digest, raw_bytes)` carried for worker loads.
    pub fn supplied_content(&self) -> &[(u64, Vec<u8>)] {
        &self.supplied_content
    }

    /// Runs LZ4 compaction off the frame thread, producing bytes identical to [`Sim::save`].
    pub fn to_save_bytes(&self) -> Result<Vec<u8>, LoadError> {
        compact_save(&self.bytes)
    }

    /// Reconstructs an independent single-threaded [`Sim`] on the calling thread.
    /// If this snapshot carries supplied-content bundles, constructs a worker-local
    /// [`Content`] source automatically.
    pub fn open<G: Game>(&self) -> Result<Sim, LoadError> {
        if self.supplied_content.is_empty() {
            Sim::load::<G>(&self.bytes)
        } else {
            self.open_with_content::<G>(|bundles| {
                let content = Content::default();
                for (_, bytes) in bundles {
                    content.add(bytes.clone());
                }
                content
            })
        }
    }

    /// Reconstructs a [`Sim`] using a caller-supplied worker-local [`Content`] builder.
    pub fn open_with_content<G: Game>(
        &self,
        make_content: impl FnOnce(&[(u64, Vec<u8>)]) -> Content,
    ) -> Result<Sim, LoadError> {
        let content = make_content(&self.supplied_content);
        Sim::load_with::<G>(&self.bytes, &content)
    }
}

impl Sim {
    /// Captures a `Send + Sync + Clone` canonical snapshot on the frame thread
    /// without running LZ4 compression or disk I/O (LLP 1183.018 F1).
    ///
    /// Automatically captures any supplied-content bundles attached to this
    /// simulation's [`Content`] source.
    #[track_caller]
    pub fn freeze(&self) -> FrozenSnapshot {
        let mut supplied_content = Vec::new();
        if let Some(source) = self.content_source() {
            source.each(|digest, bytes| supplied_content.push((digest, bytes.to_vec())));
        }
        self.freeze_with_content(supplied_content)
    }

    /// Captures a [`FrozenSnapshot`] with explicit supplied-content bundle bytes.
    #[track_caller]
    pub fn freeze_with_content(&self, supplied_content: Vec<(u64, Vec<u8>)>) -> FrozenSnapshot {
        FrozenSnapshot {
            bytes: self.save_uncompressed(),
            identity: self.identity,
            tick: self.tick(),
            supplied_content,
        }
    }
}

/// Non-blocking status snapshot of a [`BackgroundSaver`].
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaverStatus {
    pub last_committed_tick: Option<Tick>,
    pub pending: usize,
    pub last_error: Option<Refusal>,
}

#[cfg(not(target_arch = "wasm32"))]
type BlobTransform = Box<dyn FnOnce(Option<Vec<u8>>) -> Result<Option<Vec<u8>>, Refusal> + Send>;

#[cfg(not(target_arch = "wasm32"))]
enum SaveOp {
    Keep {
        name: String,
        snapshot: FrozenSnapshot,
    },
    PutRaw {
        name: String,
        bytes: Vec<u8>,
    },
    UpdateBlob {
        name: String,
        tick: Option<Tick>,
        transform: BlobTransform,
    },
    Drop {
        name: String,
    },
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct QueueState {
    ops: VecDeque<SaveOp>,
    in_flight: bool,
    shutdown: bool,
    last_committed_tick: Option<Tick>,
    last_error: Option<Refusal>,
    latched_error: Option<Refusal>,
}

/// Dedicated off-thread durable writer owning an `exact_game_durable::Store`
/// (LLP 1183.018 F2).
///
/// Operations execute strictly in FIFO order; adjacent `Keep` submissions for
/// the same logical blob name coalesce safely while distinct slots, raw puts,
/// envelope updates, and drops act as strict ordering barriers.
#[cfg(not(target_arch = "wasm32"))]
pub struct BackgroundSaver {
    shared: Arc<(Mutex<QueueState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl BackgroundSaver {
    /// Spawns the dedicated writer thread owning `store`.
    pub fn spawn<S: DurableStore + Send + 'static>(mut store: S) -> Self {
        let shared = Arc::new((Mutex::new(QueueState::default()), Condvar::new()));
        let bg = Arc::clone(&shared);
        let worker = std::thread::spawn(move || {
            let (lock, cv) = &*bg;
            loop {
                let op = {
                    let mut state = lock.lock().unwrap();
                    while state.ops.is_empty() && !state.shutdown {
                        state = cv.wait(state).unwrap();
                    }
                    match state.ops.pop_front() {
                        Some(op) => {
                            state.in_flight = true;
                            op
                        }
                        None => break,
                    }
                };
                let (result, committed_tick) = match op {
                    SaveOp::Keep { name, snapshot } => {
                        let tick = snapshot.tick();
                        let res = match snapshot.to_save_bytes() {
                            Ok(bytes) => store.put(&name, &bytes),
                            Err(_) => Err(Refusal::Unavailable),
                        };
                        (res, Some(tick))
                    }
                    SaveOp::PutRaw { name, bytes } => (store.put(&name, &bytes), None),
                    SaveOp::UpdateBlob {
                        name,
                        tick,
                        transform,
                    } => {
                        let res = store
                            .get(&name)
                            .and_then(|current| match transform(current)? {
                                Some(next) => store.put(&name, &next),
                                None => store.drop(&name),
                            });
                        (res, tick)
                    }
                    SaveOp::Drop { name } => (store.drop(&name), None),
                };
                let mut state = lock.lock().unwrap();
                state.in_flight = false;
                match result {
                    Ok(()) => {
                        if let Some(tick) = committed_tick {
                            state.last_committed_tick = Some(tick);
                        }
                    }
                    Err(err) => {
                        state.last_error = Some(err.clone());
                        if state.latched_error.is_none() {
                            state.latched_error = Some(err);
                        }
                    }
                }
                cv.notify_all();
            }
        });
        Self {
            shared,
            worker: Some(worker),
        }
    }

    /// Enqueues a frozen snapshot for off-thread LZ4 compaction and durable `put`.
    /// Coalesces with the queue tail only if the tail is also a `Keep` for the same `name`.
    pub fn submit_keep(&self, name: impl Into<String>, snapshot: FrozenSnapshot) {
        let name = name.into();
        let (lock, cv) = &*self.shared;
        let mut state = lock.lock().unwrap();
        if let Some(SaveOp::Keep {
            name: tail_name,
            snapshot: tail_snap,
        }) = state.ops.back_mut()
        {
            if *tail_name == name {
                *tail_snap = snapshot;
                cv.notify_one();
                return;
            }
        }
        state.ops.push_back(SaveOp::Keep { name, snapshot });
        cv.notify_one();
    }

    /// Enqueues a raw blob `put` as a strict ordering barrier (never coalesced).
    pub fn submit_put_raw(&self, name: impl Into<String>, bytes: Vec<u8>) {
        let (lock, cv) = &*self.shared;
        let mut state = lock.lock().unwrap();
        state.ops.push_back(SaveOp::PutRaw {
            name: name.into(),
            bytes,
        });
        cv.notify_one();
    }

    /// Enqueues a serialized read-modify-write over `name` on the worker thread
    /// (e.g. composing a kept world and settings inside one host envelope).
    pub fn submit_update(
        &self,
        name: impl Into<String>,
        tick: Option<Tick>,
        transform: impl FnOnce(Option<Vec<u8>>) -> Result<Option<Vec<u8>>, Refusal> + Send + 'static,
    ) {
        let (lock, cv) = &*self.shared;
        let mut state = lock.lock().unwrap();
        state.ops.push_back(SaveOp::UpdateBlob {
            name: name.into(),
            tick,
            transform: Box::new(transform),
        });
        cv.notify_one();
    }

    /// Enqueues a blob `drop` as a strict ordering barrier.
    pub fn submit_drop(&self, name: impl Into<String>) {
        let (lock, cv) = &*self.shared;
        let mut state = lock.lock().unwrap();
        state.ops.push_back(SaveOp::Drop { name: name.into() });
        cv.notify_one();
    }

    /// Non-blocking status of the writer thread.
    pub fn poll_status(&self) -> SaverStatus {
        let (lock, _) = &*self.shared;
        let state = lock.lock().unwrap();
        SaverStatus {
            last_committed_tick: state.last_committed_tick,
            pending: state.ops.len() + usize::from(state.in_flight),
            last_error: state
                .latched_error
                .clone()
                .or_else(|| state.last_error.clone()),
        }
    }

    /// Blocks until every queued and in-flight operation completes, returning any
    /// unacknowledged error that occurred since the previous `flush` and clearing
    /// the latched error once reported.
    pub fn flush(&self) -> Result<(), Refusal> {
        let (lock, cv) = &*self.shared;
        let mut state = lock.lock().unwrap();
        while !state.ops.is_empty() || state.in_flight {
            state = cv.wait(state).unwrap();
        }
        match state.latched_error.take() {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for BackgroundSaver {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        {
            let mut state = lock.lock().unwrap();
            state.shutdown = true;
            cv.notify_all();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
