#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
//! Opt-in H1 arena heap mode (LLP 1189 §12.3 stage H1): flat word/byte bump
//! arenas, single `free_ids[0]` recycle stack, exact arena/handle charge
//! (`word_arena.used + byte_arena.used + external + 8 * live_handles`), and
//! optional chunk-window batched budget check (`H1_BATCH_CHARGE`).

use super::{HandleKind as K, JsValue as V};
use crate::{
    arena,
    heap::{Heap, Payload},
    heap_types::*,
};
use std::ptr;

impl Heap {
    /// Switches between Schedule 10 logical-page mode and H1 arena mode.
    pub(crate) fn set_arena_mode(&mut self, arena: bool, batch: bool) {
        let batch = arena && batch;
        if self.arena_mode == arena && self.batch_charge == batch {
            return;
        }
        self.arena_mode = arena;
        self.batch_charge = batch;
        self.word_arena.set_clamped(batch);
        if arena {
            self.pages.clear();
            self.free_pages = 0;
            for list in &mut self.free {
                list.clear();
            }
            self.open = [None; 14];
            self.page_slots.clear();
            self.room_mask = 0;
            self.free_handle_classes = 0;
            self.live = [0; 15];
            self.sweep_reserved = [0; 15];
            let mut rest = Vec::new();
            for c in 1..self.free_ids.len() {
                rest.append(&mut self.free_ids[c]);
            }
            self.free_ids[0].append(&mut rest);
            let mut ext_bytes = 0usize;
            for &id in self.external.keys() {
                ext_bytes = ext_bytes.saturating_add(self.external_physical_len(id));
            }
            self.committed = ext_bytes;
        }
        self.sync_cached();
    }

    /// Exact H1 arena heap charge (LLP 1189 §5.4 / §12.3 H1):
    /// unreclaimed word-arena bytes + unreclaimed byte-arena bytes (rounded to 8)
    /// + external large/buffer/plan bytes + 8 bytes per live handle + bounds table.
    #[inline(always)]
    pub(crate) fn compute_arena_charge(&self) -> usize {
        self.word_arena
            .used()
            .saturating_add(self.byte_arena.used())
            .saturating_add(self.committed)
            .saturating_add(self.total_live.saturating_mul(8))
            .saturating_add(self.bounds.len().saturating_mul(32))
    }

    #[inline(always)]
    pub(crate) fn additional_arena(&self, len: usize, external: bool, old: Option<V>) -> usize {
        let ids = if old.is_some() { 0 } else { 8 };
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
        let bytes = if external || len > 4096 {
            len
        } else {
            (len + 7) & !7
        };
        bytes.saturating_sub(credit).saturating_add(ids)
    }

    #[inline(always)]
    pub(crate) fn alloc_arena_handle(&mut self, ptr: *mut u8, entry: Entry) -> Run<u32> {
        if let Some(id) = self.free_ids[0].pop() {
            let idx = id as usize;
            self.ptrs[idx] = ptr;
            self.entries[idx] = entry;
            self.total_live += 1;
            Ok(id)
        } else {
            if self.entries.len() > u32::MAX as usize {
                return Err(oom());
            }
            let id = self.entries.len() as u32;
            self.ptrs.push(ptr);
            self.entries.push(entry);
            self.total_live += 1;
            Ok(id)
        }
    }

    /// Completes a fresh small word allocation into an already-bumped `ptr`.
    #[inline(always)]
    pub(crate) fn finish_arena_fresh_words(
        &mut self,
        ptr: *mut u8,
        kind: K,
        words: &[V],
        c: usize,
        grow: bool,
    ) -> Run<V> {
        let len = words.len() * 8;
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
        // Relies on caller bumping an 8-byte-aligned word-arena block of `>= len` bytes.
        unsafe { arena::write_words(ptr, words) };
        let entry = Entry {
            len: len as u32,
            kind,
            elements,
            flags: FLAG_OCCUPIED | STORAGE_WORD,
            side_tables: (if grow { SIDE_GROW_CAP } else { 0 }) | ((c as u8) << 4),
        };
        let id = self.alloc_arena_handle(ptr, entry)?;
        Ok(V::handle(kind, id))
    }

    /// Completes a fresh shaped-object allocation (`shape` + `undefined` fields)
    /// into an already-bumped `ptr` without an intermediate stack buffer.
    #[inline(always)]
    pub(crate) fn finish_arena_fresh_object_undefined(
        &mut self,
        ptr: *mut u8,
        shape: u32,
        nwords: usize,
        c: usize,
    ) -> Run<V> {
        let len = nwords * 8;
        #[cfg(test)]
        {
            self.words_published += nwords;
        }
        #[cfg(debug_assertions)]
        {
            let row = &mut self.allocations[K::Object as usize];
            *row = (row.0 + 1, row.1 + len as u64);
        }
        // Relies on caller bumping an 8-byte-aligned word-arena block of `>= nwords * 8` bytes.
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
            side_tables: (if nwords == 1 { SIDE_GROW_CAP } else { 0 }) | ((c as u8) << 4),
        };
        let id = self.alloc_arena_handle(ptr, entry)?;
        Ok(V::handle(K::Object, id))
    }

    /// General `put` path when `self.arena_mode` is active (strings, buffers,
    /// external records, and in-place/reallocated replacements).
    pub(crate) fn put_arena(&mut self, kind: K, payload: Payload<'_>, old: Option<V>) -> Run<V> {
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
            let side_bits = old_entry.side_tables & SIDE_MASK;
            if let Some(c) = small_class {
                let payload_len = payload.payload_bytes_len();
                let can_overwrite = old_entry.storage() == STORAGE_WORD
                    && payload.is_words()
                    && payload_len
                        <= if old_entry.has_grow_cap() {
                            CLASSES[old_entry.cap_class()]
                        } else {
                            (old_entry.len as usize + 7) & !7
                        };
                if can_overwrite {
                    let ptr = self.ptrs[idx];
                    // Relies on `payload_len` fitting inside the uniquely owned word-arena block at `ptr`.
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
                if !old_entry.is_small_arena() {
                    let old_ext = self.external.remove(&id);
                    self.release_external_only(old_entry, old_ext)?;
                }
                if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                    self.buffer_epoch = self.buffer_epoch.saturating_add(1);
                }
                return Ok(V::handle(kind, id));
            }
            let (ext, storage_flags, payload_len) = self.alloc_external(payload)?;
            let old_ext = self.external.insert(id, ext);
            self.ptrs[idx] = self.external[&id].data_ptr();
            self.entries[idx] = Entry {
                len: payload_len as u32,
                kind,
                elements,
                flags: FLAG_OCCUPIED | storage_flags,
                side_tables: side_bits | (14 << 4),
            };
            if !old_entry.is_small_arena() {
                self.release_external_only(old_entry, old_ext)?;
            }
            if matches!(kind, K::ArrayBuffer | K::TypedArray) {
                self.buffer_epoch = self.buffer_epoch.saturating_add(1);
            }
            return Ok(V::handle(kind, id));
        }

        let (ptr, entry, ext_opt) = if let Some(c) = small_class {
            let (ptr, storage, grow_bit) = self.alloc_arena_payload(kind, &payload, c);
            let entry = Entry {
                len: payload.payload_bytes_len() as u32,
                kind,
                elements,
                flags: FLAG_OCCUPIED | storage,
                side_tables: grow_bit | ((c as u8) << 4),
            };
            (ptr, entry, None)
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
            (ptr, entry, Some(ext))
        };
        let id = self.alloc_arena_handle(ptr, entry)?;
        if let Some(ext) = ext_opt {
            self.external.insert(id, ext);
        }
        Ok(V::handle(kind, id))
    }

    pub(crate) fn release_external_only(
        &mut self,
        old_entry: Entry,
        old_ext: Option<External>,
    ) -> Run<()> {
        if let Some(ext) = old_ext {
            let sub = match ext {
                External::PlanText(s) => s.len(),
                External::Shared(b) => b.len(),
                External::Raw(raw) => {
                    raw.cap()
                        + if old_entry.is_spare() {
                            SPARE_HEADER
                        } else {
                            0
                        }
                }
            };
            self.committed = self.committed.checked_sub(sub).ok_or_else(oom)?;
        }
        Ok(())
    }

    /// Sweeps a dead handle in H1 arena mode without pushing to `free_ids[0]`
    /// (caller rebuilds `free_ids[0]` in descending order during backward sweep).
    pub(crate) fn remove_arena_no_free(&mut self, id: u32) -> Run<()> {
        let idx = id as usize;
        let e = *self
            .entries
            .get(idx)
            .filter(|e| e.occupied())
            .ok_or_else(type_error)?;
        self.entries[idx] = Entry::VACANT;
        self.ptrs[idx] = ptr::null_mut();
        if e.kind == K::ArrayBuffer {
            self.bounds.remove(&id);
        }
        if matches!(e.kind, K::ArrayBuffer | K::TypedArray) {
            self.buffer_epoch = self.buffer_epoch.saturating_add(1);
        }
        if !e.is_small_arena() {
            let old_ext = self.external.remove(&id);
            self.release_external_only(e, old_ext)?;
        }
        self.total_live -= 1;
        Ok(())
    }

    /// Truncates trailing vacant handles after an arena-mode backward sweep
    /// (`free_ids[0]` is already strictly descending for lowest-first `pop()`).
    pub(crate) fn release_vacant_arena(&mut self, len: usize) {
        if len < self.entries.len() {
            self.entries.truncate(len);
            self.ptrs.truncate(len);
        }
        if self.entries.capacity() > self.entries.len() + 128 {
            self.entries.shrink_to_fit();
            self.ptrs.shrink_to_fit();
        }
        if self.free_ids[0].capacity() > self.free_ids[0].len() + 128 {
            self.free_ids[0].shrink_to_fit();
        }
        self.word_arena.reset_window();
    }

    pub(crate) fn decode_arena_bytes(
        &mut self,
        bytes: &[u8],
        alloc_bytes: usize,
        is_byte: bool,
    ) -> *mut u8 {
        let ptr = if is_byte {
            self.byte_arena.alloc(bytes.len())
        } else {
            self.word_arena.alloc(alloc_bytes)
        };
        // Relies on the arena returning a disjoint 8-byte-aligned block of `>= bytes.len()` bytes.
        unsafe { arena::copy_bytes(bytes.as_ptr(), ptr, bytes.len()) };
        ptr
    }

    /// Direct aligned word read from an occupied `STORAGE_WORD` or `STORAGE_RAW`
    /// record by handle id (one handle-table load, zero `from_le_bytes`).
    #[inline(always)]
    pub(crate) fn word_at_id(&self, id: u32, kind: K, word: usize) -> Option<V> {
        let idx = id as usize;
        let entry = *self.entries.get(idx)?;
        let off = word.checked_mul(8)?;
        if !entry.occupied()
            || entry.kind != kind
            || entry.storage() == STORAGE_SHARED
            || off + 8 > entry.len as usize
        {
            return None;
        }
        let ptr = self.ptrs[idx];
        debug_assert!((ptr as usize).is_multiple_of(8));
        // Relies on occupied non-shared word record at `ptr` being 8-byte-aligned with `off + 8 <= entry.len`.
        Some(unsafe { arena::read_word(ptr, word) })
    }

    /// Direct aligned word write to an occupied mutable `STORAGE_WORD` or
    /// `STORAGE_RAW` record by handle id.
    #[inline(always)]
    pub(crate) fn set_word_id(&mut self, id: u32, kind: K, word: usize, val: V) -> bool {
        let idx = id as usize;
        let Some(&entry) = self.entries.get(idx) else {
            return false;
        };
        let Some(off) = word.checked_mul(8) else {
            return false;
        };
        if !entry.occupied()
            || entry.kind != kind
            || entry.storage() == STORAGE_SHARED
            || off + 8 > entry.len as usize
        {
            return false;
        }
        let ptr = self.ptrs[idx];
        debug_assert!((ptr as usize).is_multiple_of(8));
        // Relies on uniquely owned mutable word record at `ptr` being 8-byte-aligned with `off + 8 <= entry.len`.
        unsafe { arena::write_word(ptr, word, val) };
        #[cfg(debug_assertions)]
        self.record_seed_alias(id, kind, word, val);
        true
    }

    #[cfg(debug_assertions)]
    pub(crate) fn record_seed_alias(&self, id: u32, kind: K, offset: usize, value: V) {
        if let Some(log) = &self.seed_alias_log {
            log.borrow_mut().push((id, kind, offset, value));
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn apply_seed_alias_log(&mut self) {
        let Some(log) = self.seed_alias_log.clone() else {
            return;
        };
        let entries: Vec<_> = log.borrow().clone();
        for (id, kind, offset, value) in entries {
            if value.reference().is_none() {
                let _ = self.set_word_id(id, kind, offset, value);
            }
        }
    }

    /// Direct raw pointer to the register tail (`words[4..]`) of an occupied
    /// mutable `K::Suspended` record in `word_arena` or `RawBlock`.
    #[inline(always)]
    pub(crate) fn suspended_regs_ptr(&self, capsule_id: u32) -> *mut V {
        let idx = capsule_id as usize;
        let entry = self.entries[idx];
        debug_assert!(
            entry.occupied()
                && entry.kind == K::Suspended
                && entry.storage() != STORAGE_SHARED
                && entry.len >= 32
        );
        let ptr = self.ptrs[idx];
        debug_assert!((ptr as usize).is_multiple_of(8));
        // Relies on `K::Suspended` holding at least 4 8-byte words at `ptr`.
        unsafe { (ptr as *mut V).add(4) }
    }

    /// Direct aligned slice over the register tail (`words[4..]`) of an
    /// occupied mutable `K::Suspended` record.
    #[inline(always)]
    pub(crate) fn suspended_regs(&self, capsule_id: u32) -> &[V] {
        let idx = capsule_id as usize;
        let entry = self.entries[idx];
        debug_assert!(
            entry.occupied()
                && entry.kind == K::Suspended
                && entry.storage() != STORAGE_SHARED
                && entry.len >= 32
        );
        let count = (entry.len as usize / 8) - 4;
        let ptr = self.suspended_regs_ptr(capsule_id);
        // Relies on occupied mutable `K::Suspended` holding `4 + count` 8-byte-aligned initialized `V` words.
        unsafe { std::slice::from_raw_parts(ptr as *const V, count) }
    }

    /// Direct mutable aligned slice over the register tail (`words[4..]`) of an
    /// occupied uniquely owned `K::Suspended` record.
    #[inline(always)]
    pub(crate) fn suspended_regs_mut(&mut self, capsule_id: u32) -> &mut [V] {
        let idx = capsule_id as usize;
        let entry = self.entries[idx];
        debug_assert!(
            entry.occupied()
                && entry.kind == K::Suspended
                && entry.storage() != STORAGE_SHARED
                && entry.len >= 32
        );
        let count = (entry.len as usize / 8) - 4;
        let ptr = self.suspended_regs_ptr(capsule_id);
        // Relies on occupied uniquely owned `K::Suspended` holding `4 + count` 8-byte-aligned initialized `V` words.
        unsafe { std::slice::from_raw_parts_mut(ptr, count) }
    }
}
