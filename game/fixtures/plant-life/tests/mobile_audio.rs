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

    fn step(world: &mut exact_game_hosted::HostedWorld, frame: &mut Frame, tick_idx: u64) {
        world
            .frame(
                FrameClock {
                    began: HostTime(tick_idx * PERIOD_NS),
                    target: HostTime((tick_idx + 1) * PERIOD_NS),
                    period: PERIOD_NS,
                },
                frame,
            )
            .expect("frame");
    }

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };

    // Boot frame + plant ("act") + water ("water") on the starting garden plot.
    step(&mut world, &mut frame, 0);
    world
        .admit(Input::Post {
            at: HostTime(PERIOD_NS),
            text: "act",
        })
        .expect("post act");
    step(&mut world, &mut frame, 1);
    world
        .admit(Input::Post {
            at: HostTime(2 * PERIOD_NS),
            text: "water",
        })
        .expect("post water");
    for i in 2..8u64 {
        step(&mut world, &mut frame, i);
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
        step(&mut world, &mut frame, i);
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

    // Same-rate reconnect (44_100 -> 44_100) must reopen Sound with fresh History and stay audible.
    audio
        .configure(44_100)
        .expect("same-rate reconnect 44.1 kHz");
    world
        .admit(Input::Post {
            at: HostTime(15 * PERIOD_NS),
            text: "refill",
        })
        .expect("post refill after reconnect");
    for i in 14..20u64 {
        step(&mut world, &mut frame, i);
    }
    let mut peak_reconnect = 0.0f32;
    for _ in 0..6 {
        assert_eq!(
            audio.render_planar_realtime(&mut left, &mut right, 44_100),
            0
        );
        for (&l, &r) in left.iter().zip(right.iter()) {
            assert!(l.is_finite() && r.is_finite());
            peak_reconnect = peak_reconnect.max(l.abs()).max(r.abs());
        }
    }
    assert!(
        peak_reconnect > 1e-3,
        "expected audible Plant Life audio after same-rate reconnect, peak={peak_reconnect}"
    );

    // Ring-full drop recovery: step > 32 frames without draining, then drain and post a cue.
    for i in 20..60u64 {
        step(&mut world, &mut frame, i);
    }
    for _ in 0..16 {
        assert_eq!(
            audio.render_planar_realtime(&mut left, &mut right, 44_100),
            0
        );
    }
    world
        .admit(Input::Post {
            at: HostTime(61 * PERIOD_NS),
            text: "refill",
        })
        .expect("post refill after ring overflow");
    for i in 60..66u64 {
        step(&mut world, &mut frame, i);
    }
    let mut peak_after_drop = 0.0f32;
    for _ in 0..8 {
        assert_eq!(
            audio.render_planar_realtime(&mut left, &mut right, 44_100),
            0
        );
        for (&l, &r) in left.iter().zip(right.iter()) {
            assert!(l.is_finite() && r.is_finite());
            peak_after_drop = peak_after_drop.max(l.abs()).max(r.abs());
        }
    }
    assert!(
        peak_after_drop > 1e-3,
        "expected audible Plant Life audio after full-ring drop, peak={peak_after_drop}"
    );
}

#[cfg(not(target_os = "android"))]
#[test]
fn plant_life_apple_world_publishes_audio_side_channel_and_renders_planar_pcm() {
    use exact_apple_world::Sides;
    use exact_game_host::{Made, WallTime};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let wakes = Arc::new(AtomicUsize::new(0));
    let wake_count = Arc::clone(&wakes);
    let sides = Sides::new(Arc::new(move || {
        wake_count.fetch_add(1, Ordering::SeqCst);
    }));
    let audio_slot = Arc::clone(&sides.audio);

    let made = exact_game_plant_life::apple_world("{}", None, WallTime(0), sides)
        .expect("plant-life apple_world constructs");
    let Made::Ready { mut world, .. } = made else {
        panic!("expected Made::Ready for fresh Plant Life apple_world");
    };

    // RenderedWorld::build must publish the AudioPull node into Sides::audio and wake main.
    assert!(
        wakes.load(Ordering::SeqCst) >= 1,
        "apple_world must wake host when audio attaches"
    );
    let audio = audio_slot
        .lock()
        .unwrap()
        .as_ref()
        .cloned()
        .expect("apple_world must publish Plant Life AudioPull into Sides::audio");

    audio.configure(48_000).expect("configure 48 kHz");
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

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    world
        .frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(PERIOD_NS),
                period: PERIOD_NS,
            },
            &mut frame,
        )
        .expect("boot frame");
    world
        .admit(Input::Post {
            at: HostTime(PERIOD_NS),
            text: "act",
        })
        .expect("post act");
    world
        .admit(Input::Post {
            at: HostTime(2 * PERIOD_NS),
            text: "water",
        })
        .expect("post water");
    for i in 1..8u64 {
        world
            .frame(
                FrameClock {
                    began: HostTime(i * PERIOD_NS),
                    target: HostTime((i + 1) * PERIOD_NS),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .expect("frame");
    }

    let mut left = vec![0.0f32; 1024];
    let mut right = vec![0.0f32; 1024];
    let mut peak = 0.0f32;
    for _ in 0..6 {
        assert_eq!(
            audio.render_planar_realtime(&mut left, &mut right, 48_000),
            0
        );
        for (&l, &r) in left.iter().zip(right.iter()) {
            assert!(l.is_finite() && r.is_finite());
            peak = peak.max(l.abs()).max(r.abs());
        }
    }
    assert!(
        peak > 1e-3,
        "expected audible Plant Life stereo planar PCM via apple_world, peak={peak}"
    );
}
