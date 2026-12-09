//! The Android double (`surface_boundary::Profile::Android`) under the production
//! presentation and generation code, and the transform the present cannot yet draw
//! (LLP 1187.001 B1 to B3, B6). A headless surface stands in for the window's surface.
use super::*;
use ffi::Point;
use std::cell::{Cell, RefCell};
use surface_boundary::{ANDROID_MIN_IMAGES, Boundary, Made, Profile};
use vk::SurfaceTransformFlagsKHR as Turn;

const ID: SurfaceId = SurfaceId(0);
const RGBA: Format = Format::Rgba8Unorm;
const RESIZED: Size = Size {
    width: 17,
    height: 13,
};
const NATURAL: &str = "fix: hold the display's natural orientation";

fn extent(size: Size) -> vk::Extent2D {
    vk::Extent2D {
        width: size.width,
        height: size.height,
    }
}

fn boundary<T, M: Mode>(d: &GraphicsQueue<M>, read: impl FnOnce(&mut Boundary) -> T) -> T {
    read(d.cx.trace.borrow_mut().boundary.as_mut().unwrap())
}

/// A device whose window is the Android double's, at `SIZE` in its natural orientation.
fn android() -> PacedVulkanDevice {
    let d = open_as(true, false);
    boundary(&d, |b| {
        b.profile = Profile::Android;
        b.current_extent = Some(extent(SIZE));
    });
    d.cx.trace.borrow_mut().read_surface = true;
    d
}

/// Dropped with a window's owner: records how many native objects had been destroyed.
struct Held {
    trace: Rc<RefCell<trace::Trace>>,
    at: Rc<Cell<Option<u64>>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.at.set(Some(self.trace.borrow().destroyed));
    }
}

fn target(surface: u32, texture: u32, generation: u32) -> Command {
    Command::Present {
        target: PresentTarget::Surface {
            surface: SurfaceId(surface),
            texture: Handle::new(texture, generation),
        },
    }
}

/// One frame that makes texture `texture` at `size` and presents it to each surface.
fn first<M: Mode>(
    d: &mut GraphicsQueue<M>,
    id: u64,
    texture: u32,
    size: Size,
    surfaces: &[u32],
) -> Vec<Reply> {
    let generation = d.generation();
    let mut f = setup_as(texture, size, generation, RGBA);
    f.commands
        .extend(surfaces.iter().map(|s| target(*s, texture, generation)));
    d.submit(SubmissionId(id), &f);
    output(d)
}

/// One frame that draws texture `texture` again and presents it to each surface.
fn next<M: Mode>(d: &mut GraphicsQueue<M>, id: u64, texture: u32, surfaces: &[u32]) -> Vec<Reply> {
    let generation = d.generation();
    let mut commands = draw(texture, generation, 7 * id as u8);
    commands.extend(surfaces.iter().map(|s| target(*s, texture, generation)));
    commands.push(Command::ReadTexture {
        texture: Handle::new(texture, generation),
        into: 1,
    });
    d.submit(SubmissionId(id), &frame(commands));
    output(d)
}

/// Recovers, and asks the new generation to read each presented image again.
fn recover<M: Mode>(d: &mut GraphicsQueue<M>) {
    d.recover_device().unwrap();
    d.cx.trace.borrow_mut().read_surface = true;
}

fn faults(replies: &[Reply]) -> Vec<&str> {
    replies
        .iter()
        .filter_map(|r| match &r.body {
            ReplyBody::Fault { reason, .. } => Some(reason.as_str()),
            _ => None,
        })
        .collect()
}

fn skipped(replies: &[Reply], surface: u32) -> bool {
    replies.iter().any(|r| {
        r.body
            == ReplyBody::PresentSkipped {
                surface: SurfaceId(surface),
            }
    })
}

fn received<M: Mode>(d: &GraphicsQueue<M>, point: Point, result: vk::Result) -> usize {
    boundary(d, |b| {
        b.received.iter().filter(|r| **r == (point, result)).count()
    })
}

fn readable<M: Mode>(d: &GraphicsQueue<M>, surface: u32) -> bool {
    d.surfaces[&surface].account().unwrap().readable
}

#[test]
fn android_platform_enables_the_surface_extension_and_its_own() {
    assert_eq!(
        SurfacePlatform::Android.extensions(),
        [c"VK_KHR_surface", c"VK_KHR_android_surface"]
    );
    let others = [
        SurfacePlatform::Headless,
        SurfacePlatform::Xlib,
        SurfacePlatform::Wayland,
    ];
    for other in others {
        let [surface, own] = other.extensions();
        assert_eq!(surface, c"VK_KHR_surface");
        assert_ne!(own, c"VK_KHR_android_surface", "{other:?}");
    }
}

fn refused_by_the_loader(platform: SurfacePlatform) {
    let opened = VulkanDevice::with_surfaces(Capabilities::default(), false, platform);
    let reason = opened
        .err()
        .expect("a device opened for a platform the loader was to refuse");
    let [_, own] = platform.extensions();
    let named = format!("lists no {}, ", own.to_str().unwrap());
    assert!(reason.contains(&named), "{reason}");
    assert!(reason.contains("fix: "), "{reason}");
}

/// The refusal names the one extension a loader's list lacks of those the platform
/// requires, on every platform, and a list that lacks another platform's refuses nothing.
#[test]
fn a_missing_window_system_extension_is_named_on_every_platform() {
    let all = [
        SurfacePlatform::Headless,
        SurfacePlatform::Xlib,
        SurfacePlatform::Wayland,
        SurfacePlatform::Android,
    ];
    let every: Vec<_> = all.iter().flat_map(|p| p.extensions()).collect();
    for platform in all {
        let required = platform.extensions();
        for absent in required {
            let reason = platform.listed(|name| name != absent).unwrap_err();
            let named = |name: &std::ffi::CStr| {
                reason.contains(&format!("lists no {}, ", name.to_str().unwrap()))
            };
            assert!(named(absent) && reason.contains("; fix: "), "{reason}");
            assert!(reason.contains(&format!("SurfacePlatform::{platform:?} ")));
            let others = every.iter().filter(|name| **name != absent);
            assert_eq!(others.filter(|name| named(name)).count(), 0, "{reason}");
        }
        assert_eq!(platform.listed(|name| required.contains(&name)), Ok(()));
    }
}

/// No loader off Android lists `VK_KHR_android_surface`, so the device is refused with
/// that extension named, as any platform's missing extension is.
#[cfg(not(target_os = "android"))]
#[test]
#[ignore = "requires a Vulkan loader"]
fn a_loader_without_the_android_surface_extension_refuses_the_device() {
    refused_by_the_loader(SurfacePlatform::Android);
}

#[cfg(not(target_os = "android"))]
#[test]
#[ignore = "requires a Vulkan loader and a headless surface"]
#[should_panic(expected = "a device opened for a platform the loader was to refuse")]
fn seeded_member_naming_an_extension_the_loader_lists_opens() {
    refused_by_the_loader(SurfacePlatform::Headless);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn android_window_attaches_presents_resizes_detaches_and_attaches_again() {
    use vk::PresentModeKHR as M;
    let mut d = android();
    boundary(&d, |b| b.spare_buffer = true);
    let window = Rc::new(ffi::Window::default());
    let dropped = Rc::new(Cell::new(None));
    let held = Held {
        trace: d.cx.trace.clone(),
        at: dropped.clone(),
    };
    window.attach_with(&mut d, ID, SIZE, RGBA, held).unwrap();
    let (listed, limits, least) = {
        let s = &d.surfaces[&0];
        let config = s
            .native
            .configuration(&d.cx, s.size, s.format, false)
            .unwrap();
        (
            config.modes.clone(),
            config.limits,
            config.driver_min_images(),
        )
    };
    // FIFO is taken where MAILBOX is listed beside it, with the one alpha mode listed.
    assert_eq!(listed, [M::MAILBOX, M::FIFO]);
    assert_eq!(limits.0, ANDROID_MIN_IMAGES);
    let made = boundary(&d, |b| b.made.clone());
    let [chain] = made[..] else {
        panic!("one chain for one attach: {made:?}")
    };
    let asked = ANDROID_MIN_IMAGES.max(3);
    assert_eq!(
        (chain.asked, chain.alpha, chain.mode),
        (asked, vk::CompositeAlphaFlagsKHR::INHERIT, M::FIFO)
    );
    // The executor takes whatever count comes back. A driver is held to no fewer images
    // than were asked for; the surplus case is arranged in its own test.
    assert!(chain.returned as u32 >= asked, "{chain:?}");
    assert_eq!(
        d.surfaces[&0].account().unwrap().finished.len(),
        chain.returned
    );
    eprintln!(
        "Android double: asked for {asked} images, the driver's minimum is {least}, {} returned",
        chain.returned
    );
    real_frames(&mut d, SIZE);
    // The double itself reports suboptimal only for a turned window, and never out of date.
    assert_eq!(
        boundary(&d, |b| (b.shown, b.native_out_of_date, b.native_suboptimal)),
        (0, 0, 0)
    );
    // The window changes size. Its chain goes on presenting at the size it has, with no
    // out-of-date result, until the host gives the new size.
    boundary(&d, |b| b.current_extent = Some(extent(RESIZED)));
    let r = next(&mut d, 20, 0, &[0]);
    compare(&r, 20, 0, readable(&d, 0), SIZE);
    assert_eq!(
        boundary(&d, |b| (b.made.len(), b.native_out_of_date)),
        (1, 0)
    );
    d.resize_window(ID, RESIZED).unwrap();
    let r = first(&mut d, 21, 1, RESIZED, &[0]);
    compare(&r, 21, 0, readable(&d, 0), RESIZED);
    assert_eq!(boundary(&d, |b| b.made.len()), 2);
    // The window owner is dropped after its surface was destroyed, and not before.
    assert!(window.in_use() && dropped.get().is_none());
    let before = d.cx.trace.borrow().destroyed;
    d.detach_surface(ID).unwrap();
    let after = d.cx.trace.borrow().destroyed;
    assert!(after > before && dropped.get() == Some(after) && !window.in_use());
    // The same window takes a second surface on the live device.
    window.attach_with(&mut d, ID, RESIZED, RGBA, ()).unwrap();
    let r = next(&mut d, 22, 1, &[0]);
    compare(&r, 22, 0, readable(&d, 0), RESIZED);
    d.detach_surface(ID).unwrap();
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn android_window_lists_rgba8_alone_and_its_own_image_count() {
    let mut d = android();
    let window = Rc::new(ffi::Window::default());
    let refused = window
        .attach_with(&mut d, ID, SIZE, Format::Bgra8Unorm, ())
        .unwrap_err();
    assert_eq!(
        refused,
        "unsupported surface format B8G8R8A8_UNORM; fix: attach in an advertised format"
    );
    assert!(d.surfaces.is_empty() && !window.in_use());
    // One kept buffer and one more for FIFO, or two more, or a count above three.
    for (round, (least, asked)) in [(None, 3), (Some(3), 3), (Some(5), 5)]
        .into_iter()
        .enumerate()
    {
        boundary(&d, |b| b.min_images = least);
        window.attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
        let made: Made = boundary(&d, |b| *b.made.last().unwrap());
        assert_eq!(made.asked, asked);
        assert!(made.returned as u32 >= asked, "{made:?}");
        assert_eq!(
            d.surfaces[&0].account().unwrap().finished.len(),
            made.returned
        );
        let r = first(&mut d, round as u64 + 1, round as u32, SIZE, &[0]);
        compare(&r, round as u64 + 1, 0, readable(&d, 0), SIZE);
        d.detach_surface(ID).unwrap();
    }
    clean(d);
}

/// The layer makes more images than the chain asked for (LLP 1187.001 B6), arranged on the
/// stand-in. The executor has one set of per-image resources for each image returned, and
/// presents on that chain.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn android_layer_that_makes_more_images_than_asked_has_resources_for_each() {
    const SURPLUS: u32 = 2;
    let mut d = android();
    boundary(&d, |b| b.surplus_images = SURPLUS);
    let window = Rc::new(ffi::Window::default());
    window.attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
    let made: Made = boundary(&d, |b| *b.made.last().unwrap());
    assert_eq!(made.asked, ANDROID_MIN_IMAGES.max(3));
    assert!(
        made.returned as u32 >= made.asked + SURPLUS,
        "more images returned than asked for: {made:?}"
    );
    let finished = d.surfaces[&0].account().unwrap().finished;
    let distinct: std::collections::BTreeSet<_> = finished.iter().collect();
    assert_eq!(
        (finished.len(), distinct.len()),
        (made.returned, made.returned)
    );
    let r = first(&mut d, 1, 0, SIZE, &[0]);
    compare(&r, 1, 0, readable(&d, 0), SIZE);
    for id in 2..5 {
        let r = next(&mut d, id, 0, &[0]);
        compare(&r, id, 0, readable(&d, 0), SIZE);
    }
    assert_eq!(boundary(&d, |b| b.made.len()), 1);
    d.detach_surface(ID).unwrap();
    clean(d);
}

/// After the window's end the double answers every call surface lost, a choice of the
/// fixture's: the surface stays attached and lost through a recovery that rebuilds the
/// window beside it, until it is detached.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn android_window_end_is_a_lost_surface_through_recovery() {
    let lost = "ERROR_SURFACE_LOST_KHR; fix: detach the surface and attach it again";
    let reattach = "(ERROR_SURFACE_LOST_KHR); fix: detach the surface and attach it again";
    let mut d = android();
    let windows = [0, 1].map(|_| Rc::new(ffi::Window::default()));
    for (id, window) in windows.iter().enumerate() {
        window
            .attach_with(&mut d, SurfaceId(id as u32), SIZE, RGBA, ())
            .unwrap();
    }
    let r = first(&mut d, 1, 0, SIZE, &[0, 1]);
    compare(&r, 1, 0, readable(&d, 0), SIZE);
    d.surfaces[&0].native.end();
    let s = &d.surfaces[&0];
    assert!(matches!(
        s.native.configuration(&d.cx, s.size, s.format, false),
        Err(ffi::Error::Vulkan(vk::Result::ERROR_SURFACE_LOST_KHR))
    ));
    for id in 2..4 {
        let r = next(&mut d, id, 0, &[0, 1]);
        assert!(
            matches!(faults(&r)[..], [reason] if reason.ends_with(lost)),
            "{r:?}"
        );
        assert!(skipped(&r, 0) && !skipped(&r, 1), "{r:?}");
        assert!(d.surface_lost(ID) && !d.surface_lost(SurfaceId(1)));
    }
    // The acquire met the window's end once. A lost surface is asked nothing more.
    assert_eq!(
        received(&d, Point::Acquire, vk::Result::ERROR_SURFACE_LOST_KHR),
        1
    );
    let refused = d.resize_window(ID, RESIZED).unwrap_err();
    assert!(refused.ends_with(reattach), "{refused}");
    d.lose_device();
    d.poll();
    let refused = d.detach_surface(ID).unwrap_err();
    assert!(refused.ends_with("fix: recover and rebuild"), "{refused}");
    recover(&mut d);
    assert!(d.surface_lost(ID) && d.surfaces[&0].account().is_none());
    assert!(d.surfaces[&1].account().is_some());
    let r = first(&mut d, 4, 0, SIZE, &[0, 1]);
    assert!(
        matches!(faults(&r)[..], [reason] if reason.ends_with(lost)),
        "{r:?}"
    );
    assert!(skipped(&r, 0) && !skipped(&r, 1), "{r:?}");
    // Its replacement is a new attach of the window, on the live generation.
    d.detach_surface(ID).unwrap();
    assert!(!windows[0].in_use());
    windows[0].attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
    let r = next(&mut d, 5, 0, &[0, 1]);
    compare(&r, 5, 0, readable(&d, 0), SIZE);
    assert!(faults(&r).is_empty() && !skipped(&r, 1), "{r:?}");
    for id in [0, 1] {
        d.detach_surface(SurfaceId(id)).unwrap();
    }
    clean(d);
}

/// A frame on a window that holds every buffer: its acquire is answered with a timeout at
/// the positive bound the executor gave, and as built that ends the generation.
fn starved_frame<M: Mode>(d: &mut GraphicsQueue<M>, id: u64) {
    let asked = boundary(d, |b| b.timeouts.len());
    let r = first(d, id, 1, SIZE, &[0]);
    assert!(
        r.iter().any(|r| matches!(&r.body,
            ReplyBody::Refused(e) if e.reason.ends_with("(TIMEOUT); fix: recover and rebuild"))),
        "{r:?}"
    );
    assert!(d.loss.is_some());
    let bound = present::BOUND.as_nanos() as u64;
    assert!(bound > 0);
    assert_eq!(boundary(d, |b| b.timeouts[asked..].to_vec()), [bound]);
}

/// The consumer lets its buffers go before the host recovers, and the recovery rebuilds
/// the window.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn starved_android_window_times_out_an_acquire_and_ends_the_generation() {
    let mut d = android();
    let window = Rc::new(ffi::Window::default());
    window.attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
    committed(&first(&mut d, 1, 0, SIZE, &[0]), 1);
    boundary(&d, |b| b.starved = true);
    starved_frame(&mut d, 2);
    boundary(&d, |b| b.starved = false);
    recover(&mut d);
    assert!(d.surfaces[&0].account().is_some());
    let r = first(&mut d, 3, 0, SIZE, &[0]);
    compare(&r, 3, 0, readable(&d, 0), SIZE);
    d.detach_surface(ID).unwrap();
    clean(d);
}

/// What making a chain answers on a window whose consumer still holds every buffer. The
/// platform's chain creation takes buffers from the window and can fail there; which of
/// these a phone gives is unread (LLP 1187.001, open question 3), and the double deals
/// each without stating either of Android.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StarvedCreation {
    /// The chain is made, and its next acquire is as starved.
    Made,
    /// The window gives the chain no buffer, and the creation is answered surface lost.
    SurfaceLost,
}

/// A recovery while the window is still starved, under one answer of its chain's creation.
/// The executor is left in a state the host can leave, whichever it is.
fn recovers_starved(creation: StarvedCreation, rebuilt: bool) {
    let lost = "ERROR_SURFACE_LOST_KHR; fix: detach the surface and attach it again";
    let mut d = android();
    let window = Rc::new(ffi::Window::default());
    window.attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
    committed(&first(&mut d, 1, 0, SIZE, &[0]), 1);
    boundary(&d, |b| b.starved = true);
    starved_frame(&mut d, 2);
    if creation == StarvedCreation::SurfaceLost {
        arm(
            &d,
            Point::CreateChain,
            0,
            vk::Result::ERROR_SURFACE_LOST_KHR,
        );
    }
    recover(&mut d);
    assert_eq!(
        d.surfaces[&0].account().is_some(),
        rebuilt,
        "a recovery under starvation rebuilt the window: {creation:?}"
    );
    if rebuilt {
        // The window is as starved for the generation that follows, which ends as the
        // first did. The host recovers again once the consumer lets go.
        starved_frame(&mut d, 3);
        boundary(&d, |b| b.starved = false);
        recover(&mut d);
    } else {
        // The surface stays attached and lost on a live generation, and its replacement
        // is a new attach once the consumer lets go.
        assert!(d.surface_lost(ID) && d.loss.is_none());
        let r = first(&mut d, 3, 1, SIZE, &[0]);
        assert!(
            matches!(faults(&r)[..], [reason] if reason.ends_with(lost)) && skipped(&r, 0),
            "{r:?}"
        );
        boundary(&d, |b| b.starved = false);
        d.detach_surface(ID).unwrap();
        window.attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
    }
    let r = first(&mut d, 4, 0, SIZE, &[0]);
    compare(&r, 4, 0, readable(&d, 0), SIZE);
    d.detach_surface(ID).unwrap();
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn recovery_of_a_still_starved_android_window_is_unread_on_a_phone() {
    recovers_starved(StarvedCreation::Made, true);
    recovers_starved(StarvedCreation::SurfaceLost, false);
}

/// The claim this test once made of the platform, that a recovery under starvation
/// rebuilds the window, fails where the creation is answered surface lost.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "a recovery under starvation rebuilt the window")]
fn seeded_recovery_under_starvation_that_must_rebuild_the_window() {
    recovers_starved(StarvedCreation::SurfaceLost, true);
}

/// The reason a refused call or a frame's fault gives for a turned surface.
fn names(reason: &str, turn: Turn) -> bool {
    reason.contains(&format!("unsupported surface transform {turn:?}:"))
        && reason.ends_with(NATURAL)
}

/// The frame's present was skipped with one fault that names the transform, and the
/// surface was asked for no image and given no chain.
fn refused_frame<M: Mode>(
    d: &GraphicsQueue<M>,
    replies: &[Reply],
    turn: Turn,
    before: (usize, usize),
) {
    assert!(
        matches!(faults(replies)[..], [reason] if names(reason, turn)) && skipped(replies, 0),
        "a frame on a turned surface names the transform: {replies:?}"
    );
    assert_eq!(
        counts(d),
        before,
        "a turned surface made a chain or acquired"
    );
    assert!(d.surfaces.contains_key(&0) && !d.surface_lost(ID));
}

/// The chains made and the acquires called so far.
fn counts<M: Mode>(d: &GraphicsQueue<M>) -> (usize, usize) {
    boundary(d, |b| {
        (
            b.made.len(),
            b.calls.iter().filter(|p| **p == Point::Acquire).count(),
        )
    })
}

fn turned(turn: Turn, hidden: bool) {
    let mut d = android();
    boundary(&d, |b| b.hides_turn = hidden);
    let window = Rc::new(ffi::Window::default());
    window.attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
    let r = first(&mut d, 1, 0, SIZE, &[0]);
    compare(&r, 1, 0, readable(&d, 0), SIZE);
    // The phone is turned. The present that meets it is suboptimal and is still shown.
    boundary(&d, |b| b.turn(turn, extent(SIZE)));
    let r = next(&mut d, 2, 0, &[0]);
    compare(&r, 2, 0, readable(&d, 0), SIZE);
    assert_eq!(received(&d, Point::Present, vk::Result::SUBOPTIMAL_KHR), 1);
    assert_eq!(received(&d, Point::Acquire, vk::Result::SUBOPTIMAL_KHR), 0);
    assert!(d.surfaces[&0].account().unwrap().rebuild);
    // The replacement after it is refused at each frame, by name.
    let before = counts(&d);
    for id in 3..5 {
        let r = next(&mut d, id, 0, &[0]);
        refused_frame(&d, &r, turn, before);
    }
    // A resize is refused by name and changes nothing. A host that follows its window is
    // taken at its word and waits, as after a resize that raced the surface.
    let refused = d.resize_surface(ID, RESIZED).unwrap_err();
    assert!(names(&refused, turn), "{refused}");
    assert_eq!(d.surfaces[&0].size, SIZE);
    let seen = boundary(&d, |b| b.current_extent.unwrap());
    let seen = Size {
        width: seen.width,
        height: seen.height,
    };
    let quarter = turn == Turn::ROTATE_90 || turn == Turn::ROTATE_270;
    assert_eq!(seen != SIZE, quarter, "the extent is the one the user sees");
    d.resize_window(ID, seen).unwrap();
    assert_eq!(d.surfaces[&0].size, seen);
    let r = first(&mut d, 5, 1, seen, &[0]);
    refused_frame(&d, &r, turn, before);
    // A window attached while the display is turned is refused by name: nothing is
    // attached, and its owner goes after the surface made for it.
    let other = Rc::new(ffi::Window::default());
    let dropped = Rc::new(Cell::new(None));
    let held = Held {
        trace: d.cx.trace.clone(),
        at: dropped.clone(),
    };
    let destroyed = d.cx.trace.borrow().destroyed;
    let refused = other
        .attach_with(&mut d, SurfaceId(1), seen, RGBA, held)
        .unwrap_err();
    assert!(names(&refused, turn), "{refused}");
    assert!(!d.surfaces.contains_key(&1) && !other.in_use());
    assert_eq!(dropped.get(), Some(destroyed + 1));
    // A recovery keeps the turned surface attached with no chain.
    d.lose_device();
    d.poll();
    recover(&mut d);
    assert!(d.surfaces[&0].account().is_none() && !d.surface_lost(ID));
    let before = counts(&d);
    let r = first(&mut d, 6, 1, seen, &[0]);
    refused_frame(&d, &r, turn, before);
    // Held the natural way again, the surface resumes at the next frame: after the host's
    // size where the turn had changed it.
    boundary(&d, |b| b.turn(Turn::IDENTITY, extent(SIZE)));
    if quarter {
        let r = next(&mut d, 7, 1, &[0]);
        assert!(faults(&r).is_empty() && skipped(&r, 0), "{r:?}");
        d.resize_window(ID, SIZE).unwrap();
    }
    let r = first(&mut d, 8, 0, SIZE, &[0]);
    compare(&r, 8, 0, readable(&d, 0), SIZE);
    assert_eq!(counts(&d).0, before.0 + 1);
    let r = next(&mut d, 9, 0, &[0]);
    compare(&r, 9, 0, readable(&d, 0), SIZE);
    assert_eq!(received(&d, Point::Present, vk::Result::SUBOPTIMAL_KHR), 0);
    d.detach_surface(ID).unwrap();
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn turned_android_window_is_refused_by_name_and_resumes_at_the_identity() {
    turned(Turn::HORIZONTAL_MIRROR, false);
}

/// The double hides the mirror transform from the capability query, as an executor that never
/// read the transform sees it: a chain is made at each suboptimal present and nothing is refused.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "a frame on a turned surface names the transform")]
fn seeded_turn_the_executor_cannot_see_is_not_refused() {
    turned(Turn::HORIZONTAL_MIRROR, true);
}

/// A device whose window is `profile`'s and reports `turn` as its current transform.
fn window_at(profile: Profile, turn: Turn) -> PacedVulkanDevice {
    let d = android();
    boundary(&d, |b| {
        b.profile = profile;
        b.turned = Some(turn);
    });
    d
}

/// Attaches a window, presents two frames that show the target's bytes, and returns the
/// one chain they took.
fn presents<M: Mode>(d: &mut GraphicsQueue<M>) -> Made {
    let window = Rc::new(ffi::Window::default());
    window
        .attach_with(d, ID, SIZE, RGBA, ())
        .expect("a chain for the surface");
    let r = first(d, 1, 0, SIZE, &[0]);
    compare(&r, 1, 0, readable(d, 0), SIZE);
    let r = next(d, 2, 0, &[0]);
    compare(&r, 2, 0, readable(d, 0), SIZE);
    let made = boundary(d, |b| b.made.clone());
    let [chain] = made[..] else {
        panic!("one chain for two frames: {made:?}")
    };
    chain
}

/// `INHERIT` declares no turn: the platform owns the orientation, so the chain is made
/// with it and presents, on a desktop window and on an Android one.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn a_surface_that_inherits_its_transform_is_attached_and_presents() {
    for profile in [Profile::Immediate, Profile::Android] {
        let mut d = window_at(profile, Turn::INHERIT);
        let chain = presents(&mut d);
        assert_eq!(chain.pre_transform, Turn::INHERIT, "{profile:?}");
        assert_eq!(received(&d, Point::Present, vk::Result::SUBOPTIMAL_KHR), 0);
        d.detach_surface(ID).unwrap();
        clean(d);
    }
}

/// Rotated surfaces (`90°/180°/270°`) declare `preTransform = currentTransform` and draw
/// the pre-rotation on both desktop and Android (`LLP 1187.001 B3/V5`, `LLP 1226.002 D1`).
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn a_turned_desktop_surface_that_supports_the_identity_presents() {
    for turn in [Turn::ROTATE_90, Turn::ROTATE_180, Turn::ROTATE_270] {
        let mut d = window_at(Profile::Immediate, turn);
        let chain = presents(&mut d);
        assert_eq!(chain.pre_transform, turn, "{turn:?}");
        assert_eq!(received(&d, Point::Present, vk::Result::SUBOPTIMAL_KHR), 0);
        d.detach_surface(ID).unwrap();
        clean(d);
    }
}

/// An attach the window's transform refuses by name, which attaches nothing and makes no
/// chain.
fn refused_attach(profile: Profile, turn: Turn, unadvertised: bool) {
    let mut d = window_at(profile, turn);
    boundary(&d, |b| b.unadvertised_turn = unadvertised);
    let window = Rc::new(ffi::Window::default());
    let refused = window
        .attach_with(&mut d, ID, SIZE, RGBA, ())
        .expect_err("a chain was made for a turn that nothing draws");
    assert!(names(&refused, turn), "{refused}");
    assert!(d.surfaces.is_empty() && !window.in_use());
    assert_eq!(boundary(&d, |b| b.made.len()), 0);
    clean(d);
}

/// Mirror transforms remain refused by name (`P13`, `LLP 1226.002 D1`), while pure rotations
/// (`ROTATE_90`, `ROTATE_180`, `ROTATE_270`) succeed with matching `preTransform`.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn an_android_window_attached_at_each_turn_is_refused_by_name() {
    for mirror in [
        Turn::HORIZONTAL_MIRROR,
        Turn::HORIZONTAL_MIRROR_ROTATE_90,
        Turn::HORIZONTAL_MIRROR_ROTATE_180,
        Turn::HORIZONTAL_MIRROR_ROTATE_270,
    ] {
        refused_attach(Profile::Android, mirror, false);
    }
}

/// A rotation omitted from `supported_transforms` is refused by name (`P13`).
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn a_turned_surface_that_supports_no_identity_is_refused_by_name() {
    refused_attach(Profile::Immediate, Turn::ROTATE_90, true);
}

/// An advertised rotation is NOT refused (`W1` seeded check for the unadvertised refusal above).
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "a chain was made for a turn that nothing draws")]
fn seeded_desktop_window_that_supports_the_identity_is_not_refused() {
    refused_attach(Profile::Immediate, Turn::ROTATE_90, false);
}

/// Where the executor selects a present mode it asks for that mode's capabilities and then
/// for the core ones. An Android window that enters a mirror transform once it has answered
/// `answered` capability queries is judged by the last query.
fn turned_between_queries(answered: usize) {
    let mut d = android();
    boundary(&d, |b| {
        b.mode_query = true;
        b.turns_after = Some((answered, Turn::HORIZONTAL_MIRROR));
    });
    let window = Rc::new(ffi::Window::default());
    let refused = window
        .attach_with(&mut d, ID, SIZE, RGBA, ())
        .expect_err("a chain was made for a window that had turned");
    assert!(names(&refused, Turn::HORIZONTAL_MIRROR), "{refused}");
    assert!(d.surfaces.is_empty() && !window.in_use());
    assert_eq!(boundary(&d, |b| b.made.len()), 0);
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn a_window_turned_between_two_capability_queries_is_judged_by_the_last() {
    turned_between_queries(1);
}

/// The double orders the two queries: a window that turns after it has answered both was
/// not seen turned by either, and its chain is made.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "a chain was made for a window that had turned")]
fn seeded_window_turned_after_both_capability_queries_is_not_refused() {
    turned_between_queries(2);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn visible_executor_hides_without_an_acquire_and_resumes() {
    use exact_gpu_device::{FrameExecutor, NoticeWake, Wait};
    let mut d = android();
    let mut executor = crate::VulkanFrameExecutor::with_source(
        crate::pacing::tests::Source::default(),
        Default::default(),
        false,
        Some(SurfacePlatform::Headless),
    );
    let window = Rc::new(ffi::Window::default());
    window.attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
    executor.updates(true).unwrap();
    executor.visible(&mut d, false).unwrap();
    let wake = NoticeWake::default();
    wake.bind();
    assert!(matches!(
        executor.wait(&wake, None, 100).unwrap(),
        Wait::Rest
    ));
    let before = received(&d, Point::Acquire, vk::Result::SUCCESS);
    let replies = first(&mut d, 1, 0, SIZE, &[0]);
    assert!(
        replies
            .iter()
            .any(|r| r.body
                == ReplyBody::Presentation(exact_gpu_device::Presentation::PresentSkipped))
    );
    assert_eq!(received(&d, Point::Acquire, vk::Result::SUCCESS), before);

    executor.visible(&mut d, true).unwrap();
    let replies = next(&mut d, 2, 0, &[0]);
    compare(&replies, 2, 0, readable(&d, 0), SIZE);
    assert_eq!(
        received(&d, Point::Acquire, vk::Result::SUCCESS),
        before + 1
    );
    assert!(readable(&d, 0));
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn a_hidden_offscreen_present_submits_no_commands() {
    check_hidden_offscreen_presents(&[ID], true);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn earlier_hidden_offscreen_targets_get_their_own_notices() {
    check_hidden_offscreen_presents(&[ID, SurfaceId(1)], false);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn a_hidden_offscreen_present_does_not_wait_for_a_full_queue() {
    use exact_gpu_device::FrameExecutor;
    let mut d: PacedVulkanDevice = open_as(true, false);
    let mut executor = crate::VulkanFrameExecutor::with_source(
        crate::pacing::tests::Source::default(),
        Default::default(),
        true,
        None,
    );
    executor.visible(&mut d, false).unwrap();
    check_offscreen_present_with_a_full_queue(d, true);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn a_visible_offscreen_present_does_not_wait_for_a_full_queue() {
    check_offscreen_present_with_a_full_queue(
        open_as::<crate::presentation_mode::Paced>(true, false),
        false,
    );
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn a_plain_offscreen_present_does_not_wait_for_a_full_queue() {
    check_offscreen_present_with_a_full_queue(open(true, false), false);
}

fn check_offscreen_present_with_a_full_queue<M: Mode>(mut d: GraphicsQueue<M>, hidden: bool) {
    use exact_gpu_device::Presentation;
    d.offscreen_target(ID, SIZE).unwrap();
    Rc::new(ffi::Window::default())
        .attach_with(&mut d, SurfaceId(1), SIZE, RGBA, ())
        .unwrap();
    d.cx.trace.borrow_mut().held = Some((0, 1));
    d.submit(SubmissionId(1), &setup_as(0, SIZE, 1, RGBA));
    for id in 2..=3 {
        d.submit(SubmissionId(id), &frame(draw(0, 1, id as u8)));
    }
    for id in 1..=3 {
        committed(&d.replies, id);
    }
    let _ = d.poll();
    assert_eq!(d.flight.len(), 3);
    let serial = d.serial;
    let acquisitions = received(&d, Point::Acquire, vk::Result::SUCCESS);
    let id = SubmissionId(4);
    d.submit(id, &frame(vec![target(ID.0, 0, 1)]));
    let mut expected = vec![
        ReplyBody::Committed,
        ReplyBody::Presentation(if hidden {
            Presentation::PresentSkipped
        } else {
            Presentation::NotReported
        }),
    ];
    if hidden {
        expected.push(ReplyBody::PresentSkipped { surface: ID });
    }
    let expected: Vec<_> = expected
        .into_iter()
        .map(|body| Reply {
            submission: id,
            generation: 1,
            body,
        })
        .collect();
    assert_eq!(
        d.poll(),
        expected,
        "offscreen present must classify with a full queue"
    );
    assert_eq!(
        received(&d, Point::Acquire, vk::Result::SUCCESS),
        acquisitions
    );
    assert_eq!(
        d.cx.trace.borrow().held,
        Some((0, 1)),
        "offscreen present must never wait"
    );
    assert_eq!((d.flight.len(), d.serial), (3, serial));
    d.cx.trace.borrow_mut().held = None;
    clean(d);
}

fn check_hidden_offscreen_presents(surfaces: &[SurfaceId], count_work: bool) {
    use exact_gpu_device::{FrameExecutor, Presentation};
    let mut d: PacedVulkanDevice =
        GraphicsQueue::open_for(Default::default(), true, true, None).unwrap();
    let mut executor = crate::VulkanFrameExecutor::with_source(
        crate::pacing::tests::Source::default(),
        Default::default(),
        true,
        None,
    );
    for &surface in surfaces {
        d.offscreen_target(surface, SIZE).unwrap();
    }
    let created = setup_as(0, SIZE, 1, RGBA);
    d.submit(SubmissionId(1), &created);
    committed(&output(&mut d), 1);
    executor.visible(&mut d, false).unwrap();
    let serial = d.serial;
    #[cfg(debug_assertions)]
    let counters = d.counters();
    let id = SubmissionId(2);
    let commands = surfaces
        .iter()
        .map(|surface| target(surface.0, 0, 1))
        .collect();
    d.submit(id, &frame(commands));
    let replies = output(&mut d);
    if count_work {
        assert_eq!(
            d.serial, serial,
            "hidden present must submit no Vulkan work"
        );
        #[cfg(debug_assertions)]
        assert_eq!(
            (d.counters().queue_submissions, d.counters().command_buffers),
            (counters.queue_submissions, counters.command_buffers)
        );
    }
    let mut expected = vec![
        ReplyBody::Committed,
        ReplyBody::Presentation(Presentation::PresentSkipped),
    ];
    expected.extend(
        surfaces
            .iter()
            .map(|&surface| ReplyBody::PresentSkipped { surface }),
    );
    assert!(
        replies
            .iter()
            .all(|r| r.submission == id && r.generation == 1)
    );
    assert_eq!(
        replies.into_iter().map(|r| r.body).collect::<Vec<_>>(),
        expected
    );
    executor.visible(&mut d, true).unwrap();
    let shown = next(&mut d, 3, 0, &[0]);
    committed(&shown, 3);
    assert_eq!(
        shown
            .iter()
            .filter_map(|r| r.body.presentation_outcome())
            .collect::<Vec<_>>(),
        [Presentation::NotReported]
    );
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn visible_executor_recovers_for_the_first_acquire_after_showing_during_loss() {
    use exact_gpu_device::FrameExecutor;
    let mut d = android();
    let window = Rc::new(ffi::Window::default());
    window.attach_with(&mut d, ID, SIZE, RGBA, ()).unwrap();
    let mut executor = crate::VulkanFrameExecutor::with_source(
        crate::pacing::tests::Source::default(),
        Default::default(),
        true,
        Some(SurfacePlatform::Headless),
    );
    executor.visible(&mut d, false).unwrap();
    d.lose_device();
    assert!(
        executor
            .visible(&mut d, true)
            .unwrap_err()
            .contains("recover")
    );
    let (profile, current_extent) = boundary(&d, |b| (b.profile, b.current_extent));
    let mut replacement = executor.recover(Some(d), 2).unwrap();
    assert!(replacement.surfaces.is_empty() && !window.in_use());
    replacement.cx.trace.borrow_mut().boundary = Some(Boundary {
        profile,
        current_extent,
        ..Default::default()
    });
    replacement.cx.trace.borrow_mut().read_surface = true;
    window
        .attach_with(&mut replacement, ID, SIZE, RGBA, ())
        .unwrap();
    let replies = first(&mut replacement, 1, 0, SIZE, &[0]);
    assert_eq!(
        received(&replacement, Point::Acquire, vk::Result::SUCCESS),
        1
    );
    compare(&replies, 1, 0, readable(&replacement, 0), SIZE);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn executor_recovery_publishes_completed_readback_and_present_fault() {
    check_recovery_publication(None);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn executor_recovery_refusal_keeps_readback_and_present_fault_for_retry() {
    check_recovery_publication(Some(ClosureRefusal::QueueIdle));
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn executor_recovery_retries_join_helper_spawn_without_losing_the_readback() {
    check_recovery_publication(Some(ClosureRefusal::JoinHelper));
}

enum ClosureRefusal {
    QueueIdle,
    JoinHelper,
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn recovery_publishes_idle_readback_even_when_a_present_fence_times_out() {
    use crate::{generation::Close, surface_boundary::Event};

    let mut device: PacedVulkanDevice = open_as(true, false);
    boundary(&device, |b| {
        b.profile = Profile::Fenced;
        b.stall = Some(1);
    });
    Rc::new(ffi::Window::default())
        .attach_with(&mut device, ID, SIZE, RGBA, ())
        .unwrap();
    let submission = SubmissionId(1);
    let mut work = setup_as(0, SIZE, 1, RGBA);
    work.commands.push(target(ID.0, 0, 1));
    device.submit(submission, &work);
    assert_eq!(device.flight.len(), 1);
    let handles = device.surfaces[&ID.0].handles();
    assert_eq!(
        device.close_generation(Instant::now() + present::BOUND, Close::Recover),
        Err(vk::Result::TIMEOUT)
    );
    assert_eq!(device.surfaces[&ID.0].handles(), handles);
    boundary(&device, |b| {
        let idle = b
            .events
            .iter()
            .position(|event| matches!(event, Event::QueueIdle(1)))
            .unwrap();
        let expired = b
            .events
            .iter()
            .position(|event| matches!(event, Event::FenceExpired))
            .unwrap();
        assert!(idle < expired);
        assert!(
            !b.events
                .iter()
                .any(|event| matches!(event, Event::Release(..) | Event::DestroySync(..)))
        );
    });
    let replies = device.poll();
    let pixels = [255, 128, 0, 255].repeat((SIZE.width * SIZE.height) as usize);
    let readbacks: Vec<_> = replies
        .iter()
        .filter(|reply| matches!(reply.body, ReplyBody::Readback { .. }))
        .cloned()
        .collect();
    assert_eq!(
        readbacks,
        [Reply {
            generation: 1,
            submission,
            body: ReplyBody::Readback {
                id: 1,
                width: SIZE.width,
                height: SIZE.height,
                format: RGBA,
                bytes: pixels
            },
        }],
        "queue idle must publish the readback before the present fence closes"
    );
    device.recover_device().unwrap();
    assert_eq!(device.generation(), 2);
    assert!(
        device.poll().is_empty(),
        "recovery must publish the readback once"
    );
    clean(device);
}

fn check_recovery_publication(refuse_first: Option<ClosureRefusal>) {
    use exact_gpu_device::FrameExecutor;
    let mut d = android();
    Rc::new(ffi::Window::default())
        .attach_with(&mut d, ID, SIZE, RGBA, ())
        .unwrap();
    arm(&d, Point::Present, 0, vk::Result::ERROR_OUT_OF_HOST_MEMORY);
    let mut work = setup_as(0, SIZE, 1, RGBA);
    work.commands.push(target(0, 0, 1));
    d.submit(SubmissionId(1), &work);
    assert_eq!(d.flight.len(), 1);
    assert_eq!(d.faults.len(), 1);
    let mut executor = crate::VulkanFrameExecutor::with_source(
        crate::pacing::tests::Source::default(),
        Default::default(),
        true,
        Some(SurfacePlatform::Headless),
    );
    let mut replacement = if let Some(refusal) = refuse_first {
        match refusal {
            ClosureRefusal::QueueIdle => {
                arm(&d, Point::Idle, 0, vk::Result::ERROR_OUT_OF_HOST_MEMORY)
            }
            ClosureRefusal::JoinHelper => {
                d.launch.kept.grow(1, || None, || Ok(()));
                d.launch.kept.refuse_join_spawn();
            }
        }
        let refusal = executor.recover(Some(d), 2).err().unwrap();
        assert!(refusal.contains("ERROR_OUT_OF_HOST_MEMORY"), "{refusal}");
        executor.recover(None, 2).unwrap()
    } else {
        executor.recover(Some(d), 2).unwrap()
    };
    let replies = replacement.poll();
    assert_eq!(
        replies
            .iter()
            .filter(|r| matches!(r.body, ReplyBody::Committed))
            .count(),
        1
    );
    assert!(
        replies
            .iter()
            .all(|r| r.generation == 1 && r.submission == SubmissionId(1))
    );
    let readbacks: Vec<_> = replies
        .iter()
        .filter_map(|reply| match &reply.body {
            ReplyBody::Readback {
                id: 1,
                width,
                height,
                format,
                bytes,
            } => Some((*width, *height, *format, bytes.as_slice())),
            _ => None,
        })
        .collect();
    let pixels = [255, 128, 0, 255].repeat((SIZE.width * SIZE.height) as usize);
    assert_eq!(
        readbacks,
        [(SIZE.width, SIZE.height, RGBA, pixels.as_slice())]
    );
    let present_faults: Vec<_> = replies
        .iter()
        .filter_map(|reply| match &reply.body {
            ReplyBody::Fault {
                command_index,
                reason,
            } => Some((*command_index, reason.as_str())),
            _ => None,
        })
        .collect();
    assert!(
        matches!(present_faults.as_slice(), [(Some(5), reason)] if reason.contains("ERROR_OUT_OF_HOST_MEMORY")),
        "{replies:?}"
    );
    assert!(replacement.poll().is_empty());
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn executor_releases_the_old_device_before_reopening_and_keeps_replies_on_failure() {
    use exact_gpu_device::FrameExecutor;

    let mut device = android();
    device.submit(SubmissionId(9), &setup_as(0, SIZE, 1, RGBA));
    let old = device.cx.trace.clone();
    arm(
        &device,
        Point::Reopen,
        0,
        vk::Result::ERROR_OUT_OF_DEVICE_MEMORY,
    );
    let mut executor = crate::VulkanFrameExecutor::with_source(
        crate::pacing::tests::Source::default(),
        Default::default(),
        true,
        Some(SurfacePlatform::Headless),
    );
    let error = executor.recover(Some(device), 2).err().unwrap();
    assert!(error.contains("ERROR_OUT_OF_DEVICE_MEMORY"), "{error}");
    assert_eq!(
        old.borrow()
            .boundary
            .as_ref()
            .unwrap()
            .reopened_after_destroy,
        Some(true),
        "replacement allocation still holds the old device"
    );
    let mut replacement = executor.recover(None, 2).unwrap();
    let replies = replacement.poll();
    assert!(
        matches!(
            replies.as_slice(),
            [
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::PassTime { .. } },
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::Committed },
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::Readback { id: 1, bytes, .. } },
            ] if bytes == &[255, 128, 0, 255].repeat((SIZE.width * SIZE.height) as usize)
        ),
        "{replies:?}"
    );
    assert_eq!(replacement.generation(), 2);
    assert!(replacement.poll().is_empty());
}

#[path = "surface_timing.rs"]
mod timing;

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn executor_recovery_stops_updates_before_the_window_owner_drops() {
    use exact_gpu_device::{FrameExecutor, NoticeWake, Wait};
    use std::num::NonZeroU32;

    struct OwnedWindow {
        source: crate::pacing::tests::Source,
        stopped_at: Rc<Cell<usize>>,
    }
    impl Drop for OwnedWindow {
        fn drop(&mut self) {
            self.stopped_at.set(self.source.ends());
        }
    }

    let mut device = android();
    let source = crate::pacing::tests::Source::default();
    let mut executor = crate::VulkanFrameExecutor::with_source(
        source.clone(),
        Default::default(),
        true,
        Some(SurfacePlatform::Headless),
    );
    let stopped_at = Rc::new(Cell::new(0));
    let window = Rc::new(ffi::Window::default());
    window
        .attach_with(
            &mut device,
            ID,
            SIZE,
            RGBA,
            OwnedWindow {
                source: source.clone(),
                stopped_at: stopped_at.clone(),
            },
        )
        .unwrap();
    executor
        .rate(&mut device, ID, NonZeroU32::new(30).unwrap())
        .unwrap();
    executor.updates(true).unwrap();
    let wake = NoticeWake::default();
    wake.bind();
    assert!(source.offer(0, 40_000_000, 8_333_334));
    assert!(matches!(
        executor.wait(&wake, None, 0).unwrap(),
        Wait::Update { .. }
    ));
    assert!(source.offer(1, 48_333_334, 8_333_334));
    assert!(matches!(executor.wait(&wake, None, 0).unwrap(), Wait::Rest));
    let old = source.sink();

    let replacement = executor.recover(Some(device), 2).unwrap();
    assert_eq!(replacement.generation(), 2);
    assert!(replacement.surfaces.is_empty());
    assert_eq!(stopped_at.get(), 1);
    assert!(old.requested().is_none());
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn executor_recovery_reports_native_loss_discovered_while_closing() {
    use exact_gpu_device::FrameExecutor;

    let mut device = android();
    device.submit(SubmissionId(9), &setup_as(0, SIZE, 1, RGBA));
    assert_eq!(device.flight.len(), 1);
    // The test driver is healthy, so establish native completion before
    // substituting the loss result at the recovery idle boundary.
    device.cx.queue_idle().unwrap();
    arm(&device, Point::Idle, 0, vk::Result::ERROR_DEVICE_LOST);
    let mut executor = crate::VulkanFrameExecutor::with_source(
        crate::pacing::tests::Source::default(),
        Default::default(),
        true,
        Some(SurfacePlatform::Headless),
    );
    let mut replacement = executor.recover(Some(device), 2).unwrap();
    let replies = replacement.poll();
    assert!(
        matches!(
            replies.as_slice(),
            [
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::PassTime { .. } },
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::Committed },
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::Fault { reason, .. } },
                Reply { generation: 1, submission: SubmissionId(0), body: ReplyBody::DeviceLost { generation: 1 } },
            ] if reason.contains("ERROR_DEVICE_LOST")
        ),
        "{replies:?}"
    );
    assert!(replacement.poll().is_empty());
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn executor_recovery_shares_one_deadline_for_source_and_queue() {
    use exact_gpu_device::FrameExecutor;
    use std::{sync::mpsc, thread, time::Duration};

    let mut device = android();
    device.submit(SubmissionId(9), &setup_as(0, SIZE, 1, RGBA));
    assert_eq!(device.flight.len(), 1);
    let source = crate::pacing::tests::Source::default();
    let delay = Duration::from_millis(650);
    source.delay_end(delay);
    let mut executor = crate::VulkanFrameExecutor::with_source(
        source.clone(),
        Default::default(),
        true,
        Some(SurfacePlatform::Headless),
    );
    executor.updates(true).unwrap();
    let (entered, queue) = mpsc::channel();
    let (release, paused) = mpsc::channel();
    boundary(&device, |b| b.idle_return = Some((entered, paused)));
    thread::scope(|scope| {
        let queue = scope.spawn(move || {
            queue.recv_timeout(Duration::from_secs(3)).unwrap();
            thread::sleep(delay);
            release.send(()).unwrap();
        });
        let result = executor.recover(Some(device), 2);
        queue.join().unwrap();
        let refusal = result
            .err()
            .expect("source and queue exceeded their shared deadline");
        assert!(refusal.contains("TIMEOUT"), "{refusal}");
    });
    let mut replacement = executor.recover(None, 2).unwrap();
    let replies = replacement.poll();
    assert!(
        matches!(
            replies.as_slice(),
            [
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::PassTime { .. } },
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::Committed },
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::Fault { reason, .. } },
                Reply { generation: 1, submission: SubmissionId(0), body: ReplyBody::DeviceLost { generation: 1 } },
                Reply { generation: 1, submission: SubmissionId(9), body: ReplyBody::Readback { id: 1, width, height, format: RGBA, bytes } },
            ] if reason.contains("TIMEOUT") && (*width, *height) == (SIZE.width, SIZE.height)
                && bytes == &[255, 128, 0, 255].repeat((SIZE.width * SIZE.height) as usize)
        ),
        "{replies:?}"
    );
    assert!(replacement.poll().is_empty());
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn final_drop_drains_the_queue_without_reading_back_pixels() {
    for recover in [false, true] {
        let mut device = android();
        device.submit(SubmissionId(9), &setup_as(0, SIZE, 1, RGBA));
        assert_eq!(device.flight.len(), 1);
        assert_eq!(device.flight[0].transfers.reads.len(), 1);
        let trace = device.cx.trace.clone();
        if recover {
            use exact_gpu_device::FrameExecutor;
            let mut executor = crate::VulkanFrameExecutor::with_source(
                crate::pacing::tests::Source::default(),
                Default::default(),
                true,
                Some(SurfacePlatform::Headless),
            );
            let _replacement = executor.recover(Some(device), 2).unwrap();
        } else {
            drop(device);
        }
        let trace = trace.borrow();
        let events = &trace.boundary.as_ref().unwrap().events;
        assert!(
            events
                .iter()
                .any(|e| matches!(e, surface_boundary::Event::QueueIdle(1)))
        );
        let bytes = u64::from(SIZE.width * SIZE.height * 4);
        assert_eq!(
            trace.readback_bytes,
            if recover { bytes } else { 0 },
            "discarded readback copied pixels"
        );
    }
}
