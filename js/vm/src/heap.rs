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
    pub block: Arc<[u8; PAGE]>,
    pub class: u8,
    pub next: u16,
    pub live: u16,
    pub occupied: [u64; 16],
    pub marked: [u64; 16],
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

pub(crate) const SIDE_ATTR: u8 = 1;
pub(crate) const SIDE_PRIVATE: u8 = 2;
pub(crate) const SIDE_VIEW: u8 = 4;

#[derive(Clone)]
pub(crate) struct Entry {
    pub elements: crate::ElementKind,
    pub kind: K,
    pub loc: Location,
    pub detached: bool,
    pub host_backing: bool,
    pub marked: bool,
    pub scanned: bool,
    pub side_tables: u8,
}
const _: () = assert!(size_of::<Option<Entry>>() + size_of::<u32>() <= VACANT_SLOT);

#[derive(Clone)]
pub(crate) struct Heap {
    pub budget: Rc<Budget>,
    pub(super) buffer_epoch: u64,
    pub(super) bounds: std::collections::BTreeMap<u32, crate::BufferBounds>,
    pub entries: Vec<Option<Entry>>,
    pub free_ids: [Vec<u32>; 15],
    pub free_handle_classes: u16,
    pub live: [usize; 15],
    pub total_live: usize,
    pub pages: Vec<Option<Page>>,
    pub free_pages: usize,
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
    #[inline(always)]
    fn write(&self, out: &mut [u8]) {
        match self {
            Self::Words(words) | Self::SpareWords(words, _) => {
                let bytes = words.len() * 8;
                let dst = &mut out[..bytes];
                for (slot, v) in dst.chunks_exact_mut(8).zip(*words) {
                    slot.copy_from_slice(&v.bits().to_le_bytes());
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
pub(crate) fn word_at(bytes: &[u8], i: usize) -> Run<V> {
    let at = i.checked_mul(8).ok_or_else(type_error)?;
    let word = bytes.get(at..at + 8).ok_or_else(type_error)?;
    Ok(V::word(u64::from_le_bytes(word.try_into().unwrap())))
}
#[inline(always)]
pub(crate) fn class_of(len: usize) -> Option<usize> {
    if len <= 64 {
        Some(len.saturating_sub(1) >> 4)
    } else if len <= 256 {
        Some(if len <= 96 {
            4
        } else if len <= 128 {
            5
        } else if len <= 192 {
            6
        } else {
            7
        })
    } else if len <= 4096 {
        Some(if len <= 384 {
            8
        } else if len <= 512 {
            9
        } else if len <= 768 {
            10
        } else if len <= 1024 {
            11
        } else if len <= 2048 {
            12
        } else {
            13
        })
    } else {
        None
    }
}
#[inline(always)]
fn class(len: usize, external: bool) -> Option<usize> {
    if external {
        None
    } else {
        class_of(len)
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
            entries: vec![],
            free_ids: Default::default(),
            free_handle_classes: 0,
            live: [0; 15],
            total_live: 0,
            pages: vec![],
            free_pages: 0,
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
    #[inline(always)]
    pub(crate) fn set_side(&mut self, id: u32, bit: u8) {
        if let Some(Some(e)) = self.entries.get_mut(id as usize) {
            e.side_tables |= bit;
        }
    }
    #[inline(always)]
    pub(crate) fn clear_side(&mut self, id: u32, bit: u8) {
        if let Some(Some(e)) = self.entries.get_mut(id as usize) {
            e.side_tables &= !bit;
        }
    }
    #[inline(always)]
    pub(crate) fn has_side(&self, id: u32, bit: u8) -> bool {
        self.entries
            .get(id as usize)
            .and_then(Option::as_ref)
            .is_some_and(|e| e.side_tables & bit != 0)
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
        for page in self.pages.iter_mut().flatten() {
            Arc::make_mut(&mut page.block);
        }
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
    /// The part of the charge vacant slots make, which the collector's
    /// threshold counts once rather than twice.
    pub fn vacant_charge(&self) -> usize {
        if self.releases_slots {
            debug_assert_eq!(self.total_live, self.live.iter().sum::<usize>());
            self.entries.len().saturating_sub(self.total_live) * VACANT_SLOT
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
    pub fn bytes(&self, v: V) -> Run<&[u8]> {
        self.entry_bytes(self.get(v)?)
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
                p.block
                    .get(start..start + *len as usize)
                    .ok_or_else(type_error)?
            }
        })
    }
    /// The bytes of a record of `kind`, with one table lookup.
    pub fn record_bytes(&self, v: V, kind: K) -> Run<&[u8]> {
        let id = v.handle_id(kind).ok_or_else(type_error)?;
        let entry = self.entry_for(id, kind).ok_or_else(type_error)?;
        self.entry_bytes(entry)
    }
    /// The first word of a record of `kind`, with one table lookup.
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
    #[inline(always)]
    pub fn additional(&self, len: usize, external: bool, old: Option<V>) -> usize {
        let ids = match old {
            Some(_) => 0,
            None if self.free_handle_classes == 0 => SLOT,
            None if self.releases_slots => SLOT - VACANT_SLOT,
            None => 0,
        };
        let credit = if let Some(v) = old {
            self.get(v)
                .ok()
                .and_then(|e| match &e.loc {
                    Location::Large(b) | Location::Spare(b) => Some(b.len()),
                    _ => None,
                })
                .unwrap_or(0)
        } else {
            0
        };
        let bytes = match class(len, external) {
            Some(c)
                if !self.free[c].is_empty()
                    || self.open[c].is_some()
                    || (old.is_some() && self.same_slot(old, c)) =>
            {
                0
            }
            Some(_) => {
                debug_assert_eq!(
                    self.free_pages,
                    self.pages.iter().filter(|p| p.is_none()).count()
                );
                PAGE + if self.free_pages == 0 { 320 } else { 0 }
            }
            None => len,
        };
        bytes.saturating_sub(credit).saturating_add(ids)
    }
    #[cold]
    #[inline(never)]
    fn open_page(&mut self, c: usize) -> Run<u32> {
        let committed = self.committed.checked_add(PAGE).ok_or_else(oom)?;
        let p = Page {
            block: Arc::new([0; PAGE]),
            class: c as u8,
            next: 0,
            live: 0,
            occupied: [0; 16],
            marked: [0; 16],
        };
        let id = if self.free_pages > 0 {
            let i = self
                .pages
                .iter()
                .position(Option::is_none)
                .ok_or_else(type_error)?;
            self.pages[i] = Some(p);
            self.free_pages -= 1;
            i
        } else {
            if self.pages.len() >= u32::MAX as usize {
                return Err(oom());
            }
            self.pages.push(Some(p));
            self.pages.len() - 1
        } as u32;
        self.open[c] = Some(id);
        self.committed = committed;
        Ok(id)
    }
    #[cold]
    #[inline(never)]
    fn location_large(&mut self, payload: Payload<'_>) -> Run<(Location, usize)> {
        let len = payload.len();
        if let Payload::PlanText(s) = payload {
            self.committed = self.committed.checked_add(len).ok_or_else(oom)?;
            return Ok((Location::PlanText(s), 14));
        }
        let committed = self.committed.checked_add(len).ok_or_else(oom)?;
        let spare = matches!(payload, Payload::SpareWords(..));
        let block = payload.into_large();
        self.committed = committed;
        Ok((
            if spare {
                Location::Spare(block)
            } else {
                Location::Large(block)
            },
            14,
        ))
    }
    #[inline]
    fn location(&mut self, payload: Payload<'_>, old: Option<V>) -> Run<(Location, usize)> {
        let len = payload.len();
        if matches!(payload, Payload::PlanText(_)) {
            return self.location_large(payload);
        }
        let Some(c) = class(len, matches!(payload, Payload::Buffer(_))) else {
            return self.location_large(payload);
        };
        if let Some(v) = old {
            if let Ok(e) = self.get(v) {
                if let Location::Small { page, slot, .. } = e.loc {
                    if self.page(page).is_ok_and(|p| p.class as usize == c) {
                        let p = self
                            .pages
                            .get_mut(page as usize)
                            .and_then(Option::as_mut)
                            .ok_or_else(type_error)?;
                        let start = slot as usize * CLASSES[c];
                        payload.write(&mut Arc::make_mut(&mut p.block)[start..start + len]);
                        return Ok((
                            Location::Small {
                                page,
                                slot,
                                len: len as u16,
                            },
                            c,
                        ));
                    }
                }
            }
        }
        if let Some(&(id, slot)) = self.free[c].last() {
            let p = self
                .pages
                .get_mut(id as usize)
                .and_then(Option::as_mut)
                .ok_or_else(type_error)?;
            let start = slot as usize * CLASSES[c];
            payload.write(&mut Arc::make_mut(&mut p.block)[start..start + len]);
            self.free[c].pop();
            p.live += 1;
            p.occupied[slot as usize / 64] |= 1 << (slot % 64);
            return Ok((
                Location::Small {
                    page: id,
                    slot,
                    len: len as u16,
                },
                c,
            ));
        }
        // Bump-within-page fast path for the open page of size class `c`.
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
        let start = slot as usize * CLASSES[c];
        payload.write(&mut Arc::make_mut(&mut p.block)[start..start + len]);
        let next = slot + 1;
        p.next = next;
        if next as usize == PAGE / CLASSES[c] {
            self.open[c] = None;
        }
        p.live += 1;
        p.occupied[slot as usize / 64] |= 1 << (slot % 64);
        Ok((
            Location::Small {
                page: id,
                slot,
                len: len as u16,
            },
            c,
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
    #[inline(always)]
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
        let (loc, c) = self.location(payload, old)?;
        self.live[c] += 1;
        self.reserve_sweep(c);
        let new_small = match loc {
            Location::Small { page, slot, .. } => Some((page, slot)),
            _ => None,
        };
        let entry = Entry {
            elements,
            kind,
            loc,
            detached: false,
            host_backing: false,
            marked: false,
            scanned: false,
            side_tables: 0,
        };
        let id = if let Some(v) = old {
            let (_, id) = v.reference().ok_or_else(type_error)?;
            let slot = self.entry_mut(v)?;
            let side = slot.side_tables;
            let mut entry = entry;
            entry.side_tables = side;
            let old = std::mem::replace(slot, entry);
            if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                self.buffer_epoch = self.buffer_epoch.saturating_add(1);
            }
            let same = matches!(
                (&old.loc, new_small),
                (Location::Small { page: a, slot: b, .. }, Some((pc, ps))) if *a == pc && *b == ps
            );
            if same {
                self.live[c] -= 1;
                if matches!(old.loc, Location::Small { .. }) {
                    std::mem::forget(old.loc);
                }
            } else {
                let (old_c, _) = self.release(old.loc, false)?;
                self.live[old_c] -= 1;
            }
            id
        } else {
            self.total_live += 1;
            if self.free_handle_classes != 0 {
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
                if slot.is_none() {
                    std::mem::forget(slot.replace(entry));
                } else {
                    *slot = Some(entry);
                }
                id
            } else {
                self.entries.push(Some(entry));
                (self.entries.len() - 1) as u32
            }
        };
        Ok(V::handle(kind, id))
    }
    fn release(&mut self, loc: Location, sweeping: bool) -> Run<(usize, bool)> {
        match loc {
            Location::PlanText(s) => {
                self.committed -= s.len();
                Ok((14, false))
            }
            Location::Large(b) | Location::Spare(b) => {
                self.committed = self.committed.checked_sub(b.len()).ok_or_else(oom)?;
                Ok((14, false))
            }
            Location::Small { page, slot, .. } => {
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
                p.occupied[slot as usize / 64] &= !(1 << (slot % 64));
                if p.live == 0 {
                    self.pages[page as usize] = None;
                    self.free_pages += 1;
                    self.committed = self.committed.checked_sub(PAGE).ok_or_else(oom)?;
                    if !sweeping {
                        self.free[c].retain(|&(id, _)| id != page);
                    }
                    if self.open[c] == Some(page) {
                        self.open[c] = None
                    }
                    Ok((c, true))
                } else {
                    self.free[c].push((page, slot));
                    Ok((c, false))
                }
            }
        }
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
    #[cfg(test)]
    pub(super) fn capacity(&self, v: V) -> Run<usize> {
        Ok(self.len_and_capacity(v)?.1)
    }
    pub(super) fn len_and_capacity(&self, v: V) -> Run<(usize, usize)> {
        Ok(match &self.get(v)?.loc {
            Location::Small { page, len, .. } => {
                (*len as usize, CLASSES[self.page(*page)?.class as usize])
            }
            Location::Large(bytes) => (bytes.len(), bytes.len()),
            Location::Spare(bytes) => (spare_used(bytes), bytes.len() - SPARE_HEADER),
            Location::PlanText(_) => return Err(type_error()),
        })
    }
    pub(super) fn extend_words(&mut self, v: V, holes: usize, tail: &[V]) -> Run<()> {
        let (kind, id) = v.reference().ok_or_else(type_error)?;
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        let entry = self
            .entries
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .filter(|e| e.kind == kind)
            .ok_or_else(type_error)?;
        let add = (holes + tail.len()) * 8;
        let grow = |bytes: &mut [u8], old: usize, len: usize| {
            let (gap, values) = bytes[old..len].split_at_mut(holes * 8);
            for chunk in gap.chunks_exact_mut(8) {
                chunk.copy_from_slice(&V::HOLE.bits().to_le_bytes());
            }
            Payload::Words(tail).write(values);
        };
        match &mut entry.loc {
            Location::Small { page, slot, len } => {
                let old = *len as usize;
                let new_len = old + add;
                let p = self.pages[*page as usize].as_mut().ok_or_else(type_error)?;
                let start = *slot as usize * CLASSES[p.class as usize];
                grow(&mut Arc::make_mut(&mut p.block)[start..], old, new_len);
                *len = new_len as u16;
            }
            Location::Spare(bytes) => {
                let old = spare_used(bytes);
                let new_len = old + add;
                let block = Arc::make_mut(bytes);
                grow(&mut block[SPARE_HEADER..], old, new_len);
                spare_prefix(block, new_len);
            }
            Location::PlanText(_) | Location::Large(_) => return Err(type_error()),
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
    pub fn set_word(&mut self, v: V, offset: usize, value: V) -> Run<()> {
        let (kind, id) = v.reference().ok_or_else(type_error)?;
        let at = offset.checked_mul(8).ok_or_else(type_error)?;
        let end = at.checked_add(8).ok_or_else(type_error)?;
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        let entry = self
            .entries
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .filter(|e| e.kind == kind)
            .ok_or_else(type_error)?;
        let bytes: &mut [u8] = match &mut entry.loc {
            Location::PlanText(_) => return Err(type_error()),
            Location::Large(b) => Arc::make_mut(b),
            Location::Spare(b) => {
                let used = spare_used(b);
                &mut Arc::make_mut(b)[SPARE_HEADER..SPARE_HEADER + used]
            }
            Location::Small { page, slot, len } => {
                let p = self
                    .pages
                    .get_mut(*page as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(type_error)?;
                let base = *slot as usize * CLASSES[p.class as usize];
                &mut Arc::make_mut(&mut p.block)[base..base + *len as usize]
            }
        };
        bytes
            .get_mut(at..end)
            .ok_or_else(type_error)?
            .copy_from_slice(&value.bits().to_le_bytes());
        if kind == K::Array {
            entry.elements = entry.elements.max(crate::ElementKind::of(value));
        } else if matches!(kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        }
        Ok(())
    }
    /// Overwrites an existing word record of identical length in place (COW-safe
    /// via `Arc::make_mut`), returning `Ok(true)` if overwritten or `Ok(false)`
    /// if the record kind/size does not match.
    pub fn overwrite_words(&mut self, v: V, kind: K, words: &[V]) -> Run<bool> {
        let Some(id) = v.handle_id(kind) else {
            return Ok(false);
        };
        let need = words.len().checked_mul(8).ok_or_else(type_error)?;
        let Some(entry) = self
            .entries
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .filter(|e| e.kind == kind)
        else {
            return Ok(false);
        };
        let bytes: &mut [u8] = match &mut entry.loc {
            Location::PlanText(_) => return Ok(false),
            Location::Large(b) if b.len() == need => Arc::make_mut(b),
            Location::Spare(b) if spare_used(b) == need => {
                &mut Arc::make_mut(b)[SPARE_HEADER..SPARE_HEADER + need]
            }
            Location::Small { page, slot, len } if *len as usize == need => {
                let p = self
                    .pages
                    .get_mut(*page as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(type_error)?;
                let base = *slot as usize * CLASSES[p.class as usize];
                &mut Arc::make_mut(&mut p.block)[base..base + need]
            }
            _ => return Ok(false),
        };
        for (dst, &w) in bytes.chunks_exact_mut(8).zip(words) {
            dst.copy_from_slice(&w.bits().to_le_bytes());
        }
        Ok(true)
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
        self.committed = committed;
        self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        Ok(())
    }
    pub fn remove(&mut self, id: u32) -> Run<Option<usize>> {
        let e = self
            .entries
            .get_mut(id as usize)
            .and_then(Option::take)
            .ok_or_else(type_error)?;
        if e.kind == K::ArrayBuffer {
            self.bounds.remove(&id);
        }
        if matches!(e.kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        }
        let (c, page_freed) = self.release(e.loc, true)?;
        self.live[c] -= 1;
        self.total_live -= 1;
        self.free_ids[c].push(id);
        self.free_handle_classes |= 1 << c;
        Ok(page_freed.then_some(c))
    }
    pub fn valid(&self, v: V) -> Checked<()> {
        if v.valid_immediate() || self.get(v).is_ok() {
            Ok(())
        } else {
            Err(invalid("invalid value or dangling handle"))
        }
    }
}
