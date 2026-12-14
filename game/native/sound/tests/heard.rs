//! The window host is heard: checks 1, 2, 4 and 5 of its acceptance, through the
//! window's world and a recording output. Each `seeded_` test is a failure a check
//! refuses.
mod common;

use common::*;
use exact_game_core::{data, Sim};
use exact_game_native::{held, Command, Event, Note, Options};
use exact_game_native_sound::{
    consumer, Count, Counts, Event as Counted, Format, Recorder, Seed, Sound, SLOTS,
};
use exact_game_session::Unread;
use exact_game_web::Session as Shell;
use exact_game_web_sounding::{sounds, Args, Sounding};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

#[cfg(debug_assertions)]
fn refused(check: Check, why: &str) {
    let error = check.expect_err("the seeded failure was not refused");
    println!("refused: {error}");
    assert!(error.contains(why), "refused for another reason: {error}");
}

// 1. The same samples as the browser's player and the offline mixer.

/// A held run of the sounding game's 600 ticks writes the digest the browser's
/// held check pins, which the offline mixer renders.
#[test]
fn one_a_held_run_writes_the_digest_the_browser_pins() -> Check {
    let start = start().consumer(|run, reader| consumer(&sounds(), run, reader));
    let options = Options {
        title: "Sounding",
        start,
        bindings: None,
        size: [160.0, 120.0],
    };
    let command = Command::parse(["--held", "--ticks", "600", "--hash"].map(String::from))?;
    let (mut world, drawn) = held::run(&options, &command)?;
    let out = held::write(&command, &mut world, &drawn)?;
    let pinned = include_str!("../../../web/sounding/tests/pin.txt").trim();
    let line = format!("sound {pinned} 480000 frames at 48000 Hz");
    ensure!(
        out.lines().nth(1) == Some(&line[..]),
        "the held run wrote {out:?}, not {line:?}"
    );
    Ok(())
}

/// The sounding game through the window's loop at a display's instants, a held
/// player on a recording of `format`: the frames it renders are the offline
/// mixer's for the batches the encoder made at the same instants, in the player's
/// digest and in the buffers the output was handed: left and right, their mean on
/// one channel, silence on any past two. The held clock renders the ticks that
/// arrived and hands out silence it did not render, at the end of a call; the
/// recording keeps each call's rendered frames, and drops that padding.
fn same(format: Format, seed: Option<Seed>) -> Check {
    let (rate, channels) = (format.rate, usize::from(format.channels));
    let at = instants(700, &[(300, 0.05)]);
    let batches = Rc::new(RefCell::new(vec![]));
    let mut reference = world()?;
    let reader = reference.reader();
    let mut sound = Sound::new(&sounds(), reader.clone());
    sound.open(rate);
    let kept = batches.clone();
    let read = move |sim: &Sim, unread: Unread<'_>| {
        sound.take(sim, unread);
        kept.borrow_mut().push((sound.output.clone(), sim.tick().0));
    };
    reference.consume(reader, Box::new(read));
    let (_events, rx) = mpsc::channel();
    reference.run_by(rx, Paced::new(at.clone(), &Recorder::new(None), rate, 1.0));
    let mut world = world()?;
    let (recorder, counts) = heard(&mut world, Some(format), true, seed);
    recorder.tape().keep = true;
    let (_events, rx) = mpsc::channel();
    let note = world.run_by(rx, &mut Paced::new(at, &recorder, rate, 1.0));
    ensure!(matches!(note, Note::Closed(_)), "the loop ended {note:?}");
    let written = world.finish().unwrap_or_default();
    let batches = batches.borrow();
    let expected = offline(&batches, rate)?;
    let digest = counts.player(Count::Digest);
    ensure!(
        digest == expected.digest() && batches.len() > 600,
        "at {rate} Hz the window rendered {digest:016x} ({written}) and the offline mixer {:016x}, for {} batches",
        expected.digest(),
        batches.len()
    );
    let handed = std::mem::take(&mut recorder.tape().kept);
    let frames = handed.len() / channels;
    let mut differ = 0;
    for (device, lr) in handed
        .chunks_exact(channels)
        .zip(expected.samples.chunks_exact(2))
    {
        let (l, r) = (lr[0], lr[1]);
        let same = match device {
            [m] => m.to_bits() == ((l + r) * 0.5).to_bits(),
            [a, b, rest @ ..] => {
                a.to_bits() == l.to_bits()
                    && b.to_bits() == r.to_bits()
                    && rest.iter().all(|x| x.to_bits() == 0)
            }
            [] => false,
        };
        differ += usize::from(!same);
    }
    let offline = expected.samples.len() / 2;
    ensure!(
        frames == offline && differ == 0 && frames > 400_000,
        "the output was handed {frames} frames of {channels} channels at {rate} Hz, where the offline mixer rendered {offline}; {differ} differ"
    );
    Ok(())
}

#[test]
fn one_the_output_is_handed_the_offline_mixers_samples() -> Check {
    same(stereo(44_100), None)?;
    same(stereo(48_000), None)?;
    same(
        Format {
            rate: 48_000,
            channels: 1,
        },
        None,
    )?;
    same(
        Format {
            rate: 44_100,
            channels: 6,
        },
        None,
    )
}

#[cfg(debug_assertions)]
#[test]
fn seeded_one_a_batch_pushed_a_tick_late_is_refused() {
    refused(
        same(stereo(48_000), Some(Seed::Late)),
        "the window rendered",
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_one_an_output_handed_silence_is_refused() {
    refused(same(stereo(48_000), Some(Seed::Silent)), "differ");
}

#[cfg(debug_assertions)]
#[test]
fn seeded_one_channels_swapped_are_refused() {
    refused(same(stereo(48_000), Some(Seed::Swapped)), "differ");
}

// 2. Confirmed only, once.

#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    Turn,
    Hold,
    Rewind,
    Confirm,
    Save,
    Load,
    /// The world runs past what a reader keeps without serving it.
    Behind,
}

fn script() -> Vec<Call> {
    // A blip plays at tick 30 of each second: the hold spans the one at 90.
    let mut calls = vec![Call::Turn; 80];
    calls.extend([Call::Hold]);
    calls.extend([Call::Turn; 20]);
    calls.extend([Call::Rewind]);
    calls.extend([Call::Turn; 40]);
    calls.extend([Call::Confirm, Call::Save]);
    calls.extend([Call::Turn; 60]);
    calls.extend([Call::Load]);
    calls.extend([Call::Turn; 130]);
    calls.extend([Call::Behind]);
    calls.extend([Call::Turn; 130]);
    calls
}

/// The script through the window's turns, heard on a recording that plays out
/// after each call, and through the browser's shell beside it: the player hears
/// the plays the browser's encoder sent in this history, each once.
fn once(early: bool) -> Check {
    let mut world = world()?;
    #[cfg(debug_assertions)]
    if early {
        world
            .session
            .seed_delivery(exact_game_session::DeliverySeed::Early);
    }
    let _ = early;
    let (recorder, counts) = heard(&mut world, Some(stereo(48_000)), true, None);
    let mut shell = Shell::new(1, 0);
    shell.bytes = data::encode(&Args {
        bodies: 64,
        ..Args::default()
    });
    shell.bytes.extend(exact_game_drift::SEED.to_le_bytes());
    ensure!(shell.make::<Sounding>() == 0, "{}", shell.message);
    let mut browser = Sound::new(&sounds(), shell.reader());
    browser.open(48_000);
    let (mut now, mut saved, mut ticks) = (Duration::from_secs(1), (vec![], vec![]), 0);
    let mut compared = vec![];
    for (n, call) in script().into_iter().enumerate() {
        if matches!(call, Call::Load | Call::Behind) {
            compared.push(same_plays(&recorder, &counts, &browser)?);
        }
        let ok = |code: u32, shell: &Shell| match code {
            0 => Ok(()),
            _ => Err(format!("call {n} ({call:?}): {}", shell.message)),
        };
        match call {
            Call::Turn => {
                now += PERIOD;
                world.turn(now)?;
                let ran = world.turned().map_or(0, |t| t.ticks);
                ok(shell.advance(ran), &shell)?;
            }
            Call::Hold => (world.session.hold()?, ok(shell.hold(), &shell)?).1,
            Call::Rewind => (world.session.rewind()?, ok(shell.rewind(), &shell)?).1,
            Call::Confirm => (world.session.confirm()?, ok(shell.confirm(), &shell)?).1,
            Call::Save => {
                ok(shell.save(), &shell)?;
                saved = (world.session.save()?, shell.output.clone());
            }
            Call::Load => {
                world.session.load(&saved.0)?;
                shell.bytes.clone_from(&saved.1);
                ok(shell.load(), &shell)?;
            }
            Call::Behind => {
                ticks = counts.player(Count::Ticks);
                for _ in 0..exact_game_session::KEPT + 6 {
                    world.session.advance(1)?;
                    ok(shell.advance(1), &shell)?;
                }
                continue;
            }
        }
        ok(
            exact_game_web_sound::take_from(&mut browser, &mut shell),
            &shell,
        )?;
        while recorder.call(128, &mut |_| {})
            && counts.player(Count::Next) < counts.player(Count::Arrived)
        {}
    }
    compared.push(same_plays(&recorder, &counts, &browser)?);
    let after = counts.player(Count::Ticks);
    ensure!(
        compared.iter().all(|n| *n > 2),
        "plays compared in each history: {compared:?}"
    );
    ensure!(
        browser.counts[5] > 0 && after > 50 && after < ticks + 200,
        "a reader {} deliveries behind was told {} lost and then played {after} ticks",
        exact_game_session::KEPT + 6,
        browser.counts[5]
    );
    Ok(())
}

/// The plays the window's player heard in this history are those the browser's
/// encoder sent, each once: how many.
fn same_plays(recorder: &Recorder, counts: &Counts, browser: &Sound) -> Result<usize, String> {
    let heard = recorder
        .player(|p| p.ledger.keys().to_vec())
        .unwrap_or_default();
    let sent = browser.ledger.keys();
    let [refusals, repeated] = [Count::Refusals, Count::Repeated].map(|c| counts.player(c));
    ensure!(
        heard == sent && refusals + repeated == 0,
        "the window's player heard {} plays where the browser sent {} ({refusals} refusals, {repeated} repeated)",
        heard.len(),
        sent.len()
    );
    Ok(sent.len())
}

#[test]
fn two_the_output_hears_each_confirmed_play_once_across_a_hold_a_rewind_and_a_load() -> Check {
    once(false)
}

#[cfg(debug_assertions)]
#[test]
fn seeded_two_delivery_before_confirmation_is_refused() {
    refused(once(true), "the window's player heard");
}

// 4. The clock's rule, on this host.

/// What a live run read: the player's counts, the frames the device asked for,
/// and the largest step between two samples.
#[derive(Debug)]
struct Ran {
    held: u64,
    shrunk: u64,
    resyncs: u64,
    skipped: u64,
    starved: u64,
    idle: u64,
    frames: u64,
    asked: u64,

    rendered: u64,
    jump: f32,
}

/// Thirty seconds of the game through the window's loop with a recording that asks
/// `speed` times as fast as the ticks arrive, the world stalling `stall` seconds
/// half way.
fn live(speed: f64, stall: f64, seed: Option<Seed>) -> Result<Ran, String> {
    let mut world = world()?;
    let (recorder, counts) = heard(&mut world, Some(stereo(48_000)), false, seed);
    let mut paced = Paced::new(instants(1800, &[(900, stall)]), &recorder, 48_000, speed);
    (paced.keep, paced.counts) = (true, Some(counts.clone()));
    let (_events, rx) = mpsc::channel();
    let note = world.run_by(rx, &mut paced);
    ensure!(matches!(note, Note::Closed(_)), "the loop ended {note:?}");
    let read = |c| counts.player(c);
    let (ticks, asked) = (read(Count::Ticks), recorder.tape().asked);
    Ok(Ran {
        held: read(Count::Held),
        shrunk: read(Count::Shrunk),
        resyncs: read(Count::Resyncs),
        skipped: read(Count::Skipped),
        starved: read(Count::Starved),
        idle: read(Count::Idle),
        frames: read(Count::Frames),
        asked,

        rendered: (ticks - read(Count::Skipped)) * 800 + read(Count::Held) - read(Count::Shrunk),
        jump: smooth(&paced).0,
    })
}

/// Every frame handed out is one asked for, of a tick rendered once, stretched or
/// shrunk by the rule; and nothing steps further than a smooth wave does.
fn rule(speed: f64, stall: f64, seed: Option<Seed>, holds: impl Fn(&Ran) -> bool) -> Check {
    let r = live(speed, stall, seed)?;
    println!("speed {speed}, stall {stall} s: {r:?}");
    ensure!(
        r.frames + r.idle == r.asked && r.frames <= r.rendered && r.rendered - r.frames < 1600,
        "at speed {speed} a frame was handed out that the rule does not account for: {r:?}"
    );
    let smooth = r.jump <= 0.25;
    ensure!(
        smooth,
        "at speed {speed} the output steps by {}: {r:?}",
        r.jump
    );
    ensure!(
        holds(&r),
        "at speed {speed}, stall {stall} s, the counts are not the rule's: {r:?}"
    );
    Ok(())
}

#[test]
fn four_a_device_a_little_fast_or_slow_is_followed_by_stretching() -> Check {
    for speed in [1.005, 1.02] {
        rule(speed, 0.0, None, |r| {
            r.held > 0 && r.resyncs == 0 && r.skipped == 0
        })?;
    }
    for speed in [0.995, 0.98] {
        rule(speed, 0.0, None, |r| {
            r.shrunk > 0 && r.resyncs == 0 && r.skipped == 0
        })?;
    }
    Ok(())
}

#[test]
fn four_a_device_a_tenth_off_resynchronizes_and_skips_unheard() -> Check {
    rule(1.1, 0.0, None, |r| {
        r.resyncs > 0 && r.held > 0 && r.skipped == 0
    })?;
    rule(0.9, 0.0, None, |r| r.resyncs > 0 && r.skipped > 0)
}

#[test]
fn four_a_stalled_world_is_waited_for_by_whole_ticks() -> Check {
    rule(1.0, 3.0, None, |r| {
        r.starved > 0 && r.resyncs > 0 && r.skipped == 0
    })
}

#[cfg(debug_assertions)]
#[test]
fn seeded_four_a_backlog_rendered_at_once_is_refused() {
    let skips = |r: &Ran| r.resyncs > 0 && r.skipped > 0;
    refused(rule(0.9, 0.0, Some(Seed::Backlog), skips), "at speed 0.9");
}

// 5. A full queue, a lost output, no output, a suspended window.

/// The device stops asking for a second: the batches that find the queue full are
/// counted and dropped whole, and when it asks again the player goes on, refusing
/// nothing, with no step in what it plays.
fn full(seed: Option<Seed>) -> Check {
    let mut world = world()?;
    let (recorder, counts) = heard(&mut world, Some(stereo(48_000)), false, seed);
    let mut paced = Paced::new(vec![], &recorder, 48_000, 1.0);
    (paced.keep, paced.counts) = (true, Some(counts.clone()));
    let mut now = Duration::from_secs(1);
    turns(&mut world, &mut paced, &mut now, 120, true)?;
    turns(&mut world, &mut paced, &mut now, 60, false)?;
    let before = counts.player(Count::Ticks);
    turns(&mut world, &mut paced, &mut now, 240, true)?;
    let (dropped, refusals) = (counts.event(Counted::Full), counts.player(Count::Refusals));
    let (after, jumped) = (counts.player(Count::Ticks) - before, smooth(&paced).0);
    // The device may have left a batch or two in the queue when it stopped.
    let full = 60 - SLOTS as u64;
    ensure!(
        (full..full + 3).contains(&dropped) && refusals == 0 && after > 200 && jumped <= 0.25,
        "a full queue dropped {dropped} batches; then the player refused {refusals}, played {after} ticks, stepped by {jumped}"
    );
    Ok(())
}

#[test]
fn five_a_full_queue_drops_batches_whole_and_the_player_goes_on() -> Check {
    full(None)
}

#[cfg(debug_assertions)]
#[test]
fn seeded_five_a_batch_dropped_by_half_is_refused() {
    refused(full(Some(Seed::Gap)), "a full queue dropped");
}

/// The output goes away and the default is now at 44.1 kHz: it is opened again at
/// that rate and the player, made again, plays on.
fn lost(seed: Option<Seed>) -> Check {
    let mut world = world()?;
    let (recorder, counts) = heard(&mut world, Some(stereo(48_000)), false, seed);
    let mut paced = Paced::new(vec![], &recorder, 48_000, 1.0);
    let mut now = Duration::from_secs(1);
    turns(&mut world, &mut paced, &mut now, 120, true)?;
    recorder.lose(Some(stereo(44_100)));
    paced.per_second = 44_100.0;
    turns(&mut world, &mut paced, &mut now, 240, true)?;
    let [reopened, refusals, ticks] = [
        counts.event(Counted::Reopened),
        counts.player(Count::Refusals),
        counts.player(Count::Ticks),
    ];
    ensure!(
        reopened == 1 && refusals == 0 && ticks > 200,
        "a lost output was opened again {reopened} times; its player refused {refusals} and played {ticks} ticks"
    );
    Ok(())
}

#[test]
fn five_a_lost_output_is_opened_again_at_its_new_rate() -> Check {
    lost(None)
}

#[cfg(debug_assertions)]
#[test]
fn seeded_five_a_panic_on_a_lost_output_is_refused() {
    refused(lost(Some(Seed::PanicOnLoss)), "the output was lost");
}

#[test]
fn five_no_output_is_reported_once_and_the_game_runs_silent() -> Check {
    let mut world = world()?;
    let (recorder, reader) = (Recorder::new(None), world.reader());
    let mut heard = heard_by(reader.clone(), &recorder, false);
    let counts = heard.counts();
    let mut notes = vec![];
    use exact_game_native::Consume;
    for _ in 0..300 {
        world.session.advance(1)?;
        world.read(&reader, &mut |s, u| notes.extend(heard.take(s, u)))?;
    }
    let tries = counts.event(Counted::Refused);
    ensure!(
        notes.len() == 1 && tries == 3 && world.sim().tick().0 == 300,
        "no output: {tries} looks, notes {notes:?}"
    );
    let sentence = &notes[0];
    ensure!(
        sentence.contains("found no sound output") && sentence.contains("fix:"),
        "{sentence}"
    );
    // An output connected is found at the next look.
    recorder.tape().format = Some(stereo(48_000));
    for _ in 0..120 {
        world.session.advance(1)?;
        world.read(&reader, &mut |s, u| notes.extend(heard.take(s, u)))?;
    }
    let handed = counts.event(Counted::Handed);
    ensure!(
        notes.len() == 1 && handed > 0,
        "connected: {handed} handed, notes {notes:?}"
    );
    Ok(())
}

#[test]
fn five_a_suspended_window_stops_the_stream_and_plays_none_of_the_time_away() -> Check {
    let mut world = world()?;
    let (recorder, counts) = heard(&mut world, Some(stereo(48_000)), false, None);
    let mut paced = Paced::new(vec![], &recorder, 48_000, 1.0);
    (paced.keep, paced.counts) = (true, Some(counts.clone()));
    let mut now = Duration::from_secs(1);
    turns(&mut world, &mut paced, &mut now, 120, true)?;
    world.apply(Event::Suspend(true))?;
    let (asked, tick) = (recorder.tape().asked, world.sim().tick().0);
    let read = |c: &[Count]| player(&counts, c);
    let rule = [Count::Resyncs, Count::Skipped];
    let before = read(&rule);
    turns(&mut world, &mut paced, &mut now, 120, true)?;
    let away = (recorder.tape().asked - asked, world.sim().tick().0 - tick);
    world.apply(Event::Suspend(false))?;
    turns(&mut world, &mut paced, &mut now, 1, true)?;
    let first = world.sim().tick().0 - tick;
    turns(&mut world, &mut paced, &mut now, 119, true)?;
    let (jumped, suspended) = (smooth(&paced).0, counts.event(Counted::Suspended));
    let played = counts.player(Count::Ticks);
    ensure!(
        played > 220,
        "the player played {played} ticks around the suspension"
    );
    ensure!(
        away == (0, 0) && first <= 1 && suspended == 1 && read(&rule) == before && jumped <= 0.25,
        "suspended: {away:?} frames asked and ticks run while away, {first} ticks at the first turn back, the rule's counts {before:?} then {:?}, a step of {jumped}",
        read(&rule)
    );
    Ok(())
}

fn master_output(stale_resume: bool) -> Check {
    use exact_game_audio::BusId;
    let master = BusId::MASTER.0;
    let start = |level| {
        let mut now = Duration::from_secs(1);
        let mut w = world()?;
        w.volume(master, level)?;
        let (recorder, counts) = heard(&mut w, Some(stereo(48_000)), false, None);
        let mut paced = Paced::new(vec![], &recorder, 48_000, 1.0);
        paced.keep = true;
        turns(&mut w, &mut paced, &mut now, 12, true)?;
        Ok::<_, String>((w, paced, counts, now))
    };
    let (mut control, mut full, reference, _) = start(1000)?;
    let (mut w, mut quiet, counts, now) = start(650)?;
    let compare = |a: &mut Paced, b: &mut Paced, stage: &str, gain: f32| {
        ensure!(
            a.samples.iter().any(|x| x.abs() > 0.001),
            "{stage} needs audible samples"
        );
        ensure!(
            a.samples.len() == b.samples.len(),
            "{stage} changed the clock"
        );
        for (i, (&loud, &soft)) in a.samples.iter().zip(&b.samples).enumerate() {
            ensure!(soft == loud * gain, "{stage} sample {i} has stale gain");
        }
        a.samples.clear();
        b.samples.clear();
        Ok(())
    };
    compare(&mut full, &mut quiet, "initial", 0.65)?;
    for world in [&mut control, &mut w] {
        world.apply(Event::Suspend(true))?;
    }
    let before = (w.session.hash()?, w.session.save()?);
    w.volume(master, 0)?;
    w.volume(master, if stale_resume { 1000 } else { 350 })?;
    w.volume(BusId::named("effects").0, 800)?;
    ensure!(w.volume(master, 1001).is_err(), "out of range master");
    ensure!(
        before == (w.session.hash()?, w.session.save()?),
        "volume changed the world"
    );
    for (world, device) in [(&mut control, &mut full), (&mut w, &mut quiet)] {
        world.apply(Event::Suspend(false))?;
        device.pass(PERIOD);
    }
    compare(&mut full, &mut quiet, "resume", 0.35)?;

    // The callback owns already rendered samples. No world turn delivers this change.
    w.volume(master, 0)?;
    for device in [&mut full, &mut quiet] {
        device.pass(PERIOD);
    }
    ensure!(
        full.samples[480..].iter().any(|x| x.abs() > 0.001),
        "silent control"
    );
    ensure!(
        quiet.samples[480..].iter().all(|&x| x == 0.0),
        "mute waited for a tick"
    );
    full.samples.clear();
    quiet.samples.clear();
    w.volume(master, 350)?;
    for (world, device) in [(&mut control, &mut full), (&mut w, &mut quiet)] {
        device.recorder.lose(Some(stereo(44_100)));
        device.per_second = 44_100.0;
        let mut at = now;
        turns(world, device, &mut at, 24, true)?;
    }
    compare(&mut full, &mut quiet, "reopen", 0.35)?;
    ensure!(
        counts.event(Counted::Reopened) == 1,
        "device did not reopen"
    );
    ensure!(
        counts.player(Count::Digest) == reference.player(Count::Digest),
        "volume changed the mix digest"
    );
    Ok(())
}

#[test]
fn master_volume_follows_one_session_across_suspend_and_reopen() -> Check {
    master_output(false)
}

#[cfg(debug_assertions)]
#[test]
fn seeded_stale_master_on_resume_is_refused() {
    refused(master_output(true), "resume sample");
}
