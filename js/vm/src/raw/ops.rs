#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
//! Unchecked core primitives for the register VM.
//!
//! This file is the sole location in `js/vm` where `unsafe` appears. Every
//! `unsafe` block is immediately preceded by a machine-readable `OBLIGATION`
//! comment naming its category (`a`..`e`), its Lean theorem identifier in
//! `js/vm/proofs/ExactJsRaw/Obligations.lean`, and its formal precondition.

use crate::{
    dispatch::Word,
    heap::{Heap, Location, CLASSES, PAGE, SPARE_HEADER},
    Frame, HandleKind, JsValue as V,
};
use std::sync::Arc;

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

// OBLIGATION U11 [e] thm_u11_entry_bytes: live_handle(heap, id) -> id < entries.len() /\ entries[id].is_some() /\ valid_location(entry.loc, heap)
#[inline(always)]
pub(super) fn entry_bytes_unchecked(heap: &Heap, id: u32) -> &[u8] {
    #[cfg(debug_assertions)]
    crate::counts::bump(&heap.lookups[0], 1);
    debug_assert!((id as usize) < heap.entries.len());
    unsafe {
        let entry = heap
            .entries
            .get_unchecked(id as usize)
            .as_ref()
            .unwrap_unchecked();
        match &entry.loc {
            Location::Small { page, slot, len } => {
                #[cfg(debug_assertions)]
                crate::counts::bump(&heap.lookups[1], 1);
                debug_assert!((*page as usize) < heap.pages.len());
                let p = heap
                    .pages
                    .get_unchecked(*page as usize)
                    .as_ref()
                    .unwrap_unchecked();
                debug_assert!((p.class as usize) < CLASSES.len());
                let width = *CLASSES.get_unchecked(p.class as usize);
                let start = *slot as usize * width;
                let end = start + *len as usize;
                debug_assert!(end <= PAGE);
                p.block.get_unchecked(start..end)
            }
            Location::Large(b) => b,
            Location::Spare(b) => {
                debug_assert!(b.len() >= SPARE_HEADER);
                let used = u32::from_le_bytes(b.as_ptr().cast::<[u8; 4]>().read()) as usize;
                debug_assert!(SPARE_HEADER + used <= b.len());
                b.get_unchecked(SPARE_HEADER..SPARE_HEADER + used)
            }
            Location::PlanText(s) => s.as_bytes(),
        }
    }
}

// OBLIGATION U12 [e] thm_u12_word_read: valid_record_layout(entry, bytes) /\ guarded_slot(word_idx) -> (word_idx + 1) * 8 <= bytes.len()
#[inline(always)]
pub(super) fn word_read_unchecked(bytes: &[u8], word_idx: usize) -> V {
    let at = word_idx * 8;
    debug_assert!(at + 8 <= bytes.len());
    unsafe {
        let raw = bytes.as_ptr().add(at).cast::<[u8; 8]>().read();
        V::word(u64::from_le_bytes(raw))
    }
}

// OBLIGATION U13 [e] thm_u13_word_write: live_handle(heap, id) /\ valid_object_layout /\ guarded_own_slot(word_idx) -> (word_idx + 1) * 8 <= record_len (after Arc::make_mut)
#[inline(always)]
pub(super) fn object_word_write_unchecked(heap: &mut Heap, id: u32, word_idx: usize, value: V) {
    #[cfg(debug_assertions)]
    crate::counts::bump(&heap.lookups[0], 1);
    let at = word_idx * 8;
    let raw = value.bits().to_le_bytes();
    debug_assert!((id as usize) < heap.entries.len());
    unsafe {
        let entry = heap
            .entries
            .get_unchecked_mut(id as usize)
            .as_mut()
            .unwrap_unchecked();
        match entry.loc {
            Location::Small { page, slot, len } => {
                debug_assert!((page as usize) < heap.pages.len());
                let p = heap
                    .pages
                    .get_unchecked_mut(page as usize)
                    .as_mut()
                    .unwrap_unchecked();
                debug_assert!((p.class as usize) < CLASSES.len());
                let width = *CLASSES.get_unchecked(p.class as usize);
                let start = slot as usize * width;
                debug_assert!(at + 8 <= len as usize && start + at + 8 <= PAGE);
                // Small pages have no weak owners, so one strong owner and an acquire
                // fence exclude other readers before the checked word is written.
                let ptr = if Arc::strong_count(&p.block) == 1 {
                    std::sync::atomic::fence(std::sync::atomic::Ordering::Acquire);
                    Arc::as_ptr(&p.block).cast::<u8>().cast_mut()
                } else {
                    Arc::make_mut(&mut p.block).as_mut_ptr()
                };
                ptr.add(start + at).cast::<[u8; 8]>().write(raw);
            }
            Location::Large(ref mut b) => {
                #[cfg(debug_assertions)]
                crate::counts::bump(&heap.lookups[0], 1);
                debug_assert!(at + 8 <= b.len());
                let block = Arc::make_mut(b);
                block.as_mut_ptr().add(at).cast::<[u8; 8]>().write(raw);
            }
            Location::Spare(ref mut b) => {
                #[cfg(debug_assertions)]
                crate::counts::bump(&heap.lookups[0], 1);
                debug_assert!(SPARE_HEADER + at + 8 <= b.len());
                let block = Arc::make_mut(b);
                block
                    .as_mut_ptr()
                    .add(SPARE_HEADER + at)
                    .cast::<[u8; 8]>()
                    .write(raw);
            }
            Location::PlanText(_) => debug_assert!(false, "object word write on PlanText"),
        }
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
