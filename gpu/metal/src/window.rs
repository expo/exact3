//! A window's layer, and the calls a screen makes on it (LLP 1187 D4.2, D7).
//!
//! Main installs the window layer and writes its device, size and view properties.
//! The game's world thread posts the requested extent to main, acquires and
//! presents drawables of that extent, and owns the device's command queue.
//! The executor's pacing thread runs the display link.
use super::*;
use std::time::Duration;

/// The format a window's layer is configured in. A present of an RGBA8 picture
/// to it is converted by Apple's precompiled kernel; none is compiled here.
pub const WINDOW_FORMAT: Format = Format::Bgra8Unorm;

/// A `CAMetalLayer` in a window's view: a sublayer of the view's layer that
/// follows its bounds and scale, with its contents never stretched to new bounds.
/// It crosses from the main thread to the GPU thread and back; dropped on the
/// main thread, it takes the layer it made out of the view.
pub struct WindowLayer {
    host: HostLayer,
    installed: bool,
}

impl WindowLayer {
    /// The layer of `window`'s view. Refuses another thread than the main one,
    /// and a window with no AppKit view.
    pub fn from_window(window: &impl raw_window_handle::HasWindowHandle) -> Result<Self, String> {
        let handle = window.window_handle().map_err(|e| {
            format!("the window gives no handle ({e}); fix: make its layer while it is open")
        })?;
        match handle.as_raw() {
            #[cfg(target_os = "macos")]
            raw_window_handle::RawWindowHandle::AppKit(view) => {
                let layer = ffi::native("make the window's layer", || {
                    ffi::layer_in_view(view.ns_view)
                })??;
                let metal = ffi::metal_layer(&layer);
                let installed = !layer.pre_existing();
                let main = objc2::MainThreadMarker::new().expect("layer made on main");
                let host = HostLayer::new(&metal, main).inspect_err(|_| {
                    if installed {
                        let _ = ffi::native("remove the window's layer", || {
                            ffi::remove_from_view(&metal)
                        });
                    }
                })?;
                let window = WindowLayer { host, installed };
                ffi::native("pin the layer's contents", || ffi::pin_contents(&metal))?;
                Ok(window)
            }
            other => Err(format!(
                "a window of {other:?} has no Metal layer here; fix: open an AppKit window"
            )),
        }
    }

    /// Whether `other` holds the same layer.
    pub fn same(&self, other: &WindowLayer) -> bool {
        self.host.layer.pointer() == other.host.layer.pointer()
    }

    /// How many Metal layers the window's view holds: one while a layer made
    /// again has replaced the one before it. Refuses another thread than the main.
    pub fn layers_in_view(&self) -> Result<usize, String> {
        ffi::native("count the view's layers", || {
            ffi::metal_layers_beside(&self.host.layer)
        })?
    }

    /// How each Metal layer of the window's view is shown, this one's marked;
    /// on the main thread. A check compares a screen's settings with another's.
    #[cfg(target_os = "macos")]
    pub fn shown_as(&self) -> Result<Vec<ShownAs>, String> {
        ffi::native("read the view's layers", || ffi::shown_as(&self.host.layer))?
    }
}

/// What the window server is told of a Metal layer's values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownAs {
    /// The layer is the `WindowLayer` it was read from.
    pub ours: bool,
    pub format: String,
    /// The colour space's name; none where the layer's values reach the
    /// display unmatched.
    pub colour_space: Option<String>,
    pub opaque: bool,
}

impl Drop for WindowLayer {
    /// Takes a layer this made out of the view, so that one made again for the
    /// window replaces it rather than lying under it. Only the main thread
    /// touches the view: a layer dropped on another (a start refused on the
    /// world's thread) is sent to the main queue and taken out there.
    fn drop(&mut self) {
        if self.installed {
            let layer = self.host.layer.clone();
            ffi::on_main(move |main| {
                let _ = ffi::native("remove the window's layer", || {
                    ffi::remove_from_view(layer.on_main(main))
                });
            });
        }
    }
}

/// A game's requested render extent can come from its world thread, including a
/// scripted resize. Main applies it without either thread waiting. Dropping a
/// superseded request, or detaching its surface, cancels a still-queued write.
pub(super) struct WindowSize(std::sync::Arc<std::sync::OnceLock<Result<(), String>>>);

impl WindowSize {
    pub(super) fn request(layer: &ffi::Layer, pixels: [u32; 2]) -> Result<Self, String> {
        let request = Self(Default::default());
        if let Some(main) = objc2::MainThreadMarker::new() {
            surface::size_view_layer(layer, pixels, main)?;
        } else {
            let pending = std::sync::Arc::downgrade(&request.0);
            let layer = layer.clone();
            ffi::on_main(move |main| {
                if let Some(result) = pending.upgrade() {
                    let _ = result.set(surface::size_view_layer(&layer, pixels, main));
                }
            });
        }
        Ok(request)
    }

    pub(super) fn check(&self) -> Result<(), String> {
        match self.0.get() {
            Some(Err(reason)) => Err(reason.clone()),
            _ => Ok(()),
        }
    }
}

/// What a process may read, through public CoreGraphics, of whether a window it
/// opens can be seen. Whether the screen is locked is not among it: no public
/// interface says so, so a check on a locked screen runs and its failure names
/// a locked screen as one cause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    /// The process is in a window server session.
    pub present: bool,
    /// The session is the console's (`kCGSessionOnConsoleKey`), not one
    /// switched away from.
    pub on_console: bool,
    /// The main display sleeps (`CGDisplayIsAsleep`).
    pub asleep: bool,
}

/// What a check that showed nothing says of the screen it ran on.
pub const UNSEEN_CAUSES: &str = "one cause is a locked screen, which no public interface reports; fix: run with the console session unlocked and its display awake";

impl Session {
    /// This process's session, read before a window is opened. Refuses a
    /// session whose on-console entry is absent or not a boolean.
    #[cfg(target_os = "macos")]
    pub fn now() -> Result<Session, String> {
        ffi::session_state()
    }

    /// Why a window opened now would show nothing, or none when nothing public
    /// says it would.
    pub fn unseen(self) -> Option<&'static str> {
        match self {
            Session { present: false, .. } => Some("no window server session"),
            Session {
                on_console: false, ..
            } => Some("the session is not on the console"),
            Session { asleep: true, .. } => Some("the display is asleep"),
            _ => None,
        }
    }
}

impl MetalDevice {
    /// Attaches a window's layer as `surface` at `pixels`, in [`WINDOW_FORMAT`]
    /// with the layer's `nextDrawable` timeout enabled, and paces it: by the
    /// display link where the system has the class, else by `nextDrawable`, with
    /// the reason. Refuses what `attach_metal_layer` refuses, and leaves the
    /// surface detached when its link could not start.
    pub fn attach_window(
        &mut self,
        surface: SurfaceId,
        window: &WindowLayer,
        [width, height]: [u32; 2],
        visible: bool,
    ) -> Result<Pacing, String> {
        self.convert_presents()?;
        self.check_extent(width, height, false)?;
        self.attach_view(surface, &window.host, [width, height], visible)?;
        let s = self.layers.get_mut(&surface).expect("just attached");
        match WindowSize::request(&s.layer, [width, height]) {
            Ok(request) => s.window_size = Some(request),
            Err(reason) => {
                self.detach_surface(surface);
                return Err(reason);
            }
        }
        match self.pace_metal_layer(surface, None) {
            Ok(pacing) => Ok(pacing),
            Err(reason) => match self.metal_pacing(surface) {
                Some(pacing @ Pacing::NextDrawable(_)) => Ok(pacing),
                _ => {
                    self.detach_surface(surface);
                    Err(reason)
                }
            },
        }
    }

    /// Holds the surface's next drawable for the next present that presents the
    /// surface: the display link's next update, waited for at most `timeout`,
    /// where the link paces the layer; else the layer's `nextDrawable`, which
    /// waits at most the platform's timeout (one second). False when none came.
    /// A link that delivered none is stopped (D4.2); the layer acquires nothing
    /// until it lets go, then acquires by `nextDrawable`.
    pub fn acquire_drawable(
        &mut self,
        surface: SurfaceId,
        timeout: Duration,
    ) -> Result<bool, String> {
        let pacing = self
            .metal_pacing(surface)
            .ok_or("Metal layer is not attached")?;
        self.layers[&surface].pacing.unfollowed(surface)?;
        self.layers[&surface].check_size()?;
        if !self.layers[&surface].visible() {
            return Ok(false);
        }
        match pacing {
            Pacing::DisplayLink => Ok(self.next_display_update(surface, timeout)?.is_some()),
            Pacing::NextDrawable(_) => {
                // A stopped link that has let go leaves the layer on nextDrawable.
                #[cfg(all(test, any(target_os = "macos", target_env = "sim"), debug_assertions))]
                let settles = self.seed != crate::tests::Seed::LeavesStopping;
                #[cfg(not(all(
                    test,
                    any(target_os = "macos", target_env = "sim"),
                    debug_assertions
                )))]
                let settles = true;
                if settles {
                    let s = self.layers.get_mut(&surface).expect("an attached layer");
                    s.settle()?;
                }
                let s = &self.layers[&surface];
                let drawable =
                    ffi::native("acquire the layer's drawable", || s.layer.next_drawable())?;
                let held = drawable.is_some();
                self.supply_next_drawable(surface, drawable)?;
                Ok(held)
            }
            Pacing::Stopping(_) | Pacing::Undetached | Pacing::FrameExecutor => Ok(false),
        }
    }

    /// Makes the conversion a present of an RGBA8 picture to a BGRA8 layer takes,
    /// once: only a window's screen makes it, so a layer attached otherwise starts
    /// none of what it brings.
    pub(super) fn convert_presents(&mut self) -> Result<(), String> {
        if self.conversion.is_none() {
            self.conversion =
                ffi::native("make the present conversion", || ffi::conversion(&self.raw))?;
        }
        Ok(())
    }

    /// Whether a drawable is held for the surface's next present.
    pub fn holds_drawable(&self, surface: SurfaceId) -> bool {
        self.layers.get(&surface).is_some_and(|s| {
            matches!(
                s.source,
                surface::NextDrawable::DisplayLink(Some(_)) | surface::NextDrawable::Paced(_)
            ) || matches!(&s.pacing, pacing::Paced::Frames(followed) if followed.holds())
        })
    }

    /// Lets go of a drawable acquired and not presented.
    pub fn release_drawable(&mut self, surface: SurfaceId) -> Result<(), String> {
        self.layers
            .get_mut(&surface)
            .ok_or("Metal layer is not attached")?
            .submitted();
        Ok(())
    }

    /// Whether the GPU is Apple's: the population the executor is admitted on
    /// (LLP 1187 §3). A Mac with another GPU stays on wgpu.
    pub fn apple_gpu(&self) -> bool {
        ffi::native("read the GPU's family", || {
            self.raw.supportsFamily(MTLGPUFamily::Apple1)
        })
        .unwrap_or(false)
    }

    /// Whether this system has `CAMetalDisplayLink`; without it a window's layer
    /// is paced by `nextDrawable`.
    pub fn has_display_link() -> bool {
        pacing::link_class_available()
    }

    /// Whether the device is lost, until `recover_device` makes another.
    pub fn is_lost(&self) -> bool {
        self.lost
    }

    /// The GPU's name, for a report.
    pub fn name(&self) -> String {
        ffi::native("read the device's name", || ffi::device_name(&self.raw))
            .and_then(|name| name.map_err(String::from))
            .unwrap_or_else(|reason| reason)
    }

    /// Asks the surface's next present to read its drawable back once the
    /// picture is in it, replying `into` in the layer's format; a present that
    /// finds no drawable reads nothing.
    pub fn read_window(&mut self, surface: SurfaceId, into: ReadbackId) -> Result<(), String> {
        self.layers
            .get_mut(&surface)
            .ok_or("Metal layer is not attached")?
            .read = Some(into);
        Ok(())
    }
}
