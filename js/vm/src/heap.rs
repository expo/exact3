#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
use super::{HandleKind as K, JsValue as V};
pub(crate) use crate::heap_types::*;
use crate::{
    arena::{self, ChunkArena, RawBlock},
    wire::{invalid, Checked},
};
use exact_js_vm_api::Refusal;
use std::{cell::Cell, collections::BTreeMap, ptr, rc::Rc, sync::Arc};

pub(crate) struct Heap {
    pub budget: Rc<Budget>,
    pub(super) buffer_epoch: u64,
    pub(super) bounds: BTreeMap<u32, crate::BufferBounds>,
    /// One-load flat handle table: `ptrs[id]` points directly to 8-byte-aligned
    /// record bytes (or NULL when vacant).
    pub(crate) ptrs: Vec<*mut u8>,
    /// Compact 8-byte metadata table indexed by handle id.
    pub(crate) entries: Vec<Entry>,
    /// Chunked bump arena for small word records (<= 4 KiB).
    pub(crate) word_arena: ChunkArena,
    /// Chunked bump arena for small byte records (<= 4 KiB).
    pub(crate) byte_arena: ChunkArena,
    /// Sparse owners for external (> 4 KiB, ArrayBuffer, PlanText) handles.
    pub(crate) external: BTreeMap<u32, External>,
    /// Logical page/slot coordinates for Schedule 10 accounting & v2-21 images.
    pub(crate) page_slots: Vec<PageSlot>,
    pub free_ids: [Vec<u32>; 15],
    pub free_handle_classes: u16,
    pub live: [usize; 15],
    pub total_live: usize,
    pub pages: Vec<Option<Page>>,
    pub free_pages: usize,
    pub free: [Vec<(u32, u16)>; 14],
    pub open: [Option<u32>; 14],
    pub committed: usize,
    /// Running exact `Heap::charge()` kept in sync across allocations and sweeps.
    pub(crate) cached_charge: usize,
    /// Bitmask of size classes `0..14` with an available free slot or open page.
    pub(crate) room_mask: u16,
    /// Precomputed handle-slot delta for a fresh allocation (`SLOT`, `SLOT-VACANT_SLOT`, or `0`).
    pub(crate) handle_add: usize,
    /// Highest `live[c]` already covered by `free_ids[c]` and `free[c]` capacities.
    pub(crate) sweep_reserved: [usize; 15],
    /// Opt-in H1 arena mode (no logical 16 KiB pages, 8B/word + 8B/handle charge, v22 image).
    pub(crate) arena_mode: bool,
    /// Opt-in chunk-window batched budget check on top of `arena_mode`.
    pub(crate) batch_charge: bool,
    /// From fuel schedule 6 a sweep releases the vacant slots after the
    /// last occupied one, and the collector pays for the range it scans.
    /// Every schedule charges each slot the table retains.
    pub releases_slots: bool,
    #[cfg(test)]
    pub words_published: usize,
    /// Records put and their payload bytes, by handle kind; development only.
    #[cfg(debug_assertions)]
    pub allocations: Vec<(u64, u64)>,
    /// Handle-table and page-table lookups; development only.
    #[cfg(debug_assertions)]
    pub lookups: [Cell<u64>; 2],
    /// Development only: seeded running-charge drift for the H1 differential.
    #[cfg(debug_assertions)]
    pub(crate) seed_charge_drift: bool,
    /// Development only: seeded shared mutable snapshot alias log for the H1 differential.
    #[cfg(debug_assertions)]
    pub(crate) seed_alias_log: Option<Rc<std::cell::RefCell<Vec<(u32, K, usize, V)>>>>,
}

impl Clone for Heap {
    /// Deep-copies all live arena records and non-host-backed large records into
    /// fresh independent arenas/blocks so live writes need zero COW checks, while
    /// keeping `host_backing` buffers and `PlanText` shared.
    fn clone(&self) -> Self {
        let mut word_arena = ChunkArena::new_clamped(self.batch_charge);
        let mut byte_arena = ChunkArena::new();
        let mut ptrs = vec![ptr::null_mut(); self.ptrs.len()];
        let mut external = BTreeMap::new();
        for (id, (&src_ptr, &entry)) in self.ptrs.iter().zip(&self.entries).enumerate() {
            if !entry.occupied() {
                continue;
            }
            let len = entry.len as usize;
            match entry.storage() {
                STORAGE_WORD => {
                    let alloc_bytes = if entry.has_grow_cap() {
                        CLASSES[entry.cap_class()]
                    } else {
                        len
                    };
                    let dst = word_arena.alloc(alloc_bytes);
                    // Relies on occupied `src_ptr` having `len` initialized bytes and `dst` having `alloc_bytes >= len` in the fresh arena.
                    unsafe { arena::copy_bytes(src_ptr, dst, len) };
                    ptrs[id] = dst;
                }
                STORAGE_BYTE => {
                    let dst = byte_arena.alloc(len);
                    // Relies on occupied `src_ptr` having `len` initialized bytes and `dst` having `>= len` bytes in the fresh arena.
                    unsafe { arena::copy_bytes(src_ptr, dst, len) };
                    ptrs[id] = dst;
                }
                STORAGE_RAW | STORAGE_SHARED => {
                    let id32 = id as u32;
                    let ext = match self.external.get(&id32).expect("external owner") {
                        External::Raw(raw) => External::Raw(raw.clone_prefix(len)),
                        External::Shared(arc) => {
                            if !entry.host_backing() && !arc.is_empty() {
                                External::Shared(Arc::from(&arc[..]))
                            } else {
                                External::Shared(arc.clone())
                            }
                        }
                        External::PlanText(s) => External::PlanText(s.clone()),
                    };
                    ptrs[id] = ext.data_ptr();
                    external.insert(id32, ext);
                }
                _ => unreachable!(),
            }
        }
        Self {
            budget: self.budget.clone(),
            buffer_epoch: self.buffer_epoch,
            bounds: self.bounds.clone(),
            ptrs,
            entries: self.entries.clone(),
            word_arena,
            byte_arena,
            external,
            page_slots: self.page_slots.clone(),
            free_ids: self.free_ids.clone(),
            free_handle_classes: self.free_handle_classes,
            live: self.live,
            total_live: self.total_live,
            pages: self.pages.clone(),
            free_pages: self.free_pages,
            free: self.free.clone(),
            open: self.open,
            committed: self.committed,
            cached_charge: self.cached_charge,
            room_mask: self.room_mask,
            handle_add: self.handle_add,
            sweep_reserved: [0; 15],
            arena_mode: self.arena_mode,
            batch_charge: self.batch_charge,
            releases_slots: self.releases_slots,
            #[cfg(test)]
            words_published: self.words_published,
            #[cfg(debug_assertions)]
            allocations: self.allocations.clone(),
            #[cfg(debug_assertions)]
            lookups: self.lookups.clone(),
            #[cfg(debug_assertions)]
            seed_charge_drift: self.seed_charge_drift,
            #[cfg(debug_assertions)]
            seed_alias_log: self.seed_alias_log.clone(),
        }
    }
}

pub(crate) enum Payload<'a> {
    Bytes(&'a [u8]),
    PlanText(exact_plan::Str),
    Words(&'a [V]),
    SpareWords(&'a [V], usize),
    Buffer(Arc<[u8]>),
}
impl Payload<'_> {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Bytes(b) => b.len(),
            Self::PlanText(s) => s.len(),
            Self::Words(w) => w.len().saturating_mul(8),
            Self::SpareWords(_, capacity) => capacity + SPARE_HEADER,
            Self::Buffer(b) => b.len(),
        }
    }
    pub(crate) fn payload_bytes_len(&self) -> usize {
        match self {
            Self::Bytes(b) => b.len(),
            Self::PlanText(s) => s.len(),
            Self::Words(w) | Self::SpareWords(w, _) => w.len().saturating_mul(8),
            Self::Buffer(b) => b.len(),
        }
    }
    #[inline(always)]
    pub(crate) fn is_words(&self) -> bool {
        matches!(self, Self::Words(_) | Self::SpareWords(..))
    }
    #[inline(always)]
    pub(crate) unsafe fn write_to_ptr(&self, dst: *mut u8) {
        match self {
            Self::Words(words) | Self::SpareWords(words, _) => {
                // Relies on caller providing 8-byte-aligned `dst` with room for `words.len() * 8` bytes.
                unsafe { arena::write_words(dst, words) };
            }
            Self::Bytes(bytes) => {
                // Relies on caller providing `dst` with room for `bytes.len()` bytes disjoint from `bytes`.
                unsafe { arena::copy_bytes(bytes.as_ptr(), dst, bytes.len()) };
            }
            Self::PlanText(_) => unreachable!("shared text is external"),
            Self::Buffer(bytes) => {
                // Relies on caller providing `dst` with room for `bytes.len()` bytes disjoint from `bytes`.
                unsafe { arena::copy_bytes(bytes.as_ptr(), dst, bytes.len()) };
            }
        }
    }
}

impl Heap {
    pub fn new(limit: usize) -> Self {
        Self {
            budget: Rc::new(Budget {
                used: Cell::new(0),
                limit,
            }),
            buffer_epoch: 0,
            bounds: Default::default(),
            ptrs: Vec::new(),
            entries: Vec::new(),
            word_arena: ChunkArena::new(),
            byte_arena: ChunkArena::new(),
            external: BTreeMap::new(),
            page_slots: Vec::new(),
            free_ids: Default::default(),
            free_handle_classes: 0,
            live: [0; 15],
            total_live: 0,
            pages: Vec::new(),
            free_pages: 0,
            free: Default::default(),
            open: [None; 14],
            committed: 0,
            cached_charge: 0,
            room_mask: 0,
            handle_add: SLOT,
            sweep_reserved: [0; 15],
            arena_mode: false,
            batch_charge: false,
            releases_slots: true,
            #[cfg(test)]
            words_published: 0,
            #[cfg(debug_assertions)]
            allocations: vec![(0, 0); 64],
            #[cfg(debug_assertions)]
            lookups: Default::default(),
            #[cfg(debug_assertions)]
            seed_charge_drift: false,
            #[cfg(debug_assertions)]
            seed_alias_log: None,
        }
    }

    #[inline(always)]
    pub(crate) fn set_side(&mut self, id: u32, bit: u8) {
        if let Some(e) = self.entries.get_mut(id as usize).filter(|e| e.occupied()) {
            e.side_tables |= bit & SIDE_MASK;
        }
    }
    #[inline(always)]
    pub(crate) fn clear_side(&mut self, id: u32, bit: u8) {
        if let Some(e) = self.entries.get_mut(id as usize).filter(|e| e.occupied()) {
            e.side_tables &= !(bit & SIDE_MASK);
        }
    }
    #[inline(always)]
    pub(crate) fn has_side(&self, id: u32, bit: u8) -> bool {
        self.entries
            .get(id as usize)
            .is_some_and(|e| e.occupied() && e.side_tables & bit != 0)
    }

    /// Reserves one copy of each logical page and large block and the tables a
    /// snapshot or fork holds.
    pub fn reserve_holder(&self, tables: usize) -> Checked<Holder> {
        let base_small = if self.arena_mode {
            self.word_arena
                .used()
                .saturating_add(self.byte_arena.used())
        } else {
            self.pages.iter().flatten().count().saturating_mul(PAGE)
        };
        let bytes =
            self.external
                .iter()
                .fold(base_small.saturating_add(tables), |total, (&id, ext)| {
                    let entry = self.entries[id as usize];
                    match ext {
                        External::Raw(raw) => {
                            let physical =
                                raw.cap() + if entry.is_spare() { SPARE_HEADER } else { 0 };
                            total.saturating_add(physical)
                        }
                        External::Shared(block) => total.saturating_add(block.len()),
                        External::PlanText(_) => total,
                    }
                });
        let budget = &self.budget;
        let used = budget.used.get();
        if bytes > budget.limit - used {
            return Err(Refusal::new("SnapshotBudget", "release a snapshot or fork"));
        }
        budget.used.set(used + bytes);
        Ok(Holder {
            budget: budget.clone(),
            bytes,
        })
    }

    /// No-op: `Heap::clone` already gives every snapshot and fork its own
    /// independent arenas and mutable large blocks at admission.
    pub(crate) fn unshare_mutable(&mut self) {}

    #[inline(always)]
    pub fn slot_charge(&self) -> usize {
        let len = self.entries.len();
        if self.releases_slots {
            debug_assert_eq!(self.total_live, self.live.iter().sum::<usize>());
            let live = self.total_live;
            live.saturating_mul(SLOT)
                .saturating_add(len.saturating_sub(live).saturating_mul(VACANT_SLOT))
        } else {
            len.saturating_mul(SLOT)
        }
    }

    pub fn vacant_charge(&self) -> usize {
        if self.releases_slots {
            debug_assert_eq!(self.total_live, self.live.iter().sum::<usize>());
            self.entries.len().saturating_sub(self.total_live) * VACANT_SLOT
        } else {
            0
        }
    }

    pub(crate) fn release_vacant(&mut self, len: usize) {
        if self.releases_slots {
            if len < self.entries.len() {
                self.entries.truncate(len);
                self.ptrs.truncate(len);
                self.page_slots.truncate(len);
                for (class, ids) in self.free_ids.iter_mut().enumerate() {
                    ids.retain(|&id| (id as usize) < len);
                    if ids.is_empty() {
                        self.free_handle_classes &= !(1 << class);
                    }
                }
            }
            if self.entries.capacity() > self.entries.len() + 128 {
                self.entries.shrink_to_fit();
                self.ptrs.shrink_to_fit();
                self.page_slots.shrink_to_fit();
            }
        }
        for (class, ids) in self.free_ids.iter_mut().enumerate() {
            let needed = ids.len() + self.live[class];
            if ids.capacity() > needed + 128 {
                ids.shrink_to(needed);
            }
        }
        for (class, slots) in self.free.iter_mut().enumerate() {
            let needed = slots.len() + self.live[class];
            if slots.capacity() > needed + 128 {
                slots.shrink_to(needed);
            }
        }
        self.sweep_reserved = [0; 15];
        self.sync_cached();
    }

    #[inline(always)]
    pub(crate) fn compute_handle_add(&self) -> usize {
        if self.free_handle_classes == 0 {
            SLOT
        } else if self.releases_slots {
            SLOT - VACANT_SLOT
        } else {
            0
        }
    }

    #[inline(always)]
    pub(crate) fn compute_room_mask(&self) -> u16 {
        let mut mask = 0u16;
        for c in 0..CLASSES.len() {
            if !self.free[c].is_empty() || self.open[c].is_some() {
                mask |= 1 << c;
            }
        }
        mask
    }

    #[inline(always)]
    pub(crate) fn compute_charge(&self) -> usize {
        self.committed
            .saturating_add(self.slot_charge())
            .saturating_add(self.pages.len().saturating_mul(320))
            .saturating_add(self.bounds.len().saturating_mul(32))
    }

    pub(crate) fn sync_cached(&mut self) {
        if self.arena_mode {
            self.cached_charge = self.compute_arena_charge();
            self.room_mask = 0;
            self.handle_add = 8;
        } else {
            self.cached_charge = self.compute_charge();
            self.room_mask = self.compute_room_mask();
            self.handle_add = self.compute_handle_add();
        }
    }

    pub(crate) fn set_releases_slots(&mut self, on: bool) {
        self.releases_slots = on;
        self.sync_cached();
    }

    pub(crate) fn insert_bounds(&mut self, id: u32, bounds: crate::BufferBounds) {
        if self.bounds.insert(id, bounds).is_none() && !self.arena_mode {
            self.cached_charge = self.cached_charge.saturating_add(32);
        }
    }

    #[inline(always)]
    pub fn charge(&self) -> usize {
        if self.arena_mode {
            return self.compute_arena_charge();
        }
        #[cfg(debug_assertions)]
        if !self.seed_charge_drift {
            debug_assert_eq!(self.cached_charge, self.compute_charge());
            debug_assert_eq!(self.room_mask, self.compute_room_mask());
            debug_assert_eq!(self.handle_add, self.compute_handle_add());
        }
        self.cached_charge
    }

    #[inline(always)]
    pub fn get(&self, v: V) -> Run<&Entry> {
        let (k, id) = v.reference().ok_or_else(type_error)?;
        self.entry_for(id, k).ok_or_else(type_error)
    }

    #[inline(always)]
    pub(super) fn entry_for(&self, id: u32, kind: K) -> Option<&Entry> {
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        self.entries
            .get(id as usize)
            .filter(|e| e.occupied() && e.kind == kind)
    }

    #[inline(always)]
    pub(crate) fn entry_mut(&mut self, v: V) -> Run<&mut Entry> {
        let (kind, id) = v.reference().ok_or_else(type_error)?;
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        self.entries
            .get_mut(id as usize)
            .filter(|e| e.occupied() && e.kind == kind)
            .ok_or_else(type_error)
    }

    #[inline(always)]
    pub(crate) fn slice_by_id(&self, id: u32) -> &[u8] {
        let idx = id as usize;
        let ptr = self.ptrs[idx];
        let len = self.entries[idx].len as usize;
        debug_assert!(!ptr.is_null() && self.entries[idx].occupied());
        // Relies on occupied handle `id` keeping a valid `ptr` to `len` initialized bytes for `&self`.
        unsafe { arena::bytes_slice(ptr, len) }
    }

    #[inline(always)]
    pub fn bytes(&self, v: V) -> Run<&[u8]> {
        let (k, id) = v.reference().ok_or_else(type_error)?;
        let entry = self.entry_for(id, k).ok_or_else(type_error)?;
        let ptr = self.ptrs[id as usize];
        // Relies on `entry_for` verifying `id` is occupied with `ptr` valid for `entry.len` initialized bytes.
        Ok(unsafe { arena::bytes_slice(ptr, entry.len as usize) })
    }

    /// The bytes of a record of `kind`, with one handle lookup and zero page lookups.
    #[inline(always)]
    pub fn record_bytes(&self, v: V, kind: K) -> Run<&[u8]> {
        let id = v.handle_id(kind).ok_or_else(type_error)?;
        let entry = self.entry_for(id, kind).ok_or_else(type_error)?;
        let ptr = self.ptrs[id as usize];
        // Relies on `entry_for` verifying `id` is occupied with `ptr` valid for `entry.len` initialized bytes.
        Ok(unsafe { arena::bytes_slice(ptr, entry.len as usize) })
    }

    /// The first word of a record of `kind`, with one handle lookup.
    #[inline(always)]
    pub fn first_word(&self, v: V, kind: K) -> Run<V> {
        self.word_at_kind(v, kind, 0)
    }

    /// Word `idx` of a record of `kind` via one handle-table dereference.
    #[inline(always)]
    pub fn word_at_kind(&self, v: V, kind: K, idx: usize) -> Run<V> {
        let id = v.handle_id(kind).ok_or_else(type_error)?;
        let entry = self.entry_for(id, kind).ok_or_else(type_error)?;
        let end = idx
            .checked_add(1)
            .and_then(|n| n.checked_mul(8))
            .ok_or_else(type_error)?;
        if end > entry.len as usize {
            return Err(type_error());
        }
        let ptr = self.ptrs[id as usize];
        if (ptr as usize).is_multiple_of(8) {
            // Relies on `end <= entry.len` and 8-byte alignment of `ptr` for an initialized 64-bit word at `idx`.
            Ok(unsafe { arena::read_word(ptr, idx) })
        } else {
            // Relies on `entry_for` verifying `ptr` holds `entry.len` initialized bytes for `&self`.
            let bytes = unsafe { arena::bytes_slice(ptr, entry.len as usize) };
            word_at(bytes, idx)
        }
    }

    pub fn words(&self, v: V) -> Run<impl Iterator<Item = V> + Clone + '_> {
        Ok(self
            .bytes(v)?
            .chunks_exact(8)
            .map(|b| V::word(u64::from_le_bytes(b.try_into().unwrap()))))
    }

    pub(crate) fn shared_arc(&self, id: u32) -> Option<&Arc<[u8]>> {
        match self.external.get(&id) {
            Some(External::Shared(b)) => Some(b),
            _ => None,
        }
    }

    pub(crate) fn plan_text_str(&self, id: u32) -> Option<&exact_plan::Str> {
        match self.external.get(&id) {
            Some(External::PlanText(s)) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn external_physical_len(&self, id: u32) -> usize {
        let entry = self.entries[id as usize];
        match self.external.get(&id) {
            Some(External::Raw(raw)) => raw.cap() + if entry.is_spare() { SPARE_HEADER } else { 0 },
            Some(External::Shared(b)) => b.len(),
            Some(External::PlanText(s)) => s.len(),
            None => 0,
        }
    }

    fn same_slot(&self, old: Option<V>, class: usize) -> bool {
        old.and_then(|v| v.reference())
            .filter(|&(k, id)| self.entry_for(id, k).is_some())
            .is_some_and(|(_, id)| {
                let ps = self.page_slots[id as usize];
                ps.page != u32::MAX && ps.class as usize == class
            })
    }

    #[inline(always)]
    pub(crate) fn additional_fresh_class(&self, c: usize) -> usize {
        if self.room_mask & (1 << c) != 0 {
            self.handle_add
        } else {
            self.handle_add
                .saturating_add(PAGE)
                .saturating_add(if self.free_pages == 0 { 320 } else { 0 })
        }
    }

    #[inline(always)]
    pub fn additional(&self, len: usize, external: bool, old: Option<V>) -> usize {
        if self.arena_mode {
            return self.additional_arena(len, external, old);
        }
        if old.is_none() {
            let bytes = match class(len, external) {
                Some(c) if self.room_mask & (1 << c) != 0 => 0,
                Some(_) => {
                    debug_assert_eq!(
                        self.free_pages,
                        self.pages.iter().filter(|p| p.is_none()).count()
                    );
                    PAGE + if self.free_pages == 0 { 320 } else { 0 }
                }
                None => len,
            };
            return bytes.saturating_add(self.handle_add);
        }
        let credit = if let Some(v) = old {
            v.reference()
                .filter(|&(k, id)| self.entry_for(id, k).is_some())
                .map_or(0, |(_, id)| {
                    let e = self.entries[id as usize];
                    if matches!(e.storage(), STORAGE_RAW | STORAGE_SHARED)
                        && !matches!(self.external.get(&id), Some(External::PlanText(_)))
                    {
                        self.external_physical_len(id)
                    } else {
                        0
                    }
                })
        } else {
            0
        };
        let bytes = match class(len, external) {
            Some(c) if self.room_mask & (1 << c) != 0 || self.same_slot(old, c) => 0,
            Some(_) => {
                debug_assert_eq!(
                    self.free_pages,
                    self.pages.iter().filter(|p| p.is_none()).count()
                );
                PAGE + if self.free_pages == 0 { 320 } else { 0 }
            }
            None => len,
        };
        bytes.saturating_sub(credit)
    }

    #[cold]
    #[inline(never)]
    fn open_page(&mut self, c: usize) -> Run<u32> {
        let committed = self.committed.checked_add(PAGE).ok_or_else(oom)?;
        let p = Page {
            class: c as u8,
            next: 0,
            live: 0,
        };
        let id = if self.free_pages > 0 {
            let i = self
                .pages
                .iter()
                .position(Option::is_none)
                .ok_or_else(type_error)?;
            self.pages[i] = Some(p);
            self.free_pages -= 1;
            self.cached_charge = self.cached_charge.saturating_add(PAGE);
            i
        } else {
            if self.pages.len() >= u32::MAX as usize {
                return Err(oom());
            }
            self.pages.push(Some(p));
            self.cached_charge = self.cached_charge.saturating_add(PAGE + 320);
            self.pages.len() - 1
        } as u32;
        self.open[c] = Some(id);
        self.room_mask |= 1 << c;
        self.committed = committed;
        Ok(id)
    }

    /// Allocates a logical `(page, slot)` in Schedule 10 size class `c`.
    #[inline(always)]
    fn alloc_page_slot(&mut self, c: usize) -> Run<PageSlot> {
        if let Some((id, slot)) = self.free[c].pop() {
            if self.free[c].is_empty() && self.open[c].is_none() {
                self.room_mask &= !(1 << c);
            }
            let p = self
                .pages
                .get_mut(id as usize)
                .and_then(Option::as_mut)
                .ok_or_else(type_error)?;
            p.live += 1;
            return Ok(PageSlot {
                page: id,
                slot,
                class: c as u8,
                _pad: 0,
            });
        }
        let id = match self.open[c] {
            Some(id) => id,
            None => self.open_page(c)?,
        };
        let p = self
            .pages
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .ok_or_else(type_error)?;
        let slot = p.next;
        let next = slot + 1;
        p.next = next;
        if next as usize == PAGE / CLASSES[c] {
            self.open[c] = None;
            if self.free[c].is_empty() {
                self.room_mask &= !(1 << c);
            }
        }
        p.live += 1;
        Ok(PageSlot {
            page: id,
            slot,
            class: c as u8,
            _pad: 0,
        })
    }

    #[inline(always)]
    pub(crate) fn alloc_arena_payload(
        &mut self,
        kind: K,
        payload: &Payload<'_>,
        c: usize,
    ) -> (*mut u8, u8, u8) {
        let len = payload.payload_bytes_len();
        if payload.is_words() {
            let grow = is_growable_kind(kind);
            let alloc_bytes = if grow { CLASSES[c] } else { len };
            let ptr = self.word_arena.alloc(alloc_bytes);
            // Relies on `word_arena.alloc(alloc_bytes)` returning an 8-byte-aligned block of `>= len` bytes.
            unsafe { payload.write_to_ptr(ptr) };
            (ptr, STORAGE_WORD, if grow { SIDE_GROW_CAP } else { 0 })
        } else {
            let ptr = self.byte_arena.alloc(len);
            // Relies on `byte_arena.alloc(len)` returning an 8-byte-aligned block of `>= len` bytes.
            unsafe { payload.write_to_ptr(ptr) };
            (ptr, STORAGE_BYTE, 0)
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn alloc_external(&mut self, payload: Payload<'_>) -> Run<(External, u8, usize)> {
        let committed_add = payload.len();
        let committed = self.committed.checked_add(committed_add).ok_or_else(oom)?;
        let (ext, flags, payload_len) = match payload {
            Payload::PlanText(s) => {
                let n = s.len();
                (External::PlanText(s), STORAGE_SHARED, n)
            }
            Payload::Buffer(b) => {
                let n = b.len();
                (External::Shared(b), STORAGE_SHARED, n)
            }
            Payload::Bytes(b) => {
                let n = b.len();
                (External::Shared(Arc::from(b)), STORAGE_SHARED, n)
            }
            Payload::Words(w) => {
                let n = w.len() * 8;
                let raw = RawBlock::new(n);
                // Relies on `RawBlock::new(n)` allocating an 8-byte-aligned block of `n` bytes.
                unsafe { arena::write_words(raw.as_ptr(), w) };
                (External::Raw(raw), STORAGE_RAW, n)
            }
            Payload::SpareWords(w, capacity) => {
                let n = w.len() * 8;
                let raw = RawBlock::new(capacity);
                // Relies on `RawBlock::new(capacity)` allocating `capacity >= n` 8-byte-aligned bytes.
                unsafe { arena::write_words(raw.as_ptr(), w) };
                (External::Raw(raw), STORAGE_RAW | FLAG_SPARE, n)
            }
        };
        self.committed = committed;
        self.cached_charge = self.cached_charge.saturating_add(committed_add);
        Ok((ext, flags, payload_len))
    }

    #[inline(always)]
    pub fn reserve_sweep(&mut self, c: usize) {
        if self.live[c] > self.sweep_reserved[c] {
            self.reserve_sweep_slow(c);
        }
        debug_assert!(self.free_ids[c].capacity() - self.free_ids[c].len() >= self.live[c]);
        debug_assert!(
            c >= CLASSES.len() || self.free[c].capacity() - self.free[c].len() >= self.live[c]
        );
    }

    #[cold]
    #[inline(never)]
    fn reserve_sweep_slow(&mut self, c: usize) {
        let live = self.live[c];
        let ids = &mut self.free_ids[c];
        if ids.capacity() - ids.len() < live {
            ids.reserve(live);
        }
        let mut room = ids.capacity() - ids.len();
        if c < CLASSES.len() {
            let slots = &mut self.free[c];
            if slots.capacity() - slots.len() < live {
                slots.reserve(live);
            }
            room = room.min(slots.capacity() - slots.len());
        }
        self.sweep_reserved[c] = room;
    }

    #[inline(always)]
    fn alloc_handle_slot(
        &mut self,
        ptr: *mut u8,
        entry: Entry,
        ps: PageSlot,
        c: usize,
    ) -> Run<u32> {
        if self.free_handle_classes != 0 {
            let class = if self.free_handle_classes & (1 << c) != 0 {
                c
            } else {
                self.free_handle_classes.trailing_zeros() as usize
            };
            let ids = &mut self.free_ids[class];
            let id = ids.pop().ok_or_else(type_error)?;
            self.cached_charge = self.cached_charge.saturating_add(self.handle_add);
            #[cfg(debug_assertions)]
            if self.seed_charge_drift {
                self.cached_charge = self.cached_charge.saturating_sub(8);
            }
            if ids.is_empty() {
                self.free_handle_classes &= !(1 << class);
                if self.free_handle_classes == 0 {
                    self.handle_add = SLOT;
                }
            }
            self.live[c] += 1;
            self.reserve_sweep(c);
            self.total_live += 1;
            let idx = id as usize;
            self.ptrs[idx] = ptr;
            self.entries[idx] = entry;
            self.page_slots[idx] = ps;
            Ok(id)
        } else {
            if self.entries.len() > u32::MAX as usize {
                return Err(oom());
            }
            let id = self.entries.len() as u32;
            self.cached_charge = self.cached_charge.saturating_add(SLOT);
            #[cfg(debug_assertions)]
            if self.seed_charge_drift {
                self.cached_charge = self.cached_charge.saturating_sub(8);
            }
            self.live[c] += 1;
            self.reserve_sweep(c);
            self.total_live += 1;
            self.ptrs.push(ptr);
            self.entries.push(entry);
            self.page_slots.push(ps);
            Ok(id)
        }
    }

    /// Fast fresh allocation for a small word record (`words.len() <= 512`).
    #[inline]
    pub fn put_fresh_words(&mut self, kind: K, words: &[V], c: usize) -> Run<V> {
        let len = words.len() * 8;
        debug_assert_eq!(class_of(len), Some(c));
        let elements = if kind == K::Array {
            words
                .iter()
                .copied()
                .map(crate::ElementKind::of)
                .max()
                .unwrap_or_default()
        } else {
            Default::default()
        };
        #[cfg(test)]
        {
            self.words_published += words.len();
        }
        #[cfg(debug_assertions)]
        {
            let row = &mut self.allocations[kind as usize];
            *row = (row.0 + 1, row.1 + len as u64);
        }
        let ps = self.alloc_page_slot(c)?;
        let grow = is_growable_kind(kind);
        let alloc_bytes = if grow { CLASSES[c] } else { len };
        let ptr = self.word_arena.alloc(alloc_bytes);
        // Relies on `word_arena.alloc(alloc_bytes)` returning an 8-byte-aligned block of `>= len` bytes.
        unsafe { arena::write_words(ptr, words) };
        let entry = Entry {
            len: len as u32,
            kind,
            elements,
            flags: FLAG_OCCUPIED | STORAGE_WORD,
            side_tables: (if grow { SIDE_GROW_CAP } else { 0 }) | ((c as u8) << 4),
        };
        let id = self.alloc_handle_slot(ptr, entry, ps, c)?;
        Ok(V::handle(kind, id))
    }

    /// Fast fresh allocation for a shaped object initialized with `shape` in word 0
    /// and `undefined` in words `1..nwords` (`1 <= nwords <= 512`), writing directly
    /// into the bumped word-arena block without an intermediate stack copy.
    #[inline]
    pub fn put_fresh_object_undefined(&mut self, shape: u32, nwords: usize, c: usize) -> Run<V> {
        let len = nwords * 8;
        debug_assert!(nwords >= 1 && class_of(len) == Some(c));
        #[cfg(test)]
        {
            self.words_published += nwords;
        }
        #[cfg(debug_assertions)]
        {
            let row = &mut self.allocations[K::Object as usize];
            *row = (row.0 + 1, row.1 + len as u64);
        }
        let ps = self.alloc_page_slot(c)?;
        let ptr = self.word_arena.alloc(CLASSES[c]);
        // Relies on `word_arena.alloc(CLASSES[c])` returning an 8-byte-aligned block of `>= nwords * 8` bytes.
        unsafe {
            arena::write_word(ptr, 0, V::number(shape as f64));
            for i in 1..nwords {
                arena::write_word(ptr, i, V::UNDEFINED);
            }
        }
        let entry = Entry {
            len: len as u32,
            kind: K::Object,
            elements: Default::default(),
            flags: FLAG_OCCUPIED | STORAGE_WORD,
            side_tables: SIDE_GROW_CAP | ((c as u8) << 4),
        };
        let id = self.alloc_handle_slot(ptr, entry, ps, c)?;
        Ok(V::handle(K::Object, id))
    }

    pub fn put(&mut self, kind: K, payload: Payload<'_>, old: Option<V>) -> Run<V> {
        if self.arena_mode {
            return self.put_arena(kind, payload, old);
        }
        let old_id = if let Some(v) = old {
            let (k, id) = v.reference().ok_or_else(type_error)?;
            if k != kind || self.entry_for(id, k).is_none() {
                return Err(type_error());
            }
            Some(id)
        } else {
            if self.entries.len() > u32::MAX as usize {
                return Err(oom());
            }
            None
        };
        let elements = match &payload {
            Payload::Words(w) | Payload::SpareWords(w, _) if kind == K::Array => w
                .iter()
                .copied()
                .map(crate::ElementKind::of)
                .max()
                .unwrap_or_default(),
            _ => Default::default(),
        };
        #[cfg(test)]
        if let Payload::Words(words) | Payload::SpareWords(words, _) = &payload {
            self.words_published += words.len();
        }
        #[cfg(debug_assertions)]
        {
            let row = &mut self.allocations[kind as usize];
            *row = (row.0 + 1, row.1 + payload.len() as u64);
        }

        let len = payload.len();
        let small_class = if matches!(payload, Payload::PlanText(_)) {
            None
        } else {
            class(len, matches!(payload, Payload::Buffer(_)))
        };

        if let Some(id) = old_id {
            let idx = id as usize;
            let old_entry = self.entries[idx];
            let old_ps = self.page_slots[idx];
            let side_bits = old_entry.side_tables & SIDE_MASK;
            if let Some(c) = small_class {
                let payload_len = payload.payload_bytes_len();
                let same_page_slot = old_ps.page != u32::MAX && old_ps.class as usize == c;
                if same_page_slot {
                    // Reuse logical page/slot; overwrite arena backing in place if it fits.
                    let can_overwrite_in_place = old_entry.storage() == STORAGE_WORD
                        && payload.is_words()
                        && payload_len
                            <= if old_entry.has_grow_cap() {
                                CLASSES[old_entry.cap_class()]
                            } else {
                                (old_entry.len as usize + 7) & !7
                            };
                    if can_overwrite_in_place {
                        let ptr = self.ptrs[idx];
                        // Relies on `payload_len` fitting inside the uniquely owned word-arena allocation at `ptr`.
                        unsafe { payload.write_to_ptr(ptr) };
                        let e = &mut self.entries[idx];
                        e.len = payload_len as u32;
                        e.elements = elements;
                        e.flags = FLAG_OCCUPIED | STORAGE_WORD;
                        if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
                        }
                        return Ok(V::handle(kind, id));
                    }
                    let (ptr, storage, grow_bit) = self.alloc_arena_payload(kind, &payload, c);
                    self.ptrs[idx] = ptr;
                    self.entries[idx] = Entry {
                        len: payload_len as u32,
                        kind,
                        elements,
                        flags: FLAG_OCCUPIED | storage,
                        side_tables: side_bits | grow_bit | ((c as u8) << 4),
                    };
                    if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                        self.buffer_epoch = self.buffer_epoch.saturating_add(1);
                    }
                    return Ok(V::handle(kind, id));
                }
                let new_ps = self.alloc_page_slot(c)?;
                let (ptr, storage, grow_bit) = self.alloc_arena_payload(kind, &payload, c);
                self.live[c] += 1;
                self.reserve_sweep(c);
                self.ptrs[idx] = ptr;
                self.entries[idx] = Entry {
                    len: payload_len as u32,
                    kind,
                    elements,
                    flags: FLAG_OCCUPIED | storage,
                    side_tables: side_bits | grow_bit | ((c as u8) << 4),
                };
                self.page_slots[idx] = new_ps;
                if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                    self.buffer_epoch = self.buffer_epoch.saturating_add(1);
                }
                let (old_c, _) = self.release_old(id, old_entry, old_ps, false)?;
                self.live[old_c] -= 1;
                return Ok(V::handle(kind, id));
            }
            // External replacement.
            let (ext, storage_flags, payload_len) = self.alloc_external(payload)?;
            self.live[14] += 1;
            self.reserve_sweep(14);
            let old_ext = self.external.insert(id, ext);
            self.ptrs[idx] = self.external[&id].data_ptr();
            self.entries[idx] = Entry {
                len: payload_len as u32,
                kind,
                elements,
                flags: FLAG_OCCUPIED | storage_flags,
                side_tables: side_bits | (14 << 4),
            };
            self.page_slots[idx] = PageSlot::NONE;
            if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                self.buffer_epoch = self.buffer_epoch.saturating_add(1);
            }
            let (old_c, _) = self.release_old_with_ext(old_entry, old_ps, old_ext, false)?;
            self.live[old_c] -= 1;
            return Ok(V::handle(kind, id));
        }

        // Fresh handle allocation.
        let (ptr, entry, ps, ext_opt, c) = if let Some(c) = small_class {
            let ps = self.alloc_page_slot(c)?;
            let (ptr, storage, grow_bit) = self.alloc_arena_payload(kind, &payload, c);
            let entry = Entry {
                len: payload.payload_bytes_len() as u32,
                kind,
                elements,
                flags: FLAG_OCCUPIED | storage,
                side_tables: grow_bit | ((c as u8) << 4),
            };
            (ptr, entry, ps, None, c)
        } else {
            let (ext, storage_flags, payload_len) = self.alloc_external(payload)?;
            let ptr = ext.data_ptr();
            let entry = Entry {
                len: payload_len as u32,
                kind,
                elements,
                flags: FLAG_OCCUPIED | storage_flags,
                side_tables: 14 << 4,
            };
            (ptr, entry, PageSlot::NONE, Some(ext), 14)
        };

        let id = self.alloc_handle_slot(ptr, entry, ps, c)?;
        if let Some(ext) = ext_opt {
            self.external.insert(id, ext);
        }
        Ok(V::handle(kind, id))
    }

    fn release_old(
        &mut self,
        id: u32,
        old_entry: Entry,
        old_ps: PageSlot,
        sweeping: bool,
    ) -> Run<(usize, bool)> {
        let old_ext = if !old_entry.is_small_arena() {
            self.external.remove(&id)
        } else {
            None
        };
        self.release_old_with_ext(old_entry, old_ps, old_ext, sweeping)
    }

    fn release_old_with_ext(
        &mut self,
        old_entry: Entry,
        old_ps: PageSlot,
        old_ext: Option<External>,
        sweeping: bool,
    ) -> Run<(usize, bool)> {
        if let Some(ext) = old_ext {
            match ext {
                External::PlanText(s) => {
                    let n = s.len();
                    self.committed -= n;
                    self.cached_charge = self.cached_charge.saturating_sub(n);
                    return Ok((14, false));
                }
                External::Shared(b) => {
                    let n = b.len();
                    self.committed = self.committed.checked_sub(n).ok_or_else(oom)?;
                    self.cached_charge = self.cached_charge.saturating_sub(n);
                    return Ok((14, false));
                }
                External::Raw(raw) => {
                    let physical = raw.cap()
                        + if old_entry.is_spare() {
                            SPARE_HEADER
                        } else {
                            0
                        };
                    self.committed = self.committed.checked_sub(physical).ok_or_else(oom)?;
                    self.cached_charge = self.cached_charge.saturating_sub(physical);
                    return Ok((14, false));
                }
            }
        }
        let page = old_ps.page;
        let slot = old_ps.slot;
        let p = self
            .pages
            .get_mut(page as usize)
            .and_then(Option::as_mut)
            .ok_or_else(type_error)?;
        let c = p.class as usize;
        if c >= CLASSES.len() {
            return Err(type_error());
        }
        p.live -= 1;
        if p.live == 0 {
            self.pages[page as usize] = None;
            self.free_pages += 1;
            self.committed = self.committed.checked_sub(PAGE).ok_or_else(oom)?;
            self.cached_charge = self.cached_charge.saturating_sub(PAGE);
            if !sweeping {
                self.free[c].retain(|&(id, _)| id != page);
            }
            if self.open[c] == Some(page) {
                self.open[c] = None;
            }
            if self.free[c].is_empty() && self.open[c].is_none() {
                self.room_mask &= !(1 << c);
            }
            Ok((c, true))
        } else {
            self.free[c].push((page, slot));
            self.room_mask |= 1 << c;
            self.sweep_reserved[c] = 0;
            Ok((c, false))
        }
    }

    pub fn copy_cost(&self, v: V) -> Run<u64> {
        let (k, id) = v.reference().ok_or_else(type_error)?;
        let entry = self.entry_for(id, k).ok_or_else(type_error)?;
        if entry.kind != K::ArrayBuffer || entry.detached() {
            return Err(type_error());
        }
        let Some(External::Shared(b)) = self.external.get(&id) else {
            return Err(type_error());
        };
        Ok(if entry.host_backing() {
            b.len() as u64
        } else {
            0
        })
    }

    #[cfg(test)]
    pub(super) fn capacity(&self, v: V) -> Run<usize> {
        Ok(self.len_and_capacity(v)?.1)
    }

    #[inline(always)]
    pub(super) fn len_and_capacity(&self, v: V) -> Run<(usize, usize)> {
        let (k, id) = v.reference().ok_or_else(type_error)?;
        let entry = self.entry_for(id, k).ok_or_else(type_error)?;
        let len = entry.len as usize;
        match entry.storage() {
            STORAGE_WORD => {
                if self.arena_mode && !entry.has_grow_cap() {
                    Ok((len, len))
                } else {
                    Ok((len, CLASSES[entry.cap_class()]))
                }
            }
            STORAGE_BYTE => Ok((len, CLASSES[entry.cap_class()])),
            STORAGE_RAW => {
                let Some(External::Raw(raw)) = self.external.get(&id) else {
                    return Err(type_error());
                };
                Ok((len, raw.cap()))
            }
            STORAGE_SHARED => {
                if matches!(self.external.get(&id), Some(External::PlanText(_))) {
                    return Err(type_error());
                }
                Ok((len, len))
            }
            _ => Err(type_error()),
        }
    }

    pub(super) fn extend_words(&mut self, v: V, holes: usize, tail: &[V]) -> Run<()> {
        let (kind, id) = v.reference().ok_or_else(type_error)?;
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        let idx = id as usize;
        let entry = self
            .entries
            .get_mut(idx)
            .filter(|e| e.occupied() && e.kind == kind)
            .ok_or_else(type_error)?;
        let old = entry.len as usize;
        let add = (holes + tail.len()) * 8;
        let new_len = old + add;
        let storage = entry.storage();
        if storage == STORAGE_WORD {
            let cap = CLASSES[entry.cap_class()];
            if new_len > cap {
                return Err(type_error());
            }
            let ptr = if entry.has_grow_cap() {
                self.ptrs[idx]
            } else {
                // Rare: non-growable kind extended in place; promote to full class capacity.
                let new_ptr = self.word_arena.alloc(cap);
                // Relies on `self.ptrs[idx]` having `old` initialized bytes and `new_ptr` having `cap >= new_len`.
                unsafe { arena::copy_bytes(self.ptrs[idx], new_ptr, old) };
                self.ptrs[idx] = new_ptr;
                entry.side_tables |= SIDE_GROW_CAP;
                new_ptr
            };
            // Relies on `new_len <= cap` keeping all hole and tail writes inside the uniquely owned word-arena block at `ptr`.
            unsafe {
                let mut dst = ptr.add(old);
                for _ in 0..holes {
                    arena::write_word(dst, 0, V::HOLE);
                    dst = dst.add(8);
                }
                arena::write_words(dst, tail);
            }
            entry.len = new_len as u32;
        } else if entry.is_spare() {
            let Some(External::Raw(raw)) = self.external.get(&id) else {
                return Err(type_error());
            };
            if new_len > raw.cap() {
                return Err(type_error());
            }
            let ptr = self.ptrs[idx];
            // Relies on `new_len <= raw.cap()` keeping all writes inside the uniquely owned `RawBlock` at `ptr`.
            unsafe {
                let mut dst = ptr.add(old);
                for _ in 0..holes {
                    arena::write_word(dst, 0, V::HOLE);
                    dst = dst.add(8);
                }
                arena::write_words(dst, tail);
            }
            entry.len = new_len as u32;
        } else {
            return Err(type_error());
        }
        if kind == K::Array {
            let gap = if holes > 0 {
                crate::ElementKind::Holey
            } else {
                Default::default()
            };
            let written = tail.iter().copied().map(crate::ElementKind::of).max();
            entry.elements = entry.elements.max(gap.max(written.unwrap_or_default()));
        }
        #[cfg(test)]
        {
            self.words_published += holes + tail.len();
        }
        Ok(())
    }

    #[inline]
    pub fn set_word(&mut self, v: V, offset: usize, value: V) -> Run<()> {
        let (kind, id) = v.reference().ok_or_else(type_error)?;
        let at = offset.checked_mul(8).ok_or_else(type_error)?;
        let end = at.checked_add(8).ok_or_else(type_error)?;
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        let idx = id as usize;
        let entry = self
            .entries
            .get_mut(idx)
            .filter(|e| e.occupied() && e.kind == kind)
            .ok_or_else(type_error)?;
        if end > entry.len as usize {
            return Err(type_error());
        }
        let storage = entry.storage();
        if storage != STORAGE_SHARED {
            let ptr = self.ptrs[idx];
            // Relies on `end <= entry.len` and `ptr` being an 8-byte-aligned uniquely owned arena or raw block.
            unsafe { arena::write_word(ptr, offset, value) };
        } else {
            let ext = self.external.get_mut(&id).ok_or_else(type_error)?;
            let External::Shared(b) = ext else {
                return Err(type_error());
            };
            let data = Arc::make_mut(b);
            data[at..end].copy_from_slice(&value.bits().to_le_bytes());
            self.ptrs[idx] = if data.is_empty() {
                arena::empty_ptr()
            } else {
                data.as_mut_ptr()
            };
        }
        if kind == K::Array {
            entry.elements = entry.elements.max(crate::ElementKind::of(value));
        } else if matches!(kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        }
        #[cfg(debug_assertions)]
        self.record_seed_alias(id, kind, offset, value);
        Ok(())
    }

    /// Overwrites an existing word record of identical length in place (zero COW
    /// on arena/raw blocks), returning `Ok(true)` if overwritten.
    pub fn overwrite_words(&mut self, v: V, kind: K, words: &[V]) -> Run<bool> {
        let Some(id) = v.handle_id(kind) else {
            return Ok(false);
        };
        let need = words.len().checked_mul(8).ok_or_else(type_error)?;
        let idx = id as usize;
        let Some(entry) = self
            .entries
            .get(idx)
            .filter(|e| e.occupied() && e.kind == kind && e.len as usize == need)
        else {
            return Ok(false);
        };
        if entry.storage() == STORAGE_SHARED {
            return Ok(false);
        }
        let ptr = self.ptrs[idx];
        // Relies on `entry.len == need` and `ptr` being an 8-byte-aligned uniquely owned arena/raw block.
        unsafe { arena::write_words(ptr, words) };
        Ok(true)
    }

    pub fn buffer_mut(&mut self, v: V) -> Run<&mut [u8]> {
        let id = v.handle_id(K::ArrayBuffer).ok_or_else(type_error)?;
        let idx = id as usize;
        let entry = self
            .entries
            .get_mut(idx)
            .filter(|e| e.occupied() && e.kind == K::ArrayBuffer)
            .ok_or_else(type_error)?;
        if entry.detached() {
            return Err(type_error());
        }
        let Some(External::Shared(b)) = self.external.get_mut(&id) else {
            return Err(type_error());
        };
        self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        let data = Arc::make_mut(b);
        self.ptrs[idx] = if data.is_empty() {
            arena::empty_ptr()
        } else {
            data.as_mut_ptr()
        };
        entry.set_host_backing(false);
        Ok(data)
    }

    pub fn detach(&mut self, v: V) -> Run<()> {
        let id = v.handle_id(K::ArrayBuffer).ok_or_else(type_error)?;
        if self.bounds.get(&id).is_some_and(|bounds| bounds.shared) {
            return Err(type_error());
        }
        let cur_len = self.bytes(v)?.len();
        let committed = self.committed.checked_sub(cur_len).ok_or_else(oom)?;
        let empty: Arc<[u8]> = Arc::from([]);
        let idx = id as usize;
        self.external.insert(id, External::Shared(empty));
        self.ptrs[idx] = arena::empty_ptr();
        let e = &mut self.entries[idx];
        e.len = 0;
        e.set_detached(true);
        e.set_host_backing(false);
        self.committed = committed;
        self.cached_charge = self.cached_charge.saturating_sub(cur_len);
        self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        Ok(())
    }

    pub fn remove(&mut self, id: u32) -> Run<Option<usize>> {
        let idx = id as usize;
        let e = *self
            .entries
            .get(idx)
            .filter(|e| e.occupied())
            .ok_or_else(type_error)?;
        let ps = self.page_slots[idx];
        self.entries[idx] = Entry::VACANT;
        self.ptrs[idx] = ptr::null_mut();
        self.page_slots[idx] = PageSlot::NONE;
        if e.kind == K::ArrayBuffer && self.bounds.remove(&id).is_some() {
            self.cached_charge = self.cached_charge.saturating_sub(32);
        }
        if matches!(e.kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        }
        let (c, page_freed) = self.release_old(id, e, ps, true)?;
        self.live[c] -= 1;
        self.total_live -= 1;
        if self.releases_slots {
            self.cached_charge = self.cached_charge.saturating_sub(SLOT - VACANT_SLOT);
        }
        self.free_ids[c].push(id);
        self.sweep_reserved[c] = 0;
        if self.free_handle_classes == 0 {
            self.handle_add = if self.releases_slots {
                SLOT - VACANT_SLOT
            } else {
                0
            };
        }
        self.free_handle_classes |= 1 << c;
        Ok(page_freed.then_some(c))
    }

    pub(crate) fn decode_small_bytes(
        &mut self,
        kind: K,
        bytes: &[u8],
        c: usize,
        is_byte_kind: bool,
    ) -> (*mut u8, u8, u8) {
        if is_byte_kind {
            let ptr = self.byte_arena.alloc(bytes.len());
            // Relies on `byte_arena.alloc` returning a disjoint block of `>= bytes.len()` bytes.
            unsafe { arena::copy_bytes(bytes.as_ptr(), ptr, bytes.len()) };
            (ptr, STORAGE_BYTE, 0)
        } else {
            let grow = is_growable_kind(kind);
            let alloc_bytes = if grow { CLASSES[c] } else { bytes.len() };
            let ptr = self.word_arena.alloc(alloc_bytes);
            // Relies on `word_arena.alloc` returning a disjoint 8-byte-aligned block of `>= bytes.len()` bytes.
            unsafe { arena::copy_bytes(bytes.as_ptr(), ptr, bytes.len()) };
            (ptr, STORAGE_WORD, if grow { SIDE_GROW_CAP } else { 0 })
        }
    }

    pub(crate) fn decode_raw_block(&self, bytes: &[u8], capacity: usize) -> External {
        let raw = RawBlock::new(capacity);
        // Relies on `RawBlock::new(capacity)` returning a disjoint block of `>= bytes.len()` bytes.
        unsafe { arena::copy_bytes(bytes.as_ptr(), raw.as_ptr(), bytes.len()) };
        External::Raw(raw)
    }

    pub fn valid(&self, v: V) -> Checked<()> {
        if v.valid_immediate() || self.get(v).is_ok() {
            Ok(())
        } else {
            Err(invalid("invalid value or dangling handle"))
        }
    }
}
