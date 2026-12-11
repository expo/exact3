//! Delta-blob incremental dirty-page autosaves over `exact-game-durable`
//! (LLP 1183.019, implementing LLP 1183.008.013's incremental autosave slice).

use crate::data::{Data, DecodeError, Hasher, Reader, Shape, Writer};
use crate::{Identity, Sim};
use exact_game_durable::{Refusal, Store as DurableStore};
use exact_game_store::Revision;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::panic::Location;

mod assemble;
mod format;

pub use assemble::assemble_autosave;
use format::{
    read_span_from_delta, validate_root, ColumnIndex, DeltaWriter, ResourceIndex, ResourceRef,
    RootImage, SpanRef,
};

const MAGIC_DELTA: &[u8; 4] = b"E3DL";
const MAGIC_ROOT: &[u8; 4] = b"E3RT";
const FORMAT_VER: u32 = 1;
const MAX_PREFIX: usize = 32;
const MAX_LIVE_BLOBS: usize = 16;

/// Why an incremental autosave operation or assembly failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutosaveError {
    Store(Refusal),
    Decode(DecodeError),
    Corrupt(&'static str),
    NoCommittedRoot,
    InvalidPrefix,
    StaleHistory,
}

impl From<Refusal> for AutosaveError {
    fn from(e: Refusal) -> Self {
        Self::Store(e)
    }
}

impl From<DecodeError> for AutosaveError {
    fn from(e: DecodeError) -> Self {
        Self::Decode(e)
    }
}

impl fmt::Display for AutosaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "durable store error: {e}"),
            Self::Decode(e) => write!(f, "autosave decode error: {e}"),
            Self::Corrupt(msg) => write!(f, "corrupt autosave image: {msg}"),
            Self::NoCommittedRoot => f.write_str("no valid committed autosave root found"),
            Self::InvalidPrefix => {
                f.write_str("autosave prefix must be 1..=32 ASCII [A-Za-z0-9_-] bytes")
            }
            Self::StaleHistory => {
                f.write_str("autosave delta belongs to a superseded simulation history")
            }
        }
    }
}

impl std::error::Error for AutosaveError {}

fn validate_prefix(prefix: &str) -> Result<(), AutosaveError> {
    let ok = !prefix.is_empty()
        && prefix.len() <= MAX_PREFIX
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    ok.then_some(()).ok_or(AutosaveError::InvalidPrefix)
}

fn root_name(prefix: &str, slot: u8) -> String {
    match slot {
        0 => format!("{prefix}-r-a"),
        _ => format!("{prefix}-r-b"),
    }
}

fn delta_name(prefix: &str, attempt: u64) -> String {
    format!("{prefix}-d-{attempt:016x}")
}

fn parse_delta_attempt(prefix: &str, name: &str) -> Option<u64> {
    let rest = name.strip_prefix(prefix)?.strip_prefix("-d-")?;
    if rest.len() != 16 || !rest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    u64::from_str_radix(rest, 16).ok()
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.bytes(bytes);
    h.finish()
}

#[derive(Clone, Debug)]
enum ResourceUpdate {
    Content(u64),
    Absent(Shape),
    Present(Shape, Vec<u8>),
    Unchanged(Shape),
}

/// A `Send + Sync + Clone` dirty-page capture handed from the simulation thread
/// to a commit path (synchronous or background worker) (LLP 1183.019 A5).
#[derive(Clone, Debug)]
pub struct AutosaveDelta {
    captured_revision: Revision,
    history_token: u64,
    baseline_root: Option<(u64, u64)>,
    full_baseline: bool,
    identity: Identity,
    hz: u32,
    args_shape: Shape,
    tick: u64,
    seed: u64,
    page_rows: u32,
    allocator_len: u32,
    world_hash: u64,
    column_defs: Vec<(u64, Shape)>,
    dirty_columns: Vec<(u64, usize, Option<Vec<u8>>)>,
    dirty_generations: Vec<(usize, Option<Vec<u8>>)>,
    dirty_alive: Vec<(usize, Option<Vec<u8>>)>,
    resource_updates: Vec<(u64, ResourceUpdate)>,
    args: Vec<u8>,
    has_content_args: bool,
    content_args: Vec<u8>,
    input: Vec<u8>,
    messages: Vec<u8>,
    cues: Vec<u8>,
    outbox_digest: u64,
    capabilities: Vec<(String, Vec<u8>)>,
    rows_encoded: u64,
    spans_encoded: u64,
}

impl AutosaveDelta {
    pub fn captured_revision(&self) -> Revision {
        self.captured_revision
    }

    pub fn spans_encoded(&self) -> u64 {
        self.spans_encoded
    }

    pub fn rows_encoded(&self) -> u64 {
        self.rows_encoded
    }
}

/// Measured counters emitted by one [`AutosaveTracker::commit`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutosaveStats {
    pub generation: u64,
    pub attempt: u64,
    pub spans_encoded: u64,
    pub rows_encoded: u64,
    pub compacted_spans: u64,
    pub delta_bytes: usize,
    pub root_bytes: usize,
    pub puts: u32,
    pub reclaimed_blobs: usize,
}

/// Hostless incremental autosave coordinator over any `exact_game_durable::Store`
/// (LLP 1183.019).
pub struct AutosaveTracker {
    prefix: String,
    history_token: u64,
    baseline_revision: Option<Revision>,
    active_slot: u8,
    current_root: Option<RootImage>,
    prev_root: Option<RootImage>,
    next_attempt: u64,
    uncertain: bool,
    reclaim_owed: bool,
}

impl AutosaveTracker {
    /// Creates a fresh tracker confined to `prefix` (`1..=32` ASCII `[A-Za-z0-9_-]`).
    pub fn new(prefix: impl Into<String>) -> Result<Self, AutosaveError> {
        let prefix = prefix.into();
        validate_prefix(&prefix)?;
        Ok(Self {
            prefix,
            history_token: 1,
            baseline_revision: None,
            active_slot: 1,
            current_root: None,
            prev_root: None,
            next_attempt: 1,
            uncertain: false,
            reclaim_owed: false,
        })
    }

    /// Opens an existing store under `prefix`, recovering the newest valid dual
    /// root and seeding `next_attempt` strictly above every observed root and
    /// delta blob on disk (LLP 1183.019 A2).
    pub fn open<S: DurableStore>(
        prefix: impl Into<String>,
        store: &S,
    ) -> Result<Self, AutosaveError> {
        let mut tracker = Self::new(prefix)?;
        tracker.recover_from_store(store)?;
        Ok(tracker)
    }

    /// Adopts the recovered root as the incremental baseline ONLY when `identity`,
    /// `hz`, `page_rows`, `tick`, `seed`, `world_hash`, and every saved column's
    /// `(id, shape)` match `sim` (LLP 1183.019 A3). Returns `true` if adopted.
    pub fn adopt_loaded_sim(&mut self, sim: &Sim) -> bool {
        let Some(root) = &self.current_root else {
            return false;
        };
        let schema = &sim.world.schema;
        let columns = sim.world.store.columns();
        let shape_bytes = |s: &Shape| {
            let mut w = Writer::new();
            s.encode(&mut w);
            w.into_bytes()
        };
        let same_cols = root.columns.len() == schema.saved.len()
            && root.columns.iter().zip(&schema.saved).all(|(rc, &slot)| {
                let kind = columns[slot].kind();
                rc.id == kind.id()
                    && kind
                        .shape()
                        .is_some_and(|s| shape_bytes(&s) == shape_bytes(&rc.shape))
            });
        let matches = root.identity == sim.identity
            && root.hz == schema.registration.hz
            && root.page_rows as usize == schema.registration.page_rows
            && root.tick == sim.world.tick
            && root.seed == sim.world.seed
            && root.world_hash == sim.hash()
            && same_cols;
        if matches {
            self.baseline_revision = Some(sim.world.store.revision());
        }
        matches
    }

    /// Invalidates the current simulation history (e.g., after `Sim::load` of
    /// another world), forcing the next capture to establish a fresh baseline
    /// while keeping `next_attempt` strictly monotonic.
    pub fn invalidate_history(&mut self) {
        self.history_token += 1;
        self.baseline_revision = None;
    }

    pub fn is_uncertain(&self) -> bool {
        self.uncertain
    }

    pub fn reclaim_owed(&self) -> bool {
        self.reclaim_owed
    }

    fn recover_from_store<S: DurableStore>(&mut self, store: &S) -> Result<(), AutosaveError> {
        let mut max_attempt = self.next_attempt.saturating_sub(1);
        for name in store.names()? {
            if let Some(a) = parse_delta_attempt(&self.prefix, &name) {
                max_attempt = max_attempt.max(a);
            }
        }
        let mut valid_roots: Vec<(u8, RootImage)> = Vec::new();
        for slot in [0u8, 1u8] {
            let Some(bytes) = store.get(&root_name(&self.prefix, slot))? else {
                continue;
            };
            let Ok(raw_root) = RootImage::decode_blob(&bytes) else {
                continue;
            };
            max_attempt = max_attempt.max(raw_root.attempt);
            match validate_root(store, &self.prefix, raw_root) {
                Ok((root, _)) => valid_roots.push((slot, root)),
                Err(AutosaveError::Corrupt(_) | AutosaveError::Decode(_)) => {}
                Err(err) => return Err(err),
            }
        }
        valid_roots.sort_by_key(|(_, r)| r.generation);
        match valid_roots.len() {
            0 => {
                self.current_root = None;
                self.prev_root = None;
            }
            1 => {
                let (slot, root) = valid_roots.pop().unwrap();
                self.active_slot = slot;
                self.current_root = Some(root);
                self.prev_root = None;
            }
            _ => {
                let (slot_new, root_new) = valid_roots.pop().unwrap();
                let (_, root_old) = valid_roots.pop().unwrap();
                self.active_slot = slot_new;
                self.current_root = Some(root_new);
                self.prev_root = Some(root_old);
            }
        }
        self.next_attempt = max_attempt.saturating_add(1).max(1);
        self.uncertain = false;
        Ok(())
    }

    /// Captures dirty column spans, dirty allocator spans, changed resources, and
    /// small sections on the simulation thread without running LZ4 or disk I/O
    /// (LLP 1183.019 A1, A5).
    #[track_caller]
    pub fn capture_delta(&self, sim: &Sim) -> AutosaveDelta {
        sim.whole();
        let at = Location::caller();
        let world = &sim.world;
        let schema = &world.schema;
        let page_rows = schema.registration.page_rows as u32;
        let captured_revision = world.store.revision();
        let full_baseline = self.baseline_revision.is_none()
            || self
                .current_root
                .as_ref()
                .is_none_or(|r| r.page_rows != page_rows);

        let columns = world.store.columns();
        let column_defs: Vec<(u64, Shape)> = schema
            .saved
            .iter()
            .map(|&slot| {
                let kind = columns[slot].kind();
                (kind.id(), kind.shape().expect("a saved column"))
            })
            .collect();

        let mut dirty_columns = Vec::new();
        let mut dirty_generations = Vec::new();
        let mut dirty_alive = Vec::new();
        let mut spans_encoded = 0u64;
        let mut rows_encoded = 0u64;
        let mut scratch = Writer::new();

        let encode_page_runs = |bytes: &[u8]| -> u64 {
            let mut r = Reader::new(bytes);
            let run_count = r.count().unwrap_or(0);
            let mut rows = 0u64;
            for _ in 0..run_count {
                let _start = r.u32().unwrap_or(0);
                rows += u64::from(r.u32().unwrap_or(0));
            }
            rows
        };

        if full_baseline {
            for &slot in &schema.saved {
                let col = &columns[slot];
                let col_id = col.kind().id();
                for page in 0..col.pages() {
                    scratch.clear();
                    if col.encode_span(page, &mut scratch, at) {
                        let raw = scratch.as_bytes().to_vec();
                        rows_encoded += encode_page_runs(&raw);
                        spans_encoded += 1;
                        dirty_columns.push((col_id, page, Some(raw)));
                    }
                }
            }
            let (gen_pages, alive_pages) = world.store.allocator_pages();
            for page in 0..gen_pages {
                scratch.clear();
                if world.store.encode_generations_span(page, &mut scratch, at) {
                    let raw = scratch.as_bytes().to_vec();
                    spans_encoded += 1;
                    dirty_generations.push((page, Some(raw)));
                }
            }
            for page in 0..alive_pages {
                scratch.clear();
                if world.store.encode_alive_span(page, &mut scratch, at) {
                    let raw = scratch.as_bytes().to_vec();
                    spans_encoded += 1;
                    dirty_alive.push((page, Some(raw)));
                }
            }
        } else {
            let since = self.baseline_revision.unwrap();
            let dirty = world.store.dirty_saved_pages(&schema.saved, since);
            for (slot, pages) in dirty.columns {
                let col = &columns[slot];
                let col_id = col.kind().id();
                for page in pages {
                    scratch.clear();
                    if col.encode_span(page, &mut scratch, at) {
                        let raw = scratch.as_bytes().to_vec();
                        rows_encoded += encode_page_runs(&raw);
                        spans_encoded += 1;
                        dirty_columns.push((col_id, page, Some(raw)));
                    } else {
                        dirty_columns.push((col_id, page, None));
                    }
                }
            }
            for page in dirty.generations {
                scratch.clear();
                if world.store.encode_generations_span(page, &mut scratch, at) {
                    spans_encoded += 1;
                    dirty_generations.push((page, Some(scratch.as_bytes().to_vec())));
                } else {
                    dirty_generations.push((page, None));
                }
            }
            for page in dirty.alive {
                scratch.clear();
                if world.store.encode_alive_span(page, &mut scratch, at) {
                    spans_encoded += 1;
                    dirty_alive.push((page, Some(scratch.as_bytes().to_vec())));
                } else {
                    dirty_alive.push((page, None));
                }
            }
        }

        let mut resource_updates = Vec::with_capacity(schema.resources.len());
        for &slot in &schema.resources_by_id {
            let res_id = schema.resources[slot].id;
            if schema.content.contains(&slot) && !world.resources.bytes_in_save() {
                let content = schema.registration.content_ops();
                let digest = (content.digest)(&world.resources, slot);
                resource_updates.push((res_id, ResourceUpdate::Content(digest)));
            } else {
                let shape = (schema.resources[slot].shape)();
                let changed = full_baseline
                    || self
                        .baseline_revision
                        .is_none_or(|since| world.resources.marked(slot, since));
                if !changed {
                    resource_updates.push((res_id, ResourceUpdate::Unchanged(shape)));
                } else if !world.resources.is_present(slot) {
                    resource_updates.push((res_id, ResourceUpdate::Absent(shape)));
                } else {
                    scratch.clear();
                    world.resources.encode(slot, &mut scratch);
                    spans_encoded += 1;
                    resource_updates.push((
                        res_id,
                        ResourceUpdate::Present(shape, scratch.as_bytes().to_vec()),
                    ));
                }
            }
        }

        let mut w_args = Writer::new();
        (sim.calls.encode_args)(&*sim.args, &mut w_args);
        let has_content_args = !schema.content.is_empty();
        let content_args = if has_content_args {
            let mut w_ca = Writer::new();
            (sim.calls.encode_args)(&*sim.content_args, &mut w_ca);
            w_ca.into_bytes()
        } else {
            Vec::new()
        };

        let mut w_input = Writer::new();
        sim.pending()
            .write(&sim.input.moves, &sim.input.anchors, &mut w_input);
        let outbox = world.outbox.borrow();
        let mut w_msg = Writer::new();
        outbox.messages.encode(&mut w_msg);
        let mut w_cues = Writer::new();
        outbox.cues.encode(&mut w_cues);
        let outbox_digest = outbox.digest;
        drop(outbox);

        let mut capabilities = Vec::new();
        for &slot in &schema.capabilities_by_name {
            let cap = &world.capabilities[slot];
            let mut cb = Writer::new();
            cap.save(&mut cb);
            if !cb.as_bytes().is_empty() {
                capabilities.push((cap.name().to_owned(), cb.into_bytes()));
            }
        }

        let baseline_root = if full_baseline {
            None
        } else {
            self.current_root
                .as_ref()
                .map(|r| (r.generation, r.attempt))
        };

        AutosaveDelta {
            captured_revision,
            history_token: self.history_token,
            baseline_root,
            full_baseline,
            identity: sim.identity,
            hz: schema.registration.hz,
            args_shape: (sim.calls.args_shape)(),
            tick: world.tick,
            seed: world.seed,
            page_rows,
            allocator_len: world.store.allocator_len(),
            world_hash: sim.hash(),
            column_defs,
            dirty_columns,
            dirty_generations,
            dirty_alive,
            resource_updates,
            args: w_args.into_bytes(),
            has_content_args,
            content_args,
            input: w_input.into_bytes(),
            messages: w_msg.into_bytes(),
            cues: w_cues.into_bytes(),
            outbox_digest,
            capabilities,
            rows_encoded,
            spans_encoded,
        }
    }

    /// Commits a captured [`AutosaveDelta`] in at most two `Store::put` calls
    /// (1 delta blob + 1 alternating root), compacting sparse older delta blobs
    /// and reclaiming unreferenced blobs best-effort after commit (LLP 1183.019 A2).
    pub fn commit<S: DurableStore>(
        &mut self,
        store: &mut S,
        delta: AutosaveDelta,
    ) -> Result<AutosaveStats, AutosaveError> {
        if delta.history_token != self.history_token {
            return Err(AutosaveError::StaleHistory);
        }
        if self.uncertain {
            self.recover_from_store(store)?;
            // If recovery revealed a newer/different root than our local baseline,
            // only a full baseline capture can safely replace it.
            let current_id = self
                .current_root
                .as_ref()
                .map(|r| (r.generation, r.attempt));
            if !delta.full_baseline && current_id != delta.baseline_root {
                self.baseline_revision = None;
                return Err(AutosaveError::StaleHistory);
            }
        }
        if !delta.full_baseline {
            let current_id = self
                .current_root
                .as_ref()
                .map(|r| (r.generation, r.attempt));
            if current_id.is_none() || current_id != delta.baseline_root {
                return Err(AutosaveError::StaleHistory);
            }
        }

        let attempt = self.next_attempt;
        self.next_attempt = self.next_attempt.saturating_add(1);
        let generation = self
            .current_root
            .as_ref()
            .map_or(1, |r| r.generation.saturating_add(1));

        let mut delta_writer = DeltaWriter::new(attempt);
        let page_rows = delta.page_rows;

        // Start from previous spans unless this is a full baseline capture.
        let (mut generations, mut alive, columns, prev_resources) = if !delta.full_baseline {
            if let Some(prev) = &self.current_root {
                (
                    prev.generations.clone(),
                    prev.alive.clone(),
                    prev.columns.clone(),
                    Some(&prev.resources),
                )
            } else {
                (Vec::new(), Vec::new(), Vec::new(), None)
            }
        } else {
            (Vec::new(), Vec::new(), Vec::new(), None)
        };

        // Ensure column index entries match `delta.column_defs` in id order.
        let mut next_columns: Vec<ColumnIndex> = delta
            .column_defs
            .iter()
            .map(|(id, shape)| {
                let existing = columns
                    .iter()
                    .find(|c| c.id == *id)
                    .map(|c| c.spans.clone())
                    .unwrap_or_default();
                ColumnIndex {
                    id: *id,
                    shape: shape.clone(),
                    spans: existing,
                }
            })
            .collect();

        let apply_span_update = |spans: &mut Vec<SpanRef>,
                                 page: usize,
                                 opt_raw: &Option<Vec<u8>>,
                                 writer: &mut DeltaWriter| {
            let first = (page as u32).saturating_mul(page_rows);
            let end = first.saturating_add(page_rows);
            spans.retain(|s| !s.intersects(first, end));
            if let Some(raw) = opt_raw {
                let (offset, len, span_hash) = writer.push_span(raw);
                spans.push(SpanRef {
                    first_entity: first,
                    count: page_rows,
                    blob_attempt: writer.attempt,
                    offset,
                    len,
                    span_hash,
                });
            }
            spans.sort_by_key(|s| s.first_entity);
        };

        for (col_id, page, opt_raw) in &delta.dirty_columns {
            if let Some(col) = next_columns.iter_mut().find(|c| c.id == *col_id) {
                apply_span_update(&mut col.spans, *page, opt_raw, &mut delta_writer);
            }
        }
        for (page, opt_raw) in &delta.dirty_generations {
            apply_span_update(&mut generations, *page, opt_raw, &mut delta_writer);
        }
        for (page, opt_raw) in &delta.dirty_alive {
            apply_span_update(&mut alive, *page, opt_raw, &mut delta_writer);
        }

        let mut resources = Vec::with_capacity(delta.resource_updates.len());
        for (id, upd) in &delta.resource_updates {
            let kind = match upd {
                ResourceUpdate::Content(digest) => ResourceRef::Content { digest: *digest },
                ResourceUpdate::Absent(shape) => ResourceRef::Absent {
                    shape: shape.clone(),
                },
                ResourceUpdate::Present(shape, raw) => {
                    let (offset, len, span_hash) = delta_writer.push_span(raw);
                    ResourceRef::Present {
                        shape: shape.clone(),
                        blob_attempt: attempt,
                        offset,
                        len,
                        span_hash,
                    }
                }
                ResourceUpdate::Unchanged(shape) => prev_resources
                    .and_then(|list| list.iter().find(|r| r.id == *id))
                    .map(|r| r.kind.clone())
                    .unwrap_or_else(|| ResourceRef::Absent {
                        shape: shape.clone(),
                    }),
            };
            resources.push(ResourceIndex { id: *id, kind });
        }

        let mut next_root = RootImage {
            generation,
            attempt,
            identity: delta.identity,
            hz: delta.hz,
            args_shape: delta.args_shape,
            tick: delta.tick,
            seed: delta.seed,
            page_rows,
            allocator_len: delta.allocator_len,
            world_hash: delta.world_hash,
            generations,
            alive,
            columns: next_columns,
            resources,
            args: delta.args,
            has_content_args: delta.has_content_args,
            content_args: delta.content_args,
            input: delta.input,
            messages: delta.messages,
            cues: delta.cues,
            outbox_digest: delta.outbox_digest,
            capabilities: delta.capabilities,
        };

        // Compact sparse older delta blobs (< 25% live ratio or > MAX_LIVE_BLOBS).
        let compacted_spans =
            self.compact_sparse_blobs(store, &mut next_root, &mut delta_writer, attempt)?;

        let delta_bytes = delta_writer.finish();
        let delta_len = delta_bytes.len();
        let mut puts = 0u32;

        // Only write a delta blob if `next_root` actually references `attempt`!
        let needs_delta = next_root.referenced_attempts().contains(&attempt);
        if needs_delta {
            if let Err(err) = store.put(&delta_name(&self.prefix, attempt), &delta_bytes) {
                self.uncertain = true;
                return Err(err.into());
            }
            puts += 1;
        }

        let next_slot = 1 - self.active_slot;
        let root_bytes = next_root.encode_blob();
        let root_len = root_bytes.len();
        if let Err(err) = store.put(&root_name(&self.prefix, next_slot), &root_bytes) {
            self.uncertain = true;
            return Err(err.into());
        }
        puts += 1;

        // Commit point succeeded! Advance baseline strictly to `captured_revision`.
        self.prev_root = self.current_root.take();
        self.current_root = Some(next_root);
        self.active_slot = next_slot;
        self.baseline_revision = Some(delta.captured_revision);

        // Best-effort reclaim of unreferenced delta blobs in our prefix.
        let reclaimed_blobs = self.reclaim_unreferenced(store);

        Ok(AutosaveStats {
            generation,
            attempt,
            spans_encoded: delta.spans_encoded,
            rows_encoded: delta.rows_encoded,
            compacted_spans,
            delta_bytes: if needs_delta { delta_len } else { 0 },
            root_bytes: root_len,
            puts,
            reclaimed_blobs,
        })
    }

    fn compact_sparse_blobs<S: DurableStore>(
        &self,
        store: &S,
        next_root: &mut RootImage,
        writer: &mut DeltaWriter,
        current_attempt: u64,
    ) -> Result<u64, AutosaveError> {
        let live_by_attempt = next_root.live_bytes_by_attempt();
        let mut candidates: Vec<(u64, u64, Vec<u8>)> = Vec::new();
        let mut older_blobs = 0usize;
        for (&attempt, &live_bytes) in &live_by_attempt {
            if attempt == current_attempt {
                continue;
            }
            older_blobs += 1;
            let Some(blob) = store.get(&delta_name(&self.prefix, attempt))? else {
                return Err(AutosaveError::Corrupt(
                    "referenced delta blob missing during compaction",
                ));
            };
            let total = blob.len().saturating_sub(16).max(1) as u64;
            if live_bytes.saturating_mul(4) < total {
                candidates.push((attempt, live_bytes, blob));
            }
        }
        // If total live older blobs still exceed MAX_LIVE_BLOBS, also compact the smallest ones.
        if older_blobs.saturating_sub(candidates.len()) >= MAX_LIVE_BLOBS {
            let mut extra: Vec<(u64, u64)> = live_by_attempt
                .iter()
                .filter(|(&a, _)| a != current_attempt && !candidates.iter().any(|c| c.0 == a))
                .map(|(&a, &b)| (a, b))
                .collect();
            extra.sort_by_key(|&(_, live)| live);
            let need = older_blobs - candidates.len() - MAX_LIVE_BLOBS + 1;
            for (attempt, live) in extra.into_iter().take(need) {
                let Some(blob) = store.get(&delta_name(&self.prefix, attempt))? else {
                    return Err(AutosaveError::Corrupt(
                        "referenced delta blob missing during compaction",
                    ));
                };
                candidates.push((attempt, live, blob));
            }
        }
        if candidates.is_empty() {
            return Ok(0);
        }
        let compact_map: BTreeMap<u64, Vec<u8>> =
            candidates.into_iter().map(|(a, _, b)| (a, b)).collect();
        let mut compacted = 0u64;
        let mut rewrite_span = |s: &mut SpanRef| -> Result<(), AutosaveError> {
            if let Some(blob) = compact_map.get(&s.blob_attempt) {
                let raw = read_span_from_delta(blob, s.offset, s.len, s.span_hash)?;
                let (offset, len, span_hash) = writer.push_span(&raw);
                s.blob_attempt = current_attempt;
                s.offset = offset;
                s.len = len;
                s.span_hash = span_hash;
                compacted += 1;
            }
            Ok(())
        };
        for s in &mut next_root.generations {
            rewrite_span(s)?;
        }
        for s in &mut next_root.alive {
            rewrite_span(s)?;
        }
        for col in &mut next_root.columns {
            for s in &mut col.spans {
                rewrite_span(s)?;
            }
        }
        for res in &mut next_root.resources {
            if let ResourceRef::Present {
                blob_attempt,
                offset,
                len,
                span_hash,
                ..
            } = &mut res.kind
            {
                if let Some(blob) = compact_map.get(blob_attempt) {
                    let raw = read_span_from_delta(blob, *offset, *len, *span_hash)?;
                    let (new_off, new_len, new_hash) = writer.push_span(&raw);
                    *blob_attempt = current_attempt;
                    *offset = new_off;
                    *len = new_len;
                    *span_hash = new_hash;
                    compacted += 1;
                }
            }
        }
        Ok(compacted)
    }

    fn reclaim_unreferenced<S: DurableStore>(&mut self, store: &mut S) -> usize {
        let mut keep = BTreeSet::new();
        if let Some(root) = &self.current_root {
            keep.extend(root.referenced_attempts());
        }
        if let Some(prev) = &self.prev_root {
            keep.extend(prev.referenced_attempts());
        }
        let Ok(names) = store.names() else {
            self.reclaim_owed = true;
            return 0;
        };
        let mut reclaimed = 0usize;
        let mut had_error = false;
        for name in names {
            if let Some(attempt) = parse_delta_attempt(&self.prefix, &name) {
                if !keep.contains(&attempt) {
                    match store.drop(&name) {
                        Ok(()) => reclaimed += 1,
                        Err(_) => had_error = true,
                    }
                }
            }
        }
        self.reclaim_owed = had_error;
        reclaimed
    }
}
