//! Monotonic clock, interrupt descriptor, and Android NDK Looper/Choreographer bindings (LLP 1187.001 B4).
use super::*;
use exact_gpu_device::NoticeWake;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
};
use std::thread::{self, ThreadId};

/// Current monotonic timestamp in nanoseconds (`CLOCK_MONOTONIC` on Unix, QPC on Windows).
pub(crate) fn monotonic_ns() -> u64 {
    #[cfg(unix)]
    {
        #[repr(C)]
        struct Timespec {
            tv_sec: std::ffi::c_long,
            tv_nsec: std::ffi::c_long,
        }
        unsafe extern "C" {
            fn clock_gettime(clk_id: std::ffi::c_int, tp: *mut Timespec) -> std::ffi::c_int;
        }
        const CLOCK_MONOTONIC: std::ffi::c_int = 1;
        let mut ts = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is local stack storage matching the C `struct timespec` ABI.
        let rc = unsafe { clock_gettime(CLOCK_MONOTONIC, &mut ts) };
        if rc == 0 && ts.tv_sec >= 0 && ts.tv_nsec >= 0 {
            (ts.tv_sec as u64)
                .saturating_mul(1_000_000_000)
                .saturating_add(ts.tv_nsec as u64)
        } else {
            0
        }
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn QueryPerformanceCounter(lp_performance_count: *mut i64) -> i32;
            fn QueryPerformanceFrequency(lp_frequency: *mut i64) -> i32;
        }
        let mut count = 0i64;
        let mut freq = 0i64;
        // SAFETY: Both pointers reference valid local `i64` variables.
        let ok = unsafe {
            QueryPerformanceFrequency(&mut freq) != 0 && QueryPerformanceCounter(&mut count) != 0
        };
        if ok && freq > 0 && count >= 0 {
            ((count as u128).saturating_mul(1_000_000_000) / (freq as u128)) as u64
        } else {
            0
        }
    }
}

impl Context {
    /// Reads the monotonic clock in nanoseconds, or a scripted test timestamp when active.
    pub fn clock_ns(&self) -> u64 {
        #[cfg(any(test, feature = "surface-tests"))]
        if let Some(now) = self.trace.borrow().clock_ns {
            return now;
        }
        monotonic_ns()
    }
}

/// Shared wake signal shared between `VulkanInterrupt`, `NoticeWake`, and `VulkanFrameExecutor`.
#[derive(Default)]
pub(crate) struct WakeInner {
    registered: OnceLock<ThreadId>,
    active: AtomicBool,
    wake: OnceLock<NoticeWake>,
    own: AtomicBool,
    served: AtomicU64,
    #[cfg(target_os = "android")]
    event_fd: std::sync::atomic::AtomicI32,
}

/// Exclusive ownership claim of a [`WakeInner`] while an executor is live.
pub(crate) struct WakeClaim(Arc<WakeInner>);

impl Drop for WakeClaim {
    fn drop(&mut self) {
        self.0.active.store(false, SeqCst);
    }
}

impl Drop for WakeInner {
    fn drop(&mut self) {
        #[cfg(target_os = "android")]
        {
            let fd = self.event_fd.swap(-1, SeqCst);
            if fd >= 0 {
                // SAFETY: `fd` was opened by `WakeInner` and removed from `ALooper` before drop.
                unsafe { android::close(fd) };
            }
        }
    }
}

impl WakeInner {
    pub fn new() -> Self {
        Self {
            registered: OnceLock::new(),
            active: AtomicBool::new(false),
            wake: OnceLock::new(),
            own: AtomicBool::new(false),
            served: AtomicU64::new(0),
            #[cfg(target_os = "android")]
            event_fd: std::sync::atomic::AtomicI32::new(-1),
        }
    }

    /// Binds the current frame thread and claims exclusive ownership until dropped.
    pub fn claim(self: &Arc<Self>) -> std::result::Result<WakeClaim, String> {
        self.register()?;
        if self
            .active
            .compare_exchange(false, true, SeqCst, SeqCst)
            .is_err()
        {
            return Err(
                "VulkanInterrupt is already claimed by a live VulkanFrameExecutor; fix: create a separate VulkanInterrupt or drop the existing executor first"
                    .into(),
            );
        }
        Ok(WakeClaim(self.clone()))
    }

    pub fn register(&self) -> std::result::Result<(), String> {
        let current = thread::current().id();
        if let Some(&prev) = self.registered.get()
            && prev != current
        {
            return Err(
                "VulkanInterrupt is already registered on another frame thread; fix: make a new VulkanInterrupt for this executor"
                    .into(),
            );
        }
        let _ = self.registered.set(current);
        #[cfg(target_os = "android")]
        if self.event_fd.load(SeqCst) < 0 {
            let fd = android::open_eventfd()?;
            if self
                .event_fd
                .compare_exchange(-1, fd, SeqCst, SeqCst)
                .is_err()
            {
                // SAFETY: Lost race opening `eventfd`; this duplicate descriptor is not shared.
                unsafe { android::close(fd) };
            }
        }
        Ok(())
    }

    pub fn raise(&self) {
        if self
            .registered
            .get()
            .is_some_and(|id| *id == thread::current().id())
        {
            self.own.store(true, SeqCst);
        }
        #[cfg(target_os = "android")]
        {
            let fd = self.event_fd.load(SeqCst);
            if fd >= 0 {
                android::write_eventfd(fd);
            }
        }
    }

    pub fn knows(&self, wake: &NoticeWake) -> bool {
        if let Some(known) = self.wake.get() {
            return known == wake;
        }
        self.own.store(false, SeqCst);
        wake.replies_ready();
        self.own.swap(false, SeqCst) && self.wake.set(wake.clone()).is_ok()
    }

    pub fn serve(&self, generation: Option<u32>) {
        self.served
            .store(generation.map_or(0, |g| u64::from(g) + 1), SeqCst);
    }

    pub fn drain(&self) {
        #[cfg(target_os = "android")]
        {
            let fd = self.event_fd.load(SeqCst);
            if fd >= 0 {
                android::drain_eventfd(fd);
            }
        }
    }
}

/// Raw display timelines extracted from one Choreographer callback invocation.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct RawVsync {
    pub timelines: [(u64, u64); 16],
    pub len: usize,
    pub preferred: usize,
    pub kind: exact_gpu_device::TargetKind,
}

#[cfg(target_os = "android")]
pub(crate) mod android {
    use super::WakeInner;
    use std::ffi::{CStr, c_char, c_int, c_void};
    use std::num::NonZeroU32;
    use std::ptr::NonNull;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Acquire, Ordering::Release},
    };
    use std::thread::{self, ThreadId};

    #[repr(C)]
    pub(crate) struct ALooper {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub(crate) struct AChoreographer {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub(crate) struct AChoreographerFrameCallbackData {
        _private: [u8; 0],
    }

    type LooperCb = unsafe extern "C" fn(c_int, c_int, *mut c_void) -> c_int;
    type VsyncCb = unsafe extern "C" fn(*const AChoreographerFrameCallbackData, *mut c_void);
    type Frame64Cb = unsafe extern "C" fn(i64, *mut c_void);

    const ALOOPER_PREPARE_ALLOW_NON_CALLBACKS: c_int = 1;
    const ALOOPER_EVENT_INPUT: c_int = 1;
    const ALOOPER_POLL_ERROR: c_int = -4;
    const LOOPER_WAKE_IDENT: c_int = 1;
    const EFD_NONBLOCK: c_int = 0o4000;
    const EFD_CLOEXEC: c_int = 0o2000000;

    #[cfg(target_pointer_width = "64")]
    const RTLD_NOW: c_int = 2;
    #[cfg(target_pointer_width = "32")]
    const RTLD_NOW: c_int = 0;
    const RTLD_LOCAL: c_int = 0;

    unsafe extern "C" {
        fn eventfd(initval: u32, flags: c_int) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
        pub(super) fn close(fd: c_int) -> c_int;
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    pub(super) fn open_eventfd() -> Result<c_int, String> {
        // SAFETY: Valid flags with initial value zero.
        let fd = unsafe { eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC) };
        if fd < 0 {
            let err = std::io::Error::last_os_error();
            return Err(format!(
                "create Android frame wake descriptor: {err}; fix: check process file descriptor limits"
            ));
        }
        Ok(fd)
    }

    pub(super) fn write_eventfd(fd: c_int) {
        let one = 1u64;
        // SAFETY: `one` is an initialized 8-byte buffer and `fd` is an open eventfd.
        let _ = unsafe { write(fd, (&raw const one).cast(), std::mem::size_of::<u64>()) };
    }

    pub(super) fn drain_eventfd(fd: c_int) {
        let mut count = 0u64;
        loop {
            // SAFETY: `count` is writable 8-byte storage and `fd` is a non-blocking eventfd.
            let n = unsafe { read(fd, (&raw mut count).cast(), std::mem::size_of::<u64>()) };
            if n <= 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
        }
    }

    #[derive(Clone, Copy)]
    struct VsyncApi {
        post_vsync: unsafe extern "C" fn(*mut AChoreographer, VsyncCb, *mut c_void),
        timelines_len: unsafe extern "C" fn(*const AChoreographerFrameCallbackData) -> usize,
        preferred_timeline: unsafe extern "C" fn(*const AChoreographerFrameCallbackData) -> usize,
        expected_ns: unsafe extern "C" fn(*const AChoreographerFrameCallbackData, usize) -> i64,
        deadline_ns: unsafe extern "C" fn(*const AChoreographerFrameCallbackData, usize) -> i64,
    }

    pub(crate) struct AndroidLib {
        handle: NonNull<c_void>,
        looper_prepare: unsafe extern "C" fn(c_int) -> *mut ALooper,
        looper_acquire: unsafe extern "C" fn(*mut ALooper),
        looper_release: unsafe extern "C" fn(*mut ALooper),
        looper_poll_once:
            unsafe extern "C" fn(c_int, *mut c_int, *mut c_int, *mut *mut c_void) -> c_int,
        looper_add_fd: unsafe extern "C" fn(
            *mut ALooper,
            c_int,
            c_int,
            c_int,
            Option<LooperCb>,
            *mut c_void,
        ) -> c_int,
        looper_remove_fd: unsafe extern "C" fn(*mut ALooper, c_int) -> c_int,
        choreographer_get: unsafe extern "C" fn() -> *mut AChoreographer,
        vsync: Option<VsyncApi>,
        post_frame64: Option<unsafe extern "C" fn(*mut AChoreographer, Frame64Cb, *mut c_void)>,
        window_acquire: Option<unsafe extern "C" fn(*mut c_void)>,
        window_release: Option<unsafe extern "C" fn(*mut c_void)>,
        window_set_frame_rate: Option<unsafe extern "C" fn(*mut c_void, f32, i8) -> i32>,
    }

    // SAFETY: Resolved function pointers live for the loaded `libandroid.so` handle lifetime.
    unsafe impl Send for AndroidLib {}
    // SAFETY: Concurrent access only reads immutable function pointers while `AndroidLib` is live.
    unsafe impl Sync for AndroidLib {}

    impl Drop for AndroidLib {
        fn drop(&mut self) {
            // SAFETY: `self.handle` came from a paired `dlopen("libandroid.so")` call.
            unsafe { dlclose(self.handle.as_ptr()) };
        }
    }

    unsafe fn sym_opt<T>(handle: *mut c_void, name: &CStr) -> Option<T> {
        // SAFETY: `handle` is an open `dlopen` handle and `name` is NUL-terminated.
        let ptr = unsafe { dlsym(handle, name.as_ptr()) };
        if ptr.is_null() {
            None
        } else {
            // SAFETY: Caller specifies the exact C ABI signature matching the Android NDK symbol.
            Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
        }
    }

    unsafe fn sym_req<T>(handle: *mut c_void, name: &CStr) -> Result<T, String> {
        // SAFETY: Delegates directly to `sym_opt` with a non-null library handle.
        unsafe { sym_opt(handle, name) }.ok_or_else(|| {
            format!(
                "missing NDK symbol {}; fix: run on Android API 24+",
                name.to_string_lossy()
            )
        })
    }

    impl AndroidLib {
        pub fn open() -> Result<Arc<Self>, String> {
            // SAFETY: `libandroid.so` path literal is NUL-terminated static storage.
            let raw = unsafe { dlopen(c"libandroid.so".as_ptr(), RTLD_NOW | RTLD_LOCAL) };
            let handle = NonNull::new(raw).ok_or_else(|| {
                "could not open libandroid.so; fix: run the Android executor on Android".to_string()
            })?;
            let h = handle.as_ptr();
            // SAFETY: All queried symbol names match Android NDK headers in `looper.h`,
            // `choreographer.h`, and `native_window.h`.
            unsafe {
                let vsync = (|| -> Option<VsyncApi> {
                    Some(VsyncApi {
                        post_vsync: sym_opt(h, c"AChoreographer_postVsyncCallback")?,
                        timelines_len: sym_opt(
                            h,
                            c"AChoreographerFrameCallbackData_getFrameTimelinesLength",
                        )?,
                        preferred_timeline: sym_opt(
                            h,
                            c"AChoreographerFrameCallbackData_getPreferredFrameTimelineIndex",
                        )?,
                        expected_ns: sym_opt(
                            h,
                            c"AChoreographerFrameCallbackData_getFrameTimelineExpectedPresentationTimeNanos",
                        )?,
                        deadline_ns: sym_opt(
                            h,
                            c"AChoreographerFrameCallbackData_getFrameTimelineDeadlineNanos",
                        )?,
                    })
                })();
                Ok(Arc::new(Self {
                    handle,
                    looper_prepare: sym_req(h, c"ALooper_prepare")?,
                    looper_acquire: sym_req(h, c"ALooper_acquire")?,
                    looper_release: sym_req(h, c"ALooper_release")?,
                    looper_poll_once: sym_req(h, c"ALooper_pollOnce")?,
                    looper_add_fd: sym_req(h, c"ALooper_addFd")?,
                    looper_remove_fd: sym_req(h, c"ALooper_removeFd")?,
                    choreographer_get: sym_req(h, c"AChoreographer_getInstance")?,
                    vsync,
                    post_frame64: sym_opt(h, c"AChoreographer_postFrameCallback64"),
                    window_acquire: sym_opt(h, c"ANativeWindow_acquire"),
                    window_release: sym_opt(h, c"ANativeWindow_release"),
                    window_set_frame_rate: sym_opt(h, c"ANativeWindow_setFrameRate"),
                }))
            }
        }
    }

    /// Reference-counted `ANativeWindow` handle used on the frame thread to configure frame rate.
    pub(crate) struct AndroidWindow {
        ptr: NonNull<c_void>,
        lib: Arc<AndroidLib>,
    }

    impl AndroidWindow {
        /// Acquires an NDK reference to `window`.
        ///
        /// # Safety
        ///
        /// `window` must point to a live `ANativeWindow`.
        pub unsafe fn acquire(lib: Arc<AndroidLib>, window: *mut c_void) -> Result<Self, String> {
            let ptr = NonNull::new(window).ok_or_else(|| {
                "null ANativeWindow handle; fix: supply an acquired ANativeWindow".to_string()
            })?;
            let acquire = lib.window_acquire.ok_or_else(|| {
                "missing ANativeWindow_acquire in libandroid.so; fix: run on Android".to_string()
            })?;
            if lib.window_release.is_none() {
                return Err(
                    "missing ANativeWindow_release in libandroid.so; fix: run on Android"
                        .to_string(),
                );
            }
            // SAFETY: Caller guarantees `window` is a valid `ANativeWindow` for this acquire.
            unsafe { acquire(ptr.as_ptr()) };
            Ok(Self { ptr, lib })
        }

        /// Calls `ANativeWindow_setFrameRate` when available (API 30+).
        pub fn set_frame_rate(&self, hz: NonZeroU32) -> Result<(), String> {
            let Some(set_rate) = self.lib.window_set_frame_rate else {
                return Ok(());
            };
            // SAFETY: `self.ptr` owns an acquired `ANativeWindow` reference on the frame thread.
            let rc = unsafe { set_rate(self.ptr.as_ptr(), hz.get() as f32, 0) };
            if rc < 0 {
                return Err(format!(
                    "ANativeWindow_setFrameRate({hz}) failed ({rc}); fix: request a supported display frame rate"
                ));
            }
            Ok(())
        }
    }

    impl Drop for AndroidWindow {
        fn drop(&mut self) {
            if let Some(release) = self.lib.window_release {
                // SAFETY: `self.ptr` acquired one reference in `AndroidWindow::acquire`.
                unsafe { release(self.ptr.as_ptr()) };
            }
        }
    }

    struct CallbackSlot {
        frame_thread: ThreadId,
        alive: AtomicBool,
        pending: AtomicBool,
        prev_frame64_ns: std::sync::atomic::AtomicU64,
        lib: Arc<AndroidLib>,
        delivered: Mutex<Option<super::RawVsync>>,
    }

    unsafe extern "C" fn vsync_cb(data: *const AChoreographerFrameCallbackData, user: *mut c_void) {
        if user.is_null() {
            return;
        }
        // SAFETY: `user` came from `Arc::into_raw` paired one-for-one with a posted callback.
        let slot = unsafe { Arc::from_raw(user.cast::<CallbackSlot>()) };
        slot.pending.store(false, Release);
        if !slot.alive.load(Acquire) || thread::current().id() != slot.frame_thread {
            return;
        }
        let raw = match (slot.lib.vsync, data.is_null()) {
            (Some(api), false) => {
                // SAFETY: `data` is live for the duration of this Choreographer vsync callback.
                unsafe {
                    let total = (api.timelines_len)(data);
                    let preferred = (api.preferred_timeline)(data);
                    let mut timelines = [(0u64, 0u64); 16];
                    let count = total.min(timelines.len());
                    for (idx, item) in timelines.iter_mut().take(count).enumerate() {
                        let expected = (api.expected_ns)(data, idx).max(0) as u64;
                        let deadline = (api.deadline_ns)(data, idx).max(0) as u64;
                        *item = (expected, deadline);
                    }
                    super::RawVsync {
                        timelines,
                        len: count,
                        preferred,
                        kind: exact_gpu_device::TargetKind::Display,
                    }
                }
            }
            _ => super::RawVsync {
                timelines: [(0, 0); 16],
                len: 0,
                preferred: 0,
                kind: exact_gpu_device::TargetKind::Display,
            },
        };
        if let Ok(mut guard) = slot.delivered.lock() {
            *guard = Some(raw);
        }
    }

    unsafe extern "C" fn frame64_cb(frame_time_ns: i64, user: *mut c_void) {
        if user.is_null() {
            return;
        }
        // SAFETY: `user` came from `Arc::into_raw` paired one-for-one with a posted callback.
        let slot = unsafe { Arc::from_raw(user.cast::<CallbackSlot>()) };
        slot.pending.store(false, Release);
        if !slot.alive.load(Acquire) || thread::current().id() != slot.frame_thread {
            return;
        }
        let now = super::monotonic_ns();
        let frame_ns = frame_time_ns.max(0) as u64;
        let prev = slot
            .prev_frame64_ns
            .swap(frame_ns.max(1), std::sync::atomic::Ordering::AcqRel);
        let (timelines, len) =
            crate::pacing::machine::frame64_timelines(now, (prev > 0).then_some(prev), frame_ns);
        let raw = super::RawVsync {
            timelines,
            len,
            preferred: 0,
            kind: exact_gpu_device::TargetKind::Forecast,
        };
        if let Ok(mut guard) = slot.delivered.lock() {
            *guard = Some(raw);
        }
    }

    /// Frame-thread `ALooper` and `AChoreographer` state. Zero second threads.
    pub(crate) struct AndroidClock {
        lib: Arc<AndroidLib>,
        looper: NonNull<ALooper>,
        choreographer: *mut AChoreographer,
        wake_fd: c_int,
        slot: Arc<CallbackSlot>,
        _wake_owner: Arc<WakeInner>,
    }

    impl AndroidClock {
        pub fn new(wake: Arc<WakeInner>) -> Result<Self, String> {
            wake.register()?;
            let lib = AndroidLib::open()?;
            // SAFETY: Prepares the thread-local looper on the frame thread with non-callback fd mode.
            let looper = unsafe { (lib.looper_prepare)(ALOOPER_PREPARE_ALLOW_NON_CALLBACKS) };
            let looper = NonNull::new(looper).ok_or_else(|| {
                "ALooper_prepare returned null on frame thread; fix: run on an OS thread"
                    .to_string()
            })?;
            // SAFETY: Acquires our own `ALooper` reference paired with `ALooper_release` on Drop.
            unsafe { (lib.looper_acquire)(looper.as_ptr()) };
            let wake_fd = wake.event_fd.load(Acquire);
            // SAFETY: Registers `wake_fd` for input readiness on this thread's looper.
            let added = unsafe {
                (lib.looper_add_fd)(
                    looper.as_ptr(),
                    wake_fd,
                    LOOPER_WAKE_IDENT,
                    ALOOPER_EVENT_INPUT,
                    None,
                    std::ptr::null_mut(),
                )
            };
            if added < 0 {
                // SAFETY: Paired release on failure path before returning error.
                unsafe { (lib.looper_release)(looper.as_ptr()) };
                return Err(
                    "ALooper_addFd failed for frame wake; fix: verify frame thread ALooper state"
                        .into(),
                );
            }
            // SAFETY: `looper_prepare` already attached a looper to this thread.
            let choreographer = unsafe { (lib.choreographer_get)() };
            if choreographer.is_null() {
                // SAFETY: Undo `ALooper_addFd` and release `ALooper` reference on error.
                unsafe {
                    (lib.looper_remove_fd)(looper.as_ptr(), wake_fd);
                    (lib.looper_release)(looper.as_ptr());
                }
                return Err(
                    "AChoreographer_getInstance returned null; fix: run on Android API 24+".into(),
                );
            }
            if lib.vsync.is_none() && lib.post_frame64.is_none() {
                // SAFETY: Cleanly unregister looper fd before returning error.
                unsafe {
                    (lib.looper_remove_fd)(looper.as_ptr(), wake_fd);
                    (lib.looper_release)(looper.as_ptr());
                }
                return Err(
                    "AChoreographer vsync and 64-bit frame callbacks absent; fix: run on Android API 29+"
                        .into(),
                );
            }
            let slot = Arc::new(CallbackSlot {
                frame_thread: thread::current().id(),
                alive: AtomicBool::new(true),
                pending: AtomicBool::new(false),
                prev_frame64_ns: std::sync::atomic::AtomicU64::new(0),
                lib: lib.clone(),
                delivered: Mutex::new(None),
            });
            Ok(Self {
                lib,
                looper,
                choreographer,
                wake_fd,
                slot,
                _wake_owner: wake,
            })
        }

        /// Requests the next one-shot vsync callback if none is already pending.
        pub fn post_next(&mut self) -> Result<(), String> {
            if self.slot.pending.load(Acquire) {
                return Ok(());
            }
            if let Some(api) = self.lib.vsync {
                self.slot.pending.store(true, Release);
                let raw_slot = Arc::into_raw(self.slot.clone()).cast_mut().cast();
                // SAFETY: Frame thread owns `choreographer`; `raw_slot` releases inside `vsync_cb`.
                unsafe { (api.post_vsync)(self.choreographer, vsync_cb, raw_slot) };
                Ok(())
            } else if let Some(post64) = self.lib.post_frame64 {
                self.slot.pending.store(true, Release);
                let raw_slot = Arc::into_raw(self.slot.clone()).cast_mut().cast();
                // SAFETY: Frame thread owns `choreographer`; `raw_slot` releases inside `frame64_cb`.
                unsafe { post64(self.choreographer, frame64_cb, raw_slot) };
                Ok(())
            } else {
                Err("no Android Choreographer callback API available; fix: run on API 29+".into())
            }
        }

        /// Polls the frame thread's `ALooper` until `until`, wake descriptor readiness, or a vsync callback.
        pub fn poll_once(&mut self, until: Option<u64>) -> Result<Option<super::RawVsync>, String> {
            let now = super::monotonic_ns();
            let timeout_ms: c_int = match until {
                None => -1,
                Some(deadline) if deadline <= now => return Ok(self.take_delivered()),
                Some(deadline) => deadline
                    .saturating_sub(now)
                    .div_ceil(1_000_000)
                    .clamp(1, i32::MAX as u64) as c_int,
            };
            let mut fd = 0;
            let mut events = 0;
            let mut data = std::ptr::null_mut();
            // SAFETY: Running on the frame thread whose `ALooper` was prepared in `AndroidClock::new`.
            let rc =
                unsafe { (self.lib.looper_poll_once)(timeout_ms, &mut fd, &mut events, &mut data) };
            if rc == ALOOPER_POLL_ERROR {
                return Err(
                    "ALooper_pollOnce failed on Android frame thread; fix: keep executor on its creating ALooper thread"
                        .into(),
                );
            }
            Ok(self.take_delivered())
        }

        pub fn take_delivered(&self) -> Option<super::RawVsync> {
            self.slot.delivered.lock().ok().and_then(|mut g| g.take())
        }

        pub fn is_pending(&self) -> bool {
            self.slot.pending.load(Acquire)
        }
    }

    impl Drop for AndroidClock {
        fn drop(&mut self) {
            self.slot.alive.store(false, Release);
            // SAFETY: Removes `wake_fd` and releases our `ALooper` reference while `WakeInner` stays live.
            unsafe {
                (self.lib.looper_remove_fd)(self.looper.as_ptr(), self.wake_fd);
                (self.lib.looper_release)(self.looper.as_ptr());
            }
        }
    }
}
