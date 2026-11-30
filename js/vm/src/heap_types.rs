//! Heap handle metadata, logical page accounting rows, and external backing owners.
use super::{HandleKind as K, JsValue as V};
use crate::arena::{self, RawBlock};
use exact_js_vm_api::{Failure, LimitKind};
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
    pub(crate) used: Cell<usize>,
    pub limit: usize,
}
pub(crate) struct Holder {
    pub(crate) budget: Rc<Budget>,
    pub(crate) bytes: usize,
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

/// Logical page accounting row (Schedule 10 page-based charge & v2-21 image layout).
/// Record payloads live in the flat chunked word and byte arenas, not inside pages.
#[derive(Clone, Copy)]
pub(crate) struct Page {
    pub class: u8,
    pub next: u16,
    pub live: u16,
}

/// Logical page/slot coordinates for a small handle in Schedule 10 mode.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct PageSlot {
    pub page: u32,
    pub slot: u16,
    pub class: u8,
    pub _pad: u8,
}
impl PageSlot {
    pub(crate) const NONE: Self = Self {
        page: u32::MAX,
        slot: 0,
        class: 14,
        _pad: 0,
    };
}

/// External (> 4 KiB, ArrayBuffer, or shared PlanText) backing owner.
pub(crate) enum External {
    /// Uniquely owned 8-byte-aligned mutable block (large word records & Spare records).
    Raw(RawBlock),
    /// Shared/immutable backing (`ArrayBuffer` and > 4 KiB immutable byte strings).
    Shared(Arc<[u8]>),
    /// Shared immutable plan string.
    PlanText(exact_plan::Str),
}

impl External {
    #[inline(always)]
    pub(crate) fn data_ptr(&self) -> *mut u8 {
        match self {
            Self::Raw(b) => b.as_ptr(),
            Self::Shared(b) => {
                if b.is_empty() {
                    arena::empty_ptr()
                } else {
                    b.as_ptr() as *mut u8
                }
            }
            Self::PlanText(s) => {
                if s.is_empty() {
                    arena::empty_ptr()
                } else {
                    s.as_ptr() as *mut u8
                }
            }
        }
    }
}

pub(crate) const SPARE_HEADER: usize = 8;
/// What a handle slot that holds a record is charged.
pub(crate) const SLOT: usize = 64;
/// What a vacant handle slot the table retains is charged from fuel
/// schedule 6: the storage for its table row and free handle id.
pub(crate) const VACANT_SLOT: usize = 40;

pub(crate) const SIDE_ATTR: u8 = 1;
pub(crate) const SIDE_PRIVATE: u8 = 2;
pub(crate) const SIDE_VIEW: u8 = 4;
pub(crate) const SIDE_GROW_CAP: u8 = 8;
pub(crate) const SIDE_MASK: u8 = SIDE_ATTR | SIDE_PRIVATE | SIDE_VIEW;

pub(crate) const FLAG_DETACHED: u8 = 1 << 0;
pub(crate) const FLAG_HOST_BACKING: u8 = 1 << 1;
pub(crate) const FLAG_MARKED: u8 = 1 << 2;
pub(crate) const FLAG_SCANNED: u8 = 1 << 3;
pub(crate) const STORAGE_MASK: u8 = 3 << 4;
pub(crate) const STORAGE_WORD: u8 = 0 << 4;
pub(crate) const STORAGE_BYTE: u8 = 1 << 4;
pub(crate) const STORAGE_RAW: u8 = 2 << 4;
pub(crate) const STORAGE_SHARED: u8 = 3 << 4;
pub(crate) const FLAG_SPARE: u8 = 1 << 6;
pub(crate) const FLAG_OCCUPIED: u8 = 1 << 7;

/// Compact 8-byte per-handle metadata row (Copy, zero Drop glue).
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Entry {
    pub len: u32,
    pub kind: K,
    pub elements: crate::ElementKind,
    pub flags: u8,
    /// Bits 0..2: side-table presence (`SIDE_ATTR | SIDE_PRIVATE | SIDE_VIEW`).
    /// Bit 3: `SIDE_GROW_CAP` (word arena reserved full `CLASSES[cap_class]` bytes).
    /// Bits 4..7: `cap_class` (0..13 for small class, 14 for external).
    pub side_tables: u8,
}

impl Entry {
    pub(crate) const VACANT: Self = Self {
        len: 0,
        kind: K::Object,
        elements: crate::ElementKind::PackedInt,
        flags: 0,
        side_tables: 14 << 4,
    };

    #[inline(always)]
    pub(crate) fn occupied(self) -> bool {
        self.flags & FLAG_OCCUPIED != 0
    }
    #[inline(always)]
    pub(crate) fn detached(self) -> bool {
        self.flags & FLAG_DETACHED != 0
    }
    #[inline(always)]
    pub(crate) fn host_backing(self) -> bool {
        self.flags & FLAG_HOST_BACKING != 0
    }
    #[inline(always)]
    pub(crate) fn marked(self) -> bool {
        self.flags & FLAG_MARKED != 0
    }
    #[inline(always)]
    pub(crate) fn scanned(self) -> bool {
        self.flags & FLAG_SCANNED != 0
    }
    #[inline(always)]
    pub(crate) fn storage(self) -> u8 {
        self.flags & STORAGE_MASK
    }
    #[inline(always)]
    pub(crate) fn is_spare(self) -> bool {
        self.flags & FLAG_SPARE != 0
    }
    #[inline(always)]
    pub(crate) fn is_small_arena(self) -> bool {
        matches!(self.storage(), STORAGE_WORD | STORAGE_BYTE)
    }
    #[inline(always)]
    pub(crate) fn has_grow_cap(self) -> bool {
        self.side_tables & SIDE_GROW_CAP != 0
    }
    #[inline(always)]
    pub(crate) fn cap_class(self) -> usize {
        (self.side_tables >> 4) as usize
    }
    #[inline(always)]
    pub(crate) fn set_marked(&mut self, on: bool) {
        if on {
            self.flags |= FLAG_MARKED;
        } else {
            self.flags &= !FLAG_MARKED;
        }
    }
    #[inline(always)]
    pub(crate) fn set_scanned(&mut self, on: bool) {
        if on {
            self.flags |= FLAG_SCANNED;
        } else {
            self.flags &= !FLAG_SCANNED;
        }
    }
    #[inline(always)]
    pub(crate) fn set_host_backing(&mut self, on: bool) {
        if on {
            self.flags |= FLAG_HOST_BACKING;
        } else {
            self.flags &= !FLAG_HOST_BACKING;
        }
    }
    #[inline(always)]
    pub(crate) fn set_detached(&mut self, on: bool) {
        if on {
            self.flags |= FLAG_DETACHED;
        } else {
            self.flags &= !FLAG_DETACHED;
        }
    }
}

/// Combined handle row storage (`*mut u8` + `Entry` + `PageSlot` = 24 bytes).
pub(crate) const HANDLE_ROW_BYTES: usize =
    size_of::<*mut u8>() + size_of::<Entry>() + size_of::<PageSlot>();
const _: () = assert!(size_of::<Entry>() == 8);
const _: () = assert!(size_of::<PageSlot>() == 8);
const _: () = assert!(HANDLE_ROW_BYTES + size_of::<u32>() <= VACANT_SLOT);

#[inline(always)]
pub(crate) fn is_growable_kind(kind: K) -> bool {
    matches!(kind, K::Object | K::Array | K::Slots)
}

/// Word `i` of a record's bytes.
#[inline(always)]
pub(crate) fn word_at(bytes: &[u8], i: usize) -> Run<V> {
    let at = i.checked_mul(8).ok_or_else(type_error)?;
    let word = bytes.get(at..at + 8).ok_or_else(type_error)?;
    Ok(V::word(u64::from_le_bytes(word.try_into().unwrap())))
}

#[inline(always)]
pub(crate) fn class_of(len: usize) -> Option<usize> {
    if len <= 64 {
        Some(len.saturating_sub(1) >> 4)
    } else if len <= 256 {
        Some(if len <= 96 {
            4
        } else if len <= 128 {
            5
        } else if len <= 192 {
            6
        } else {
            7
        })
    } else if len <= 4096 {
        Some(if len <= 384 {
            8
        } else if len <= 512 {
            9
        } else if len <= 768 {
            10
        } else if len <= 1024 {
            11
        } else if len <= 2048 {
            12
        } else {
            13
        })
    } else {
        None
    }
}

#[inline(always)]
pub(crate) fn small_word_class(words: usize) -> usize {
    debug_assert!(words <= 512);
    if words <= 8 {
        words.saturating_sub(1) >> 1
    } else if words <= 32 {
        if words <= 12 {
            4
        } else if words <= 16 {
            5
        } else if words <= 24 {
            6
        } else {
            7
        }
    } else if words <= 48 {
        8
    } else if words <= 64 {
        9
    } else if words <= 96 {
        10
    } else if words <= 128 {
        11
    } else if words <= 256 {
        12
    } else {
        13
    }
}

#[inline(always)]
pub(crate) fn class(len: usize, external: bool) -> Option<usize> {
    if external {
        None
    } else {
        class_of(len)
    }
}
