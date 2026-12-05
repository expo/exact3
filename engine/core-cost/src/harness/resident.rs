//! The measured process's allocator: power-of-two classes whose freed blocks stay in the
//! process. The platform allocator hands freed pages back to the kernel, and the next write
//! to such a page traps to the kernel without a counted fault or system call. The instruction
//! counter counts that kernel work on the thread that writes, so it lands in whichever engine
//! bracket first touches the page, chosen by heap layout. Here a block is only ever reused, so
//! a bracket counts the engine and this allocator's constant work.
//!
//! The kernel also ages the pages a process keeps: it takes their mappings away, and the
//! next touch of each traps to it with no fault counted. A reader that judges single
//! brackets sets `WIRED`, and the memory taken from the platform after that is wired
//! (`mlock`), which the kernel does not age. A block that cannot be wired is used as it is.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether memory taken from the platform is wired.
pub static WIRED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" {
    /// POSIX `mlock`, declared here so the file reads only `std`.
    fn mlock(addr: *const std::ffi::c_void, len: usize) -> i32;
}

/// `len` bytes from the platform, page aligned, and wired when `WIRED` is set.
unsafe fn platform(len: usize) -> *mut u8 {
    let at = System.alloc(Layout::from_size_align_unchecked(len, PAGE));
    #[cfg(unix)]
    if !at.is_null() && WIRED.load(Ordering::Relaxed) {
        mlock(at.cast(), len);
    }
    at
}

const PAGE: usize = 1 << 14;
const SLAB: usize = 1 << 24;
/// Classes 16 bytes << 0 through 16 bytes << 43.
const CLASSES: usize = 44;

pub struct Resident {
    lock: AtomicBool,
    pools: UnsafeCell<Pools>,
}
struct Pools {
    free: [*mut u8; CLASSES],
    next: usize,
    end: usize,
    /// The largest block of `WITNESSED` bytes or more asked for since `asked` took it.
    asked: usize,
}
/// A block this large is a table's or a buffer's, and is recorded for `asked`.
const WITNESSED: usize = 1 << 16;

/// The largest block of 64 KiB or more asked for since the last call, or zero. A reader
/// takes it around a bracket: a poll that grew a table asked for the table.
#[allow(dead_code)]
pub fn asked() -> usize {
    RESIDENT.with(|p| std::mem::take(&mut p.asked))
}
/// How many freed blocks wait for a request of `size` bytes. A reader counts them on both
/// sides of a call to see how many of that size the call freed.
#[allow(dead_code)]
pub fn waiting(size: usize) -> usize {
    RESIDENT.with(|p| {
        let (mut block, mut count) = (p.free[class(size, 1).0], 0);
        while !block.is_null() {
            // A freed block holds the next one's address.
            block = unsafe { *block.cast::<*mut u8>() };
            count += 1;
        }
        count
    })
}
// The pools are reached only while `lock` is held.
unsafe impl Sync for Resident {}

/// The class index and block size; a block is aligned to its size, up to a page.
fn class(size: usize, align: usize) -> (usize, usize) {
    let block = size.max(align).max(16).next_power_of_two();
    (block.trailing_zeros() as usize - 4, block)
}

impl Resident {
    const fn new() -> Self {
        Self {
            lock: AtomicBool::new(false),
            pools: UnsafeCell::new(Pools {
                free: [std::ptr::null_mut(); CLASSES],
                next: 0,
                end: 0,
                asked: 0,
            }),
        }
    }
    fn with<T>(&self, f: impl FnOnce(&mut Pools) -> T) -> T {
        while self
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            std::hint::spin_loop();
        }
        let v = f(unsafe { &mut *self.pools.get() });
        self.lock.store(false, Ordering::Release);
        v
    }
}

unsafe impl GlobalAlloc for Resident {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.align() > PAGE {
            return System.alloc(l);
        }
        let (c, block) = class(l.size(), l.align());
        self.with(|p| {
            if block >= WITNESSED {
                p.asked = p.asked.max(block);
            }
            let head = p.free[c];
            if !head.is_null() {
                p.free[c] = *head.cast::<*mut u8>();
                return head;
            }
            if block > SLAB / 4 {
                return platform(block);
            }
            let align = block.min(PAGE);
            let mut at = (p.next + align - 1) & !(align - 1);
            if p.next == 0 || at + block > p.end {
                let slab = platform(SLAB);
                if slab.is_null() {
                    return slab;
                }
                (at, p.end) = (slab as usize, slab as usize + SLAB);
            }
            p.next = at + block;
            at as *mut u8
        })
    }
    unsafe fn dealloc(&self, ptr: *mut u8, l: Layout) {
        if l.align() > PAGE {
            return System.dealloc(ptr, l);
        }
        let c = class(l.size(), l.align()).0;
        self.with(|p| {
            *ptr.cast::<*mut u8>() = p.free[c];
            p.free[c] = ptr;
        })
    }
    unsafe fn realloc(&self, ptr: *mut u8, l: Layout, size: usize) -> *mut u8 {
        if l.align() <= PAGE && class(l.size(), l.align()).0 == class(size, l.align()).0 {
            return ptr;
        }
        let new = self.alloc(Layout::from_size_align_unchecked(size, l.align()));
        if !new.is_null() {
            std::ptr::copy_nonoverlapping(ptr, new, l.size().min(size));
            self.dealloc(ptr, l);
        }
        new
    }
}

#[global_allocator]
static RESIDENT: Resident = Resident::new();

#[test]
fn blocks_are_aligned_reused_by_class_and_grown_in_place_within_a_class() {
    let r = Resident::new();
    for (size, align) in [(1, 1), (24, 8), (100, 64), (5000, 16), (70_000, 4096)] {
        let l = Layout::from_size_align(size, align).unwrap();
        let a = unsafe { r.alloc(l) };
        assert_eq!(a as usize % align.clamp(16, PAGE), 0, "{size} {align}");
        unsafe { r.dealloc(a, l) };
        assert_eq!(
            unsafe { r.alloc(l) },
            a,
            "a freed block is the class's next block"
        );
        let grown = unsafe { r.realloc(a, l, class(size, align).1) };
        assert_eq!(grown, a, "growth within the class keeps the block");
        let moved = unsafe { r.realloc(grown, l, 2 * class(size, align).1) };
        assert_ne!(moved, a, "growth past the class moves the block");
        assert_eq!(unsafe { r.alloc(l) }, a, "and frees the old one");
    }
}
