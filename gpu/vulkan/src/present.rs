//! Binary acquire semaphores follow submissions. The semaphore a present waits on follows
//! its image, because rendering completion says nothing about a presentation engine's wait.
//! A swapchain is destroyed under a release rule of LLP 1187 §9, so a surface keeps its
//! current chain and at most one retired chain that still waits.
use crate::{ffi, *};
use std::ffi::CStr;
use vk::Result as R;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfacePlatform {
    Headless,
    Xlib,
    Wayland,
    /// A surface on an `ANativeWindow`, made by the callback of `attach_native_surface`
    /// (LLP 1187.001 B1). The member exists on every host. Where the loader does not list
    /// `VK_KHR_android_surface` the device is refused with that name, as for any platform.
    Android,
}

impl SurfacePlatform {
    /// The instance extensions a device for this platform's surfaces enables: the surface
    /// extension and the platform's own, and no other window system's.
    pub(crate) fn extensions(self) -> [&'static CStr; 2] {
        [ash::khr::surface::NAME, self.extension()]
    }

    /// Refuses a device for this platform where the loader lists no extension the device
    /// would enable, and names the first one absent.
    pub(crate) fn listed(self, has: impl Fn(&CStr) -> bool) -> Result<(), String> {
        match self.extensions().into_iter().find(|name| !has(name)) {
            Some(absent) => Err(format!(
                "Vulkan loader lists no {}, which SurfacePlatform::{self:?} requires; fix: open the device for a platform whose extensions the loader lists",
                absent.to_string_lossy()
            )),
            None => Ok(()),
        }
    }

    fn extension(self) -> &'static CStr {
        match self {
            Self::Headless => ash::ext::headless_surface::NAME,
            Self::Xlib => ash::khr::xlib_surface::NAME,
            Self::Wayland => ash::khr::wayland_surface::NAME,
            Self::Android => ash::khr::android_surface::NAME,
        }
    }
}

/// A first attachment must have a usable chain before the host announces the screen.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Attachment {
    ExactFormat,
    /// An owned desktop window, which only the Linux host attaches.
    #[cfg(target_os = "linux")]
    Window,
    Renewal,
}

/// The rule a swapchain is destroyed under (LLP 1187 §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Release {
    /// The chain has never acquired an image.
    Evidence,
    /// All native uses completed.
    Closure,
    /// Confirmed native loss.
    Loss,
}

/// How long one closure waits, in all, for the newest submission and for its fences.
pub(super) const BOUND: Duration = Duration::from_secs(1);
const REATTACH: &str = "detach the surface and attach it again";
/// `VK_ERROR_PRESENT_TIMING_QUEUE_FULL_EXT`, the first error of registered extension 209,
/// which the bindings do not name. The executor enables no present timing, so a driver
/// has no reason to return it.
const TIMING_QUEUE_FULL: R = R::from_raw(-1_000_208_000);

/// What the specification says a result of the present call did with its queue operations.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Queued {
    /// Accepted, or rejected by the presentation engine with the operations still
    /// enqueued: the semaphore wait executes and a present fence signals.
    Yes,
    /// Nothing was enqueued, and every semaphore and fence is as it was.
    No,
    /// Device loss, or an error the call does not list: nothing says what was enqueued.
    Unknown,
}

fn queued(result: Result<bool, R>) -> Queued {
    match result {
        Ok(_)
        | Err(
            R::ERROR_OUT_OF_DATE_KHR
            | R::ERROR_SURFACE_LOST_KHR
            | R::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT
            | TIMING_QUEUE_FULL,
        ) => Queued::Yes,
        Err(R::ERROR_OUT_OF_HOST_MEMORY | R::ERROR_OUT_OF_DEVICE_MEMORY) => Queued::No,
        Err(_) => Queued::Unknown,
    }
}

/// The native timeout remaining in this host operation.
pub(super) fn left(until: Instant) -> Result<u64, R> {
    let nanos = until.saturating_duration_since(Instant::now()).as_nanos() as u64;
    if nanos == 0 {
        Err(R::TIMEOUT)
    } else {
        Ok(nanos)
    }
}

/// The host call a refusal answers, which decides what its fix can name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Call {
    Attach,
    Resize,
    Detach,
}

struct Slot {
    semaphore: ffi::Owned<vk::Semaphore>,
    fence: ffi::Owned<vk::Fence>,
    acquired: bool,
    last: u64,
}

struct Image {
    framebuffer: Option<ffi::Owned<vk::Framebuffer>>,
    view: Option<ffi::Owned<vk::ImageView>>,
    raw: vk::Image,
    finished: ffi::Owned<vk::Semaphore>,
    fence: Option<ffi::Owned<vk::Fence>>,
    fence_pending: bool,
}

struct Swapchain {
    slots: Vec<Slot>,
    images: Vec<Image>,
    timings: crate::timings::TimingQueue,
    next_present_id: u32,
    /// An acquisition survives an aborted recording; the next recording can consume it.
    pending: Option<(usize, u32)>,
    last: u64,
    readable: bool,
    format: Format,
    rotation: crate::rotation::Rotation,
    chain_extent: Size,
    chain: ffi::Chain,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SurfaceStatus {
    Ready,
    Rebuild,
    Lost,
}

pub(super) struct Surface {
    chain: Option<Swapchain>,
    retired: Option<Swapchain>,
    pub native: Rc<ffi::NativeSurface>,
    #[cfg(target_os = "android")]
    android_window: Option<Rc<ffi::android_clock::android::AndroidWindow>>,
    pacing: Option<(u32, Box<dyn FnMut()>)>,
    pub size: Size,
    pub format: Format,
    pub(crate) convert: bool,
    pub visible: bool,
    status: SurfaceStatus,
    read: Option<ReadbackId>,
}

#[derive(Clone, Copy)]
pub(super) struct Picture {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub framebuffer: vk::Framebuffer,
    pub index: u32,
    pub wait: vk::Semaphore,
    pub signal: vk::Semaphore,
    pub command: u32,
    pub format: Format,
    pub rotation: crate::rotation::Rotation,
    pub chain_extent: Size,
    pub readback: Option<(ReadbackId, Size, Format)>,
}

#[derive(Default)]
pub(super) struct Presentation {
    pub pictures: BTreeMap<u32, Picture>,
    order: Vec<u32>,
    pub picture_surface: Option<u32>,
    pub presented: BTreeMap<u32, u32>,
    pub skipped: Vec<u32>,
    faults: Vec<(u32, String)>,
    loss: Option<R>,
}

#[cfg(all(test, feature = "surface-tests"))]
impl Presentation {
    pub fn has_fault(&self) -> bool {
        !self.faults.is_empty()
    }
}

/// A presentation failure in a frame: the surface it names and what the host does next.
fn fault(what: &str, id: u32, e: ffi::Error) -> String {
    let (status, fix) = match e {
        ffi::Error::Vulkan(vk::Result::ERROR_DEVICE_LOST) => {
            ("ERROR_DEVICE_LOST".to_string(), "recover and rebuild")
        }
        ffi::Error::Vulkan(vk::Result::ERROR_SURFACE_LOST_KHR) => {
            ("ERROR_SURFACE_LOST_KHR".to_string(), REATTACH)
        }
        ffi::Error::Vulkan(e) => (format!("{e:?}"), "present again"),
        other => return format!("Vulkan {what} on surface {id}: {}", other.reason()),
    };
    format!("Vulkan {what} on surface {id}: {status}; fix: {fix}")
}

impl Swapchain {
    fn new(
        cx: &Rc<ffi::Context>,
        surface: &Rc<ffi::NativeSurface>,
        config: &ffi::Configuration,
        old: Option<&ffi::Chain>,
        rotate_kit: &mut Option<resources::rotate::RotateKit>,
        counters: &mut Counters,
    ) -> Result<Self, ffi::Error> {
        let rotation = config.rotation();
        let format = config.format();
        let chain_extent = config.chain_size();
        let legacy_pass = if rotation.is_rotated() {
            let kit = resources::rotate::RotateKit::ensure(rotate_kit, cx, format, counters)?;
            kit.pass(format)
        } else {
            None
        };
        let (chain, handles) = surface.chain(cx, config, old)?;
        let parts = (|| {
            let mut images = Vec::new();
            for raw in handles {
                let view = if rotation.is_rotated() {
                    let info = vk::ImageViewCreateInfo::default()
                        .view_type(vk::ImageViewType::TYPE_2D)
                        .image(raw)
                        .format(convert::format(format))
                        .subresource_range(
                            vk::ImageSubresourceRange::default()
                                .aspect_mask(vk::ImageAspectFlags::COLOR)
                                .level_count(1)
                                .layer_count(1),
                        );
                    let view = cx.view(&info)?;
                    counters.views(1);
                    Some(view)
                } else {
                    None
                };
                let framebuffer = if let (Some(pass), Some(view)) = (legacy_pass, &view) {
                    let fb = cx.framebuffer(
                        &vk::FramebufferCreateInfo::default()
                            .render_pass(pass)
                            .attachments(std::slice::from_ref(&view.raw))
                            .width(chain_extent.width)
                            .height(chain_extent.height)
                            .layers(1),
                    )?;
                    counters.framebuffers(1);
                    Some(fb)
                } else {
                    None
                };
                images.push(Image {
                    framebuffer,
                    view,
                    raw,
                    finished: cx.binary()?,
                    fence: cx.present_fences().then(|| cx.fence()).transpose()?,
                    fence_pending: false,
                });
            }
            let mut slots = Vec::new();
            for _ in 0..3 {
                slots.push(Slot {
                    semaphore: cx.binary()?,
                    fence: cx.fence()?,
                    acquired: false,
                    last: 0,
                });
            }
            Ok((images, slots))
        })();
        match parts {
            Ok((images, slots)) => Ok(Self {
                slots,
                images,
                timings: crate::timings::TimingQueue::default(),
                next_present_id: 0,
                pending: None,
                last: 0,
                readable: config.readable(),
                format,
                rotation,
                chain_extent,
                chain,
            }),
            Err(e) => {
                chain.destroy(Release::Evidence);
                Err(e)
            }
        }
    }

    fn destroy(mut self, rule: Release) {
        self.images.clear();
        self.slots.clear();
        self.chain.destroy(rule);
    }

    fn acquire(
        &mut self,
        cx: &ffi::Context,
        completed: u64,
    ) -> Result<(usize, u32, bool), vk::Result> {
        if let Some((slot, index)) = self.pending {
            return Ok((slot, index, false));
        }
        let slot = self
            .slots
            .iter()
            .position(|s| s.last <= completed)
            .expect("fewer than three frames outstanding");
        let s = &mut self.slots[slot];
        if s.acquired {
            cx.wait_wsi(s.fence.raw)?;
            cx.reset_wsi(s.fence.raw)?;
            s.acquired = false;
        }
        let acquired = self.chain.acquire(&mut s.semaphore, &mut s.fence);
        #[cfg(all(test, feature = "surface-tests"))]
        cx.received(
            ffi::Point::Acquire,
            &acquired,
            acquired.is_ok_and(|(_, s)| s),
        );
        let (index, suboptimal) = acquired?;
        s.acquired = true;
        self.pending = Some((slot, index));
        Ok((slot, index, suboptimal))
    }

    fn touched(&self) -> bool {
        self.last != 0 || self.pending.is_some()
    }

    // The queue idle already covers rendering and every unfenced present. A fence
    // passed to a native acquisition or present still needs its own signal.
    fn finish(&mut self, cx: &ffi::Context, until: Instant) -> Result<(), R> {
        for slot in self.slots.iter().filter(|s| s.acquired) {
            cx.wait_wsi_for(slot.fence.raw, left(until)?)?;
        }
        for image in &mut self.images {
            if image.fence_pending {
                cx.wait_wsi_for(image.fence.as_ref().unwrap().raw, left(until)?)?;
            }
        }
        #[cfg(all(test, feature = "surface-tests"))]
        self.chain.finish_front(until)?;
        Ok(())
    }
}

impl Surface {
    fn unbuilt(native: Rc<ffi::NativeSurface>, size: Size, format: Format) -> Self {
        Self {
            native,
            #[cfg(target_os = "android")]
            android_window: None,
            pacing: None,
            convert: false,
            visible: true,
            size,
            format,
            chain: None,
            retired: None,
            status: SurfaceStatus::Rebuild,
            read: None,
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) fn set_android_window(
        &mut self,
        window: ffi::android_clock::android::AndroidWindow,
    ) {
        self.android_window = Some(Rc::new(window));
    }

    pub(crate) fn is_paced(&self) -> bool {
        self.pacing.is_some()
    }

    pub(crate) fn set_pacing(&mut self, source: u32, stop: Box<dyn FnMut()>) {
        self.pacing = Some((source, stop));
    }

    pub(crate) fn stop_pacing(&mut self) {
        if let Some((_, mut stop)) = self.pacing.take() {
            stop();
        }
    }

    fn build(
        &mut self,
        cx: &Rc<ffi::Context>,
        rotate_kit: &mut Option<resources::rotate::RotateKit>,
        counters: &mut Counters,
        retired_timings: &mut Vec<SubmissionId>,
    ) -> Result<(), ffi::Error> {
        let config = self
            .native
            .configuration(cx, self.size, self.format, self.convert)?;
        self.replace(
            cx,
            self.size,
            &config,
            rotate_kit,
            counters,
            retired_timings,
        )
    }

    pub(super) fn recovered(
        &self,
        cx: &Rc<ffi::Context>,
        rotate_kit: &mut Option<resources::rotate::RotateKit>,
        counters: &mut Counters,
    ) -> Result<Self, ffi::Error> {
        let mut next = Self::unbuilt(self.native.clone(), self.size, self.format);
        #[cfg(target_os = "android")]
        {
            next.android_window = self.android_window.clone();
        }
        next.convert = self.convert;
        next.visible = self.visible;
        let mut discarded = Vec::new();
        if self.status == SurfaceStatus::Lost {
            next.status = SurfaceStatus::Lost;
        } else {
            match next.build(cx, rotate_kit, counters, &mut discarded) {
                // A surface whose extent or transform has no chain yet stays attached
                // without one, and recovery does not wait for the host to change either.
                Ok(()) | Err(ffi::Error::Extent(_) | ffi::Error::Transform(_)) => (),
                Err(ffi::Error::Vulkan(R::ERROR_SURFACE_LOST_KHR)) => {
                    next.status = SurfaceStatus::Lost
                }
                Err(e) => return Err(e),
            }
        }
        Ok(next)
    }

    fn replace(
        &mut self,
        cx: &Rc<ffi::Context>,
        size: Size,
        config: &ffi::Configuration,
        rotate_kit: &mut Option<resources::rotate::RotateKit>,
        counters: &mut Counters,
        retired_timings: &mut Vec<SubmissionId>,
    ) -> Result<(), ffi::Error> {
        self.status = SurfaceStatus::Rebuild;
        self.size = size;
        let old = self.chain.take();
        let next = Swapchain::new(
            cx,
            &self.native,
            config,
            old.as_ref().map(|c| &c.chain),
            rotate_kit,
            counters,
        );
        // Passing oldSwapchain retires it even when creation fails. Never acquire it again.
        debug_assert!(self.retired.is_none());
        if let Some(mut chain) = old {
            retired_timings.extend(chain.timings.retire_all());
            if chain.touched() {
                self.retired = Some(chain);
            } else {
                chain.destroy(Release::Evidence);
            }
        }
        self.chain = Some(next?);
        self.status = SurfaceStatus::Ready;
        Ok(())
    }

    pub fn touched(&self) -> bool {
        self.retired.is_some() || self.chain.as_ref().is_some_and(Swapchain::touched)
    }

    pub fn finish(&mut self, cx: &ffi::Context, until: Instant) -> Result<(), R> {
        for chain in self.retired.iter_mut().chain(&mut self.chain) {
            chain.finish(cx, until)?;
        }
        Ok(())
    }

    pub fn retire_timings(&mut self) -> Vec<SubmissionId> {
        let mut out = Vec::new();
        for chain in self.retired.iter_mut().chain(&mut self.chain) {
            out.extend(chain.timings.retire_all());
        }
        out
    }

    pub fn release(&mut self, rule: Release) -> Vec<SubmissionId> {
        self.stop_pacing();
        let mut retired = Vec::new();
        for mut chain in self.retired.take().into_iter().chain(self.chain.take()) {
            retired.extend(chain.timings.retire_all());
            chain.destroy(rule);
        }
        retired
    }
}

impl VulkanDevice {
    /// A refused host call, with a fix the host can make in the state the call left.
    pub(super) fn surface_error(&mut self, call: Call, e: ffi::Error) -> String {
        match (call, e) {
            // A failed attach attached nothing, so there is nothing to detach.
            (Call::Attach, ffi::Error::Vulkan(R::ERROR_SURFACE_LOST_KHR)) => {
                "Vulkan native surface lost before it was attached (ERROR_SURFACE_LOST_KHR); fix: retry the call".into()
            }
            // The creation retired the chain it replaced, and the retry closes that first.
            (Call::Resize, ffi::Error::Vulkan(R::ERROR_NATIVE_WINDOW_IN_USE_KHR)) => {
                "Vulkan window is held by a swapchain this surface retired (ERROR_NATIVE_WINDOW_IN_USE_KHR); fix: retry the call".into()
            }
            (_, ffi::Error::Vulkan(e))
                if !matches!(
                    e,
                    R::ERROR_DEVICE_LOST | R::TIMEOUT
                        | R::ERROR_SURFACE_LOST_KHR
                        | R::ERROR_NATIVE_WINDOW_IN_USE_KHR
                ) =>
            {
                format!("Vulkan surface call failed: {e:?}; fix: retry the call")
            }
            (_, e) => self.stopped(0, e).reason,
        }
    }

    pub(super) fn check_attach(
        &mut self,
        id: SurfaceId,
        size: Size,
        format: Format,
    ) -> Result<(), String> {
        self.surface_live()?;
        if self.cx.platform().is_none() {
            return Err("Vulkan presentation disabled; fix: open with_surfaces".into());
        }
        if self.surfaces.contains_key(&id.0) || self.offscreen.contains_key(&id.0) {
            return Err("surface already attached; fix: detach it first".into());
        }
        Self::check_extent(size)?;
        if !matches!(format, Format::Bgra8Unorm | Format::Rgba8Unorm) {
            return Err(
                "invalid Vulkan surface; fix: attach a positive RGBA8 or BGRA8 extent".into(),
            );
        }
        Ok(())
    }

    pub fn attach_headless_surface(
        &mut self,
        id: SurfaceId,
        size: Size,
        format: Format,
    ) -> Result<(), String> {
        self.check_attach(id, size, format)?;
        let surface = self
            .cx
            .headless()
            .map_err(|e| self.surface_error(Call::Attach, e))?;
        self.attach(id, size, format, surface)
    }

    pub(super) fn attach(
        &mut self,
        id: SurfaceId,
        size: Size,
        format: Format,
        native: Rc<ffi::NativeSurface>,
    ) -> Result<(), String> {
        self.attach_created(id, size, format, Ok(native), Attachment::ExactFormat)
            .map(drop)
    }

    /// A renewal returns false if the new native surface was itself lost. The host still
    /// owns its window and can request another surface. An extent race retains the new
    /// surface in Rebuild, the same state as a raced resize.
    pub(super) fn attach_created(
        &mut self,
        id: SurfaceId,
        size: Size,
        format: Format,
        native: Result<Rc<ffi::NativeSurface>, ffi::Error>,
        attachment: Attachment,
    ) -> Result<bool, String> {
        let renewal = attachment == Attachment::Renewal;
        let built = native.and_then(|native| {
            let mut surface = Surface::unbuilt(native, size, format);
            surface.convert = attachment != Attachment::ExactFormat;
            let mut retired_timings = Vec::new();
            match surface.build(
                &self.cx,
                &mut self.rotate_kit,
                &mut self.counters,
                &mut retired_timings,
            ) {
                Ok(()) => Ok(surface),
                Err(ffi::Error::Extent(_) | ffi::Error::Transform(_)) if renewal => Ok(surface),
                Err(e) => Err(e),
            }
        });
        match built {
            Ok(surface) => {
                self.own_surface(id, surface);
                Ok(true)
            }
            Err(ffi::Error::Vulkan(R::ERROR_SURFACE_LOST_KHR)) if renewal => Ok(false),
            Err(ffi::Error::Extent(size)) => Err(format!(
                "unsupported surface extent {size:?}; fix: attach at the window's pixel extent"
            )),
            Err(e) => Err(self.surface_error(Call::Attach, e)),
        }
    }

    pub(super) fn own_surface(&mut self, id: SurfaceId, surface: Surface) {
        self.surfaces.insert(id.0, surface);
        self.table.attach(id);
    }

    fn check_extent(size: Size) -> Result<(), String> {
        if size.width == 0 || size.height == 0 {
            return Err(
                "invalid Vulkan surface extent; fix: supply a positive width and height".into(),
            );
        }
        Ok(())
    }

    pub(super) fn surface_live(&self) -> Result<(), String> {
        match &self.loss {
            Some(reason) => Err(reason.clone()),
            None => Ok(()),
        }
    }

    fn rebuild_surface(&mut self, id: SurfaceId, size: Size) -> Result<(), ffi::Error> {
        let mut retired_timings = Vec::new();
        let result = {
            let Self {
                cx,
                surfaces,
                hazards,
                rotate_kit,
                counters,
                ..
            } = self;
            let s = surfaces
                .get_mut(&id.0)
                .ok_or_else(|| "unknown Vulkan surface; fix: attach it first".to_string())?;
            if s.status == SurfaceStatus::Lost {
                return Err(R::ERROR_SURFACE_LOST_KHR.into());
            }
            let config = s.native.configuration(cx, size, s.format, s.convert)?;
            if let Some(retired) = &mut s.retired {
                let until = Instant::now() + BOUND;
                cx.idle_until(until)?;
                retired.finish(cx, until)?;
                let mut old = s.retired.take().unwrap();
                retired_timings.extend(old.timings.retire_all());
                old.destroy(Release::Closure);
            }
            hazards.remove_surface(id.0);
            s.replace(
                cx,
                size,
                &config,
                rotate_kit,
                counters,
                &mut retired_timings,
            )
        };
        self.emit_retired_timings(retired_timings);
        result
    }

    pub fn resize_surface(&mut self, id: SurfaceId, size: Size) -> Result<(), String> {
        self.resize(id, size, false)
    }

    /// The host has already changed its view. An extent that raced a native resize
    /// skips presentation until the next size event or a matching chain.
    pub fn resize_window(&mut self, id: SurfaceId, size: Size) -> Result<(), String> {
        self.resize(id, size, true)
    }

    fn resize(&mut self, id: SurfaceId, size: Size, follow_window: bool) -> Result<(), String> {
        self.surface_live()?;
        Self::check_extent(size)?;
        if follow_window
            && self
                .surfaces
                .get(&id.0)
                .is_some_and(|s| s.size == size && s.status == SurfaceStatus::Ready)
        {
            return Ok(());
        }
        let result = self.rebuild_surface(id, size);
        // A turned surface waits as a raced extent does: the next frame names the transform.
        if follow_window
            && matches!(
                result,
                Err(ffi::Error::Extent(_) | ffi::Error::Transform(_))
            )
        {
            let surface = self.surfaces.get_mut(&id.0).expect("queried surface");
            surface.size = size;
            surface.status = SurfaceStatus::Rebuild;
            return Ok(());
        }
        let status = match result {
            Err(ffi::Error::Vulkan(R::ERROR_SURFACE_LOST_KHR)) => Some(SurfaceStatus::Lost),
            _ => None,
        };
        if let Some(status) = status {
            self.surfaces
                .get_mut(&id.0)
                .expect("queried surface")
                .status = status;
        }
        result.map_err(|e| self.surface_error(Call::Resize, e))
    }

    /// Requests a copy of the next acquired image, after the game's present copy.
    pub fn read_surface(&mut self, id: SurfaceId, into: ReadbackId) -> Result<(), String> {
        let s = self
            .surfaces
            .get_mut(&id.0)
            .ok_or("no window to read; fix: read the target")?;
        if s.chain.as_ref().is_some_and(|c| !c.readable) {
            return Err("the window does not support transfer-source images; fix: read the offscreen target".into());
        }
        s.read = Some(into);
        Ok(())
    }

    pub fn surface_lost(&self, id: SurfaceId) -> bool {
        self.surfaces
            .get(&id.0)
            .is_some_and(|s| s.status == SurfaceStatus::Lost)
    }

    /// Closes the surface under the closure rule and frees its id and its window at once.
    /// A closure that fails refuses the detach and destroys nothing.
    pub fn detach_surface(&mut self, id: SurfaceId) -> Result<(), String> {
        self.surface_live()?;
        if self.offscreen.remove(&id.0).is_some() {
            self.table.detach(id);
            return Ok(());
        }
        let s = self
            .surfaces
            .get_mut(&id.0)
            .ok_or_else(|| "unknown Vulkan surface; fix: attach it first".to_string())?;
        if s.touched() {
            let until = Instant::now() + BOUND;
            if let Err(e) = self
                .cx
                .idle_until(until)
                .and_then(|()| s.finish(&self.cx, until))
            {
                return Err(self.surface_error(Call::Detach, e.into()));
            }
        }
        let retired = s.release(Release::Closure);
        self.surfaces.remove(&id.0);
        self.hazards.remove_surface(id.0);
        self.table.detach(id);
        self.emit_retired_timings(retired);
        Ok(())
    }

    /// The image this frame presents to the surface.
    fn picture(&mut self, id: u32, command: u32) -> Result<Picture, (&'static str, ffi::Error)> {
        let s = self.surfaces.get_mut(&id).expect("validated surface");
        if s.status == SurfaceStatus::Lost {
            return Err(("present", vk::Result::ERROR_SURFACE_LOST_KHR.into()));
        }
        if s.chain.is_none() || matches!(s.status, SurfaceStatus::Rebuild) {
            let size = s.size;
            self.rebuild_surface(SurfaceId(id), size)
                .map_err(|e| ("rebuild", e))?;
        }
        let s = self.surfaces.get_mut(&id).unwrap();
        let chain = s.chain.as_mut().expect("rebuilt swapchain");
        if s.read.is_some() && !chain.readable {
            return Err(("read", "the rebuilt window does not support transfer-source images; fix: read the offscreen target".to_string().into()));
        }
        let (slot, index, suboptimal) = chain
            .acquire(&self.cx, self.completed)
            .map_err(|e| ("acquire", e.into()))?;
        if suboptimal {
            s.status = SurfaceStatus::Rebuild;
        }
        let image = &mut chain.images[index as usize];
        // Reacquisition permits semaphore reuse. The fence must also signal before reset.
        if image.fence_pending {
            self.cx
                .wait_wsi(image.fence.as_ref().unwrap().raw)
                .map_err(|e| ("present fence", e.into()))?;

            self.cx
                .reset_wsi(image.fence.as_ref().expect("present fence").raw)
                .map_err(|e| ("present fence", e.into()))?;
        }
        image.fence_pending = false;
        let read = s.read.take();
        #[cfg(all(test, feature = "surface-tests"))]
        let read = read.or_else(|| {
            self.cx
                .trace
                .borrow()
                .read_surface
                .then_some(u64::MAX - u64::from(id))
        });
        Ok(Picture {
            image: image.raw,
            view: image.view.as_ref().map_or(vk::ImageView::null(), |v| v.raw),
            framebuffer: image
                .framebuffer
                .as_ref()
                .map_or(vk::Framebuffer::null(), |f| f.raw),
            index,
            wait: chain.slots[slot].semaphore.raw,
            signal: image.finished.raw,
            command,
            format: chain.format,
            rotation: chain.rotation,
            chain_extent: chain.chain_extent,
            readback: read
                .filter(|_| chain.readable)
                .map(|id| (id, chain.chain_extent, chain.format)),
        })
    }

    /// That image, or none when the frame skips the surface: it is out of date, waits for
    /// the host's extent, or an acquisition or a closure has yet to finish. A surface whose
    /// current transform is refused is skipped with a fault that names the transform, at
    /// each frame until the transform is one a chain is made for (LLP 1187.001 B3).
    fn acquire_surface(
        &mut self,
        id: u32,
        command: u32,
    ) -> Result<Option<Picture>, (&'static str, ffi::Error)> {
        use ffi::Error;
        if !self.surfaces[&id].visible {
            return Ok(None);
        }
        let result = self.picture(id, command);
        let s = self.surfaces.get_mut(&id).unwrap();
        s.status = match &result {
            Err((_, Error::Vulkan(R::ERROR_OUT_OF_DATE_KHR))) => SurfaceStatus::Rebuild,
            Err((_, Error::Extent(_) | Error::Transform(_))) => SurfaceStatus::Rebuild,
            Err((_, Error::Vulkan(R::ERROR_SURFACE_LOST_KHR))) => SurfaceStatus::Lost,
            _ => s.status,
        };
        match result {
            Ok(picture) => Ok(Some(picture)),
            Err((_, Error::Extent(_) | Error::Vulkan(R::ERROR_OUT_OF_DATE_KHR | R::NOT_READY))) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    pub(super) fn acquire_surfaces(&mut self, frame: &Frame) -> Result<Presentation, Refusal> {
        let mut batch = Presentation {
            picture_surface: match frame.picture() {
                Some(PresentTarget::Surface { surface, .. }) => Some(surface.0),
                _ => None,
            },
            ..Default::default()
        };
        let mut tried = std::collections::BTreeSet::new();
        for (i, c) in frame.commands.iter().enumerate() {
            let Command::Present {
                target: PresentTarget::Surface { surface: id, .. },
            } = c
            else {
                continue;
            };
            if self.offscreen.contains_key(&id.0) || !tried.insert(id.0) {
                continue;
            }
            let acquired = self.acquire_surface(id.0, i as u32);
            self.surfaces
                .get_mut(&id.0)
                .expect("validated surface")
                .read = None;
            match acquired {
                Ok(Some(picture)) => {
                    batch.order.push(id.0);
                    batch.pictures.insert(id.0, picture);
                }
                Ok(None) => batch.skipped.push(id.0),
                Err((_, e)) if e.lost() => return Err(self.stopped(i as u32, e)),
                Err((what, e)) => {
                    batch.skipped.push(id.0);
                    batch.faults.push((i as u32, fault(what, id.0, e)));
                }
            }
        }
        Ok(batch)
    }

    pub(super) fn uncertain_surfaces(&mut self, batch: &Presentation, serial: u64) {
        for id in batch.pictures.keys() {
            self.surfaces
                .get_mut(id)
                .unwrap()
                .chain
                .as_mut()
                .unwrap()
                .last = serial;
        }
    }

    pub(super) fn present(&mut self, batch: &mut Presentation) {
        for &id in &batch.order {
            let picture = &batch.pictures[&id];
            let s = self.surfaces.get_mut(&id).unwrap();
            let chain = s.chain.as_mut().unwrap();
            let (slot, _) = chain.pending.take().expect("submitted acquisition");
            chain.slots[slot].last = self.serial;
            chain.last = self.serial;
            if batch.loss.is_some() {
                batch.skipped.push(id);
                continue;
            }
            let image = &mut chain.images[picture.index as usize];
            let fence = image.fence.as_ref().map(|f| f.raw);
            let track_timing =
                batch.picture_surface == Some(id) && self.cx.reports_display_timing();
            let present_id = track_timing
                .then(|| crate::timings::TimingQueue::next_present_id(&mut chain.next_present_id));
            let result = chain
                .chain
                .present(picture.index, picture.signal, fence, present_id);
            #[cfg(all(test, feature = "surface-tests"))]
            self.cx
                .received(ffi::Point::Present, &result, result == Ok(true));
            // A queued present keeps its fence until that signals, whatever the result.
            // One that was not queued leaves the image acquired and nothing pending.
            // Where nothing says, no evidence is to come and the device is taken as lost.
            let enqueued = queued(result);
            image.fence_pending = enqueued != Queued::No && fence.is_some();
            if enqueued == Queued::No {
                // The image is still acquired. Its rendering signalled the next copy's
                // wait and consumed the semaphore that copy can now signal.
                std::mem::swap(&mut chain.slots[slot].semaphore, &mut image.finished);
                chain.pending = Some((slot, picture.index));
            }
            match result {
                Ok(suboptimal) => {
                    if let Some(pid) = present_id {
                        batch.presented.insert(id, pid);
                    }
                    if suboptimal {
                        s.status = SurfaceStatus::Rebuild;
                    }
                }
                Err(e) => {
                    batch.skipped.push(id);
                    if e == R::ERROR_SURFACE_LOST_KHR {
                        s.status = SurfaceStatus::Lost;
                    }
                    self.cx.observe(e);
                    batch.loss = (enqueued == Queued::Unknown).then_some(e);
                    let reason = match e {
                        R::ERROR_OUT_OF_DATE_KHR => {
                            s.status = SurfaceStatus::Rebuild;
                            continue;
                        }
                        R::ERROR_DEVICE_LOST => fault("present", id, e.into()),
                        _ if batch.loss.is_some() => format!(
                            "Vulkan present on surface {id}: {e:?}, which says nothing of what was queued, so the device is taken as lost; fix: recover and rebuild"
                        ),
                        _ => fault("present", id, e.into()),
                    };
                    if batch.loss.is_some() {
                        // A lost device takes no fix but its recovery, which closes every
                        // surface. The frame's other faults name fixes it cannot take.
                        batch.faults.clear();
                    }
                    batch.faults.push((picture.command, reason));
                }
            }
        }
    }

    pub(super) fn answer_presents(&mut self, id: SubmissionId, batch: Presentation) {
        for s in batch.skipped {
            self.reply(
                id,
                ReplyBody::PresentSkipped {
                    surface: SurfaceId(s),
                },
            );
        }
        for (command, reason) in batch.faults {
            #[cfg(all(test, feature = "surface-tests"))]
            let id = if self.cx.trace.borrow().seed == crate::trace::Seed::WrongFault {
                self.flight.front().map_or(id, |f| f.id)
            } else {
                id
            };
            self.faults.push_back((
                self.serial,
                id,
                ReplyBody::Fault {
                    command_index: Some(command),
                    reason,
                },
            ));
        }
        if let Some(error) = batch.loss {
            self.lose(format!(
                "Vulkan device generation lost ({error:?}); fix: recover and rebuild"
            ));
        } else {
            self.publish_faults(self.completed);
        }
    }

    pub(super) fn record_present_timing(
        &mut self,
        surface: u32,
        present_id: u32,
        submission: SubmissionId,
    ) {
        let now = self.cx.clock_ns();
        let evicted = self
            .surfaces
            .get_mut(&surface)
            .and_then(|s| s.chain.as_mut())
            .and_then(|c| c.timings.push(present_id, submission, now));
        if let Some(old_id) = evicted {
            self.reply(
                old_id,
                ReplyBody::Presentation(exact_gpu_device::Presentation::NotReported),
            );
        }
    }

    pub(super) fn emit_retired_timings(&mut self, submissions: Vec<SubmissionId>) {
        for sub in submissions {
            self.reply(
                sub,
                ReplyBody::Presentation(exact_gpu_device::Presentation::NotReported),
            );
        }
    }

    pub(super) fn retire_all_timings(&mut self) {
        let mut retired = Vec::new();
        for s in self.surfaces.values_mut() {
            retired.extend(s.retire_timings());
        }
        self.emit_retired_timings(retired);
    }

    pub(super) fn has_pending_timings(&self) -> bool {
        self.surfaces.values().any(|s| {
            s.retired
                .iter()
                .chain(&s.chain)
                .any(|c| !c.timings.is_empty())
        })
    }

    pub(super) fn timing_expiry(&self, submission: SubmissionId) -> Option<u64> {
        self.surfaces.values().find_map(|s| {
            s.retired
                .iter()
                .chain(&s.chain)
                .find_map(|c| c.timings.expiry(submission))
        })
    }

    pub(super) fn poll_timings(&mut self) {
        let now = self.cx.clock_ns();
        if self.loss.is_some() {
            self.last_polled_ns = now;
            return;
        }
        let mut outcomes = Vec::new();
        let mut device_lost = None;
        let ids: Vec<u32> = self.surfaces.keys().copied().collect();
        for id in ids {
            let Some(s) = self.surfaces.get_mut(&id) else {
                continue;
            };
            let mut surface_lost = false;
            for chain in s.retired.iter_mut().chain(&mut s.chain) {
                if chain.timings.is_empty() {
                    continue;
                }
                match chain.chain.past_timings() {
                    Ok(past) => {
                        outcomes.extend(chain.timings.apply(&past));
                    }
                    Err(e @ vk::Result::ERROR_DEVICE_LOST) => {
                        device_lost = Some(e);
                        break;
                    }
                    Err(vk::Result::ERROR_SURFACE_LOST_KHR) => {
                        surface_lost = true;
                        break;
                    }
                    Err(_) => {}
                }
                outcomes.extend(
                    chain
                        .timings
                        .expire(now)
                        .into_iter()
                        .map(|sub| (sub, exact_gpu_device::Presentation::NotReported)),
                );
            }
            if surface_lost {
                s.status = SurfaceStatus::Lost;
                outcomes.extend(
                    s.retire_timings()
                        .into_iter()
                        .map(|sub| (sub, exact_gpu_device::Presentation::NotReported)),
                );
            }
            if device_lost.is_some() {
                break;
            }
        }
        for (sub, outcome) in outcomes {
            self.reply(sub, ReplyBody::Presentation(outcome));
        }
        if let Some(e) = device_lost {
            self.cx.observe(e);
            self.lose(ffi::Error::from(e).reason());
        }
        self.last_polled_ns = now;
    }

    pub(crate) fn check_surface_visible(&self, id: SurfaceId) -> Result<(), String> {
        self.surface_live()?;
        if !self.offscreen.contains_key(&id.0) && !self.surfaces.contains_key(&id.0) {
            return Err("unknown Vulkan surface; fix: attach it first".to_string());
        }
        Ok(())
    }

    pub(crate) fn set_surface_visible(
        &mut self,
        id: SurfaceId,
        visible: bool,
    ) -> Result<(), String> {
        self.surface_live()?;
        if self.offscreen.contains_key(&id.0) {
            return Ok(());
        }
        let s = self
            .surfaces
            .get_mut(&id.0)
            .ok_or_else(|| "unknown Vulkan surface; fix: attach it first".to_string())?;
        s.visible = visible;
        Ok(())
    }

    pub(crate) fn set_surface_frame_rate(
        &mut self,
        id: SurfaceId,
        #[cfg_attr(not(target_os = "android"), allow(unused_variables))] hz: std::num::NonZeroU32,
    ) -> Result<(), String> {
        self.surface_live()?;
        if self.offscreen.contains_key(&id.0) {
            return Ok(());
        }
        let _s = self
            .surfaces
            .get(&id.0)
            .ok_or_else(|| "unknown Vulkan surface; fix: attach it first".to_string())?;
        #[cfg(target_os = "android")]
        if let Some(window) = &_s.android_window {
            window.set_frame_rate(hz)?;
        }
        Ok(())
    }

    pub(crate) fn follows_source(&self, source: u32) -> bool {
        self.surfaces
            .values()
            .any(|s| s.pacing.as_ref().is_some_and(|(id, _)| *id == source))
    }
}

#[cfg(test)]
#[allow(dead_code)]
impl Surface {
    pub(super) fn awaiting_timings(&self) -> usize {
        self.chain.as_ref().map_or(0, |c| c.timings.len())
    }

    pub(super) fn chain_rotation(&self) -> Option<crate::rotation::Rotation> {
        self.chain.as_ref().map(|c| c.rotation)
    }

    pub(super) fn chain_extent(&self) -> Option<Size> {
        self.chain.as_ref().map(|c| c.chain_extent)
    }

    pub(super) fn needs_rebuild(&self) -> bool {
        self.status == SurfaceStatus::Rebuild
    }
}

#[cfg(all(test, feature = "surface-tests"))]
#[path = "../tests/support/surface_accounting.rs"]
mod accounting;
