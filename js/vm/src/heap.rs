use super::{HandleKind as K, JsValue as V};
use crate::wire::{invalid, Checked};
use exact_js_vm_api::{Failure, LimitKind, Refusal};
use std::{cell::Cell, rc::Rc, sync::Arc};

pub(crate) const PAGE: usize = 16384;
pub(crate) const CLASSES: [usize; 14] = [
    16, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 2048, 4096,
];
pub(crate) type Run<T> = Result<T, Failure>;
pub(crate) fn oom() -> Failure {
    Failure::Limit(LimitKind::Heap)
}
pub(crate) fn type_error() -> Failure {
    Failure::Thrown("TypeError".into())
}

#[derive(Default)]
pub(crate) struct Budget {
    used: Cell<usize>,
    pub limit: usize,
}
pub(crate) struct Holder {
    budget: Rc<Budget>,
    bytes: usize,
}
#[cfg(test)]
impl Holder {
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }
}
impl Drop for Holder {
    fn drop(&mut self) {
        self.budget.used.set(self.budget.used.get() - self.bytes);
    }
}

#[derive(Clone)]
pub(crate) struct Page {
    pub class: u8,
    pub next: u16,
    pub live: u16,
    pub occupied: [u64; 16],
    pub marked: [u64; 16],
}
/// Sentinel `fast_locs` entry for vacant handles or non-Small locations.
pub(crate) const FAST_SLOW: u64 = 0xffu64 << 47;

#[cfg(feature = "unsafe-fast")]
#[derive(Clone, Copy)]
pub(crate) struct RawLoc {
    pub ptr: *mut u8,
    pub len: u16,
    pub kind: u8,
}
#[cfg(feature = "unsafe-fast")]
impl RawLoc {
    pub(crate) const EMPTY: Self = Self {
        ptr: std::ptr::null_mut(),
        len: 0,
        kind: 0xff,
    };
}

#[inline(always)]
pub(crate) fn pack_fast_loc(kind: K, page: u32, start: usize, len: usize) -> u64 {
    if page <= 0xff_ffff && start < PAGE && len <= 4096 {
        u64::from(page)
            | (((start as u64) >> 4) << 24)
            | ((len as u64) << 34)
            | ((kind as u8 as u64) << 47)
    } else {
        FAST_SLOW
    }
}
#[derive(Clone)]
pub(crate) enum Location {
    Small { page: u32, slot: u16, len: u16 },
    Large(Arc<[u8]>),
    Spare(Arc<[u8]>),
    PlanText(exact_plan::Str),
}
pub(super) const SPARE_HEADER: usize = 8;
/// What a handle slot that holds a record is charged.
pub(crate) const SLOT: usize = 64;
/// What a vacant handle slot the table retains is charged from fuel
/// schedule 6: the storage for its table row and free handle id.
pub(crate) const VACANT_SLOT: usize = 40;

fn spare_used(block: &[u8]) -> usize {
    u32::from_le_bytes(block[..4].try_into().unwrap()) as usize
}
fn spare_prefix(block: &mut [u8], used: usize) {
    block[..4].copy_from_slice(&(used as u32).to_le_bytes());
}
pub(super) fn spare_block(capacity: usize, bytes: &[u8]) -> Arc<[u8]> {
    let mut block = vec![0; capacity + SPARE_HEADER];
    spare_prefix(&mut block, bytes.len());
    block[SPARE_HEADER..SPARE_HEADER + bytes.len()].copy_from_slice(bytes);
    block.into()
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub elements: crate::ElementKind,
    pub kind: K,
    pub loc: Location,
    pub detached: bool,
    pub host_backing: bool,
    pub marked: bool,
    pub scanned: bool,
}
const _: () = assert!(size_of::<Option<Entry>>() + size_of::<u32>() <= VACANT_SLOT);

#[cfg_attr(not(feature = "unsafe-fast"), derive(Clone))]
pub(crate) struct Heap {
    pub budget: Rc<Budget>,
    pub(super) buffer_epoch: u64,
    pub(super) bounds: std::collections::BTreeMap<u32, crate::BufferBounds>,
    pub entries: Vec<Option<Entry>>,
    /// Compact 8-byte hot location descriptor parallel to `entries`.
    pub fast_locs: Vec<u64>,
    #[cfg(feature = "unsafe-fast")]
    pub raw_locs: Vec<RawLoc>,
    pub free_ids: [Vec<u32>; 15],
    pub free_handle_classes: u16,
    pub live: [usize; 15],
    pub live_total: usize,
    pub pages: Vec<Option<Page>>,
    /// Dense 8-byte page backing pointers parallel to `pages`.
    pub page_blocks: Vec<Option<Box<[u8; PAGE]>>>,
    pub free: [Vec<(u32, u16)>; 14],
    pub open: [Option<u32>; 14],
    pub committed: usize,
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
}
pub(crate) enum Payload<'a> {
    Bytes(&'a [u8]),
    PlanText(exact_plan::Str),
    Words(&'a [V]),
    SpareWords(&'a [V], usize),
    Buffer(Arc<[u8]>),
}
impl Payload<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Bytes(b) => b.len(),
            Self::PlanText(s) => s.len(),
            Self::Words(w) => w.len().saturating_mul(8),
            Self::SpareWords(_, capacity) => capacity + SPARE_HEADER,
            Self::Buffer(b) => b.len(),
        }
    }
    fn write(&self, out: &mut [u8]) {
        match self {
            Self::Words(words) | Self::SpareWords(words, _) => {
                for (slot, v) in out.chunks_exact_mut(8).zip(*words) {
                    slot.copy_from_slice(&v.bits().to_le_bytes())
                }
            }
            Self::Bytes(bytes) => out.copy_from_slice(bytes),
            Self::PlanText(_) => unreachable!("shared text is external"),
            Self::Buffer(bytes) => out.copy_from_slice(bytes),
        }
    }
    fn into_large(self) -> Arc<[u8]> {
        match self {
            Self::Buffer(b) => b,
            Self::Bytes(b) => Arc::from(b),
            Self::PlanText(_) => unreachable!("shared text has its own location"),
            Self::Words(w) => w.iter().flat_map(|v| v.bits().to_le_bytes()).collect(),
            Self::SpareWords(words, capacity) => {
                let mut block = vec![0; capacity + SPARE_HEADER];
                spare_prefix(&mut block, words.len() * 8);
                self.write(&mut block[SPARE_HEADER..]);
                block.into()
            }
        }
    }
}
/// Word `i` of a record's bytes.
#[inline(always)]
pub(crate) fn word_at(bytes: &[u8], i: usize) -> Run<V> {
    #[cfg(feature = "unsafe-fast")]
    {
        let at = i.wrapping_mul(8);
        if at + 8 <= bytes.len() {
            // SAFETY: `at + 8 <= bytes.len()`.
            let raw = unsafe { std::ptr::read_unaligned(bytes.as_ptr().add(at) as *const u64) };
            return Ok(V::word(u64::from_le(raw)));
        }
        return Err(type_error());
    }
    #[cfg(not(feature = "unsafe-fast"))]
    {
        let at = i.checked_mul(8).ok_or_else(type_error)?;
        let word = bytes.get(at..at + 8).ok_or_else(type_error)?;
        Ok(V::word(u64::from_le_bytes(word.try_into().unwrap())))
    }
}

#[cfg(feature = "unsafe-fast")]
impl Clone for Heap {
    fn clone(&self) -> Self {
        let mut page_blocks = self.page_blocks.clone();
        let mut raw_locs = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            let raw = match entry {
                Some(e) => match e.loc {
                    Location::Small { page, slot, len } => {
                        let c = self.pages[page as usize].as_ref().unwrap().class as usize;
                        let start = slot as usize * CLASSES[c];
                        let base = page_blocks[page as usize]
                            .as_deref_mut()
                            .unwrap()
                            .as_mut_ptr();
                        // SAFETY: `start + len <= PAGE` for valid Small slots.
                        RawLoc {
                            ptr: unsafe { base.add(start) },
                            len,
                            kind: e.kind as u8,
                        }
                    }
                    _ => RawLoc::EMPTY,
                },
                None => RawLoc::EMPTY,
            };
            raw_locs.push(raw);
        }
        Self {
            budget: self.budget.clone(),
            buffer_epoch: self.buffer_epoch,
            bounds: self.bounds.clone(),
            entries: self.entries.clone(),
            fast_locs: self.fast_locs.clone(),
            raw_locs,
            free_ids: self.free_ids.clone(),
            free_handle_classes: self.free_handle_classes,
            live: self.live,
            live_total: self.live_total,
            pages: self.pages.clone(),
            page_blocks,
            free: self.free.clone(),
            open: self.open,
            committed: self.committed,
            releases_slots: self.releases_slots,
            #[cfg(test)]
            words_published: self.words_published,
            #[cfg(debug_assertions)]
            allocations: self.allocations.clone(),
            #[cfg(debug_assertions)]
            lookups: self.lookups.clone(),
        }
    }
}
#[inline(always)]
fn class(len: usize, external: bool) -> Option<usize> {
    if external {
        return None;
    }
    if len <= 64 {
        return Some(len.saturating_sub(1) >> 4);
    }
    if len <= 128 {
        return Some(4 + usize::from(len > 96));
    }
    if len <= 512 {
        return Some(if len <= 192 {
            6
        } else if len <= 256 {
            7
        } else if len <= 384 {
            8
        } else {
            9
        });
    }
    if len <= 4096 {
        return Some(if len <= 768 {
            10
        } else if len <= 1024 {
            11
        } else if len <= 2048 {
            12
        } else {
            13
        });
    }
    None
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
            entries: vec![],
            fast_locs: vec![],
            #[cfg(feature = "unsafe-fast")]
            raw_locs: vec![],
            free_ids: Default::default(),
            free_handle_classes: 0,
            live: [0; 15],
            live_total: 0,
            pages: vec![],
            page_blocks: vec![],
            free: Default::default(),
            open: [None; 14],
            committed: 0,
            releases_slots: true,
            #[cfg(test)]
            words_published: 0,
            #[cfg(debug_assertions)]
            allocations: vec![(0, 0); 64],
            #[cfg(debug_assertions)]
            lookups: Default::default(),
        }
    }
    /// Reserves one copy of each page and large block and the tables a
    /// snapshot or fork holds.
    pub fn reserve_holder(&self, tables: usize) -> Checked<Holder> {
        let pages = self.pages.iter().flatten().count().saturating_mul(PAGE);
        let bytes =
            self.entries
                .iter()
                .flatten()
                .fold(pages.saturating_add(tables), |total, entry| {
                    match &entry.loc {
                        Location::Large(block) | Location::Spare(block) => {
                            total.saturating_add(block.len())
                        }
                        _ => total,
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
    /// Gives a snapshot or fork its own writable backing at admission. A
    /// host-backed buffer stays shared and pays for its first write.
    pub(crate) fn unshare_mutable(&mut self) {
        // Page blocks are uniquely owned via `Box<[u8; PAGE]>` and copied on clone.
        for entry in self.entries.iter_mut().flatten() {
            if let Location::Large(block) | Location::Spare(block) = &mut entry.loc {
                if !entry.host_backing && !block.is_empty() && Arc::strong_count(block) > 1 {
                    *block = Arc::from(&block[..]);
                }
            }
        }
    }
    /// What the handle table is charged: from fuel schedule 6 `SLOT` for a
    /// slot that holds a record and `VACANT_SLOT` for a vacant one it
    /// retains, since a vacant slot keeps its storage until released;
    /// earlier schedules charge `SLOT` for every slot.
    pub fn slot_charge(&self) -> usize {
        let len = self.entries.len();
        if self.releases_slots {
            let live = self.live_total;
            live.saturating_mul(SLOT)
                .saturating_add(len.saturating_sub(live).saturating_mul(VACANT_SLOT))
        } else {
            len.saturating_mul(SLOT)
        }
    }
    /// The part of the charge vacant slots make, which the collector's
    /// threshold counts once rather than twice.
    pub fn vacant_charge(&self) -> usize {
        if self.releases_slots {
            self.entries.len().saturating_sub(self.live_total) * VACANT_SLOT
        } else {
            0
        }
    }
    /// After a sweep: from fuel schedule 6 the vacant slots after the last
    /// occupied one are released (no live or imaged handle is renumbered,
    /// and the free list keeps its order), and on every schedule each list
    /// keeps only the spare capacity a later sweep needs.
    pub(crate) fn release_vacant(&mut self, len: usize) {
        if self.releases_slots {
            if len < self.entries.len() {
                self.entries.truncate(len);
                self.fast_locs.truncate(len);
                #[cfg(feature = "unsafe-fast")]
                self.raw_locs.truncate(len);
                for (class, ids) in self.free_ids.iter_mut().enumerate() {
                    ids.retain(|&id| (id as usize) < len);
                    if ids.is_empty() {
                        self.free_handle_classes &= !(1 << class);
                    }
                }
            }
            if self.entries.capacity() > self.entries.len() + 128 {
                self.entries.shrink_to_fit();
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
    }
    #[inline]
    pub fn charge(&self) -> usize {
        self.committed
            .saturating_add(self.slot_charge())
            .saturating_add(self.pages.len().saturating_mul(320))
            .saturating_add(self.bounds.len().saturating_mul(32))
    }
    pub fn get(&self, v: V) -> Run<&Entry> {
        let (k, id) = v.reference().ok_or_else(type_error)?;
        self.entry_for(id, k).ok_or_else(type_error)
    }
    pub(super) fn entry_for(&self, id: u32, kind: K) -> Option<&Entry> {
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        self.entries
            .get(id as usize)
            .and_then(Option::as_ref)
            .filter(|e| e.kind == kind)
    }
    fn page(&self, id: u32) -> Run<&Page> {
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[1], 1);
        self.pages
            .get(id as usize)
            .and_then(Option::as_ref)
            .ok_or_else(type_error)
    }
    pub(crate) fn entry_mut(&mut self, v: V) -> Run<&mut Entry> {
        let (kind, id) = v.reference().ok_or_else(type_error)?;
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        self.entries
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .filter(|e| e.kind == kind)
            .ok_or_else(type_error)
    }
    #[inline]
    pub fn bytes(&self, v: V) -> Run<&[u8]> {
        let (k, id) = v.reference().ok_or_else(type_error)?;
        self.record_bytes_by_id(id, k)
    }
    pub(super) fn entry_bytes<'a>(&'a self, entry: &'a Entry) -> Run<&'a [u8]> {
        Ok(match &entry.loc {
            Location::Large(b) => b,
            Location::Spare(b) => &b[SPARE_HEADER..SPARE_HEADER + spare_used(b)],
            Location::PlanText(s) => s.as_bytes(),
            Location::Small { page, slot, len } => {
                let p = self.page(*page)?;
                let width = CLASSES.get(p.class as usize).ok_or_else(type_error)?;
                let start = *slot as usize * width;
                let block = self
                    .page_blocks
                    .get(*page as usize)
                    .and_then(Option::as_deref)
                    .ok_or_else(type_error)?;
                block
                    .get(start..start + *len as usize)
                    .ok_or_else(type_error)?
            }
        })
    }
    /// The bytes of a record of `kind`, with one compact fast-loc lookup.
    #[inline(always)]
    pub fn record_bytes(&self, v: V, kind: K) -> Run<&[u8]> {
        let id = v.handle_id(kind).ok_or_else(type_error)?;
        self.record_bytes_by_id(id, kind)
    }
    /// Fast path for reading a record by already-unpacked `(id, kind)`.
    #[inline(always)]
    pub(super) fn record_bytes_by_id(&self, id: u32, kind: K) -> Run<&[u8]> {
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        #[cfg(feature = "unsafe-fast")]
        {
            let idx = id as usize;
            if idx < self.raw_locs.len() {
                // SAFETY: `idx < self.raw_locs.len()`; when `r.kind == kind as u8` (not 0xff),
                // `r.ptr` points into a live `page_blocks` entry for `r.len` bytes.
                let r = unsafe { *self.raw_locs.get_unchecked(idx) };
                if r.kind == kind as u8 {
                    return Ok(unsafe { std::slice::from_raw_parts(r.ptr, r.len as usize) });
                }
            }
        }
        #[cfg(not(feature = "unsafe-fast"))]
        if let Some(&packed) = self.fast_locs.get(id as usize) {
            if ((packed >> 47) as u8) == kind as u8 {
                #[cfg(debug_assertions)]
                crate::counts::bump(&self.lookups[1], 1);
                let page = (packed & 0xff_ffff) as usize;
                let start = (((packed >> 24) & 0x3ff) as usize) << 4;
                let len = ((packed >> 34) & 0x1fff) as usize;
                if let Some(Some(block)) = self.page_blocks.get(page) {
                    if let Some(slice) = block.get(start..start + len) {
                        return Ok(slice);
                    }
                }
            }
        }
        let entry = self
            .entries
            .get(id as usize)
            .and_then(Option::as_ref)
            .filter(|e| e.kind == kind)
            .ok_or_else(type_error)?;
        self.entry_bytes(entry)
    }
    /// The first word of a record of `kind`, with one table lookup.
    #[inline(always)]
    pub fn first_word(&self, v: V, kind: K) -> Run<V> {
        word_at(self.record_bytes(v, kind)?, 0)
    }
    pub fn words(&self, v: V) -> Run<impl Iterator<Item = V> + Clone + '_> {
        Ok(self
            .bytes(v)?
            .chunks_exact(8)
            .map(|b| V::word(u64::from_le_bytes(b.try_into().unwrap()))))
    }
    fn same_slot(&self, old: Option<V>, class: usize) -> bool {
        old.and_then(|v| self.get(v).ok())
            .is_some_and(|e| match e.loc {
                Location::Small { page, .. } => {
                    self.page(page).is_ok_and(|p| p.class as usize == class)
                }
                _ => false,
            })
    }
    pub fn additional(&self, len: usize, external: bool, old: Option<V>) -> usize {
        let ids = match old {
            Some(_) => 0,
            None if self.free_handle_classes == 0 => SLOT,
            None if self.releases_slots => SLOT - VACANT_SLOT,
            None => 0,
        };
        let credit = old
            .and_then(|v| self.get(v).ok())
            .and_then(|e| match &e.loc {
                Location::Large(b) | Location::Spare(b) => Some(b.len()),
                _ => None,
            })
            .unwrap_or(0);
        let bytes = match class(len, external) {
            Some(c)
                if self.same_slot(old, c) || !self.free[c].is_empty() || self.open[c].is_some() =>
            {
                0
            }
            Some(_) => {
                PAGE + if self.pages.iter().all(Option::is_some) {
                    320
                } else {
                    0
                }
            }
            None => len,
        };
        bytes.saturating_sub(credit).saturating_add(ids)
    }
    fn location(&mut self, payload: Payload<'_>, old: Option<V>) -> Run<(Location, usize, usize)> {
        let len = payload.len();
        if let Payload::PlanText(s) = payload {
            self.committed = self.committed.checked_add(len).ok_or_else(oom)?;
            return Ok((Location::PlanText(s), 14, 0));
        }
        let Some(c) = class(len, matches!(payload, Payload::Buffer(_))) else {
            let committed = self.committed.checked_add(len).ok_or_else(oom)?;
            let spare = matches!(payload, Payload::SpareWords(..));
            let block = payload.into_large();
            self.committed = committed;
            return Ok((
                if spare {
                    Location::Spare(block)
                } else {
                    Location::Large(block)
                },
                14,
                0,
            ));
        };
        let same = self.same_slot(old, c);
        let (id, slot) = if same {
            let Location::Small { page, slot, .. } = self.get(old.ok_or_else(type_error)?)?.loc
            else {
                unreachable!()
            };
            (page, slot)
        } else if let Some(&pair) = self.free[c].last() {
            pair
        } else {
            let id = match self.open[c] {
                Some(id) => id,
                None => {
                    let committed = self.committed.checked_add(PAGE).ok_or_else(oom)?;
                    let p = Page {
                        class: c as u8,
                        next: 0,
                        live: 0,
                        occupied: [0; 16],
                        marked: [0; 16],
                    };
                    let block = Box::new([0u8; PAGE]);
                    let id = if let Some(i) = self.pages.iter().position(Option::is_none) {
                        self.pages[i] = Some(p);
                        self.page_blocks[i] = Some(block);
                        i
                    } else {
                        if self.pages.len() >= u32::MAX as usize {
                            return Err(oom());
                        }
                        self.pages.push(Some(p));
                        self.page_blocks.push(Some(block));
                        self.pages.len() - 1
                    } as u32;
                    self.open[c] = Some(id);
                    self.committed = committed;
                    id
                }
            };
            (id, self.page(id)?.next)
        };
        let start = slot as usize * CLASSES[c];
        let block = self
            .page_blocks
            .get_mut(id as usize)
            .and_then(Option::as_deref_mut)
            .ok_or_else(type_error)?;
        payload.write(&mut block[start..start + len]);
        if !same {
            let p = self
                .pages
                .get_mut(id as usize)
                .and_then(Option::as_mut)
                .ok_or_else(type_error)?;
            if slot == p.next {
                p.next += 1;
                if p.next as usize == PAGE / CLASSES[c] {
                    self.open[c] = None
                }
            } else {
                self.free[c].pop();
            }
            p.live += 1;
            p.occupied[slot as usize / 64] |= 1 << (slot % 64);
        }
        Ok((
            Location::Small {
                page: id,
                slot,
                len: len as u16,
            },
            c,
            start,
        ))
    }
    pub fn pool(&self, loc: &Location) -> Run<usize> {
        Ok(match loc {
            Location::Large(_) | Location::Spare(_) | Location::PlanText(_) => 14,
            Location::Small { page, .. } => {
                let c = self.page(*page)?.class as usize;
                if c >= CLASSES.len() {
                    return Err(type_error());
                }
                c
            }
        })
    }
    // Reserve the worst sweep before publishing a slot. Sweeping never grows
    // either list, including the first collection after a fork or decode.
    pub fn reserve_sweep(&mut self, c: usize) {
        let live = self.live[c];
        let ids = &mut self.free_ids[c];
        if ids.capacity() - ids.len() < live {
            ids.reserve(live);
        }
        if c < CLASSES.len() {
            let slots = &mut self.free[c];
            if slots.capacity() - slots.len() < live {
                slots.reserve(live);
            }
        }
    }
    pub fn put(&mut self, kind: K, payload: Payload<'_>, old: Option<V>) -> Run<V> {
        if let Some(v) = old {
            if self.get(v)?.kind != kind {
                return Err(type_error());
            }
        } else if self.entries.len() > u32::MAX as usize {
            return Err(oom());
        }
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
        let (loc, c, start) = self.location(payload, old)?;
        let fast = match loc {
            Location::Small { page, len, .. } => pack_fast_loc(kind, page, start, len as usize),
            _ => FAST_SLOW,
        };
        #[cfg(feature = "unsafe-fast")]
        let raw = match loc {
            Location::Small { page, len, .. } => {
                let base = self.page_blocks[page as usize]
                    .as_deref_mut()
                    .unwrap()
                    .as_mut_ptr();
                // SAFETY: `start + len <= PAGE` for valid Small slots.
                RawLoc {
                    ptr: unsafe { base.add(start) },
                    len,
                    kind: kind as u8,
                }
            }
            _ => RawLoc::EMPTY,
        };
        self.live[c] += 1;
        self.live_total += 1;
        self.reserve_sweep(c);
        let entry = Entry {
            elements,
            kind,
            loc,
            detached: false,
            host_backing: false,
            marked: false,
            scanned: false,
        };
        let id = if let Some(v) = old {
            let (_, id) = v.reference().ok_or_else(type_error)?;
            let old = std::mem::replace(self.entry_mut(v)?, entry);
            self.fast_locs[id as usize] = fast;
            #[cfg(feature = "unsafe-fast")]
            {
                self.raw_locs[id as usize] = raw;
            }
            if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                self.buffer_epoch = self.buffer_epoch.saturating_add(1);
            }
            self.live[self.pool(&old.loc)?] -= 1;
            self.live_total -= 1;
            let same = matches!((&old.loc,&self.get(v)?.loc),
                (Location::Small{page:a,slot:b,..},Location::Small{page:c,slot:d,..}) if a==c&&b==d);
            if !same {
                self.release(old.loc, false)?
            }
            id
        } else if self.free_handle_classes != 0 {
            let class = if self.free_handle_classes & (1 << c) != 0 {
                c
            } else {
                self.free_handle_classes.trailing_zeros() as usize
            };
            let ids = &mut self.free_ids[class];
            let id = ids.pop().ok_or_else(type_error)?;
            if ids.is_empty() {
                self.free_handle_classes &= !(1 << class);
            }
            let slot = self.entries.get_mut(id as usize).ok_or_else(type_error)?;
            if slot.is_some() {
                return Err(type_error());
            }
            slot.get_or_insert(entry);
            self.fast_locs[id as usize] = fast;
            #[cfg(feature = "unsafe-fast")]
            {
                self.raw_locs[id as usize] = raw;
            }
            id
        } else {
            self.entries.push(Some(entry));
            self.fast_locs.push(fast);
            #[cfg(feature = "unsafe-fast")]
            self.raw_locs.push(raw);
            (self.entries.len() - 1) as u32
        };
        Ok(V::handle(kind, id))
    }
    fn release(&mut self, loc: Location, sweeping: bool) -> Run<()> {
        match loc {
            Location::PlanText(s) => self.committed -= s.len(),
            Location::Large(b) | Location::Spare(b) => {
                self.committed = self.committed.checked_sub(b.len()).ok_or_else(oom)?
            }
            Location::Small { page, slot, .. } => {
                let p = self
                    .pages
                    .get_mut(page as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(type_error)?;
                let c = p.class as usize;
                p.live -= 1;
                p.occupied[slot as usize / 64] &= !(1 << (slot % 64));
                if p.live == 0 {
                    self.pages[page as usize] = None;
                    self.page_blocks[page as usize] = None;
                    self.committed = self.committed.checked_sub(PAGE).ok_or_else(oom)?;
                    if !sweeping {
                        self.free[c].retain(|&(id, _)| id != page);
                    }
                    if self.open[c] == Some(page) {
                        self.open[c] = None
                    }
                } else {
                    self.free[c].push((page, slot))
                }
            }
        }
        Ok(())
    }
    pub fn copy_cost(&self, v: V) -> Run<u64> {
        let entry = self.get(v)?;
        let Location::Large(b) = &entry.loc else {
            return Err(type_error());
        };
        if entry.kind != K::ArrayBuffer || entry.detached {
            return Err(type_error());
        }
        // The encoded host-backing flag keeps the first write's cost after restore.
        Ok(if entry.host_backing {
            b.len() as u64
        } else {
            0
        })
    }
    pub(super) fn capacity(&self, v: V) -> Run<usize> {
        Ok(match &self.get(v)?.loc {
            Location::Small { page, .. } => CLASSES[self.page(*page)?.class as usize],
            Location::Large(bytes) => bytes.len(),
            Location::Spare(bytes) => bytes.len() - SPARE_HEADER,
            Location::PlanText(_) => return Err(type_error()),
        })
    }
    pub(super) fn extend_words(&mut self, v: V, holes: usize, tail: &[V]) -> Run<()> {
        let old = self.bytes(v)?.len();
        let len = old + (holes + tail.len()) * 8;
        let entry = self.get(v)?;
        let entry_kind = entry.kind;
        let grow = |bytes: &mut [u8]| {
            let (gap, values) = bytes[old..len].split_at_mut(holes * 8);
            for chunk in gap.chunks_exact_mut(8) {
                chunk.copy_from_slice(&V::HOLE.bits().to_le_bytes());
            }
            Payload::Words(tail).write(values);
        };
        match entry.loc {
            Location::Small { page, slot, .. } => {
                let c = self.pages[page as usize]
                    .as_ref()
                    .ok_or_else(type_error)?
                    .class as usize;
                let start = slot as usize * CLASSES[c];
                let block = self.page_blocks[page as usize]
                    .as_deref_mut()
                    .ok_or_else(type_error)?;
                grow(&mut block[start..]);
                self.entry_mut(v)?.loc = Location::Small {
                    page,
                    slot,
                    len: len as u16,
                };
                if let Some((_, id)) = v.reference() {
                    self.fast_locs[id as usize] = pack_fast_loc(entry_kind, page, start, len);
                    #[cfg(feature = "unsafe-fast")]
                    {
                        self.raw_locs[id as usize].len = len as u16;
                    }
                }
            }
            Location::Spare(_) => {
                let entry = self.entry_mut(v)?;
                let Location::Spare(bytes) = &mut entry.loc else {
                    unreachable!()
                };
                let block = Arc::make_mut(bytes);
                grow(&mut block[SPARE_HEADER..]);
                spare_prefix(block, len);
            }
            Location::PlanText(_) | Location::Large(_) => return Err(type_error()),
        }
        if entry_kind == K::Array {
            self.widen(v, holes, tail)?;
        }
        #[cfg(test)]
        {
            self.words_published += holes + tail.len();
        }
        Ok(())
    }
    /// An array's element kind covers every word written in place, so the
    /// image it encodes is one restore admits.
    fn widen(&mut self, v: V, holes: usize, tail: &[V]) -> Run<()> {
        let gap = if holes > 0 {
            crate::ElementKind::Holey
        } else {
            Default::default()
        };
        let written = tail.iter().copied().map(crate::ElementKind::of).max();
        let kind = gap.max(written.unwrap_or_default());
        let entry = self.entry_mut(v)?;
        entry.elements = entry.elements.max(kind);
        Ok(())
    }
    pub fn set_word(&mut self, v: V, offset: usize, value: V) -> Run<()> {
        let at = offset.checked_mul(8).ok_or_else(type_error)?;
        let end = at.checked_add(8).ok_or_else(type_error)?;
        if let Some((kind, id)) = v.reference() {
            if !matches!(kind, K::Array | K::ArrayBuffer | K::TypedArray) {
                #[cfg(feature = "unsafe-fast")]
                {
                    let idx = id as usize;
                    if idx < self.raw_locs.len() {
                        // SAFETY: `idx < self.raw_locs.len()`; when `r.kind == kind as u8`,
                        // `r.ptr` points into a uniquely owned live page block of at least `r.len` bytes.
                        let r = unsafe { *self.raw_locs.get_unchecked(idx) };
                        if r.kind == kind as u8 && end <= r.len as usize {
                            unsafe {
                                std::ptr::write_unaligned(
                                    r.ptr.add(at) as *mut u64,
                                    value.bits().to_le(),
                                );
                            }
                            return Ok(());
                        }
                    }
                }
                #[cfg(not(feature = "unsafe-fast"))]
                if let Some(&packed) = self.fast_locs.get(id as usize) {
                    if ((packed >> 47) as u8) == kind as u8 {
                        let page = (packed & 0xff_ffff) as usize;
                        let base = (((packed >> 24) & 0x3ff) as usize) << 4;
                        let len = ((packed >> 34) & 0x1fff) as usize;
                        if end <= len {
                            if let Some(Some(block)) = self.page_blocks.get_mut(page) {
                                block[base + at..base + end]
                                    .copy_from_slice(&value.bits().to_le_bytes());
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
        let entry = self.get(v)?;
        let (kind, loc) = (entry.kind, &entry.loc);
        let bytes: &mut [u8] = match *loc {
            Location::PlanText(_) => return Err(type_error()),
            Location::Large(_) => {
                let Location::Large(b) = &mut self.entry_mut(v)?.loc else {
                    return Err(type_error());
                };
                Arc::make_mut(b)
            }
            Location::Spare(_) => {
                let Location::Spare(b) = &mut self.entry_mut(v)?.loc else {
                    unreachable!()
                };
                let used = spare_used(b);
                &mut Arc::make_mut(b)[SPARE_HEADER..SPARE_HEADER + used]
            }
            Location::Small { page, slot, len } => {
                let c = self
                    .pages
                    .get(page as usize)
                    .and_then(Option::as_ref)
                    .ok_or_else(type_error)?
                    .class as usize;
                let base = slot as usize * CLASSES[c];
                let block = self
                    .page_blocks
                    .get_mut(page as usize)
                    .and_then(Option::as_deref_mut)
                    .ok_or_else(type_error)?;
                &mut block[base..base + len as usize]
            }
        };
        bytes
            .get_mut(at..end)
            .ok_or_else(type_error)?
            .copy_from_slice(&value.bits().to_le_bytes());
        if matches!(kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        }
        if kind == K::Array {
            self.widen(v, 0, &[value])?;
        }
        Ok(())
    }
    pub fn buffer_mut(&mut self, v: V) -> Run<&mut [u8]> {
        let id = v.handle_id(K::ArrayBuffer).ok_or_else(type_error)?;
        let e = self
            .entries
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .filter(|entry| entry.kind == K::ArrayBuffer)
            .ok_or_else(type_error)?;
        if e.detached {
            return Err(type_error());
        }
        let Location::Large(b) = &mut e.loc else {
            return Err(type_error());
        };
        self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        let data = Arc::make_mut(b);
        e.host_backing = false;
        Ok(data)
    }
    pub fn detach(&mut self, v: V) -> Run<()> {
        let id = v.handle_id(K::ArrayBuffer).ok_or_else(type_error)?;
        if self.bounds.get(&id).is_some_and(|bounds| bounds.shared) {
            return Err(type_error());
        }
        let committed = self
            .committed
            .checked_sub(self.bytes(v)?.len())
            .ok_or_else(oom)?;
        let empty = Arc::from([]);
        let e = self.entry_mut(v)?;
        e.loc = Location::Large(empty);
        e.detached = true;
        e.host_backing = false;
        self.fast_locs[id as usize] = FAST_SLOW;
        #[cfg(feature = "unsafe-fast")]
        {
            self.raw_locs[id as usize] = RawLoc::EMPTY;
        }
        self.committed = committed;
        self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        Ok(())
    }
    pub fn remove(&mut self, id: u32) -> Run<()> {
        let e = self
            .entries
            .get_mut(id as usize)
            .and_then(Option::take)
            .ok_or_else(type_error)?;
        self.fast_locs[id as usize] = FAST_SLOW;
        #[cfg(feature = "unsafe-fast")]
        {
            self.raw_locs[id as usize] = RawLoc::EMPTY;
        }
        if e.kind == K::ArrayBuffer {
            self.bounds.remove(&id);
        }
        if matches!(e.kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        }
        let c = self.pool(&e.loc)?;
        self.live[c] -= 1;
        self.live_total -= 1;
        self.release(e.loc, true)?;
        self.free_ids[c].push(id);
        self.free_handle_classes |= 1 << c;
        Ok(())
    }
    pub fn valid(&self, v: V) -> Checked<()> {
        if v.valid_immediate() || self.get(v).is_ok() {
            Ok(())
        } else {
            Err(invalid("invalid value or dangling handle"))
        }
    }
}
