//! Longer paths through surface loss and a worker whose idle return is withheld.
use super::*;
use ffi::Point;
use vk::Result as R;

fn event(call: Call, window: usize, deal: Option<(Point, R)>) -> Event {
    Event {
        call,
        window,
        deal,
        occurrence: 0,
        first: None,
    }
}

fn miss_idle(old: &ffi::Context) -> std::sync::mpsc::Sender<()> {
    let (reached, waiting) = std::sync::mpsc::channel();
    let (release, hold) = std::sync::mpsc::channel();
    boundary(old, |b| {
        b.armed = Some((Point::Idle, 0, R::TIMEOUT));
        b.idle_return = Some((reached, hold));
    });
    let miss = old.idle_until(Instant::now() + present::BOUND).unwrap_err();
    assert_eq!(miss, R::TIMEOUT);
    boundary(old, |b| assert!(b.credited((Point::Idle, miss)).unwrap()));
    waiting.recv_timeout(present::BOUND).unwrap();
    release
}

fn late_idle(root: &Driver, close: Call) -> Result<(), String> {
    let mut d = VulkanDevice::from_context(
        root.root.reopen(false, Capabilities::default())?,
        Capabilities::default(),
        true,
        false,
    );
    install(&d, root.start.fenced);
    attach(&mut d, 0);
    attach(&mut d, 1);
    let old = d.cx.clone();
    let release = miss_idle(&old);
    let miss = R::TIMEOUT;
    d.stopped(0, miss.into());
    let mut state = root.start;
    state.windows[0] = state.windows[1];
    state.busy = false;
    state.loss = Some(miss);
    state.idle_pending = true;
    let expected = state.step(event(close, 0, None));
    let mut device = Some(d);
    let answer = if close == Call::Drop {
        drop(device.take());
        Answer::Success
    } else if device.as_mut().unwrap().recover_device().is_err() {
        Answer::Refuse
    } else {
        Answer::Success
    };
    // Hold the old context until the real driver call has returned, also on a difference.
    release.send(()).unwrap();
    old.finish_idle_wait(Instant::now() + present::BOUND)
        .unwrap();
    let t = old.trace.borrow();
    let b = t.boundary.as_ref().unwrap();
    if b.events.iter().any(|e| matches!(e, Native::Release(..)))
        || expected != answer
        || b.abandoned != state.abandoned
    {
        return Err("generation released before the idle worker returned".into());
    }
    drop(t);
    if let Some(mut d) = device {
        state.idle_pending = false;
        assert_eq!(state.step(event(Call::Recover, 0, None)), Answer::Success);
        d.recover_device()?;
        if d.generation() != state.generation {
            return Err("late idle retry lost generation".into());
        }
    }
    Ok(())
}

pub(super) fn walk(root: &Driver) -> Vec<(&'static str, Result<(), String>)> {
    let lost = event(
        Call::Present,
        0,
        Some((Point::Present, R::ERROR_SURFACE_LOST_KHR)),
    );
    let miss = event(Call::Frame, 0, Some((Point::Wait, R::TIMEOUT)));
    let recover = event(Call::Recover, 0, None);
    let other = event(Call::Present, 1, None);
    vec![
        (
            "surface loss, frame bound, recovery, detach and reattach",
            replay(
                root,
                &[
                    lost,
                    miss,
                    recover,
                    event(Call::Detach, 0, None),
                    event(Call::Attach, 0, None),
                    other,
                ],
                Seed::None,
            ),
        ),
        (
            "frame bound, changed extent, recovery and resize",
            replay(
                root,
                &[
                    miss,
                    event(Call::RecoverResized, 0, None),
                    event(Call::Present, 0, None),
                    event(Call::Resize, 0, None),
                    other,
                ],
                Seed::None,
            ),
        ),
        (
            "out of memory, retire twice",
            replay(
                root,
                &[
                    event(
                        Call::Present,
                        0,
                        Some((Point::Present, R::ERROR_OUT_OF_HOST_MEMORY)),
                    ),
                    event(Call::Resize, 0, None),
                    event(Call::Resize, 0, None),
                ],
                Seed::None,
            ),
        ),
        (
            "missed idle wait, recovery before and after worker return",
            late_idle(root, Call::Recover),
        ),
        (
            "missed idle wait, final close before worker return",
            late_idle(root, Call::Drop),
        ),
    ]
}

#[test]
#[ignore = "requires headless Vulkan"]
fn recovery_witnesses() {
    for (name, result) in walk(&instance()) {
        assert!(result.is_ok(), "{name}: {result:?}");
    }
}

#[test]
#[ignore = "requires headless Vulkan"]
fn context_drop_keeps_device_while_idle_return_is_outstanding() {
    let cx = ffi::Context::walk_context(false, Capabilities::default()).unwrap();
    cx.trace.borrow_mut().boundary = Some(Boundary::default());
    let trace = cx.trace.clone();
    let release = miss_idle(&cx);
    drop(cx);
    release.send(()).unwrap();
    assert!(!trace.borrow().boundary.as_ref().unwrap().destroyed_device);
}

#[test]
#[ignore = "requires headless Vulkan"]
fn a_missed_settle_fails_the_double() {
    let d = fixture(&instance());
    let release = miss_idle(&d.cx);
    arm(&d, Point::Fence, 0, R::ERROR_DEVICE_LOST);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.cx.fence()));
    release.send(()).unwrap();
    d.cx.finish_idle_wait(Instant::now() + present::BOUND)
        .unwrap();
    assert!(
        outcome.is_err(),
        "a failed physical settle returned a synthetic native result"
    );
}
