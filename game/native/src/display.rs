//! The world's display on a GPU: a window, or an offscreen target.
pub use crate::screens::{DefaultScreen, DefaultSurface, Presented};
#[cfg(feature = "wgpu")]
use crate::world::VIEW;
use crate::world::{Display, Note, Shown};
use crate::{Seed, Session};
#[cfg(feature = "wgpu")]
use exact_gpu_device::Size;
use exact_gpu_device::{Command, Device, Frame, PresentTarget, ReplyBody, SubmissionId};
#[cfg(feature = "wgpu")]
use exact_gpu_wgpu::{WgpuDevice, WindowSurface};
use std::sync::{Arc, Mutex, MutexGuard};
#[cfg(feature = "wgpu")]
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

/// Native futures of wgpu are ready when made; this never waits.
#[cfg(feature = "wgpu")]
pub(crate) fn ready<T>(future: impl std::future::Future<Output = T>) -> Result<T, String> {
    match std::pin::pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => Ok(value),
        Poll::Pending => Err("a device request is pending; fix: run on a native backend".into()),
    }
}

/// Window attachments exchanged between the event loop and the world's display.
/// The event loop gives the display a replacement and takes back retired ones.
/// It keeps these slots until the world ends and drops what remains there.
pub struct Surfaces<S> {
    pub made: Option<Result<S, String>>,
    pub retired: Vec<S>,
}

pub type Shared<S> = Arc<Mutex<Surfaces<S>>>;

pub fn shared<S>() -> Shared<S> {
    let (made, retired) = (None, vec![]);
    Arc::new(Mutex::new(Surfaces { made, retired }))
}

pub(crate) fn lock<S>(shared: &Shared<S>) -> MutexGuard<'_, Surfaces<S>> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

/// How a window's display reaches the main thread: a note asks for a surface, or
/// tells it to drop those retired.
pub struct Renewal<S = DefaultSurface> {
    pub ask: Box<dyn Fn(Note) + Send>,
    pub surfaces: Shared<S>,
    #[doc(hidden)]
    pub seed: Option<Seed>,
}

impl<S> Renewal<S> {
    /// Gives a surface back to the main thread, which drops it at once.
    fn retire(&self, surface: S) {
        lock(&self.surfaces).retired.push(surface);
        (self.ask)(Note::Retired);
    }

    /// Holds a surface in transit to a window's display so any early exit
    /// retires it to the main thread rather than dropping it on the world thread.
    pub fn hold(self, surface: S) -> Handed<S> {
        Handed {
            surface: Some(surface),
            renewal: Some(self),
        }
    }
}

/// A window surface and its renewal in transit to `Gpu::window`.
pub struct Handed<S> {
    surface: Option<S>,
    renewal: Option<Renewal<S>>,
}

impl<S> Handed<S> {
    /// Takes ownership of the surface and renewal when constructing the display.
    pub fn take(mut self) -> (S, Renewal<S>) {
        (
            self.surface.take().expect("surface already taken"),
            self.renewal.take().expect("renewal already taken"),
        )
    }
}

impl<S> Drop for Handed<S> {
    fn drop(&mut self) {
        if let (Some(surface), Some(renewal)) = (self.surface.take(), self.renewal.take()) {
            if !(cfg!(debug_assertions) && renewal.seed == Some(Seed::ConstructionDrops)) {
                renewal.retire(surface);
            }
        }
    }
}

/// A device as a display drives it: this machine's GPU, or a check's double.
pub trait Screen: Device {
    type Surface: Send + 'static;
    /// Screens that compile WGSL can consult the session on a shader error.
    fn submit_for(&mut self, id: SubmissionId, frame: &Frame, _session: Option<&Session>) {
        self.submit(id, frame);
    }
    /// The window's last present: the submission that made it, and what became of it.
    fn presented(&self) -> Option<(SubmissionId, Presented)>;
    /// Waits for the window's next texture and holds it for the next present;
    /// `Shown` when one is held, else what became of the wait. Refuses what the
    /// platform refused.
    fn acquire(&mut self) -> Result<Presented, String>;
    /// Discards the texture held, if any, without presenting it.
    fn release(&mut self) -> Result<(), String>;
    /// Whether the acquire hands out at most one texture a refresh.
    fn paces(&self) -> bool;
    /// Asks the next present to read the window's texture back as `into`; refuses
    /// where the platform will not copy it.
    fn read_window(&mut self, into: exact_gpu_device::ReadbackId) -> Result<(), String>;
    /// Whether a lost window may ask for its next replacement now.
    fn renewal_due(&mut self) -> Result<bool, String> {
        Ok(true)
    }
    /// Puts a surface made again in the lost one's place and gives back the one it
    /// replaces; a refusal gives back the one it was given.
    fn renew(
        &mut self,
        surface: Self::Surface,
    ) -> Result<Option<Self::Surface>, (String, Self::Surface)>;
    /// Takes the window's surface out, to be given back.
    fn take_window(&mut self) -> Option<Self::Surface>;
    /// Recovers a lost device: one a check lost, or (`physical`) one a driver lost.
    fn restore(&mut self, physical: bool) -> Result<(), String>;
    /// States visibility when the screen owns a view's drawable acquisition.
    fn set_visible(&mut self, _visible: bool) -> Result<(), String> {
        Ok(())
    }
    fn resize(&mut self, pixels: [u32; 2]) -> Result<(), String>;
    fn describe(&self) -> String;
    /// Registers a shader bundle's executor manifest, for a device that compiles
    /// no source (`Device::compiles_source`).
    fn register_shaders(&mut self, _manifest: &[u8]) -> Result<(), String> {
        Err("this device compiles shader source and takes no shader bundle".into())
    }
}

#[cfg(feature = "wgpu")]
const SURFACE: exact_gpu_device::SurfaceId = exact_gpu_device::SurfaceId(VIEW.0);

/// The executor a binary presents through. A game can name one executor with
/// `run_with`, `metal::run` or `vulkan::run`. The default `run` chooses at start.
pub trait Executor: 'static {
    type Screen: Screen;
    /// What the main thread makes windows' surfaces with.
    type Windows;
    fn windows() -> Self::Windows;
    /// A window's surface, made on the main thread.
    fn surface(
        windows: &Self::Windows,
        window: std::sync::Arc<winit::window::Window>,
    ) -> Result<<Self::Screen as Screen>::Surface, String>;
    /// A device for a window's surface at `pixels`, made on the world thread; a
    /// device that could not be made gives the surface back.
    #[allow(clippy::type_complexity)]
    fn for_window(
        surface: <Self::Screen as Screen>::Surface,
        pixels: [u32; 2],
        seed: Option<Seed>,
    ) -> Result<Result<Self::Screen, (String, <Self::Screen as Screen>::Surface)>, String>;
    /// An offscreen display of `pixels`.
    fn offscreen(pixels: [u32; 2]) -> Result<Gpu<Self::Screen>, String>;
}

/// The wgpu executor: `run`'s everywhere but on a Mac the Metal screen serves.
#[cfg(feature = "wgpu")]
pub struct Wgpu;

#[cfg(feature = "wgpu")]
impl Executor for Wgpu {
    type Screen = WgpuDevice;
    type Windows = exact_gpu_wgpu::Windows;
    fn windows() -> exact_gpu_wgpu::Windows {
        exact_gpu_wgpu::Windows::new()
    }
    fn surface(
        windows: &exact_gpu_wgpu::Windows,
        window: std::sync::Arc<winit::window::Window>,
    ) -> Result<WindowSurface, String> {
        windows.surface(window)
    }
    fn for_window(
        surface: WindowSurface,
        pixels: [u32; 2],
        seed: Option<Seed>,
    ) -> Result<Result<WgpuDevice, (String, WindowSurface)>, String> {
        let mut made = Gpu::for_window(surface, pixels)?;
        let transposed = cfg!(debug_assertions) && seed == Some(Seed::BlitTransposed);
        if let (Ok(device), true) = (&mut made, transposed) {
            device.seed_transposed_blit();
        }
        Ok(made)
    }
    fn offscreen(pixels: [u32; 2]) -> Result<Gpu, String> {
        Gpu::offscreen(pixels)
    }
}

#[cfg(feature = "wgpu")]
impl Screen for WgpuDevice {
    type Surface = WindowSurface;
    fn submit_for(&mut self, id: SubmissionId, frame: &Frame, session: Option<&Session>) {
        self.submit_with_shader_origin(id, frame, &|source| session?.shader_origin(source));
    }
    fn presented(&self) -> Option<(SubmissionId, Presented)> {
        self.window_presented(SURFACE)
    }
    fn acquire(&mut self) -> Result<Presented, String> {
        match self.acquire_window(SURFACE) {
            Ok(()) => Ok(Presented::Shown),
            Err((_, Some(e))) => Err(format!("window acquire: {e}; fix: recover the device")),
            Err((outcome, None)) => Ok(outcome),
        }
    }
    fn release(&mut self) -> Result<(), String> {
        self.release_window(SURFACE)
    }
    fn paces(&self) -> bool {
        self.window_paces(SURFACE)
    }
    fn read_window(&mut self, into: exact_gpu_device::ReadbackId) -> Result<(), String> {
        WgpuDevice::read_window(self, SURFACE, into)
    }
    fn renew(
        &mut self,
        surface: WindowSurface,
    ) -> Result<Option<WindowSurface>, (String, WindowSurface)> {
        WgpuDevice::renew(self, SURFACE, surface).map_err(|(e, surface)| (e, *surface))
    }
    fn take_window(&mut self) -> Option<WindowSurface> {
        WgpuDevice::take_window(self, SURFACE)
    }
    fn restore(&mut self, physical: bool) -> Result<(), String> {
        match !physical && self.recover().is_ok() {
            true => Ok(()),
            false => ready(self.recover_device())?,
        }
    }
    fn resize(&mut self, [width, height]: [u32; 2]) -> Result<(), String> {
        WgpuDevice::resize(self, SURFACE, Size { width, height })
    }
    fn describe(&self) -> String {
        let (name, backend) = (&self.adapter().name, self.adapter().backend);
        let format = self.window_setup(SURFACE);
        let format = format.unwrap_or_else(|| "Rgba8Unorm (offscreen)".into());
        format!("adapter {name} ({backend:?}), surface {format}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Replacement {
    Current,
    Waiting,
    Asked,
}

/// A device and the surface view zero presents to. A visible window paces the
/// world: a turn waits for its next texture before it reads input, and presents
/// to it; one the turn did not present is discarded before the world waits. A
/// mailbox window, and an offscreen target, are paced by a timer. A window's frame read back is
/// compared with the window's own texture after the blit. A lost device is
/// recovered, and a failed recovery is tried again at the next frame, three
/// times. A lost window surface is asked of the main thread, and no frame is
/// presented until it arrives; one that cannot be made stops the world with the
/// reason.
///
/// The device is dropped on the world thread, which made it and alone may hold it,
/// after its window surface is given back: the main thread drops the surface,
/// as the platform requires of what it made from the window, and does so before
/// the window. The surface keeps what it needs of the device alive by reference.
pub struct Gpu<D: Screen = DefaultScreen> {
    device: D,
    #[cfg(target_os = "linux")]
    held_window: Option<Arc<winit::window::Window>>,
    submission: u64,
    /// The window's renewal and the state of its request.
    window: Option<(Renewal<D::Surface>, Replacement)>,
    /// The device is lost; it was lost as a driver loses it; recoveries failed.
    lost: (bool, bool, u32),
    /// Times the window's surface was configured or replaced.
    configured: u64,
    #[doc(hidden)]
    pub seed: Option<Seed>,
}

#[cfg(feature = "wgpu")]
impl Gpu<WgpuDevice> {
    /// An offscreen target of `pixels`.
    pub fn offscreen([width, height]: [u32; 2]) -> Result<Gpu, String> {
        let mut device = ready(WgpuDevice::new(Default::default()))??;
        let target = exact_gpu_device::Handle::new(0, device.generation());
        device.attach(SURFACE, target, Size { width, height })?;
        Ok(Gpu::on(device, None))
    }

    /// A device for the window's surface, at `pixels`.
    pub fn for_window(
        surface: WindowSurface,
        [width, height]: [u32; 2],
    ) -> Result<Result<WgpuDevice, (String, WindowSurface)>, String> {
        let (size, wants) = (Size { width, height }, Default::default());
        let made = ready(WgpuDevice::for_window(surface, SURFACE, size, wants))?;
        Ok(made.map_err(|(e, surface)| (e, *surface)))
    }

    /// Loses the device as a driver would, so recovery makes a new one.
    #[doc(hidden)]
    pub fn lose_physically(&mut self) {
        self.device.simulate_loss();
        self.lost.1 = true;
    }
}

impl<D: Screen> Gpu<D> {
    pub(crate) fn on(device: D, window: Option<Renewal<D::Surface>>) -> Self {
        let window = window.map(|renewal| (renewal, Replacement::Current));
        let (submission, lost, configured, seed) = (0, (false, false, 0), 0, None);
        Gpu {
            #[cfg(target_os = "linux")]
            held_window: None,
            device,
            submission,
            window,
            lost,
            configured,
            seed,
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn held_window(mut self, window: Option<Arc<winit::window::Window>>) -> Self {
        self.held_window = window;
        self
    }

    /// The window's display on the device `made` from its surface; a device that
    /// could not be made gives the surface back to the main thread.
    pub fn window(
        made: Result<D, (String, D::Surface)>,
        renewal: Renewal<D::Surface>,
    ) -> Result<Self, String> {
        match made {
            Ok(device) => Ok(Gpu::on(device, Some(renewal))),
            Err((error, surface)) => {
                if !(cfg!(debug_assertions) && renewal.seed == Some(Seed::ConstructionDrops)) {
                    renewal.retire(surface);
                }
                Err(error)
            }
        }
    }

    fn seeded(&self, seed: Seed) -> bool {
        cfg!(debug_assertions) && self.seed == Some(seed)
    }

    /// Asks the main thread for the window's surface again, once until it comes.
    fn renew(&mut self) -> Result<(), String> {
        let Some((renewal, state)) = &mut self.window else {
            return Ok(());
        };
        if *state != Replacement::Asked {
            if self.device.renewal_due()? {
                *state = Replacement::Asked;
                (renewal.ask)(Note::Renew);
            } else {
                *state = Replacement::Waiting;
            }
        }
        Ok(())
    }

    fn waiting(&self) -> bool {
        matches!(self.window, Some((_, Replacement::Waiting)))
    }

    pub fn device(&mut self) -> &mut D {
        &mut self.device
    }

    pub fn screen(&self) -> &D {
        &self.device
    }

    /// Takes the device as lost, its notice with it, to be recovered at the next frame.
    fn lose(&mut self) {
        drop(self.device.poll());
        self.lost.0 = true;
    }

    fn recover(&mut self) -> Result<Shown, String> {
        self.configured += 1;
        let gives_up = self.seeded(Seed::RecoveryGivesUp);
        let (_, physical, tries) = std::mem::replace(&mut self.lost, (true, false, 0));
        match self.device.restore(physical) {
            Ok(()) => self.lost = (false, false, 0),
            Err(e) if tries < 3 && !gives_up => {
                eprintln!("the device was not recovered ({e}); it is tried again");
                self.lost = (true, true, tries + 1);
                return Ok(Shown::Again);
            }
            Err(e) => {
                return Err(format!(
                    "the device was not recovered: {e}; fix: restart the game"
                ))
            }
        }
        Ok(Shown::Lost(self.device.generation()))
    }
}

impl<D: Screen> Display for Gpu<D> {
    /// Submits a frame and waits for its own replies: its commit, its pixels when
    /// `read`, and what its present became. A window's frame read and shown is
    /// refused unless the window's texture holds the same picture.
    fn show(&mut self, frame: Frame, read: bool) -> Result<Shown, String> {
        self.show_for(frame, read, None)
    }

    fn show_for(
        &mut self,
        mut frame: Frame,
        read: bool,
        session: Option<&Session>,
    ) -> Result<Shown, String> {
        if self.lost.0 {
            return self.recover();
        }
        let presents = |c: &Command| matches!(c, Command::Present { .. });
        let last = frame.commands.iter().rposition(presents);
        let texture = match last.map(|at| &frame.commands[at]) {
            Some(Command::Present {
                target: PresentTarget::Surface { texture, .. },
            }) if read => Some(*texture),
            _ => None,
        };
        if let (Some(texture), Some(at)) = (texture, last) {
            let read = Command::ReadTexture { texture, into: 1 };
            frame.commands.insert(at, read);
        }
        let armed = texture.is_some() && self.window.is_some();
        if armed {
            self.device.read_window(2)?;
        }
        self.submission += 1;
        let id = SubmissionId(self.submission);
        self.device.submit_for(id, &frame, session);
        // The target's pixels, and the window's texture in its format.
        let (reads, mut got, mut committed) = (texture.is_some(), [None, None], false);
        let shown = |d: &D| d.presented() == Some((id, Presented::Shown));
        let deadline = Instant::now() + Duration::from_secs(10);
        let done = |committed, got: &[Option<_>; 2], d: &D| {
            committed && (got[0].is_some() || !reads) && (got[1].is_some() || !(armed && shown(d)))
        };
        while Instant::now() < deadline && !done(committed, &got, &self.device) {
            for reply in self.device.poll() {
                match reply.body {
                    ReplyBody::DeviceLost { .. } => return self.recover(),
                    _ if reply.submission != id => {}
                    ReplyBody::Committed => committed = true,
                    ReplyBody::Readback {
                        id, bytes, format, ..
                    } => got[usize::from(id == 2)] = Some((bytes, format)),
                    // A compiler message or a producer's name can itself say "device lost".
                    ReplyBody::Refused(r)
                        if r.reason.contains("device lost")
                            && !r.reason.starts_with("wgpu validation: WGSL ") =>
                    {
                        return self.recover()
                    }
                    ReplyBody::Refused(r) => {
                        let (at, why) = (r.command_index, r.reason);
                        return Err(format!("the device refuses command {at}: {why}"));
                    }
                    ReplyBody::Fault { reason, .. } => {
                        return Err(format!("the device faults: {reason}"))
                    }
                    _ => {}
                }
            }
            std::thread::yield_now();
        }
        if !done(committed, &got, &self.device) {
            return Err("the device did not answer in ten seconds; fix: recover the device".into());
        }
        if let [Some((target, _)), Some((window, format))] = &got {
            same(target, window, *format)?;
        }
        let pixels = got[0].take().map(|(bytes, _)| bytes);
        // Only this submission's present says what became of it.
        let stale = self.seeded(Seed::StaleOutcome);
        let presented = self.device.presented().filter(|(at, _)| *at == id || stale);
        if pixels.is_some() && self.seeded(Seed::ReadbackDone) {
            return Ok(Shown::Done(pixels));
        }
        Ok(match presented.map(|p| p.1) {
            Some(Presented::Lost) => {
                self.renew()?;
                Shown::Again
            }
            Some(Presented::Again) => Shown::Again,
            Some(Presented::Device) => {
                self.lose();
                Shown::Again
            }
            _ => Shown::Done(pixels),
        })
    }

    /// Whether a frame may be presented: not while a surface asked for is being
    /// made. Takes the one the main thread made; refuses when it could make none.
    fn ready(&mut self) -> Result<bool, String> {
        if self.waiting() {
            self.renew()?;
            if self.waiting() {
                return Ok(false);
            }
        }
        let unasked = self.seeded(Seed::RenewsUnasked);
        let Some((renewal, state)) = self
            .window
            .as_mut()
            .filter(|w| w.1 == Replacement::Asked && !unasked)
        else {
            return Ok(true);
        };
        let made = lock(&renewal.surfaces).made.take();
        let renewed = match made {
            None => return Ok(false),
            Some(Err(e)) => return Err(format!("the window's surface was not made again: {e}")),
            Some(Ok(surface)) => self.device.renew(surface),
        };
        (*state, self.configured) = (Replacement::Current, self.configured + 1);
        match renewed {
            Ok(old) => old.into_iter().for_each(|old| renewal.retire(old)),
            Err((e, surface)) => {
                renewal.retire(surface);
                return Err(e);
            }
        }
        Ok(true)
    }

    fn set_visible(&mut self, visible: bool) -> Result<(), String> {
        self.device.set_visible(visible)
    }

    fn resize(&mut self, pixels: [u32; 2]) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        if let Some(window) = &self.held_window {
            let size = winit::dpi::PhysicalSize::new(pixels[0], pixels[1]);
            if window.inner_size() != size {
                let _ = window.request_inner_size(size);
            }
        }
        self.configured += 1;
        self.device.resize(pixels)
    }

    fn configured(&self) -> u64 {
        self.configured
    }

    fn paced(&self) -> bool {
        self.window.is_some() && self.device.paces()
    }

    /// Waits for the window's next texture, once a surface made again is taken;
    /// holds none while its device or its surface is being made again. A lost
    /// surface is asked of the main thread when its retry is due; a lost device, of a window or
    /// an offscreen target, is recovered at the next frame.
    fn acquire(&mut self) -> Result<Presented, String> {
        if self.lost.0 {
            return Ok(Presented::Shown);
        }
        if !self.ready()? {
            if self.waiting() {
                return Ok(Presented::Again);
            }
            return Ok(Presented::Shown);
        }
        let acquired = self.device.acquire()?;
        match acquired {
            Presented::Device if self.seeded(Seed::AcquireLossStops) => {
                return Err("window acquire: the device is lost".into())
            }
            Presented::Device => self.lose(),
            Presented::Lost => {
                self.renew()?;
                if self.waiting() {
                    return Ok(Presented::Again);
                }
            }
            _ => {}
        }
        Ok(acquired)
    }

    fn release(&mut self) -> Result<(), String> {
        self.device.release()
    }

    fn compiles_source(&self) -> bool {
        self.device.compiles_source()
    }
    fn register_shaders(&mut self, manifest: &[u8]) -> Result<(), String> {
        self.device.register_shaders(manifest)
    }
    fn describe(&self) -> String {
        self.device.describe()
    }
}

/// Refuses a window's texture, in its format, that is not the target's picture.
fn same(target: &[u8], window: &[u8], format: exact_gpu_device::Format) -> Result<(), String> {
    let bgra = format == exact_gpu_device::Format::Bgra8Unorm;
    let order = [[0, 1, 2, 3], [2, 1, 0, 3]][usize::from(bgra)];
    let mut pairs = target.chunks_exact(4).zip(window.chunks_exact(4));
    let at = pairs.position(|(t, w)| *t != order.map(|i| w[i]));
    match (at, target.len() == window.len()) {
        (None, true) => Ok(()),
        (at, _) => Err(format!("the window's texture is not the picture ({} bytes against {}; first differing pixel {at:?}); fix: the blit", window.len(), target.len())),
    }
}

impl<D: Screen> Drop for Gpu<D> {
    /// Gives the window's surface back to the main thread, to be dropped there
    /// before the window.
    fn drop(&mut self) {
        if let (Some(surface), Some((renewal, _))) = (self.device.take_window(), &self.window) {
            renewal.retire(surface);
        }
    }
}
