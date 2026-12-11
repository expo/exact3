//! Hostless Apple C ABI audio output bridge tests (`LLP 1227 D2`, `P9`, `P12`, `W1`):
//! - Silent worlds return `NULL` from `exact_world_audio_retain`.
//! - Sounding worlds retain an independent ref-counted `ExactWorldAudioHandle`,
//!   configure hardware sample rates, render finite non-silent planar stereo PCM,
//!   fade to silence on `exact_world_audio_set_interrupted`, signal and recover
//!   across sample-rate switches, and remain memory-safe even if `exact_world_close`
//!   runs before `exact_world_audio_release`.
//! - W1 seeded refusals: null/aliased buffers, invalid rates, ended handles.

use exact_apple_world::ffi::{
    exact_world_audio_configure, exact_world_audio_release, exact_world_audio_render_planar,
    exact_world_audio_retain, exact_world_audio_set_interrupted, exact_world_close,
    exact_world_ended, exact_world_post_message, exact_world_take_record, mount_c,
    ExactWorldAudioHandle, ExactWorldHandle,
};
use exact_apple_world::{AppleDeviceEvent, RenderedWorld, Sides, WorldRow, WorldSurface};
use exact_game_audio::{Audio, Envelope, Gain, Oscillator, SoundId, Source, Wave};
use exact_game_audio_player::AudioRenderNode;
use exact_game_core::{
    components, data, Data, Game, Identity, Inbound, Input as SimInput, Present, Read,
    Registration, Settings, Sim, World as SimWorld,
};
use exact_game_host::{Made, Origin as HostOrigin, Refusal, WallTime};
use exact_game_hosted::HostedWorld;
use exact_game_session::{Origin, Session};
use exact_game_sound::Sound;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HZ: u32 = 60;
const CHIME: SoundId = SoundId::named("apple.chime");

fn bank() -> Audio {
    Audio::new().sound(
        "apple.chime",
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz: 440.0,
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
struct ToneArgs;

#[derive(Clone, Copy, Default, Data)]
struct Plays(u32);

components! {
    saved: [Plays],
}

struct ToneGame;

impl Game for ToneGame {
    type Args = ToneArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(list())
            .list(exact_game_audio::list())
            .list(exact_game_render_core::list())
    }

    fn setup(w: &mut SimWorld, _: &ToneArgs) {
        w.spawn(Plays(0));
    }

    fn tick(w: &mut SimWorld, input: &SimInput, _: &ToneArgs) {
        let mut fired = 0u32;
        for msg in input.messages() {
            if msg.topic == "ping" {
                fired += 1;
            }
        }
        if fired > 0 {
            w.query::<&mut Plays>().for_each(|mut p| {
                p.0 = p.0.saturating_add(fired);
            });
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

struct PlaysSurface {
    last: Option<u32>,
}

impl WorldSurface for PlaysSurface {
    fn command_topic(&self) -> &str {
        "ping"
    }

    fn record(&mut self, sim: &Sim) -> Option<String> {
        let mut plays = 0u32;
        sim.world().query::<&Plays>().for_each(|p| plays = p.0);
        if self.last == Some(plays) {
            return None;
        }
        self.last = Some(plays);
        Some(format!(r#"{{"plays":{plays}}}"#))
    }
}

fn parse_post(_: HostOrigin, body: &str) -> Result<Inbound, Refusal> {
    if body == "ping" {
        Ok(Inbound {
            topic: "ping".into(),
            payload: data::encode(&1u32),
        })
    } else {
        Err(Refusal("unknown command".into()))
    }
}

fn build_session(logic: u64) -> Result<Session, Refusal> {
    let mut session = Session::new(0, 0);
    session
        .make(|| {
            Ok(Origin::of::<ToneGame>(
                Identity { logic, content: 0 },
                data::encode(&ToneArgs),
                1,
                |_| {},
            ))
        })
        .map_err(|e| Refusal(format!("{e:?}")))?;
    Ok(session)
}

fn make_silent(
    _args: &str,
    kept: Option<&[u8]>,
    at: WallTime,
    sides: Sides,
) -> Result<Made<AppleDeviceEvent>, Refusal> {
    let session = build_session(0x1227_1001)?;
    let hosted = HostedWorld::new(session, None)?.with_posts(parse_post);
    RenderedWorld::from_hosted_with_surface(hosted, PlaysSurface { last: None }, sides, kept, at)
}

fn make_sounding(
    _args: &str,
    kept: Option<&[u8]>,
    at: WallTime,
    sides: Sides,
) -> Result<Made<AppleDeviceEvent>, Refusal> {
    let mut session = build_session(0x1227_1002)?;
    let audio = bank();
    let node = AudioRenderNode::new(audio.encode(), HZ, 1, false)?;
    let sender = node.sender();
    let reader = session.reader();
    let mut sound = Sound::new(&audio, reader);
    let mut open_gen = 0u32;

    let hosted = HostedWorld::new(session, None)?
        .with_posts(parse_post)
        .with_audio_output(node)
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
    RenderedWorld::from_hosted_with_surface(hosted, PlaysSurface { last: None }, sides, kept, at)
}

const REGISTRY: &[WorldRow] = &[
    WorldRow {
        surface: "silent",
        make: make_silent,
    },
    WorldRow {
        surface: "sound",
        make: make_sounding,
    },
];

extern "C" fn on_signal(ctx: usize) {
    let count = unsafe { &*(ctx as *const AtomicUsize) };
    count.fetch_add(1, Ordering::SeqCst);
}

extern "C" fn on_release(ctx: usize) {
    if ctx != 0 {
        let _ = unsafe { Arc::from_raw(ctx as *const AtomicUsize) };
    }
}

fn wait_record(handle: *mut ExactWorldHandle, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut buf = [0u8; 256];
    let mut last = String::new();
    while Instant::now() < deadline {
        let n = unsafe { exact_world_take_record(handle, buf.as_mut_ptr(), buf.len()) };
        if n > 0 {
            last = String::from_utf8(buf[..n].to_vec()).unwrap();
            if last.contains(needle) {
                return last;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for record containing {needle:?}; last={last:?}");
}

fn wait_audio(handle: *mut ExactWorldHandle) -> *mut ExactWorldAudioHandle {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let audio = unsafe { exact_world_audio_retain(handle) };
        if !audio.is_null() {
            return audio;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for exact_world_audio_retain");
}

#[test]
fn silent_world_returns_null_audio_handle_and_never_opens_audio() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let ctx = Arc::into_raw(Arc::clone(&wakes)) as usize;
    let name = b"silent";
    let handle = unsafe {
        mount_c(
            REGISTRY,
            name.as_ptr(),
            name.len(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            [64, 64],
            1.0,
            ctx,
            Some(on_signal),
            Some(on_release),
        )
    };
    assert!(!handle.is_null());
    let rec = wait_record(handle, r#""plays":0"#);
    assert!(rec.contains(r#""plays":0"#));
    let audio = unsafe { exact_world_audio_retain(handle) };
    assert!(
        audio.is_null(),
        "silent world MUST return NULL from exact_world_audio_retain (P9)"
    );
    unsafe { exact_world_close(handle) };
}

#[test]
fn sounding_world_renders_planar_pcm_handles_interruption_rate_switch_and_outlives_close() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let ctx = Arc::into_raw(Arc::clone(&wakes)) as usize;
    let name = b"sound";
    let handle = unsafe {
        mount_c(
            REGISTRY,
            name.as_ptr(),
            name.len(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            [64, 64],
            1.0,
            ctx,
            Some(on_signal),
            Some(on_release),
        )
    };
    assert!(!handle.is_null());
    let _ = wait_record(handle, r#""plays":0"#);

    let audio = wait_audio(handle);
    assert!(unsafe { exact_world_audio_configure(audio, 48_000) });

    // Trigger chime on the live frame thread.
    let ping = b"ping";
    assert!(unsafe { exact_world_post_message(handle, ping.as_ptr(), ping.len()) });
    let _ = wait_record(handle, r#""plays":1"#);

    // Pull planar stereo buffers until audible chime samples emerge.
    let mut left = vec![0.0f32; 512];
    let mut right = vec![0.0f32; 512];
    let mut peak = 0.0f32;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && peak < 1e-3 {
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
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(
        peak > 1e-3,
        "expected audible PCM through C ABI, peak={peak}"
    );

    // OS audio interruption fades smoothly to exact silence.
    unsafe { exact_world_audio_set_interrupted(audio, true) };
    for _ in 0..3 {
        let m = unsafe {
            exact_world_audio_render_planar(
                audio,
                left.as_mut_ptr(),
                right.as_mut_ptr(),
                512,
                48_000,
            )
        };
        assert_eq!(m, 0);
    }
    assert!(
        left.iter().chain(right.iter()).all(|&s| s == 0.0),
        "interrupted audio must fade to exact silence"
    );
    unsafe { exact_world_audio_set_interrupted(audio, false) };

    // Hardware route/rate change reports mismatch rate without crashing and reconfigures cleanly.
    let mismatch = unsafe {
        exact_world_audio_render_planar(audio, left.as_mut_ptr(), right.as_mut_ptr(), 512, 44_100)
    };
    assert_eq!(mismatch, 44_100);
    assert!(left.iter().all(|&s| s == 0.0));
    assert!(unsafe { exact_world_audio_configure(audio, 44_100) });
    assert_eq!(
        unsafe {
            exact_world_audio_render_planar(
                audio,
                left.as_mut_ptr(),
                right.as_mut_ptr(),
                512,
                44_100,
            )
        },
        0
    );

    // Lifetime soundness: close world handle BEFORE releasing ExactWorldAudioHandle.
    unsafe { exact_world_close(handle) };
    let after_close = unsafe {
        exact_world_audio_render_planar(audio, left.as_mut_ptr(), right.as_mut_ptr(), 256, 44_100)
    };
    assert_eq!(after_close, 0);
    assert!(left.iter().all(|s| s.is_finite()));

    unsafe { exact_world_audio_release(audio) };
}

#[test]
fn seeded_null_ended_invalid_rate_and_aliased_buffers_are_refused() {
    // Null handle guards.
    assert!(unsafe { exact_world_audio_retain(std::ptr::null_mut()) }.is_null());
    assert!(!unsafe { exact_world_audio_configure(std::ptr::null_mut(), 48_000) });
    let mut left = [1.0f32; 64];
    let mut right = [1.0f32; 64];
    assert_eq!(
        unsafe {
            exact_world_audio_render_planar(
                std::ptr::null_mut(),
                left.as_mut_ptr(),
                right.as_mut_ptr(),
                64,
                48_000,
            )
        },
        0
    );
    unsafe { exact_world_audio_set_interrupted(std::ptr::null_mut(), true) };
    unsafe { exact_world_audio_release(std::ptr::null_mut()) };

    // Ended handle from unknown surface returns NULL from audio_retain.
    let unknown = b"missing";
    let ended = unsafe {
        mount_c(
            REGISTRY,
            unknown.as_ptr(),
            unknown.len(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            [64, 64],
            1.0,
            0,
            None,
            None,
        )
    };
    assert!(unsafe { exact_world_ended(ended) });
    assert!(unsafe { exact_world_audio_retain(ended) }.is_null());
    unsafe { exact_world_close(ended) };

    // Sounding handle refuses invalid sample rates and aliased left/right pointers safely.
    let name = b"sound";
    let handle = unsafe {
        mount_c(
            REGISTRY,
            name.as_ptr(),
            name.len(),
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            [64, 64],
            1.0,
            0,
            None,
            None,
        )
    };
    let _ = wait_record(handle, r#""plays":0"#);
    let audio = wait_audio(handle);
    assert!(!unsafe { exact_world_audio_configure(audio, 0) });
    assert!(!unsafe { exact_world_audio_configure(audio, 4_000) });
    assert!(!unsafe { exact_world_audio_configure(audio, 384_000) });
    assert!(unsafe { exact_world_audio_configure(audio, 48_000) });

    // Aliased left == right refused without UB.
    let mut aliased = [0.25f32; 128];
    assert_eq!(
        unsafe {
            exact_world_audio_render_planar(
                audio,
                aliased.as_mut_ptr(),
                aliased.as_mut_ptr(),
                64,
                48_000,
            )
        },
        0
    );
    // Partially overlapping left and right refused without UB.
    assert_eq!(
        unsafe {
            exact_world_audio_render_planar(
                audio,
                aliased.as_mut_ptr(),
                aliased.as_mut_ptr().add(16),
                64,
                48_000,
            )
        },
        0
    );

    unsafe { exact_world_audio_release(audio) };
    unsafe { exact_world_close(handle) };
}
