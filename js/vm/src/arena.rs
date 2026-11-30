#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]
//! Chunked 8-byte-aligned bump arenas and uniquely owned raw large blocks.
//!
//! Chunks are backed by raw `std::alloc` allocations (`NonNull<u8>`) rather
//! than `Box`/`Vec` so moving chunk metadata never invalidates raw pointers
//! stored in the one-load handle table under Stacked Borrows.

use std::{
    alloc::{alloc, dealloc, handle_alloc_error, Layout},
    ptr::{self, NonNull},
};

const INIT_CHUNK_BYTES: usize = 4096;
const MAX_CHUNK_BYTES: usize = 65536;

/// Non-null, 8-byte-aligned dangling pointer valid for zero-length slices.
#[inline(always)]
pub(crate) fn empty_ptr() -> *mut u8 {
    NonNull::<u64>::dangling().as_ptr().cast::<u8>()
}

struct Chunk {
    ptr: NonNull<u8>,
    cap: usize,
}

impl Chunk {
    fn new(cap: usize) -> Self {
        debug_assert!(cap > 0 && cap.is_multiple_of(8));
        let layout = Layout::from_size_align(cap, 8).expect("valid chunk layout");
        // Relies on `cap > 0` and 8-byte alignment making `layout` non-zero and valid for `alloc`.
        let raw = unsafe { alloc(layout) };
        let ptr = NonNull::new(raw).unwrap_or_else(|| handle_alloc_error(layout));
        Self { ptr, cap }
    }
}

impl Drop for Chunk {
    fn drop(&mut self) {
        // Relies on `self.ptr` having been allocated with `Layout::from_size_align(self.cap, 8)` in `Chunk::new`.
        unsafe {
            dealloc(
                self.ptr.as_ptr(),
                Layout::from_size_align_unchecked(self.cap, 8),
            );
        }
    }
}

/// Monotonic chunked bump arena with 8-byte-aligned allocations.
///
/// Chunks never reallocate or move in memory, so pointers returned by `alloc`
/// stay valid until the arena is cleared or dropped (e.g. after copying GC).
pub(crate) struct ChunkArena {
    chunks: Vec<Chunk>,
    active_base: *mut u8,
    cur: *mut u8,
    /// Allocation ceiling for the fast bump path (`<= chunk_end`). In
    /// chunk-batched charge mode this is clamped to remaining budget headroom.
    end: *mut u8,
    chunk_end: *mut u8,
    prior_used: usize,
    clamped: bool,
}

impl Default for ChunkArena {
    fn default() -> Self {
        Self::new()
    }
}

impl ChunkArena {
    pub(crate) fn new() -> Self {
        Self {
            chunks: Vec::new(),
            active_base: ptr::null_mut(),
            cur: ptr::null_mut(),
            end: ptr::null_mut(),
            chunk_end: ptr::null_mut(),
            prior_used: 0,
            clamped: false,
        }
    }

    pub(crate) fn new_clamped(clamped: bool) -> Self {
        let mut a = Self::new();
        a.clamped = clamped;
        a
    }

    pub(crate) fn set_clamped(&mut self, clamped: bool) {
        self.clamped = clamped;
        self.end = if clamped { self.cur } else { self.chunk_end };
    }

    /// Re-clamps the fast bump ceiling to `cur` so the next fast allocation
    /// refreshes its budget window.
    #[inline(always)]
    pub(crate) fn reset_window(&mut self) {
        if self.clamped {
            self.end = self.cur;
        }
    }

    /// Exact total 8-byte-rounded bytes allocated across all chunks.
    #[inline(always)]
    pub(crate) fn used(&self) -> usize {
        self.prior_used
            .saturating_add((self.cur as usize).wrapping_sub(self.active_base as usize))
    }

    /// Retains another arena's backing chunks without freeing them (used only
    /// if a copying collection aborts early on fuel exhaustion).
    #[cold]
    #[inline(never)]
    pub(crate) fn absorb(&mut self, mut other: ChunkArena) {
        self.prior_used = self.prior_used.saturating_add(other.used());
        self.chunks.append(&mut other.chunks);
    }

    /// Fast single-compare bump for `aligned > 0` (already a multiple of 8).
    #[inline(always)]
    pub(crate) fn try_alloc_fast(&mut self, aligned: usize) -> Option<*mut u8> {
        debug_assert!(aligned > 0 && aligned.is_multiple_of(8));
        let avail = (self.end as usize).wrapping_sub(self.cur as usize);
        if aligned <= avail {
            let ptr = self.cur;
            // Relies on `aligned <= avail` guaranteeing `ptr + aligned <= end <= chunk_end`.
            self.cur = unsafe { ptr.add(aligned) };
            Some(ptr)
        } else {
            None
        }
    }

    /// Slow-path allocation for chunk-batched charge mode: allocates `aligned`
    /// bytes from the current or a fresh chunk and arms `self.end` to allow up
    /// to `window_bytes` more fast-path bytes within the active chunk.
    #[cold]
    #[inline(never)]
    pub(crate) fn alloc_and_arm(&mut self, aligned: usize, window_bytes: usize) -> *mut u8 {
        debug_assert!(aligned > 0 && aligned.is_multiple_of(8));
        let phys_avail = (self.chunk_end as usize).wrapping_sub(self.cur as usize);
        let ptr = if aligned <= phys_avail {
            let p = self.cur;
            // Relies on `aligned <= phys_avail` keeping `p + aligned <= chunk_end`.
            self.cur = unsafe { p.add(aligned) };
            p
        } else {
            self.push_chunk_for(aligned)
        };
        let rem_phys = (self.chunk_end as usize).wrapping_sub(self.cur as usize);
        let grant = (window_bytes & !7).min(rem_phys);
        // Relies on `grant <= rem_phys` keeping `cur + grant <= chunk_end`.
        self.end = unsafe { self.cur.add(grant) };
        ptr
    }

    /// Bumps `bytes` rounded up to a multiple of 8, returning an 8-byte-aligned
    /// pointer valid until this arena is replaced or dropped.
    #[inline(always)]
    pub(crate) fn alloc(&mut self, bytes: usize) -> *mut u8 {
        let aligned = (bytes + 7) & !7;
        if aligned == 0 {
            return empty_ptr();
        }
        let avail = (self.end as usize).wrapping_sub(self.cur as usize);
        if aligned <= avail {
            let ptr = self.cur;
            // Relies on `aligned <= avail` guaranteeing `ptr + aligned <= end <= chunk_end`.
            self.cur = unsafe { ptr.add(aligned) };
            return ptr;
        }
        self.alloc_slow(aligned)
    }

    #[cold]
    #[inline(never)]
    fn alloc_slow(&mut self, aligned: usize) -> *mut u8 {
        let phys_avail = (self.chunk_end as usize).wrapping_sub(self.cur as usize);
        if aligned <= phys_avail {
            let ptr = self.cur;
            // Relies on `aligned <= phys_avail` guaranteeing `ptr + aligned <= chunk_end`.
            self.cur = unsafe { ptr.add(aligned) };
            if self.clamped {
                self.end = self.cur;
            }
            return ptr;
        }
        let ptr = self.push_chunk_for(aligned);
        self.end = if self.clamped {
            self.cur
        } else {
            self.chunk_end
        };
        ptr
    }

    fn push_chunk_for(&mut self, aligned: usize) -> *mut u8 {
        self.prior_used = self
            .prior_used
            .saturating_add((self.cur as usize).wrapping_sub(self.active_base as usize));
        let next_cap = match self.chunks.last() {
            None => INIT_CHUNK_BYTES,
            Some(last) => (last.cap * 2).min(MAX_CHUNK_BYTES),
        }
        .max(aligned);
        let chunk = Chunk::new(next_cap);
        let base = chunk.ptr.as_ptr();
        self.chunks.push(chunk);
        self.active_base = base;
        // Relies on `aligned <= next_cap` so both `base + aligned` and `base + next_cap` lie inside `chunk`.
        unsafe {
            self.cur = base.add(aligned);
            self.chunk_end = base.add(next_cap);
        }
        base
    }
}

/// Uniquely owned 8-byte-aligned heap allocation for mutable large/spare word
/// records (> 4 KiB), avoiding `Arc::make_mut` atomic checks on live writes.
pub(crate) struct RawBlock {
    ptr: NonNull<u8>,
    cap: usize,
}

impl RawBlock {
    pub(crate) fn new(cap: usize) -> Self {
        let aligned = (cap + 7) & !7;
        if aligned == 0 {
            return Self {
                ptr: NonNull::<u64>::dangling().cast::<u8>(),
                cap: 0,
            };
        }
        let layout = Layout::from_size_align(aligned, 8).expect("valid raw block layout");
        // Relies on `aligned > 0` and 8-byte alignment making `layout` non-zero and valid for `alloc`.
        let raw = unsafe { alloc(layout) };
        let ptr = NonNull::new(raw).unwrap_or_else(|| handle_alloc_error(layout));
        Self { ptr, cap: aligned }
    }

    #[inline(always)]
    pub(crate) fn as_ptr(&self) -> *mut u8 {
        self.ptr.as_ptr()
    }

    #[inline(always)]
    pub(crate) fn cap(&self) -> usize {
        self.cap
    }

    pub(crate) fn clone_prefix(&self, used: usize) -> Self {
        debug_assert!(used <= self.cap);
        let copy = Self::new(self.cap);
        if used > 0 {
            // Relies on `used <= self.cap == copy.cap` and disjoint allocations for `self` and `copy`.
            unsafe {
                ptr::copy_nonoverlapping(self.ptr.as_ptr(), copy.ptr.as_ptr(), used);
            }
        }
        copy
    }
}

impl Drop for RawBlock {
    fn drop(&mut self) {
        if self.cap > 0 {
            // Relies on `self.ptr` having been allocated with `Layout::from_size_align(self.cap, 8)` in `RawBlock::new`.
            unsafe {
                dealloc(
                    self.ptr.as_ptr(),
                    Layout::from_size_align_unchecked(self.cap, 8),
                );
            }
        }
    }
}

/// Returns a shared byte slice of `len` bytes starting at `ptr`.
///
/// # Safety
/// `ptr` must point to at least `len` initialized bytes valid for the lifetime `'a`.
#[inline(always)]
pub(crate) unsafe fn bytes_slice<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    // Relies on caller guaranteeing `ptr` is non-null and points to `len` initialized bytes for `'a`.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

/// Copies `len` bytes from `src` to disjoint `dst`.
///
/// # Safety
/// `src` and `dst` must be non-overlapping and valid for reads/writes of `len` bytes.
#[inline(always)]
pub(crate) unsafe fn copy_bytes(src: *const u8, dst: *mut u8, len: usize) {
    if len > 0 {
        // Relies on caller guaranteeing valid, non-overlapping `src` and `dst` buffers of `len` bytes.
        unsafe { ptr::copy_nonoverlapping(src, dst, len) };
    }
}

/// Writes `words` as little-endian 64-bit words starting at 8-byte-aligned `dst`.
///
/// # Safety
/// `dst` must be 8-byte aligned and writable for `words.len() * 8` bytes.
#[inline(always)]
pub(crate) unsafe fn write_words(dst: *mut u8, words: &[crate::JsValue]) {
    debug_assert!((dst as usize).is_multiple_of(8));
    let out = dst.cast::<u64>();
    #[cfg(target_endian = "little")]
    {
        // Relies on `JsValue` being `#[repr(transparent)]` over `u64` and `dst` having room for `words.len()` words.
        unsafe {
            ptr::copy_nonoverlapping(words.as_ptr().cast::<u64>(), out, words.len());
        }
    }
    #[cfg(not(target_endian = "little"))]
    {
        for (i, w) in words.iter().enumerate() {
            // Relies on `i < words.len()` keeping `out.add(i)` inside the allocated record.
            unsafe { *out.add(i) = w.bits().to_le() };
        }
    }
}

/// Reads an aligned 64-bit little-endian word at `word_idx` from `base`.
///
/// # Safety
/// `base` must be 8-byte aligned and have an initialized word at `word_idx`.
#[inline(always)]
pub(crate) unsafe fn read_word(base: *const u8, word_idx: usize) -> crate::JsValue {
    debug_assert!((base as usize).is_multiple_of(8));
    // Relies on caller guaranteeing `base` is 8-byte aligned with an initialized word at `word_idx`.
    let raw = unsafe { *base.cast::<u64>().add(word_idx) };
    crate::JsValue::word(u64::from_le(raw))
}

/// Writes an aligned 64-bit little-endian word at `word_idx` into `base`.
///
/// # Safety
/// `base` must be 8-byte aligned, exclusively writable, and have space at `word_idx`.
#[inline(always)]
pub(crate) unsafe fn write_word(base: *mut u8, word_idx: usize, value: crate::JsValue) {
    debug_assert!((base as usize).is_multiple_of(8));
    // Relies on caller guaranteeing exclusive write access to an 8-byte-aligned slot at `word_idx`.
    unsafe {
        *base.cast::<u64>().add(word_idx) = value.bits().to_le();
    }
}
