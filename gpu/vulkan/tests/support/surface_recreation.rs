//! A swapchain is destroyed under a release rule, and nothing else is kept.
use super::*;
use ffi::Point;
use present::Release;
use surface_boundary::Event;
use vk::Result as R;

fn released(d: &VulkanDevice, chain: vk::SwapchainKHR) -> bool {
    d.cx.trace
        .borrow()
        .boundary
        .as_ref()
        .unwrap()
        .events
        .iter()
        .any(|e| matches!(e, Event::Release(c, _) if *c == chain))
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_second_resize_closes_the_retired_chain() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
    let old = d.surfaces[&0].account().unwrap().chain;
    d.resize_surface(SurfaceId(0), SIZE).unwrap();
    assert!(!released(&d, old));
    d.resize_surface(SurfaceId(0), SIZE).unwrap();
    assert!(released(&d, old));
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_detach_frees_the_window_at_once() {
    let mut d = open(false, false);
    let window = Rc::new(ffi::Window::default());
    window.attach(&mut d, SurfaceId(0), SIZE).unwrap();
    let chain = d.surfaces[&0].account().unwrap().chain;
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
    committed(&output(&mut d), 1);
    // Another owner of the same native window is refused while the surface holds it.
    let refusal = window
        .alias()
        .attach(&mut d, SurfaceId(4), SIZE)
        .unwrap_err();
    assert!(
        refusal.ends_with("fix: detach any surface that holds this window, then retry the call"),
        "{refusal}"
    );
    d.detach_surface(SurfaceId(0)).unwrap();
    assert!(released(&d, chain) && !window.in_use());
    window.alias().attach(&mut d, SurfaceId(4), SIZE).unwrap();
    d.submit(SubmissionId(2), &frame(vec![present(4)]));
    committed(&output(&mut d), 2);
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_resizes_keep_the_current_chain_and_one_that_waits() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    let live = |d: &VulkanDevice| {
        let trace = d.cx.trace.borrow();
        let events = &trace.boundary.as_ref().unwrap().events;
        let created = events.iter().filter(|e| matches!(e, Event::NewChain(..)));
        let destroyed = events.iter().filter(|e| matches!(e, Event::Release(..)));
        created.count() - destroyed.count()
    };
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
    committed(&output(&mut d), 1);
    for round in 2..40 {
        d.resize_surface(SurfaceId(0), SIZE).unwrap();
        assert!(live(&d) <= 2, "round {round}: {} chains", live(&d));
        // Several resizes with no present between them leave nothing more.
        if round % 3 == 0 {
            d.resize_surface(SurfaceId(0), SIZE).unwrap();
            d.resize_surface(SurfaceId(0), SIZE).unwrap();
            assert!(live(&d) <= 2, "round {round}: {} chains", live(&d));
        }
        d.submit(SubmissionId(round), &frame(vec![present(0)]));
        committed(&output(&mut d), round);
    }
    arm(&d, Point::Present, 0, R::ERROR_OUT_OF_DATE_KHR);
    d.submit(SubmissionId(40), &frame(vec![present(0)]));
    output(&mut d);
    d.submit(SubmissionId(41), &frame(vec![present(0)]));
    committed(&output(&mut d), 41);
    assert!(live(&d) <= 2);
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_unqueued_present_leaves_nothing_pending() {
    for status in [R::ERROR_OUT_OF_HOST_MEMORY, R::ERROR_OUT_OF_DEVICE_MEMORY] {
        let mut d = open(false, false);
        attach(&mut d, 0);
        let chain = d.surfaces[&0].account().unwrap().chain;
        let mut f = setup(0, SIZE, 1);
        f.commands.push(present(0));
        arm(&d, Point::Present, 0, status);
        d.submit(SubmissionId(1), &f);
        let replies = output(&mut d);
        assert!(replies.iter().any(|r| matches!(&r.body,
            ReplyBody::Fault { reason, .. } if reason.ends_with("fix: present again"))));
        d.submit(SubmissionId(2), &frame(vec![present(0)]));
        committed(&output(&mut d), 2);
        assert_eq!(
            d.surfaces[&0].account().unwrap().chain != chain,
            surface_boundary::Profile::default() == surface_boundary::Profile::Suboptimal,
            "only the independent suboptimal acquisition retires this chain"
        );
        d.detach_surface(SurfaceId(0)).unwrap();
        assert!(released(&d, chain));
        let cx = d.cx.clone();
        clean(d);
        let t = cx.trace.borrow();
        let rules = t.boundary.as_ref().unwrap().release_account().unwrap();
        assert!(rules.contains(&(chain, Release::Closure)), "{rules:?}");
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_resize_marks_a_lost_surface() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    arm(&d, Point::Capabilities, 0, R::ERROR_SURFACE_LOST_KHR);
    assert!(d.resize_surface(SurfaceId(0), SIZE).is_err());
    assert!(d.surfaces[&0].account().unwrap().lost);
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
    let replies = output(&mut d);
    assert!(replies.iter().any(|r| matches!(
        r.body,
        ReplyBody::PresentSkipped {
            surface: SurfaceId(0)
        }
    )));
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    d.detach_surface(SurfaceId(0)).unwrap();
    clean(d);
}

fn picture_order(moved: bool) {
    let mut d = open(false, true);
    for s in 0..2 {
        attach(&mut d, s);
    }
    d.cx.trace.borrow_mut().read_surface = true;
    d.submit(SubmissionId(1), &setup(0, SIZE, 1));
    committed(&output(&mut d), 1);
    let read = |into| Command::ReadTexture {
        texture: Handle::new(0, 1),
        into,
    };
    let mut work = draw(0, 1, 12);
    if !moved {
        work.push(present(0));
    }
    work.push(read(1));
    work.extend(draw(0, 1, 240));
    if moved {
        work.push(present(0));
    }
    work.extend([present(1), read(2)]);
    d.submit(SubmissionId(2), &frame(work));
    let r = output(&mut d);
    committed(&r, 2);
    let bytes = |key| {
        r.iter()
            .find_map(|r| match &r.body {
                ReplyBody::Readback { id, bytes, .. } if *id == key => Some(bytes),
                _ => None,
            })
            .unwrap()
    };
    assert_ne!(bytes(1), bytes(2));
    for (s, key) in [(0, 1), (1, 2)] {
        assert!(
            d.surfaces[&s].account().unwrap().readable,
            "requires transfer-source headless images"
        );
        assert_eq!(
            bytes(u64::MAX - u64::from(s)),
            bytes(key),
            "present copied outside its command position"
        );
    }
    clean(d);
}

#[test]
#[ignore = "requires readable headless Vulkan images and synchronization validation"]
fn validated_present_reads_its_source_at_the_command() {
    picture_order(false);
}

#[test]
#[ignore = "requires readable headless Vulkan images and synchronization validation"]
#[should_panic(expected = "present copied outside its command position")]
fn validated_seeded_present_at_the_end_is_refused() {
    picture_order(true);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_render_completion_does_not_release_the_present_wait() {
    let mut d = open(false, true);
    attach(&mut d, 0);
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
    d.cx.wait(d.serial).unwrap();
    committed(&d.poll(), 1);
    let chain = d.surfaces[&0].account().unwrap().chain;
    {
        let mut t = d.cx.trace.borrow_mut();
        let b = t.boundary.as_mut().unwrap();
        b.check_releases().unwrap();
        b.events
            .push(Event::Release(chain, Some(Release::Evidence)));
        assert_eq!(
            b.check_releases().unwrap_err(),
            "released a swapchain under Evidence, which the native events do not allow"
        );
        b.events.pop();
    }
    clean(d);
}

fn publication(early: bool) {
    let mut d = open(false, false);
    attach(&mut d, 0);
    d.submit(SubmissionId(1), &setup(0, SIZE, 1));
    committed(&output(&mut d), 1);
    d.cx.trace.borrow_mut().held = Some((d.completed, u32::MAX));
    d.submit(
        SubmissionId(2),
        &frame(vec![Command::ReadTexture {
            texture: Handle::new(0, 1),
            into: 42,
        }]),
    );
    arm(&d, Point::Present, 0, R::ERROR_OUT_OF_HOST_MEMORY);
    d.submit(SubmissionId(3), &frame(vec![present(0)]));
    if early {
        d.publish_faults(u64::MAX);
    }
    let mut replies = d.poll();
    replies.extend(output(&mut d));
    let bytes = replies
        .iter()
        .position(|r| {
            r.submission == SubmissionId(2) && matches!(r.body, ReplyBody::Readback { id: 42, .. })
        })
        .unwrap();
    let fault = replies
        .iter()
        .position(|r| {
            r.submission == SubmissionId(3)
                && matches!(
                    r.body,
                    ReplyBody::Fault {
                        command_index: Some(0),
                        ..
                    }
                )
        })
        .unwrap();
    assert!(bytes < fault, "present fault overtook an older readback");
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_present_fault_follows_older_readbacks() {
    publication(false);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "present fault overtook an older readback")]
fn validated_seeded_early_publication_is_refused() {
    publication(true);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_present_call_order_and_final_image() {
    let mut d = open(false, false);
    for id in [8, 1] {
        attach(&mut d, id);
    }
    d.cx.trace.borrow_mut().read_surface = true;
    d.submit(SubmissionId(1), &setup(0, SIZE, 1));
    committed(&output(&mut d), 1);
    let mut commands = draw(0, 1, 11);
    commands.extend([present(8), present(1)]);
    commands.extend(draw(0, 1, 202));
    commands.extend([
        present(8),
        Command::ReadTexture {
            texture: Handle::new(0, 1),
            into: 1,
        },
    ]);
    d.submit(SubmissionId(2), &frame(commands));
    let r = output(&mut d);
    assert_eq!(
        r.iter()
            .filter(|r| matches!(r.body, ReplyBody::Readback {id,..} if id == u64::MAX-8))
            .count(),
        1,
        "one capture per native present"
    );
    compare(&r, 2, 8, true, SIZE);
    arm(&d, Point::Present, 0, R::ERROR_OUT_OF_HOST_MEMORY);
    d.submit(SubmissionId(3), &frame(vec![present(8), present(1)]));
    let r = output(&mut d);
    assert!(
        r.iter().any(|r| matches!(
            r.body,
            ReplyBody::PresentSkipped {
                surface: SurfaceId(8)
            }
        )),
        "present order differs from the frame"
    );
    assert!(r.iter().any(|r| matches!(
        r.body,
        ReplyBody::Fault {
            command_index: Some(0),
            ..
        }
    )));
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_growing_surface_lists_are_queried_again() {
    for point in [Point::Formats, Point::Modes, Point::Images] {
        let mut d = open(true, false);
        arm(&d, point, 1, R::INCOMPLETE);
        attach(&mut d, 0);
        let count =
            d.cx.trace
                .borrow()
                .boundary
                .as_ref()
                .unwrap()
                .calls
                .iter()
                .filter(|p| **p == point)
                .count();
        assert_eq!(
            count, 4,
            "an incomplete list requires a fresh count and fill"
        );
        let mut f = setup(0, SIZE, 1);
        f.commands.push(present(0));
        d.submit(SubmissionId(1), &f);
        committed(&output(&mut d), 1);
        clean(d);
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_failed_completion_names_the_record_being_inspected() {
    completion_inspection(trace::Seed::None);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
#[should_panic(expected = "missing fault for failed completion query")]
fn validated_seeded_advancing_past_the_failed_query_is_refused() {
    completion_inspection(trace::Seed::RetryFailedInspection);
}

fn completion_inspection(seed: trace::Seed) {
    let mut d = open(false, false);
    attach(&mut d, 0);
    d.submit(SubmissionId(1), &setup(0, SIZE, 1));
    committed(&output(&mut d), 1);
    d.cx.trace.borrow_mut().held = Some((d.completed, u32::MAX));
    for id in 2..=3 {
        d.submit(
            SubmissionId(id),
            &frame(vec![
                present(0),
                Command::ReadTexture {
                    texture: Handle::new(0, 1),
                    into: id,
                },
            ]),
        );
    }
    d.cx.queue_idle().unwrap();
    d.cx.trace.borrow_mut().held = None;
    d.cx.trace.borrow_mut().seed = seed;
    arm(&d, Point::Completed, 1, R::ERROR_OUT_OF_HOST_MEMORY);
    let replies = d.poll();
    assert!(d.loss.is_some());
    let earlier = replies
        .iter()
        .position(|r| {
            r.submission == SubmissionId(2) && matches!(r.body, ReplyBody::Readback { id: 2, .. })
        })
        .unwrap();
    let failed = replies
        .iter()
        .position(|r| r.submission == SubmissionId(3) && matches!(r.body, ReplyBody::Fault { .. }))
        .expect("missing fault for failed completion query");
    assert!(earlier < failed);
    assert_eq!(d.completed, 2);
    assert_eq!(d.flight.front().unwrap().id, SubmissionId(3));
    clean(d);
}

fn unprovable_present(status: R, recover: bool) {
    let mut d = open(false, false);
    attach(&mut d, 0);
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
    committed(&output(&mut d), 1);
    arm(&d, Point::Present, 0, status);
    d.submit(SubmissionId(2), &frame(vec![present(0)]));
    if recover {
        arm(&d, Point::Completed, 0, R::ERROR_OUT_OF_HOST_MEMORY);
        d.poll();
        assert!(d.loss.is_some());
    } else {
        output(&mut d);
    }
    let mut failures = vec![];
    for _ in 0..2 {
        let result = if recover {
            d.recover_device()
        } else {
            d.detach_surface(SurfaceId(0)).map(|_| ())
        };
        match result {
            Ok(()) => break,
            Err(reason) => failures.push(reason),
        }
    }
    assert!(
        failures.is_empty(),
        "{status:?}, generation {}, retries {failures:?}",
        d.generation()
    );
    assert_eq!(d.generation(), if recover { 2 } else { 1 });
    if !recover {
        attach(&mut d, 0);
    }
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_detach_after_out_of_date() {
    unprovable_present(R::ERROR_OUT_OF_DATE_KHR, false);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_detach_after_surface_loss() {
    unprovable_present(R::ERROR_SURFACE_LOST_KHR, false);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_logical_loss_after_invalidation() {
    unprovable_present(R::ERROR_OUT_OF_DATE_KHR, true);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_unconfirmed_old_queue_survives_recovery() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
    arm(&d, Point::Completed, 0, R::ERROR_OUT_OF_HOST_MEMORY);
    d.poll();
    let window = Rc::downgrade(&d.surfaces[&0].native);
    let device = Rc::downgrade(&d.cx);
    arm(&d, Point::Idle, 0, R::ERROR_OUT_OF_HOST_MEMORY);
    let error = d.recover_device().unwrap_err();
    assert!(error.ends_with("fix: retry recover_device"));
    assert!(d.loss.is_some() && d.generation() == 1 && device.upgrade().is_some());
    d.recover_device().unwrap();
    assert_eq!(d.generation(), 2);
    assert!(window.upgrade().is_some() && device.upgrade().is_none());
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_resize_requires_two_positive_dimensions() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    let chain = d.surfaces[&0].account().unwrap().chain;
    for (width, height) in [(0, 0), (1, 0), (0, 1)] {
        let before = d.cx.trace.borrow().boundary.as_ref().unwrap().calls.len();
        let error = d
            .resize_surface(SurfaceId(0), Size { width, height })
            .unwrap_err();
        assert!(error.contains("positive"), "{error}");
        assert_eq!(
            d.cx.trace.borrow().boundary.as_ref().unwrap().calls.len(),
            before
        );
        assert_eq!(d.surfaces[&0].account().unwrap().chain, chain);
    }
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_logical_loss_after_the_last_present() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    let window = Rc::downgrade(&d.surfaces[&0].native);
    let mut f = setup(0, SIZE, 1);
    f.commands.push(present(0));
    d.submit(SubmissionId(1), &f);
    arm(&d, Point::Completed, 0, R::ERROR_OUT_OF_HOST_MEMORY);
    d.poll();
    assert!(d.loss.is_some());
    let old = d.cx.diagnostic_log();
    d.recover_device().unwrap();
    // Recovery closed the lost generation, whatever image the window system still shows.
    assert!(d.generation() == 2 && window.upgrade().is_some());
    let mut f = setup(0, SIZE, 2);
    f.commands.push(Command::Present {
        target: PresentTarget::Surface {
            surface: SurfaceId(0),
            texture: Handle::new(0, 2),
        },
    });
    d.submit(SubmissionId(2), &f);
    committed(&output(&mut d), 2);
    assert!(old.lock().unwrap().is_empty());
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_invalidation_queries_the_extent_before_recreation() {
    for changed in [false, true] {
        let mut d = open(false, false);
        attach(&mut d, 0);
        arm(&d, Point::Acquire, 0, R::ERROR_OUT_OF_DATE_KHR);
        let mut work = setup(0, SIZE, 1);
        work.commands.push(present(0));
        d.submit(SubmissionId(1), &work);
        output(&mut d);
        let size = Size {
            width: 9,
            height: 6,
        };
        let start = {
            let mut t = d.cx.trace.borrow_mut();
            let b = t.boundary.as_mut().unwrap();
            b.current_extent = changed.then_some(vk::Extent2D {
                width: size.width,
                height: size.height,
            });
            b.calls.len()
        };
        for id in 2..=3 {
            d.submit(SubmissionId(id), &frame(vec![present(0)]));
            let r = output(&mut d);
            if changed {
                assert!(
                    r.iter()
                        .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
                );
            } else {
                committed(&r, id);
                break;
            }
        }
        {
            let t = d.cx.trace.borrow();
            let calls = &t.boundary.as_ref().unwrap().calls[start..];
            assert_eq!(
                calls.iter().filter(|p| **p == Point::Capabilities).count(),
                if changed { 2 } else { 1 }
            );
            assert_eq!(
                calls.iter().filter(|p| **p == Point::CreateChain).count(),
                usize::from(!changed)
            );
        }
        if changed {
            d.resize_surface(SurfaceId(0), size).unwrap();
            let mut f = setup(1, size, 1);
            f.commands.push(Command::Present {
                target: PresentTarget::Surface {
                    surface: SurfaceId(0),
                    texture: Handle::new(1, 1),
                },
            });
            d.submit(SubmissionId(4), &f);
            committed(&output(&mut d), 4);
        }
        clean(d);
    }
}
