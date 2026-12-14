//! The macOS overlay example uses the stock native host and its game-thread input.
#![cfg(target_os = "macos")]
use exact_game_core::*;
use exact_game_native::{Bindings, Options, Overlay, Start, Surface};
use exact_game_session::Unread;
use std::ffi::{c_char, c_void, CString};
use std::sync::Arc;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

#[derive(Clone, Copy, Default, Data, PartialEq)]
struct Counts {
    down: u32,
    drag: u32,
    up: u32,
    cancel: u32,
    held: bool,
}
components! { resources: [Counts] }

struct Tracking;
impl Game for Tracking {
    type Args = ();
    fn registration() -> Registration {
        Registration::new().list(list())
    }
    fn setup(w: &mut World, _: &()) {
        w.insert_resource(Counts::default());
    }
    fn tick(w: &mut World, input: &Input, _: &()) {
        let mut counts = w.resource_mut::<Counts>();
        for pointer in input.player(Player(0)).pointers() {
            match pointer.phase {
                PointerPhase::Down => {
                    counts.held = true;
                    counts.down += 1;
                }
                PointerPhase::Move if counts.held => counts.drag += 1,
                PointerPhase::Up => {
                    counts.held = false;
                    counts.up += 1;
                }
                PointerPhase::Cancel => {
                    counts.held = false;
                    counts.cancel += 1;
                }
                _ => {}
            }
        }
    }
    fn present(_: &Read, _: &mut Present, _: &Settings) {}
    fn view(_: &Read, view: &mut ViewTick) {
        view.camera(Camera::new(math::Pose::IDENTITY, Lens::orthographic(16.0)));
    }
}

#[derive(Default)]
struct Snapshot(Option<Counts>);

impl Surface for Snapshot {
    fn record(&mut self, sim: &Sim, _: Unread<'_>) -> Option<String> {
        let counts = *sim.world().resource::<Counts>();
        if self.0.replace(counts) == Some(counts) {
            return None;
        }
        Some(format!(
            "{} {} {} {}",
            counts.down, counts.drag, counts.up, counts.cancel
        ))
    }
}

struct Panel {
    context: *mut c_void,
    attach: extern "C" fn(*mut c_void, *mut c_void),
    record: extern "C" fn(*mut c_void, *const c_char),
    detach: extern "C" fn(*mut c_void),
}

impl Overlay for Panel {
    fn attach(&mut self, window: Arc<Window>, _: Box<dyn Fn(String, Vec<u8>) + Send + Sync>) {
        let RawWindowHandle::AppKit(handle) = window.window_handle().unwrap().as_raw() else {
            unreachable!("AppKit window")
        };
        (self.attach)(self.context, handle.ns_view.as_ptr())
    }
    fn resize(&mut self, _: [f32; 2], _: f64) {}
    fn record(&mut self, counts: &str) {
        (self.record)(self.context, CString::new(counts).unwrap().as_ptr());
    }
    fn detach(&mut self) {
        (self.detach)(self.context)
    }
}

#[no_mangle]
pub extern "C" fn tracking_window(
    context: *mut c_void,
    attach: extern "C" fn(*mut c_void, *mut c_void),
    record: extern "C" fn(*mut c_void, *const c_char),
    detach: extern "C" fn(*mut c_void),
) -> i32 {
    // The empty scene registers no shader selections.
    let mut bundle = exact_game_render_core::ShaderKeys::default().encode();
    bundle.extend(exact_gpu_manifest::encode_metal_manifest(&[]).unwrap());
    let start = Start::new(Identity::default(), ())
        .shaders(bundle)
        .surface(|| Box::new(Snapshot::default()));
    let options = Options::<Tracking> {
        title: "Overlay tracking",
        start,
        bindings: Some(Bindings::new()),
        size: [320.0, 180.0],
    };
    let result = exact_game_native::run_overlay(
        options,
        Box::new(Panel {
            context,
            attach,
            record,
            detach,
        }),
    );
    i32::from(result != std::process::ExitCode::SUCCESS)
}
