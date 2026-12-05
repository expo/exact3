use super::*;

impl Heap {
    /// Raw template region bytes `[0..template_ptr]` for `IBS0` snapshot serialization.
    ///
    /// @ref LLP 0003#5-relocatable-offset32-snapshots-cratesibex-vmsrcsnapshotrs — template region export
    pub fn template_snapshot(&self) -> &[u8] {
        unsafe { core::slice::from_raw_parts(self.cage.base_ptr(), self.template_ptr as usize) }
    }

    /// Starting offset of the specified old semi-space (`old_b_start` if `old_in_b`, else `old_a_start`).
    pub fn old_start_for(&self, old_in_b: bool) -> u32 {
        if old_in_b {
            self.old_b_start
        } else {
            self.old_a_start
        }
    }

    /// Active old semi-space snapshot `(old_start, old_in_b, bytes)` (call after `collect_major`).
    ///
    /// @ref LLP 0003#5-relocatable-offset32-snapshots-cratesibex-vmsrcsnapshotrs — compacted old-gen export
    pub fn old_space_snapshot(&self) -> (u32, bool, &[u8]) {
        let start = self.active_old_start();
        let len = (self.old_ptr - start) as usize;
        let bytes =
            unsafe { core::slice::from_raw_parts(self.cage.base_ptr().add(start as usize), len) };
        (start, self.old_in_b, bytes)
    }

    /// External payload table for `IBS0` snapshot serialization.
    pub fn externals_ref(&self) -> &[ExternalPayload] {
        &self.externals
    }

    /// Zero out every live `TypedArrayCell` viewing `ab_ptr` across template, nursery, and active old space.
    pub fn detach_typed_arrays_for_buffer(&mut self, ab_ptr: HeapPtr32) {
        let base = self.cage.base_ptr();
        let old_start = if self.old_in_b {
            self.old_b_start
        } else {
            self.old_a_start
        };
        for (start, end) in [
            (8u32, self.template_ptr),
            (self.nursery_start, self.nursery_ptr),
            (old_start, self.old_ptr),
        ] {
            let mut off = start;
            while off < end {
                let p = unsafe { base.add(off as usize) };
                let hdr = unsafe { *(p as *const CellHeader) };
                let sz = unsafe { cell_byte_size(p) };
                if hdr.kind() == Some(CellKind::TypedArray) {
                    let ta = unsafe { &mut *(p as *mut TypedArrayCell) };
                    if ta.buffer == ab_ptr {
                        ta.header = CellHeader::new(CellKind::TypedArray, 0, hdr.aux(), 0);
                        ta.byte_offset = 0;
                        ta.byte_len = 0;
                        ta.data_ptr = core::ptr::null_mut();
                    }
                }
                off += align8(sz) as u32;
            }
        }
    }

    /// Update every live `TypedArrayCell` viewing resizable `ab_ptr` after `ArrayBuffer.prototype.resize`.
    /// Auto-length views (`FLAG_COW` set on `TypedArrayCell`) track `(new_byte_len - byte_offset) / elem_size`;
    /// fixed-length views become out-of-bounds (`header.extra = 0`) when `byte_offset + byte_len > new_byte_len`
    /// and come back into bounds (`header.extra = byte_len / elem_size`) if grown again.
    pub fn resize_typed_arrays_for_buffer(&mut self, ab_ptr: HeapPtr32, new_byte_len: u32) {
        let base = self.cage.base_ptr();
        let old_start = if self.old_in_b {
            self.old_b_start
        } else {
            self.old_a_start
        };
        for (start, end) in [
            (8u32, self.template_ptr),
            (self.nursery_start, self.nursery_ptr),
            (old_start, self.old_ptr),
        ] {
            let mut off = start;
            while off < end {
                let p = unsafe { base.add(off as usize) };
                let hdr = unsafe { *(p as *const CellHeader) };
                let sz = unsafe { cell_byte_size(p) };
                if hdr.kind() == Some(CellKind::TypedArray) {
                    let ta = unsafe { &mut *(p as *mut TypedArrayCell) };
                    if ta.buffer == ab_ptr && !ta.data_ptr.is_null() {
                        let elem_size: u32 = match hdr.aux() {
                            0 | 1 | 2 => 1,
                            3 | 4 => 2,
                            5 | 6 | 7 => 4,
                            _ => 8,
                        };
                        let is_auto = (hdr.flags() & crate::FLAG_COW) != 0;
                        let new_elem_len = if is_auto {
                            if ta.byte_offset > new_byte_len {
                                ta.byte_len = 0;
                                0
                            } else {
                                let el = (new_byte_len - ta.byte_offset) / elem_size;
                                ta.byte_len = el * elem_size;
                                el
                            }
                        } else if (ta.byte_offset as u64) + (ta.byte_len as u64)
                            > (new_byte_len as u64)
                        {
                            0
                        } else {
                            ta.byte_len / elem_size
                        };
                        ta.header.extra = new_elem_len;
                    }
                }
                off += align8(sz) as u32;
            }
        }
    }

    /// Walk all live cells in template `[8..template_ptr)` and active old semi-space `[old_start..old_ptr)`.
    pub fn for_each_live_cell<F: FnMut(HeapPtr32, CellHeader, *const u8)>(&self, mut f: F) {
        let base = self.cage.base_ptr();
        for (start, end) in [
            (8u32, self.template_ptr),
            (self.active_old_start(), self.old_ptr),
        ] {
            let mut off = start;
            while off < end {
                let p = unsafe { base.add(off as usize) };
                let hdr = unsafe { *(p as *const CellHeader) };
                let sz = unsafe { cell_byte_size(p) };
                f(HeapPtr32::new(off), hdr, p);
                off += align8(sz) as u32;
            }
        }
    }

    /// Restore compacted `IBS0` regions into this heap and rebind all raw `data_ptr` fields.
    ///
    /// @ref LLP 0003#5-relocatable-offset32-snapshots-cratesibex-vmsrcsnapshotrs — snapshot restore & pointer rebinding
    pub fn restore_snapshot_regions(
        &mut self,
        template: &[u8],
        old_in_b: bool,
        old_bytes: &[u8],
        externals: Vec<ExternalPayload>,
    ) -> Result<(), OutOfMemory> {
        let old_start = if old_in_b {
            self.old_b_start
        } else {
            self.old_a_start
        };
        self.restore_regions_inner(template, old_in_b, old_start, old_bytes, externals, None)
    }

    /// In-place zero-`mmap` reset from a `RealmTemplate`, relocating old-gen offsets if geometry differs.
    ///
    /// @ref LLP 0006.001#3-native-lockdown--fast-pooled-realmtemplate-reset-replacing-preludejs-shims--per-call-mmap — zero-mmap reset
    pub fn restore_template_regions(
        &mut self,
        template: &[u8],
        saved_old_start: u32,
        old_bytes: &[u8],
        externals: Vec<ExternalPayload>,
    ) -> Result<(), OutOfMemory> {
        let dst = self.old_a_start;
        let reloc = (saved_old_start != dst).then_some(saved_old_start);
        self.restore_regions_inner(template, false, dst, old_bytes, externals, reloc)
    }

    fn restore_regions_inner(
        &mut self,
        template: &[u8],
        old_in_b: bool,
        old_start: u32,
        old_bytes: &[u8],
        externals: Vec<ExternalPayload>,
        relocate_from: Option<u32>,
    ) -> Result<(), OutOfMemory> {
        if self.poisoned
            || template.len() > TEMPLATE_END as usize
            || old_bytes.len() > self.old_space_size as usize
        {
            return Err(OutOfMemory);
        }
        assert!(
            (template.len() & 7) == 0 && (old_bytes.len() & 7) == 0,
            "snapshot regions must be 8-byte aligned"
        );
        let ext_bytes: usize = externals
            .iter()
            .filter(|e| e.live)
            .map(|e| e.data.len())
            .sum();
        if template.len() + old_bytes.len() + ext_bytes > self.max_heap_bytes {
            return Err(OutOfMemory);
        }
        unsafe {
            let base = self.cage.base_ptr();
            core::ptr::copy_nonoverlapping(template.as_ptr(), base, template.len());
            core::ptr::copy_nonoverlapping(
                old_bytes.as_ptr(),
                base.add(old_start as usize),
                old_bytes.len(),
            );
        }
        self.template_ptr = template.len() as u32;
        self.old_in_b = old_in_b;
        self.old_ptr = old_start + old_bytes.len() as u32;
        self.old_limit = old_start + self.old_space_size;
        self.nursery_ptr = self.nursery_start;
        self.remembered.clear();
        self.host_arena = None;
        self.aux_bytes = 0;
        self.externals = externals;
        self.external_bytes = ext_bytes;
        if let Some(src_start) = relocate_from {
            let src_end = src_start + old_bytes.len() as u32;
            let base = self.cage.base_ptr();
            let mut reloc = RelocateVisitor {
                src_start,
                src_end,
                dst_start: old_start,
            };
            for (start, end) in [(8u32, self.template_ptr), (old_start, self.old_ptr)] {
                let mut off = start;
                while off < end {
                    let p = unsafe { base.add(off as usize) };
                    let sz = unsafe { cell_byte_size(p) };
                    unsafe { scan_cell_pointers(base, HeapPtr32::new(off), &mut reloc) };
                    off += align8(sz) as u32;
                }
            }
        }
        if !self.externals.is_empty() {
            self.rebind_external_ptrs()?;
        }
        Ok(())
    }

    pub fn rebind_external_ptrs(&mut self) -> Result<(), OutOfMemory> {
        let base = self.cage.base_ptr();
        let old_start = self.active_old_start();
        let ranges = [(8u32, self.template_ptr), (old_start, self.old_ptr)];
        // Pass 1: rebind StringExternal, ArrayBuffer, and external BigInt cells from ext_id.
        for &(start, end) in &ranges {
            let mut off = start;
            while off < end {
                let p = unsafe { base.add(off as usize) };
                let hdr = unsafe { *(p as *const CellHeader) };
                let sz = unsafe { cell_byte_size(p) };
                match hdr.kind() {
                    Some(CellKind::StringExternal) if (hdr.flags() & FLAG_EXTERNAL) != 0 => {
                        let cell = unsafe { &mut *(p as *mut StringExternalCell) };
                        let ext = self
                            .externals
                            .get(cell.ext_id as usize)
                            .filter(|e| e.live)
                            .ok_or(OutOfMemory)?;
                        cell.data_ptr = ext.data.as_ptr();
                    }
                    Some(CellKind::ArrayBuffer) if (hdr.flags() & FLAG_EXTERNAL) != 0 => {
                        let cell = unsafe { &mut *(p as *mut ArrayBufferCell) };
                        let ext = self
                            .externals
                            .get_mut(cell.ext_id as usize)
                            .filter(|e| e.live)
                            .ok_or(OutOfMemory)?;
                        cell.data_ptr = ext.data.as_mut_ptr();
                    }
                    Some(CellKind::BigInt) if (hdr.flags() & FLAG_EXTERNAL) != 0 => {
                        let cell = unsafe { &mut *(p as *mut BigIntCell) };
                        let ext = self
                            .externals
                            .get(cell.inline_i64 as u32 as usize)
                            .filter(|e| e.live)
                            .ok_or(OutOfMemory)?;
                        cell.data_ptr = ext.data.as_ptr();
                    }
                    _ => {}
                }
                off += align8(sz) as u32;
            }
        }
        // Pass 2: rebind TypedArray cached data_ptr from its rebound ArrayBuffer.
        for &(start, end) in &ranges {
            let mut off = start;
            while off < end {
                let p = unsafe { base.add(off as usize) };
                let hdr = unsafe { *(p as *const CellHeader) };
                let sz = unsafe { cell_byte_size(p) };
                if hdr.kind() == Some(CellKind::TypedArray) {
                    let ta = unsafe { &mut *(p as *mut TypedArrayCell) };
                    if !ta.buffer.is_null() {
                        let ab = unsafe {
                            &*(base.add(ta.buffer.raw() as usize) as *const ArrayBufferCell)
                        };
                        ta.data_ptr = if ab.data_ptr.is_null() {
                            core::ptr::null_mut()
                        } else {
                            unsafe { ab.data_ptr.add(ta.byte_offset as usize) }
                        };
                    }
                }
                off += align8(sz) as u32;
            }
        }
        Ok(())
    }
}

pub trait SlotVisitor {
    fn visit_ptr(&mut self, slot: &mut HeapPtr32);
    fn visit_value(&mut self, slot: &mut Value) {
        if let Some(mut p) = slot.as_ptr()
            && !p.is_null()
        {
            let tag = slot.raw() & ibex_value::PTAG_MASK;
            self.visit_ptr(&mut p);
            *slot = Value(tag | (p.raw() as u64));
        }
    }
    fn visit_small_value(&mut self, slot: &mut SmallValue) {
        if let Some(mut p) = slot.as_ptr()
            && !p.is_null()
        {
            let tag = slot.tag();
            self.visit_ptr(&mut p);
            *slot = SmallValue(p.raw() | tag);
        }
    }
}

pub trait RootVisitor {
    fn visit_roots(&mut self, visitor: &mut dyn SlotVisitor);
    fn begin_major_gc(&mut self) {}
    fn on_live_native_fn(
        &mut self,
        _builtin_id: u32,
        _bound_cap: &mut u32,
        _visitor: &mut dyn SlotVisitor,
    ) {
    }
    fn on_live_host_cap(&mut self, _slot: u32, _aux: u16) {}
    fn finish_major_gc(&mut self, _commit: bool) {}
}

struct RelocateVisitor {
    src_start: u32,
    src_end: u32,
    dst_start: u32,
}
impl SlotVisitor for RelocateVisitor {
    fn visit_ptr(&mut self, slot: &mut HeapPtr32) {
        let raw = slot.raw();
        if raw >= self.src_start && raw < self.src_end {
            *slot = HeapPtr32::new(raw - self.src_start + self.dst_start);
        }
    }
}

pub(super) struct MinorEvac<'a> {
    pub(super) heap: &'a mut Heap,
    pub(super) oom: &'a mut bool,
}
impl SlotVisitor for MinorEvac<'_> {
    fn visit_ptr(&mut self, slot: &mut HeapPtr32) {
        if *self.oom || slot.is_null() || !self.heap.is_nursery(*slot) {
            return;
        }
        match self.heap.evacuate_cell(*slot) {
            Ok(new_ptr) => *slot = new_ptr,
            Err(OutOfMemory) => *self.oom = true,
        }
    }
}

pub(super) struct MajorEvac<'a> {
    pub(super) heap: &'a mut Heap,
    pub(super) oom: &'a mut bool,
}
impl SlotVisitor for MajorEvac<'_> {
    fn visit_ptr(&mut self, slot: &mut HeapPtr32) {
        if *self.oom || slot.is_null() || slot.raw() < TEMPLATE_END {
            return;
        }
        let to_start = if self.heap.old_in_b {
            self.heap.old_b_start
        } else {
            self.heap.old_a_start
        };
        if slot.raw() >= to_start && slot.raw() < to_start + self.heap.old_space_size {
            return;
        }
        match self.heap.evacuate_cell(*slot) {
            Ok(new_ptr) => *slot = new_ptr,
            Err(OutOfMemory) => *self.oom = true,
        }
    }
}
