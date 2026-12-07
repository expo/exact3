//! Mid-frame panic teardown verifies that `Mount` and its executor/device retire
//! cleanly without double-panicking when caught at the frame-thread boundary
//! (LLP 1221.000 D3.3).
#![cfg(not(target_arch = "wasm32"))]

use exact_game_host::*;
use exact_game_mount::*;
use exact_gpu_device::{Capabilities, Recorder};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

struct PanickingWorld {
    dropped: Arc<AtomicBool>,
}

impl Drop for PanickingWorld {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

impl World<()> for PanickingWorld {
    fn shaders(&mut self, _: Format, _: u32, _: &mut RegisterBundle<'_>) -> Result<(), Refusal> {
        Ok(())
    }
    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        facts.pixels()
    }
    fn admit(&mut self, _: Input<'_, ()>) -> Result<(), Refusal> {
        Ok(())
    }
    fn frame(&mut self, _: FrameClock, _: &mut Frame) -> Result<FrameAnswer, Failed> {
        panic!("seeded mid-frame panic");
    }
    fn record(&mut self, _: &mut String) -> Result<RecordAnswer, Refusal> {
        Ok(RecordAnswer::default())
    }
    fn replies(&mut self, _: &[Reply]) {}
    fn state(&mut self, _: Event, _: WallTime) -> Result<(), Refusal> {
        Ok(())
    }
    fn pressure(&mut self, _: Level, _: Level) {}
    fn save(&mut self, _: WallTime) -> Result<Vec<u8>, Refusal> {
        Ok(vec![])
    }
}

#[test]
fn mid_frame_world_panic_retires_mount_and_executor_cleanly() {
    let world_dropped = Arc::new(AtomicBool::new(false));
    let drop_flag = Arc::clone(&world_dropped);
    let (handle, notices) = channel::<(), ()>();
    let facts = ViewFacts {
        points: [64.0, 64.0],
        scale: 1.0,
        safe: [0.0; 4],
    };
    let caught = catch_unwind(AssertUnwindSafe(move || {
        let now = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let elapsed = now.clone();
        let mut mount = Mount::open(
            Forecast::with_clock(
                1_000_000.try_into().unwrap(),
                WallTime(0),
                move || elapsed.get(),
                move |d| now.set(now.get() + d.unwrap().as_nanos() as u64),
            ),
            Recorder::new(1, Capabilities(0)),
            notices,
            Launch {
                at: WallTime(0),
                make: move |_: &str, _: Option<&[u8]>, _: WallTime| {
                    Ok(Made::Ready {
                        world: Box::new(PanickingWorld {
                            dropped: Arc::clone(&drop_flag),
                        }),
                        occupancy: Occupancy::default(),
                    })
                },
                args: "",
                kept: None,
                window: (),
                facts,
            },
        )
        .unwrap()
        .expect("live mount");
        let _ = mount.turn(Duration::from_secs(1));
    }));
    assert!(caught.is_err(), "mid-frame panic must unwind to frame root");
    assert!(
        world_dropped.load(Ordering::SeqCst),
        "Mount::drop must retire world and device cleanly on unwind"
    );
    let wait = handle
        .end_window(WindowId::INITIAL, WallTime(1))
        .expect("retired mount seals pending window ends cleanly");
    assert_eq!(wait.wait(Duration::from_millis(10)), WindowEnd::Completed);
}
