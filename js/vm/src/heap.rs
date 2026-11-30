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

#[derive(Clone)]
pub(crate) struct Heap {
    pub budget: Rc<Budget>,
    pub(super) buffer_epoch: u64,
    pub(super) bounds: std::collections::BTreeMap<u32, crate::BufferBounds>,
    pub entries: Vec<Option<Entry>>,
    pub free_ids: [Vec<u32>; 15],
    pub free_handle_classes: u16,
    pub live: [usize; 15],
    pub pages: Vec<Option<Page>>,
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
    /// Development only: a reclaimed handle is never issued again, so a
    /// read through one finds its slot vacant, and `reclaimed` counts it.
    #[cfg(debug_assertions)]
    pub quarantine: bool,
    #[cfg(debug_assertions)]
    pub reclaimed: Cell<u64>,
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
pub(crate) fn word_at(bytes: &[u8], i: usize) -> Run<V> {
    let at = i.checked_mul(8).ok_or_else(type_error)?;
    let word = bytes.get(at..at + 8).ok_or_else(type_error)?;
    Ok(V::word(u64::from_le_bytes(word.try_into().unwrap())))
}
fn class(len: usize, external: bool) -> Option<usize> {
    if external {
        None
    } else {
        CLASSES.iter().position(|&s| len <= s)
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
            pages: vec![],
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
            #[cfg(debug_assertions)]
            quarantine: false,
            #[cfg(debug_assertions)]
            reclaimed: Cell::new(0),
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
    pub fn slot_charge(&self) -> usize {
        let len = self.entries.len();
        if self.releases_slots {
            let live: usize = self.live.iter().sum();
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
            let live: usize = self.live.iter().sum();
            self.entries.len().saturating_sub(live) * VACANT_SLOT
        } else {
            0
        }
    }
    /// After a sweep: from fuel schedule 6 the vacant slots after the last
    /// occupied one are released (no live or imaged handle is renumbered,
    /// and the free list keeps its order), and on every schedule each list
    /// keeps only the spare capacity a later sweep needs.
    pub(crate) fn release_vacant(&mut self, len: usize) {
        #[cfg(debug_assertions)]
        let len = if self.quarantine {
            self.entries.len()
        } else {
            len
        };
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
        {
            crate::counts::bump(&self.lookups[0], 1);
            self.note_reclaimed(id);
        }
        self.entries
            .get(id as usize)
            .and_then(Option::as_ref)
            .filter(|e| e.kind == kind)
    }
    /// Development only: counts a read through a handle whose slot is vacant.
    #[cfg(debug_assertions)]
    fn note_reclaimed(&self, id: u32) {
        if self.quarantine && self.entries.get(id as usize).is_none_or(Option::is_none) {
            crate::counts::bump(&self.reclaimed, 1);
        }
    }
    /// Length of a non-dictionary `K::Array` in one handle and page lookup.
    pub(super) fn dense_array_length(&self, v: V) -> Option<usize> {
        let id = v.handle_id(K::Array)?;
        let entry = self.entry_for(id, K::Array)?;
        if entry.elements == crate::ElementKind::Dictionary {
            return None;
        }
        Some(self.entry_bytes(entry).ok()?.len() / 8)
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
        {
            crate::counts::bump(&self.lookups[0], 1);
            self.note_reclaimed(id);
        }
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
    /// An optional kind probe can miss without creating a script exception.
    pub(super) fn optional_record_bytes(&self, v: V, kind: K) -> Option<&[u8]> {
        let entry = self.entry_for(v.handle_id(kind)?, kind)?;
        self.entry_bytes(entry).ok()
    }
    /// The bytes of a record of `kind`, with one table lookup.
    pub fn record_bytes(&self, v: V, kind: K) -> Run<&[u8]> {
        self.optional_record_bytes(v, kind).ok_or_else(type_error)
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
    fn location(&mut self, payload: Payload<'_>, old: Option<V>) -> Run<Location> {
        let len = payload.len();
        if let Payload::PlanText(s) = payload {
            self.committed = self.committed.checked_add(len).ok_or_else(oom)?;
            return Ok(Location::PlanText(s));
        }
        let Some(c) = class(len, matches!(payload, Payload::Buffer(_))) else {
            let committed = self.committed.checked_add(len).ok_or_else(oom)?;
            let spare = matches!(payload, Payload::SpareWords(..));
            let block = payload.into_large();
            self.committed = committed;
            return Ok(if spare {
                Location::Spare(block)
            } else {
                Location::Large(block)
            });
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
                        block: Arc::new([0; PAGE]),
                        class: c as u8,
                        next: 0,
                        live: 0,
                        occupied: [0; 16],
                        marked: [0; 16],
                    };
                    let id = if let Some(i) = self.pages.iter().position(Option::is_none) {
                        self.pages[i] = Some(p);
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
                    id
                }
            };
            (id, self.page(id)?.next)
        };
        let p = self
            .pages
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .ok_or_else(type_error)?;
        let start = slot as usize * CLASSES[c];
        payload.write(&mut Arc::make_mut(&mut p.block)[start..start + len]);
        if !same {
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
        Ok(Location::Small {
            page: id,
            slot,
            len: len as u16,
        })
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
        self.free_ids[c].reserve(self.live[c]);
        if c < CLASSES.len() {
            self.free[c].reserve(self.live[c])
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
        let loc = self.location(payload, old)?;
        let c = self.pool(&loc)?;
        self.live[c] += 1;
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
            if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                self.buffer_epoch = self.buffer_epoch.saturating_add(1);
            }
            self.live[self.pool(&old.loc)?] -= 1;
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
            *self.entries.get_mut(id as usize).ok_or_else(type_error)? = Some(entry);
            id
        } else {
            self.entries.push(Some(entry));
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
                let p = self.pages[page as usize].as_mut().ok_or_else(type_error)?;
                let start = slot as usize * CLASSES[p.class as usize];
                grow(&mut Arc::make_mut(&mut p.block)[start..]);
                self.entry_mut(v)?.loc = Location::Small {
                    page,
                    slot,
                    len: len as u16,
                };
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
    /// Pops one non-hole element from a non-dictionary `K::Array` in place
    /// when the shorter length remains valid for its slot class, invoking
    /// `pay` before mutating.
    pub(super) fn try_pop_dense_one(
        &mut self,
        id: u32,
        keep_length: bool,
        pay: impl FnOnce() -> Run<()>,
    ) -> Run<Option<V>> {
        #[cfg(debug_assertions)]
        crate::counts::bump(&self.lookups[0], 1);
        let Some(entry) = self
            .entries
            .get_mut(id as usize)
            .and_then(Option::as_mut)
            .filter(|e| e.kind == K::Array && e.elements != crate::ElementKind::Dictionary)
        else {
            return Ok(None);
        };
        match &mut entry.loc {
            Location::Small { page, slot, len } => {
                let old_len = *len as usize;
                if old_len == 0 {
                    pay()?;
                    return Ok(Some(V::UNDEFINED));
                }
                let new_len = old_len - 8;
                #[cfg(debug_assertions)]
                crate::counts::bump(&self.lookups[1], 1);
                let p = self
                    .pages
                    .get(*page as usize)
                    .and_then(Option::as_ref)
                    .ok_or_else(type_error)?;
                let c = p.class as usize;
                if c != 0 && new_len <= CLASSES[c - 1] {
                    return Ok(None);
                }
                let start = *slot as usize * CLASSES[c] + new_len;
                let value = V::word(u64::from_le_bytes(
                    p.block[start..start + 8].try_into().unwrap(),
                ));
                if value == V::HOLE || value.handle_id(K::Getter).is_some() {
                    return Ok(None);
                }
                pay()?;
                if !keep_length {
                    *len = new_len as u16;
                }
                Ok(Some(value))
            }
            Location::Spare(bytes) => {
                let cap = bytes.len() - SPARE_HEADER;
                let old_len = spare_used(bytes);
                if old_len == 0 {
                    pay()?;
                    return Ok(Some(V::UNDEFINED));
                }
                let new_len = old_len - 8;
                if new_len <= 4096 || new_len <= cap / 2 {
                    return Ok(None);
                }
                let value = V::word(u64::from_le_bytes(
                    bytes[SPARE_HEADER + new_len..SPARE_HEADER + old_len]
                        .try_into()
                        .unwrap(),
                ));
                if value == V::HOLE || value.handle_id(K::Getter).is_some() {
                    return Ok(None);
                }
                pay()?;
                spare_prefix(Arc::make_mut(bytes), new_len);
                Ok(Some(value))
            }
            Location::Large(_) | Location::PlanText(_) => Ok(None),
        }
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
        let entry = self.get(v)?;
        let (kind, loc) = (entry.kind, &entry.loc);
        let at = offset.checked_mul(8).ok_or_else(type_error)?;
        let end = at.checked_add(8).ok_or_else(type_error)?;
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
                let p = self
                    .pages
                    .get_mut(page as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(type_error)?;
                let base = slot as usize * CLASSES[p.class as usize];
                &mut Arc::make_mut(&mut p.block)[base..base + len as usize]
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
    /// Writes `count` words of `values` from word `offset` of a record of
    /// words other than an array or buffer, with one table lookup.
    pub(crate) fn write_words(
        &mut self,
        v: V,
        offset: usize,
        count: usize,
        values: impl Iterator<Item = V>,
    ) -> Run<()> {
        let entry = self.get(v)?;
        if matches!(entry.kind, K::Array | K::ArrayBuffer | K::TypedArray) {
            return Err(type_error());
        }
        let at = offset.checked_mul(8).ok_or_else(type_error)?;
        let end = count
            .checked_mul(8)
            .and_then(|n| n.checked_add(at))
            .ok_or_else(type_error)?;
        let bytes: &mut [u8] = match entry.loc {
            Location::PlanText(_) => return Err(type_error()),
            Location::Large(_) => {
                let Location::Large(b) = &mut self.entry_mut(v)?.loc else {
                    return Err(type_error());
                };
                Arc::make_mut(b)
            }
            Location::Spare(_) => {
                let Location::Spare(b) = &mut self.entry_mut(v)?.loc else {
                    return Err(type_error());
                };
                let used = spare_used(b);
                &mut Arc::make_mut(b)[SPARE_HEADER..SPARE_HEADER + used]
            }
            Location::Small { page, slot, len } => {
                let p = self
                    .pages
                    .get_mut(page as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(type_error)?;
                let base = slot as usize * CLASSES[p.class as usize];
                &mut Arc::make_mut(&mut p.block)[base..base + len as usize]
            }
        };
        let target = bytes.get_mut(at..end).ok_or_else(type_error)?;
        for (chunk, value) in target.chunks_exact_mut(8).zip(values) {
            chunk.copy_from_slice(&value.bits().to_le_bytes());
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
        if e.kind == K::ArrayBuffer {
            self.bounds.remove(&id);
        }
        if matches!(e.kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        }
        let c = self.pool(&e.loc)?;
        self.live[c] -= 1;
        self.release(e.loc, true)?;
        #[cfg(debug_assertions)]
        if self.quarantine {
            return Ok(());
        }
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
