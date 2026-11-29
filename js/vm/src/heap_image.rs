//! Empty bytes in a free slot have no meaning. Encode the allocator tables
//! and occupied slot prefixes, and rebuild page bitmaps without charging fuel.
use super::*;
use crate::heap::{Entry, Location, Page, CLASSES, PAGE};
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
            let Some(e) = e else {
                w.push(255);
                continue;
            };
            w.push(e.kind as u8);
            let bounds = self.bounds.get(&(id as u32)).copied().unwrap_or_default();
            let flags = u8::from(e.detached)
                | u8::from(e.host_backing) << 1
                | (e.elements as u8) << 2
                | u8::from(bounds.max.is_some()) << 5
                | u8::from(bounds.shared) << 6;
            w.push(flags);
            if let Some(max) = bounds.max {
                w.word(max);
            }
            match e.loc {
                Location::Spare(ref block) => {
                    w.push(3);
                    w.word((block.len() - heap::SPARE_HEADER) as u32);
                }
                Location::Large(_) => w.push(1),
                Location::PlanText(_) => w.push(2),
                Location::Small { page, slot, .. } => {
                    w.push(0);
                    w.word(page);
                    w.word(slot as u32)
                }
            }
            w.blob(self.bytes(V::handle(e.kind, id as u32)).unwrap());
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
                    occupied: [0; 16],
                    marked: [0; 16],
                })
            };
            h.page_blocks
                .push(page.as_ref().map(|_| Box::new([0u8; PAGE])));
            h.pages.push(page)
        }
        let count = r.word()? as usize;
        // Every slot is charged at least what a vacant one is; the table's
        // exact charge is checked once its slots are known.
        let least = if h.releases_slots {
            heap::VACANT_SLOT
        } else {
            heap::SLOT
        };
        require(
            count <= cap.saturating_sub(h.charge()) / least && count <= r.0.len(),
            "handle table length",
        )?;
        let table_charge = count * least + h.pages.len() * 320;
        for _ in 0..count {
            let k = r.byte()?;
            if k == 255 {
                h.entries.push(None);
                h.fast_locs.push(heap::FAST_SLOW);
                #[cfg(feature = "unsafe-fast")]
                h.raw_locs.push(heap::RawLoc::EMPTY);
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
            let loc = match r.byte()? {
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
                    let map = &mut p.occupied[slot as usize / 64];
                    require(*map & bit == 0, "duplicate slot")?;
                    *map |= bit;
                    p.live += 1;
                    let at = slot as usize * CLASSES[c];
                    h.page_blocks[page as usize].as_deref_mut().unwrap()[at..at + bytes.len()]
                        .copy_from_slice(bytes);
                    Location::Small {
                        page,
                        slot: slot as u16,
                        len: bytes.len() as u16,
                    }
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
                    Location::Large(Arc::from(bytes))
                }
                2 => {
                    let bytes = r.blob()?;
                    require(
                        kind == K::String
                            && bytes.len() <= cap.saturating_sub(table_charge + h.committed),
                        "shared text cap",
                    )?;
                    h.committed += bytes.len();
                    Location::PlanText(exact_plan::Str::from(
                        std::str::from_utf8(bytes).map_err(|_| invalid("plan text UTF-8"))?,
                    ))
                }
                3 => {
                    let capacity = r.word()? as usize;
                    let bytes = r.blob()?;
                    let physical = capacity
                        .checked_add(heap::SPARE_HEADER)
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
                    Location::Spare(heap::spare_block(capacity, bytes))
                }
                _ => return Err(invalid("location tag")),
            };
            h.live[h.pool(&loc).map_err(|_| invalid("slot pool"))?] += 1;
            h.live_total += 1;
            if bounds != BufferBounds::default() {
                require(
                    h.committed
                        .saturating_add(table_charge)
                        .saturating_add(h.bounds.len().saturating_add(1).saturating_mul(32))
                        <= cap,
                    "buffer bounds cap",
                )?;
                h.bounds.insert(h.entries.len() as u32, bounds);
            }
            let fast = match loc {
                Location::Small { page, slot, len } => {
                    let c = h.pages[page as usize].as_ref().unwrap().class as usize;
                    heap::pack_fast_loc(kind, page, slot as usize * CLASSES[c], len as usize)
                }
                _ => heap::FAST_SLOW,
            };
            #[cfg(feature = "unsafe-fast")]
            let raw = match loc {
                Location::Small { page, slot, len } => {
                    let c = h.pages[page as usize].as_ref().unwrap().class as usize;
                    let start = slot as usize * CLASSES[c];
                    let base = h.page_blocks[page as usize]
                        .as_deref_mut()
                        .unwrap()
                        .as_mut_ptr();
                    // SAFETY: decoded slot satisfies `start + len <= PAGE`.
                    heap::RawLoc {
                        ptr: unsafe { base.add(start) },
                        len,
                        kind: kind as u8,
                    }
                }
                _ => heap::RawLoc::EMPTY,
            };
            h.entries.push(Some(Entry {
                elements,
                kind,
                loc,
                detached: flag == 1,
                host_backing: flag == 2,
                marked: false,
                scanned: false,
            }));
            h.fast_locs.push(fast);
            #[cfg(feature = "unsafe-fast")]
            h.raw_locs.push(raw);
        }
        let mut seen = vec![false; count];
        for (class, ids) in h.free_ids.iter_mut().enumerate() {
            for _ in 0..r.word()? {
                let id = r.word()?;
                let i = id as usize;
                require(
                    i < count && !seen[i] && h.entries[i].is_none(),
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
                .all(|(e, free)| e.is_none() == free),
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
                require(
                    (p.marked[i] | p.occupied[i]) & bit == 0,
                    "duplicate free slot",
                )?;
                p.marked[i] |= bit;
                h.free[c].push((page, slot as u16))
            }
        }
        require(h.charge() <= cap, "heap charge cap")?;
        for p in h.pages.iter_mut().flatten() {
            require(
                p.live > 0
                    && p.live as u32 + p.marked.iter().map(|v| v.count_ones()).sum::<u32>()
                        == p.next as u32,
                "missing slot or empty page",
            )?;
            p.marked.fill(0)
        }
        Ok(h)
    }
}
use std::sync::Arc;
