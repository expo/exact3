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
    pub block: Box<[u8; PAGE]>,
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
    PlanText(exact_plan::Str),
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
    #[cfg(test)]
    pub words_published: usize,
}
pub(crate) enum Payload<'a> {
    Bytes(&'a [u8]),
    PlanText(exact_plan::Str),
    Words(&'a [V]),
    Buffer(Arc<[u8]>),
}
impl Payload<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Bytes(b) => b.len(),
            Self::PlanText(s) => s.len(),
            Self::Words(w) => w.len().saturating_mul(8),
            Self::Buffer(b) => b.len(),
        }
    }
    fn write(&self, out: &mut [u8]) {
        match self {
            Self::Words(words) => {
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
        }
    }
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
            #[cfg(test)]
            words_published: 0,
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
                        Location::Large(block) => total.saturating_add(block.len()),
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
    /// Gives this heap its own copy of every large block it shares, so that
    /// no write in a turn copies one. A host-backed buffer stays shared; its
    /// first write pays for the copy.
    pub(crate) fn unshare_large(&mut self) {
        for entry in self.entries.iter_mut().flatten() {
            if let Location::Large(block) = &mut entry.loc {
                if !entry.host_backing && !block.is_empty() && Arc::strong_count(block) > 1 {
                    *block = Arc::from(&block[..]);
                }
            }
        }
    }
    pub fn charge(&self) -> usize {
        self.committed
            .saturating_add(self.entries.len().saturating_mul(64))
            .saturating_add(self.pages.len().saturating_mul(320))
            .saturating_add(self.bounds.len().saturating_mul(32))
    }
    pub fn get(&self, v: V) -> Run<&Entry> {
        let (k, id) = v.reference().ok_or_else(type_error)?;
        self.entry_for(id, k).ok_or_else(type_error)
    }
    pub(super) fn entry_for(&self, id: u32, kind: K) -> Option<&Entry> {
        self.entries
            .get(id as usize)
            .and_then(Option::as_ref)
            .filter(|e| e.kind == kind)
    }
    fn page(&self, id: u32) -> Run<&Page> {
        self.pages
            .get(id as usize)
            .and_then(Option::as_ref)
            .ok_or_else(type_error)
    }
    pub(crate) fn entry_mut(&mut self, v: V) -> Run<&mut Entry> {
        let (kind, id) = v.reference().ok_or_else(type_error)?;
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
            Location::Large(b) => &b,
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
        let ids = if old.is_none() && self.free_handle_classes == 0 {
            64
        } else {
            0
        };
        let credit = old
            .and_then(|v| self.get(v).ok())
            .and_then(|e| match &e.loc {
                Location::Large(b) => Some(b.len()),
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
            let block = payload.into_large();
            self.committed = committed;
            return Ok(Location::Large(block));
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
                        block: Box::new([0; PAGE]),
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
        payload.write(&mut p.block[start..start + len]);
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
            Location::Large(_) | Location::PlanText(_) => 14,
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
            Payload::Words(w) if kind == K::Array => w
                .iter()
                .copied()
                .map(crate::ElementKind::of)
                .max()
                .unwrap_or_default(),
            _ => Default::default(),
        };
        #[cfg(test)]
        if let Payload::Words(words) = &payload {
            self.words_published += words.len();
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
            Location::Large(b) => {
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
            Location::Small { page, slot, len } => {
                let p = self
                    .pages
                    .get_mut(page as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(type_error)?;
                let base = slot as usize * CLASSES[p.class as usize];
                &mut p.block[base..base + len as usize]
            }
        };
        bytes
            .get_mut(at..end)
            .ok_or_else(type_error)?
            .copy_from_slice(&value.bits().to_le_bytes());
        if matches!(kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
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
