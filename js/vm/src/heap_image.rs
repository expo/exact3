//! Empty bytes in a free slot have no meaning. Encode the allocator tables
//! and occupied slot prefixes, and validate page bitmaps at decode without charging fuel.
use super::*;
use crate::heap::{
    class_of, Entry, External, Page, PageSlot, CLASSES, FLAG_DETACHED, FLAG_HOST_BACKING,
    FLAG_OCCUPIED, FLAG_SPARE, PAGE, SIDE_GROW_CAP, SPARE_HEADER, STORAGE_BYTE, STORAGE_RAW,
    STORAGE_SHARED, STORAGE_WORD,
};
use std::{ptr, sync::Arc};
use wire::*;

impl Heap {
    pub(crate) fn encode(&self, w: &mut Vec<u8>) {
        w.word(self.pages.len() as u32);
        for p in &self.pages {
            if let Some(p) = p {
                w.push(p.class);
                w.word(p.next as u32)
            } else {
                w.push(255)
            }
        }
        w.word(self.entries.len() as u32);
        for (id, e) in self.entries.iter().enumerate() {
            if !e.occupied() {
                w.push(255);
                continue;
            }
            let id32 = id as u32;
            w.push(e.kind as u8);
            let bounds = self.bounds.get(&id32).copied().unwrap_or_default();
            let flags = u8::from(e.detached())
                | u8::from(e.host_backing()) << 1
                | (e.elements as u8) << 2
                | u8::from(bounds.max.is_some()) << 5
                | u8::from(bounds.shared) << 6;
            w.push(flags);
            if let Some(max) = bounds.max {
                w.word(max);
            }
            if e.is_small_arena() {
                let ps = self.page_slots[id];
                w.push(0);
                w.word(ps.page);
                w.word(ps.slot as u32);
            } else {
                match self.external.get(&id32).expect("external owner") {
                    External::Raw(raw) if e.is_spare() => {
                        w.push(3);
                        w.word(raw.cap() as u32);
                    }
                    External::Raw(_) | External::Shared(_) => w.push(1),
                    External::PlanText(_) => w.push(2),
                }
            }
            w.blob(self.slice_by_id(id32));
        }
        for ids in &self.free_ids {
            w.word(ids.len() as u32);
            for &id in ids {
                w.word(id)
            }
        }
        for list in &self.free {
            w.word(list.len() as u32);
            for &(p, s) in list {
                w.word(p);
                w.word(s as u32)
            }
        }
    }

    /// Decodes a heap written under fuel schedule `schedule`, pricing each
    /// retained handle slot and page as the runtime charges them.
    pub(crate) fn decode(
        r: &mut Reader<'_>,
        limits: Limits,
        version: u32,
        schedule: u32,
    ) -> Checked<Self> {
        let mut h = Heap::new(limits.snapshot_holder_bytes);
        h.releases_slots = schedule >= 6;
        let cap = limits.heap_bytes;
        let count = r.word()? as usize;
        require(
            count <= cap / 320 && count <= r.0.len(),
            "page table length",
        )?;
        // Transient per-page slot bitmaps used only to validate decoded slot uniqueness.
        let mut page_bits: Vec<([u64; 16], [u64; 16])> = Vec::with_capacity(count);
        for id in 0..count {
            let class = r.byte()?;
            let page = if class == 255 {
                None
            } else {
                let c = class as usize;
                require(c < CLASSES.len(), "invalid size class")?;
                let n = r.word()? as usize;
                require(n > 0 && n <= PAGE / CLASSES[c], "page frontier")?;
                require(
                    h.committed.saturating_add(PAGE) <= cap.saturating_sub(count * 320),
                    "page cap",
                )?;
                if n < PAGE / CLASSES[c] {
                    require(
                        h.open[c].replace(id as u32).is_none(),
                        "duplicate open page",
                    )?
                }
                h.committed = h
                    .committed
                    .checked_add(PAGE)
                    .ok_or_else(|| invalid("committed bytes"))?;
                Some(Page {
                    class,
                    next: n as u16,
                    live: 0,
                })
            };
            if page.is_none() {
                h.free_pages += 1;
            }
            h.pages.push(page);
            page_bits.push(([0; 16], [0; 16]));
        }
        let count = r.word()? as usize;
        let least = if h.releases_slots {
            heap::VACANT_SLOT
        } else {
            heap::SLOT
        };
        h.sync_cached();
        require(
            count <= cap.saturating_sub(h.charge()) / least && count <= r.0.len(),
            "handle table length",
        )?;
        let table_charge = count * least + h.pages.len() * 320;
        for id in 0..count {
            let k = r.byte()?;
            if k == 255 {
                h.entries.push(Entry::VACANT);
                h.ptrs.push(ptr::null_mut());
                h.page_slots.push(PageSlot::NONE);
                continue;
            }
            let kind = K::decode(k).ok_or_else(|| invalid("handle kind"))?;
            let flags = r.byte()?;
            let bounds = BufferBounds {
                max: (flags & 32 != 0).then(|| r.word()).transpose()?,
                shared: flags & 64 != 0,
            };
            require(
                flags & 128 == 0
                    && (bounds == BufferBounds::default()
                        || version >= 17 && kind == K::ArrayBuffer),
                "buffer bounds",
            )?;
            let flags = flags & 31;
            let elements = match flags >> 2 {
                0 => ElementKind::PackedInt,
                1 => ElementKind::PackedDouble,
                2 => ElementKind::PackedValue,
                3 => ElementKind::Holey,
                4 => ElementKind::Dictionary,
                _ => return Err(invalid("element kind")),
            };
            require(
                kind == K::Array || flags >> 2 == 0,
                "element kind on non-array",
            )?;
            let flag = flags & 3;
            require(
                flag <= 2 && (flag == 0 || kind == K::ArrayBuffer),
                "detached flag",
            )?;
            let mut entry_flags = FLAG_OCCUPIED
                | if flag == 1 { FLAG_DETACHED } else { 0 }
                | if flag == 2 { FLAG_HOST_BACKING } else { 0 };
            let id32 = id as u32;
            let (ptr, len, side_tables, ps, pool) = match r.byte()? {
                0 => {
                    let page = r.word()?;
                    let slot = r.word()?;
                    let bytes = r.blob()?;
                    let p = h
                        .pages
                        .get_mut(page as usize)
                        .and_then(Option::as_mut)
                        .ok_or_else(|| invalid("slot page"))?;
                    let c = p.class as usize;
                    require(
                        kind != K::ArrayBuffer
                            && slot < (p.next as u32)
                            && bytes.len() <= CLASSES[c]
                            && (c == 0 || bytes.len() > CLASSES[c - 1]),
                        "slot layout",
                    )?;
                    let bit = 1 << (slot % 64);
                    let map = &mut page_bits[page as usize].0[slot as usize / 64];
                    require(*map & bit == 0, "duplicate slot")?;
                    *map |= bit;
                    p.live += 1;
                    let is_byte_kind = matches!(kind, K::String | K::BigInt | K::ArrayBuffer);
                    let (ptr, storage, grow_bit) =
                        h.decode_small_bytes(kind, bytes, c, is_byte_kind);
                    entry_flags |= storage;
                    (
                        ptr,
                        bytes.len() as u32,
                        grow_bit | ((c as u8) << 4),
                        PageSlot {
                            page,
                            slot: slot as u16,
                            class: c as u8,
                            _pad: 0,
                        },
                        c,
                    )
                }
                1 => {
                    let bytes = r.blob()?;
                    require(
                        kind == K::ArrayBuffer || bytes.len() > 4096,
                        "small record outside page",
                    )?;
                    require(
                        flag != 1 || bytes.is_empty() && !bounds.shared,
                        "detached backing",
                    )?;
                    require(
                        bounds.max.is_none_or(|max| bytes.len() <= max as usize),
                        "buffer byte length",
                    )?;
                    require(
                        bytes.len() <= cap.saturating_sub(table_charge + h.committed),
                        "large record cap",
                    )?;
                    h.committed = h
                        .committed
                        .checked_add(bytes.len())
                        .ok_or_else(|| invalid("committed bytes"))?;
                    let is_byte_kind = matches!(kind, K::String | K::BigInt | K::ArrayBuffer);
                    let ext = if is_byte_kind {
                        entry_flags |= STORAGE_SHARED;
                        External::Shared(Arc::from(bytes))
                    } else {
                        entry_flags |= STORAGE_RAW;
                        h.decode_raw_block(bytes, bytes.len())
                    };
                    let ptr = ext.data_ptr();
                    h.external.insert(id32, ext);
                    (ptr, bytes.len() as u32, 14 << 4, PageSlot::NONE, 14)
                }
                2 => {
                    let bytes = r.blob()?;
                    require(
                        kind == K::String
                            && bytes.len() <= cap.saturating_sub(table_charge + h.committed),
                        "shared text cap",
                    )?;
                    h.committed += bytes.len();
                    let s = exact_plan::Str::from(
                        std::str::from_utf8(bytes).map_err(|_| invalid("plan text UTF-8"))?,
                    );
                    let ext = External::PlanText(s);
                    let ptr = ext.data_ptr();
                    h.external.insert(id32, ext);
                    entry_flags |= STORAGE_SHARED;
                    (ptr, bytes.len() as u32, 14 << 4, PageSlot::NONE, 14)
                }
                3 => {
                    let capacity = r.word()? as usize;
                    let bytes = r.blob()?;
                    let physical = capacity
                        .checked_add(SPARE_HEADER)
                        .ok_or_else(|| invalid("reserved word capacity"))?;
                    require(
                        version >= 18
                            && matches!(kind, K::Array | K::Object)
                            && bytes.len() > 4096
                            && bytes.len() <= capacity
                            && bytes.len().is_multiple_of(8)
                            && capacity.is_power_of_two()
                            && bytes.len() > capacity / 2
                            && physical <= cap.saturating_sub(table_charge + h.committed),
                        "reserved word capacity",
                    )?;
                    h.committed += physical;
                    let ext = h.decode_raw_block(bytes, capacity);
                    let ptr = ext.data_ptr();
                    h.external.insert(id32, ext);
                    entry_flags |= STORAGE_RAW | FLAG_SPARE;
                    (ptr, bytes.len() as u32, 14 << 4, PageSlot::NONE, 14)
                }
                _ => return Err(invalid("location tag")),
            };
            h.live[pool] += 1;
            h.total_live += 1;
            if bounds != BufferBounds::default() {
                require(
                    h.committed
                        .saturating_add(table_charge)
                        .saturating_add(h.bounds.len().saturating_add(1).saturating_mul(32))
                        <= cap,
                    "buffer bounds cap",
                )?;
                h.bounds.insert(id32, bounds);
            }
            h.ptrs.push(ptr);
            h.page_slots.push(ps);
            h.entries.push(Entry {
                len,
                kind,
                elements,
                flags: entry_flags,
                side_tables,
            });
        }
        let mut seen = vec![false; count];
        for (class, ids) in h.free_ids.iter_mut().enumerate() {
            for _ in 0..r.word()? {
                let id = r.word()?;
                let i = id as usize;
                require(
                    i < count && !seen[i] && !h.entries[i].occupied(),
                    "free handle",
                )?;
                seen[i] = true;
                ids.push(id);
            }
            if !ids.is_empty() {
                h.free_handle_classes |= 1 << class;
            }
        }
        require(
            h.entries
                .iter()
                .zip(seen)
                .all(|(e, free)| !e.occupied() == free),
            "free handle count",
        )?;
        for c in 0..CLASSES.len() {
            for _ in 0..r.word()? {
                let page = r.word()?;
                let slot = r.word()?;
                let p = h
                    .pages
                    .get_mut(page as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| invalid("free slot page"))?;
                require(
                    p.class as usize == c && slot < (p.next as u32),
                    "free slot class or index",
                )?;
                let bit = 1 << (slot % 64);
                let i = slot as usize / 64;
                let (occ, marked) = &mut page_bits[page as usize];
                require((marked[i] | occ[i]) & bit == 0, "duplicate free slot")?;
                marked[i] |= bit;
                h.free[c].push((page, slot as u16))
            }
        }
        h.sync_cached();
        require(h.charge() <= cap, "heap charge cap")?;
        for (idx, p) in h.pages.iter().enumerate() {
            if let Some(p) = p {
                let free_count: u32 = page_bits[idx].1.iter().map(|v| v.count_ones()).sum();
                require(
                    p.live > 0 && p.live as u32 + free_count == p.next as u32,
                    "missing slot or empty page",
                )?;
            }
        }
        Ok(h)
    }

    /// Encodes an H1 arena-mode heap (image version 22, arena ABI 3):
    /// flat handle table + live word/byte/external records, zero logical pages.
    pub fn encode_v22(&self, w: &mut Vec<u8>) {
        debug_assert!(self.arena_mode);
        w.word(self.entries.len() as u32);
        for (id, entry) in self.entries.iter().enumerate() {
            if !entry.occupied() {
                w.push(255);
                continue;
            }
            let id32 = id as u32;
            w.push(entry.kind as u8);
            let mut wire_flags = 0u8;
            if entry.detached() {
                wire_flags |= 1 << 0;
            }
            if entry.host_backing() {
                wire_flags |= 1 << 1;
            }
            if entry.is_spare() {
                wire_flags |= 1 << 2;
            }
            if entry.has_grow_cap() {
                wire_flags |= 1 << 3;
            }
            w.push(wire_flags);
            w.push(entry.elements as u8);
            if entry.kind == K::ArrayBuffer {
                let bounds = self.bounds.get(&id32).copied().unwrap_or_default();
                let mut bflags = u8::from(bounds.shared);
                if bounds.max.is_some() {
                    bflags |= 2;
                }
                w.push(bflags);
                if let Some(max) = bounds.max {
                    w.word(max);
                }
            }
            let slice = self.slice_by_id(id32);
            match entry.storage() {
                STORAGE_WORD => {
                    w.push(0);
                    if entry.has_grow_cap() {
                        w.push(entry.cap_class() as u8);
                    }
                    w.blob(slice);
                }
                STORAGE_BYTE => {
                    w.push(1);
                    w.blob(slice);
                }
                STORAGE_RAW => {
                    w.push(2);
                    let cap = match self.external.get(&id32) {
                        Some(External::Raw(raw)) => raw.cap(),
                        _ => unreachable!(),
                    };
                    w.word(cap as u32);
                    w.blob(slice);
                }
                STORAGE_SHARED => {
                    if matches!(self.external.get(&id32), Some(External::PlanText(_))) {
                        w.push(4);
                    } else {
                        w.push(3);
                    }
                    w.blob(slice);
                }
                _ => unreachable!(),
            }
        }
        w.word(self.free_ids[0].len() as u32);
        for &id in &self.free_ids[0] {
            w.word(id);
        }
    }

    /// Decodes an H1 arena-mode heap (image version 22, arena ABI 3).
    pub fn decode_v22(r: &mut Reader, limits: Limits) -> Checked<Self> {
        let cap = limits.heap_bytes;
        let mut h = Self::new(limits.snapshot_holder_bytes);
        h.arena_mode = true;
        h.releases_slots = true;
        let count = r.word()? as usize;
        require(count <= r.0.len(), "handle table length")?;
        h.ptrs.reserve(count);
        h.entries.reserve(count);
        for id in 0..count {
            let k = r.byte()?;
            if k == 255 {
                h.entries.push(Entry::VACANT);
                h.ptrs.push(ptr::null_mut());
                continue;
            }
            let kind = K::decode(k).ok_or_else(|| invalid("handle kind"))?;
            let wire_flags = r.byte()?;
            require(wire_flags & !0x0f == 0, "handle flags")?;
            let detached = wire_flags & 1 != 0;
            let host_backing = wire_flags & 2 != 0;
            let is_spare = wire_flags & 4 != 0;
            let has_grow = wire_flags & 8 != 0;
            require(!detached || kind == K::ArrayBuffer, "detached non-buffer")?;
            require(
                !host_backing || kind == K::ArrayBuffer,
                "host backing non-buffer",
            )?;
            let elements = match r.byte()? {
                0 => ElementKind::PackedInt,
                1 => ElementKind::PackedDouble,
                2 => ElementKind::PackedValue,
                3 => ElementKind::Holey,
                4 => ElementKind::Dictionary,
                _ => return Err(invalid("array element kind")),
            };
            require(
                kind == K::Array || elements == Default::default(),
                "non-array element kind",
            )?;
            let bounds = if kind == K::ArrayBuffer {
                let bflags = r.byte()?;
                require(bflags <= 3, "buffer bounds flags")?;
                let shared = bflags & 1 != 0;
                let max = if bflags & 2 != 0 {
                    Some(r.word()?)
                } else {
                    None
                };
                require(!shared || max.is_some(), "shared buffer max length")?;
                require(!detached || !shared, "detached shared buffer")?;
                BufferBounds { max, shared }
            } else {
                BufferBounds::default()
            };
            let id32 = id as u32;
            let mut entry_flags = FLAG_OCCUPIED;
            if detached {
                entry_flags |= FLAG_DETACHED;
            }
            if host_backing {
                entry_flags |= FLAG_HOST_BACKING;
            }
            if is_spare {
                entry_flags |= FLAG_SPARE;
            }
            let tag = r.byte()?;
            let (ptr, len, side_tables) = match tag {
                0 => {
                    let cap_class = if has_grow {
                        let c = r.byte()? as usize;
                        require(c < CLASSES.len(), "arena grow class")?;
                        Some(c)
                    } else {
                        None
                    };
                    let bytes = r.blob()?;
                    require(
                        bytes.len() <= 4096 && bytes.len().is_multiple_of(8),
                        "arena word record",
                    )?;
                    let c = cap_class.unwrap_or_else(|| class_of(bytes.len()).unwrap_or(0));
                    let alloc_bytes = if has_grow {
                        require(bytes.len() <= CLASSES[c], "arena grow cap")?;
                        CLASSES[c]
                    } else {
                        bytes.len()
                    };
                    let ptr = h.decode_arena_bytes(bytes, alloc_bytes, false);
                    entry_flags |= STORAGE_WORD;
                    let side = (if has_grow { SIDE_GROW_CAP } else { 0 }) | ((c as u8) << 4);
                    (ptr, bytes.len() as u32, side)
                }
                1 => {
                    let bytes = r.blob()?;
                    require(bytes.len() <= 4096, "arena byte record")?;
                    let ptr = h.decode_arena_bytes(bytes, bytes.len(), true);
                    entry_flags |= STORAGE_BYTE;
                    let c = class_of(bytes.len()).unwrap_or(0);
                    (ptr, bytes.len() as u32, (c as u8) << 4)
                }
                2 => {
                    let capacity = r.word()? as usize;
                    let bytes = r.blob()?;
                    require(
                        bytes.len() <= capacity && bytes.len().is_multiple_of(8),
                        "raw block length",
                    )?;
                    let physical = capacity
                        .checked_add(if is_spare { SPARE_HEADER } else { 0 })
                        .ok_or_else(|| invalid("raw block cap"))?;
                    h.committed = h
                        .committed
                        .checked_add(physical)
                        .ok_or_else(|| invalid("committed bytes"))?;
                    let ext = h.decode_raw_block(bytes, capacity);
                    let ptr = ext.data_ptr();
                    h.external.insert(id32, ext);
                    entry_flags |= STORAGE_RAW;
                    (ptr, bytes.len() as u32, 14 << 4)
                }
                3 => {
                    let bytes = r.blob()?;
                    require(!detached || bytes.is_empty(), "detached backing")?;
                    require(
                        bounds.max.is_none_or(|max| bytes.len() <= max as usize),
                        "buffer byte length",
                    )?;
                    h.committed = h
                        .committed
                        .checked_add(bytes.len())
                        .ok_or_else(|| invalid("committed bytes"))?;
                    let ext = External::Shared(Arc::from(bytes));
                    let ptr = ext.data_ptr();
                    h.external.insert(id32, ext);
                    entry_flags |= STORAGE_SHARED;
                    (ptr, bytes.len() as u32, 14 << 4)
                }
                4 => {
                    let bytes = r.blob()?;
                    require(kind == K::String, "shared text kind")?;
                    h.committed = h
                        .committed
                        .checked_add(bytes.len())
                        .ok_or_else(|| invalid("committed bytes"))?;
                    let s = exact_plan::Str::from(
                        std::str::from_utf8(bytes).map_err(|_| invalid("plan text UTF-8"))?,
                    );
                    let ext = External::PlanText(s);
                    let ptr = ext.data_ptr();
                    h.external.insert(id32, ext);
                    entry_flags |= STORAGE_SHARED;
                    (ptr, bytes.len() as u32, 14 << 4)
                }
                _ => return Err(invalid("arena storage tag")),
            };
            h.total_live += 1;
            if bounds != BufferBounds::default() {
                h.bounds.insert(id32, bounds);
            }
            h.ptrs.push(ptr);
            h.entries.push(Entry {
                len,
                kind,
                elements,
                flags: entry_flags,
                side_tables,
            });
            require(h.charge() <= cap, "heap charge cap")?;
        }
        let mut seen = vec![false; count];
        let free_n = r.word()? as usize;
        require(free_n <= count, "free handle count")?;
        for _ in 0..free_n {
            let id = r.word()?;
            let i = id as usize;
            require(
                i < count && !seen[i] && !h.entries[i].occupied(),
                "free handle",
            )?;
            seen[i] = true;
            h.free_ids[0].push(id);
        }
        require(
            h.entries
                .iter()
                .zip(seen)
                .all(|(e, free)| !e.occupied() == free),
            "free handle count",
        )?;
        h.sync_cached();
        require(h.charge() <= cap, "heap charge cap")?;
        Ok(h)
    }
}
