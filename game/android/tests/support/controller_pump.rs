//! Drive a mounted world without display updates between the last input and pause.
use super::{soak::PERIOD_NS, AndroidSoakDriver};
use exact_android_shell::{
    Input, Insets, KeySample, LaunchClock, Lifecycle, PadButtonSample, Phase, RawViewFacts,
    ShellCrossing,
};
use exact_game_android::{
    AndroidClocks, AndroidFrameHost, AndroidSurfaceOps, AtomicSaveWriter, Lease, Pump,
};
use exact_game_host::{
    HostTime, Input as WorldInput, Made, Refusal, WallTime, World, MAX_INPUTS, MAX_INPUTS_WITH_LOSS,
};
use exact_game_mount::{channel, Closure, Forecast, Launch, Mount};
use exact_game_session::Held;
use exact_gpu_device::{Capabilities, Recorder, SurfaceId};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

#[derive(Clone, Default)]
struct Clock(Rc<Cell<u64>>);

impl AndroidClocks for Clock {
    fn monotonic_ns(&self) -> u64 {
        self.0.get()
    }

    fn boottime_ns(&self) -> u64 {
        self.0.get()
    }
}

struct Surface;

impl AndroidSurfaceOps<Recorder> for Surface {
    type Window = Lease<()>;

    fn attach(
        &mut self,
        d: &mut Recorder,
        _: &Lease<()>,
        _: [u32; 2],
    ) -> Result<SurfaceId, Refusal> {
        d.attach(SurfaceId(1));
        Ok(SurfaceId(1))
    }

    fn resize(&mut self, _: &mut Recorder, _: [u32; 2]) -> Result<(), Refusal> {
        Ok(())
    }

    fn fits(&mut self, _: &mut Recorder, _: [u32; 2]) -> bool {
        true
    }

    fn detach(&mut self, _: &mut Recorder) -> Result<Closure, Refusal> {
        Ok(Closure::Released)
    }

    fn close_lost(&mut self, _: &mut Recorder) {}
}

#[derive(Clone, Copy, Debug)]
enum Pause {
    Alone,
    ThenStop,
    AfterRemoval,
    NextBatch,
    Restored(Lifecycle),
}

fn full_save() -> Vec<u8> {
    let (mut driver, ..) = AndroidSoakDriver::new();
    let at = HostTime(0);
    for _ in 0..MAX_INPUTS {
        driver
            .world
            .admit(WorldInput::Post { at, text: "burst" })
            .unwrap();
    }
    driver
        .world
        .admit(WorldInput::Focus { at, focused: false })
        .unwrap();
    driver.world.save(WallTime(0)).unwrap()
}

fn full_world(pause: Pause) {
    let stop = matches!(pause, Pause::ThenStop);
    let clock = Clock::default();
    let (read, park) = (clock.clone(), clock.clone());
    let forecast = Forecast::with_clock(
        PERIOD_NS.try_into().unwrap(),
        WallTime(0),
        move || read.monotonic_ns(),
        move |duration| {
            park.0
                .set(park.0.get() + duration.unwrap().as_nanos() as u64)
        },
    );
    let dir = std::env::temp_dir().join(format!("exact-pad-pump-{}-{pause:?}", std::process::id()));
    let host = AndroidFrameHost::new(
        forecast,
        Surface,
        clock.clone(),
        LaunchClock::start(|| (0, 0)),
        AtomicSaveWriter::open(&dir, "game").unwrap(),
        1,
    );
    let (main, mut frame) = ShellCrossing::new().split();
    let raw = RawViewFacts {
        width_px: 390,
        height_px: 844,
        density: 1.0,
        status: Insets([0; 4]),
        navigation: Insets([0; 4]),
        caption: Insets([0; 4]),
        cutout: Insets([0; 4]),
    };
    main.open_window((), raw, 0, 0).unwrap();
    let mut pump = Pump::new(34);
    let (window, facts, at) = pump.opening(&mut frame.drain()).unwrap().unwrap();
    let (mut handle, notices) = channel();
    let joined = Rc::new(Cell::new(false));
    let observed = joined.clone();
    let (driver, ..) = AndroidSoakDriver::new();
    let world = driver.world.with_session_record(move |session| {
        observed.set(session.held().iter().any(|h| matches!(h, Held::Pad(7, _))));
        Ok(None)
    });
    let kept = matches!(pause, Pause::Restored(_)).then(full_save);
    if kept.is_some() {
        pump = pump.restoring();
    }
    let launch = Launch {
        make: move |_: &str, kept: Option<&[u8]>, now| {
            let made = world.into_made(kept, now)?;
            if kept.is_some() {
                assert!(
                    matches!(&made, Made::Ready { occupancy, .. } if occupancy.entries == MAX_INPUTS_WITH_LOSS)
                );
            }
            Ok(made)
        },
        args: "{}",
        at,
        kept: kept.as_deref(),
        window,
        facts,
    };
    let mut mount = Mount::open(host, Recorder::new(0, Capabilities(0)), notices, launch)
        .unwrap()
        .unwrap();
    let bound = Duration::from_secs(1);
    assert!(main.lifecycle(Lifecycle::Resume, 1, 1));
    assert!(main.lifecycle(Lifecycle::WindowFocus(true), 2, 2));
    if let Pause::Restored(end) = pause {
        assert!(main.lifecycle(Lifecycle::Pause, 3, 3));
        assert!(main.lifecycle(end, 4, 4));
        pump.apply(frame.drain(), &mut handle).unwrap();
        mount.turn(bound).unwrap();
        let saved = mount.host().saves().last_written().seq;
        drop(mount);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!((saved, pump.waiting()), (1, 0));
        return;
    }
    assert!(main.input(Input::PadButton(PadButtonSample {
        device: 7,
        button: 0,
        down: true,
        at_ns: 3,
    })));
    pump.apply(frame.drain(), &mut handle).unwrap();
    for _ in 0..4 {
        mount.turn(bound).unwrap();
        pump.settle(&handle).unwrap();
    }
    assert!(joined.get());
    let now = clock.monotonic_ns();
    let key = |i: usize| {
        assert!(main.input(Input::Key(KeySample {
            device: 1,
            code: 33,
            scan_code: 1,
            phase: if i.is_multiple_of(2) {
                Phase::Down
            } else {
                Phase::Up
            },
            at_ns: now + i as u64,
            repeat_count: 0,
        })));
    };
    let mixed = matches!(pause, Pause::AfterRemoval | Pause::NextBatch);
    let preload = if mixed { MAX_INPUTS - 2 } else { MAX_INPUTS };
    for batch in [0..MAX_INPUTS / 2, MAX_INPUTS / 2..preload] {
        batch.for_each(key);
        pump.apply(frame.drain(), &mut handle).unwrap();
    }
    assert_eq!(pump.waiting(), 0);
    if mixed {
        assert!(main.input(Input::PadRemoved {
            device: 7,
            at_ns: now + preload as u64,
        }));
        key(preload);
        key(preload + 1);
        if matches!(pause, Pause::NextBatch) {
            pump.apply(frame.drain(), &mut handle).unwrap();
            assert_eq!(pump.waiting(), 1);
        }
    }
    let edge = |event, offset| assert!(main.lifecycle(event, now + offset, now + offset));
    edge(Lifecycle::Pause, 100);
    if stop {
        edge(Lifecycle::Stop, 101);
    }
    pump.apply(frame.drain(), &mut handle).unwrap();
    mount.turn(bound).unwrap();
    pump.settle(&handle).unwrap();
    assert_eq!(mount.host().saves().last_written().seq, 1 + u64::from(stop));
    if !mixed {
        main.input(Input::PadRemoved {
            device: 7,
            at_ns: now + 102,
        });
    }
    if stop {
        edge(Lifecycle::Start, 103);
    }
    edge(Lifecycle::Resume, 104);
    for _ in 0..6 {
        pump.apply(frame.drain(), &mut handle).unwrap();
        mount.turn(bound).unwrap();
        pump.settle(&handle).unwrap();
    }
    drop(mount);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(!joined.get(), "unplugged pad still joined after resume");
    assert_eq!((pump.waiting(), pump.dropped()), (0, u64::from(mixed)));
}

#[test]
fn full_world_allows_a_pause_save_and_retries_the_removal() {
    full_world(Pause::Alone);
}

#[test]
fn full_world_keeps_a_controller_removal_across_stop() {
    full_world(Pause::ThenStop);
}

#[test]
fn full_world_after_removal_allows_pause_past_a_blocked_key_release() {
    full_world(Pause::AfterRemoval);
}

#[test]
fn full_world_allows_pause_in_a_later_batch_past_a_blocked_key_release() {
    full_world(Pause::NextBatch);
}

#[test]
fn full_world_restored_with_a_focus_loss_can_stop_before_a_tick() {
    full_world(Pause::Restored(Lifecycle::Stop));
}

#[test]
fn full_world_restored_with_a_focus_loss_can_end_before_a_tick() {
    full_world(Pause::Restored(Lifecycle::Destroy));
}
