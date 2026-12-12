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

    let peak = |samples: &[f32]| {
        samples.iter().fold(0.0_f32, |peak, &s| {
            assert!(s.is_finite(), "audio sample must be finite");
            peak.max(s.abs())
        })
    };
    let assert_audible = |peaks: [f32; 2], cue: &str| {
        assert!(
            peaks.iter().all(|&p| p > 1e-3),
            "expected {cue} in both channels, peaks={peaks:?}"
        );
    };

    // Pull interleaved stereo PCM (Android AAudio layout).
    let mut interleaved = vec![0.0f32; 2048 * 2];
    let mut interleaved_peak = 0.0f32;
    for _ in 0..4 {
        assert_eq!(
            audio.render_interleaved_realtime(&mut interleaved, 48_000),
            0
        );
        interleaved_peak = interleaved_peak.max(peak(&interleaved));
    }
    assert!(
        interleaved_peak > 1e-3,
        "expected audible Plant Life gameplay audio at 48 kHz, peak={interleaved_peak}"
    );

    // Pause bit fades smoothly to exact silence.
    audio.set_pause_bit(PAUSE_OS_AUDIO, true);
    let mut left = [f32::NAN; 512];
    let mut right = [f32::NAN; 512];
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
    assert_eq!(
        audio.render_planar_realtime(&mut left, &mut right, 48_000),
        0
    );
    assert_audible([peak(&left), peak(&right)], "watering on resume");

    // A callback at the new hardware rate must request reconfiguration and write silence.
    assert_eq!(
        audio.render_planar_realtime(&mut left, &mut right, 44_100),
        44_100
    );
    assert!(left.iter().chain(&right).all(|&s| s == 0.0));
    audio.configure(44_100).expect("reconfigure 44.1 kHz");
    assert_eq!(audio.active_sample_rate(), 44_100);

    let mut planar_peaks = |blocks| {
        assert_eq!(audio.pause_bits(), 0, "measure cues only while playing");
        let mut peaks = [0.0_f32; 2];
        for _ in 0..blocks {
            left.fill(f32::NAN);
            right.fill(f32::NAN);
            assert_eq!(
                audio.render_planar_realtime(&mut left, &mut right, 44_100),
                0
            );
            peaks[0] = peaks[0].max(peak(&left));
            peaks[1] = peaks[1].max(peak(&right));
        }
        peaks
    };

    // The starting plot is within reach of the barrel.
    advance(None, 6);
    assert_eq!(
        planar_peaks(6),
        [0.0; 2],
        "watering leaked across the rate change"
    );
    assert_eq!(advance(Some("refill"), 6).water, balance::WATER);
    assert_audible(planar_peaks(6), "refill after the rate change");

    // Ripen the carrot. The full can makes a second refill a silent control
    // before the harvest, even though the first refill was still playing.
    audio.configure(44_100).expect("same-rate reconnect");
    advance(Some("away 20"), 2);
    advance(Some("refill"), 4);
    assert_eq!(planar_peaks(6), [0.0; 2], "refill heard after reconnect");
    assert_eq!(advance(Some("act"), 6).bag, 1);
    assert_audible(planar_peaks(6), "harvest after same-rate reconnect");

    // Repeat the audible plant, water and refill sequence into a full ring.
    // Dropping empty batches alone would leave no gap in the command sequence.
    advance(None, MAX_HANDOFF_BATCHES);
    assert_eq!(advance(Some("buy 0"), 2).held, Some(0));
    assert_eq!(advance(Some("act"), 2).held, None);
    assert_eq!(advance(Some("water"), 2).water, balance::WATER - 1);
    assert_eq!(advance(Some("refill"), 2).water, balance::WATER);
    planar_peaks(8); // Drain the tail of the harvest.
    assert_eq!(planar_peaks(8), [0.0; 2], "expected silence after the drop");
    advance(None, 6);
    assert_eq!(
        planar_peaks(6),
        [0.0; 2],
        "expected silence before the sale"
    );
    assert!(advance(Some("sell_all"), 6).earned > 0);
    assert_audible(planar_peaks(8), "sale after full-ring drop");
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
