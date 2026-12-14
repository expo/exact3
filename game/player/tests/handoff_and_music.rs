//! End-to-end verification of `LLP 1226.002 D4`:
//! - Frame-thread `HostedWorld::with_sound_sink` encodes `exact_game_audio::Batch` via `Sound`
//!   without mixing PCM on the frame thread, delivering through bounded `BatchQueue` to `Player`.
//! - Opt-in `exact-game-music::MusicScheduler` decodes `EXM1` and mixes pre-clamp beside `Player`.
use exact_game_audio::{Audio, Envelope, Gain, Oscillator, SoundId, Source, Wave};
use exact_game_audio_player::{BatchQueue, Count, HandoffError, Player, MAX_BATCH_BYTES};
use exact_game_core::{
    data, Data, Game, Identity, Inbound, Input as SimInput, Present, Read, Registration, Settings,
    Tick, World as SimWorld,
};
use exact_game_host::{
    Format, Frame, FrameClock, HostTime, Input, Origin, Refusal, ViewFacts, World,
};
use exact_game_hosted::HostedWorld;
use exact_game_music::{
    encode_exm1, mix_pre_clamp, parse_exm1_header, MusicCommand, MusicScheduler, StreamQueue,
    TrackMeta, Transition, BLOCK_FRAMES, MAX_BUFFERED_BLOCKS,
};
use exact_game_session::{Origin as SessionOrigin, Session};
use exact_game_sound::Sound;

const RATE: u32 = 48_000;
const HZ: u32 = 60;
const PERIOD_NS: u64 = 16_666_667;
const CHIME: SoundId = SoundId::named("handoff.chime");

fn bank() -> Audio {
    Audio::new().sound(
        "handoff.chime",
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz: 440.0,
            seconds: 0.25,
            envelope: Envelope {
                attack: 0.002,
                decay: 0.05,
                sustain: 0.5,
                release: 0.05,
            },
        }),
    )
}

struct BellGame;

#[derive(Clone, Copy, Default, Data)]
struct BellArgs;

impl Game for BellGame {
    type Args = BellArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_audio::list())
            .list(exact_game_render_core::list())
    }

    fn setup(_: &mut SimWorld, _: &Self::Args) {}

    fn tick(w: &mut SimWorld, input: &SimInput, _: &Self::Args) {
        if input.messages().iter().any(|m| m.topic == "bell") {
            exact_game_audio::play(w, CHIME).gain(Gain::new(0.6));
        }
    }

    fn present(_: &Read<'_>, _: &mut Present<'_>, _: &Settings) {}

    fn view(_: &Read<'_>, view: &mut exact_game_core::ViewTick<'_>) {
        view.camera(exact_game_core::Camera::new(
            exact_game_core::math::Pose::IDENTITY,
            exact_game_core::Lens::orthographic(4.0),
        ));
    }
}

fn parse_post(_: Origin, body: &str) -> Result<Inbound, Refusal> {
    if body == "ring" {
        Ok(Inbound {
            topic: "bell".into(),
            payload: data::encode(&1u32),
        })
    } else {
        Err(Refusal("unknown bell command".into()))
    }
}

fn empty_frame() -> Frame {
    Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    }
}

fn open_hosted_with_queue(queue: BatchQueue) -> (HostedWorld, Audio) {
    let audio = bank();
    let mut session = Session::new(0, 0);
    session
        .make(|| {
            Ok(SessionOrigin::of::<BellGame>(
                Identity {
                    logic: 0x4245_4c4c_0001,
                    content: 0,
                },
                data::encode(&BellArgs),
                1,
                |_| {},
            ))
        })
        .expect("bell session makes");
    let reader = session.reader();
    let mut sound = Sound::new(&audio, reader);
    sound.open(RATE);

    let mut world = HostedWorld::new(session, None)
        .expect("bell hosts")
        .with_posts(parse_post)
        .with_sound_sink(move |session| {
            let reader = sound.reader().clone();
            let _ = session.take(&reader, &mut |sim, unread| {
                sound.take(sim, unread);
                if !sound.output.is_empty() {
                    let _ = queue.try_push(sim.tick().0, &sound.output);
                }
            });
        });
    world
        .shaders(Format::Rgba8Unorm, 0, &mut |_| Ok(()))
        .unwrap();
    world
        .view(ViewFacts {
            points: [320.0, 180.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .unwrap();
    let mut frame = empty_frame();
    world
        .frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(0),
                period: PERIOD_NS,
            },
            &mut frame,
        )
        .unwrap();
    (world, audio)
}

fn open_player(audio: &Audio) -> Player {
    let mut player = Player::new(RATE, HZ, 0, true);
    player.input = audio.encode();
    assert_eq!(player.open(), 0, "player opens sound bank");
    player.reserve(64, 1024);
    player
}

fn synth_exm1_track() -> Vec<u8> {
    let total_frames = BLOCK_FRAMES * 4;
    let mut pcm = Vec::with_capacity(total_frames * 2);
    for i in 0..total_frames {
        let phase = 2.0 * std::f32::consts::PI * 220.0 * (i as f32) / (RATE as f32);
        let s = phase.sin() * 0.45;
        pcm.push(s);
        pcm.push(s);
    }
    let meta = TrackMeta {
        sample_rate: RATE,
        channels: 2,
        loop_start_frame: 0,
        loop_end_frame: total_frames as u64,
        frames_per_bar: RATE,
    };
    encode_exm1(&pcm, meta).expect("EXM1 encodes cleanly")
}

fn queue_from_exm1(blob: &[u8]) -> StreamQueue {
    let header = parse_exm1_header(blob).expect("EXM1 header parses");
    let mut q = StreamQueue::new(header, MAX_BUFFERED_BLOCKS);
    let _ = q.feed_from_blob(blob);
    q
}

#[test]
fn hosted_world_sound_sink_hands_off_batches_to_player_without_frame_thread_mixing() {
    let queue = BatchQueue::new(16);
    let (mut world, audio) = open_hosted_with_queue(queue.clone());
    let mut player = open_player(&audio);
    let mut undrained_player = open_player(&audio);

    world
        .admit(Input::Post {
            at: HostTime(1),
            text: "ring",
        })
        .unwrap();
    let mut frame = empty_frame();
    for step in 1..=6u64 {
        let t = step * PERIOD_NS;
        world
            .frame(
                FrameClock {
                    began: HostTime(t),
                    target: HostTime(t),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .unwrap();
    }

    assert!(!queue.is_empty(), "frame thread enqueued Sound batches");
    let applied = queue.drain_into(&mut player);
    assert!(applied >= 1, "audio thread drained batches into Player");

    let mut sfx_pcm = Vec::new();
    player.render_interleaved(4_800, &mut sfx_pcm);
    let peak = sfx_pcm.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
    assert!(
        peak > 0.05,
        "Player must render audible bell PCM from handed-off Sound batches (peak={peak})"
    );
    assert_eq!(player.counter(Count::Starts), 1);

    // W1 seeded check: an undrained Player renders pure silence with zero starts.
    let mut silent = Vec::new();
    undrained_player.render_interleaved(4_800, &mut silent);
    assert!(silent.iter().all(|&s| s == 0.0));
    assert_eq!(undrained_player.counter(Count::Starts), 0);
}

#[test]
fn handoff_queue_enforces_capacity_and_size_bounds_without_blocking() {
    let queue = BatchQueue::new(2);
    assert_eq!(queue.try_push(1, &[]), Err(HandoffError::Empty));
    assert_eq!(
        queue.try_push(1, &vec![0u8; MAX_BATCH_BYTES + 1]),
        Err(HandoffError::Oversized {
            bytes: MAX_BATCH_BYTES + 1,
            max: MAX_BATCH_BYTES
        })
    );
    assert_eq!(queue.try_push(1, &[1, 2, 3]), Ok(()));
    assert_eq!(queue.try_push(2, &[4, 5, 6]), Ok(()));
    assert_eq!(queue.try_push(3, &[7, 8, 9]), Err(HandoffError::Full));
    assert_eq!(queue.dropped(), 1);
    assert_eq!(queue.len(), 2);
}

#[test]
fn exm1_music_scheduler_mixes_pre_clamp_beside_player_output() {
    let exm1 = synth_exm1_track();

    let queue = BatchQueue::new(16);
    let (mut world, audio) = open_hosted_with_queue(queue.clone());
    let mut player = open_player(&audio);
    world
        .admit(Input::Post {
            at: HostTime(1),
            text: "ring",
        })
        .unwrap();
    let mut frame = empty_frame();
    for step in 1..=6u64 {
        let t = step * PERIOD_NS;
        world
            .frame(
                FrameClock {
                    began: HostTime(t),
                    target: HostTime(t),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .unwrap();
    }
    queue.drain_into(&mut player);

    let mut sfx = Vec::new();
    player.render_interleaved(2_400, &mut sfx);

    let mut scheduler = MusicScheduler::new(RATE, HZ);
    let make_queue = |_: usize| queue_from_exm1(&exm1);
    scheduler.schedule(
        MusicCommand::Play {
            track: 0,
            transition: Transition::Now,
            fade_ticks: 0,
            gain: 0.6,
        },
        make_queue,
    );
    let mut music = Vec::new();
    for t in 0..3u64 {
        scheduler.feed_with(|_| &exm1);
        scheduler.render_tick(Tick(t), &mut music, make_queue);
    }
    assert!(music.len() >= sfx.len());

    let mut combined = Vec::new();
    let _clipped = mix_pre_clamp(&sfx, &music[..sfx.len()], 0.8, 1.0, &mut combined);
    assert_eq!(combined.len(), sfx.len());
    assert!(combined.iter().all(|&v| (-1.0..=1.0).contains(&v)));

    let music_peak = music[..sfx.len()]
        .iter()
        .fold(0.0f32, |m, &s| m.max(s.abs()));
    assert!(music_peak > 0.05, "EXM1 track must decode non-silent PCM");
    let diff_from_sfx: f32 = combined
        .iter()
        .zip(&sfx)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(
        diff_from_sfx > 0.05,
        "pre-clamp mix must carry EXM1 music energy alongside SFX"
    );

    // W1 seeded check: setting music_bus_gain = 0.0 recovers SFX-only output bit-for-bit.
    let mut sfx_only = Vec::new();
    let _ = mix_pre_clamp(&sfx, &music[..sfx.len()], 0.0, 1.0, &mut sfx_only);
    let expected_sfx: Vec<f32> = sfx.iter().map(|&v| v.clamp(-1.0, 1.0)).collect();
    assert_eq!(sfx_only, expected_sfx);
}

#[cfg(feature = "music")]
#[test]
fn music_bridge_renders_combined_player_and_exm1_stream() {
    use exact_game_audio_player::MusicBridge;

    let exm1 = synth_exm1_track();
    let queue = BatchQueue::new(16);
    let (mut world, audio) = open_hosted_with_queue(queue.clone());
    let mut player = open_player(&audio);
    world
        .admit(Input::Post {
            at: HostTime(1),
            text: "ring",
        })
        .unwrap();
    let mut frame = empty_frame();
    for step in 1..=4u64 {
        let t = step * PERIOD_NS;
        world
            .frame(
                FrameClock {
                    began: HostTime(t),
                    target: HostTime(t),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .unwrap();
    }
    queue.drain_into(&mut player);

    let make_queue = |_: usize| queue_from_exm1(&exm1);
    let mut scheduler = MusicScheduler::new(RATE, HZ);
    scheduler.schedule(
        MusicCommand::Play {
            track: 0,
            transition: Transition::Now,
            fade_ticks: 0,
            gain: 0.5,
        },
        make_queue,
    );
    let mut bridge = MusicBridge::new(scheduler, 0.8, 1.0);
    bridge.scheduler_mut().feed_with(|_| &exm1);
    let mut out = Vec::new();
    let _ = bridge.render_mixed(&mut player, 1_600, make_queue, &mut out);
    assert_eq!(out.len(), 3_200);
    assert!(out.iter().all(|&v| (-1.0..=1.0).contains(&v)));
    let peak = out.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
    assert!(
        peak > 0.1,
        "MusicBridge must produce combined audio (peak={peak})"
    );

    player.set_master_volume(0).unwrap();
    bridge.render_mixed(&mut player, 800, make_queue, &mut out);
    assert!(out[..480].iter().any(|&x| x != 0.0));
    assert!(
        out[480..].iter().all(|&x| x == 0.0),
        "mute covers music and effects"
    );
}
