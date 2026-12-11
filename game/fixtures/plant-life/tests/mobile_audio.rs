//! Plant Life mobile audio output (LLP 1227 D4). Gameplay drives interleaved
//! and planar stereo through the hosted world and the Apple audio side channel.
#![cfg(not(target_arch = "wasm32"))]

use exact_game_audio_player::MAX_HANDOFF_BATCHES;
use exact_game_host::{
    Format, Frame, FrameClock, HostTime, Input, ViewFacts, World, PAUSE_OS_AUDIO,
};
use exact_game_plant_life::{balance, Farm};

const PERIOD_NS: u64 = 16_666_667;

#[test]
fn plant_life_hosted_world_emits_audible_stereo_pcm_on_gameplay_and_switches_sample_rate() {
    let mut world = exact_game_plant_life::hosted_world("{}", None)
        .expect("plant-life hosted_world constructs");
    let audio = world
        .audio_output()
        .expect("plant-life hosted_world must attach mobile audio output");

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

    audio.configure(48_000).expect("configure 48 kHz");
    assert_eq!(audio.active_sample_rate(), 48_000);

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let mut next = 0;
    let mut advance = |post: Option<&str>, frames: usize| {
        if let Some(text) = post {
            world
                .admit(Input::Post {
                    at: HostTime(next * PERIOD_NS),
                    text,
                })
                .expect("post gameplay command");
        }
        for _ in 0..frames {
            world
                .frame(
                    FrameClock {
                        began: HostTime(next * PERIOD_NS),
                        target: HostTime((next + 1) * PERIOD_NS),
                        period: PERIOD_NS,
                    },
                    &mut frame,
                )
                .expect("frame");
            next += 1;
        }
        *world.session().sim().unwrap().world().resource::<Farm>()
    };

    advance(None, 1);
    advance(Some("act"), 1);
    let watered = advance(Some("water"), 6);
    assert_eq!(watered.water, balance::WATER - 1);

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

    // The starting plot is within reach of the barrel. A second refill would find a full can.
    assert_eq!(advance(Some("refill"), 6).water, balance::WATER);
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
    // Let the watered carrot ripen, then harvest it.
    advance(Some("away 20"), 2);
    assert_eq!(advance(Some("act"), 6).bag, 1);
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

    // Drop a real sale cue while the ring is full. Empty batches alone
    // would leave no gap in the audio command sequence.
    advance(None, MAX_HANDOFF_BATCHES);
    assert!(advance(Some("sell_all"), 8).earned > 0);
    for _ in 0..16 {
        assert_eq!(
            audio.render_planar_realtime(&mut left, &mut right, 44_100),
            0
        );
    }
    assert_eq!(advance(Some("buy 0"), 2).held, Some(0));
    assert_eq!(advance(Some("act"), 6).held, None);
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
