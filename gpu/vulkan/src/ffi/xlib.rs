//! Window owner for the display qualification. The test links Xlib only when selected.
use crate::{Format, Size, SurfaceId, SurfacePlatform, VulkanDevice};
use ash::{khr, vk};
use std::{
    ffi::{c_char, c_int, c_long, c_uint, c_ulong},
    ptr,
    rc::Rc,
};

// SAFETY: These signatures use the Xlib C ABI; display and window belong to the same connection.
#[link(name = "libX11.so.6", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn XInitThreads() -> c_int;
    fn XOpenDisplay(name: *const c_char) -> *mut vk::Display;
    fn XDefaultRootWindow(display: *mut vk::Display) -> c_ulong;
    fn XCreateSimpleWindow(
        display: *mut vk::Display,
        parent: c_ulong,
        x: c_int,
        y: c_int,
        width: c_uint,
        height: c_uint,
        border_width: c_uint,
        border: c_ulong,
        background: c_ulong,
    ) -> c_ulong;
    fn XSelectInput(display: *mut vk::Display, window: c_ulong, mask: c_long) -> c_int;
    fn XCheckTypedWindowEvent(
        display: *mut vk::Display,
        window: c_ulong,
        ty: c_int,
        event: *mut [c_long; 24],
    ) -> c_int;
    fn XGetGeometry(
        display: *mut vk::Display,
        window: c_ulong,
        root: *mut c_ulong,
        x: *mut c_int,
        y: *mut c_int,
        width: *mut c_uint,
        height: *mut c_uint,
        border: *mut c_uint,
        depth: *mut c_uint,
    ) -> c_int;
    fn XMapWindow(display: *mut vk::Display, window: c_ulong) -> c_int;
    fn XResizeWindow(
        display: *mut vk::Display,
        window: c_ulong,
        width: c_uint,
        height: c_uint,
    ) -> c_int;
    fn XSync(display: *mut vk::Display, discard: c_int) -> c_int;
    fn XDestroyWindow(display: *mut vk::Display, window: c_ulong) -> c_int;
    fn XCloseDisplay(display: *mut vk::Display) -> c_int;
}

pub(crate) struct Window {
    display: *mut vk::Display,
    window: c_ulong,
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    use std::time::{Duration, Instant};
    let limit = Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            Instant::now() < limit,
            "window manager did not apply the requested configuration"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Window {
    pub fn open(size: Size) -> Rc<Self> {
        // SAFETY: Initialize before opening any display. The null name selects the host's DISPLAY.
        unsafe {
            assert_ne!(XInitThreads(), 0);
            let display = XOpenDisplay(ptr::null());
            assert!(!display.is_null(), "requires a live X display");
            let window = XCreateSimpleWindow(
                display,
                XDefaultRootWindow(display),
                0,
                0,
                size.width,
                size.height,
                0,
                0,
                0,
            );
            let owner = Rc::new(Self { display, window });
            const STRUCTURE_NOTIFY: c_long = 1 << 17;
            const MAP_NOTIFY: c_int = 19;
            XSelectInput(display, window, STRUCTURE_NOTIFY);
            XMapWindow(display, window);
            XSync(display, 0);
            // XEvent has the size and alignment of its public pad of 24 C longs.
            let mut event = [0; 24];
            wait_until(|| XCheckTypedWindowEvent(display, window, MAP_NOTIFY, &mut event) != 0);
            owner
        }
    }

    pub fn attach(self: &Rc<Self>, d: &mut VulkanDevice, size: Size) {
        assert_eq!(d.cx.platform(), Some(SurfacePlatform::Xlib));
        // SAFETY: The device retains this owner. The Xlib loader creates one fresh surface
        // with the supplied instance and default allocator and transfers its ownership.
        unsafe {
            d.attach_native_surface(
                SurfaceId(0),
                size,
                Format::Bgra8Unorm,
                self.clone(),
                |entry, instance, w| {
                    khr::xlib_surface::Instance::new(entry, instance).create_xlib_surface(
                        &vk::XlibSurfaceCreateInfoKHR::default()
                            .dpy(w.display)
                            .window(w.window),
                        None,
                    )
                },
            )
        }
        .unwrap();
    }

    pub fn resize(&self, size: Size) {
        // SAFETY: The mapped window is live and each geometry output points to writable
        // storage of its native type. The manager can apply the size after XSync returns.
        unsafe {
            XResizeWindow(self.display, self.window, size.width, size.height);
            XSync(self.display, 0);
            wait_until(|| {
                let (mut root, mut x, mut y, mut w, mut h, mut border, mut depth) =
                    Default::default();
                XGetGeometry(
                    self.display,
                    self.window,
                    &mut root,
                    &mut x,
                    &mut y,
                    &mut w,
                    &mut h,
                    &mut border,
                    &mut depth,
                ) != 0
                    && (w, h) == (size.width, size.height)
            });
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: This is the last owner. Every surface was destroyed before releasing its owner.
        unsafe {
            XDestroyWindow(self.display, self.window);
            XCloseDisplay(self.display);
        }
    }
}
