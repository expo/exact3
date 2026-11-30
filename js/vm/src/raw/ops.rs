#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
//! Unchecked core primitives for the register VM.
//!
//! This file is the sole location in `js/vm` where `unsafe` appears. Every
//! `unsafe` block is immediately preceded by a machine-readable `OBLIGATION`
//! comment naming its category (`a`..`e`), its Lean theorem identifier in
//! `js/vm/proofs/ExactJsRaw/Obligations.lean`, and its formal precondition.

use crate::{dispatch::Word, heap::Heap, Frame, HandleKind, JsValue as V};

const _: () = assert!(HandleKind::ModuleNamespace as u8 == 34);

/// Decoded NaN-boxed `JsValue`, produced without checked conversions.
#[derive(Clone, Copy)]
pub(super) enum RawValue {
    Number(f64),
    Undefined,
    Null,
    Bool(bool),
    Handle(HandleKind, #[allow(dead_code)] u32),
    Native(u32),
    Hole,
}

// OBLIGATION U01 [a] thm_u01_reg_get: accepted(body) /\ frame_layout(regs, base, body) -> reg_idx < body.registers <= regs.len()
#[inline(always)]
pub(super) fn reg_get(regs: &[V], idx: usize) -> V {
    debug_assert!(idx < regs.len());
    unsafe { *regs.get_unchecked(idx) }
}

// OBLIGATION U02 [a] thm_u02_reg_set: accepted(body) /\ frame_layout(regs, base, body) -> dst_reg < body.registers <= regs.len()
#[inline(always)]
pub(super) fn reg_set(regs: &mut [V], idx: usize, val: V) {
    debug_assert!(idx < regs.len());
    unsafe {
        *regs.get_unchecked_mut(idx) = val;
    }
}

// OBLIGATION U03 [b] thm_u03_fetch_span: accepted(body) /\ pc < body.code.len() /\ remaining > 0 -> pc + min(span(code[pc]), remaining) <= body.code.len()
#[inline(always)]
pub(super) fn fetch_span(code: &[Word], start: usize, remaining: u64) -> (Word, &[Word]) {
    debug_assert!(start < code.len());
    unsafe {
        let first = *code.get_unchecked(start);
        let span = first.span().min(remaining) as usize;
        debug_assert!(start + span <= code.len());
        (first, code.get_unchecked(start..start + span))
    }
}

// OBLIGATION U04 [b] thm_u04_table_get: accepted(prog) /\ valid_tables(prog, realm) -> verified Const/Key/Global/Site/Wide/Reduction/Func index < table.len()
#[inline(always)]
pub(super) fn table_get<T>(table: &[T], idx: usize) -> &T {
    debug_assert!(idx < table.len());
    unsafe { table.get_unchecked(idx) }
}

// OBLIGATION U05 [b] thm_u05_global_set: accepted(prog) /\ globals.len() == prog.globals -> StoreGlobal operand < globals.len()
#[inline(always)]
pub(super) fn global_set(globals: &mut [V], idx: usize, val: V) {
    debug_assert!(idx < globals.len());
    unsafe {
        *globals.get_unchecked_mut(idx) = val;
    }
}

// OBLIGATION U06 [c] thm_u06_code_ptr_seek: accepted(body) -> offset <= body.code.len() for entry pc, verified Target, step, and span end
#[inline(always)]
pub(super) fn code_ptr_seek(base: *const Word, offset: usize) -> *const Word {
    unsafe { base.add(offset) }
}

// OBLIGATION U07 [c] thm_u07_code_ptr_read: accepted(body) /\ code_base <= ip < code_base + body.code.len() -> ip addresses initialized Word in live Program
#[inline(always)]
pub(super) fn code_ptr_read(ip: *const Word) -> Word {
    unsafe { *ip }
}

// OBLIGATION U08 [c] thm_u08_reg_ptr_get: accepted(body) /\ frame_layout /\ live_fp(fp) -> reg_idx < body.registers <= window_len
#[inline(always)]
pub(super) fn reg_ptr_get(fp: *const V, idx: usize) -> V {
    unsafe { *fp.add(idx) }
}

// OBLIGATION U09 [c] thm_u09_reg_ptr_set: accepted(body) /\ frame_layout /\ exclusive_fp(fp) -> dst_reg < body.registers <= window_len
#[inline(always)]
pub(super) fn reg_ptr_set(fp: *mut V, idx: usize, val: V) {
    unsafe {
        *fp.add(idx) = val;
    }
}

// OBLIGATION U10 [d] thm_u10_decode_value: valid_value(v) -> tags exhaustive /\ (tag==0x7ffb => low_byte <= 1) /\ (tag==0x7ffd => kind_byte < 35) /\ decode(encode(x)) == x
#[inline(always)]
pub(super) fn decode_value(v: V) -> RawValue {
    let bits = v.bits();
    let tag = (bits >> 48) as u16;
    if tag.wrapping_sub(0x7ff9) > 6 {
        return RawValue::Number(f64::from_bits(bits));
    }
    if tag == 0x7ffc {
        return RawValue::Number((bits as i32) as f64);
    }
    debug_assert!((0x7ff9..=0x7fff).contains(&tag));
    unsafe {
        match tag {
            0x7ff9 => RawValue::Undefined,
            0x7ffa => RawValue::Null,
            0x7ffb => {
                debug_assert!((bits as u8) <= 1);
                RawValue::Bool(core::mem::transmute::<u8, bool>(bits as u8))
            }
            0x7ffd => {
                let kind_byte = (bits >> 32) as u8;
                debug_assert!((kind_byte as usize) < 35);
                RawValue::Handle(
                    core::mem::transmute::<u8, HandleKind>(kind_byte),
                    bits as u32,
                )
            }
            0x7ffe => RawValue::Native(bits as u32),
            0x7fff => RawValue::Hole,
            _ => core::hint::unreachable_unchecked(),
        }
    }
}

// One-load handle dereference: relies on live handle `id` indexing an occupied 8-byte-aligned word record in `heap.ptrs`.
#[inline(always)]
pub(super) fn handle_ptr_unchecked(heap: &Heap, id: u32) -> *const u64 {
    #[cfg(debug_assertions)]
    crate::counts::bump(&heap.lookups[0], 1);
    debug_assert!((id as usize) < heap.ptrs.len());
    // Relies on live handle `id` being in bounds of `heap.ptrs` and pointing to 8-byte-aligned record storage.
    let ptr = unsafe { *heap.ptrs.get_unchecked(id as usize) };
    debug_assert!(!ptr.is_null() && (ptr as usize).is_multiple_of(8));
    ptr.cast::<u64>()
}

// Aligned 64-bit word read from a live record pointer at guarded index `word_idx`.
#[inline(always)]
pub(super) fn ptr_word_read(base: *const u64, word_idx: usize) -> V {
    // Relies on `base` pointing to an 8-byte-aligned live record with an initialized word at `word_idx`.
    V::word(u64::from_le(unsafe { *base.add(word_idx) }))
}

// One-load handle byte slice for live byte records (e.g. strings in `StrictEq`).
#[inline(always)]
pub(super) fn entry_bytes_unchecked(heap: &Heap, id: u32) -> &[u8] {
    #[cfg(debug_assertions)]
    crate::counts::bump(&heap.lookups[0], 1);
    debug_assert!((id as usize) < heap.ptrs.len() && heap.entries[id as usize].occupied());
    // Relies on live handle `id` having a valid `ptrs[id]` for `entries[id].len` initialized bytes.
    unsafe {
        let ptr = *heap.ptrs.get_unchecked(id as usize);
        let len = heap.entries.get_unchecked(id as usize).len as usize;
        core::slice::from_raw_parts(ptr, len)
    }
}

// One-load direct aligned word write to a live mutable word record (zero COW checks on the running path).
#[inline(always)]
pub(super) fn object_word_write_unchecked(heap: &mut Heap, id: u32, word_idx: usize, value: V) {
    #[cfg(debug_assertions)]
    crate::counts::bump(&heap.lookups[0], 1);
    debug_assert!((id as usize) < heap.ptrs.len());
    debug_assert!((word_idx + 1) * 8 <= heap.entries[id as usize].len as usize);
    // Relies on live mutable word-record handle `id` owning an 8-byte-aligned backing at `ptrs[id]` with room at `word_idx`.
    unsafe {
        let ptr = (*heap.ptrs.get_unchecked(id as usize)).cast::<u64>();
        *ptr.add(word_idx) = value.bits().to_le();
    }
}

// OBLIGATION U14 [c] thm_u14_frame_push: frames.len() < frames.capacity() -> ptr.add(frames.len()) is writable inside Vec allocation and len + 1 <= capacity
#[inline(always)]
pub(super) fn frame_push_unchecked(frames: &mut Vec<Frame>, frame: Frame) {
    let len = frames.len();
    debug_assert!(len < frames.capacity());
    unsafe {
        frames.as_mut_ptr().add(len).write(frame);
        frames.set_len(len + 1);
    }
}

// OBLIGATION U15 [c] thm_u15_frame_pop: depth > fast_return_floor >= boundary + 1 >= 1 -> frames.len() >= 2 /\ frames[len - 1] and frames[len - 2] are initialized
#[inline(always)]
pub(super) fn frame_pop_ordinary_unchecked(frames: &mut Vec<Frame>) -> Option<(Frame, &Frame)> {
    let len = frames.len();
    debug_assert!(len >= 2);
    unsafe {
        let new_len = len - 1;
        let top_ptr = frames.as_ptr().add(new_len);
        if (*top_ptr).iterator_result() {
            return None;
        }
        let popped = top_ptr.read();
        frames.set_len(new_len);
        let caller = &*frames.as_ptr().add(new_len - 1);
        Some((popped, caller))
    }
}

// OBLIGATION U16 [a] thm_u16_regs_fill: start <= regs.len() /\ start <= end <= regs.capacity() -> [start, end) is writable inside Vec allocation and all [0, end) are initialized
#[inline(always)]
pub(super) fn regs_fill_undef_and_set_len(regs: &mut Vec<V>, start: usize, end: usize) {
    debug_assert!(start <= regs.len() && start <= end && end <= regs.capacity());
    unsafe {
        let base = regs.as_mut_ptr();
        let mut p = base.add(start);
        let stop = base.add(end);
        while p < stop {
            p.write(V::UNDEFINED);
            p = p.add(1);
        }
        regs.set_len(end);
    }
}

// OBLIGATION U17 [a] thm_u17_skip_zero_write_before_read: start <= zero_end <= new_len <= init_len <= regs.capacity() /\ accepted_wbr(body, rem) -> [0, new_len) are initialized in backing buffer and [zero_end, new_len) are overwritten by pure prefix before any read/GC/cut
#[inline(always)]
pub(super) fn regs_fill_prefix_and_set_len(
    regs: &mut Vec<V>,
    start: usize,
    zero_end: usize,
    new_len: usize,
) {
    debug_assert!(start <= zero_end && zero_end <= new_len && new_len <= regs.capacity());
    unsafe {
        let base = regs.as_mut_ptr();
        let mut p = base.add(start);
        let stop = base.add(zero_end);
        while p < stop {
            p.write(V::UNDEFINED);
            p = p.add(1);
        }
        regs.set_len(new_len);
    }
}
