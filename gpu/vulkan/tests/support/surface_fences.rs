//! What each result of a present leaves pending, and what a refused call tells the host.
use super::*;
use ffi::Point;
use present::Release;
use surface_boundary::{Boundary, Event, Profile};
use vk::Result as R;

/// A device whose window system gives each queued present a fence.
fn fenced() -> VulkanDevice {
    let d = open(false, false);
    d.cx.trace.borrow_mut().boundary = Some(Boundary {
        profile: Profile::Fenced,
        ..Default::default()
    });
    d
}

fn boundary<T>(d: &VulkanDevice, read: impl FnOnce(&mut Boundary) -> T) -> T {
    read(d.cx.trace.borrow_mut().boundary.as_mut().unwrap())
}

/// One frame that presents surface 0, and its replies.
fn show(d: &mut VulkanDevice, id: u64) -> Vec<Reply> {
    let mut f = frame(vec![]);
    if id == 1 {
        f = setup(0, SIZE, d.generation());
    }
    f.commands.push(present(0));
    d.submit(SubmissionId(id), &f);
    output(d)
}

fn fault(replies: &[Reply]) -> Option<String> {
    replies.iter().find_map(|r| match &r.body {
        ReplyBody::Fault { reason, .. } => Some(reason.clone()),
        _ => None,
    })
}

fn released(d: &VulkanDevice, chain: vk::SwapchainKHR) -> bool {
    boundary(d, |b| {
        b.events
            .iter()
            .any(|e| matches!(e, Event::Release(c, _) if *c == chain))
    })
}

/// The chain goes on the evidence of its fences, with nothing the double refuses.
fn evident(d: VulkanDevice, chain: vk::SwapchainKHR) {
    let cx = d.cx.clone();
    clean(d);
    let trace = cx.trace.borrow();
    let b = trace.boundary.as_ref().unwrap();
    assert_eq!(b.violations, Vec::<String>::new());
    let rules = b.release_account().unwrap();
    assert!(rules.contains(&(chain, Release::Closure)), "{rules:?}");
}

/// A present that returns out of date, surface lost, full-screen exclusive mode lost or a
/// full present-timing queue still queues its semaphore wait and its fence. Closure collects
/// the signal before destroying either.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_queued_present_keeps_its_fence_until_it_signals() {
    for status in [
        R::ERROR_OUT_OF_DATE_KHR,
        R::ERROR_SURFACE_LOST_KHR,
        R::ERROR_FULL_SCREEN_EXCLUSIVE_MODE_LOST_EXT,
        surface_boundary::TIMING_QUEUE_FULL,
    ] {
        let mut d = fenced();
        attach(&mut d, 0);
        let chain = d.surfaces[&0].account().unwrap().chain;
        committed(&show(&mut d, 1), 1);
        arm(&d, Point::Present, 0, status);
        let rejected = fault(&show(&mut d, 2));
        if status == R::ERROR_SURFACE_LOST_KHR {
            let rejected = rejected.expect("a lost surface faults its frame");
            assert!(
                rejected.ends_with("fix: detach the surface and attach it again"),
                "{rejected}"
            );
            d.detach_surface(SurfaceId(0)).unwrap();
        } else {
            assert_eq!(rejected.is_some(), status != R::ERROR_OUT_OF_DATE_KHR);
            committed(&show(&mut d, 3), 3);
            d.poll();
        }
        if d.surfaces.contains_key(&0) {
            d.detach_surface(SurfaceId(0)).unwrap();
        }
        assert!(released(&d, chain), "{status:?}");
        boundary(&d, |b| b.check_releases()).unwrap();
        evident(d, chain);
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_detach_timeout_loses_both_windows_and_recovery_replaces_both_chains() {
    let mut d = fenced();
    attach(&mut d, 0);
    attach(&mut d, 1);
    let chain = d.surfaces[&0].account().unwrap().chain;
    boundary(&d, |b| b.stall = Some(1));
    committed(&show(&mut d, 1), 1);
    assert!(
        d.detach_surface(SurfaceId(0))
            .unwrap_err()
            .contains("recover")
    );
    assert!(d.loss.is_some() && !released(&d, chain));
    let before = boundary(&d, |b| b.calls.len());
    assert!(d.resize_surface(SurfaceId(1), SIZE).is_err());
    assert!(d.detach_surface(SurfaceId(1)).is_err());
    assert!(
        d.attach_headless_surface(SurfaceId(2), SIZE, Format::Bgra8Unorm)
            .is_err()
    );
    assert_eq!(before, boundary(&d, |b| b.calls.len()));
    let old = d.cx.clone();
    d.recover_device().unwrap();
    assert_eq!(d.surfaces.len(), 2);
    assert!(!Rc::ptr_eq(&old, &d.cx));
    assert!(d.surfaces.values().all(|s| s.account().is_some()));
    assert!(
        old.trace
            .borrow()
            .boundary
            .as_ref()
            .unwrap()
            .release_account()
            .unwrap()
            .contains(&(chain, Release::Closure))
    );
    clean(d);
}

/// A present error the call does not list says nothing of what was queued, so the device
/// is taken as lost and the fault says to recover.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_unlisted_present_error_takes_the_device_as_lost() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    committed(&show(&mut d, 1), 1);
    arm(&d, Point::Present, 0, R::ERROR_UNKNOWN);
    let reason = fault(&show(&mut d, 2)).expect("the present faults its frame");
    assert!(reason.contains("ERROR_UNKNOWN"), "{reason}");
    assert!(reason.ends_with("fix: recover and rebuild"), "{reason}");
    assert!(d.loss.is_some());
    close_after_present_loss(d, R::ERROR_UNKNOWN);
}

fn close_after_present_loss(mut d: VulkanDevice, status: R) {
    let old = d.cx.clone();
    let ids: Vec<_> = d.surfaces.keys().copied().collect();
    if status == R::ERROR_UNKNOWN && old.present_fences() {
        let chains: Vec<_> = d.surfaces.values().map(|s| s.handles()).collect();
        let error = d.recover_device().unwrap_err();
        assert!(error.contains("TIMEOUT") && error.ends_with("fix: retry recover_device"));
        assert_eq!(
            chains,
            d.surfaces.values().map(|s| s.handles()).collect::<Vec<_>>()
        );
        drop(d);
        assert!(old.trace.borrow().boundary.as_ref().unwrap().abandoned);
    } else {
        d.recover_device().unwrap();
        assert_eq!(ids, d.surfaces.keys().copied().collect::<Vec<_>>());
        clean(d);
    }
    old.trace
        .borrow()
        .boundary
        .as_ref()
        .unwrap()
        .check_releases()
        .unwrap();
    assert!(old.take_diagnostics().is_empty());
}

/// A surface without FIFO is refused before the query that names FIFO.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_fifo_is_required_before_the_capabilities_query() {
    let mut d = open(false, false);
    boundary(&d, |b| b.modes = Some(vec![vk::PresentModeKHR::MAILBOX]));
    let refused = d
        .attach_headless_surface(SurfaceId(0), SIZE, Format::Bgra8Unorm)
        .unwrap_err();
    assert!(refused.contains("FIFO"), "{refused}");
    assert!(!boundary(&d, |b| b.calls.contains(&Point::Capabilities)));
    boundary(&d, |b| b.modes = None);
    attach(&mut d, 0);
    clean(d);
}

/// Each refusal names a call the host can make in the state it is in.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_refusals_name_a_call_the_host_can_make() {
    let mut d = open(false, false);
    // A failed attach left nothing to detach.
    arm(&d, Point::CreateChain, 0, R::ERROR_SURFACE_LOST_KHR);
    let refused = d
        .attach_headless_surface(SurfaceId(0), SIZE, Format::Bgra8Unorm)
        .unwrap_err();
    assert!(refused.ends_with("fix: retry the call"), "{refused}");
    assert!(!d.surfaces.contains_key(&0));
    attach(&mut d, 0);
    // A resize that met a window in use says what holds it, and its retry closes that.
    arm(&d, Point::CreateChain, 0, R::ERROR_NATIVE_WINDOW_IN_USE_KHR);
    let refused = d.resize_surface(SurfaceId(0), SIZE).unwrap_err();
    assert!(
        refused.contains("swapchain this surface retired"),
        "{refused}"
    );
    assert!(refused.ends_with("fix: retry the call"), "{refused}");
    d.resize_surface(SurfaceId(0), SIZE).unwrap();
    // A failed completion query takes the device as lost and says to recover.
    d.submit(SubmissionId(1), &setup(0, SIZE, 1));
    arm(&d, Point::Completed, 0, R::ERROR_OUT_OF_HOST_MEMORY);
    let reason = fault(&d.poll()).expect("the inspected submission faults");
    assert!(d.loss.is_some());
    assert!(reason.ends_with("fix: recover and rebuild"), "{reason}");
    d.recover_device().unwrap();
    assert!(d.surfaces.contains_key(&0));
    clean(d);
}

/// A resize that finds the current chain and a retired chain both waiting closes the
/// retired one first. Its deadline covers queue idle and every native fence.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_resize_closes_a_waiting_chain_on_its_fences_or_on_an_idle_queue() {
    for profile in [Profile::Immediate, Profile::Fenced] {
        let mut d = open(false, false);
        d.cx.trace.borrow_mut().boundary = Some(Boundary {
            profile,
            ..Default::default()
        });
        attach(&mut d, 0);
        let first = d.surfaces[&0].account().unwrap().chain;
        // Rendering stays in flight, so no present is seen to have finished.
        let flying = |d: &mut VulkanDevice, id: u64| {
            d.cx.trace.borrow_mut().held = Some((d.completed, 0));
            let mut f = frame(vec![present(0)]);
            if id == 1 {
                f = setup(0, SIZE, d.generation());
                f.commands.push(present(0));
            }
            d.submit(SubmissionId(id), &f);
            d.poll();
        };
        flying(&mut d, 1);
        d.resize_surface(SurfaceId(0), SIZE).unwrap();
        // The rejection still queued a present on the new chain.
        arm(&d, Point::Present, 0, R::ERROR_OUT_OF_DATE_KHR);
        flying(&mut d, 2);
        assert!(!released(&d, first), "{profile:?}");
        let before = boundary(&d, |b| b.calls.len());
        d.resize_surface(SurfaceId(0), SIZE).unwrap();
        let calls = boundary(&d, |b| b.calls[before..].to_vec());
        assert!(
            released(&d, first),
            "{profile:?}: the retired chain was not closed"
        );
        assert_eq!(calls.contains(&Point::Idle), true, "{profile:?} {calls:?}");
        boundary(&d, |b| b.check_releases()).unwrap();
        assert!(fault(&show(&mut d, 3)).is_none());
        clean(d);
    }
}

/// A frame whose present loses the device faults with that loss alone, at its command:
/// the fix of a surface that the same frame found lost cannot be made on a lost device.
#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_frame_that_loses_the_device_faults_with_its_recovery_alone() {
    for status in [R::ERROR_DEVICE_LOST, R::ERROR_UNKNOWN] {
        let mut d = open(false, false);
        attach(&mut d, 0);
        attach(&mut d, 1);
        let both = |d: &mut VulkanDevice, id: u64| {
            let mut f = frame(vec![present(0), present(1)]);
            if id == 1 {
                f = setup(0, SIZE, d.generation());
                f.commands.extend([present(0), present(1)]);
            }
            d.submit(SubmissionId(id), &f);
            output(d)
        };
        committed(&both(&mut d, 1), 1);
        // Surface 0 is lost, and each frame that presents to it faults with its fix.
        arm(&d, Point::Present, 0, R::ERROR_SURFACE_LOST_KHR);
        let lost = fault(&both(&mut d, 2)).expect("a lost surface faults its frame");
        assert!(
            lost.ends_with("fix: detach the surface and attach it again"),
            "{lost}"
        );
        arm(&d, Point::Present, 0, status);
        let replies = both(&mut d, 3);
        let reason = fault(&replies).expect("the present faults its frame");
        assert!(d.loss.is_some(), "{status:?}");
        assert!(reason.contains("surface 1"), "{reason}");
        assert!(!reason.contains("detach"), "{reason}");
        assert!(reason.ends_with("fix: recover and rebuild"), "{reason}");
        let command = replies.iter().find_map(|r| match r.body {
            ReplyBody::Fault { command_index, .. } => command_index,
            _ => None,
        });
        assert_eq!(command, Some(1), "{status:?}");
        close_after_present_loss(d, status);
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_held_front_wait_is_fallible_before_destruction() {
    use super::presentation_model::{Answer, Call, Event as Action, State};
    for error in [
        R::ERROR_OUT_OF_HOST_MEMORY,
        R::ERROR_OUT_OF_DEVICE_MEMORY,
        R::TIMEOUT,
        R::ERROR_DEVICE_LOST,
    ] {
        let mut d = open(false, false);
        boundary(&d, |b| b.profile = Profile::HeldFront);
        attach(&mut d, 0);
        attach(&mut d, 1);
        let chain = d.surfaces[&0].account().unwrap().chain;
        committed(&show(&mut d, 1), 1);
        arm(&d, Point::WaitFront, 0, R::ERROR_OUT_OF_HOST_MEMORY);
        let refused = fault(&show(&mut d, 2)).unwrap();
        assert!(refused.contains("ERROR_OUT_OF_HOST_MEMORY"), "{refused}");
        assert!(boundary(&d, |b| b.outstanding_fences().keys().any(|f| b
            .events
            .iter()
            .any(
                |e| matches!(e, Event::PrivateAcquire(c, held) if *c == chain && held == f)
            ))));
        arm(&d, Point::WaitFront, 0, error);
        let refused = d.detach_surface(SurfaceId(0)).unwrap_err();
        assert!(refused.contains(&format!("{error:?}")), "{refused}");
        assert!(!released(&d, chain));
        let mut model = State::start();
        let answer = model.step(Action {
            call: Call::Detach,
            window: 0,
            first: None,
            deal: Some((Point::WaitAcquire, error)),
            occurrence: 0,
        });
        assert_eq!(d.loss.is_some(), answer == Answer::Recover);
        assert_eq!(d.resize_surface(SurfaceId(1), SIZE).err(), d.loss);
        if d.loss.is_some() {
            d.recover_device().unwrap();
        }
        d.detach_surface(SurfaceId(0)).unwrap();
        clean(d);
    }
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_native_invalidation_at_an_unchanged_extent_recreates() {
    let mut d = open(false, false);
    boundary(&d, |b| b.profile = Profile::UnchangedExtent);
    attach(&mut d, 0);
    committed(&show(&mut d, 1), 1);
    let first = d.surfaces[&0].account().unwrap().chain;
    boundary(&d, |b| b.invalidated = Some(first));
    assert!(
        show(&mut d, 2)
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. }))
    );
    committed(&show(&mut d, 3), 3);
    assert_ne!(d.surfaces[&0].account().unwrap().chain, first);
    assert_eq!(boundary(&d, |b| b.shown), 1);
    clean(d);
}

#[test]
#[ignore = "requires headless Vulkan and synchronization validation"]
fn validated_surface_faults_name_their_own_commands_and_fixes() {
    let mut d = open(false, false);
    attach(&mut d, 0);
    attach(&mut d, 1);
    d.submit(SubmissionId(1), &setup(0, SIZE, d.generation()));
    committed(&output(&mut d), 1);
    boundary(&d, |b| {
        b.armed = Some((Point::Acquire, 0, R::ERROR_OUT_OF_HOST_MEMORY));
        b.following = Some((Point::Present, 0, R::ERROR_SURFACE_LOST_KHR));
    });
    d.submit(SubmissionId(2), &frame(vec![present(0), present(1)]));
    let replies = output(&mut d);
    let faults: Vec<_> = replies
        .iter()
        .filter_map(|r| match &r.body {
            ReplyBody::Fault {
                command_index,
                reason,
            } => Some((r.submission, *command_index, reason)),
            _ => None,
        })
        .collect();
    assert_eq!(faults.len(), 2, "{faults:?}");
    for (index, status, fix) in [
        (0, "ERROR_OUT_OF_HOST_MEMORY", "present again"),
        (
            1,
            "ERROR_SURFACE_LOST_KHR",
            "detach the surface and attach it again",
        ),
    ] {
        assert!(
            faults
                .iter()
                .any(|(id, command, reason)| *id == SubmissionId(2)
                    && *command == Some(index)
                    && reason.contains(&format!("surface {index}: {status}"))
                    && reason.ends_with(fix)),
            "{faults:?}"
        );
    }
    clean(d);
}
