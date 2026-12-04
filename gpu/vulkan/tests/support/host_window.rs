//! The native host's test window uses a real headless chain and the executor's
//! existing driver fault and completion points.
use crate::{ffi::Point, present::Attachment, *};

#[derive(Clone, Copy, Debug)]
pub enum Fault {
    AcquireLost,
    AcquireTimeout,
    PresentLost,
    PresentDeviceLost,
    AcquireOutdated,
    PresentOutdated,
    CreateSurfaceLost,
    AttachLost,
    CreateChainLost,
    AttachTimeout,
}

impl VulkanDevice {
    pub fn test_window_fault(&mut self, fault: Fault) {
        use vk::Result as R;
        let (point, result) = match fault {
            Fault::AcquireTimeout => (Point::Acquire, R::TIMEOUT),
            Fault::AcquireLost => (Point::Acquire, R::ERROR_SURFACE_LOST_KHR),
            Fault::PresentDeviceLost => (Point::Present, R::ERROR_DEVICE_LOST),
            Fault::PresentLost => (Point::Present, R::ERROR_SURFACE_LOST_KHR),
            Fault::AcquireOutdated => (Point::Acquire, R::ERROR_OUT_OF_DATE_KHR),
            Fault::PresentOutdated => (Point::Present, R::ERROR_OUT_OF_DATE_KHR),
            Fault::CreateSurfaceLost => (Point::Headless, R::ERROR_SURFACE_LOST_KHR),
            Fault::AttachLost => (Point::Support, R::ERROR_SURFACE_LOST_KHR),
            Fault::CreateChainLost => (Point::CreateChain, R::ERROR_SURFACE_LOST_KHR),
            Fault::AttachTimeout => (Point::Support, R::TIMEOUT),
        };
        self.cx.trace.borrow_mut().faults.push((point, result, 1));
    }

    pub fn hold_test_completion(&mut self, hold: bool) {
        self.cx.trace.borrow_mut().held = hold.then_some((self.completed, 1));
    }

    pub fn attach_test_window(
        &mut self,
        id: SurfaceId,
        size: Size,
        native_size: Size,
        renewal: bool,
    ) -> Result<bool, String> {
        let format = Format::Rgba8Unorm;
        self.check_attach(id, size, format)?;
        let native = self.cx.headless().inspect(|native| {
            native.extent.set(Some(vk::Extent2D {
                width: native_size.width,
                height: native_size.height,
            }))
        });
        let attachment = if renewal {
            Attachment::Renewal
        } else {
            #[cfg(target_os = "linux")]
            {
                Attachment::Window
            }
            #[cfg(not(target_os = "linux"))]
            {
                Attachment::ExactFormat
            }
        };
        self.attach_created(id, size, format, native, attachment)
    }
}
