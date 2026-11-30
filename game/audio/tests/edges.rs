//! The mixer's and the command builder's edges: nothing admitted can jam it or make
//! a sample that is not a number, there is one listener, a source that loses its
//! pose is heard unplaced, a sound that changes bus is followed in the timeline,
//! every boundary fades, and the clock follows histories and late commands.
//!
//! As in `audio.rs`, each check returns what it found wrong, and each `seeded_` test
//! requires it to refuse one broken behaviour for the stated reason.

#[macro_use]
mod common;

#[path = "edges/world_pose.rs"]
mod world_pose;

use common::*;
use exact_game_audio::Fault as AudioFault;
use exact_game_audio::Refused;
use exact_game_audio::*;
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

fn at(tick: u64, offset: u32, kind: AudioKind) -> AudioCommand {
    AudioCommand {
        at: Tick(tick),
        offset,
        kind,
    }
}

fn voice(sound: SoundId) -> VoiceState {
    VoiceState {
        sound,
        bus: MUSIC,
        gain: Track::constant(1.0),
        pitch: Track::constant(1.0),
        place: None,
    }
}

fn start(n: u64, voice: VoiceState) -> AudioKind {
    AudioKind::Start {
        key: VoiceKey::Instance(n),
        voice,
    }
}

fn play(n: u32, sound: SoundId, pitch: Pitch) -> AudioKind {
    let key = CueKey {
        tick: Tick(0),
        kind: PLAY.id,
        source: None,
        n,
    };
    let play = Play {
        sound,
        bus: EFFECTS,
        gain: Gain::UNITY,
        pitch,
        place: None,
    };
    AudioKind::Play { key, play }
}

/// The largest step between two samples of a channel.
fn largest_step(samples: &[f32], channel: usize) -> f32 {
    let one: Vec<f32> = samples.chunks(2).map(|f| f[channel]).collect();
    let steps = one.windows(2).map(|w| (w[1] - w[0]).abs());
    steps.fold(0.0, f32::max)
}

/// What a call panicked with.
fn panics(call: impl FnOnce() -> Check) -> Option<String> {
    let caught = catch_unwind(AssertUnwindSafe(call)).err()?;
    let text = caught.downcast_ref::<String>().cloned();
    text.or_else(|| caught.downcast_ref::<&str>().map(|s| s.to_string()))
}

// A one-shot that never moves through its samples is refused when it is queued.

fn stuck_shot(seed: Option<AudioFault>) -> Check {
    let thud = SoundId::named("thud");
    for (rate, source_rate, pitch) in [(RATE, RATE, Pitch(0)), (1_000_000, 1, Pitch(1))] {
        let one = Source::Samples(Samples::mono(source_rate, vec![16_384]));
        let audio = Audio::new().bus("effects").sound("thud", one);
        let mut mixer = mixer_of(rate, &audio, seed);
        let mut stream = Stream::begin(1, Tick(0), rate, HZ);
        mixer.push(&stream.batch([])).map_err(text)?;
        let pushed = mixer.push(&stream.batch([at(0, 0, play(0, thud, pitch))]));
        let id = format!("of sound {:#018x} at pitch", thud.0);
        let named = |e: &Refused| e.to_string().contains(&id);
        ensure!(
            pushed.as_ref().is_err_and(named),
            "a one-shot at pitch {} was queued at {rate} frames a second: {pushed:?}",
            pitch.0
        );
    }
    Ok(())
}

#[test]
fn a_one_shot_that_never_advances_is_refused_by_its_id() {
    stuck_shot(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_mixer_that_queues_a_stuck_one_shot_is_refused() {
    refused(
        stuck_shot(Some(AudioFault::AcceptStuckShot)),
        "a one-shot at pitch 0 was queued",
    );
}

// Nothing admitted makes a sample that is not a number.

fn bounded(seed: Option<AudioFault>) -> Check {
    let full = || Source::Samples(Samples::mono(RATE, vec![i16::MIN; 480]));
    let square = Source::Oscillator(Oscillator {
        wave: Wave::Square,
        hz: 1_000.0,
        seconds: 1.0,
        envelope: Envelope::default(),
    });
    let audio = Audio::new()
        .bus("music")
        .bus("effects")
        .sound("full", full())
        .sound("square", square);
    let (full, square) = (SoundId::named("full"), SoundId::named("square"));
    let mut mixer = mixer_of(RATE, &audio, seed);
    let mut stream = Stream::begin(1, Tick(0), RATE, HZ);
    mixer.push(&stream.batch([])).map_err(text)?;
    for x in [256.0, f32::MAX, f32::INFINITY, f32::NAN, -1.0] {
        let louder = VoiceState {
            gain: Track::constant(x),
            ..voice(full)
        };
        let higher = VoiceState {
            pitch: Track {
                target: x,
                ticks: 4,
                ..Track::constant(1.0)
            },
            ..voice(full)
        };
        for state in [louder, higher] {
            // A refused batch is not taken: the next batch has its sequences.
            let pushed = mixer.push(&stream.clone().batch([at(0, 0, start(0, state))]));
            ensure!(
                pushed.is_err(),
                "a voice's gain or pitch of {x} was admitted"
            );
        }
    }
    let nan = AudioKind::Listener {
        position: Vec3::ZERO,
        rotation: Quat {
            x: f32::NAN,
            ..Quat::IDENTITY
        },
    };
    let pushed = mixer.push(&stream.clone().batch([at(0, 0, nan)]));
    ensure!(pushed.is_err(), "a listener's rotation of NaN was admitted");

    // Every value at its bound: the slots full of the loudest voices, placed from one
    // end of `f32`'s range to the other, both buses and the master as loud as a gain
    // goes, a rotation of no length, and then the master ramped to zero.
    let most = 255.999_98_f32;
    let mut commands = Vec::new();
    let ends = [
        None,
        Some(Vec3::ZERO),
        Some(Vec3::new(f32::MAX, -f32::MAX, f32::MAX)),
    ];
    for n in 0..256 {
        let state = VoiceState {
            sound: if n % 2 == 0 { full } else { square },
            bus: if n % 3 == 0 { MUSIC } else { EFFECTS },
            gain: Track::constant(most),
            pitch: Track::constant(most),
            place: ends[n as usize % 3],
        };
        commands.push(at(0, 0, start(n, state)));
    }
    for bus in [BusId::MASTER, MUSIC, EFFECTS] {
        let gain = Gain(Gain::new(most).0);
        commands.push(at(0, 0, AudioKind::BusGain { bus, gain }));
    }
    let zero = Quat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    let far = Vec3::new(-f32::MAX, f32::MAX, -f32::MAX);
    commands.push(at(
        1,
        0,
        AudioKind::Listener {
            position: far,
            rotation: zero,
        },
    ));
    let master = AudioKind::BusGain {
        bus: BusId::MASTER,
        gain: Gain::ZERO,
    };
    commands.push(at(2, 0, master));
    mixer.push(&stream.batch(commands)).map_err(text)?;
    let r = rendered(&mut mixer, 0..5)?;
    let mut levels = r.levels.iter().flat_map(|(_, l)| l);
    let numbers = levels.all(|l| l.peak.is_finite() && l.rms.is_finite());
    ensure!(
        r.samples.iter().all(|s| s.is_finite()) && numbers,
        "a sample is not a number at the bounds"
    );
    ensure!(
        r.samples[(3 * TICK * 2) as usize..]
            .iter()
            .all(|s| *s == 0.0),
        "the master ramped to zero is not silent"
    );
    ensure!(r.master()[0].clipped > 0, "the loudest voices did not clip");
    Ok(())
}

#[test]
fn every_value_at_its_bound_renders_numbers() {
    bounded(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_unbounded_voice_gain_is_refused() {
    refused(
        bounded(Some(AudioFault::Unbounded)),
        "a voice's gain or pitch of 256 was admitted",
    );
}

// An offset past its tick is refused when pushed, and nothing renders a panic.

fn offsets(seed: Option<AudioFault>) -> Check {
    let (mut mixer, mut stream) = begun(seed);
    let past = at(3, TICK as u32, start(0, voice(DRONE)));
    let pushed = mixer.push(&stream.batch([past]));
    ensure!(
        pushed.is_err(),
        "an offset of {TICK} in a tick of {TICK} samples was admitted"
    );
    let mut out = Rendered::default();
    let refusals = [
        mixer.render(Tick(1)..Tick(2), HZ, &mut out),
        mixer.render(Tick(0)..Tick(1), 30, &mut out),
        Mixer::new(RATE, &sounds()).render(Tick(0)..Tick(1), HZ, &mut out),
    ];
    ensure!(
        refusals.iter().all(|r| r.is_err()),
        "a render out of turn, at another rate or of no history was taken: {refusals:?}"
    );
    rendered(&mut mixer, 0..4).map(drop)
}

#[test]
fn an_offset_past_its_tick_is_refused_when_pushed() {
    offsets(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_mixer_that_takes_any_offset_is_refused() {
    refused(
        offsets(Some(AudioFault::AcceptAnyOffset)),
        "an offset of 800 in a tick of 800 samples was admitted",
    );
}

// A start past the slots is reported with its key, and may be tried again.

fn past_the_slots(seed: Option<AudioFault>) -> Check {
    let (mut mixer, mut stream) = begun(seed);
    let starts = (0..257).map(|n| at(0, 0, start(n, voice(DRONE))));
    mixer.push(&stream.batch(starts)).map_err(text)?;
    let r = rendered(&mut mixer, 0..1)?;
    let last = SoundKey::Voice(VoiceKey::Instance(256));
    ensure!(
        r.dropped == [last],
        "past the slots, the render dropped {:?}",
        r.dropped
    );
    let stop = AudioKind::Stop {
        key: VoiceKey::Instance(0),
    };
    let again = [at(1, 0, stop), at(2, 0, start(256, voice(DRONE)))];
    mixer.push(&stream.batch(again)).map_err(text)?;
    let r = rendered(&mut mixer, 1..3)?;
    let tried = r.sounds.iter().find(|s| s.key == last);
    ensure!(
        tried.is_some_and(|s| s.onset == 2 * TICK) && r.dropped.is_empty(),
        "a start tried again after a slot was free sounded {tried:?}"
    );
    Ok(())
}

#[test]
fn a_start_past_the_slots_is_reported_and_may_be_tried_again() {
    past_the_slots(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_start_dropped_silently_is_refused() {
    refused(
        past_the_slots(Some(AudioFault::DropSilently)),
        "past the slots, the render dropped []",
    );
}

// One listener a world.

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
struct HearArgs {
    /// Entities that hear from the start, at x = 5, 6 and so on.
    listeners: u32,
    /// The tick another entity begins to hear. Zero: never.
    another: u64,
    /// The tick the first entity stops hearing. Zero: never.
    deaf: u64,
    /// An instance declares a listener too.
    instance: bool,
    /// The tick the first entity's transform is taken off, and five ticks before it,
    /// another entity's. Zero: never.
    unplace: u64,
    /// The tick the first entity's transform is put back. Zero: never.
    replace: u64,
}

struct Hear;

fn ears(w: &mut World, n: u32) -> Entity {
    let pose = Pose {
        translation: Vec3::new(5.0 + n as f32, 0.0, 0.0),
        ..Pose::IDENTITY
    };
    w.spawn((Ears { on: true }, Transform(pose)))
}

impl Game for Hear {
    type Args = HearArgs;

    fn registration() -> Registration {
        Registration::new()
            .list(exact_game_audio::list())
            .list(common::list())
    }

    fn setup(w: &mut World, args: &HearArgs) {
        for n in 0..args.listeners {
            ears(w, n);
        }
        if args.unplace > 0 {
            w.spawn((Emitter { shot: 0 }, Transform(Pose::IDENTITY)));
        }
    }

    fn tick(w: &mut World, _: &Input, args: &HearArgs) {
        let now = w.tick().0;
        if args.another > 0 && now == args.another {
            ears(w, 9);
        }
        let first = w.query::<&Ears>().iter().map(|(e, _)| e).next();
        let other = w.query::<&Emitter>().iter().map(|(e, _)| e).next();
        match now {
            0 => {}
            n if n + 5 == args.unplace => other.into_iter().for_each(|e| {
                w.remove::<Transform>(e);
            }),
            n if n == args.unplace => first.into_iter().for_each(|e| {
                w.remove::<Transform>(e);
            }),
            n if n == args.replace => first.into_iter().for_each(|e| {
                let back = Pose {
                    translation: Vec3::new(5.0, 0.0, 0.0),
                    ..Pose::IDENTITY
                };
                w.insert(e, Transform(back));
            }),
            _ => {}
        }
        if args.deaf > 0 && w.tick().0 == args.deaf {
            let first = w.query::<&Ears>().iter().map(|(e, _)| e).next();
            first
                .into_iter()
                .for_each(|e| w.require_mut::<Ears>(e).on = false);
        }
    }

    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.each::<Ears>(w, |_, ears, out| {
            if ears.on {
                out.look(Listener);
            }
        });
        p.global(|out| {
            if out.resource::<Chorus>(w).instances > 0 {
                out.instance(&0u32).look(Listener);
            }
        });
    }
}

fn hear(args: HearArgs, ticks: u64, seed: Option<AudioFault>) -> Result<Host, String> {
    let mut sim = Sim::new::<Hear>(args, 1, Identity::default()).map_err(text)?;
    let instances = args.instance as u32;
    sim.edit(|w| w.insert_resource(Chorus { instances }));
    let mut host = Host::new(&sim, mixer(None));
    host.seed = seed;
    for _ in 0..ticks {
        host.advance(&mut sim, 1)?;
    }
    Ok(host)
}

/// Where the listener was put, and from which tick. A listener that appears is put
/// there by its look and by its pose, which says the same.
fn listeners_at(made: &[AudioCommand]) -> Vec<(u64, f32)> {
    let at = |c: &AudioCommand| match c.kind {
        AudioKind::Listener { position, .. } => Some((c.at.0, position.x)),
        _ => None,
    };
    let mut put: Vec<_> = made.iter().filter_map(at).collect();
    put.dedup();
    put
}

fn one_listener(seed: Option<AudioFault>) -> Check {
    let two = "two entities declare a `Listener`";
    let paths = [
        (
            "at once",
            HearArgs {
                listeners: 2,
                ..HearArgs::default()
            },
            two,
        ),
        (
            "later",
            HearArgs {
                listeners: 1,
                another: 10,
                ..HearArgs::default()
            },
            two,
        ),
        (
            "on an instance",
            HearArgs {
                listeners: 1,
                instance: true,
                ..HearArgs::default()
            },
            "declared on an instance",
        ),
    ];
    for (path, args, why) in paths {
        let panicked = panics(|| hear(args, 20, seed).map(drop));
        ensure!(
            panicked.as_ref().is_some_and(|p| p.contains(why)),
            "a second listener {path} was taken: {panicked:?}"
        );
    }
    // After a restore the store starts over, and both listeners are in it at once.
    let args = HearArgs {
        listeners: 1,
        another: 10,
        ..HearArgs::default()
    };
    let restored = panics(|| {
        let mut sim = Sim::new::<Hear>(args, 1, Identity::default()).map_err(text)?;
        sim.edit(|w| w.insert_resource(Chorus::default()));
        sim.hold_confirmation();
        let mut host = Host::new(&sim, mixer(None));
        host.seed = seed;
        sim.step(12);
        let checkpoint = sim.checkpoint();
        host.restore(&mut sim, &checkpoint)
    });
    ensure!(
        restored.as_ref().is_some_and(|p| p.contains(two)),
        "a second listener after a restore was taken: {restored:?}"
    );

    // When the one listener goes, the listener is the origin.
    let host = hear(
        HearArgs {
            listeners: 1,
            deaf: 10,
            ..HearArgs::default()
        },
        20,
        seed,
    )?;
    let heard = listeners_at(&host.made);
    ensure!(
        heard == [(0, 5.0), (10, 0.0)],
        "the listener was at {heard:?} as the one listener went"
    );

    // A rebuild to a world with no listener puts it back at the origin.
    let args = HearArgs {
        another: 10,
        ..HearArgs::default()
    };
    let mut sim = Sim::new::<Hear>(args, 1, Identity::default()).map_err(text)?;
    sim.edit(|w| w.insert_resource(Chorus::default()));
    sim.hold_confirmation();
    let mut host = Host::new(&sim, mixer(None));
    host.seed = seed;
    host.advance(&mut sim, 5)?;
    let checkpoint = sim.checkpoint();
    host.advance(&mut sim, 10)?;
    let before = host.made.len();
    host.restore(&mut sim, &checkpoint)?;
    let heard = listeners_at(&host.made[before..]);
    ensure!(
        heard == [(4, 0.0)],
        "a rebuild left the listener where the abandoned ticks put it: {heard:?}"
    );
    Ok(())
}

#[test]
fn a_world_has_one_listener_and_a_rebuild_restates_it() {
    one_listener(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_second_listener_taken_is_refused() {
    refused(
        one_listener(Some(AudioFault::SecondListener)),
        "a second listener at once was taken",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_rebuild_that_forgets_the_listener_is_refused() {
    refused(
        one_listener(Some(AudioFault::ForgetListener)),
        "a rebuild left the listener where",
    );
}

// A listener that loses its pose hears from the origin.

fn listener_unplaced(seed: Option<AudioFault>) -> Check {
    // Another entity loses its pose at tick 5, the listener at 10 and gets it back at
    // 15: only the listener's own moves it, to the origin and back.
    let args = HearArgs {
        listeners: 1,
        unplace: 10,
        replace: 15,
        ..HearArgs::default()
    };
    let host = hear(args, 20, seed)?;
    let heard = listeners_at(&host.made);
    ensure!(
        heard == [(0, 5.0), (10, 0.0), (15, 5.0)],
        "the listener was at {heard:?} as its pose was taken off and put back"
    );
    Ok(())
}

#[test]
fn a_listener_that_loses_its_pose_hears_from_the_origin() {
    listener_unplaced(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_listener_that_keeps_a_lost_pose_is_refused() {
    refused(
        listener_unplaced(Some(AudioFault::KeepLostListener)),
        "the listener was at [(0, 5.0), (15, 5.0)]",
    );
}

// A source that loses its pose stops being placed.

fn lost_pose(seed: Option<AudioFault>) -> Check {
    let args = HumArgs {
        at: Some(Vec3::new(-4.0, 0.0, 0.0)),
        unplace: 20,
        change: 1_000,
        ..HumArgs::default()
    };
    let mut sim = Sim::new::<Hum>(args, 1, Identity::default()).map_err(text)?;
    let mut host = Host::new(&sim, mixer(None));
    host.seed = seed;
    for _ in 0..40 {
        host.advance(&mut sim, 1)?;
    }
    let r = host.render(&sim)?;
    let (left, right) = (
        peak(&r.samples, 0, 10..20, 0),
        peak(&r.samples, 0, 10..20, 1),
    );
    ensure!(
        left > 4.0 * right,
        "the placed voice was heard {left} left and {right} right"
    );
    let (left, right) = (
        peak(&r.samples, 0, 25..40, 0),
        peak(&r.samples, 0, 25..40, 1),
    );
    ensure!(
        left == right && left > 0.9,
        "the voice stayed placed after its source lost its pose: {left} left, {right} right"
    );
    Ok(())
}

#[test]
fn a_voice_whose_source_loses_its_pose_is_heard_unplaced() {
    lost_pose(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_voice_that_keeps_a_lost_pose_is_refused() {
    refused(
        lost_pose(Some(AudioFault::KeepLostPose)),
        "the voice stayed placed after its source lost its pose",
    );
}

// The timeline follows a voice across buses.

fn across_buses(seed: Option<AudioFault>) -> Check {
    let key = VoiceKey::Instance(4);
    let moved = AudioKind::Change {
        key,
        voice: VoiceState {
            bus: EFFECTS,
            ..voice(DRONE)
        },
    };
    let commands = [at(1, 0, start(4, voice(DRONE))), at(3, 100, moved)];
    let change = 3 * TICK + 100;
    let expected = [
        (MUSIC, TICK, TICK, Some(change)),
        (EFFECTS, TICK, change, None),
    ];
    // Rendered in one call, and two ticks at a time.
    for step in [6, 2] {
        let (mut mixer, mut stream) = begun(seed);
        mixer.push(&stream.batch(commands)).map_err(text)?;
        let mut spans = Vec::new();
        for t in (0..6).step_by(step) {
            spans.extend(rendered(&mut mixer, t..t + step as u64)?.sounds);
        }
        // A span still playing at a render's end is continued by the next render's.
        let mut seen: Vec<(BusId, u64, u64, Option<u64>)> = Vec::new();
        for s in spans {
            let span = (s.bus, s.onset, s.from, s.end);
            match seen.iter_mut().find(|t| (t.0, t.2) == (s.bus, s.from)) {
                Some(t) => *t = span,
                None => seen.push(span),
            }
        }
        ensure!(
            seen == expected,
            "a voice that moved from music to effects has the spans {seen:?}"
        );
    }
    Ok(())
}

#[test]
fn the_timeline_follows_a_voice_across_buses() {
    across_buses(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_span_that_keeps_its_bus_is_refused() {
    refused(
        across_buses(Some(AudioFault::SpanKeepsBus)),
        "a voice that moved from music to effects has the spans",
    );
}

// No clicks at a boundary.

fn no_clicks(seed: Option<AudioFault>) -> Check {
    // Stated before the run: a constant half rises and falls over the fade, so it
    // steps by 0.5 / 48 at most; a 440 Hz sine of amplitude a half steps by its own
    // slope, 0.5 × 2π × 440 / 48,000, and the fade's 0.5 / 48 at most. Each bound
    // allows a hundredth more, for rounding.
    let level = 0.5 / FADE as f32 * 1.01;
    let sine = 0.5 * (std::f32::consts::TAU * 440.0 / RATE as f32 + 1.0 / FADE as f32) * 1.01;
    let beep = VoiceState {
        gain: Track::constant(0.5),
        ..voice(BEEP)
    };
    let stop = |tick, offset| {
        at(
            tick,
            offset,
            AudioKind::Stop {
                key: VoiceKey::Instance(0),
            },
        )
    };
    let cases: [(&str, Vec<AudioCommand>, f32); 4] = [
        (
            "a constant sample started and stopped mid-tick",
            vec![at(2, 123, start(0, voice(LEVEL))), stop(5, 400)],
            level,
        ),
        // At tick 12 and 64 samples the beep is 15.25 cycles in: at its peak.
        (
            "a 440 Hz beep cut at its peak",
            vec![at(10, 0, start(0, beep)), stop(12, 64)],
            sine,
        ),
        (
            "a constant sample silenced mid-tick",
            vec![
                at(1, 0, start(0, voice(LEVEL))),
                at(3, 300, AudioKind::Silence),
            ],
            level,
        ),
        (
            "a constant one-shot that ends by itself",
            vec![at(1, 0, play(0, LEVEL, Pitch::UNITY))],
            level,
        ),
    ];
    for (what, commands, bound) in cases {
        let (mut mixer, mut stream) = begun(seed);
        mixer.push(&stream.batch(commands)).map_err(text)?;
        let r = rendered(&mut mixer, 0..14)?;
        let step = largest_step(&r.samples, 0);
        ensure!(step <= bound, "{what} steps by {step}, past {bound}");
        ensure!(step > 0.0, "{what} is not heard");
    }
    // The end of a history fades out what it played.
    let (mut mixer, mut stream) = begun(seed);
    mixer
        .push(&stream.batch([at(1, 0, start(0, voice(LEVEL)))]))
        .map_err(text)?;
    let mut heard = rendered(&mut mixer, 0..3)?.samples;
    let mut next = Stream::begin(2, Tick(500), RATE, HZ);
    mixer.push(&next.batch([])).map_err(text)?;
    let mut out = Rendered::default();
    mixer
        .render(Tick(500)..Tick(502), HZ, &mut out)
        .map_err(text)?;
    heard.extend(&out.samples);
    let step = largest_step(&heard, 0);
    ensure!(
        step <= level,
        "the end of a history steps by {step}, past {level}"
    );
    Ok(())
}

#[test]
fn no_start_stop_or_cut_clicks() {
    no_clicks(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_boundary_that_is_not_faded_is_refused() {
    refused(
        no_clicks(Some(AudioFault::NoFade)),
        "a constant sample started and stopped mid-tick steps by",
    );
}

// A clock a device can follow.

fn clock(seed: Option<AudioFault>) -> Check {
    let (mut mixer, mut stream) = begun(seed);
    mixer
        .push(&stream.batch([at(1, 0, start(0, voice(DRONE)))]))
        .map_err(text)?;
    // The caller keeps one render while it asks for the next.
    let (mut a, mut b) = (Rendered::default(), Rendered::default());
    mixer.render(Tick(0)..Tick(5), HZ, &mut a).map_err(text)?;
    let kept = a.samples.clone();
    mixer.render(Tick(5)..Tick(10), HZ, &mut b).map_err(text)?;
    ensure!(
        a.samples == kept && a.ticks == (Tick(0)..Tick(5)) && b.ticks == (Tick(5)..Tick(10)),
        "the render kept was changed by the next"
    );
    let slower = mixer.render(Tick(10)..Tick(12), 30, &mut b);
    ensure!(
        slower.is_err(),
        "a render at 30 ticks a second was taken without a new history"
    );
    // A new history, at another tick rate, continues the samples.
    let mut slow = Stream::begin(2, Tick(100), RATE, 30);
    mixer.push(&slow.batch([])).map_err(text)?;
    mixer
        .render(Tick(100)..Tick(103), 30, &mut a)
        .map_err(text)?;
    ensure!(
        a.first == 10 * TICK && a.samples.len() as u64 == 2 * 3 * 2 * TICK,
        "the new history's render began at {} with {} frames",
        a.first,
        a.samples.len() / 2
    );
    let headless = Batch {
        history: 3,
        rate: RATE,
        hz: 30,
        first: 0,
        commands: vec![at(200, 0, AudioKind::Silence)],
    };
    let refusals = [
        mixer.push(&Stream::begin(1, Tick(0), RATE, HZ).batch([])),
        mixer.push(&headless),
        mixer.render(Tick(103)..Tick(104), HZ, &mut b),
    ];
    ensure!(
        refusals.iter().all(|r| r.is_err()),
        "an older history, a history without `History` or the old rate was taken: {refusals:?}"
    );

    // A command for a tick already rendered starts at the cursor, reported late.
    let shot = slow.batch([at(101, 0, play(0, BEEP, Pitch::UNITY))]);
    mixer.push(&shot).map_err(text)?;
    mixer
        .render(Tick(103)..Tick(104), 30, &mut b)
        .map_err(text)?;
    let cursor = 10 * TICK + 3 * 2 * TICK;
    let heard = b
        .sounds
        .iter()
        .find(|s| matches!(s.key, SoundKey::OneShot(_)));
    let late = Late {
        sequence: shot.first,
        by: 2 * 2 * TICK,
    };
    ensure!(
        heard.is_some_and(|s| s.onset == cursor) && b.late == [late],
        "a late one-shot sounded {heard:?}, reported {:?}",
        b.late
    );
    Ok(())
}

#[test]
fn the_clock_follows_histories_and_late_commands() {
    clock(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_render_at_another_rate_is_refused() {
    refused(
        clock(Some(AudioFault::AnyRate)),
        "a render at 30 ticks a second was taken without a new history",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_late_command_dropped_is_refused() {
    refused(
        clock(Some(AudioFault::DropLate)),
        "a late one-shot sounded None",
    );
}

// A ramp keeps its own length across histories.

fn master(gain: f32) -> AudioKind {
    AudioKind::BusGain {
        bus: BusId::MASTER,
        gain: Gain::new(gain),
    }
}

fn finite(r: &Rendered) -> bool {
    r.samples.iter().all(|s| s.is_finite())
}

fn ramp_pairs(seed: Option<AudioFault>) -> Check {
    // Stated before the run: the master's gain stays between the gains it is given,
    // 1 and 0, so the constant half a voice plays peaks at a half at most, and every
    // sample is a number. Each pair leaves a ramp of 800 samples unfinished, then
    // plays a history of one-sample ticks.
    let mut mixer = mixer(seed);
    let mut out = Rendered::default();
    for pair in 0..200 {
        let mut slow = Stream::begin(2 * pair + 1, Tick(0), RATE, HZ);
        let commands = [
            at(0, 0, start(0, voice(LEVEL))),
            at(0, 0, master(0.0)),
            at(0, 799, master(0.0)),
        ];
        mixer.push(&slow.batch(commands)).map_err(text)?;
        mixer.render(Tick(0)..Tick(1), HZ, &mut out).map_err(text)?;
        let peak = out.master()[0].peak;
        ensure!(
            finite(&out) && peak <= 0.5,
            "after {pair} pairs of histories the master peaks at {peak}, past 0.5"
        );
        let mut fast = Stream::begin(2 * pair + 2, Tick(0), RATE, RATE);
        mixer.push(&fast.batch([])).map_err(text)?;
        mixer
            .render(Tick(0)..Tick(1), RATE, &mut out)
            .map_err(text)?;
        ensure!(
            finite(&out),
            "after {pair} pairs a one-sample tick is {:?}",
            out.samples
        );
    }
    Ok(())
}

#[test]
fn a_ramp_left_unfinished_by_a_history_never_grows() {
    ramp_pairs(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_ramp_finished_at_the_new_tick_grows_and_is_refused() {
    refused(
        ramp_pairs(Some(AudioFault::RampTakesNewTick)),
        "after 1 pairs of histories the master peaks at",
    );
}

fn ramp_across(seed: Option<AudioFault>) -> Check {
    // The master ramps from 1 to a quarter from sample 400, and a history of 240
    // ticks a second begins at sample 800 with a voice of its own. Stated before the
    // run: the ramp goes on along its own 800 samples, so the master's gain `i`
    // samples into the new history is 1/4 + 3/4 (400 − i) / 800, and from sample 400
    // it is the quarter. Past the old voice's fade and the new one's attack, which
    // sum to the one constant half, each sample is a half at that gain.
    let mut mixer = mixer(seed);
    let mut first = Stream::begin(1, Tick(0), RATE, HZ);
    let commands = [at(0, 0, start(0, voice(LEVEL))), at(0, 400, master(0.25))];
    mixer.push(&first.batch(commands)).map_err(text)?;
    let mut out = Rendered::default();
    mixer.render(Tick(0)..Tick(1), HZ, &mut out).map_err(text)?;
    let mut fast = Stream::begin(2, Tick(0), RATE, 240);
    mixer
        .push(&fast.batch([at(0, 0, start(0, voice(LEVEL)))]))
        .map_err(text)?;
    mixer
        .render(Tick(0)..Tick(3), 240, &mut out)
        .map_err(text)?;
    for (i, frame) in out.samples.chunks(2).enumerate().skip(FADE as usize) {
        let left = 400u64.saturating_sub(i as u64) as f32;
        let gain = 0.25 + 0.75 * left / 800.0;
        let off = if i >= 400 {
            frame[0] != 0.125
        } else {
            (frame[0] - 0.5 * gain).abs() > 1e-4
        };
        ensure!(
            !off,
            "{i} samples into the new history the master's gain is {}, not {gain}",
            2.0 * frame[0]
        );
    }
    Ok(())
}

#[test]
fn a_ramp_that_crosses_a_history_lands_on_its_target() {
    ramp_across(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_ramp_that_jumps_at_a_history_is_refused() {
    refused(
        ramp_across(Some(AudioFault::RampTakesNewTick)),
        "48 samples into the new history the master's gain is",
    );
}

// What a history's end fades out is read on its own clock.

fn outgoing(seed: Option<AudioFault>, only: &[&str]) -> Check {
    // A constant half whose gain rises from 0 to 1 over 60 ticks, and a drone whose
    // pitch rises from 1 to 2 over them, play 70 ticks; then a history begins at tick
    // 0 or at 1,000. Stated before the run: both reached their targets on the clock
    // they began on, so each fades out from there over 48 samples, the half by 0.5 / 48
    // a sample at most (a hundredth more for rounding), and each fade is the same
    // bits whichever tick the new history begins at.
    let bound = 0.5 / FADE as f32 * 1.01;
    let rise = |from, to| Track {
        value: from,
        target: to,
        start: Tick(0),
        phase: Default::default(),
        ticks: 60,
        curve: Curve::Linear,
    };
    let sounds = [
        (
            "the half",
            VoiceState {
                gain: rise(0.0, 1.0),
                ..voice(LEVEL)
            },
        ),
        (
            "the drone",
            VoiceState {
                pitch: rise(1.0, 2.0),
                ..voice(DRONE)
            },
        ),
    ];
    let chosen = sounds
        .iter()
        .filter(|(what, _)| only.is_empty() || only.contains(what));
    for &(what, sound) in chosen {
        let mut fades = Vec::new();
        for origin in [0, 1_000] {
            let (mut mixer, mut stream) = begun(seed);
            mixer
                .push(&stream.batch([at(0, 0, start(0, sound))]))
                .map_err(text)?;
            let mut heard = rendered(&mut mixer, 0..70)?.samples;
            let mut next = Stream::begin(2, Tick(origin), RATE, HZ);
            mixer.push(&next.batch([])).map_err(text)?;
            let fade = rendered(&mut mixer, origin..origin + 1)?.samples;
            heard.extend(&fade);
            let step = largest_step(&heard[69 * 2 * TICK as usize..], 0);
            ensure!(
                what != "the half" || step <= bound,
                "{what} steps by {step} as a history begins at tick {origin}, past {bound}"
            );
            fades.push(fade);
        }
        ensure!(
            same_bits(&fades[0], &fades[1]),
            "{what} fades out otherwise into a history at tick 0 than at 1,000"
        );
    }
    Ok(())
}

#[test]
fn a_history_fades_out_what_it_played_on_its_own_clock() {
    outgoing(None, &[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_fade_read_on_the_new_clock_is_refused() {
    refused(
        outgoing(Some(AudioFault::FadeTakesNewClock), &["the half"]),
        "the half steps by 0.5 as a history begins at tick 0",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_pitch_read_on_the_new_clock_is_refused() {
    refused(
        outgoing(Some(AudioFault::FadeTakesNewClock), &["the drone"]),
        "the drone fades out otherwise into a history at tick 0",
    );
}

// A history that begins at the last tick is replaced like any other.

#[test]
fn a_history_that_begins_at_the_last_tick_is_replaced() {
    let mut mixer = mixer(None);
    for (history, at) in [(1, u64::MAX), (2, u64::MAX), (3, 0)] {
        let mut stream = Stream::begin(history, Tick(at), RATE, HZ);
        mixer.push(&stream.batch([])).unwrap();
    }
    let r = rendered(&mut mixer, 0..1).unwrap();
    assert_eq!(r.samples.len(), 2 * TICK as usize);
}

// What a history's end fades out is held where it was on the old clock.

const CURVES: [Curve; 5] = [
    Curve::Linear,
    Curve::EaseIn,
    Curve::EaseOut,
    Curve::EaseInOut,
    Curve::Step,
];

/// The fade into a history that begins at `origin` after 70 ticks of a sound
/// whose gain or pitch follows `track`, released `releasing` frames before the
/// cut; with `silence`, the old history is silenced at the cut instead.
fn cut(
    seed: Option<AudioFault>,
    sound: VoiceState,
    (releasing, origin): (u64, Option<u64>),
) -> Result<Vec<f32>, String> {
    let (mut mixer, mut stream) = begun(seed);
    let mut first = vec![at(0, 0, start(0, sound))];
    if releasing > 0 {
        let stop = AudioKind::Stop {
            key: VoiceKey::Instance(0),
        };
        first.push(at(69, (TICK - releasing) as u32, stop));
    }
    mixer.push(&stream.batch(first)).map_err(text)?;
    rendered(&mut mixer, 0..70)?;
    let tick = match origin {
        Some(origin) => {
            let mut next = Stream::begin(2, Tick(origin), RATE, HZ);
            mixer.push(&next.batch([])).map_err(text)?;
            origin
        }
        None => {
            mixer
                .push(&stream.batch([at(70, 0, AudioKind::Silence)]))
                .map_err(text)?;
            70
        }
    };
    Ok(rendered(&mut mixer, tick..tick + 1)?.samples)
}

fn held(seed: Option<AudioFault>) -> Check {
    // For each curve, a gain from 0.25 to 1 and a pitch from 1 to 2 over 140 ticks
    // are cut at tick 70, mid-way, as the sound sustains and 20 frames into its
    // release. Stated before the run: the gain held is the value at the cursor on
    // the old clock, so the fade is the bits of one whose gain was that value from
    // the start; the pitch held is too, so the fade is within 1e-3 of one silenced
    // at the cut on the old clock, whose pitch rises by under a thousandth across
    // the fade (one held at either end is a twentieth of the drone's cycle off by
    // the fade's end); and each fade is the same bits whichever tick, 0 or
    // 1,000, the new history begins at. A step that falls exactly at the cut (the
    // last case) is a jump the sound was given: the fade holds its target, as the
    // old clock reached it there, and the jump stays.
    let ramp = |from, to, ticks, curve| Track {
        value: from,
        target: to,
        start: Tick(0),
        phase: Default::default(),
        ticks,
        curve,
    };
    let cases = CURVES.iter().map(|c| (*c, 140)).chain([(Curve::Step, 70)]);
    let mut wrong = Vec::new();
    for (curve, ticks) in cases {
        for releasing in [0, 20] {
            let named =
                |what| format!("{curve:?} {what} over {ticks} ticks, {releasing} into release");
            let gain = ramp(0.25, 1.0, ticks, curve);
            let value = gain.at_fraction(Tick(70), 0.0);
            let moving = VoiceState {
                gain,
                ..voice(LEVEL)
            };
            let still = VoiceState {
                gain: Track::constant(value),
                ..voice(LEVEL)
            };
            let fades = [0, 1_000].map(|origin| cut(seed, moving, (releasing, Some(origin))));
            let [Ok(at0), Ok(at1000)] = fades else {
                return Err(format!("{}: refused", named("gain")));
            };
            if !same_bits(&at0, &cut(None, still, (releasing, Some(0)))?) {
                wrong.push(format!(
                    "{} not held at its value at the cut",
                    named("gain")
                ));
            }
            if !same_bits(&at0, &at1000) {
                wrong.push(format!(
                    "{} fades otherwise at tick 0 than at 1,000",
                    named("gain")
                ));
            }
            let pitch = VoiceState {
                pitch: ramp(1.0, 2.0, ticks, curve),
                ..voice(DRONE)
            };
            let fades = [0, 1_000].map(|origin| cut(seed, pitch, (releasing, Some(origin))));
            let [Ok(at0), Ok(at1000)] = fades else {
                return Err(format!("{}: refused", named("pitch")));
            };
            let silenced = cut(None, pitch, (releasing, None))?;
            let off = at0
                .iter()
                .zip(&silenced)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            if off > 1e-3 {
                wrong.push(format!(
                    "{} not held at its value at the cut: off by {off}",
                    named("pitch")
                ));
            }
            if !same_bits(&at0, &at1000) {
                wrong.push(format!(
                    "{} fades otherwise at tick 0 than at 1,000",
                    named("pitch")
                ));
            }
        }
    }
    match wrong.is_empty() {
        true => Ok(()),
        false => Err(wrong.join("; ")),
    }
}

/// Every case a seeded hold breaks: each curve's gain and pitch cut mid-way, as the
/// sound sustains and as it releases.
#[cfg(debug_assertions)]
fn refused_mid_way(seed: AudioFault) {
    let found = held(Some(seed)).expect_err("the check passed a seeded failure");
    for curve in CURVES {
        for what in ["gain", "pitch"] {
            for releasing in [0, 20] {
                let case = format!("{curve:?} {what} over 140 ticks, {releasing} into release");
                assert!(found.contains(&case), "{case} is not refused: {found}");
            }
        }
    }
    println!("refused: {found}");
}

#[test]
fn a_history_holds_what_it_fades_out_where_it_was() {
    held(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_fade_held_at_its_target_is_refused() {
    refused_mid_way(AudioFault::FadeHoldsTarget);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_held_fade_read_on_the_new_clock_is_refused() {
    refused_mid_way(AudioFault::FadeTakesNewClock);
}

// A stop during a gain ramp does not click.

fn stop_in_a_ramp(seed: Option<AudioFault>) -> Check {
    // Stated before the run, as for the boundaries above: a constant half steps by
    // 0.5 / 48 at most, and a hundredth more for rounding, on each channel; and it
    // is silent once its stop's fade is over.
    let bound = 0.5 / FADE as f32 * 1.01;
    let change = |offset, gain, place| {
        let voice = VoiceState {
            gain: Track::constant(gain),
            place,
            ..voice(LEVEL)
        };
        let key = VoiceKey::Instance(0);
        at(0, offset, AudioKind::Change { key, voice })
    };
    let stop = |offset| {
        let key = VoiceKey::Instance(0);
        at(0, offset, AudioKind::Stop { key })
    };
    let right = Some(Vec3::new(3.0, 0.0, 0.0));
    let cases = [
        (
            "a ramp of its gain to zero from 20, stopped at 21",
            [
                at(0, 0, start(0, voice(LEVEL))),
                change(20, 0.0, None),
                stop(21),
            ],
            21,
        ),
        (
            "a start at 100, a change of gain and place at 110 and a stop at 130",
            [
                at(0, 100, start(0, voice(LEVEL))),
                change(110, 0.5, right),
                stop(130),
            ],
            130,
        ),
    ];
    for (what, commands, stopped) in cases {
        let (mut mixer, mut stream) = begun(seed);
        mixer.push(&stream.batch(commands)).map_err(text)?;
        let r = rendered(&mut mixer, 0..2)?;
        for channel in 0..2 {
            let step = largest_step(&r.samples, channel);
            ensure!(
                step <= bound && step > 0.0,
                "{what} steps by {step} on channel {channel}, past {bound}"
            );
        }
        let after = &r.samples[(stopped + FADE as usize) * 2..];
        ensure!(
            after.iter().all(|s| *s == 0.0),
            "{what} is heard after its stop's fade"
        );
    }
    Ok(())
}

#[test]
fn a_stop_during_a_gain_ramp_does_not_click() {
    stop_in_a_ramp(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_ramp_over_the_envelope_is_refused() {
    refused(
        stop_in_a_ramp(Some(AudioFault::RampEnveloped)),
        "a ramp of its gain to zero from 20, stopped at 21 steps by",
    );
}

// A refused batch is handed back, corrected, and its stream goes on.

fn retried(seed: Option<AudioFault>) -> Check {
    let stream = Stream::begin(1, Tick(0), RATE, HZ);
    let mut stream = match seed {
        #[cfg(debug_assertions)]
        Some(seed) => stream.seeded(seed),
        _ => stream,
    };
    let mut mixer = mixer(None);
    let unknown = VoiceState {
        sound: SoundId::named("unregistered"),
        ..voice(LEVEL)
    };
    // The history's first batch is refused, and handed back it begins the history.
    let bad = stream.batch([at(1, 0, start(0, unknown))]);
    ensure!(mixer.push(&bad).is_err(), "an unregistered sound was taken");
    let good = stream.retry(&bad, [at(1, 0, start(0, voice(DRONE)))]);
    let took = mixer.push(&good);
    ensure!(
        took.is_ok(),
        "the corrected first batch was refused: {took:?}"
    );
    // A later batch, which places a voice somewhere that is not a number, is
    // refused; corrected, the stream goes on from it and sends nothing again.
    let entity = Entity {
        index: 7,
        generation: 0,
    };
    let lost = VoiceState {
        place: Some(Vec3::new(f32::NAN, 0.0, 0.0)),
        ..voice(LEVEL)
    };
    let key = VoiceKey::Entity(entity);
    let bad = stream.batch([at(3, 0, AudioKind::Start { key, voice: lost })]);
    ensure!(mixer.push(&bad).is_err(), "a place not a number was taken");
    let good = stream.retry(&bad, [at(3, 0, start(1, voice(LEVEL)))]);
    ensure!(
        stream.placed().is_empty(),
        "the refused batch's place was kept: {:?}",
        stream.placed()
    );
    let took = mixer.push(&good);
    ensure!(took.is_ok(), "the corrected batch was refused: {took:?}");
    let stop = AudioKind::Stop {
        key: VoiceKey::Instance(0),
    };
    let took = mixer.push(&stream.batch([at(5, 0, stop)]));
    ensure!(took.is_ok(), "the batch after it was refused: {took:?}");
    let r = rendered(&mut mixer, 0..8)?;
    let spans: Vec<(SoundKey, u64, bool)> = r
        .sounds
        .iter()
        .map(|s| (s.key, s.onset, s.end.is_some()))
        .collect();
    let (drone, level) = (VoiceKey::Instance(0), VoiceKey::Instance(1));
    let expected = [
        (SoundKey::Voice(drone), TICK, true),
        (SoundKey::Voice(level), 3 * TICK, false),
    ];
    ensure!(
        spans == expected && r.repeated == 0,
        "the stream played {spans:?}, {} repeated",
        r.repeated
    );
    Ok(())
}

#[test]
fn a_refused_batch_is_handed_back_and_its_stream_goes_on() {
    retried(None).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_retry_numbered_after_the_refused_batch_is_refused() {
    refused(
        retried(Some(AudioFault::RetryKeepsNumbers)),
        "the corrected first batch was refused",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_a_retry_that_keeps_the_refused_places_is_refused() {
    refused(
        retried(Some(AudioFault::RetryKeepsPlaces)),
        "the refused batch's place was kept",
    );
}

#[test]
fn large_tick_late_commands_and_max_tick_empty_renders_do_not_panic() {
    let origin = 23_058_430_092_136_939u64;
    let mut stream = Stream::begin(1, Tick(origin), RATE, HZ);
    let mut mixer = Mixer::new(RATE, &sounds());
    mixer.push(&stream.batch([])).unwrap();
    let mut out = Rendered::default();
    mixer
        .render(Tick(origin)..Tick(origin + 1), HZ, &mut out)
        .unwrap();
    let late_cmd = at(origin, 0, start(1, voice(DRONE)));
    mixer.push(&stream.batch([late_cmd])).unwrap();
    mixer
        .render(Tick(origin + 1)..Tick(origin + 2), HZ, &mut out)
        .unwrap();
    assert_eq!(out.late.len(), 1);
    assert_eq!(out.late[0].by, TICK);

    let mut max_stream = Stream::begin(1, Tick(u64::MAX), RATE, HZ);
    let mut max_mixer = Mixer::new(RATE, &sounds());
    max_mixer.push(&max_stream.batch([])).unwrap();
    max_mixer.shift(10).unwrap();
    max_mixer
        .render(Tick(u64::MAX)..Tick(u64::MAX), HZ, &mut out)
        .unwrap();
    assert_eq!(out.samples.len(), 20);
}
