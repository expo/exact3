//! Empty bytes in a free slot have no meaning. Encode the allocator tables
//! and occupied slot prefixes, and validate page bitmaps at decode without charging fuel.
use super::*;
use crate::heap::{
    Entry, External, Page, PageSlot, CLASSES, FLAG_DETACHED, FLAG_HOST_BACKING, FLAG_OCCUPIED,
    FLAG_SPARE, PAGE, SPARE_HEADER, STORAGE_RAW, STORAGE_SHARED,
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
}
