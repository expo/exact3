//! Real-time `AudioRenderNode` verification (`LLP 1227 D1`, `P9`, `P11`, `P12`, `W1`):
//! - Zero heap allocations / zero frees during steady-state real-time planar and
//!   interleaved audio callbacks (enforced via a `#[global_allocator]` counter).
//! - Planar (`AVAudioSourceNode`) and interleaved (`AAudio`) parity on identical batches.
//! - Sample-rate reconfiguration (`48_000 -> 44_100 -> 24_000 Hz`) syncing `Sound::open`.
//! - Atomic pause/interrupt fade-out to silence and resume fade-in.
//! - W1 seeded refusals for invalid banks, invalid sample rates, and rate mismatches.

use exact_game_audio::{Audio, Envelope, Gain, Oscillator, SoundId, Source, Wave};
use exact_game_audio_player::{AudioRenderNode, Count, MAX_REALTIME_CHUNK};
use exact_game_core::{
    data, Data, Game, Identity, Inbound, Input as SimInput, Present, Read, Registration, Settings,
    World as SimWorld,
};
use exact_game_host::{
    AudioPull, Format, Frame, FrameClock, HostTime, Input, Origin, Refusal, ViewFacts, World,
    PAUSE_HIDDEN, PAUSE_INTERRUPTED,
};
use exact_game_hosted::HostedWorld;
use exact_game_session::{Origin as SessionOrigin, Session};
use exact_game_sound::Sound;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingAlloc;

thread_local! {
    static COUNT_THIS_THREAD: Cell<bool> = const { Cell::new(false) };
}
static ALLOC_EVENTS: AtomicUsize = AtomicUsize::new(0);
static DEALLOC_EVENTS: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNT_THIS_THREAD.with(Cell::get) {
            ALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if COUNT_THIS_THREAD.with(Cell::get) {
            DEALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNT_THIS_THREAD.with(Cell::get) {
            ALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

const HZ: u32 = 60;
const PERIOD_NS: u64 = 16_666_667;
const CHIME: SoundId = SoundId::named("rt.chime");

fn bank() -> Audio {
    Audio::new().sound(
        "rt.chime",
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz: 523.25,
            seconds: 0.3,
            envelope: Envelope {
                attack: 0.002,
                decay: 0.05,
                sustain: 0.5,
                release: 0.05,
            },
        }),
    )
}

#[derive(Clone, Copy, Default, Data)]
struct ChimeArgs;

struct ChimeGame;

impl Game for ChimeGame {
    type Args = ChimeArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_audio::list())
            .list(exact_game_render_core::list())
    }

    fn setup(_: &mut SimWorld, _: &ChimeArgs) {}

    fn tick(w: &mut SimWorld, input: &SimInput, _: &ChimeArgs) {
        if input.messages().iter().any(|m| m.topic == "chime") {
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
    if body == "chime" {
        Ok(Inbound {
            topic: "chime".into(),
            payload: data::encode(&1u32),
        })
    } else {
        Err(Refusal("unknown command".into()))
    }
}

fn build_hosted_with_node(held: bool) -> (HostedWorld, std::sync::Arc<AudioRenderNode>) {
    let audio = bank();
    let node = AudioRenderNode::new(audio.encode(), HZ, 0, held).expect("node constructs");
    let sender = node.sender();

    let mut session = Session::new(0, 0);
    session
        .make(|| {
            Ok(SessionOrigin::of::<ChimeGame>(
                Identity {
                    logic: 0x1227_0001,
                    content: 0,
                },
                data::encode(&ChimeArgs),
                1,
                |_| {},
            ))
        })
        .expect("session makes");
    let reader = session.reader();
    let mut sound = Sound::new(&audio, reader);
    let mut open_gen = 0u32;

    let mut world = HostedWorld::new(session, None)
        .expect("hosted constructs")
        .with_posts(parse_post)
        .with_audio_output(node.clone())
        .with_sound_sink(move |session| {
            let state = sender.stream_state();
            if state.sample_rate_hz == 0 || state.generation == 0 {
                if open_gen != 0 {
                    sound.close();
                    open_gen = 0;
                }
                return;
            }
            if open_gen != state.generation {
                sound.open(state.sample_rate_hz);
                open_gen = state.generation;
            }
            let reader = sound.reader().clone();
            let _ = session.take(&reader, &mut |sim, unread| {
                sound.take(sim, unread);
                if !sound.output.is_empty()
                    && sender
                        .try_push_for_generation(open_gen, sim.tick().0, &sound.output)
                        .is_err()
                {
                    sound.open(state.sample_rate_hz);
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
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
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
    (world, node)
}

#[test]
fn realtime_planar_and_interleaved_render_are_zero_alloc_and_bit_identical() {
    let (mut world_a, node_a) = build_hosted_with_node(true);
    let (mut world_b, node_b) = build_hosted_with_node(true);

    // Before OS audio opens, active_sample_rate is 0 and Sound stays closed cleanly.
    assert_eq!(node_a.active_sample_rate(), 0);
    node_a.configure(48_000).expect("configure 48kHz");
    node_b.configure(48_000).expect("configure 48kHz");
    assert_eq!(node_a.active_sample_rate(), 48_000);

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    for (world, _) in [(&mut world_a, &node_a), (&mut world_b, &node_b)] {
        world
            .admit(Input::Post {
                at: HostTime(PERIOD_NS),
                text: "chime",
            })
            .unwrap();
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
    }

    // Render 1536 frames (> MAX_REALTIME_CHUNK = 512, verifying multi-chunk zero-alloc!).
    let n = MAX_REALTIME_CHUNK * 3;
    let mut left = vec![0.0f32; n];
    let mut right = vec![0.0f32; n];
    let mut interleaved = vec![0.0f32; n * 2];

    ALLOC_EVENTS.store(0, Ordering::SeqCst);
    DEALLOC_EVENTS.store(0, Ordering::SeqCst);
    COUNT_THIS_THREAD.with(|c| c.set(true));

    for node in [&node_a, &node_b] {
        node.set_master_volume(350).unwrap();
    }
    let mismatch_a = node_a.render_planar_realtime(&mut left, &mut right, 48_000);
    let mismatch_b = node_b.render_interleaved_realtime(&mut interleaved, 48_000);

    COUNT_THIS_THREAD.with(|c| c.set(false));
    let allocs = ALLOC_EVENTS.load(Ordering::SeqCst);
    let deallocs = DEALLOC_EVENTS.load(Ordering::SeqCst);

    assert_eq!(mismatch_a, 0);
    assert_eq!(mismatch_b, 0);
    assert_eq!(allocs, 0, "real-time audio render allocated {allocs} times");
    assert_eq!(deallocs, 0, "real-time audio render freed {deallocs} times");

    let mut nonzero = 0usize;
    for i in 0..n {
        assert!(left[i].is_finite() && right[i].is_finite());
        assert_eq!(left[i], interleaved[i * 2]);
        assert_eq!(right[i], interleaved[i * 2 + 1]);
        if left[i].abs() > 1e-4 {
            nonzero += 1;
        }
    }
    assert!(nonzero > 100, "expected audible chime PCM, got {nonzero}");
    assert_eq!(node_a.player_counter(Count::Refusals), 0);
}

#[test]
fn dynamic_sample_rate_reconfigure_and_pause_interrupt_fade_work_cleanly() {
    let (mut world, node) = build_hosted_with_node(true);
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let mut tick_step = 1u64;

    for rate in [48_000u32, 44_100, 24_000] {
        node.configure(rate).expect("reconfigure rate");
        assert_eq!(node.active_sample_rate(), rate);
        world
            .admit(Input::Post {
                at: HostTime(tick_step * PERIOD_NS),
                text: "chime",
            })
            .unwrap();
        for _ in 0..5 {
            let t = tick_step * PERIOD_NS;
            tick_step += 1;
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
        let mut buf = vec![0.0f32; 1024 * 2];
        assert_eq!(node.render_interleaved_realtime(&mut buf, rate), 0);
        let audible = buf.iter().filter(|s| s.abs() > 1e-4).count();
        assert!(
            audible > 50,
            "expected audible PCM at {rate} Hz, got {audible}"
        );
        assert_eq!(node.player_counter(Count::Refusals), 0);
    }

    // Pause/interrupt bits drive smooth fade to silence and recover cleanly.
    node.set_pause_bit(PAUSE_INTERRUPTED, true);
    assert_eq!(node.pause_bits(), PAUSE_INTERRUPTED);
    let mut fade_buf = vec![1.0f32; 512 * 2];
    assert_eq!(node.render_interleaved_realtime(&mut fade_buf, 24_000), 0);
    // Tail after 1 ms fade (~24 frames at 24 kHz) must be exact silence.
    assert!(fade_buf[200..].iter().all(|&s| s == 0.0));

    node.set_pause_bit(PAUSE_INTERRUPTED, false);
    node.set_pause_bit(PAUSE_HIDDEN, true);
    assert_eq!(node.pause_bits(), PAUSE_HIDDEN);
    node.set_pause_bit(PAUSE_HIDDEN, false);
    assert_eq!(node.pause_bits(), 0);
}

#[test]
fn seeded_invalid_audio_bank_rates_and_mismatch_are_refused() {
    assert!(AudioRenderNode::new(b"corrupt-bank".to_vec(), 60, 0, true).is_err());
    assert!(AudioRenderNode::new(bank().encode(), 0, 0, true).is_err());

    let node = AudioRenderNode::new(bank().encode(), 60, 0, true).unwrap();
    for bad_rate in [0u32, 1_000, 7_999, 192_001, 1_000_000] {
        assert!(
            node.configure(bad_rate).is_err(),
            "rate {bad_rate} must be refused"
        );
    }

    // Unconfigured node writes silence and signals the caller's sample rate.
    let mut out = vec![1.0f32; 128];
    assert_eq!(node.render_interleaved_realtime(&mut out, 48_000), 48_000);
    assert!(out.iter().all(|&s| s == 0.0));

    // Configured at 48 kHz, callback arriving at 44.1 kHz writes silence and reports 44_100.
    node.configure(48_000).unwrap();
    out.fill(1.0);
    assert_eq!(node.render_interleaved_realtime(&mut out, 44_100), 44_100);
    assert!(out.iter().all(|&s| s == 0.0));
}

#[test]
fn same_rate_reconnect_ring_full_recovery_and_burst_drain_stay_zero_alloc_and_refusal_free() {
    use exact_game_audio::{encode, AudioCommand, AudioKind, Batch, BusId, Pitch, Play, PLAY};
    use exact_game_audio_player::{HandoffError, MAX_HANDOFF_BATCHES, MAX_REALTIME_COMMANDS};
    use exact_game_core::{CueKey, Tick};

    // 1. Same-rate reconnect (48_000 -> 48_000) advances generation so Sound reopens with History.
    let (mut world, node) = build_hosted_with_node(true);
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    node.configure(48_000).expect("initial 48kHz");
    let gen1 = node.generation();
    assert_eq!(gen1, 1);
    world
        .admit(Input::Post {
            at: HostTime(PERIOD_NS),
            text: "chime",
        })
        .unwrap();
    for step in 1..=3u64 {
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
    let mut buf = vec![0.0f32; 512 * 2];
    assert_eq!(node.render_interleaved_realtime(&mut buf, 48_000), 0);
    assert_eq!(node.player_counter(Count::Refusals), 0);

    // Reconnect at the exact same sample rate (48_000 Hz -> 48_000 Hz).
    node.configure(48_000).expect("same-rate reconnect 48kHz");
    assert_eq!(node.generation(), gen1 + 1);
    world
        .admit(Input::Post {
            at: HostTime(4 * PERIOD_NS),
            text: "chime",
        })
        .unwrap();
    for step in 4..=7u64 {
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
    let mut buf = vec![0.0f32; 1024 * 2];
    assert_eq!(node.render_interleaved_realtime(&mut buf, 48_000), 0);
    assert_eq!(
        node.player_counter(Count::Refusals),
        0,
        "same-rate reconnect must reopen Sound with AudioKind::History without E0453 refusal"
    );
    assert!(
        buf.iter().any(|&s| s.abs() > 1e-4),
        "audio must remain audible after same-rate reconnect"
    );

    // 2. Full-ring drop recovery: overflow the 32-slot ring without draining, then drain and
    //    push a new chime; Sound reopens with fresh History so E0456 never silences audio.
    let mut tick_step = 8u64;
    for _ in 0..(MAX_HANDOFF_BATCHES + 6) {
        let t = tick_step * PERIOD_NS;
        tick_step += 1;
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
    assert!(node.sender().dropped() > 0, "expected ring overflow drops");
    for _ in 0..8 {
        assert_eq!(node.render_interleaved_realtime(&mut buf, 48_000), 0);
    }
    world
        .admit(Input::Post {
            at: HostTime(tick_step * PERIOD_NS),
            text: "chime",
        })
        .unwrap();
    for _ in 0..5 {
        let t = tick_step * PERIOD_NS;
        tick_step += 1;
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
    let mut post_drop_audible = false;
    for _ in 0..6 {
        buf.fill(0.0);
        assert_eq!(node.render_interleaved_realtime(&mut buf, 48_000), 0);
        if buf.iter().any(|&s| s.abs() > 1e-4) {
            post_drop_audible = true;
        }
    }
    assert_eq!(
        node.player_counter(Count::Refusals),
        0,
        "ring-full drop must reopen Sound cleanly instead of latching E0456"
    );
    assert!(
        post_drop_audible,
        "audio must recover audibly after HandoffError::Full"
    );

    // 3. Burst drain > 64 commands (up to > MAX_REALTIME_COMMANDS queued across ring slots)
    //    must allocate 0 times in the real-time callback and defer excess slots cleanly.
    let burst_node = AudioRenderNode::new(bank().encode(), HZ, 0, true).unwrap();
    burst_node.configure(48_000).unwrap();
    let sender = burst_node.sender();
    // Push 12 batches x 100 commands = 1,200 commands (> 64 old cap and > MAX_REALTIME_COMMANDS=1024).
    let mut seq = 0u64;
    for b in 0..12u64 {
        let mut cmds = Vec::with_capacity(100);
        if b == 0 {
            cmds.push(AudioCommand::at(Tick(0), AudioKind::History));
        }
        let target = if b == 0 { 99 } else { 100 };
        for i in 0..target {
            cmds.push(AudioCommand::at(
                Tick(b + 1),
                AudioKind::Play {
                    key: CueKey {
                        tick: Tick(b + 1),
                        kind: PLAY.id,
                        source: None,
                        n: i as u32,
                    },
                    play: Play {
                        sound: CHIME,
                        bus: BusId::MASTER,
                        gain: Gain::new(0.1),
                        pitch: Pitch::UNITY,
                        place: None,
                    },
                },
            ));
        }
        let batch = Batch {
            history: 1,
            first: seq,
            hz: HZ,
            rate: 48_000,
            commands: cmds,
        };
        seq += batch.commands.len() as u64;
        assert_eq!(sender.try_push(b + 2, &encode(&batch)), Ok(()));
    }
    // Single batch exceeding MAX_REALTIME_COMMANDS is rejected off-RT with Full.
    let oversized_cmds = Batch {
        history: 2,
        first: 0,
        hz: HZ,
        rate: 48_000,
        commands: (0..=MAX_REALTIME_COMMANDS)
            .map(|_| AudioCommand::at(Tick(0), AudioKind::Silence))
            .collect(),
    };
    assert_eq!(
        sender.try_push(99, &encode(&oversized_cmds)),
        Err(HandoffError::Full)
    );

    let mut left = vec![0.0f32; MAX_REALTIME_CHUNK];
    let mut right = vec![0.0f32; MAX_REALTIME_CHUNK];
    ALLOC_EVENTS.store(0, Ordering::SeqCst);
    DEALLOC_EVENTS.store(0, Ordering::SeqCst);
    COUNT_THIS_THREAD.with(|c| c.set(true));

    // First callback drains <= MAX_REALTIME_COMMANDS (10 batches = 1000 cmds), deferring remaining 2.
    assert_eq!(
        burst_node.render_planar_realtime(&mut left, &mut right, 48_000),
        0
    );
    let remaining_after_first = sender.len();
    for _ in 0..32 {
        assert_eq!(
            burst_node.render_planar_realtime(&mut left, &mut right, 48_000),
            0
        );
    }

    COUNT_THIS_THREAD.with(|c| c.set(false));
    let allocs = ALLOC_EVENTS.load(Ordering::SeqCst);
    let deallocs = DEALLOC_EVENTS.load(Ordering::SeqCst);
    assert_eq!(allocs, 0, "burst RT callback allocated {allocs} times");
    assert_eq!(deallocs, 0, "burst RT callback freed {deallocs} times");
    assert!(
        remaining_after_first > 0,
        "callback must defer slots once queued commands would exceed MAX_REALTIME_COMMANDS"
    );
    assert_eq!(
        sender.len(),
        0,
        "deferred slots must drain on later callbacks"
    );
    assert_eq!(burst_node.player_counter(Count::Refusals), 0);
}

#[test]
fn master_volume_survives_silent_interruptions_and_route_changes() {
    use exact_game_audio::{encode, AudioCommand, AudioKind, BusId, Pitch, Play, Stream, PLAY};
    use exact_game_core::{CueKey, Tick};

    let open = || AudioRenderNode::new(bank().encode(), HZ, 0, true).unwrap();
    let (full, quiet) = (open(), open());
    quiet.set_master_volume(650).unwrap();
    let mut expected = 0.65;
    let mut stereo = [0.0; 512];
    let mut left = [0.0; 256];
    let mut right = [0.0; 256];
    let mut compare = |rate, gain| {
        assert_eq!(full.render_interleaved_realtime(&mut stereo, rate), 0);
        assert_eq!(quiet.render_planar_realtime(&mut left, &mut right, rate), 0);
        assert!(stereo.iter().any(|&s| s.abs() > 0.01));
        for (i, pair) in stereo.chunks_exact(2).enumerate() {
            assert_eq!([left[i], right[i]], [pair[0] * gain, pair[1] * gain]);
        }
        assert_eq!(
            full.player_counter(Count::Digest),
            quiet.player_counter(Count::Digest)
        );
    };
    for rate in [48_000, 48_000, 44_100] {
        let mut stream = Stream::begin(1, Tick(0), rate, HZ);
        let hit = AudioKind::Play {
            key: CueKey {
                tick: Tick(0),
                kind: PLAY.id,
                source: None,
                n: 0,
            },
            play: Play {
                sound: CHIME,
                bus: BusId::MASTER,
                gain: Gain::new(0.5),
                pitch: Pitch::UNITY,
                place: None,
            },
        };
        let batch = encode(&stream.batch([AudioCommand::at(Tick(0), hit)]));
        for node in [&full, &quiet] {
            node.configure(rate).unwrap();
            node.sender().try_push(3, &batch).unwrap();
        }
        compare(rate, expected);
        // No callback runs between loss and recovery of the output.
        quiet.set_pause_bit(PAUSE_INTERRUPTED, true);
        quiet.set_master_volume(0).unwrap();
        quiet.set_pause_bit(PAUSE_INTERRUPTED, false);
        compare(rate, 0.0);
        quiet.set_pause_bit(PAUSE_HIDDEN, true);
        quiet.set_master_volume(350).unwrap();
        assert!(quiet.set_master_volume(1001).is_err());
        quiet.set_pause_bit(PAUSE_HIDDEN, false);
        expected = 0.35;
        compare(rate, expected);
    }
}
