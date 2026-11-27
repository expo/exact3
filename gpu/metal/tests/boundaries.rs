#![cfg(target_os = "macos")]

use exact_gpu_device::*;
use exact_gpu_metal::{MetalDevice, MetalSurfaceConfig};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send, rc::Retained, runtime::ProtocolObject,
};
use objc2_core_foundation::CGSize;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use std::cell::Cell;

#[derive(Default)]
struct Faults {
    attach: Cell<bool>,
    resize: Cell<bool>,
    acquire: Cell<bool>,
}

define_class!(
    // SAFETY: The test layer has no Drop, overrides only SDK methods and invokes
    // the original setter. It is used only on the creating test thread.
    #[unsafe(super = CAMetalLayer)]
    #[ivars = Faults]
    struct RefusingLayer;

    impl RefusingLayer {
        #[unsafe(method(setFramebufferOnly:))]
        fn set_framebuffer_only(&self, framebuffer: objc2::runtime::Bool) {
            // SAFETY: The superclass method takes the same Objective-C BOOL.
            let _: () = unsafe { msg_send![super(self), setFramebufferOnly: framebuffer] };
            if self.ivars().attach.replace(false) {
                self.setMaximumDrawableCount(1);
            }
        }

        #[unsafe(method(setDrawableSize:))]
        fn set_size(&self, size: CGSize) {
            // SAFETY: The superclass method takes the same CGSize argument.
            let _: () = unsafe { msg_send![super(self), setDrawableSize: size] };
            if self.ivars().resize.replace(false) {
                self.setMaximumDrawableCount(1);
            }
        }

        #[unsafe(method_id(nextDrawable))]
        fn next_drawable(&self) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
            if self.ivars().acquire.replace(false) {
                self.setMaximumDrawableCount(1);
            }
            None
        }
    }
);

fn layer() -> Retained<RefusingLayer> {
    let allocated = RefusingLayer::alloc().set_ivars(Faults::default());
    // SAFETY: The superclass initializes the allocated layer.
    let layer: Retained<RefusingLayer> = unsafe { msg_send![super(allocated), init] };
    layer.setDrawableSize(CGSize::new(3., 4.));
    layer
}

const SURFACE: SurfaceId = SurfaceId(3);
const TEX: Handle<Texture> = Handle::new(0, 1);

fn config() -> MetalSurfaceConfig {
    MetalSurfaceConfig {
        width: 8,
        height: 8,
        format: Format::Bgra8Unorm,
        allows_next_drawable_timeout: true,
    }
}

fn texture_to_present() -> Frame {
    Frame {
        commands: vec![
            Command::CreateTexture(
                TEX,
                TextureDesc {
                    size: Size {
                        width: 8,
                        height: 8,
                    },
                    format: config().format,
                    samples: SampleCount::One,
                    usage: TextureUsage::RENDER_ATTACHMENT,
                    layers: 0,
                },
            ),
            Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture: TEX,
                },
            },
        ],
        bytes: vec![],
    }
}

#[test]
fn native_attach_and_resize_exceptions_leave_layer_and_device_unchanged() {
    let mut d = MetalDevice::new(Default::default()).unwrap();
    let layer = layer();
    let previous = (
        layer.device().is_some(),
        layer.pixelFormat(),
        layer.framebufferOnly(),
        layer.allowsNextDrawableTimeout(),
        layer.colorspace().is_some(),
        layer.drawableSize(),
    );
    layer.ivars().attach.set(true);
    assert!(
        d.attach_metal_layer(
            SURFACE,
            layer.clone().into_super(),
            MetalSurfaceConfig {
                format: Format::Bgra8UnormSrgb,
                ..config()
            }
        )
        .unwrap_err()
        .contains("attach layer: Objective-C exception")
    );
    assert!(d.metal_surface(SURFACE).is_none());
    assert_eq!(
        previous,
        (
            layer.device().is_some(),
            layer.pixelFormat(),
            layer.framebufferOnly(),
            layer.allowsNextDrawableTimeout(),
            layer.colorspace().is_some(),
            layer.drawableSize()
        )
    );
    d.attach_metal_layer(SURFACE, layer.clone().into_super(), config())
        .unwrap();

    layer.ivars().resize.set(true);
    assert!(
        d.resize_metal_layer(SURFACE, 16, 16)
            .unwrap_err()
            .contains("resize layer: Objective-C exception")
    );
    assert_eq!(layer.drawableSize(), CGSize::new(8., 8.));
    d.supply_next_drawable(SURFACE, None).unwrap();
    d.submit(SubmissionId(1), &texture_to_present());
    assert!(
        d.poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    d.resize_metal_layer(SURFACE, 16, 16).unwrap();
    assert_eq!(layer.drawableSize(), CGSize::new(16., 16.));
}

#[test]
fn native_drawable_exception_refuses_then_nil_skips_on_the_same_handles() {
    let mut d = MetalDevice::new(Default::default()).unwrap();
    let layer = layer();
    d.attach_metal_layer(SURFACE, layer.clone().into_super(), config())
        .unwrap();
    let f = texture_to_present();
    layer.ivars().acquire.set(true);
    d.submit(SubmissionId(1), &f);
    assert!(
        matches!(&d.poll()[..], [Reply { body: ReplyBody::Refused(r), .. }]
        if r.reason.contains("submit: Objective-C exception"))
    );
    assert!(!d.metal_surface(SURFACE).unwrap().first_picture_presented());
    d.submit(SubmissionId(2), &f);
    let replies = d.poll();
    assert!(matches!(
        &replies[..],
        [
            Reply {
                body: ReplyBody::PresentSkipped { surface: SURFACE },
                ..
            },
            Reply {
                body: ReplyBody::Committed,
                ..
            },
        ]
    ));
}

#[test]
fn attachment_sizes_a_fresh_layer() {
    let mut d = MetalDevice::new(Default::default()).unwrap();
    let layer = CAMetalLayer::new();
    assert_ne!(layer.drawableSize(), CGSize::new(8., 8.));
    d.attach_metal_layer(SURFACE, layer.clone(), config())
        .unwrap();
    assert_eq!(layer.drawableSize(), CGSize::new(8., 8.));
    assert!(d.metal_surface(SURFACE).is_some());
}

#[test]
fn exception_on_second_surface_does_not_consume_a_supplied_drawable() {
    const OTHER: SurfaceId = SurfaceId(4);
    let mut d = MetalDevice::new(Default::default()).unwrap();
    let first = layer();
    let second = layer();
    d.attach_metal_layer(SURFACE, first.clone().into_super(), config())
        .unwrap();
    d.attach_metal_layer(OTHER, second.clone().into_super(), config())
        .unwrap();
    // SAFETY: Use the actual superclass drawable once, then the first layer's
    // override returns nil. A retry only presents if the handoff is still held.
    let drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> =
        unsafe { msg_send![super(&*first), nextDrawable] };
    d.supply_next_drawable(SURFACE, drawable.expect("layer drawable"))
        .unwrap();
    let mut frame = texture_to_present();
    frame.commands.push(Command::Present {
        target: PresentTarget::Surface {
            surface: OTHER,
            texture: TEX,
        },
    });
    second.ivars().acquire.set(true);
    d.submit(SubmissionId(1), &frame);
    assert!(
        matches!(&d.poll()[..], [Reply { body: ReplyBody::Refused(r), .. }]
        if r.reason.contains("submit: Objective-C exception"))
    );
    assert!(!d.metal_surface(SURFACE).unwrap().first_picture_presented());
    d.submit(SubmissionId(2), &frame);
    assert!(matches!(
        &d.poll()[..],
        [
            Reply {
                body: ReplyBody::PresentSkipped { surface: OTHER },
                ..
            },
            Reply {
                body: ReplyBody::Committed,
                ..
            },
        ]
    ));
}

#[test]
fn unsupported_creation_and_live_recovery_refuse() {
    assert!(
        MetalDevice::new(Capabilities::MULTI_DRAW_INDIRECT_COUNT)
            .err()
            .unwrap()
            .contains("unavailable Metal capabilities")
    );
    let mut d = MetalDevice::new(Default::default()).unwrap();
    d.attach_surface(SURFACE);
    d.submit(SubmissionId(1), &texture_to_present());
    assert!(
        d.poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    assert!(d.recover_device().unwrap_err().contains("device is live"));
    d.submit(
        SubmissionId(2),
        &Frame {
            commands: vec![Command::Present {
                target: PresentTarget::Surface {
                    surface: SURFACE,
                    texture: TEX,
                },
            }],
            bytes: vec![],
        },
    );
    assert!(
        d.poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    d.detach_surface(SURFACE);
}

type Drawable = ProtocolObject<dyn CAMetalDrawable>;

define_class!(
    // SAFETY: This double forwards the two queried selectors to a live SDK
    // drawable except for the one deliberately missing result.
    #[unsafe(super = objc2::runtime::NSObject)]
    #[ivars = (Retained<Drawable>, bool)]
    struct NilDrawable;

    impl NilDrawable {
        #[unsafe(method_id(layer))]
        fn layer(&self) -> Option<Retained<CAMetalLayer>> {
            self.ivars().1.then(|| self.ivars().0.layer())
        }

        #[unsafe(method_id(texture))]
        fn texture(&self) -> Option<Retained<ProtocolObject<dyn objc2_metal::MTLTexture>>> {
            (!self.ivars().1).then(|| self.ivars().0.texture())
        }
    }
);

#[test]
fn nil_required_drawable_objects_refuse_then_real_drawable_commits_on_same_handles() {
    for missing_texture in [true, false] {
        let mut d = MetalDevice::new(Default::default()).unwrap();
        let layer = CAMetalLayer::new();
        layer.setDrawableSize(CGSize::new(8., 8.));
        d.attach_metal_layer(SURFACE, layer.clone(), config())
            .unwrap();
        let real = layer.nextDrawable().unwrap();
        let allocated = NilDrawable::alloc().set_ivars((real.clone(), missing_texture));
        // SAFETY: The double is only asked for layer and texture, with the SDK
        // ABI, and is refused before any presentation message.
        let invalid = unsafe {
            let invalid: Retained<NilDrawable> = msg_send![super(allocated), init];
            Retained::cast_unchecked::<Drawable>(invalid)
        };
        d.supply_next_drawable(SURFACE, invalid).unwrap();
        let f = texture_to_present();
        d.submit(SubmissionId(1), &f);
        let object = if missing_texture {
            "drawable texture"
        } else {
            "drawable layer"
        };
        assert!(
            matches!(&d.poll()[..], [Reply { body: ReplyBody::Refused(r), .. }]
            if r.reason.contains(object))
        );
        assert!(!d.metal_surface(SURFACE).unwrap().first_picture_presented());
        d.supply_next_drawable(SURFACE, real).unwrap();
        d.submit(SubmissionId(2), &f);
        assert!(matches!(
            &d.poll()[..],
            [Reply {
                body: ReplyBody::Committed,
                ..
            }]
        ));
    }
}
