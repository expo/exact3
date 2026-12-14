//! Hostless W1 safety, input, safe-area, and non-lossy FFI tests (LLP 1225.004 D2-D4).

use exact_apple_world::ffi::{
    exact_world_close, exact_world_frame_count, exact_world_gamepad_axis,
    exact_world_gamepad_button, exact_world_gamepad_left, exact_world_gamepad_ready,
    exact_world_key_usage, exact_world_set_pressure, exact_world_set_safe_area,
    exact_world_take_record, hid_usage_to_w3c_code, ExactWorldHandle,
};
use exact_apple_world::{
    AppleDeviceEvent, AppleWindow, RenderedWorld, Sides, WorldSession, WorldSurface,
    MAX_RECORD_BYTES,
};
use exact_game_core::{
    data, Camera, Game, Identity, Input, Lens, Registration, Sim, ViewTick, World,
};
use exact_game_host::{Made, Refusal, WallTime};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn fixture(
    args: &str,
    kept: Option<&[u8]>,
    at: WallTime,
    sides: Sides,
) -> Result<Made<AppleDeviceEvent>, Refusal> {
    (exact_apple_world::hosted::FIXTURE.make)(args, kept, at, sides)
}

exact_apple_world::world_table! {
    "world" => fixture,
}

const SAFETY_IDENTITY: Identity = Identity {
    logic: 0x1225_0004,
    content: 1,
};

struct Counters {
    signals: AtomicUsize,
    releases: AtomicUsize,
}

impl Counters {
    fn new() -> Self {
        Self {
            signals: AtomicUsize::new(0),
            releases: AtomicUsize::new(0),
        }
    }
    fn context(&self) -> usize {
        (self as *const Self) as usize
    }
    fn released(&self) -> bool {
        until(|| (self.releases.load(Ordering::SeqCst) == 1).then_some(())).is_some()
    }
}

extern "C" fn on_signal(ctx: usize) {
    let counters = unsafe { &*(ctx as *const Counters) };
    counters.signals.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn on_release(ctx: usize) {
    let counters = unsafe { &*(ctx as *const Counters) };
    counters.releases.fetch_add(1, Ordering::SeqCst);
}

fn until<T>(mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn mount(name: &[u8], pixels: [u32; 2], scale: f32, counters: &Counters) -> *mut ExactWorldHandle {
    unsafe {
        exact_world_mount(
            name.as_ptr(),
            name.len(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            pixels[0],
            pixels[1],
            scale,
            counters.context(),
            Some(on_signal),
            Some(on_release),
        )
    }
}

fn take_record(handle: *mut ExactWorldHandle) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
    (n > 0).then(|| String::from_utf8(buf[..n].to_vec()).unwrap())
}

#[test]
fn c_abi_short_record_buffer_preserves_unread_record_for_retry() {
    let counters = Counters::new();
    let handle = mount(b"world", [320, 240], 2.0, &counters);
    assert!(!handle.is_null());

    assert!(
        until(|| (unsafe { exact_world_frame_count(handle) } >= 1).then_some(())).is_some(),
        "world must render initial frame"
    );

    let mut tiny = [0u8; 4];
    assert_eq!(
        unsafe { exact_world_take_record(handle, tiny.as_mut_ptr(), tiny.len()) },
        0
    );

    let preserved =
        until(|| take_record(handle)).expect("preserved record must survive short buffer");
    assert!(preserved.contains(r#""presented":true"#), "{preserved}");

    unsafe { exact_world_close(handle) };
    assert!(counters.released());
}

#[test]
fn c_abi_hid_usage_pressure_validation_and_safe_area_updates() {
    assert_eq!(hid_usage_to_w3c_code(0x08), Some("KeyE"));
    assert_eq!(hid_usage_to_w3c_code(0x2C), Some("Space"));
    assert_eq!(hid_usage_to_w3c_code(0x52), Some("ArrowUp"));
    assert_eq!(hid_usage_to_w3c_code(0xDEAD), None);

    let counters = Counters::new();
    let handle = mount(b"world", [390, 844], 3.0, &counters);
    assert!(!handle.is_null());
    let _ = until(|| take_record(handle)).expect("initial record");

    unsafe {
        assert!(exact_world_set_pressure(handle, 0, 0));
        assert!(exact_world_set_pressure(handle, 2, 1));
        assert!(exact_world_set_pressure(handle, 3, 3));
        assert!(!exact_world_set_pressure(handle, 4, 0));
        assert!(!exact_world_set_pressure(handle, 0, 4));

        exact_world_set_safe_area(handle, 47.0, 0.0, 34.0, 0.0);
        assert!(exact_world_key_usage(handle, 0x08, true, 1.0));
        assert!(exact_world_key_usage(handle, 0x08, false, 1.1));
        assert!(!exact_world_key_usage(handle, 0xFFFF, true, 1.2));
        let mut enabled = true;
        assert!(exact_world_gamepad_ready(handle, &mut enabled));
        assert!(!enabled);
        assert!(!exact_world_gamepad_left(handle, 0, 1.3));
        assert!(!exact_world_gamepad_button(handle, 0, 0, true, 1.3));
        assert!(!exact_world_gamepad_button(handle, 0, 0, false, 1.4));
        assert!(!exact_world_gamepad_axis(handle, 0, 0, 0.75, 1.6));
    }

    unsafe { exact_world_close(handle) };
    assert!(counters.released());
}

struct OversizedCameraWorld;
impl Game for OversizedCameraWorld {
    type Args = ();
    fn registration() -> Registration {
        Registration::new()
    }
    fn setup(_: &mut World, _: &()) {}
    fn tick(_: &mut World, _: &Input, _: &()) {}
    fn view(_: &exact_game_core::Read, view: &mut ViewTick) {
        view.camera(Camera::new(
            exact_game_core::math::Pose::IDENTITY,
            Lens::orthographic(4.0),
        ));
    }
}

struct OversizedSurface;
impl WorldSurface for OversizedSurface {
    fn command_topic(&self) -> &str {
        "world.cmd"
    }
    fn record(&mut self, _sim: &Sim) -> Option<String> {
        Some(format!(r#"{{"pad":"{}"}}"#, "x".repeat(MAX_RECORD_BYTES)))
    }
}

#[test]
fn oversized_hud_record_surfaces_explicit_refusal_without_firing_terminal_fault_sink() {
    let faults = Arc::new(Mutex::new(Vec::<String>::new()));
    let f = Arc::clone(&faults);
    let sides = Sides::new(Arc::new(|| {})).with_fault_sink(Arc::new(move |why| {
        f.lock().unwrap().push(why.to_string());
    }));
    let facts = exact_game_host::ViewFacts {
        points: [64.0, 64.0],
        scale: 1.0,
        safe: [0.0; 4],
    };
    let make_sides = sides.clone();
    let session = WorldSession::start_rendered(
        "oversized",
        AppleWindow::Headless,
        facts,
        sides,
        None,
        move |_args, kept, at| {
            let mut session = exact_game_session::Session::new(0, 0);
            session
                .make(|| {
                    Ok(exact_game_session::Origin::of::<OversizedCameraWorld>(
                        SAFETY_IDENTITY,
                        data::encode(&()),
                        1,
                        |_| {},
                    ))
                })
                .map_err(|why| Refusal(why.to_string()))?;
            let hosted = exact_game_hosted::HostedWorld::new(session, None)?;
            RenderedWorld::from_hosted_with_surface(hosted, OversizedSurface, make_sides, kept, at)
        },
    )
    .unwrap();
    let refusal = until(|| session.take_refusal()).expect("oversized record must surface Refusal");
    assert!(
        refusal.0.contains("exceeds"),
        "expected oversize refusal, got: {}",
        refusal.0
    );
    assert!(
        faults.lock().unwrap().is_empty(),
        "recoverable refusal must not fire terminal fault sink: {:?}",
        faults.lock().unwrap()
    );
    assert!(!session.ended());
    session.close();
}

#[test]
fn safe_area_insets_reach_world_view_facts_and_survive_resize() {
    let seen_safe = Arc::new(Mutex::new(Vec::<[f32; 4]>::new()));
    let seen_c = Arc::clone(&seen_safe);

    struct SafeObserver {
        seen: Arc<Mutex<Vec<[f32; 4]>>>,
    }
    impl exact_game_host::World<AppleDeviceEvent> for SafeObserver {
        fn shaders(
            &mut self,
            _format: exact_game_host::Format,
            _generation: u32,
            _register: &mut exact_game_host::RegisterBundle<'_>,
        ) -> Result<(), Refusal> {
            Ok(())
        }
        fn view(&mut self, facts: exact_game_host::ViewFacts) -> Result<[u32; 2], Refusal> {
            self.seen.lock().unwrap().push(facts.safe);
            facts.pixels()
        }
        fn admit(
            &mut self,
            _input: exact_game_host::Input<'_, AppleDeviceEvent>,
        ) -> Result<(), Refusal> {
            Ok(())
        }
        fn frame(
            &mut self,
            _clock: exact_game_host::FrameClock,
            _out: &mut exact_game_host::Frame,
        ) -> Result<exact_game_host::FrameAnswer, exact_game_host::Failed> {
            Ok(exact_game_host::FrameAnswer {
                next: exact_game_host::Next::Rest,
                inputs: exact_game_host::Counts::default(),
                occupancy: exact_game_host::Occupancy::default(),
                picture: None,
                max_hz: std::num::NonZeroU32::new(60).unwrap(),
            })
        }
        fn record(&mut self, _out: &mut String) -> Result<exact_game_host::RecordAnswer, Refusal> {
            Ok(exact_game_host::RecordAnswer::default())
        }
        fn state(&mut self, _event: exact_game_host::Event, _at: WallTime) -> Result<(), Refusal> {
            Ok(())
        }
        fn pressure(&mut self, _memory: exact_game_host::Level, _thermal: exact_game_host::Level) {}
        fn replies(&mut self, _replies: &[exact_game_host::Reply]) {}
        fn save(&mut self, _at: WallTime) -> Result<Vec<u8>, Refusal> {
            Ok(Vec::new())
        }
    }

    let sides = Sides::new(Arc::new(|| {}));
    let session = WorldSession::start_rendered(
        "safe-area",
        AppleWindow::Headless,
        exact_game_host::ViewFacts {
            points: [390.0, 844.0],
            scale: 1.0,
            safe: [0.0; 4],
        },
        sides,
        None,
        move |_args, _kept, _at| {
            Ok(Made::Ready {
                world: Box::new(SafeObserver { seen: seen_c }),
                occupancy: exact_game_host::Occupancy::default(),
            })
        },
    )
    .unwrap();

    assert!(until(|| session.ready().then_some(())).is_some());
    assert!(session.set_safe_area([47.0, 0.0, 34.0, 0.0]));
    assert!(
        until(|| {
            seen_safe
                .lock()
                .unwrap()
                .iter()
                .any(|s| *s == [47.0, 0.0, 34.0, 0.0])
                .then_some(())
        })
        .is_some(),
        "safe area update must reach ViewFacts.safe: {:?}",
        seen_safe.lock().unwrap()
    );
    assert_eq!(session.safe_area(), [47.0, 0.0, 34.0, 0.0]);
    assert!(session.resize([844, 390], 2.0));
    assert_eq!(session.safe_area(), [47.0, 0.0, 34.0, 0.0]);
    session.close();
}

#[cfg(target_os = "macos")]
#[test]
fn greybox_controller_disconnect_releases_only_its_controls_through_the_c_abi() {
    use exact_apple_world::{ffi::mount_in, WorldRow};
    use exact_game_core::InputKind;

    struct Controls;
    impl WorldSurface for Controls {
        fn command_topic(&self) -> &str {
            "controls"
        }

        fn record(&mut self, sim: &Sim) -> Option<String> {
            let (mut jump, mut act, mut moving) = (false, false, false);
            for event in sim.holding() {
                match event.kind {
                    InputKind::Pressed(name) if name == "jump" => jump = true,
                    InputKind::Pressed(name) if name == "act" => act = true,
                    InputKind::Axis(name, axis) if name == "move" => moving = axis != [0.0; 2],
                    _ => {}
                }
            }
            #[cfg(exact_game_two_contacts)]
            {
                let contacts = sim.contact_cancellations().len();
                if contacts > 0 {
                    return Some(format!(r#"{{"jump":{jump},"contacts":{contacts}}}"#));
                }
            }
            Some(format!(
                r#"{{"jump":{jump},"act":{act},"moving":{moving}}}"#
            ))
        }
    }

    let row = WorldRow {
        surface: "greybox",
        make: |_, kept, at, sides| {
            let hosted = exact_game_greybox::hosted_from_args("{}", None)?;
            RenderedWorld::from_hosted_with_surface(hosted, Controls, sides, kept, at)
        },
    };
    // SAFETY: No layer, store or callback is retained. The handle is closed once.
    unsafe {
        let handle = mount_in(
            &[row],
            Some("greybox"),
            None,
            std::ptr::null_mut(),
            [320, 240],
            1.,
            0,
            None,
            None,
        );
        assert!(!handle.is_null());
        let mut enabled = false;
        until(|| exact_world_gamepad_ready(handle, &mut enabled).then_some(())).expect("ready");
        assert!(enabled, "Grey Box accepts pads");
        let expect = |wanted: &str| {
            until(|| take_record(handle).filter(|s| s == wanted))
                .unwrap_or_else(|| panic!("expected {wanted}"));
        };
        assert!(!exact_world_gamepad_button(handle, 0, 17, true, 1.5));
        assert!(!exact_world_gamepad_axis(handle, 0, 6, 0.5, 1.7));
        assert!(!exact_world_gamepad_axis(handle, 0, 0, f32::NAN, 1.8));
        assert!(exact_world_gamepad_button(handle, 7, 0, true, 0.));
        assert!(exact_world_gamepad_axis(handle, 7, 0, 1., 0.));
        assert!(exact_world_gamepad_button(handle, 8, 0, true, 0.));
        assert!(exact_world_key_usage(handle, 0x08, true, 0.));
        expect(r#"{"jump":true,"act":true,"moving":true}"#);
        assert!(exact_world_gamepad_left(handle, 7, 0.));
        expect(r#"{"jump":true,"act":true,"moving":false}"#);
        assert!(exact_world_gamepad_left(handle, 8, 0.));
        expect(r#"{"jump":false,"act":true,"moving":false}"#);
        assert!(exact_world_gamepad_button(handle, 7, 0, true, 0.));
        assert!(exact_world_key_usage(handle, 0x08, false, 0.));
        expect(r#"{"jump":true,"act":false,"moving":false}"#);
        #[cfg(exact_game_two_contacts)]
        {
            use exact_apple_world::ffi::{exact_world_contact, exact_world_set_focus};
            let down = |slot| exact_world_contact(handle, slot, 0, 10., 20., 0.);
            assert!(down(0) && down(1));
            expect(r#"{"jump":true,"contacts":2}"#);
            assert!(exact_world_gamepad_left(handle, 7, 0.));
            expect(r#"{"jump":false,"contacts":2}"#);
            assert!(exact_world_set_focus(handle, false));
            assert!(!down(0));
            expect(r#"{"jump":false,"act":false,"moving":false}"#);
            assert!(exact_world_set_focus(handle, true));
            assert!(down(0) && down(1));
            expect(r#"{"jump":false,"contacts":2}"#);
        }
        exact_world_close(handle);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn swift_controller_snapshots_follow_mount_and_view_lifetimes() {
    use std::process::Command;

    let exe = std::env::temp_dir().join(format!("world-gamepads-{}", std::process::id()));
    let build = Command::new("xcrun")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "swiftc",
            "-parse-as-library",
            "-enable-actor-data-race-checks",
            "-swift-version",
            "5",
            "swift/WorldGamepads.swift",
            "tests/swift/WorldGamepadsTests.swift",
            "-o",
        ])
        .arg(&exe)
        .status()
        .expect("compile Swift controller test");
    assert!(build.success());
    let run = Command::new(&exe)
        .status()
        .expect("run controller snapshots");
    std::fs::remove_file(exe).unwrap();
    assert!(run.success());
}

#[test]
fn restored_bindings_decide_opt_in_and_wake_an_otherwise_silent_mount() {
    use exact_game_core::Player;
    use exact_game_host::{ViewFacts, World as _};
    use exact_game_hosted::HostedWorld;
    use exact_game_session::{Bindings, Origin, Session};
    use std::sync::mpsc;

    fn quiet_world(enabled: bool) -> HostedWorld {
        let mut session = Session::new(0, 0);
        session
            .make(|| {
                Ok(Origin::of::<OversizedCameraWorld>(
                    SAFETY_IDENTITY,
                    data::encode(&()),
                    1,
                    |_| {},
                ))
            })
            .unwrap();
        let mut bindings = Bindings::new();
        if enabled {
            bindings
                .bind_action(Player(0), "jump", "GamepadSouth")
                .unwrap();
        }
        session.devices(bindings).unwrap();
        HostedWorld::new(session, None)
            .unwrap()
            .with_record(|_| None)
    }

    for enabled in [true, false] {
        let kept = quiet_world(enabled).save(WallTime(0)).unwrap();
        let (wake, signals) = mpsc::channel();
        let sides = Sides::new(Arc::new(move || {
            let _ = wake.send(());
        }));
        let given = sides.clone();
        let mount = WorldSession::start_rendered(
            "quiet",
            AppleWindow::Headless,
            ViewFacts {
                points: [64.0; 2],
                scale: 1.0,
                safe: [0.0; 4],
            },
            sides,
            Some(kept),
            move |_, kept, at| {
                (given.wake)();
                RenderedWorld::from_hosted(quiet_world(!enabled), given, kept, at)
            },
        )
        .unwrap();
        signals
            .recv_timeout(Duration::from_secs(3))
            .expect("construction wake");
        if enabled {
            signals
                .recv_timeout(Duration::from_secs(3))
                .expect("ready wake");
        }
        until(|| mount.ready().then_some(())).expect("mount ready");
        assert_eq!(mount.refusal(), None);
        assert_eq!(mount.wants_gamepad(), enabled);
        mount.close();
    }
}
