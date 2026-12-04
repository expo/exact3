//! Build-host verification tests for `game/android` (LLP 1183.014 N1, N6, N8, N11, S2).

use exact_android_shell::{
    Crossing, InputItem, KeyAction, LaunchInfo, LifecycleKind, PointerPhase, PointerSample,
    PressureLevel, RawViewFacts, ViewInsets, WallClock,
};
use exact_game_android::games::{
    open_game_world, resolve_game_name, vulkan_bundle_asset_path, REGISTERED_GAMES,
};
use exact_game_android::keys::{android_keycode_to_w3c, InputTranslator, TranslatedInput};
use exact_game_android::pump::{to_view_facts, CrossingPump};
use exact_game_android::saves::SaveStore;
use exact_game_core::PointerPhase as EnginePointerPhase;
use exact_game_host::{Refusal, WallTime};
use exact_game_hosted::{At, DeviceEvent, VIEW_ID};
use exact_game_mount::{channel, Forecast, Launch, Mount, Turn};
use exact_gpu_device::{Capabilities, Recorder};
use std::num::NonZeroU64;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("exact-game-android-{label}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn game_registry_defaults_and_refuses_unknown_by_name() {
    assert_eq!(resolve_game_name(None).unwrap(), "drift");
    assert_eq!(resolve_game_name(Some("")).unwrap(), "drift");
    for &name in REGISTERED_GAMES {
        assert_eq!(resolve_game_name(Some(name)).unwrap(), name);
        assert_eq!(
            vulkan_bundle_asset_path(name),
            format!("shaders/{name}.exm")
        );
    }
    let err = resolve_game_name(Some("nonexistent-game")).unwrap_err();
    assert!(
        err.0.contains("nonexistent-game"),
        "refusal must name the unknown game: {}",
        err.0
    );
}

#[test]
fn keycode_table_and_single_pointer_ignore_second_finger() {
    assert_eq!(android_keycode_to_w3c(51), Some("KeyW"));
    assert_eq!(android_keycode_to_w3c(21), Some("ArrowLeft"));
    assert_eq!(android_keycode_to_w3c(62), Some("Space"));
    assert_eq!(android_keycode_to_w3c(111), Some("Escape"));
    assert_eq!(android_keycode_to_w3c(9999), None);

    let mut tr = InputTranslator::new();
    // Primary finger (id 10) down.
    let d1 = tr.translate(
        InputItem::Pointer {
            pointer_id: 10,
            phase: PointerPhase::Down,
            x_px: 300.0,
            y_px: 600.0,
            time_ns: 1_000,
        },
        3.0,
    );
    assert_eq!(
        d1,
        Some(TranslatedInput::Device {
            time_ns: 1_000,
            event: DeviceEvent::Pointer(At {
                view: VIEW_ID,
                at: [300.0, 600.0],
                origin: [0.0, 0.0],
                ratio: 3.0,
                phase: EnginePointerPhase::Down,
            }),
        })
    );

    // Second finger (id 11) down/move/up must be ignored, not merged into pointer 10 (N6).
    assert_eq!(
        tr.translate(
            InputItem::Pointer {
                pointer_id: 11,
                phase: PointerPhase::Down,
                x_px: 900.0,
                y_px: 1200.0,
                time_ns: 1_100,
            },
            3.0,
        ),
        None
    );
    assert_eq!(
        tr.translate(
            InputItem::Pointer {
                pointer_id: 11,
                phase: PointerPhase::Move,
                x_px: 910.0,
                y_px: 1210.0,
                time_ns: 1_200,
            },
            3.0,
        ),
        None
    );
    assert_eq!(
        tr.translate(
            InputItem::Pointer {
                pointer_id: 11,
                phase: PointerPhase::Up,
                x_px: 910.0,
                y_px: 1210.0,
                time_ns: 1_300,
            },
            3.0,
        ),
        None
    );

    // Primary finger still receives its Up cleanly.
    assert!(matches!(
        tr.translate(
            InputItem::Pointer {
                pointer_id: 10,
                phase: PointerPhase::Up,
                x_px: 310.0,
                y_px: 600.0,
                time_ns: 1_400,
            },
            3.0,
        ),
        Some(TranslatedInput::Device {
            time_ns: 1_400,
            event: DeviceEvent::Pointer(At {
                phase: EnginePointerPhase::Up,
                ..
            }),
        })
    ));

    // Repeat key down is suppressed; fresh press/release pass with exact timestamps.
    assert_eq!(
        tr.translate(
            InputItem::Key {
                key_code: 51,
                scan_code: 17,
                action: KeyAction::Down,
                repeat: 2,
                time_ns: 2_000,
            },
            3.0,
        ),
        None
    );
    assert_eq!(
        tr.translate(
            InputItem::Key {
                key_code: 51,
                scan_code: 17,
                action: KeyAction::Down,
                repeat: 0,
                time_ns: 2_100,
            },
            3.0,
        ),
        Some(TranslatedInput::Device {
            time_ns: 2_100,
            event: DeviceEvent::Key("KeyW".into(), true),
        })
    );
}

#[test]
fn save_store_monotonic_rename_and_non_overwriting_set_aside() {
    let dir = temp_dir("saves");
    let mut store1 = SaveStore::open(&dir, "drift").unwrap();
    assert_eq!(store1.mount_number(), 1);
    assert_eq!(store1.load_latest().unwrap(), None);

    let n1 = store1.write_save(b"envelope-1").unwrap();
    assert_eq!((n1.mount, n1.save), (1, 1));
    let n2 = store1.write_save(b"envelope-2").unwrap();
    assert_eq!((n2.mount, n2.save), (1, 2));
    assert_eq!(
        store1.load_latest().unwrap().as_deref(),
        Some(&b"envelope-2"[..])
    );

    // A newer mount advances mount_number; an old writer from mount 1 is refused!
    let mut store2 = SaveStore::open(&dir, "drift").unwrap();
    assert_eq!(store2.mount_number(), 2);
    store2.write_save(b"envelope-mount-2").unwrap();
    assert!(
        store1.write_save(b"stale-write").is_err(),
        "stale mount writer must refuse to overwrite a later save number"
    );
    assert_eq!(
        store2.load_latest().unwrap().as_deref(),
        Some(&b"envelope-mount-2"[..])
    );

    // Two refused envelopes must each be preserved under aside/ without overwriting (A14).
    let a1 = store2
        .set_aside(b"corrupt-a", &Refusal("bad magic".into()))
        .unwrap();
    let a2 = store2
        .set_aside(b"corrupt-b", &Refusal("bad crc".into()))
        .unwrap();
    assert_ne!(a1, a2);
    assert_eq!(std::fs::read(&a1).unwrap(), b"corrupt-a");
    assert_eq!(std::fs::read(&a2).unwrap(), b"corrupt-b");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn crossing_pump_drives_real_drift_mount_and_focus_loss_save() {
    let launch_info = LaunchInfo {
        game_name: Some("drift".into()),
        files_dir: temp_dir("mount").to_string_lossy().into_owned(),
        wall_clock: WallClock::new(1_700_000_000_000_000_000, 1_000_000_000),
    };
    let crossing = Crossing::<()>::new(launch_info.clone(), PressureLevel::Nominal);
    let raw = RawViewFacts {
        width_px: 544,
        height_px: 544,
        density: 2.0,
        safe_insets_px: ViewInsets::default(),
    };
    let win_id = crossing.surface_created((), raw, 1_000_000_000);
    let first = crossing.poll_frame_batch().new_window.unwrap();
    assert_eq!(first.id, win_id);

    let (mut handle, notices) = channel::<DeviceEvent, ()>();
    let forecast = Forecast::new(NonZeroU64::new(16_666_667).unwrap()).unwrap();
    let device = Recorder::new(1, Capabilities::default());
    let launch = Launch {
        make: |args: &str, kept: Option<&[u8]>, at: WallTime| {
            open_game_world("drift", args, kept, at, Vec::new(), None)
        },
        args: "{}",
        at: WallTime(first.wall_time_ns),
        kept: None,
        window: (),
        facts: to_view_facts(first.facts),
    };
    let mut mount = Mount::open(forecast, device, notices, launch)
        .unwrap()
        .expect("Drift must mount cleanly");
    let mut pump = CrossingPump::new(win_id, first.facts.scale);

    // Feed a touch steer and a Resume + Focus(true) then Focus(false) through Crossing.
    crossing.push_lifecycle(LifecycleKind::Resume, 1_016_666_667);
    crossing.set_window_focus(true, 1_016_666_668);
    crossing.push_motion_batch(
        &[],
        &[PointerSample {
            pointer_id: 0,
            phase: PointerPhase::Down,
            x_px: 120.0,
            y_px: 240.0,
            time_ns: 1_016_666_669,
        }],
    );

    // Advance until Drift produces a frame with a picture.
    let mut saw_frame = false;
    for _ in 0..8 {
        pump.pump(&crossing, &mut handle, WallTime(1_700_000_000_050_000_000));
        match mount.turn(Duration::from_millis(100)).unwrap() {
            Turn::Frame(ans) => {
                if ans.picture.is_some() {
                    saw_frame = true;
                    break;
                }
            }
            Turn::Wait(_) => std::thread::sleep(Duration::from_millis(2)),
            Turn::Ended => panic!("unexpected end before first picture"),
        }
    }
    assert!(
        saw_frame,
        "Drift must produce a picture through CrossingPump + Mount"
    );

    // Lose focus -> Mount saves envelope; then Destroy -> clean Turn::Ended.
    crossing.set_window_focus(false, 1_040_000_000);
    crossing.push_lifecycle(LifecycleKind::Destroy, 1_050_000_000);
    pump.pump(&crossing, &mut handle, WallTime(1_700_000_000_050_000_000));
    let mut ended = false;
    for _ in 0..8 {
        if matches!(mount.turn(Duration::from_millis(100)).unwrap(), Turn::Ended) {
            ended = true;
            break;
        }
    }
    assert!(ended, "Destroy through Crossing must end Mount cleanly");
    let _ = std::fs::remove_dir_all(&launch_info.files_dir);
}
