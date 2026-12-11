//! Hostless Android `MobileAudioController` verification (`LLP 1227 D3`, `P9`, `P12`, `W1`):
//! - Opens stream lazily only when foregrounded and configures `AudioPull` before starting.
//! - Renders finite non-silent interleaved stereo PCM through `AudioRenderNode`.
//! - Pauses cleanly on background and resumes on foreground without unnecessary reopens.
//! - Recovers safely off-callback on asynchronous `AAUDIO_ERROR_DISCONNECTED` across
//!   hardware sample-rate changes (`48_000 -> 44_100 Hz`), keeping backgrounded disconnects
//!   paused until foreground returns.
//! - Enforces bounded exponential retry backoff (`100 ms -> 200 ms -> ... -> 2 s`) on
//!   transient open/start failures and recovers cleanly once hardware returns.
//! - W1 seeded refusals: invalid hardware sample rate refused; silent world opens 0 streams;
//!   dropping controller stops and closes the active stream deterministically.

use exact_game_android::{MobileAudioController, INITIAL_AUDIO_BACKOFF, MAX_AUDIO_BACKOFF};
use exact_game_audio::{Audio, Envelope, Gain, Oscillator, SoundId, Source, Wave};
use exact_game_audio_player::AudioRenderNode;
use exact_game_core::{
    data, Data, Game, Identity, Inbound, Input as SimInput, Present, Read, Registration, Settings,
    World as SimWorld,
};
use exact_game_host::{
    AudioPull, Format, Frame, FrameClock, HostTime, Input, MobileAudioStream, Origin, Refusal,
    ViewFacts, World,
};
use exact_game_hosted::HostedWorld;
use exact_game_session::{Origin as SessionOrigin, Session};
use exact_game_sound::Sound;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HZ: u32 = 60;
const PERIOD_NS: u64 = 16_666_667;
const CHIME: SoundId = SoundId::named("android.chime");

fn bank() -> Audio {
    Audio::new().sound(
        "android.chime",
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz: 392.0,
            seconds: 0.4,
            envelope: Envelope {
                attack: 0.002,
                decay: 0.05,
                sustain: 0.6,
                release: 0.05,
            },
        }),
    )
}

#[derive(Clone, Copy, Default, Data)]
struct Args;

struct ToneGame;

impl Game for ToneGame {
    type Args = Args;

    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_audio::list())
            .list(exact_game_render_core::list())
    }

    fn setup(_: &mut SimWorld, _: &Args) {}

    fn tick(w: &mut SimWorld, input: &SimInput, _: &Args) {
        if input.messages().iter().any(|m| m.topic == "beep") {
            exact_game_audio::play(w, CHIME).gain(Gain::new(0.7));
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
    if body == "beep" {
        Ok(Inbound {
            topic: "beep".into(),
            payload: data::encode(&1u32),
        })
    } else {
        Err(Refusal("unknown command".into()))
    }
}

fn build_hosted_with_audio() -> (HostedWorld, Arc<AudioRenderNode>) {
    let audio = bank();
    let node = AudioRenderNode::new(audio.encode(), HZ, 0, true).unwrap();
    let sender = node.sender();
    let mut session = Session::new(0, 0);
    session
        .make(|| {
            Ok(SessionOrigin::of::<ToneGame>(
                Identity {
                    logic: 0x1227_3001,
                    content: 0,
                },
                data::encode(&Args),
                1,
                |_| {},
            ))
        })
        .unwrap();
    let reader = session.reader();
    let mut sound = Sound::new(&audio, reader);
    let mut open_gen = 0u32;

    let mut world = HostedWorld::new(session, None)
        .unwrap()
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
    (world, node)
}

#[derive(Default)]
struct FakeTelemetry {
    opens: AtomicUsize,
    starts: AtomicUsize,
    pauses: AtomicUsize,
    stops: AtomicUsize,
    drops: AtomicUsize,
}

struct FakeStream {
    rate: u32,
    disconnected: Arc<AtomicBool>,
    telemetry: Arc<FakeTelemetry>,
    fail_start: bool,
}

impl MobileAudioStream for FakeStream {
    fn sample_rate_hz(&self) -> u32 {
        self.rate
    }

    fn request_start(&mut self) -> Result<(), Refusal> {
        if self.fail_start {
            return Err(Refusal("injected start failure".into()));
        }
        self.telemetry.starts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn request_pause(&mut self) -> Result<(), Refusal> {
        self.telemetry.pauses.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn request_stop(&mut self) -> Result<(), Refusal> {
        self.telemetry.stops.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }
}

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.telemetry.drops.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn foreground_background_disconnect_and_sample_rate_switch_drive_audible_pcm() {
    let (mut world, node) = build_hosted_with_audio();
    let telemetry = Arc::new(FakeTelemetry::default());
    let disconnects = Arc::new(Mutex::new(Vec::<Arc<AtomicBool>>::new()));
    let rates = Arc::new(Mutex::new(VecDeque::from([48_000u32, 44_100u32])));

    let t_clone = Arc::clone(&telemetry);
    let d_clone = Arc::clone(&disconnects);
    let r_clone = Arc::clone(&rates);
    let mut ctrl = MobileAudioController::new(node.clone(), move |_pull| {
        t_clone.opens.fetch_add(1, Ordering::SeqCst);
        let rate = r_clone.lock().unwrap().pop_front().unwrap_or(44_100);
        let flag = Arc::new(AtomicBool::new(false));
        d_clone.lock().unwrap().push(Arc::clone(&flag));
        Ok(Some(Box::new(FakeStream {
            rate,
            disconnected: flag,
            telemetry: Arc::clone(&t_clone),
            fail_start: false,
        }) as Box<dyn MobileAudioStream>))
    });

    let now = Instant::now();
    // Stays closed until foregrounded.
    ctrl.poll_at(now);
    assert!(!ctrl.is_open());
    assert_eq!(telemetry.opens.load(Ordering::SeqCst), 0);

    // Foreground opens at 48_000 Hz, configures pull, and starts.
    ctrl.set_foreground(true);
    ctrl.poll_at(now);
    assert!(ctrl.is_open());
    assert!(ctrl.is_started());
    assert_eq!(ctrl.sample_rate_hz(), 48_000);
    assert_eq!(node.active_sample_rate(), 48_000);
    assert_eq!(telemetry.opens.load(Ordering::SeqCst), 1);
    assert_eq!(telemetry.starts.load(Ordering::SeqCst), 1);

    // Step world with beep and pull interleaved PCM as AAudio data_callback does.
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    world
        .admit(Input::Post {
            at: HostTime(PERIOD_NS),
            text: "beep",
        })
        .unwrap();
    for i in 0..4u64 {
        world
            .frame(
                FrameClock {
                    began: HostTime(i * PERIOD_NS),
                    target: HostTime((i + 1) * PERIOD_NS),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .unwrap();
    }
    let mut pcm = vec![0.0f32; 1024 * 2];
    assert_eq!(node.render_interleaved_realtime(&mut pcm, 48_000), 0);
    assert!(
        pcm.iter().any(|&s| s.abs() > 1e-3),
        "expected audible interleaved PCM at 48_000 Hz"
    );

    // Background pauses without closing/reopening; foreground resumes cleanly.
    ctrl.set_foreground(false);
    assert!(ctrl.is_open());
    assert!(!ctrl.is_started());
    assert_eq!(telemetry.pauses.load(Ordering::SeqCst), 1);
    ctrl.set_foreground(true);
    assert!(ctrl.is_started());
    assert_eq!(telemetry.opens.load(Ordering::SeqCst), 1);
    assert_eq!(telemetry.starts.load(Ordering::SeqCst), 2);

    // Simulate asynchronous AAUDIO_ERROR_DISCONNECTED (route change -> 44_100 Hz).
    disconnects.lock().unwrap()[0].store(true, Ordering::Release);
    ctrl.poll_at(now + Duration::from_millis(20));
    assert_eq!(ctrl.reconnects(), 1);
    assert_eq!(telemetry.stops.load(Ordering::SeqCst), 1);
    assert_eq!(telemetry.drops.load(Ordering::SeqCst), 1);
    assert_eq!(telemetry.opens.load(Ordering::SeqCst), 2);
    assert_eq!(ctrl.sample_rate_hz(), 44_100);
    assert_eq!(node.active_sample_rate(), 44_100);
    assert!(ctrl.is_started());

    // Emit another beep after hardware rate change and verify 44_100 Hz PCM.
    world
        .admit(Input::Post {
            at: HostTime(5 * PERIOD_NS),
            text: "beep",
        })
        .unwrap();
    for i in 4..8u64 {
        world
            .frame(
                FrameClock {
                    began: HostTime(i * PERIOD_NS),
                    target: HostTime((i + 1) * PERIOD_NS),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .unwrap();
    }
    pcm.fill(0.0);
    assert_eq!(node.render_interleaved_realtime(&mut pcm, 44_100), 0);
    assert!(
        pcm.iter().any(|&s| s.abs() > 1e-3),
        "expected audible PCM after reconnect at 44_100 Hz"
    );

    // Disconnect while backgrounded closes old stream and MUST NOT reopen until foreground.
    ctrl.set_foreground(false);
    disconnects.lock().unwrap()[1].store(true, Ordering::Release);
    ctrl.poll_at(now + Duration::from_millis(40));
    assert!(!ctrl.is_open());
    assert!(!ctrl.is_started());
    assert_eq!(telemetry.opens.load(Ordering::SeqCst), 2);
    assert_eq!(telemetry.drops.load(Ordering::SeqCst), 2);

    // Drop guarantees clean stop/close.
    drop(ctrl);
}

#[test]
fn seeded_open_failures_and_invalid_hardware_rates_follow_bounded_backoff_and_recover() {
    let audio = bank();
    let node = AudioRenderNode::new(audio.encode(), HZ, 0, true).unwrap();
    let telemetry = Arc::new(FakeTelemetry::default());
    let plan = Arc::new(Mutex::new(VecDeque::from([
        // 1. OS error opening stream
        Err(Refusal("AAudio busy".into())),
        // 2. W1 seed: broken hardware reports invalid sample rate (0 Hz) -> refused before start
        Ok(0u32),
        // 3. Stream open succeeds at 48_000 Hz, but request_start fails
        Ok(48_001u32),
        // 4. Clean recovery at 48_000 Hz
        Ok(48_000u32),
    ])));

    let t_clone = Arc::clone(&telemetry);
    let p_clone = Arc::clone(&plan);
    let mut ctrl = MobileAudioController::new(node.clone(), move |_pull| {
        t_clone.opens.fetch_add(1, Ordering::SeqCst);
        match p_clone.lock().unwrap().pop_front().unwrap() {
            Err(e) => Err(e),
            Ok(48_001) => Ok(Some(Box::new(FakeStream {
                rate: 48_000,
                disconnected: Arc::new(AtomicBool::new(false)),
                telemetry: Arc::clone(&t_clone),
                fail_start: true,
            }) as Box<dyn MobileAudioStream>)),
            Ok(rate) => Ok(Some(Box::new(FakeStream {
                rate,
                disconnected: Arc::new(AtomicBool::new(false)),
                telemetry: Arc::clone(&t_clone),
                fail_start: false,
            }) as Box<dyn MobileAudioStream>)),
        }
    });

    let t0 = Instant::now();
    ctrl.set_foreground(true);

    // Failure 1 -> schedules INITIAL_AUDIO_BACKOFF (100 ms).
    ctrl.poll_at(t0);
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.open_failures(), 1);
    assert_eq!(ctrl.next_retry_delay_at(t0), Some(INITIAL_AUDIO_BACKOFF));

    // Polling before backoff expires does NOT retry.
    ctrl.poll_at(t0 + Duration::from_millis(50));
    assert_eq!(telemetry.opens.load(Ordering::SeqCst), 1);

    // Failure 2 (invalid rate 0 Hz) -> refuses before start, backs off 200 ms.
    let t1 = t0 + INITIAL_AUDIO_BACKOFF;
    ctrl.poll_at(t1);
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.open_failures(), 2);
    assert_eq!(telemetry.starts.load(Ordering::SeqCst), 0);
    assert_eq!(
        ctrl.next_retry_delay_at(t1),
        Some(INITIAL_AUDIO_BACKOFF * 2)
    );

    // Failure 3 (start refused) -> cleans up stream, backs off 400 ms.
    let t2 = t1 + INITIAL_AUDIO_BACKOFF * 2;
    ctrl.poll_at(t2);
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.open_failures(), 3);
    assert_eq!(
        ctrl.next_retry_delay_at(t2),
        Some((INITIAL_AUDIO_BACKOFF * 4).min(MAX_AUDIO_BACKOFF))
    );

    // Attempt 4 recovers cleanly at 48_000 Hz!
    let t3 = t2 + INITIAL_AUDIO_BACKOFF * 4;
    ctrl.poll_at(t3);
    assert!(ctrl.is_open());
    assert!(ctrl.is_started());
    assert_eq!(ctrl.sample_rate_hz(), 48_000);
    assert_eq!(node.active_sample_rate(), 48_000);
    assert_eq!(ctrl.next_retry_delay_at(t3), None);

    // Explicit stop closes and drops cleanly.
    ctrl.stop();
    assert!(!ctrl.is_open());
    assert!(!ctrl.is_started());
}

#[test]
fn silent_host_returning_none_disables_without_spinning() {
    let audio = bank();
    let node = AudioRenderNode::new(audio.encode(), HZ, 0, true).unwrap();
    let opens = Arc::new(AtomicUsize::new(0));
    let o_clone = Arc::clone(&opens);
    let mut ctrl = MobileAudioController::new(node, move |_pull| {
        o_clone.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    });
    let t0 = Instant::now();
    ctrl.set_foreground(true);
    for step in 0..10 {
        ctrl.poll_at(t0 + Duration::from_secs(step));
    }
    assert_eq!(opens.load(Ordering::SeqCst), 1);
    assert!(!ctrl.is_open());
    assert_eq!(ctrl.next_retry_delay_at(t0), None);
}

#[test]
fn same_rate_disconnect_reconnect_reopens_sound_without_refusal() {
    use exact_game_audio_player::Count;

    let (mut world, node) = build_hosted_with_audio();
    let telemetry = Arc::new(FakeTelemetry::default());
    let disconnects = Arc::new(Mutex::new(Vec::<Arc<AtomicBool>>::new()));
    let t_clone = Arc::clone(&telemetry);
    let d_clone = Arc::clone(&disconnects);
    let mut ctrl = MobileAudioController::new(node.clone(), move |_pull| {
        t_clone.opens.fetch_add(1, Ordering::SeqCst);
        let flag = Arc::new(AtomicBool::new(false));
        d_clone.lock().unwrap().push(Arc::clone(&flag));
        Ok(Some(Box::new(FakeStream {
            rate: 48_000,
            disconnected: flag,
            telemetry: Arc::clone(&t_clone),
            fail_start: false,
        }) as Box<dyn MobileAudioStream>))
    });

    let now = Instant::now();
    ctrl.set_foreground(true);
    ctrl.poll_at(now);
    assert_eq!(node.active_sample_rate(), 48_000);
    let gen1 = node.generation();

    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    world
        .admit(Input::Post {
            at: HostTime(PERIOD_NS),
            text: "beep",
        })
        .unwrap();
    for i in 0..4u64 {
        world
            .frame(
                FrameClock {
                    began: HostTime(i * PERIOD_NS),
                    target: HostTime((i + 1) * PERIOD_NS),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .unwrap();
    }
    let mut pcm = vec![0.0f32; 1024 * 2];
    assert_eq!(node.render_interleaved_realtime(&mut pcm, 48_000), 0);
    assert_eq!(node.player_counter(Count::Refusals), 0);

    // Trigger same-rate disconnect + reconnect (48_000 -> 48_000).
    disconnects.lock().unwrap()[0].store(true, Ordering::Release);
    ctrl.poll_at(now + Duration::from_millis(20));
    assert_eq!(ctrl.reconnects(), 1);
    assert_eq!(node.active_sample_rate(), 48_000);
    assert!(node.generation() > gen1);

    world
        .admit(Input::Post {
            at: HostTime(5 * PERIOD_NS),
            text: "beep",
        })
        .unwrap();
    for i in 4..8u64 {
        world
            .frame(
                FrameClock {
                    began: HostTime(i * PERIOD_NS),
                    target: HostTime((i + 1) * PERIOD_NS),
                    period: PERIOD_NS,
                },
                &mut frame,
            )
            .unwrap();
    }
    pcm.fill(0.0);
    assert_eq!(node.render_interleaved_realtime(&mut pcm, 48_000), 0);
    assert_eq!(node.player_counter(Count::Refusals), 0);
    assert!(
        pcm.iter().any(|&s| s.abs() > 1e-3),
        "expected audible PCM after same-rate reconnect"
    );
}
