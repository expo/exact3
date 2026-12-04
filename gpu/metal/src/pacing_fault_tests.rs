//! Where the two drawable sources could meet, and failures the pacing must
//! report, with seeds (LLP 1187 D4.2, D7).
use super::pacing_tests::{SURFACE, attached, frame_presenting, paced, submit_and_wait};
use super::*;
use objc2_quartz_core::CAMetalLayer;
use pacing_tests::PacingSeed;
use std::time::{Duration, Instant};

fn config(timeout: bool) -> MetalSurfaceConfig {
    MetalSurfaceConfig {
        width: 32,
        height: 32,
        format: Format::Bgra8Unorm,
        allows_next_drawable_timeout: timeout,
    }
}

/// Runs the named test of this binary in a child process, killed by its PID
/// after `limit`; returns whether it passed and its output.
fn in_child(name: &str, limit: Duration) -> (bool, String) {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env("EXACT_PACING_CHILD", "1")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let output = child.wait_with_output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    match status {
        Some(status) => (status.success(), text),
        None => (false, format!("killed after {limit:?}: {text}")),
    }
}

/// Whether this process runs the check itself: a child, or the Simulator,
/// where a test spawns no process.
fn child() -> bool {
    cfg!(not(target_os = "macos")) || std::env::var_os("EXACT_PACING_CHILD").is_some()
}

/// Two devices given retains of one layer: the second attachment is refused
/// while the first paces it, so no frame of the second calls the layer's
/// `nextDrawable` under a link.
#[test]
fn a_layer_paced_by_one_device_is_refused_by_another() {
    let Some(mut first) = paced(PacingSeed::None) else {
        return;
    };
    let layer = first
        .metal_surface(SURFACE)
        .unwrap()
        .layer
        .raw()
        .unwrap()
        .clone();
    first
        .next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap();
    let mut second = MetalDevice::new(Capabilities::default()).unwrap();
    let attached = second.attach_metal_layer(SURFACE, layer, config(true));
    if attached.is_ok() {
        let replies = submit_and_wait(&mut second, &frame_presenting());
        panic!("the second device attached the paced layer; its frame replied {replies:?}");
    }
    assert!(attached.unwrap_err().contains("attached"));
}

/// While the executor's pacer owns the layer, a host drawable is refused.
#[test]
fn a_host_drawable_is_refused_while_the_pacer_owns_the_layer() {
    let Some(mut d) = paced(PacingSeed::None) else {
        return;
    };
    let other = CAMetalLayer::new();
    other.setDevice(Some(&d.raw));
    other.setDrawableSize(objc2_core_foundation::CGSize::new(32., 32.));
    let foreign = other.nextDrawable().expect("a drawable of another layer");
    let refused = d.supply_next_drawable(SURFACE, Some(foreign));
    assert!(refused.is_err(), "the pacer's drawable was replaced");
    assert!(d.supply_next_drawable(SURFACE, None).is_err());
}

/// A link whose teardown fails is reported, and its layer acquires no
/// drawable until the host replaces the layer.
fn teardown_failure_is_reported(seed: PacingSeed, names: &str) {
    let Some(mut d) = paced(seed) else {
        return;
    };
    d.next_display_update(SURFACE, Duration::from_secs(1))
        .unwrap();
    // A slow host may have taken more updates by now: each is taken until one
    // does not come, which stops the link.
    let mut stopped = d.next_display_update(SURFACE, Duration::ZERO);
    for _ in 0..1000 {
        if !matches!(stopped, Ok(Some(_))) {
            break;
        }
        stopped = d.next_display_update(SURFACE, Duration::ZERO);
    }
    let reported = match &stopped {
        Err(reason) => reason.contains(names),
        Ok(_) => false,
    };
    assert!(
        reported,
        "the failed teardown was not reported: {stopped:?}"
    );
    let pacing = d.metal_pacing(SURFACE).unwrap();
    assert!(
        !matches!(pacing, Pacing::NextDrawable(_) | Pacing::DisplayLink),
        "a layer whose link did not detach is {pacing:?}"
    );
    let replies = submit_and_wait(&mut d, &frame_presenting());
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. })),
        "{replies:?}"
    );
    d.detach_surface(SURFACE);
    d.attach_metal_layer(SURFACE, CAMetalLayer::new(), config(true))
        .unwrap();
    let replies = submit_and_wait(&mut d, &frame_presenting());
    assert!(
        !replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PresentSkipped { .. })),
        "a replaced layer presents: {replies:?}"
    );
}

#[test]
fn a_failed_invalidation_is_reported_and_the_layer_acquires_nothing() {
    teardown_failure_is_reported(PacingSeed::InvalidateThrows, "invalidate");
}

#[test]
fn a_failed_join_is_reported_and_the_layer_acquires_nothing() {
    teardown_failure_is_reported(PacingSeed::JoinFails, "join");
}

/// A resume the link refuses wakes the waiting frame with the fault at once,
/// rather than looking like a stall at the end of its timeout.
#[test]
fn a_refused_resume_is_a_fault_at_once() {
    let Some(mut d) = paced(PacingSeed::ResumeRefused) else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    while !d.display_link_updates(SURFACE).unwrap().1 {
        assert!(Instant::now() < deadline, "link never paused");
        std::thread::sleep(Duration::from_millis(5));
    }
    let begun = Instant::now();
    let next = d.next_display_update(SURFACE, Duration::from_secs(3));
    assert!(
        matches!(&next, Err(reason) if reason.contains("resume")),
        "{next:?} after {:?}",
        begun.elapsed()
    );
    assert!(begun.elapsed() < Duration::from_secs(1));
}

/// A frame rate the link rejects is reported to the caller.
#[test]
fn a_rejected_frame_rate_is_reported() {
    let Some(mut d) = paced(PacingSeed::RateRejected) else {
        return;
    };
    let set = d.set_metal_frame_rate(SURFACE, Some(30.0));
    assert!(
        matches!(&set, Err(reason) if reason.contains("frame rate")),
        "{set:?}"
    );
    d.pacing_seed = PacingSeed::None;
}

/// A presented handler whose drawable throws records the failure and lets
/// nothing cross into Rust.
#[test]
fn a_throwing_presented_handler_is_recorded() {
    if !child() {
        let (passed, output) = in_child(
            "pacing_fault_tests::a_throwing_presented_handler_is_recorded",
            Duration::from_secs(20),
        );
        assert!(passed, "{output}");
        return;
    }
    let d = attached(PacingSeed::None);
    let layer = &d.metal_surface(SURFACE).unwrap().layer;
    let drawable = layer.next_drawable().unwrap();
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let capture = log.clone();
    let handler = ffi::presented_handler(move |r| capture.lock().unwrap().push(r), true);
    let shown: &ProtocolObject<dyn MTLDrawable> = ProtocolObject::from_ref(&*drawable);
    handler.call((std::ptr::NonNull::from(shown),));
    let log = log.lock().unwrap();
    assert_eq!(log.len(), 1);
    assert!(log[0].is_err(), "{:?}", log[0]);
}

#[test]
fn a_link_without_updates_releases_its_claim_on_detach_loss_and_drop() {
    for end in ["detach", "loss", "drop"] {
        let Some(mut d) = paced(PacingSeed::HoldBetweenRuns) else {
            return;
        };
        let layer = d
            .metal_surface(SURFACE)
            .unwrap()
            .layer
            .raw()
            .unwrap()
            .clone();
        let probe = d.pacing_probe(SURFACE).unwrap();
        let shared = d.pacer(SURFACE).unwrap().shared.clone();
        assert!(shared.hold.held(pacing_tests::FIRST_UPDATE).is_some());
        assert!(!shared.updated());
        shared.hold.open();
        drop(shared);
        match end {
            "detach" => d.detach_surface(SURFACE),
            "loss" => d.lose_device(),
            _ => drop(d),
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.alive() != 0 {
            assert!(
                Instant::now() < deadline,
                "{end} retained a link that never fired"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut next = MetalDevice::new(Default::default()).unwrap();
        next.attach_metal_layer(SURFACE, layer, config(true))
            .unwrap();
    }
}
