//! The native handle owns its context, values and output buffers. It is
//! thread local. Only compile_module can construct a readable bytecode image.
#![allow(unsafe_code)]
use exact_js_vm_api::*;
use serde_json::Value as Json;
use std::{
    ffi::{c_char, c_int, c_void, CString},
    ptr::NonNull,
    slice,
};

unsafe extern "C" {
    fn eq_inputs(e: *mut c_void, seed: *const u8, clock_ms: i64, zone_minutes: i32);
    fn eq_new(limit: usize, stack: usize) -> *mut c_void;
    fn eq_new_arena(limit: usize, stack: usize) -> *mut c_void;
    fn eq_peak(e: *mut c_void) -> usize;
    fn eq_checkpoint_size(e: *mut c_void) -> usize;
    fn eq_checkpoint(e: *mut c_void) -> *mut c_void;
    fn eq_checkpoint_free(image: *mut c_void);
    fn eq_checkpoint_restore(e: *mut c_void, image: *const c_void);
    fn eq_free(e: *mut c_void);
    fn eq_begin(e: *mut c_void, fuel: u64);
    fn eq_compiler(e: *mut c_void);
    fn eq_compile(
        e: *mut c_void,
        source: *const c_char,
        size: usize,
        module: c_int,
        len: *mut usize,
    ) -> *mut u8;
    fn eq_release(e: *mut c_void, bytes: *mut c_void);
    fn eq_load(e: *mut c_void, bytes: *const u8, size: usize, module: c_int) -> c_int;
    fn eq_dispatch(e: *mut c_void, wire: *const c_char, size: usize) -> c_int;
    fn eq_error(e: *mut c_void) -> c_int;
    fn eq_clear_result(e: *mut c_void);
    fn eq_result(e: *mut c_void, size: *mut usize) -> *const u8;
    fn eq_job(e: *mut c_void) -> c_int;
    fn eq_charge(e: *mut c_void) -> usize;
    fn eq_spent(e: *mut c_void) -> u64;
    fn eq_front(e: *mut c_void, id: *mut u64, op: *mut u32, size: *mut usize) -> *const u8;
    fn eq_pop(e: *mut c_void);
}

pub struct Engine(
    pub(crate) NonNull<c_void>,
    #[cfg(test)] pub(crate) usize,
    #[cfg(test)] pub(crate) std::cell::Cell<usize>,
);
#[derive(Clone)]
pub struct Module {
    installer: std::sync::Arc<[u8]>,
    module: std::sync::Arc<[u8]>,
}
impl Module {
    pub fn byte_len(&self) -> usize {
        self.module.len()
    }
}
pub(crate) struct Image(NonNull<c_void>);
impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: this handle owns exactly one native heap image.
        unsafe { eq_checkpoint_free(self.0.as_ptr()) }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: eq_new transferred this one handle to us.
        unsafe { eq_free(self.0.as_ptr()) }
    }
}
impl Engine {
    pub fn new(limit: usize, stack: usize) -> Result<Self, Failure> {
        Self::with_allocator(limit, stack, false)
    }
    pub(crate) fn with_allocator(limit: usize, stack: usize, arena: bool) -> Result<Self, Failure> {
        // SAFETY: scalar configuration. Null means the context could not fit.
        let ptr = unsafe {
            if arena {
                eq_new_arena(limit, stack)
            } else {
                eq_new(limit, stack)
            }
        };
        NonNull::new(ptr)
            .map(|p| {
                Self(
                    p,
                    #[cfg(test)]
                    0,
                    #[cfg(test)]
                    std::cell::Cell::new(0),
                )
            })
            .ok_or(Failure::Limit(LimitKind::Heap))
    }
    pub(crate) fn peak(&self) -> usize {
        // SAFETY: the handle owns the allocator.
        unsafe { eq_peak(self.0.as_ptr()) }
    }
    pub(crate) fn image_size(&self) -> usize {
        // SAFETY: observation on the engine outside execution.
        unsafe { eq_checkpoint_size(self.0.as_ptr()) }
    }
    pub(crate) fn image(&self) -> Option<Image> {
        // SAFETY: the engine copies its idle arena into a new owned allocation.
        NonNull::new(unsafe { eq_checkpoint(self.0.as_ptr()) }).map(Image)
    }
    pub(crate) fn restore(&mut self, image: &Image) {
        // SAFETY: the local checkpoint API only calls this on the original
        // still-live engine, at a quiescent boundary.
        unsafe { eq_checkpoint_restore(self.0.as_ptr(), image.0.as_ptr()) };
    }
    pub fn begin(&mut self, fuel: u64) {
        // SAFETY: exclusive access to a live runtime.
        unsafe { eq_begin(self.0.as_ptr(), fuel) }
    }
    pub(crate) fn result(&self) -> String {
        let mut len = 0;
        // SAFETY: the native result remains valid until the next mutable call.
        unsafe {
            let p = eq_result(self.0.as_ptr(), &mut len);
            if p.is_null() {
                return String::new();
            }
            let text = String::from_utf8_lossy(slice::from_raw_parts(p, len)).into_owned();
            eq_clear_result(self.0.as_ptr());
            text
        }
    }
    pub(crate) fn error(&self) -> Failure {
        // SAFETY: only called after a native operation returned an exception.
        match unsafe { eq_error(self.0.as_ptr()) } {
            1 => Failure::Limit(LimitKind::Fuel),
            2 => Failure::Limit(LimitKind::Heap),
            3 => Failure::Thrown("exception could not be rendered".into()),
            _ => Failure::Thrown(self.result()),
        }
    }
    pub fn compile_module(src: &[u8]) -> Result<Module, Refusal> {
        fn bake(src: &[u8]) -> Result<Module, Failure> {
            let mut e = Engine::new(256 << 20, 512 << 10)?;
            e.begin(1_000_000);
            // SAFETY: this dedicated runtime has no module or executing jobs.
            unsafe { eq_compiler(e.0.as_ptr()) };
            let compile = |src: &[u8], module: bool| {
                let src = CString::new(src)
                    .map_err(|_| Refusal::new("Source", "remove the embedded NUL"))?;
                let mut len = 0;
                // SAFETY: QuickJS requires one trailing NUL outside the counted
                // source. The returned allocation belongs to this same runtime.
                unsafe {
                    let ptr = eq_compile(
                        e.0.as_ptr(),
                        src.as_ptr(),
                        src.as_bytes().len(),
                        module.into(),
                        &mut len,
                    );
                    if ptr.is_null() {
                        return Err(e.error());
                    }
                    let bytes = std::sync::Arc::from(slice::from_raw_parts(ptr, len));
                    eq_release(e.0.as_ptr(), ptr.cast());
                    Ok(bytes)
                }
            };
            Ok(Module {
                installer: compile(include_bytes!("door.js"), false)?,
                module: compile(src, true)?,
            })
        }
        std::str::from_utf8(src)
            .map_err(|_| Refusal::new("Source", "supply UTF-8 ES module source"))?;
        bake(src).map_err(|e| Refusal::new("Source", format!("{e:?}")))
    }
    pub fn load(&mut self, m: &Module, inputs: &SessionInputs) -> Result<(), Failure> {
        let zone = session_zone(inputs)?;
        // SAFETY: the engine copies exactly the 32 bytes of the session seed.
        unsafe {
            eq_inputs(
                self.0.as_ptr(),
                inputs.random_seed.as_ptr(),
                inputs.clock_ms,
                zone,
            )
        };
        for (bytes, module) in [(&m.installer, 0), (&m.module, 1)] {
            // SAFETY: both private blobs came from this version's compiler.
            // Foreign bytes never enter QuickJS's trusting object reader.
            match unsafe { eq_load(self.0.as_ptr(), bytes.as_ptr(), bytes.len(), module) } {
                0 => (),
                -2 => {
                    return Err(Refusal::new(
                        "LaunchEffect",
                        "initialize without a pending host operation",
                    )
                    .into())
                }
                _ => return Err(self.error()),
            }
        }
        Ok(())
    }
    pub fn dispatch(&mut self, msg: Json) -> Result<String, Failure> {
        let wire = msg.to_string();
        // SAFETY: the counted UTF-8 string lives across the synchronous call.
        if unsafe { eq_dispatch(self.0.as_ptr(), wire.as_ptr().cast(), wire.len()) } < 0 {
            Err(self.error())
        } else {
            Ok(self.result())
        }
    }
    pub fn job(&mut self) -> Result<bool, Failure> {
        #[cfg(test)]
        {
            self.1 += 1;
        }
        // SAFETY: exclusive access to this realm's job queue.
        match unsafe { eq_job(self.0.as_ptr()) } {
            n if n < 0 => Err(self.error()),
            n => Ok(n > 0),
        }
    }
    pub fn posts(
        &mut self,
        host: &mut dyn Host,
        posted: &mut Vec<RequestId>,
    ) -> Result<(), Failure> {
        loop {
            let (mut id, mut op, mut len) = (0, 0, 0);
            // SAFETY: front borrows the head until pop. Decode to owned values
            // before releasing it or invoking host code.
            let args = unsafe {
                let ptr = eq_front(self.0.as_ptr(), &mut id, &mut op, &mut len);
                if ptr.is_null() {
                    return Ok(());
                }
                let data = slice::from_raw_parts(ptr, len);
                let args = crate::host_args(data);
                eq_pop(self.0.as_ptr());
                args?
            };
            let id = RequestId(id);
            posted.push(id);
            host.post(id, op, args);
        }
    }
    pub fn charge(&self) -> usize {
        // SAFETY: observation over a live, idle runtime.
        unsafe { eq_charge(self.0.as_ptr()) }
    }
    pub fn spent(&self) -> u64 {
        // SAFETY: this counter belongs to our live handle.
        unsafe { eq_spent(self.0.as_ptr()) }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn eq_random_at(seed: *const [u8; 32], position: u64) -> f64 {
    // SAFETY: native.c supplies its live engine's inline 32-byte seed.
    exact_js_builtins_core::random(unsafe { &*seed }, position)
}

#[cfg(feature = "scoreboard")]
impl Module {
    /// The linked-size instrument uses one module baked by this build's compiler.
    pub fn linked_fixture() -> Self {
        Self {
            installer: include_bytes!(concat!(env!("OUT_DIR"), "/door.bc"))
                .as_slice()
                .into(),
            module: include_bytes!(concat!(env!("OUT_DIR"), "/minimal.bc"))
                .as_slice()
                .into(),
        }
    }
    pub fn linked_launch_fixture(source: &str) -> Self {
        assert_eq!(
            source,
            include_str!(concat!(env!("OUT_DIR"), "/launch.mjs"))
        );
        Self {
            installer: include_bytes!(concat!(env!("OUT_DIR"), "/door.bc"))
                .as_slice()
                .into(),
            module: include_bytes!(concat!(env!("OUT_DIR"), "/launch.bc"))
                .as_slice()
                .into(),
        }
    }
    pub fn compile_linked_fixture() -> Self {
        Engine::compile_module(include_bytes!("../build/minimal.mjs")).unwrap()
    }
}

fn session_zone(inputs: &SessionInputs) -> Result<i32, Failure> {
    if inputs.locale != "en" {
        return Err(Refusal::new("Locale", "use en with this runtime").into());
    }
    if inputs.time_zone == "UTC" {
        return Ok(0);
    }
    let offset = inputs
        .time_zone
        .strip_prefix("UTC")
        .and_then(|s| s.split_at_checked(1))
        .and_then(|(sign, h_m)| {
            let (hours, minutes) = h_m.split_once(':')?;
            if hours.len() != 2
                || minutes.len() != 2
                || !h_m.bytes().all(|b| b.is_ascii_digit() || b == b':')
            {
                return None;
            }
            let hours: i32 = hours.parse().ok()?;
            let minutes: i32 = minutes.parse().ok()?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            match sign {
                "+" => Some(-(hours * 60 + minutes)),
                "-" => Some(hours * 60 + minutes),
                _ => None,
            }
        });
    offset.ok_or_else(|| Refusal::new("TimeZone", "use UTC or a fixed UTC±HH:MM offset").into())
}
