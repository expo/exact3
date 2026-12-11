use exact_android_shell::{
    FrameHandle, Input, Insets, KeySample, LaunchClock, Lifecycle, MainHandle, Phase,
    PointerSample, RawViewFacts, ShellCrossing,
};
use exact_game_android::{
    android_keycode_to_physical, facts_from_holder_pixels, map_memory_trim, map_thermal_status,
    AndroidClocks, AndroidEvent, AndroidFrameHost, AndroidInputAdapter, AndroidKeyAction,
    AndroidMotionAction, AndroidMotionSample, AndroidSurfaceOps, AndroidTouchBatch,
    AtomicSaveWriter, PressureTracker, SaveSeq, ANDROID_FORMAT, KEY_TABLE,
};
use exact_game_core::PointerPhase;
use exact_game_host::{
    Event, Failed, Format, Frame, FrameAnswer, FrameClock, HostTime, Input as WorldInput, Level,
    Made, Occupancy, RecordAnswer, Refusal, RegisterBundle, Reply, ViewFacts, WallTime, World,
    MAX_INPUTS,
};
use exact_game_input::Control;
use exact_game_mount::{Closure, Forecast, FrameHost, Launch, Mount, Output, Posted, Turn};
use exact_gpu_device::{Capabilities, Recorder, SurfaceId};
use std::cell::RefCell;
use std::rc::Rc;

#[cfg(any(target_os = "linux", target_os = "macos"))]
const JAVA_ACTIVITY_SOURCE: &str = include_str!("../java/ExactGameActivity.java");

#[test]
fn key_map_and_surface_format_verified() {
    assert_eq!(ANDROID_FORMAT, Format::Rgba8Unorm);

    // Every mapped Android AKEYCODE_* must parse as a canonical W3C physical Control key.
    for &(code, name) in KEY_TABLE {
        assert_eq!(android_keycode_to_physical(code), Some(name));
        assert!(
            Control::parse(name).is_ok(),
            "Android keycode {code} mapped to unknown W3C Control '{name}'"
        );
    }
}

/// Distinct dyadic and non-dyadic Android densities.
const DENSITIES: [f32; 15] = [
    1.0,
    1.5,
    2.0,
    2.625,
    2.75,
    3.0,
    3.5,
    4.0,
    213.0 / 160.0,
    280.0 / 160.0,
    300.0 / 160.0,
    340.0 / 160.0,
    120.0 / 160.0,
    360.0 / 160.0,
    450.0 / 160.0,
];

/// Every width in `1..=8192` with the complementary height `8193 - width`,
/// never equal to it, so an extent with its axes swapped cannot round-trip.
fn holder_pixels_round_trip(
    facts: impl Fn(u32, u32, f32) -> Result<ViewFacts, Refusal>,
) -> Result<usize, String> {
    for (at, density) in DENSITIES.iter().enumerate() {
        assert!(!DENSITIES[..at].contains(density), "{density} repeats");
    }
    let mut checked = 0;
    for density in DENSITIES {
        for width in 1..=8192 {
            let height = 8193 - width;
            let pixels = facts(width, height, density).and_then(|facts| facts.pixels());
            if pixels != Ok([width, height]) {
                return Err(format!(
                    "[{width}, {height}] at {density} became {pixels:?}"
                ));
            }
            checked += 1;
        }
    }
    Ok(checked)
}

#[test]
fn seeded_holder_facts_with_swapped_axes_are_refused() {
    assert_eq!(
        holder_pixels_round_trip(|width, height, density| {
            facts_from_holder_pixels(height, width, density, [0; 4])
        }),
        Err("[1, 8192] at 1 became Ok([8192, 1])".into())
    );
}

/// The shell derives facts from each holder extent with complementary axes,
/// and the game host reads its pixels back. `fact` stands where the shell's
/// facts become the host's.
fn shell_facts_round_trip(
    fact: impl Fn(ViewFacts) -> ViewFacts,
) -> Result<usize, ([u32; 2], [u32; 2])> {
    let mut accepted = 0;
    for density in [1.0, 1.5, 2.0, 2.5, 2.625, 2.75, 3.0, 3.5, 4.0] {
        for size in 1..=8192 {
            let holder = [size, 8193 - size];
            let view = RawViewFacts {
                width_px: holder[0],
                height_px: holder[1],
                density,
                status: Insets([20, 0, 3, 0]),
                navigation: Insets([0, 0, 0, 17]),
                caption: Insets([0, 10, 0, 0]),
                cutout: Insets([4, 15, 9, 17]),
            }
            .derive()
            .unwrap();
            let [left, top, right, bottom] = view.safe_area;
            let host = fact(ViewFacts {
                points: view.points,
                scale: view.density,
                safe: [top, right, bottom, left],
            });
            assert_eq!(host.safe, [15, 9, 17, 20].map(|p| p as f32 / density));
            let pixels = host.pixels().unwrap();
            if pixels != holder {
                return Err((holder, pixels));
            }
            accepted += 1;
        }
    }
    Ok(accepted)
}

#[test]
fn shell_facts_round_trip_through_the_game_host() {
    assert_eq!(shell_facts_round_trip(|fact| fact), Ok(9 * 8192));
}

#[test]
fn seeded_wrong_host_points_break_the_round_trip_at_8192_pixels() {
    let mismatch = shell_facts_round_trip(|mut fact| {
        if fact.points[1] == 8192.0 && fact.scale == 1.0 {
            fact.points[1] -= 1.0;
        }
        fact
    });
    assert_eq!(mismatch, Err(([1, 8192], [1, 8191])));
}

#[test]
#[should_panic(expected = "left: [20.0, 15.0, 9.0, 17.0]")]
fn seeded_shell_side_order_is_refused_by_the_host_round_trip() {
    let _ = shell_facts_round_trip(|mut fact| {
        fact.safe.rotate_right(1);
        fact
    });
}

#[test]
fn facts_pixel_roundtrip_and_android_input_laws() {
    let sweep = holder_pixels_round_trip(|width, height, density| {
        facts_from_holder_pixels(width, height, density, [48, 0, 24, 0])
    });
    assert_eq!(sweep, Ok(DENSITIES.len() * 8192));

    // Input laws: ACTION_POINTER_UP releases active primary pointer without promoting finger 2;
    // historical moves arrive oldest-first and coalesce only between moves.
    let mut input = adapter(2.0);
    input.on_touch_batch(&AndroidTouchBatch {
        action: AndroidMotionAction::Down,
        timestamp_ns: 1000,
        history: vec![],
        current: vec![AndroidMotionSample {
            pointer_id: 10,
            x_px: 100.0,
            y_px: 200.0,
            timestamp_ns: 1000,
        }],
    });
    // Secondary finger down is ignored.
    input.on_touch_batch(&AndroidTouchBatch {
        action: AndroidMotionAction::PointerDown { action_index: 1 },
        timestamp_ns: 1100,
        history: vec![],
        current: vec![
            AndroidMotionSample {
                pointer_id: 10,
                x_px: 100.0,
                y_px: 200.0,
                timestamp_ns: 1100,
            },
            AndroidMotionSample {
                pointer_id: 11,
                x_px: 400.0,
                y_px: 400.0,
                timestamp_ns: 1100,
            },
        ],
    });
    // Move batch with 2 historical samples + current -> coalesces to latest move (300/2 = 150, 240/2 = 120).
    input.on_touch_batch(&AndroidTouchBatch {
        action: AndroidMotionAction::Move,
        timestamp_ns: 1400,
        history: vec![
            AndroidMotionSample {
                pointer_id: 10,
                x_px: 120.0,
                y_px: 210.0,
                timestamp_ns: 1200,
            },
            AndroidMotionSample {
                pointer_id: 10,
                x_px: 140.0,
                y_px: 220.0,
                timestamp_ns: 1300,
            },
        ],
        current: vec![AndroidMotionSample {
            pointer_id: 10,
            x_px: 300.0,
            y_px: 240.0,
            timestamp_ns: 1400,
        }],
    });
    // Primary pointer (index 0, id 10) lifts while secondary finger (id 11) stays down -> ACTION_POINTER_UP!
    input.on_touch_batch(&AndroidTouchBatch {
        action: AndroidMotionAction::PointerUp { action_index: 0 },
        timestamp_ns: 1500,
        history: vec![],
        current: vec![
            AndroidMotionSample {
                pointer_id: 10,
                x_px: 300.0,
                y_px: 240.0,
                timestamp_ns: 1500,
            },
            AndroidMotionSample {
                pointer_id: 11,
                x_px: 400.0,
                y_px: 400.0,
                timestamp_ns: 1500,
            },
        ],
    });
    assert_eq!(input.active_pointer_id(), None);
    let drained = input.drain();
    assert_eq!(
        drained,
        vec![
            AndroidEvent::Pointer {
                at: HostTime(1000),
                phase: PointerPhase::Down,
                points: [50.0, 100.0],
            },
            AndroidEvent::Pointer {
                at: HostTime(1400),
                phase: PointerPhase::Move,
                points: [150.0, 120.0],
            },
            AndroidEvent::Pointer {
                at: HostTime(1500),
                phase: PointerPhase::Up,
                points: [150.0, 120.0],
            },
        ]
    );

    // Multi-hold capacity reservation: holding keys leaves room for every held key's release.
    let mut cap = adapter(1.0);
    for &(code, _) in KEY_TABLE.iter().take(40) {
        cap.on_key_event(code, AndroidKeyAction::Down, 2000);
    }
    assert!(
        cap.dropped_downs > 0,
        "must reserve release slots before MAX_INPUTS"
    );
    assert!(cap.drain().len() + cap.active_holds() <= MAX_INPUTS);

    // Derived focus = resumed && window_focused.
    cap.set_window_focused(false, HostTime(3000), WallTime(9000));
    assert!(!cap.derived_focused());
    assert_eq!(
        cap.drain(),
        vec![AndroidEvent::Focus {
            at: HostTime(3000),
            wall: WallTime(9000),
            focused: false,
        }]
    );

    // Pressure mapping on API 33 vs API 34.
    assert_eq!(map_thermal_status(0), Level::Nominal);
    assert_eq!(map_thermal_status(1), Level::Fair);
    assert_eq!(map_thermal_status(2), Level::Serious);
    assert_eq!(map_thermal_status(3), Level::Critical);
    assert_eq!(map_memory_trim(15, 33), Level::Critical);
    assert_eq!(map_memory_trim(15, 34), Level::Nominal);
    let mut pt = PressureTracker::new(33);
    assert_eq!(pt.on_trim(10), (Level::Serious, Level::Nominal));
    assert_eq!(pt.on_thermal(2), (Level::Serious, Level::Serious));
    assert_eq!(pt.on_start(), (Level::Nominal, Level::Serious));
}

/// An adapter after `onResume` and `onWindowFocusChanged(true)`, which send
/// its world, focused from the start, nothing.
fn adapter(density: f32) -> AndroidInputAdapter {
    let mut input = AndroidInputAdapter::new(density);
    input.set_resumed(true, HostTime(1), WallTime(1));
    input.set_window_focused(true, HostTime(2), WallTime(2));
    assert_eq!(input.drain(), []);
    input
}

fn fresh_down(
    post: impl Fn(&mut AndroidInputAdapter, &AndroidTouchBatch),
) -> Result<(), (Vec<AndroidEvent>, Option<i32>)> {
    let mut input = adapter(2.0);
    for (id, at) in [(7, 100), (8, 200)] {
        post(
            &mut input,
            &touch(AndroidMotionAction::Down, at, id, id as f32 * 2.0),
        );
    }
    let observed = (input.drain(), input.active_pointer_id());
    let expected = (
        vec![
            down(100, 7.0),
            AndroidEvent::Pointer {
                at: HostTime(200),
                phase: PointerPhase::Cancel,
                points: [7.0, 2.0],
            },
            down(200, 8.0),
        ],
        Some(8),
    );
    if observed == expected {
        Ok(())
    } else {
        Err(observed)
    }
}

fn touch(action: AndroidMotionAction, at: u64, id: i32, x_px: f32) -> AndroidTouchBatch {
    AndroidTouchBatch {
        action,
        timestamp_ns: at,
        history: vec![],
        current: vec![AndroidMotionSample {
            pointer_id: id,
            x_px,
            y_px: 4.0,
            timestamp_ns: at,
        }],
    }
}

fn down(at: u64, x: f32) -> AndroidEvent {
    AndroidEvent::Pointer {
        at: HostTime(at),
        phase: PointerPhase::Down,
        points: [x, 2.0],
    }
}

#[test]
fn fresh_down_releases_the_previous_primary_before_selecting_the_next() {
    fresh_down(AndroidInputAdapter::on_touch_batch).unwrap();
}

#[test]
fn seeded_fresh_down_treated_as_secondary_keeps_the_old_primary() {
    assert_eq!(
        fresh_down(|input, batch| {
            if input.active_pointer_id().is_none() {
                input.on_touch_batch(batch);
            }
        }),
        Err((vec![down(100, 7.0)], Some(7)))
    );
}

#[test]
fn seeded_empty_primary_down_releases_the_held_pointer_at_the_batch_time() {
    let mut input = adapter(2.0);
    input.on_touch_batch(&touch(AndroidMotionAction::Down, 100, 7, 100.0));
    assert_eq!(input.drain(), [down(100, 50.0)]);
    input.on_touch_batch(&AndroidTouchBatch {
        action: AndroidMotionAction::Down,
        timestamp_ns: 200,
        history: vec![],
        current: vec![],
    });
    assert_eq!(input.active_pointer_id(), None);
    assert_eq!(
        input.drain(),
        [AndroidEvent::Pointer {
            at: HostTime(200),
            phase: PointerPhase::Cancel,
            points: [50.0, 2.0],
        }]
    );
}

#[test]
fn seeded_replacement_down_cancels_at_the_last_admitted_points() {
    let mut input = adapter(2.0);
    input.on_touch_batch(&touch(AndroidMotionAction::Down, 100, 7, 80.0));
    input.on_touch_batch(&touch(AndroidMotionAction::Move, 110, 7, 100.0));
    assert_eq!(
        input.drain().last(),
        Some(&AndroidEvent::Pointer {
            at: HostTime(110),
            phase: PointerPhase::Move,
            points: [50.0, 2.0],
        })
    );

    let held = KEY_TABLE[0].0;
    let repeated = KEY_TABLE[1].0;
    input.on_key_event(held, AndroidKeyAction::Down, 120);
    assert_eq!(input.drain().len(), 1);
    for pair in 0..(MAX_INPUTS / 2 - 1) {
        let at = 121 + 2 * pair as u64;
        input.on_key_event(repeated, AndroidKeyAction::Down, at);
        input.on_key_event(repeated, AndroidKeyAction::Up, at + 1);
    }
    input.on_key_event(held, AndroidKeyAction::Up, 190);
    input.on_touch_batch(&touch(AndroidMotionAction::Move, 195, 7, 160.0));
    let drained = input.drain();
    assert_eq!(drained.len(), MAX_INPUTS - 1);
    assert!(drained
        .iter()
        .all(|event| matches!(event, AndroidEvent::Key { .. })));

    input.set_density(4.0);
    input.on_touch_batch(&touch(AndroidMotionAction::Down, 200, 8, 120.0));
    assert_eq!(input.active_pointer_id(), Some(8));
    assert_eq!(
        input.drain(),
        [
            AndroidEvent::Pointer {
                at: HostTime(200),
                phase: PointerPhase::Cancel,
                points: [50.0, 2.0],
            },
            AndroidEvent::Pointer {
                at: HostTime(200),
                phase: PointerPhase::Down,
                points: [30.0, 1.0],
            },
        ]
    );
}

#[test]
fn seeded_focus_loss_posts_the_callbacks_wall_time_to_the_mount() {
    let at = HostTime(17);
    let wall = WallTime(1_730_000_000_000_000_023);
    for pause in [false, true] {
        let mut input = adapter(2.0);
        if pause {
            input.set_resumed(false, at, wall);
        } else {
            input.set_window_focused(false, at, wall);
        }
        let mut drained = input.drain();
        assert_eq!(drained.len(), 1);
        let Posted::Focus {
            at: posted_at,
            wall: posted_wall,
            focused,
        } = Posted::from(drained.pop().unwrap())
        else {
            panic!("focus loss did not become a mount focus post");
        };
        assert_eq!((posted_at, posted_wall, focused), (at, wall, false));
    }
}

struct Clocks {
    monotonic: u64,
    boottime: u64,
}

impl AndroidClocks for Clocks {
    fn monotonic_ns(&self) -> u64 {
        self.monotonic
    }

    fn boottime_ns(&self) -> u64 {
        self.boottime
    }
}

struct NoWindow;

impl AndroidSurfaceOps<Recorder> for NoWindow {
    type Window = ();

    fn attach(&mut self, _: &mut Recorder, _: &(), _: [u32; 2]) -> Result<SurfaceId, Refusal> {
        unreachable!()
    }

    fn resize(&mut self, _: &mut Recorder, _: [u32; 2]) -> Result<(), Refusal> {
        unreachable!()
    }

    fn fits(&mut self, _: &mut Recorder, _: [u32; 2]) -> bool {
        unreachable!()
    }

    fn detach(&mut self, _: &mut Recorder) -> Result<Closure, Refusal> {
        unreachable!()
    }

    fn close_lost(&mut self, _: &mut Recorder) {
        unreachable!()
    }
}

fn frame_host<C: AndroidClocks>(
    clocks: C,
    launch: LaunchClock,
) -> AndroidFrameHost<Recorder, Forecast, NoWindow, C> {
    AndroidFrameHost::new(
        Forecast::new(std::num::NonZeroU64::new(16_666_667).unwrap()).unwrap(),
        NoWindow,
        clocks,
        launch,
        AtomicSaveWriter::open(std::env::temp_dir(), "frame-host-clock-test").unwrap(),
        1,
    )
}

#[test]
fn seeded_monotonic_time_cannot_replace_the_frame_hosts_wall_time() {
    let launch = LaunchClock::start(|| (1_730_000_000_000_000_000, 0));
    let host = frame_host(
        Clocks {
            monotonic: 17,
            boottime: 23,
        },
        launch,
    );
    assert_eq!(host.format(), Format::Rgba8Unorm);
    assert_eq!(host.monotonic(), HostTime(17));
    assert_eq!(host.wall(), WallTime(1_730_000_000_000_000_023));
}

/// The Activity launches, Unix time steps back an hour, and both the
/// Activity's callback and the frame host stamp the same boottime. `product`
/// gives the frame host its launch clock from the Activity's and the stepped
/// Unix time and boottime at the frame host's start.
fn wall_after_a_unix_step_back(
    product: impl FnOnce(LaunchClock, u64, u64) -> LaunchClock,
) -> Result<(), (WallTime, WallTime)> {
    let launch = LaunchClock::start(|| (1_730_000_000_000_000_000, 5_000));
    let (unix_now, boot_now) = (1_730_000_000_000_004_000 - 3_600_000_000_000, 9_000);
    let callback = WallTime(launch.wall_at(boot_now));
    let host = frame_host(
        Clocks {
            monotonic: 8_000,
            boottime: boot_now,
        },
        product(launch, unix_now, boot_now),
    );
    (host.wall() == callback)
        .then_some(())
        .ok_or((host.wall(), callback))
}

#[test]
fn frame_host_wall_time_follows_the_activity_launch_across_a_unix_step_back() {
    wall_after_a_unix_step_back(|launch, _, _| launch).unwrap();
}

#[test]
fn seeded_frame_host_sampling_its_own_unix_offset_is_refused() {
    assert_eq!(
        wall_after_a_unix_step_back(|_, unix, boot| LaunchClock::start(|| (unix, boot))),
        Err((
            WallTime(1_730_000_000_000_004_000 - 3_600_000_000_000),
            WallTime(1_730_000_000_000_004_000)
        ))
    );
}

#[cfg(target_os = "linux")]
#[test]
fn platform_clocks_stamp_the_frame_host_in_the_platform_domains() {
    let unix = || {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        since.unwrap().as_nanos() as u64
    };
    let (before_wall, before_input) = (unix(), exact_android_shell::monotonic_ns());
    let host = frame_host(
        exact_game_android::PlatformClocks,
        LaunchClock::for_activity(),
    );
    let (wall, input) = (host.wall(), host.monotonic());
    assert!((before_wall..=unix()).contains(&wall.0), "{wall:?}");
    assert!((before_input..=exact_android_shell::monotonic_ns()).contains(&input.0));
}

#[test]
fn seeded_invalid_pixels_and_stale_save_overwrite_are_refused() {
    assert!(facts_from_holder_pixels(0, 100, 2.0, [0; 4]).is_err());
    assert!(facts_from_holder_pixels(9000, 100, 2.0, [0; 4]).is_err());
    assert!(facts_from_holder_pixels(100, 100, f32::NAN, [0; 4]).is_err());

    // 3. Seed StaleSaveOverwrite: AtomicSaveWriter refuses stale sequence and preserves aside bytes.
    let dir = std::env::temp_dir().join(format!("exact-android-save-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut writer = AtomicSaveWriter::open(&dir, "drift").unwrap();
    writer
        .write_envelope(
            SaveSeq {
                mount_id: 1,
                seq: 2,
            },
            b"save-v2",
            None,
        )
        .unwrap();
    assert_eq!(writer.read_latest().as_deref(), Some(b"save-v2".as_slice()));
    assert!(writer
        .write_envelope(
            SaveSeq {
                mount_id: 1,
                seq: 1
            },
            b"stale-v1",
            None
        )
        .is_err());
    assert_eq!(
        writer.read_latest().as_deref(),
        Some(b"save-v2".as_slice()),
        "stale write must never clobber newer save"
    );
    // Aside preserves refused bytes without changing latest save.
    writer
        .write_envelope(
            SaveSeq {
                mount_id: 1,
                seq: 3,
            },
            b"corrupt-bytes",
            Some(&Refusal("corrupt".into())),
        )
        .unwrap();
    assert_eq!(writer.read_latest().as_deref(), Some(b"save-v2".as_slice()));
    assert!(dir.join("drift.aside-1-3.save").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

fn scratch(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("exact-android-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn seeded_a_delayed_save_of_an_older_mount_cannot_replace_a_newer_mount() {
    let dir = scratch("two-writers");
    let mut first = AtomicSaveWriter::open(&dir, "drift").unwrap();
    let mut second = AtomicSaveWriter::open(&dir, "drift").unwrap();
    let newer = SaveSeq {
        mount_id: 2,
        seq: 1,
    };
    second.write_envelope(newer, b"mount-2", None).unwrap();
    let delayed = SaveSeq {
        mount_id: 1,
        seq: 5,
    };
    assert!(first.write_envelope(delayed, b"mount-1", None).is_err());
    assert_eq!(first.read_latest().as_deref(), Some(b"mount-2".as_slice()));
    let reopened = AtomicSaveWriter::open(&dir, "drift").unwrap();
    assert_eq!(reopened.last_written(), newer);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A legacy pair as an earlier writer left it: opaque bytes in `drift.save`
/// and their number in `drift.seq`. A writer opens over it, and mount 2's
/// delayed first save follows. `hide_sidecar` removes the number first, as
/// a reader that ignored it would see the pair.
fn upgrade(
    label: &str,
    bytes: &[u8],
    number: &str,
    hide_sidecar: bool,
) -> (SaveSeq, Result<(), Refusal>, Option<Vec<u8>>) {
    let dir = scratch(label);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("drift.save"), bytes).unwrap();
    if !hide_sidecar {
        std::fs::write(dir.join("drift.seq"), number).unwrap();
    }
    let mut writer = AtomicSaveWriter::open(&dir, "drift").unwrap();
    assert!(!dir.join("drift.seq").exists() && !dir.join("drift.save").exists());
    let opened = writer.last_written();
    let delayed = SaveSeq {
        mount_id: 2,
        seq: 1,
    };
    let written = writer.write_envelope(delayed, b"mount-2", None);
    let reopened = AtomicSaveWriter::open(&dir, "drift").unwrap();
    assert_eq!(reopened.last_written(), opened.max(delayed));
    let latest = reopened.read_latest();
    let _ = std::fs::remove_dir_all(&dir);
    (opened, written, latest)
}

#[test]
fn a_binary_legacy_save_is_migrated_whole_with_its_number() {
    let bytes = [0x89, 0, 0xff, b'\n', b'9', b':', b'9', b'\n', 0x7f];
    let (opened, written, latest) = upgrade("binary-legacy", &bytes, "3:2\n", false);
    assert_eq!((opened, &written), (SaveSeq { mount_id: 3, seq: 2 }, &Err(Refusal(
        "refused stale save sequence SaveSeq { mount_id: 2, seq: 1 } (newest written is SaveSeq { mount_id: 3, seq: 2 })".into()
    ))));
    assert_eq!(latest, Some(bytes.to_vec()));
}

#[test]
fn a_legacy_save_that_looks_numbered_keeps_its_sidecar_number() {
    for (label, bytes) in [
        ("line-legacy", b"1:1\nlegacy".to_vec()),
        (
            "header-legacy",
            [b"\x89EXSAVE\n".as_slice(), &[9; 16], b"legacy"].concat(),
        ),
    ] {
        let (opened, written, latest) = upgrade(label, &bytes, "4:7\n", false);
        assert_eq!(
            opened,
            SaveSeq {
                mount_id: 4,
                seq: 7
            }
        );
        assert!(written.is_err());
        assert_eq!(latest, Some(bytes));
    }
}

#[test]
fn seeded_a_reader_ignoring_the_legacy_sidecar_accepts_the_delayed_save() {
    let (opened, written, latest) = upgrade("hidden-sidecar", b"1:1\nlegacy", "4:7\n", true);
    assert_eq!((opened, written), (SaveSeq::default(), Ok(())));
    assert_eq!(latest.as_deref(), Some(b"mount-2".as_slice()));
}

#[test]
fn a_legacy_pair_left_by_an_interrupted_migration_is_not_published_twice() {
    let dir = scratch("interrupted-migration");
    std::fs::create_dir_all(&dir).unwrap();
    let pair = |bytes: &[u8], number: &str| {
        std::fs::write(dir.join("drift.save"), bytes).unwrap();
        std::fs::write(dir.join("drift.seq"), number).unwrap();
    };
    pair(b"legacy", "4:7\n");
    let migrated = AtomicSaveWriter::open(&dir, "drift").unwrap();
    // The pair was published, then its removal did not happen.
    pair(b"legacy", "4:7\n");
    let reopened = AtomicSaveWriter::open(&dir, "drift").unwrap();
    assert_eq!(reopened.last_written(), migrated.last_written());
    assert_eq!(
        reopened.read_latest().as_deref(),
        Some(b"legacy".as_slice())
    );
    // An earlier writer ran again and left a newer pair.
    pair(b"newer legacy", "5:1\n");
    let newer = AtomicSaveWriter::open(&dir, "drift").unwrap();
    assert_eq!(
        newer.last_written(),
        SaveSeq {
            mount_id: 5,
            seq: 1
        }
    );
    assert_eq!(
        newer.read_latest().as_deref(),
        Some(b"newer legacy".as_slice())
    );
    assert!(!dir.join("drift.seq").exists() && !dir.join("drift.save").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

fn crossing_pointer(id: i32, phase: Phase, at_ns: u64, primary: bool) -> Input {
    Input::Pointer(PointerSample {
        id,
        phase,
        at_ns,
        x_px: 10.0 * id as f32,
        y_px: 4.0,
        density: 2.0,
        primary,
    })
}

/// Pointer 7 is held, finger 8's further down is refused for room, 7 lifts
/// and the frame drains; then finger 9 touches while 8 is still down, which
/// Android sends as a further finger's down. `convey` is what reaches the game.
fn secondary_after_a_refused_down(
    convey: impl Fn(Input) -> Input,
) -> Result<(), (Vec<AndroidEvent>, Option<i32>)> {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    assert!(main.lifecycle(Lifecycle::Resume, 1, 1));
    assert!(main.lifecycle(Lifecycle::WindowFocus(true), 2, 2));
    let mut game = AndroidInputAdapter::new(1.0);
    let mut observed = Vec::new();
    let mut deliver = |frame: &mut FrameHandle<()>| {
        for input in frame.drain().inputs {
            game.on_shell_input(convey(input));
        }
        observed.extend(game.drain());
        game.active_pointer_id()
    };
    deliver(&mut frame);
    let (code, name) = KEY_TABLE[0];
    let key = |phase, at_ns| {
        Input::Key(KeySample {
            device: 1,
            code,
            scan_code: 30,
            phase,
            at_ns,
            repeat_count: 0,
        })
    };
    assert!(main.input(crossing_pointer(7, Phase::Down, 10, true)));
    for pair in 0..31 {
        assert!(main.input(key(Phase::Down, 20 + 2 * pair)));
        assert!(main.input(key(Phase::Up, 21 + 2 * pair)));
    }
    assert!(!main.input(crossing_pointer(8, Phase::Down, 90, false)));
    assert!(main.input(crossing_pointer(7, Phase::Up, 91, false)));
    deliver(&mut frame);
    assert!(main.input(crossing_pointer(9, Phase::Down, 100, false)));
    assert!(main.input(crossing_pointer(9, Phase::Move, 110, false)));
    let active = deliver(&mut frame);

    let pointer = |at, phase| AndroidEvent::Pointer {
        at: HostTime(at),
        phase,
        points: [35.0, 2.0],
    };
    let keys = (0..31).flat_map(|pair| {
        [true, false].map(|down| AndroidEvent::Key {
            at: HostTime(20 + 2 * pair + u64::from(!down)),
            code: name,
            down,
        })
    });
    let expected: Vec<_> = std::iter::once(pointer(10, PointerPhase::Down))
        .chain(keys)
        .chain([pointer(91, PointerPhase::Up)])
        .collect();
    if (&observed, active) == (&expected, None) {
        Ok(())
    } else if observed.starts_with(&expected) {
        Err((observed.split_off(expected.len()), active))
    } else {
        Err((observed, active))
    }
}

#[test]
fn a_further_finger_after_the_primary_lifts_stays_out_of_the_world() {
    secondary_after_a_refused_down(|input| input).unwrap();
}

#[test]
fn seeded_crossing_every_down_as_a_gesture_start_is_refused() {
    let erased = secondary_after_a_refused_down(|input| match input {
        Input::Pointer(sample) if sample.phase == Phase::Down => Input::Pointer(PointerSample {
            primary: true,
            ..sample
        }),
        input => input,
    });
    let pointer = |at, phase, x| AndroidEvent::Pointer {
        at: HostTime(at),
        phase,
        points: [x, 2.0],
    };
    assert_eq!(
        erased,
        Err((
            vec![
                pointer(100, PointerPhase::Down, 45.0),
                pointer(110, PointerPhase::Move, 45.0)
            ],
            Some(9)
        ))
    );
}

#[test]
fn seeded_an_empty_cancel_releases_the_held_pointer_at_the_batch_time() {
    let mut input = adapter(2.0);
    input.on_touch_batch(&touch(AndroidMotionAction::Down, 100, 7, 100.0));
    assert_eq!(input.drain(), [down(100, 50.0)]);
    input.on_touch_batch(&AndroidTouchBatch {
        action: AndroidMotionAction::Cancel,
        timestamp_ns: 200,
        history: vec![],
        current: vec![],
    });
    assert_eq!(input.active_pointer_id(), None);
    assert_eq!(
        input.drain(),
        [AndroidEvent::Pointer {
            at: HostTime(200),
            phase: PointerPhase::Cancel,
            points: [50.0, 2.0],
        }]
    );
    input.on_shell_input(crossing_pointer(3, Phase::Down, 300, true));
    input.on_shell_input(Input::Cancel { at_ns: 310 });
    assert_eq!(
        input.drain()[1],
        AndroidEvent::Pointer {
            at: HostTime(310),
            phase: PointerPhase::Cancel,
            points: [15.0, 2.0],
        }
    );
}

#[test]
fn seeded_input_while_paused_is_refused_and_a_down_after_focus_returns_is_admitted() {
    let mut input = adapter(2.0);
    let (code, name) = KEY_TABLE[0];
    input.set_resumed(false, HostTime(10), WallTime(1010));
    input.on_key_event(code, AndroidKeyAction::Down, 20);
    input.on_touch_batch(&touch(AndroidMotionAction::Down, 30, 7, 100.0));
    assert_eq!((input.active_holds(), input.active_pointer_id()), (0, None));
    input.set_resumed(true, HostTime(40), WallTime(1040));
    input.on_key_event(code, AndroidKeyAction::Down, 50);
    let focus = |at, focused| AndroidEvent::Focus {
        at: HostTime(at),
        wall: WallTime(1000 + at),
        focused,
    };
    assert_eq!(
        input.drain(),
        [
            focus(10, false),
            focus(40, true),
            AndroidEvent::Key {
                at: HostTime(50),
                code: name,
                down: true,
            }
        ]
    );
}

#[test]
fn seeded_alternating_focus_while_stalled_keeps_the_mount_bound() {
    let focus = |n: u64| AndroidEvent::Focus {
        at: HostTime(n),
        wall: WallTime(1000 + n),
        focused: n.is_multiple_of(2),
    };
    for callbacks in [66_u64, 67] {
        let mut input = adapter(1.0);
        for n in 1..=callbacks {
            input.set_window_focused(n.is_multiple_of(2), HostTime(n), WallTime(1000 + n));
        }
        let first = input.drain();
        assert_eq!(
            first,
            (1..=MAX_INPUTS as u64 + 1).map(focus).collect::<Vec<_>>()
        );
        // The gain at 66 waits with both stamps; a loss at 67 withdraws it,
        // and the world, still unfocused, admits no down until focus returns.
        let (code, name) = KEY_TABLE[0];
        input.on_key_event(code, AndroidKeyAction::Down, 70);
        let key = AndroidEvent::Key {
            at: HostTime(70),
            code: name,
            down: true,
        };
        if callbacks == 66 {
            assert_eq!(input.drain(), [focus(66), key]);
        } else {
            assert_eq!(input.drain(), []);
            input.set_window_focused(true, HostTime(80), WallTime(1080));
            assert_eq!(input.drain(), [focus(80)]);
        }
    }
}

/// Records each surface operation the mount asks of the frame host.
struct RecordingSurface(Rc<RefCell<Vec<String>>>);

impl AndroidSurfaceOps<Recorder> for RecordingSurface {
    type Window = ();

    fn attach(&mut self, _: &mut Recorder, _: &(), pixels: [u32; 2]) -> Result<SurfaceId, Refusal> {
        self.0.borrow_mut().push(format!("attach {pixels:?}"));
        Ok(SurfaceId(1))
    }

    fn resize(&mut self, _: &mut Recorder, pixels: [u32; 2]) -> Result<(), Refusal> {
        self.0.borrow_mut().push(format!("resize {pixels:?}"));
        Ok(())
    }

    fn fits(&mut self, _: &mut Recorder, _: [u32; 2]) -> bool {
        true
    }

    fn detach(&mut self, _: &mut Recorder) -> Result<Closure, Refusal> {
        self.0.borrow_mut().push("detach".into());
        Ok(Closure::Released)
    }

    fn close_lost(&mut self, _: &mut Recorder) {
        self.0.borrow_mut().push("lost".into());
    }
}

/// A world whose save names its count and the wall time it was given.
struct Saving(u32);

impl World<AndroidEvent> for Saving {
    fn shaders(&mut self, _: Format, _: u32, _: &mut RegisterBundle<'_>) -> Result<(), Refusal> {
        Ok(())
    }

    fn view(&mut self, facts: ViewFacts) -> Result<[u32; 2], Refusal> {
        facts.pixels()
    }

    fn admit(&mut self, _: WorldInput<'_, AndroidEvent>) -> Result<(), Refusal> {
        Ok(())
    }

    fn frame(&mut self, _: FrameClock, _: &mut Frame) -> Result<FrameAnswer, Failed> {
        unreachable!("a stopped mount takes no frame")
    }

    fn record(&mut self, _: &mut String) -> Result<RecordAnswer, Refusal> {
        unreachable!("a stopped mount reads no record")
    }

    fn state(&mut self, _: Event, _: WallTime) -> Result<(), Refusal> {
        Ok(())
    }

    fn pressure(&mut self, _: Level, _: Level) {}

    fn replies(&mut self, _: &[Reply]) {}

    fn save(&mut self, at: WallTime) -> Result<Vec<u8>, Refusal> {
        self.0 += 1;
        Ok(format!("save {} at {}", self.0, at.0).into_bytes())
    }
}

type Host = AndroidFrameHost<Recorder, Forecast, RecordingSurface, Clocks>;

/// The mount stops, then loses focus through the adapter; each saves through
/// the frame host. `wrap` is the frame host the mount drives. The result is
/// what a reopened writer reads.
fn mount_saves<H: FrameHost<Recorder, Window = ()>>(
    label: &str,
    wrap: impl FnOnce(Host) -> H,
) -> (SaveSeq, Option<Vec<u8>>, Vec<String>) {
    let dir = scratch(label);
    let surface = Rc::new(RefCell::new(Vec::new()));
    let host = AndroidFrameHost::new(
        Forecast::new(std::num::NonZeroU64::new(16_666_667).unwrap()).unwrap(),
        RecordingSurface(surface.clone()),
        Clocks {
            monotonic: 5,
            boottime: 7,
        },
        LaunchClock::start(|| (1_000, 0)),
        AtomicSaveWriter::open(&dir, "drift").unwrap(),
        9,
    );
    let (mut handle, notices) = exact_game_mount::channel::<AndroidEvent, ()>();
    let mut mount = Mount::open(
        wrap(host),
        Recorder::new(7, Capabilities(0)),
        notices,
        Launch {
            make: |_: &str, _: Option<&[u8]>, _| {
                Ok(Made::Ready {
                    world: Box::new(Saving(0)),
                    occupancy: Occupancy::default(),
                })
            },
            args: "{}",
            at: WallTime(1_000),
            kept: None,
            window: (),
            facts: ViewFacts {
                points: [64.0, 40.0],
                scale: 2.0,
                safe: [0.0; 4],
            },
        },
    )
    .unwrap()
    .expect("live mount");
    let bound = std::time::Duration::from_secs(1);
    handle.stop(WallTime(1_010)).unwrap();
    assert!(matches!(mount.turn(bound).unwrap(), Turn::Wait(_)));
    let mut input = adapter(2.0);
    input.set_window_focused(false, HostTime(20), WallTime(1_020));
    for event in input.drain() {
        handle.input(Posted::from(event)).unwrap();
    }
    assert!(matches!(mount.turn(bound).unwrap(), Turn::Wait(_)));
    let reopened = AtomicSaveWriter::open(&dir, "drift").unwrap();
    let saved = (reopened.last_written(), reopened.read_latest());
    drop(mount);
    let _ = std::fs::remove_dir_all(&dir);
    let operations = surface.borrow().clone();
    (saved.0, saved.1, operations)
}

#[test]
fn seeded_the_mount_saves_through_the_frame_hosts_numbered_envelope() {
    let (number, bytes, operations) = mount_saves("mount-saves", |host| host);
    assert_eq!(
        number,
        SaveSeq {
            mount_id: 9,
            seq: 2
        }
    );
    assert_eq!(bytes.as_deref(), Some(b"save 2 at 1020".as_slice()));
    assert_eq!(operations, ["attach [128, 80]", "detach"]);
}

/// Delegates every operation but `envelope`, which stores nothing.
struct NoSave(Host);

impl FrameHost<Recorder> for NoSave {
    type Executor = Forecast;
    type Window = ();

    fn executor(&mut self) -> &mut Forecast {
        self.0.executor()
    }

    fn format(&self) -> Format {
        self.0.format()
    }

    fn monotonic(&self) -> HostTime {
        self.0.monotonic()
    }

    fn wall(&self) -> WallTime {
        self.0.wall()
    }

    fn attach(&mut self, d: &mut Recorder, w: &(), pixels: [u32; 2]) -> Result<SurfaceId, Refusal> {
        self.0.attach(d, w, pixels)
    }

    fn resize(&mut self, d: &mut Recorder, pixels: [u32; 2]) -> Result<(), Refusal> {
        self.0.resize(d, pixels)
    }

    fn fits(&mut self, d: &mut Recorder, pixels: [u32; 2]) -> bool {
        self.0.fits(d, pixels)
    }

    fn detach(&mut self, d: &mut Recorder) -> Result<Closure, Refusal> {
        self.0.detach(d)
    }

    fn close_lost(&mut self, d: &mut Recorder) {
        self.0.close_lost(d)
    }

    fn envelope(&mut self, _: &[u8], _: Option<&Refusal>) -> Result<(), Refusal> {
        Ok(())
    }

    fn output(&mut self, value: Output) {
        self.0.output(value)
    }
}

#[test]
fn seeded_a_frame_host_storing_no_envelope_loses_the_mounts_saves() {
    let (number, bytes, _) = mount_saves("mount-no-save", NoSave);
    assert_eq!((number, bytes), (SaveSeq::default(), None));
}

#[derive(Clone, Copy, Debug)]
enum Platform {
    Resume,
    WindowFocus,
}

/// The platform reports `order`, with a down and an up after the first
/// callback and a down after the second. `assumed` is a callback the adapter
/// treats as observed before any arrives.
fn startup_order(order: [Platform; 2], assumed: Option<Platform>) -> Result<(), Vec<AndroidEvent>> {
    let mut input = AndroidInputAdapter::new(2.0);
    let observe = |input: &mut AndroidInputAdapter, callback, at| match callback {
        Platform::Resume => input.set_resumed(true, HostTime(at), WallTime(at)),
        Platform::WindowFocus => input.set_window_focused(true, HostTime(at), WallTime(at)),
    };
    if let Some(callback) = assumed {
        observe(&mut input, callback, 0);
    }
    observe(&mut input, order[0], 10);
    input.on_touch_batch(&touch(AndroidMotionAction::Down, 20, 7, 100.0));
    input.on_touch_batch(&touch(AndroidMotionAction::Up, 25, 7, 100.0));
    observe(&mut input, order[1], 30);
    input.on_touch_batch(&touch(AndroidMotionAction::Down, 40, 7, 100.0));
    let drained = input.drain();
    (drained == [down(40, 50.0)]).then_some(()).ok_or(drained)
}

#[test]
fn a_down_waits_for_both_platform_focus_callbacks_in_either_order() {
    startup_order([Platform::Resume, Platform::WindowFocus], None).unwrap();
    startup_order([Platform::WindowFocus, Platform::Resume], None).unwrap();
}

#[test]
fn seeded_platform_focus_assumed_at_construction_admits_an_early_down() {
    let up = AndroidEvent::Pointer {
        at: HostTime(25),
        phase: PointerPhase::Up,
        points: [50.0, 2.0],
    };
    let early = Err(vec![down(20, 50.0), up, down(40, 50.0)]);
    let order = [Platform::Resume, Platform::WindowFocus];
    assert_eq!(startup_order(order, Some(Platform::WindowFocus)), early);
    let reversed = [Platform::WindowFocus, Platform::Resume];
    assert_eq!(startup_order(reversed, Some(Platform::Resume)), early);
}

fn focused_crossing() -> (MainHandle<()>, FrameHandle<()>, AndroidInputAdapter) {
    let (main, frame) = ShellCrossing::<()>::new().split();
    assert!(main.lifecycle(Lifecycle::Resume, 1, 1));
    assert!(main.lifecycle(Lifecycle::WindowFocus(true), 2, 2));
    (main, frame, AndroidInputAdapter::new(1.0))
}

/// Keyboards 1 and 2 both hold the first mapped key; 1 releases, then 2.
/// `convey` is what reaches the game from the crossing.
fn two_keyboards(convey: impl Fn(Input) -> Input) -> Result<(), Vec<AndroidEvent>> {
    let (main, mut frame, mut game) = focused_crossing();
    let (code, name) = KEY_TABLE[0];
    let mut observed = Vec::new();
    for (device, phase, at_ns) in [
        (1, Phase::Down, 10),
        (2, Phase::Down, 20),
        (1, Phase::Up, 30),
        (2, Phase::Up, 40),
    ] {
        let key = KeySample {
            device,
            code,
            scan_code: 30,
            phase,
            at_ns,
            repeat_count: 0,
        };
        assert!(main.input(Input::Key(key)));
        for input in frame.drain().inputs {
            game.on_shell_input(convey(input));
        }
        observed.extend(game.drain());
    }
    let key = |at, down| AndroidEvent::Key {
        at: HostTime(at),
        code: name,
        down,
    };
    let expected = [key(10, true), key(40, false)];
    (observed == expected).then_some(()).ok_or(observed)
}

#[test]
fn a_key_held_by_two_keyboards_is_released_by_the_last() {
    two_keyboards(|input| input).unwrap();
}

#[test]
fn seeded_keys_without_their_keyboard_release_while_another_holds() {
    let (_, name) = KEY_TABLE[0];
    let anonymous = two_keyboards(|input| match input {
        Input::Key(key) => Input::Key(KeySample { device: 0, ..key }),
        input => input,
    });
    let key = |at, down| AndroidEvent::Key {
        at: HostTime(at),
        code: name,
        down,
    };
    assert_eq!(anonymous, Err(vec![key(10, true), key(30, false)]));
}

/// Pointer 7 touches at (10, 20) and Android cancels it at (30, 40).
/// `convey` is what reaches the game from the crossing.
fn canceled_at_its_sample(convey: impl Fn(Input) -> Input) -> Vec<AndroidEvent> {
    let (main, mut frame, mut game) = focused_crossing();
    let sample = |phase, at_ns, x_px, y_px| {
        Input::Pointer(PointerSample {
            id: 7,
            phase,
            at_ns,
            x_px,
            y_px,
            density: 1.0,
            primary: phase == Phase::Down,
        })
    };
    assert!(main.input(sample(Phase::Down, 10, 10.0, 20.0)));
    assert!(main.input(sample(Phase::Cancel, 20, 30.0, 40.0)));
    for input in frame.drain().inputs {
        game.on_shell_input(convey(input));
    }
    game.drain()
}

fn pointer_at(at: u64, phase: PointerPhase, points: [f32; 2]) -> AndroidEvent {
    AndroidEvent::Pointer {
        at: HostTime(at),
        phase,
        points,
    }
}

#[test]
fn a_canceled_contact_reaches_the_game_at_its_cancel_sample() {
    assert_eq!(
        canceled_at_its_sample(|input| input),
        [
            pointer_at(10, PointerPhase::Down, [10.0, 20.0]),
            pointer_at(20, PointerPhase::Cancel, [30.0, 40.0])
        ]
    );
}

#[test]
fn seeded_a_cancel_without_its_sample_reaches_the_game_at_the_old_points() {
    let dropped = canceled_at_its_sample(|input| match input {
        Input::Pointer(sample) if sample.phase == Phase::Cancel => Input::Cancel {
            at_ns: sample.at_ns,
        },
        input => input,
    });
    assert_eq!(
        dropped[1],
        pointer_at(20, PointerPhase::Cancel, [10.0, 20.0])
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "jvm/activity.rs"]
mod activity;

#[test]
fn controller_removal_survives_a_full_adapter_and_does_not_spend_a_key_release() {
    use exact_android_shell::PadAxisSample;
    let mut input = adapter(1.0);
    input.on_key_event(33, AndroidKeyAction::Down, 3);
    for _ in 0..MAX_INPUTS {
        input.on_shell_input(Input::PadAxis(PadAxisSample {
            device: 7,
            axis: 0,
            value: 1.0,
            at_ns: 4,
        }));
    }
    for device in [9, 7, 7] {
        input.on_shell_input(Input::PadRemoved { device, at_ns: 5 });
    }
    input.on_key_event(33, AndroidKeyAction::Up, 6);
    let events = input.drain();
    assert_eq!(events.len(), MAX_INPUTS);
    assert_eq!(
        events[MAX_INPUTS - 2],
        AndroidEvent::PadRemoved {
            device: 7,
            at: HostTime(5)
        }
    );
    assert_eq!(
        events[MAX_INPUTS - 1],
        AndroidEvent::Key {
            at: HostTime(6),
            code: "KeyE",
            down: false
        }
    );
    assert_eq!(input.active_holds(), 0);
}
