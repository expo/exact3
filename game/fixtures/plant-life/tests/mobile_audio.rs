//! End-to-end live mobile OS audio output tests for Plant Life (`LLP 1227 D4`):
//! - Verifies `hosted_world` exposes an opt-in `AudioPull` output handle.
//! - Exercises real gameplay commands (`act` to plant, `water` to water) and
//!   confirms live finite non-silent stereo PCM through both interleaved
//!   (Android `AAudio`) and planar (Apple `AVAudioSourceNode`) render entry points.
//! - Verifies live hardware sample-rate switching (`48_000 -> 44_100 Hz`) and
//!   Apple `exact_world_audio_*` C ABI end-to-end against `apple_world`.
#![cfg(not(target_arch = "wasm32"))]

use exact_game_host::{
    Format, Frame, FrameClock, HostTime, Input, ViewFacts, World, PAUSE_OS_AUDIO,
};

const PERIOD_NS: u64 = 16_666_667;

#[test]
fn plant_life_hosted_world_emits_audible_stereo_pcm_on_gameplay_and_switches_sample_rate() {
    let mut world = exact_game_plant_life::hosted_world("{}", None)
        .expect("plant-life hosted_world constructs");
    let audio = world
        .audio_output()
        .expect("plant-life hosted_world must attach mobile audio output");

    // Initially unconfigured (0 Hz): zero sound_sink overhead until OS stream opens.
    assert_eq!(audio.active_sample_rate(), 0);

    world
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .expect("shaders");
    world
        .view(ViewFacts {
            points: [390.0, 844.0],
            scale: 2.0,
            safe: [0.0; 4],
        })
        .expect("view");

    // Configure at 48_000 Hz (typical iOS/Android hardware output rate).
    audio.configure(48_000).expect("configure 48 kHz");
    assert_eq!(audio.active_sample_rate(), 48_000);

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let mut step = |tick_idx: u64| {
        world
            .frame(
                FrameClock {
                    began: HostTime(tick_idx * PERIOD_NS),
                    target: HostTime((tick_idx + 1) * PERIOD_NS),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .expect("frame");
    };

    // Boot frame + plant ("act") + water ("water") on the starting garden plot.
    step(0);
    world
        .admit(Input::Post {
            at: HostTime(PERIOD_NS),
            text: "act",
        })
        .expect("post act");
    step(1);
    world
        .admit(Input::Post {
            at: HostTime(2 * PERIOD_NS),
            text: "water",
        })
        .expect("post water");
    for i in 2..8u64 {
        step(i);
    }

    // Pull interleaved stereo PCM (Android AAudio layout).
    let mut interleaved = vec![0.0f32; 2048 * 2];
    let mut peak = 0.0f32;
    for _ in 0..4 {
        assert_eq!(
            audio.render_interleaved_realtime(&mut interleaved, 48_000),
            0
        );
        for &s in &interleaved {
            assert!(s.is_finite(), "audio sample must be finite");
            peak = peak.max(s.abs());
        }
    }
    assert!(
        peak > 1e-3,
        "expected audible Plant Life gameplay audio at 48 kHz, peak={peak}"
    );

    // Pause bit fades smoothly to exact silence.
    audio.set_pause_bit(PAUSE_OS_AUDIO, true);
    let mut left = vec![0.0f32; 512];
    let mut right = vec![0.0f32; 512];
    for _ in 0..3 {
        assert_eq!(
            audio.render_planar_realtime(&mut left, &mut right, 48_000),
            0
        );
    }
    assert!(
        left.iter().chain(right.iter()).all(|&s| s == 0.0),
        "paused Plant Life audio must fade to silence"
    );
    audio.set_pause_bit(PAUSE_OS_AUDIO, false);

    // Hardware route change to 44_100 Hz triggers mismatch, clean reconfigure, and fresh audio.
    assert_eq!(
        audio.render_planar_realtime(&mut left, &mut right, 44_100),
        44_100
    );
    audio.configure(44_100).expect("reconfigure 44.1 kHz");
    assert_eq!(audio.active_sample_rate(), 44_100);

    world
        .admit(Input::Post {
            at: HostTime(9 * PERIOD_NS),
            text: "refill",
        })
        .expect("post refill");
    for i in 8..14u64 {
        step(i);
    }
    let mut peak_44k = 0.0f32;
    for _ in 0..6 {
        assert_eq!(
            audio.render_planar_realtime(&mut left, &mut right, 44_100),
            0
        );
        for (&l, &r) in left.iter().zip(right.iter()) {
            assert!(l.is_finite() && r.is_finite());
            peak_44k = peak_44k.max(l.abs()).max(r.abs());
        }
    }
    assert!(
        peak_44k > 1e-3,
        "expected audible Plant Life audio after 44.1 kHz route switch, peak={peak_44k}"
    );
}

#[cfg(not(target_os = "android"))]
#[test]
fn plant_life_apple_world_exposes_live_audio_through_c_abi() {
    use exact_apple_world::ffi::{
        exact_world_audio_configure, exact_world_audio_release, exact_world_audio_render_planar,
        exact_world_audio_retain, exact_world_close, exact_world_post_message,
        exact_world_take_record, mount_c,
    };
    use exact_apple_world::WorldRow;
    use std::time::{Duration, Instant};

    const TABLE: &[WorldRow] = &[WorldRow {
        surface: "world",
        make: exact_game_plant_life::apple_world,
    }];

    let name = b"world";
    let handle = unsafe {
        mount_c(
            TABLE,
            name.as_ptr(),
            name.len(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            [390, 844],
            2.0,
            0,
            None,
            None,
        )
    };
    assert!(!handle.is_null());

    // Wait for initial Plant Life record and retained audio handle.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut buf = vec![0u8; 65_536];
    let mut got_record = false;
    let mut audio = std::ptr::null_mut();
    while Instant::now() < deadline && (!got_record || audio.is_null()) {
        if !got_record {
            let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
            if n > 0 {
                got_record = true;
            }
        }
        if audio.is_null() {
            audio = unsafe { exact_world_audio_retain(handle) };
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(got_record, "expected initial Plant Life HUD record");
    assert!(
        !audio.is_null(),
        "expected Plant Life apple_world to expose ExactWorldAudioHandle"
    );
    assert!(unsafe { exact_world_audio_configure(audio, 48_000) });

    // Send plant ("act") + water ("water") via C ABI postMessage.
    for cmd in [b"act".as_slice(), b"water".as_slice()] {
        assert!(unsafe { exact_world_post_message(handle, cmd.as_ptr(), cmd.len()) });
    }

    let mut left = vec![0.0f32; 512];
    let mut right = vec![0.0f32; 512];
    let mut peak = 0.0f32;
    let audio_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < audio_deadline && peak < 1e-3 {
        let mismatch = unsafe {
            exact_world_audio_render_planar(
                audio,
                left.as_mut_ptr(),
                right.as_mut_ptr(),
                512,
                48_000,
            )
        };
        assert_eq!(mismatch, 0);
        for (&l, &r) in left.iter().zip(right.iter()) {
            assert!(l.is_finite() && r.is_finite());
            peak = peak.max(l.abs()).max(r.abs());
        }
        if peak < 1e-3 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    assert!(
        peak > 1e-3,
        "expected audible Plant Life stereo PCM over Apple C ABI, peak={peak}"
    );

    unsafe { exact_world_audio_release(audio) };
    unsafe { exact_world_close(handle) };
}
