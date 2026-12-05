//! Aborting panic handler and libc allocator for `#![no_std]` Apple core archives (LLP 1190 C8).
use core::alloc::{GlobalAlloc, Layout};
use core::ffi::c_void;
use core::panic::PanicInfo;
use core::ptr;

const MIN_ALIGN: usize = 16;

extern "C" {
    fn abort() -> !;
    fn malloc(size: usize) -> *mut c_void;
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    fn posix_memalign(memptr: *mut *mut c_void, alignment: usize, size: usize) -> i32;
}

struct System;

#[global_allocator]
static ALLOCATOR: System = System;

unsafe impl GlobalAlloc for System {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let size = layout.size().max(1);
        if layout.align() <= MIN_ALIGN {
            malloc(size).cast()
        } else {
            let mut out = ptr::null_mut();
            let align = layout.align().max(core::mem::size_of::<*mut c_void>());
            if posix_memalign(&mut out, align, size) == 0 {
                out.cast()
            } else {
                ptr::null_mut()
            }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let size = layout.size().max(1);
        if layout.align() <= MIN_ALIGN {
            calloc(1, size).cast()
        } else {
            let ptr = self.alloc(layout);
            if !ptr.is_null() {
                ptr::write_bytes(ptr, 0, layout.size());
            }
            ptr
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        free(ptr.cast());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= MIN_ALIGN {
            realloc(ptr.cast(), new_size.max(1)).cast()
        } else {
            let Ok(new_layout) = Layout::from_size_align(new_size, layout.align()) else {
                return ptr::null_mut();
            };
            let next = self.alloc(new_layout);
            if !next.is_null() {
                ptr::copy_nonoverlapping(ptr, next, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
            next
        }
    }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    unsafe { abort() }
}

/// Unreachable personality stub required when LTO merges prebuilt `core`/`alloc` rlibs
/// built with unwind metadata into an aborting `#![no_std]` staticlib.
#[no_mangle]
pub extern "C" fn rust_eh_personality() {}
