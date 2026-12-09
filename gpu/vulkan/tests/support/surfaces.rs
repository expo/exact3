//! D2 lifetime and submission checks over actual swapchain images.
use super::*;

#[test]
#[ignore = "requires a Vulkan driver"]
fn final_drop_spends_only_one_deadline_on_a_worker_in_thread_local_destruction() {
    pacing::tests::workers::final_drop_spends_only_one_deadline_on_a_worker_in_thread_local_destruction();
}

fn frame(commands: Vec<Command>) -> Frame {
    Frame {
        commands,
        bytes: vec![],
    }
}

#[test]
#[ignore = "requires a Vulkan driver"]
fn destroyed_texture_retires_while_its_view_is_live() {
    retirement(trace::Seed::None);
}

#[test]
#[ignore = "requires a Vulkan driver"]
#[should_panic(expected = "a view kept a destroyed texture")]
fn seeded_view_owning_its_destroyed_texture_is_refused() {
    retirement(trace::Seed::RetainTexture);
}

fn retirement(seed: trace::Seed) {
    let mut d = VulkanDevice::new(Capabilities::default()).unwrap();
    d.cx.trace.borrow_mut().seed = seed;
    d.submit(SubmissionId(1), &tests::clear([1., 0., 0., 1.]));
    let Object::Texture(texture) = &d.objects[&(Kind::Texture as u32, 0)] else {
        unreachable!()
    };
    let texture = Rc::downgrade(texture);
    d.submit(
        SubmissionId(2),
        &frame(vec![Command::Destroy(Kind::Texture, Handle::new(0, 1))]),
    );
    d.cx.idle().unwrap();
    let replies = d.poll();
    assert!(
        replies
            .iter()
            .all(|r| !matches!(r.body, ReplyBody::Refused(_))),
        "{replies:?}"
    );
    assert!(
        texture.upgrade().is_none(),
        "a view kept a destroyed texture allocated past completion"
    );
}

const SIZE: Size = Size {
    width: 3,
    height: 2,
};

fn present(surface: u32) -> Command {
    Command::Present {
        target: PresentTarget::Surface {
            surface: SurfaceId(surface),
            texture: Handle::new(0, 1),
        },
    }
}

fn open(timeline: bool, strict: bool) -> VulkanDevice {
    open_as(timeline, strict)
}

fn open_as<M: Mode>(timeline: bool, strict: bool) -> GraphicsQueue<M> {
    let d = GraphicsQueue::<M>::open_for(
        Capabilities::default(),
        true,
        timeline,
        Some(SurfacePlatform::Headless),
    )
    .unwrap();
    d.cx.trace.borrow_mut().boundary = Some(surface_boundary::Boundary {
        strict,
        ..Default::default()
    });
    d
}

/// The format of the windows and targets of a test that names none.
fn window_format() -> Format {
    surface_boundary::Profile::default().format()
}

fn attach<M: Mode>(d: &mut GraphicsQueue<M>, id: u32) {
    d.attach_headless_surface(SurfaceId(id), SIZE, window_format())
        .unwrap();
}

fn setup(index: u32, size: Size, generation: u32) -> Frame {
    setup_as(index, size, generation, window_format())
}

fn setup_as(index: u32, size: Size, generation: u32, format: Format) -> Frame {
    let mut f = tests::clear([1., 0.5, 0., 1.]);
    let Command::CreateTexture(h, desc) = &mut f.commands[0] else {
        unreachable!()
    };
    *h = Handle::new(index, generation);
    desc.format = format;
    desc.size = size;
    f.commands[1] = Command::CreateTextureView(
        Handle::new(index, generation),
        Handle::new(index, generation),
    );
    let Command::BeginRenderPass(p) = &mut f.commands[2] else {
        unreachable!()
    };
    p.colors[0].view = Handle::new(index, generation);
    f.commands[4] = Command::ReadTexture {
        texture: Handle::new(index, generation),
        into: 1,
    };
    f
}

fn draw(index: u32, generation: u32, value: u8) -> Vec<Command> {
    vec![
        Command::BeginRenderPass(PassDesc {
            colors: vec![ColorAttachment {
                view: Handle::new(index, generation),
                resolve: None,
                load: ColorLoad::Clear([value as f32 / 255., 0.25, 0.75, 1.].map(Scalar::new)),
                store: Store::Store,
            }],
            depth: None,
            reads: vec![],
            pass: 0,
        }),
        Command::EndRenderPass,
    ]
}

fn output<M: Mode>(d: &mut GraphicsQueue<M>) -> Vec<Reply> {
    d.cx.idle().unwrap();
    d.cx.trace.borrow_mut().held = None;
    d.poll()
}

fn committed(r: &[Reply], id: u64) {
    assert_eq!(
        r.iter()
            .filter(|r| r.submission.0 == id && matches!(r.body, ReplyBody::Committed))
            .count(),
        1,
        "{r:?}"
    );
    assert!(
        !r.iter().any(|r| r.submission.0 == id
            && matches!(
                r.body,
                ReplyBody::Refused(_) | ReplyBody::Fault { .. } | ReplyBody::PresentSkipped { .. }
            )),
        "{r:?}"
    );
}

fn compare(r: &[Reply], id: u64, surface: u32, readable: bool, size: Size) {
    committed(r, id);
    let bytes = |key| {
        r.iter().find_map(|r| match &r.body {
            ReplyBody::Readback { id: k, bytes, .. } if r.submission.0 == id && *k == key => {
                Some(bytes)
            }
            _ => None,
        })
    };
    let expected = bytes(1).expect("offscreen readback");
    assert_eq!(
        expected.len(),
        size.width as usize * size.height as usize * 4
    );
    assert!(expected.iter().any(|b| *b != 0));
    if readable {
        assert_eq!(
            bytes(u64::MAX - u64::from(surface)),
            Some(expected),
            "swapchain bytes"
        );
    }
}

fn account<M: Mode>(d: &GraphicsQueue<M>) {
    d.cx.trace
        .borrow()
        .boundary
        .as_ref()
        .unwrap()
        .check(d)
        .unwrap();
}

fn clean<M: Mode>(d: GraphicsQueue<M>) {
    let cx = d.cx.clone();
    let log = cx.diagnostic_log();
    drop(d);
    if let Some(b) = &cx.trace.borrow().boundary {
        b.check_releases().unwrap();
    }
    drop(cx);
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
}

#[test]
#[ignore = "requires a real headless surface and synchronization validation"]
fn validated_surface_frames() {
    for timeline in [true, false] {
        let mut d = open(timeline, true);
        attach(&mut d, 0);
        real_frames(&mut d, SIZE);
        d.detach_surface(SurfaceId(0)).unwrap();
        clean(d);
    }
}

/// A desktop may advertise BGRA only. Render the game's RGBA texture,
/// present it to a real BGRA chain, and read both sides of the conversion.
#[test]
#[ignore = "requires a real headless surface and synchronization validation"]
fn validated_rgba_game_on_a_bgra_window() {
    let mut d = open(true, true);
    d.cx.trace.borrow_mut().boundary.as_mut().unwrap().bgra_only = true;
    let native = d.cx.headless().unwrap();
    // The strict attach refuses RGBA on this surface. The desktop path must
    // actually select its advertised BGRA chain before the host announces it.
    assert!(
        d.attach(SurfaceId(0), SIZE, Format::Rgba8Unorm, native.clone())
            .is_err()
    );
    assert!(
        d.attach_created(
            SurfaceId(0),
            SIZE,
            Format::Rgba8Unorm,
            Ok(native),
            present::Attachment::Window
        )
        .unwrap()
    );
    let mut f = setup(0, SIZE, 1);
    let Command::CreateTexture(_, desc) = &mut f.commands[0] else {
        unreachable!()
    };
    desc.format = Format::Rgba8Unorm;
    f.commands.push(present(0));
    d.read_surface(SurfaceId(0), 2).unwrap();
    d.submit(SubmissionId(1), &f);
    let replies = output(&mut d);
    committed(&replies, 1);
    for (id, format, pixel) in [
        (1, Format::Rgba8Unorm, [255, 128, 0, 255]),
        (2, Format::Bgra8Unorm, [0, 128, 255, 255]),
    ] {
        let read = replies
            .iter()
            .find_map(|r| match &r.body {
                ReplyBody::Readback {
                    id: key,
                    width,
                    height,
                    format,
                    bytes,
                } if id == *key => Some((
                    Size {
                        width: *width,
                        height: *height,
                    },
                    format,
                    bytes,
                )),
                _ => None,
            })
            .expect("requested readback");
        assert_eq!((read.0, *read.1), (SIZE, format));
        assert_eq!(read.2, &pixel.repeat((SIZE.width * SIZE.height) as usize));
    }
    d.detach_surface(SurfaceId(0)).unwrap();
    clean(d);
}

#[test]
#[ignore = "requires a real headless surface and synchronization validation"]
fn validated_window_resize_skips_until_its_native_extent_matches() {
    let mut d = open(true, true);
    attach(&mut d, 0);
    let extent = |size: Size| vk::Extent2D {
        width: size.width,
        height: size.height,
    };
    d.surfaces[&0].native.extent.set(Some(extent(SIZE)));
    let size = Size {
        width: SIZE.width + 1,
        height: SIZE.height,
    };
    let id = SurfaceId(0);
    assert!(d.resize_surface(id, size).is_err());
    d.resize_window(id, size).unwrap();
    let mut first = setup(0, size, 1);
    first.commands.push(present(0));
    d.submit(SubmissionId(1), &first);
    let replies = output(&mut d);
    assert!(
        replies
            .iter()
            .any(|r| r.body == ReplyBody::PresentSkipped { surface: id })
    );
    assert!(
        replies
            .iter()
            .all(|r| !matches!(r.body, ReplyBody::Refused(_) | ReplyBody::Fault { .. }))
    );
    d.surfaces[&0].native.extent.set(Some(extent(size)));
    d.submit(SubmissionId(2), &frame(vec![present(0)]));
    committed(&output(&mut d), 2);
    d.detach_surface(id).unwrap();
    clean(d);
}

fn real_frames<M: Mode>(d: &mut GraphicsQueue<M>, size: Size) {
    let s = &d.surfaces[&0];
    let format = s.format;
    let config = s
        .native
        .configuration(&d.cx, s.size, s.format, false)
        .unwrap();
    let s = s.account().unwrap();
    eprintln!(
        "Vulkan adapter {:?}, {:?}",
        d.cx.properties.device_name_as_c_str().unwrap(),
        d.cx.properties.device_type
    );
    eprintln!(
        "modes {:?}, image limits {:?}, images {}, transfer source {}, completion {:?}",
        config.modes,
        config.limits,
        s.finished.len(),
        s.readable,
        d.profile().completion
    );
    d.cx.trace.borrow_mut().read_surface = true;
    d.submit(SubmissionId(1), &setup_as(0, size, 1, format));
    committed(&output(d), 1);
    for group in 0..4 {
        d.cx.trace.borrow_mut().held = Some((d.completed, u32::MAX));
        for n in 0..3 {
            let id = 2 + group * 3 + n;
            let mut work = draw(0, 1, 9 * id as u8);
            work.extend([
                present(0),
                Command::ReadTexture {
                    texture: Handle::new(0, 1),
                    into: 1,
                },
            ]);
            d.submit(SubmissionId(id), &frame(work));
            account(d);
        }
        assert_eq!(d.flight.len(), 3);
        let r = output(d);
        for n in 0..3 {
            compare(&r, 2 + group * 3 + n, 0, s.readable, size);
        }
    }
    {
        let t = d.cx.trace.borrow();
        let b = t.boundary.as_ref().unwrap();
        let native = b
            .events
            .iter()
            .filter(|e| matches!(e, surface_boundary::Event::Present(..)))
            .count();
        assert_eq!((native, b.fired.len()), (12, 0));
        eprintln!(
            "{native} native presents, {} compared bytes per frame, {} native suboptimal, {} native out of date",
            if s.readable {
                size.width * size.height * 4
            } else {
                0
            },
            b.native_suboptimal,
            b.native_out_of_date
        );
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "real-path reading refused a boundary double")]
fn seeded_real_path_refuses_the_double() {
    let mut d = open(true, true);
    attach(&mut d, 0);
    arm(&d, ffi::Point::Acquire, 0, vk::Result::TIMEOUT);
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
}

fn arm<M: Mode>(d: &GraphicsQueue<M>, point: ffi::Point, nth: usize, result: vk::Result) {
    d.cx.trace.borrow_mut().boundary.as_mut().unwrap().armed = Some((point, nth, result));
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn skipped_native_present_preserves_a_trailing_readback() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    d.submit(SubmissionId(1), &setup(0, SIZE, 1));
    let initial = output(&mut d);
    committed(&initial, 1);
    let readback = initial
        .into_iter()
        .find_map(|r| matches!(r.body, ReplyBody::Readback { id: 1, .. }).then_some(r.body))
        .expect("initial readback");

    arm(&d, ffi::Point::Acquire, 0, vk::Result::NOT_READY);
    let commands = vec![
        present(0),
        Command::ReadTexture {
            texture: Handle::new(0, 1),
            into: 1,
        },
    ];
    d.submit(SubmissionId(2), &frame(commands));
    let replies = output(&mut d);
    assert!(replies.iter().all(|r| r.submission == SubmissionId(2)));
    assert_eq!(
        replies.into_iter().map(|r| r.body).collect::<Vec<_>>(),
        [
            ReplyBody::Committed,
            ReplyBody::Presentation(exact_gpu_device::Presentation::PresentSkipped),
            ReplyBody::PresentSkipped {
                surface: SurfaceId(0)
            },
            readback,
        ]
    );
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_surface_statuses_and_resize() {
    use ffi::Point::{Acquire, Present};
    use vk::Result as R;
    for (at, status, skip, rebuild, fault) in [
        (Acquire, R::TIMEOUT, true, false, false),
        (Acquire, R::NOT_READY, true, false, false),
        (Acquire, R::ERROR_OUT_OF_HOST_MEMORY, true, false, true),
        (Acquire, R::ERROR_OUT_OF_DATE_KHR, true, true, false),
        (Present, R::ERROR_OUT_OF_DATE_KHR, true, true, false),
        (Acquire, R::SUBOPTIMAL_KHR, false, true, false),
        (Present, R::SUBOPTIMAL_KHR, false, true, false),
        (Present, R::ERROR_OUT_OF_HOST_MEMORY, true, false, true),
        (Acquire, R::ERROR_SURFACE_LOST_KHR, true, false, true),
        (Present, R::ERROR_SURFACE_LOST_KHR, true, false, true),
    ] {
        let mut d = open(true, false);
        attach(&mut d, 0);
        d.submit(SubmissionId(1), &setup(0, SIZE, 1));
        committed(&output(&mut d), 1);
        d.cx.trace.borrow_mut().read_surface = true;
        arm(&d, at, 0, status);
        let mut commands = draw(0, 1, 83);
        commands.extend([
            present(0),
            present(0),
            Command::ReadTexture {
                texture: Handle::new(0, 1),
                into: 1,
            },
        ]);
        d.submit(SubmissionId(2), &frame(commands));
        let r = output(&mut d);
        if status == R::TIMEOUT {
            assert!(d.loss.is_some());
            assert!(
                r.iter().any(
                    |r| matches!(&r.body, ReplyBody::Refused(e) if e.reason.contains("recover"))
                )
            );
            d.recover_device().unwrap();
            assert!(d.surfaces[&0].account().is_some());
            clean(d);
            continue;
        }
        let stat = d.surfaces[&0].account().unwrap();
        assert_eq!(
            (stat.rebuild, stat.lost),
            (
                rebuild
                    || at == Present
                        && status != R::ERROR_SURFACE_LOST_KHR
                        && surface_boundary::Profile::default()
                            == surface_boundary::Profile::Suboptimal,
                status == R::ERROR_SURFACE_LOST_KHR
            ),
            "{at:?} {status:?}"
        );
        assert_eq!(
            r.iter()
                .filter(|r| matches!(
                    r.body,
                    ReplyBody::PresentSkipped {
                        surface: SurfaceId(0)
                    }
                ))
                .count(),
            skip as usize
        );
        assert_eq!(
            r.iter()
                .filter(|r| matches!(r.body, ReplyBody::Fault { .. }))
                .count(),
            fault as usize
        );
        assert_eq!(
            r.iter()
                .filter(|r| matches!(r.body, ReplyBody::Committed))
                .count(),
            1
        );
        assert!(
            r.iter()
                .any(|r| matches!(r.body, ReplyBody::Readback { id: 1, .. }))
        );
        let copied = at == Present || !skip;
        assert_eq!(
            r.iter()
                .filter(|r| matches!(r.body, ReplyBody::Readback { id: u64::MAX, .. }))
                .count(),
            usize::from(copied)
        );
        {
            let t = d.cx.trace.borrow();
            let b = t.boundary.as_ref().unwrap();
            assert_eq!(
                b.calls.iter().filter(|p| **p == Acquire).count(),
                1,
                "one acquisition per surface"
            );
            assert_eq!(b.fired.len(), 1);
            b.check(&d).unwrap();
        }
        if stat.lost {
            d.submit(SubmissionId(3), &frame(vec![present(0)]));
            let r = output(&mut d);
            assert!(
                r.iter()
                    .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
            );
            d.detach_surface(SurfaceId(0)).unwrap();
            attach(&mut d, 0);
        }
        d.submit(SubmissionId(4), &frame(vec![present(0)]));
        committed(&output(&mut d), 4);
        if rebuild && !stat.lost {
            assert_ne!(d.surfaces[&0].account().unwrap().chain, stat.chain);
        }
        let size = Size {
            width: 17,
            height: 13,
        };
        d.resize_surface(SurfaceId(0), size).unwrap();
        let calls = d.cx.trace.borrow().boundary.as_ref().unwrap().calls.len();
        d.submit(SubmissionId(5), &frame(vec![present(0)]));
        assert!(matches!(
            &d.poll()[..],
            [Reply {
                body: ReplyBody::Refused(_),
                ..
            }]
        ));
        assert_eq!(
            d.cx.trace.borrow().boundary.as_ref().unwrap().calls.len(),
            calls
        );
        let mut f = setup(1, size, 1);
        f.commands.push(Command::Present {
            target: PresentTarget::Surface {
                surface: SurfaceId(0),
                texture: Handle::new(1, 1),
            },
        });
        d.submit(SubmissionId(6), &f);
        compare(&output(&mut d), 6, 0, stat.readable, size);
        clean(d);
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_surface_barrier_traces() {
    barrier_traces(trace::Seed::None);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "unexpected swapchain transitions")]
fn validated_seeded_surface_barrier_traces() {
    barrier_traces(trace::Seed::MissingPresentTransition);
}

fn barrier_traces(seed: trace::Seed) {
    use hazards::{Access, Layout as L, Scope, Stage, TRANSFER_READ as R, TRANSFER_WRITE as W};
    let mut d = open(true, true);
    attach(&mut d, 0);
    d.submit(SubmissionId(1), &setup(0, SIZE, 1));
    committed(&output(&mut d), 1);
    d.cx.trace.borrow_mut().seed = seed;
    let mut used = std::collections::BTreeSet::new();
    let legacy = d.profile().barriers == Path::Legacy;
    let exit = Scope(Stage::BOTTOM_OF_PIPE, Access::NONE);
    for id in 2..10 {
        let read = id % 2 == 0 && d.surfaces[&0].account().unwrap().readable;
        d.cx.trace.borrow_mut().read_surface = read;
        d.cx.trace.borrow_mut().images.clear();
        d.submit(SubmissionId(id), &frame(vec![present(0)]));
        committed(&output(&mut d), id);
        let trace = d.cx.trace.borrow();
        let index = trace
            .boundary
            .as_ref()
            .unwrap()
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                surface_boundary::Event::Present(_, i, _, _) => Some(*i),
                _ => None,
            })
            .unwrap();
        let old = if used.insert(index) {
            L::UNDEFINED
        } else {
            L::PRESENT_SRC_KHR
        };
        let transfer = Scope(Stage::ALL_TRANSFER, Access::NONE);
        let mut expected = vec![(old, L::TRANSFER_DST_OPTIMAL, transfer, W)];
        if read {
            expected.push((L::TRANSFER_DST_OPTIMAL, L::TRANSFER_SRC_OPTIMAL, W, R));
            expected.push((L::TRANSFER_SRC_OPTIMAL, L::PRESENT_SRC_KHR, transfer, exit));
        } else {
            expected.push((L::TRANSFER_DST_OPTIMAL, L::PRESENT_SRC_KHR, W, exit));
        }
        assert_eq!(
            trace.images, expected,
            "unexpected swapchain transitions for image {index}, legacy {legacy}"
        );
    }
    assert!(used.len() < 8, "the trace must exercise reacquisition");
    clean(d);
}

#[path = "surface_lifetimes.rs"]
mod lifetimes;

#[path = "surface_failures.rs"]
mod failures;

#[cfg(all(feature = "xlib-test", target_os = "linux"))]
#[test]
#[ignore = "requires a real X display and synchronization validation"]
fn validated_xlib_window_and_resize() {
    xlib_window(false);
}

#[cfg(all(feature = "xlib-test", target_os = "linux"))]
#[test]
#[ignore = "requires a live X display, swapchain maintenance and synchronization validation"]
fn validated_xlib_present_fences_and_resize() {
    xlib_window(true);
}

#[cfg(all(feature = "xlib-test", target_os = "linux"))]
fn xlib_window(require_present_fences: bool) {
    let size = Size {
        width: 320,
        height: 240,
    };
    let window = ffi::xlib::Window::open(size);
    let mut d =
        VulkanDevice::with_surfaces(Capabilities::default(), true, SurfacePlatform::Xlib).unwrap();
    d.cx.trace.borrow_mut().boundary = Some(surface_boundary::Boundary {
        strict: true,
        ..Default::default()
    });
    if require_present_fences {
        assert!(
            d.cx.present_fences(),
            "display qualification requires VK_EXT_swapchain_maintenance1"
        );
    }
    window.attach(&mut d, size);
    real_frames(&mut d, size);
    let size = Size {
        width: 400,
        height: 300,
    };
    window.resize(size);
    d.resize_surface(SurfaceId(0), size).unwrap();
    drop(window);
    let s = d.surfaces[&0].account().unwrap();
    let mut f = setup(1, size, 1);
    f.commands.push(Command::Present {
        target: PresentTarget::Surface {
            surface: SurfaceId(0),
            texture: Handle::new(1, 1),
        },
    });
    d.submit(SubmissionId(20), &f);
    compare(&output(&mut d), 20, 0, s.readable, size);
    d.detach_surface(SurfaceId(0)).unwrap();
    let cx = d.cx.clone();
    let log = cx.diagnostic_log();
    clean(d);
    if require_present_fences {
        use surface_boundary::Event;
        let trace = cx.trace.borrow();
        let events = &trace.boundary.as_ref().unwrap().events;
        assert!(
            events.iter().enumerate().any(|(i, e)| matches!(e,
            Event::PresentFence(_, _, f, true) if events[i + 1..].iter().any(|s| matches!(s,
                Event::FenceSignalled(g) if g == f)))),
            "no presented image had a confirmed present fence"
        );
    }
    drop(cx);
    assert!(log.lock().unwrap().is_empty());
}

#[path = "surface_recreation.rs"]
mod recreation;

#[path = "surface_fences.rs"]
mod fences;

#[path = "surface_android.rs"]
mod android;

#[path = "surface_rotation.rs"]
mod rotation;

#[path = "presentation_model.rs"]
mod presentation_model;
#[path = "presentation_walk.rs"]
mod walk;
